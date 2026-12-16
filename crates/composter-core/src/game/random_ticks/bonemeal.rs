//! Bone meal (`BoneMealItem`, `BonemealableBlock`): which blocks it grows and how, for a player's
//! click and for a dispenser.
use composter_data::blocks;
use composter_data::items;
use composter_data::tags::block_has_tag;
use composter_world::{BlockPos, BlockState, Face};

use super::kinds::{flag_prop, int_prop, with_int, with_prop};
use super::{Game, offset};
use crate::game::blocks::ContainerFate;
use crate::session::{Hand, ItemStack};

const HORIZONTAL: [Face; 4] = [Face::North, Face::East, Face::South, Face::West];

/// What a bone-meal target is, from its block (Java `BonemealableBlock` implementors).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    Crop,
    Beetroot,
    Stem,
    SweetBerry,
    Cocoa,
    Pitcher,
    Sapling,
    Propagule,
    Azalea,
    MangroveLeaves,
    Mushroom,
    Fungus,
    Nylium,
    Netherrack,
    Grass,
    TallGrassPlant,
    TallFlower,
    Seagrass,
    GrowingHead,
    GrowingBody,
    CaveVines,
    Bamboo,
    BambooSapling,
    FeaturePatch(&'static str),
    RootedDirt,
    SmallDripleaf,
    SeaPickle,
    FlowerBed,
    ShortDryGrass,
    TallDryGrass,
    Spreader,
    BigDripleaf,
    BigDripleafStem,
    HangingMoss,
    ShelfMushroom,
    /// `GlowLichenBlock` (`MultifaceSpreader`) and `MossyCarpetBlock` (pale moss carpet): both
    /// are decided by `composter_blocks::bonemeal`.
    MultifaceOrMossyCarpet,
}

fn target_of(state: BlockState) -> Option<Target> {
    let id = blocks::block_id(state)?;
    let is = |class| blocks::block_is_a(id, class);
    let name = blocks::name(state)?;
    Some(match name {
        "minecraft:grass_block" => Target::Grass,
        "minecraft:netherrack" => Target::Netherrack,
        "minecraft:rooted_dirt" => Target::RootedDirt,
        "minecraft:moss_block" => Target::FeaturePatch("moss_patch_bonemeal"),
        "minecraft:pale_moss_block" => Target::FeaturePatch("pale_moss_patch_bonemeal"),
        "minecraft:seagrass" => Target::Seagrass,
        "minecraft:sea_pickle" => Target::SeaPickle,
        "minecraft:azalea" | "minecraft:flowering_azalea" => Target::Azalea,
        "minecraft:short_dry_grass" => Target::ShortDryGrass,
        "minecraft:tall_dry_grass" => Target::TallDryGrass,
        "minecraft:short_grass" | "minecraft:fern" => Target::TallGrassPlant,
        "minecraft:firefly_bush" | "minecraft:bush" => Target::Spreader,
        _ if is("MangrovePropaguleBlock") => Target::Propagule,
        _ if is("MangroveLeavesBlock") => Target::MangroveLeaves,
        _ if is("SaplingBlock") => Target::Sapling,
        _ if is("MushroomBlock") => Target::Mushroom,
        _ if is("NetherFungusBlock") => Target::Fungus,
        _ if is("NyliumBlock") => Target::Nylium,
        _ if is("TallFlowerBlock") => Target::TallFlower,
        _ if is("BeetrootBlock") => Target::Beetroot,
        _ if is("CropBlock") && !is("PitcherCropBlock") => Target::Crop,
        _ if is("PitcherCropBlock") => Target::Pitcher,
        _ if is("StemBlock") => Target::Stem,
        _ if is("SweetBerryBushBlock") => Target::SweetBerry,
        _ if is("CocoaBlock") => Target::Cocoa,
        _ if is("CaveVinesBlock") || is("CaveVinesPlantBlock") => Target::CaveVines,
        _ if is("GrowingPlantHeadBlock") => Target::GrowingHead,
        _ if is("GrowingPlantBodyBlock") => Target::GrowingBody,
        _ if is("BambooStalkBlock") => Target::Bamboo,
        _ if is("BambooSaplingBlock") => Target::BambooSapling,
        _ if is("SmallDripleafBlock") => Target::SmallDripleaf,
        _ if is("FlowerBedBlock") => Target::FlowerBed,
        _ if is("BigDripleafBlock") => Target::BigDripleaf,
        _ if is("BigDripleafStemBlock") => Target::BigDripleafStem,
        _ if is("HangingMossBlock") => Target::HangingMoss,
        _ if is("ShelfMushroomBlock") => Target::ShelfMushroom,
        _ if is("GlowLichenBlock") || is("MossyCarpetBlock") => Target::MultifaceOrMossyCarpet,
        _ => return None,
    })
}

