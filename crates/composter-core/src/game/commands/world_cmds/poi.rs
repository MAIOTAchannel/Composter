//! /locate poi on the loaded chunk cache. Filter palettes before visiting
//! individual blocks; never generate terrain or synchronously load a region.
use super::{BlockPos, ChunkCache};
use crate::game::trading::Profession;
use composter_data::blocks;
use composter_world::{BlockState, ChunkPos};

const RADIUS: i32 = 256;

fn job(name: &str) -> bool {
    Profession::from_name(name).is_some_and(|p| !p.job_site_blocks().is_empty())
}

pub(super) fn known(spec: &str) -> bool {
    if let Some(tag) = spec.strip_prefix("#minecraft:") {
        return matches!(tag, "village" | "acquirable_job_site" | "bee_home");
    }
    let Some(name) = spec.strip_prefix("minecraft:") else {
        return false;
    };
    job(name)
        || matches!(
            name,
            "meeting"
                | "home"
                | "beehive"
                | "bee_nest"
                | "nether_portal"
                | "lodestone"
                | "lightning_rod"
                | "test_instance"
        )
}

fn poi_type(state: BlockState) -> Option<&'static str> {
    let block = blocks::name(state)?;
    let kind = match block.strip_prefix("minecraft:")? {
        "bell" => "meeting",
        "beehive" => "beehive",
        "bee_nest" => "bee_nest",
        "nether_portal" => "nether_portal",
        "lodestone" => "lodestone",
        "test_instance_block" => "test_instance",
        name if name.ends_with("lightning_rod") => "lightning_rod",
        name if name.ends_with("_bed")
            && blocks::properties(state).any(|(k, v)| k == "part" && v == "head") =>
        {
            "home"
        }
        _ => Profession::for_job_site(block)?.name(),
    };
    Some(kind)
}

fn matches(spec: &str, kind: &str) -> bool {
    match spec {
        "#minecraft:acquirable_job_site" => job(kind),
        "#minecraft:village" => matches!(kind, "meeting" | "home") || job(kind),
        "#minecraft:bee_home" => matches!(kind, "beehive" | "bee_nest"),
        _ => spec.strip_prefix("minecraft:") == Some(kind),
    }
}

/// PoiManager uses a sphere and ranks by 3D distance. The displayed
/// coordinates and command result, on the other hand, ignore Y.
pub(super) fn nearest(
    cache: &ChunkCache,
    origin: BlockPos,
    spec: &str,
) -> Option<(BlockPos, &'static str)> {
    let mut best = None;
    let mut limit = RADIUS * RADIUS;
    let center = origin.chunk();
    for cx in center.x - 16..=center.x + 16 {
        for cz in center.z - 16..=center.z + 16 {
            let Some(chunk) = cache.get(ChunkPos { x: cx, z: cz }) else {
                continue;
            };
            for (i, section) in chunk.sections.iter().enumerate() {
                let bottom = chunk.min_y() + i as i32 * 16;
                if section.is_empty()
                    || bottom > origin.y.saturating_add(RADIUS)
                    || bottom + 15 < origin.y.saturating_sub(RADIUS)
                {
                    continue;
                }
                let palette = section.blocks.palette();
                if !palette
                    .iter()
                    .any(|&s| poi_type(s).is_some_and(|kind| matches(spec, kind)))
                {
                    continue;
                }
                let wanted: Vec<_> = palette
                    .iter()
                    .map(|&s| poi_type(s).filter(|&kind| matches(spec, kind)))
                    .collect();
                for (index, value) in section.blocks.palette_indices().enumerate() {
                    let Some(kind) = wanted[value] else {
                        continue;
                    };
                    let pos = BlockPos::new(
                        cx * 16 + (index as i32 & 15),
                        bottom + (index as i32 >> 8),
                        cz * 16 + ((index as i32 >> 4) & 15),
                    );
                    let d = (pos.x - origin.x).pow(2)
                        + (pos.y - origin.y).pow(2)
                        + (pos.z - origin.z).pow(2);
                    if d < limit || (d == limit && best.is_none()) {
                        best = Some((pos, kind));
                        limit = d;
                    }
                }
            }
        }
    }
    best
}
