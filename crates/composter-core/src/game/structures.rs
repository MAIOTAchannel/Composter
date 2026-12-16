//! Structure templates for the Bukkit `StructureManager` / `Structure` API (`StructureTemplate`).
//!
//! The templates cross the extension boundary as uncompressed named-root NBT in the vanilla
//! structure file format (`DataVersion`, `size`, `palette` / `palettes`, `blocks`, `entities`); the bridge
//! compresses them for `.nbt` files. Parsing, the rotation / mirror transforms and the block state
//! transforms are the ones of the world generator (`composter_worldgen::vanilla::structure::template`), the block
//! entity and entity NBT are the chunk and entity storage forms of `composter-anvil`.
//!
//! Operations (strings in, strings out, `None` is the failure answer; `hex` is the NBT bytes in hex):
//! * `structure_fill x y z sx sy sz entities` -> `[hex]`: `StructureTemplate.fillFromWorld`
//!   (`minecraft:structure_void` is left out), the corner is the minimum corner of the area.
//! * `structure_place hex x y z rotation mirror palette integrity seed entities` -> `[entity ids]`:
//!   `StructureTemplate.placeInWorld` with the update mode `2` (no neighbour updates) and a
//!   `BlockRotProcessor(integrity)`; `palette` -1 picks one with the random. The answer lists the entity ids of the
//!   template entities that were placed (the Bukkit `EntityTransformer`s run over them).
//! * `structure_resource key` -> `[hex]`: a template of an enabled data pack of the world or of the
//!   built-in data (`ResourceManagerTemplateSource`); the files of the world's `generated/` folder are the
//!   bridge's business.
//! * `world_dir` -> `[path]`: the world folder (the parent of `datapacks/`), when known.

use std::io::Read;
use std::path::PathBuf;

use composter_nbt::{Compound, Tag, write_named};
use composter_world::{BlockPos, BlockState, EntityRecord};
use composter_worldgen::vanilla::random::{LegacyRandom, RandomSource};
use composter_worldgen::vanilla::structure::template::{self, Mirror, Rotation, Template};

use super::Game;

/// Do not load chunks just to answer a structure query. When any required
/// source is unavailable, let the caller retain its generator fallback.
pub(super) fn saved_starts(cache: &super::chunks::ChunkCache, cx: i32, cz: i32) -> Option<Vec<composter_world::StructureStartInfo>> {
    composter_worldgen::vanilla::structure::nbt::loaded_starts(cx, cz, |x, z| {
        cache.get(composter_world::ChunkPos { x, z })?.structures.as_ref()
    })
}

impl Game {
    pub(super) fn structures_at_loaded(&self, x: i32, y: i32, z: i32) -> Vec<String> {
        let Some(starts) = saved_starts(&self.chunks, x >> 4, z >> 4) else {
            return self.generator.structures_at(x, y, z);
        };
        let mut ids = Vec::new();
        for start in starts {
            if !ids.contains(&start.id) && start.pieces.iter().any(|b| {
                b[0] <= x && x <= b[3] && b[1] <= y && y <= b[4] && b[2] <= z && z <= b[5]
            }) {
                ids.push(start.id);
            }
        }
        ids
    }
}

fn int(a: &[String], i: usize) -> i32 {
    a.get(i).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn text(a: &[String], i: usize) -> &str {
    a.get(i).map(String::as_str).unwrap_or("")
}

pub(super) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub(super) fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok())
        .collect()
}

fn ints(values: [i32; 3]) -> Tag {
    Tag::List(values.iter().map(|&v| Tag::Int(v)).collect())
}

fn doubles(values: [f64; 3]) -> Tag {
    Tag::List(values.iter().map(|&v| Tag::Double(v)).collect())
}

/// `RandomizableContainer` block entities: placing one draws a `LootTableSeed` from the random.
fn is_randomizable_container(state: BlockState) -> bool {
    composter_data::blocks::name(state).is_some_and(|n| {
        matches!(
            n,
            "minecraft:chest"
                | "minecraft:trapped_chest"
                | "minecraft:barrel"
                | "minecraft:hopper"
                | "minecraft:dropper"
                | "minecraft:dispenser"
        ) || n.ends_with("shulker_box")
    })
}

fn wrap_degrees(v: f32) -> f32 {
    let mut f = v % 360.0;
    if f >= 180.0 {
        f -= 360.0;
    }
    if f < -180.0 {
        f += 360.0;
    }
    f
}

/// What a placement was asked for (`StructurePlaceSettings` of `CraftStructure.place`).
pub(super) struct PlaceOptions {
    pub rotation: Rotation,
    pub mirror: Mirror,
    /// The palette index, -1 for a random one.
    pub palette: i32,
    pub integrity: f32,
    pub seed: i64,
    pub entities: bool,
}

