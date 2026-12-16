//! Fishing: `FishingRodItem` and `FishingHook` of Java Edition 26.3.
//!
//! Using a rod casts a bobber (`minecraft:fishing_bobber`, Bedrock `minecraft:fishing_hook`) in
//! the view direction; using it again reels it in. The bobber
//! - flies with gravity `0.03` and drag `0.92` until it enters water (bobbing: it floats at the
//!   surface) or hits an entity (it hangs on it) or a block;
//! - while bobbing in water counts down `timeUntilLured` (100 to 600 ticks, less `lure * 100`
//!   for the Lure enchantment), then `timeUntilHooked` (20 to 80) and bites for 20 to 40 ticks.
//!   Rain speeds the countdown up, a roof over the water slows it down;
//! - checks every tick whether it floats in open water (a 5x5 patch of water and air over it,
//!   `calculateOpenWater`), which lets the `gameplay/fishing` loot table roll treasure;
//! - is discarded when its owner no longer holds a rod, is further than 32 blocks away, or
//!   lies on the ground for 1200 ticks.
//!
//! Reeling in (`FishingHook.retrieve`) pulls the hooked entity towards the owner (5 durability,
//! 3 for an item), or rolls `gameplay/fishing` on a bite (1 durability; one item entity flying to
//! the owner and an experience orb of `1..=6` per stack), or only picks the line up; a bobber on
//! the ground always costs 2. Creative players take no durability damage.
//!
//! Not modelled: the `fishing_rod_hooked` advancement trigger and the `fish_caught` statistic,
//! the bobber following a player through a dimension change (it is dropped there), and the
//! Bedrock bite animation (no actor event is sent).

use composter_data::loot_json::{self, EntityInfo, JsonContext};
use composter_data::{blocks, items, particles};
use composter_world::BlockPos;

use super::fluids::Fl;
use super::inventory::enchant_level;
use super::items::player_box;
use super::loot_items::{ChunkWorld, new_item, to_loot};
use super::mining::eye_height;
use super::phys::{Bx, collide, ray_box, state_boxes, swept, visit_static};
use super::projectiles::Projectile;
use super::weather::Precipitation;
use super::{EntityState, Game};
use crate::extension::{Event, FishState};
use crate::session::{
    EntityStatus, GameMode, Hand, ItemStack, OFFHAND_SLOT, Position, ProjectileKind, Rotation, Slot, Velocity,
    ViewUpdate,
};

/// `FishingHook.life` limit on the ground.
const MAX_LIFE_ON_GROUND: u32 = 1200;
/// The owner must stay within this distance squared (`shouldStopFishing`).
const MAX_DISTANCE_SQUARED: f64 = 1024.0;
const GRAVITY: f64 = 0.03;
const ROD: &str = "minecraft:fishing_rod";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HookState {
    Flying,
    HookedInEntity,
    Bobbing,
}

/// The fishing state of a bobber (`FishingHook`).
#[derive(Debug, Clone)]
pub(super) struct FishingHook {
    state: HookState,
    /// Ticks spent on the ground.
    life: u32,
    out_of_water: u32,
    nibble: i32,
    time_until_lured: i32,
    time_until_hooked: i32,
    fish_angle: f32,
    open_water: bool,
    luck: i32,
    lure_speed: i32,
    on_ground: bool,
    /// A fish bites (`DATA_BITING`).
    biting: bool,
    /// The entity the bobber hangs on (`DATA_HOOKED_ENTITY`).
    hooked: Option<i32>,
    /// What the clients were told last.
    pub(super) synced: (Option<i32>, bool),
}

impl FishingHook {
    fn new(luck: i32, lure_speed: i32) -> Self {
        Self {
            state: HookState::Flying,
            life: 0,
            out_of_water: 0,
            nibble: 0,
            time_until_lured: 0,
            time_until_hooked: 0,
            fish_angle: 0.0,
            open_water: true,
            luck: luck.max(0),
            lure_speed: lure_speed.max(0),
            on_ground: false,
            biting: false,
            hooked: None,
            synced: (None, false),
        }
    }

    /// What the clients see of the bobber.
    pub(super) fn display(&self) -> (Option<i32>, bool) {
        (self.hooked, self.biting)
    }

    /// `FishingHook.isOpenWaterFishing`.
    #[cfg(test)]
    pub(super) fn in_open_water(&self) -> bool {
        self.open_water
    }

    #[cfg(test)]
    pub(super) fn is_bobbing(&self) -> bool {
        self.state == HookState::Bobbing
    }

