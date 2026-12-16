//! The copper golem (`CopperGolem`, `CopperGolemAi`, `TransportItemsBetweenContainers`) and the
//! copper golem statue (`CopperGolemStatueBlock`).
//!
//! * **Building**: a carved pumpkin or jack o'lantern on a copper block (any weathering, waxed or
//!   not) makes a golem of that weathering stage; the copper block becomes a copper chest facing
//!   the way the pumpkin faces.
//! * **Transport**: after a cooldown of 60 to 100 ticks a golem with an empty hand looks for the
//!   nearest copper chest within 32 by 8 blocks that it has not visited, walks to it, spends 60
//!   ticks there (state `getting_item` or `getting_no_item`, the sound at tick 9) and takes up to
//!   16 items of the first filled slot. With an item in hand it does the same with a chest or
//!   trapped chest (`dropping_item` / `dropping_no_item`) that is empty or holds the same item.
//!   A failed visit is remembered (at most 10), and without a target the golem rests 140 ticks.
//! * **Weathering**: `weather_state` advances after 504000 to 552000 ticks (`next_weather_age`;
//!   -2 means waxed). An oxidized golem standing in air turns into an oxidized statue with chance
//!   0.0058 per tick. A statue is cycled through its four poses by a click, and an axe on an
//!   unweathered statue makes it a golem again.
//! * **Interactions**: an empty hand takes the item the golem carries (it is thrown at the
//!   player); honeycomb waxes, an axe unwaxes or scrapes a stage; shears take the antenna item.
//!
//! * **Chests**: the golem opens the lid of the chest (both halves of a double chest, which is one
//!   container with the `right` half first) from the first tick of the visit to the 60th, and a
//!   chest another golem or a player has open makes it queue within 3 blocks until it is free. A
//!   chest with a solid block or a sitting cat on top is not a target.
//!
//! Not modelled: the data components of carried items and the wearing of antenna items by hand.

use composter_data::{blocks, entities, items, tags};
use composter_nbt::{Compound, Tag};
use composter_world::{BlockEntity, BlockPos};

use super::species::{Walk, dist2, floor_pos};
use crate::game::Game;
use crate::game::blocks::ContainerFate;
use crate::game::fluids::{property, with_property};
use crate::session::{ExtraValue, Hand, ItemStack, MobPose, Position, Velocity};

pub(in crate::game) const NAME: &str = "minecraft:copper_golem";
const SEARCH_XZ: i32 = 32;
const SEARCH_Y: i32 = 8;
const MAX_CARRY: u8 = 16;
const VISIT_TICKS: u64 = 60;
const MAX_VISITED: usize = 10;
const IDLE_COOLDOWN: u64 = 140;
const WEATHER_FROM: i64 = 504_000;
const WEATHER_TO: i64 = 552_000;
const STATUE_CHANCE: f32 = 0.0058;
const WEATHER: [&str; 4] = ["unaffected", "exposed", "weathered", "oxidized"];

/// `CopperGolemState` ids.
const IDLE: i32 = 0;
const GETTING_ITEM: i32 = 1;
const GETTING_NO_ITEM: i32 = 2;
const DROPPING_ITEM: i32 = 3;
const DROPPING_NO_ITEM: i32 = 4;

/// The transport run of one golem (not saved).
#[derive(Clone, Debug, Default)]
pub(in crate::game) struct Run {
    pub target: Option<BlockPos>,
    /// The tick the golem reached the target (0 while it is still walking).
    pub reached: u64,
    pub state: i32,
    pub cooldown_until: u64,
    pub visited: Vec<BlockPos>,
    /// Waiting within 3 blocks of a chest somebody else has open.
    pub queuing: bool,
    /// The chest halves this golem has open (lids).
    pub opened: Vec<BlockPos>,
}

impl super::Mob {
    /// The weathering stage, 0 (unaffected) to 3 (oxidized).
    pub(in crate::game) fn golem_stage(&self) -> usize {
        let name = self.common.extra.get_str("weather_state").unwrap_or("unaffected");
        WEATHER.iter().position(|w| *w == name).unwrap_or(0)
    }

    fn golem_set_stage(&mut self, stage: usize) {
        self.common.extra.insert("weather_state", WEATHER[stage.min(3)]);
    }

    fn golem_next_weather(&self) -> i64 {
        match self.common.extra.get("next_weather_age") {
            Some(Tag::Long(v)) => *v,
            _ => -1,
        }
    }

