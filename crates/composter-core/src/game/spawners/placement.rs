//! Regular spawner predicates. In 26.3 the ordinary SPAWNER reason ignores
//! the generic solid-floor check but *not* light. TRIAL_SPAWNER and natural
//! spawning have distinct rules. Custom rules skip the species predicates
//! but still run the final obstruction check.

use super::{Bx, Game, Position};
use composter_data::{blocks, entities, tags};
use composter_world::{BlockPos, BlockState, Difficulty, Dimension, HeightmapKind, WORLD_MIN_Y};

fn wet(state: BlockState) -> bool {
    blocks::fluid(state).is_some_and(|f| f.kind == blocks::FluidKind::Water)
}

fn floor_tag(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "chicken" | "cow" | "donkey" | "happy_ghast" | "horse" | "llama" | "mule" | "pig"
        | "sheep" | "cat" | "panda" | "trader_llama" => "animals_spawnable_on",
        "armadillo" => "armadillo_spawnable_on",
        "camel" => "camels_spawnable_on",
        "frog" => "frogs_spawnable_on",
        "goat" => "goats_spawnable_on",
        "mooshroom" => "mooshrooms_spawnable_on",
        "parrot" => "parrots_spawnable_on",
        "rabbit" => "rabbits_spawnable_on",
        "wolf" => "wolves_spawnable_on",
        "fox" => "foxes_spawnable_on",
        _ => return None,
    })
}

// EntityType.notInPeaceful is not identical to MobCategory.MONSTER.
fn disallowed_in_peaceful(kind: &str) -> bool {
    matches!(
        kind,
        "blaze"
            | "bogged"
            | "breeze"
            | "cave_spider"
            | "creaking"
            | "creeper"
            | "drowned"
            | "elder_guardian"
            | "enderman"
            | "endermite"
            | "evoker"
            | "ghast"
            | "giant"
            | "guardian"
            | "hoglin"
            | "husk"
            | "illusioner"
            | "magma_cube"
            | "parched"
            | "phantom"
            | "piglin_brute"
            | "pillager"
            | "ravager"
            | "silverfish"
            | "skeleton"
            | "slime"
            | "spider"
            | "stray"
            | "vex"
            | "vindicator"
            | "warden"
            | "witch"
            | "wither"
            | "wither_skeleton"
            | "zoglin"
            | "zombie"
            | "zombie_villager"
            | "zombified_piglin"
    )
}

impl Game {
    fn dark_for_spawner(&mut self, sky: u8, block: u8, raw: u8) -> bool {
        if u32::from(sky) > self.rng.below(32) {
            return false;
        }
        let env = self.dim.environment();
        if env != Dimension::Nether && block > 0 {
            return false;
        }
        let raw = if self.thundering_here() {
            block.max(sky.saturating_sub(10))
        } else {
            raw
        };
        let ceiling = match env {
            Dimension::Nether => 7,
            Dimension::End => 15,
            _ => self.rng.below(8) as u8,
        };
        raw <= ceiling
    }

    /// A guardian's sky check follows the column up to sea level, ignoring
    /// liquid cells but not opaque blocks above the candidate.
    fn spawner_sky_through_water(&self, pos: BlockPos) -> bool {
        if !self.dim.has_skylight() {
            return false;
        }
        let top = pos
            .y
            .max(self.generator.sea_level())
            .min(self.chunks.y_range.1);
        let at = |y| BlockPos::new(pos.x, y, pos.z);
        self.light_levels(at(top)).is_some_and(|(sky, _)| sky == 15)
            && (pos.y + 1..top).all(|y| {
                self.block_at(at(y)).is_some_and(|s| {
                    blocks::light_opacity(s) == 0 || super::super::fluids::is_liquid_block(s)
                })
            })
    }

