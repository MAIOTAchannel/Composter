//! Trees, huge mushrooms and fungi grown in the live world: saplings and propagules (random tick and
//! bone meal), azalea, mushrooms and nether fungi.
//!
//! The generator computes the feature against a read-only view of the loaded blocks
//! ([`composter_world::ChunkGenerator::place`], the same path as `/place feature`); a generator that has
//! no feature support gets a small built-in tree instead. The writes are announced as a
//! `StructureGrowEvent` (occurrence `structure_grow`) before they are applied.
use composter_data::blocks;
use composter_data::tags::block_has_tag;
use composter_world::{BlockPos, BlockState, PlaceError, PlaceRequest, PlaceWorld};

use super::kinds::{flag_prop, int_prop, with_int};
use super::{Game, offset};
use crate::game::blocks::ContainerFate;
use crate::game::chunks::ChunkCache;

/// `TreeGrower`: the weighted configured features of a sapling.
#[derive(Clone, Copy)]
pub(super) struct Grower {
    trees: &'static [(&'static str, u32)],
    mega: &'static [(&'static str, u32)],
    flowers: &'static [(&'static str, u32)],
}

const OAK: Grower = Grower {
    trees: &[("oak", 9), ("fancy_oak", 1)],
    mega: &[],
    flowers: &[("oak_bees_005", 9), ("fancy_oak_bees_005", 1)],
};
const SPRUCE: Grower = Grower {
    trees: &[("spruce", 1)],
    mega: &[("mega_spruce", 1), ("mega_pine", 1)],
    flowers: &[],
};
const MANGROVE: Grower = Grower {
    trees: &[("mangrove", 15), ("tall_mangrove", 85)],
    mega: &[],
    flowers: &[],
};
const AZALEA: Grower = Grower {
    trees: &[("azalea_tree", 1)],
    mega: &[],
    flowers: &[],
};
const BIRCH: Grower = Grower {
    trees: &[("birch", 1)],
    mega: &[],
    flowers: &[("birch_bees_005", 1)],
};
const JUNGLE: Grower = Grower {
    trees: &[("jungle_tree_no_vine", 1)],
    mega: &[("mega_jungle_tree", 1)],
    flowers: &[],
};
const ACACIA: Grower = Grower {
    trees: &[("acacia", 1)],
    mega: &[],
    flowers: &[],
};
const CHERRY: Grower = Grower {
    trees: &[("cherry", 1)],
    mega: &[],
    flowers: &[("cherry_bees_005", 1)],
};
const DARK_OAK: Grower = Grower {
    trees: &[],
    mega: &[("dark_oak", 1)],
    flowers: &[],
};
const PALE_OAK: Grower = Grower {
    trees: &[],
    mega: &[("pale_oak_bonemeal", 1)],
    flowers: &[],
};
const POPLAR: Grower = Grower {
    trees: &[("red_poplar", 1), ("orange_poplar", 1), ("yellow_poplar", 1)],
    mega: &[],
    flowers: &[],
};

/// The `TreeGrower` of a sapling-like block (`SaplingBlock` and its subclasses, azalea).
pub(super) fn grower_of(name: &str) -> Option<Grower> {
    Some(match name.strip_prefix("minecraft:")? {
        "oak_sapling" => OAK,
        "spruce_sapling" => SPRUCE,
        "mangrove_propagule" => MANGROVE,
        "azalea" | "flowering_azalea" => AZALEA,
        "birch_sapling" => BIRCH,
        "jungle_sapling" => JUNGLE,
        "acacia_sapling" => ACACIA,
        "cherry_sapling" => CHERRY,
        "dark_oak_sapling" => DARK_OAK,
        "pale_oak_sapling" => PALE_OAK,
        "poplar_sapling" => POPLAR,
        _ => return None,
    })
}

