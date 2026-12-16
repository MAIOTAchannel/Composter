//! Shared test support: a recording `CoreApi`, log capture and paths.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use composter_core::extension::{ContainerId, CoreApi, EntitySnapshot, PlayerSnapshot};
use composter_core::session::{
    CommandInfo, Edition, EntityKind, GameMode, INVENTORY_SLOTS, ItemStack, MAX_FOOD, MAX_HEALTH,
    PLAYER_CRAFT_SLOTS, PlayerProfile, Position, Rotation, Sidebar, Slot, TABLE_CRAFT_SLOTS,
    Velocity,
};
use composter_world::{BlockPos, BlockState, Difficulty};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};
use uuid::Uuid;

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn player(n: u128, name: &str) -> PlayerSnapshot {
    PlayerSnapshot {
        profile: PlayerProfile {
            uuid: Uuid::from_u128(n),
            name: name.to_owned(),
            edition: Edition::Java,
            properties: Vec::new(),
            skin: None,
            bedrock_skin: None,
            skin_parts: composter_core::session::ALL_SKIN_PARTS,
        },
        entity_id: i32::try_from(n).unwrap() + 100,
        position: Position {
            x: 1.0,
            y: 64.0,
            z: 2.0,
        },
        rotation: Rotation {
            yaw: 90.0,
            pitch: 10.0,
        },
        on_ground: true,
        game_mode: GameMode::Survival,
        health: MAX_HEALTH,
        food: MAX_FOOD,
        saturation: 5.0,
        dead: false,
        sneaking: false,
        sprinting: false,
        held_slot: 0,
        op: false,
    }
}

#[derive(Debug, Clone)]
pub struct MockContainer {
    pub title: String,
    pub rows: u8,
    pub block: Option<BlockPos>,
    pub items: Vec<Option<ItemStack>>,
}

/// Records every mutating call; holds fake players, blocks, entities, inventories and containers.
/// `kick` with the reason `panic` panics, to simulate a bug in the core.
pub struct MockCore {
    pub players: Vec<PlayerSnapshot>,
    /// `(level, progress, total)` of the players that gained experience.
    pub experience: HashMap<Uuid, (i32, f32, i32)>,
    /// `give_experience` and `give_experience_levels` calls.
    pub xp_given: Vec<(Uuid, i32, bool)>,
    pub ops: HashSet<Uuid>,
    pub blocks: HashMap<BlockPos, BlockState>,
    pub entities: Vec<EntitySnapshot>,
    pub next_entity_id: i32,
    pub inventories: HashMap<Uuid, Vec<Option<ItemStack>>>,
    pub cursors: HashMap<Uuid, Option<ItemStack>>,
    pub craft_grids: HashMap<Uuid, Vec<Option<ItemStack>>>,
    pub containers: HashMap<ContainerId, MockContainer>,
    pub block_containers: HashMap<BlockPos, ContainerId>,
    pub open_containers: HashMap<Uuid, ContainerId>,
    pub enchanting: HashMap<ContainerId, (i32, [composter_core::session::EnchantOption; 3])>,
    pub anvils: HashMap<ContainerId, (Option<String>, i32, u8, i32)>,
    pub open_tables: HashSet<Uuid>,
    pub next_container_id: u64,
    pub world_seed: i64,
    pub world_spawn: Position,
    pub world_spawn_rotation: Rotation,
    pub difficulty: Difficulty,
    pub world_age: u64,
    pub time_of_day: u64,
    pub weather: composter_world::persist::WeatherState,
    pub messages: Vec<(Uuid, String)>,
    pub action_bars: Vec<(Uuid, String)>,
    pub titles: Vec<(Uuid, String, String, u32, u32, u32)>,
    pub sounds: Vec<(Option<Uuid>, Position, String, f32, f32)>,
    pub broadcasts: Vec<String>,
    pub kicks: Vec<(Uuid, String)>,
    pub teleports: Vec<(Uuid, Position, Rotation)>,
    pub velocities: Vec<(Uuid, Velocity)>,
    pub damages: Vec<(Uuid, f32)>,
    pub list_names: HashMap<Uuid, Option<String>>,
    pub header_footers: HashMap<Uuid, (String, String)>,
    pub sidebars: HashMap<Uuid, Option<Sidebar>>,
    pub commands: Vec<CommandInfo>,
    pub allowed_commands: HashMap<Uuid, Vec<String>>,
    pub set_blocks: Vec<(BlockPos, BlockState)>,
    pub saved_count: usize,
    pub shutdown_requested: bool,
    pub tick: u64,
}

