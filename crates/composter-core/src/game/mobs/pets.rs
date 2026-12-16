//! Taming, rideable animals and leads: `TamableAnimal`, `AbstractHorse`, saddles and
//! `Leashable`.
//!
//! The state lives in the mob's stored fields (`common.extra`) under the vanilla names, so it
//! persists with the entity: `Owner` (int array), `Sitting`, `Tame`, `Temper`, `CollarColor`,
//! `ChestedHorse`, `equipment.{saddle,body}` and `leash`. Items carried by chests and the
//! contents of chest saddles are kept untouched; there are no screens for them.

use composter_data::{entities, items};
use composter_nbt::{Compound, Tag};
use uuid::Uuid;

use super::pathfinder::path_type::PathType;
use super::species::Walk;
use super::{Mob, distance_squared};
use crate::game::riding::{self, MAX_TEMPER};
use crate::game::rng::Rng;
use crate::game::Game;
use crate::session::{GameMode, Hand, ItemStack, Position, Velocity, ViewUpdate};

/// Distance (blocks) a lead stretches before it snaps.
pub(in crate::game) const LEASH_BREAK: f64 = 10.0;
/// Distance from which the lead pulls the animal back.
pub(in crate::game) const LEASH_PULL: f64 = 6.0;
/// A tamed pet teleports to its owner from this distance.
/// `Wolf` attack damage once tamed.
pub(super) const TAMED_WOLF_DAMAGE: f32 = 4.0;
const TELEPORT_DISTANCE: f64 = 12.0;
/// A tamed pet starts following from this distance.
const FOLLOW_START: f64 = 10.0;
const FOLLOW_STOP: f64 = 2.0;

// Built-in 26.3 registry keys. Unknown datapack keys remain on disk, but
// cannot be resolved to a built-in client ordinal.
pub(in crate::game) fn pet_variant(species: &str, key: &str) -> Option<&'static str> {
    let keys: &[&'static str] = match species {
        "minecraft:cat" => &[
            "all_black", "black", "british_shorthair", "calico", "jellie", "persian",
            "ragdoll", "red", "siamese", "tabby", "white",
        ],
        "minecraft:wolf" => &[
            "ashen", "black", "chestnut", "pale", "rusty", "snowy", "spotted", "striped", "woods",
        ],
        _ => return None,
    };
    let key = key.strip_prefix("minecraft:").unwrap_or(key);
    keys.iter().copied().find(|&k| k == key)
}

impl Mob {
    pub(in crate::game) fn pet_appearance(&self) -> Option<crate::session::PetAppearance> {
        let default = match self.name {
            "minecraft:cat" => "black",
            "minecraft:wolf" => "pale",
            _ => return None,
        };
        let variant = self.common.extra.get_str("variant")
            .and_then(|name| pet_variant(self.name, name))
            .unwrap_or(default);
        Some(crate::session::PetAppearance {
            variant,
            tamed: self.tamed(),
            sitting: self.sitting(),
            collar: self.collar().min(15),
        })
    }
}

// ---- pure rules ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum Pet {
    Wolf,
    Cat,
    Parrot,
}

pub(in crate::game) fn pet_of(name: &str) -> Option<Pet> {
    Some(match name {
        "minecraft:wolf" => Pet::Wolf,
        "minecraft:cat" => Pet::Cat,
        "minecraft:parrot" => Pet::Parrot,
        _ => return None,
    })
}

/// `1 in n` chance that one taming item tames the animal.
pub(in crate::game) fn taming_odds(pet: Pet) -> u32 {
    match pet {
        Pet::Wolf | Pet::Cat => 3,
        Pet::Parrot => 10,
    }
}

/// Whether `item` is what tames `pet`.
pub(in crate::game) fn tames_with(pet: Pet, item: &str) -> bool {
    match pet {
        Pet::Wolf => item == "minecraft:bone",
        Pet::Cat => matches!(item, "minecraft:cod" | "minecraft:salmon"),
        Pet::Parrot => matches!(
            item,
            "minecraft:wheat_seeds"
                | "minecraft:melon_seeds"
                | "minecraft:pumpkin_seeds"
                | "minecraft:beetroot_seeds"
                | "minecraft:torchflower_seeds"
                | "minecraft:pitcher_pod"
        ),
    }
}

/// Health a tamed pet regains from `item`.
pub(in crate::game) fn pet_food(pet: Pet, item: &str) -> Option<f32> {
    match pet {
        Pet::Wolf => Some(match item {
            "minecraft:beef" | "minecraft:porkchop" | "minecraft:rabbit" => 3.0,
            "minecraft:cooked_beef" | "minecraft:cooked_porkchop" => 8.0,
            "minecraft:chicken" | "minecraft:mutton" => 2.0,
            "minecraft:cooked_chicken" | "minecraft:cooked_mutton" => 6.0,
            "minecraft:cooked_rabbit" => 5.0,
            "minecraft:rotten_flesh" => 4.0,
            _ => return None,
        }),
        Pet::Cat => matches!(item, "minecraft:cod" | "minecraft:salmon").then_some(2.0),
        Pet::Parrot => None,
    }
}

/// The maximum health of a tamed pet.
pub(in crate::game) fn tamed_health(pet: Pet) -> Option<f32> {
    match pet {
        Pet::Wolf => Some(40.0),
        Pet::Cat | Pet::Parrot => None,
    }
}

pub(in crate::game) fn uuid_to_ints(uuid: Uuid) -> Vec<i32> {
    let v = uuid.as_u128();
    vec![
        (v >> 96) as u32 as i32,
        (v >> 64) as u32 as i32,
        (v >> 32) as u32 as i32,
        v as u32 as i32,
    ]
}

pub(in crate::game) fn uuid_from_ints(tag: Option<&Tag>) -> Option<Uuid> {
    match tag {
        Some(Tag::IntArray(a)) if a.len() == 4 => Some(Uuid::from_u128(
            a.iter().fold(0u128, |acc, v| (acc << 32) | u128::from(*v as u32)),
        )),
        _ => None,
    }
}

