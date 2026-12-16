//! Template based pieces: igloo, shipwreck, ocean ruins and ruined portals (creation and
//! `postProcess`).

use composter_data::blocks as bd;
use composter_nbt::{Compound, Tag};
use composter_world::BlockState;

use super::bbox::BoundingBox;
use super::place::{self, Liquid, PlaceSettings, Proc, Rule, RuleTest, BeModifier, PosTest};
use super::start::{Heights, Piece, PieceData, PortalProps, TKind, TemplatePiece, VPlacement};
use super::template::{self, Mirror, Pos, Rotation};
use crate::vanilla::feature::{bu, DecoRandom, Region, Tags};
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::RandomSource;
use crate::vanilla::settings::named_state;

fn block_named(n: &str) -> u16 {
    bd::block_id_by_name(n).unwrap_or(0)
}

fn between(r: &mut dyn RandomSource, a: i32, b: i32) -> i32 {
    r.next_int_bound(b - a + 1) + a
}

fn rot_random(r: &mut dyn RandomSource) -> Rotation {
    Rotation::ALL[r.next_int_bound(4) as usize]
}

const IGLOO_TOP: &str = "minecraft:igloo/top";
const IGLOO_MIDDLE: &str = "minecraft:igloo/middle";
const IGLOO_BOTTOM: &str = "minecraft:igloo/bottom";

fn igloo_pivot(name: &str) -> Pos {
    match name {
        IGLOO_TOP => (3, 5, 5),
        IGLOO_MIDDLE => (1, 3, 1),
        _ => (3, 6, 7),
    }
}

fn igloo_offset(name: &str) -> Pos {
    match name {
        IGLOO_TOP => (0, 0, 0),
        IGLOO_MIDDLE => (2, -3, 4),
        _ => (0, -3, -2),
    }
}

fn template_piece(ty: &'static str, kind: TKind, name: &str, pos: Pos, rot: Rotation, pivot: Pos) -> Option<Piece> {
    let tpl = template::template(name)?;
    let bb = tpl.bounding_box(pos, rot, pivot, Mirror::None);
    Some(Piece {
        ty,
        bb,
        depth: 0,
        data: PieceData::Template(TemplatePiece { kind, template: name.to_string(), pos, rot, mirror: Mirror::None, pivot }),
    })
}

/// IglooPiece temporarily moves its template origin when placing, then restores
/// the original position but leaves the translated box for serialization.
pub(super) fn igloo_shift(g: &VanillaGenerator, t: &TemplatePiece) -> i32 {
    let off = igloo_offset(&t.template);
    let rel = template::transform((3 - off.0, 0, -off.2), Mirror::None, t.rot, igloo_pivot(&t.template));
    height_wg(g, false, t.pos.0 + rel.0, t.pos.2 + rel.2) - 90 - 1
}

fn igloo_piece(name: &str, pos: Pos, rot: Rotation, depth: i32) -> Option<Piece> {
    let off = igloo_offset(name);
    let p = (pos.0 + off.0, pos.1 + off.1 - depth, pos.2 + off.2);
    template_piece("minecraft:iglu", TKind::Igloo, name, p, rot, igloo_pivot(name))
}

pub fn igloo_pieces(pos: Pos, rot: Rotation, random: &mut dyn RandomSource) -> Option<Vec<Piece>> {
    let mut out = Vec::new();
    if random.next_double() < 0.5 {
        let depth = random.next_int_bound(8) + 4;
        out.push(igloo_piece(IGLOO_BOTTOM, pos, rot, depth * 3)?);
        for i in 0..depth - 1 {
            out.push(igloo_piece(IGLOO_MIDDLE, pos, rot, i * 3)?);
        }
    }
    out.push(igloo_piece(IGLOO_TOP, pos, rot, 0)?);
    Some(out)
}

const SHIPWRECK_BEACHED: [&str; 11] = [
    "with_mast", "sideways_full", "sideways_fronthalf", "sideways_backhalf", "rightsideup_full", "rightsideup_fronthalf",
    "rightsideup_backhalf", "with_mast_degraded", "rightsideup_full_degraded", "rightsideup_fronthalf_degraded",
    "rightsideup_backhalf_degraded",
];
const SHIPWRECK_OCEAN: [&str; 20] = [
    "with_mast", "upsidedown_full", "upsidedown_fronthalf", "upsidedown_backhalf", "sideways_full", "sideways_fronthalf",
    "sideways_backhalf", "rightsideup_full", "rightsideup_fronthalf", "rightsideup_backhalf", "with_mast_degraded",
    "upsidedown_full_degraded", "upsidedown_fronthalf_degraded", "upsidedown_backhalf_degraded", "sideways_full_degraded",
    "sideways_fronthalf_degraded", "sideways_backhalf_degraded", "rightsideup_full_degraded", "rightsideup_fronthalf_degraded",
    "rightsideup_backhalf_degraded",
];
const SHIPWRECK_PIVOT: Pos = (4, 0, 15);

