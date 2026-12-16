//! Natural spawning and despawning (`NaturalSpawner`, `Mob.checkDespawn`).
//!
//! Every tick the spawner looks at the loaded chunks within 128 blocks of a player, counts the
//! naturally spawned mobs per category (globally and per player within 128 blocks, the 1.18+
//! local cap) and tries one random position per allowed category and chunk. Animals spawn only
//! every 400 ticks and, once, when a chunk is generated. Biome spawner lists come from
//! `composter_data::spawns`. Only species with an implemented behaviour spawn; their weights are
//! renormalised among themselves.

use std::collections::HashSet;

use composter_data::spawns::{self, Category, SpawnEntry};
use composter_data::{blocks, entities};
use composter_world::{BlockPos, BlockState, ChunkPos, Difficulty, HeightmapKind, WORLD_MIN_Y};

use super::species::{category_of, dist2};
use crate::game::Game;
use crate::game::phys::Bx;
use crate::game::rng::Rng;
use crate::session::{GameMode, Position};

/// `NaturalSpawner.MAGIC_NUMBER`: `17^2`.
const CAP_DIVISOR: u32 = 289;
/// Packs never spawn closer than this to a player or the world spawn.
const MIN_PLAYER_DISTANCE: f64 = 24.0;
/// Chunks around a player that take part (`SPAWN_DISTANCE_CHUNK`).
const SPAWN_CHUNKS: i32 = 8;
const SPAWN_BLOCKS: f64 = 128.0;
/// Animals spawn on every 400th tick.
const ANIMAL_INTERVAL: u64 = 400;
/// Largest pack a single spawn attempt may produce (`Mob.getMaxSpawnClusterSize`).
const MAX_CLUSTER: u32 = 4;

fn index(category: Category) -> usize {
    Category::ALL.iter().position(|&c| c == category).unwrap()
}

/// The global cap of a category for `chunks` spawnable chunks.
pub(in crate::game) fn global_cap(category: Category, chunks: u32) -> u32 {
    category.max_per_chunk() * chunks / CAP_DIVISOR
}

/// Mob counts of one spawning pass.
pub(in crate::game) struct SpawnState {
    chunks: u32,
    global: [u32; 7],
    /// Per eligible player: mobs of each category within 128 blocks.
    local: Vec<[u32; 7]>,
}

impl SpawnState {
    pub(in crate::game) fn new(chunks: u32, players: usize) -> Self {
        Self {
            chunks,
            global: [0; 7],
            local: vec![[0; 7]; players],
        }
    }

    pub(in crate::game) fn add(&mut self, category: Category, near: &[usize]) {
        self.global[index(category)] += 1;
        for &player in near {
            self.local[player][index(category)] += 1;
        }
    }

    pub(in crate::game) fn can_spawn_global(&self, category: Category) -> bool {
        self.global[index(category)] < global_cap(category, self.chunks)
    }

    /// Every player near the chunk must still be below the per-player cap.
    pub(in crate::game) fn can_spawn_local(&self, category: Category, near: &[usize]) -> bool {
        near.iter()
            .all(|&p| self.local[p][index(category)] < category.max_per_chunk())
    }
}

/// Weighted pick among the spawner entries of a biome that have an implemented behaviour.
pub(in crate::game) fn pick_spawn(
    biome: &str,
    category: Category,
    rng: &mut Rng,
) -> Option<SpawnEntry> {
    let entries: Vec<_> = spawns::spawns(biome, category)
        .iter()
        .filter(|e| category_of(e.name).is_some())
        .collect();
    let total: u32 = entries.iter().map(|e| e.weight).sum();
    if total == 0 {
        return None;
    }
    let mut roll = rng.below(total);
    for entry in entries {
        if roll < entry.weight {
            return Some(*entry);
        }
        roll -= entry.weight;
    }
    None
}

/// `WorldgenRandom.seedSlimeChunk(...).nextInt(10) == 0` (a `java.util.Random`).
pub(in crate::game) fn is_slime_chunk(seed: i64, chunk: ChunkPos) -> bool {
    let (x, z) = (chunk.x, chunk.z);
    let mixed = seed
        .wrapping_add(i64::from(x.wrapping_mul(x).wrapping_mul(4_987_142)))
        .wrapping_add(i64::from(x.wrapping_mul(5_947_611)))
        .wrapping_add(i64::from(z.wrapping_mul(z)).wrapping_mul(4_392_871))
        .wrapping_add(i64::from(z.wrapping_mul(389_711)))
        ^ 987_234_911;
    const MASK: i64 = (1 << 48) - 1;
    let mut state = (mixed ^ 0x5_DEEC_E66D) & MASK;
    let mut next = |bits: u32| -> i32 {
        state = state.wrapping_mul(0x5_DEEC_E66D).wrapping_add(0xB) & MASK;
        (state >> (48 - bits)) as i32
    };
    loop {
        let bits = next(31);
        let value = bits % 10;
        if bits.wrapping_sub(value).wrapping_add(9) >= 0 {
            return value == 0;
        }
    }
}

