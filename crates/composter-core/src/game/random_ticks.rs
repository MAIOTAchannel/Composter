//! The overworld random block-tick pass for crops, farmland and lit redstone ore.
use composter_data::blocks::{self, FluidKind};
use composter_data::tags::block_has_tag;
use composter_world::{BlockPos, BlockState, Face, WORLD_MIN_Y};

use super::Game;
use super::blocks::ContainerFate;
use super::rng::Rng;
use crate::session::GameMode;

// `random_tick_speed` position selections per ticking section, with replacement.
const SECTIONS_PER_TICK: usize = 1024;
const FARMLAND: &str = "minecraft:farmland";
pub(super) type RandomTickSection = (i32, i32, usize);

pub(super) struct RandomTicks {
    after: Option<RandomTickSection>,
    position_rng: u32,
    chance_rng: Rng,
}

mod bonemeal;
mod kinds;
mod leaves;
mod plants;
mod spread;
mod trees;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod vine_tests;
mod vines;
#[cfg(test)]
mod growth_tests;

impl RandomTicks {
    pub(super) fn new(seed: i64) -> Self {
        let mut chance_rng = Rng::new(seed ^ 0x7AC3_66CE_AB36_B100);
        Self {
            after: None,
            position_rng: chance_rng.next_u64() as u32,
            chance_rng,
        }
    }

    fn next_pos(&mut self, (x, z, section): RandomTickSection) -> BlockPos {
        // Level.getBlockRandomPos: advance a position-only RNG and take the low
        // four bits of each axis at the same offsets as the Java server.
        self.position_rng = self.position_rng.wrapping_mul(3).wrapping_add(1013904223);
        let bits = self.position_rng >> 2;
        BlockPos::new(
            x * 16 + (bits & 15) as i32,
            WORLD_MIN_Y + section as i32 * 16 + ((bits >> 16) & 15) as i32,
            z * 16 + ((bits >> 8) & 15) as i32,
        )
    }
}

fn crop_max_age(name: &str) -> Option<u8> {
    match name {
        "minecraft:wheat" | "minecraft:carrots" | "minecraft:potatoes" => Some(7),
        "minecraft:beetroots" => Some(3),
        _ => None,
    }
}

fn property(state: BlockState, key: &str) -> u8 {
    blocks::properties(state)
        .find(|(name, _)| *name == key)
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0)
}

fn lit_redstone_ore(state: BlockState, name: &str) -> bool {
    matches!(
        name,
        "minecraft:redstone_ore" | "minecraft:deepslate_redstone_ore"
    ) && blocks::properties(state).any(|p| p == ("lit", "true"))
}

pub(super) fn randomly_ticks(state: BlockState) -> bool {
    let kind = kinds::kind_of(state);
    if kind != kinds::Kind::Other {
        return kinds::ticks(kind, state);
    }
    blocks::name(state).is_some_and(|name| {
        name == FARMLAND
            || name == vines::VINE
            || name == "minecraft:lava"
            || lit_redstone_ore(state, name)
            || name == super::mobs::happy_ghast::DRIED
            || super::copper::oxidizes(state)
            || super::eyeblossom::is_eyeblossom(state)
            || super::cauldron::is_stalactite(state)
            || crop_max_age(name).is_some_and(|max| property(state, "age") < max)
    })
}

fn offset(pos: BlockPos, dx: i32, dy: i32, dz: i32) -> BlockPos {
    BlockPos::new(
        pos.x.saturating_add(dx),
        pos.y.saturating_add(dy),
        pos.z.saturating_add(dz),
    )
}

impl Game {
    pub(super) fn tick_random_blocks(&mut self) {
        if !self.chunks.has_random_tick_sections() {
            return;
        }
        let participants: Vec<_> = self
            .players
            .iter()
            .filter(|p| !p.closing && p.game_mode != GameMode::Spectator)
            .map(|p| p.position.chunk())
            .collect();
        let trials = self
            .rule_int(composter_world::gamerules::Rule::RandomTickSpeed)
            .max(0) as usize;
        if participants.is_empty() || trials == 0 {
            return;
        }
        let sections = self
            .chunks
            .random_tick_section_batch(self.random_ticks.after, SECTIONS_PER_TICK);
        self.random_ticks.after = sections.last().copied();
        // Java's simulation ticket has level max(0, 31 - simulationDistance)
        // and the random-tick pass visits entity-ticking chunks (levels <= 31).
        let radius = u32::from(self.config.simulation_distance.min(31));
        for section @ (x, z, _) in sections {
            if !participants
                .iter()
                .any(|p| p.x.abs_diff(x).max(p.z.abs_diff(z)) <= radius)
            {
                continue;
            }
            for _ in 0..trials {
                let pos = self.random_ticks.next_pos(section);
                if let Some(state) = self.block_at(pos) {
                    self.random_tick_block(pos, state);
                }
            }
        }
    }