/// Max health and speed saved in the `attributes` list.
pub(in crate::game) fn apply_stored(attributes: &mut entities::MobAttributes, extra: &Compound) {
    let Some(Tag::List(list)) = extra.get("attributes") else {
        return;
    };
    for entry in list {
        let Some(c) = entry.as_compound() else {
            continue;
        };
        let base = match c.get("base") {
            Some(Tag::Double(v)) => *v as f32,
            _ => continue,
        };
        if !base.is_finite() || base <= 0.0 {
            continue;
        }
        match c.get_str("id") {
            Some("minecraft:max_health") => attributes.health = base.min(1024.0),
            Some("minecraft:movement_speed") => attributes.speed = base.min(10.0),
            _ => {}
        }
    }
}

fn attribute(id: &str, base: f64) -> Tag {
    Tag::Compound(Compound::new().with("id", id).with("base", base))
}

/// What a lead is tied to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::game) enum Holder {
    Player(Uuid),
    Fence([i32; 3]),
}

impl Mob {
    pub(in crate::game) fn owner(&self) -> Option<Uuid> {
        uuid_from_ints(self.common.extra.get("Owner"))
    }

    pub(in crate::game) fn flag(&self, key: &str) -> bool {
        matches!(self.common.extra.get(key), Some(Tag::Byte(v)) if *v != 0)
    }

    pub(in crate::game) fn set_flag(&mut self, key: &str, on: bool) {
        if on {
            self.common.extra.insert(key, true);
        } else {
            self.common.extra.0.remove(key);
        }
    }

    pub(in crate::game) fn sitting(&self) -> bool {
        self.flag("Sitting")
    }

    /// `TamableAnimal.isTame` for pets, `AbstractHorse.isTamed` for horses.
    #[cfg(test)]
    pub(in crate::game) fn set_sitting(&mut self, on: bool) {
        self.set_flag("Sitting", on);
    }

    pub(in crate::game) fn tamed(&self) -> bool {
        self.flag("Tame") || self.owner().is_some()
    }

    pub(in crate::game) fn temper(&self) -> i32 {
        self.common.extra.get_i32("Temper").unwrap_or(0)
    }

    pub(in crate::game) fn has_equip(&self, slot: &str) -> bool {
        self.common
            .extra
            .get("equipment")
            .and_then(Tag::as_compound)
            .is_some_and(|e| e.get(slot).is_some())
    }

    pub(in crate::game) fn saddled(&self) -> bool {
        self.has_equip("saddle")
    }

    pub(in crate::game) fn equip(&mut self, slot: &str, item: &str) {
        let mut equipment = match self.common.extra.get("equipment") {
            Some(Tag::Compound(c)) => c.clone(),
            _ => Compound::new(),
        };
        equipment.insert(
            slot,
            Tag::Compound(Compound::new().with("id", item).with("count", 1)),
        );
        self.common.extra.insert("equipment", Tag::Compound(equipment));
    }

    pub(in crate::game) fn collar(&self) -> u8 {
        match self.common.extra.get("CollarColor") {
            Some(Tag::Byte(v)) => *v as u8,
            _ => 14,
        }
    }

    pub(in crate::game) fn holder(&self) -> Option<Holder> {
        match self.common.extra.get("leash") {
            Some(Tag::IntArray(a)) if a.len() == 4 => {
                uuid_from_ints(self.common.extra.get("leash")).map(Holder::Player)
            }
            Some(Tag::IntArray(a)) if a.len() == 3 => Some(Holder::Fence([a[0], a[1], a[2]])),
            _ => None,
        }
    }

    /// Generates the attributes a horse, donkey or mule is born with (`Horse.finalizeSpawn`).
    pub(in crate::game) fn init_riding(&mut self, rng: &mut Rng) {
        if !matches!(
            self.name,
            "minecraft:horse" | "minecraft:donkey" | "minecraft:mule"
        ) || self.common.extra.get("attributes").is_some()
        {
            return;
        }
        let stats = riding::HorseStats::generate(&mut R(rng));
        self.set_horse_stats(stats);
    }

    /// The stored horse attributes, if the mob has them.
    pub(in crate::game) fn horse_stats(&self) -> Option<riding::HorseStats> {
        let Some(Tag::List(list)) = self.common.extra.get("attributes") else {
            return None;
        };
        let get = |id: &str| {
            list.iter().filter_map(|e| e.as_compound()).find_map(|c| match c.get("base") {
                Some(Tag::Double(v)) if c.get_str("id") == Some(id) => Some(*v),
                _ => None,
            })
        };
        Some(riding::HorseStats {
            health: get("minecraft:max_health")?,
            speed: get("minecraft:movement_speed")?,
            jump: get("minecraft:jump_strength")?,
        })
    }

    /// Stores health, speed and jump strength the way a saved horse keeps them.
    pub(in crate::game) fn set_horse_stats(&mut self, stats: riding::HorseStats) {
        self.attributes.health = stats.health as f32;
        self.attributes.speed = stats.speed as f32;
        self.health = self.attributes.health;
        self.common.extra.insert(
            "attributes",
            Tag::List(vec![
                attribute("minecraft:max_health", stats.health),
                attribute("minecraft:movement_speed", stats.speed),
                attribute("minecraft:jump_strength", stats.jump),
            ]),
        );
    }
}

/// Adapts the game's generator to the horse stat rolls.
pub(in crate::game) struct R<'a>(pub &'a mut Rng);

impl riding::Roll for R<'_> {
    fn double(&mut self) -> f64 {
        self.0.next_f64()
    }
    fn int(&mut self, bound: i32) -> i32 {
        self.0.below(bound.max(1) as u32) as i32
    }
}

