use crate::session::{GameMode, Position};

/// The server resource pack of `server.properties` (`resource-pack`, `resource-pack-id`,
/// `resource-pack-sha1`, `require-resource-pack`, `resource-pack-prompt`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerResourcePack {
    pub id: uuid::Uuid,
    pub url: String,
    /// Lowercase SHA-1 hex, or empty.
    pub hash: String,
    /// A client that declines the pack is disconnected.
    pub required: bool,
    pub prompt: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub max_players: u32,
    /// Upper bound for the per-player view distance, in chunks.
    pub max_view_distance: u8,
    pub simulation_distance: u8,
    pub default_game_mode: GameMode,
    /// Override a returning player's saved game mode at login.
    pub force_game_mode: bool,
    /// Absolute horizontal world border limit.
    pub max_world_size: i32,
    /// Where players enter the world (feet position); the world spawn block is its floor.
    pub spawn: Position,
    /// Dimension key sent to clients.
    pub dimension: String,
    /// Ticks between saves of changed chunks; 0 disables the periodic save (chunks are still
    /// saved when evicted and at shutdown).
    pub autosave_ticks: u32,
    /// World seed. Overridden by the stored world data when there is some. It also seeds the
    /// game's own random number generator (drops, item physics), so a run is reproducible.
    pub seed: i64,
    /// Threads that generate and light chunks. At least 1; the default is
    /// `min(4, available_parallelism)`. (Storage reads and writes always share one more,
    /// dedicated thread.)
    pub worker_threads: usize,
    /// Game rule `tnt_explodes`: primed TNT explodes and TNT can be primed.
    pub tnt_explodes: bool,
    /// Game rule `mob_griefing`: a creeper's explosion destroys blocks.
    pub mob_griefing: bool,
    /// Natural mob spawning and despawning (`doMobSpawning`). Off by default so embedding
    /// code and tests stay deterministic; the server binary enables it from `server.toml`.
    pub mob_spawning: bool,
    /// Game rule `players_sleeping_percentage`: the share of players (in percent) that must be
    /// in bed to skip the night. Above 100 the night can never be skipped.
    pub players_sleeping_percentage: u32,
    /// Game rule `spawn_radius` (`respawn_radius`): a player joining for the first time spawns on a
    /// random suitable column within this many blocks of the world spawn. 0 (the default of
    /// the core, so embedders and tests are deterministic) puts the player on the spawn itself;
    /// the server binary uses the vanilla 10.
    pub spawn_radius: u32,
    /// Dedicated server spawn protection radius; non-positive disables protection.
    pub spawn_protection: i32,
    /// `hardcore`: the join packet says so, the difficulty is hard, and a respawn lands in
    /// spectator mode.
    pub hardcore: bool,
    /// `allow-flight`: survival players are not kicked for floating.
    pub allow_flight: bool,
    /// `white-list`: the whitelist is on from the start.
    pub white_list: bool,
    /// `enforce-whitelist`: players who are not listed are kicked when the whitelist is turned
    /// on, reloaded or shrunk.
    pub enforce_whitelist: bool,
    /// `player-idle-timeout`: minutes without activity before a kick; 0 never.
    pub player_idle_timeout: i32,
    /// `entity-broadcast-range-percentage` (10..=1000): scales how far entities are tracked.
    pub entity_broadcast_range_percentage: u32,
    /// `pause-when-empty-seconds`: with no players for this long the world stops ticking;
    /// a non-positive value never pauses.
    pub pause_when_empty_seconds: i32,
    /// `resource-pack` and friends: the pack pushed to every Java player on join.
    pub resource_pack: Option<ServerResourcePack>,
    /// `difficulty`, applied at start (`hardcore` forces hard). `None` keeps the world's own.
    pub difficulty: Option<composter_world::Difficulty>,
    /// `op-permission-level` (0..=4): the permission level every operator has.
    pub op_permission_level: u8,
    /// `function-permission-level` (1..=4): the permission level data pack functions run with.
    pub function_permission_level: u8,
    /// `initial-enabled-packs` / `initial-disabled-packs`: the data pack selection of a world
    /// that has none saved yet.
    pub initial_enabled_packs: Vec<String>,
    pub initial_disabled_packs: Vec<String>,
    /// `broadcast-console-to-ops` / `broadcast-rcon-to-ops`: console and remote console command
    /// feedback is shown to the operators.
    pub broadcast_console_to_ops: bool,
    pub broadcast_rcon_to_ops: bool,
    /// `max-chained-neighbor-updates`: the limit of chained shape updates; negative never limits.
    pub max_chained_neighbor_updates: i32,
    /// `chat-spam-threshold-seconds` / `command-spam-threshold-seconds`: a non-operator who sends more
    /// than this much chat (or commands) at 1 second per message is kicked; 0 or less turns it off.
    pub chat_spam_threshold_seconds: i32,
    pub command_spam_threshold_seconds: i32,
    /// The world's `datapacks/` directory; the data pack functions and tags are read from it.
    pub datapack_dir: Option<std::path::PathBuf>,
    /// Java clients get chat as `player_chat` / `disguised_chat` packets (unsigned: the server holds no
    /// chat keys, so the messages carry no signature) instead of plain system messages.
    pub java_chat_packets: bool,
}

impl Default for CoreConfig {
    fn default() -> Self {
        Self {
            max_players: 20,
            max_view_distance: 10,
            simulation_distance: 10,
            default_game_mode: GameMode::Survival,
            force_game_mode: false,
            max_world_size: 29_999_984,
            // Standing on the grass layer (y = -61) of the flat world.
            spawn: Position {
                x: 0.5,
                y: -60.0,
                z: 0.5,
            },
            dimension: "minecraft:overworld".to_string(),
            autosave_ticks: 6000,
            seed: 0,
            worker_threads: std::thread::available_parallelism()
                .map_or(1, std::num::NonZeroUsize::get)
                .clamp(1, 4),
            tnt_explodes: true,
            mob_griefing: true,
            mob_spawning: false,
            players_sleeping_percentage: 100,
            spawn_radius: 0,
            spawn_protection: 16,
            hardcore: false,
            allow_flight: false,
            white_list: false,
            enforce_whitelist: false,
            player_idle_timeout: 0,
            entity_broadcast_range_percentage: 100,
            pause_when_empty_seconds: 0,
            difficulty: None,
            resource_pack: None,
            op_permission_level: 4,
            function_permission_level: 2,
            initial_enabled_packs: vec!["vanilla".to_string()],
            initial_disabled_packs: Vec::new(),
            broadcast_console_to_ops: true,
            broadcast_rcon_to_ops: true,
            max_chained_neighbor_updates: 1_000_000,
            chat_spam_threshold_seconds: 10,
            command_spam_threshold_seconds: 10,
            datapack_dir: None,
            java_chat_packets: false,
        }
    }
}