impl Game {
    /// Decode a detached palette entry without accessing a world or rolling loot.
    pub(super) fn structure_container(a: &[String]) -> Option<(Vec<String>, Vec<Option<composter_world::ItemStack>>)> {
        let state = BlockState(a.first()?.parse().ok()?);
        let bytes = unhex(a.get(1)?)?;
        let mut input = bytes.as_slice();
        let (_, Tag::Compound(nbt)) = composter_nbt::read_named(&mut input, Default::default()).ok()? else {
            return None;
        };
        if !input.is_empty() {
            return None;
        }
        let composter_world::BlockEntity::Container { items, custom_name, .. } =
            composter_anvil::block_entity_from_nbt(state, &nbt)?
        else {
            return None;
        };
        Some((custom_name.into_iter().collect(), items))
    }

    /// The world folder, when the data pack folder is known.
    pub(super) fn world_folder(&self) -> Option<PathBuf> {
        self.config.datapack_dir.as_ref()?.parent().map(PathBuf::from)
    }

    /// `StructureTemplate.fillFromWorld` for the area of `size` blocks from the minimum corner `min`, as
    /// named-root NBT. `None` when the area leaves the loaded world or the size is not positive.
    pub(super) fn api_structure_fill(
        &mut self,
        min: BlockPos,
        size: (i32, i32, i32),
        entities: bool,
    ) -> Option<Vec<u8>> {
        if size.0 < 1 || size.1 < 1 || size.2 < 1 {
            return None;
        }
        let void = composter_data::blocks::block_id_by_name("minecraft:structure_void");
        // (position, state, block entity data), grouped like `addToLists`.
        let mut full = Vec::new();
        let mut other = Vec::new();
        let mut with_nbt = Vec::new();
        for y in 0..size.1 {
            for z in 0..size.2 {
                for x in 0..size.0 {
                    let at = BlockPos::new(min.x + x, min.y + y, min.z + z);
                    let state = self.block_at(at)?;
                    if void.is_some() && composter_data::blocks::block_id(state) == void {
                        continue;
                    }
                    let nbt = self
                        .chunks
                        .entity(at)
                        .and_then(|e| composter_anvil::block_entity_to_nbt(state, e))
                        .or_else(|| {
                            // A block entity this server cannot write keeps its type, so the block is
                            // still a block entity block of the template.
                            self.chunks.entity(at).and_then(|_| {
                                composter_data::blocks::block_entity_type(state)
                                    .map(|id| Compound::new().with("id", Tag::string(id)))
                            })
                        });
                    let entry = ((x, y, z), state, nbt);
                    if entry.2.is_some() {
                        with_nbt.push(entry);
                    } else if composter_data::blocks::is_solid_full_cube(state) {
                        full.push(entry);
                    } else {
                        other.push(entry);
                    }
                }
            }
        }
        let key = |e: &((i32, i32, i32), BlockState, Option<Compound>)| (e.0.1, e.0.0, e.0.2);
        full.sort_by_key(key);
        other.sort_by_key(key);
        with_nbt.sort_by_key(key);
        let ordered: Vec<_> = full.into_iter().chain(other).chain(with_nbt).collect();

        let mut palette: Vec<BlockState> = Vec::new();
        let mut blocks = Vec::with_capacity(ordered.len());
        for ((x, y, z), state, nbt) in ordered {
            let index = palette.iter().position(|&s| s == state).unwrap_or_else(|| {
                palette.push(state);
                palette.len() - 1
            });
            let mut entry = Compound::new()
                .with("pos", ints([x, y, z]))
                .with("state", index as i32);
            if let Some(nbt) = nbt {
                entry.insert("nbt", Tag::Compound(nbt));
            }
            blocks.push(Tag::Compound(entry));
        }
        let palette: Vec<Tag> = palette
            .into_iter()
            .map(|state| {
                let mut entry = Compound::new()
                    .with("id", Tag::string(composter_data::blocks::name(state).unwrap_or("minecraft:air")));
                let mut props = Compound::new();
                for (k, v) in composter_data::blocks::properties(state) {
                    props.insert(k, Tag::string(v));
                }
                if !props.is_empty() {
                    entry.insert("properties", Tag::Compound(props));
                }
                Tag::Compound(entry)
            })
            .collect();

        let mut listed = Vec::new();
        if entities {
            let (hi_x, hi_y, hi_z) = (min.x + size.0, min.y + size.1, min.z + size.2);
            let (c0, c1) = (min.chunk(), BlockPos::new(hi_x - 1, hi_y - 1, hi_z - 1).chunk());
            let groups = self.collect_entities(|c| {
                (c0.x..=c1.x).contains(&c.x) && (c0.z..=c1.z).contains(&c.z)
            });
            for (_, group) in groups {
                for (_, record) in group {
                    let Some(record) = record else { continue };
                    let [px, py, pz] = record.position;
                    let inside = px >= f64::from(min.x)
                        && px < f64::from(hi_x)
                        && py >= f64::from(min.y)
                        && py < f64::from(hi_y)
                        && pz >= f64::from(min.z)
                        && pz < f64::from(hi_z);
                    if !inside {
                        continue;
                    }
                    let rel = [px - f64::from(min.x), py - f64::from(min.y), pz - f64::from(min.z)];
                    let block = [rel[0].floor() as i32, rel[1].floor() as i32, rel[2].floor() as i32];
                    listed.push((
                        (block[1], block[0], block[2]),
                        Compound::new()
                            .with("pos", doubles(rel))
                            .with("blockPos", ints(block))
                            .with("nbt", Tag::Compound(composter_anvil::entity_to_nbt(&record))),
                    ));
                }
            }
            listed.sort_by_key(|a| a.0);
        }
        let mut root = Compound::new();
        root.insert("size", ints([size.0, size.1, size.2]));
        root.insert("entities", Tag::List(listed.into_iter().map(|e| Tag::Compound(e.1)).collect()));
        root.insert("blocks", Tag::List(blocks));
        root.insert("palette", Tag::List(palette));
        root.insert("DataVersion", composter_anvil::DATA_VERSION);
        let mut out = Vec::new();
        write_named("", &Tag::Compound(root), &mut out).ok()?;
        Some(out)
    }