impl Game {
    /// `BreedGoal` for horses and donkeys in love: walk to a mate of the pair (horse, donkey)
    /// and, after 60 ticks side by side, have a foal (`Horse.getBreedOffspring` /
    /// `Donkey.getBreedOffspring`: a horse with a donkey gives a mule). True while the animal is
    /// busy with it. Mules cannot mate.
    pub(in crate::game) fn tick_equine_love(
        &mut self,
        id: i32,
        births: &mut Vec<(u32, Position, i32, i32)>,
    ) -> bool {
        let Some(mob) = self.mobs.get_mut(&id) else {
            return false;
        };
        if !matches!(mob.name, "minecraft:horse" | "minecraft:donkey") {
            return false;
        }
        if !mob.flag("AgeLocked") {
            mob.breed_cooldown = mob.breed_cooldown.saturating_sub(1);
        }
        if mob.love_ticks == 0 {
            return false;
        }
        mob.love_ticks -= 1;
        if self.rides.is_ridden(id) || self.rides.vehicle(id).is_some() {
            return false;
        }
        let (name, kind, position) = (mob.name, mob.kind, mob.position);
        let partner = self
            .mobs
            .iter()
            .filter(|&(&other, m)| {
                other != id
                    && m.health > 0.0
                    && m.love_ticks > 0
                    && m.baby_ticks == 0
                    && (m.kind == kind || super::donkey_and_horse(name, m.name))
                    && distance_squared(position, m.position) < 64.0
            })
            .map(|(&other, m)| (distance_squared(position, m.position), other, m.position))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((distance, other, at)) = partner else {
            self.mobs.get_mut(&id).unwrap().breed_progress = 0;
            return false;
        };
        if distance > 1.0 {
            let heading = self.steer_heading(id, at, 1.0, false).0;
            let (speed, body, grounded) = {
                let m = &self.mobs[&id];
                (f64::from(m.attributes.speed), m.bbox(), m.on_ground)
            };
            let m = &self.mobs[&id];
            let vx = m.velocity.x * 0.65 + heading.cos() * speed * 0.35;
            let vz = m.velocity.z * 0.65 + heading.sin() * speed * 0.35;
            let vy = (m.velocity.y - 0.08).max(-3.92);
            self.mobs.get_mut(&id).unwrap().rotation.yaw = heading.to_degrees() as f32 - 90.0;
            self.move_with_collision(id, body, [vx, vy, vz], grounded);
        }
        if distance < 3.0 * 3.0 && id < other {
            let mob = self.mobs.get_mut(&id).unwrap();
            mob.breed_progress += 1;
            if mob.breed_progress >= 60 {
                mob.breed_progress = 0;
                mob.love_ticks = 0;
                mob.breed_cooldown = super::BREED_COOLDOWN;
                let (own_name, own_kind, own_at) = (mob.name, mob.kind, mob.position);
                let partner = self.mobs.get_mut(&other).unwrap();
                partner.love_ticks = 0;
                partner.breed_progress = 0;
                partner.breed_cooldown = super::BREED_COOLDOWN;
                let child = if super::donkey_and_horse(own_name, partner.name) {
                    entities::id("minecraft:mule").unwrap_or(own_kind)
                } else {
                    own_kind
                };
                births.push((child, own_at, id, other));
            }
        } else if let Some(mob) = self.mobs.get_mut(&id) {
            mob.breed_progress = 0;
        }
        true
    }

    /// `AbstractHorse.setOffspringAttributes`: the foal's stats come from both parents.
    pub(in crate::game) fn inherit_horse_stats(&mut self, foal: i32, a: i32, b: i32) {
        let (Some(sa), Some(sb)) = (
            self.mobs.get(&a).and_then(Mob::horse_stats),
            self.mobs.get(&b).and_then(Mob::horse_stats),
        ) else {
            return;
        };
        let stats = riding::HorseStats::breed(sa, sb, &mut R(&mut self.rng));
        if let Some(m) = self.mobs.get_mut(&foal) {
            m.set_horse_stats(stats);
        }
    }

    /// Tells the viewers of `id` its sitting, taming and collar state.
    pub(in crate::game) fn announce_tame(&mut self, id: i32) {
        let Some(mob) = self.mobs.get(&id) else {
            return;
        };
        let update = ViewUpdate::TameState {
            entity_id: id,
            sitting: mob.sitting(),
            tamed: mob.tamed(),
            collar: mob.collar(),
        };
        for p in self.players.iter_mut().filter(|p| p.here && p.visible.contains(&id)) {
            p.send(update.clone());
        }
    }

    /// The updates a viewer needs when it first sees the mob `id`.
    pub(in crate::game) fn tame_follow(&self, id: i32) -> Vec<ViewUpdate> {
        let mut out = Vec::new();
        let Some(mob) = self.mobs.get(&id) else {
            return out;
        };
        if pet_of(mob.name).is_some() && (mob.tamed() || mob.sitting()) {
            out.push(ViewUpdate::TameState {
                entity_id: id,
                sitting: mob.sitting(),
                tamed: mob.tamed(),
                collar: mob.collar(),
            });
        }
        if let Some(holder) = self.holder_entity(mob) {
            out.push(ViewUpdate::Leash {
                entity_id: id,
                holder: Some(holder),
            });
        }
        out
    }

    fn holder_entity(&self, mob: &Mob) -> Option<i32> {
        match mob.holder()? {
            Holder::Player(uuid) => self
                .players
                .iter()
                .find(|p| p.profile.uuid == uuid && p.here && !p.closing)
                .map(|p| p.entity_id)
                .or_else(|| {
                    // A mob holds the lead (the wandering trader's llamas).
                    self.mobs.iter().find(|(_, m)| m.uuid == uuid && m.alive()).map(|(&id, _)| id)
                }),
            Holder::Fence(b) => self.knot_entity(composter_world::BlockPos::new(b[0], b[1], b[2])),
        }
    }

    /// The `leash_knot` entity at the fence `pos`.
    pub(in crate::game) fn knot_entity(&self, pos: composter_world::BlockPos) -> Option<i32> {
        self.specials
            .iter()
            .find(|(_, s)| s.kind == crate::session::SpecialKind::LeashKnot && s.knot_block() == Some(pos))
            .map(|(&id, _)| id)
    }

    fn announce_leash(&mut self, id: i32) {
        let holder = self.mobs.get(&id).and_then(|m| self.holder_entity(m));
        let knot = matches!(self.mobs.get(&id).and_then(Mob::holder), Some(Holder::Fence(_)));
        for p in self.players.iter_mut().filter(|p| {
            p.here && p.visible.contains(&id) && (!knot || holder.is_none_or(|k| p.visible.contains(&k)))
        }) {
            p.send(ViewUpdate::Leash {
                entity_id: id,
                holder,
            });
        }
    }

