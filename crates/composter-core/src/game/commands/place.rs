//! `/place feature|jigsaw|structure|template` (`PlaceCommand`).
//!
//! The generator computes the writes against a read-only view of the live blocks
//! ([`ChunkGenerator::place`]); this module applies them through the ordinary block API, so
//! clients are updated, neighbours react and the chunks become dirty.

mod containers;

use composter_world::{
    BlockPos, BlockState, PlaceError, PlaceRequest, PlaceWorld,
};

use super::syntax::{INCOMPLETE, INCORRECT};
use super::{CommandSource, Game};
use crate::game::blocks::ContainerFate;
use crate::game::chunks::ChunkCache;

/// A read-only view of the loaded chunks.
pub(in crate::game) struct LiveWorld<'a> {
    pub(in crate::game) chunks: &'a ChunkCache,
    pub(in crate::game) y_range: (i32, i32),
}

impl PlaceWorld for LiveWorld<'_> {
    fn is_loaded(&self, cx: i32, cz: i32) -> bool {
        self.chunks.is_loaded(composter_world::ChunkPos { x: cx, z: cz })
    }

    fn biome(&self, x: i32, y: i32, z: i32) -> Option<&str> {
        if !(self.y_range.0..self.y_range.1).contains(&y) {
            return None;
        }
        let chunk = self.chunks.get(composter_world::ChunkPos { x: x >> 4, z: z >> 4 })?;
        chunk.biome_at((x & 15) as usize, y, (z & 15) as usize)
    }

    fn block(&self, x: i32, y: i32, z: i32) -> Option<u32> {
        if !(self.y_range.0..self.y_range.1).contains(&y) {
            return None;
        }
        let chunk = self.chunks.get(composter_world::ChunkPos { x: x >> 4, z: z >> 4 })?;
        Some(chunk.get_block((x & 15) as usize, y, (z & 15) as usize).0)
    }
}

fn full_id(id: &str) -> String {
    if id.contains(':') { id.to_owned() } else { format!("minecraft:{id}") }
}

const NOT_LOADED: &str = "That position is not loaded";

