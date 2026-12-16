//! The target block (`TargetBlock`): a projectile that hits it makes it emit a redstone signal
//! whose strength follows the accuracy of the hit.
//!
//! The strength is `max(1, ceil(15 * clamp((0.5 - d) / 0.5, 0, 1)))` where `d` is the largest
//! distance from the face centre along the two axes of the hit face. The signal lasts 20 ticks
//! for an arrow (or trident) and 8 ticks for any other projectile; a hit while the block is
//! still powered (a tick is pending) keeps the signal. A projectile shot by a player awards the
//! `target_hit` trigger with the strength and the hit position.

use composter_data::blocks;
use composter_world::BlockPos;

use super::Game;
use super::predicates::EntityFacts;
use super::triggers::Ctx;
use crate::session::{Position, ProjectileKind};

const ARROW_TICKS: u64 = 20;
const OTHER_TICKS: u64 = 8;

/// `TargetBlock.getRedstoneStrength`: the signal of a hit at `hit` on the block `pos`.
pub(super) fn redstone_strength(pos: BlockPos, hit: [f64; 3]) -> u8 {
    let frac = |v: f64, base: i32| (v - f64::from(base)).clamp(0.0, 1.0);
    let d = [
        (frac(hit[0], pos.x) - 0.5).abs(),
        (frac(hit[1], pos.y) - 0.5).abs(),
        (frac(hit[2], pos.z) - 0.5).abs(),
    ];
    // The axis of the face that was hit: the coordinate closest to a block boundary.
    let axis = (0..3)
        .max_by(|&a, &b| d[a].total_cmp(&d[b]))
        .unwrap_or(1);
    let distance = (0..3)
        .filter(|&a| a != axis)
        .map(|a| d[a])
        .fold(0.0_f64, f64::max);
    let strength = (15.0 * ((0.5 - distance) / 0.5).clamp(0.0, 1.0)).ceil() as u8;
    strength.max(1)
}

impl Game {
    /// A projectile of `kind` from `owner` (0: none) hit the block at `pos` at `hit`.
    pub(in crate::game) fn target_block_hit(
        &mut self,
        kind: ProjectileKind,
        owner: i32,
        pos: BlockPos,
        hit: [f64; 3],
    ) {
        let Some(state) = self.block_at(pos) else {
            return;
        };
        if blocks::name(state) != Some("minecraft:target") {
            return;
        }
        let strength = redstone_strength(pos, hit);
        let duration = if kind.is_shot() { ARROW_TICKS } else { OTHER_TICKS };
        if self.chunks.pending_tick(pos) != Some("minecraft:target") {
            let power = strength.to_string();
            if let Some(powered) = blocks::state_from_properties(
                "minecraft:target",
                &[("power", power.as_str())],
            ) {
                self.put_block(pos, powered);
                self.schedule_circuit_tick(pos, duration);
                self.notify_circuits(pos);
                self.settle_circuits();
            }
        }
        if let Some(i) = self.players.iter().position(|p| p.entity_id == owner && !p.closing) {
            let at = Position {
                x: hit[0],
                y: hit[1],
                z: hit[2],
            };
            self.award_custom(i, "target_hit", 1);
            let projectile = EntityFacts::at(kind.entity_name(), at, self.dim.key());
            self.fire_trigger(
                i,
                "target_hit",
                &Ctx {
                    entities: vec![("projectile", projectile)],
                    signal: Some(i32::from(strength)),
                    ..Default::default()
                },
            );
        }
    }

    /// The block tick of a target block: the signal ends.
    pub(super) fn target_tick(&mut self, pos: BlockPos) {
        if let Some(off) = blocks::state_from_properties("minecraft:target", &[("power", "0")])
            && self.block_at(pos) != Some(off)
        {
            self.put_block(pos, off);
            self.notify_circuits(pos);
            self.settle_circuits();
        }
    }
}