    /// Cuts the lead of `id`; the lead item drops when `drop_item`.
    pub(in crate::game) fn release_leash(&mut self, id: i32, drop_item: bool) {
        self.release_leash_because(id, drop_item, "UNKNOWN");
    }

    /// [`Self::release_leash`] announcing `EntityUnleashEvent` with the Bukkit `UnleashReason` name.
    pub(in crate::game) fn release_leash_because(&mut self, id: i32, drop_item: bool, reason: &'static str) {
        if self.mobs.get(&id).is_none_or(|mob| mob.holder().is_none()) {
            return;
        }
        self.announce_unleash(id, reason);
        let Some(mob) = self.mobs.get_mut(&id) else {
            return;
        };
        let was = mob.holder();
        mob.common.extra.0.remove("leash");
        let at = mob.position;
        self.announce_leash(id);
        if let Some(Holder::Fence(b)) = was {
            self.knot_leashee_removed(composter_world::BlockPos::new(b[0], b[1], b[2]));
        }
        if drop_item && let Some(lead) = items::id("minecraft:lead") {
            self.spawn_item_raw(at, ItemStack::new(lead, 1), Velocity::default(), 10);
        }
    }

    /// A right click on a mob that is a pet, a mount or on a lead. True if handled.
    pub(in crate::game) fn interact_ride_mob(&mut self, i: usize, target: i32, hand: Hand) -> bool {
        let Some(mob) = self.mobs.get(&target) else {
            return false;
        };
        let p = &self.players[i];
        let eye = Position {
            y: p.position.y + crate::game::mining::eye_height(p.sneaking),
            ..p.position
        };
        let reach = if p.game_mode == GameMode::Creative { 8.0 } else { 6.0 };
        if mob.health <= 0.0 || !crate::game::combat::within_box_range(eye, mob.bbox(), reach) {
            return false;
        }
        let name = mob.name;
        let uuid = p.profile.uuid;
        let held = p.inventory[self.hand_slot(i, hand)]
            .as_ref()
            .and_then(|s| items::name(s.item));
        let leashed = mob.holder();
        // Entity.interact: sneaking ties the leads of the player to this mob.
        if self.players[i].sneaking && mob.baby_ticks == 0 && lead_allowed(name) && self.attach_player_leads(i, target) {
            return true;
        }
        // `Entity.interact`: shears cut the lead of the mob (`shearOffAllLeashConnections`); the lead
        // item drops, the shears take 1 wear and snip.
        if held == Some("minecraft:shears") && leashed.is_some() {
            self.release_leash_because(target, true, "SHEAR");
            let at = self.mobs[&target].position;
            self.world_sound("entity.shears.snip", at, 1.0, 1.0);
            self.wear_hand_tool(i, hand);
            return true;
        }
        // Leads.
        if held == Some("minecraft:lead") && leashed.is_none() && lead_allowed(name) {
            // `PlayerLeashEntityEvent`: a cancelled tie keeps the lead in the hand.
            if !self.player_leash_allowed(i, target, hand) {
                return true;
            }
            self.consume_hand_item(i, hand);
            let m = self.mobs.get_mut(&target).expect("checked");
            m.common
                .extra
                .insert("leash", Tag::IntArray(uuid_to_ints(uuid)));
            self.announce_leash(target);
            return true;
        }
        if leashed.is_some() && held != Some("minecraft:lead") {
            if leashed == Some(Holder::Player(uuid)) {
                // `PlayerUnleashEntityEvent`: a cancelled one keeps the lead on.
                if self.player_unleash_allowed(i, target, hand) {
                    self.release_leash_because(target, self.players[i].game_mode != GameMode::Creative, "PLAYER_UNLEASH");
                }
                return true;
            }
            return false;
        }
        if self.interact_bucket_mob(i, target, hand, held) {
            return true;
        }
        if name == super::frog::TADPOLE && self.interact_tadpole(i, target, hand, held) {
            return true;
        }
        if super::mount_screen::has_mount_screen(name)
            && self.players[i].sneaking
            && self.mobs[&target].baby_ticks == 0
            && self.mobs[&target].tamed()
            && super::llama::is_llama(name)
            && self.open_mount_screen(i, target)
        {
            return true;
        }
        if held == Some("minecraft:bucket") && self.milk_mob(i, target, hand) {
            return true;
        }
        if name == super::sulfur_cube::NAME && self.interact_sulfur_cube(i, target, hand, held) {
            return true;
        }
        if name == super::happy_ghast::NAME && self.interact_happy_ghast(i, target, hand, held) {
            return true;
        }
        if name == super::copper_golem::NAME && self.interact_copper_golem(i, target, hand, held) {
            return true;
        }
        if super::nautilus::is_nautilus(name) && self.interact_nautilus(i, target, hand, held) {
            return true;
        }
        if super::llama::is_llama(name) && self.interact_llama(i, target, hand, held) {
            return true;
        }
        if let Some(pet) = pet_of(name) {
            return self.interact_pet(i, target, hand, pet, held);
        }
        if riding::is_horse_family(name)
            || matches!(name, "minecraft:pig" | "minecraft:strider" | "minecraft:camel")
        {
            return self.interact_mount(i, target, hand, held);
        }
        false
    }

