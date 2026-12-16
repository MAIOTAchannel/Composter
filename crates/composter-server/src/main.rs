//! The Minecraft server executable: settings, logging and orderly startup/shutdown.

mod config;
mod flat;
mod plugins;
mod rcon;
mod worlds;
#[cfg(feature = "nethernet")]
mod nethernet;

use std::io::BufRead;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use config::{ServerConfig, WorldGeneratorSetting};
use composter_anvil::{AnvilStateStorage, AnvilStorage};
use composter_bedrock::{BedrockConfig, BedrockFrontend};
use composter_core::{CoreConfig, Server};
use composter_java::{JavaConfig, JavaFrontend};
use composter_world::{ChunkGenerator, Dimension, FlatGenerator, Position};
use composter_worldgen::vanilla::generator::VanillaGenerator;
use tracing_subscriber::EnvFilter;

const CONFIG_FILE: &str = "server.toml";

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: cannot start the async runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

/// A vanilla generator; with `generate-structures` off it places and finds no structures.
fn vanilla_generator(dimension: &str, seed: i64, structures: bool) -> VanillaGenerator {
    let generator = VanillaGenerator::new(dimension, seed);
    if structures { generator } else { generator.without_structures() }
}

#[cfg(feature = "nethernet")]
enum NethernetStart {
    Standard(composter_bedrock::nethernet::StandardOptions),
    Loopback(composter_bedrock::AuthTrust, composter_bedrock::nethernet::Options),
}