/// Moon brightness by `day % 8` (`DimensionType.MOON_PHASES`): full moon first.
pub(super) fn moon_brightness(day: u64) -> f32 {
    [1.0, 0.75, 0.5, 0.25, 0.0, 0.25, 0.5, 0.75][(day % 8) as usize]
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    OnGround,
    InWater,
    /// The lava surface a strider spawns on.
    InLava,
    Free,
}

fn placement(name: &str) -> Placement {
    match name {
        "minecraft:squid" | "minecraft:cod" | "minecraft:salmon" | "minecraft:drowned" => {
            Placement::InWater
        }
        "minecraft:bat" | "minecraft:ghast" => Placement::Free,
        "minecraft:strider" => Placement::InLava,
        other if Game::wild_placement_water(other) => Placement::InWater,
        _ => Placement::OnGround,
    }
}

fn is_water(state: BlockState) -> bool {
    blocks::fluid(state).is_some_and(|f| f.kind == blocks::FluidKind::Water)
}

fn block_name(state: Option<BlockState>) -> &'static str {
    state.and_then(blocks::name).unwrap_or("")
}

/// Block below a mob that an animal species spawns on (the `*_spawnable_on` tags).
fn spawns_on(name: &str, below: &str) -> bool {
    match name {
        "minecraft:mooshroom" => below == "minecraft:mycelium",
        "minecraft:rabbit" => matches!(
            below,
            "minecraft:grass_block" | "minecraft:snow" | "minecraft:snow_block" | "minecraft:sand"
        ),
        "minecraft:wolf" => matches!(
            below,
            "minecraft:grass_block"
                | "minecraft:snow"
                | "minecraft:snow_block"
                | "minecraft:coarse_dirt"
                | "minecraft:podzol"
        ),
        _ => below == "minecraft:grass_block",
    }
}

/// The `SpawnGroupData` shared by the members of one spawn group (the three tries of
/// `spawnCategoryForPosition`, or one pack at chunk generation).
#[derive(Default)]
pub(in crate::game) struct Pack {
    /// Mobs finalized so far (`AgeableMobGroupData.groupSize`).
    members: u32,
    /// Whether this zombie pack is made of babies (`ZombieGroupData.isBaby`).
    zombie_babies: Option<bool>,
    /// Whether this husk pack has tried for a camel husk jockey (`HuskGroupData`).
    tried_camel_husk: bool,
}

/// `Zombie.getSpawnAsBabyOdds` and `AgeableMobGroupData.babySpawnChance`.
const BABY_ODDS: f32 = 0.05;

impl Game {
    /// `Mob.finalizeSpawn` of a naturally spawned mob: the baby rolls of animals and of zombie
    /// packs.
    pub(in crate::game) fn finalize_natural(&mut self, id: i32, pack: &mut Pack) {
        let name = self.mobs[&id].name;
        if self.mobs[&id].is_ageable_animal() {
            // `AgeableMob.finalizeSpawn`: the first of a group is always an adult.
            if pack.members > 0 && self.rng.next_f32() <= BABY_ODDS {
                self.mobs.get_mut(&id).unwrap().make_baby();
            }
            pack.members += 1;
        } else if super::behaviors::is_zombie_kind(name) {
            let baby = *pack
                .zombie_babies
                .get_or_insert_with(|| self.rng.next_f32() < BABY_ODDS);
            if baby {
                self.mobs.get_mut(&id).unwrap().make_baby_zombie();
            }
            pack.members += 1;
            self.roll_can_break_doors(id);
        }
        if name == "minecraft:husk" && !pack.tried_camel_husk {
            pack.tried_camel_husk = true;
            self.husk_jockey(id);
        }
        if let Some(mob) = self.mobs.get_mut(&id) {
            mob.synced_appearance = mob.appearance();
        }
    }