/// The flowers a bone-meal tick on grass can place in a biome (`getBoneMealFeatures`, flowers only).
fn flowers_of(biome: &str) -> &'static [&'static str] {
    match biome.strip_prefix("minecraft:").unwrap_or(biome) {
        "plains" | "sunflower_plains" => &[
            "dandelion", "poppy", "azure_bluet", "oxeye_daisy", "cornflower", "red_tulip",
            "orange_tulip", "white_tulip", "pink_tulip",
        ],
        "flower_forest" => &[
            "dandelion", "poppy", "allium", "azure_bluet", "red_tulip", "orange_tulip", "white_tulip",
            "pink_tulip", "oxeye_daisy", "cornflower", "lily_of_the_valley",
        ],
        "meadow" => &["dandelion", "poppy", "azure_bluet", "cornflower", "allium", "oxeye_daisy"],
        "swamp" | "mangrove_swamp" => &["blue_orchid"],
        "pale_garden" => &["closed_eyeblossom"],
        "desert" | "badlands" | "eroded_badlands" | "wooded_badlands" | "ocean" | "deep_ocean" => &[],
        _ => &["dandelion", "poppy"],
    }
}

impl Game {
    /// `BonemealableBlock.isValidBonemealTarget`.
    pub(in crate::game) fn bonemeal_valid(&self, pos: BlockPos, state: BlockState) -> bool {
        let Some(target) = target_of(state) else {
            return false;
        };
        let up = offset(pos, 0, 1, 0);
        let inside = |p: BlockPos| p.y >= self.chunks.y_range.0 && p.y < self.chunks.y_range.1;
        let air_at = |p: BlockPos| self.block_at(p).is_some_and(BlockState::is_air);
        match target {
            Target::Crop | Target::Beetroot => {
                let max = if blocks::name(state) == Some("minecraft:beetroots") {
                    3
                } else if blocks::name(state) == Some("minecraft:torchflower_crop") {
                    1
                } else {
                    7
                };
                int_prop(state, "age").is_some_and(|age| age < max)
            }
            Target::Stem => int_prop(state, "age") != Some(7),
            Target::SweetBerry => int_prop(state, "age").is_some_and(|age| age < 3),
            Target::Cocoa => int_prop(state, "age").is_some_and(|age| age < 2),
            Target::Pitcher => {
                let lower = if blocks::properties(state).any(|p| p == ("half", "upper")) {
                    offset(pos, 0, -1, 0)
                } else {
                    pos
                };
                self.block_at(lower).is_some_and(|l| {
                    int_prop(l, "age").is_some_and(|age| {
                        age < 4
                            && composter_blocks::BlockView::raw_brightness(self, lower) >= 8
                            && (age + 1 < 3
                                || self.block_at(offset(lower, 0, 1, 0)).is_some_and(|s| {
                                    s.is_air() || blocks::name(s) == Some("minecraft:pitcher_crop")
                                }))
                    })
                })
            }
            Target::Sapling => {
                let grower = blocks::name(state).and_then(super::trees::grower_of);
                grower.is_some_and(|g| self.tree_can_grow(pos, state, g)) && inside(offset(pos, 0, 4, 0))
            }
            Target::Propagule => {
                !flag_prop(state, "hanging") || int_prop(state, "age").is_some_and(|age| age < 4)
            }
            Target::Azalea => {
                inside(offset(pos, 0, 6, 0))
                    && self.block_at(up).and_then(blocks::fluid).is_none()
            }
            Target::MangroveLeaves => air_at(offset(pos, 0, -1, 0)),
            Target::Mushroom => inside(offset(pos, 0, 7, 0)),
            Target::Fungus => {
                let required = if blocks::name(state) == Some("minecraft:warped_fungus") {
                    "minecraft:warped_nylium"
                } else {
                    "minecraft:crimson_nylium"
                };
                self.block_at(offset(pos, 0, -1, 0)).and_then(blocks::name) == Some(required)
                    && inside(up)
            }
            Target::Nylium | Target::Grass => air_at(up) && inside(up),
            Target::Netherrack => {
                self.block_at(up).is_some_and(|s| !blocks::is_solid_render(s))
                    && (-1..=1).any(|dx| {
                        (-1..=1).any(|dy| {
                            (-1..=1).any(|dz| {
                                self.block_at(offset(pos, dx, dy, dz))
                                    .is_some_and(|s| block_has_tag(s, "nylium"))
                            })
                        })
                    })
            }
            Target::TallGrassPlant => {
                let grown = if blocks::name(state) == Some("minecraft:fern") {
                    "minecraft:large_fern"
                } else {
                    "minecraft:tall_grass"
                };
                blocks::default_state(grown)
                    .is_some_and(|g| composter_blocks::can_survive(self, pos, g))
                    && air_at(up)
                    && inside(up)
            }
            Target::TallFlower | Target::SmallDripleaf | Target::FlowerBed => true,
            Target::Seagrass => self.block_at(up).and_then(blocks::name) == Some("minecraft:water"),
            Target::GrowingHead => {
                let Some(head) = self.head_of(pos, state) else {
                    return false;
                };
                let (growth, _) = head;
                self.head_can_grow_into(state, growth) && inside(growth)
            }
            Target::GrowingBody => {
                let Some((head_pos, head_state)) = self.find_head(pos, state) else {
                    return false;
                };
                self.head_of(head_pos, head_state)
                    .is_some_and(|(growth, _)| self.head_can_grow_into(head_state, growth) && inside(growth))
            }
            Target::CaveVines => !flag_prop(state, "berries"),
            Target::Bamboo => {
                let above_n = self.bamboo_run(pos, 1);
                let below_n = self.bamboo_run(pos, -1);
                let growth = offset(pos, 0, above_n + 1, 0);
                above_n + below_n + 1 < 16
                    && self
                        .block_at(offset(pos, 0, above_n, 0))
                        .is_some_and(|s| int_prop(s, "stage") != Some(1))
                    && inside(growth)
                    && air_at(growth)
            }
            Target::BambooSapling => air_at(up) && inside(up),
            Target::FeaturePatch(_) => air_at(up),
            Target::RootedDirt => air_at(offset(pos, 0, -1, 0)) && inside(offset(pos, 0, -1, 0)),
            Target::SeaPickle => {
                flag_prop(state, "waterlogged")
                    && self
                        .block_at(offset(pos, 0, -1, 0))
                        .is_some_and(|s| block_has_tag(s, "coral_blocks"))
            }
            Target::ShortDryGrass => true,
            Target::TallDryGrass => self.spreadable_neighbour(pos, blocks::default_state("minecraft:short_dry_grass"))
                .is_some(),
            Target::Spreader => self.spreadable_neighbour(pos, Some(state)).is_some(),
            Target::BigDripleaf => self.dripleaf_can_grow_into(up),
            Target::BigDripleafStem => self
                .dripleaf_head(pos)
                .is_some_and(|head| self.dripleaf_can_grow_into(offset(head, 0, 1, 0))),
            Target::HangingMoss => {
                let grow = offset(self.hanging_moss_tip(pos, state), 0, -1, 0);
                air_at(grow) && inside(grow)
            }
            Target::ShelfMushroom => int_prop(state, "age").is_some_and(|age| age < 1),
            Target::MultifaceOrMossyCarpet => composter_blocks::bonemeal(self, pos, &mut |_| 0).is_some(),
        }
    }