pub fn shipwreck_pieces(
    g: &VanillaGenerator,
    pos: Pos,
    rot: Rotation,
    beached: bool,
    random: &mut dyn RandomSource,
) -> Option<Vec<Piece>> {
    let list: &[&str] = if beached { &SHIPWRECK_BEACHED } else { &SHIPWRECK_OCEAN };
    let name = format!("minecraft:shipwreck/{}", list[random.next_int_bound(list.len() as i32) as usize]);
    let mut piece = template_piece("minecraft:shipwreck", TKind::Shipwreck { beached, height_adjusted: false }, &name, pos, rot, SHIPWRECK_PIVOT)?;
    let tpl = template::template(&name)?;
    if tpl.size.0 > 32 || tpl.size.1 > 32 {
        // isTooBigToFitInWorldGenRegion: the height is fixed while generating the start.
        let bb = piece.bb;
        let height = if beached {
            // Bug compatible: Java passes (minX, xSpan, minZ, zSpan) as (minX, minZ, sizeX, sizeZ).
            let min_y = g.lowest_y(bb.min_x, bb.x_span(), bb.min_z, bb.z_span());
            min_y - tpl.size.1 / 2 - random.next_int_bound(3)
        } else {
            g.mean_first_occupied(bb.min_x, bb.x_span(), bb.min_z, bb.z_span())
        };
        let PieceData::Template(t) = &mut piece.data else { return None };
        t.pos.1 = height;
        t.kind = TKind::Shipwreck { beached, height_adjusted: true };
        piece.bb = tpl.bounding_box(t.pos, rot, SHIPWRECK_PIVOT, Mirror::None);
    }
    Some(vec![piece])
}

/// `NetherFossilPieces.addPieces`: the rotation was drawn first, then one of the 14 fossils.
pub fn nether_fossil_pieces(pos: Pos, rot: Rotation, random: &mut dyn RandomSource) -> Option<Vec<Piece>> {
    let name = format!("minecraft:nether_fossils/fossil_{}", random.next_int_bound(14) + 1);
    Some(vec![template_piece("minecraft:nefos", TKind::NetherFossil, &name, pos, rot, (0, 0, 0))?])
}

fn ocean_names(cold: bool, large: bool, which: u8, idx: usize) -> String {
    let n = if !cold {
        if large { format!("underwater_ruin/big_warm_{}", 4 + idx) } else { format!("underwater_ruin/warm_{}", 1 + idx) }
    } else {
        let kind = ["brick", "cracked", "mossy"][which as usize];
        if large {
            let n = [1, 2, 3, 8][idx];
            format!("underwater_ruin/big_{kind}_{n}")
        } else {
            format!("underwater_ruin/{kind}_{}", 1 + idx)
        }
    };
    format!("minecraft:{n}")
}

fn ocean_piece(name: &str, pos: Pos, rot: Rotation, integrity: f32, cold: bool, large: bool) -> Option<Piece> {
    template_piece("minecraft:orp", TKind::OceanRuin { cold, large, integrity }, name, pos, rot, (0, 0, 0))
}

fn add_ocean_piece(
    out: &mut Vec<Piece>,
    pos: Pos,
    rot: Rotation,
    cold: bool,
    large: bool,
    base_integrity: f32,
    random: &mut dyn RandomSource,
) -> Option<()> {
    if !cold {
        let idx = random.next_int_bound(if large { 4 } else { 8 }) as usize;
        out.push(ocean_piece(&ocean_names(false, large, 0, idx), pos, rot, base_integrity, false, large)?);
    } else {
        let idx = random.next_int_bound(if large { 4 } else { 8 }) as usize;
        out.push(ocean_piece(&ocean_names(true, large, 0, idx), pos, rot, base_integrity, true, large)?);
        out.push(ocean_piece(&ocean_names(true, large, 1, idx), pos, rot, 0.7, true, large)?);
        out.push(ocean_piece(&ocean_names(true, large, 2, idx), pos, rot, 0.5, true, large)?);
    }
    Some(())
}

