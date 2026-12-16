//! Brushing suspicious sand and suspicious gravel (`BrushItem`, `BrushableBlock`,
//! `BrushableBlockEntity`).
//!
//! - Using a brush on a block starts a 200 tick use (`BrushItem.useOn`). While it is used, every tick
//!   whose elapsed time is `5 mod 10` the block under the crosshair (within the block interaction
//!   range) is brushed: a sound plays, and a brushable block advances.
//! - A brushable block ignores brushes for 10 ticks after one counted (`BRUSH_COOLDOWN_TICKS`), forgets
//!   2 brushes every 4 ticks once 40 ticks pass without one (`BRUSH_RESET_TICKS`), shows `dusted`
//!   1 (up to 2 brushes), 2 (up to 5) and 3 (up to 9), and after 10 brushes drops its item
//!   (`archaeology` loot table, rolled on the first brush with the brusher's luck) and turns into
//!   sand or gravel. Only the completing brush wears the brush out.
//! - The item drops one block out of the first face brushed (up by default), 10 to 30 at a time
//!   (`split(nextInt(21) + 10)`), without motion.
//!
//! `BlockBrushEvent` fires for every change of the block (the dusted state and the final one).
//! Not modelled: the dust particles of `BrushItem.spawnDustParticles`, the `generate_loot` trigger.

use composter_data::{blocks, items};
use composter_world::{BlockEntity, BlockPos, BlockState, Face};

use super::Game;
use super::blocks::ContainerFate;
use super::mining::eye_height;
use super::ranged::{UseKind, Using, view_vector};
use crate::session::{Hand, Position, Velocity, ViewUpdate};

const USE_DURATION: u32 = 200;
const BRUSH_COOLDOWN_TICKS: i64 = 10;
const BRUSH_RESET_TICKS: i64 = 40;
const REQUIRED_BRUSHES_TO_BREAK: i32 = 10;

/// `BrushableBlockEntity.getCompletionState`.
pub(super) fn completion_state(count: i32) -> u8 {
    match count {
        0 => 0,
        1..=2 => 1,
        3..=5 => 2,
        _ => 3,
    }
}

/// What a brushable block turns into and its brushing sound: `(turns into, sound)`.
fn brushable(name: &str) -> Option<(&'static str, &'static str)> {
    match name {
        "minecraft:suspicious_sand" => Some(("minecraft:sand", "item.brush.brushing.sand")),
        "minecraft:suspicious_gravel" => Some(("minecraft:gravel", "item.brush.brushing.gravel")),
        _ => None,
    }
}

