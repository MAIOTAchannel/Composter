//! Decides whether the plugin host can run and builds it. Plugins are optional: whatever is
//! missing, the server starts without them and says why, once.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use composter_bukkit::{BukkitConfig, BukkitError, BukkitExtension};
use composter_core::ServerHandle;
use composter_core::extension::Extension;

use crate::config::PluginSettings;

/// The Java home to try, in order: the setting, then `JAVA_HOME`. Empty values are skipped.
fn java_home_candidates(setting: &str, environment: Option<String>) -> Vec<PathBuf> {
    [Some(setting.to_string()), environment]
        .into_iter()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .map(|s| PathBuf::from(s.trim()))
        .collect()
}

/// Why plugins cannot run, or the checked configuration.
fn resolve(settings: &PluginSettings, environment: Option<String>) -> Result<BukkitConfig, String> {
    let candidates = java_home_candidates(&settings.java_home, environment);
    if candidates.is_empty() {
        return Err(
            "no Java: set java_home in server.toml or the JAVA_HOME environment variable \
                    to a JDK/JRE 25"
                .to_string(),
        );
    }
    let mut first_error: Option<BukkitError> = None;
    for java_home in candidates {
        let config = BukkitConfig::new(
            java_home,
            &settings.bridge_jar,
            &settings.libs_dir,
            &settings.plugins_dir,
        );
        match config.validate() {
            Ok(()) => return Ok(config),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    Err(first_error.map(|e| e.to_string()).unwrap_or_default())
}

/// System properties that tell the bridge what the core cannot: the listen address, the message of
/// the day, the authentication mode and the kind of world (`mcs.server.*`).
pub fn server_facts(config: &crate::config::ServerConfig) -> Vec<String> {
    use crate::config::WorldGeneratorSetting;
    let world_type = match config.world.generator {
        WorldGeneratorSetting::Flat => "FLAT",
        WorldGeneratorSetting::Normal => "NORMAL",
    };
    vec![
        format!("-Dmcs.server.ip={}", config.bind.ip()),
        format!("-Dmcs.server.port={}", config.bind.port()),
        format!("-Dmcs.server.motd={}", config.motd),
        format!("-Dmcs.server.online-mode={}", config.online_mode),
        format!("-Dmcs.server.world-type={world_type}"),
    ]
}

/// The plugin host, ready to be handed to the core.
pub struct Plugins {
    pub extension: Box<dyn Extension>,
    /// Must be [`ExitLink::attach`]ed to the core once it is running.
    pub exit: ExitLink,
}

/// Connects the JVM's shutdown hook to the server: when a plugin calls `System.exit`, the hook
/// asks the core to stop (which saves the world) and waits for it. The core does not exist yet
/// when the extension is built, hence the late [`attach`](Self::attach).
///
/// Limits: if the plugin calls `System.exit` on the tick thread itself, that thread is stuck
/// inside the JVM and cannot save, so the hook times out (15 s) and the process ends without
/// saving. `Runtime.halt` runs no hooks at all.
#[derive(Clone, Default)]
pub struct ExitLink(Arc<OnceLock<ServerHandle>>);

/// How often the exit hook looks whether the tick thread has finished.
const FINISH_POLL: Duration = Duration::from_millis(20);

impl ExitLink {
    pub fn attach(&self, core: &ServerHandle) {
        let _ = self.0.set(core.clone());
    }

    /// The `on_jvm_exit` callback: stop the core and block until its tick thread has finished.
    pub fn callback(&self) -> Arc<dyn Fn() + Send + Sync> {
        let link = self.clone();
        Arc::new(move || link.stop_and_wait())
    }

    fn stop_and_wait(&self) {
        let Some(core) = self.0.get() else {
            tracing::warn!("the JVM is exiting before the server core was attached");
            return;
        };
        core.shutdown();
        // `wait` joins the tick thread for its first caller only; anyone else (the normal
        // shutdown path may be running too) returns at once, so also watch the finished flag.
        core.wait();
        while !core.is_finished() {
            std::thread::sleep(FINISH_POLL);
        }
    }
}

/// The plugin host for the core, or `None` (after logging the reason) when plugins are
/// disabled or unavailable. Never an error: a server without plugins is a working server.
#[allow(dead_code)] // The binary uses `build_with`; the integration tests build without server facts.
pub fn build(settings: &PluginSettings) -> Option<Plugins> {
    build_with(settings, Vec::new())
}

/// Like [`build`], with extra JVM options (the server's facts for `Bukkit.getServer()`, see
/// [`server_facts`]).
pub fn build_with(settings: &PluginSettings, jvm_args: Vec<String>) -> Option<Plugins> {
    if !settings.enabled {
        tracing::info!("plugins are disabled in server.toml");
        return None;
    }
    match resolve(settings, std::env::var("JAVA_HOME").ok()) {
        Ok(mut config) => {
            if let Err(error) = std::fs::create_dir_all(&config.plugins_dir) {
                tracing::warn!(
                    "plugins are not available: cannot create {}: {error}",
                    config.plugins_dir.display()
                );
                return None;
            }
            let exit = ExitLink::default();
            config.on_jvm_exit = Some(exit.callback());
            config.extra_jvm_args.extend(jvm_args);
            Some(Plugins {
                extension: Box::new(BukkitExtension::new(config)),
                exit,
            })
        }
        Err(reason) => {
            tracing::warn!("running without plugins: {reason}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_wins_over_the_environment_and_blanks_are_skipped() {
        assert_eq!(
            java_home_candidates("/a", Some("/b".into())),
            vec![PathBuf::from("/a"), PathBuf::from("/b")]
        );
        assert_eq!(
            java_home_candidates("", Some("/b".into())),
            vec![PathBuf::from("/b")]
        );
        assert_eq!(
            java_home_candidates("  ", Some(String::new())),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn unusable_setups_are_reported_not_fatal() {
        let settings = PluginSettings::default();
        let error = resolve(&settings, None).unwrap_err();
        assert!(error.contains("JAVA_HOME"), "{error}");
        let error = resolve(&settings, Some("no/such/jdk".into())).unwrap_err();
        assert!(error.contains("Java runtime library not found"), "{error}");
        let disabled = PluginSettings {
            enabled: false,
            ..PluginSettings::default()
        };
        assert!(build(&disabled).is_none());
    }

    fn idle_core() -> ServerHandle {
        composter_core::Server::spawn(
            composter_core::CoreConfig::default(),
            std::sync::Arc::new(composter_world::FlatGenerator),
        )
    }

    #[test]
    fn the_exit_callback_stops_the_core_and_waits_for_it() {
        let core = idle_core();
        let link = ExitLink::default();
        link.attach(&core);
        let callback = link.callback();
        assert!(!core.is_finished());
        // The hook runs on a Java thread, never on the tick thread.
        std::thread::spawn(move || callback()).join().unwrap();
        assert!(
            core.is_finished(),
            "the callback returned before the core stopped"
        );
        // A second call (already stopped) returns at once.
        link.callback()();
    }

    #[test]
    fn the_exit_callback_does_not_hang_when_the_normal_shutdown_races_it() {
        let core = idle_core();
        let link = ExitLink::default();
        link.attach(&core);
        let normal = core.clone();
        // The normal shutdown path takes the join handle first.
        let racer = std::thread::spawn(move || {
            normal.shutdown();
            normal.wait();
        });
        link.callback()();
        racer.join().unwrap();
        assert!(core.is_finished());
    }

    #[test]
    fn the_exit_callback_before_the_core_exists_is_a_no_op() {
        ExitLink::default().callback()();
    }
}
