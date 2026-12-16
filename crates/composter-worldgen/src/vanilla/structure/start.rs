//! Structure starts and pieces, and the per structure `findGenerationPoint` logic.

use composter_world::BlockState;

use super::bbox::BoundingBox;
use super::placement::StructureDef;
use super::template::{self, Mirror, Pos, Rotation};
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{RandomSource, WorldgenRandom};

/// How a template piece behaves (its `StructurePieceType` and post processing).
#[derive(Debug, Clone, PartialEq)]
pub enum TKind {
    Igloo,
    Shipwreck { beached: bool, height_adjusted: bool },
    OceanRuin { cold: bool, large: bool, integrity: f32 },
    RuinedPortal { placement: VPlacement, props: PortalProps },
    /// `EndCityPiece`: `overwrite` keeps air (only structure blocks are ignored).
    EndCity { overwrite: bool },
    /// `WoodlandMansionPiece` (template `minecraft:woodland_mansion/<name>`).
    Mansion,
    /// `NetherFossilPiece` (rotation only, `BlockIgnoreProcessor.STRUCTURE_AND_AIR`).
    NetherFossil,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VPlacement {
    OnLandSurface,
    PartlyBuried,
    OnOceanFloor,
    InMountain,
    Underground,
    InNether,
}

impl VPlacement {
    pub fn parse(s: &str) -> VPlacement {
        match s {
            "partly_buried" => VPlacement::PartlyBuried,
            "on_ocean_floor" => VPlacement::OnOceanFloor,
            "in_mountain" => VPlacement::InMountain,
            "underground" => VPlacement::Underground,
            "in_nether" => VPlacement::InNether,
            _ => VPlacement::OnLandSurface,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            VPlacement::OnLandSurface => "on_land_surface",
            VPlacement::PartlyBuried => "partly_buried",
            VPlacement::OnOceanFloor => "on_ocean_floor",
            VPlacement::InMountain => "in_mountain",
            VPlacement::Underground => "underground",
            VPlacement::InNether => "in_nether",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PortalProps {
    pub cold: bool,
    pub mossiness: f32,
    pub air_pocket: bool,
    pub overgrown: bool,
    pub vines: bool,
    pub replace_with_blackstone: bool,
}

#[derive(Debug, Clone)]
pub struct TemplatePiece {
    pub kind: TKind,
    pub template: String,
    pub pos: Pos,
    pub rot: Rotation,
    pub mirror: Mirror,
    pub pivot: Pos,
}

#[derive(Debug, Clone)]
pub enum PieceData {
    Template(TemplatePiece),
    Jigsaw(super::jigsaw::JigsawPiece),
    Legacy(Box<dyn super::legacy::LegacyPiece>),
}

#[derive(Debug, Clone)]
pub struct Piece {
    pub ty: &'static str,
    pub bb: BoundingBox,
    pub depth: i32,
    pub data: PieceData,
}

#[derive(Debug, Clone)]
pub struct StructureStart {
    /// Index into `StructureManager::structures`.
    pub structure: usize,
    pub id: String,
    pub chunk: (i32, i32),
    /// The generation stub position (what `/locate` reports and the biome check used).
    pub pos: Pos,
    pub pieces: Vec<Piece>,
}

impl StructureStart {
    pub fn bounding_box(&self) -> Option<BoundingBox> {
        self.pieces.iter().map(|p| p.bb).reduce(|a, b| a.encapsulate(&b))
    }
}

/// Heightmap predicates of the world generation heightmaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heights {
    WorldSurfaceWg,
    OceanFloorWg,
}

fn get_random_rotation(r: &mut dyn RandomSource) -> Rotation {
    Rotation::ALL[r.next_int_bound(4) as usize]
}

fn between_inclusive(r: &mut dyn RandomSource, a: i32, b: i32) -> i32 {
    r.next_int_bound(b - a + 1) + a
}

impl VanillaGenerator {
    /// `getBaseHeight`: the y above the first block matching the heightmap predicate scanning
    /// the noise column from the top (the world minimum when none matches).
    pub fn base_height(&self, x: i32, z: i32, kind: Heights) -> i32 {
        let col = self.noise_column(x, z);
        let min_y = self.compiled.settings.min_y;
        for (i, &s) in col.iter().enumerate().rev() {
            let st = BlockState(u32::from(s));
            let hit = match kind {
                Heights::WorldSurfaceWg => !st.is_air(),
                Heights::OceanFloorWg => crate::vanilla::feature::heightmap_blocks_motion(st.0 as u16, true),
            };
            if hit {
                return min_y + i as i32 + 1;
            }
        }
        min_y
    }

    /// `NoiseColumn.getBlock(y)`.
    pub fn column_block(col: &[u16], min_y: i32, y: i32) -> u16 {
        let i = y - min_y;
        if i < 0 || i as usize >= col.len() { 0 } else { col[i as usize] }
    }

    pub(crate) fn lowest_y(&self, min_x: i32, min_z: i32, size_x: i32, size_z: i32) -> i32 {
        let h = |x, z| self.base_height(x, z, Heights::WorldSurfaceWg) - 1;
        h(min_x, min_z).min(h(min_x, min_z + size_z)).min(h(min_x + size_x, min_z)).min(h(min_x + size_x, min_z + size_z))
    }

    pub(crate) fn mean_first_occupied(&self, min_x: i32, size_x: i32, min_z: i32, size_z: i32) -> i32 {
        let h = |x, z| self.base_height(x, z, Heights::WorldSurfaceWg) - 1;
        (h(min_x, min_z) + h(min_x, min_z + size_z) + h(min_x + size_x, min_z) + h(min_x + size_x, min_z + size_z)) / 4
    }

    pub(crate) fn biome_ok(&self, def: &StructureDef, x: i32, y: i32, z: i32) -> bool {
        def.biomes.contains(&self.point(x >> 2, y >> 2, z >> 2))
    }

    /// `couldStructureExistInColumn`.
    fn could_exist_in_column(&self, def: &StructureDef, x: i32, z: i32, min_y: i32, max_y: i32) -> bool {
        (min_y >> 2..=max_y >> 2).any(|qy| def.biomes.contains(&self.point(x >> 2, qy, z >> 2)))
    }

    fn could_exist_in_terrain_column(&self, def: &StructureDef, x: i32, z: i32) -> bool {
        let s = &self.compiled.settings;
        self.could_exist_in_column(def, x, z, s.min_y - 1, s.min_y + s.height - 1)
    }

    /// `Structure.generate`: the start of `def` at source chunk `(cx, cz)`, or `None` when the
    /// start is invalid (no generation point, wrong biome, or no pieces).
    pub fn generate_start(&self, def_index: usize, cx: i32, cz: i32) -> Option<StructureStart> {
        let mgr = self.structures.as_ref()?;
        let def = &mgr.structures[def_index];
        let seed = self.compiled.state.seed;
        let mut random = WorldgenRandom::new(0);
        random.set_large_feature_seed(seed, cx, cz);
        let (min_x, min_z) = (cx * 16, cz * 16);
        let sea = self.compiled.settings.sea_level;
        let mid = |o: i32| o + 8;
        let on_top = |kind: Heights| -> Option<Pos> {
            if !self.could_exist_in_terrain_column(def, mid(min_x), mid(min_z)) {
                return None;
            }
            Some((mid(min_x), self.base_height(mid(min_x), mid(min_z), kind) - 1, mid(min_z)))
        };
        let (stub, pieces): (Pos, Vec<Piece>) = match def.ty.as_str() {
            "desert_pyramid" | "jungle_temple" => {
                let (w, d) = if def.ty == "desert_pyramid" { (21, 21) } else { (12, 15) };
                if !self.could_exist_in_terrain_column(def, mid(min_x), mid(min_z)) {
                    return None;
                }
                if self.lowest_y(min_x, min_z, w, d) < sea {
                    return None;
                }
                let y = self.base_height(mid(min_x), mid(min_z), Heights::WorldSurfaceWg) - 1;
                let piece = if def.ty == "desert_pyramid" {
                    super::scattered::desert_pyramid_piece(&mut random, min_x, min_z)
                } else {
                    super::scattered::jungle_temple_piece(&mut random, min_x, min_z)
                };
                ((mid(min_x), y, mid(min_z)), vec![piece])
            }
            "swamp_hut" => {
                let stub = on_top(Heights::WorldSurfaceWg)?;
                (stub, vec![super::scattered::swamp_hut_piece(&mut random, min_x, min_z)])
            }
            "igloo" => {
                let stub = on_top(Heights::WorldSurfaceWg)?;
                let rot = get_random_rotation(&mut random);
                (stub, super::pieces::igloo_pieces((min_x, 90, min_z), rot, &mut random)?)
            }
            "shipwreck" => {
                let beached = def.json["is_beached"].as_bool().unwrap_or(false);
                let stub = on_top(if beached { Heights::WorldSurfaceWg } else { Heights::OceanFloorWg })?;
                let rot = get_random_rotation(&mut random);
                let pieces = super::pieces::shipwreck_pieces(self, (min_x, 90, min_z), rot, beached, &mut random)?;
                (stub, pieces)
            }
            "ocean_ruin" => {
                let stub = on_top(Heights::OceanFloorWg)?;
                let rot = get_random_rotation(&mut random);
                let cold = def.json["biome_temp"].as_str() == Some("cold");
                let large_p = def.json["large_probability"].as_f64().unwrap_or(0.3) as f32;
                let cluster_p = def.json["cluster_probability"].as_f64().unwrap_or(0.1) as f32;
                let pieces = super::pieces::ocean_ruin_pieces((min_x, 90, min_z), rot, cold, large_p, cluster_p, &mut random)?;
                (stub, pieces)
            }
            "buried_treasure" => {
                let stub = on_top(Heights::OceanFloorWg)?;
                (stub, super::buried::pieces(cx, cz))
            }
            "ruined_portal" => return self.ruined_portal_start(def_index, &mut random, cx, cz),
            "nether_fossil" => {
                let x = min_x + random.next_int_bound(16);
                let z = min_z + random.next_int_bound(16);
                let (lo, hi) = {
                    let h = &def.json["height"];
                    let s = &self.compiled.settings;
                    let anchor = |v: &serde_json::Value| -> i32 {
                        if let Some(n) = v["absolute"].as_i64() {
                            n as i32
                        } else if let Some(n) = v["above_bottom"].as_i64() {
                            s.min_y + n as i32
                        } else if let Some(n) = v["below_top"].as_i64() {
                            s.min_y + s.height - 1 - n as i32
                        } else {
                            0
                        }
                    };
                    (anchor(&h["min_inclusive"]), anchor(&h["max_inclusive"]))
                };
                let mut y = if lo >= hi { lo } else { random.next_int_bound(hi - lo + 1) + lo };
                let col = self.noise_column(x, z);
                let min_y = self.compiled.settings.min_y;
                let soul_sand = composter_data::blocks::block_id_by_name("minecraft:soul_sand");
                while y > sea {
                    let cur = Self::column_block(&col, min_y, y);
                    y -= 1;
                    let below = BlockState(u32::from(Self::column_block(&col, min_y, y)));
                    let sturdy = composter_data::blocks::block_id(below) == soul_sand || composter_data::blocks::is_solid_full_cube(below);
                    if BlockState(u32::from(cur)).is_air() && sturdy {
                        break;
                    }
                }
                if y <= sea {
                    return None;
                }
                let rot = get_random_rotation(&mut random);
                ((x, y, z), super::pieces::nether_fossil_pieces((x, y, z), rot, &mut random)?)
            }
            "mineshaft" => {
                let (dy, pieces) = super::mineshaft::pieces(self, def, cx, cz, &mut random)?;
                ((mid(min_x), super::mineshaft::MAGIC_START_Y + dy, min_z), pieces)
            }
            "stronghold" => {
                let stub = (min_x, 0, min_z);
                (stub, super::stronghold::pieces(self, def, stub, cx, cz, &mut random)?)
            }
            "fortress" => {
                let stub = (min_x, 64, min_z);
                (stub, super::fortress::pieces(self, def, stub, cx, cz, &mut random)?)
            }
            "ocean_monument" => {
                let (ox, oz) = (min_x + 9, min_z + 9);
                let required = super::placement::biome_holder_set(
                    crate::vanilla::data::WorldgenData::embedded(),
                    &serde_json::json!("#minecraft:required_ocean_monument_surrounding"),
                );
                // getBiomesWithin(x, seaLevel, z, 29): every quart cell of the square.
                let (qx0, qx1) = ((ox - 29) >> 2, (ox + 29) >> 2);
                let (qz0, qz1) = ((oz - 29) >> 2, (oz + 29) >> 2);
                let qy = sea >> 2;
                for qx in qx0..=qx1 {
                    for qz in qz0..=qz1 {
                        if !required.contains(&self.point(qx, qy, qz)) {
                            return None;
                        }
                    }
                }
                let stub = on_top(Heights::OceanFloorWg)?;
                (stub, super::monument::pieces(self, def, stub, cx, cz, &mut random)?)
            }
            "woodland_mansion" | "end_city" => {
                let (bx, bz) = (min_x + 7, min_z + 7);
                if !self.could_exist_in_terrain_column(def, bx, bz) {
                    return None;
                }
                let rot = get_random_rotation(&mut random);
                let (ox, oz) = match rot {
                    Rotation::Cw90 => (-5, 5),
                    Rotation::Cw180 => (-5, -5),
                    Rotation::Ccw90 => (5, -5),
                    Rotation::None => (5, 5),
                };
                let y = self.lowest_y(bx, bz, ox, oz);
                if y < 60 {
                    return None;
                }
                let stub = (bx, y, bz);
                let pieces = if def.ty == "end_city" {
                    super::end_city::pieces(self, def, stub, rot, cx, cz, &mut random)?
                } else {
                    super::mansion::pieces(self, def, stub, rot, cx, cz, &mut random)?
                };
                (stub, pieces)
            }
            "jigsaw" => return super::jigsaw::jigsaw_start(self, def_index, cx, cz, &mut random),
            _ => return None,
        };
        if !self.biome_ok(def, stub.0, stub.1, stub.2) {
            return None;
        }
        let _ = (between_inclusive, template::transform);
        Some(StructureStart { structure: def_index, id: def.id.clone(), chunk: (cx, cz), pos: stub, pieces })
    }

    fn ruined_portal_start(&self, def_index: usize, random: &mut WorldgenRandom, cx: i32, cz: i32) -> Option<StructureStart> {
        let mgr = self.structures.as_ref()?;
        let def = &mgr.structures[def_index];
        let setups = def.json["setups"].as_array()?;
        let setup = if setups.len() > 1 {
            let total: f32 = setups.iter().map(|s| s["weight"].as_f64().unwrap_or(1.0) as f32).sum();
            let mut pick = random.next_float();
            let mut chosen = None;
            for s in setups {
                pick -= s["weight"].as_f64().unwrap_or(1.0) as f32 / total;
                if pick < 0.0 {
                    chosen = Some(s);
                    break;
                }
            }
            chosen?
        } else {
            setups.first()?
        };
        let sample = |r: &mut WorldgenRandom, p: f32| -> bool {
            if p == 0.0 {
                false
            } else if p == 1.0 {
                true
            } else {
                r.next_float() < p
            }
        };
        let placement = VPlacement::parse(setup["placement"].as_str().unwrap_or(""));
        let air_pocket = sample(random, setup["air_pocket_probability"].as_f64().unwrap_or(0.0) as f32);
        const PORTALS: [&str; 10] = [
            "ruined_portal/portal_1", "ruined_portal/portal_2", "ruined_portal/portal_3", "ruined_portal/portal_4", "ruined_portal/portal_5",
            "ruined_portal/portal_6", "ruined_portal/portal_7", "ruined_portal/portal_8", "ruined_portal/portal_9", "ruined_portal/portal_10",
        ];
        const GIANT: [&str; 3] = ["ruined_portal/giant_portal_1", "ruined_portal/giant_portal_2", "ruined_portal/giant_portal_3"];
        let name = if random.next_float() < 0.05 {
            GIANT[random.next_int_bound(3) as usize]
        } else {
            PORTALS[random.next_int_bound(10) as usize]
        };
        let tpl = template::template(name)?;
        let rotation = Rotation::ALL[random.next_int_bound(4) as usize];
        let mirror = if random.next_float() < 0.5 { Mirror::None } else { Mirror::FrontBack };
        let pivot = (tpl.size.0 / 2, 0, tpl.size.2 / 2);
        let base = (cx * 16, 0, cz * 16);
        let bb = tpl.bounding_box(base, rotation, pivot, mirror);
        let center = bb.center();
        let kind = if placement == VPlacement::OnOceanFloor { Heights::OceanFloorWg } else { Heights::WorldSurfaceWg };
        let surface_y = self.base_height(center.0, center.2, kind) - 1;
        let min_y = self.compiled.settings.min_y + 15;
        let y_span = bb.y_span();
        let new_y = match placement {
            VPlacement::InNether => {
                if air_pocket {
                    between_inclusive(random, 32, 100)
                } else if random.next_float() < 0.5 {
                    between_inclusive(random, 27, 29)
                } else {
                    between_inclusive(random, 29, 100)
                }
            }
            VPlacement::InMountain => {
                let max = surface_y - y_span;
                if 70 < max { between_inclusive(random, 70, max) } else { max }
            }
            VPlacement::Underground => {
                let max = surface_y - y_span;
                if min_y < max { between_inclusive(random, min_y, max) } else { max }
            }
            VPlacement::PartlyBuried => surface_y - y_span + between_inclusive(random, 2, 8),
            _ => surface_y,
        };
        let corners = [(bb.min_x, bb.min_z), (bb.max_x, bb.min_z), (bb.min_x, bb.max_z), (bb.max_x, bb.max_z)];
        let cols: Vec<std::sync::Arc<Vec<u16>>> = corners.iter().map(|&(x, z)| self.noise_column(x, z)).collect();
        let world_min = self.compiled.settings.min_y;
        let mut projected = new_y;
        'outer: while projected > min_y {
            let mut solid = 0;
            for c in &cols {
                let st = BlockState(u32::from(Self::column_block(c, world_min, projected)));
                let opaque = match kind {
                    Heights::WorldSurfaceWg => !st.is_air(),
                    Heights::OceanFloorWg => crate::vanilla::feature::heightmap_blocks_motion(st.0 as u16, true),
                };
                if opaque {
                    solid += 1;
                    if solid == 3 {
                        break 'outer;
                    }
                }
            }
            projected -= 1;
        }
        let origin = (base.0, projected, base.2);
        if !self.biome_ok(def, origin.0, origin.1, origin.2) {
            return None;
        }
        let cold = setup["can_be_cold"].as_bool().unwrap_or(false) && {
            let b = self.point(origin.0 >> 2, origin.1 >> 2, origin.2 >> 2);
            super::pieces::cold_enough_to_snow(b, origin.0, origin.1, origin.2, self.compiled.settings.sea_level)
        };
        let props = PortalProps {
            cold,
            mossiness: setup["mossiness"].as_f64().unwrap_or(0.0) as f32,
            air_pocket,
            overgrown: setup["overgrown"].as_bool().unwrap_or(false),
            vines: setup["vines"].as_bool().unwrap_or(false),
            replace_with_blackstone: setup["replace_with_blackstone"].as_bool().unwrap_or(false),
        };
        let piece_bb = tpl.bounding_box(origin, rotation, pivot, mirror);
        let piece = Piece {
            ty: "minecraft:rupo",
            bb: piece_bb,
            depth: 0,
            data: PieceData::Template(TemplatePiece {
                kind: TKind::RuinedPortal { placement, props },
                template: format!("minecraft:{name}"),
                pos: origin,
                rot: rotation,
                mirror,
                pivot,
            }),
        };
        Some(StructureStart { structure: def_index, id: def.id.clone(), chunk: (cx, cz), pos: origin, pieces: vec![piece] })
    }
}
