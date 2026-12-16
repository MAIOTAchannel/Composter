//! Structure blocks and jigsaw blocks (`StructureBlock`, `StructureBlockEntity`, `JigsawBlock`,
//! `JigsawBlockEntity`) and their edit packets.
//!
//! * `set_structure_block` stores the screen's settings in the block entity (the mode also sets
//!   the block state, flag 2: no neighbour updates) and then does what the update type asks:
//!   `SAVE_AREA` (SAVE mode only) fills a template from the world and writes it to
//!   `<world>/generated/<namespace>/structure/<path>.nbt` (gzip NBT, `StructureTemplateManager.save`),
//!   `LOAD_AREA` places the template when its size equals the block's size and otherwise only
//!   adopts the template's size, `SCAN_AREA` detects the size from the CORNER blocks with the
//!   same name within 80 blocks (`getEnclosingBoundingBox`).
//! * A rising redstone edge triggers the block (`StructureBlock.neighborChanged`): SAVE keeps the
//!   template in memory only, LOAD places it, CORNER forgets the cached template.
//! * Templates are the vanilla file format, see [`super::structures`]; a name resolves through
//!   the in-memory repository, the world's `generated/` folder, an enabled data pack and the
//!   built-in data, in this order of `StructureTemplateManager`'s sources.
//! * `set_jigsaw_block` stores the fields; `jigsaw_generate` runs `JigsawPlacement.generateJigsaw`
//!   from the position in front of the block through the generator (see `/place jigsaw`).
//! * Every packet needs an operator in creative mode (`Player.canUseGameMasterBlocks`).

use std::io::{Read, Write};
use std::path::PathBuf;

use composter_blocks::redstone;
use composter_data::blocks;
use composter_world::{BlockEntity, BlockPos, BlockState, PlaceRequest, StructureBlock, StructureMode};
use composter_worldgen::vanilla::structure::template::{Mirror, Rotation, Template};

use super::Game;
use super::structures::PlaceOptions;
use crate::session::{JigsawBlockEdit, StructureAction, StructureBlockEdit, ViewUpdate};

/// `StructureBlockEntity.SCAN_CORNER_BLOCKS_RANGE`.
const SCAN_RANGE: i32 = 80;
/// The most levels the jigsaw screen offers.
const MAX_JIGSAW_LEVELS: i32 = 20;

/// `Identifier.tryParse` for a structure name: `namespace:path` or `path` (namespace
/// `minecraft`). `None` for an invalid name.
pub(super) fn parse_structure_name(name: &str) -> Option<String> {
    let (namespace, path) = name.split_once(':').unwrap_or(("minecraft", name));
    let ns_ok = !namespace.is_empty()
        && namespace
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-.".contains(&b));
    let path_ok = !path.is_empty()
        && path
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-./".contains(&b));
    (ns_ok && path_ok).then(|| format!("{namespace}:{path}"))
}

/// The file of a structure under the world's `generated/` folder, `None` for a name that is not
/// portable (`TemplatePathFactory.createAndValidatePathToStructure`).
fn generated_file(world: &std::path::Path, id: &str) -> Option<PathBuf> {
    let (namespace, path) = id.split_once(':')?;
    if !portable_part(namespace) {
        return None;
    }
    let mut file = world.join("generated").join(namespace).join("structure");
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        if parts.peek().is_none() {
            let name = format!("{part}.nbt");
            if !portable_part(&name) {
                return None;
            }
            file.push(name);
        } else {
            if !portable_part(part) {
                return None;
            }
            file.push(part);
        }
    }
    Some(file)
}

