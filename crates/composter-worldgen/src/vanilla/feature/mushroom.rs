//! `HugeRedMushroomFeature` and `HugeBrownMushroomFeature` (`AbstractHugeMushroomFeature`).

use serde_json::Value;

use super::bu::*;
use super::{DecoRandom, Pos, Pred, Region, Tags};
use crate::vanilla::random::RandomSource;
use crate::vanilla::settings::block_state;

pub struct HugeMushroom {
    red: bool,
    cap: u16,
    stem: u16,
    foliage_radius: i32,
    can_place_on: Pred,
}

impl HugeMushroom {
    pub fn parse(red: bool, v: &Value, tags: &Tags) -> Option<HugeMushroom> {
        Some(HugeMushroom {
            red,
            cap: block_state(&v["cap_provider"]),
            stem: block_state(&v["stem_provider"]),
            foliage_radius: v.get("foliage_radius").and_then(Value::as_i64).unwrap_or(2) as i32,
            can_place_on: Pred::parse(&v["can_place_on"], tags)?,
        })
    }

    fn tree_radius_for_height(&self, tree_height: i32, yo: i32) -> i32 {
        if self.red {
            if (yo < tree_height && yo >= tree_height - 3) || yo == tree_height { self.foliage_radius } else { 0 }
        } else if yo <= 3 {
            0
        } else {
            self.foliage_radius
        }
    }

    fn place_mushroom_block(r: &mut Region, p: Pos, s: u16) {
        let cur = r.get(p.0, p.1, p.2);
        if is_air(cur) || is_tag(cur, "minecraft:replaceable_by_mushrooms") {
            r.set(p.0, p.1, p.2, s);
        }
    }

    pub fn place(&self, r: &mut Region, random: &mut DecoRandom, origin: Pos) -> bool {
        let mut tree_height = random.next_int_bound(3) + 4;
        if random.next_int_bound(12) == 0 {
            tree_height *= 2;
        }
        // isValidPosition
        let y = origin.1;
        if !(y > r.min_y && y + tree_height < r.min_y + r.height - 1) {
            return false;
        }
        if !self.can_place_on.test(r, (origin.0, origin.1 - 1, origin.2)) {
            return false;
        }
        for dy in 0..=tree_height {
            // Vanilla passes `treeHeight = -1` here, so the red cap radius is always 0 (only
            // the stem column is checked); the brown one depends on `yo` alone.
            let radius = self.tree_radius_for_height(-1, dy);
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let s = r.get(origin.0 + dx, origin.1 + dy, origin.2 + dz);
                    if !is_air(s) && !is_tag(s, "minecraft:leaves") {
                        return false;
                    }
                }
            }
        }
        // makeCap
        let fr = self.foliage_radius;
        if self.red {
            for dy in tree_height - 3..=tree_height {
                let radius = if dy < tree_height { fr } else { fr - 1 };
                let center = fr - 2;
                for dx in -radius..=radius {
                    for dz in -radius..=radius {
                        let x_edge = dx == -radius || dx == radius;
                        let z_edge = dz == -radius || dz == radius;
                        if dy >= tree_height || x_edge != z_edge {
                            let mut s = self.cap;
                            if has_prop(s, "west") && has_prop(s, "up") {
                                s = with_bool(s, "up", dy >= tree_height - 1);
                                s = with_bool(s, "west", dx < -center);
                                s = with_bool(s, "east", dx > center);
                                s = with_bool(s, "north", dz < -center);
                                s = with_bool(s, "south", dz > center);
                            }
                            Self::place_mushroom_block(r, (origin.0 + dx, origin.1 + dy, origin.2 + dz), s);
                        }
                    }
                }
            }
        } else {
            for dx in -fr..=fr {
                for dz in -fr..=fr {
                    let (min_x, max_x, min_z, max_z) = (dx == -fr, dx == fr, dz == -fr, dz == fr);
                    let x_edge = min_x || max_x;
                    let z_edge = min_z || max_z;
                    if !x_edge || !z_edge {
                        let west = min_x || (z_edge && dx == 1 - fr);
                        let east = max_x || (z_edge && dx == fr - 1);
                        let north = min_z || (x_edge && dz == 1 - fr);
                        let south = max_z || (x_edge && dz == fr - 1);
                        let mut s = self.cap;
                        if has_prop(s, "west") {
                            s = with_bool(s, "west", west);
                            s = with_bool(s, "east", east);
                            s = with_bool(s, "north", north);
                            s = with_bool(s, "south", south);
                        }
                        Self::place_mushroom_block(r, (origin.0 + dx, origin.1 + tree_height, origin.2 + dz), s);
                    }
                }
            }
        }
        // placeTrunk
        for dy in 0..tree_height {
            Self::place_mushroom_block(r, (origin.0, origin.1 + dy, origin.2), self.stem);
        }
        true
    }
}