pub fn ocean_ruin_pieces(
    pos: Pos,
    rot: Rotation,
    cold: bool,
    large_p: f32,
    cluster_p: f32,
    random: &mut dyn RandomSource,
) -> Option<Vec<Piece>> {
    let mut out = Vec::new();
    let large = random.next_float() <= large_p;
    let base = if large { 0.9 } else { 0.8 };
    add_ocean_piece(&mut out, pos, rot, cold, large, base, random)?;
    if large && random.next_float() <= cluster_p {
        // addClusterRuins
        let parent_pos = (pos.0, 90, pos.2);
        let c = template::transform((15, 0, 15), Mirror::None, rot, (0, 0, 0));
        let parent_corner = (c.0 + parent_pos.0, c.1 + parent_pos.1, c.2 + parent_pos.2);
        let parent_bb = BoundingBox::from_corners(parent_pos, parent_corner);
        let origin = (parent_pos.0.min(parent_corner.0), parent_pos.1, parent_pos.2.min(parent_corner.2));
        let mut all: Vec<Pos> = Vec::new();
        let mut add = |dx: i32, dz: i32| all.push((origin.0 + dx, origin.1, origin.2 + dz));
        add(-16 + between(random, 1, 8), 16 + between(random, 1, 7));
        add(-16 + between(random, 1, 8), between(random, 1, 7));
        add(-16 + between(random, 1, 8), -16 + between(random, 4, 8));
        add(between(random, 1, 7), 16 + between(random, 1, 7));
        add(between(random, 1, 7), -16 + between(random, 4, 6));
        add(16 + between(random, 1, 7), 16 + between(random, 3, 8));
        add(16 + between(random, 1, 7), between(random, 1, 7));
        add(16 + between(random, 1, 7), -16 + between(random, 4, 8));
        let ruins = between(random, 4, 8);
        for _ in 0..ruins {
            if !all.is_empty() {
                let idx = random.next_int_bound(all.len() as i32) as usize;
                let p = all.remove(idx);
                let nrot = rot_random(random);
                let nc = template::transform((5, 0, 6), Mirror::None, nrot, (0, 0, 0));
                let next_corner = (nc.0 + p.0, nc.1 + p.1, nc.2 + p.2);
                let next_bb = BoundingBox::from_corners(p, next_corner);
                if !next_bb.intersects(&parent_bb) {
                    add_ocean_piece(&mut out, p, nrot, cold, false, 0.8, random)?;
                }
            }
        }
    }
    Some(out)
}

// ------------------------------------------------------------------ biome helpers

/// `Biome.coldEnoughToSnow(pos, seaLevel)` (`!warmEnoughToRain`).
pub fn cold_enough_to_snow(biome: u16, x: i32, y: i32, z: i32, sea_level: i32) -> bool {
    let name = crate::vanilla::biome::biome_name(biome);
    let data = crate::vanilla::data::WorldgenData::embedded();
    let base = data.get("biome", name).and_then(|b| b["temperature"].as_f64()).unwrap_or(0.5) as f32;
    let snow_level = sea_level + 17;
    let temp = if y > snow_level {
        static N: std::sync::OnceLock<crate::vanilla::simplex::SimplexNoise> = std::sync::OnceLock::new();
        let n = N.get_or_init(|| {
            let mut r = crate::vanilla::random::LegacyRandom::new(1234);
            crate::vanilla::simplex::SimplexNoise::new(&mut r, true)
        });
        let v = n.get2(f64::from(x as f32 / 8.0), f64::from(z as f32 / 8.0)) * 8.0;
        base - (v + y as f32 - snow_level as f32) * 0.05 / 40.0
    } else {
        base
    };
    !(temp >= 0.15)
}

// ------------------------------------------------------------------ post processing

pub struct Post<'a, 'b> {
    pub region: &'a mut Region<'b>,
    pub tags: &'a Tags,
    pub seed: i64,
    pub chunk: BoundingBox,
    pub g: &'a VanillaGenerator,
    /// The piece being placed.
    pub key: super::legacy::PieceKey,
    /// Height set by a previous section of the same shipwreck.
    pub shipwreck_y: Option<i32>,
    /// `keepJigsaws`: the jigsaw blocks stay (no `JigsawReplacementProcessor`).
    pub keep_jigsaws: bool,
}

/// `level.getHeight(OCEAN_FLOOR_WG | WORLD_SURFACE_WG, x, z)` during decoration. The world generation
/// heightmaps are only maintained up to the terrain step (from then on `ProtoChunk.setBlockState`
/// updates the final heightmaps only), so they see neither earlier features nor blocks placed by
/// this or earlier structure pieces.
fn height_wg(g: &VanillaGenerator, ocean_floor: bool, x: i32, z: i32) -> i32 {
    g.terrain_height(ocean_floor, x, z)
}

fn stats_settings<'s>(tp: &TemplatePiece, procs: &'s [Proc], clip: BoundingBox, liquid: Liquid) -> PlaceSettings<'s> {
    PlaceSettings { rotation: tp.rot, mirror: tp.mirror, pivot: tp.pivot, processors: procs, clip, liquid, known_shape: false }
}