    fn bamboo_run(&self, pos: BlockPos, step: i32) -> i32 {
        let mut n = 0;
        while n < 16
            && self.block_at(offset(pos, 0, step * (n + 1), 0)).and_then(blocks::name)
                == Some("minecraft:bamboo")
        {
            n += 1;
        }
        n
    }

    /// The position a head grows into, and its direction.
    fn head_of(&self, pos: BlockPos, state: BlockState) -> Option<(BlockPos, Face)> {
        let direction = match blocks::name(state)? {
            "minecraft:kelp" | "minecraft:twisting_vines" => Face::Up,
            "minecraft:weeping_vines" | "minecraft:cave_vines" => Face::Down,
            _ => return None,
        };
        Some((direction.offset(pos), direction))
    }

    /// `GrowingPlantBodyBlock.getHeadPos`: the head at the end of the body run.
    fn find_head(&self, pos: BlockPos, body: BlockState) -> Option<(BlockPos, BlockState)> {
        let (head_name, direction) = match blocks::name(body)? {
            "minecraft:kelp_plant" => ("minecraft:kelp", Face::Up),
            "minecraft:twisting_vines_plant" => ("minecraft:twisting_vines", Face::Up),
            "minecraft:weeping_vines_plant" => ("minecraft:weeping_vines", Face::Down),
            "minecraft:cave_vines_plant" => ("minecraft:cave_vines", Face::Down),
            _ => return None,
        };
        let mut at = pos;
        for _ in 0..256 {
            at = direction.offset(at);
            let state = self.block_at(at)?;
            match blocks::name(state) {
                Some(name) if name == head_name => return Some((at, state)),
                Some(name) if Some(name) == blocks::name(body) => continue,
                _ => return None,
            }
        }
        None
    }