    pub(in crate::game) fn random_tick_block(&mut self, pos: BlockPos, state: BlockState) {
        let Some(name) = blocks::name(state) else {
            return;
        };
        let kind = kinds::kind_of(state);
        if kind != kinds::Kind::Other {
            self.growth_random_tick(pos, state, kind);
            return;
        }
        if name == vines::VINE {
            self.random_tick_vine(pos, state);
        } else if name == "minecraft:lava" {
            self.lava_random_tick(pos);
        } else if lit_redstone_ore(state, name) {
            if let Some(off) = blocks::state_from_properties(name, &[("lit", "false")]) {
                self.apply_block_changes(&[(pos, off)], ContainerFate::Drop);
            }
        } else if name == FARMLAND {
            self.random_tick_farmland(pos, state);
        } else if name == super::mobs::happy_ghast::DRIED {
            self.dried_ghast_random_tick(pos, state);
        } else if super::copper::oxidizes(state) {
            self.random_tick_copper(pos, state);
        } else if super::eyeblossom::is_eyeblossom(state) {
            self.eyeblossom_random_tick(pos, state);
        } else if super::cauldron::is_stalactite(state) {
            let roll = self.random_ticks.chance_rng.next_f32();
            self.dripstone_random_tick(pos, state, roll);
        } else if let Some(max_age) = crop_max_age(name) {
            let age = property(state, "age");
            if age >= max_age
                || name == "minecraft:beetroots" && self.random_ticks.chance_rng.below(3) == 0
            {
                return;
            }
            let Some(bound) = self.crop_growth_bound(pos, name) else {
                return;
            };
            if self.random_ticks.chance_rng.below(bound) == 0
                && let Some(next) =
                    blocks::state_from_properties(name, &[("age", &(age + 1).to_string())])
            {
                let mut event = crate::extension::Event::BlockGrow {
                    pos,
                    state: next,
                    cancelled: false,
                };
                self.fire(&mut event);
                if !matches!(
                    event,
                    crate::extension::Event::BlockGrow {
                        cancelled: true,
                        ..
                    }
                ) {
                    self.put_block(pos, next);
                }
            }
        }
    }

    pub(super) fn crop_growth_bound(&self, pos: BlockPos, name: &str) -> Option<u32> {
        let chunk = self.chunks.get(pos.chunk())?;
        let (x, z) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
        // CropBlock uses getRawBrightness(pos, 0), before subtracting time-of-day darkness.
        if chunk
            .sky_light(x, pos.y, z)
            .max(chunk.block_light(x, pos.y, z))
            < 9
        {
            return None;
        }
        let soil = Face::Down.offset(pos);
        let grows = |s| block_has_tag(s, "minecraft:grows_crops");
        if !self.block_at(soil).is_some_and(grows) {
            return None;
        }
        let mut speed = 1.0_f32;
        for dx in -1..=1 {
            for dz in -1..=1 {
                if let Some(ground) = self.block_at(offset(soil, dx, 0, dz))
                    && grows(ground)
                {
                    let strength = if property(ground, "moisture") > 0 {
                        3.0
                    } else {
                        1.0
                    };
                    speed += if dx == 0 && dz == 0 {
                        strength
                    } else {
                        strength / 4.0
                    };
                }
            }
        }
        let same_crop =
            |dx, dz| self.block_at(offset(pos, dx, 0, dz)).and_then(blocks::name) == Some(name);
        if ((same_crop(-1, 0) || same_crop(1, 0)) && (same_crop(0, -1) || same_crop(0, 1)))
            || [(-1, -1), (-1, 1), (1, -1), (1, 1)]
                .into_iter()
                .any(|(dx, dz)| same_crop(dx, dz))
        {
            speed /= 2.0;
        }
        Some((25.0 / speed) as u32 + 1)
    }

    fn random_tick_farmland(&mut self, pos: BlockPos, state: BlockState) {
        let moisture = property(state, "moisture");
        let Some(water) = self.farmland_water(pos) else {
            return;
        };
        let next = if water { 7 } else { moisture.saturating_sub(1) };
        if next != moisture {
            if let Some(state) =
                blocks::state_from_properties(FARMLAND, &[("moisture", &next.to_string())])
                && self.moisture_change_allowed(pos, state)
            {
                self.put_block(pos, state);
            }
        } else if next == 0
            && !self
                .block_at(Face::Up.offset(pos))
                .is_some_and(|above| block_has_tag(above, "minecraft:maintains_farmland"))
            && self.block_change_allowed(
                crate::extension::BlockChangeKind::Fade,
                pos,
                BlockState::DIRT,
                None,
            )
        {
            self.apply_block_changes(&[(pos, BlockState::DIRT)], ContainerFate::Drop);
        }
    }

    /// `MoistureChangeEvent` (`FarmBlock.randomTick`); only built while a plugin listens.
    fn moisture_change_allowed(&mut self, pos: BlockPos, new: BlockState) -> bool {
        if !self.wants(crate::extension::interest::MOISTURE) {
            return true;
        }
        let mut nums = self.block_nums(pos);
        nums.push(f64::from(new.0));
        !self.occur("moisture_change", Vec::new(), &mut nums)
    }

    fn farmland_water(&self, pos: BlockPos) -> Option<bool> {
        let mut complete = true;
        for dx in -4..=4 {
            for dz in -4..=4 {
                for dy in 0..=1 {
                    if let Some(state) = self.block_at(offset(pos, dx, dy, dz)) {
                        if blocks::fluid(state).is_some_and(|f| f.kind == FluidKind::Water) {
                            return Some(true);
                        }
                    } else {
                        complete = false;
                    }
                }
            }
        }
        // A view boundary is not evidence that an irrigating block is absent.
        complete.then_some(false)
    }
}