/// `postProcess` of a template piece into `ctx.region` (writes only inside `ctx.chunk`).
pub fn post_process(piece: &Piece, ctx: &mut Post, random: &mut DecoRandom, reference: Pos) {
    let tp = match &piece.data {
        PieceData::Template(tp) => tp,
        PieceData::Jigsaw(j) => return super::jigsaw::place_piece(j, ctx, random, reference),
        PieceData::Legacy(l) => {
            let mut w = super::legacy::Writer::new(ctx.region, ctx.tags, ctx.g, ctx.seed, ctx.chunk, l.frame().clone());
            w.key = Some(ctx.key);
            l.post_process(&mut w, random, reference);
            return;
        }
    };
    let Some(tpl) = template::template(&tp.template) else { return };
    let mut pos = tp.pos;
    let mut clip = ctx.chunk;
    match &tp.kind {
        TKind::Igloo => {
            let settings = PlaceSettings {
                rotation: tp.rot,
                mirror: Mirror::None,
                pivot: igloo_pivot(&tp.template),
                processors: &[],
                clip,
                liquid: Liquid::IgnoreWaterlogging,
                known_shape: false,
            };
            pos.1 += igloo_shift(ctx.g, tp);
            let procs = [Proc::BlockIgnore(vec![block_named("minecraft:structure_block")])];
            let settings = PlaceSettings { processors: &procs, ..settings };
            if place::place_template(ctx.region, ctx.tags, ctx.seed, &tpl, pos, reference, &settings, random) {
                for (p, meta) in place::data_markers(&tpl, pos, &settings) {
                    if meta == "chest" {
                        ctx.region.set(p.0, p.1, p.2, 0);
                        let below = (p.0, p.1 - 1, p.2);
                        if is_container(ctx.region.get(below.0, below.1, below.2)) {
                            set_loot(ctx.region, below, "minecraft:chests/igloo_chest", random);
                        }
                    }
                }
                for (p, st) in place::jigsaw_blocks(&tpl, pos, &settings) {
                    ctx.region.set(p.0, p.1, p.2, st);
                }
                if tp.template == IGLOO_TOP {
                    let t = template::transform((3, 0, 5), settings.mirror, settings.rotation, settings.pivot);
                    let trap = (pos.0 + t.0, pos.1 + t.1, pos.2 + t.2);
                    if clip.contains(trap.0, trap.1, trap.2) {
                        let below = ctx.region.get(trap.0, trap.1 - 1, trap.2);
                        if !BlockState(u32::from(below)).is_air() && bd::block_id(BlockState(u32::from(below))) != bd::block_id_by_name("minecraft:ladder") {
                            ctx.region.set(trap.0, trap.1, trap.2, named_state("minecraft:snow_block"));
                        }
                    }
                }
            }
        }
        TKind::Shipwreck { beached, height_adjusted } => {
            let procs = [Proc::BlockIgnore(vec![block_named("minecraft:air"), block_named("minecraft:structure_block")])];
            let too_big = tpl.size.0 > 32 || tpl.size.1 > 32;
            if let Some(y) = ctx.shipwreck_y {
                pos.1 = y;
            } else if !*height_adjusted && !too_big {
                let (sx, sz) = (tpl.size.0, tpl.size.2);
                let mut min_y = ctx.g.compiled.settings.min_y + ctx.g.compiled.settings.height;
                let mut mean = 0;
                let base = sx * sz;
                if base == 0 {
                    mean = height_wg(ctx.g, !*beached, pos.0, pos.2);
                } else {
                    for x in pos.0..pos.0 + sx {
                        for z in pos.2..pos.2 + sz {
                            let h = height_wg(ctx.g, !*beached, x, z);
                            mean += h;
                            min_y = min_y.min(h);
                        }
                    }
                    mean /= base;
                }
                pos.1 = if *beached { min_y - tpl.size.1 / 2 - random.next_int_bound(3) } else { mean };
            }
            ctx.region.template_heights.push((ctx.key, pos.1));
            let settings = stats_settings(tp, &procs, clip, Liquid::ApplyWaterlogging);
            if place::place_template(ctx.region, ctx.tags, ctx.seed, &tpl, pos, reference, &settings, random) {
                for (p, meta) in place::data_markers(&tpl, pos, &settings) {
                    let table = match meta.as_str() {
                        "map_chest" => "minecraft:chests/shipwreck_map",
                        "treasure_chest" => "minecraft:chests/shipwreck_treasure",
                        "supply_chest" => "minecraft:chests/shipwreck_supply",
                        _ => continue,
                    };
                    let below = (p.0, p.1 - 1, p.2);
                    if is_container(ctx.region.get(below.0, below.1, below.2)) {
                        set_loot(ctx.region, below, table, random);
                    }
                }
                for (p, st) in place::jigsaw_blocks(&tpl, pos, &settings) {
                    ctx.region.set(p.0, p.1, p.2, st);
                }
            }
        }
        TKind::OceanRuin { cold, large, integrity } => {
            let h = height_wg(ctx.g, true, pos.0, pos.2);
            pos.1 = h;
            let c = template::transform((tpl.size.0 - 1, 0, tpl.size.2 - 1), Mirror::None, tp.rot, (0, 0, 0));
            let corner = (c.0 + pos.0, c.1 + pos.1, c.2 + pos.2);
            pos.1 = ocean_ruin_height(ctx.region, pos, corner);
            ctx.region.template_heights.push((ctx.key, pos.1));
            let (cand, repl, table) = if *cold {
                ("minecraft:gravel", "minecraft:suspicious_gravel", "minecraft:archaeology/ocean_ruin_cold")
            } else {
                ("minecraft:sand", "minecraft:suspicious_sand", "minecraft:archaeology/ocean_ruin_warm")
            };
            let procs = [
                Proc::BlockRot { integrity: *integrity, rottable: None },
                Proc::BlockIgnore(vec![block_named("minecraft:air"), block_named("minecraft:structure_block")]),
                Proc::Capped {
                    limit: 5,
                    delegate: Box::new(Proc::Rules(vec![Rule {
                        input: RuleTest::Block(block_named(cand)),
                        loc: RuleTest::Always,
                        pos: PosTest::Always,
                        output: named_state(repl),
                        be: BeModifier::AppendLoot(table.to_string()),
                    }])),
                },
            ];
            let settings = PlaceSettings { rotation: tp.rot, mirror: Mirror::None, pivot: (0, 0, 0), processors: &procs, clip, liquid: Liquid::ApplyWaterlogging, known_shape: false };
            if place::place_template(ctx.region, ctx.tags, ctx.seed, &tpl, pos, reference, &settings, random) {
                for (p, meta) in place::data_markers(&tpl, pos, &settings) {
                    if meta == "chest" {
                        let at = ctx.region.get(p.0, p.1, p.2);
                        let wl = if bu::fluid_water(at) { "true" } else { "false" };
                        let chest = bd::state_from_properties("minecraft:chest", &[("facing", "north"), ("type", "single"), ("waterlogged", wl)])
                            .map_or(0, |s| s.0 as u16);
                        ctx.region.set(p.0, p.1, p.2, chest);
                        set_loot(
                            ctx.region,
                            p,
                            if *large { "minecraft:chests/underwater_ruin_big" } else { "minecraft:chests/underwater_ruin_small" },
                            random,
                        );
                    } else if meta == "drowned" {
                        super::entities::spawn_drowned(ctx.region, ctx.g, p);
                        let sea = ctx.g.compiled.settings.sea_level;
                        let st = if p.1 > sea { 0 } else { named_state("minecraft:water") };
                        ctx.region.set(p.0, p.1, p.2, st);
                    }
                }
                for (p, st) in place::jigsaw_blocks(&tpl, pos, &settings) {
                    ctx.region.set(p.0, p.1, p.2, st);
                }
            }
        }
        TKind::EndCity { overwrite } => {
            let sb = block_named("minecraft:structure_block");
            let procs = [Proc::BlockIgnore(if *overwrite { vec![sb] } else { vec![block_named("minecraft:air"), sb] })];
            let settings = stats_settings(tp, &procs, clip, Liquid::ApplyWaterlogging);
            if place::place_template(ctx.region, ctx.tags, ctx.seed, &tpl, pos, reference, &settings, random) {
                for (p, meta) in place::data_markers(&tpl, pos, &settings) {
                    if meta.starts_with("Chest") {
                        let below = (p.0, p.1 - 1, p.2);
                        if clip.contains(below.0, below.1, below.2) && is_container(ctx.region.get(below.0, below.1, below.2)) {
                            set_loot(ctx.region, below, "minecraft:chests/end_city_treasure", random);
                        }
                    }
                    // "Sentry" (a shulker at the marker) and "Elytra" (an item frame facing the
                    // rotated south holding an elytra) spawn entities; neither consumes the
                    // decoration random.
                    else if clip.contains(p.0, p.1, p.2) {
                        if meta.starts_with("Sentry") {
                            let shulker = super::entities::mob(
                                ctx.region,
                                "minecraft:shulker",
                                (f64::from(p.0) + 0.5, f64::from(p.1), f64::from(p.2) + 0.5),
                                0.0,
                                30.0,
                                false,
                            )
                            .with("AttachFace", Tag::Byte(0))
                            .with("Peek", Tag::Byte(0));
                            super::entities::add_fresh(ctx.region, shulker);
                        } else if meta.starts_with("Elytra") {
                            // `Rotation.rotate(Direction.SOUTH)`, as the 3D data value (down 0, up 1, north 2, south 3, west 4, east 5).
                            let (facing, sx, sz) = match tp.rot {
                                Rotation::None => (3i8, 0, 1),
                                Rotation::Cw90 => (4, -1, 0),
                                Rotation::Cw180 => (2, 0, -1),
                                Rotation::Ccw90 => (5, 1, 0),
                            };
                            let at = (f64::from(p.0) + 0.5 - f64::from(sx) * 0.46875, f64::from(p.1) + 0.5, f64::from(p.2) + 0.5 - f64::from(sz) * 0.46875);
                            let frame = super::entities::base(ctx.region, "minecraft:item_frame", at, 0.0, 0.0)
                                .with("block_pos", Tag::IntArray(vec![p.0, p.1, p.2]))
                                .with("Facing", Tag::Byte(facing))
                                .with("Item", Compound::new().with("id", Tag::string("minecraft:elytra")).with("count", 1i32))
                                .with("ItemRotation", Tag::Byte(0))
                                .with("ItemDropChance", Tag::Float(1.0))
                                .with("Invisible", Tag::bool(false))
                                .with("Fixed", Tag::bool(false));
                            super::entities::add_fresh(ctx.region, frame);
                        }
                    }
                }
                for (p, st) in place::jigsaw_blocks(&tpl, pos, &settings) {
                    ctx.region.set(p.0, p.1, p.2, st);
                }
            }
        }
        TKind::NetherFossil => {
            let bb = tpl.bounding_box(pos, tp.rot, tp.pivot, tp.mirror);
            // `chunkBB.encapsulate(templateBB)`: the whole fossil is placed by every chunk it touches.
            clip = clip.encapsulate(&bb);
            let procs = [Proc::BlockIgnore(vec![block_named("minecraft:air"), block_named("minecraft:structure_block")])];
            let settings = stats_settings(tp, &procs, clip, Liquid::ApplyWaterlogging);
            if place::place_template(ctx.region, ctx.tags, ctx.seed, &tpl, pos, reference, &settings, random) {
                for (p, st) in place::jigsaw_blocks(&tpl, pos, &settings) {
                    ctx.region.set(p.0, p.1, p.2, st);
                }
            }
            place_dried_ghast(ctx, &bb, &clip);
        }
        TKind::Mansion => {
            let procs = [Proc::BlockIgnore(vec![block_named("minecraft:structure_block")])];
            let settings = stats_settings(tp, &procs, clip, Liquid::ApplyWaterlogging);
            if place::place_template(ctx.region, ctx.tags, ctx.seed, &tpl, pos, reference, &settings, random) {
                for (p, meta) in place::data_markers(&tpl, pos, &settings) {
                    super::mansion::handle_data_marker(ctx.region, ctx.g, ctx.chunk, &meta, p, tp.rot, random);
                }
                for (p, st) in place::jigsaw_blocks(&tpl, pos, &settings) {
                    ctx.region.set(p.0, p.1, p.2, st);
                }
            }
        }
        TKind::RuinedPortal { placement, props } => {
            let bb = tpl.bounding_box(pos, tp.rot, tp.pivot, tp.mirror);
            let c = bb.center();
            if !clip.contains(c.0, c.1, c.2) {
                return;
            }
            clip = clip.encapsulate(&bb);
            let procs = portal_processors(ctx.tags, *placement, props);
            let settings = stats_settings(tp, &procs, clip, Liquid::ApplyWaterlogging);
            let placed = place::place_template(ctx.region, ctx.tags, ctx.seed, &tpl, pos, reference, &settings, random);
            if placed {
                for (p, st) in place::jigsaw_blocks(&tpl, pos, &settings) {
                    ctx.region.set(p.0, p.1, p.2, st);
                }
                portal_post(ctx, *placement, props, &bb, random);
            }
        }
    }
}

