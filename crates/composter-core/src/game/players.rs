//! Players entering and leaving, and what is kept of them between sessions.
//!
//! Joining takes two steps because the player's stored data is read on the I/O thread:
//! [`Game::join`] checks the request, fires `PlayerLogin`, answers the frontend with its
//! channels and asks for the data; [`Game::finish_join`] runs at the start of a later tick when
//! the data is there. Because the I/O thread works its state jobs in order, a player who
//! rejoins at once reads exactly what the earlier quit wrote.

use std::collections::{BTreeMap, HashSet, VecDeque};

use composter_world::Dimension;
use composter_world::persist::{MAX_AIR_SUPPLY, MIN_AIR_SUPPLY, PlayerData};
use tokio::sync::mpsc::{self, Receiver, Sender};
use uuid::Uuid;

use super::pipeline::{Done, PlayerLoad};
use super::{EQUIPMENT_SLOTS, EntityState, Game, Player};
use crate::extension::{Event, PreLoginDecision, PreLoginResult};
use crate::session::{
    ACTIONS_CAPACITY, ClientAction, INVENTORY_SLOTS, JoinError, JoinInfo, JoinRequest, MAX_FOOD,
    MAX_HEALTH, PlayerConnection, PlayerListEntry, PlayerProfile, Position, UPDATES_CAPACITY,
    ViewUpdate,
};

pub(super) struct StructureView {
    chunk: (Dimension, i32, i32),
    starts: Vec<composter_world::StructureStartInfo>,
    current: String,
}

impl Game {
    /// Cache one chunk of piece bounds, never generate or search for a distant structure.
    /// An empty feature explicitly clears the previous feature on exit.
    pub(super) fn tick_structure_feature(&mut self, i: usize) {
        let p = &mut self.players[i];
        if !p.loaded || p.profile.edition != crate::session::Edition::Bedrock {
            return;
        }
        let (x, y, z) = (p.position.x.floor() as i32, p.position.y.floor() as i32, p.position.z.floor() as i32);
        let chunk = (self.dim, x >> 4, z >> 4);
        let first = p.structure_view.is_none();
        if p.structure_view.as_ref().is_none_or(|v| v.chunk != chunk) {
            let previous = p.structure_view.take().map_or_else(String::new, |v| v.current);
            p.structure_view = Some(StructureView {
                chunk,
                starts: super::structures::saved_starts(&self.chunks, chunk.1, chunk.2)
                    .unwrap_or_else(|| self.generator.structure_starts(chunk.1, chunk.2)),
                current: previous,
            });
        }
        let view = p.structure_view.as_mut().expect("chunk cache installed");
        let inside = |b: &[i32; 6]| b[0] <= x && x <= b[3] && b[1] <= y && y <= b[4] && b[2] <= z && z <= b[5];
        let feature = view.starts.iter()
            .find(|s| inside(&s.bounds) && s.pieces.iter().any(inside))
            .map_or("", |s| s.id.as_str());
        if first || feature != view.current {
            view.current = feature.to_owned();
            let name = view.current.clone();
            p.send(ViewUpdate::CurrentStructureFeature(name));
        }
    }
}

/// A join that waits for its player data.
pub(super) struct PendingJoin {
    token: u64,
    address: Option<std::net::IpAddr>,
    profile: PlayerProfile,
    view_distance: u8,
    actions: Receiver<ClientAction>,
    updates: Sender<ViewUpdate>,
}

impl Game {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn join(&mut self, request: JoinRequest) {
        self.join_with(request, None);
    }

