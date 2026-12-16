//! Structure sets: `random_spread` and `concentric_rings` placement
//! (`RandomSpreadStructurePlacement`, `ConcentricRingsStructurePlacement`, `ChunkGeneratorStructureState`).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde_json::Value;

use crate::vanilla::biome::biome_id;
use crate::vanilla::data::WorldgenData;
use crate::vanilla::random::{LegacyRandom, RandomSource, WorldgenRandom};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reduction {
    Default,
    Legacy1,
    Legacy2,
    Legacy3,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Spread { spacing: i32, separation: i32, triangular: bool },
    Rings { distance: i32, spread: i32, count: i32, preferred: HashSet<u16> },
}

#[derive(Debug, Clone)]
pub struct Placement {
    pub kind: Kind,
    pub salt: i32,
    pub frequency: f32,
    pub reduction: Reduction,
    /// `(other structure set id, chunk count)`.
    pub exclusion: Option<(String, i32)>,
    pub locate_offset: (i32, i32, i32),
}

#[derive(Debug, Clone)]
pub struct StructureDef {
    pub id: String,
    pub ty: String,
    pub biomes: HashSet<u16>,
    pub step: usize,
    pub adaptation: String,
    pub json: &'static Value,
}

#[derive(Debug, Clone)]
pub struct SetDef {
    pub id: String,
    pub placement: Placement,
    /// `(index into [`StructureManager::structures`], weight)`.
    pub entries: Vec<(usize, i32)>,
}

pub const STEPS: [&str; 11] = [
    "raw_generation",
    "lakes",
    "local_modifications",
    "underground_structures",
    "surface_structures",
    "strongholds",
    "underground_ores",
    "underground_decoration",
    "fluid_springs",
    "vegetal_decoration",
    "top_layer_modification",
];

/// Resolves a biome `HolderSet` (a tag, a biome id or a list of them).
pub fn biome_holder_set(data: &WorldgenData, v: &Value) -> HashSet<u16> {
    fn tag(data: &WorldgenData, id: &str, out: &mut HashSet<u16>, depth: usize) {
        if depth > 8 {
            return;
        }
        let id = id.strip_prefix("minecraft:").unwrap_or(id);
        let Some(t) = data.raw(&format!("tags/worldgen/biome/{id}")) else { return };
        for e in t["values"].as_array().into_iter().flatten() {
            let s = e.as_str().or_else(|| e["id"].as_str()).unwrap_or("");
            if let Some(sub) = s.strip_prefix('#') {
                tag(data, sub, out, depth + 1);
            } else if let Some(b) = biome_id(s) {
                out.insert(b);
            }
        }
    }
    let mut out = HashSet::new();
    let add = |s: &str, out: &mut HashSet<u16>| {
        if let Some(t) = s.strip_prefix('#') {
            tag(data, t, out, 0);
        } else if let Some(b) = biome_id(s) {
            out.insert(b);
        }
    };
    match v {
        Value::String(s) => add(s, &mut out),
        Value::Array(a) => {
            for e in a {
                if let Some(s) = e.as_str() {
                    add(s, &mut out);
                }
            }
        }
        _ => {}
    }
    out
}

fn vec3(v: &Value) -> (i32, i32, i32) {
    match v.as_array() {
        Some(a) if a.len() == 3 => (
            a[0].as_i64().unwrap_or(0) as i32,
            a[1].as_i64().unwrap_or(0) as i32,
            a[2].as_i64().unwrap_or(0) as i32,
        ),
        _ => (0, 0, 0),
    }
}

fn parse_placement(data: &WorldgenData, v: &Value) -> Option<Placement> {
    let ty = v["type"].as_str()?;
    let kind = match ty.strip_prefix("minecraft:").unwrap_or(ty) {
        "random_spread" => Kind::Spread {
            spacing: v["spacing"].as_i64()? as i32,
            separation: v["separation"].as_i64()? as i32,
            triangular: v["spread_type"].as_str() == Some("triangular"),
        },
        "concentric_rings" => Kind::Rings {
            distance: v["distance"].as_i64()? as i32,
            spread: v["spread"].as_i64()? as i32,
            count: v["count"].as_i64()? as i32,
            preferred: biome_holder_set(data, &v["preferred_biomes"]),
        },
        _ => return None,
    };
    let reduction = match v["frequency_reduction_method"].as_str().unwrap_or("default") {
        "legacy_type_1" => Reduction::Legacy1,
        "legacy_type_2" => Reduction::Legacy2,
        "legacy_type_3" => Reduction::Legacy3,
        _ => Reduction::Default,
    };
    let exclusion = v.get("exclusion_zone").map(|z| {
        (
            z["other_set"].as_str().unwrap_or("").strip_prefix("minecraft:").unwrap_or("").to_string(),
            z["chunk_count"].as_i64().unwrap_or(0) as i32,
        )
    });
    Some(Placement {
        kind,
        salt: v["salt"].as_i64().unwrap_or(0) as i32,
        frequency: v["frequency"].as_f64().unwrap_or(1.0) as f32,
        reduction,
        exclusion,
        locate_offset: v.get("locate_offset").map_or((0, 0, 0), vec3),
    })
}

