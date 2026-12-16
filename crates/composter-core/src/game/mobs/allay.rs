//! The allay (`Allay`, `AllayAi`), reduced to its observable behaviour.
//!
//! * A player gives it an item (empty main hand of the allay): it keeps one copy as the thing it
//!   looks for and likes that player. Clicking it with an empty hand takes the item back (and
//!   throws what it carried).
//! * While it holds an item and is not on its 60 tick pickup cooldown, it flies to the nearest
//!   matching item entity within 32 blocks (speed 1.75) and collects it (reach 1 block). An item
//!   thrown by a player fires `thrown_item_picked_up_by_entity` for that player.
//! * With something collected it goes to the liked note block (heard within 16 blocks; forgotten
//!   after 600 ticks without a note) or else to the liked player (speed 2.25) and, within 3
//!   blocks, throws one item every 20 ticks towards it (velocity 0.2/0.3/0.2) and starts the
//!   pickup cooldown. A thrown item picked up by a player fires
//!   `thrown_item_picked_up_by_player` (and `allay_drop_item_on_block` fires at the throw).
//! * A liked player farther than 16 blocks is followed to within 4 blocks.
//! * A jukebox that starts playing within 10 blocks makes it dance; stopping (or the jukebox
//!   going) ends the dance. Dancing, amethyst shard in hand: the allay duplicates (6000 tick
//!   cooldown on both), hearts are shown (entity event 18).
//! * It heals 1 health every 10 ticks and never despawns.
//!
//! Not modelled: pathfinding around obstacles (it flies straight), the vibration delay of the
//! note block, and saving the liked player, note block and pickup cooldown
//! (the carried item is saved as the main-hand equipment).

use composter_data::{blocks, entities, items};
use composter_nbt::{Compound, Tag};
use composter_world::BlockPos;
use uuid::Uuid;

use super::super::Game;
use super::super::arrows::{stack_from_nbt, stack_to_nbt};
use super::super::phys::Bx;
use super::super::predicates::EntityFacts;
use super::super::triggers::Ctx;
use crate::session::{EntityStatus, GameMode, Hand, ItemStack, Position, Velocity, ViewUpdate};

pub(in crate::game) const NAME: &str = "minecraft:allay";
const DUPLICATION_COOLDOWN: i64 = 6000;
const PICKUP_COOLDOWN: u32 = 60;
const NOTE_MEMORY: u32 = 600;
const ITEM_RANGE: f64 = 32.0;
const JUKEBOX_RADIUS: f64 = 10.0;
const NOTE_RADIUS: f64 = 16.0;
const THROW_INTERVAL: u64 = 20;

#[derive(Default, Clone, Debug)]
pub(in crate::game) struct AllayState {
    /// The main-hand item: what the allay collects.
    pub held: Option<ItemStack>,
    /// The collected items (`inventory`, one slot).
    pub stored: Option<ItemStack>,
    pub liked_player: Option<Uuid>,
    /// `LIKED_NOTEBLOCK_POSITION` with its remaining cooldown ticks.
    pub note: Option<(BlockPos, u32)>,
    pub pickup_cooldown: u32,
    pub dancing: bool,
    pub jukebox: Option<BlockPos>,
    pub forced_dancing: bool,
    pub duplication_cooldown: i64,
    // A plugin can explicitly override DATA_CAN_DUPLICATE until the next cooldown change.
    pub duplication_blocked: bool,
    pub last_throw: u64,
}

impl AllayState {
    /// InventoryCarrier saves the collection slot separately from the main-hand filter.
    pub(super) fn store_inventory(&self, extra: &mut Compound) {
        if let Some(item) = self.stored.as_ref().and_then(stack_to_nbt) {
            extra.insert("Inventory", Tag::List(vec![Tag::Compound(item)]));
        } else {
            extra.0.remove("Inventory");
        }
    }

