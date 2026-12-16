//! Armor stands (`ArmorStand`, `ArmorStandItem`).
//!
//! A stand is kept next to the item frames in `Game::hangings` (as `Decor::ArmorStand`): it
//! shares their entity plumbing (views, explosions, melee and interaction routing, dimension
//! swaps, storage) and adds what a stand needs on top, which is here.
//!
//! * **Placing** (`ArmorStandItem.useOn`): not on the underside of a block; the stand stands on
//!   the bottom centre of the cell in front of the face, 0.5 x 1.975 blocks, in a cell with no
//!   block collision and no entity; it faces the way the player does snapped to 45 degrees
//!   (`floor((wrapDegrees(yaw - 180) + 22.5) / 45) * 45`). The `entity_data` component of the
//!   item sets `Invisible`, `Small`, `ShowArms`, `NoBasePlate`, `Marker`, `DisabledSlots` and `Pose`.
//! * **Equipment** (`ArmorStand.interact`): a hand-held item goes into the slot it is equippable
//!   in (a hand slot needs `ShowArms`); an empty hand takes the item of the slot clicked (by the
//!   height of the click); `DisabledSlots` bit `slot` locks a slot, bit `slot + 8` forbids taking
//!   from it and `slot + 16` forbids putting into it. A stack of more than one is split.
//!   Markers and name tags are left alone.
//! * **Damage** (`hurtServer`): a player's blow wobbles the stand; a second one within 5 ticks
//!   breaks it and drops the stand and everything it holds. Creative players break it at once and
//!   nothing drops. Arrows, tridents, fireballs, wither skulls and wind charges break it right
//!   away; an explosion breaks it and drops only its equipment (invisible stands ignore every
//!   damage but `/kill`); fire sets it alight, burning does 4 damage a second and breaks it when
//!   it has used up its 20 health.
//! * **Physics**: unless it is a marker it falls (`gravity 0.08`, drag 0.98) and rests on blocks.

use composter_data::items::{self, EquipSlot};
use composter_data::blocks;
use composter_nbt::Tag;
use composter_world::{ArmorStandData, BlockPos, EntityCommon, EntityData, EntityRecord, WORLD_MIN_Y};

use super::hanging::{Decor, Hanging, HangingHit};
use super::items::player_box;
use super::phys::{Bx, collide, swept};
use super::Game;
use crate::session::{
    ArmorStandSpawn, EntityStatus, GameMode, Hand, ItemStack, Position, Slot, ViewUpdate,
};
use composter_world::gamerules::Rule;

/// `ArmorStand.DEFAULT_*_POSE`: head, body, left arm, right arm, left leg, right leg.
pub(in crate::game) const DEFAULT_POSE: [[f32; 3]; 6] = [
    [0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0],
    [-10.0, 0.0, -10.0],
    [-15.0, 0.0, 10.0],
    [-1.0, 0.0, -1.0],
    [1.0, 0.0, 1.0],
];

/// Equipment slots in storage order.
pub(in crate::game) const MAIN_HAND: usize = 0;
pub(in crate::game) const OFF_HAND: usize = 1;
pub(in crate::game) const FEET: usize = 2;
pub(in crate::game) const LEGS: usize = 3;
pub(in crate::game) const CHEST: usize = 4;
pub(in crate::game) const HEAD: usize = 5;

/// `EquipmentSlot.getFilterBit(0)` of each slot (`DisabledSlots` bit numbers).
const FILTER_FLAG: [u32; 6] = [0, 5, 1, 2, 3, 4];
/// `ArmorStand.WOBBLE_TIME`.
const WOBBLE_TICKS: u64 = 5;
/// `LivingEntity` gravity.
const GRAVITY: f64 = 0.08;
const MAX_HEALTH: f32 = 20.0;