/// All structure sets usable in a dimension plus the lazily computed stronghold ring positions.
pub struct StructureManager {
    pub structures: Vec<StructureDef>,
    pub sets: Vec<SetDef>,
    pub seed: i64,
    rings: OnceLock<HashMap<usize, Vec<(i32, i32)>>>,
}

impl StructureManager {
    /// `possible` are the dimension's biomes (`BiomeSource.possibleBiomes()`); sets without a
    /// structure that can exist in one of them are dropped, like `ChunkGeneratorStructureState`.
    pub fn new(data: &'static WorldgenData, possible: &HashSet<u16>, seed: i64) -> Self {
        let mut structures: Vec<StructureDef> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut sets = Vec::new();
        for set_id in data.ids("structure_set") {
            let Some(sj) = data.get("structure_set", &set_id) else { continue };
            let Some(placement) = parse_placement(data, &sj["placement"]) else { continue };
            let mut entries = Vec::new();
            let mut any = false;
            for e in sj["structures"].as_array().into_iter().flatten() {
                let sid = e["structure"].as_str().unwrap_or("").to_string();
                let key = sid.strip_prefix("minecraft:").unwrap_or(&sid).to_string();
                let Some(json) = data.get("structure", &key) else { continue };
                let biomes = biome_holder_set(data, &json["biomes"]);
                if biomes.iter().any(|b| possible.contains(b)) {
                    any = true;
                }
                let idx = *index.entry(key.clone()).or_insert_with(|| {
                    let step_name = json["step"].as_str().unwrap_or("surface_structures");
                    structures.push(StructureDef {
                        id: format!("minecraft:{key}"),
                        ty: json["type"].as_str().unwrap_or("").strip_prefix("minecraft:").unwrap_or("").to_string(),
                        biomes: biomes.clone(),
                        step: STEPS.iter().position(|s| *s == step_name).unwrap_or(4),
                        adaptation: json["terrain_adaptation"].as_str().unwrap_or("none").to_string(),
                        json,
                    });
                    structures.len() - 1
                });
                entries.push((idx, e["weight"].as_i64().unwrap_or(1) as i32));
            }
            if any {
                sets.push(SetDef {
                    id: set_id.strip_prefix("minecraft:").unwrap_or(&set_id).to_string(),
                    placement,
                    entries,
                });
            }
        }
        Self { structures, sets, seed, rings: OnceLock::new() }
    }

    pub fn set_index(&self, id: &str) -> Option<usize> {
        let id = id.strip_prefix("minecraft:").unwrap_or(id);
        self.sets.iter().position(|s| s.id == id)
    }

    pub fn structure_index(&self, id: &str) -> Option<usize> {
        let id = id.strip_prefix("minecraft:").unwrap_or(id);
        self.structures.iter().position(|s| s.id.strip_prefix("minecraft:") == Some(id))
    }

    /// Precomputes the concentric ring positions (one search per ring slot: expensive).
    pub fn ensure_rings(&self, biome_at_quart: &mut dyn FnMut(i32, i32, i32) -> u16) {
        self.rings.get_or_init(|| {
            let mut out = HashMap::new();
            for (i, s) in self.sets.iter().enumerate() {
                if let Kind::Rings { distance, spread, count, preferred } = &s.placement.kind {
                    out.insert(i, generate_rings(self.seed, *distance, *spread, *count, preferred, biome_at_quart));
                }
            }
            out
        });
    }

    pub fn ring_positions(&self, set: usize) -> &[(i32, i32)] {
        self.rings.get().and_then(|m| m.get(&set)).map_or(&[], Vec::as_slice)
    }