    pub(in crate::game) fn spawner_placement(&mut self, name: &str, pos: BlockPos) -> bool {
        let kind = name.strip_prefix("minecraft:").unwrap_or(name);
        if self.world.difficulty == Difficulty::Peaceful && disallowed_in_peaceful(kind) {
            return false;
        }
        let Some((sky, block)) = self.light_levels(pos) else {
            return false;
        };
        let sky = if self.dim.has_skylight() { sky } else { 0 };
        let bright = sky.max(block) > 8;
        let below = self.block_at(BlockPos::new(pos.x, pos.y - 1, pos.z));
        let floor = below.and_then(blocks::name);
        let on = |tag| below.is_some_and(|state| tags::block_has_tag(state, tag));
        let sea = self.generator.sea_level();
        let raw = block.max(sky.saturating_sub(self.sky_darkness()));
        if let Some(tag) = floor_tag(kind) {
            return bright && on(tag);
        }
        match kind {
            "bogged" | "cave_spider" | "creeper" | "enderman" | "giant" | "skeleton" | "spider"
            | "witch" | "wither" | "wither_skeleton" | "creaking" | "zombie" | "zombie_horse"
            | "zombie_villager" | "evoker" | "illusioner" | "ravager" | "vex" | "vindicator"
            | "warden" | "camel_husk" | "husk" | "parched" | "stray" | "drowned" => {
                // Spawner husks and strays need no sky exposure. Drowned need
                // neither water nor the natural-spawn biome lottery here.
                self.dark_for_spawner(sky, block, raw)
            }
            "skeleton_horse" => bright,
            "polar_bear" => {
                let ice = self.biome_at(pos).is_some_and(|b| {
                    matches!(
                        b.as_str(),
                        "minecraft:frozen_ocean" | "minecraft:deep_frozen_ocean"
                    )
                });
                bright
                    && on(if ice {
                        "polar_bears_spawnable_on_alternate"
                    } else {
                        "animals_spawnable_on"
                    })
            }
            "turtle" => pos.y < sea.saturating_add(4) && on("sand") && bright,
            "axolotl" => on("axolotls_spawnable_on"),
            "bat" => {
                let Some(chunk) = self.chunks.get(pos.chunk()) else {
                    return false;
                };
                let surface = WORLD_MIN_Y
                    + i32::from(chunk.height(
                        HeightmapKind::WorldSurface,
                        (pos.x & 15) as usize,
                        (pos.z & 15) as usize,
                    ));
                pos.y < surface
                    && self.rng.below(2) == 0
                    && u32::from(raw) <= self.rng.below(4)
                    && on("bats_spawnable_on")
            }
            "pillager" => block <= 8,
            "ghast" => self.rng.below(20) == 0,
            "hoglin" | "piglin" | "zombified_piglin" => {
                floor != Some("minecraft:nether_wart_block")
            }
            "ocelot" => self.rng.below(3) != 0,
            "guardian" | "elder_guardian" => {
                (self.rng.below(20) == 0 || !self.spawner_sky_through_water(pos))
                    && below.is_some_and(wet)
            }
            "cod" | "pufferfish" | "salmon" | "squid" | "dolphin" | "tropical_fish"
            | "nautilus" => {
                let depth = sea.saturating_sub(pos.y);
                let within = match kind {
                    "nautilus" => (5..=25).contains(&depth),
                    "tropical_fish"
                        if self.biome_at(pos).as_deref() == Some("minecraft:lush_caves") =>
                    {
                        true
                    }
                    _ => (0..=13).contains(&depth),
                };
                within
                    && below.is_some_and(wet)
                    && self
                        .block_at(BlockPos::new(pos.x, pos.y + 1, pos.z))
                        .and_then(blocks::name)
                        == Some("minecraft:water")
            }
            "glow_squid" => {
                pos.y <= sea.saturating_sub(33)
                    && sky.max(block) == 0
                    && self.block_at(pos).and_then(blocks::name) == Some("minecraft:water")
            }
            "strider" => {
                for y in pos.y + 1..self.chunks.y_range.1 {
                    let Some(state) = self.block_at(BlockPos::new(pos.x, y, pos.z)) else {
                        return false;
                    };
                    if !blocks::fluid(state).is_some_and(|f| f.kind == blocks::FluidKind::Lava) {
                        return blocks::is_air(state);
                    }
                }
                false
            }
            // Slimes skip the natural slime-chunk lottery. Generic mob
            // placements also require no floor for this spawn reason.
            _ => true,
        }
    }

