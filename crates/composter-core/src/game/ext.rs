//! The extension plumbing of the game: calling the extension safely, the [`CoreApi`]
//! implementation it calls back into, and console commands.
//!
//! Re-entrancy is handled by construction: while the extension runs it has been taken out of
//! the game (`Option::take`), so anything it does through [`CoreApi`] finds no extension to
//! notify and fires no events. Game state is always consistent at a call because calls are only
//! made between two complete steps of the core.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};

use composter_world::{BlockPos, BlockState, Difficulty, HeightmapKind};
use uuid::Uuid;

use composter_world::Dimension;

use super::{Game, Player, clamp_position};
use crate::extension::{
    CommandSource, ContainerId, CoreApi, EffectInfo, EntityRef, EntitySnapshot, Event, Extension,
    ItemState, PlayerSnapshot, PlayerStatus, ServerSettings, StatusChange, WorldEntity,
};
use crate::session::{
    CommandInfo, EntityKind, Face, GameMode, INVENTORY_SLOTS, ItemStack, Position, Rotation,
    Sidebar, Slot, Velocity, ViewUpdate,
};

/// Longest console line accepted, in characters.
const MAX_CONSOLE_CHARS: usize = 4096;
/// The sidebar shows at most this many lines.
const MAX_SIDEBAR_LINES: usize = 15;
/// Sounds reach this far at volume 1 (vanilla: 16 blocks, scaled by the volume above 1).
const SOUND_RANGE: f64 = 16.0;

fn panic_text(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(no message)")
}

fn snapshot(p: &Player) -> PlayerSnapshot {
    PlayerSnapshot {
        profile: p.profile.clone(),
        entity_id: p.entity_id,
        position: p.position,
        rotation: p.rotation,
        on_ground: p.on_ground,
        game_mode: p.game_mode,
        health: p.health,
        food: p.food,
        saturation: p.saturation,
        dead: p.dead,
        sneaking: p.sneaking,
        sprinting: p.sprinting,
        held_slot: p.held,
        op: p.op,
    }
}

fn finite3(x: f64, y: f64, z: f64) -> bool {
    x.is_finite() && y.is_finite() && z.is_finite()
}

impl Game {
    /// SetWorldSpawnCommand uses the execution level, which may differ from the
    /// active chunk cache during an execute-in chain.
    pub(super) fn set_world_spawn_in(
        &mut self,
        dimension: Dimension,
        position: Position,
        rotation: Rotation,
    ) -> bool {
        if !finite3(position.x, position.y, position.z)
            || !rotation.yaw.is_finite()
            || !rotation.pitch.is_finite()
        {
            return false;
        }
        let position = clamp_position(position);
        if self.world.spawn == position
            && self.world.spawn_dimension == dimension.key()
            && self.world.spawn_rotation == rotation
        {
            return true;
        }
        self.world.spawn = position;
        self.world.spawn_dimension = dimension.key().to_owned();
        self.world.spawn_rotation = rotation;
        // MinecraftServer.setRespawnData broadcasts the requested point.
        // Join and respawn use the border-adjusted effective point instead.
        let pos = BlockPos::new(
            position.x.floor() as i32,
            position.y.floor() as i32,
            position.z.floor() as i32,
        );
        for player in &mut self.players {
            if player.dim == self.dim || (!player.dim.is_custom() && !self.dim.is_custom()) {
                player.send(ViewUpdate::SpawnPosition { dimension, pos, rotation });
            }
        }
        true
    }

    pub fn set_extension(&mut self, extension: Option<Box<dyn Extension>>) {
        self.extension = extension;
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown_requested
    }

    /// Runs `call` with the extension taken out of the game. A panic is caught, logged, and
    /// disables the extension for good: its state is unknown after an unwind.
    fn with_extension(&mut self, what: &str, call: impl FnOnce(&mut dyn Extension, &mut Game)) {
        let Some(mut extension) = self.extension.take() else {
            return;
        };
        self.in_extension = true;
        let result = catch_unwind(AssertUnwindSafe(|| call(extension.as_mut(), self)));
        self.in_extension = false;
        match result {
            Ok(()) => self.extension = Some(extension),
            Err(payload) => {
                tracing::error!(
                    "the extension panicked in {what} ({}); it is disabled from now on",
                    panic_text(payload.as_ref())
                );
                // Dropping a broken extension may panic again.
                let _ = catch_unwind(AssertUnwindSafe(move || drop(extension)));
            }
        }
        // Command lists the extension changed during the call are sent now, through the event.
        self.flush_command_resends();
    }

    pub fn start_extension(&mut self) {
        self.with_extension("on_start", |e, game| {
            e.on_start(game);
            if let Some(hooks) = e.structure_hooks() {
                game.generator.install_structure_hooks(game.dim, hooks.clone());
                for (index, slot) in game.slots.iter().enumerate() {
                    if let (Some(slot), Some(dim)) = (slot, Dimension::from_index(index)) {
                        slot.generator.install_structure_hooks(dim, hooks.clone());
                    }
                }
                game.worlds.structure_hooks = Some(hooks);
            }
        });
    }

    pub(super) fn tick_extension(&mut self) {
        self.with_extension("on_tick", |e, game| e.on_tick(game));
    }

    pub(super) fn shutdown_extension(&mut self) {
        self.with_extension("on_shutdown", |e, game| e.on_shutdown(game));
    }

    /// Delivers `event`; the extension's changes are left in it. Does nothing while an
    /// extension call is already running, or without an extension.
    pub(super) fn fire(&mut self, event: &mut Event) {
        self.with_extension("on_event", |e, game| e.on_event(game, event));
    }

    /// Whether an extension is attached (callers on hot paths skip building an occurrence otherwise).
    pub(super) fn listening(&self) -> bool {
        self.extension.is_some()
    }

    /// Whether the extension asks for the hot event `bit` ([`crate::extension::interest`]).
    pub(super) fn wants(&self, bit: u32) -> bool {
        self.extension
            .as_ref()
            .is_some_and(|extension| extension.interest() & bit != 0)
    }

    /// Announces a gameplay occurrence (see [`Event::Occurrence`]); `nums` holds the extension's changes
    /// afterwards. Returns whether the extension cancelled it.
    pub(super) fn occur(&mut self, kind: &'static str, strs: Vec<String>, nums: &mut Vec<f64>) -> bool {
        self.occur_stacks(kind, strs, nums, &mut Vec::new())
    }

    /// [`Game::occur`] with item stacks the extension may replace.
    pub(super) fn occur_stacks(
        &mut self,
        kind: &'static str,
        strs: Vec<String>,
        nums: &mut Vec<f64>,
        stacks: &mut Vec<Option<ItemStack>>,
    ) -> bool {
        let mut event = Event::Occurrence {
            kind,
            strs,
            nums: std::mem::take(nums),
            stacks: std::mem::take(stacks),
            cancelled: false,
        };
        self.fire(&mut event);
        let Event::Occurrence {
            nums: changed,
            stacks: changed_stacks,
            cancelled,
            ..
        } = event
        else {
            return false;
        };
        *nums = changed;
        *stacks = changed_stacks;
        cancelled
    }