async fn run() -> Result<()> {
    let (config, created) = config::load_or_create(Path::new(CONFIG_FILE))?;
    if created {
        tracing::info!("wrote default {CONFIG_FILE}");
    }
    // Parse and validate trust before opening a world, creating the core or binding sockets.
    let isolated = config.bedrock.transport == config::BedrockTransport::NethernetLoopback;
    #[cfg(feature = "nethernet")]
    let nethernet = match config.bedrock.transport {
        config::BedrockTransport::NethernetLoopback => {
            let settings = config
                .bedrock
                .nethernet
                .as_ref()
                .context("missing [bedrock.nethernet] section")?;
            let (trust, options) = nethernet::prepare(settings)?;
            Some(NethernetStart::Loopback(trust, options))
        }
        config::BedrockTransport::Nethernet if config.bedrock.enabled => {
            Some(NethernetStart::Standard(nethernet::prepare_standard(
                &config.bedrock,
                &config.world.dir,
            )?))
        }
        config::BedrockTransport::Nethernet | config::BedrockTransport::Raknet => None,
    };
    let bedrock_packs = config.bedrock.load_packs(Path::new("resource_packs"))?;
    let bedrock_volumes = config.bedrock.load_volumes(Path::new("bedrock_volumes"))?;
    let skins = (config.bedrock.enabled && !isolated)
        .then(|| {
            composter_skins::SkinBridge::new(config.bedrock.sign_skins, "skin-cache".into()).map(Arc::new)
        })
        .transpose()
        .context("cannot initialize cross-edition skins")?;
    let velocity_secret = config.velocity.resolve_secret()?;
    if config.velocity.enabled {
        tracing::info!("Velocity modern forwarding enabled");
        if config.bind.ip().is_unspecified() {
            tracing::warn!(
                "Java listener on all interfaces with Velocity forwarding; restrict port access with a firewall"
            );
        }
    } else if !config.online_mode {
        if config.bind.ip().is_unspecified() {
            tracing::warn!("listening on all interfaces; offline mode has no authentication");
        }
        tracing::warn!("online_mode = false: Java players are not authenticated");
    }

    let storage = AnvilStorage::open(&config.world.dir)
        .with_context(|| format!("cannot open the world at {}", config.world.dir.display()))?;
    let mut state = AnvilStateStorage::open(&config.world.dir, Path::new("."))
        .with_context(|| format!("cannot open world state at {}", config.world.dir.display()))?;
    let existing_world = state
        .read_world_data()
        .with_context(|| format!("cannot read world data in {}", config.world.dir.display()))?;
    // 26.3 stores the selected preset separately from level.dat. Respect a saved
    // flat profile even after a change of server.toml. Older MCS files always
    // reported noise, so keep explicit flat config as the legacy fallback.
    let saved = state
        .read_generation()
        .context("cannot read saved world generation")?;
    let structures = saved
        .as_ref()
        .map_or(config.generate_structures, |generation| {
            generation.generate_structures
        });
    let saved_flat = saved.and_then(|generation| generation.flat);
    let kind = if saved_flat.is_some() {
        WorldGeneratorSetting::Flat
    } else {
        config.world.generator
    };
    let layers = match (kind, saved_flat) {
        (_, Some(flat)) => Some(flat::LayeredFlat::from_preset(flat)?),
        (WorldGeneratorSetting::Flat, None) => flat::LayeredFlat::parse(&config.generator_settings)?,
        (WorldGeneratorSetting::Normal, None) => None,
    };
    if existing_world.is_none() {
        state.set_creation_options(
            config.game_mode.into(),
            composter_anvil::WorldGeneration {
                generate_structures: structures,
                flat: (kind == WorldGeneratorSetting::Flat)
                    .then(|| flat::LayeredFlat::preset(layers.as_ref())),
            },
        );
        if kind == WorldGeneratorSetting::Flat {
            // Preserve vanilla creation metadata even though the layered flat
            // generator itself currently only places terrain, not structures.
            state.set_flat_structure_overrides(flat::LayeredFlat::creation_structure_overrides(
                layers.as_ref(),
            ));
        }
    }
    let seed = existing_world
        .as_ref()
        .map(|w| w.seed)
        .or(config.world.seed)
        .unwrap_or_else(default_seed);
    let mut core_config = CoreConfig {
        max_players: config.max_players,
        max_view_distance: config.view_distance,
        simulation_distance: config.simulation_distance,
        default_game_mode: config.game_mode.into(),
        force_game_mode: config.force_game_mode,
        max_world_size: config.max_world_size.clamp(1, 29_999_984),
        mob_spawning: config.mob_spawning,
        players_sleeping_percentage: config.players_sleeping_percentage,
        spawn_radius: config.spawn_radius,
        spawn_protection: config.spawn_protection,
        op_permission_level: config.op_permission_level,
        function_permission_level: config.function_permission_level,
        initial_enabled_packs: ServerConfig::pack_list(&config.initial_enabled_packs),
        initial_disabled_packs: ServerConfig::pack_list(&config.initial_disabled_packs),
        broadcast_console_to_ops: config.broadcast_console_to_ops,
        broadcast_rcon_to_ops: config.broadcast_rcon_to_ops,
        max_chained_neighbor_updates: config.max_chained_neighbor_updates,
        chat_spam_threshold_seconds: config.chat_spam_threshold_seconds,
        command_spam_threshold_seconds: config.command_spam_threshold_seconds,
        // DedicatedServerProperties defaults to Easy. Do not override an existing
        // world's saved difficulty just because the operator omitted this setting.
        difficulty: config.difficulty.map(Into::into)
            .or_else(|| existing_world.is_none().then_some(composter_world::Difficulty::Easy)),
        hardcore: config.hardcore,
        allow_flight: config.allow_flight,
        white_list: config.white_list,
        enforce_whitelist: config.enforce_whitelist,
        player_idle_timeout: config.player_idle_timeout,
        entity_broadcast_range_percentage: config.entity_broadcast_range_percentage,
        pause_when_empty_seconds: config.pause_when_empty_seconds,
        // The Java frontend pushes the pack in the configuration state.
        resource_pack: None,
        datapack_dir: Some(config.world.dir.join("datapacks")),
        java_chat_packets: config.java.player_chat,
        seed,
        ..CoreConfig::default()
    };
    match &config.world.vanilla_jar {
        Some(p) => {
            if !composter_worldgen::vanilla::structure::template::configure(p) {
                tracing::warn!("worldgen.vanilla_jar {} is unusable; structures are skipped", p.display());
            }
        }
        None => tracing::warn!("worldgen.vanilla_jar is not set; structures are skipped"),
    }
    let generator: Arc<dyn ChunkGenerator> = match kind {
        WorldGeneratorSetting::Normal => {
            let noise = Arc::new(vanilla_generator("overworld", seed, structures));
            if existing_world.is_none()
                && let Some(col) = noise.find_spawn()
            {
                core_config.spawn = Position {
                    x: f64::from(col.x) + 0.5,
                    y: f64::from(col.surface_y + 1),
                    z: f64::from(col.z) + 0.5,
                };
            }
            noise
        }
        WorldGeneratorSetting::Flat => match layers {
            Some(layered) => {
                if existing_world.is_none() {
                    core_config.spawn.y = f64::from(layered.surface_y());
                }
                Arc::new(layered)
            }
            None => Arc::new(FlatGenerator),
        },
    };
    tracing::info!(world = %config.world.dir.display(), seed, generator = ?kind, structures, "world storage ready");
    let mut builder = Server::builder(core_config)
        .generator(generator)
        .storage(Box::new(storage))
        .state_storage(Box::new(state));
    for (dimension, key) in [
        (Dimension::Nether, "minecraft:the_nether"),
        (Dimension::End, "minecraft:the_end"),
    ] {
        let dim_storage = AnvilStorage::open_dimension(&config.world.dir, key)
            .with_context(|| format!("cannot open {key} in {}", config.world.dir.display()))?;
        let dim_generator: Arc<dyn ChunkGenerator> = match (kind, dimension) {
            (WorldGeneratorSetting::Normal, Dimension::Nether) => {
                Arc::new(vanilla_generator("the_nether", seed, structures))
            }
            (WorldGeneratorSetting::Normal, _) => {
                Arc::new(vanilla_generator("the_end", seed, structures))
            }
            (WorldGeneratorSetting::Flat, Dimension::Nether) => {
                Arc::new(composter_world::PlatformGenerator::nether())
            }
            (WorldGeneratorSetting::Flat, _) => Arc::new(composter_world::PlatformGenerator::end()),
        };
        builder = builder.dimension(dimension, dim_generator, Box::new(dim_storage));
    }
    let container = match config.world.dir.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => Path::new(".").to_path_buf(),
    };
    builder = builder.world_factory(Box::new(worlds::AnvilWorldFactory {
        container,
        vanilla: matches!(config.world.generator, WorldGeneratorSetting::Normal),
        structures: config.generate_structures,
    }));
    let mut exit_link = None;
    if let Some(plugins) = plugins::build_with(&config.plugins, plugins::server_facts(&config)) {
        builder = builder.extension(plugins.extension);
        exit_link = Some(plugins.exit);
    }
    let core = builder.spawn();
    if let Some(link) = &exit_link {
        link.attach(&core);
    }
    spawn_console(core.clone());
    if config.rcon.enabled {
        let handle = core.clone();
        match rcon::spawn(config.rcon.bind, config.rcon.password.clone(), Arc::new(move |line| handle.rcon_command(line))) {
            Ok(addr) => tracing::info!(%addr, "RCON listening"),
            Err(error) => tracing::error!("cannot start RCON on {}: {error}", config.rcon.bind),
        }
    }
    let frontend = if isolated {
        None
    } else {
        let code_of_conduct = config.code_of_conduct(Path::new("."))?;
        let mut java_config = JavaConfig {
            skin_bridge: skins.clone(),
            bind: config.bind,
            motd: config.motd.clone(),
            compression_threshold: config.compression_threshold,
            online_mode: config.online_mode,
            velocity_secret,
            trusted_proxies: config.velocity.trusted_proxies.clone(),
            max_connections_per_ip: config.max_connections_per_ip,
            accept_transfers: config.accept_transfers,
            enable_status: config.enable_status,
            hide_online_players: config.hide_online_players,
            rate_limit: config.rate_limit,
            enforce_secure_profile: config.enforce_secure_profile && config.online_mode,
            player_certificate_keys_file: config.player_certificate_keys_file.clone(),
            resource_pack: config.server_resource_pack(),
            code_of_conduct,
            ..JavaConfig::default()
        };
        config.java.apply(&mut java_config)?;
        match JavaFrontend::start(java_config, core.clone()).await {
            Ok(frontend) => Some(frontend),
            Err(error) => {
                stop_core(&core).await;
                return Err(error).context("cannot start the Java Edition listener");
            }
        }
    };
    let bedrock = if config.bedrock.enabled {
        let bedrock_online = config.bedrock.online_mode.unwrap_or(config.online_mode);
        if !bedrock_online {
            tracing::warn!("Bedrock online_mode = false: Bedrock players are not authenticated");
            if config.bedrock.bind.ip().is_unspecified() {
                tracing::warn!(
                    "Bedrock listener on all interfaces; offline mode has no authentication"
                );
            }
        }
        let settings = BedrockConfig {
            skin_bridge: skins,
            bind: config.bedrock.bind,
            motd: config.motd.clone(),
            name_prefix: config.bedrock.name_prefix.clone(),
            sub_chunk_requests: config.bedrock.sub_chunk_requests,
            pack_timeout: if bedrock_packs.is_empty() {
                BedrockConfig::default().pack_timeout
            } else {
                Duration::from_secs(120)
            },
            resource_packs: bedrock_packs,
            require_resource_packs: config.bedrock.require_resource_packs,
            volumes: bedrock_volumes,
            online_mode: bedrock_online,
            game_mode: config.game_mode.into(),
            max_sessions_per_ip: config.max_connections_per_ip,
            ..BedrockConfig::default()
        };
        #[cfg(feature = "nethernet")]
        let started = match nethernet {
            Some(NethernetStart::Standard(options)) => {
                BedrockFrontend::bind_nethernet(settings, core.clone(), options).await
            }
            Some(NethernetStart::Loopback(trust, options)) => {
                BedrockFrontend::bind_nethernet_loopback(settings, core.clone(), trust, options)
                    .await
            }
            None => BedrockFrontend::bind(settings, core.clone()).await,
        };
        #[cfg(not(feature = "nethernet"))]
        let started = BedrockFrontend::bind(settings, core.clone()).await;
        match started {
            Ok(frontend) => Some(frontend),
            Err(error) => {
                if let Some(frontend) = frontend {
                    frontend.shutdown().await;
                }
                stop_core(&core).await;
                return Err(error).context("cannot start the Bedrock Edition listener");
            }
        }
    } else {
        None
    };
    tracing::info!(
        java = %frontend.as_ref().map_or_else(|| "disabled".to_owned(), |f| f.local_addr().to_string()),
        transport = ?config.bedrock.transport,
        bedrock = ?bedrock.as_ref().map(BedrockFrontend::local_addr),
        "server is up; type `stop` or press Ctrl+C to stop"
    );

    let mut core_check = tokio::time::interval(Duration::from_millis(500));
    let outcome = loop {
        tokio::select! {
            signal = shutdown_signal() => {
                break signal.map(|reason| tracing::info!(%reason, "shutting down"));
            }
            _ = core_check.tick() => {
                if core.is_finished() {
                    // Either a console/plugin `stop` (a normal end) or a crash of the tick thread.
                    break if core.has_panicked() {
                        Err(anyhow::anyhow!("the game core stopped unexpectedly"))
                    } else {
                        tracing::info!("the game core has stopped");
                        Ok(())
                    };
                }
            }
        }
    };
    // Both listeners stop together; the core goes last so players receive their goodbye.
    match (frontend, bedrock) {
        (Some(java), Some(bedrock)) => { tokio::join!(java.shutdown(), bedrock.shutdown()); }
        (Some(java), None) => java.shutdown().await,
        (None, Some(bedrock)) => bedrock.shutdown().await,
        (None, None) => unreachable!("isolated mode requires Bedrock"),
    }
    stop_core(&core).await;
    tracing::info!("stopped");
    outcome
}

