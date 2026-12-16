//! `VineBlock.randomTick`: vines spread sideways, upwards and downwards.
use composter_data::blocks;
use composter_world::gamerules::Rule;
use composter_world::{BlockPos, BlockState, Face, WORLD_HEIGHT, WORLD_MIN_Y};

use super::{Game, offset};

pub(super) const VINE: &str = "minecraft:vine";
const HORIZONTAL: [Face; 4] = [Face::North, Face::East, Face::South, Face::West];
const FLAGS: [Face; 5] = [Face::Up, Face::North, Face::East, Face::South, Face::West];
/// `Direction.VALUES`, indexed by `Direction.getRandom`.
const DIRECTIONS: [Face; 6] = [
    Face::Down,
    Face::Up,
    Face::North,
    Face::South,
    Face::West,
    Face::East,
];

fn clockwise(face: Face) -> Face {
    match face {
        Face::North => Face::East,
        Face::East => Face::South,
        Face::South => Face::West,
        _ => Face::North,
    }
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

fn face_key(face: Face) -> &'static str {
    match face {
        Face::Down => "down",
        Face::Up => "up",
        Face::North => "north",
        Face::South => "south",
        Face::West => "west",
        Face::East => "east",
    }
}

fn slot(face: Face) -> usize {
    FLAGS.iter().position(|&f| f == face).unwrap_or(0)
}

/// A vine's five face flags (up, north, east, south, west).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct Vine([bool; 5]);

impl Vine {
    pub(super) fn of(state: BlockState) -> Option<Self> {
        if blocks::name(state) != Some(VINE) {
            return None;
        }
        let mut vine = Self::default();
        for (key, value) in blocks::properties(state) {
            if let Some(face) = FLAGS.into_iter().find(|&f| face_key(f) == key) {
                vine.0[slot(face)] = value == "true";
            }
        }
        Some(vine)
    }

    pub(super) fn with(mut self, face: Face, on: bool) -> Self {
        self.0[slot(face)] = on;
        self
    }

    fn has(self, face: Face) -> bool {
        self.0[slot(face)]
    }

    fn horizontal_connection(self) -> bool {
        HORIZONTAL.into_iter().any(|f| self.has(f))
    }

    pub(super) fn state(self) -> BlockState {
        let flags: Vec<(&str, &str)> = FLAGS
            .into_iter()
            .map(|f| (face_key(f), if self.has(f) { "true" } else { "false" }))
            .collect();
        blocks::state_from_properties(VINE, &flags).expect("vine state")
    }
}

impl Game {
    /// `VineBlock.isAcceptableNeighbour`.
    fn vine_acceptable(&self, pos: BlockPos, direction: Face) -> bool {
        composter_blocks::multiface_neighbour_acceptable(self, pos, direction)
    }

    /// `VineBlock.canSpread`: at most four vines in the 9x3x9 box around `pos`.
    fn vine_can_spread(&self, pos: BlockPos) -> bool {
        let mut count = 0;
        for dx in -4..=4 {
            for dy in -1..=1 {
                for dz in -4..=4 {
                    if self
                        .block_at(offset(pos, dx, dy, dz))
                        .and_then(blocks::name)
                        == Some(VINE)
                    {
                        count += 1;
                    }
                }
            }
        }
        count <= 4
    }

    fn vine_copy_random_faces(&mut self, from: Vine, mut to: Vine) -> Vine {
        for face in HORIZONTAL {
            if self.random_ticks.chance_rng.below(2) == 1 && from.has(face) {
                to = to.with(face, true);
            }
        }
        to
    }

    pub(super) fn random_tick_vine(&mut self, pos: BlockPos, state: BlockState) {
        if !self.rule(Rule::SpreadVines) {
            return;
        }
        let Some(vine) = Vine::of(state) else {
            return;
        };
        if self.random_ticks.chance_rng.below(4) != 0 {
            return;
        }
        let direction = DIRECTIONS[self.random_ticks.chance_rng.below(6) as usize];
        let above = Face::Up.offset(pos);
        if direction != Face::Up && direction != Face::Down && !vine.has(direction) {
            self.vine_spread_sideways(pos, vine, direction);
            return;
        }
        let max_y = WORLD_MIN_Y + WORLD_HEIGHT - 1;
        if direction == Face::Up && pos.y < max_y {
            if self.vine_acceptable(above, Face::Up) {
                self.put_block(pos, vine.with(Face::Up, true).state());
                return;
            }
            if self.is_empty_block(above) {
                if !self.vine_can_spread(pos) {
                    return;
                }
                let mut grown = vine;
                for face in HORIZONTAL {
                    if self.random_ticks.chance_rng.below(2) == 1
                        || !self.vine_acceptable(face.offset(above), face)
                    {
                        grown = grown.with(face, false);
                    }
                }
                if grown.horizontal_connection() {
                    self.put_block(above, grown.state());
                }
                return;
            }
        }
        if pos.y > WORLD_MIN_Y {
            let below_pos = Face::Down.offset(pos);
            let Some(below) = self.block_at(below_pos) else {
                return;
            };
            let existing = Vine::of(below);
            if !below.is_air() && existing.is_none() {
                return;
            }
            let base = existing.unwrap_or_default();
            let grown = self.vine_copy_random_faces(vine, base);
            if base != grown && grown.horizontal_connection() {
                self.put_block(below_pos, grown.state());
            }
        }
    }

    fn vine_spread_sideways(&mut self, pos: BlockPos, vine: Vine, direction: Face) {
        if !self.vine_can_spread(pos) {
            return;
        }
        let target = direction.offset(pos);
        let Some(there) = self.block_at(target) else {
            return;
        };
        if !there.is_air() {
            if self.vine_acceptable(target, direction) {
                self.put_block(pos, vine.with(direction, true).state());
            }
            return;
        }
        let cw = clockwise(direction);
        let ccw = opposite(cw);
        let (has_cw, has_ccw) = (vine.has(cw), vine.has(ccw));
        let cw_pos = cw.offset(target);
        let ccw_pos = ccw.offset(target);
        let on = |face: Face| Vine::default().with(face, true).state();
        let behind = opposite(direction);
        if has_cw && self.vine_acceptable(cw_pos, cw) {
            self.put_block(target, on(cw));
        } else if has_ccw && self.vine_acceptable(ccw_pos, ccw) {
            self.put_block(target, on(ccw));
        } else if has_cw
            && self.is_empty_block(cw_pos)
            && self.vine_acceptable(cw.offset(pos), behind)
        {
            self.put_block(cw_pos, on(behind));
        } else if has_ccw
            && self.is_empty_block(ccw_pos)
            && self.vine_acceptable(ccw.offset(pos), behind)
        {
            self.put_block(ccw_pos, on(behind));
        } else if self.random_ticks.chance_rng.next_f32() < 0.05
            && self.vine_acceptable(Face::Up.offset(target), Face::Up)
        {
            self.put_block(target, on(Face::Up));
        }
    }
}
