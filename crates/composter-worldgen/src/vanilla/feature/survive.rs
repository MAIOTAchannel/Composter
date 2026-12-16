//! `BlockState.canSurvive` for the blocks that features place.

use composter_data::blocks as bd;

use super::Region;
use super::bu::*;

fn is_class(s: S, class: &str) -> bool {
    bd::block_is_a(block(s), class)
}

/// `VegetationBlock.mayPlaceOn` and its overrides, by block class.
fn may_place_on(r: &Region, s: S, below: S, below_pos: Pos) -> bool {
    let n = name(s);
    if is_class(s, "SeagrassBlock") || is_class(s, "TallSeagrassBlock") {
        return face_sturdy(below, Dir::Up) && !is_tag(below, "minecraft:cannot_support_seagrass");
    }
    if is_class(s, "LilyPadBlock") {
        let fluid = r.get(below_pos.0, below_pos.1, below_pos.2);
        let above = r.get(below_pos.0, below_pos.1 + 1, below_pos.2);
        return (water_source(fluid) || is_tag(below, "minecraft:supports_lily_pad"))
            && !has_fluid(above);
    }
    if is_class(s, "SeaPickleBlock") {
        return face_sturdy(below, Dir::Up)
            || !bd::collision_boxes(composter_world::BlockState(below as u32)).is_empty();
    }
    if is_class(s, "MushroomBlock") {
        return bd::is_solid_render(composter_world::BlockState(below as u32));
    }
    if is_class(s, "AzaleaBlock") {
        return is_tag(below, "minecraft:supports_azalea");
    }
    if is_class(s, "DryVegetationBlock") {
        return is_tag(below, "minecraft:supports_dry_vegetation");
    }
    if is_class(s, "SmallDripleafBlock") {
        return is_tag(below, "minecraft:supports_small_dripleaf")
            || (water_source(r.get(below_pos.0, below_pos.1 + 1, below_pos.2))
                && is_tag(below, "minecraft:supports_vegetation"));
    }
    if is_class(s, "WitherRoseBlock") {
        return is_tag(below, "minecraft:supports_vegetation")
            || is(below, "minecraft:netherrack")
            || is(below, "minecraft:soul_soil");
    }
    // `NetherRootsBlock` / `NetherFungusBlock`: the per-block support tag.
    match n {
        "minecraft:crimson_roots" => return is_tag(below, "minecraft:supports_crimson_roots"),
        "minecraft:warped_roots" => return is_tag(below, "minecraft:supports_warped_roots"),
        "minecraft:crimson_fungus" => return is_tag(below, "minecraft:supports_crimson_fungus"),
        "minecraft:warped_fungus" => return is_tag(below, "minecraft:supports_warped_fungus"),
        _ => {}
    }
    if is_class(s, "NetherSproutsBlock") {
        return is_tag(below, "minecraft:supports_nether_sprouts");
    }
    if is_class(s, "CactusFlowerBlock") {
        return is_tag(below, "minecraft:support_override_cactus_flower") || face_sturdy(below, Dir::Up);
    }
    let _ = n;
    is_tag(below, "minecraft:supports_vegetation")
}