impl Default for MockCore {
    fn default() -> Self {
        Self {
            players: Vec::new(),
            experience: HashMap::new(),
            xp_given: Vec::new(),
            ops: HashSet::new(),
            blocks: HashMap::new(),
            entities: Vec::new(),
            next_entity_id: 1000,
            inventories: HashMap::new(),
            cursors: HashMap::new(),
            craft_grids: HashMap::new(),
            containers: HashMap::new(),
            block_containers: HashMap::new(),
            open_containers: HashMap::new(),
            enchanting: HashMap::new(),
            anvils: HashMap::new(),
            open_tables: HashSet::new(),
            next_container_id: 1,
            world_seed: 42,
            world_spawn: Position {
                x: 0.5,
                y: 65.0,
                z: 0.5,
            },
            world_age: 100,
            world_spawn_rotation: Rotation::default(),
            difficulty: Difficulty::default(),
            time_of_day: 6000,
            weather: Default::default(),
            messages: Vec::new(),
            action_bars: Vec::new(),
            titles: Vec::new(),
            sounds: Vec::new(),
            broadcasts: Vec::new(),
            kicks: Vec::new(),
            teleports: Vec::new(),
            velocities: Vec::new(),
            damages: Vec::new(),
            list_names: HashMap::new(),
            header_footers: HashMap::new(),
            sidebars: HashMap::new(),
            commands: Vec::new(),
            allowed_commands: HashMap::new(),
            set_blocks: Vec::new(),
            saved_count: 0,
            shutdown_requested: false,
            tick: 0,
        }
    }
}

impl MockCore {
    fn has_player(&self, uuid: Uuid) -> bool {
        self.players.iter().any(|p| p.profile.uuid == uuid)
    }

    fn player_mut(&mut self, uuid: Uuid) -> Option<&mut PlayerSnapshot> {
        self.players.iter_mut().find(|p| p.profile.uuid == uuid)
    }

    fn inv_mut(&mut self, uuid: Uuid) -> &mut Vec<Option<ItemStack>> {
        self.inventories
            .entry(uuid)
            .or_insert_with(|| vec![None; usize::from(INVENTORY_SLOTS)])
    }

    pub fn add_block_container(&mut self, pos: BlockPos, rows: u8, title: &str) -> ContainerId {
        let id = ContainerId(self.next_container_id);
        self.next_container_id += 1;
        self.containers.insert(
            id,
            MockContainer {
                title: title.to_owned(),
                rows,
                block: Some(pos),
                items: vec![None; usize::from(rows) * 9],
            },
        );
        self.block_containers.insert(pos, id);
        id
    }
}

impl CoreApi for MockCore {
    // ---- server ----
    fn max_players(&self) -> u32 {
        20
    }
    fn current_tick(&self) -> u64 {
        self.tick
    }
    fn request_shutdown(&mut self) {
        self.shutdown_requested = true;
    }
    fn save_all(&mut self) {
        self.saved_count += 1;
    }
    fn set_commands(&mut self, commands: Vec<CommandInfo>) {
        self.commands = commands;
    }
    fn set_command_permissions(&mut self, player: Uuid, allowed: Vec<String>) {
        self.allowed_commands.insert(player, allowed);
    }
    fn is_op(&self, player: Uuid) -> bool {
        self.ops.contains(&player)
    }
    fn set_op(&mut self, player: Uuid, _name: &str, op: bool) {
        if op {
            self.ops.insert(player);
        } else {
            self.ops.remove(&player);
        }
        if let Some(p) = self.player_mut(player) {
            p.op = op;
        }
    }