/// `NetherFossilPiece.placeDriedGhast`: a positional random seeded by the world seed and the box centre.
fn place_dried_ghast(ctx: &mut Post, bb: &BoundingBox, clip: &BoundingBox) {
    let c = bb.center();
    let mut r = crate::vanilla::random::LegacyRandom::new(ctx.seed).fork_positional().at(c.0, c.1, c.2);
    if r.next_float() < 0.5 {
        let x = bb.min_x + r.next_int_bound(bb.x_span());
        let y = bb.min_y;
        let z = bb.min_z + r.next_int_bound(bb.z_span());
        if BlockState(u32::from(ctx.region.get(x, y, z))).is_air() && clip.contains(x, y, z) {
            let rot = rot_random(&mut r);
            let st = template::rotate_state(named_state("minecraft:dried_ghast"), rot);
            ctx.region.set(x, y, z, st);
        }
    }
}

fn is_container(state: u16) -> bool {
    matches!(bd::name(BlockState(u32::from(state))), Some("minecraft:chest" | "minecraft:trapped_chest" | "minecraft:barrel"))
}

/// `RandomizableContainer.setBlockEntityLootTable`.
pub(crate) fn set_loot(region: &mut Region, p: Pos, table: &str, random: &mut dyn RandomSource) {
    let seed = random.next_long();
    let id = bd::name(BlockState(u32::from(region.get(p.0, p.1, p.2)))).unwrap_or("minecraft:chest").to_string();
    let mut c = region.block_entities.remove(&p).unwrap_or_default();
    c.insert("id", Tag::string(id));
    c.insert("x", p.0);
    c.insert("y", p.1);
    c.insert("z", p.2);
    c.insert("LootTable", Tag::string(table));
    c.insert("LootTableSeed", seed);
    region.block_entities.insert(p, c);
}