    /// A line typed into the server console (with or without a leading slash).
    pub fn console_command(&mut self, line: &str) {
        let line = line.trim();
        let line = line.strip_prefix('/').unwrap_or(line).trim_start();
        if line.is_empty() {
            return;
        }
        if line.chars().count() > MAX_CONSOLE_CHARS {
            tracing::warn!("dropping over-long console command");
            return;
        }
        // Console only (not a vanilla command): sends a Java client through the configuration
        // state again (`start_configuration`), e.g. after the pack or link settings changed.
        if let Some(name) = line.strip_prefix("reconfigure ") {
            let name = name.trim();
            if let Some(player) = self.players.iter_mut().find(|p| p.profile.name == name) {
                player.send(ViewUpdate::Reconfigure);
            }
            return;
        }
        let mut event = Event::Command {
            source: CommandSource::Console,
            line: line.to_string(),
            handled: false,
        };
        self.fire(&mut event);
        if matches!(event, Event::Command { handled: true, .. }) {
            return;
        }
        self.run_core_command(CommandSource::Console, line);
    }

    /// A command line from a remote console (RCON) connection: it runs like a console command, and what the
    /// server writes to the console meanwhile is returned (`RemoteServerCommandEvent` first, when somebody
    /// listens).
    pub fn rcon_command(&mut self, line: &str) -> String {
        let line = line.trim();
        let line = line.strip_prefix('/').unwrap_or(line).trim_start();
        self.rcon_capture = Some(String::new());
        if !line.is_empty() && line.chars().count() <= MAX_CONSOLE_CHARS {
            // The extension answers true when it handled the command (the event was cancelled or a plugin
            // command ran).
            let handled = self.listening()
                && self.occur("remote_command", vec![line.to_owned()], &mut Vec::new());
            if !handled {
                self.run_core_command(CommandSource::Console, line);
            }
        }
        self.rcon_capture.take().unwrap_or_default()
    }

    pub(super) fn save_all_now(&mut self, include_ops: bool) {
        self.fire_world_save();
        for i in 0..self.players.len() {
            self.save_player(i);
        }
        self.save_world_data();
        self.save_custom_levels();
        if include_ops && self.ops_persist {
            let ops = self.ops.clone();
            self.overworld_cache().io.save_ops(ops);
        }
        self.snapshot_entities();
        self.chunks.save_all_blocking();
    }

    /// Disconnects a player on the core's behalf after the kick event (a plugin may
    /// rewrite the reason or keep the player). False when it was cancelled.
    pub(super) fn kick_evented(&mut self, i: usize, reason: &str) -> bool {
        let uuid = self.players[i].profile.uuid;
        let mut event = Event::PlayerKick {
            player: uuid,
            reason: reason.to_owned(),
            cancelled: false,
        };
        self.fire(&mut event);
        let Event::PlayerKick { reason, cancelled, .. } = event else {
            return false;
        };
        match self.player_index(uuid) {
            Some(i) if !cancelled => {
                self.players[i].kick(&reason);
                true
            }
            _ => false,
        }
    }

    /// Fires the world save event for every dimension.
    pub(super) fn fire_world_save(&mut self) {
        for dimension in self.world_dims() {
            self.fire(&mut Event::WorldSave { dimension });
        }
    }

    pub(super) fn apply_default_game_mode(&mut self, game_mode: GameMode) {
        if self.config.default_game_mode == game_mode {
            return;
        }
        self.config.default_game_mode = game_mode;
        for p in &mut self.players {
            if !p.closing && p.profile.edition == crate::session::Edition::Bedrock {
                p.send(ViewUpdate::BedrockFeedback(
                    crate::session::BedrockFeedback::DefaultGameMode(game_mode),
                ));
            }
        }
    }

    pub(super) fn apply_game_mode(&mut self, i: usize, game_mode: GameMode) {
        let p = &mut self.players[i];
        let was = p.game_mode;
        p.game_mode = game_mode;
        p.flying = match game_mode {
            GameMode::Spectator => true,
            GameMode::Creative => p.flying,
            _ => false,
        };
        p.boot_cell = None;
        if (game_mode == GameMode::Spectator) != (was == GameMode::Spectator) {
            p.view_dirty = true;
        }
        p.send(ViewUpdate::GameMode(game_mode, p.flying));
        let update = ViewUpdate::PlayerListUpdate {
            uuid: p.profile.uuid,
            game_mode,
            display_name: p.display_name.clone(),
        };
        if game_mode != GameMode::Survival {
            self.clear_dig_overlay(i);
        }
        self.broadcast(update);
        if self.players[i].flying {
            self.players[i].fall_distance = 0.0;
        }
        if game_mode == GameMode::Spectator {
            self.players[i].eating = None;
        }
        if game_mode == GameMode::Spectator && was != GameMode::Spectator {
            self.remove_shoulder_entities(i);
            self.close_window(i);
        }
    }

    fn entity_snapshot(item: &super::items::ItemEntity) -> EntitySnapshot {
        EntitySnapshot {
            entity_id: item.id,
            uuid: item.uuid,
            kind: EntityKind::Item {
                stack: item.stack.clone(),
            },
            position: item.position,
            velocity: item.velocity,
            age: item.ticks,
        }
    }
}

impl CoreApi for Game {
    // ---- server ----

    fn console_message(&mut self, text: &str) {
        if let Some(output) = &mut self.rcon_capture {
            if !output.is_empty() {
                output.push('\n');
            }
            output.push_str(text);
        }
        tracing::info!(target: "console", "{text}");
    }

    fn max_players(&self) -> u32 {
        self.config.max_players
    }

    fn current_tick(&self) -> u64 {
        self.ticks
    }

    fn request_shutdown(&mut self) {
        self.shutdown_requested = true;
    }

    fn save_all(&mut self) {
        self.save_all_now(false);
    }

    fn set_commands(&mut self, commands: Vec<CommandInfo>) {
        self.extension_commands = commands;
        for i in 0..self.players.len() {
            self.send_command_tree(i);
        }
    }

    fn set_command_permissions(&mut self, player: Uuid, allowed: Vec<String>) {
        let Some(i) = self.player_index(player) else {
            return;
        };
        let allowed = allowed.into_iter().collect();
        if self.players[i].permitted_extension_commands != allowed {
            self.players[i].permitted_extension_commands = allowed;
            self.send_command_tree(i);
        }
    }

    fn is_op(&self, player: Uuid) -> bool {
        self.is_op_uuid(player)
    }