impl Game {
    /// `BrushItem.useOn`: starts brushing when the item in `hand` is a brush. True when it is one.
    pub(super) fn use_brush(&mut self, i: usize, hand: Hand) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(item) = self.players[i].inventory[slot]
            .as_ref()
            .map(|s| s.item)
            .filter(|&item| items::name(item) == Some("minecraft:brush"))
        else {
            return false;
        };
        if self.brush_target(i).is_some() {
            self.players[i].eating = None;
            self.players[i].using = Some(Using {
                hand,
                slot: slot as u8,
                item,
                kind: UseKind::Brush,
                contacts: Default::default(),
                ticks: 0,
            });
        }
        true
    }

    /// The block under the crosshair within reach and the face hit (`ProjectileUtil.getHitResultOnViewVector`
    /// against blocks): the first block that is not air or a fluid along the view ray.
    fn brush_target(&self, i: usize) -> Option<(BlockPos, Face)> {
        let p = &self.players[i];
        let eye = [p.position.x, p.position.y + eye_height(p.sneaking), p.position.z];
        let dir = view_vector(p.rotation);
        let reach = self.block_reach(i);
        let mut cell = [eye[0].floor() as i32, eye[1].floor() as i32, eye[2].floor() as i32];
        let step: [i32; 3] = std::array::from_fn(|a| if dir[a] > 0.0 { 1 } else { -1 });
        let mut t_max: [f64; 3] = std::array::from_fn(|a| {
            if dir[a] == 0.0 {
                f64::INFINITY
            } else {
                let edge = f64::from(cell[a] + i32::from(step[a] > 0));
                (edge - eye[a]) / dir[a]
            }
        });
        let t_delta: [f64; 3] = std::array::from_fn(|a| {
            if dir[a] == 0.0 { f64::INFINITY } else { (1.0 / dir[a]).abs() }
        });
        let mut first = true;
        let mut face = Face::Up;
        loop {
            let pos = BlockPos::new(cell[0], cell[1], cell[2]);
            if !first
                && let Some(state) = self.block_at(pos)
                && !state.is_air()
                && super::fluids::fluid_of(state).is_none()
            {
                return Some((pos, face));
            }
            first = false;
            let axis = (0..3).min_by(|&a, &b| t_max[a].total_cmp(&t_max[b]))?;
            if t_max[axis] > reach {
                return None;
            }
            cell[axis] += step[axis];
            t_max[axis] += t_delta[axis];
            face = match (axis, step[axis] > 0) {
                (0, true) => Face::West,
                (0, false) => Face::East,
                (1, true) => Face::Down,
                (1, false) => Face::Up,
                (_, true) => Face::North,
                (_, false) => Face::South,
            };
        }
    }

    /// `BrushItem.onUseTick` for the player's `ticks`th tick of brushing. False when the use ends.
    pub(super) fn tick_brush(&mut self, i: usize, ticks: u32) -> bool {
        if ticks > USE_DURATION {
            return false;
        }
        let Some((pos, face)) = self.brush_target(i) else {
            return false;
        };
        if ticks % 10 == 5 {
            self.brush_block(i, pos, face);
        }
        true
    }

    fn brush_block(&mut self, i: usize, pos: BlockPos, face: Face) {
        let Some(state) = self.block_at(pos) else {
            return;
        };
        let name = blocks::name(state).unwrap_or("");
        let sound = brushable(name).map_or("item.brush.brushing.generic", |(_, s)| s);
        self.block_sound(pos, sound, 1.0, 1.0, Some(i));
        if brushable(name).is_none() || !matches!(self.chunks.entity(pos), Some(BlockEntity::Brushable(_))) {
            return;
        }
        if self.brush_brushable(i, pos, face) {
            let slot = self.hand_slot(i, self.players[i].using.as_ref().map_or(Hand::Main, |u| u.hand));
            self.wear_item(i, slot, 1);
        }
    }

    /// `BrushableBlockEntity.brush`: true when the brushing finished the block.
    pub(super) fn brush_brushable(&mut self, i: usize, pos: BlockPos, face: Face) -> bool {
        let now = self.ticks as i64;
        let Some(BlockEntity::Brushable(b)) = self.chunks.entity_mut(pos) else {
            return false;
        };
        if b.hit_direction.is_none() {
            b.hit_direction = Some(face as u8);
        }
        b.brush_count_resets_at = now + BRUSH_RESET_TICKS;
        if now < b.cooldown_ends_at {
            return false;
        }
        b.cooldown_ends_at = now + BRUSH_COOLDOWN_TICKS;
        self.unpack_brushable(i, pos);
        let Some(BlockEntity::Brushable(b)) = self.chunks.entity_mut(pos) else {
            return false;
        };
        let previous = completion_state(b.brush_count);
        b.brush_count += 1;
        let count = b.brush_count;
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        if count >= REQUIRED_BRUSHES_TO_BREAK {
            return self.brushing_completed(i, pos, state);
        }
        self.schedule_circuit_tick(pos, 2);
        let current = completion_state(count);
        if previous != current
            && let Some(dusted) = super::fluids::with_property(state, "dusted", &current.to_string())
            && self.brush_event_allowed(i, pos, dusted)
        {
            self.apply_block_changes(&[(pos, dusted)], ContainerFate::Discard);
        }
        false
    }

    /// `BlockBrushEvent`: false when a plugin cancelled the change to `new`.
    fn brush_event_allowed(&mut self, i: usize, pos: BlockPos, new: BlockState) -> bool {
        if !self.listening() {
            return true;
        }
        let uuid = self.players[i].profile.uuid.to_string();
        !self.occur(
            "block_brush",
            vec![uuid],
            &mut vec![f64::from(pos.x), f64::from(pos.y), f64::from(pos.z), f64::from(new.0)],
        )
    }

    /// `BrushableBlockEntity.unpackLootTable` with the `archaeology` parameter set: the origin, the luck
    /// of the brusher, the brusher and the brush.
    fn unpack_brushable(&mut self, i: usize, pos: BlockPos) {
        let Some(BlockEntity::Brushable(b)) = self.chunks.entity_mut(pos) else {
            return;
        };
        let Some((table, seed)) = b.loot_table.take() else {
            return;
        };
        let brush = self.held_item(i).cloned();
        let mut ctx = super::loot_items::container_context(
            pos,
            Some(super::loot_items::player_info(brush.as_ref())),
            "",
        );
        ctx.luck = self.player_attribute_value(i, "luck").unwrap_or(0.0) as f32;
        ctx.tool = brush.as_ref().map(super::loot_items::to_loot);
        let mut rng = super::enchanting::JavaRandom::new(if seed != 0 {
            seed
        } else {
            self.rng.next_u64() as i64
        });
        let rolled = {
            let mut world = super::loot_items::ChunkWorld::new(
                &self.chunks,
                &mut self.maps,
                &*self.generator,
                self.dim,
            );
            composter_data::loot_json::roll_table(&table, &ctx, &mut world, &mut rng).or_else(|| {
                composter_data::loot_json::roll_table(
                    table.strip_prefix("minecraft:").unwrap_or(&table),
                    &ctx,
                    &mut world,
                    &mut rng,
                )
            })
        }
        .unwrap_or_default();
        // `case 0 -> EMPTY; default -> first`.
        let item = rolled.first().and_then(super::loot_items::new_item);
        if let Some(BlockEntity::Brushable(b)) = self.chunks.entity_mut(pos) {
            b.item = item;
        }
    }

    /// `BrushableBlockEntity.brushingCompleted`: the item drops and the block turns into sand or gravel.
    fn brushing_completed(&mut self, i: usize, pos: BlockPos, state: BlockState) -> bool {
        let Some(turns) = blocks::name(state)
            .and_then(brushable)
            .and_then(|(into, _)| blocks::default_state(into))
        else {
            return false;
        };
        if !self.brush_event_allowed(i, pos, turns) {
            return false;
        }
        self.unpack_brushable(i, pos);
        let Some(BlockEntity::Brushable(b)) = self.chunks.entity_mut(pos) else {
            return false;
        };
        let (item, direction) = (b.item.take(), b.hit_direction);
        if let Some(mut stack) = item {
            let direction = direction.map_or(Face::Up, face_of);
            let drop = direction.offset(pos);
            let take = (self.rng.below(21) + 10).min(u32::from(stack.count)) as u8;
            let at = Position {
                x: f64::from(drop.x) + 0.5,
                y: f64::from(drop.y) + 0.5 + 0.125,
                z: f64::from(drop.z) + 0.5,
            };
            let mut dropped = stack.clone();
            dropped.count = take;
            stack.count -= take;
            self.spawn_item_raw(at, dropped, Velocity::default(), 10);
        }
        let chunk = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::BlockBreakEffect { pos, state });
            }
        }
        self.apply_block_changes(&[(pos, turns)], ContainerFate::Discard);
        true
    }

    /// `BrushableBlock.tick` for the block entity part (`checkReset`): the brush count falls back.
    pub(super) fn brushable_check_reset(&mut self, pos: BlockPos) {
        let now = self.ticks as i64;
        let Some(BlockEntity::Brushable(b)) = self.chunks.entity_mut(pos) else {
            return;
        };
        let mut next_state = None;
        if b.brush_count != 0 && now >= b.brush_count_resets_at {
            let previous = completion_state(b.brush_count);
            b.brush_count = (b.brush_count - 2).max(0);
            let current = completion_state(b.brush_count);
            if previous != current {
                next_state = Some(current);
            }
            b.brush_count_resets_at = now + 4;
        }
        let count = b.brush_count;
        if count == 0 {
            b.hit_direction = None;
            b.brush_count_resets_at = 0;
            b.cooldown_ends_at = 0;
        }
        if let Some(current) = next_state
            && let Some(state) = self.block_at(pos)
            && let Some(dusted) = super::fluids::with_property(state, "dusted", &current.to_string())
        {
            self.apply_block_changes(&[(pos, dusted)], ContainerFate::Discard);
        }
        if count != 0 {
            self.schedule_circuit_tick(pos, 2);
        }
    }
}

fn face_of(value: u8) -> Face {
    match value {
        0 => Face::Down,
        2 => Face::North,
        3 => Face::South,
        4 => Face::West,
        5 => Face::East,
        _ => Face::Up,
    }
}