    fn interact_pet(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
        pet: Pet,
        held: Option<&'static str>,
    ) -> bool {
        let uuid = self.players[i].profile.uuid;
        let mob = &self.mobs[&target];
        let owner = mob.owner();
        if owner.is_none() {
            // Untamed: the taming item.
            let Some(item) = held.filter(|h| tames_with(pet, h)) else {
                return false;
            };
            let _ = item;
            self.consume_hand_item(i, hand);
            if self.rng.below(taming_odds(pet)) == 0 {
                self.tame(target, uuid, pet);
            }
            return true;
        }
        if owner != Some(uuid) {
            return false;
        }
        let mob = &self.mobs[&target];
        // Food heals a hurt pet.
        if let Some(heal) = held.and_then(|h| pet_food(pet, h))
            && mob.health < mob.attributes.health
        {
            self.consume_hand_item(i, hand);
            self.mob_heal(target, heal);
            return true;
        }
        // Dye changes the collar.
        if pet != Pet::Parrot
            && let Some(color) = held.and_then(dye_color)
        {
            if self.mobs[&target].collar() != color {
                self.consume_hand_item(i, hand);
                self.mobs
                    .get_mut(&target)
                    .expect("checked")
                    .common
                    .extra
                    .insert("CollarColor", color as i8);
                self.announce_tame(target);
            }
            return true;
        }
        // `Mob.attemptToShearEquipment`: shears take the wolf armor off again.
        if pet == Pet::Wolf
            && held == Some("minecraft:shears")
            && self.mobs[&target].equipment("body") == Some("minecraft:wolf_armor")
        {
            self.shear_body_equipment(i, target, hand);
            return true;
        }
        // Wolf armor goes to the body slot.
        if pet == Pet::Wolf && held == Some("minecraft:wolf_armor") && !self.mobs[&target].has_equip("body") {
            self.consume_hand_item(i, hand);
            self.mobs.get_mut(&target).expect("checked").equip("body", "minecraft:wolf_armor");
            return true;
        }
        // Anything else: the owner toggles sitting.
        if pet != Pet::Parrot {
            let m = self.mobs.get_mut(&target).expect("checked");
            let now = !m.sitting();
            m.set_flag("Sitting", now);
            m.heading = None;
            self.announce_tame(target);
            return true;
        }
        false
    }

    /// `TamableAnimal.tame`: the owner is remembered and the animal sits down.
    pub(in crate::game) fn tame(&mut self, id: i32, owner: Uuid, pet: Pet) {
        if !self.mobs.contains_key(&id) {
            return;
        }
        let mut event = crate::extension::Event::EntityTame {
            entity_id: id,
            owner,
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(
            event,
            crate::extension::Event::EntityTame {
                cancelled: true,
                ..
            }
        ) {
            return;
        }
        let Some(mob) = self.mobs.get_mut(&id) else {
            return;
        };
        mob.common.extra.insert("Owner", Tag::IntArray(uuid_to_ints(owner)));
        mob.common.extra.insert("Tame", true);
        mob.set_flag("Sitting", pet != Pet::Parrot);
        mob.persistence_required = true;
        mob.heading = None;
        if let Some(health) = tamed_health(pet) {
            mob.attributes.health = health;
            mob.health = health;
            mob.common.extra.insert(
                "attributes",
                Tag::List(vec![attribute("minecraft:max_health", f64::from(health))]),
            );
        }
        self.announce_tame(id);
        if let (Some(i), Some(facts)) = (self.player_index(owner), self.mob_facts(id)) {
            self.fire_trigger(
                i,
                "tame_animal",
                &crate::game::triggers::Ctx {
                    entities: vec![("entity", facts)],
                    ..Default::default()
                },
            );
        }
    }

    fn interact_mount(&mut self, i: usize, target: i32, hand: Hand, held: Option<&'static str>) -> bool {
        let rider = self.players[i].entity_id;
        let name = self.mobs[&target].name;
        let baby = self.mobs[&target].baby_ticks != 0;
        let horse = riding::is_horse_family(name);
        let sneaking = self.players[i].sneaking;
        if horse && !baby && self.mobs[&target].tamed() && sneaking {
            self.open_mount_screen(i, target);
            return true;
        }
        if self.rides.is_ridden(target) {
            return !baby;
        }
        if let Some(item) = held {
            if horse && let Some(feed) = riding::horse_feed(item) {
                let m = &self.mobs[&target];
                let (hurt, tame, temper) = (m.health < m.attributes.health, m.tamed(), m.temper());
                let mut used = false;
                if hurt {
                    self.mob_heal(target, feed.heal);
                    used = true;
                }
                if !tame && temper < MAX_TEMPER && !baby {
                    let m = self.mobs.get_mut(&target).expect("checked");
                    m.common
                        .extra
                        .insert("Temper", (temper + feed.temper).min(MAX_TEMPER));
                    used = true;
                }
                if baby {
                    let m = self.mobs.get_mut(&target).expect("checked");
                    m.baby_ticks = m.baby_ticks.saturating_sub(feed.growth.saturating_mul(20));
                    used = true;
                }
                if used {
                    self.consume_hand_item(i, hand);
                } else if !tame {
                    return true; // makeMad
                }
                return used;
            }
            let tame = self.mobs[&target].tamed();
            let saddleable = !baby
                && match name {
                    "minecraft:pig" | "minecraft:strider" | "minecraft:camel" => true,
                    _ => horse && tame,
                };
            if item == "minecraft:saddle" && saddleable && !self.mobs[&target].saddled() {
                self.consume_hand_item(i, hand);
                self.mobs
                    .get_mut(&target)
                    .expect("checked")
                    .equip("saddle", "minecraft:saddle");
                return true;
            }
            if horse && tame && item.ends_with("_horse_armor")
                && matches!(name, "minecraft:horse" | "minecraft:zombie_horse")
                && !self.mobs[&target].has_equip("body")
            {
                self.consume_hand_item(i, hand);
                self.mobs.get_mut(&target).expect("checked").equip("body", item);
                return true;
            }
            if item == "minecraft:chest"
                && tame
                && matches!(name, "minecraft:donkey" | "minecraft:mule")
                && !self.mobs[&target].flag("ChestedHorse")
            {
                self.consume_hand_item(i, hand);
                self.mobs.get_mut(&target).expect("checked").set_flag("ChestedHorse", true);
                return true;
            }
            if horse && !tame {
                return true; // makeMad: the horse rears
            }
        }
        if baby {
            return false;
        }
        // Mounting: tamed mounts and pigs, striders and camels need a saddle; a wild horse not.
        let m = &self.mobs[&target];
        let allowed = if horse { !m.tamed() || m.saddled() } else { m.saddled() };
        if allowed && self.mount_entity(rider, target) {
            self.players[i].sneaking = false;
            return true;
        }
        false
    }

    // ---- the tick of pets, mounts and leashed animals ----

    /// Runs before the species behaviour. True when the mob's tick is handled here.
    pub(in crate::game) fn tick_pets(&mut self, id: i32) -> bool {
        if self.rides.vehicle(id).is_some() {
            return true;
        }
        self.tick_leash(id);
        let Some(mob) = self.mobs.get(&id) else {
            return true;
        };
        let name = mob.name;
        if super::camel::is_camel(name) {
            self.update_camel(id);
        } else if name == super::strider::NAME {
            self.update_strider(id);
        }
        let mob = &self.mobs[&id];
        if self.rides.is_ridden(id) {
            self.tick_ridden(id);
            return true;
        }
        if pet_of(name).is_none() || mob.owner().is_none() {
            return false;
        }
        if pet_of(name) == Some(Pet::Cat) && self.tick_cat_goals(id) {
            return true;
        }
        let mob = &self.mobs[&id];
        if mob.sitting() {
            self.idle(id);
            return true;
        }
        if pet_of(name) == Some(Pet::Wolf) && self.wolf_fight(id) {
            return true;
        }
        self.follow_owner(id)
    }

    fn idle(&mut self, id: i32) {
        self.walk(
            id,
            Walk {
                heading: None,
                speed: 0.0,
                swim_to: None,
                climber: false,
                hop: false,
            },
        );
    }

    /// `RunAroundLikeCrazyGoal` for an untamed horse carrying a player.
    fn tick_ridden(&mut self, id: i32) {
        let Some(rider) = self.rides.controller(id) else {
            return;
        };
        let mob = &self.mobs[&id];
        let llama = super::llama::is_llama(mob.name);
        let max_temper = if llama { 30 } else { MAX_TEMPER };
        let wild = (riding::is_horse_family(mob.name) || llama) && !mob.tamed();
        let player = self.players.iter().position(|p| p.entity_id == rider);
        if wild && let Some(pi) = player
            && self.rng.below(50) == 0 {
                let temper = self.mobs[&id].temper();
                let roll = self.rng.below(max_temper as u32) as i32;
                if riding::horse_accepts_rider(temper, roll) {
                    let owner = self.players[pi].profile.uuid;
                    let m = self.mobs.get_mut(&id).expect("exists");
                    m.common.extra.insert("Owner", Tag::IntArray(uuid_to_ints(owner)));
                    m.common.extra.insert("Tame", true);
                    m.persistence_required = true;
                } else {
                    self.mobs
                        .get_mut(&id)
                        .expect("exists")
                        .common
                        .extra
                        .insert("Temper", (temper + 5).min(max_temper));
                    self.dismount_entity(rider);
                    self.horse_made_mad(id);
                }
            }
        // A mount carrying a Java player is moved by that player's client; otherwise it stays.
        let client_driven = player.is_some_and(|pi| {
            self.players[pi].profile.edition == crate::session::Edition::Java
        }) && (self.mobs[&id].saddled() || self.mobs[&id].has_equip("body"));
        if wild {
            self.buck_around(id);
        } else if !client_driven {
            self.idle(id);
        }
    }

    /// `AbstractHorse.makeMad` and the event 6 broadcast of `RunAroundLikeCrazyGoal.tick`.
    pub(in crate::game) fn horse_made_mad(&mut self, id: i32) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        let (at, llama) = (m.position, super::llama::is_llama(m.name));
        self.world_sound(if llama { "entity.llama.angry" } else { "entity.horse.angry" }, at, 1.0, 1.0);
        let chunk = at.chunk();
        for p in &mut self.players {
            if p.here && p.sent_chunks.contains(&chunk) {
                p.send(crate::session::ViewUpdate::EntityStatus {
                    entity_id: id,
                    status: crate::session::EntityStatus::Event(6),
                });
            }
        }
    }