    /// `StructureTemplate.placeInWorld` of the template `data` with the corner `origin`. False when the
    /// data is not a template, the palette does not exist or there was nothing to place.
    pub(super) fn api_structure_place(&mut self, data: &[u8], origin: BlockPos, opts: &PlaceOptions) -> Option<Vec<i32>> {
        let template = Template::parse(data)?;
        if template.palettes.is_empty() {
            return None;
        }
        let mut random = LegacyRandom::new(opts.seed);
        let palette = match usize::try_from(opts.palette) {
            Ok(n) if n < template.palettes.len() => n,
            Ok(_) => return None,
            Err(_) => random.next_int_bound(template.palettes.len() as i32) as usize,
        };
        let blocks = &template.palettes[palette];
        if (blocks.is_empty() && (!opts.entities || template.entities.is_empty()))
            || template.size.0 < 1
            || template.size.1 < 1
            || template.size.2 < 1
        {
            return None;
        }
        let water = composter_data::blocks::block_id_by_name("minecraft:water");
        for block in blocks {
            // `BlockRotProcessor`: a block survives when the roll is at most the integrity.
            let roll = random.next_float();
            if !matches!(roll.partial_cmp(&opts.integrity), Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)) {
                continue;
            }
            let (tx, ty, tz) = template::transform(block.pos, opts.mirror, opts.rotation, (0, 0, 0));
            let pos = BlockPos::new(origin.x + tx, origin.y + ty, origin.z + tz);
            let mut state = template::rotate_state(template::mirror_state(block.state, opts.mirror), opts.rotation);
            let Some(previous) = self.block_at(pos) else { continue };
            // `LiquidSettings.APPLY_WATERLOGGING`: a waterloggable block placed in water holds it.
            if water.is_some() && composter_data::blocks::block_id(previous) == water {
                state = waterlogged(BlockState(u32::from(state))).map_or(state, |s| s.0 as u16);
            }
            let state = BlockState(u32::from(state));
            self.set_block(pos, state);
            let Some(mut nbt) = block.nbt.clone() else { continue };
            if is_randomizable_container(state) {
                nbt.insert("LootTableSeed", random.next_long());
            }
            let entity = composter_anvil::block_entity_from_nbt(state, &nbt);
            if let Some(entity) = entity
                && let Some(chunk) = self.chunks.edit(pos.chunk())
            {
                chunk.set_block_entity(pos, Some(entity));
            }
        }
        let mut placed = Vec::new();
        if opts.entities {
            for e in &template.entities {
                placed.extend(self.place_template_entity(e, origin, opts));
            }
        }
        Some(placed)
    }

    /// `StructureTemplate.placeEntities` for one entity: a new position, facing and `UUID`.
    fn place_template_entity(&mut self, e: &template::TEntity, origin: BlockPos, opts: &PlaceOptions) -> Option<i32> {
        let (bx, by, bz) = template::transform(e.block_pos, opts.mirror, opts.rotation, (0, 0, 0));
        let block = (origin.x + bx, origin.y + by, origin.z + bz);
        let (rx, ry, rz) = template::transform_vec(e.pos, opts.mirror, opts.rotation, (0, 0, 0));
        let pos = [
            rx + f64::from(origin.x),
            ry + f64::from(origin.y),
            rz + f64::from(origin.z),
        ];
        let mut nbt: Compound = e.nbt.clone();
        nbt.insert("Pos", doubles(pos));
        nbt.0.remove("UUID");
        if nbt.get("block_pos").is_some() {
            nbt.insert("block_pos", Tag::IntArray(vec![block.0, block.1, block.2]));
        }
        let (yaw, pitch) = match nbt.get("Rotation") {
            Some(Tag::List(r)) if r.len() == 2 => {
                let f = |t: &Tag| match t {
                    Tag::Float(v) => *v,
                    Tag::Double(v) => *v as f32,
                    _ => 0.0,
                };
                (f(&r[0]), f(&r[1]))
            }
            _ => (0.0, 0.0),
        };
        let wrapped = wrap_degrees(yaw);
        let rotated = match opts.rotation {
            Rotation::Cw180 => wrapped + 180.0,
            Rotation::Ccw90 => wrapped + 270.0,
            Rotation::Cw90 => wrapped + 90.0,
            Rotation::None => wrapped,
        };
        let mirrored = match opts.mirror {
            Mirror::FrontBack => -wrapped,
            Mirror::LeftRight => 180.0 - wrapped,
            Mirror::None => wrapped,
        };
        nbt.insert(
            "Rotation",
            Tag::List(vec![Tag::Float(rotated + (mirrored - yaw)), Tag::Float(pitch)]),
        );
        // The stored form needs an identity; a placed entity gets a new one (Entity.setUUID).
        let uuid = self.rng.uuid().as_u128();
        nbt.insert("UUID", Tag::IntArray(vec![(uuid >> 96) as i32, (uuid >> 64) as i32, (uuid >> 32) as i32, uuid as i32]));
        let record: EntityRecord = composter_anvil::entity_from_nbt(&nbt);
        if record.is_unknown() {
            return None;
        }
        self.restore_record(record)
    }

    /// The bytes of the template `key` (`minecraft:igloo/top`) from an enabled data pack of the world, the
    /// last one winning, or from the built-in data.
    pub(super) fn api_structure_resource(&self, key: &str) -> Option<Vec<u8>> {
        let (namespace, path) = key.split_once(':').unwrap_or(("minecraft", key));
        if namespace.is_empty()
            || namespace == "."
            || namespace == ".."
            || namespace.contains(['/', '\\'])
            || path.is_empty()
            || path.split('/').any(|s| s.is_empty() || s == "." || s == "..")
        {
            return None;
        }
        for pack in self.funcs.packs.iter().rev().filter(|p| p.enabled) {
            let Some(dir) = &pack.dir else { continue };
            let file = dir.join("data").join(namespace).join("structure").join(format!("{path}.nbt"));
            if let Ok(raw) = std::fs::read(file) {
                let mut out = Vec::new();
                if flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut out).is_ok() {
                    return Some(out);
                }
            }
        }
        if namespace == "minecraft" {
            return template::raw(path);
        }
        None
    }

    /// The operations of the structure surface (see the module docs).
    pub(super) fn api_op_structures(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        match op {
            "structure_fill" => {
                let min = BlockPos::new(int(a, 0), int(a, 1), int(a, 2));
                let size = (int(a, 3), int(a, 4), int(a, 5));
                let bytes = self.api_structure_fill(min, size, text(a, 6) == "1")?;
                Some(vec![hex(&bytes)])
            }
            "structure_place" => {
                let data = unhex(text(a, 0))?;
                let origin = BlockPos::new(int(a, 1), int(a, 2), int(a, 3));
                let opts = PlaceOptions {
                    rotation: Rotation::from_name(text(a, 4)),
                    mirror: Mirror::from_name(text(a, 5)),
                    palette: int(a, 6),
                    integrity: text(a, 7).parse().unwrap_or(1.0),
                    seed: text(a, 8).parse().unwrap_or(0),
                    entities: text(a, 9) == "1",
                };
                self.api_structure_place(&data, origin, &opts).map(|ids| ids.iter().map(i32::to_string).collect())
            }
            "structure_resource" => self.api_structure_resource(text(a, 0)).map(|b| vec![hex(&b)]),
            "world_dir" => self.world_folder().map(|p| vec![p.to_string_lossy().into_owned()]),
            _ => self.api_op_datapacks(op, a),
        }
    }
}

/// The state with `waterlogged=true`, when it has the property (and is not waterlogged yet).
fn waterlogged(state: BlockState) -> Option<BlockState> {
    let props: Vec<(&str, &str)> = composter_data::blocks::properties(state).collect();
    if !props.iter().any(|&(k, v)| k == "waterlogged" && v == "false") {
        return None;
    }
    let changed: Vec<(&str, &str)> = props
        .iter()
        .map(|&(k, v)| if k == "waterlogged" { (k, "true") } else { (k, v) })
        .collect();
    composter_data::blocks::state_from_properties(composter_data::blocks::name(state)?, &changed)
}
