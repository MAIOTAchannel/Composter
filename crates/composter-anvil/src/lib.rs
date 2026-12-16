//! Chunk persistence in the vanilla region-file format (Java Edition 26.3, data version
//! 5023): `<world>/dimensions/minecraft/overworld/region/r.<rx>.<rz>.mca`.
//!
//! ## Durability
//! A save never modifies the sectors of the chunk it replaces. The new data is written
//! to free sectors first, and only then is the 4-byte location entry of the chunk
//! rewritten to point at it (the old sectors are released afterwards). A process crash
//! (or kill) at any point therefore leaves either the complete old chunk or the complete
//! new chunk, never a mixture; at worst some sectors stay allocated but unreferenced
//! until the file is rewritten. Oversized chunks are published through a temporary file
//! that is renamed over `c.<x>.<z>.mcc` before the stub is switched.
//!
//! Surviving a power loss or OS crash additionally needs
//! [`AnvilStorage::set_sync_writes`]: it forces the data to disk before the location
//! entry is written. Without it, only [`ChunkStorage::flush`] (fsync of every written
//! region file) makes saves durable, and the OS may persist the header entry before the
//! data it points to. Loading never trusts the file: damaged header entries, truncated
//! streams, unknown compression, decompression bombs and malformed NBT produce a
//! [`StorageError`] for that chunk only.
//!
//! ## Beyond chunks
//! Chunks carry the container block entities (chest, trapped chest, barrel) with their item
//! stacks in vanilla form; see the docs of the private `item_nbt` and `block_entities`
//! modules' behaviour summarized here: every item component this crate does not model
//! (`custom_data`, `container`, `attribute_modifiers`, ...) is **lost** when a stack that
//! changed is saved; unchanged stacks and unchanged containers are written back untouched.
//! [`AnvilStateStorage`] stores players, world data and the operator list.

mod atomic_file;
mod block_entities;
mod block_entity_io;
mod block_ticks;
mod chunk_nbt;
mod entity_nbt;
mod item_nbt;
mod misc_block_entities;
mod map_nbt;
mod piston_nbt;
mod poi;
mod region;
mod state;
mod trial_block_entities;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use composter_world::{BlockPos, Chunk, ChunkPos, ChunkStorage, StorageError};

pub use block_entity_io::{block_entity_from_nbt, block_entity_to_nbt};
pub use chunk_nbt::{DATA_VERSION, HeightRange, LightMode};
pub use entity_nbt::{entity_from_nbt, entity_to_nbt};
pub use item_nbt::{canonical_portable_contents, portable_contents_tag};
pub use state::{AnvilStateStorage, FlatPreset, WorldGeneration};

use region::RegionFile;

/// Dimension key of the overworld.
pub const OVERWORLD: &str = "minecraft:overworld";
/// Region files kept open at once (vanilla keeps 256).
const MAX_OPEN_REGIONS: usize = 64;

struct Open {
    file: RegionFile,
    last_used: u64,
}

/// The open region files of one folder (`region` or `entities`).
struct Regions {
    dir: PathBuf,
    open: HashMap<(i32, i32), Open>,
    clock: u64,
}