    /// The walking part of `RunAroundLikeCrazyGoal`: a ridden untamed mount runs at 1.2 to a
    /// random spot (`DefaultRandomPos.getPos(5, 4)`) and picks another when it gets there.
    fn buck_around(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        let now = self.ticks;
        let current = self.mobs[&id].beh.fauna.buck;
        let goal = match current {
            Some((goal, until))
                if now < until
                    && (goal[0] - position.x).hypot(goal[2] - position.z) > 1.0 =>
            {
                goal
            }
            _ => {
                let (dx, dz) = self.mob_rng(id, |r| {
                    (f64::from(r.below(11)) - 5.0, f64::from(r.below(11)) - 5.0)
                });
                let goal = [position.x + dx, position.y, position.z + dz];
                self.mobs.get_mut(&id).unwrap().beh.fauna.buck = Some((goal, now + 100));
                goal
            }
        };
        let at = Position { x: goal[0], y: goal[1], z: goal[2] };
        let (heading, _) = self.steer_heading(id, at, 1.2, true);
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * 1.2;
        self.walk(
            id,
            Walk { heading: Some(heading), speed, swim_to: None, climber: false, hop: false },
        );
    }

    /// `FollowOwnerGoal`. True when the pet is busy following (or teleporting to) its owner.
    fn follow_owner(&mut self, id: i32) -> bool {
        let mob = &self.mobs[&id];
        let Some(owner_uuid) = mob.owner() else {
            return false;
        };
        let position = mob.position;
        let Some(owner) = self
            .players
            .iter()
            .find(|p| p.profile.uuid == owner_uuid && p.here && !p.dead && !p.closing)
            .filter(|p| p.game_mode != GameMode::Spectator)
            .map(|p| p.position)
        else {
            return false;
        };
        let d2 = distance_squared(position, owner);
        if d2 >= TELEPORT_DISTANCE * TELEPORT_DISTANCE {
            // `FollowOwnerGoal.tick`: `tryToTeleportToOwner` every 10 ticks while the owner is far away.
            let now = self.ticks;
            if now >= self.mobs[&id].beh.fauna.owner_teleport_at {
                self.mobs.get_mut(&id).expect("exists").beh.fauna.owner_teleport_at = now + 10;
                self.try_to_teleport_to_owner(id);
            }
            return true;
        }
        let moving = mob.velocity.x.hypot(mob.velocity.z) > 0.01;
        if d2 > FOLLOW_START * FOLLOW_START * 0.36
            || (moving && d2 > FOLLOW_STOP * FOLLOW_STOP * 2.25)
        {
            // `FollowOwnerGoal`: path to the owner, wading through water at no extra cost.
            self.set_path_malus(id, PathType::Water, Some(0.0));
            let heading = self.steer_heading(id, owner, 1.3, false).0;
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3 * 1.3;
            self.walk(
                id,
                Walk {
                    heading: Some(heading),
                    speed,
                    swim_to: Some(owner.y),
                    climber: false,
                    hop: false,
                },
            );
            return true;
        }
        self.set_path_malus(id, PathType::Water, None);
        false
    }

