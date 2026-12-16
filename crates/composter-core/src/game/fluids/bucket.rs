//! Buckets (`BucketItem`, `BucketPickup`, `LiquidBlockContainer`), cauldrons
//! (`CauldronInteractions`) and the server-side ray through fluids
//! (`Item.getPlayerPOVHitResult`).
//!
//! Java sends `UseItem` for a bucket (after `UseItemOn` was not consumed) and the server
//! traces the ray itself: an empty bucket hits fluid sources, a full one ignores fluids.
//! Bedrock sends the clicked block and face; that is taken as the hit.

use composter_data::blocks::{self, FluidKind};
use composter_data::items;
use composter_data::loot::LootContext;
use composter_world::{BlockPos, BlockState, Face};

use super::{Fl, container_accepts, fluid_of, is_liquid_block, liquid_block, property};
use crate::game::Game;
use crate::game::blocks::ContainerFate;
use crate::game::inventory::add_to_main;
use crate::extension::Event;
use crate::session::{Edition, GameMode, Hand, ItemStack, Rotation, Slot};

/// What `BucketPickup.pickupBlock` gives.
pub(in crate::game) struct Pickup {
    pub item: &'static str,
    pub sound: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bucket {
    Empty,
    Fluid(FluidKind),
    /// A bucket with a fish, axolotl or tadpole in it (`MobBucketItem`).
    Mob(&'static str),
}

fn bucket_of(name: &str) -> Option<Bucket> {
    match name {
        "minecraft:bucket" => Some(Bucket::Empty),
        "minecraft:water_bucket" => Some(Bucket::Fluid(FluidKind::Water)),
        "minecraft:lava_bucket" => Some(Bucket::Fluid(FluidKind::Lava)),
        _ => crate::game::mobs::buckets::mob_of_bucket(name).map(Bucket::Mob),
    }
}

struct Hit {
    pos: BlockPos,
    face: Face,
}

/// Entry distance and face of a ray against a box (world coordinates).
fn ray_box(origin: [f64; 3], dir: [f64; 3], min: [f64; 3], max: [f64; 3]) -> Option<(f64, Face)> {
    let mut near = f64::NEG_INFINITY;
    let mut far = f64::INFINITY;
    let mut axis = 0;
    for a in 0..3 {
        if dir[a].abs() < 1.0e-12 {
            if origin[a] < min[a] || origin[a] > max[a] {
                return None;
            }
            continue;
        }
        let (t1, t2) = ((min[a] - origin[a]) / dir[a], (max[a] - origin[a]) / dir[a]);
        let (lo, hi) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
        if lo > near {
            near = lo;
            axis = a;
        }
        far = far.min(hi);
    }
    if near > far || far < 0.0 {
        return None;
    }
    let face = match (axis, dir[axis] > 0.0) {
        (0, true) => Face::West,
        (0, false) => Face::East,
        (1, true) => Face::Down,
        (1, false) => Face::Up,
        (_, true) => Face::North,
        (_, false) => Face::South,
    };
    Some((near.max(0.0), face))
}

impl Game {
    /// `BucketPickup.pickupBlock`: takes the fluid out of the block and says what it gave.
    pub(in crate::game) fn pickup_block(
        &mut self,
        pos: BlockPos,
        state: BlockState,
    ) -> Option<Pickup> {
        let name = blocks::name(state)?;
        if is_liquid_block(state) {
            let fl = fluid_of(state).filter(|f| f.source)?;
            self.set_fluid_block(pos, BlockState::AIR);
            return Some(match fl.kind {
                FluidKind::Water => Pickup {
                    item: "minecraft:water_bucket",
                    sound: "item.bucket.fill",
                },
                FluidKind::Lava => Pickup {
                    item: "minecraft:lava_bucket",
                    sound: "item.bucket.fill_lava",
                },
            });
        }
        match name {
            "minecraft:bubble_column" => {
                self.set_fluid_block(pos, BlockState::AIR);
                Some(Pickup {
                    item: "minecraft:water_bucket",
                    sound: "item.bucket.fill",
                })
            }
            "minecraft:powder_snow" => {
                self.set_fluid_block(pos, BlockState::AIR);
                Some(Pickup {
                    item: "minecraft:powder_snow_bucket",
                    sound: "item.bucket.fill_powder_snow",
                })
            }
            _ if property(state, "waterlogged") == Some("true") => {
                let dry = super::with_property(state, "waterlogged", "false")?;
                self.set_fluid_block(pos, dry);
                Some(Pickup {
                    item: "minecraft:water_bucket",
                    sound: "item.bucket.fill",
                })
            }
            _ => None,
        }
    }

    /// `BucketItem.emptyContents`: places the fluid at `pos` (or in front of the hit block
    /// when `pos` cannot take it). `user` is the player (sneaking skips replacing), `None`
    /// for a dispenser.
    pub(in crate::game) fn bucket_empty(
        &mut self,
        user: Option<usize>,
        pos: BlockPos,
        kind: FluidKind,
        hit: Option<(BlockPos, Face)>,
    ) -> bool {
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        let may_replace = blocks::is_replaceable(state) || !blocks::is_solid(state);
        let sneaking = user.is_some_and(|i| self.players[i].sneaking);
        let container = container_accepts(state, kind);
        let can_place = may_replace || container == Some(true);
        if !(state.is_air() || can_place && (!sneaking || hit.is_none())) {
            return hit
                .is_some_and(|(at, face)| self.bucket_empty(user, face.offset(at), kind, None));
        }
        if kind == FluidKind::Water && self.dim.is_ultrawarm() {
            // The water evaporates (`BucketItem.emptyContents`, `WATER_EVAPORATES`).
            let pitch = 2.6 + (self.rng.next_f32() - self.rng.next_f32()) * 0.8;
            self.block_sound(pos, "block.fire.extinguish", 0.5, pitch, user);
            return true;
        }
        let sound = match kind {
            FluidKind::Water => "item.bucket.empty",
            FluidKind::Lava => "item.bucket.empty_lava",
        };
        if container.is_some() && kind == FluidKind::Water {
            self.place_liquid(pos, state);
            self.block_sound(pos, sound, 1.0, 1.0, user);
            return true;
        }
        let new = liquid_block(Fl::source(kind));
        if state == new {
            return false;
        }
        let liquid =
            is_liquid_block(state) || blocks::name(state) == Some("minecraft:bubble_column");
        if may_replace && !liquid && !state.is_air() {
            self.drop_loot(pos, state, &LootContext::player(None, false, 0), &[]);
        }
        self.set_fluid_block(pos, new);
        self.block_sound(pos, sound, 1.0, 1.0, user);
        true
    }

    /// The server-side ray of `getPlayerPOVHitResult`: the first block hit by the player's
    /// look, and, for an empty bucket, fluid sources (their surface is `8/9` high).
    fn fluid_ray(&self, origin: [f64; 3], dir: [f64; 3], reach: f64, sources: bool) -> Option<Hit> {
        let mut cell: [i32; 3] = std::array::from_fn(|a| origin[a].floor() as i32);
        let step: [i32; 3] = std::array::from_fn(|a| if dir[a] > 0.0 { 1 } else { -1 });
        let mut t_max: [f64; 3] = std::array::from_fn(|a| {
            if dir[a].abs() < 1.0e-12 {
                f64::INFINITY
            } else {
                let boundary = f64::from(if dir[a] > 0.0 { cell[a] + 1 } else { cell[a] });
                (boundary - origin[a]) / dir[a]
            }
        });
        let t_delta: [f64; 3] = std::array::from_fn(|a| {
            if dir[a].abs() < 1.0e-12 {
                f64::INFINITY
            } else {
                (1.0 / dir[a]).abs()
            }
        });
        for _ in 0..64 {
            let pos = BlockPos::new(cell[0], cell[1], cell[2]);
            if let Some(state) = self.block_at(pos) {
                let at = [f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)];
                let mut best: Option<(f64, Face)> = None;
                let mut consider = |hit: Option<(f64, Face)>| {
                    if let Some(h) = hit
                        && h.0 <= reach
                        && best.is_none_or(|b| h.0 < b.0)
                    {
                        best = Some(h);
                    }
                };
                if !state.is_air() && !is_liquid_block(state) {
                    let boxes = blocks::collision_boxes(state);
                    if boxes.is_empty() {
                        consider(ray_box(
                            origin,
                            dir,
                            at,
                            [at[0] + 1.0, at[1] + 1.0, at[2] + 1.0],
                        ));
                    }
                    for b in boxes {
                        consider(ray_box(
                            origin,
                            dir,
                            [at[0] + b.min_x, at[1] + b.min_y, at[2] + b.min_z],
                            [at[0] + b.max_x, at[1] + b.max_y, at[2] + b.max_z],
                        ));
                    }
                }
                if sources && let Some(fl) = fluid_of(state).filter(|f| f.source) {
                    let h = f64::from(self.fluid_height(pos, fl));
                    consider(ray_box(origin, dir, at, [at[0] + 1.0, at[1] + h, at[2] + 1.0]));
                }
                if let Some((_, face)) = best {
                    return Some(Hit { pos, face });
                }
            }
            let a = (0..3)
                .min_by(|x, y| t_max[*x].total_cmp(&t_max[*y]))
                .unwrap_or(0);
            if t_max[a] > reach {
                return None;
            }
            cell[a] += step[a];
            t_max[a] += t_delta[a];
        }
        None
    }

    /// `UseItem` with a bucket in hand. False if the hand holds none.
    pub(in crate::game) fn use_bucket(
        &mut self,
        i: usize,
        hand: Hand,
        rotation: Option<Rotation>,
    ) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(bucket) = self.players[i].inventory[slot]
            .as_ref()
            .and_then(|s| items::name(s.item))
            .and_then(bucket_of)
        else {
            return false;
        };
        if !self.bucket_allowed(i) {
            return true;
        }
        if let Some(hit) = self.player_fluid_ray(i, rotation, bucket == Bucket::Empty) {
            self.bucket_hit(i, hand, bucket, &hit);
        }
        true
    }

