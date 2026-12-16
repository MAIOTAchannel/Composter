//! Random ticks that spread or fade a block: grass and mycelium, nylium, melting ice and snow.
use composter_data::blocks::{self, FluidKind};
use composter_data::loot::LootContext;
use composter_data::tags::block_has_tag;
use composter_world::{BlockPos, BlockState};

use super::kinds::{int_prop, with_prop};
use super::{Game, offset};
use crate::extension::BlockChangeKind;
use crate::game::blocks::ContainerFate;

fn up(pos: BlockPos) -> BlockPos {
    offset(pos, 0, 1, 0)
}

impl Game {
    /// `BlockSpreadEvent`, then the new block without neighbour updates (`setBlock` flag 2).
    pub(super) fn spread_block(&mut self, source: BlockPos, target: BlockPos, state: BlockState) -> bool {
        if !self.block_change_allowed(BlockChangeKind::Spread, target, state, Some(source)) {
            return false;
        }
        self.put_block(target, state);
        true
    }

    pub(super) fn block_light(&self, pos: BlockPos) -> u8 {
        self.chunks.get(pos.chunk()).map_or(0, |chunk| {
            chunk.block_light((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
        })
    }

    /// `IceBlock.randomTick`.
    pub(super) fn random_tick_ice(&mut self, pos: BlockPos, state: BlockState) {
        let dampening = i32::from(blocks::light_opacity(state));
        if i32::from(self.block_light(pos)) <= 11 - dampening {
            return;
        }
        let Some(melted) = self.frosted_melt_state() else {
            return;
        };
        if self.block_change_allowed(BlockChangeKind::Fade, pos, melted, None) {
            self.apply_block_changes(&[(pos, melted)], ContainerFate::Discard);
        }
    }

    /// `SnowLayerBlock.randomTick`: warm light melts the snow and it drops its loot.
    pub(super) fn random_tick_snow(&mut self, pos: BlockPos, state: BlockState) {
        if self.block_light(pos) <= 11 {
            return;
        }
        if !self.block_change_allowed(BlockChangeKind::Fade, pos, BlockState::AIR, None) {
            return;
        }
        self.drop_loot(pos, state, &LootContext::player(None, false, 0), &[]);
        self.apply_block_changes(&[(pos, BlockState::AIR)], ContainerFate::Drop);
    }

    /// `SpreadingSnowyBlock.canStayAlive` (the light check is by the block's light opacity).
    fn spreading_can_stay_alive(&self, pos: BlockPos) -> bool {
        let Some(above) = self.block_at(up(pos)) else {
            return false;
        };
        if blocks::name(above) == Some("minecraft:snow") && int_prop(above, "layers") == Some(1) {
            return true;
        }
        if blocks::fluid(above).is_some_and(|f| f.amount == 8) {
            return false;
        }
        blocks::light_opacity(above) < 15
    }

    fn spreading_can_propagate(&self, pos: BlockPos) -> bool {
        self.spreading_can_stay_alive(pos)
            && !self
                .block_at(up(pos))
                .and_then(blocks::fluid)
                .is_some_and(|f| f.kind == FluidKind::Water)
    }

    /// `SpreadingSnowyBlock.randomTick`: grass and mycelium die under cover and spread to dirt.
    pub(super) fn random_tick_spreading(&mut self, pos: BlockPos, state: BlockState) {
        let Some(dirt) = blocks::default_state("minecraft:dirt") else {
            return;
        };
        if !self.spreading_can_stay_alive(pos) {
            if self.block_change_allowed(BlockChangeKind::Fade, pos, dirt, None) {
                self.apply_block_changes(&[(pos, dirt)], ContainerFate::Discard);
            }
            return;
        }
        if self.max_local_brightness(up(pos)) < 9 {
            return;
        }
        let Some(own) = blocks::name(state).and_then(blocks::default_state) else {
            return;
        };
        for _ in 0..4 {
            let r = &mut self.random_ticks.chance_rng;
            let (dx, dy, dz) = (
                r.below(3) as i32 - 1,
                r.below(5) as i32 - 3,
                r.below(3) as i32 - 1,
            );
            let test = offset(pos, dx, dy, dz);
            if self.block_at(test) != Some(dirt) || !self.spreading_can_propagate(test) {
                continue;
            }
            let snowy = self
                .block_at(up(test))
                .is_some_and(|s| block_has_tag(s, "snow"));
            let next = with_prop(own, "snowy", if snowy { "true" } else { "false" }).unwrap_or(own);
            if self.block_change_allowed(BlockChangeKind::Spread, test, next, Some(pos)) {
                self.apply_block_changes(&[(test, next)], ContainerFate::Discard);
            }
        }
    }

    /// `NyliumBlock.randomTick`: nylium under a covering block turns back into netherrack.
    pub(super) fn random_tick_nylium(&mut self, pos: BlockPos, _state: BlockState) {
        let covered = self
            .block_at(up(pos))
            .is_none_or(|above| blocks::light_opacity(above) >= 15);
        if covered
            && let Some(rack) = blocks::default_state("minecraft:netherrack")
            && self.block_change_allowed(BlockChangeKind::Fade, pos, rack, None)
        {
            self.apply_block_changes(&[(pos, rack)], ContainerFate::Discard);
        }
    }
}
