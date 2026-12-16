//! Final (not worldgen) 26.3 heightmaps. The in-memory motion and surface
//! caches are not interchangeable with the four predicates in the file.
use super::{HeightRange, ceil_log2, pack};
use composter_data::{blocks, tags};
use composter_nbt::{Compound, Tag};
use composter_world::BlockState;

const MAPS: [&str; 4] = [
    "WORLD_SURFACE",
    "OCEAN_FLOOR",
    "MOTION_BLOCKING",
    "MOTION_BLOCKING_NO_LEAVES",
];

// Classify once per live palette entry. These are block tags, not collision shapes.
// A waterlogged leaf, for example, still contributes to the no-leaves map.
fn matches(state: BlockState) -> [bool; 4] {
    if state.is_air() || blocks::block_id(state).is_none() {
        // block_state_tag serializes an unknown in-memory state as air.
        return [false; 4];
    }
    let floor = tags::block_has_tag(state, "minecraft:blocks_motion_in_heightmap");
    let fluid = blocks::fluid(state).is_some();
    [
        true,
        floor,
        floor || fluid,
        fluid || tags::block_has_tag(state, "minecraft:blocks_motion_in_heightmap_no_leaves"),
    ]
}

pub(super) struct Heightmaps([[usize; 256]; 4]);

impl Heightmaps {
    pub(super) fn new() -> Self {
        Self([[0; 256]; 4])
    }

    /// Sections are saved bottom-up, after dimension clipping and piston substitution.
    /// The first hit scanning down from this section's top supersedes any lower hit.
    pub(super) fn section(&mut self, states: &[&BlockState], ids: &[usize], base: usize) {
        let masks: Vec<_> = states.iter().map(|&&s| matches(s)).collect();
        if masks.len() == 1 {
            for (heights, hit) in self.0.iter_mut().zip(masks[0]) {
                if hit {
                    heights.fill(base + 16);
                }
            }
            return;
        }
        for column in 0..256 {
            let mut missing = 4;
            for y in (0..16).rev() {
                let hits = masks[ids[y * 256 + column]];
                for (heights, hit) in self.0.iter_mut().zip(hits) {
                    if hit && heights[column] <= base {
                        heights[column] = base + y + 1;
                        missing -= 1;
                    }
                }
                if missing == 0 {
                    break;
                }
            }
        }
    }

    pub(super) fn finish(self, range: HeightRange) -> Compound {
        let bits = ceil_log2(range.height as usize + 1);
        let mut maps = Compound::new();
        for (key, heights) in MAPS.into_iter().zip(&self.0) {
            maps.insert(key, Tag::LongArray(pack(heights, bits)));
        }
        maps
    }
}
