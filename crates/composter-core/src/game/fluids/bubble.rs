//! Bubble columns (`BubbleColumnBlock`): soul sand pushes up, magma drags down, and entities in a
//! column are accelerated (`Entity.onAboveBubbleColumn` / `onInsideBubbleColumn`).

use composter_data::blocks::{self, FluidKind};
use composter_world::{BlockPos, BlockState};

use super::{Game, fluid_of, is_liquid_block};
use crate::game::blocks::ContainerFate;
use crate::game::phys::Bx;

/// `#enables_bubble_column_push_up` (soul sand) and `#enables_bubble_column_drag_down`
/// (magma block).
fn enabler(state: BlockState) -> Option<bool> {
    match blocks::name(state) {
        Some("minecraft:soul_sand") => Some(false),
        Some("minecraft:magma_block") => Some(true),
        _ => None,
    }
}

fn is_column(state: BlockState) -> bool {
    blocks::name(state) == Some("minecraft:bubble_column")
}

/// `BubbleColumnBlock.canOccupy`: a column, or a full water source block.
fn can_occupy(state: BlockState) -> bool {
    is_column(state) || (is_liquid_block(state) && fluid_of(state).is_some_and(|f| f.source))
}

fn column(drag_down: bool) -> BlockState {
    blocks::state_from_properties(
        "minecraft:bubble_column",
        &[("drag", if drag_down { "true" } else { "false" })],
    )
    .expect("bubble column state")
}

/// Whether the column state drags (`DRAG_DOWN`).
pub(in crate::game) fn drags_down(state: BlockState) -> bool {
    super::property(state, "drag") == Some("true")
}

impl Game {
    /// `BubbleColumnBlock.updateColumn`: fills the water above `occupy_at` with the column of
    /// `below` (or turns an orphaned column back into water).
    pub(super) fn update_bubble_column(&mut self, occupy_at: BlockPos, below: BlockState) {
        let Some(occupy) = self.block_at(occupy_at) else {
            return;
        };
        if !can_occupy(occupy) {
            return;
        }
        let target = if is_column(below) {
            below
        } else if let Some(drag) = enabler(below) {
            column(drag)
        } else if is_column(occupy) {
            blocks::default_state("minecraft:water").expect("water")
        } else {
            occupy
        };
        let mut changes = Vec::new();
        let mut pos = occupy_at;
        let mut at = occupy;
        while can_occupy(at) {
            if at != target {
                changes.push((pos, target));
            }
            pos = BlockPos::new(pos.x, pos.y + 1, pos.z);
            at = match self.block_at(pos) {
                Some(state) => state,
                None => break,
            };
        }
        if !changes.is_empty() {
            self.apply_block_changes_queued(&changes, ContainerFate::Drop);
        }
    }

    /// Reacts to a block write (`SoulSandBlock` / `MagmaBlock` / `BubbleColumnBlock` shape
    /// updates): columns grow from an enabler under water and disappear with it.
    pub(super) fn bubble_columns_changed(
        &mut self,
        pos: BlockPos,
        old: BlockState,
        new: BlockState,
    ) {
        let above = BlockPos::new(pos.x, pos.y + 1, pos.z);
        let below_pos = BlockPos::new(pos.x, pos.y - 1, pos.z);
        if enabler(old) != enabler(new) || (is_column(old) && !is_column(new)) {
            self.update_bubble_column(above, new);
        }
        let placed_water = can_occupy(new) && !is_column(new) && !can_occupy(old);
        if placed_water && let Some(below) = self.block_at(below_pos) {
            self.update_bubble_column(pos, below);
        }
    }

    /// `Entity.updateFluidHeightAndDoFluidPushing` and bubble columns for a mob: flowing water
    /// and lava push it, columns lift or drag it. Fire-proof lava walkers and the dragon are
    /// not pushed by lava / at all.
    pub(in crate::game) fn mob_fluid_effects(&mut self, id: i32) {
        let Some(mob) = self.mobs.get(&id) else {
            return;
        };
        if mob.dragon.is_some() {
            return;
        }
        let bx = mob.bbox();
        let lava_walker = matches!(
            mob.name,
            "minecraft:strider" | "minecraft:magma_cube" | "minecraft:ghast" | "minecraft:blaze"
        );
        let mut v = [mob.velocity.x, mob.velocity.y, mob.velocity.z];
        for kind in [FluidKind::Water, FluidKind::Lava] {
            if kind == FluidKind::Lava && lava_walker {
                continue;
            }
            let (depth, flow) = self.fluid_push(&bx, kind, false);
            if depth > 0.0 {
                Game::apply_fluid_push(kind, flow, &mut v);
            }
        }
        self.bubble_column_push(&bx, &mut v);
        let mob = self.mobs.get_mut(&id).expect("mob exists");
        mob.velocity.x = v[0];
        mob.velocity.y = v[1];
        mob.velocity.z = v[2];
    }

    /// The push of the bubble columns a box touches on `velocity`; true when it is inside one.
    pub(in crate::game) fn bubble_column_push(&self, bx: &Bx, velocity: &mut [f64; 3]) -> bool {
        let b = bx.inflate(-1.0e-7, -1.0e-7, -1.0e-7);
        let mut inside = false;
        for x in b.min[0].floor() as i32..b.max[0].ceil() as i32 {
            for y in b.min[1].floor() as i32..b.max[1].ceil() as i32 {
                for z in b.min[2].floor() as i32..b.max[2].ceil() as i32 {
                    let pos = BlockPos::new(x, y, z);
                    let Some(state) = self.physics_block_at(pos).filter(|s| is_column(*s)) else {
                        continue;
                    };
                    inside = true;
                    let drag = drags_down(state);
                    let above = self.physics_block_at(BlockPos::new(x, y + 1, z));
                    let nothing_above = above.is_none_or(|s| {
                        blocks::collision_boxes(s).is_empty() && fluid_of(s).is_none()
                    });
                    velocity[1] = match (nothing_above, drag) {
                        (true, true) => (velocity[1] - 0.03).max(-0.9),
                        (true, false) => (velocity[1] + 0.1).min(1.8),
                        (false, true) => (velocity[1] - 0.03).max(-0.3),
                        (false, false) => (velocity[1] + 0.06).min(0.7),
                    };
                }
            }
        }
        inside
    }
}
