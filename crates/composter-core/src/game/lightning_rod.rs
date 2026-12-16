//! Lightning rods and what a bolt does to blocks (`LightningRodBlock`, `ServerLevel.findLightningRod`,
//! `LightningBolt.powerLightningRod` / `clearCopperOnLightningStrike`).
//!
//! A thunderstorm strike picks the closest rod within 128 blocks of the chosen column (3D
//! distance, only a rod that is the top block of its column counts) and lands on the block above
//! it. The struck rod is powered for 8 ticks (output 15, strong toward the block it hangs on);
//! a strike on copper (or waxed copper) strips one random walk of weathering from nearby blocks.

use composter_data::{blocks, tags};
use composter_world::{BlockPos, BlockState, Face, Position};

use super::Game;
use super::sculk::{GameEvent, Source};
use crate::session::ViewUpdate;

/// `LightningRodBlock.RANGE`.
pub(super) const RANGE: i32 = 128;
/// `LightningRodBlock.ACTIVATION_TICKS`.
const ACTIVATION_TICKS: u64 = 8;
/// `levelEvent(3002, ...)`: the electric sparks along the rod (data: the axis, -1 for copper).
const LEVEL_EVENT_ELECTRIC_SPARK: i32 = 3002;

pub(super) fn is_rod(state: BlockState) -> bool {
    tags::block_has_tag(state, "lightning_rods")
}

fn flag(state: BlockState, key: &str) -> bool {
    blocks::properties(state).any(|p| p == (key, "true"))
}

fn facing(state: BlockState) -> Option<Face> {
    Some(match blocks::properties(state).find(|p| p.0 == "facing")?.1 {
        "down" => Face::Down,
        "up" => Face::Up,
        "north" => Face::North,
        "south" => Face::South,
        "west" => Face::West,
        "east" => Face::East,
        _ => return None,
    })
}

fn opposite(face: Face) -> Face {
    match face {
        Face::Down => Face::Up,
        Face::Up => Face::Down,
        Face::North => Face::South,
        Face::South => Face::North,
        Face::West => Face::East,
        Face::East => Face::West,
    }
}

fn with_powered(state: BlockState, powered: bool) -> BlockState {
    let Some(name) = blocks::name(state) else {
        return state;
    };
    let props: Vec<(&str, &str)> = blocks::properties(state)
        .map(|(k, v)| {
            if k == "powered" {
                (k, if powered { "true" } else { "false" })
            } else {
                (k, v)
            }
        })
        .collect();
    blocks::state_from_properties(name, &props).unwrap_or(state)
}

fn distance_squared(a: BlockPos, b: BlockPos) -> i64 {
    let d = |p: i32, q: i32| i64::from(p) - i64::from(q);
    d(a.x, b.x).pow(2) + d(a.y, b.y).pow(2) + d(a.z, b.z).pow(2)
}

impl Game {
    /// `ServerLevel.findLightningRod`: the block above the closest rod that tops its column
    /// within [`RANGE`] of `center`.
    pub(super) fn find_lightning_rod(&self, center: BlockPos) -> Option<BlockPos> {
        let limit = i64::from(RANGE) * i64::from(RANGE);
        let mut best: Option<(i64, BlockPos)> = None;
        let (lo_x, hi_x) = ((center.x - RANGE) >> 4, (center.x + RANGE) >> 4);
        let (lo_z, hi_z) = ((center.z - RANGE) >> 4, (center.z + RANGE) >> 4);
        for cx in lo_x..=hi_x {
            for cz in lo_z..=hi_z {
                let Some(chunk) = self.chunks.get(composter_world::ChunkPos { x: cx, z: cz }) else {
                    continue;
                };
                for (index, section) in chunk.sections.iter().enumerate() {
                    if !section.blocks.palette().iter().copied().any(is_rod) {
                        continue;
                    }
                    let base_y = chunk.min_y() + index as i32 * 16;
                    for y in 0..16usize {
                        for z in 0..16usize {
                            for x in 0..16usize {
                                if !is_rod(section.get_block(x, y, z)) {
                                    continue;
                                }
                                let pos = BlockPos::new(cx * 16 + x as i32, base_y + y as i32, cz * 16 + z as i32);
                                let distance = distance_squared(pos, center);
                                if distance > limit
                                    || best.is_some_and(|(d, _)| d <= distance)
                                    || !self.tops_its_column(pos)
                                {
                                    continue;
                                }
                                best = Some((distance, pos));
                            }
                        }
                    }
                }
            }
        }
        best.map(|(_, pos)| BlockPos::new(pos.x, pos.y + 1, pos.z))
    }

    /// `pos.getY() == getHeight(WORLD_SURFACE, x, z) - 1`: nothing but air above `pos`.
    fn tops_its_column(&self, pos: BlockPos) -> bool {
        let top = self.chunks.y_range.1;
        (pos.y + 1..top).all(|y| {
            self.chunks
                .block_at(BlockPos::new(pos.x, y, pos.z))
                .is_none_or(|s| s.is_air())
        })
    }