    /// [`Game::join`] for a login that went through [`crate::extension::ConnectionHooks::async_pre_login`]:
    /// `pre_login` is that verdict. The extension sees it first (the legacy `PlayerPreLoginEvent`),
    /// before any other check, and a refusal ends the login.
    pub fn join_with(&mut self, request: JoinRequest, pre_login: Option<PreLoginDecision>) {
        let JoinRequest {
            profile,
            view_distance,
            address,
            reply,
        } = request;
        let uuid = profile.uuid;
        if let Some(decision) = pre_login {
            let mut event = Event::PlayerPreLogin {
                name: profile.name.clone(),
                uuid,
                address,
                decision,
            };
            self.fire(&mut event);
            if let Event::PlayerPreLogin { decision, .. } = event
                && decision.result != PreLoginResult::Allowed
            {
                let _ = reply.send(Err(JoinError::Refused(decision.message)));
                return;
            }
        }
        let taken =
            self.players.iter().any(|p| {
                p.profile.uuid == uuid || p.profile.name.eq_ignore_ascii_case(&profile.name)
            }) || self.pending_joins.iter().any(|j| {
                j.profile.uuid == uuid || j.profile.name.eq_ignore_ascii_case(&profile.name)
            });
        if taken {
            let _ = reply.send(Err(JoinError::DuplicateLogin));
            return;
        }
        if (self.players.len() + self.pending_joins.len()) as u32 >= self.config.max_players {
            let _ = reply.send(Err(JoinError::ServerFull));
            return;
        }
        if let Some(reason) = self.login_refusal(uuid, &profile.name) {
            let _ = reply.send(Err(JoinError::Refused(reason)));
            return;
        }
        if let Some(ip) = address {
            let text = ip.to_string();
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64);
            let live = |expires: &str| {
                expires == "forever"
                    || super::advancements::parse_timestamp(expires).is_none_or(|t| t > now_ms)
            };
            if let Some(e) = self
                .cmd
                .banned_ips
                .iter()
                .find(|e| e.ip.as_deref() == Some(text.as_str()) && live(&e.expires))
            {
                let mut message = "Your IP address is banned from this server.".to_owned();
                if !e.reason.is_empty() {
                    message.push_str(&format!("\nReason: {}", e.reason));
                }
                let _ = reply.send(Err(JoinError::Refused(message)));
                return;
            }
        }
        let mut event = Event::PlayerLogin {
            profile: profile.clone(),
            refuse: None,
        };
        self.fire(&mut event);
        if let Event::PlayerLogin {
            refuse: Some(message),
            ..
        } = event
        {
            let _ = reply.send(Err(JoinError::Refused(message)));
            return;
        }