    /// `BonemealableBlock.getSpreadableNeighbourPos`, over the directions in `order`.
    fn spreadable_neighbour(&self, pos: BlockPos, plant: Option<BlockState>) -> Option<BlockPos> {
        let plant = plant?;
        HORIZONTAL.into_iter().map(|f| f.offset(pos)).find(|&n| {
            self.block_at(n).is_some_and(BlockState::is_air) && composter_blocks::can_survive(self, n, plant)
        })
    }

    /// The success roll of `isBonemealSuccess`.
    fn bonemeal_succeeds(&mut self, state: BlockState) -> bool {
        let roll = self.rng.next_f32();
        match target_of(state) {
            Some(Target::Sapling | Target::Azalea) => roll < 0.45,
            Some(Target::Propagule) => {
                if flag_prop(state, "hanging") {
                    int_prop(state, "age").is_some_and(|age| age < 4)
                } else {
                    roll < 0.45
                }
            }
            Some(Target::Mushroom | Target::Fungus) => roll < 0.4,
            _ => true,
        }
    }

    /// `BonemealableBlock.performBonemeal`.
    fn bonemeal_perform(&mut self, pos: BlockPos, state: BlockState) {
        let Some(target) = target_of(state) else {
            return;
        };
        let up = offset(pos, 0, 1, 0);
        match target {
            Target::Crop | Target::Beetroot => {
                let (max, name) = match blocks::name(state) {
                    Some("minecraft:beetroots") => (3, "minecraft:beetroots"),
                    Some("minecraft:torchflower_crop") => (1, "minecraft:torchflower_crop"),
                    Some(n) => (7, n),
                    None => return,
                };
                let mut gain = 2 + self.rng.below(4) as i32;
                if target == Target::Beetroot {
                    gain /= 3;
                }
                let age = (int_prop(state, "age").unwrap_or(0) + gain).min(max);
                if let Some(next) = blocks::state_from_properties(name, &[("age", &age.to_string())]) {
                    self.grow_block(pos, next);
                }
            }
            Target::Stem => {
                let age = (int_prop(state, "age").unwrap_or(0) + 2 + self.rng.below(4) as i32).min(7);
                if let Some(next) = with_int(state, "age", age)
                    && self.grow_block(pos, next)
                    && age == 7
                {
                    self.random_tick_block(pos, next);
                }
            }
            Target::SweetBerry => {
                let age = (int_prop(state, "age").unwrap_or(0) + 1).min(3);
                if let Some(next) = with_int(state, "age", age) {
                    self.grow_block(pos, next);
                }
            }
            Target::Cocoa => {
                if let Some(next) = with_int(state, "age", int_prop(state, "age").unwrap_or(0) + 1) {
                    self.grow_block(pos, next);
                }
            }
            Target::Pitcher => self.grow_pitcher(pos, state),
            Target::Sapling => {
                self.advance_tree(pos, state, true);
            }
            Target::Propagule => {
                if flag_prop(state, "hanging") && int_prop(state, "age").is_some_and(|age| age < 4) {
                    if let Some(next) = with_int(state, "age", int_prop(state, "age").unwrap_or(0) + 1) {
                        self.put_block(pos, next);
                    }
                } else {
                    self.advance_tree(pos, state, true);
                }
            }
            Target::Azalea => {
                self.grow_azalea(pos, state);
            }
            Target::MangroveLeaves => {
                if let Some(propagule) = blocks::state_from_properties(
                    "minecraft:mangrove_propagule",
                    &[("age", "0"), ("hanging", "true"), ("stage", "0"), ("waterlogged", "false")],
                ) {
                    self.put_block(offset(pos, 0, -1, 0), propagule);
                }
            }
            Target::Mushroom => {
                self.grow_mushroom(pos, state, true);
            }
            Target::Fungus => {
                self.grow_fungus(pos, state);
            }
            Target::Nylium => self.place_bonemeal_feature("nylium_bonemeal", up),
            Target::FeaturePatch(feature) => self.place_bonemeal_feature(feature, up),
            Target::Netherrack => self.bonemeal_netherrack(pos),
            Target::Grass => self.bonemeal_grass(pos, state),
            Target::TallGrassPlant => {
                let grown = if blocks::name(state) == Some("minecraft:fern") {
                    "minecraft:large_fern"
                } else {
                    "minecraft:tall_grass"
                };
                if let Some(lower) = blocks::default_state(grown)
                    && let Some(upper) = with_prop(lower, "half", "upper")
                {
                    self.apply_block_changes(&[(pos, lower), (up, upper)], ContainerFate::Drop);
                }
            }
            Target::TallFlower => {
                if let Some(item) = blocks::name(state).and_then(items::id) {
                    self.spawn_block_drop(up, ItemStack::new(item, 1));
                }
            }
            Target::Seagrass => {
                if let Some(lower) = blocks::default_state("minecraft:tall_seagrass")
                    && let Some(upper) = with_prop(lower, "half", "upper")
                {
                    self.put_block(pos, lower);
                    self.put_block(up, upper);
                }
            }
            Target::GrowingHead => self.bonemeal_growing_head(pos, state),
            Target::GrowingBody => {
                if let Some((head_pos, head)) = self.find_head(pos, state) {
                    self.bonemeal_growing_head(head_pos, head);
                }
            }
            Target::CaveVines => {
                if let Some(next) = with_prop(state, "berries", "true") {
                    self.put_block(pos, next);
                }
            }
            Target::Bamboo => self.bonemeal_bamboo(pos),
            Target::BambooSapling => self.grow_bamboo_sapling(pos),
            Target::RootedDirt => {
                if let Some(roots) = blocks::default_state("minecraft:hanging_roots") {
                    self.apply_block_changes(&[(offset(pos, 0, -1, 0), roots)], ContainerFate::Drop);
                }
            }
            Target::SmallDripleaf => self.bonemeal_small_dripleaf(pos, state),
            Target::BigDripleaf => {
                let facing = facing_of(state);
                self.place_dripleaf("minecraft:big_dripleaf_stem", pos, facing);
                self.place_dripleaf("minecraft:big_dripleaf", offset(pos, 0, 1, 0), facing);
            }
            Target::BigDripleafStem => {
                if let Some(head) = self.dripleaf_head(pos) {
                    let facing = facing_of(state);
                    self.place_dripleaf("minecraft:big_dripleaf_stem", head, facing);
                    self.place_dripleaf("minecraft:big_dripleaf", offset(head, 0, 1, 0), facing);
                }
            }
            Target::HangingMoss => {
                let grow = offset(self.hanging_moss_tip(pos, state), 0, -1, 0);
                if self.block_at(grow).is_some_and(BlockState::is_air)
                    && let Some(tip) = with_prop(state, "tip", "true")
                {
                    self.apply_block_changes(&[(grow, tip)], ContainerFate::Drop);
                }
            }
            Target::MultifaceOrMossyCarpet => {
                // The view borrows the game, so the generator works on a copy that is written back.
                let mut rng = self.rng.clone();
                let changes = composter_blocks::bonemeal(self, pos, &mut |bound| rng.below(bound));
                self.rng = rng;
                if let Some(changes) = changes {
                    self.apply_block_changes(&changes, ContainerFate::Drop);
                }
            }
            Target::ShelfMushroom => {
                if let Some(age) = int_prop(state, "age")
                    && let Some(next) = with_int(state, "age", age + 1)
                {
                    self.put_block(pos, next);
                }
            }
            Target::SeaPickle => self.bonemeal_sea_pickle(pos, state),
            Target::FlowerBed => {
                let amount = int_prop(state, "flower_amount").or_else(|| int_prop(state, "amount")).unwrap_or(4);
                let key = if int_prop(state, "flower_amount").is_some() { "flower_amount" } else { "amount" };
                if amount < 4 {
                    if let Some(next) = with_int(state, key, amount + 1) {
                        self.put_block(pos, next);
                    }
                } else if let Some(item) = blocks::name(state).and_then(items::id) {
                    self.spawn_block_drop(pos, ItemStack::new(item, 1));
                }
            }
            Target::ShortDryGrass => {
                if let Some(tall) = blocks::default_state("minecraft:tall_dry_grass") {
                    self.apply_block_changes(&[(pos, tall)], ContainerFate::Drop);
                }
            }
            Target::TallDryGrass => {
                if let Some(short) = blocks::default_state("minecraft:short_dry_grass")
                    && let Some(at) = self.spreadable_neighbour(pos, Some(short))
                {
                    self.apply_block_changes(&[(at, short)], ContainerFate::Drop);
                }
            }
            Target::Spreader => {
                if let Some(at) = self.spreadable_neighbour(pos, Some(state)) {
                    self.apply_block_changes(&[(at, state)], ContainerFate::Drop);
                }
            }
        }
    }