    fn golem_set_next_weather(&mut self, v: i64) {
        self.common.extra.insert("next_weather_age", Tag::Long(v));
    }

    /// The synced weather and activity state.
    pub(in crate::game) fn copper_golem_data(&self, pose: MobPose) -> MobPose {
        pose.with_extra("CopperGolem", "DATA_WEATHER_STATE", ExtraValue::Registry(self.golem_stage() as i32))
            .with_extra("CopperGolem", "COPPER_GOLEM_STATE", ExtraValue::Registry(self.beh.fauna.golem.state))
    }

    /// The stack in the golem's main hand.
    fn golem_held(&self) -> Option<ItemStack> {
        let Tag::Compound(eq) = self.common.extra.get("equipment")? else {
            return None;
        };
        let Tag::Compound(item) = eq.get("mainhand")? else {
            return None;
        };
        let id = items::id(item.get_str("id")?)?;
        let count = item.get_i32("count").unwrap_or(1).clamp(1, 99) as u8;
        Some(ItemStack::new(id, count))
    }

    fn golem_set_held(&mut self, stack: Option<ItemStack>) {
        let mut equipment = match self.common.extra.get("equipment") {
            Some(Tag::Compound(c)) => c.clone(),
            _ => Compound::new(),
        };
        match stack {
            Some(s) => {
                let name = items::name(s.item).unwrap_or("minecraft:air");
                equipment.insert(
                    "mainhand",
                    Tag::Compound(Compound::new().with("id", name).with("count", i32::from(s.count))),
                );
            }
            None => {
                equipment.0.remove("mainhand");
            }
        }
        self.common.extra.insert("equipment", Tag::Compound(equipment));
    }
}

fn is_chest_source(state: composter_world::BlockState) -> bool {
    tags::block_has_tag(state, "copper_chests")
}

fn is_chest_destination(state: composter_world::BlockState) -> bool {
    matches!(blocks::name(state), Some("minecraft:chest" | "minecraft:trapped_chest"))
}

/// The copper chest that replaces a copper block (`CopperChestBlock.getFromCopperBlock`).
fn chest_of(copper: &str, facing: &str) -> Option<composter_world::BlockState> {
    let base = copper.strip_prefix("minecraft:")?;
    let base = base.strip_suffix("_block").unwrap_or(base);
    let state = blocks::default_state(&format!("minecraft:{base}_chest"))?;
    with_property(state, "facing", facing).or(Some(state))
}