impl Game {
    pub(in crate::game) fn cmd_place(&mut self, source: CommandSource, rest: &str) {
        match self.place(source, rest) {
            Ok(text) => {
                self.reply_success(source, text, true);
                self.finish(1, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn place(&mut self, source: CommandSource, rest: &str) -> Result<String, String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let Some((kind, args)) = words.split_first() else {
            return Err(INCOMPLETE.to_owned());
        };
        let exec = self.ctx(source);
        let here = BlockPos::new(
            exec.pos.x.floor() as i32,
            exec.pos.y.floor() as i32,
            exec.pos.z.floor() as i32,
        );
        // `BlockPosArgument.getLoadedBlockPos`.
        let position = |tokens: &[&str]| -> Result<BlockPos, String> {
            if tokens.is_empty() {
                return Ok(here);
            }
            if tokens.len() < 3 {
                return Err(INCOMPLETE.to_owned());
            }
            let pos = self.exec_block_pos(&exec, tokens)?;
            if exec.dim != self.dim || !self.chunks.is_loaded(pos.chunk()) {
                return Err(NOT_LOADED.to_owned());
            }
            Ok(pos)
        };
        let (request, pos, label) = match (*kind, args) {
            ("feature", []) | ("jigsaw", [] | [_] | [_, _]) | ("structure", []) | ("template", []) => {
                return Err(INCOMPLETE.to_owned());
            }
            ("feature", [id, at @ ..]) if at.len() <= 3 => {
                let id = full_id(id);
                (PlaceRequest::Feature { id: id.clone() }, position(at)?, id)
            }
            ("jigsaw", [pool, target, depth, at @ ..]) if at.len() <= 3 => {
                let max_depth: i32 = depth.parse().map_err(|_| INCORRECT.to_owned())?;
                if !(1..=20).contains(&max_depth) {
                    return Err(format!(
                        "Integer must be between 1 and 20, found {max_depth}"
                    ));
                }
                let request = PlaceRequest::Jigsaw {
                    pool: full_id(pool),
                    target: full_id(target),
                    max_depth,
                    keep_jigsaws: false,
                };
                (request, position(at)?, String::new())
            }
            ("structure", [id, at @ ..]) if at.len() <= 3 => {
                let id = full_id(id);
                (PlaceRequest::Structure { id: id.clone() }, position(at)?, id)
            }
            ("template", [id, rest @ ..]) => {
                let name = full_id(id);
                let label = name.clone();
                let at = rest.get(..3).unwrap_or(rest);
                let pos = position(at)?;
                let tail = rest.get(3..).unwrap_or(&[]);
                let rotation = match tail.first().copied() {
                    None | Some("none") => "NONE",
                    Some("clockwise_90") => "CLOCKWISE_90",
                    Some("clockwise_180") => "CLOCKWISE_180",
                    Some("counterclockwise_90") => "COUNTERCLOCKWISE_90",
                    Some(_) => return Err(INCORRECT.to_owned()),
                };
                let mirror = match tail.get(1).copied() {
                    None | Some("none") => "NONE",
                    Some("left_right") => "LEFT_RIGHT",
                    Some("front_back") => "FRONT_BACK",
                    Some(_) => return Err(INCORRECT.to_owned()),
                };
                let integrity = match tail.get(2) {
                    None => 1.0,
                    Some(text) => match text.parse::<f32>() {
                        Ok(v) if (0.0..=1.0).contains(&v) => v,
                        _ => return Err(INCORRECT.to_owned()),
                    },
                };
                let seed = match tail.get(3) {
                    None => 0,
                    Some(text) => text.parse::<i32>().map_err(|_| INCORRECT.to_owned())?,
                };
                let strict = match tail.get(4).copied() {
                    None => false,
                    Some("strict") if tail.len() == 5 => true,
                    Some(_) => return Err(INCORRECT.to_owned()),
                };
                let request = PlaceRequest::Template {
                    name,
                    rotation: rotation.to_owned(),
                    mirror: mirror.to_owned(),
                    integrity,
                    seed,
                    strict,
                };
                (request, pos, label)
            }
            _ => return Err(INCORRECT.to_owned()),
        };
        if exec.dim != self.dim {
            return Err(NOT_LOADED.to_owned());
        }
        let generator = self.generator.clone();
        let seed = self.rng.next_u64() as i64;
        let output = {
            let world = LiveWorld { chunks: &self.chunks, y_range: self.chunks.y_range };
            generator.place(&request, (pos.x, pos.y, pos.z), seed, &world)
        };
        let mut output = match output {
            Ok(output) => output,
            Err(PlaceError::NotLoaded) => return Err(NOT_LOADED.to_owned()),
            Err(PlaceError::Unsupported) => {
                return Err(match request {
                    PlaceRequest::Feature { .. } => "Failed to place feature",
                    PlaceRequest::Jigsaw { .. } => "Failed to generate jigsaw",
                    PlaceRequest::Structure { .. } => "Failed to place structure",
                    PlaceRequest::Template { .. } => "Failed to place template",
                }
                .to_owned());
            }
            Err(PlaceError::Unknown(id)) => {
                return Err(match request {
                    PlaceRequest::Feature { .. } => format!("There is no feature with type \"{id}\""),
                    PlaceRequest::Jigsaw { .. } => {
                        format!("There is no template pool with type \"{id}\"")
                    }
                    PlaceRequest::Structure { .. } => {
                        format!("There is no structure with type \"{id}\"")
                    }
                    PlaceRequest::Template { .. } => format!("There is no template with ID \"{id}\""),
                });
            }
            Err(PlaceError::Failed) => {
                return Err(match request {
                    PlaceRequest::Feature { .. } => "Failed to place feature",
                    PlaceRequest::Jigsaw { .. } => "Failed to generate jigsaw",
                    PlaceRequest::Structure { .. } => "Failed to place structure",
                    PlaceRequest::Template { .. } => "Failed to place template",
                }
                .to_owned());
            }
        };
        // A command must not create a chunk to receive a detached template mob.
        if output.template_mobs.iter().any(|mob| {
            !self.in_world_height(mob.at()) || !self.chunks.is_loaded(mob.at().chunk())
        }) {
            return Err(NOT_LOADED.to_owned());
        }
        let containers = containers::prepare(self, &mut output)
            .ok_or_else(|| "Invalid structure container data".to_owned())?;
        let changes: Vec<(BlockPos, BlockState)> = output
            .blocks
            .iter()
            .map(|&((x, y, z), state)| (BlockPos::new(x, y, z), BlockState(state)))
            .filter(|&(at, state)| self.block_at(at).is_some_and(|old| old != state))
            .collect();
        self.apply_block_changes(&changes, ContainerFate::Discard);
        self.place_loot_containers(&output.block_entities);
        containers::apply(self, containers);
        self.place_biomes(&output.biomes);
        for mob in output.template_mobs {
            let mut raw = mob.data().clone();
            let uuid = self.rng.uuid().as_u128();
            raw.insert("UUID", composter_nbt::Tag::IntArray(vec![
                (uuid >> 96) as i32, (uuid >> 64) as i32, (uuid >> 32) as i32, uuid as i32,
            ]));
            self.restore_record(composter_anvil::entity_from_nbt(&raw));
        }
        let (x, y, z) = (pos.x, pos.y, pos.z);
        Ok(match request {
            PlaceRequest::Feature { .. } => format!("Placed \"{label}\" at {x}, {y}, {z}"),
            PlaceRequest::Jigsaw { .. } => format!("Generated jigsaw at {x}, {y}, {z}"),
            PlaceRequest::Structure { .. } => {
                format!("Generated structure \"{label}\" at {x}, {y}, {z}")
            }
            PlaceRequest::Template { .. } => format!("Loaded template \"{label}\" at {x}, {y}, {z}"),
        })
    }

    /// Apply detached /place transformer edits only to loaded cells. Publish one
    /// final biome update per changed chunk, not a full resend for every quart.
    fn place_biomes(&mut self, biomes: &[((i32, i32, i32), String)]) {
        if biomes.is_empty() {
            return;
        }
        let mut known = self.generator.biome_ids();
        if known.is_empty() {
            known = composter_worldgen::vanilla::biome::biome_names().to_vec();
        }
        let mut touched = std::collections::HashSet::new();
        for &((x, y, z), ref name) in biomes {
            let pos = BlockPos::new(x, y, z);
            if (x | y | z) & 3 != 0 || !self.in_world_height(pos)
                || !known.contains(name) || !self.chunks.is_loaded(pos.chunk())
            {
                continue;
            }
            if let Some(chunk) = self.chunks.edit(pos.chunk())
                && chunk.set_biome_at((x & 15) as usize, y, (z & 15) as usize, name)
            {
                touched.insert(pos.chunk());
            }
        }
        for pos in touched {
            let Some(chunk) = self.chunks.get(pos).cloned() else { continue };
            for player in &mut self.players {
                if player.sent_chunks.contains(&pos) {
                    player.send(Self::biome_update(player.profile.edition, &chunk));
                }
            }
        }
    }

    /// `CoreApi::place_feature`: places the configured feature `id` (a tree, a flower patch, ...) at `pos` in
    /// the current dimension exactly like `/place feature`, with the generator seed `seed`.
    pub(in crate::game) fn api_place_feature(&mut self, pos: BlockPos, id: &str, seed: i64) -> bool {
        if !self.chunks.is_loaded(pos.chunk()) {
            return false;
        }
        let request = PlaceRequest::Feature { id: full_id(id) };
        let generator = self.generator.clone();
        let output = {
            let world = LiveWorld { chunks: &self.chunks, y_range: self.chunks.y_range };
            generator.place(&request, (pos.x, pos.y, pos.z), seed, &world)
        };
        let Ok(output) = output else {
            return false;
        };
        let changes: Vec<(BlockPos, BlockState)> = output
            .blocks
            .iter()
            .map(|&((x, y, z), state)| (BlockPos::new(x, y, z), BlockState(state)))
            .filter(|&(at, state)| self.block_at(at).is_some_and(|old| old != state))
            .collect();
        self.apply_block_changes(&changes, ContainerFate::Discard);
        self.place_loot_containers(&output.block_entities);
        !changes.is_empty()
    }

    /// Gives the containers a placement made their loot table, the way the chunks of a
    /// generated structure get theirs.
    pub(in crate::game) fn place_loot_containers(&mut self, entities: &[((i32, i32, i32), composter_nbt::Compound)]) {
        for &((x, y, z), ref nbt) in entities {
            let Some(table) = nbt.get_str("LootTable") else { continue };
            let seed = match nbt.get("LootTableSeed") {
                Some(composter_nbt::Tag::Long(seed)) => *seed,
                _ => 0,
            };
            let pos = BlockPos::new(x, y, z);
            if !self.chunks.ensure_container(pos) {
                continue;
            }
            if let Some(composter_world::BlockEntity::Container { loot_table, .. }) =
                self.chunks.entity_mut(pos)
            {
                *loot_table = Some((table.to_owned(), seed));
            }
        }
    }
}