    fn player_fluid_ray(&self, i: usize, rotation: Option<Rotation>, sources: bool) -> Option<Hit> {
        let p = &self.players[i];
        let rotation = rotation.unwrap_or(p.rotation);
        let (yaw, pitch) = (
            f64::from(rotation.yaw).to_radians(),
            f64::from(rotation.pitch).to_radians(),
        );
        let dir = [
            -yaw.sin() * pitch.cos(),
            -pitch.sin(),
            yaw.cos() * pitch.cos(),
        ];
        let origin = [
            p.position.x,
            p.position.y + crate::game::mining::eye_height(p.sneaking),
            p.position.z,
        ];
        let reach = if p.game_mode == GameMode::Creative {
            5.0
        } else {
            4.5
        };
        self.fluid_ray(origin, dir, reach, sources)
    }

    /// SpawnEggItem.use (as opposed to useOn). The source must be the first ray
    /// hit and a liquid block, not just a waterlogged block. No downward search.
    pub(in crate::game) fn use_spawn_egg_in_fluid(
        &mut self, i: usize, hand: Hand, rotation: Option<Rotation>,
    ) -> bool {
        let Some(kind) = self.players[i].inventory[self.hand_slot(i, hand)]
            .as_ref().and_then(|stack| composter_data::entities::spawn_egg(stack.item))
        else { return false };
        if !matches!(self.players[i].game_mode, GameMode::Survival | GameMode::Creative) {
            return false;
        }
        let Some(Hit { pos, .. }) = self.player_fluid_ray(i, rotation, true) else { return false };
        if !self.block_at(pos).is_some_and(is_liquid_block) {
            return false;
        }
        if self.protected_spawn(i, pos) {
            self.reject_blocks(i, &[pos]);
            self.spawn_protection_message(i, pos);
            return false;
        }
        let at = composter_world::Position {
            x: f64::from(pos.x) + 0.5, y: f64::from(pos.y), z: f64::from(pos.z) + 0.5,
        };
        self.spawn_from_egg(i, hand, kind, at, pos)
    }