impl Game {
    /// `CarvedPumpkinBlock.trySpawnGolem` for a copper golem. True if one was built.
    pub(in crate::game) fn try_build_copper_golem(&mut self, pos: BlockPos) -> bool {
        let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
        let Some(copper) = self.block_at(below).filter(|s| tags::block_has_tag(*s, "copper")) else {
            return false;
        };
        let Some(pumpkin) = self.block_at(pos) else {
            return false;
        };
        let name = blocks::name(copper).unwrap_or("");
        let waxed_off = name.replacen("waxed_", "", 1);
        let stage = if waxed_off.contains("oxidized") {
            3
        } else if waxed_off.contains("weathered") {
            2
        } else if waxed_off.contains("exposed") {
            1
        } else {
            0
        };
        let facing = property(pumpkin, "facing").unwrap_or("north");
        let Some(kind) = entities::id(NAME) else {
            return false;
        };
        let at = Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y) + 0.05, z: f64::from(pos.z) + 0.5 };
        let Some(id) = self.spawn_mob(kind, at) else {
            return false;
        };
        let air = blocks::default_state("minecraft:air").expect("air");
        let chest = chest_of(name, facing);
        self.apply_block_changes(
            &[(pos, air), (below, chest.unwrap_or(air))],
            ContainerFate::Drop,
        );
        let m = self.mobs.get_mut(&id).unwrap();
        m.golem_set_stage(stage);
        m.persistence_required = true;
        self.world_sound("entity.copper_golem.spawn", at, 1.0, 1.0);
        true
    }

    /// `CopperGolem.finalizeSpawn`: persistent, with the first transport cooldown.
    pub(super) fn init_copper_golem(&mut self, id: i32) {
        let wait = 60 + u64::from(self.rng.below(40));
        let ticks = self.ticks;
        let m = self.mobs.get_mut(&id).unwrap();
        m.persistence_required = true;
        m.beh.fauna.golem.cooldown_until = ticks + wait;
    }

    /// `updateWeathering` and `turnToStatue`.
    fn golem_weather(&mut self, id: i32) -> bool {
        let now = self.ticks as i64;
        let next = self.mobs[&id].golem_next_weather();
        if next == -2 {
            return false;
        }
        if next == -1 {
            let wait = i64::from(self.rng.below((WEATHER_TO - WEATHER_FROM) as u32 + 1)) + WEATHER_FROM;
            self.mobs.get_mut(&id).unwrap().golem_set_next_weather(now + wait);
            return false;
        }
        let stage = self.mobs[&id].golem_stage();
        let oxidized = stage == 3;
        if now >= next && !oxidized {
            let wait = i64::from(self.rng.below((WEATHER_TO - WEATHER_FROM) as u32 + 1)) + WEATHER_FROM;
            let m = self.mobs.get_mut(&id).unwrap();
            m.golem_set_stage(stage + 1);
            m.golem_set_next_weather(if stage + 1 == 3 { 0 } else { next + wait });
        }
        if oxidized {
            let at = self.mobs[&id].position;
            let free = self.block_at(super::species::floor_pos(at, 0.0)).is_some_and(blocks::is_air);
            if free && self.rng.next_f32() <= STATUE_CHANCE {
                return self.golem_to_statue(id);
            }
        }
        false
    }

    /// `turnToStatue`: an oxidized statue in a random pose facing where the golem looks.
    fn golem_to_statue(&mut self, id: i32) -> bool {
        let (at, yaw, held) = {
            let m = &self.mobs[&id];
            (m.position, m.rotation.yaw, m.golem_held())
        };
        let pos = floor_pos(at, 0.0);
        let Some(base) = blocks::default_state("minecraft:oxidized_copper_golem_statue") else {
            return false;
        };
        let poses = ["standing", "sitting", "running", "star"];
        let pose = poses[self.rng.below(4) as usize];
        let facing = match (((f64::from(yaw) / 90.0) + 0.5).floor() as i32).rem_euclid(4) {
            0 => "south",
            1 => "west",
            2 => "north",
            _ => "east",
        };
        let state = with_property(base, "copper_golem_pose", pose)
            .and_then(|s| with_property(s, "facing", facing))
            .unwrap_or(base);
        self.set_block(pos, state);
        if let Some(stack) = held {
            self.spawn_item_raw(at, stack, Velocity::default(), 10);
        }
        self.golem_close_chest(id);
        self.mobs.remove(&id);
        self.world_sound("entity.copper_golem.become_statue", at, 1.0, 1.0);
        true
    }

    /// Click on a copper golem statue. True when handled (`CopperGolemStatueBlock.useItemOn`).
    pub(in crate::game) fn use_copper_statue(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        clicked: composter_world::BlockState,
    ) -> bool {
        if !tags::block_has_tag(clicked, "copper_golem_statues") {
            return false;
        }
        let name = blocks::name(clicked).unwrap_or("");
        let waxed = name.contains("waxed_");
        let slot = self.hand_slot(i, hand);
        let item = self.players[i].inventory[slot].as_ref().map(|s| s.item);
        let axe = item.is_some_and(|it| tags::item_has_tag(it, "axes"));
        let honeycomb = item.and_then(items::name) == Some("minecraft:honeycomb");
        if axe {
            // An unweathered, unwaxed statue becomes a golem again.
            if waxed || name != "minecraft:copper_golem_statue" {
                return false;
            }
            let Some(kind) = entities::id(NAME) else {
                return false;
            };
            let facing = property(clicked, "facing").unwrap_or("north");
            let yaw = match facing {
                "south" => 0.0,
                "west" => 90.0,
                "north" => 180.0,
                _ => 270.0,
            };
            let at = Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y), z: f64::from(pos.z) + 0.5 };
            let Some(id) = self.spawn_mob(kind, at) else {
                return false;
            };
            self.mobs.get_mut(&id).unwrap().rotation.yaw = yaw;
            let air = blocks::default_state("minecraft:air").expect("air");
            self.apply_block_changes(&[(pos, air)], ContainerFate::Drop);
            self.wear_hand_tool(i, hand);
            self.world_sound("entity.copper_golem.spawn", at, 1.0, 1.0);
            return true;
        }
        if honeycomb && !waxed {
            return false;
        }
        // Any other click cycles the pose.
        let pose = property(clicked, "copper_golem_pose").unwrap_or("standing");
        let next = match pose {
            "standing" => "sitting",
            "sitting" => "running",
            "running" => "star",
            _ => "standing",
        };
        if let Some(state) = with_property(clicked, "copper_golem_pose", next) {
            self.world_sound("entity.copper_golem.become_statue", Position {
                x: f64::from(pos.x) + 0.5,
                y: f64::from(pos.y) + 0.5,
                z: f64::from(pos.z) + 0.5,
            }, 1.0, 1.0);
            self.set_block(pos, state);
        }
        true
    }

    /// The halves of the container at `pos` (`CompoundContainer` of a double chest, the `right`
    /// half first), or just `pos`.
    fn golem_halves(&self, pos: BlockPos) -> Vec<BlockPos> {
        self.chest_halves(pos)
    }

    /// Every slot of the container at `pos` with its half and index, in container order.
    fn golem_slots(&self, pos: BlockPos) -> Vec<(BlockPos, u8, Option<ItemStack>)> {
        let mut out = Vec::new();
        for half in self.golem_halves(pos) {
            if let Some(items) = self.golem_chest(half) {
                for (n, stack) in items.iter().enumerate() {
                    out.push((half, n as u8, stack.clone()));
                }
            }
        }
        out
    }

    /// The container at `pos` as its stacks.
    fn golem_chest(&self, pos: BlockPos) -> Option<&Vec<Option<ItemStack>>> {
        match self.chunks.entity(pos)? {
            BlockEntity::Container { items, .. } => Some(items),
            _ => None,
        }
    }

    /// `ChestBlock.isChestBlockedAt`: a solid block, or a sitting cat, on top.
    fn golem_chest_blocked(&self, pos: BlockPos) -> bool {
        let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
        if self.block_at(above).is_some_and(blocks::is_solid_full_cube) {
            return true;
        }
        self.mobs.values().any(|m| {
            m.name == "minecraft:cat"
                && m.sitting()
                && (m.position.x - (f64::from(pos.x) + 0.5)).abs() < 0.5
                && (m.position.z - (f64::from(pos.z) + 0.5)).abs() < 0.5
                && m.position.y >= f64::from(pos.y) + 0.5
                && m.position.y < f64::from(pos.y) + 2.0
        })
    }

    /// Whether anything (a golem or a player) has the chest at `pos` open, apart from golem
    /// `except` (`shouldQueueForTarget`).
    fn golem_chest_busy(&self, pos: BlockPos, except: i32) -> bool {
        self.golem_halves(pos).into_iter().any(|half| {
            self.chest_golems.get(&half).is_some_and(|v| v.iter().any(|g| *g != except))
                || self.player_viewers_at(half) > 0
        })
    }

    /// `container.startOpen(golem)`: the lids of both halves open for the first opener.
    fn golem_open_chest(&mut self, id: i32, pos: BlockPos) {
        let uuid = self.mobs[&id].uuid;
        for half in self.golem_halves(pos) {
            let openers = self.chest_golems.entry(half).or_default();
            if openers.contains(&id) {
                continue;
            }
            let first = openers.is_empty();
            openers.push(id);
            if let Some(g) = self.mobs.get_mut(&id) {
                g.beh.fauna.golem.opened.push(half);
            }
            if first && self.player_viewers_at(half) == 0 {
                self.golem_lid(half, true, uuid);
            }
        }
    }

    /// `container.stopOpen(golem)` for every chest the golem has open.
    pub(in crate::game) fn golem_close_chest(&mut self, id: i32) {
        let Some(m) = self.mobs.get_mut(&id) else {
            return;
        };
        let uuid = m.uuid;
        let opened = std::mem::take(&mut m.beh.fauna.golem.opened);
        for half in opened {
            let Some(openers) = self.chest_golems.get_mut(&half) else {
                continue;
            };
            openers.retain(|g| *g != id);
            if openers.is_empty() {
                self.chest_golems.remove(&half);
                if self.player_viewers_at(half) == 0 {
                    self.golem_lid(half, false, uuid);
                }
            }
        }
    }

    /// The nearest wanted chest that was not visited (`getTransportTarget`).
    fn golem_find_target(&mut self, id: i32) -> Option<BlockPos> {
        let (at, picking, visited) = {
            let m = &self.mobs[&id];
            (m.position, m.golem_held().is_none(), m.beh.fauna.golem.visited.clone())
        };
        let centre = floor_pos(at, 0.0);
        let mut candidates: Vec<(f64, BlockPos)> = Vec::new();
        let (cx, cz) = (centre.x >> 4, centre.z >> 4);
        for dx in -3..=3 {
            for dz in -3..=3 {
                let Some(chunk) = self.chunks.get(composter_world::ChunkPos { x: cx + dx, z: cz + dz }) else {
                    continue;
                };
                for (pos, entity) in chunk.block_entities() {
                    if !matches!(entity, BlockEntity::Container { .. })
                        || (pos.x - centre.x).abs() > SEARCH_XZ
                        || (pos.z - centre.z).abs() > SEARCH_XZ
                        || (pos.y - centre.y).abs() > SEARCH_Y
                    {
                        continue;
                    }
                    let Some(state) = self.block_at(pos) else {
                        continue;
                    };
                    let wanted = if picking { is_chest_source(state) } else { is_chest_destination(state) };
                    if !wanted
                        || self.golem_halves(pos).iter().any(|h| visited.contains(h))
                        || self.golem_chest_blocked(pos)
                    {
                        continue;
                    }
                    let centre_pos = Position {
                        x: f64::from(pos.x) + 0.5,
                        y: f64::from(pos.y) + 0.5,
                        z: f64::from(pos.z) + 0.5,
                    };
                    let d = dist2(at, centre_pos);
                    candidates.push((d, pos));
                }
            }
        }
        // The nearest one reachable on foot, within reach 1 of the chest; the others count as
        // visited (`markVisitedBlockPosAsUnreachable`).
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, pos) in candidates {
            if self.plan_path(id, [pos.x, pos.y, pos.z], 1).is_some_and(|p| p.can_reach()) {
                return Some(pos);
            }
            let halves = self.golem_halves(pos);
            self.mobs.get_mut(&id).unwrap().beh.fauna.golem.visited.extend(halves);
        }
        None
    }

    fn golem_rest(&mut self, id: i32, wait: u64) {
        self.golem_close_chest(id);
        let until = self.ticks + wait;
        let g = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.golem;
        g.target = None;
        g.reached = 0;
        g.queuing = false;
        g.state = IDLE;
        g.cooldown_until = until;
        g.visited.clear();
    }

    /// The `TransportItemsBetweenContainers` run and the idle stroll. True: tick handled.
    pub(super) fn tick_copper_golem(&mut self, id: i32) -> bool {
        if self.golem_weather(id) {
            return true;
        }
        let now = self.ticks;
        // `canStillUse`: a leashed golem does not transport.
        if self.mobs[&id].holder().is_some() && self.mobs[&id].beh.fauna.golem.target.is_some() {
            self.golem_stop_target(id);
        }
        let g = self.mobs[&id].beh.fauna.golem.clone();
        if g.target.is_none() {
            if now < g.cooldown_until || self.mobs[&id].holder().is_some() {
                let heading = self.wander_heading(id);
                let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
                self.walk(id, Walk { heading, speed, swim_to: None, climber: false, hop: false });
                return true;
            }
            match self.golem_find_target(id) {
                Some(target) => {
                    let halves = self.golem_halves(target);
                    let m = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.golem;
                    m.target = Some(target);
                    m.reached = 0;
                    m.queuing = false;
                    m.state = IDLE;
                    m.visited.extend(halves);
                    if m.visited.len() > MAX_VISITED {
                        self.golem_rest(id, IDLE_COOLDOWN);
                    }
                }
                None => self.golem_rest(id, IDLE_COOLDOWN),
            }
            return true;
        }
        let target = g.target.expect("checked");
        let picking = self.mobs[&id].golem_held().is_none();
        let valid = self
            .block_at(target)
            .is_some_and(|s| if picking { is_chest_source(s) } else { is_chest_destination(s) })
            && !self.golem_chest_blocked(target);
        if !valid {
            self.golem_stop_target(id);
            return true;
        }
        let centre = Position {
            x: f64::from(target.x) + 0.5,
            y: f64::from(target.y),
            z: f64::from(target.z) + 0.5,
        };
        let at = self.mobs[&id].position;
        let near = (at.x - centre.x).hypot(at.z - centre.z) < 1.6 && (at.y - centre.y).abs() < 1.6;
        let mut reached = g.reached;
        if reached == 0 {
            // Within 3 blocks of a chest another golem or a player has open: queue.
            let close = (at.x - centre.x).abs() < 3.7 && (at.z - centre.z).abs() < 3.7 && (at.y - centre.y).abs() < 1.6;
            let busy = self.golem_chest_busy(target, id);
            if (close && busy) || (g.queuing && busy) {
                self.mobs.get_mut(&id).unwrap().beh.fauna.golem.queuing = true;
                self.walk(id, Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false });
                return true;
            }
            self.mobs.get_mut(&id).unwrap().beh.fauna.golem.queuing = false;
            if !near {
                let (heading, _) = self.steer_heading(id, centre, 1.0, false);
                let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
                self.walk(id, Walk { heading: Some(heading), speed, swim_to: None, climber: false, hop: false });
                return true;
            }
            // `startOnReachedTargetInteraction`; the same tick already counts as the first of
            // the interaction.
            let holding = self.mobs[&id].golem_held().is_some();
            let slots = self.golem_slots(target);
            let held = self.mobs[&id].golem_held().map(|s| s.item);
            let empty = slots.iter().all(|(_, _, s)| s.is_none());
            let has_match = slots.iter().any(|(_, _, s)| s.as_ref().map(|s| s.item) == held && held.is_some());
            let state = match (holding, empty, has_match) {
                (false, false, _) => GETTING_ITEM,
                (false, true, _) => GETTING_NO_ITEM,
                (true, true, _) | (true, _, true) => DROPPING_ITEM,
                (true, _, _) => DROPPING_NO_ITEM,
            };
            let g = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.golem;
            g.reached = now;
            g.state = state;
            reached = now;
        } else if !near && (at.x - centre.x).hypot(at.z - centre.z) > 2.0 + 0.5 {
            // `onReachedTarget`: pushed away from the chest, the golem travels again.
            self.golem_close_chest(id);
            let g = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.golem;
            g.reached = 0;
            g.state = IDLE;
            return true;
        }
        // Interacting: still, looking at the chest.
        self.walk(id, Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false });
        self.face(id, centre);
        let state = self.mobs[&id].beh.fauna.golem.state;
        let since = now - reached + 1;
        if since == 1 {
            self.golem_open_chest(id, target);
        }
        if since == 9 {
            let sound = match state {
                GETTING_ITEM => "entity.copper_golem.item_get",
                GETTING_NO_ITEM => "entity.copper_golem.item_no_get",
                DROPPING_ITEM => "entity.copper_golem.item_drop",
                _ => "entity.copper_golem.item_no_drop",
            };
            self.world_sound(sound, at, 1.0, 1.0);
        }
        if since >= VISIT_TICKS {
            self.golem_close_chest(id);
            self.golem_finish_visit(id, target);
        }
        true
    }

    /// `doReachedTargetInteraction` after the 60 ticks.
    fn golem_finish_visit(&mut self, id: i32, target: BlockPos) {
        let state = self.mobs[&id].beh.fauna.golem.state;
        let held = self.mobs[&id].golem_held();
        match state {
            GETTING_ITEM => {
                // `pickupItemFromContainer`: up to 16 of the first filled slot.
                let taken = self.golem_slots(target).into_iter().find_map(|(half, n, s)| {
                    let stack = s?;
                    let take = stack.count.min(MAX_CARRY);
                    let mut out = stack.clone();
                    out.count = take;
                    let mut left = stack;
                    left.count -= take;
                    Some((half, n, out, (left.count > 0).then_some(left)))
                });
                let mut hand = None;
                if let Some((half, n, out, left)) = taken {
                    self.set_block_slot(half, n, left);
                    hand = Some(out);
                }
                self.mobs.get_mut(&id).unwrap().golem_set_held(hand);
                self.golem_clear_after_success(id);
            }
            DROPPING_ITEM => {
                // `addItemsToContainer`.
                let mut left = held;
                for (half, n, slot) in self.golem_slots(target) {
                    let Some(stack) = left.as_mut() else {
                        break;
                    };
                    match slot {
                        None => {
                            self.set_block_slot(half, n, Some(stack.clone()));
                            left = None;
                        }
                        Some(mut existing)
                            if existing.stacks_with(stack) && existing.count < items::max_stack_size(existing.item) =>
                        {
                            let room = items::max_stack_size(existing.item) - existing.count;
                            let add = room.min(stack.count);
                            existing.count += add;
                            stack.count -= add;
                            self.set_block_slot(half, n, Some(existing));
                            if stack.count == 0 {
                                left = None;
                            }
                        }
                        _ => {}
                    }
                }
                let done = left.is_none();
                self.mobs.get_mut(&id).unwrap().golem_set_held(left);
                if done {
                    self.golem_clear_after_success(id);
                } else {
                    self.golem_stop_target(id);
                }
            }
            _ => self.golem_stop_target(id),
        }
    }

    fn golem_stop_target(&mut self, id: i32) {
        self.golem_close_chest(id);
        let g = &mut self.mobs.get_mut(&id).unwrap().beh.fauna.golem;
        g.target = None;
        g.reached = 0;
        g.queuing = false;
        g.state = IDLE;
    }

    fn golem_clear_after_success(&mut self, id: i32) {
        self.golem_stop_target(id);
        self.mobs.get_mut(&id).unwrap().beh.fauna.golem.visited.clear();
    }

    /// `CopperGolem.mobInteract`. True when handled.
    pub(in crate::game) fn interact_copper_golem(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
        held: Option<&'static str>,
    ) -> bool {
        let at = self.mobs[&target].position;
        let player_at = self.players[i].position;
        if held.is_none()
            && let Some(stack) = self.mobs[&target].golem_held()
        {
            // `BehaviorUtils.throwItem` towards the player.
            let (dx, dz) = (player_at.x - at.x, player_at.z - at.z);
            let len = dx.hypot(dz).max(1.0e-6);
            let drop_at = Position { x: at.x, y: at.y + 1.0, z: at.z };
            self.spawn_item_raw(drop_at, stack, Velocity { x: dx / len * 0.3, y: 0.3, z: dz / len * 0.3 }, 10);
            self.mobs.get_mut(&target).unwrap().golem_set_held(None);
            return true;
        }
        let Some(item) = held else {
            return false;
        };
        let waxed = self.mobs[&target].golem_next_weather() == -2;
        if item == "minecraft:shears" {
            let antenna = self.mobs[&target].equipment("saddle").map(str::to_owned);
            if let Some(name) = antenna.filter(|n| items::id(n).is_some_and(|id| tags::item_has_tag(id, "shearable_from_copper_golem"))) {
                self.world_sound("entity.copper_golem.shear", at, 1.0, 1.0);
                if let Some(id) = items::id(&name) {
                    self.spawn_item_raw(Position { x: at.x, y: at.y + 1.5, z: at.z }, ItemStack::new(id, 1), Velocity::default(), 10);
                }
                let m = self.mobs.get_mut(&target).unwrap();
                if let Some(Tag::Compound(eq)) = m.common.extra.get("equipment").cloned() {
                    let mut eq = eq;
                    eq.0.remove("saddle");
                    m.common.extra.insert("equipment", Tag::Compound(eq));
                }
                self.wear_hand_tool(i, hand);
                return true;
            }
            return false;
        }
        if item == "minecraft:honeycomb" && !waxed {
            self.world_sound("item.honeycomb.wax_on", at, 1.0, 1.0);
            self.mobs.get_mut(&target).unwrap().golem_set_next_weather(-2);
            self.consume_hand_item(i, hand);
            return true;
        }
        let axe = items::id(item).is_some_and(|id| tags::item_has_tag(id, "axes"));
        if axe && waxed {
            self.world_sound("item.axe.scrape", at, 1.0, 1.0);
            self.mobs.get_mut(&target).unwrap().golem_set_next_weather(-1);
            self.wear_hand_tool(i, hand);
            return true;
        }
        if axe {
            let stage = self.mobs[&target].golem_stage();
            if stage > 0 {
                self.world_sound("item.axe.scrape", at, 1.0, 1.0);
                let m = self.mobs.get_mut(&target).unwrap();
                m.golem_set_next_weather(-1);
                m.golem_set_stage(stage - 1);
                self.wear_hand_tool(i, hand);
                return true;
            }
        }
        false
    }

    /// The item a dying golem carries drops (`setGuaranteedDrop(MAINHAND)`).
    pub(in crate::game) fn golem_drop_held(&mut self, id: i32) {
        self.golem_close_chest(id);
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        let (at, held) = (m.position, m.golem_held());
        if let Some(stack) = held {
            self.mobs.get_mut(&id).unwrap().golem_set_held(None);
            self.spawn_item_raw(at, stack, Velocity::default(), 10);
        }
    }
}