fn default_seed() -> i64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    // SplitMix64 finalizer to spread the timestamp across all 64 bits.
    let mut z = (nanos as u64).wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)) as i64
}

async fn shutdown_signal() -> Result<&'static str> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).context("cannot listen for SIGTERM")?;
        tokio::select! {
            res = tokio::signal::ctrl_c() => {
                res.context("cannot listen for Ctrl+C")?;
                Ok("SIGINT")
            }
            _ = sigterm.recv() => Ok("SIGTERM"),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c()
            .await
            .context("cannot listen for Ctrl+C")?;
        Ok("Ctrl+C")
    }
}

async fn stop_core(core: &composter_core::ServerHandle) {
    core.shutdown();
    let core = core.clone();
    let _ = tokio::task::spawn_blocking(move || core.wait()).await;
}

/// Forwards lines from stdin to the core as console commands. The thread ends quietly at EOF
/// (the server may run without a console) and never keeps the process alive.
fn spawn_console(core: composter_core::ServerHandle) {
    let spawned = std::thread::Builder::new()
        .name("console".to_string())
        .spawn(move || {
            let mut input = std::io::stdin().lock();
            let mut buffer = Vec::new();
            loop {
                buffer.clear();
                match input.read_until(b'\n', &mut buffer) {
                    Ok(0) => break,
                    Ok(_) => {
                        // Invalid UTF-8 becomes replacement characters instead of ending input.
                        core.console_command(String::from_utf8_lossy(&buffer).into_owned());
                    }
                    Err(error) => {
                        tracing::debug!("console input ended: {error}");
                        return;
                    }
                }
            }
            tracing::debug!("console input closed; the server keeps running");
        });
    if let Err(error) = spawned {
        tracing::warn!("no console: cannot start the input thread: {error}");
    }
}