        let (actions_tx, actions_rx) = mpsc::channel(ACTIONS_CAPACITY);
        let (updates_tx, updates_rx) = mpsc::channel(UPDATES_CAPACITY);
        let connection = PlayerConnection {
            actions: actions_tx,
            updates: updates_rx,
        };
        if reply.send(Ok(connection)).is_err() {
            return; // The frontend gave up waiting.
        }
        self.enter(Dimension::Overworld);
        let token = self.chunks.token();
        self.chunks.expect_result();
        self.chunks.io.load_player(uuid, token);
        self.pending_joins.push(PendingJoin {
            token,
            address,
            profile,
            view_distance,
            actions: actions_rx,
            updates: updates_tx,
        });
    }

    /// The client announced its language in the play state: a different one is a change
    /// (`PlayerLocaleChangeEvent`; the player's locale is the old one during the event).
    pub(super) fn locale_update(&mut self, i: usize, locale: String) {
        if self.players[i].locale == locale {
            return;
        }
        if self.listening() {
            let uuid = self.players[i].profile.uuid.to_string();
            self.occur("locale_change", vec![uuid, locale.clone()], &mut Vec::new());
        }
        // An extension call cannot remove players, so `i` is still the player.
        self.players[i].locale = locale;
    }

    /// The client answered a pushed resource pack (`PlayerResourcePackStatusEvent`).
    pub(super) fn resource_pack_status(
        &mut self,
        i: usize,
        pack: Uuid,
        status: crate::session::ResourcePackStatus,
    ) {
        // `ServerCommonPacketListenerImpl.handleResourcePackResponse`: declining a required
        // pack ends the connection.
        if status == crate::session::ResourcePackStatus::Declined
            && self.config.resource_pack.as_ref().is_some_and(|p| p.required)
        {
            tracing::info!(name = %self.players[i].profile.name, %pack, "disconnecting: resource pack rejected");
            self.kick_evented(i, "Server requires a custom resource pack");
            return;
        }
        if self.listening() {
            let uuid = self.players[i].profile.uuid.to_string();
            self.occur(
                "resource_pack_status",
                vec![uuid, pack.to_string()],
                &mut vec![f64::from(status.id())],
            );
        }
    }

    /// Applies what the I/O threads finished since the last call.
    pub(super) fn apply_results(&mut self) {
        for done in self.chunks.poll() {
            // World data and operators are only requested at startup, synchronously.
            if let Done::Player {
                token,
                uuid,
                result,
            } = done
            {
                self.finish_join(token, uuid, result);
            }
        }
    }

    fn finish_join(
        &mut self,
        token: u64,
        uuid: Uuid,
        result: Result<PlayerLoad, composter_world::StorageError>,
    ) {
        let Some(at) = self.pending_joins.iter().position(|j| j.token == token) else {
            return;
        };
        let pending = self.pending_joins.remove(at);
        debug_assert_eq!(pending.profile.uuid, uuid);
        if pending.updates.is_closed() {
            return; // The frontend dropped the connection while the data was read.
        }
        let (loaded, persist) = match result {
            Ok(loaded) => (loaded, true),
            Err(error) => {
                tracing::error!(%uuid, %error,
                    "cannot read player data; the player starts fresh and is not saved this session");
                (PlayerLoad::default(), false)
            }
        };
        self.add_player(pending, loaded, persist);
    }

    fn add_player(&mut self, pending: PendingJoin, loaded: PlayerLoad, persist: bool) {
        let data = loaded.data;
        let standalone_stats = loaded.stats;
        let PendingJoin {
            address,
            profile,
            view_distance,
            actions,
            updates,
            ..
        } = pending;
        // The persisted player's location is independent of the level spawn.
        // A missing plugin world falls back exactly as a fresh join does.
        if self.dim.is_custom() {
            self.enter(Dimension::Overworld);
        }
        let stored = data.as_ref().map(|d| d.dimension);
        let lost_world = stored.is_some_and(|dim| !self.has_world(dim));
        let dim = stored.filter(|&dim| self.has_world(dim))
            .unwrap_or_else(|| self.world_spawn_dimension());
        self.enter(dim);
        let entity_id = self.alloc_entity_id();
        let (spawn_dimension, spawn) = self.effective_world_spawn();
        let fresh_rotation = self.world.spawn_rotation;
        let op = self.is_op_uuid(profile.uuid);
        let mut player = Player {
            op,
            permitted_extension_commands: Default::default(),
            locale: "en_us".to_owned(),
            receive_player_chat: true,
            profile,
            entity_id,
            game_mode: self.config.default_game_mode,
            flying: self.config.default_game_mode == crate::session::GameMode::Spectator,
            position: spawn,
            rotation: fresh_rotation,
            on_ground: true,
            supporting_block: None,
            structure_view: None,
            synced: EntityState {
                position: spawn,
                rotation: fresh_rotation,
                on_ground: true,
            },
            visible: HashSet::new(),
            hidden: HashSet::new(),
            respawn: None,
            sleeping: None,
            swung_this_tick: false,
            loaded: false,
            dim,
            here: self.dim == dim,
            parked: Default::default(),
            portal_time: 0,
            portal_cooldown: 0,
            view_distance: self.effective_view_distance(view_distance),
            center: None,
            sent_chunks: HashSet::new(),
            pending_chunks: VecDeque::new(),
            view_dirty: false,
            spam: 0,
            command_spam: 0,
            inventory: std::array::from_fn(|_| None),
            bedrock_fog: Vec::new(),
            bedrock_input_locks: 0,
            bedrock_assist_granted: false,
            recipe_book: Default::default(),
            advancements: loaded.advancements,
            adv_sync: Default::default(),
            stats: Default::default(),
            ride_prev: None,
            ender: vec![None; super::ender::SLOTS],
            ender_window: None,
            cursor: None,
            craft: std::array::from_fn(|_| None),
            craft_result: None,
            slot_dirty: 0,
            window: None,
            storage_revision: 0,
            container_dirty: 0,
            held: 0,
            health: MAX_HEALTH,
            food: MAX_FOOD,
            saturation: 5.0,
            exhaustion: 0.0,
            food_tick_timer: 0,
            dead: false,
            won_game: false,
            seen_credits: false,
            health_synced: (MAX_HEALTH, MAX_FOOD, 5.0),
            air_supply: MAX_AIR_SUPPLY,
            xp: Default::default(),
            xp_dirty: false,
            score_synced: 0,
            take_xp_delay: 0,
            hold_velocity: false,
            velocity_sent_this_tick: false,
            held_velocity: Vec::new(),
            left_handed: false,
            last_level_up: self.ticks as i64,
            keep_xp: false,
            invuln_ticks: 0,
            last_hurt: 0.0,
            combat: Default::default(),
            fall_distance: 0.0,
            attack_ticks: super::health::READY_ATTACK_TICKS,
            eating: None,
            using: None,
            use_synced: None,
            spin_ticks: 0,
            spin_prev: Position {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            spin_weapon: None,
            spin_synced: false,
            shield_disabled_until: 0,
            boot_cell: None,
            boot_sig: (None, 0, 0, 0),
            soul_active: false,
            boot_sync: Default::default(),
            attrs: Default::default(),
            hunger_rates: super::hunger::DEFAULT_RATES,
            sneaking: false,
            sprinting: false,
            swimming: false,
            gliding: false,
            glide_ticks: 0,
            client_brand: None,
            pending_forms: std::collections::BTreeSet::new(),
            emote_ready: 0,
            plugin_channels: std::collections::BTreeSet::new(),
            flags_synced: Default::default(),
            api_invisible: false,
            camera: None,
            address,
            input: Default::default(),
            effects: Vec::new(),
            absorption: 0.0,
            extras_synced: (MAX_HEALTH, 0.0),
            ticks_frozen: 0,
            frozen_synced: 0,
            shoulders: Default::default(),
            freeze_age: 0,
            fire_ticks: 0,
            fire_synced: false,
            border_view: None,
            equip_synced: std::array::from_fn(|_| None),
            dig: None,
            block_actions: 0,
            drops_this_tick: 0,
            cooldowns: BTreeMap::new(),
            fishing: None,
            suggestion_requests: 0,
            corrected_this_tick: false,
            last_teleport_tick: None,
            last_action_tick: self.ticks,
            client_floating: false,
            floating_ticks: 0,
            vehicle_floating: false,
            vehicle_floating_ticks: 0,
            vehicle_floating_limit: super::server_settings::MAX_FLYING_TICKS,
            move_origin: spawn,
            known_movement: [0.0; 3],
            received_movement_this_client_tick: false,
            move_packets: 0,
            pending_syncs: Vec::new(),
            display_name: None,
            persist,
            actions,
            updates,
            closing: false,
        };
        match data {
            Some(data) => {
                apply_player_data(&mut player, &data);
                if self.config.force_game_mode {
                    player.game_mode = self.config.default_game_mode;
                    player.flying = player.game_mode == crate::session::GameMode::Spectator;
                }
                if lost_world {
                    player.position = spawn;
                    player.rotation = fresh_rotation;
                }
                player.shoulders = super::mobs::parrot::Shoulders::from_data(&data);
                // The insomnia counter is also a stat; a world copied from a vanilla server has
                // it only in `players/stats/<uuid>.json`.
                let rest = data.time_since_rest.max(
                    u32::try_from(
                        player
                            .stats
                            .get(super::stats::StatType::Custom, "time_since_rest"),
                    )
                    .unwrap_or(0),
                );
                self.mob_world
                    .time_since_rest
                    .insert(player.profile.uuid, rest);
                self.mob_world
                    .warden_trackers
                    .insert(player.profile.uuid, data.warden_spawn_tracker);
            }
            // Not the game's random source: joining must not shift the world's random sequence.
            None => {
                player.xp.seed = player.profile.uuid.as_u128() as i32;
                if !standalone_stats.is_empty() {
                    player.stats = super::stats::StatsCounter::from_data(&standalone_stats);
                    player.stats.mark_all_dirty();
                    let rest = player.stats.get(super::stats::StatType::Custom, "time_since_rest");
                    self.mob_world.time_since_rest.insert(player.profile.uuid, rest.max(0) as u32);
                }
                // Search the configured spawn level, not a fixed Overworld.
                let salt = (player.profile.uuid.as_u128() >> 3) as u64;
                player.position = self.fuzzed_world_spawn(spawn, salt);
            }
        }
        player.score_synced = player.xp.score;
        player.dead = player.health <= 0.0;
        player.health_synced = (player.health, player.food, player.saturation);
        player.synced = player.state();
        player.move_origin = player.position;
        tracing::info!(name = %player.profile.name, uuid = %player.profile.uuid, "player joining");

        let position = player.position;
        player.send(ViewUpdate::Join(JoinInfo {
            world_age: self.world.age,
            default_game_mode: self.config.default_game_mode,
            rain_level: if dim.has_weather() { self.world.weather.rain_level } else { 0.0 },
            thunder_level: if dim.has_weather() { self.world.weather.thunder_level } else { 0.0 },
            entity_id,
            difficulty: self.world.difficulty,
            hardcore: self.hardcore,
            spawn_dimension,
            spawn_rotation: self.world.spawn_rotation,
            game_mode: player.game_mode,
            flying: player.flying,
            dimension: dim.key().to_string(),
            levels: self.world_dims().iter().map(|d| d.key().to_string()).collect(),
            position,
            rotation: player.rotation,
            view_distance: player.view_distance,
            simulation_distance: self.config.simulation_distance,
            max_players: self.config.max_players,
            spawn: (
                spawn.x.floor() as i32,
                spawn.y.floor() as i32,
                spawn.z.floor() as i32,
            ),
            sea_level: self.generator.sea_level(),
            is_flat: self.generator.is_flat(),
            seed: self.world.seed,
            op: player.op,
            rules: self.world.rules.clone(),
        }));
        if player.op && self.config.op_permission_level != 4 {
            player.send(ViewUpdate::PermissionLevel(self.config.op_permission_level.min(4)));
        }
        // `ServerResourcePackConfigurationTask`: the server pack goes to every Java player (a
        // Bedrock frontend ignores it). Vanilla sends it during configuration; here it follows
        // the join.
        if let Some(pack) = &self.config.resource_pack {
            player.send(ViewUpdate::ResourcePack {
                id: pack.id,
                url: pack.url.clone(),
                hash: pack.hash.clone(),
                required: pack.required,
                prompt: pack.prompt.clone(),
            });
        }
        // With an extension the list goes out once the player is listed (the event names them).
        if !self.listening() {
            player.send(ViewUpdate::Commands(self.commands_for_player(&player)));
        }
        if let Some(board) = self.board_for_join() {
            player.send(board);
        }
        // The joiner already has the scoreboard; the boss bars it belongs to follow at the end
        // of the tick, once it is in the player list.
        self.cmd.bars_dirty = true;
        player.send(ViewUpdate::Time {
            world_age: self.world.age,
            time_of_day: self.world.time_of_day,
            clock: self.network_clock(),
        });
        if let Some(weather) = self.weather_for_join() {
            player.send(weather);
        }
        player.send(ViewUpdate::Health {
            health: player.health,
            food: player.food,
            saturation: player.saturation,
        });
        if !player.effects.is_empty() {
            for effect in player.effects.clone() {
                player.send(ViewUpdate::EffectUpdate(effect));
            }
            let max_health = super::effects::max_health_of(&player);
            player.extras_synced = (max_health, 0.0);
            player.send(ViewUpdate::HealthExtras {
                max_health,
                absorption: 0.0,
            });
        }
        if player.xp.level != 0 || player.xp.progress != 0.0 || player.xp.total != 0 {
            player.send(ViewUpdate::Experience {
                progress: player.xp.progress,
                level: player.xp.level,
                total: player.xp.total,
            });
        }
        if player.xp.score != 0 {
            player.send(ViewUpdate::Score(player.xp.score));
        }
        // Bedrock also uses the initial air update to initialise its actor
        // breathing and gravity flags. Full air still needs an explicit snapshot.
        if player.profile.edition == crate::session::Edition::Bedrock
            || player.air_supply != MAX_AIR_SUPPLY
        {
            player.send(ViewUpdate::AirSupply {
                ticks: player.air_supply,
                max_ticks: MAX_AIR_SUPPLY,
            });
        }
        if player.dead {
            let msg = format!("{} died", player.profile.name);
            player.send(ViewUpdate::Died { message: msg });
        }
        player.send(ViewUpdate::HeldSlot(player.held));
        for slot in 0..INVENTORY_SLOTS {
            if let Some(item) = player.inventory[usize::from(slot)].clone() {
                player.send(ViewUpdate::SetSlot {
                    slot: crate::session::Slot::Inventory(slot),
                    item: Some(item),
                });
            }
        }
        player.equip_synced = super::inventory::equipment(&player);
        debug_assert_eq!(player.equip_synced.len(), EQUIPMENT_SLOTS);
        player.send(ViewUpdate::Border(self.borders[dim.index()].initialize()));

        let new_entry = player.list_entry();
        let mut all: Vec<PlayerListEntry> = self.players.iter().map(Player::list_entry).collect();
        all.push(new_entry.clone());
        player.send(ViewUpdate::PlayerListAdd(all));
        player.send(ViewUpdate::EntitySkinParts {
            entity_id,
            parts: player.profile.skin_parts,
        });
        for other in &mut self.players {
            other.send(ViewUpdate::PlayerListAdd(vec![new_entry.clone()]));
        }

        let uuid = player.profile.uuid;
        let name = player.profile.name.clone();
        self.players.push(player);
        let i = self.players.len() - 1;
        if self.listening() {
            self.send_command_tree(i);
        }
        self.resend_player_attributes(i);
        self.send_world_state(i);
        self.send_initial_recipe_book(i);
        if self.players[i].profile.edition == crate::session::Edition::Bedrock
            && !self.players[i].bedrock_fog.is_empty()
        {
            self.send_fog_stack(i);
        }
        self.update_view_if_dirty_force(i);
        self.publish_count();
        let mut event = Event::PlayerJoin {
            player: uuid,
            message: Some(format!("{name} joined the game")),
        };
        self.fire(&mut event);
        if let Event::PlayerJoin {
            message: Some(message),
            ..
        } = event
        {
            self.broadcast(ViewUpdate::SystemMessage(message));
        }
    }

    /// Removes closing players; the notifications may close further players, hence the loop.
    /// Each removal fires `PlayerQuit` first, while the player is still listed.
    pub(super) fn reap(&mut self) {
        while let Some(i) = self.players.iter().position(|p| p.closing) {
            let dim = self.players[i].dim;
            self.enter(dim);
            // The window closes first (`ContainerClose`, like Bukkit's close on disconnect).
            if self.players[i].window.is_some() {
                self.close_window(i);
            }
            let message = self.fire_quit(i);
            // The extension may have changed the player list order only by adding nothing, but
            // be safe: find the player again.
            let uuid = self.players[i].profile.uuid;
            let i = self.player_index(uuid).unwrap_or(i);
            self.stop_sleeping(i, false);
            self.return_transient_items(i);
            self.flush_slots(i);
            self.clear_dig_overlay(i);
            // `PlayerList.remove`.
            self.award_custom(i, "leave_game", 1);
            self.save_player(i);
            let gone = self.players.remove(i);
            for pos in gone.sent_chunks.iter().chain(gone.pending_chunks.iter()) {
                self.chunks.release(*pos);
            }
            tracing::info!(name = %gone.profile.name, "player left");
            self.publish_count();
            for p in &mut self.players {
                if p.visible.remove(&gone.entity_id) {
                    p.send(ViewUpdate::EntityDespawn(vec![gone.entity_id]));
                }
            }
            self.broadcast(ViewUpdate::PlayerListRemove(vec![gone.profile.uuid]));
            if let Some(message) = message {
                self.broadcast(ViewUpdate::SystemMessage(message));
            }
        }
    }

    /// Fires `PlayerQuit` for player `i`; returns the (possibly changed) quit message.
    fn fire_quit(&mut self, i: usize) -> Option<String> {
        let p = &self.players[i];
        let mut event = Event::PlayerQuit {
            player: p.profile.uuid,
            message: Some(format!("{} left the game", p.profile.name)),
        };
        self.fire(&mut event);
        match event {
            Event::PlayerQuit { message, .. } => message,
            _ => None,
        }
    }

    /// Queues the write of player `i`'s data, unless its stored data was unreadable.
    pub(super) fn save_player(&mut self, i: usize) {
        self.sync_ender_from_window(i);
        let p = &self.players[i];
        if !p.persist {
            return;
        }
        let mut data = player_data(p);
        let uuid = p.profile.uuid;
        data.time_since_rest = self
            .mob_world
            .time_since_rest
            .get(&uuid)
            .copied()
            .unwrap_or(0);
        if let Some(rest) = self.mob_world.time_since_rest.get(&uuid) {
            let rest = i32::try_from(*rest).unwrap_or(i32::MAX);
            data.stats
                .entry("minecraft:custom".to_owned())
                .or_default()
                .insert("minecraft:time_since_rest".to_owned(), rest);
        }
        data.warden_spawn_tracker = self
            .mob_world
            .warden_trackers
            .get(&uuid)
            .copied()
            .unwrap_or_default();
        self.overworld_cache().io.save_player(uuid, data);
    }
}