#[derive(Debug, Clone, PartialEq)]
pub(in crate::game) struct Stand {
    /// The feet.
    pub at: Position,
    pub yaw: f32,
    pub equipment: [Option<ItemStack>; 6],
    pub health: f32,
    pub invisible: bool,
    pub small: bool,
    pub show_arms: bool,
    pub no_base_plate: bool,
    pub marker: bool,
    pub disabled_slots: i32,
    pub pose: [[f32; 3]; 6],
    /// The game tick of the last blow that did not break it (`lastHit`).
    pub last_hit: Option<u64>,
    /// Remaining burning ticks.
    pub fire: i32,
    pub fall_speed: f64,
    pub on_ground: bool,
}

impl Stand {
    pub fn new(at: Position, yaw: f32) -> Self {
        Self {
            at,
            yaw,
            equipment: Default::default(),
            health: MAX_HEALTH,
            invisible: false,
            small: false,
            show_arms: false,
            no_base_plate: false,
            marker: false,
            disabled_slots: 0,
            pose: DEFAULT_POSE,
            last_hit: None,
            fire: 0,
            fall_speed: 0.0,
            on_ground: false,
        }
    }

    /// `(width, height)` of the box: 0.5 x 1.975, half of it for a small stand, none for a marker.
    pub fn size(&self) -> (f64, f64) {
        if self.marker {
            (0.0, 0.0)
        } else if self.small {
            (f64::from(0.5_f32) * 0.5, f64::from(1.975_f32) * 0.5)
        } else {
            (f64::from(0.5_f32), f64::from(1.975_f32))
        }
    }

    pub fn bbox(&self) -> Bx {
        let (width, height) = self.size();
        Bx::around(self.at, width, height)
    }

    /// `ArmorStand.isDisabled`.
    pub fn is_disabled(&self, slot: usize) -> bool {
        self.disabled_slots & (1 << FILTER_FLAG[slot]) != 0
            || (slot <= OFF_HAND && !self.show_arms)
    }

    pub fn spawn(&self) -> ArmorStandSpawn {
        ArmorStandSpawn {
            small: self.small,
            show_arms: self.show_arms,
            no_base_plate: self.no_base_plate,
            marker: self.marker,
            invisible: self.invisible,
            on_fire: self.fire > 0,
            pose: self.pose,
            equipment: self.equipment.clone(),
            custom_name: None,
            name_visible: false,
        }
    }

    pub fn to_data(&self) -> ArmorStandData {
        ArmorStandData {
            equipment: self.equipment.clone(),
            health: self.health,
            invisible: self.invisible,
            small: self.small,
            show_arms: self.show_arms,
            no_base_plate: self.no_base_plate,
            marker: self.marker,
            disabled_slots: self.disabled_slots,
            pose: self.pose,
        }
    }
}

/// How the entity-data compound of an armor stand item reads a float list.
fn angles(tag: &Tag) -> Option<[f32; 3]> {
    let Tag::List(list) = tag else {
        return None;
    };
    let value = |t: &Tag| match t {
        Tag::Float(v) => Some(*v),
        Tag::Double(v) => Some(*v as f32),
        _ => None,
    };
    let [x, y, z] = list.as_slice() else {
        return None;
    };
    Some([value(x)?, value(y)?, value(z)?])
}

/// `EquipmentSlot` the item is equippable in on a stand (`getEquipmentSlotForItem` without the
/// disabled check), as an index into the equipment array.
fn equippable_slot(item: u32) -> usize {
    match items::equipment_slot(item) {
        Some(EquipSlot::Head) => HEAD,
        Some(EquipSlot::Chest) => CHEST,
        Some(EquipSlot::Legs) => LEGS,
        Some(EquipSlot::Feet) => FEET,
        _ => MAIN_HAND,
    }
}

/// The sound of equipping armor (`Equippable.equipSound`).
fn equip_sound(item: u32) -> &'static str {
    let name = items::name(item).unwrap_or("").trim_start_matches("minecraft:");
    match name.split('_').next().unwrap_or("") {
        "leather" => "item.armor.equip_leather",
        "chainmail" => "item.armor.equip_chain",
        "iron" => "item.armor.equip_iron",
        "golden" => "item.armor.equip_gold",
        "diamond" => "item.armor.equip_diamond",
        "netherite" => "item.armor.equip_netherite",
        "copper" => "item.armor.equip_copper",
        "turtle" => "item.armor.equip_turtle",
        "elytra" => "item.armor.equip_elytra",
        _ => "item.armor.equip_generic",
    }
}