    fn send_plugin_message(&mut self, player: Uuid, channel: &str, data: &[u8]) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        if data.len() > super::plugin_messages::MAX_PAYLOAD
            || !self.players[i].plugin_channels.contains(channel)
        {
            return false;
        }
        self.players[i].send(ViewUpdate::PluginMessage {
            channel: channel.to_string(),
            data: data.to_vec(),
        });
        true
    }

    fn send_form(&mut self, player: Uuid, json: &str) -> Option<u32> {
        let i = self.player_index(player)?;
        self.open_form(i, json)
    }

    fn send_toast(&mut self, player: Uuid, title: &str, content: &str) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        if self.players[i].profile.edition != crate::session::Edition::Bedrock {
            return false;
        }
        self.players[i].send(ViewUpdate::Toast {
            title: title.to_string(),
            content: content.to_string(),
        });
        true
    }

    fn override_mob_display(
        &mut self,
        player: Uuid,
        entity_id: i32,
        change: crate::session::MobDisplayOverride,
    ) -> bool {
        use crate::session::{Edition, MobDisplayOverride as Display};
        let Some(i) = self.player_index(player) else { return false };
        let viewer = &mut self.players[i];
        if viewer.profile.edition != Edition::Bedrock || !viewer.visible.contains(&entity_id) {
            return false;
        }
        let Some(mob) = self.mobs.get(&entity_id) else { return false };
        if !matches!(
            (mob.name(), change),
            ("minecraft:bee", Display::BeeNectar(_) | Display::Clear)
                | ("minecraft:chicken", Display::ChickenClimate(_) | Display::Clear)
        ) {
            return false;
        }
        viewer.send(ViewUpdate::MobDisplay { entity_id, change });
        true
    }

    fn client_brand(&self, player: Uuid) -> Option<String> {
        self.players[self.player_index(player)?]
            .client_brand
            .clone()
    }

    fn set_op(&mut self, player: Uuid, name: &str, op: bool) {
        self.change_op(player, name, op);
    }

    // ---- world ----

    fn world_name(&self) -> String {
        self.config.dimension.clone()
    }

    fn world_seed(&self) -> i64 {
        self.world.seed
    }

    fn world_spawn(&self) -> Position {
        self.world.spawn
    }

    fn set_world_spawn(&mut self, position: Position) {
        self.set_world_spawn_with_rotation(position, self.world.spawn_rotation);
    }

    fn world_spawn_rotation(&self) -> Rotation {
        self.world.spawn_rotation
    }

    fn set_world_spawn_with_rotation(&mut self, position: Position, rotation: Rotation) -> bool {
        self.set_world_spawn_in(self.dim, position, rotation)
    }

    fn difficulty(&self) -> Difficulty {
        self.world.difficulty
    }

    fn set_difficulty(&mut self, difficulty: Difficulty) {
        self.world.difficulty = difficulty;
        self.broadcast(ViewUpdate::Difficulty(difficulty));
    }

    fn time(&self) -> (u64, u64) {
        (self.world.age, self.world.time_of_day)
    }

    fn set_time_of_day(&mut self, time_of_day: u64) {
        self.world.time_of_day = time_of_day;
        self.world.clock.partial_tick = 0.0;
        self.send_time();
    }

    fn weather(&self) -> composter_world::persist::WeatherState {
        self.world.weather.state
    }

    fn set_weather_state(&mut self, weather: composter_world::persist::WeatherState) {
        self.world.weather.state = weather;
    }

    fn block(&mut self, pos: BlockPos) -> BlockState {
        if !self.in_world_height(pos) {
            return BlockState::AIR;
        }
        self.chunks.ensure(pos.chunk());
        self.block_at(pos).unwrap_or(BlockState::AIR)
    }

    fn set_block(&mut self, pos: BlockPos, state: BlockState) -> bool {
        if !self.in_world_height(pos)
            || state.0 >= composter_data::blocks::STATE_COUNT
        {
            return false;
        }
        if !self.chunks.ensure(pos.chunk()) {
            return false;
        }
        // With the neighbour cascade, like Bukkit's default "apply physics": popped blocks drop.
        // The block already being in the requested state also counts as applied.
        self.api_set_block(pos, state);
        self.block_at(pos) == Some(state)
    }

    fn highest_block_y(&mut self, x: i32, z: i32) -> Option<i32> {
        let chunk = BlockPos::new(x, 0, z).chunk();
        if !self.chunks.ensure(chunk) {
            return None;
        }
        let c = self.chunks.get(chunk)?;
        let height = c.height(
            HeightmapKind::WorldSurface,
            (x & 15) as usize,
            (z & 15) as usize,
        );
        (height > 0).then(|| i32::from(height) + c.min_y() - 1)
    }

    fn play_sound(&mut self, position: Position, sound: &str, volume: f32, pitch: f32) {
        self.play_sound_with_options(None, position, sound, volume, pitch, Default::default());
    }

    fn play_sound_with_options(
        &mut self,
        recipient: Option<Uuid>,
        position: Position,
        sound: &str,
        volume: f32,
        pitch: f32,
        options: crate::extension::SoundOptions,
    ) -> bool {
        if !finite3(position.x, position.y, position.z)
            || !volume.is_finite()
            || !pitch.is_finite()
            || !(0..=10).contains(&options.source)
        {
            return false;
        }
        let update = || ViewUpdate::Sound {
            source: options.source,
            seed: options.seed,
            sound: sound.to_string(),
            position,
            volume,
            pitch,
        };
        if let Some(player) = recipient {
            let Some(i) = self.player_index(player) else {
                return false;
            };
            self.players[i].send(update());
            return true;
        }
        let range = SOUND_RANGE * f64::from(volume.max(1.0));
        for p in &mut self.players {
            if super::mobs::distance_squared(p.position, position) <= range * range {
                p.send(update());
            }
        }
        true
    }

    // ---- entities ----

    fn entities(&self) -> Vec<EntitySnapshot> {
        self.items.values().map(Game::entity_snapshot).collect()
    }

    fn entity(&self, entity_id: i32) -> Option<EntitySnapshot> {
        self.items.get(&entity_id).map(Game::entity_snapshot)
    }

    fn spawn_item(
        &mut self,
        position: Position,
        stack: ItemStack,
        velocity: Velocity,
    ) -> Option<i32> {
        if !finite3(position.x, position.y, position.z)
            || !finite3(velocity.x, velocity.y, velocity.z)
        {
            return None;
        }
        let stack = super::inventory::sanitize_stack(&stack)?;
        let position = clamp_position(position);
        // The chunk is loaded for this call; an item nobody views goes away with its chunk at
        // the end of the tick.
        if !self.chunks.ensure(position.chunk()) {
            return None;
        }
        self.spawn_item_raw(position, stack, velocity, super::items::BLOCK_DROP_DELAY)
    }

    fn item_state(&self, entity_id: i32) -> Option<ItemState> {
        let item = self.items.get(&entity_id)?;
        Some(ItemState {
            pickup_delay: item.pickup_delay,
            ticks: item.ticks,
            age: item.age,
            unlimited_lifetime: item.unlimited_lifetime,
            gravity: !item.no_gravity,
            owner: item.owner,
            thrower: item.thrower,
            on_ground: item.on_ground,
        })
    }

    fn set_item_state(&mut self, entity_id: i32, state: ItemState) -> bool {
        let Some(item) = self.items.get_mut(&entity_id) else {
            return false;
        };
        item.pickup_delay = state.pickup_delay;
        item.ticks = state.ticks;
        item.age = state.age;
        item.unlimited_lifetime = state.unlimited_lifetime;
        item.no_gravity = !state.gravity;
        item.owner = state.owner;
        item.thrower = state.thrower;
        true
    }

    fn light_at(&mut self, pos: BlockPos) -> (u8, u8) {
        if pos.y >= self.chunks.y_range.1 {
            return (0, 15);
        }
        if pos.y < self.chunks.y_range.0 || !self.chunks.ensure(pos.chunk()) {
            return (0, 0);
        }
        let Some(chunk) = self.chunks.get(pos.chunk()) else {
            return (0, 0);
        };
        let (x, z) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
        (chunk.block_light(x, pos.y, z), chunk.sky_light(x, pos.y, z))
    }

    fn biome_at(&mut self, pos: BlockPos) -> Option<String> {
        if !self.in_world_height(pos) || !self.chunks.ensure(pos.chunk())
        {
            return None;
        }
        self.chunks
            .get(pos.chunk())?
            .biome_at((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
            .map(str::to_owned)
    }

    fn power_from(&mut self, pos: BlockPos, face: Face) -> u8 {
        if !self.in_world_height(pos) {
            return 0;
        }
        self.chunks.ensure(pos.chunk());
        composter_blocks::redstone::signal_from(&*self, pos, face)
    }

    fn block_drops(&mut self, pos: BlockPos, tool: Option<&ItemStack>) -> Vec<ItemStack> {
        self.api_block_drops(pos, tool)
    }

    fn break_block_naturally(
        &mut self,
        pos: BlockPos,
        tool: Option<&ItemStack>,
        drop_loot: bool,
    ) -> bool {
        self.api_break_naturally(pos, tool, drop_loot)
    }

    fn set_default_game_mode(&mut self, game_mode: GameMode) {
        self.apply_default_game_mode(game_mode);
    }

    fn server_settings(&self) -> ServerSettings {
        ServerSettings {
            max_view_distance: self.config.max_view_distance,
            simulation_distance: self.config.simulation_distance,
            default_game_mode: self.config.default_game_mode,
        }
    }

    fn remove_entity(&mut self, entity_id: i32) -> bool {
        if let Some(index) = self.clouds.iter().position(|c| c.id == entity_id) {
            self.clouds.remove(index);
            return true;
        }
        if self.mobs.remove(&entity_id).is_some() {
            return true;
        }
        if self.vehicles.contains_key(&entity_id) {
            // `Entity.remove` of a boat or minecart: riders get off and the contents drop, no vehicle item.
            self.discard_vehicle(entity_id);
            return true;
        }
        self.remove_item(entity_id)
    }

    fn teleport_entity(&mut self, entity_id: i32, position: Position) -> bool {
        if self.vehicles.contains_key(&entity_id) {
            return finite3(position.x, position.y, position.z)
                && self.vehicle_teleport(entity_id, clamp_position(position));
        }
        let is_mob = self.mobs.contains_key(&entity_id);
        if !(is_mob || self.items.contains_key(&entity_id))
            || !finite3(position.x, position.y, position.z)
        {
            return false;
        }
        let position = clamp_position(position);
        if !self.chunks.ensure(position.chunk()) {
            return false;
        }
        if let Some(mob) = self.mobs.get_mut(&entity_id) {
            mob.position = position;
            mob.on_ground = false;
            return true;
        }
        let Some(item) = self.items.get_mut(&entity_id) else {
            return false;
        };
        item.position = position;
        item.on_ground = false;
        true
    }

    fn set_entity_velocity(&mut self, entity_id: i32, velocity: Velocity) -> bool {
        if !finite3(velocity.x, velocity.y, velocity.z) {
            return false;
        }
        if self.vehicles.contains_key(&entity_id) {
            return self.vehicle_set_velocity(entity_id, velocity);
        }
        if let Some(mob) = self.mobs.get_mut(&entity_id) {
            mob.velocity = velocity;
            mob.on_ground = false;
            return true;
        }
        let Some(item) = self.items.get_mut(&entity_id) else {
            return false;
        };
        item.velocity = Velocity {
            x: velocity.x.clamp(-10.0, 10.0),
            y: velocity.y.clamp(-10.0, 10.0),
            z: velocity.z.clamp(-10.0, 10.0),
        };
        item.on_ground = false;
        item.velocity_dirty = true;
        true
    }

    fn set_entity_item(&mut self, entity_id: i32, stack: ItemStack) -> bool {
        let Some(stack) = super::inventory::sanitize_stack(&stack) else {
            return false;
        };
        let Some(item) = self.items.get_mut(&entity_id) else {
            return false;
        };
        item.stack = stack;
        true
    }

    // ---- players ----

    fn online_players(&self) -> Vec<PlayerSnapshot> {
        self.players.iter().map(snapshot).collect()
    }

    fn player(&self, uuid: Uuid) -> Option<PlayerSnapshot> {
        self.player_index(uuid).map(|i| snapshot(&self.players[i]))
    }

    fn send_message(&mut self, player: Uuid, text: &str) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.players[i].send(ViewUpdate::SystemMessage(text.to_string()));
        true
    }

    fn broadcast_message(&mut self, text: &str) {
        self.broadcast(ViewUpdate::SystemMessage(text.to_string()));
    }

    fn send_action_bar(&mut self, player: Uuid, text: &str) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.players[i].send(ViewUpdate::ActionBar(text.to_string()));
        true
    }

    fn send_title(
        &mut self,
        player: Uuid,
        title: &str,
        subtitle: &str,
        fade_in: u32,
        stay: u32,
        fade_out: u32,
    ) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.players[i].send(ViewUpdate::Title {
            title: title.to_string(),
            subtitle: subtitle.to_string(),
            fade_in,
            stay,
            fade_out,
        });
        true
    }

    fn play_sound_to(
        &mut self,
        player: Uuid,
        position: Position,
        sound: &str,
        volume: f32,
        pitch: f32,
    ) -> bool {
        self.play_sound_with_options(Some(player), position, sound, volume, pitch, Default::default())
    }

    fn kick(&mut self, player: Uuid, reason: &str) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.players[i].kick(reason);
        true
    }

    fn teleport(&mut self, player: Uuid, position: Position, rotation: Rotation) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        let finite = finite3(position.x, position.y, position.z)
            && rotation.yaw.is_finite()
            && rotation.pitch.is_finite();
        if !finite {
            return false;
        }
        self.teleport_player(i, clamp_position(position), rotation);
        true
    }

    fn player_dimension(&self, player: Uuid) -> Option<Dimension> {
        self.player_index(player).map(|i| self.players[i].dim)
    }

    fn teleport_dimension(
        &mut self,
        player: Uuid,
        dimension: Dimension,
        position: Position,
        rotation: Rotation,
    ) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        let finite = finite3(position.x, position.y, position.z)
            && rotation.yaw.is_finite()
            && rotation.pitch.is_finite();
        if !finite || self.players[i].closing || !self.has_world(dimension) {
            return false;
        }
        if self.players[i].dim == dimension {
            self.teleport_player(i, clamp_position(position), rotation);
        } else {
            let active = self.dim;
            self.change_dimension(i, dimension, clamp_position(position), rotation, true);
            self.enter(active);
        }
        true
    }

    fn enter_dimension(&mut self, dimension: Dimension) -> Option<Dimension> {
        if !self.has_world(dimension) {
            return None;
        }
        let previous = self.dim;
        self.enter(dimension);
        Some(previous)
    }

    fn create_world(&mut self, spec: crate::worlds::WorldSpec) -> Result<Dimension, String> {
        Game::create_world(self, spec)
    }

    fn unload_world(&mut self, dimension: Dimension, save: bool) -> bool {
        Game::unload_world(self, dimension, save)
    }

    fn worlds(&self) -> Vec<crate::worlds::WorldInfo> {
        self.world_infos(&self.world_name())
    }

    fn respawn_point(&self, player: Uuid) -> Option<(Dimension, BlockPos, bool)> {
        let point = self.players[self.player_index(player)?].respawn?;
        Some((point.dimension, point.pos, point.forced))
    }

    fn set_respawn_point(
        &mut self,
        player: Uuid,
        point: Option<(Dimension, BlockPos)>,
        forced: bool,
    ) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        let yaw = self.players[i].rotation.yaw;
        let point = point.map(|(dimension, pos)| composter_world::persist::RespawnData {
            dimension,
            pos,
            yaw,
            pitch: 0.0,
            forced,
        });
        self.change_respawn_point(i, point, crate::extension::SpawnChangeCause::Plugin)
    }

    fn world_border(&self, dimension: Dimension) -> crate::extension::BorderInfo {
        if !self.has_world(dimension) {
            return Default::default();
        }
        let b = self.border_of(dimension);
        crate::extension::BorderInfo {
            center_x: b.center_x,
            center_z: b.center_z,
            size: b.size(),
            lerp_target: b.lerp_target(),
            lerp_ticks: b.lerp_ticks(),
            damage_per_block: b.damage_per_block,
            damage_buffer: b.safe_zone,
            warning_blocks: b.warning_blocks,
            warning_ticks: b.warning_time,
        }
    }

    fn set_world_border_size(&mut self, dimension: Dimension, size: f64, ticks: i64) -> bool {
        if !self.has_world(dimension) || !size.is_finite() || !(1.0..=super::world_border::max_size()).contains(&size) {
            return false;
        }
        self.set_border_size(dimension, size, ticks.max(0));
        true
    }

    fn set_world_border_center(&mut self, dimension: Dimension, x: f64, z: f64) -> bool {
        let max = super::world_border::MAX_CENTER;
        if !self.has_world(dimension) || !x.is_finite() || !z.is_finite() || x.abs() > max || z.abs() > max {
            return false;
        }
        self.set_border_center(dimension, x, z);
        true
    }

    fn set_world_border_damage(
        &mut self,
        dimension: Dimension,
        per_block: f64,
        buffer: f64,
    ) -> bool {
        if !self.has_world(dimension) || !per_block.is_finite() || !buffer.is_finite() || per_block < 0.0 || buffer < 0.0 {
            return false;
        }
        self.set_border_damage(dimension, per_block, buffer);
        true
    }

    fn set_world_border_warning(&mut self, dimension: Dimension, blocks: i32, ticks: i32) -> bool {
        if !self.has_world(dimension) || blocks < 0 || ticks < 0 {
            return false;
        }
        self.set_border_warning(dimension, blocks, ticks);
        true
    }

    fn block_in(&mut self, dimension: Dimension, pos: BlockPos) -> BlockState {
        if !self.has_world(dimension) {
            return BlockState::AIR;
        }
        let active = self.dim;
        self.enter(dimension);
        let state = self.block(pos);
        self.enter(active);
        state
    }

    fn set_block_in(&mut self, dimension: Dimension, pos: BlockPos, state: BlockState) -> bool {
        if !self.has_world(dimension) {
            return false;
        }
        let active = self.dim;
        self.enter(dimension);
        let changed = self.set_block(pos, state);
        self.enter(active);
        changed
    }

    fn set_velocity(&mut self, player: Uuid, velocity: Velocity) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        if !finite3(velocity.x, velocity.y, velocity.z) {
            return false;
        }
        self.players[i].send(ViewUpdate::Velocity(velocity));
        true
    }

    fn set_game_mode(&mut self, player: Uuid, game_mode: GameMode) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.apply_game_mode(i, game_mode);
        true
    }

    fn set_health(&mut self, player: Uuid, health: f32) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.api_set_health(i, health)
    }

    fn damage(&mut self, player: Uuid, amount: f32) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.api_damage(i, amount)
    }

    fn set_food(&mut self, player: Uuid, food: u8, saturation: f32) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.api_set_food(i, food, saturation)
    }

    fn experience(&self, player: Uuid) -> Option<(i32, f32, i32)> {
        let i = self.player_index(player)?;
        let xp = &self.players[i].xp;
        Some((xp.level, xp.progress, xp.total))
    }

    fn set_experience(&mut self, player: Uuid, level: i32, progress: f32, total: i32) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        let old = self.players[i].xp.level;
        let p = &mut self.players[i];
        p.xp.level = level.max(0);
        p.xp.progress = if progress.is_finite() {
            progress.clamp(0.0, 1.0)
        } else {
            0.0
        };
        p.xp.total = total.max(0);
        p.xp_dirty = true;
        self.fire_level_change(i, old);
        true
    }

    fn give_experience(&mut self, player: Uuid, amount: i32) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.give_xp_points(i, amount);
        true
    }

    fn give_experience_levels(&mut self, player: Uuid, amount: i32) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.give_xp_levels(i, amount);
        true
    }

    fn set_player_list_name(&mut self, player: Uuid, name: Option<&str>) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        let p = &mut self.players[i];
        p.display_name = name.map(str::to_string);
        let update = ViewUpdate::PlayerListUpdate {
            uuid: p.profile.uuid,
            game_mode: p.game_mode,
            display_name: p.display_name.clone(),
        };
        self.broadcast(update);
        true
    }

    fn set_player_list_header_footer(&mut self, player: Uuid, header: &str, footer: &str) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.players[i].send(ViewUpdate::PlayerListHeaderFooter {
            header: header.to_string(),
            footer: footer.to_string(),
        });
        true
    }

    fn set_sidebar(&mut self, player: Uuid, sidebar: Option<Sidebar>) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        let sidebar = sidebar.map(|mut s| {
            s.lines.truncate(MAX_SIDEBAR_LINES);
            s
        });
        self.players[i].send(ViewUpdate::Sidebar(sidebar));
        true
    }

    // ---- inventories ----

    fn inventory(&self, player: Uuid) -> Option<Vec<Option<ItemStack>>> {
        let i = self.player_index(player)?;
        Some(self.players[i].inventory[..usize::from(INVENTORY_SLOTS)].to_vec())
    }

    fn slot(&self, player: Uuid, slot: Slot) -> Option<Option<ItemStack>> {
        let i = self.player_index(player)?;
        self.slot_get(i, slot)
    }

    fn set_slot(&mut self, player: Uuid, slot: Slot, item: Option<ItemStack>) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.api_set_slot(i, slot, item)
    }

    fn give_item(&mut self, player: Uuid, stack: ItemStack) -> Option<u8> {
        let i = self.player_index(player)?;
        self.api_give_item(i, stack)
    }

    fn set_held_slot(&mut self, player: Uuid, slot: u8) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.api_set_held_slot(i, slot)
    }

    // ---- containers ----

    fn create_container(&mut self, rows: u8, title: &str) -> Option<ContainerId> {
        self.api_create_container(rows, title)
    }

    fn remove_container(&mut self, container: ContainerId) -> bool {
        self.api_remove_container(container)
    }

    fn block_container(&mut self, pos: BlockPos) -> Option<ContainerId> {
        self.api_block_container(pos)
    }

    fn container_items(&self, container: ContainerId) -> Option<Vec<Option<ItemStack>>> {
        self.container_slots(container).map(<[_]>::to_vec)
    }

    fn ender_items(&self, player: Uuid) -> Option<Vec<Option<ItemStack>>> {
        let i = self.player_index(player)?;
        match self.players[i].ender_window {
            Some((id, _)) => self.container_slots(id).map(<[_]>::to_vec),
            None => Some(self.players[i].ender.clone()),
        }
    }

    fn set_ender_slot(&mut self, player: Uuid, slot: u8, item: Option<ItemStack>) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        let item = match item {
            None => None,
            Some(stack) => match super::inventory::sanitize_stack(&stack) {
                Some(s) => Some(s),
                None => return false,
            },
        };
        if let Some((id, _)) = self.players[i].ender_window {
            return self.api_set_container_slot(id, slot, item);
        }
        match self.players[i].ender.get_mut(usize::from(slot)) {
            Some(cell) => {
                *cell = item;
                true
            }
            None => false,
        }
    }

    fn vehicle_of(&self, rider: i32) -> Option<i32> {
        self.rides.vehicle(rider)
    }

    fn riders_of(&self, vehicle: i32) -> Vec<i32> {
        self.rides.riders(vehicle).to_vec()
    }

    fn mount_entity(&mut self, rider: i32, vehicle: i32) -> bool {
        Game::mount_entity(self, rider, vehicle)
    }

    fn dismount_entity(&mut self, rider: i32) -> bool {
        Game::dismount_entity(self, rider)
    }

    fn game_rules(&self) -> Vec<(String, String, bool, String)> {
        self.world
            .rules
            .iter()
            .map(|(rule, value)| {
                (
                    rule.name().to_string(),
                    value.serialize(),
                    rule.is_bool(),
                    rule.def().default.serialize(),
                )
            })
            .collect()
    }

    fn set_game_rule(&mut self, name: &str, value: &str) -> bool {
        let Some(rule) = composter_world::gamerules::Rule::from_name(name) else {
            return false;
        };
        match rule.parse(value) {
            Ok(v) => {
                Game::set_game_rule(self, rule, v);
                self.world.rules.get(rule) == v
            }
            Err(_) => false,
        }
    }

    fn set_container_slot(
        &mut self,
        container: ContainerId,
        slot: u8,
        item: Option<ItemStack>,
    ) -> bool {
        self.api_set_container_slot(container, slot, item)
    }

    fn container_viewers(&self, container: ContainerId) -> Vec<Uuid> {
        self.api_container_viewers(container)
    }

    fn open_container(&mut self, player: Uuid, container: ContainerId) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        // Not tied to the player's reach (like Bukkit's `openInventory`): it closes when the
        // container goes away, not when the player walks off.
        self.open_generic(i, container, false)
    }

    fn open_crafting_table(&mut self, player: Uuid) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.open_table(i, None);
        true
    }

    fn close_container(&mut self, player: Uuid) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.close_window(i);
        true
    }

    fn open_container_of(&self, player: Uuid) -> Option<ContainerId> {
        let i = self.player_index(player)?;
        self.players[i].open_container_id()
    }

    fn enchantment_offers(&self, container: ContainerId) -> Option<(i32, [crate::session::EnchantOption; 3])> {
        let station = self.containers.stations.get(&container)?;
        (station.kind == super::stations::StationKind::Enchanting).then_some((station.seed, station.offers))
    }

    fn set_enchantment_offers(&mut self, container: ContainerId, offers: [crate::session::EnchantOption; 3]) -> bool {
        let Some(station) = self.containers.stations.get_mut(&container) else { return false };
        if station.kind != super::stations::StationKind::Enchanting { return false; }
        station.offers = offers;
        station.announced = true;
        let seed = station.seed;
        for player in self.api_container_viewers(container) {
            if let Some(i) = self.player_index(player) {
                self.players[i].send(crate::session::ViewUpdate::EnchantOptions { offers, seed });
            }
        }
        true
    }

    fn anvil_state(&self, container: ContainerId) -> Option<(Option<String>, i32, u8, i32)> {
        let station = self.containers.stations.get(&container)?;
        (station.kind == super::stations::StationKind::Anvil).then(||
            (station.name.clone(), station.cost, station.repair_count, station.maximum_repair_cost))
    }

    fn set_anvil_state(&mut self, container: ContainerId, cost: i32, count: u8, maximum: i32) -> bool {
        let Some(station) = self.containers.stations.get_mut(&container) else { return false };
        if station.kind != super::stations::StationKind::Anvil { return false; }
        station.cost = cost;
        station.cost_sent = Some(station.cost);
        station.repair_count = count;
        station.maximum_repair_cost = maximum.max(1);
        let cost = station.cost;
        for player in self.api_container_viewers(container) {
            if let Some(i) = self.player_index(player) { self.players[i].send(crate::session::ViewUpdate::AnvilCost(cost)); }
        }
        true
    }

    // ---- entities of every kind, player status, effects ----

    fn world_entities(&self) -> Vec<WorldEntity> {
        let mut out = Vec::new();
        let plain = |entity_id, uuid, name: &str, position, velocity, age| WorldEntity {
            entity_id,
            uuid,
            type_name: name.to_string(),
            position,
            velocity,
            health: None,
            age,
        };
        for item in self.items.values() {
            out.push(plain(
                item.id,
                item.uuid,
                "minecraft:item",
                item.position,
                item.velocity,
                item.ticks,
            ));
        }
        for (&id, mob) in &self.mobs {
            if !mob.alive() {
                continue;
            }
            let mut e = plain(id, mob.uuid, mob.name, mob.position, mob.velocity, 0);
            e.health = Some((mob.appearance().health, mob.appearance().max_health));
            out.push(e);
        }
        for (&id, p) in &self.projectiles {
            out.push(plain(
                id,
                p.uuid,
                p.kind.entity_name(),
                p.position,
                p.velocity,
                0,
            ));
        }
        for (&id, t) in &self.tnts {
            out.push(plain(
                id,
                t.uuid,
                "minecraft:tnt",
                t.position,
                t.velocity,
                0,
            ));
        }
        for (&id, c) in &self.crystals {
            out.push(plain(
                id,
                c.uuid,
                "minecraft:end_crystal",
                c.position,
                Velocity::default(),
                0,
            ));
        }
        for (&id, f) in &self.falling {
            out.push(plain(
                id,
                f.uuid,
                "minecraft:falling_block",
                f.position,
                f.velocity,
                0,
            ));
        }
        for (&id, l) in &self.lightning {
            out.push(plain(
                id,
                l.uuid,
                "minecraft:lightning_bolt",
                l.position,
                Velocity::default(),
                0,
            ));
        }
        for o in self.orbs.values() {
            out.push(plain(
                o.id,
                o.uuid,
                "minecraft:experience_orb",
                o.position,
                o.velocity,
                o.ticks,
            ));
        }
        for c in &self.clouds {
            out.push(plain(
                c.id,
                c.uuid,
                "minecraft:area_effect_cloud",
                c.position,
                Velocity::default(),
                c.age.max(0) as u32,
            ));
        }
        for (&id, s) in &self.specials {
            out.push(plain(id, s.uuid, s.kind.name(), s.position, Velocity::default(), s.age.max(0) as u32));
        }
        // Boats, minecarts, item frames, paintings and armor stands (events about them name them by id).
        for (&id, v) in &self.vehicles {
            out.push(plain(id, v.uuid, v.name, v.position, v.velocity, 0));
        }
        for (&id, h) in &self.hangings {
            let name = match &h.decor {
                super::hanging::Decor::Frame { glow: true, .. } => "minecraft:glow_item_frame",
                super::hanging::Decor::Frame { .. } => "minecraft:item_frame",
                super::hanging::Decor::Painting { .. } => "minecraft:painting",
                super::hanging::Decor::ArmorStand(_) => "minecraft:armor_stand",
                super::hanging::Decor::Cushion(_) => continue,
            };
            out.push(plain(id, h.uuid, name, h.centre(), Velocity::default(), 0));
        }
        out
    }

    fn spawn_mob(&mut self, type_name: &str, position: Position) -> Option<i32> {
        if !finite3(position.x, position.y, position.z) {
            return None;
        }
        let name = if type_name.contains(':') {
            type_name.to_string()
        } else {
            format!("minecraft:{type_name}")
        };
        if name == "minecraft:area_effect_cloud" {
            return self.spawn_empty_cloud(position);
        }
        if super::vehicles::parse(&name).is_some() {
            // A boat or minecart a plugin spawns: placed upright, facing south.
            return self.spawn_vehicle(&name, clamp_position(position), 0.0);
        }
        if let Some(special) = crate::session::SpecialKind::from_name(&name) {
            return self.spawn_special(
                special,
                clamp_position(position),
                crate::session::Rotation::default(),
                composter_nbt::Compound::new(),
            );
        }
        let kind = composter_data::entities::id(&name)?;
        Game::spawn_mob(self, kind, clamp_position(position))
    }

    fn mob_attribute(&self, entity_id: i32, attribute: &str) -> Option<f64> {
        let mob = self.mobs.get(&entity_id)?;
        match attribute {
            "max_health" => Some(f64::from(mob.attributes.health)),
            "movement_speed" => Some(f64::from(mob.attributes.speed)),
            "attack_damage" => Some(f64::from(mob.attributes.damage)),
            "armor" => Some(f64::from(mob.attributes.armor)),
            _ => None,
        }
    }

    fn set_mob_attribute(&mut self, entity_id: i32, attribute: &str, value: f64) -> bool {
        if !value.is_finite() {
            return false;
        }
        let Some(mob) = self.mobs.get_mut(&entity_id) else {
            return false;
        };
        let value = value as f32;
        match attribute {
            "max_health" if (1.0..=1024.0).contains(&value) => {
                mob.attributes.health = value;
                mob.health = mob.health.min(value);
            }
            "movement_speed" if (0.0..=1024.0).contains(&value) => mob.attributes.speed = value,
            "attack_damage" if (0.0..=2048.0).contains(&value) => mob.attributes.damage = value,
            "armor" if (0.0..=30.0).contains(&value) => mob.attributes.armor = value,
            _ => return false,
        }
        true
    }

    fn player_attribute(&self, uuid: Uuid, attribute: &str) -> Option<f64> {
        self.api_player_attribute(uuid, attribute)
    }

    fn player_hunger_rates(&self, uuid: Uuid) -> Option<[u32; 3]> {
        Some(self.players[self.player_index(uuid)?].hunger_rates)
    }

    fn set_player_hunger_rate(&mut self, uuid: Uuid, which: u8, ticks: u32) -> bool {
        let Some(i) = self.player_index(uuid) else {
            return false;
        };
        match self.players[i].hunger_rates.get_mut(usize::from(which)) {
            Some(rate) if ticks > 0 => {
                *rate = ticks;
                true
            }
            _ => false,
        }
    }

    fn ext_op(&mut self, op: &str, args: &[String]) -> Option<Vec<String>> {
        self.api_op(op, args)
    }

    fn ext_op_items(&mut self, op: &str, args: &[String], items: Vec<Option<ItemStack>>) -> Option<Vec<String>> {
        self.api_op_items(op, args, items)
    }

    fn ext_op_stacks(&mut self, op: &str, args: &[String], items: Vec<Option<ItemStack>>) -> Option<(Vec<String>, Vec<Option<ItemStack>>)> {
        self.api_op_stacks(op, args, items)
    }

    fn place_feature(&mut self, pos: BlockPos, feature: &str, seed: i64) -> bool {
        self.api_place_feature(pos, feature, seed)
    }

    fn player_statistic(&self, uuid: Uuid, kind: &str, key: &str) -> Option<i32> {
        self.api_statistic(uuid, kind, key)
    }

    fn set_player_statistic(&mut self, uuid: Uuid, kind: &str, key: &str, value: i32) -> bool {
        self.api_set_statistic(uuid, kind, key, value)
    }

    fn player_attribute_base(&self, uuid: Uuid, attribute: &str) -> Option<f64> {
        self.api_player_attribute_base(uuid, attribute)
    }

    fn set_player_attribute_base(&mut self, uuid: Uuid, attribute: &str, value: f64) -> bool {
        self.api_set_player_attribute_base(uuid, attribute, value)
    }

    fn player_attribute_modifiers(&self, uuid: Uuid, attribute: &str) -> Vec<(String, f64, u8)> {
        self.api_player_attribute_modifiers(uuid, attribute)
            .into_iter()
            .map(|m| (m.id, m.amount, m.op))
            .collect()
    }

    fn add_player_attribute_modifier(
        &mut self,
        uuid: Uuid,
        attribute: &str,
        id: &str,
        amount: f64,
        operation: u8,
    ) -> bool {
        self.api_add_player_attribute_modifier(
            uuid,
            attribute,
            super::attributes::AttrMod {
                id: id.to_owned(),
                amount,
                op: operation,
            },
        )
    }

    fn remove_player_attribute_modifier(&mut self, uuid: Uuid, attribute: &str, id: &str) -> bool {
        self.api_remove_player_attribute_modifier(uuid, attribute, id)
    }

    fn set_biome(&mut self, pos: BlockPos, biome: &str) -> bool {
        self.api_set_biome(pos, biome)
    }

    fn spawn_falling_block(&mut self, position: Position, state: BlockState) -> Option<i32> {
        if state.is_air() || !self.in_world_height(BlockPos::new(
            position.x.floor() as i32,
            position.y.floor() as i32,
            position.z.floor() as i32,
        )) {
            return None;
        }
        Some(self.spawn_falling_entity(clamp_position(position), state))
    }

    fn spawn_arrow(
        &mut self,
        position: Position,
        direction: [f64; 3],
        speed: f32,
        spread: f32,
        spectral: bool,
    ) -> Option<i32> {
        use super::arrows::{Pickup, ShotSpec};
        if !speed.is_finite() || !spread.is_finite() || direction.iter().any(|d| !d.is_finite()) {
            return None;
        }
        let name = if spectral { "minecraft:spectral_arrow" } else { "minecraft:arrow" };
        let item = composter_data::items::id(name)?;
        let position = clamp_position(position);
        if !self.chunks.is_loaded(position.chunk()) {
            return None;
        }
        let spec = ShotSpec {
            kind: if spectral {
                crate::session::ProjectileKind::SpectralArrow
            } else {
                crate::session::ProjectileKind::Arrow
            },
            stack: ItemStack::new(item, 1),
            owner: 0,
            owner_uuid: None,
            position,
            direction,
            power: speed.clamp(0.0, 100.0),
            uncertainty: spread.clamp(0.0, 100.0),
            inherit: crate::session::Velocity::default(),
            crit: false,
            pickup: Pickup::Allowed,
            weapon: None,
        };
        let id = Game::spawn_arrow(self, spec);
        self.projectiles.contains_key(&id).then_some(id)
    }

    fn damage_mob(&mut self, entity_id: i32, amount: f32) -> bool {
        if !amount.is_finite() || amount <= 0.0 {
            return false;
        }
        let Some(at) = self.mobs.get(&entity_id).map(|m| m.position) else {
            return false;
        };
        // Straight above the mob: no knockback.
        self.hurt_mob(entity_id, at, amount)
    }

    fn strike_lightning(&mut self, position: Position) -> Option<i32> {
        if !finite3(position.x, position.y, position.z) {
            return None;
        }
        let position = clamp_position(position);
        self.chunks
            .is_loaded(position.chunk())
            .then(|| self.spawn_lightning(position))
    }

    fn create_explosion(
        &mut self,
        position: Position,
        power: f32,
        fire: bool,
        break_blocks: bool,
    ) -> bool {
        if !finite3(position.x, position.y, position.z) || !power.is_finite() || power < 0.0 {
            return false;
        }
        let position = clamp_position(position);
        if !self.chunks.is_loaded(position.chunk()) {
            return false;
        }
        self.explode(super::explosion::Spec {
            center: [position.x, position.y, position.z],
            radius: power.min(100.0),
            fire,
            interaction: if break_blocks {
                super::explosion::Interaction::DestroyWithDecay
            } else {
                super::explosion::Interaction::Keep
            },
            source: super::explosion::Source::default(),
        });
        true
    }

    fn player_status(&self, player: Uuid) -> Option<PlayerStatus> {
        let i = self.player_index(player)?;
        let p = &self.players[i];
        Some(PlayerStatus {
            fire_ticks: p.fire_ticks,
            fall_distance: p.fall_distance,
            air: i32::from(p.air_supply),
            exhaustion: p.exhaustion,
            absorption: p.absorption,
            max_health: self.max_health(i),
            invulnerable_ticks: p.invuln_ticks,
        })
    }

    fn set_player_status(&mut self, player: Uuid, change: StatusChange) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        match change {
            StatusChange::Sneaking(on) => {
                if self.players[i].closing {
                    return false;
                }
                self.players[i].sneaking = on;
                if on {
                    self.sneak_dismount(i);
                }
            }
            StatusChange::Sprinting(on) => {
                self.players[i].sprinting = on;
            }
            StatusChange::FireTicks(t) => {
                self.players[i].fire_ticks = t.clamp(-1_000_000, 1_000_000);
            }
            StatusChange::FallDistance(d) => {
                if !d.is_finite() {
                    return false;
                }
                self.players[i].fall_distance = d.max(0.0);
            }
            StatusChange::Air(a) => {
                self.players[i].air_supply = a.clamp(-20, 300) as i16;
            }
            StatusChange::Exhaustion(e) => {
                if !e.is_finite() {
                    return false;
                }
                self.players[i].exhaustion = e.clamp(0.0, 40.0);
            }
            StatusChange::Absorption(a) => {
                if !a.is_finite() {
                    return false;
                }
                self.players[i].absorption = a.max(0.0);
                self.sync_health_extras(i);
            }
        }
        true
    }

    fn effects(&self, entity: EntityRef) -> Option<Vec<EffectInfo>> {
        let target = self.effect_target(entity)?;
        let list = self.effects_ref(target)?;
        Some(
            list.iter()
                .map(|e| EffectInfo {
                    effect: e.effect,
                    amplifier: e.amplifier,
                    duration: e.duration,
                    ambient: e.ambient,
                    particles: e.show_particles,
                    icon: e.show_icon,
                })
                .collect(),
        )
    }

    fn add_effect(&mut self, entity: EntityRef, effect: EffectInfo) -> bool {
        let Some(target) = self.effect_target(entity) else {
            return false;
        };
        let mut instance = composter_world::EffectInstance::new(
            effect.effect,
            if effect.duration < 0 {
                composter_world::INFINITE_DURATION
            } else {
                effect.duration
            },
            effect.amplifier,
        );
        instance.ambient = effect.ambient;
        instance.show_particles = effect.particles;
        instance.show_icon = effect.icon;
        Game::add_effect(self, target, instance)
    }

    fn remove_effect(&mut self, entity: EntityRef, effect: u8) -> bool {
        let Some(target) = self.effect_target(entity) else {
            return false;
        };
        Game::remove_effect(self, target, effect)
    }

    fn send_block_change(&mut self, player: Uuid, pos: BlockPos, state: BlockState) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        if state.0 >= composter_data::blocks::STATE_COUNT as _ {
            return false;
        }
        self.players[i].send(ViewUpdate::BlockChange { pos, state });
        true
    }

    fn loaded_chunks(&self) -> Vec<(i32, i32)> {
        self.chunks
            .loaded_positions()
            .into_iter()
            .map(|p| (p.x, p.z))
            .collect()
    }

    fn send_view(&mut self, player: Uuid, update: ViewUpdate) -> bool {
        let Some(i) = self.player_index(player) else {
            return false;
        };
        self.players[i].send(update);
        true
    }

    fn broadcast_entity_view(&mut self, entity_id: i32, update: ViewUpdate) -> bool {
        if !self.mobs.contains_key(&entity_id) && !self.players.iter().any(|p| p.entity_id == entity_id) {
            return false;
        }
        for p in &mut self.players {
            if p.closing {
                continue;
            }
            if p.entity_id == entity_id || p.visible.contains(&entity_id) {
                p.send(update.clone());
            }
        }
        true
    }

    fn recipe_book(&self, player: Uuid) -> Option<Vec<String>> {
        let i = self.player_index(player)?;
        let mut known: Vec<String> = self.players[i]
            .recipe_book
            .known
            .iter()
            .filter(|name| composter_data::recipe_book::known(name))
            .cloned()
            .collect();
        known.sort();
        Some(known)
    }

    fn advancement_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = composter_data::datapack::advancements()
            .keys()
            .map(|k| format!("minecraft:{k}"))
            .collect();
        ids.extend(self.funcs.custom_advancements.keys().cloned());
        ids.sort();
        ids
    }

    fn advancement_info(&self, id: &str) -> Option<crate::extension::AdvancementInfo> {
        use crate::extension::{AdvancementDisplayInfo, AdvancementInfo};
        let short = id.strip_prefix("minecraft:").unwrap_or(id);
        let adv = self.advancement_def(short)?;
        let text = |v: &serde_json::Value| -> String {
            match v {
                serde_json::Value::String(s) => s.clone(),
                other => other["text"]
                    .as_str()
                    .or_else(|| other["translate"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
            }
        };
        let display = adv.get("display").filter(|d| d.is_object()).map(|d| {
            let (x, y) = composter_data::advancement_tree::tree().position(short);
            AdvancementDisplayInfo {
                title: composter_data::datapack::advancement_title(short)
                    .map_or_else(|| text(&d["title"]), str::to_owned),
                description: text(&d["description"]),
                frame: d["frame"].as_str().unwrap_or("task").to_owned(),
                icon: d["icon"]["id"].as_str().unwrap_or("minecraft:air").to_owned(),
                hidden: d["hidden"].as_bool().unwrap_or(false),
                show_toast: d["show_toast"].as_bool().unwrap_or(true),
                announce_to_chat: d["announce_to_chat"].as_bool().unwrap_or(true),
                x,
                y,
            }
        });
        Some(AdvancementInfo {
            parent: adv["parent"].as_str().map(|p| {
                if p.contains(':') { p.to_owned() } else { format!("minecraft:{p}") }
            }),
            criteria: adv["criteria"]
                .as_object()
                .map(|c| c.keys().cloned().collect())
                .unwrap_or_default(),
            requirements: super::commands::advancement_requirements(&adv),
            display,
        })
    }

    fn advancement_progress(&self, player: Uuid, id: &str) -> Option<Vec<(String, i64)>> {
        let i = self.player_index(player)?;
        let short = id.strip_prefix("minecraft:").unwrap_or(id);
        self.advancement_def(short)?;
        let mut out: Vec<(String, i64)> = self.players[i]
            .advancements
            .get(short)
            .map(|e| {
                e.criteria
                    .iter()
                    .map(|(name, when)| {
                        (
                            name.clone(),
                            super::advancements::parse_timestamp(when).unwrap_or(0),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        Some(out)
    }

    fn change_criterion(&mut self, player: Uuid, id: &str, criterion: &str, award: bool) -> Option<bool> {
        let i = self.player_index(player)?;
        let short = id.strip_prefix("minecraft:").unwrap_or(id).to_owned();
        let adv = self.advancement_def(&short)?;
        adv["criteria"].get(criterion)?;
        Some(if award {
            self.award_criterion(i, &short, criterion)
        } else {
            self.revoke_criterion(i, &short, criterion)
        })
    }

    fn unlock_recipes(&mut self, player: Uuid, names: &[String], unlock: bool) -> Option<usize> {
        let i = self.player_index(player)?;
        let known: Vec<&str> = names
            .iter()
            .map(String::as_str)
            .filter(|n| composter_data::recipe_book::known(n))
            .collect();
        Some(self.change_recipe_book(i, &known, unlock))
    }
}

impl Game {
    fn effect_target(&self, entity: EntityRef) -> Option<super::effects::Target> {
        match entity {
            EntityRef::Player(uuid) => self.player_index(uuid).map(super::effects::Target::Player),
            EntityRef::Entity(id) => self
                .mobs
                .contains_key(&id)
                .then_some(super::effects::Target::Mob(id)),
        }
    }
}