    // ---- world ----
    fn world_name(&self) -> String {
        "minecraft:overworld".to_owned()
    }
    fn world_seed(&self) -> i64 {
        self.world_seed
    }
    fn world_spawn(&self) -> Position {
        self.world_spawn
    }
    fn set_world_spawn(&mut self, position: Position) {
        self.world_spawn = position;
    }
    fn world_spawn_rotation(&self) -> Rotation {
        self.world_spawn_rotation
    }
    fn set_world_spawn_with_rotation(&mut self, position: Position, rotation: Rotation) -> bool {
        self.world_spawn = position;
        self.world_spawn_rotation = rotation;
        true
    }
    fn difficulty(&self) -> Difficulty {
        self.difficulty
    }
    fn set_difficulty(&mut self, difficulty: Difficulty) {
        self.difficulty = difficulty;
    }
    fn time(&self) -> (u64, u64) {
        (self.world_age, self.time_of_day)
    }
    fn set_time_of_day(&mut self, time_of_day: u64) {
        self.time_of_day = time_of_day;
    }
    fn weather(&self) -> composter_world::persist::WeatherState {
        self.weather
    }
    fn set_weather_state(&mut self, weather: composter_world::persist::WeatherState) {
        self.weather = weather;
    }
    fn block(&mut self, pos: BlockPos) -> BlockState {
        self.blocks.get(&pos).copied().unwrap_or(BlockState::AIR)
    }
    fn set_block(&mut self, pos: BlockPos, state: BlockState) -> bool {
        self.set_blocks.push((pos, state));
        self.blocks.insert(pos, state);
        true
    }
    fn highest_block_y(&mut self, x: i32, z: i32) -> Option<i32> {
        self.blocks
            .iter()
            .filter(|(p, s)| p.x == x && p.z == z && **s != BlockState::AIR)
            .map(|(p, _)| p.y)
            .max()
    }
    fn play_sound(&mut self, position: Position, sound: &str, volume: f32, pitch: f32) {
        self.sounds
            .push((None, position, sound.to_owned(), volume, pitch));
    }

    // ---- entities ----
    fn entities(&self) -> Vec<EntitySnapshot> {
        self.entities.clone()
    }
    fn entity(&self, entity_id: i32) -> Option<EntitySnapshot> {
        self.entities
            .iter()
            .find(|e| e.entity_id == entity_id)
            .cloned()
    }
    fn spawn_item(
        &mut self,
        position: Position,
        stack: ItemStack,
        velocity: Velocity,
    ) -> Option<i32> {
        if stack.count == 0 {
            return None;
        }
        let id = self.next_entity_id;
        self.next_entity_id += 1;
        self.entities.push(EntitySnapshot {
            entity_id: id,
            uuid: Uuid::from_u128(id as u128 + 10_000),
            kind: EntityKind::Item { stack },
            position,
            velocity,
            age: 0,
        });
        Some(id)
    }
    fn remove_entity(&mut self, entity_id: i32) -> bool {
        let before = self.entities.len();
        self.entities.retain(|e| e.entity_id != entity_id);
        self.entities.len() != before
    }
    fn teleport_entity(&mut self, entity_id: i32, position: Position) -> bool {
        if let Some(e) = self.entities.iter_mut().find(|e| e.entity_id == entity_id) {
            e.position = position;
            true
        } else {
            false
        }
    }
    fn set_entity_velocity(&mut self, entity_id: i32, velocity: Velocity) -> bool {
        if let Some(e) = self.entities.iter_mut().find(|e| e.entity_id == entity_id) {
            e.velocity = velocity;
            true
        } else {
            false
        }
    }
    fn set_entity_item(&mut self, entity_id: i32, stack: ItemStack) -> bool {
        if stack.count == 0 {
            return false;
        }
        if let Some(e) = self.entities.iter_mut().find(|e| e.entity_id == entity_id)
            && matches!(e.kind, EntityKind::Item { .. })
        {
            e.kind = EntityKind::Item { stack };
            return true;
        }
        false
    }