impl Hanging {
    pub(in crate::game) fn stand(&self) -> Option<&Stand> {
        match &self.decor {
            Decor::ArmorStand(stand) => Some(stand),
            _ => None,
        }
    }
}

impl Game {
    /// The cell an item used on `face` of `clicked` places into (`BlockPlaceContext.getClickedPos`).
    pub(super) fn placement_cell(&self, clicked: BlockPos, face: composter_world::Face) -> BlockPos {
        if self.block_at(clicked).is_some_and(blocks::is_replaceable) {
            clicked
        } else {
            face.offset(clicked)
        }
    }

    /// Whether any entity's box touches `bx` (`Level.getEntities(null, box)`).
    pub(super) fn entity_in_box(&self, bx: &Bx) -> bool {
        self.players
            .iter()
            .any(|p| p.here && !p.closing && p.game_mode != GameMode::Spectator && player_box(p).intersects(bx))
            || self.mobs.values().any(|m| m.alive() && m.bbox().intersects(bx))
            || self.items.values().any(|i| i.bbox().intersects(bx))
            || self.hangings.values().any(|h| h.bbox().intersects(bx))
            || self.vehicles.values().any(|v| v.bbox().intersects(bx))
            || self.crystals.values().any(|c| c.bbox().intersects(bx))
            || self.tnts.values().any(|t| t.bbox().intersects(bx))
            || self.falling.values().any(|f| f.bbox().intersects(bx))
            || self.orbs.values().any(|o| o.bbox().intersects(bx))
    }