    /// A configured feature at `pos` through the generator (`Feature.place`), applied as one change set.
    fn place_bonemeal_feature(&mut self, feature: &str, pos: BlockPos) {
        let generator = self.generator.clone();
        let seed = self.rng.next_u64() as i64;
        let request = composter_world::PlaceRequest::Feature {
            id: format!("minecraft:{feature}"),
        };
        let output = {
            let world = super::trees::LiveView::new(&self.chunks);
            generator.place(&request, (pos.x, pos.y, pos.z), seed, &world)
        };
        if let Ok(out) = output {
            let changes: Vec<_> = out
                .blocks
                .iter()
                .map(|&((x, y, z), s)| (BlockPos::new(x, y, z), BlockState(s)))
                .filter(|&(at, s)| self.block_at(at).is_some_and(|old| old != s))
                .collect();
            self.apply_block_changes(&changes, ContainerFate::Discard);
        }
    }

    fn bonemeal_netherrack(&mut self, pos: BlockPos) {
        let (mut blue, mut red) = (false, false);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    match self.block_at(offset(pos, dx, dy, dz)).and_then(blocks::name) {
                        Some("minecraft:warped_nylium") => blue = true,
                        Some("minecraft:crimson_nylium") => red = true,
                        _ => {}
                    }
                }
            }
        }
        let name = match (blue, red) {
            (true, true) => {
                if self.rng.below(2) == 0 {
                    "minecraft:warped_nylium"
                } else {
                    "minecraft:crimson_nylium"
                }
            }
            (true, false) => "minecraft:warped_nylium",
            (false, true) => "minecraft:crimson_nylium",
            _ => return,
        };
        if let Some(nylium) = blocks::default_state(name) {
            self.apply_block_changes(&[(pos, nylium)], ContainerFate::Drop);
        }
    }

    /// `GrassBlock.performBonemeal`: 128 attempts spreading grass, tall grass and flowers.
    fn bonemeal_grass(&mut self, pos: BlockPos, grass_block: BlockState) {
        let above = offset(pos, 0, 1, 0);
        let biome = self.biome_at(above).unwrap_or_default();
        'attempt: for attempt in 0..128 {
            let mut test = above;
            for _ in 0..attempt / 16 {
                let dx = self.rng.below(3) as i32 - 1;
                let dy = (self.rng.below(3) as i32 - 1) * self.rng.below(3) as i32 / 2;
                let dz = self.rng.below(3) as i32 - 1;
                test = offset(test, dx, dy, dz);
                let ground = self.block_at(offset(test, 0, -1, 0));
                let here = self.block_at(test);
                if ground != Some(grass_block)
                    || here.is_some_and(blocks::is_solid_full_cube)
                {
                    continue 'attempt;
                }
            }
            let Some(state) = self.block_at(test) else {
                continue;
            };
            if blocks::name(state) == Some("minecraft:short_grass")
                && self.rng.next_f32() < 0.1
                && self.bonemeal_valid(test, state)
            {
                self.bonemeal_perform(test, state);
            }
            if state.is_air() && test.y >= self.chunks.y_range.0 && test.y < self.chunks.y_range.1 {
                if self.rng.next_f32() < 0.125 {
                    let flowers = flowers_of(&biome);
                    if flowers.is_empty() {
                        continue;
                    }
                    let flower = flowers[self.rng.below(flowers.len() as u32) as usize];
                    if let Some(flower) = blocks::default_state(&format!("minecraft:{flower}"))
                        && composter_blocks::can_survive(self, test, flower)
                    {
                        self.apply_block_changes(&[(test, flower)], ContainerFate::Drop);
                    }
                } else if let Some(grass) = blocks::default_state("minecraft:short_grass")
                    && composter_blocks::can_survive(self, test, grass)
                {
                    self.apply_block_changes(&[(test, grass)], ContainerFate::Drop);
                }
            }
        }
    }

    fn bonemeal_bamboo(&mut self, pos: BlockPos) {
        let above_n = self.bamboo_run(pos, 1);
        let below_n = self.bamboo_run(pos, -1);
        let total = above_n + below_n + 1;
        let count = 1 + self.rng.below(2) as i32;
        for step in 0..count {
            let cur_above = above_n + step;
            let cur_total = total + step;
            let top = offset(pos, 0, cur_above, 0);
            let Some(top_state) = self.block_at(top) else {
                return;
            };
            let growth = offset(top, 0, 1, 0);
            if cur_total >= 16
                || int_prop(top_state, "stage") == Some(1)
                || !self.block_at(growth).is_some_and(BlockState::is_air)
                || growth.y >= self.chunks.y_range.1
            {
                return;
            }
            self.grow_bamboo(top_state, top, cur_total);
        }
    }

    fn bonemeal_small_dripleaf(&mut self, pos: BlockPos, state: BlockState) {
        let lower = if blocks::properties(state).any(|p| p == ("half", "upper")) {
            offset(pos, 0, -1, 0)
        } else {
            pos
        };
        let Some(lower_state) = self.block_at(lower) else {
            return;
        };
        let facing = blocks::properties(lower_state)
            .find(|(k, _)| *k == "facing")
            .map_or("north", |(_, v)| v);
        // `BigDripleafBlock.placeWithRandomHeight`: up to 2 to 5 blocks, the last one the leaf.
        let desired = 2 + self.rng.below(4) as i32;
        let mut height = 0;
        while height < desired && self.dripleaf_can_grow_into(offset(lower, 0, height, 0)) {
            height += 1;
        }
        for n in 0..height {
            let kind = if n == height - 1 { "minecraft:big_dripleaf" } else { "minecraft:big_dripleaf_stem" };
            self.place_dripleaf(kind, offset(lower, 0, n, 0), facing);
        }
    }

    /// `BigDripleafBlock.canGrowInto`: air, water or a small dripleaf inside the world.
    fn dripleaf_can_grow_into(&self, pos: BlockPos) -> bool {
        pos.y >= self.chunks.y_range.0
            && pos.y < self.chunks.y_range.1
            && self.block_at(pos).is_some_and(|s| {
                s.is_air()
                    || matches!(
                        blocks::name(s),
                        Some("minecraft:water" | "minecraft:small_dripleaf")
                    )
            })
    }

    /// `BigDripleafBlock.place` / `BigDripleafStemBlock.place`: keeps the water of the old block.
    fn place_dripleaf(&mut self, name: &str, pos: BlockPos, facing: &str) {
        let water = self.block_at(pos).and_then(blocks::fluid).is_some_and(|f| {
            f.kind == blocks::FluidKind::Water && f.is_source
        });
        let Some(state) = blocks::state_from_properties(
            name,
            &[("facing", facing), ("waterlogged", if water { "true" } else { "false" })],
        ) else {
            return;
        };
        self.apply_block_changes(&[(pos, state)], ContainerFate::Drop);
    }

    /// `BlockUtil.getTopConnectedBlock` for stems: the leaf at the top of the stem run.
    fn dripleaf_head(&self, pos: BlockPos) -> Option<BlockPos> {
        let mut at = pos;
        while self.block_at(at).and_then(blocks::name) == Some("minecraft:big_dripleaf_stem") {
            at = offset(at, 0, 1, 0);
        }
        (self.block_at(at).and_then(blocks::name) == Some("minecraft:big_dripleaf")).then_some(at)
    }

    /// `HangingMossBlock.getTip`: the lowest block of the run.
    fn hanging_moss_tip(&self, pos: BlockPos, state: BlockState) -> BlockPos {
        let mut at = pos;
        while self.block_at(offset(at, 0, -1, 0)).and_then(blocks::name) == blocks::name(state) {
            at = offset(at, 0, -1, 0);
        }
        at
    }

    fn bonemeal_sea_pickle(&mut self, pos: BlockPos, state: BlockState) {
        let mut span = 1;
        let mut offset_z = 0;
        for (count, x) in (0..5).enumerate() {
            for z in 0..span {
                let end_y = pos.y + 1;
                for y in (end_y - 2)..end_y {
                    let at = BlockPos::new(pos.x - 2 + x, y, pos.z - offset_z + z);
                    if at != pos
                        && self.rng.below(6) == 0
                        && self.block_at(at).and_then(blocks::name) == Some("minecraft:water")
                        && self
                            .block_at(offset(at, 0, -1, 0))
                            .is_some_and(|s| block_has_tag(s, "coral_blocks"))
                        && let Some(pickle) = blocks::state_from_properties(
                            "minecraft:sea_pickle",
                            &[("pickles", &(self.rng.below(4) + 1).to_string()), ("waterlogged", "true")],
                        )
                    {
                        self.apply_block_changes(&[(at, pickle)], ContainerFate::Drop);
                    }
                }
            }
            if count < 2 {
                span += 2;
                offset_z += 1;
            } else {
                span -= 2;
                offset_z -= 1;
            }
        }
        if let Some(next) = with_int(state, "pickles", 4) {
            self.put_block(pos, next);
        }
    }

    /// `BoneMealItem.growCrop`: true when `state` at `pos` is a valid target (the roll may still fail).
    pub(in crate::game) fn bonemeal_block(&mut self, pos: BlockPos, bonemeal_by: Option<uuid::Uuid>) -> bool {
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        if !self.bonemeal_valid(pos, state) {
            return false;
        }
        if self.bonemeal_succeeds(state) {
            self.bonemeal_perform_announced(pos, state, bonemeal_by);
        }
        true
    }

    /// Performs the growth unless a plugin cancels `BlockFertilizeEvent`.
    fn bonemeal_perform_announced(&mut self, pos: BlockPos, state: BlockState, by: Option<uuid::Uuid>) {
        if self.listening() {
            let mut nums = vec![f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)];
            let strs = by.map(|u| u.to_string()).into_iter().collect();
            if self.occur("block_fertilize", strs, &mut nums) {
                return;
            }
        }
        self.bonemeal_perform(pos, state);
    }

    /// `BoneMealItem.growWaterPlant`: bone meal on a sturdy face under still water grows sea grass
    /// (and corals in warm oceans).
    fn bonemeal_water_plant(&mut self, pos: BlockPos, face: Face) -> bool {
        let is_water = |g: &Game, p: BlockPos| {
            g.block_at(p).is_some_and(|s| {
                blocks::name(s) == Some("minecraft:water") && blocks::fluid(s).is_some_and(|f| f.amount == 8)
            })
        };
        if !is_water(self, pos) {
            return false;
        }
        let Some(seagrass) = blocks::default_state("minecraft:seagrass") else {
            return false;
        };
        let warm = self
            .biome_at(pos)
            .is_some_and(|b| b.contains("warm_ocean") || b == "minecraft:lukewarm_ocean" || b == "minecraft:deep_lukewarm_ocean");
        'try_: for j in 0..128 {
            let mut test = pos;
            for _ in 0..j / 16 {
                let dx = self.rng.below(3) as i32 - 1;
                let dy = (self.rng.below(3) as i32 - 1) * self.rng.below(3) as i32 / 2;
                let dz = self.rng.below(3) as i32 - 1;
                test = offset(test, dx, dy, dz);
                if self.block_at(test).is_some_and(blocks::is_solid_full_cube) {
                    continue 'try_;
                }
            }
            let mut grow = seagrass;
            if warm && self.rng.below(4) == 0 {
                let corals = [
                    "minecraft:tube_coral", "minecraft:brain_coral", "minecraft:bubble_coral",
                    "minecraft:fire_coral", "minecraft:horn_coral", "minecraft:tube_coral_fan",
                    "minecraft:brain_coral_fan", "minecraft:bubble_coral_fan", "minecraft:fire_coral_fan",
                    "minecraft:horn_coral_fan", "minecraft:sea_pickle",
                ];
                let pick = corals[self.rng.below(corals.len() as u32) as usize];
                grow = blocks::state_from_properties(pick, &[("waterlogged", "true")]).unwrap_or(grow);
            }
            let _ = face;
            if composter_blocks::can_survive(self, test, grow) {
                let here = self.block_at(test);
                if is_water(self, test) {
                    self.apply_block_changes(&[(test, grow)], ContainerFate::Drop);
                } else if here.and_then(blocks::name) == Some("minecraft:seagrass")
                    && self.rng.below(10) == 0
                    && let Some(h) = here
                    && self.bonemeal_valid(test, h)
                {
                    self.bonemeal_perform(test, h);
                }
            }
        }
        true
    }

    /// The bone meal item in the hand of player `i` clicked on `pos`. True when the click was used.
    pub(in crate::game) fn use_bone_meal(&mut self, i: usize, hand: Hand, pos: BlockPos, face: Face) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(item) = self.players[i].inventory[slot].as_ref().map(|s| s.item) else {
            return false;
        };
        if items::name(item) != Some("minecraft:bone_meal") {
            return false;
        }
        let uuid = self.players[i].profile.uuid;
        if self.bonemeal_block(pos, Some(uuid)) {
            self.consume_hand_item(i, hand);
            self.send_level_event(1505, pos, 15);
            return true;
        }
        let sturdy = self.block_at(pos).is_some_and(|s| composter_blocks::is_face_sturdy(s, face));
        let target = face.offset(pos);
        if sturdy && self.bonemeal_water_plant(target, face) {
            self.consume_hand_item(i, hand);
            self.send_level_event(1505, target, 15);
            return true;
        }
        false
    }

    /// A dispenser's bone meal (`DispenseItemBehavior` for `BONE_MEAL`): grows the block in front.
    pub(in crate::game) fn dispense_bone_meal(&mut self, front: BlockPos, face: Face) -> bool {
        if self.bonemeal_block(front, None) {
            self.send_level_event(1505, front, 15);
            return true;
        }
        if self.block_at(front).and_then(blocks::name) == Some("minecraft:water") && self.bonemeal_water_plant(front, face) {
            self.send_level_event(1505, front, 15);
            return true;
        }
        false
    }
}

fn facing_of(state: BlockState) -> &'static str {
    blocks::properties(state).find(|(k, _)| *k == "facing").map_or("north", |(_, v)| v)
}