    // Mob.checkSpawnRules runs after the nearby cap, and only without custom rules.
    pub(super) fn spawner_walk_target(&self, name: &str, pos: BlockPos) -> bool {
        let kind = name.strip_prefix("minecraft:").unwrap_or(name);
        let Some((sky, block)) = self.light_levels(pos) else {
            return false;
        };
        let sky = if self.dim.has_skylight() { sky } else { 0 };
        let floor = self
            .block_at(BlockPos::new(pos.x, pos.y - 1, pos.z))
            .and_then(blocks::name);
        // PathfinderMob.checkSpawnRules also checks the walk-target value.
        // The light curve crosses 0.5 at brightness 12 in the overworld.
        let raw = block.max(sky.saturating_sub(self.sky_darkness()));
        let level = f32::from(raw) / 15.0;
        let ambient = match self.dim.environment() {
            Dimension::Nether => 0.1,
            Dimension::End => 0.25,
            _ => 0.0,
        };
        let curved = level / (4.0 - 3.0 * level);
        let cost = curved + ambient * (1.0 - curved) - 0.5;
        let animal_floor = floor == Some("minecraft:grass_block") || cost >= 0.0;
        match kind {
            "giant" => cost >= 0.0,
            "guardian" | "elder_guardian" => cost <= 0.0 || self.block_at(pos).is_some_and(wet),
            "silverfish" => {
                cost <= 0.0
                    || matches!(
                        floor,
                        Some(
                            "minecraft:stone"
                                | "minecraft:deepslate"
                                | "minecraft:cobblestone"
                                | "minecraft:stone_bricks"
                                | "minecraft:mossy_stone_bricks"
                                | "minecraft:cracked_stone_bricks"
                                | "minecraft:chiseled_stone_bricks"
                        )
                    )
            }
            "endermite" | "blaze" | "breeze" | "zoglin" | "piglin_brute" | "piglin"
            | "zombified_piglin" | "bogged" | "cave_spider" | "creeper" | "skeleton" | "spider"
            | "witch" | "wither" | "wither_skeleton" | "zombie" | "zombie_villager" | "evoker"
            | "illusioner" | "ravager" | "vex" | "vindicator" | "husk" | "parched" | "stray"
            | "drowned" => cost <= 0.0,
            "mooshroom" => floor == Some("minecraft:mycelium") || cost >= 0.0,
            "happy_ghast" => true,
            "camel_husk" | "zombie_horse" | "skeleton_horse" | "ocelot" | "polar_bear"
            | "sniffer" => animal_floor,
            _ if floor_tag(kind).is_some() => animal_floor,
            _ => true,
        }
    }

    pub(super) fn spawner_body_clear(
        &self,
        name: &str,
        kind: u32,
        at: Position,
        pos: BlockPos,
    ) -> bool {
        match name.strip_prefix("minecraft:").unwrap_or(name) {
            "cod" | "pufferfish" | "salmon" | "tropical_fish" | "tadpole" | "dolphin" | "squid"
            | "glow_squid" | "axolotl" | "guardian" | "elder_guardian" | "drowned" | "nautilus"
            | "zombie_nautilus" | "strider" => return true,
            "ocelot" => {
                let below = self.block_at(BlockPos::new(pos.x, pos.y - 1, pos.z));
                if pos.y < self.generator.sea_level()
                    || !below.is_some_and(|b| {
                        blocks::name(b) == Some("minecraft:grass_block")
                            || tags::block_has_tag(b, "leaves")
                    })
                {
                    return false;
                }
            }
            "iron_golem" => {
                let below = self.block_at(BlockPos::new(pos.x, pos.y - 1, pos.z));
                if !below.is_some_and(|b| composter_blocks::is_face_sturdy(b, composter_world::Face::Up)) {
                    return false;
                }
                return (0..3).all(|dy| {
                    self.block_at(BlockPos::new(pos.x, pos.y + dy, pos.z))
                        .is_some_and(|s| {
                            !blocks::is_solid_full_cube(s)
                                && !blocks::is_signal_source(s)
                                && (dy == 0 || blocks::fluid(s).is_none())
                                && !tags::block_has_tag(s, "prevent_mob_spawning_inside")
                                && !matches!(
                                    blocks::name(s),
                                    Some(
                                        "minecraft:wither_rose"
                                            | "minecraft:sweet_berry_bush"
                                            | "minecraft:cactus"
                                            | "minecraft:powder_snow"
                                            | "minecraft:fire"
                                            | "minecraft:soul_fire"
                                    )
                                )
                        })
                });
            }
            _ => {}
        }
        let body = Bx::around(
            at,
            f64::from(entities::width(kind).unwrap_or(0.6)),
            f64::from(entities::height(kind).unwrap_or(1.0)),
        );
        !super::super::hazards::cells(&body)
            .any(|cell| self.block_at(cell).and_then(blocks::fluid).is_some())
    }
}