pub fn can_survive(r: &Region, s: S, p: Pos) -> bool {
    let n = name(s);
    let below_pos = (p.0, p.1 - 1, p.2);
    let below = r.get(below_pos.0, below_pos.1, below_pos.2);
    if n == "minecraft:mangrove_propagule" {
        return if prop(s, "hanging") == Some("true") {
            let a = r.get(p.0, p.1 + 1, p.2);
            is_tag(a, "minecraft:supports_hanging_mangrove_propagule")
        } else {
            is_tag(below, "minecraft:supports_mangrove_propagule")
        };
    }
    if is_class(s, "BaseCoralWallFanBlock") {
        // `facing` is the horizontal direction the fan points to; it hangs on the opposite block.
        let facing = prop(s, "facing")
            .and_then(Dir::from_name)
            .unwrap_or(Dir::North);
        let q = offset(p, facing.opposite());
        return face_sturdy(r.get(q.0, q.1, q.2), facing);
    }
    if is_class(s, "BaseCoralPlantTypeBlock") {
        return face_sturdy(below, Dir::Up);
    }
    // DoublePlantBlock
    if is_class(s, "DoublePlantBlock") {
        if prop(s, "half") == Some("upper") {
            return block(below) == block(s) && prop(below, "half") == Some("lower");
        }
        if is_class(s, "TallSeagrassBlock") {
            let here = r.get(p.0, p.1, p.2);
            return may_place_on(r, s, below, below_pos) && water_source(here);
        }
        return may_place_on(r, s, below, below_pos);
    }
    if is_class(s, "MushroomBlock") {
        // Light is not available during decoration (raw brightness 0 < 13).
        return is_tag(below, "minecraft:overrides_mushroom_light_requirement")
            || may_place_on(r, s, below, below_pos);
    }
    if is_class(s, "SugarCaneBlock") {
        if block(below) == block(s) {
            return true;
        }
        if is_tag(below, "minecraft:supports_sugar_cane") {
            for d in Dir::HORIZONTAL {
                let q = offset(below_pos, d);
                let st = r.get(q.0, q.1, q.2);
                if (fluid_water(st) || is_tag(st, "minecraft:supports_sugar_cane_adjacently"))
                    || (bd::fluid(composter_world::BlockState(st as u32))
                        .is_some_and(|f| f.kind == bd::FluidKind::Water))
                {
                    return true;
                }
            }
        }
        return false;
    }
    if is_class(s, "CactusBlock") {
        for d in Dir::HORIZONTAL {
            let q = offset(p, d);
            let st = r.get(q.0, q.1, q.2);
            if solid(st) || fluid_lava(st) {
                return false;
            }
        }
        let above = r.get(p.0, p.1 + 1, p.2);
        let liquid = has_fluid(above)
            && bd::block_default_state(block(above)).is_some()
            && is_liquid_block(above);
        return (block(below) == block(s) || is_tag(below, "minecraft:supports_cactus")) && !liquid;
    }
    if is_class(s, "GrowingPlantBodyBlock") || is_class(s, "GrowingPlantHeadBlock") {
        let (grow_dir, head, body, ok_attach): (Dir, &str, &str, fn(S) -> bool) = match n {
            "minecraft:kelp" | "minecraft:kelp_plant" => (Dir::Up, "minecraft:kelp", "minecraft:kelp_plant", |s| {
                !is_tag(s, "minecraft:cannot_support_kelp")
            }),
            "minecraft:cave_vines" | "minecraft:cave_vines_plant" => {
                (Dir::Down, "minecraft:cave_vines", "minecraft:cave_vines_plant", |_| true)
            }
            "minecraft:weeping_vines" | "minecraft:weeping_vines_plant" => {
                (Dir::Down, "minecraft:weeping_vines", "minecraft:weeping_vines_plant", |_| true)
            }
            "minecraft:twisting_vines" | "minecraft:twisting_vines_plant" => (
                Dir::Up,
                "minecraft:twisting_vines",
                "minecraft:twisting_vines_plant",
                |_| true,
            ),
            _ => return true,
        };
        let attached_pos = offset(p, grow_dir.opposite());
        let attached = r.get(attached_pos.0, attached_pos.1, attached_pos.2);
        if !ok_attach(attached) {
            return false;
        }
        return is(attached, head) || is(attached, body) || face_sturdy(attached, grow_dir);
    }
    if is_class(s, "MossyCarpetBlock") {
        return if prop(s, "bottom") == Some("true") {
            !is_air(below)
        } else {
            block(below) == block(s) && prop(below, "bottom") == Some("true")
        };
    }
    if is_class(s, "LeafLitterBlock") {
        return face_sturdy(below, Dir::Up);
    }
    if is_class(s, "FlowerBedBlock") {
        // No `mayPlaceOn` override: `VegetationBlock`'s tag only.
        return is_tag(below, "minecraft:supports_vegetation");
    }
    if is_class(s, "SnowLayerBlock") {
        if is_tag(below, "minecraft:cannot_support_snow_layer") {
            return false;
        }
        return is_tag(below, "minecraft:support_override_snow_layer")
            || collision_face_full(below, Dir::Up)
            || (is(below, "minecraft:snow") && int_prop(below, "layers") == Some(8));
    }
    if is_class(s, "BambooStalkBlock") || is_class(s, "BambooSaplingBlock") {
        return is_tag(below, "minecraft:supports_bamboo");
    }
    if is_class(s, "SweetBerryBushBlock")
        || is_class(s, "BushBlock")
        || is_class(s, "VegetationBlock")
    {
        return may_place_on(r, s, below, below_pos);
    }
    if is_class(s, "SporeBlossomBlock") {
        let a = r.get(p.0, p.1 + 1, p.2);
        return face_sturdy(a, Dir::Down) && !has_fluid(a);
    }
    if is_class(s, "HangingRootsBlock") {
        let a = r.get(p.0, p.1 + 1, p.2);
        return face_sturdy(a, Dir::Down);
    }
    if is_class(s, "BigDripleafBlock") {
        let below_s = below;
        return is(below_s, "minecraft:big_dripleaf_stem")
            || is(below_s, "minecraft:big_dripleaf")
            || is_tag(below_s, "minecraft:supports_big_dripleaf");
    }
    if n == "minecraft:pumpkin" || n == "minecraft:melon" {
        return true;
    }
    true
}

/// A liquid block (`BlockState.liquid()`): water or lava itself.
fn is_liquid_block(s: S) -> bool {
    matches!(name(s), "minecraft:water" | "minecraft:lava")
}