    /// `ArmorStandItem.useOn` for an armor stand held in `hand`, used on `face` of `clicked`.
    pub(super) fn use_armor_stand_item(
        &mut self,
        i: usize,
        hand: Hand,
        clicked: BlockPos,
        face: composter_world::Face,
    ) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].clone() else {
            return false;
        };
        if items::name(stack.item) != Some("minecraft:armor_stand") {
            return false;
        }
        if !matches!(
            self.players[i].game_mode,
            GameMode::Survival | GameMode::Creative
        ) || face == composter_world::Face::Down
        {
            return true;
        }
        let cell = self.placement_cell(clicked, face);
        let feet = Position {
            x: f64::from(cell.x) + 0.5,
            y: f64::from(cell.y),
            z: f64::from(cell.z) + 0.5,
        };
        let mut stand = Stand::new(feet, 0.0);
        let bx = stand.bbox();
        if !self.free_of_blocks(&bx) || self.entity_in_box(&bx) {
            return true;
        }
        let player_yaw = self.players[i].rotation.yaw;
        stand.yaw = (((wrap_degrees(player_yaw - 180.0) + 22.5) / 45.0).floor() * 45.0) as f32;
        let mut common = EntityCommon::default();
        if let Some(data) = crate::maps::entity_data(&stack) {
            let flag = |key: &str| {
                data.get(key).and_then(|t| match t {
                    Tag::Byte(b) => Some(*b != 0),
                    _ => None,
                })
            };
            stand.invisible = flag("Invisible").unwrap_or(false);
            stand.small = flag("Small").unwrap_or(false);
            stand.show_arms = flag("ShowArms").unwrap_or(false);
            stand.no_base_plate = flag("NoBasePlate").unwrap_or(false);
            stand.marker = flag("Marker").unwrap_or(false);
            if let Some(Tag::Int(v)) = data.get("DisabledSlots") {
                stand.disabled_slots = *v;
            }
            if let Some(Tag::Compound(pose)) = data.get("Pose") {
                for (index, key) in ["Head", "Body", "LeftArm", "RightArm", "LeftLeg", "RightLeg"]
                    .iter()
                    .enumerate()
                {
                    if let Some(a) = pose.get(key).and_then(angles) {
                        stand.pose[index] = a;
                    }
                }
            }
            if flag("Invulnerable").unwrap_or(false) {
                common.invulnerable = true;
            }
        }
        let mut hanging = self.new_hanging(
            BlockPos::new(
                feet.x.floor() as i32,
                feet.y.floor() as i32,
                feet.z.floor() as i32,
            ),
            composter_world::Face::South,
            Decor::ArmorStand(Box::new(stand)),
        );
        hanging.common = common;
        hanging.synced = hanging.appearance();
        hanging.synced_state = hanging.sync_state();
        let id = self.alloc_entity_id();
        self.hangings.insert(id, hanging);
        // `EntityPlaceEvent`: a cancelled stand is taken back and the item stays.
        if !self.entity_place_allowed(id, i, hand, clicked, face) {
            self.hangings.remove(&id);
            return true;
        }
        self.block_sound(cell, "entity.armor_stand.place", 0.75, 0.8, None);
        self.consume_hand_item(i, hand);
        true
    }

    /// `ArmorStand.interact`. `location` is the click point relative to the stand's feet.
    pub(super) fn interact_stand(
        &mut self,
        i: usize,
        id: i32,
        hand: Hand,
        location: Option<[f64; 3]>,
    ) -> bool {
        let slot = self.hand_slot(i, hand);
        let held = self.players[i].inventory[slot].clone();
        let Some(h) = self.hangings.get(&id) else {
            return false;
        };
        let Some(stand) = h.stand() else {
            return false;
        };
        let name_tag = held
            .as_ref()
            .is_some_and(|s| items::name(s.item) == Some("minecraft:name_tag"));
        if stand.marker || name_tag {
            return false;
        }
        if self.players[i].game_mode == GameMode::Spectator {
            return true;
        }
        let creative = self.players[i].game_mode == GameMode::Creative;
        let slot_for_item = held
            .as_ref()
            .map(|s| equippable_slot(s.item))
            .filter(|&s| !stand.is_disabled(s))
            .unwrap_or(MAIN_HAND);
        let target = match &held {
            None => {
                let clicked = clicked_slot(stand, location.map_or(0.0, |l| l[1]));
                let target = if stand.is_disabled(clicked) {
                    slot_for_item
                } else {
                    clicked
                };
                if stand.equipment[target].is_none() {
                    return false;
                }
                target
            }
            Some(_) => {
                if stand.is_disabled(slot_for_item) {
                    return true;
                }
                if slot_for_item <= OFF_HAND && !stand.show_arms {
                    return true;
                }
                slot_for_item
            }
        };
        let player_stack = held;
        if self.listening() {
            // PlayerArmorStandManipulateEvent: the slot, the player's item and the stand's item; cancelling leaves both alone.
            let uuid = self.players[i].profile.uuid.to_string();
            let stand_item = self.hangings.get(&id).and_then(|h| h.stand()).and_then(|s| s.equipment[target].clone());
            let mut stacks = vec![player_stack.clone(), stand_item];
            let mut nums = vec![f64::from(id), target as f64, f64::from(u8::from(hand == Hand::Off))];
            if self.occur_stacks("armor_stand_manipulate", vec![uuid], &mut nums, &mut stacks) {
                return true;
            }
        }
        let Some(stand) = self.hangings.get_mut(&id).and_then(|h| match &mut h.decor {
            Decor::ArmorStand(s) => Some(s),
            _ => None,
        }) else {
            return false;
        };
        let current = stand.equipment[target].clone();
        if current.is_some() && stand.disabled_slots & (1 << (FILTER_FLAG[target] + 8)) != 0 {
            return false;
        }
        if current.is_none() && stand.disabled_slots & (1 << (FILTER_FLAG[target] + 16)) != 0 {
            return false;
        }
        let new_hand: Option<Option<ItemStack>> = match &player_stack {
            Some(held) if creative && current.is_none() => {
                let mut one = held.clone();
                one.count = 1;
                stand.equipment[target] = Some(one);
                None
            }
            Some(held) if held.count > 1 => {
                if current.is_some() {
                    return false;
                }
                let mut one = held.clone();
                one.count = 1;
                stand.equipment[target] = Some(one);
                let mut rest = held.clone();
                rest.count -= 1;
                Some(Some(rest))
            }
            _ => {
                stand.equipment[target] = player_stack.clone();
                Some(current)
            }
        };
        let placed = stand.equipment[target].clone();
        let at = stand.at;
        if let Some(hand_stack) = new_hand {
            self.players[i].put_slot(Slot::Inventory(slot as u8), hand_stack);
        }
        if let Some(item) = placed.filter(|_| target >= FEET) {
            self.world_sound(equip_sound(item.item), at, 1.0, 1.0);
        }
        true
    }

    /// `ArmorStand.hurtServer`. Returns whether the blow counted.
    pub(super) fn hurt_stand(&mut self, id: i32, hit: HangingHit) -> bool {
        let Some(h) = self.hangings.get(&id) else {
            return false;
        };
        let Some(stand) = h.stand() else {
            return false;
        };
        let invulnerable = h.common.invulnerable;
        let (invisible, marker) = (stand.invisible, stand.marker);
        let creative = matches!(hit, HangingHit::Player(i) if self.players[i].game_mode == GameMode::Creative);
        if let HangingHit::Player(i) = hit
            && self.players[i].game_mode == GameMode::Adventure
        {
            // `mayBuild` is false in adventure mode.
            return false;
        }
        if invulnerable || invisible || marker {
            return false;
        }
        match hit {
            HangingHit::Explosion => {
                if self.stand_may_break(id) {
                    self.broken_by_anything(id);
                }
                true
            }
            HangingHit::Fire => {
                let burning = self.hangings.get(&id).and_then(Hanging::stand).is_some_and(|s| s.fire > 0);
                if burning {
                    self.stand_damage(id, 0.15);
                } else if let Some(Decor::ArmorStand(s)) = self.hangings.get_mut(&id).map(|h| &mut h.decor) {
                    s.fire = 100;
                }
                false
            }
            HangingHit::Burn => {
                let healthy = self.hangings.get(&id).and_then(Hanging::stand).is_some_and(|s| s.health > 0.5);
                if healthy {
                    self.stand_damage(id, 4.0);
                }
                false
            }
            HangingHit::Other => false,
            HangingHit::Projectile | HangingHit::Player(_) => {
                let always_kills = hit == HangingHit::Projectile;
                if !self.stand_may_break(id) {
                    return false;
                }
                if creative {
                    self.break_sound(id);
                    self.stand_particles(id);
                    self.remove_stand(id);
                    return true;
                }
                let now = self.ticks;
                let fresh = self
                    .hangings
                    .get(&id)
                    .and_then(Hanging::stand)
                    .is_some_and(|s| s.last_hit.is_none_or(|t| now - t > WOBBLE_TICKS));
                if fresh && !always_kills {
                    if let Some(Decor::ArmorStand(s)) = self.hangings.get_mut(&id).map(|h| &mut h.decor) {
                        s.last_hit = Some(now);
                    }
                    self.stand_hit_wobble(id);
                } else {
                    self.broken_by_player(id);
                    self.stand_particles(id);
                    self.remove_stand(id);
                }
                true
            }
        }
    }

    fn stand_hit_wobble(&mut self, id: i32) {
        let Some(stand) = self.hangings.get(&id).and_then(Hanging::stand) else {
            return;
        };
        let at = stand.at;
        // The client plays `entity.armor_stand.hit` itself on entity event 32; Bedrock is told
        // with a hurt event and the sound below.
        let chunk = at.chunk();
        for p in &mut self.players {
            if p.here && p.visible.contains(&id) && p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::EntityStatus {
                    entity_id: id,
                    status: EntityStatus::ArmorStandHit,
                });
            }
        }
    }

    fn break_sound(&mut self, id: i32) {
        if let Some(stand) = self.hangings.get(&id).and_then(Hanging::stand) {
            let at = stand.at;
            self.world_sound("entity.armor_stand.break", at, 1.0, 1.0);
        }
    }

    /// `showBreakingParticles` has no counterpart for the clients that matter; the break sound
    /// is what both editions hear.
    fn stand_particles(&mut self, _id: i32) {}

    /// `ArmorStand.brokenByPlayer`: the stand itself, then everything it holds.
    fn broken_by_player(&mut self, id: i32) {
        let Some(h) = self.hangings.get(&id) else {
            return;
        };
        let pos = h.pos;
        if let Some(item) = items::id("minecraft:armor_stand") {
            self.spawn_block_drop(pos, ItemStack::new(item, 1));
        }
        self.broken_by_anything(id);
    }

    /// `ArmorStand.brokenByAnything`: the sound, the equipment and the end.
    fn broken_by_anything(&mut self, id: i32) {
        self.break_sound(id);
        let Some(h) = self.hangings.get_mut(&id) else {
            return;
        };
        let above = BlockPos::new(h.pos.x, h.pos.y + 1, h.pos.z);
        let mut dropped = Vec::new();
        if let Decor::ArmorStand(stand) = &mut h.decor {
            for slot in &mut stand.equipment {
                if let Some(stack) = slot.take() {
                    dropped.push(stack);
                }
            }
        }
        if self.rule(Rule::EntityDrops) {
            for stack in dropped {
                self.spawn_block_drop(above, stack);
            }
        }
        self.remove_stand(id);
    }

    /// `ArmorStand.causeDamage`.
    fn stand_damage(&mut self, id: i32, damage: f32) {
        let Some(Decor::ArmorStand(stand)) = self.hangings.get_mut(&id).map(|h| &mut h.decor)
        else {
            return;
        };
        stand.health -= damage;
        if stand.health <= 0.5 {
            self.broken_by_anything(id);
        }
    }

    /// `kill`: the stand is removed and whoever sits on it gets off.
    pub(super) fn remove_stand(&mut self, id: i32) {
        if let Some(h) = self.hangings.remove(&id) {
            self.cmd.tags.remove(&h.uuid);
            let holder = h.uuid.to_string();
            let board = &mut self.world.scoreboard;
            let mut changed = board.reset_score(&holder, None);
            for team in &mut board.teams {
                changed |= team.members.remove(&holder);
            }
            if changed {
                self.board_changed();
            }
        }
        self.rides.forget(id);
    }

    /// Whether a plugin lets the stand break.
    fn stand_may_break(&mut self, id: i32) -> bool {
        let Some(pos) = self.hangings.get(&id).map(|h| h.pos) else {
            return false;
        };
        let mut event = crate::extension::Event::HangingBreak {
            entity_id: id,
            pos,
            cancelled: false,
        };
        self.fire(&mut event);
        !matches!(
            event,
            crate::extension::Event::HangingBreak {
                cancelled: true,
                ..
            }
        )
    }

    /// One tick of a stand: gravity, fire.
    pub(super) fn tick_stand(&mut self, id: i32) {
        let Some(h) = self.hangings.get(&id) else {
            return;
        };
        let Some(stand) = h.stand() else {
            return;
        };
        if !self.chunks.is_loaded(stand.at.chunk()) {
            return;
        }
        // Gravity (`LivingEntity.travel` with no input): the move uses the speed of the last tick
        // (tiny speeds dropped by `aiStep`), then `y = (y - 0.08) * 0.98` from 0 after a landing.
        if !stand.marker {
            let body = stand.bbox();
            let speed = if stand.fall_speed.abs() < 0.003 { 0.0 } else { stand.fall_speed };
            let region = swept(&body, [0.0, speed, 0.0]).inflate(0.0, 0.0, 0.0);
            let mut obstacles = Vec::new();
            self.gather_collision(&region, None, &mut obstacles);
            let moved = collide(&body, [0.0, speed, 0.0], &obstacles)[1];
            let grounded = moved != speed && speed < 0.0;
            let after = if moved != speed { 0.0 } else { speed };
            if let Some(Decor::ArmorStand(s)) = self.hangings.get_mut(&id).map(|h| &mut h.decor) {
                s.at.y += moved;
                s.fall_speed = (after - GRAVITY) * 0.98;
                s.on_ground = grounded;
            }
            if let Some(h) = self.hangings.get_mut(&id)
                && let Some(s) = h.stand()
            {
                let at = s.at;
                h.pos = BlockPos::new(at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32);
            }
        }
        let Some(stand) = self.hangings.get(&id).and_then(Hanging::stand) else {
            return;
        };
        if stand.at.y < f64::from(WORLD_MIN_Y) - 64.0 {
            self.remove_stand(id);
            return;
        }
        // Fire and lava ignite it; water puts it out; burning hurts every second.
        let body = stand.bbox().inflate(-1.0e-3, -1.0e-3, -1.0e-3);
        let (mut in_fire, mut in_water) = (false, false);
        let (x0, x1) = (body.min[0].floor() as i32, body.max[0].floor() as i32);
        let (y0, y1) = (body.min[1].floor() as i32, body.max[1].floor() as i32);
        let (z0, z1) = (body.min[2].floor() as i32, body.max[2].floor() as i32);
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    let Some(state) = self.block_at(BlockPos::new(x, y, z)) else {
                        continue;
                    };
                    if matches!(
                        blocks::name(state),
                        Some("minecraft:fire" | "minecraft:soul_fire")
                    ) {
                        in_fire = true;
                    }
                    if let Some(fluid) = blocks::fluid(state) {
                        match fluid.kind {
                            blocks::FluidKind::Lava => in_fire = true,
                            blocks::FluidKind::Water => in_water = true,
                        }
                    }
                }
            }
        }
        if in_water {
            if let Some(Decor::ArmorStand(s)) = self.hangings.get_mut(&id).map(|h| &mut h.decor) {
                s.fire = 0;
            }
        } else if in_fire {
            self.hurt_stand(id, HangingHit::Fire);
        }
        let Some(stand) = self.hangings.get_mut(&id).and_then(|h| match &mut h.decor {
            Decor::ArmorStand(s) => Some(s),
            _ => None,
        }) else {
            return;
        };
        if stand.fire > 0 {
            stand.fire -= 1;
            if stand.fire % 20 == 0 {
                self.hurt_stand(id, HangingHit::Burn);
            }
        }
    }

    /// Bukkit equipment writes bypass player interaction locks, but never change an
    /// unrelated entity or partially apply an invalid armor array. The normal hanging
    /// tracker and save path both read this same equipment array.
    pub(super) fn api_stand_equipment(
        &mut self,
        id: i32,
        uuid: uuid::Uuid,
        write: Option<(usize, bool, Vec<Option<ItemStack>>)>,
    ) -> Option<Vec<Option<ItemStack>>> {
        let h = self.hangings.get_mut(&id)?;
        if h.uuid != uuid {
            return None;
        }
        let Decor::ArmorStand(stand) = &mut h.decor else { return None };
        let Some((start, silent, mut values)) = write else {
            return Some(stand.equipment.to_vec());
        };
        if !matches!((start, values.len()), (0..=5, 1) | (2, 4) | (0, 6)) {
            return None;
        }
        for item in values.iter_mut().flatten() {
            *item = super::inventory::sanitize_stack(item)?;
        }
        let at = stand.at;
        let mut sounds = Vec::new();
        for (slot, value) in (start..).zip(values) {
            if !silent
                && slot >= FEET
                && value != stand.equipment[slot]
                && let Some(item) = &value
            {
                sounds.push(equip_sound(item.item));
            }
            stand.equipment[slot] = value;
        }
        for sound in sounds {
            self.world_sound(sound, at, 1.0, 1.0);
        }
        Some(Vec::new())
    }

    pub(super) fn stand_record(h: &Hanging, stand: &Stand) -> EntityRecord {
        let mut common = h.common.clone();
        common.fire = stand.fire.min(i32::from(i16::MAX)) as i16;
        EntityRecord {
            id: "minecraft:armor_stand".to_owned(),
            uuid: h.uuid,
            position: [stand.at.x, stand.at.y, stand.at.z],
            motion: [0.0, stand.fall_speed, 0.0],
            rotation: [stand.yaw, 0.0],
            on_ground: stand.on_ground,
            common,
            data: EntityData::ArmorStand(Box::new(stand.to_data())),
        }
    }

    pub(super) fn stand_from_record(&mut self, record: EntityRecord) -> Option<i32> {
        let EntityData::ArmorStand(data) = record.data else {
            return None;
        };
        let mut stand = Stand::new(
            Position {
                x: record.position[0].clamp(-super::MAX_HORIZONTAL, super::MAX_HORIZONTAL),
                y: record.position[1].clamp(-2.0e7, 2.0e7),
                z: record.position[2].clamp(-super::MAX_HORIZONTAL, super::MAX_HORIZONTAL),
            },
            record.rotation[0],
        );
        for (slot, item) in data.equipment.iter().enumerate() {
            stand.equipment[slot] = match item {
                Some(stack) => Some(super::inventory::sanitize_stack(stack)?),
                None => None,
            };
        }
        stand.health = if data.health.is_finite() {
            data.health.clamp(0.5, 1024.0)
        } else {
            MAX_HEALTH
        };
        stand.invisible = data.invisible;
        stand.small = data.small;
        stand.show_arms = data.show_arms;
        stand.no_base_plate = data.no_base_plate;
        stand.marker = data.marker;
        stand.disabled_slots = data.disabled_slots;
        stand.pose = data.pose;
        stand.fire = i32::from(record.common.fire.max(0));
        stand.on_ground = record.on_ground;
        let pos = BlockPos::new(
            stand.at.x.floor() as i32,
            stand.at.y.floor() as i32,
            stand.at.z.floor() as i32,
        );
        let mut hanging = self.new_hanging(pos, composter_world::Face::South, Decor::ArmorStand(Box::new(stand)));
        hanging.uuid = record.uuid;
        hanging.common = record.common;
        if let Some(composter_nbt::Tag::List(saved)) = hanging.common.extra.get("Tags") {
            let tags: std::collections::BTreeSet<_> = saved.iter()
                .filter_map(composter_nbt::Tag::as_str).take(1024).map(str::to_owned).collect();
            if !tags.is_empty() {
                self.cmd.tags.insert(hanging.uuid, tags);
            }
        }
        hanging.synced = hanging.appearance();
        hanging.synced_state = hanging.sync_state();
        let id = self.alloc_entity_id();
        self.hangings.insert(id, hanging);
        Some(id)
    }
}