    /// `TamableAnimal.unableToMoveToOwner` and `shouldTryTeleportToOwner`: the owner's position when the pet may
    /// teleport to it (not sitting, riding, leashed or with a spectating owner) and is 12 blocks or more away.
    pub(in crate::game) fn owner_far_away(&self, id: i32) -> Option<Position> {
        let mob = self.mobs.get(&id)?;
        let owner_uuid = mob.owner()?;
        if mob.sitting() || self.rides.vehicle(id).is_some() || mob.holder().is_some() {
            return None;
        }
        let owner = self
            .players
            .iter()
            .find(|p| p.profile.uuid == owner_uuid && p.here && !p.dead && !p.closing)
            .filter(|p| p.game_mode != GameMode::Spectator)?
            .position;
        (distance_squared(mob.position, owner) >= TELEPORT_DISTANCE * TELEPORT_DISTANCE).then_some(owner)
    }

    /// `TamableAnimal.tryToTeleportToOwner` / `teleportToAroundBlockPos`: up to 10 tries at a random block within 3 of
    /// the owner's block (at least 2 away on one axis, 1 up or down), taking the first that is walkable, not on
    /// leaves (a parrot may) and free of collisions.
    pub(in crate::game) fn try_to_teleport_to_owner(&mut self, id: i32) -> bool {
        let Some(owner) = self.owner_far_away(id) else {
            return false;
        };
        let base = composter_world::BlockPos::new(owner.x.floor() as i32, owner.y.floor() as i32, owner.z.floor() as i32);
        let flies = self.mobs[&id].name == "minecraft:parrot";
        for _ in 0..10 {
            let xd = self.rng.below(7) as i32 - 3;
            let zd = self.rng.below(7) as i32 - 3;
            if xd.abs() < 2 && zd.abs() < 2 {
                continue;
            }
            let yd = self.rng.below(3) as i32 - 1;
            let pos = composter_world::BlockPos::new(base.x + xd, base.y + yd, base.z + zd);
            if !self.can_teleport_to(id, pos, flies) {
                continue;
            }
            let m = self.mobs.get_mut(&id).expect("exists");
            m.position = Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y), z: f64::from(pos.z) + 0.5 };
            m.velocity = Velocity::default();
            m.heading = None;
            return true;
        }
        false
    }

    /// `TamableAnimal.canTeleportTo`.
    fn can_teleport_to(&self, id: i32, pos: composter_world::BlockPos, flies: bool) -> bool {
        if !self.goal_pos_walkable(id, pos) {
            return false;
        }
        let below = self.state_at(composter_world::BlockPos::new(pos.x, pos.y - 1, pos.z));
        if !flies && below.is_some_and(|s| composter_data::tags::block_has_tag(s, "minecraft:leaves")) {
            return false;
        }
        let m = &self.mobs[&id];
        let at = Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y), z: f64::from(pos.z) + 0.5 };
        let body = crate::game::phys::Bx::around(at, m.width, m.height);
        let mut obstacles = Vec::new();
        self.gather_collision(&body, None, &mut obstacles);
        !obstacles.iter().any(|o| o.intersects(&body))
    }

    /// `Leashable.tickLeash`: pulls the animal back past 6 blocks and snaps the lead at 10.
    fn tick_leash(&mut self, id: i32) {
        let Some(mob) = self.mobs.get(&id) else {
            return;
        };
        let Some(holder) = mob.holder() else {
            return;
        };
        let position = mob.position;
        let (pull, snap) = super::happy_ghast::leash_limits(mob.name);
        let quad = riding::is_horse_family(mob.name) || super::llama::is_llama(mob.name) || mob.name == "minecraft:sniffer";
        if quad && let Holder::Player(uuid) = holder {
            // HappyGhast.notifyLeashHolder.
            if let Some(g) = self.mobs.values_mut().find(|m| m.uuid == uuid && m.name == super::happy_ghast::NAME) {
                g.beh.fauna.ghast.leash_holder_time = 5;
            }
        }
        let target = match holder {
            Holder::Player(uuid) => self
                .players
                .iter()
                .find(|p| p.profile.uuid == uuid && p.here && !p.closing)
                .map(|p| Position {
                    y: p.position.y + 0.5,
                    ..p.position
                })
                .or_else(|| {
                    self.mobs.values().find(|m| m.uuid == uuid && m.alive()).map(|m| Position {
                        y: m.position.y + 0.5,
                        ..m.position
                    })
                }),
            Holder::Fence(b) => {
                let pos = composter_world::BlockPos::new(b[0], b[1], b[2]);
                // The post is gone: the lead falls off.
                if self
                    .block_at(pos)
                    .is_some_and(|s| !crate::game::vehicles::is_fence(s))
                {
                    self.release_leash_because(id, true, "HOLDER_GONE");
                    return;
                }
                Some(Position {
                    x: f64::from(b[0]) + 0.5,
                    y: f64::from(b[1]) + 0.5,
                    z: f64::from(b[2]) + 0.5,
                })
            }
        };
        let Some(target) = target else {
            return;
        };
        let (dx, dy, dz) = (target.x - position.x, target.y - position.y, target.z - position.z);
        let d = (dx * dx + dy * dy + dz * dz).sqrt();
        if d > snap {
            self.release_leash_because(id, true, "DISTANCE");
        } else if d > pull {
            let pull = |v: f64| (v / d).powi(2).copysign(v) * 0.4;
            let m = self.mobs.get_mut(&id).expect("exists");
            m.velocity.x += pull(dx);
            m.velocity.y += pull(dy);
            m.velocity.z += pull(dz);
        }
    }

    /// Entity.interact for a sneaking player: the mobs within 7 blocks that the player leads are
    /// tied to holder (not to itself, within the snap distance of the lead).
    fn attach_player_leads(&mut self, i: usize, holder: i32) -> bool {
        let uuid = self.players[i].profile.uuid;
        let Some(h) = self.mobs.get(&holder) else {
            return false;
        };
        let (holder_uuid, at) = (h.uuid, h.position);
        let ids: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(id, m)| {
                **id != holder
                    && m.holder() == Some(Holder::Player(uuid))
                    && distance_squared(m.position, at) <= 49.0
                    && distance_squared(m.position, at).sqrt() <= super::happy_ghast::leash_limits(m.name).1
            })
            .map(|(id, _)| *id)
            .collect();
        for id in &ids {
            self.mobs
                .get_mut(id)
                .expect("listed")
                .common
                .extra
                .insert("leash", Tag::IntArray(uuid_to_ints(holder_uuid)));
            self.announce_leash(*id);
        }
        if !ids.is_empty() {
            self.world_sound("item.lead.tied", at, 1.0, 1.0);
        }
        !ids.is_empty()
    }

    /// A lead used on a fence: every animal the player leads within 7 blocks is tied to it.
    pub(in crate::game) fn tie_to_fence(&mut self, i: usize, pos: composter_world::BlockPos) -> bool {
        let held = self.held_item(i).and_then(|s| items::name(s.item));
        if held != Some("minecraft:lead") {
            return false;
        }
        self.bind_player_mobs(i, pos);
        true
    }

    /// `LeashFenceKnotEntity.interact` without shears: the mobs the player leads tie to the knot at
    /// `pos`; with none, the knot's mobs go to the player unless the player sneaks.
    pub(in crate::game) fn interact_knot(&mut self, i: usize, pos: composter_world::BlockPos) -> bool {
        if self.bind_player_mobs(i, pos) {
            return true;
        }
        if self.players[i].sneaking {
            return false;
        }
        let uuid = self.players[i].profile.uuid;
        let fence = Holder::Fence([pos.x, pos.y, pos.z]);
        let ids: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.holder() == Some(fence))
            .map(|(&id, _)| id)
            .collect();
        for id in &ids {
            self.mobs
                .get_mut(id)
                .expect("listed")
                .common
                .extra
                .insert("leash", Tag::IntArray(uuid_to_ints(uuid)));
            self.announce_leash(*id);
        }
        if !ids.is_empty() {
            self.knot_leashee_removed(pos);
        }
        !ids.is_empty()
    }

    /// `LeadItem.bindPlayerMobs`: the animals the player leads within 7 blocks of the fence at
    /// `pos` are tied to its knot (created on the first one). True when any was tied.
    fn bind_player_mobs(&mut self, i: usize, pos: composter_world::BlockPos) -> bool {
        let uuid = self.players[i].profile.uuid;
        let centre = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + 0.5,
            z: f64::from(pos.z) + 0.5,
        };
        let ids: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| {
                m.holder() == Some(Holder::Player(uuid))
                    && distance_squared(m.position, centre) <= 49.0
            })
            .map(|(id, _)| *id)
            .collect();
        if ids.is_empty() {
            return false;
        }
        self.get_or_create_knot(pos);
        for id in &ids {
            let m = self.mobs.get_mut(id).expect("listed");
            m.common
                .extra
                .insert("leash", Tag::IntArray(vec![pos.x, pos.y, pos.z]));
            self.announce_leash(*id);
        }
        self.world_sound("entity.leash_knot.place", centre, 1.0, 1.0);
        true
    }
}