fn ocean_ruin_height(region: &Region, pos: Pos, corner: Pos) -> i32 {
    let mut new_y = pos.1;
    let mut min_y = 512;
    let top_y = new_y - 1;
    let mut area = 0;
    let (x0, x1) = (pos.0.min(corner.0), pos.0.max(corner.0));
    let (y0, y1) = (pos.1.min(corner.1), pos.1.max(corner.1));
    let (z0, z1) = (pos.2.min(corner.2), pos.2.max(corner.2));
    let _ = (y0, y1);
    for x in x0..=x1 {
        for z in z0..=z1 {
            let mut floor_y = pos.1 - 1;
            let mut st = region.get(x, floor_y, z);
            let wet = |s: u16| {
                let b = BlockState(u32::from(s));
                b.is_air()
                    || bu::fluid_water(s)
                    || matches!(bd::name(b), Some("minecraft:ice" | "minecraft:packed_ice" | "minecraft:blue_ice" | "minecraft:frosted_ice"))
            };
            while wet(st) && floor_y > region.min_y + 1 {
                floor_y -= 1;
                st = region.get(x, floor_y, z);
            }
            min_y = min_y.min(floor_y);
            if floor_y < top_y - 2 {
                area += 1;
            }
        }
    }
    let width = (pos.0 - corner.0).abs();
    if top_y - min_y > 2 && area > width - 2 {
        new_y = min_y + 1;
    }
    new_y
}