    /// `Husk.finalizeSpawn`: the first husk of a natural pack rides a camel husk in one case of
    /// ten, holding an iron spear, with a parched behind it.
    fn husk_jockey(&mut self, husk: i32) {
        if self.rng.next_f32() >= 0.1 {
            return;
        }
        let at = self.mobs[&husk].position;
        let (Some(camel_kind), Some(parched_kind)) = (
            composter_data::entities::id("minecraft:camel_husk"),
            composter_data::entities::id("minecraft:parched"),
        ) else {
            return;
        };
        if !self.spawn_unobstructed(camel_kind, at) {
            return;
        }
        self.mobs.get_mut(&husk).unwrap().equip("mainhand", "minecraft:iron_spear");
        let Some(camel) = self.spawn_mob(camel_kind, at) else {
            return;
        };
        self.mobs.get_mut(&camel).unwrap().persistence_required = false;
        self.mount_entity(husk, camel);
        if let Some(parched) = self.spawn_mob(parched_kind, at) {
            self.mount_entity(parched, camel);
        }
    }

    /// `Level.getSkyDarken`: the time of day, dimmed further by rain and thunder.
    pub(in crate::game) fn sky_darkness(&self) -> u8 {
        let base = super::super::daylight::sky(self.world.time_of_day)
            .0
            .clamp(0, 11);
        let mut d = 1.0 - f64::from(base) / 11.0;
        if self.raining_here() {
            d *= 1.0 - 5.0 / 16.0;
        }
        if self.thundering_here() {
            d *= 1.0 - 5.0 / 16.0;
        }
        ((1.0 - d) * 11.0) as u8
    }

    /// Light levels `(sky, block)` stored for a block.
    pub(in crate::game) fn light_levels(&self, pos: BlockPos) -> Option<(u8, u8)> {
        let chunk = self.chunks.get(pos.chunk())?;
        let (x, z) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
        Some((chunk.sky_light(x, pos.y, z), chunk.block_light(x, pos.y, z)))
    }

    /// `getMaxLocalRawBrightness`: block light or sky light dimmed by the time of day.
    pub(in crate::game) fn raw_light(&self, pos: BlockPos) -> u8 {
        let darkness = self.sky_darkness();
        self.light_levels(pos)
            .map_or(0, |(sky, block)| block.max(sky.saturating_sub(darkness)))
    }

    pub(super) fn surface_y(&self, x: i32, z: i32) -> Option<i32> {
        let chunk = self.chunks.get(BlockPos::new(x, 0, z).chunk())?;
        Some(
            WORLD_MIN_Y
                + i32::from(chunk.height(
                    HeightmapKind::WorldSurface,
                    (x & 15) as usize,
                    (z & 15) as usize,
                )),
        )
    }

    pub(super) fn is_dark_enough(&mut self, pos: BlockPos) -> bool {
        let Some((sky, block)) = self.light_levels(pos) else {
            return false;
        };
        if u32::from(sky) > self.rng.below(32) || block > 0 {
            return false;
        }
        let raw = if self.thundering_here() {
            block.max(sky.saturating_sub(10))
        } else {
            self.raw_light(pos)
        };
        u32::from(raw) <= self.rng.below(8)
    }

    pub(super) fn bright_enough_for_animals(&self, pos: BlockPos) -> bool {
        self.light_levels(pos)
            .is_some_and(|(sky, block)| sky.max(block) > 8)
    }

    /// `SpawnPlacements.isSpawnPositionOk`.
    fn position_ok(&self, name: &str, pos: BlockPos) -> bool {
        let at = self.state_at(pos);
        let above = self.state_at(BlockPos::new(pos.x, pos.y + 1, pos.z));
        match placement(name) {
            Placement::Free => at.is_some(),
            Placement::InLava => {
                at.is_some_and(|s| {
                    blocks::fluid(s).is_some_and(|f| f.kind == blocks::FluidKind::Lava)
                }) && above.is_some_and(|s| !blocks::blocks_motion(s) && blocks::fluid(s).is_none())
            }
            Placement::InWater => {
                at.is_some_and(is_water) && above.is_some_and(|s| !blocks::is_redstone_conductor(s))
            }
            Placement::OnGround => {
                let below = self.state_at(BlockPos::new(pos.x, pos.y - 1, pos.z));
                let empty = |s: Option<BlockState>| {
                    s.is_some_and(|s| {
                        !blocks::is_solid_full_cube(s)
                            && blocks::fluid(s).is_none()
                            && !blocks::is_signal_source(s)
                    })
                };
                below.is_some_and(|b| blocks::is_solid(b) && blocks::light_emission(b) < 14)
                    && empty(at)
                    && empty(above)
            }
        }
    }