/// Which animals a lead can hold (everything but the hostile and boss mobs).
fn lead_allowed(name: &str) -> bool {
    !matches!(name, "minecraft:ender_dragon" | "minecraft:wither")
        && super::species::category_of(name)
            .is_none_or(|c| c != composter_data::spawns::Category::Monster)
}

/// The collar colour (dye id) of a dye item.
fn dye_color(item: &str) -> Option<u8> {
    const DYES: [&str; 16] = [
        "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray",
        "cyan", "purple", "blue", "brown", "green", "red", "black",
    ];
    let name = item.strip_prefix("minecraft:")?.strip_suffix("_dye")?;
    DYES.iter().position(|d| *d == name).map(|p| p as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuids_round_trip_through_int_arrays() {
        let u = Uuid::from_u128(0x0123_4567_89ab_cdef_fedc_ba98_7654_3210);
        let ints = uuid_to_ints(u);
        assert_eq!(ints.len(), 4);
        assert_eq!(uuid_from_ints(Some(&Tag::IntArray(ints))), Some(u));
        assert_eq!(uuid_from_ints(Some(&Tag::IntArray(vec![1, 2]))), None);
    }

    #[test]
    fn taming_items_and_odds_follow_vanilla() {
        assert!(tames_with(Pet::Wolf, "minecraft:bone"));
        assert!(!tames_with(Pet::Wolf, "minecraft:cod"));
        assert!(tames_with(Pet::Cat, "minecraft:salmon"));
        assert!(tames_with(Pet::Parrot, "minecraft:wheat_seeds"));
        assert_eq!(taming_odds(Pet::Wolf), 3);
        assert_eq!(taming_odds(Pet::Cat), 3);
        assert_eq!(taming_odds(Pet::Parrot), 10);
        assert_eq!(pet_food(Pet::Wolf, "minecraft:cooked_beef"), Some(8.0));
        assert_eq!(pet_food(Pet::Wolf, "minecraft:bone"), None);
        assert_eq!(dye_color("minecraft:red_dye"), Some(14));
        assert_eq!(dye_color("minecraft:stick"), None);
    }

    #[test]
    fn stored_attributes_override_the_defaults() {
        let mut attrs = entities::mob(entities::id("minecraft:horse").unwrap()).unwrap();
        let mut extra = Compound::new();
        extra.insert(
            "attributes",
            Tag::List(vec![
                attribute("minecraft:max_health", 27.0),
                attribute("minecraft:movement_speed", 0.3),
            ]),
        );
        apply_stored(&mut attrs, &extra);
        assert_eq!(attrs.health, 27.0);
        assert!((attrs.speed - 0.3).abs() < 1.0e-6);
    }
}