fn portal_processors(tags: &Tags, placement: VPlacement, props: &PortalProps) -> Vec<Proc> {
    let air = block_named("minecraft:air");
    let sb = block_named("minecraft:structure_block");
    let ignore = if props.air_pocket { Proc::BlockIgnore(vec![sb]) } else { Proc::BlockIgnore(vec![air, sb]) };
    let rule_p = |src: &str, p: f32, dst: &str| Rule {
        input: RuleTest::RandomBlock(block_named(src), p),
        loc: RuleTest::Always,
        pos: PosTest::Always,
        output: named_state(dst),
        be: BeModifier::Passthrough,
    };
    let rule = |src: &str, dst: &str| Rule {
        input: RuleTest::Block(block_named(src)),
        loc: RuleTest::Always,
        pos: PosTest::Always,
        output: named_state(dst),
        be: BeModifier::Passthrough,
    };
    let mut rules = vec![rule_p("minecraft:gold_block", 0.3, "minecraft:air")];
    rules.push(if placement == VPlacement::OnOceanFloor {
        rule("minecraft:lava", "minecraft:magma_block")
    } else if props.cold {
        rule("minecraft:lava", "minecraft:netherrack")
    } else {
        rule_p("minecraft:lava", 0.2, "minecraft:magma_block")
    });
    if !props.cold {
        rules.push(rule_p("minecraft:netherrack", 0.07, "minecraft:magma_block"));
    }
    let mut v = vec![
        ignore,
        Proc::Rules(rules),
        Proc::BlockAge(props.mossiness),
        Proc::Protected(tags.tag("minecraft:features_cannot_replace")),
        Proc::LavaSubmerged,
    ];
    if props.replace_with_blackstone {
        v.push(Proc::Blackstone);
    }
    v
}