/// `FileUtil.isPathPartPortable`: no trailing dot and no reserved Windows device name (case
/// insensitive, with or without an extension).
pub(super) fn portable_part(part: &str) -> bool {
    if part.ends_with('.') {
        return false;
    }
    let base = part.split('.').next().unwrap_or(part).to_ascii_uppercase();
    let reserved = matches!(base.as_str(), "COM" | "CLOCK$" | "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && matches!(base.as_bytes()[3], b'1'..=b'9'));
    !reserved
}

fn structure_entity(game: &Game, pos: BlockPos) -> Option<&StructureBlock> {
    match game.chunks.entity(pos)? {
        BlockEntity::Structure(s) => Some(s),
        _ => None,
    }
}

fn structure_mode_state(state: BlockState, mode: StructureMode) -> Option<BlockState> {
    let props: Vec<(&str, &str)> = blocks::properties(state)
        .map(|(k, v)| if k == "mode" { (k, mode.name()) } else { (k, v) })
        .collect();
    blocks::state_from_properties(blocks::name(state)?, &props)
}

impl Game {
    fn structure_mut(&mut self, pos: BlockPos) -> Option<&mut StructureBlock> {
        match self.chunks.entity_mut(pos)? {
            BlockEntity::Structure(s) => Some(s),
            _ => None,
        }
    }

    /// `StructureTemplateManager.get`: the cached template, else one of the sources (cached).
    fn structure_template(&mut self, id: &str) -> Option<Vec<u8>> {
        if let Some(bytes) = self.structure_templates.get(id) {
            return Some(bytes.clone());
        }
        let mut bytes = None;
        if let Some(world) = self.world_folder()
            && let Some(file) = generated_file(&world, id)
            && let Ok(raw) = std::fs::read(file)
        {
            let mut out = Vec::new();
            if flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut out).is_ok() {
                bytes = Some(out);
            }
        }
        let bytes = bytes.or_else(|| self.api_structure_resource(id))?;
        self.structure_templates.insert(id.to_owned(), bytes.clone());
        Some(bytes)
    }

    /// `StructureBlockEntity.saveStructure(boolean)`: the template is made from the world and
    /// kept; `to_disk` writes it to the `generated/` folder.
    fn save_structure_template(&mut self, pos: BlockPos, to_disk: bool) -> bool {
        let Some(s) = structure_entity(self, pos).cloned() else {
            return false;
        };
        let Some(id) = parse_structure_name(&s.name).filter(|_| !s.name.is_empty()) else {
            return false;
        };
        let min = BlockPos::new(
            pos.x + s.offset[0],
            pos.y + s.offset[1],
            pos.z + s.offset[2],
        );
        let size = (s.size[0], s.size[1], s.size[2]);
        let bytes = if size.0 < 1 || size.1 < 1 || size.2 < 1 {
            // `getOrCreate` + `fillFromWorld` does nothing for an empty area: an existing template
            // is saved again unchanged, a new one stays empty.
            if let Some(existing) = self.structure_template(&id) {
                existing
            } else {
            let mut root = composter_nbt::Compound::new();
            root.insert("size", composter_nbt::Tag::List(vec![0.into(), 0.into(), 0.into()]));
            root.insert("entities", composter_nbt::Tag::List(Vec::new()));
            root.insert("blocks", composter_nbt::Tag::List(Vec::new()));
            root.insert("palette", composter_nbt::Tag::List(Vec::new()));
            root.insert("DataVersion", composter_anvil::DATA_VERSION);
            let mut out = Vec::new();
            if composter_nbt::write_named("", &composter_nbt::Tag::Compound(root), &mut out).is_err() {
                return false;
            }
            out
            }
        } else {
            match self.api_structure_fill(min, size, !s.ignore_entities) {
                Some(bytes) => bytes,
                None => return false,
            }
        };
        self.structure_templates.insert(id.clone(), bytes.clone());
        if !to_disk {
            return true;
        }
        let Some(file) = self
            .world_folder()
            .and_then(|world| generated_file(&world, &id))
        else {
            return false;
        };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            gz.write_all(&bytes)?;
            std::fs::write(&file, gz.finish()?)
        };
        match write() {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, structure = %id, "failed to save a structure");
                false
            }
        }
    }

    /// `StructureBlockEntity.loadStructureInfo` and `placeStructure`: adopt the template's size
    /// and place it.
    fn place_structure_block(&mut self, pos: BlockPos, bytes: &[u8]) {
        let Some(template) = Template::parse(bytes) else {
            return;
        };
        let Some(s) = structure_entity(self, pos).cloned() else {
            return;
        };
        let size = [template.size.0, template.size.1, template.size.2];
        if let Some(entity) = self.structure_mut(pos) {
            entity.size = size;
        }
        let origin = BlockPos::new(
            pos.x + s.offset[0],
            pos.y + s.offset[1],
            pos.z + s.offset[2],
        );
        // `createRandom`: seed 0 means "random".
        let seed = if s.seed == 0 {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.as_millis() as i64)
        } else {
            s.seed
        };
        let rotation = match s.rotation {
            composter_world::BlockRotation::None => "NONE",
            composter_world::BlockRotation::Clockwise90 => "CLOCKWISE_90",
            composter_world::BlockRotation::Clockwise180 => "CLOCKWISE_180",
            composter_world::BlockRotation::CounterClockwise90 => "COUNTERCLOCKWISE_90",
        };
        let opts = PlaceOptions {
            rotation: Rotation::from_name(rotation),
            mirror: Mirror::from_name(s.mirror.legacy_name()),
            palette: -1,
            integrity: s.integrity(),
            seed,
            entities: !s.ignore_entities,
        };
        self.api_structure_place(bytes, origin, &opts);
    }

    /// `StructureBlockEntity.detectSize`.
    fn detect_structure_size(&mut self, pos: BlockPos) -> bool {
        let Some(s) = structure_entity(self, pos).cloned() else {
            return false;
        };
        if s.mode != StructureMode::Save {
            return false;
        }
        let name = parse_structure_name(&s.name);
        let mut corners = 0;
        let mut lo = [i32::MAX; 3];
        let mut hi = [i32::MIN; 3];
        let (c0, c1) = (
            BlockPos::new(pos.x - SCAN_RANGE, pos.y, pos.z - SCAN_RANGE).chunk(),
            BlockPos::new(pos.x + SCAN_RANGE, pos.y, pos.z + SCAN_RANGE).chunk(),
        );
        for cx in c0.x..=c1.x {
            for cz in c0.z..=c1.z {
                let Some(chunk) = self.chunks.get(composter_world::ChunkPos { x: cx, z: cz }) else {
                    continue;
                };
                for (at, entity) in chunk.block_entities() {
                    let BlockEntity::Structure(other) = entity else {
                        continue;
                    };
                    if other.mode != StructureMode::Corner
                        || (at.x - pos.x).abs() > SCAN_RANGE
                        || (at.z - pos.z).abs() > SCAN_RANGE
                        || parse_structure_name(&other.name) != name
                    {
                        continue;
                    }
                    corners += 1;
                    for (axis, v) in [at.x, at.y, at.z].into_iter().enumerate() {
                        lo[axis] = lo[axis].min(v);
                        hi[axis] = hi[axis].max(v);
                    }
                }
            }
        }
        match corners {
            0 => return false,
            1 => {
                for (axis, v) in [pos.x, pos.y, pos.z].into_iter().enumerate() {
                    lo[axis] = lo[axis].min(v);
                    hi[axis] = hi[axis].max(v);
                }
            }
            _ => {}
        }
        let delta = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
        if delta.iter().any(|d| *d <= 1) {
            return false;
        }
        if let Some(entity) = self.structure_mut(pos) {
            entity.offset = [lo[0] - pos.x + 1, lo[1] - pos.y + 1, lo[2] - pos.z + 1];
            entity.size = [delta[0] - 1, delta[1] - 1, delta[2] - 1];
        }
        true
    }

    /// `StructureBlock.setPlacedBy` (`createdBy`): the author is the placing player.
    pub(in crate::game) fn structure_block_placed(&mut self, i: usize, pos: BlockPos) {
        if !self.chunks.ensure_data_entity(pos) {
            return;
        }
        let name = self.players[i].profile.name.clone();
        if let Some(s) = self.structure_mut(pos) {
            s.author = name;
        }
    }

    /// `StructureBlock.neighborChanged`.
    pub(in crate::game) fn structure_block_neighbor_changed(&mut self, pos: BlockPos) {
        if !self.chunks.ensure_data_entity(pos) {
            return;
        }
        let signal = redstone::has_neighbor_signal(self, pos);
        let Some(s) = structure_entity(self, pos).cloned() else {
            return;
        };
        if signal && !s.powered {
            if let Some(entity) = self.structure_mut(pos) {
                entity.powered = true;
            }
            match s.mode {
                StructureMode::Save => {
                    self.save_structure_template(pos, false);
                }
                StructureMode::Load => {
                    if let Some(id) = parse_structure_name(&s.name).filter(|_| !s.name.is_empty())
                        && let Some(bytes) = self.structure_template(&id)
                    {
                        self.place_structure_block(pos, &bytes);
                    }
                }
                StructureMode::Corner => {
                    if let Some(id) = parse_structure_name(&s.name).filter(|_| !s.name.is_empty())
                    {
                        self.structure_templates.remove(&id);
                    }
                }
                StructureMode::Data => {}
            }
        } else if !signal && s.powered
            && let Some(entity) = self.structure_mut(pos)
        {
            entity.powered = false;
        }
    }

    /// `StructureBlock.useWithoutItem` / `JigsawBlock.useWithoutItem`: the screen is opened by the
    /// client; the server sends the current data so it shows the block's true settings.
    pub(in crate::game) fn use_structure_or_jigsaw(&mut self, i: usize, pos: BlockPos) -> bool {
        if !self.can_use_game_master_blocks(i) || !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        let (Some(entity), Some(state)) = (self.chunks.entity(pos).cloned(), self.block_at(pos))
        else {
            return false;
        };
        self.players[i].send(ViewUpdate::BlockEntity {
            pos,
            state,
            entity: std::sync::Arc::new(entity),
        });
        true
    }

    /// Only the actual editor may request a structure. Dimensions do not
    /// expose block/entity NBT. Export fails rather than silently discarding
    /// an unsupported block entity, entity, or alternate palette.
    pub(in crate::game) fn read_structure(
        &mut self, i: usize, pos: BlockPos, name: String, operation: crate::session::StructureRead,
    ) {
        use crate::session::{StructureRead, StructureSnapshot};
        let query = operation == StructureRead::Query;
        let snapshot = (|| {
            if self.players[i].profile.edition != crate::session::Edition::Bedrock
                || !self.can_use_game_master_blocks(i) || !self.player_within_reach(i, pos)
                || !self.chunks.ensure_data_entity(pos) || structure_entity(self, pos).is_none()
            {
                return None;
            }
            let id = parse_structure_name(&name)?;
            let mut origin = [0; 3];
            let bytes = match operation {
                StructureRead::Query | StructureRead::ExportSaved { .. } => self.structure_template(&id)?,
                StructureRead::ExportArea { size, offset, include_entities } => {
                    if !size.iter().all(|n| (1..=48).contains(n))
                        || !offset.iter().all(|n| (-48..=48).contains(n))
                        || size.iter().product::<i32>() > 32768
                    { return None; }
                    origin = [pos.x.checked_add(offset[0])?, pos.y.checked_add(offset[1])?, pos.z.checked_add(offset[2])?];
                    let start = BlockPos::new(origin[0], origin[1], origin[2]);
                    self.api_structure_fill(start, (size[0], size[1], size[2]), include_entities)?
                }
            };
            let template = Template::parse(&bytes)?;
            let (x, y, z) = template.size;
            let size = [x, y, z];
            if !size.iter().all(|n| (1..=48).contains(n)) { return None; }
            let mut actors = std::collections::BTreeMap::new();
            let blocks = if query { None } else {
                if x * y * z > 32768 || template.palettes.len() != 1
                    || (!template.entities.is_empty() && !matches!(operation,
                        StructureRead::ExportSaved { include_entities: false }))
                { return None; }
                let entries = template.palettes.first()?;
                if entries.len() > (x * y * z) as usize { return None; }
                let mut blocks = Vec::with_capacity(entries.len());
                for b in entries {
                    let (bx, by, bz) = b.pos;
                    if !(0..x).contains(&bx) || !(0..y).contains(&by)
                        || !(0..z).contains(&bz) { return None; }
                    let state = BlockState(u32::from(b.state));
                    let at = [bx, by, bz];
                    if let Some(nbt) = &b.nbt {
                        let kind = blocks::block_entity_type(state)?;
                        // Only typed display/connector data: no inventories, commands,
                        // loot or arbitrary Java tags. Bound the work of decoding
                        // the detached actors separately from the volume limit.
                        if actors.len() >= 128 || !matches!(kind,
                            "minecraft:sign" | "minecraft:hanging_sign" | "minecraft:bell"
                            | "minecraft:jigsaw")
                            || nbt.get_str("id").is_some_and(|id| id != kind)
                        { return None; }
                        if kind == "minecraft:jigsaw" {
                            // Do not let the tolerant save decoder turn invalid
                            // connector data into fallback IDs in an export.
                            for key in ["name", "target", "pool", "final_state"] {
                                if nbt.get(key).is_some() {
                                    let text = nbt.get_str(key)?;
                                    if text.len() > 256 || parse_structure_name(text).is_none() {
                                        return None;
                                    }
                                }
                            }
                            if nbt.get("joint").is_some() {
                                composter_world::JigsawJoint::from_name(nbt.get_str("joint")?)?;
                            }
                        }
                        let actor = composter_anvil::block_entity_from_nbt(state, nbt)?;
                        if !matches!(actor, BlockEntity::Sign(_) | BlockEntity::Bell | BlockEntity::Jigsaw(_))
                            || actors.insert(at, actor).is_some()
                        { return None; }
                    }
                    blocks.push((at, state));
                }
                Some(blocks)
            };
            Some(std::sync::Arc::new(StructureSnapshot { size, origin, blocks, actors }))
        })();
        self.players[i].send(ViewUpdate::StructureReadResult { name, query, snapshot });
    }

    /// `ServerGamePacketListenerImpl.handleSetStructureBlock`.
    pub(in crate::game) fn set_structure_block(&mut self, i: usize, edit: StructureBlockEdit) {
        if !self.can_use_game_master_blocks(i)
            || (self.players[i].profile.edition == crate::session::Edition::Bedrock
                && !self.player_within_reach(i, edit.pos))
        {
            return;
        }
        let pos = edit.pos;
        if !self.chunks.ensure_data_entity(pos) || structure_entity(self, pos).is_none() {
            return;
        }
        if let Some(state) = self.block_at(pos)
            && blocks::name(state) == Some("minecraft:structure_block")
            && let Some(new) = structure_mode_state(state, edit.mode)
            && new != state
        {
            self.write_block(pos, new, false);
        }
        if let Some(s) = self.structure_mut(pos) {
            s.mode = edit.mode;
            s.name = parse_structure_name(&edit.name).unwrap_or_default();
            s.offset = edit.offset;
            s.size = edit.size;
            s.mirror = edit.mirror;
            s.rotation = edit.rotation;
            s.metadata = edit.metadata.clone();
            s.ignore_entities = edit.ignore_entities;
            s.strict = edit.strict;
            s.show_air = edit.show_air;
            s.show_bounding_box = edit.show_bounding_box;
            s.set_integrity(edit.integrity);
            s.seed = edit.seed;
        }
        let named = parse_structure_name(&edit.name);
        let reply = |game: &mut Self, text: String| {
            game.players[i].send(ViewUpdate::SystemMessage(text));
        };
        match named {
            Some(id) => {
                let mode = edit.mode;
                match edit.action {
                    StructureAction::SaveArea | StructureAction::SaveToMemory => {
                        let disk = edit.action == StructureAction::SaveArea;
                        let ok = mode == StructureMode::Save && self.save_structure_template(pos, disk);
                        reply(
                            self,
                            if ok {
                                format!("Structure saved as '{id}'")
                            } else {
                                format!("Unable to save structure '{id}'")
                            },
                        );
                    }
                    StructureAction::LoadArea => {
                        let template = (mode == StructureMode::Load)
                            .then(|| self.structure_template(&id))
                            .flatten();
                        match template {
                            None => reply(self, format!("Structure '{id}' is not available")),
                            Some(bytes) => {
                                let same = Template::parse(&bytes).is_some_and(|t| {
                                    structure_entity(self, pos).is_some_and(|s| {
                                        s.size == [t.size.0, t.size.1, t.size.2]
                                    })
                                });
                                if same {
                                    self.place_structure_block(pos, &bytes);
                                    reply(self, format!("Structure loaded from '{id}'"));
                                } else {
                                    // `loadStructureInfo`: only the size is adopted.
                                    if let Some(t) = Template::parse(&bytes)
                                        && let Some(s) = self.structure_mut(pos)
                                    {
                                        s.size = [t.size.0, t.size.1, t.size.2];
                                    }
                                    reply(self, format!("Structure '{id}' position prepared"));
                                }
                            }
                        }
                    }
                    StructureAction::ScanArea => {
                        let ok = self.detect_structure_size(pos);
                        reply(
                            self,
                            if ok {
                                format!("Size successfully detected for '{id}'")
                            } else {
                                "Unable to detect structure size. Add corners with matching structure names"
                                    .to_owned()
                            },
                        );
                    }
                    StructureAction::UpdateData => {}
                }
            }
            None => reply(self, format!("Invalid structure name '{}'", edit.name)),
        }
        self.send_block_entity(pos);
    }

    /// `handleSetJigsawBlock`.
    pub(in crate::game) fn set_jigsaw_block(&mut self, i: usize, edit: JigsawBlockEdit) {
        if !self.can_use_game_master_blocks(i) {
            return;
        }
        let pos = edit.pos;
        if !self.chunks.ensure_data_entity(pos) {
            return;
        }
        if let Some(BlockEntity::Jigsaw(j)) = self.chunks.entity_mut(pos) {
            j.name = edit.name;
            j.target = edit.target;
            j.pool = edit.pool;
            j.final_state = edit.final_state;
            j.joint = edit.joint;
            j.placement_priority = edit.placement_priority;
            j.selection_priority = edit.selection_priority;
        } else {
            return;
        }
        self.send_block_entity(pos);
    }

    /// `handleJigsawGenerate` (`JigsawBlockEntity.generate`): the structure grows from the block
    /// in front of the jigsaw. The levels are limited to what the screen offers; the generator does
    /// honours `keep_jigsaws`.
    pub(in crate::game) fn jigsaw_generate(&mut self, i: usize, pos: BlockPos, levels: i32, keep: bool) {
        if !self.can_use_game_master_blocks(i) || !self.chunks.ensure_data_entity(pos) {
            return;
        }
        let Some(BlockEntity::Jigsaw(j)) = self.chunks.entity(pos).cloned() else {
            return;
        };
        let Some(state) = self.block_at(pos) else {
            return;
        };
        let front = blocks::properties(state)
            .find(|p| p.0 == "orientation")
            .and_then(|(_, v)| v.split('_').next())
            .map_or(composter_world::Face::North, |v| match v {
                "down" => composter_world::Face::Down,
                "up" => composter_world::Face::Up,
                "south" => composter_world::Face::South,
                "west" => composter_world::Face::West,
                "east" => composter_world::Face::East,
                _ => composter_world::Face::North,
            });
        let at = front.offset(pos);
        let request = PlaceRequest::Jigsaw {
            pool: j.pool.clone(),
            target: j.target.clone(),
            max_depth: levels.clamp(0, MAX_JIGSAW_LEVELS),
            keep_jigsaws: keep,
        };
        let generator = self.generator.clone();
        let seed = self.rng.next_u64() as i64;
        let output = {
            let world = super::commands::place::LiveWorld {
                chunks: &self.chunks,
                y_range: self.chunks.y_range,
            };
            generator.place(&request, (at.x, at.y, at.z), seed, &world)
        };
        let Ok(output) = output else {
            return;
        };
        let changes: Vec<(BlockPos, BlockState)> = output
            .blocks
            .iter()
            .map(|&((x, y, z), state)| (BlockPos::new(x, y, z), BlockState(state)))
            .filter(|&(p, state)| self.block_at(p).is_some_and(|old| old != state))
            .collect();
        self.apply_block_changes(&changes, super::blocks::ContainerFate::Discard);
        self.place_loot_containers(&output.block_entities);
    }
}