    /// Survival and creative players only, and once per tick for the same click.
    fn bucket_allowed(&mut self, i: usize) -> bool {
        let p = &self.players[i];
        if !matches!(p.game_mode, GameMode::Survival | GameMode::Creative) || p.closing {
            return false;
        }
        let uuid = p.profile.uuid;
        if self.fluids.bucket_tick.get(&uuid) == Some(&self.ticks) {
            return false;
        }
        self.fluids.bucket_tick.insert(uuid, self.ticks);
        true
    }

    /// Fires [`Event::PlayerBucket`]; the stack the bucket becomes, or `None` when cancelled.
    fn bucket_event(
        &mut self,
        i: usize,
        hand: Hand,
        hit: &Hit,
        fill: bool,
        result: &str,
    ) -> Option<String> {
        let slot = self.hand_slot(i, hand);
        let bucket = self.players[i].inventory[slot].clone()?;
        let result_stack = ItemStack::new(items::id(result)?, 1);
        let uuid = self.players[i].profile.uuid;
        let mut event = Event::PlayerBucket {
            player: uuid,
            fill,
            pos: hit.pos,
            face: hit.face,
            bucket,
            result: result_stack,
            cancelled: false,
        };
        self.fire(&mut event);
        let Event::PlayerBucket {
            result,
            cancelled: false,
            ..
        } = event
        else {
            return None;
        };
        self.player_index(uuid)?;
        items::name(result.item).map(str::to_owned)
    }