fn portal_post(ctx: &mut Post, vp: VPlacement, props: &PortalProps, bb: &BoundingBox, random: &mut dyn RandomSource) {
    let cannot = ctx.tags.tag("minecraft:features_cannot_replace");
    let netherrack = block_named("minecraft:netherrack");
    let air = block_named("minecraft:air");
    let obsidian = block_named("minecraft:obsidian");
    let lava = block_named("minecraft:lava");
    let can_replace = |region: &Region, x: i32, y: i32, z: i32| -> bool {
        let s = region.get(x, y, z);
        let b = bd::block_id(BlockState(u32::from(s)));
        // RuinedPortalPiece tests Blocks.AIR specifically; cave air may be replaced.
        b != Some(air)
            && b != Some(obsidian)
            && !b.is_some_and(|id| cannot.contains(&id))
            && (vp == VPlacement::InNether || b != Some(lava))
    };
    let place_nm = |region: &mut Region, random: &mut dyn RandomSource, x: i32, y: i32, z: i32| {
        if can_replace(region, x, y, z) {
            if !props.cold && random.next_float() < 0.07 {
                region.set(x, y, z, named_state("minecraft:magma_block"));
            } else {
                region.set(x, y, z, named_state("minecraft:netherrack"));
            }
        }
    };
    let leaves_above = |region: &mut Region, random: &mut dyn RandomSource, x: i32, y: i32, z: i32| {
        if random.next_float() < 0.5
            && bd::block_id(BlockState(u32::from(region.get(x, y, z)))) == Some(netherrack)
            && BlockState(u32::from(region.get(x, y + 1, z))).is_air()
        {
            let leaves = bd::state_from_properties("minecraft:jungle_leaves", &[("persistent", "true"), ("distance", "7"), ("waterlogged", "false")])
                .map_or(0, |s| s.0 as u16);
            region.set(x, y + 1, z, leaves);
        }
    };
    let drip = |region: &mut Region, random: &mut dyn RandomSource, x: i32, y: i32, z: i32| {
        let mut cy = y;
        place_nm(region, random, x, cy, z);
        let mut cap = 8;
        while cap > 0 && random.next_float() < 0.5 {
            cy -= 1;
            cap -= 1;
            place_nm(region, random, x, cy, z);
        }
    };
    // spreadNetherrack
    let follow = matches!(vp, VPlacement::OnLandSurface | VPlacement::OnOceanFloor);
    let center = bb.center();
    let probs = [1.0f32, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.9, 0.9, 0.8, 0.7, 0.6, 0.4, 0.2];
    let maxd = probs.len() as i32;
    let avg_width = (bb.x_span() + bb.z_span()) / 2;
    let adj = random.next_int_bound(1.max(8 - avg_width / 2));
    let ocean = vp == VPlacement::OnOceanFloor;
    for x in center.0 - maxd..=center.0 + maxd {
        for z in center.2 - maxd..=center.2 + maxd {
            let dist = (x - center.0).abs() + (z - center.2).abs();
            let adjd = 0.max(dist + adj);
            if adjd < maxd && random.next_double() < f64::from(probs[adjd as usize]) {
                let surface_y = height_wg(ctx.g, ocean, x, z) - 1;
                let y = if follow { surface_y } else { bb.min_y.min(surface_y) };
                if (y - bb.min_y).abs() <= 3 && can_replace(ctx.region, x, y, z) {
                    place_nm(ctx.region, random, x, y, z);
                    if props.overgrown {
                        leaves_above(ctx.region, random, x, y, z);
                    }
                    drip(ctx.region, random, x, y - 1, z);
                }
            }
        }
    }
    // addNetherrackDripColumnsBelowPortal
    for x in bb.min_x + 1..bb.max_x {
        for z in bb.min_z + 1..bb.max_z {
            if bd::block_id(BlockState(u32::from(ctx.region.get(x, bb.min_y, z)))) == Some(netherrack) {
                drip(ctx.region, random, x, bb.min_y - 1, z);
            }
        }
    }
    if props.vines || props.overgrown {
        for z in bb.min_z..=bb.max_z {
            for y in bb.min_y..=bb.max_y {
                for x in bb.min_x..=bb.max_x {
                    if props.vines {
                        let st = ctx.region.get(x, y, z);
                        let s = BlockState(u32::from(st));
                        if !s.is_air() && bd::name(s) != Some("minecraft:vine") {
                            let dir = random.next_int_bound(4);
                            let (dx, dz, face) = [(0, -1, "south"), (1, 0, "west"), (0, 1, "north"), (-1, 0, "east")][dir as usize];
                            let n = (x + dx, y, z + dz);
                            if BlockState(u32::from(ctx.region.get(n.0, n.1, n.2))).is_air() && bd::is_solid_full_cube(s) {
                                let mut p = vec![("north", "false"), ("east", "false"), ("south", "false"), ("west", "false"), ("up", "false")];
                                for e in p.iter_mut() {
                                    if e.0 == face {
                                        e.1 = "true";
                                    }
                                }
                                if let Some(v) = bd::state_from_properties("minecraft:vine", &p) {
                                    ctx.region.set(n.0, n.1, n.2, v.0 as u16);
                                }
                            }
                        }
                    }
                    if props.overgrown {
                        leaves_above(ctx.region, random, x, y, z);
                    }
                }
            }
        }
    }
}

pub fn _unused(_: Heights, _: Compound) {}