    /// `StructurePlacement.isStructureChunk`. Concentric rings need [`Self::ensure_rings`] first.
    pub fn is_structure_chunk(&self, set: usize, x: i32, z: i32) -> bool {
        let s = &self.sets[set];
        let p = &s.placement;
        if !self.is_placement_chunk(p, set, x, z) {
            return false;
        }
        if p.frequency < 1.0 && !reduce(p.reduction, self.seed, p.salt, x, z, p.frequency) {
            return false;
        }
        if let Some((other, range)) = &p.exclusion
            && let Some(o) = self.set_index(other)
        {
            for tx in x - range..=x + range {
                for tz in z - range..=z + range {
                    if self.is_structure_chunk(o, tx, tz) {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn is_placement_chunk(&self, p: &Placement, set: usize, x: i32, z: i32) -> bool {
        match &p.kind {
            Kind::Spread { .. } => potential_chunk(p, self.seed, x, z) == Some((x, z)),
            Kind::Rings { .. } => self.ring_positions(set).contains(&(x, z)),
        }
    }

    /// The structure-set chunks within `radius` chunks of `(cx, cz)` (inclusive), over every set.
    pub fn chunks_in_range(&self, cx: i32, cz: i32, radius: i32) -> Vec<(usize, i32, i32)> {
        let mut out = Vec::new();
        for (i, s) in self.sets.iter().enumerate() {
            match &s.placement.kind {
                Kind::Spread { spacing, .. } => {
                    let (gx0, gx1) = ((cx - radius).div_euclid(*spacing), (cx + radius).div_euclid(*spacing));
                    let (gz0, gz1) = ((cz - radius).div_euclid(*spacing), (cz + radius).div_euclid(*spacing));
                    for gx in gx0..=gx1 {
                        for gz in gz0..=gz1 {
                            let Some((x, z)) = potential_chunk(&s.placement, self.seed, gx * spacing, gz * spacing) else {
                                continue;
                            };
                            if (x - cx).abs() <= radius && (z - cz).abs() <= radius && self.is_structure_chunk(i, x, z) {
                                out.push((i, x, z));
                            }
                        }
                    }
                }
                Kind::Rings { .. } => {
                    for &(x, z) in self.ring_positions(i) {
                        if (x - cx).abs() <= radius && (z - cz).abs() <= radius && self.is_structure_chunk(i, x, z) {
                            out.push((i, x, z));
                        }
                    }
                }
            }
        }
        out
    }
}

/// `getPotentialStructureChunk` for the grid cell containing `(sx, sz)`.
pub fn potential_chunk(p: &Placement, seed: i64, sx: i32, sz: i32) -> Option<(i32, i32)> {
    let Kind::Spread { spacing, separation, triangular } = &p.kind else { return None };
    let gx = sx.div_euclid(*spacing);
    let gz = sz.div_euclid(*spacing);
    let mut r = WorldgenRandom::new(0);
    r.set_large_feature_with_salt(seed, gx, gz, p.salt);
    let limit = spacing - separation;
    let eval = |r: &mut WorldgenRandom| {
        if *triangular {
            (r.next_int_bound(limit) + r.next_int_bound(limit)) / 2
        } else {
            r.next_int_bound(limit)
        }
    };
    let dx = eval(&mut r);
    let dz = eval(&mut r);
    Some((gx * spacing + dx, gz * spacing + dz))
}

fn reduce(method: Reduction, seed: i64, salt: i32, x: i32, z: i32, probability: f32) -> bool {
    let mut r = WorldgenRandom::new(0);
    match method {
        Reduction::Default => {
            // Java passes (seed, salt, sourceX, sourceZ) into (seed, x, z, blend).
            r.set_large_feature_with_salt(seed, salt, x, z);
            r.next_float() < probability
        }
        Reduction::Legacy1 => {
            let (cx, cz) = (x >> 4, z >> 4);
            r.set_seed(i64::from(cx ^ (cz << 4)) ^ seed);
            r.next_int();
            r.next_int_bound((1.0f32 / probability) as i32) == 0
        }
        Reduction::Legacy2 => {
            r.set_large_feature_with_salt(seed, x, z, 10387320);
            r.next_float() < probability
        }
        Reduction::Legacy3 => {
            r.set_large_feature_seed(seed, x, z);
            r.next_double() < f64::from(probability)
        }
    }
}

fn generate_rings(
    seed: i64,
    distance: i32,
    mut spread: i32,
    count: i32,
    preferred: &HashSet<u16>,
    biome_at_quart: &mut dyn FnMut(i32, i32, i32) -> u16,
) -> Vec<(i32, i32)> {
    if count == 0 {
        return Vec::new();
    }
    let mut random = LegacyRandom::new(seed);
    let mut angle = random.next_double() * std::f64::consts::PI * 2.0;
    let mut position_in_circle = 0;
    let mut circle = 0;
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let dist = f64::from(4 * distance)
            + f64::from(distance) * f64::from(circle) * 6.0
            + (random.next_double() - 0.5) * (f64::from(distance) * 2.5);
        let ix = (angle.cos() * dist).round() as i32;
        let iz = (angle.sin() * dist).round() as i32;
        let seed2 = random.next_long();
        let mut search = LegacyRandom::new(seed2);
        // findBiomeHorizontal(x * 16 + 8, 0, z * 16 + 8, 112, preferred, random): one square at radius 28.
        let (ox, oz) = (ix * 16 + 8, iz * 16 + 8);
        let (qcx, qcz) = (ox >> 2, oz >> 2);
        let r = 112 >> 2;
        let mut found = 0;
        let mut result: Option<(i32, i32)> = None;
        for z in -r..=r {
            for x in -r..=r {
                let (qx, qz) = (qcx + x, qcz + z);
                if preferred.contains(&biome_at_quart(qx, 0, qz)) {
                    if result.is_none() || search.next_int_bound(found + 1) == 0 {
                        result = Some((qx * 4, qz * 4));
                    }
                    found += 1;
                }
            }
        }
        out.push(match result {
            Some((bx, bz)) => (bx >> 4, bz >> 4),
            None => (ix, iz),
        });
        angle += (std::f64::consts::PI * 2.0) / f64::from(spread);
        position_in_circle += 1;
        if position_in_circle == spread {
            circle += 1;
            position_in_circle = 0;
            spread += 2 * spread / (circle + 1);
            spread = spread.min(count - i);
            angle += random.next_double() * std::f64::consts::PI * 2.0;
        }
    }
    out
}