    /// The species specific `checkSpawnRules`.
    pub(in crate::game) fn spawn_rules(&mut self, name: &str, pos: BlockPos) -> bool {
        let peaceful = self.world.difficulty == Difficulty::Peaceful;
        let below = block_name(self.state_at(BlockPos::new(pos.x, pos.y - 1, pos.z)));
        let sea = self.generator.sea_level();
        match name {
            "minecraft:zombie"
            | "minecraft:creeper"
            | "minecraft:spider"
            | "minecraft:witch"
            | "minecraft:enderman"
            | "minecraft:zombie_horse"
            | "minecraft:cave_spider" => !peaceful && self.is_dark_enough(pos),
            other if super::behaviors::Behavior::from_name(other).is_some() => {
                self.behavior_spawn_rules(other, pos)
            }
            "minecraft:husk" => !peaceful && self.is_dark_enough(pos) && self.sees_sky(pos),
            "minecraft:drowned" => {
                let water_below = self
                    .state_at(BlockPos::new(pos.x, pos.y - 1, pos.z))
                    .is_some_and(is_water);
                if !water_below || peaceful || !self.is_dark_enough(pos) {
                    return false;
                }
                let river = self.biome_at(pos).is_some_and(|b| b.ends_with("river"));
                if river {
                    self.rng.below(15) == 0
                } else {
                    self.rng.below(40) == 0 && pos.y < sea - 5
                }
            }
            "minecraft:slime" => {
                if peaceful {
                    return false;
                }
                let swamp = self
                    .biome_at(pos)
                    .is_some_and(|b| b == "minecraft:swamp" || b == "minecraft:mangrove_swamp");
                if swamp && pos.y > 50 && pos.y < 70 {
                    let chance = 0.5 * moon_brightness(self.world.time_of_day / 24_000);
                    if self.rng.next_f32() < chance
                        && u32::from(self.raw_light(pos)) <= self.rng.below(8)
                    {
                        return true;
                    }
                }
                is_slime_chunk(self.world.seed, pos.chunk())
                    && self.rng.below(10) == 0
                    && pos.y < 40
            }
            "minecraft:squid" => {
                pos.y > sea - 13
                    && pos.y < sea
                    && self
                        .state_at(BlockPos::new(pos.x, pos.y + 1, pos.z))
                        .is_some_and(is_water)
            }
            "minecraft:cod" | "minecraft:salmon" => {
                pos.y >= sea - 13
                    && pos.y <= sea
                    && self
                        .state_at(BlockPos::new(pos.x, pos.y - 1, pos.z))
                        .is_some_and(is_water)
                    && self
                        .state_at(BlockPos::new(pos.x, pos.y + 1, pos.z))
                        .is_some_and(is_water)
            }
            other if super::wildlife::info(other).is_some() => self.wild_spawn_rules(other, pos),
            "minecraft:bat" => {
                pos.y < sea
                    && self.rng.below(2) == 1
                    && u32::from(self.raw_light(pos)) <= self.rng.below(4)
            }
            // Animals: the right block below and enough light, except at chunk generation.
            other => spawns_on(other, below) && self.bright_enough_for_animals(pos),
        }
    }

    /// Nothing solid inside the mob's body at `position` (`checkSpawnObstruction`).
    pub(in crate::game) fn spawn_unobstructed(&self, kind: u32, position: Position) -> bool {
        let body = Bx::around(
            position,
            f64::from(entities::width(kind).unwrap_or(0.6)),
            f64::from(entities::height(kind).unwrap_or(1.0)),
        );
        let mut obstacles = Vec::new();
        self.gather_collision(&body, None, &mut obstacles);
        !obstacles.iter().any(|shape| shape.intersects(&body))
    }