    // ---- players ----
    fn online_players(&self) -> Vec<PlayerSnapshot> {
        self.players.clone()
    }
    fn player(&self, uuid: Uuid) -> Option<PlayerSnapshot> {
        self.players
            .iter()
            .find(|p| p.profile.uuid == uuid)
            .cloned()
    }
    fn send_message(&mut self, player: Uuid, text: &str) -> bool {
        if !self.has_player(player) {
            return false;
        }
        self.messages.push((player, text.to_owned()));
        true
    }
    fn broadcast_message(&mut self, text: &str) {
        self.broadcasts.push(text.to_owned());
    }
    fn send_action_bar(&mut self, player: Uuid, text: &str) -> bool {
        if !self.has_player(player) {
            return false;
        }
        self.action_bars.push((player, text.to_owned()));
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
        if !self.has_player(player) {
            return false;
        }
        self.titles.push((
            player,
            title.to_owned(),
            subtitle.to_owned(),
            fade_in,
            stay,
            fade_out,
        ));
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
        if !self.has_player(player) {
            return false;
        }
        self.sounds
            .push((Some(player), position, sound.to_owned(), volume, pitch));
        true
    }
    fn kick(&mut self, player: Uuid, reason: &str) -> bool {
        // Lets tests simulate a bug in the core.
        assert!(reason != "panic", "mock core panic");
        if !self.has_player(player) {
            return false;
        }
        self.kicks.push((player, reason.to_owned()));
        true
    }
    fn teleport(&mut self, player: Uuid, position: Position, rotation: Rotation) -> bool {
        let Some(p) = self.player_mut(player) else {
            return false;
        };
        p.position = position;
        p.rotation = rotation;
        self.teleports.push((player, position, rotation));
        true
    }
    fn set_velocity(&mut self, player: Uuid, velocity: Velocity) -> bool {
        if !self.has_player(player) {
            return false;
        }
        self.velocities.push((player, velocity));
        true
    }
    fn set_game_mode(&mut self, player: Uuid, game_mode: GameMode) -> bool {
        let Some(p) = self.player_mut(player) else {
            return false;
        };
        p.game_mode = game_mode;
        true
    }
    fn set_health(&mut self, player: Uuid, health: f32) -> bool {
        let Some(p) = self.player_mut(player) else {
            return false;
        };
        p.health = health.clamp(0.0, MAX_HEALTH);
        p.dead = p.health <= 0.0;
        true
    }
    fn damage(&mut self, player: Uuid, amount: f32) -> bool {
        let Some(p) = self.player_mut(player) else {
            return false;
        };
        p.health = (p.health - amount.max(0.0)).max(0.0);
        p.dead = p.health <= 0.0;
        self.damages.push((player, amount));
        true
    }
    fn set_food(&mut self, player: Uuid, food: u8, saturation: f32) -> bool {
        let Some(p) = self.player_mut(player) else {
            return false;
        };
        p.food = food.min(MAX_FOOD);
        p.saturation = saturation;
        true
    }
    fn experience(&self, player: Uuid) -> Option<(i32, f32, i32)> {
        self.players.iter().any(|p| p.profile.uuid == player).then(|| {
            self.experience.get(&player).copied().unwrap_or((0, 0.0, 0))
        })
    }
    fn set_experience(&mut self, player: Uuid, level: i32, progress: f32, total: i32) -> bool {
        self.experience.insert(player, (level, progress, total));
        true
    }
    fn give_experience(&mut self, player: Uuid, amount: i32) -> bool {
        self.xp_given.push((player, amount, false));
        true
    }
    fn give_experience_levels(&mut self, player: Uuid, amount: i32) -> bool {
        self.xp_given.push((player, amount, true));
        true
    }
    fn set_player_list_name(&mut self, player: Uuid, name: Option<&str>) -> bool {
        if !self.has_player(player) {
            return false;
        }
        self.list_names.insert(player, name.map(str::to_owned));
        true
    }
    fn set_player_list_header_footer(&mut self, player: Uuid, header: &str, footer: &str) -> bool {
        if !self.has_player(player) {
            return false;
        }
        self.header_footers
            .insert(player, (header.to_owned(), footer.to_owned()));
        true
    }
    fn set_sidebar(&mut self, player: Uuid, sidebar: Option<Sidebar>) -> bool {
        if !self.has_player(player) {
            return false;
        }
        self.sidebars.insert(player, sidebar);
        true
    }