impl Regions {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            open: HashMap::new(),
            clock: 0,
        }
    }

    fn get(
        &mut self,
        pos: ChunkPos,
        create: bool,
    ) -> Result<Option<&mut RegionFile>, StorageError> {
        let key = (pos.x >> 5, pos.z >> 5);
        self.clock += 1;
        if !self.open.contains_key(&key) {
            let path = self.dir.join(format!("r.{}.{}.mca", key.0, key.1));
            if !create && !path.is_file() {
                return Ok(None);
            }
            if self.open.len() >= MAX_OPEN_REGIONS {
                self.evict_one()?;
            }
            if create {
                std::fs::create_dir_all(&self.dir)
                    .map_err(|e| StorageError::io(format!("creating {}", self.dir.display()), e))?;
            }
            let file = RegionFile::open(&path, &self.dir)?;
            self.open.insert(key, Open { file, last_used: 0 });
        }
        let open = self.open.get_mut(&key);
        Ok(open.map(|o| {
            o.last_used = self.clock;
            &mut o.file
        }))
    }

    fn evict_one(&mut self) -> Result<(), StorageError> {
        let Some(key) = self
            .open
            .iter()
            .min_by_key(|(_, o)| o.last_used)
            .map(|(k, _)| *k)
        else {
            return Ok(());
        };
        if let Some(mut open) = self.open.remove(&key) {
            open.file.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), StorageError> {
        let mut first_error = None;
        for open in self.open.values_mut() {
            if let Err(e) = open.file.flush() {
                first_error.get_or_insert(e);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

/// [`ChunkStorage`] over the region files of one dimension.
pub struct AnvilStorage {
    tickets: PathBuf,
    chunks: Regions,
    /// `<dimension>/entities`: created on the first entity write.
    entities: Regions,
    /// `<dimension>/poi`: the nether portal point-of-interest index.
    poi: Regions,
    light: LightMode,
    /// Height range chunks are stored with (`min_y` / `height` of the dimension type).
    range: HeightRange,
    sync_writes: bool,
    game_time: i64,
    /// Chunks already reported as holding blocks we cannot represent (one warning each).
    warned_unsupported: HashSet<ChunkPos>,
}

impl AnvilStorage {
    /// Storage of the overworld of the world folder `world_dir`
    /// (`<world_dir>/dimensions/minecraft/overworld/region`, created when missing).
    pub fn open(world_dir: impl AsRef<Path>) -> Result<Self, StorageError> {
        Self::open_dimension(world_dir, OVERWORLD)
    }

    /// Storage of another dimension, e.g. `"minecraft:the_nether"`. The key is
    /// `namespace:path` and maps to `<world_dir>/dimensions/<namespace>/<path>/region`; its
    /// entities go to the sibling folder `entities`.
    pub fn open_dimension(
        world_dir: impl AsRef<Path>,
        dimension: &str,
    ) -> Result<Self, StorageError> {
        let region_dir = region_dir(world_dir.as_ref(), dimension)?;
        std::fs::create_dir_all(&region_dir)
            .map_err(|e| StorageError::io(format!("creating {}", region_dir.display()), e))?;
        let entity_dir = region_dir.with_file_name("entities");
        let poi_dir = region_dir.with_file_name("poi");
        Ok(Self {
            tickets: region_dir.with_file_name("data").join("minecraft/chunk_tickets.dat"),
            chunks: Regions::new(region_dir),
            entities: Regions::new(entity_dir),
            poi: Regions::new(poi_dir),
            light: LightMode::default(),
            range: composter_world::Dimension::from_key(dimension)
                .map_or(HeightRange::OVERWORLD, |d| HeightRange {
                    min_y: d.min_y(),
                    height: d.height(),
                }),
            sync_writes: false,
            game_time: 0,
            warned_unsupported: HashSet::new(),
        })
    }

    /// The height range chunks are stored with. [`AnvilStorage::open_dimension`] takes it from
    /// the dimension type of the key (`min_y` -64 / height 384 for the overworld, 0 / 256 for
    /// the nether and the end); only a dimension not known by its key needs this.
    pub fn set_height_range(&mut self, min_y: i32, height: i32) {
        self.range = HeightRange { min_y, height };
    }

    /// The height range chunks are stored with.
    pub fn height_range(&self) -> HeightRange {
        self.range
    }

    /// How light data is written; see [`LightMode`].
    pub fn set_light_mode(&mut self, mode: LightMode) {
        self.light = mode;
    }

    /// With `true`, every save forces the chunk data to disk before the region header
    /// points to it (power-loss safe, but one fsync per save).
    pub fn set_sync_writes(&mut self, sync: bool) {
        self.sync_writes = sync;
    }

    /// Value written to the `LastUpdate` field (the world's game time in ticks).
    pub fn set_game_time(&mut self, ticks: i64) {
        self.game_time = ticks;
    }

    /// Folder holding the `.mca` files.
    pub fn region_dir(&self) -> &Path {
        &self.chunks.dir
    }

    /// Folder holding the entity `.mca` files (it exists once an entity has been saved).
    pub fn entity_dir(&self) -> &Path {
        &self.entities.dir
    }

    fn region(
        &mut self,
        pos: ChunkPos,
        create: bool,
    ) -> Result<Option<&mut RegionFile>, StorageError> {
        self.chunks.get(pos, create)
    }

    /// Reads the entities of a chunk; a failure is reported but does not fail the chunk.
    fn load_entities(&mut self, chunk: &mut Chunk) {
        let pos = chunk.pos;
        let result = match self.entities.get(pos, false) {
            Ok(Some(region)) => region
                .read(pos)
                .and_then(|nbt| nbt.map_or(Ok(Vec::new()), |n| entity_nbt::decode(pos, &n))),
            Ok(None) => Ok(Vec::new()),
            Err(e) => Err(e),
        };
        match result {
            Ok(entities) => chunk.entities = entities,
            Err(error) => {
                tracing::error!(x = pos.x, z = pos.z, %error,
                    "cannot read the entities of a chunk; they are left untouched on disk");
                chunk.entities_unreadable = true;
            }
        }
    }

    fn save_entities(&mut self, chunk: &Chunk) -> Result<(), StorageError> {
        if chunk.entities_unreadable {
            return Ok(());
        }
        let (pos, sync) = (chunk.pos, self.sync_writes);
        if chunk.entities.is_empty() {
            // Nothing to write unless the file still lists entities for this chunk.
            let Some(region) = self.entities.get(pos, false)? else {
                return Ok(());
            };
            match region.read(pos) {
                Ok(Some(old)) if entity_nbt::decode(pos, &old).is_ok_and(|e| !e.is_empty()) => {}
                _ => return Ok(()),
            }
        }
        let nbt = entity_nbt::encode(pos, &chunk.entities)?;
        let region = self
            .entities
            .get(pos, true)?
            .ok_or_else(|| StorageError::corrupt(Some(pos), "entity region unavailable"))?;
        region.write(pos, &nbt, sync)
    }

    /// Writes the portal records of a chunk's poi file (vanilla keeps them per chunk section).
    fn save_poi(&mut self, chunk: &Chunk) -> Result<(), StorageError> {
        let (pos, sync) = (chunk.pos, self.sync_writes);
        let portals = portal_positions(chunk);
        let previous = match self.poi.get(pos, false)? {
            Some(region) => region.read(pos).ok().flatten(),
            None => None,
        };
        if portals.is_empty() {
            // Nothing to write unless the file still lists portals for this chunk.
            let listed = previous
                .as_deref()
                .is_some_and(|old| poi::decode_portals(pos, old).is_ok_and(|p| !p.is_empty()));
            if !listed {
                return Ok(());
            }
        }
        let nbt = poi::encode(pos, &portals, previous.as_deref())?;
        let region = self
            .poi
            .get(pos, true)?
            .ok_or_else(|| StorageError::corrupt(Some(pos), "poi region unavailable"))?;
        region.write(pos, &nbt, sync)
    }
}

/// The `minecraft:nether_portal` blocks of a chunk, in section order.
fn portal_positions(chunk: &Chunk) -> Vec<BlockPos> {
    let portal = composter_data::blocks::block_id_by_name("minecraft:nether_portal");
    let is_portal = |state| composter_data::blocks::block_id(state) == portal;
    let mut out = Vec::new();
    for (section, data) in chunk.sections.iter().enumerate() {
        if !data.blocks.palette().iter().copied().any(is_portal) {
            continue;
        }
        for (n, state) in data.blocks.iter().enumerate() {
            if is_portal(*state) {
                out.push(BlockPos::new(
                    chunk.pos.x * 16 + (n % 16) as i32,
                    chunk.min_y() + (section * 16 + n / 256) as i32,
                    chunk.pos.z * 16 + (n / 16 % 16) as i32,
                ));
            }
        }
    }
    out
}

impl ChunkStorage for AnvilStorage {
    fn forced_chunks(&mut self) -> Result<Vec<ChunkPos>, StorageError> {
        state::read_forced(&self.tickets)
    }

    fn save_forced_chunks(&mut self, positions: &[ChunkPos]) -> Result<(), StorageError> {
        state::write_forced(&self.tickets, positions)
    }

    fn load(&mut self, pos: ChunkPos) -> Result<Option<Chunk>, StorageError> {
        let Some(region) = self.region(pos, false)? else {
            return Ok(None);
        };
        match region.read(pos)? {
            Some(nbt) => {
                let Some(decoded) = chunk_nbt::decode(pos, &nbt, self.range)? else {
                    return Ok(None);
                };
                if let Some(issue) = &decoded.unsupported
                    && self.warned_unsupported.insert(pos)
                {
                    tracing::warn!(
                        x = pos.x,
                        z = pos.z,
                        "chunk contains {issue}, which this server cannot represent; \
                         it is shown but never saved, so the world data stays untouched"
                    );
                }
                let mut chunk = decoded.chunk;
                self.load_entities(&mut chunk);
                Ok(Some(chunk))
            }
            None => Ok(None),
        }
    }

    fn save(&mut self, chunk: &Chunk) -> Result<(), StorageError> {
        let (light, game_time, sync, range) =
            (self.light, self.game_time, self.sync_writes, self.range);
        let region = self
            .region(chunk.pos, true)?
            .ok_or_else(|| StorageError::corrupt(Some(chunk.pos), "region unavailable"))?;
        // What is on disk decides what has to be carried over; damaged data is replaced.
        let previous = match region.read(chunk.pos) {
            Ok(Some(old)) => chunk_nbt::parse_previous(chunk.pos, &old)?,
            Err(e @ StorageError::Unsupported { .. }) => return Err(e),
            Ok(None) | Err(_) => None,
        };
        let nbt = chunk_nbt::encode(chunk, light, game_time, previous.as_ref(), range)?;
        region.write(chunk.pos, &nbt, sync)?;
        self.save_entities(chunk)?;
        self.save_poi(chunk)
    }

    fn portal_index(&mut self) -> Vec<(ChunkPos, Vec<BlockPos>)> {
        let mut out = Vec::new();
        let Ok(files) = std::fs::read_dir(&self.poi.dir) else {
            return out;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            let Some(body) = name
                .strip_prefix("r.")
                .and_then(|n| n.strip_suffix(".mca"))
            else {
                continue;
            };
            let Some((rx, rz)) = body.split_once('.') else {
                continue;
            };
            let (Ok(rx), Ok(rz)) = (rx.parse::<i32>(), rz.parse::<i32>()) else {
                continue;
            };
            for dz in 0..32 {
                for dx in 0..32 {
                    let pos = ChunkPos {
                        x: rx * 32 + dx,
                        z: rz * 32 + dz,
                    };
                    let Ok(Some(region)) = self.poi.get(pos, false) else {
                        break;
                    };
                    if let Ok(Some(nbt)) = region.read(pos)
                        && let Ok(portals) = poi::decode_portals(pos, &nbt)
                        && !portals.is_empty()
                    {
                        out.push((pos, portals));
                    }
                }
            }
        }
        out
    }

    fn flush(&mut self) -> Result<(), StorageError> {
        let chunks = self.chunks.flush();
        let entities = self.entities.flush();
        let poi = self.poi.flush();
        chunks.and(entities).and(poi)
    }
}

/// `<world>/dimensions/<namespace>/<path>/region`, rejecting keys that could escape
/// the world folder.
fn region_dir(world_dir: &Path, dimension: &str) -> Result<PathBuf, StorageError> {
    let invalid =
        || StorageError::unsupported(None, format!("invalid dimension key `{dimension}`"));
    let (namespace, path) = dimension.split_once(':').ok_or_else(invalid)?;
    let ok_segment = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
            })
    };
    if !ok_segment(namespace) || !path.split('/').all(ok_segment) {
        return Err(invalid());
    }
    let mut dir = world_dir.join("dimensions").join(namespace);
    for segment in path.split('/') {
        dir.push(segment);
    }
    Ok(dir.join("region"))
}

/// Encode the explicit component patch of a Bukkit lock key. Stack count is not a key condition.
pub fn container_key(stack: &composter_world::ItemStack) -> Option<composter_nbt::Compound> {
    let mut encoded = item_nbt::encode_stack(stack, None)?;
    let id = encoded.0.remove("id")?;
    encoded.0.remove("count");
    encoded.insert("items", id);
    Some(encoded)
}

/// The `Items` list of a container entity (`ContainerHelper.loadAllItems`) as `size` slots.
/// Entries this build cannot model are left out; keep the old list with [`slot_list_to_nbt`].
pub fn slot_list_from_nbt(list: Option<&composter_nbt::Tag>, size: usize) -> Vec<Option<composter_world::ItemStack>> {
    let mut slots = vec![None; size];
    let mut report = item_nbt::LoadReport::default();
    for (slot, stack) in item_nbt::decode_slot_list(list, size, &mut report) {
        if let Some(cell) = slots.get_mut(slot) {
            *cell = Some(stack);
        }
    }
    slots
}

/// The `Items` list for `slots` (`ContainerHelper.saveAllItems`), reusing the entries of
/// `previous` for unchanged stacks and keeping its entries that cannot be modelled.
pub fn slot_list_to_nbt(slots: &[Option<composter_world::ItemStack>], previous: Option<&composter_nbt::Tag>) -> composter_nbt::Tag {
    let previous_slots = item_nbt::previous_by_slot(previous);
    let stacks: Vec<(usize, &composter_world::ItemStack)> = slots
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.as_ref().map(|s| (i, s)))
        .collect();
    item_nbt::encode_slot_list_keeping(previous, slots.len(), &stacks, &previous_slots)
}

