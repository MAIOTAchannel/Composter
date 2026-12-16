//! Eyeblossoms switching between open and closed with the time of day
//! (`EyeblossomBlock`, the potted ones in `FlowerPotBlock.randomTick`).
//!
//! The `gameplay/eyeblossom_open` environment attribute of the overworld timeline `day` is true
//! from tick 12600 to 23400 of the day and false otherwise; the other dimensions have none, so
//! their blossoms keep their state. A blossom that changes announces it to the blossoms of
//! its kind within 3 blocks sideways and 2 blocks up and down, which follow after
//! `distance * 5` to `distance * 10` ticks with the short sound.

use composter_data::blocks;
use composter_world::{BlockPos, BlockState, Dimension};

use super::Game;
use super::blocks::ContainerFate;
use super::sculk::{GameEvent, Source, sensors::block_centre};

pub(super) const OPEN: &str = "minecraft:open_eyeblossom";
pub(super) const CLOSED: &str = "minecraft:closed_eyeblossom";
const POTTED_OPEN: &str = "minecraft:potted_open_eyeblossom";
const POTTED_CLOSED: &str = "minecraft:potted_closed_eyeblossom";

/// The keyframes of `minecraft:gameplay/eyeblossom_open` in `timeline/day.json`.
const OPEN_FROM: u64 = 12_600;
const CLOSE_AT: u64 = 23_401;
const DAY: u64 = 24_000;

/// Whether `state` is an eyeblossom that switches by itself (loose or potted).
pub(super) fn is_eyeblossom(state: BlockState) -> bool {
    matches!(blocks::name(state), Some(OPEN | CLOSED | POTTED_OPEN | POTTED_CLOSED))
}

fn is_open(state: BlockState) -> bool {
    matches!(blocks::name(state), Some(OPEN | POTTED_OPEN))
}

fn is_potted(state: BlockState) -> bool {
    matches!(blocks::name(state), Some(POTTED_OPEN | POTTED_CLOSED))
}

/// The same blossom after it switched.
fn opposite(state: BlockState) -> Option<BlockState> {
    blocks::default_state(match blocks::name(state)? {
        OPEN => CLOSED,
        CLOSED => OPEN,
        POTTED_OPEN => POTTED_CLOSED,
        POTTED_CLOSED => POTTED_OPEN,
        _ => return None,
    })
}

/// `EyeblossomBlock.Type.longSwitchSound` / `shortSwitchSound` of the type it turns into.
fn switch_sound(becomes_open: bool, long: bool) -> &'static str {
    match (becomes_open, long) {
        (true, true) => "block.eyeblossom.open_long",
        (true, false) => "block.eyeblossom.open",
        (false, true) => "block.eyeblossom.close_long",
        (false, false) => "block.eyeblossom.close",
    }
}

impl Game {
    /// `EnvironmentAttributes.EYEBLOSSOM_OPEN`: `Some` only where a timeline sets it.
    pub(super) fn eyeblossom_open_now(&self) -> Option<bool> {
        if self.dim != Dimension::Overworld {
            return None;
        }
        let t = self.world.time_of_day % DAY;
        Some((OPEN_FROM..CLOSE_AT).contains(&t))
    }

    /// `EyeblossomBlock.randomTick` and `FlowerPotBlock.randomTick`.
    pub(super) fn eyeblossom_random_tick(&mut self, pos: BlockPos, state: BlockState) {
        if is_potted(state) {
            let open = is_open(state);
            if self.eyeblossom_open_now().is_some_and(|should| should != open)
                && let Some(next) = opposite(state)
            {
                self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
                self.block_sound(pos, switch_sound(!open, true), 1.0, 1.0, None);
            }
            return;
        }
        if self.eyeblossom_change(pos, state) {
            self.block_sound(pos, switch_sound(!is_open(state), true), 1.0, 1.0, None);
        }
    }

    /// `EyeblossomBlock.tick`: a blossom woken by its neighbour follows with the short sound.
    pub(super) fn eyeblossom_tick(&mut self, pos: BlockPos, state: BlockState) {
        if self.eyeblossom_change(pos, state) {
            self.block_sound(pos, switch_sound(!is_open(state), false), 1.0, 1.0, None);
        }
    }

    /// `EyeblossomBlock.tryChangingState`.
    fn eyeblossom_change(&mut self, pos: BlockPos, state: BlockState) -> bool {
        let open = is_open(state);
        if self.eyeblossom_open_now().is_none_or(|should| should == open) {
            return false;
        }
        let Some(next) = opposite(state) else {
            return false;
        };
        self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
        self.game_event(GameEvent::BlockChange, block_centre(pos), Source::none());
        let Some(name) = blocks::name(state) else {
            return true;
        };
        for z in -3..=3 {
            for y in -2..=2 {
                for x in -3..=3 {
                    let near = BlockPos::new(pos.x + x, pos.y + y, pos.z + z);
                    if near == pos || self.block_at(near) != Some(state) {
                        continue;
                    }
                    let distance = f64::from(x * x + y * y + z * z).sqrt();
                    let (low, high) = ((distance * 5.0) as u32, (distance * 10.0) as u32);
                    let delay = low + self.rng.below(high - low + 1);
                    self.chunks.schedule_tick(near, name, u64::from(delay));
                }
            }
        }
        true
    }
}