/// `WeightedList.getRandom`.
fn pick(list: &[(&'static str, u32)], roll: u32) -> Option<&'static str> {
    let total: u32 = list.iter().map(|(_, w)| w).sum();
    if total == 0 {
        return None;
    }
    let mut roll = roll % total;
    for &(id, weight) in list {
        if roll < weight {
            return Some(id);
        }
        roll -= weight;
    }
    None
}

/// The loaded blocks as the generator sees them, with the saplings already taken away.
pub(super) struct LiveView<'a> {
    chunks: &'a ChunkCache,
    y_range: (i32, i32),
    overlay: &'a [(BlockPos, BlockState)],
}

impl<'a> LiveView<'a> {
    pub(super) fn new(chunks: &'a ChunkCache) -> Self {
        Self {
            chunks,
            y_range: chunks.y_range,
            overlay: &[],
        }
    }
}

impl PlaceWorld for LiveView<'_> {
    fn is_loaded(&self, cx: i32, cz: i32) -> bool {
        self.chunks.is_loaded(composter_world::ChunkPos { x: cx, z: cz })
    }

    fn block(&self, x: i32, y: i32, z: i32) -> Option<u32> {
        if !(self.y_range.0..self.y_range.1).contains(&y) {
            return None;
        }
        if let Some((_, state)) = self
            .overlay
            .iter()
            .find(|(p, _)| p.x == x && p.y == y && p.z == z)
        {
            return Some(state.0);
        }
        let chunk = self
            .chunks
            .get(composter_world::ChunkPos { x: x >> 4, z: z >> 4 })?;
        Some(chunk.get_block((x & 15) as usize, y, (z & 15) as usize).0)
    }
}

/// A block of the sapling's cell once the sapling is gone (`getFluidState().createLegacyBlock()`).
fn vacated(state: BlockState) -> BlockState {
    if flag_prop(state, "waterlogged") {
        blocks::default_state("minecraft:water").unwrap_or(BlockState::AIR)
    } else {
        BlockState::AIR
    }
}

impl Game {
    fn near_flowers(&self, pos: BlockPos) -> bool {
        for dx in -2..=2 {
            for dy in -1..=1 {
                for dz in -2..=2 {
                    if self
                        .block_at(offset(pos, dx, dy, dz))
                        .is_some_and(|s| block_has_tag(s, "flowers"))
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// The blocks the configured feature `id` writes when placed at `pos` with `removed` taken
    /// away first, merged with the removals.
    fn grow_feature(
        &mut self,
        id: &str,
        pos: BlockPos,
        removed: &[(BlockPos, BlockState)],
        fallback: Option<&str>,
    ) -> Option<Vec<(BlockPos, BlockState)>> {
        let generator = self.generator.clone();
        let seed = self.rng.next_u64() as i64;
        let request = PlaceRequest::Feature {
            id: format!("minecraft:{id}"),
        };
        let output = {
            let world = LiveView {
                chunks: &self.chunks,
                y_range: self.chunks.y_range,
                overlay: removed,
            };
            generator.place(&request, (pos.x, pos.y, pos.z), seed, &world)
        };
        let mut writes: Vec<(BlockPos, BlockState)> = removed.to_vec();
        match output {
            Ok(out) => {
                for ((x, y, z), state) in out.blocks {
                    writes.push((BlockPos::new(x, y, z), BlockState(state)));
                }
            }
            Err(PlaceError::Unsupported) => {
                let sapling = fallback?;
                writes.extend(self.fallback_tree(sapling, pos)?);
            }
            Err(_) => return None,
        }
        // The last write to a cell wins.
        let mut merged: Vec<(BlockPos, BlockState)> = Vec::with_capacity(writes.len());
        for (at, state) in writes {
            match merged.iter_mut().find(|(p, _)| *p == at) {
                Some(entry) => entry.1 = state,
                None => merged.push((at, state)),
            }
        }
        Some(merged)
    }

    /// The small tree a generator without feature support grows: a log column with a rounded crown.
    fn fallback_tree(&mut self, sapling: &str, pos: BlockPos) -> Option<Vec<(BlockPos, BlockState)>> {
        let wood = sapling
            .strip_prefix("minecraft:")?
            .trim_end_matches("_sapling")
            .trim_end_matches("_propagule");
        let wood = if wood == "mangrove" || wood == "azalea" || wood == "flowering_azalea" {
            if wood == "mangrove" { "mangrove" } else { "oak" }
        } else {
            wood
        };
        let log = blocks::default_state(&format!("minecraft:{wood}_log"))?;
        let leaves = blocks::default_state(&format!("minecraft:{wood}_leaves"))?;
        let height = 4 + self.rng.below(3) as i32;
        let free = |game: &Game, p: BlockPos| {
            game.block_at(p).is_some_and(|s| {
                s.is_air() || block_has_tag(s, "leaves") || block_has_tag(s, "replaceable_by_trees")
            })
        };
        for dy in 1..=height {
            if !free(self, offset(pos, 0, dy, 0)) {
                return None;
            }
        }
        let mut out = Vec::new();
        for dy in 0..height {
            out.push((offset(pos, 0, dy, 0), log));
        }
        let top = height - 1;
        for dy in (top - 2)..=(top + 1) {
            let radius: i32 = if dy >= top { 1 } else { 2 };
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let corner = dx.abs() == radius && dz.abs() == radius;
                    if (dx == 0 && dz == 0 && dy <= top) || (corner && (radius == 1 || self.rng.below(2) == 0)) {
                        continue;
                    }
                    let at = offset(pos, dx, dy, dz);
                    if free(self, at) {
                        // Distance to the trunk top: the crown is at most 3 blocks away from it.
                        let distance = (dx.abs() + dz.abs() + (top - dy).abs()).clamp(1, 7);
                        let state = with_int(leaves, "distance", distance).unwrap_or(leaves);
                        out.push((at, state));
                    }
                }
            }
        }
        Some(out)
    }

    /// Applies a grown structure: the extension may veto it (`StructureGrowEvent`).
    fn apply_growth(
        &mut self,
        feature: &str,
        origin: BlockPos,
        changes: Vec<(BlockPos, BlockState)>,
        bonemeal: bool,
    ) -> bool {
        let changes: Vec<_> = changes
            .into_iter()
            .filter(|&(at, state)| self.block_at(at).is_some_and(|old| old != state))
            .collect();
        if changes.is_empty() {
            return false;
        }
        if self.listening() {
            let mut nums = vec![
                f64::from(origin.x),
                f64::from(origin.y),
                f64::from(origin.z),
                f64::from(u8::from(bonemeal)),
            ];
            for (at, state) in &changes {
                nums.extend([
                    f64::from(at.x),
                    f64::from(at.y),
                    f64::from(at.z),
                    f64::from(state.0),
                ]);
            }
            if self.occur("structure_grow", vec![feature.to_owned()], &mut nums) {
                return false;
            }
        }
        self.apply_block_changes(&changes, ContainerFate::Discard);
        true
    }

    /// `TreeGrower.growTree`: a 2x2 mega tree if the grower has one and four saplings stand
    /// together, otherwise a normal tree. True when something grew.
    pub(super) fn grow_tree(&mut self, pos: BlockPos, state: BlockState, grower: Grower, bonemeal: bool) -> bool {
        let Some(name) = blocks::name(state) else {
            return false;
        };
        if let Some(mega) = pick(grower.mega, self.random_ticks.chance_rng.below(1000))
            && let Some((dx, dz)) = self.two_by_two(pos, state)
        {
            let cells = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(x, z)| offset(pos, dx + x, 0, dz + z));
            let removed: Vec<_> = cells
                .iter()
                .map(|&c| (c, vacated(self.block_at(c).unwrap_or(BlockState::AIR))))
                .collect();
            let origin = offset(pos, dx, 0, dz);
            if let Some(changes) = self.grow_feature(mega, origin, &removed, Some(name)) {
                return self.apply_growth(mega, origin, changes, bonemeal);
            }
            return false;
        }
        let roll = self.random_ticks.chance_rng.below(1000);
        let list = if self.near_flowers(pos) && !grower.flowers.is_empty() {
            grower.flowers
        } else {
            grower.trees
        };
        let Some(feature) = pick(list, roll) else {
            return false;
        };
        let removed = [(pos, vacated(state))];
        match self.grow_feature(feature, pos, &removed, Some(name)) {
            Some(changes) => self.apply_growth(feature, pos, changes, bonemeal),
            None => false,
        }
    }

    /// `TreeGrower.findTwoByTwoSaplingPos`: the offset of a 2x2 square of this sapling holding `pos`.
    fn two_by_two(&self, pos: BlockPos, state: BlockState) -> Option<(i32, i32)> {
        let block = blocks::block_id(state);
        for dx in [0, -1] {
            for dz in [0, -1] {
                if [(0, 0), (1, 0), (0, 1), (1, 1)].iter().all(|&(x, z)| {
                    self.block_at(offset(pos, dx + x, 0, dz + z))
                        .and_then(blocks::block_id)
                        == block
                }) {
                    return Some((dx, dz));
                }
            }
        }
        None
    }

    /// `TreeGrower.canGrow`: a grower without a normal tree needs its 2x2 square.
    pub(super) fn tree_can_grow(&self, pos: BlockPos, state: BlockState, grower: Grower) -> bool {
        !grower.trees.is_empty() || self.two_by_two(pos, state).is_some()
    }

    /// `SaplingBlock.advanceTree`.
    pub(super) fn advance_tree(&mut self, pos: BlockPos, state: BlockState, bonemeal: bool) -> bool {
        let Some(grower) = blocks::name(state).and_then(grower_of) else {
            return false;
        };
        if int_prop(state, "stage") == Some(0) {
            if let Some(next) = with_int(state, "stage", 1) {
                self.put_block(pos, next);
            }
            return true;
        }
        self.grow_tree(pos, state, grower, bonemeal)
    }

    /// `SaplingBlock.randomTick`.
    pub(super) fn random_tick_sapling(&mut self, pos: BlockPos, state: BlockState) {
        if self.max_local_brightness(offset(pos, 0, 1, 0)) >= 9
            && self.random_ticks.chance_rng.below(7) == 0
        {
            self.advance_tree(pos, state, false);
        }
    }

    /// `MangrovePropaguleBlock.randomTick`.
    pub(super) fn random_tick_propagule(&mut self, pos: BlockPos, state: BlockState) {
        if !flag_prop(state, "hanging") {
            if self.random_ticks.chance_rng.below(7) == 0 {
                self.advance_tree(pos, state, false);
            }
        } else if let Some(age) = int_prop(state, "age")
            && age < 4
            && let Some(next) = with_int(state, "age", age + 1)
        {
            self.put_block(pos, next);
        }
    }

    /// `MushroomBlock.randomTick`: now and then a mushroom spreads to a nearby spot.
    pub(super) fn random_tick_mushroom(&mut self, pos: BlockPos, state: BlockState) {
        if self.random_ticks.chance_rng.below(25) != 0 {
            return;
        }
        let block = blocks::block_id(state);
        let mut count = 0;
        for dx in -4..=4 {
            for dy in -1..=1 {
                for dz in -4..=4 {
                    if self.block_at(offset(pos, dx, dy, dz)).and_then(blocks::block_id) == block {
                        count += 1;
                    }
                }
            }
        }
        if count > 4 {
            return;
        }
        let mut pos = pos;
        let jump = |game: &mut Game, from: BlockPos| {
            let r = &mut game.random_ticks.chance_rng;
            let (dx, dy, dz) = (
                r.below(3) as i32 - 1,
                r.below(2) as i32 - r.below(2) as i32,
                r.below(3) as i32 - 1,
            );
            offset(from, dx, dy, dz)
        };
        let source = pos;
        let mut target = jump(self, pos);
        for _ in 0..4 {
            if self.can_hold(target, state) {
                pos = target;
            }
            target = jump(self, pos);
        }
        if self.can_hold(target, state) {
            self.spread_block(source, target, state);
        }
    }

    fn can_hold(&self, pos: BlockPos, state: BlockState) -> bool {
        self.block_at(pos).is_some_and(|s| s.is_air()) && composter_blocks::can_survive(self, pos, state)
    }

    /// `MushroomBlock.growMushroom`: a huge mushroom replaces the small one.
    pub(super) fn grow_mushroom(&mut self, pos: BlockPos, state: BlockState, bonemeal: bool) -> bool {
        let feature = match blocks::name(state) {
            Some("minecraft:brown_mushroom") => "huge_brown_mushroom",
            Some("minecraft:red_mushroom") => "huge_red_mushroom",
            _ => return false,
        };
        let removed = [(pos, BlockState::AIR)];
        match self.grow_feature(feature, pos, &removed, None) {
            Some(changes) => self.apply_growth(feature, pos, changes, bonemeal),
            None => false,
        }
    }

    /// A nether fungus on its nylium grows a huge fungus (`NetherFungusBlock.performBonemeal`).
    pub(super) fn grow_fungus(&mut self, pos: BlockPos, state: BlockState) -> bool {
        let feature = match blocks::name(state) {
            Some("minecraft:crimson_fungus") => "crimson_fungus_planted",
            Some("minecraft:warped_fungus") => "warped_fungus_planted",
            _ => return false,
        };
        let removed = [(pos, BlockState::AIR)];
        match self.grow_feature(feature, pos, &removed, None) {
            Some(changes) => self.apply_growth(feature, pos, changes, true),
            None => false,
        }
    }

    /// `AzaleaBlock.performBonemeal`.
    pub(super) fn grow_azalea(&mut self, pos: BlockPos, state: BlockState) -> bool {
        self.grow_tree(pos, state, AZALEA, true)
    }
}
