//! Leaf decay (`LeavesBlock`): the distance to the nearest log is kept up to date by a scheduled
//! tick after every neighbour change; a non-persistent leaf block at distance 7 decays on a
//! random tick, dropping its loot (`LeavesDecayEvent` first).
use composter_data::blocks;
use composter_data::loot::LootContext;
use composter_data::tags::block_has_tag;
use composter_world::{BlockPos, BlockState, Face};

use super::kinds::{Kind, int_prop, kind_of, with_int};
use super::Game;
use crate::game::blocks::ContainerFate;

const ALL: [Face; 6] = [
    Face::Down,
    Face::Up,
    Face::North,
    Face::South,
    Face::West,
    Face::East,
];

/// `LeavesBlock.getOptionalDistanceAt`: `Some(0)` for a block that keeps leaves alive (a log),
/// the stored distance of a block that has one (leaves, scaffolding), nothing otherwise.
pub(super) fn optional_distance(state: BlockState) -> Option<i32> {
    if block_has_tag(state, "prevents_nearby_leaf_decay") {
        Some(0)
    } else {
        int_prop(state, "distance")
    }
}

fn distance_at(state: BlockState) -> i32 {
    optional_distance(state).unwrap_or(7)
}

impl Game {
    /// `LeavesBlock.updateDistance`.
    fn leaf_distance(&self, pos: BlockPos) -> i32 {
        let mut distance = 7;
        for face in ALL {
            let neighbour = self.block_at(face.offset(pos)).unwrap_or(BlockState::AIR);
            distance = distance.min(distance_at(neighbour) + 1);
            if distance == 1 {
                break;
            }
        }
        distance
    }

    /// `LeavesBlock.tick`: re-reads the distance from the neighbours.
    pub(super) fn tick_leaves(&mut self, pos: BlockPos, state: BlockState) {
        let distance = self.leaf_distance(pos);
        if let Some(next) = with_int(state, "distance", distance)
            && next != state
        {
            self.put_block(pos, next);
        }
    }

    /// `LeavesBlock.randomTick`.
    pub(super) fn random_tick_leaves(&mut self, pos: BlockPos, state: BlockState) {
        if !super::kinds::ticks(Kind::Leaves, state) {
            return;
        }
        let mut nums = vec![f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)];
        if self.occur("leaves_decay", Vec::new(), &mut nums) {
            return;
        }
        self.drop_loot(pos, state, &LootContext::player(None, false, 0), &[]);
        // `removeBlock`: a waterlogged leaf block leaves its water behind.
        let left = if super::kinds::flag_prop(state, "waterlogged") {
            blocks::default_state("minecraft:water").unwrap_or(BlockState::AIR)
        } else {
            BlockState::AIR
        };
        self.apply_block_changes(&[(pos, left)], ContainerFate::Drop);
    }

    /// `LeavesBlock.updateShape` for the six neighbours of a block that changed from `old` to
    /// `new`: a leaf block whose distance may now be wrong schedules its distance tick.
    pub(in crate::game) fn leaves_next_to_changed(
        &mut self,
        pos: BlockPos,
        old: BlockState,
        new: BlockState,
    ) {
        if optional_distance(old) == optional_distance(new) {
            return;
        }
        let from_neighbour = distance_at(new) + 1;
        for face in ALL {
            let at = face.offset(pos);
            let Some(state) = self.block_at(at) else {
                continue;
            };
            if kind_of(state) != Kind::Leaves {
                continue;
            }
            if (from_neighbour != 1 || int_prop(state, "distance") != Some(from_neighbour))
                && let Some(name) = blocks::name(state)
            {
                self.chunks.schedule_tick(at, name, 1);
            }
        }
    }

    /// Scheduled ticks of the growth blocks; false when `state` has none.
    pub(in crate::game) fn growth_scheduled_tick(&mut self, pos: BlockPos, state: BlockState) -> bool {
        match kind_of(state) {
            Kind::Leaves => {
                self.tick_leaves(pos, state);
                true
            }
            _ => false,
        }
    }
}