    /// `LightningBolt.getStrikePosition`.
    pub(super) fn lightning_strike_pos(position: Position) -> BlockPos {
        BlockPos::new(
            position.x.floor() as i32,
            (position.y - 1.0e-6).floor() as i32,
            position.z.floor() as i32,
        )
    }

    /// `LightningBolt.powerLightningRod` and `clearCopperOnLightningStrike`, then the game event.
    pub(super) fn lightning_hits_blocks(&mut self, position: Position) {
        let struck = Self::lightning_strike_pos(position);
        if let Some(state) = self.block_at(struck).filter(|s| is_rod(*s)) {
            self.lightning_rod_struck(struck, state);
        }
        self.lightning_clear_copper(struck);
        self.game_event(GameEvent::LightningStrike, [position.x, position.y, position.z], Source::none());
    }

    /// `LightningRodBlock.onLightningStrike`.
    pub(super) fn lightning_rod_struck(&mut self, pos: BlockPos, state: BlockState) {
        self.put_block(pos, with_powered(state, true));
        self.lightning_rod_update_neighbours(pos, state);
        if let Some(name) = blocks::name(state) {
            self.chunks.schedule_tick(pos, name, ACTIVATION_TICKS);
        }
        let axis = match facing(state) {
            Some(Face::West | Face::East) => 0,
            Some(Face::Down | Face::Up) | None => 1,
            Some(Face::North | Face::South) => 2,
        };
        self.level_event(pos, LEVEL_EVENT_ELECTRIC_SPARK, axis);
    }

    /// `LightningRodBlock.updateNeighbours`: the block behind the rod, which the rod powers.
    fn lightning_rod_update_neighbours(&mut self, pos: BlockPos, state: BlockState) {
        let Some(front) = facing(state).map(opposite) else {
            return;
        };
        self.notify_circuits(pos);
        self.notify_circuits(front.offset(pos));
        self.settle_circuits();
    }

    /// `LightningRodBlock.tick`: the pulse ends.
    pub(super) fn lightning_rod_tick(&mut self, pos: BlockPos) {
        let Some(state) = self.block_at(pos).filter(|s| is_rod(*s)) else {
            return;
        };
        self.put_block(pos, with_powered(state, false));
        self.lightning_rod_update_neighbours(pos, state);
    }

    /// `LightningRodBlock.onPlace` / `affectNeighborsAfterRemoval` for one applied change.
    pub(super) fn lightning_rod_changed(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        if is_rod(new)
            && blocks::block_id(old) != blocks::block_id(new)
            && flag(new, "powered")
            && let Some(name) = blocks::name(new)
            && self.chunks.pending_tick(pos) != Some(name)
        {
            self.chunks.schedule_tick(pos, name, ACTIVATION_TICKS);
        }
        if is_rod(old) && flag(old, "powered") && blocks::block_id(old) != blocks::block_id(new) {
            self.lightning_rod_update_neighbours(pos, old);
        }
    }

    /// `Level.levelEvent` to everyone viewing the chunk.
    fn level_event(&mut self, pos: BlockPos, kind: i32, data: i32) {
        let chunk = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::LevelEvent { kind, pos, data });
            }
        }
    }

    /// `LightningBolt.clearCopperOnLightningStrike`: the struck block loses all its weathering and
    /// three to five random walks of up to eight steps strip one stage from the copper they touch.
    fn lightning_clear_copper(&mut self, struck: BlockPos) {
        let Some(state) = self.block_at(struck) else {
            return;
        };
        let weathering = super::copper::is_weathering(state);
        if !weathering && !super::copper::is_waxed(state) {
            return;
        }
        if weathering && let Some(first) = super::copper::first_stage(state) {
            self.apply_block_changes(&[(struck, first)], super::blocks::ContainerFate::Drop);
        }
        let strikes = self.rng.below(3) + 3;
        for _ in 0..strikes {
            let steps = self.rng.below(8) + 1;
            let mut at = struck;
            for _ in 0..steps {
                match self.random_step_cleaning_copper(at) {
                    Some(next) => at = next,
                    None => break,
                }
            }
        }
    }

    /// `LightningBolt.randomStepCleaningCopper`: the first of ten random cells within one block
    /// that holds weathering copper, one stage cleaner than before.
    fn random_step_cleaning_copper(&mut self, around: BlockPos) -> Option<BlockPos> {
        for _ in 0..10 {
            let candidate = BlockPos::new(
                around.x - 1 + self.rng.below(3) as i32,
                around.y - 1 + self.rng.below(3) as i32,
                around.z - 1 + self.rng.below(3) as i32,
            );
            let Some(state) = self.block_at(candidate) else {
                continue;
            };
            if super::copper::is_weathering(state) {
                if let Some(previous) = super::copper::previous_stage(state) {
                    self.apply_block_changes(&[(candidate, previous)], super::blocks::ContainerFate::Drop);
                }
                self.level_event(candidate, LEVEL_EVENT_ELECTRIC_SPARK, -1);
                return Some(candidate);
            }
        }
        None
    }
}