    #[cfg(test)]
    pub(super) fn lure_speed(&self) -> i32 {
        self.lure_speed
    }

    #[cfg(test)]
    pub(super) fn luck(&self) -> i32 {
        self.luck
    }

    /// A fish bites right now (the middle of the `nibble` window).
    #[cfg(test)]
    pub(super) fn force_bite(&mut self) {
        self.nibble = 30;
        self.biting = true;
    }

    /// The bobber hangs on `entity`.
    #[cfg(test)]
    pub(super) fn force_hooked(&mut self, entity: i32) {
        self.hooked = Some(entity);
    }

    /// The bobber lies on the ground.
    #[cfg(test)]
    pub(super) fn force_on_ground(&mut self) {
        self.on_ground = true;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    AboveWater,
    InsideWater,
    Invalid,
}

fn is_rod(stack: &ItemStack) -> bool {
    items::name(stack.item) == Some(ROD)
}

impl Game {
    /// `Rng.nextFloat` in `[lo, hi)` (`Mth.nextFloat`).
    fn next_float_in(&mut self, lo: f32, hi: f32) -> f32 {
        lo + self.rng.next_f32() * (hi - lo)
    }

    /// `Mth.nextInt` (inclusive).
    fn next_int_in(&mut self, lo: i32, hi: i32) -> i32 {
        lo + self.rng.below((hi - lo + 1) as u32) as i32
    }

    /// The player's luck attribute from the luck and bad luck effects (`Attributes.LUCK`).
    pub(super) fn player_luck(&self, i: usize) -> f32 {
        // The luck attribute carries the luck and bad luck effects as modifiers (and the API's).
        self.player_attribute_value(i, "luck").unwrap_or(0.0) as f32
    }

    /// `FishingRodItem.use` for the item in `hand`: casts the bobber or reels it in. `false` when
    /// the item is not a fishing rod.
    pub(super) fn try_use_fishing_rod(&mut self, i: usize, hand: Hand, rotation: Option<Rotation>) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(rod) = self.players[i].inventory[slot].clone().filter(is_rod) else {
            return false;
        };
        if self.players[i].game_mode == GameMode::Spectator || !self.begin_block_action(i, &[]) {
            return true;
        }
        match self.players[i].fishing.filter(|id| self.projectiles.contains_key(id)) {
            Some(hook) => self.reel_in(i, hand, hook, &rod),
            None => self.cast_bobber(i, &rod, rotation),
        }
        true
    }