    // ---- inventories ----
    fn inventory(&self, player: Uuid) -> Option<Vec<Option<ItemStack>>> {
        if !self.has_player(player) {
            return None;
        }
        Some(
            self.inventories
                .get(&player)
                .cloned()
                .unwrap_or_else(|| vec![None; usize::from(INVENTORY_SLOTS)]),
        )
    }
    fn slot(&self, player: Uuid, slot: Slot) -> Option<Option<ItemStack>> {
        if !self.has_player(player) {
            return None;
        }
        match slot {
            Slot::Cursor => Some(self.cursors.get(&player).cloned().flatten()),
            Slot::Inventory(i) => {
                if i >= INVENTORY_SLOTS {
                    return None;
                }
                Some(
                    self.inventories
                        .get(&player)
                        .and_then(|inv| inv.get(usize::from(i)).cloned())
                        .flatten(),
                )
            }
            Slot::Craft(i) => {
                let max = if self.open_tables.contains(&player) {
                    TABLE_CRAFT_SLOTS
                } else {
                    PLAYER_CRAFT_SLOTS
                };
                if i >= max {
                    return None;
                }
                Some(
                    self.craft_grids
                        .get(&player)
                        .and_then(|g| g.get(usize::from(i)).cloned())
                        .flatten(),
                )
            }
            Slot::CraftResult => Some(None),
            Slot::Container(i) => {
                let cid = *self.open_containers.get(&player)?;
                let c = self.containers.get(&cid)?;
                c.items.get(usize::from(i)).cloned()
            }
        }
    }
    fn set_slot(&mut self, player: Uuid, slot: Slot, item: Option<ItemStack>) -> bool {
        if !self.has_player(player) {
            return false;
        }
        if item.as_ref().is_some_and(|s| s.count == 0) {
            return false;
        }
        match slot {
            Slot::Cursor => {
                self.cursors.insert(player, item);
                true
            }
            Slot::Inventory(i) => {
                if i >= INVENTORY_SLOTS {
                    return false;
                }
                self.inv_mut(player)[usize::from(i)] = item;
                true
            }
            Slot::Craft(i) => {
                let max = if self.open_tables.contains(&player) {
                    TABLE_CRAFT_SLOTS
                } else {
                    PLAYER_CRAFT_SLOTS
                };
                if i >= max {
                    return false;
                }
                let grid = self
                    .craft_grids
                    .entry(player)
                    .or_insert_with(|| vec![None; usize::from(TABLE_CRAFT_SLOTS)]);
                grid[usize::from(i)] = item;
                true
            }
            Slot::CraftResult => false,
            Slot::Container(i) => {
                let Some(&cid) = self.open_containers.get(&player) else {
                    return false;
                };
                let Some(c) = self.containers.get_mut(&cid) else {
                    return false;
                };
                let Some(dest) = c.items.get_mut(usize::from(i)) else {
                    return false;
                };
                *dest = item;
                true
            }
        }
    }
    fn give_item(&mut self, player: Uuid, stack: ItemStack) -> Option<u8> {
        if !self.has_player(player) || stack.count == 0 {
            return None;
        }
        let inv = self.inv_mut(player);
        for slot in inv.iter_mut().take(36) {
            if slot.is_none() {
                *slot = Some(stack);
                return Some(0);
            }
        }
        Some(stack.count)
    }
    fn set_held_slot(&mut self, player: Uuid, slot: u8) -> bool {
        if slot >= 9 {
            return false;
        }
        let Some(p) = self.player_mut(player) else {
            return false;
        };
        p.held_slot = slot;
        true
    }