    /// What `pickup_block` would give for `state`, without changing anything.
    fn pickup_preview(state: BlockState) -> Option<&'static str> {
        let name = blocks::name(state)?;
        if is_liquid_block(state) {
            let fl = fluid_of(state).filter(|f| f.source)?;
            return Some(match fl.kind {
                FluidKind::Water => "minecraft:water_bucket",
                FluidKind::Lava => "minecraft:lava_bucket",
            });
        }
        match name {
            "minecraft:bubble_column" => Some("minecraft:water_bucket"),
            "minecraft:powder_snow" => Some("minecraft:powder_snow_bucket"),
            _ if property(state, "waterlogged") == Some("true") => Some("minecraft:water_bucket"),
            _ => None,
        }
    }

    fn bucket_hit(&mut self, i: usize, hand: Hand, bucket: Bucket, hit: &Hit) {
        let target = hit.face.offset(hit.pos);
        if self.protected_spawn(i, hit.pos) {
            self.spawn_protection_message(i, hit.pos);
            self.reject_blocks(i, &[hit.pos, target]);
            return;
        }
        match bucket {
            Bucket::Fluid(kind) => {
                let Some(result) = self.bucket_event(i, hand, hit, false, "minecraft:bucket") else {
                    return;
                };
                let clicked = self.block_at(hit.pos);
                let place = if kind == FluidKind::Water
                    && clicked.is_some_and(|s| container_accepts(s, kind).is_some())
                {
                    hit.pos
                } else {
                    target
                };
                if self.bucket_empty(Some(i), place, kind, Some((hit.pos, hit.face))) {
                    self.bucket_result(i, hand, &result, false);
                }
            }
            Bucket::Mob(mob) => {
                let Some(result) = self.bucket_event(i, hand, hit, false, "minecraft:bucket") else {
                    return;
                };
                let clicked = self.block_at(hit.pos);
                let place = if clicked.is_some_and(|s| container_accepts(s, FluidKind::Water).is_some()) {
                    hit.pos
                } else {
                    target
                };
                let held = self.players[i].inventory[self.hand_slot(i, hand)].clone();
                if !crate::game::mobs::buckets::bucket_has_water(mob) {
                    // `MobBucketItem.emptyContents` with `Fluids.EMPTY`: only the sound, then the cube.
                    let place = target;
                    self.world_sound("item.bucket.empty_sulfur_cube", crate::session::Position { x: f64::from(place.x) + 0.5, y: f64::from(place.y), z: f64::from(place.z) + 0.5 }, 1.0, 1.0);
                    self.release_bucket_mob(mob, place, held.as_ref());
                    self.bucket_result(i, hand, &result, false);
                    return;
                }
                if self.bucket_empty(Some(i), place, FluidKind::Water, Some((hit.pos, hit.face))) {
                    self.release_bucket_mob(mob, place, held.as_ref());
                    self.bucket_result(i, hand, &result, false);
                }
            }
            Bucket::Empty => {
                let Some(state) = self.block_at(hit.pos) else {
                    return;
                };
                let Some(preview) = Self::pickup_preview(state) else {
                    return;
                };
                let Some(result) = self.bucket_event(i, hand, hit, true, preview) else {
                    return;
                };
                if let Some(pickup) = self.pickup_block(hit.pos, state) {
                    self.block_sound(hit.pos, pickup.sound, 1.0, 1.0, Some(i));
                    self.bucket_result(i, hand, &result, true);
                }
            }
        }
    }

    /// `ItemUtils.createFilledResult`: the held bucket becomes `item`. Creative players keep
    /// the bucket, and get a filled one only if they have none.
    fn bucket_result(&mut self, i: usize, hand: Hand, item: &str, filled: bool) {
        let Some(id) = items::id(item) else {
            return;
        };
        if filled {
            self.fire_trigger(
                i,
                "filled_bucket",
                &crate::game::triggers::Ctx {
                    item: Some(ItemStack::new(id, 1)),
                    ..Default::default()
                },
            );
        }
        self.give_bucket_result(i, hand, ItemStack::new(id, 1), filled);
    }

    /// Puts `result` where the held bucket was (see [`Self::bucket_result`]).
    pub(in crate::game) fn give_bucket_result(
        &mut self,
        i: usize,
        hand: Hand,
        result: ItemStack,
        filled: bool,
    ) {
        let id = result.item;
        let slot = self.hand_slot(i, hand);
        let p = &mut self.players[i];
        if p.game_mode == GameMode::Creative {
            if filled && !p.inventory.iter().flatten().any(|s| s.item == id) {
                add_to_main(p, result);
            }
            return;
        }
        let Some(mut stack) = p.inventory[slot].clone() else {
            return;
        };
        if stack.count <= 1 {
            p.put_slot(Slot::Inventory(slot as u8), Some(result));
            return;
        }
        stack.count -= 1;
        p.put_slot(Slot::Inventory(slot as u8), Some(stack));
        if add_to_main(&mut self.players[i], result.clone()) != 0 {
            self.throw_stack(i, result);
        }
    }

    /// A click on a block with a bucket: cauldrons for everybody; for Bedrock, which sends
    /// the clicked block instead of a separate `UseItem`, also the bucket itself.
    pub(in crate::game) fn use_bucket_click(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        face: Face,
        clicked: BlockState,
    ) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(item) = self.players[i].inventory[slot]
            .as_ref()
            .and_then(|s| items::name(s.item))
        else {
            return false;
        };
        let is_cauldron = matches!(
            blocks::name(clicked),
            Some(
                "minecraft:cauldron"
                    | "minecraft:water_cauldron"
                    | "minecraft:lava_cauldron"
                    | "minecraft:powder_snow_cauldron"
            )
        );
        if is_cauldron
            && !self.players[i].sneaking
            && matches!(
                self.players[i].game_mode,
                GameMode::Survival | GameMode::Creative
            )
            && self.use_cauldron(i, hand, pos, clicked, item)
        {
            return true;
        }
        let Some(bucket) = bucket_of(item) else {
            return false;
        };
        if self.players[i].profile.edition != Edition::Bedrock {
            return false;
        }
        if self.bucket_allowed(i) {
            self.bucket_hit(i, hand, bucket, &Hit { pos, face });
        }
        true
    }

    fn use_cauldron(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        state: BlockState,
        item: &str,
    ) -> bool {
        let full = |name: &str| blocks::state_from_properties(name, &[("level", "3")]);
        let above_water = self
            .fluid_at(BlockPos::new(pos.x, pos.y + 1, pos.z))
            .is_some_and(|f| f.kind == FluidKind::Water);
        let cauldron = || blocks::default_state("minecraft:cauldron");
        let (new, sound, result, filled) = match item {
            "minecraft:water_bucket" => (
                full("minecraft:water_cauldron"),
                "item.bucket.empty",
                "minecraft:bucket",
                false,
            ),
            "minecraft:lava_bucket" | "minecraft:powder_snow_bucket" if above_water => {
                return true;
            }
            "minecraft:lava_bucket" => (
                blocks::default_state("minecraft:lava_cauldron"),
                "item.bucket.empty_lava",
                "minecraft:bucket",
                false,
            ),
            "minecraft:powder_snow_bucket" => (
                full("minecraft:powder_snow_cauldron"),
                "item.bucket.empty_powder_snow",
                "minecraft:bucket",
                false,
            ),
            "minecraft:bucket" => {
                let level_full = property(state, "level") == Some("3");
                match blocks::name(state) {
                    Some("minecraft:water_cauldron") if level_full => {
                        (cauldron(), "item.bucket.fill", "minecraft:water_bucket", true)
                    }
                    Some("minecraft:lava_cauldron") => (
                        cauldron(),
                        "item.bucket.fill_lava",
                        "minecraft:lava_bucket",
                        true,
                    ),
                    Some("minecraft:powder_snow_cauldron") if level_full => (
                        cauldron(),
                        "item.bucket.fill_powder_snow",
                        "minecraft:powder_snow_bucket",
                        true,
                    ),
                    _ => return false,
                }
            }
            _ => return false,
        };
        let Some(new) = new else {
            return false;
        };
        // `CauldronLevelChangeEvent`: a plugin may veto the change or change the level.
        let reason = if filled { "BUCKET_FILL" } else { "BUCKET_EMPTY" };
        let Some(new) = self.cauldron_change(pos, state, new, reason, Some(i)) else {
            return true;
        };
        self.bucket_result(i, hand, result, filled);
        self.apply_block_changes(&[(pos, new)], ContainerFate::Drop);
        self.block_sound(pos, sound, 1.0, 1.0, Some(i));
        true
    }
}