/// `Mth.wrapDegrees`.
fn wrap_degrees(angle: f32) -> f64 {
    let mut a = f64::from(angle) % 360.0;
    if a >= 180.0 {
        a -= 360.0;
    }
    if a < -180.0 {
        a += 360.0;
    }
    a
}

/// `ArmorStand.getClickedSlot` for a click `y` blocks above the stand's feet.
fn clicked_slot(stand: &Stand, y: f64) -> usize {
    let small = stand.small;
    // `getScale() * getAgeScale()`: a small stand counts as a baby.
    let y = y / if small { 0.5 } else { 1.0 };
    let has = |slot: usize| stand.equipment[slot].is_some();
    if y >= 0.1 && y < 0.1 + if small { 0.8 } else { 0.45 } && has(FEET) {
        FEET
    } else if y >= 0.9 + if small { 0.3 } else { 0.0 }
        && y < 0.9 + if small { 1.0 } else { 0.7 }
        && has(CHEST)
    {
        CHEST
    } else if y >= 0.4 && y < 0.4 + if small { 1.0 } else { 0.8 } && has(LEGS) {
        LEGS
    } else if y >= 1.6 && has(HEAD) {
        HEAD
    } else if !has(MAIN_HAND) && has(OFF_HAND) {
        OFF_HAND
    } else {
        MAIN_HAND
    }
}