    // ---- containers ----
    fn create_container(&mut self, rows: u8, title: &str) -> Option<ContainerId> {
        if !(1..=6).contains(&rows) {
            return None;
        }
        let id = ContainerId(self.next_container_id);
        self.next_container_id += 1;
        self.containers.insert(
            id,
            MockContainer {
                title: title.to_owned(),
                rows,
                block: None,
                items: vec![None; usize::from(rows) * 9],
            },
        );
        Some(id)
    }
    fn remove_container(&mut self, container: ContainerId) -> bool {
        if self
            .containers
            .get(&container)
            .is_none_or(|c| c.block.is_some())
        {
            return false;
        }
        self.containers.remove(&container);
        self.open_containers.retain(|_, v| *v != container);
        true
    }
    fn ext_op_stacks(
        &mut self,
        op: &str,
        args: &[String],
        _items: Vec<Option<ItemStack>>,
    ) -> Option<(Vec<String>, Vec<Option<ItemStack>>)> {
        if op != "container_copy" {
            return None;
        }
        let pos = BlockPos::new(
            args.first()?.parse().ok()?,
            args.get(1)?.parse().ok()?,
            args.get(2)?.parse().ok()?,
        );
        let slots = self.block_container(pos).and_then(|id| self.container_items(id)).unwrap_or_default();
        Some((Vec::new(), slots))
    }
    fn block_container(&mut self, pos: BlockPos) -> Option<ContainerId> {
        self.block_containers.get(&pos).copied()
    }
    fn container_items(&self, container: ContainerId) -> Option<Vec<Option<ItemStack>>> {
        self.containers.get(&container).map(|c| c.items.clone())
    }
    fn set_container_slot(
        &mut self,
        container: ContainerId,
        slot: u8,
        item: Option<ItemStack>,
    ) -> bool {
        if item.as_ref().is_some_and(|s| s.count == 0) {
            return false;
        }
        let Some(c) = self.containers.get_mut(&container) else {
            return false;
        };
        let Some(dest) = c.items.get_mut(usize::from(slot)) else {
            return false;
        };
        *dest = item;
        true
    }
    fn container_viewers(&self, container: ContainerId) -> Vec<Uuid> {
        self.open_containers
            .iter()
            .filter_map(|(&u, &c)| (c == container).then_some(u))
            .collect()
    }
    fn open_container(&mut self, player: Uuid, container: ContainerId) -> bool {
        if !self.has_player(player) || !self.containers.contains_key(&container) {
            return false;
        }
        self.open_tables.remove(&player);
        self.open_containers.insert(player, container);
        true
    }
    fn open_crafting_table(&mut self, player: Uuid) -> bool {
        if !self.has_player(player) {
            return false;
        }
        self.open_containers.remove(&player);
        self.open_tables.insert(player);
        true
    }
    fn close_container(&mut self, player: Uuid) -> bool {
        if !self.has_player(player) {
            return false;
        }
        self.open_containers.remove(&player);
        self.open_tables.remove(&player);
        true
    }
    fn open_container_of(&self, player: Uuid) -> Option<ContainerId> {
        self.open_containers.get(&player).copied()
    }
    fn enchantment_offers(&self, id: ContainerId) -> Option<(i32, [composter_core::session::EnchantOption; 3])> {
        self.enchanting.get(&id).copied()
    }
    fn set_enchantment_offers(&mut self, id: ContainerId, offers: [composter_core::session::EnchantOption; 3]) -> bool {
        let Some(state) = self.enchanting.get_mut(&id) else { return false };
        state.1 = offers;
        true
    }
    fn anvil_state(&self, id: ContainerId) -> Option<(Option<String>, i32, u8, i32)> { self.anvils.get(&id).cloned() }
    fn set_anvil_state(&mut self, id: ContainerId, cost: i32, count: u8, maximum: i32) -> bool {
        let Some(state) = self.anvils.get_mut(&id) else { return false };
        state.1 = cost; state.2 = count; state.3 = maximum; true
    }
}

/// One captured `tracing` event.
#[derive(Debug, Clone)]
pub struct LogLine {
    pub level: tracing::Level,
    pub text: String,
}

/// Collects every `tracing` event of the process.
#[derive(Clone, Default)]
pub struct LogCapture {
    lines: Arc<Mutex<Vec<LogLine>>>,
}

impl LogCapture {
    /// Installs this capture as the global subscriber (once per process).
    pub fn install() -> LogCapture {
        let capture = LogCapture::default();
        let _ = tracing::subscriber::set_global_default(capture.clone());
        capture
    }

    pub fn snapshot(&self) -> Vec<LogLine> {
        self.lines.lock().unwrap().clone()
    }

    pub fn count_containing(&self, needle: &str) -> usize {
        self.snapshot()
            .iter()
            .filter(|l| l.text.contains(needle))
            .count()
    }

    /// Polls until a line containing `needle` exists or `timeout` passes.
    pub fn wait_for(&self, needle: &str, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if self.count_containing(needle) > 0 {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

struct MessageVisitor(String);

impl Visit for MessageVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.0 = value.to_owned();
        }
    }
}

impl Subscriber for LogCapture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut visitor = MessageVisitor(String::new());
        event.record(&mut visitor);
        self.lines.lock().unwrap().push(LogLine {
            level: *event.metadata().level(),
            text: visitor.0,
        });
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}