pub(super) fn player_data(p: &Player) -> PlayerData {
    PlayerData {
        dimension: p.dim,
        position: p.position,
        rotation: p.rotation,
        game_mode: p.game_mode,
        flying: p.flying,
        health: p.health,
        air_supply: p.air_supply,
        ticks_frozen: p.ticks_frozen,
        experience: p.xp,
        effects: p.effects.clone(),
        respawn: p.respawn,
        time_since_rest: 0,
        seen_credits: p.seen_credits,
        warden_spawn_tracker: Default::default(),
        shoulder_entities: p.shoulders.parrots.clone(),
        attributes: p.attrs.to_records(),
        food: p.food,
        saturation: p.saturation,
        held_slot: p.held,
        recipe_book: p.recipe_book.clone(),
        bedrock_fog: p.bedrock_fog.clone(),
        advancements: p.advancements.clone(),
        stats: p.stats.to_data(),
        ender_items: p
            .ender
            .iter()
            .enumerate()
            .filter_map(|(slot, s)| s.clone().map(|s| (slot as u8, s)))
            .collect(),
        inventory: p
            .inventory
            .iter()
            .enumerate()
            .filter_map(|(slot, s)| s.clone().map(|s| (slot as u8, s)))
            .collect(),
    }
}

fn finite_position(p: Position) -> bool {
    p.x.is_finite() && p.y.is_finite() && p.z.is_finite()
}