    fn cast_bobber(&mut self, i: usize, rod: &ItemStack, rotation: Option<Rotation>) {
        let uuid = self.players[i].profile.uuid;
        let mut event = Event::PlayerFish {
            player: uuid,
            state: FishState::Fishing,
            hook: 0,
            caught: None,
            entity: None,
            exp: 0,
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(event, Event::PlayerFish { cancelled: true, .. }) {
            return;
        }
        let Some(i) = self.player_index(uuid) else {
            return;
        };
        let origin = self.players[i].position;
        let pitch_ratio = 0.4 / (self.rng.next_f32() * 0.4 + 0.8);
        self.emit_sound("minecraft:entity.fishing_bobber.throw", origin, 0.5, pitch_ratio);
        // `EnchantmentHelper.getFishingTimeReduction` (Lure: 5 s per level) and
        // `getFishingLuckBonus` (Luck of the Sea: the level).
        let lure_speed = i32::from(enchant_level(rod, "minecraft:lure")) * 5 * 20;
        let luck = i32::from(enchant_level(rod, "minecraft:luck_of_the_sea"));
        let p = &self.players[i];
        let rotation = rotation
            .filter(|r| r.yaw.is_finite() && r.pitch.is_finite())
            .map_or(p.rotation, |r| Rotation {
                yaw: r.yaw % 360.0,
                pitch: r.pitch.clamp(-90.0, 90.0),
            });
        let (yaw, pitch) = (rotation.yaw, rotation.pitch);
        let y_cos = (-yaw.to_radians() - std::f32::consts::PI).cos();
        let y_sin = (-yaw.to_radians() - std::f32::consts::PI).sin();
        let x_cos = -(-pitch.to_radians()).cos();
        let x_sin = (-pitch.to_radians()).sin();
        let position = Position {
            x: origin.x - f64::from(y_sin) * 0.3,
            y: origin.y + eye_height(p.sneaking),
            z: origin.z - f64::from(y_cos) * 0.3,
        };
        let owner = p.entity_id;
        let direction = [
            f64::from(-y_sin),
            f64::from((-(x_sin / x_cos)).clamp(-5.0, 5.0)),
            f64::from(-y_cos),
        ];
        let length = direction.iter().map(|v| v * v).sum::<f64>().sqrt();
        let mut motion = [0.0; 3];
        for (m, d) in motion.iter_mut().zip(direction) {
            *m = d * (0.6 / length + self.triangle(0.5, 0.0103365));
        }
        let velocity = Velocity {
            x: motion[0],
            y: motion[1],
            z: motion[2],
        };
        let horizontal = motion[0].hypot(motion[2]);
        let rotation = Rotation {
            yaw: (motion[0].atan2(motion[2]).to_degrees()) as f32,
            pitch: (motion[1].atan2(horizontal).to_degrees()) as f32,
        };
        let mut stack = ItemStack::new(rod.item, 1);
        stack.count = 1;
        let mut projectile = Projectile {
            uuid: self.rng.uuid(),
            owner,
            kind: ProjectileKind::FishingBobber,
            stack,
            position,
            velocity,
            synced: EntityState {
                position,
                rotation,
                on_ground: false,
            },
            rotation,
            shot: None,
            created: self.birth_tick(),
            left_owner: false,
            common: Default::default(),
            firework: None,
            eye: None,
            fishing: Some(FishingHook::new(luck, lure_speed)),
        };
        projectile.synced = projectile.state();
        let id = self.alloc_entity_id();
        if self.launch_projectile_entity(id, projectile) {
            self.players[i].fishing = Some(id);
        }
    }

    /// `FishingRodItem.use` with a bobber out: `retrieve`, the rod's wear and the sound.
    fn reel_in(&mut self, i: usize, hand: Hand, hook_id: i32, rod: &ItemStack) {
        let Some(hook) = self.projectiles.remove(&hook_id) else {
            return;
        };
        self.players[i].fishing = None;
        let damage = self.retrieve_hook(i, hook_id, &hook, rod);
        self.wear_rod(i, hand, damage);
        let origin = self.players[i].position;
        let pitch = 0.4 / (self.rng.next_f32() * 0.4 + 0.8);
        self.emit_sound("minecraft:entity.fishing_bobber.retrieve", origin, 1.0, pitch);
    }

    /// `ItemStack.hurtAndBreak(amount)` of the rod in `hand`; creative players take none.
    fn wear_rod(&mut self, i: usize, hand: Hand, amount: i32) {
        if amount <= 0 || self.players[i].game_mode == GameMode::Creative {
            return;
        }
        let slot = self.hand_slot(i, hand);
        let Some(mut stack) = self.players[i].inventory[slot].clone().filter(is_rod) else {
            return;
        };
        let max = items::max_damage(stack.item);
        if max == 0 || stack.meta.as_ref().is_some_and(|m| m.unbreakable) {
            return;
        }
        let unbreaking = u32::from(enchant_level(&stack, "minecraft:unbreaking"));
        let mut points = 0u16;
        for _ in 0..amount {
            if self.rng.below(unbreaking + 1) == 0 {
                points += 1;
            }
        }
        if points == 0 {
            return;
        }
        self.trigger_item_durability(i, &stack, stack.damage.saturating_add(points));
        stack.damage = stack.damage.saturating_add(points);
        let broke = stack.damage >= max;
        let item = stack.item;
        self.players[i].put_slot(Slot::Inventory(slot as u8), (!broke).then_some(stack));
        if broke {
            self.award_item_stat(i, super::stats::StatType::Broken, item, 1);
        }
    }

    /// The loot a bobber (or `/loot fish`) rolls: `table` with the origin, the rod and the entity
    /// that fishes (`LootContextParamSets.FISHING`), at `luck`.
    pub(super) fn roll_fishing(
        &mut self,
        table: &str,
        origin: [f64; 3],
        rod: Option<&ItemStack>,
        this_entity: Option<EntityInfo>,
        luck: f32,
    ) -> Option<Vec<ItemStack>> {
        let ctx = JsonContext {
            origin: Some(origin),
            this_entity,
            tool: rod.map(to_loot),
            luck,
            ..Default::default()
        };
        let rolled = {
            let mut world = ChunkWorld::new(&self.chunks, &mut self.maps, &*self.generator, self.dim);
            loot_json::roll_table(table.strip_prefix("minecraft:").unwrap_or(table), &ctx, &mut world, &mut self.rng)?
        };
        Some(rolled.iter().filter_map(new_item).collect())
    }

    /// `/loot fish`: [`Self::roll_fishing`] for a table named by the player; an unknown table is a
    /// command error.
    pub(super) fn fishing_loot(
        &mut self,
        table: &str,
        origin: [f64; 3],
        rod: Option<&ItemStack>,
        this_entity: Option<EntityInfo>,
    ) -> Result<Vec<ItemStack>, String> {
        let known = !table.contains(':') || table.starts_with("minecraft:");
        known
            .then(|| self.roll_fishing(table, origin, rod, this_entity, 0.0))
            .flatten()
            .ok_or_else(|| {
                format!(
                    "Can't find element '{}' of type 'minecraft:loot_table'",
                    if table.contains(':') { table.to_owned() } else { format!("minecraft:{table}") }
                )
            })
    }

    /// `FishingHook.retrieve`: what reeling in does. Returns the rod's damage.
    fn retrieve_hook(&mut self, i: usize, hook_id: i32, projectile: &Projectile, rod: &ItemStack) -> i32 {
        let Some(hook) = projectile.fishing.as_ref() else {
            return 0;
        };
        if !self.owner_may_fish(i, projectile.position) {
            return 0;
        }
        let uuid = self.players[i].profile.uuid;
        let mut damage = 0;
        if let Some(target) = hook.hooked {
            let mut event = self.fish_event(uuid, FishState::CaughtEntity, hook_id);
            if let Event::PlayerFish { entity, .. } = &mut event {
                *entity = Some(target);
            }
            self.fire(&mut event);
            if !matches!(event, Event::PlayerFish { cancelled: true, .. }) {
                self.pull_entity(i, target, projectile.position);
                self.broadcast_status(hook_id, projectile.position, EntityStatus::FishingRodReelIn);
                let mut ctx = super::triggers::Ctx {
                    tool: Some(rod.clone()),
                    ..Default::default()
                };
                if let Some(item) = self.items.get(&target) {
                    ctx.caught_items.push(item.stack.clone());
                    ctx.entities.push(("entity", super::predicates::EntityFacts::at(
                        "minecraft:item", item.position, self.dim.key(),
                    )));
                } else if let Some(facts) = self.mob_facts(target) {
                    ctx.entities.push(("entity", facts));
                } else if let Some(index) = self.players.iter().position(|p| p.entity_id == target) {
                    ctx.entities.push(("entity", self.player_facts(index)));
                }
                self.fire_trigger(i, "fishing_rod_hooked", &ctx);
            }
            damage = if self.items.contains_key(&target) { 3 } else { 5 };
        } else if hook.nibble > 0 {
            let luck = hook.luck as f32 + self.player_luck(i);
            let info = EntityInfo {
                kind: ProjectileKind::FishingBobber.entity_name().to_owned(),
                in_open_water: Some(hook.open_water),
                ..Default::default()
            };
            let origin = [projectile.position.x, projectile.position.y, projectile.position.z];
            let caught = self
                .roll_fishing("gameplay/fishing", origin, Some(rod), Some(info), luck)
                .unwrap_or_default();
            let ctx = super::triggers::Ctx {
                tool: Some(rod.clone()),
                caught_items: caught.clone(),
                entities: vec![("entity", super::predicates::EntityFacts::at(
                    "minecraft:fishing_bobber", projectile.position, self.dim.key(),
                ))],
                ..Default::default()
            };
            self.fire_trigger(i, "fishing_rod_hooked", &ctx);
            for stack in caught {
                self.catch_item(i, uuid, hook_id, projectile.position, stack);
            }
            damage = 1;
        } else {
            let state = if hook.on_ground {
                FishState::InGround
            } else if hook.state == HookState::Bobbing {
                FishState::FailedAttempt
            } else {
                FishState::ReelIn
            };
            let mut event = self.fish_event(uuid, state, hook_id);
            self.fire(&mut event);
        }
        if hook.on_ground {
            damage = 2;
        }
        damage
    }

    fn fish_event(&self, player: uuid::Uuid, state: FishState, hook: i32) -> Event {
        Event::PlayerFish {
            player,
            state,
            hook,
            caught: None,
            entity: None,
            exp: 0,
            cancelled: false,
        }
    }

    /// One caught stack: an item entity thrown towards the owner and `1..=6` experience.
    fn catch_item(&mut self, i: usize, uuid: uuid::Uuid, hook_id: i32, at: Position, stack: ItemStack) {
        let exp = self.rng.below(6) as i32 + 1;
        let mut event = self.fish_event(uuid, FishState::CaughtFish, hook_id);
        if let Event::PlayerFish { caught, exp: e, .. } = &mut event {
            *caught = Some(stack);
            *e = exp;
        }
        self.fire(&mut event);
        let Event::PlayerFish {
            caught: Some(stack),
            exp,
            cancelled: false,
            ..
        } = event
        else {
            return;
        };
        let Some(i) = self.player_index(uuid).or(Some(i)).filter(|&i| i < self.players.len()) else {
            return;
        };
        if composter_data::tags::item_has_tag(stack.item, "fishes") {
            self.award_custom(i, "fish_caught", 1);
        }
        let owner = self.players[i].position;
        let (xa, ya, za) = (owner.x - at.x, owner.y - at.y, owner.z - at.z);
        let velocity = Velocity {
            x: xa * 0.1,
            y: ya * 0.1 + (xa * xa + ya * ya + za * za).sqrt().sqrt() * 0.08,
            z: za * 0.1,
        };
        self.spawn_item_raw(at, stack, velocity, 10);
        if exp > 0 {
            self.spawn_orb(
                Position {
                    x: owner.x,
                    y: owner.y + 0.5,
                    z: owner.z + 0.5,
                },
                [0.0; 3],
                exp,
            );
        }
    }

    /// Tells everyone who sees the entity at `position` about `status`.
    fn broadcast_status(&mut self, entity_id: i32, position: Position, status: EntityStatus) {
        let chunk = position.chunk();
        for p in &mut self.players {
            if p.here && p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::EntityStatus { entity_id, status });
            }
        }
    }

    /// `FishingHook.pullEntity`: the entity is pushed a tenth of the way to the owner.
    fn pull_entity(&mut self, i: usize, target: i32, hook: Position) {
        let owner = self.players[i].position;
        let delta = [(owner.x - hook.x) * 0.1, (owner.y - hook.y) * 0.1, (owner.z - hook.z) * 0.1];
        if let Some(item) = self.items.get_mut(&target) {
            item.velocity.x += delta[0];
            item.velocity.y += delta[1];
            item.velocity.z += delta[2];
            item.velocity_dirty = true;
        } else if let Some(mob) = self.mobs.get_mut(&target) {
            mob.velocity.x += delta[0];
            mob.velocity.y += delta[1];
            mob.velocity.z += delta[2];
        } else if let Some(other) = self.players.iter().position(|p| p.entity_id == target && !p.closing) {
            self.players[other].send(ViewUpdate::Velocity(Velocity {
                x: delta[0],
                y: delta[1],
                z: delta[2],
            }));
        }
    }

    /// `shouldStopFishing` without the discard: the owner is alive, holds a rod and is near.
    fn owner_may_fish(&self, i: usize, at: Position) -> bool {
        let p = &self.players[i];
        if !p.here || p.closing || p.dead {
            return false;
        }
        let holds = [usize::from(p.held), usize::from(OFFHAND_SLOT)]
            .iter()
            .any(|&slot| p.inventory[slot].as_ref().is_some_and(is_rod));
        let (dx, dy, dz) = (p.position.x - at.x, p.position.y - at.y, p.position.z - at.z);
        holds && dx * dx + dy * dy + dz * dz <= MAX_DISTANCE_SQUARED
    }

    /// Where the entity `id` is and how tall: what a bobber can hang on.
    fn hookable(&self, id: i32) -> Option<(Position, f64)> {
        if let Some(item) = self.items.get(&id) {
            return Some((item.position, 0.25));
        }
        if let Some(mob) = self.mobs.get(&id) {
            let bb = mob.bbox();
            return (mob.appearance().health > 0.0).then_some((mob.position, bb.max[1] - bb.min[1]));
        }
        self.players
            .iter()
            .find(|p| p.entity_id == id && p.here && !p.closing && !p.dead)
            .map(|p| (p.position, player_box(p).max[1] - player_box(p).min[1]))
    }

    /// One tick of a bobber (`FishingHook.tick`); `None` when it was discarded.
    pub(super) fn tick_fishing(&mut self, id: i32, mut p: Projectile) -> Option<Projectile> {
        let mut hook = p.fishing.take()?;
        let owner = self
            .players
            .iter()
            .position(|o| o.entity_id == p.owner && o.here && !o.closing);
        let Some(i) = owner.filter(|&i| self.owner_may_fish(i, p.position)) else {
            if let Some(i) = owner {
                self.players[i].fishing = None;
            }
            return None;
        };
        if hook.on_ground {
            hook.life += 1;
            if hook.life >= MAX_LIFE_ON_GROUND {
                self.players[i].fishing = None;
                return None;
            }
        } else {
            hook.life = 0;
        }
        let cell = BlockPos::new(
            p.position.x.floor() as i32,
            p.position.y.floor() as i32,
            p.position.z.floor() as i32,
        );
        let water: Option<Fl> = self
            .fluid_at(cell)
            .filter(|f| f.kind == blocks::FluidKind::Water);
        let liquid_height = water.map_or(0.0, |f| self.fluid_height(cell, f));
        let in_water = liquid_height > 0.0;
        let mut velocity = [p.velocity.x, p.velocity.y, p.velocity.z];
        match hook.state {
            HookState::Flying => {
                if hook.hooked.is_some() {
                    p.velocity = Velocity::default();
                    hook.state = HookState::HookedInEntity;
                    p.fishing = Some(hook);
                    return Some(p);
                }
                if in_water {
                    p.velocity = Velocity {
                        x: velocity[0] * 0.3,
                        y: velocity[1] * 0.2,
                        z: velocity[2] * 0.3,
                    };
                    hook.state = HookState::Bobbing;
                    p.fishing = Some(hook);
                    return Some(p);
                }
                self.hook_collision(&mut p, &mut hook, &mut velocity, i);
            }
            HookState::HookedInEntity => {
                match hook.hooked.and_then(|e| self.hookable(e)) {
                    Some((at, height)) => {
                        p.position = Position {
                            x: at.x,
                            y: at.y + height * 0.8,
                            z: at.z,
                        };
                    }
                    None if hook.hooked.is_some() => {
                        hook.hooked = None;
                        hook.state = HookState::Flying;
                    }
                    None => {}
                }
                p.fishing = Some(hook);
                return Some(p);
            }
            HookState::Bobbing => {
                let mut force = p.position.y + velocity[1] - f64::from(cell.y) - f64::from(liquid_height);
                if force.abs() < 0.01 {
                    force += force.signum() * 0.1;
                }
                let bob = force * f64::from(self.rng.next_f32()) * 0.2;
                velocity = [velocity[0] * 0.9, velocity[1] - bob, velocity[2] * 0.9];
                if hook.nibble <= 0 && hook.time_until_hooked <= 0 {
                    hook.open_water = true;
                } else {
                    hook.open_water =
                        hook.open_water && hook.out_of_water < 10 && self.calculate_open_water(cell);
                }
                if in_water {
                    hook.out_of_water = hook.out_of_water.saturating_sub(1);
                    if hook.biting {
                        velocity[1] -= 0.1 * f64::from(self.rng.next_f32()) * f64::from(self.rng.next_f32());
                    }
                    self.catching_fish(i, id, &p, &mut hook, cell, &mut velocity);
                } else {
                    hook.out_of_water = (hook.out_of_water + 1).min(10);
                }
            }
        }
        if water.is_none() && !hook.on_ground && hook.hooked.is_none() {
            velocity[1] -= GRAVITY;
        }
        // `Entity.move`: the bobber is a 0.25 x 0.25 box.
        let bx = Bx::around(p.position, 0.25, 0.25);
        let region = swept(&bx, velocity).inflate(0.0, 0.0, 0.0);
        let mut obstacles = Vec::new();
        visit_static(&region, |pos| self.block_at(pos), |_, shape| obstacles.push(shape));
        let moved = collide(&bx, velocity, &obstacles);
        hook.on_ground = velocity[1] < 0.0 && moved[1] != velocity[1];
        let horizontal_collision = moved[0] != velocity[0] || moved[2] != velocity[2];
        p.position.x += moved[0];
        p.position.y += moved[1];
        p.position.z += moved[2];
        if hook.state == HookState::Flying && (hook.on_ground || horizontal_collision) {
            velocity = [0.0; 3];
        } else {
            for (v, m) in velocity.iter_mut().zip(moved) {
                if m != *v {
                    *v = 0.0;
                }
            }
        }
        p.velocity = Velocity {
            x: velocity[0] * 0.92,
            y: velocity[1] * 0.92,
            z: velocity[2] * 0.92,
        };
        // `updateRotation` lerps towards the direction of flight.
        if p.velocity.x != 0.0 || p.velocity.z != 0.0 || p.velocity.y != 0.0 {
            let horizontal = p.velocity.x.hypot(p.velocity.z);
            p.rotation = Rotation {
                yaw: p.velocity.x.atan2(p.velocity.z).to_degrees() as f32,
                pitch: p.velocity.y.atan2(horizontal).to_degrees() as f32,
            };
        }
        p.fishing = Some(hook);
        Some(p)
    }

    /// `checkCollision`: an entity on the way becomes the hooked one; a block stops the bobber
    /// at its surface (`onHitBlock`).
    fn hook_collision(&mut self, p: &mut Projectile, hook: &mut FishingHook, velocity: &mut [f64; 3], owner: usize) {
        let start = [p.position.x, p.position.y, p.position.z];
        let region = swept(&Bx { min: start, max: start }, *velocity);
        let trip = swept(&Bx::around(p.position, 0.25, 0.25), *velocity).inflate(1.0, 1.0, 1.0);
        p.left_owner |= !trip.intersects(&player_box(&self.players[owner]));
        let mut block: Option<f64> = None;
        visit_static(
            &region,
            |pos| self.block_at(pos),
            |_, shape| {
                if let Some(t) = ray_box(start, *velocity, &shape)
                    && block.is_none_or(|b| t < b)
                {
                    block = Some(t);
                }
            },
        );
        let mut entity: Option<(f64, i32)> = None;
        let mut consider = |t: Option<f64>, id: i32| {
            if let Some(t) = t
                && entity.is_none_or(|(best, _)| t < best)
            {
                entity = Some((t, id));
            }
        };
        for other in &self.players {
            if other.here
                && !other.closing
                && !other.dead
                && other.solid_body()
                && (other.entity_id != p.owner || p.left_owner)
            {
                consider(
                    ray_box(start, *velocity, &player_box(other).inflate(0.3, 0.3, 0.3)),
                    other.entity_id,
                );
            }
        }
        for (&mob_id, mob) in &self.mobs {
            if mob.appearance().health > 0.0 && mob.bbox().intersects(&trip) {
                consider(ray_box(start, *velocity, &mob.bbox().inflate(0.3, 0.3, 0.3)), mob_id);
            }
        }
        for (&item_id, item) in &self.items {
            let bb = Bx::around(item.position, 0.25, 0.25);
            if bb.intersects(&trip) {
                consider(ray_box(start, *velocity, &bb.inflate(0.3, 0.3, 0.3)), item_id);
            }
        }
        match (entity, block) {
            (Some((t, target)), b) if b.is_none_or(|bt| t <= bt) => {
                hook.hooked = Some(target);
            }
            (_, Some(t)) => {
                for v in velocity.iter_mut() {
                    *v *= t;
                }
            }
            _ => {}
        }
    }

    /// `FishingHook.calculateOpenWater`.
    fn calculate_open_water(&self, at: BlockPos) -> bool {
        let mut previous = Layer::Invalid;
        for dy in -1..=2 {
            let mut layer: Option<Layer> = None;
            for dx in -2..=2 {
                for dz in -2..=2 {
                    let here = self.open_water_layer(BlockPos::new(at.x + dx, at.y + dy, at.z + dz));
                    layer = Some(match layer {
                        None => here,
                        Some(l) if l == here => l,
                        Some(_) => Layer::Invalid,
                    });
                }
            }
            match layer.unwrap_or(Layer::Invalid) {
                Layer::AboveWater if previous == Layer::Invalid => return false,
                Layer::InsideWater if previous == Layer::AboveWater => return false,
                Layer::Invalid => return false,
                other => previous = other,
            }
        }
        true
    }

    fn open_water_layer(&self, pos: BlockPos) -> Layer {
        let Some(state) = self.block_at(pos) else {
            return Layer::Invalid;
        };
        if state.is_air() || blocks::name(state) == Some("minecraft:lily_pad") {
            return Layer::AboveWater;
        }
        let water_source = super::fluids::fluid_of(state).is_some_and(|f| f.kind == blocks::FluidKind::Water && f.source);
        if water_source && state_boxes(state, [0.0; 3]).next().is_none() {
            Layer::InsideWater
        } else {
            Layer::Invalid
        }
    }

    /// Sends a particle to the players near `position`.
    fn fishing_particle(&mut self, name: &str, position: Position, delta: [f32; 3], speed: f32, count: i32) {
        let Some(particle) = particles::find(name) else {
            return;
        };
        let chunk = position.chunk();
        for p in &mut self.players {
            if p.here && p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::Particle {
                    id: particle.id,
                    name: particle.name,
                    position,
                    delta,
                    speed,
                    count,
                    force: false,
                    options: Vec::new(),
                });
            }
        }
    }

    /// `FishingHook.catchingFish`: the nibble state machine of a bobber in water.
    fn catching_fish(
        &mut self,
        owner: usize,
        id: i32,
        p: &Projectile,
        hook: &mut FishingHook,
        cell: BlockPos,
        velocity: &mut [f64; 3],
    ) {
        let above = BlockPos::new(cell.x, cell.y + 1, cell.z);
        let mut speed = 1;
        if self.rng.next_f32() < 0.25 && self.precipitation_at(above) == Precipitation::Rain {
            speed += 1;
        }
        let sees_sky = self.column_top(above.x, above.z).is_none_or(|top| above.y >= top);
        if self.rng.next_f32() < 0.5 && !sees_sky {
            speed -= 1;
        }
        let at = p.position;
        if hook.nibble > 0 {
            hook.nibble -= 1;
            if hook.nibble <= 0 {
                hook.time_until_lured = 0;
                hook.time_until_hooked = 0;
                hook.biting = false;
            }
        } else if hook.time_until_hooked > 0 {
            hook.time_until_hooked -= speed;
            if hook.time_until_hooked > 0 {
                hook.fish_angle += self.triangle(0.0, 9.188) as f32;
                let angle = hook.fish_angle.to_radians();
                let (sin, cos) = angle.sin_cos();
                let fish = Position {
                    x: at.x + f64::from(sin * hook.time_until_hooked as f32 * 0.1),
                    y: at.y.floor() + 1.0,
                    z: at.z + f64::from(cos * hook.time_until_hooked as f32 * 0.1),
                };
                let splash = BlockPos::new(fish.x.floor() as i32, (fish.y - 1.0).floor() as i32, fish.z.floor() as i32);
                if self.block_at(splash).and_then(blocks::name) == Some("minecraft:water") {
                    if self.rng.next_f32() < 0.15 {
                        let bubble = Position { y: fish.y - f64::from(0.1_f32), ..fish };
                        self.fishing_particle("bubble", bubble, [sin, 0.1, cos], 0.0, 1);
                    }
                    let (dx, dz) = (sin * 0.04, cos * 0.04);
                    self.fishing_particle("fishing", fish, [dz, 0.01, -dx], 1.0, 0);
                    self.fishing_particle("fishing", fish, [-dz, 0.01, dx], 1.0, 0);
                }
            } else {
                let pitch = 1.0 + (self.rng.next_f32() - self.rng.next_f32()) * 0.4;
                self.emit_sound("minecraft:entity.fishing_bobber.splash", at, 0.25, pitch);
                let y = at.y + 0.5;
                let width = 0.25_f32;
                let count = (1.0 + width * 20.0) as i32;
                let top = Position { y, ..at };
                self.fishing_particle("bubble", top, [width, 0.0, width], 0.2, count);
                self.fishing_particle("fishing", top, [width, 0.0, width], 0.2, count);
                hook.nibble = self.next_int_in(20, 40);
                hook.biting = true;
                // `onSyncedDataUpdated`: the bite pulls the bobber down.
                velocity[1] = -0.4 * f64::from(self.next_float_in(0.6, 1.0));
                let uuid = self.players[owner].profile.uuid;
                let mut event = self.fish_event(uuid, FishState::Bite, id);
                self.fire(&mut event);
            }
        } else if hook.time_until_lured > 0 {
            hook.time_until_lured -= speed;
            let mut tease = 0.15_f32;
            if hook.time_until_lured < 20 {
                tease += (20 - hook.time_until_lured) as f32 * 0.05;
            } else if hook.time_until_lured < 40 {
                tease += (40 - hook.time_until_lured) as f32 * 0.02;
            } else if hook.time_until_lured < 60 {
                tease += (60 - hook.time_until_lured) as f32 * 0.01;
            }
            if self.rng.next_f32() < tease {
                let angle = self.next_float_in(0.0, 360.0).to_radians();
                let distance = self.next_float_in(25.0, 60.0);
                let fish = Position {
                    x: at.x + f64::from(angle.sin() * distance) * 0.1,
                    y: at.y.floor() + 1.0,
                    z: at.z + f64::from(angle.cos() * distance) * 0.1,
                };
                let splash = BlockPos::new(fish.x.floor() as i32, (fish.y - 1.0).floor() as i32, fish.z.floor() as i32);
                if self.block_at(splash).and_then(blocks::name) == Some("minecraft:water") {
                    let count = 2 + self.rng.below(2) as i32;
                    self.fishing_particle("splash", fish, [0.1, 0.0, 0.1], 0.0, count);
                }
            }
            if hook.time_until_lured <= 0 {
                hook.fish_angle = self.next_float_in(0.0, 360.0);
                hook.time_until_hooked = self.next_int_in(20, 80);
            }
        } else {
            hook.time_until_lured = self.next_int_in(100, 600) - hook.lure_speed;
        }
    }
}
