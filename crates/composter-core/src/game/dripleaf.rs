//! Big dripleaf tilting (`BigDripleafBlock`): a leaf stepped on by a body standing on it tilts
//! unstable (10 ticks), partial (10 ticks) and full (100 ticks) and then rights itself. A
//! redstone signal or an arrow resets or forces the tilt.

use composter_data::blocks;
use composter_world::{BlockPos, BlockState, Face, Position};

use super::Game;
use super::sculk::{GameEvent, Source};

const NAME: &str = "minecraft:big_dripleaf";
/// `ENTITY_DETECTION_MIN_Y` is 11/16 = 0.6875 above the block.
const MIN_STANDING_HEIGHT: f64 = 0.6875;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tilt {
    None,
    Unstable,
    Partial,
    Full,
}

impl Tilt {
    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Unstable => "unstable",
            Self::Partial => "partial",
            Self::Full => "full",
        }
    }

    fn of(state: BlockState) -> Option<Self> {
        blocks::properties(state).find(|(k, _)| *k == "tilt").and_then(|(_, v)| {
            Some(match v {
                "none" => Self::None,
                "unstable" => Self::Unstable,
                "partial" => Self::Partial,
                "full" => Self::Full,
                _ => return None,
            })
        })
    }

    /// `DELAY_UNTIL_NEXT_TILT_STATE`.
    fn delay(self) -> Option<u64> {
        match self {
            Self::None => None,
            Self::Unstable | Self::Partial => Some(10),
            Self::Full => Some(100),
        }
    }

    /// `Tilt.causesVibration`.
    fn vibrates(self) -> bool {
        self != Self::Unstable
    }
}

pub(super) fn is_dripleaf(state: BlockState) -> bool {
    blocks::name(state) == Some(NAME)
}

fn with_tilt(state: BlockState, tilt: Tilt) -> Option<BlockState> {
    let props: Vec<(&str, &str)> = blocks::properties(state)
        .map(|(k, v)| if k == "tilt" { (k, tilt.name()) } else { (k, v) })
        .collect();
    blocks::state_from_properties(NAME, &props)
}

impl Game {
    /// `BigDripleafBlock.entityInside` for every body standing on a leaf this tick.
    pub(in crate::game) fn tick_dripleaves(&mut self) {
        let mut standing: Vec<BlockPos> = Vec::new();
        for body in self.dripleaf_bodies() {
            let pos = BlockPos::new(
                body.x.floor() as i32,
                body.y.floor() as i32,
                body.z.floor() as i32,
            );
            if body.y > f64::from(pos.y) + MIN_STANDING_HEIGHT && !standing.contains(&pos) {
                standing.push(pos);
            }
        }
        for pos in standing {
            let Some(state) = self.block_at(pos).filter(|s| is_dripleaf(*s)) else {
                continue;
            };
            if Tilt::of(state) == Some(Tilt::None) && !composter_blocks::redstone::has_neighbor_signal(self, pos) {
                self.dripleaf_set_tilt_and_schedule(state, pos, Tilt::Unstable, false);
            }
        }
    }

    /// The feet of every body that is on the ground.
    fn dripleaf_bodies(&self) -> Vec<Position> {
        let mut feet: Vec<Position> = self
            .players
            .iter()
            .filter(|p| !p.closing && !p.dead && p.on_ground)
            .map(|p| p.position)
            .collect();
        feet.extend(
            self.mobs
                .values()
                .filter(|m| m.alive() && m.on_ground)
                .map(|m| m.position),
        );
        feet.extend(
            self.items
                .values()
                .filter(|i| i.on_ground)
                .map(|i| i.position),
        );
        feet
    }

    /// `BigDripleafBlock.tick`.
    pub(super) fn dripleaf_tick(&mut self, pos: BlockPos) {
        let Some(state) = self.block_at(pos).filter(|s| is_dripleaf(*s)) else {
            return;
        };
        if composter_blocks::redstone::has_neighbor_signal(self, pos) {
            self.dripleaf_reset(state, pos);
            return;
        }
        match Tilt::of(state) {
            Some(Tilt::Unstable) => self.dripleaf_set_tilt_and_schedule(state, pos, Tilt::Partial, true),
            Some(Tilt::Partial) => self.dripleaf_set_tilt_and_schedule(state, pos, Tilt::Full, true),
            Some(Tilt::Full) => self.dripleaf_reset(state, pos),
            _ => {}
        }
    }

    /// `BigDripleafBlock.onProjectileHit`: an arrow tilts it fully.
    pub(super) fn dripleaf_projectile_hit(&mut self, pos: BlockPos) {
        if let Some(state) = self.block_at(pos).filter(|s| is_dripleaf(*s)) {
            self.dripleaf_set_tilt_and_schedule(state, pos, Tilt::Full, true);
        }
    }

    /// `BigDripleafBlock.neighborChanged`: for the six neighbours of a changed block.
    pub(super) fn dripleaf_neighbour_changed(&mut self, pos: BlockPos) {
        for face in [Face::Up, Face::Down, Face::North, Face::South, Face::East, Face::West] {
            let at = face.offset(pos);
            if let Some(state) = self.block_at(at).filter(|s| is_dripleaf(*s))
                && Tilt::of(state) != Some(Tilt::None)
                && composter_blocks::redstone::has_neighbor_signal(self, at)
            {
                self.dripleaf_reset(state, at);
            }
        }
    }

    pub(super) fn dripleaf_set_tilt_and_schedule(&mut self, state: BlockState, pos: BlockPos, tilt: Tilt, sound: bool) {
        self.dripleaf_set_tilt(state, pos, tilt);
        if sound {
            self.dripleaf_sound(pos, "block.big_dripleaf.tilt_down");
        }
        if let Some(delay) = tilt.delay() {
            self.chunks.schedule_tick(pos, NAME, delay);
        }
    }

    /// `BigDripleafBlock.resetTilt`: the sound follows only when it was tilted.
    fn dripleaf_reset(&mut self, state: BlockState, pos: BlockPos) {
        self.dripleaf_set_tilt(state, pos, Tilt::None);
        if Tilt::of(state) != Some(Tilt::None) {
            self.dripleaf_sound(pos, "block.big_dripleaf.tilt_up");
        }
    }

    fn dripleaf_set_tilt(&mut self, state: BlockState, pos: BlockPos, tilt: Tilt) {
        let previous = Tilt::of(state);
        if let Some(next) = with_tilt(state, tilt) {
            self.put_block(pos, next);
        }
        if tilt.vibrates() && previous != Some(tilt) {
            self.game_event(GameEvent::BlockChange, super::sculk::sensors::block_centre(pos), Source::none());
        }
    }

    fn dripleaf_sound(&mut self, pos: BlockPos, sound: &str) {
        let pitch = 0.8 + self.rng.next_f32() * 0.4;
        self.block_sound(pos, sound, 1.0, pitch, None);
    }
}