    /// Creates a natural, non-persistent mob if every placement rule holds.
    pub(in crate::game) fn spawn_natural(&mut self, name: &str, pos: BlockPos) -> Option<i32> {
        let kind = entities::id(name)?;
        if !self.position_ok(name, pos) || !self.spawn_rules(name, pos) {
            return None;
        }
        let position = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y),
            z: f64::from(pos.z) + 0.5,
        };
        if !self.spawn_unobstructed(kind, position) {
            return None;
        }
        let id = self.spawn_mob(kind, position)?;
        self.mobs.get_mut(&id).unwrap().persistence_required = false;
        Some(id)
    }

    pub(in crate::game) fn tick_spawning(&mut self) {
        if !self.rule(composter_world::gamerules::Rule::SpawnMobs) {
            return;
        }
        self.spawn_for_fresh_chunks();
        self.natural_spawning();
        self.tick_phantom_spawner();
        self.tick_trader_spawner();
        if self.dim == composter_world::Dimension::Overworld {
            self.tick_patrol_spawner();
        }
    }

    fn spawn_players(&self) -> Vec<Position> {
        self.players
            .iter()
            .filter(|p| {
                p.here && p.loaded && !p.dead && !p.closing && p.game_mode != GameMode::Spectator
            })
            .map(|p| p.position)
            .collect()
    }

    pub(in crate::game) fn natural_spawning(&mut self) {
        let players = self.spawn_players();
        if players.is_empty() {
            return;
        }
        // Chunks within 128 blocks of a player (centre to player), loaded.
        let mut seen = HashSet::new();
        let mut chunks = Vec::new();
        for p in &players {
            let centre = p.chunk();
            for dx in -SPAWN_CHUNKS..=SPAWN_CHUNKS {
                for dz in -SPAWN_CHUNKS..=SPAWN_CHUNKS {
                    let chunk = ChunkPos {
                        x: centre.x + dx,
                        z: centre.z + dz,
                    };
                    if !self.chunks.is_loaded(chunk) || !seen.insert((chunk.x, chunk.z)) {
                        continue;
                    }
                    if players.iter().any(|p| chunk_distance_ok(chunk, *p)) {
                        chunks.push(chunk);
                    }
                }
            }
        }
        chunks.sort_by_key(|c| (c.x, c.z));
        let mut state = SpawnState::new(chunks.len() as u32, players.len());
        for mob in self.mobs.values().filter(|m| !m.persistence_required) {
            let Some(category) = category_of(mob.name) else {
                continue;
            };
            let near: Vec<_> = (0..players.len())
                .filter(|&i| dist2_h(mob.position, players[i]) < SPAWN_BLOCKS * SPAWN_BLOCKS)
                .collect();
            state.add(category, &near);
        }
        let spawn_enemies = self.world.difficulty != Difficulty::Peaceful
            && self.rule(composter_world::gamerules::Rule::SpawnMonsters);
        let animals = self.ticks.is_multiple_of(ANIMAL_INTERVAL);
        let categories: Vec<_> = Category::ALL
            .into_iter()
            .filter(|c| {
                (spawn_enemies || c.friendly())
                    && (animals || !c.persistent())
                    && state.can_spawn_global(*c)
            })
            .collect();
        if categories.is_empty() {
            return;
        }
        for i in (1..chunks.len()).rev() {
            let j = self.rng.below(i as u32 + 1) as usize;
            chunks.swap(i, j);
        }
        for chunk in chunks {
            let near: Vec<_> = (0..players.len())
                .filter(|&i| chunk_distance_ok(chunk, players[i]))
                .collect();
            for &category in &categories {
                if state.can_spawn_global(category) && state.can_spawn_local(category, &near) {
                    self.spawn_category_for_chunk(category, chunk, &players, &near, &mut state);
                }
            }
        }
    }

    /// `NaturalSpawner.spawnCategoryForChunk` and `spawnCategoryForPosition`.
    pub(in crate::game) fn spawn_category_for_chunk(
        &mut self,
        category: Category,
        chunk: ChunkPos,
        players: &[Position],
        near: &[usize],
        state: &mut SpawnState,
    ) {
        let x = chunk.x * 16 + self.rng.below(16) as i32;
        let z = chunk.z * 16 + self.rng.below(16) as i32;
        let Some(top) = self.surface_y(x, z) else {
            return;
        };
        let y = WORLD_MIN_Y + self.rng.below((top - WORLD_MIN_Y + 2) as u32) as i32;
        if y < WORLD_MIN_Y + 1 {
            return;
        }
        if self
            .state_at(BlockPos::new(x, y, z))
            .is_none_or(blocks::is_redstone_conductor)
        {
            return;
        }
        let mut total = 0;
        for _ in 0..3 {
            let (mut px, mut pz) = (x, z);
            let mut entry: Option<SpawnEntry> = None;
            let mut pack = Pack::default();
            let mut max = 1 + self.rng.below(4);
            let mut cluster = 0;
            let mut k = 0;
            while k < max {
                k += 1;
                px += self.rng.below(6) as i32 - self.rng.below(6) as i32;
                pz += self.rng.below(6) as i32 - self.rng.below(6) as i32;
                let centre = Position {
                    x: f64::from(px) + 0.5,
                    y: f64::from(y),
                    z: f64::from(pz) + 0.5,
                };
                let pos = BlockPos::new(px, y, pz);
                if !self.chunks.is_loaded(pos.chunk()) || !right_distance(self, centre, players) {
                    continue;
                }
                if entry.is_none() {
                    let Some(biome) = self.biome_at(pos) else {
                        break;
                    };
                    let Some(picked) = pick_spawn(&biome, category, &mut self.rng) else {
                        break;
                    };
                    max = picked.min + self.rng.below(1 + picked.max - picked.min);
                    entry = Some(picked);
                    if max == 0 {
                        break;
                    }
                }
                let picked = entry.unwrap();
                if let Some(spawned) = self.spawn_natural(picked.name, pos) {
                    self.finalize_natural(spawned, &mut pack);
                    cluster += 1;
                    total += 1;
                    state.add(category, near);
                    if total >= MAX_CLUSTER {
                        return;
                    }
                    if cluster >= MAX_CLUSTER {
                        break;
                    }
                }
            }
        }
    }

    /// `NaturalSpawner.spawnMobsForChunkGeneration`: animals for chunks the generator just made.
    pub(in crate::game) fn spawn_for_fresh_chunks(&mut self) {
        while let Some(chunk) = self.chunks.fresh_chunks.pop_front() {
            if !self.chunks.is_loaded(chunk) {
                continue;
            }
            let centre = BlockPos::new(chunk.x * 16 + 8, WORLD_MIN_Y + 64, chunk.z * 16 + 8);
            let Some(biome) = self.biome_at(centre) else {
                continue;
            };
            let chance = spawns::creature_generation_chance(&biome);
            while self.rng.next_f32() < chance {
                let Some(entry) = pick_spawn(&biome, Category::Creature, &mut self.rng) else {
                    break;
                };
                let count = entry.min + self.rng.below(1 + entry.max - entry.min);
                let (mut x, mut z) = (
                    chunk.x * 16 + self.rng.below(16) as i32,
                    chunk.z * 16 + self.rng.below(16) as i32,
                );
                let (start_x, start_z) = (x, z);
                let mut pack = Pack::default();
                for _ in 0..count {
                    let mut done = false;
                    for _ in 0..4 {
                        if done {
                            break;
                        }
                        if let Some(top) = self.surface_y(x, z)
                            && let Some(spawned) =
                                self.spawn_natural(entry.name, BlockPos::new(x, top, z))
                        {
                            self.finalize_natural(spawned, &mut pack);
                            done = true;
                        }
                        x += self.rng.below(5) as i32 - self.rng.below(5) as i32;
                        z += self.rng.below(5) as i32 - self.rng.below(5) as i32;
                        while x < chunk.x * 16
                            || x >= chunk.x * 16 + 16
                            || z < chunk.z * 16
                            || z >= chunk.z * 16 + 16
                        {
                            x = start_x + self.rng.below(5) as i32 - self.rng.below(5) as i32;
                            z = start_z + self.rng.below(5) as i32 - self.rng.below(5) as i32;
                        }
                    }
                }
            }
        }
    }
}

fn dist2_h(a: Position, b: Position) -> f64 {
    (a.x - b.x).powi(2) + (a.z - b.z).powi(2)
}

/// A player within 128 blocks of the centre of the chunk (`anyPlayerCloseEnoughForSpawning`).
fn chunk_distance_ok(chunk: ChunkPos, player: Position) -> bool {
    let centre = Position {
        x: f64::from(chunk.x * 16 + 8),
        y: 0.0,
        z: f64::from(chunk.z * 16 + 8),
    };
    dist2_h(centre, player) < SPAWN_BLOCKS * SPAWN_BLOCKS
}

/// `isRightDistanceToPlayerAndSpawnPoint`.
fn right_distance(game: &Game, at: Position, players: &[Position]) -> bool {
    let nearest = players
        .iter()
        .map(|p| dist2(at, *p))
        .fold(f64::INFINITY, f64::min);
    if nearest <= MIN_PLAYER_DISTANCE * MIN_PLAYER_DISTANCE {
        return false;
    }
    dist2(at, game.world.spawn) >= MIN_PLAYER_DISTANCE * MIN_PLAYER_DISTANCE
}