    pub(super) fn load_inventory(&mut self, extra: &Compound) {
        self.held = extra.get("equipment").and_then(Tag::as_compound)
            .and_then(|equipment| equipment.get("mainhand"))
            .and_then(Tag::as_compound).and_then(stack_from_nbt);
        if let Some(Tag::List(entries)) = extra.get("Inventory") {
            self.stored = entries.iter().filter_map(Tag::as_compound).find_map(stack_from_nbt);
        }
    }

    pub(in crate::game) fn set_cooldown(&mut self, ticks: i64) {
        self.duplication_cooldown = ticks;
        self.duplication_blocked = ticks != 0;
    }
}

/// Whether two stacks are the same item for the allay (`allayConsidersItemEqual`).
fn same_item(a: &ItemStack, b: &ItemStack) -> bool {
    // The hand is a filter, not a merge target. Vanilla compares only
    // item and PotionContents here; the collection slot still needs full equality.
    a.item == b.item && (a.meta == b.meta || crate::potion::contents_of(a) == crate::potion::contents_of(b))
}

fn set_mainhand(mob: &mut super::Mob, item: Option<&ItemStack>) {
    let mut equipment = match mob.common.extra.0.remove("equipment") {
        Some(Tag::Compound(c)) => c,
        _ => Compound::new(),
    };
    match item.and_then(stack_to_nbt) {
        Some(stack) => {
            equipment.insert("mainhand", stack);
        }
        None => {
            equipment.0.remove("mainhand");
        }
    }
    if !equipment.is_empty() {
        mob.common.extra.insert("equipment", equipment);
    }
}

fn centre(pos: BlockPos) -> Position {
    Position {
        x: f64::from(pos.x) + 0.5,
        y: f64::from(pos.y) + 0.5,
        z: f64::from(pos.z) + 0.5,
    }
}

fn dist(a: Position, b: Position) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)).sqrt()
}

impl Game {
    fn allay_state(&mut self, id: i32) -> Option<&mut AllayState> {
        self.mobs
            .get_mut(&id)
            .filter(|m| m.name == NAME)
            .map(|m| &mut m.beh.allay)
    }

    /// Stage the child with its real initial state. Natural spawns are published by
    /// the core. During a plugin call the extension is borrowed, so the Java side
    /// fires DUPLICATION once and either discards the child or resets the parent.
    fn new_allay_duplicate(&mut self, id: i32) -> Option<i32> {
        let source = self.mobs.get(&id)?;
        let child = self.create_fresh_mob(source.kind, source.position)?;
        let m = self.mobs.get_mut(&child)?;
        m.persistence_required = true;
        m.beh.allay.set_cooldown(DUPLICATION_COOLDOWN);
        Some(child)
    }

    /// Allay-specific Bukkit methods. Check the UUID as well as the numeric id in
    /// this dimension; an expired handle must not mutate the next occupant.
    pub(in crate::game) fn allay_op(&mut self, a: &[String]) -> Option<Vec<String>> {
        let [id, uuid, method, args @ ..] = a else { return None };
        let id: i32 = id.parse().ok()?;
        let mob = self.mobs.get(&id)?;
        if mob.name != NAME || mob.uuid != Uuid::parse_str(uuid).ok()?
            || mob.health <= 0.0 || mob.remove_at.is_some()
        {
            return None;
        }
        let st = &mob.beh.allay;
        match (method.as_str(), args) {
            ("isDancing", []) => return Some(vec![st.dancing.to_string()]),
            ("canDuplicate", []) => return Some(vec![(!st.duplication_blocked).to_string()]),
            ("getDuplicationCooldown", []) => return Some(vec![st.duplication_cooldown.to_string()]),
            ("getJukebox", []) => return Some(st.jukebox.map_or_else(Vec::new, |p| {
                vec![p.x.to_string(), p.y.to_string(), p.z.to_string()]
            })),
            ("setCanDuplicate", [value]) => {
                self.allay_state(id)?.duplication_blocked = !value.parse::<bool>().ok()?;
            }
            ("setDuplicationCooldown", [ticks]) => self.allay_state(id)?.set_cooldown(ticks.parse().ok()?),
            ("resetDuplicationCooldown", []) => self.allay_state(id)?.set_cooldown(DUPLICATION_COOLDOWN),
            ("startDancing", [x, y, z]) => {
                let p = BlockPos::new(x.parse().ok()?, y.parse().ok()?, z.parse().ok()?);
                if self.block_at(p).and_then(blocks::name) != Some("minecraft:jukebox") {
                    return Some(vec!["not_jukebox".into()]);
                }
                let st = self.allay_state(id)?;
                st.jukebox = Some(p);
                st.forced_dancing = false;
                st.dancing = true;
            }
            ("startDancing" | "stopDancing", []) => {
                let st = self.allay_state(id)?;
                st.jukebox = None;
                st.forced_dancing = method == "startDancing";
                st.dancing = st.forced_dancing;
            }
            ("duplicateAllay", []) => {
                let child = self.new_allay_duplicate(id)?;
                return Some(vec![child.to_string(), self.mobs[&child].uuid.to_string()]);
            }
            _ => return None,
        }
        Some(Vec::new())
    }