/// Copies stored data into a fresh player, distrusting every field.
fn apply_player_data(p: &mut Player, data: &PlayerData) {
    p.attrs = super::attributes::PlayerAttrs::from_records(&data.attributes);
    p.seen_credits = data.seen_credits;
    p.recipe_book.clone_from(&data.recipe_book);
    p.bedrock_fog.clone_from(&data.bedrock_fog);
    p.advancements.clone_from(&data.advancements);
    p.stats = super::stats::StatsCounter::from_data(&data.stats);
    // `PlayerList.placeNewPlayer`: the client is sent every stat it asks for.
    p.stats.mark_all_dirty();
    for (slot, stack) in &data.ender_items {
        if usize::from(*slot) < super::ender::SLOTS
            && p.ender[usize::from(*slot)].is_none()
            && let Some(stack) = super::inventory::sanitize_stack(stack)
        {
            p.ender[usize::from(*slot)] = Some(stack);
        }
    }
    p.respawn = data.respawn.map(|mut r| {
        r.yaw = r.yaw.clamp(-180.0, 180.0);
        r.pitch = r.pitch.clamp(-90.0, 90.0);
        r
    });
    if finite_position(data.position) {
        p.position = super::clamp_position(data.position);
    }
    if data.rotation.yaw.is_finite() && data.rotation.pitch.is_finite() {
        p.rotation = data.rotation;
    }
    p.game_mode = data.game_mode;
    p.flying = match data.game_mode {
        crate::session::GameMode::Spectator => true,
        crate::session::GameMode::Creative => data.flying,
        _ => false,
    };
    p.effects = super::effects::sanitize_effects(&data.effects);
    if data.health.is_finite() && data.health >= 0.0 {
        p.health = data.health.min(super::effects::max_health_of(p));
    }
    p.air_supply = data.air_supply.clamp(MIN_AIR_SUPPLY, MAX_AIR_SUPPLY);
    p.ticks_frozen = data.ticks_frozen.max(0);
    p.xp = sanitize_experience(data.experience);
    p.food = data.food.min(MAX_FOOD);
    if data.saturation.is_finite() {
        p.saturation = data.saturation.clamp(0.0, f32::from(MAX_FOOD));
    }
    if data.held_slot < crate::session::HOTBAR_SLOTS {
        p.held = data.held_slot;
    }
    for (slot, stack) in &data.inventory {
        if *slot >= INVENTORY_SLOTS || p.inventory[usize::from(*slot)].is_some() {
            continue;
        }
        if let Some(stack) = super::inventory::sanitize_stack(stack) {
            p.inventory[usize::from(*slot)] = Some(stack);
        }
    }
}

/// Experience read from storage: levels and points are never negative and the bar stays
/// inside `0.0..1.0`.
fn sanitize_experience(data: composter_world::persist::Experience) -> composter_world::persist::Experience {
    composter_world::persist::Experience {
        level: data.level.max(0),
        progress: if data.progress.is_finite() {
            data.progress.clamp(0.0, 1.0 - f32::EPSILON)
        } else {
            0.0
        },
        total: data.total.max(0),
        seed: data.seed,
        score: data.score.max(0),
    }
}