impl Game {
    /// `structblock_get x y z` and `structblock_set x y z key value...`: the structure block's block entity for the
    /// plugin API (`org.bukkit.block.Structure`).
    ///
    /// `get` answers `[name, author, metadata, offset x y z, size x y z, rotation, mirror, mode, ignore entities,
    /// show air, show bounding box, integrity, seed, powered]` (enums by ordinal, flags 0/1). `set` takes one of `name`,
    /// `author`, `metadata`, `offset` (3 values), `size` (3), `rotation`, `mirror`, `mode`, `ignore_entities`,
    /// `show_air`, `show_bounding_box`, `integrity`, `seed`; the clients get the block entity again.
    pub(super) fn structure_block_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        let n = |i: usize| a.get(i).and_then(|s| s.parse::<i32>().ok());
        let pos = BlockPos::new(n(0)?, n(1)?, n(2)?);
        if !self.in_world_height(pos) || !self.chunks.ensure_data_entity(pos) {
            return None;
        }
        let flag = |b: bool| i32::from(b).to_string();
        if op == "structblock_get" {
            let s = structure_entity(self, pos)?;
            return Some(vec![
                s.name.clone(),
                s.author.clone(),
                s.metadata.clone(),
                s.offset[0].to_string(),
                s.offset[1].to_string(),
                s.offset[2].to_string(),
                s.size[0].to_string(),
                s.size[1].to_string(),
                s.size[2].to_string(),
                s.rotation.ordinal().to_string(),
                s.mirror.ordinal().to_string(),
                s.mode.ordinal().to_string(),
                flag(s.ignore_entities),
                flag(s.show_air),
                flag(s.show_bounding_box),
                s.integrity().to_string(),
                s.seed.to_string(),
                flag(s.powered),
            ]);
        }
        structure_entity(self, pos)?;
        let key = a.get(3)?.as_str();
        let text = a.get(4).map(String::as_str).unwrap_or("");
        let vec3 = |i: usize| -> Option<[i32; 3]> { Some([n(i)?, n(i + 1)?, n(i + 2)?]) };
        // Same limits as the screen: offsets of +-48 and sizes of 1..=48 (`StructureBlockEntity.MAX_*`).
        match key {
            "mode" => {
                let mode = StructureMode::from_ordinal(text.parse().ok()?)?;
                if let Some(state) = self.block_at(pos)
                    && blocks::name(state) == Some("minecraft:structure_block")
                    && let Some(new) = structure_mode_state(state, mode)
                    && new != state
                {
                    self.write_block(pos, new, false);
                }
                self.structure_mut(pos)?.mode = mode;
            }
            "name" => self.structure_mut(pos)?.name = text.to_owned(),
            "author" => self.structure_mut(pos)?.author = text.to_owned(),
            "metadata" => self.structure_mut(pos)?.metadata = text.to_owned(),
            "offset" => {
                let v = vec3(4)?;
                if v.iter().any(|c| !(-48..=48).contains(c)) {
                    return None;
                }
                self.structure_mut(pos)?.offset = v;
            }
            "size" => {
                let v = vec3(4)?;
                if v.iter().any(|c| !(0..=48).contains(c)) {
                    return None;
                }
                self.structure_mut(pos)?.size = v;
            }
            "rotation" => self.structure_mut(pos)?.rotation = composter_world::BlockRotation::from_ordinal(text.parse().ok()?),
            "mirror" => self.structure_mut(pos)?.mirror = composter_world::BlockMirror::from_ordinal(text.parse().ok()?)?,
            "ignore_entities" => self.structure_mut(pos)?.ignore_entities = text == "1",
            "show_air" => self.structure_mut(pos)?.show_air = text == "1",
            "show_bounding_box" => self.structure_mut(pos)?.show_bounding_box = text == "1",
            "integrity" => {
                let v: f32 = text.parse().ok().filter(|v: &f32| v.is_finite())?;
                self.structure_mut(pos)?.set_integrity(v.clamp(0.0, 1.0));
            }
            "seed" => self.structure_mut(pos)?.seed = text.parse().ok()?,
            _ => return None,
        }
        self.send_block_entity(pos);
        Some(Vec::new())
    }
}