    fn allay_ids(&self) -> Vec<i32> {
        self.mobs
            .iter()
            .filter(|(_, m)| m.name == NAME && m.health > 0.0 && m.remove_at.is_none())
            .map(|(&id, _)| id)
            .collect()
    }

    /// A jukebox at `pos` started or stopped playing (`GameEvent.JUKEBOX_PLAY` / `STOP_PLAY`).
    pub(in crate::game) fn allay_jukebox_event(&mut self, pos: BlockPos, playing: bool) {
        for id in self.allay_ids() {
            let at = self.mobs[&id].position;
            if dist(at, centre(pos)) > JUKEBOX_RADIUS {
                continue;
            }
            let Some(st) = self.allay_state(id) else {
                continue;
            };
            if playing {
                if !st.dancing {
                    st.jukebox = Some(pos);
                    st.dancing = true;
                }
            } else if !st.forced_dancing && (st.jukebox == Some(pos) || st.jukebox.is_none()) {
                st.jukebox = None;
                st.dancing = false;
            }
        }
    }

    /// A note block at `pos` played (`GameEvent.NOTE_BLOCK_PLAY`, heard within 16 blocks).
    pub(in crate::game) fn allay_hear_note(&mut self, pos: BlockPos) {
        for id in self.allay_ids() {
            if dist(self.mobs[&id].position, centre(pos)) > NOTE_RADIUS {
                continue;
            }
            let Some(st) = self.allay_state(id) else {
                continue;
            };
            // `AllayAi.hearNoteblock`: only a new note block, or the liked one again, is remembered.
            if st.note.is_some_and(|(known, _)| known != pos) {
                continue;
            }
            // `EntityTargetBlockEvent`: a plugin may refuse the block or name another one.
            let mut target = pos;
            if self.listening() {
                let mut nums = vec![f64::from(id), f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)];
                if self.occur("entity_target_block", Vec::new(), &mut nums) {
                    continue;
                }
                if let [_, x, y, z] = nums[..] {
                    target = BlockPos::new(x as i32, y as i32, z as i32);
                }
            }
            if let Some(st) = self.allay_state(id).filter(|st| st.note.is_none_or(|(known, _)| known == target)) {
                st.note = Some((target, NOTE_MEMORY));
            }
        }
    }

    /// `Allay.mobInteract`. True if the click was an allay interaction.
    pub(in crate::game) fn interact_allay(&mut self, i: usize, id: i32, hand: Hand) -> bool {
        let slot = self.hand_slot(i, hand);
        let held_by_player = self.players[i].inventory[slot].clone();
        let uuid = self.players[i].profile.uuid;
        let Some(st) = self.allay_state(id) else {
            return false;
        };
        let dancing = st.dancing;
        let can_duplicate = !st.duplication_blocked;
        let has_item = st.held.is_some();
        let amethyst = held_by_player
            .as_ref()
            .is_some_and(|s| items::name(s.item) == Some("minecraft:amethyst_shard"));
        if dancing && amethyst && can_duplicate {
            let Some(child) = self.new_allay_duplicate(id) else {
                return true;
            };
            let at = self.mobs[&child].position;
            if self.publish_mob_spawn(child, at, Some("DUPLICATION")).is_none() {
                return true;
            }
            if let Some(st) = self.allay_state(id) {
                st.set_cooldown(DUPLICATION_COOLDOWN);
            }
            self.mob_status(id, EntityStatus::InLove);
            self.consume_hand_item(i, hand);
            return true;
        }
        if !has_item && let Some(mut give) = held_by_player.clone() {
            give.count = 1;
            self.consume_hand_item(i, hand);
            if let Some(m) = self.mobs.get_mut(&id) {
                set_mainhand(m, Some(&give));
                m.beh.allay.held = Some(give);
                m.beh.allay.liked_player = Some(uuid);
            }
            return true;
        }
        if has_item && hand == Hand::Main && held_by_player.is_none() {
            let (taken, stored, at) = {
                let m = self.mobs.get_mut(&id).expect("allay");
                let taken = m.beh.allay.held.take();
                let stored = m.beh.allay.stored.take();
                m.beh.allay.liked_player = None;
                set_mainhand(m, None);
                (taken, stored, m.position)
            };
            if let Some(stored) = stored {
                self.spawn_item_raw(at, stored, Velocity { x: 0.0, y: 0.2, z: 0.0 }, 10);
            }
            if let Some(taken) = taken {
                let left = super::super::inventory::add_to_main(&mut self.players[i], taken.clone());
                if left > 0 {
                    self.throw_stack(i, taken);
                }
                self.flush_slots(i);
            }
            return true;
        }
        false
    }

    /// One tick of an allay.
    pub(in crate::game) fn tick_allay(&mut self, id: i32) {
        let ticks = self.ticks;
        let (position, height) = {
            let m = &self.mobs[&id];
            (m.position, m.height)
        };
        // Housekeeping: healing, cooldowns, the dance.
        let jukebox_gone = {
            let jb = self.mobs[&id].beh.allay.jukebox;
            jb.is_some_and(|pos| {
                dist(position, centre(pos)) > JUKEBOX_RADIUS
                    || self.block_at(pos).and_then(blocks::name) != Some("minecraft:jukebox")
            })
        };
        {
            let m = self.mobs.get_mut(&id).expect("allay");
            if ticks.is_multiple_of(10) {
                m.health = (m.health + 1.0).min(m.attributes.health);
            }
            let st = &mut m.beh.allay;
            st.pickup_cooldown = st.pickup_cooldown.saturating_sub(1);
            if st.duplication_cooldown > 0 {
                st.set_cooldown(st.duplication_cooldown - 1);
            }
            if let Some((pos, left)) = st.note {
                st.note = (left > 1).then_some((pos, left - 1));
            }
            if st.dancing && !st.forced_dancing && ticks.is_multiple_of(20)
                && (jukebox_gone || st.jukebox.is_none())
            {
                st.dancing = false;
                st.jukebox = None;
            }
        }
        let st = self.mobs[&id].beh.allay.clone();
        let eye = Position {
            y: position.y + height * 0.65,
            ..position
        };
        let liked = st.liked_player.and_then(|u| {
            let i = self.player_index(u)?;
            let p = &self.players[i];
            (matches!(p.game_mode, GameMode::Survival | GameMode::Creative)
                && !p.dead
                && dist(p.position, position) < 64.0)
                .then_some((i, p.position))
        });
        // What to head for, and how fast.
        let mut goal: Option<(Position, f64)> = None;
        let mut wants_item = None;
        if let Some(held) = &st.held
            && st.pickup_cooldown == 0
            && self.rule(composter_world::gamerules::Rule::MobGriefing)
            && st.stored.as_ref().is_none_or(|s| s.count < items::max_stack_size(s.item))
        {
            wants_item = self
                .items
                .iter()
                .filter(|(_, it)| {
                    it.pickup_delay == 0 && same_item(&it.stack, held)
                        && st.stored.as_ref().is_none_or(|s| s.stacks_with(&it.stack))
                })
                .map(|(&iid, it)| (dist(it.position, position), iid, it.position))
                .filter(|(d, _, _)| *d <= ITEM_RANGE)
                .min_by(|a, b| a.0.total_cmp(&b.0));
        }
        if let Some((_, iid, at)) = wants_item {
            goal = Some((at, 1.75));
            if dist(at, position) < 1.5 {
                self.allay_pick_up(id, iid);
            }
        } else if st.stored.is_some() {
            let target = match st.note {
                Some((pos, _))
                    if dist(centre(pos), position) < 32.0
                        && self.block_at(pos).and_then(blocks::name)
                            == Some("minecraft:note_block") =>
                {
                    Some(centre(BlockPos::new(pos.x, pos.y + 1, pos.z)))
                }
                _ => liked.map(|(_, p)| Position {
                    y: p.y + 0.9,
                    ..p
                }),
            };
            if let Some(target) = target {
                goal = Some((target, 2.25));
                if dist(target, eye) < 3.0 && ticks >= st.last_throw + THROW_INTERVAL {
                    self.allay_throw(id, target, liked.map(|(i, _)| i));
                }
            }
        } else if let Some((_, p)) = liked
            && dist(p, position) > 16.0
        {
            goal = Some((p, 2.25));
        }
        let motion = match goal {
            Some((at, speed)) => {
                // `FlyingPathNavigation.moveTo`: fly along the path around obstacles; the
                // straight line is the fallback when no path exists.
                let at = self
                    .nav_steer(id, at, speed, 1, false)
                    .map_or(at, |steer| steer.waypoint);
                let d = dist(at, position).max(1.0e-6);
                let step = (0.1 * speed * 1.2_f64).min(d);
                [
                    (at.x - position.x) / d * step,
                    (at.y - position.y) / d * step,
                    (at.z - position.z) / d * step,
                ]
            }
            None => {
                let m = self.mobs.get_mut(&id).expect("allay");
                if ticks >= m.wander_until {
                    m.heading = if m.heading.is_none() {
                        Some(self.rng.range(-std::f64::consts::PI, std::f64::consts::PI))
                    } else {
                        None
                    };
                    m.wander_until = ticks + 30 + u64::from(self.rng.below(60));
                }
                match m.heading {
                    Some(h) => [h.cos() * 0.05, 0.0, h.sin() * 0.05],
                    None => [0.0; 3],
                }
            }
        };
        let body: Bx = self.mobs[&id].bbox();
        self.move_with_collision(id, body, motion, false);
        if let Some(m) = self.mobs.get_mut(&id)
            && let Some((at, _)) = goal
        {
            m.rotation.yaw = ((at.z - position.z).atan2(at.x - position.x)).to_degrees() as f32 - 90.0;
        }
    }

    /// `InventoryCarrier.pickUpItem`: takes what fits of item entity `iid`.
    fn allay_pick_up(&mut self, id: i32, iid: i32) {
        if !self.rule(composter_world::gamerules::Rule::MobGriefing) {
            return;
        }
        let Some(item) = self.items.get(&iid) else {
            return;
        };
        let thrower = item.thrower;
        let stack = item.stack.clone();
        let max = items::max_stack_size(stack.item);
        let have = self.mobs[&id].beh.allay.stored.as_ref().map_or(0, |s| s.count);
        let room = max.saturating_sub(have);
        let take = room.min(stack.count);
        if take == 0 {
            return;
        }
        let mut part = stack;
        part.count = take;
        {
            let st = &mut self.mobs.get_mut(&id).expect("allay").beh.allay;
            match &mut st.stored {
                Some(s) => s.count += take,
                None => st.stored = Some(part.clone()),
            }
        }
        let collector = id;
        for p in &mut self.players {
            if p.visible.contains(&iid) {
                p.send(ViewUpdate::ItemPickup {
                    item: iid,
                    collector,
                    count: take,
                });
            }
        }
        let item = self.items.get_mut(&iid).expect("checked");
        item.stack.count -= take;
        if item.stack.count == 0 {
            self.items.remove(&iid);
        }
        if let Some(player) = thrower.and_then(|u| self.player_index(u))
            && let Some(facts) = self.mob_facts(id)
        {
            self.fire_trigger(
                player,
                "thrown_item_picked_up_by_entity",
                &Ctx {
                    item: Some(part),
                    entities: vec![("entity", facts)],
                    ..Default::default()
                },
            );
        }
    }

    /// `AllayAi.throwItem`: one item flies towards `target`.
    fn allay_throw(&mut self, id: i32, target: Position, liked: Option<usize>) {
        let (uuid, position, height) = {
            let m = &self.mobs[&id];
            (m.uuid, m.position, m.height)
        };
        let Some(mut one) = self.mobs.get_mut(&id).and_then(|m| {
            let st = &mut m.beh.allay;
            let stack = st.stored.as_mut()?;
            let mut one = stack.clone();
            one.count = 1;
            stack.count -= 1;
            if stack.count == 0 {
                st.stored = None;
            }
            st.pickup_cooldown = PICKUP_COOLDOWN;
            st.last_throw = self.ticks;
            Some(one)
        }) else {
            return;
        };
        one.count = 1;
        let hand = Position {
            y: position.y + height * 0.65 - 0.2,
            ..position
        };
        let aim = [target.x - position.x, target.y + 1.0 - position.y, target.z - position.z];
        let len = (aim[0] * aim[0] + aim[1] * aim[1] + aim[2] * aim[2]).sqrt().max(1.0e-6);
        let velocity = Velocity {
            x: aim[0] / len * 0.2,
            y: aim[1] / len * 0.3,
            z: aim[2] / len * 0.2,
        };
        if let Some(entity) = self.spawn_item_raw(hand, one.clone(), velocity, 10)
            && let Some(item) = self.items.get_mut(&entity)
        {
            item.thrower = Some(uuid);
        }
        if let Some(player) = liked {
            let below = BlockPos::new(
                target.x.floor() as i32,
                target.y.floor() as i32 - 1,
                target.z.floor() as i32,
            );
            let block = self.block_at(below);
            self.fire_trigger(
                player,
                "allay_drop_item_on_block",
                &Ctx {
                    origin: Some([
                        f64::from(below.x) + 0.5,
                        f64::from(below.y) + 0.5,
                        f64::from(below.z) + 0.5,
                    ]),
                    block,
                    tool: Some(one),
                    ..Default::default()
                },
            );
        }
    }

    /// `ItemEntity.playerTouch`: a stack thrown by a mob (an allay) was picked up by player `i`.
    pub(in crate::game) fn trigger_thrown_item_picked_up(
        &mut self,
        i: usize,
        thrower: Uuid,
        stack: ItemStack,
    ) {
        let Some(id) = self.mobs.iter().find(|(_, m)| m.uuid == thrower).map(|(&id, _)| id) else {
            return;
        };
        let Some(facts) = self.mob_facts(id) else {
            return;
        };
        let facts: EntityFacts = facts;
        self.fire_trigger(
            i,
            "thrown_item_picked_up_by_player",
            &Ctx {
                item: Some(stack),
                entities: vec![("entity", facts)],
                ..Default::default()
            },
        );
    }

    /// The kind id of the allay.
    #[allow(dead_code)]
    pub(in crate::game) fn allay_kind() -> Option<u32> {
        entities::id(NAME)
    }
}
