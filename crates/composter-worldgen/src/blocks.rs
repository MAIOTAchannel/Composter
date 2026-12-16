//! The block states the generator places, resolved once from `composter-data`.

use composter_data::blocks::{default_state, state_from_properties};
use composter_world::BlockState;

fn d(name: &str) -> BlockState {
    default_state(&format!("minecraft:{name}")).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn p(name: &str, props: &[(&str, &str)]) -> BlockState {
    state_from_properties(&format!("minecraft:{name}"), props)
        .unwrap_or_else(|| panic!("unknown block state {name} {props:?}"))
}

/// One kind of tree: its log and leaves for every `distance` 1..=7.
pub(crate) struct TreeBlocks {
    pub log: BlockState,
    pub leaves: [BlockState; 8],
}

impl TreeBlocks {
    fn new(wood: &str) -> Self {
        let leaves = std::array::from_fn(|i| {
            let dist = i.clamp(1, 7).to_string();
            p(
                &format!("{wood}_leaves"),
                &[
                    ("distance", &dist),
                    ("persistent", "false"),
                    ("waterlogged", "false"),
                ],
            )
        });
        Self {
            log: p(&format!("{wood}_log"), &[("axis", "y")]),
            leaves,
        }
    }
}

pub(crate) struct OrePair {
    pub stone: BlockState,
    pub deepslate: BlockState,
}

pub(crate) struct Blocks {
    pub stone: BlockState,
    pub deepslate: BlockState,
    pub bedrock: BlockState,
    pub dirt: BlockState,
    pub grass: BlockState,
    pub grass_snowy: BlockState,
    pub podzol: BlockState,
    pub sand: BlockState,
    pub sandstone: BlockState,
    pub gravel: BlockState,
    pub clay: BlockState,
    pub water: BlockState,
    pub lava: BlockState,
    pub ice: BlockState,
    pub packed_ice: BlockState,
    pub snow_block: BlockState,
    pub snow_layer: BlockState,
    pub granite: BlockState,
    pub diorite: BlockState,
    pub andesite: BlockState,
    pub tuff: BlockState,
    pub coal: OrePair,
    pub iron: OrePair,
    pub copper: OrePair,
    pub gold: OrePair,
    pub redstone: OrePair,
    pub lapis: OrePair,
    pub diamond: OrePair,
    pub emerald: OrePair,
    pub oak: TreeBlocks,
    pub birch: TreeBlocks,
    pub spruce: TreeBlocks,
    pub short_grass: BlockState,
    pub fern: BlockState,
    pub dead_bush: BlockState,
    pub flowers: [BlockState; 5],
    pub pumpkin: BlockState,
    pub cactus: BlockState,
    pub sugar_cane: BlockState,
}

impl Blocks {
    pub(crate) fn new() -> Self {
        let ore = |n: &str| OrePair {
            stone: d(&format!("{n}_ore")),
            deepslate: d(&format!("deepslate_{n}_ore")),
        };
        Self {
            stone: d("stone"),
            deepslate: p("deepslate", &[("axis", "y")]),
            bedrock: d("bedrock"),
            dirt: d("dirt"),
            grass: p("grass_block", &[("snowy", "false")]),
            grass_snowy: p("grass_block", &[("snowy", "true")]),
            podzol: p("podzol", &[("snowy", "false")]),
            sand: d("sand"),
            sandstone: d("sandstone"),
            gravel: d("gravel"),
            clay: d("clay"),
            water: p("water", &[("level", "0")]),
            lava: p("lava", &[("level", "0")]),
            ice: d("ice"),
            packed_ice: d("packed_ice"),
            snow_block: d("snow_block"),
            snow_layer: p("snow", &[("layers", "1")]),
            granite: d("granite"),
            diorite: d("diorite"),
            andesite: d("andesite"),
            tuff: d("tuff"),
            coal: ore("coal"),
            iron: ore("iron"),
            copper: ore("copper"),
            gold: ore("gold"),
            redstone: ore("redstone"),
            lapis: ore("lapis"),
            diamond: ore("diamond"),
            emerald: ore("emerald"),
            oak: TreeBlocks::new("oak"),
            birch: TreeBlocks::new("birch"),
            spruce: TreeBlocks::new("spruce"),
            short_grass: d("short_grass"),
            fern: d("fern"),
            dead_bush: d("dead_bush"),
            flowers: [
                d("dandelion"),
                d("poppy"),
                d("azure_bluet"),
                d("oxeye_daisy"),
                d("cornflower"),
            ],
            pumpkin: d("pumpkin"),
            cactus: d("cactus"),
            sugar_cane: d("sugar_cane"),
        }
    }

    /// Blocks a tree trunk may replace (air, leaves and loose surface decoration).
    pub(crate) fn is_tree_replaceable(&self, s: BlockState) -> bool {
        s.is_air()
            || s == self.snow_layer
            || s == self.short_grass
            || s == self.fern
            || s == self.dead_bush
            || s == self.pumpkin
            || self.flowers.contains(&s)
            || [&self.oak, &self.birch, &self.spruce]
                .iter()
                .any(|t| t.leaves.contains(&s))
    }
}