/// One item stack compound (`{id, count, components?}`, `ItemStack.CODEC`) as a stack.
/// `None` for an empty or unmodelled stack.
pub fn item_stack_from_nbt(tag: &composter_nbt::Tag) -> Option<composter_world::ItemStack> {
    match item_nbt::decode_stack(tag) {
        Ok(item_nbt::Decoded::Stack(stack)) => Some(stack),
        _ => None,
    }
}

/// A stack as `{id, count, components?}` (`ItemStack.CODEC`).
pub fn item_stack_to_nbt(stack: &composter_world::ItemStack) -> Option<composter_nbt::Compound> {
    item_nbt::encode_stack(stack, None)
}

/// A block state as written by `BlockState.CODEC` (`{Name, Properties?}`) or a bare block id.
pub fn block_state_from_nbt(tag: &composter_nbt::Tag) -> Option<composter_world::BlockState> {
    chunk_nbt::block_state_from_tag(tag, &mut None).ok()
}

/// A block state as `{Name, Properties?}` (`BlockState.CODEC`: every property when it has any).
pub fn block_state_to_nbt(state: composter_world::BlockState) -> composter_nbt::Compound {
    let name = composter_data::blocks::name(state).unwrap_or("minecraft:air");
    let mut c = composter_nbt::Compound::new();
    c.insert("Name", name);
    let mut props = composter_nbt::Compound::new();
    for (key, value) in composter_data::blocks::properties(state) {
        props.insert(key, value);
    }
    if !props.0.is_empty() {
        c.insert("Properties", composter_nbt::Tag::Compound(props));
    }
    c
}
