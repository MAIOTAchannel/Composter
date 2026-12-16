//! Commands about the world and what is in it: `/locate`, `/forceload`, `/fillbiome`, `/enchant`,
//! `/attribute`, `/swing`, `/stopwatch`, `/return` and the profiler/transfer family.

mod poi;

use std::sync::Arc;

use composter_world::{BlockPos, ChunkGenerator, Dimension};

use super::effect::display_name;
use super::nbt::java_double;
use super::selector::Ent;
use super::{CommandSource, Game, split_first_token};
use crate::game::chunks::ChunkCache;
use crate::session::{Hand, Slot, ViewUpdate};

/// `ForceLoadCommand.MAX_CHUNK_LIMIT`.
const MAX_FORCELOAD_CHUNKS: i64 = 256;
/// `LocateCommand.MAX_STRUCTURE_SEARCH_RADIUS`.
const STRUCTURE_RADIUS_CHUNKS: i32 = 100;
/// `LocateCommand.MAX_BIOME_SEARCH_RADIUS`.
const BIOME_RADIUS: i32 = 6400;

const INCOMPLETE: &str = "Unknown or incomplete command, see below for error";
const INCORRECT: &str = "Incorrect argument for command";

/// Resolve a biome predicate once, even for /fillbiome volumes with many cells.
pub(super) enum BiomeFilter {
    Single(String),
    Tag(std::collections::HashSet<u16>),
}

impl BiomeFilter {
    pub(super) fn parse(spec: &str, names: &[String]) -> Result<Self, String> {
        use composter_worldgen::vanilla::{data::WorldgenData, structure::placement::biome_holder_set};
        if let Some(tag) = spec.strip_prefix('#') {
            let id = full_id(tag);
            let data = WorldgenData::embedded();
            if let Some(key) = id.strip_prefix("minecraft:")
                && data.raw(&format!("tags/worldgen/biome/{key}")).is_some()
            {
                let value = serde_json::Value::String(format!("#{id}"));
                return Ok(Self::Tag(biome_holder_set(data, &value)));
            }
            return Err(format!("Can't find tag '{id}' of type 'minecraft:worldgen/biome'"));
        }
        let id = full_id(spec);
        if names.contains(&id) {
            Ok(Self::Single(id))
        } else {
            Err(format!("Can't find element '{id}' of type 'minecraft:worldgen/biome'"))
        }
    }

    pub(super) fn matches(&self, current: &str) -> bool {
        match self {
            Self::Single(name) => name == current,
            Self::Tag(ids) => composter_worldgen::vanilla::biome::biome_id(current)
                .is_some_and(|id| ids.contains(&id)),
        }
    }
}

pub(super) fn full_id(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

/// Search a tag in one traversal instead of running a complete search for
/// every member. BiomeSource samples a horizontal spiral and alternating Ys.
fn locate_biome_tag(
    generator: &dyn ChunkGenerator,
    dim: Dimension,
    origin: BlockPos,
    filter: &BiomeFilter,
) -> Option<(BlockPos, String)> {
    let low = dim.min_y() + 1;
    let high = dim.min_y() + dim.height();
    let mut ys = Vec::new();
    if !(low..=high).contains(&origin.y) {
        return None;
    }
    ys.push(origin.y);
    for n in 1..=dim.height() / 64 {
        for y in [origin.y + n * 64, origin.y - n * 64] {
            if (low..=high).contains(&y) {
                ys.push(y);
            }
        }
    }
    let mut x = 0i32;
    let mut z = 0i32;
    let (mut dx, mut dz) = (0, -1);
    for _ in 0..(2 * (BIOME_RADIUS / 32) + 1).pow(2) {
        let bx = origin.x.checked_add(x * 32)?;
        let bz = origin.z.checked_add(z * 32)?;
        for &y in &ys {
            if let Some(name) = generator.biome_name_at(bx, y, bz)
                && filter.matches(&name)
            {
                return Some((BlockPos::new(bx, y, bz), name));
            }
        }
        if x == z || (x < 0 && x == -z) || (x > 0 && x == 1 - z) {
            (dx, dz) = (-dz, dx);
        }
        x += dx;
        z += dz;
    }
    None
}

/// `Enchantment.getFullname` level suffix.
fn roman(level: u32) -> String {
    const TABLE: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    if level == 0 || level > 10 {
        return level.to_string();
    }
    let mut left = level;
    let mut out = String::new();
    for (value, text) in TABLE {
        while left >= value {
            out.push_str(text);
            left -= value;
        }
    }
    out
}

/// What `Attributes.<name>` starts at for a player, and for a mob without its own value.
fn attribute_default(name: &str, player: bool) -> Option<f64> {
    Some(match name {
        "max_health" => 20.0,
        "movement_speed" => {
            if player {
                0.1
            } else {
                0.25
            }
        }
        "attack_damage" => {
            if player {
                1.0
            } else {
                2.0
            }
        }
        "attack_speed" => 4.0,
        "armor"
        | "armor_toughness"
        | "attack_knockback"
        | "knockback_resistance"
        | "luck"
        | "max_absorption"
        | "oxygen_bonus"
        | "water_movement_efficiency"
        | "movement_efficiency"
        | "mining_efficiency"
        | "explosion_knockback_resistance"
        | "spawn_reinforcements"
        | "sweeping_damage_ratio"
        | "bounciness" => 0.0,
        "follow_range" => 32.0,
        "flying_speed" => 0.4,
        "step_height" => 0.6,
        "jump_strength" => 0.42,
        "gravity" => 0.08,
        "safe_fall_distance" => 3.0,
        "fall_damage_multiplier"
        | "scale"
        | "burning_time"
        | "block_break_speed"
        | "friction_modifier"
        | "air_drag_modifier" => 1.0,
        "block_interaction_range" => 4.5,
        "entity_interaction_range" => 3.0,
        "submerged_mining_speed" => 0.2,
        "sneaking_speed" => 0.3,
        "camera_distance" => 4.0,
        "tempt_range" => 10.0,
        "name_tag_distance" | "below_name_distance" => 64.0,
        // A mob transmits nothing unless a command says so (`LivingEntity.createLivingAttributes`).
        "waypoint_transmit_range" | "waypoint_receive_range" => {
            if player {
                60_000_000.0
            } else {
                0.0
            }
        }
        _ => return None,
    })
}

pub(super) const ATTRIBUTES: &[&str] = &[
    "air_drag_modifier",
    "armor",
    "armor_toughness",
    "attack_damage",
    "attack_knockback",
    "attack_speed",
    "below_name_distance",
    "block_break_speed",
    "block_interaction_range",
    "bounciness",
    "burning_time",
    "camera_distance",
    "entity_interaction_range",
    "explosion_knockback_resistance",
    "fall_damage_multiplier",
    "flying_speed",
    "follow_range",
    "friction_modifier",
    "gravity",
    "jump_strength",
    "knockback_resistance",
    "luck",
    "max_absorption",
    "max_health",
    "mining_efficiency",
    "movement_efficiency",
    "movement_speed",
    "name_tag_distance",
    "oxygen_bonus",
    "safe_fall_distance",
    "scale",
    "sneaking_speed",
    "spawn_reinforcements",
    "step_height",
    "submerged_mining_speed",
    "sweeping_damage_ratio",
    "tempt_range",
    "water_movement_efficiency",
    "waypoint_receive_range",
    "waypoint_transmit_range",
];

/// The attributes a player has (`Player.createAttributes`); the rest "has no attribute".
fn player_has(name: &str) -> bool {
    !matches!(
        name,
        "follow_range"
            | "spawn_reinforcements"
            | "tempt_range"
            | "flying_speed"
            | "camera_distance"
            | "bounciness"
            | "friction_modifier"
            | "air_drag_modifier"
    )
}

fn mob_has(name: &str) -> bool {
    matches!(
        name,
        "max_health"
            | "movement_speed"
            | "attack_damage"
            | "armor"
            | "armor_toughness"
            | "knockback_resistance"
            | "follow_range"
            | "attack_knockback"
            | "scale"
            | "step_height"
            | "gravity"
            | "safe_fall_distance"
            | "fall_damage_multiplier"
            | "burning_time"
            | "oxygen_bonus"
            | "water_movement_efficiency"
            | "movement_efficiency"
            | "explosion_knockback_resistance"
            | "jump_strength"
            | "max_absorption"
            | "waypoint_transmit_range"
            | "tempt_range"
    )
}

impl Game {
    fn cache_of(&mut self, dim: Dimension) -> Option<&mut ChunkCache> {
        if dim == self.dim {
            Some(&mut self.chunks)
        } else {
            self.slots[dim.index()]
                .as_mut()
                .map(|slot| &mut slot.chunks)
        }
    }

    pub(in crate::game) fn generator_of(&self, dim: Dimension) -> Option<Arc<dyn ChunkGenerator>> {
        if dim == self.dim {
            Some(Arc::clone(&self.generator))
        } else {
            self.slots[dim.index()]
                .as_ref()
                .map(|slot| Arc::clone(&slot.generator))
        }
    }

    fn words(rest: &str) -> Vec<&str> {
        rest.split_whitespace().collect()
    }

    // ---- /return ----

    pub(in crate::game) fn cmd_return(&mut self, source: CommandSource, rest: &str) {
        let Some((word, tail)) = split_first_token(rest) else {
            return self.fail(source, INCOMPLETE);
        };
        match word {
            "fail" if tail.is_empty() => {
                self.finish(0, false);
                self.cmd.ret = Some((0, false));
            }
            "run" => {
                if tail.is_empty() {
                    return self.fail(source, INCOMPLETE);
                }
                self.run_core_command_in(source, tail);
                self.cmd.ret = Some((self.cmd.result, self.cmd.success));
            }
            value if tail.is_empty() => match value.parse::<i32>() {
                Ok(n) => {
                    self.finish(n, true);
                    self.cmd.ret = Some((n, true));
                }
                Err(_) => self.fail(source, format!("Expected integer, found '{value}'")),
            },
            _ => self.fail(source, INCORRECT),
        }
    }

    // ---- /locate ----

    pub(in crate::game) fn cmd_locate(&mut self, source: CommandSource, rest: &str) {
        let words = Self::words(rest);
        let result = match words.as_slice() {
            [] => Err(INCOMPLETE.to_owned()),
            ["structure" | "biome" | "poi"] => Err(INCOMPLETE.to_owned()),
            [kind @ ("structure" | "biome" | "poi"), id] => self.locate_target(source, kind, id),
            _ => Err(INCORRECT.to_owned()),
        };
        match result {
            Ok((text, distance)) => {
                self.reply_success(source, text, false);
                self.finish(distance, true);
            }
            Err(error) if error.starts_with("Can't find ") => self.registry_failure(source, "locate", rest, error),
            Err(error) => self.fail(source, error),
        }
    }

    fn locate_target(
        &mut self,
        source: CommandSource,
        kind: &str,
        id: &str,
    ) -> Result<(String, i32), String> {
        let exec = self.ctx(source);
        let origin = BlockPos::new(
            exec.pos.x.floor() as i32,
            exec.pos.y.floor() as i32,
            exec.pos.z.floor() as i32,
        );
        let generator = self
            .generator_of(exec.dim)
            .ok_or("The dimension is not loaded")?;
        let tag = id.starts_with('#');
        let name = full_id(id.trim_start_matches('#'));
        let spec = if tag { format!("#{name}") } else { name.clone() };
        let (pos, found) = match kind {
            "structure" => {
                let registry = composter_worldgen::vanilla::data::WorldgenData::embedded();
                let known = if tag {
                    name.strip_prefix("minecraft:").is_some_and(|key| {
                        registry.raw(&format!("tags/worldgen/structure/{key}")).is_some()
                    })
                } else {
                    generator.knows_structure(&name) || registry.get("structure", &name).is_some()
                };
                if !known {
                    return Err(format!("There is no structure with type \"{spec}\""));
                }
                let nearest = if tag {
                    generator.locate_map_structure(&spec, origin.x, origin.z, STRUCTURE_RADIUS_CHUNKS, &mut |_, _, _| true)
                } else {
                    generator.locate_structure(&name, origin.x, origin.z, STRUCTURE_RADIUS_CHUNKS)
                        .map(|(x, z)| (name.clone(), x, z))
                };
                let Some((structure, x, z)) = nearest else {
                    return Err(format!("Could not find a structure of type \"{spec}\" nearby"));
                };
                (BlockPos::new(x, origin.y, z), full_id(&structure))
            }
            "biome" => {
                let mut known = generator.biome_ids();
                if known.is_empty() {
                    known = composter_worldgen::vanilla::biome::biome_names().to_vec();
                }
                let filter = BiomeFilter::parse(&spec, &known)?;
                let hit = if generator.is_flat() {
                    let biome = generator.biome_name_at(origin.x, origin.y, origin.z).or_else(|| {
                        self.cache_of(exec.dim)?.get(origin.chunk())?.biome_at(
                            (origin.x & 15) as usize, origin.y, (origin.z & 15) as usize,
                        ).map(str::to_owned)
                    });
                    biome.filter(|id| filter.matches(id)).map(|id| (origin, id))
                } else if tag {
                    locate_biome_tag(&*generator, exec.dim, origin, &filter)
                } else {
                    generator.locate_biome(&name, origin.x, origin.y, origin.z, BIOME_RADIUS)
                        .map(|(x, y, z)| (BlockPos::new(x, y, z), name.clone()))
                };
                hit.ok_or_else(|| format!(
                    "Could not find a biome of type \"{spec}\" within a reasonable distance"
                ))?
            }
            _ => {
                if !poi::known(&spec) {
                    let what = if tag { "tag" } else { "element" };
                    return Err(format!("Can't find {what} '{name}' of type 'minecraft:point_of_interest_type'"));
                }
                let (pos, kind) = self.cache_of(exec.dim)
                    .and_then(|cache| poi::nearest(cache, origin, &spec))
                    .ok_or_else(|| format!(
                        "Could not find a point of interest of type \"{spec}\" within a reasonable distance"
                    ))?;
                (pos, full_id(kind))
            }
        };
        let label = if tag { format!("{spec} ({found})") } else { spec };
        let y = if kind == "biome" { pos.y.to_string() } else { "~".to_owned() };
        let dx = f64::from(pos.x) - f64::from(origin.x);
        let dy = if kind == "biome" { f64::from(pos.y) - f64::from(origin.y) } else { 0.0 };
        let dz = f64::from(pos.z) - f64::from(origin.z);
        let distance = ((dx * dx + dy * dy + dz * dz) as f32).sqrt().floor() as i32;
        Ok((format!("The nearest {label} is at [{}, {y}, {}] ({distance} blocks away)", pos.x, pos.z), distance))
    }

    // ---- /forceload ----

    pub(in crate::game) fn cmd_forceload(&mut self, source: CommandSource, rest: &str) {
        match self.forceload(source, rest) {
            Ok((text, result)) => {
                self.reply_success(source, text, true);
                self.finish(result, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn command_column(&self, exec: &super::selector::Exec, x: &str, z: &str) -> Result<(i32, i32), String> {
        let parse = |token: &str, base: f64| -> Result<i32, String> {
            if let Some(rest) = token.strip_prefix('~') {
                let offset = if rest.is_empty() {
                    0.0
                } else {
                    rest.parse::<f64>()
                        .map_err(|_| format!("Invalid coordinate: {token}"))?
                };
                Ok((base + offset).floor() as i32)
            } else {
                token
                    .parse::<i32>()
                    .map_err(|_| format!("Invalid integer '{token}'"))
            }
        };
        Ok((parse(x, exec.pos.x)?, parse(z, exec.pos.z)?))
    }

    fn forceload(&mut self, source: CommandSource, rest: &str) -> Result<(String, i32), String> {
        let words = Self::words(rest);
        let exec = self.ctx(source);
        let dim = exec.dim;
        let dim_name = dim.key();
        let (action, args) = words.split_first().ok_or(INCOMPLETE)?;
        match (*action, args) {
            ("query", []) => {
                let mut forced: Vec<(i32, i32)> = self.cache_of(dim)
                    .map(|cache| cache.forced.iter().copied().collect())
                    .unwrap_or_default();
                // ChunkPos.pack is a signed long with Z in the upper half.
                forced.sort_unstable_by_key(|&(x, z)| (z, x as u32));
                let list = forced
                    .iter()
                    .map(|(x, z)| format!("[{x}, {z}]"))
                    .collect::<Vec<_>>()
                    .join(", ");
                Ok(match forced.len() {
                    0 => return Err(format!("No force loaded chunks were found in {dim_name}")),
                    1 => (
                        format!("A force loaded chunk was found in {dim_name} at: {list}"),
                        1,
                    ),
                    n => (
                        format!("{n} force loaded chunks were found in {dim_name} at: {list}"),
                        n as i32,
                    ),
                })
            }
            ("query", [x, z]) => {
                let (bx, bz) = self.command_column(&exec, x, z)?;
                let chunk = (bx >> 4, bz >> 4);
                let forced = self.cache_of(dim)
                    .is_some_and(|cache| cache.forced.contains(&chunk));
                if forced {
                    Ok((
                        format!(
                            "Chunk at [{}, {}] in {dim_name} is marked for force loading",
                            chunk.0, chunk.1
                        ),
                        1,
                    ))
                } else {
                    Err(format!(
                        "Chunk at [{}, {}] in {dim_name} is not marked for force loading",
                        chunk.0, chunk.1
                    ))
                }
            }
            ("remove", ["all"]) => {
                let forced = self.cache_of(dim).map(|cache| cache.forced.clone()).unwrap_or_default();
                let count = forced.len() as i32;
                if let Some(cache) = self.cache_of(dim) {
                    for (cx, cz) in forced {
                        cache.set_forced(composter_world::ChunkPos { x: cx, z: cz }, false);
                    }
                }
                Ok((
                    format!("Unmarked all force loaded chunks in {dim_name}"),
                    count,
                ))
            }
            (action @ ("add" | "remove"), [x, z] | [x, z, _, _]) => {
                let (fx, fz) = self.command_column(&exec, x, z)?;
                let (tx, tz) = match args {
                    [_, _, x2, z2] => self.command_column(&exec, x2, z2)?,
                    _ => (fx, fz),
                };
                if [fx, fz, tx, tz].iter().any(|v| !(-30_000_000..30_000_000).contains(v)) {
                    return Err("That position is out of this world!".into());
                }
                let (c0, c1) = (
                    (fx.min(tx) >> 4, fz.min(tz) >> 4),
                    (fx.max(tx) >> 4, fz.max(tz) >> 4),
                );
                let count = i64::from(c1.0 - c0.0 + 1) * i64::from(c1.1 - c0.1 + 1);
                if count > MAX_FORCELOAD_CHUNKS {
                    return Err(format!(
                        "Too many chunks in the specified area (maximum {MAX_FORCELOAD_CHUNKS}, but specified {count})"
                    ));
                }
                let adding = action == "add";
                let mut changed = 0;
                let mut last_changed = c0;
                for cx in c0.0..=c1.0 {
                    for cz in c0.1..=c1.1 {
                        let pos = composter_world::ChunkPos { x: cx, z: cz };
                        let Some(cache) = self.cache_of(dim) else {
                            continue;
                        };
                        if cache.forced.contains(&(cx, cz)) == adding || !cache.set_forced(pos, adding) {
                            continue;
                        }
                        last_changed = (cx, cz);
                        changed += 1;
                    }
                }
                if changed == 0 {
                    return Err(if adding {
                        "No chunks were marked for force loading"
                    } else {
                        "No chunks were removed from force loading"
                    }
                    .into());
                }
                let verb = if adding { "Marked" } else { "Unmarked" };
                let tail = if adding {
                    "to be force loaded"
                } else {
                    "for force loading"
                };
                Ok(if changed == 1 {
                    (
                        format!("{verb} chunk [{}, {}] in {dim_name} {tail}", last_changed.0, last_changed.1),
                        changed,
                    )
                } else {
                    (
                        format!(
                            "{verb} {changed} chunks in {dim_name} from [{}, {}] to [{}, {}] {tail}",
                            c0.0, c0.1, c1.0, c1.1
                        ),
                        changed,
                    )
                })
            }
            ("query" | "add" | "remove", _) => Err(INCORRECT.to_owned()),
            _ => Err(INCORRECT.to_owned()),
        }
    }

    // ---- /fillbiome ----

    pub(in crate::game) fn cmd_fillbiome(&mut self, source: CommandSource, rest: &str) {
        match self.fillbiome(source, rest) {
            Ok((text, count)) => {
                self.reply_success(source, text, true);
                self.finish(count, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn fillbiome(&mut self, source: CommandSource, rest: &str) -> Result<(String, i32), String> {
        let words = Self::words(rest);
        if words.len() < 7 {
            return Err(INCOMPLETE.to_owned());
        }
        let exec = self.ctx(source);
        // FillBiomeCommand quantizes both endpoints before computing
        // volume limits, iterating quart cells and formatting feedback.
        let quart = |p: BlockPos| BlockPos::new(p.x & !3, p.y & !3, p.z & !3);
        let a = quart(self.exec_block_pos(&exec, &words[0..3])?);
        let b = quart(self.exec_block_pos(&exec, &words[3..6])?);
        let name = full_id(words[6]);
        let filter = match &words[7..] {
            [] => None,
            ["replace", filter] => Some(*filter),
            _ => return Err(INCORRECT.to_owned()),
        };
        let generator = self
            .generator_of(exec.dim)
            .ok_or("The dimension is not loaded")?;
        // Generators that do not list their biomes (flat) still resolve names against the biome registry,
        // like the official `ResourceArgument`/`ResourceOrTagArgument`.
        let mut known = generator.biome_ids();
        if known.is_empty() {
            known = composter_worldgen::vanilla::biome::biome_names().to_vec();
        }
        if !known.contains(&name) {
            return Err(format!("Unknown biome '{name}'"));
        }
        let filter = filter.map(|spec| BiomeFilter::parse(spec, &known)).transpose()?;
        let (min, max) = (
            BlockPos::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)),
            BlockPos::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)),
        );
        let volume = i64::from(max.x - min.x + 1)
            * i64::from(max.y - min.y + 1)
            * i64::from(max.z - min.z + 1);
        let limit = i64::from(
            self.world
                .rules
                .int(composter_world::gamerules::Rule::MaxBlockModifications),
        );
        if volume > limit {
            return Err(format!(
                "Too many blocks in the specified volume (maximum {limit}, but specified {volume})"
            ));
        }
        if exec.dim != self.dim {
            return Err("Unable to change biomes outside the current dimension".into());
        }
        // Biomes are stored per 4x4x4 cell.
        let (qx0, qx1) = (min.x >> 2, max.x >> 2);
        let (qy0, qy1) = (min.y >> 2, max.y >> 2);
        let (qz0, qz1) = (min.z >> 2, max.z >> 2);
        let mut changed = 0;
        let mut touched = std::collections::HashSet::new();
        for qz in qz0..=qz1 {
            for qx in qx0..=qx1 {
                let pos = BlockPos::new(qx << 2, 0, qz << 2).chunk();
                if !self.chunks.ensure(pos) {
                    return Err("That position is not loaded".into());
                }
                for qy in qy0..=qy1 {
                    let (bx, by, bz) = (qx << 2, qy << 2, qz << 2);
                    let (lx, lz) = (bx.rem_euclid(16) as usize, bz.rem_euclid(16) as usize);
                    let current = self
                        .chunks
                        .get(pos)
                        .and_then(|c| c.biome_at(lx, by, lz).map(str::to_owned));
                    let Some(current) = current else { continue };
                    if current == name || filter.as_ref().is_some_and(|f| !f.matches(&current)) {
                        continue;
                    }
                    if let Some(chunk) = self.chunks.edit(pos)
                        && chunk.set_biome_at(lx, by, lz, &name)
                    {
                        changed += 1;
                        touched.insert(pos);
                    }
                }
            }
        }
        if changed == 0 {
            return Err("No biome entries were changed".into());
        }
        for pos in touched {
            let Some(chunk) = self.chunks.get(pos).cloned() else {
                continue;
            };
            for player in &mut self.players {
                if player.sent_chunks.contains(&pos) {
                    player.send(Self::biome_update(player.profile.edition, &chunk));
                }
            }
        }
        Ok((
            format!(
                "{changed} biome entry/entries set between {}, {}, {} and {}, {}, {}",
                min.x, min.y, min.z, max.x, max.y, max.z
            ),
            changed,
        ))
    }

    /// What a client that already has `chunk` is sent after its biomes changed: Java takes only the
    /// biomes (`ClientboundChunksBiomesPacket`), Bedrock the chunk again.
    pub(super) fn biome_update(edition: crate::session::Edition, chunk: &Arc<composter_world::Chunk>) -> ViewUpdate {
        match edition {
            crate::session::Edition::Java => ViewUpdate::ChunkBiomes(Arc::clone(chunk)),
            _ => ViewUpdate::ChunkLoad(Arc::clone(chunk)),
        }
    }

    /// `World.setBiome`: the 4x4x4 cell holding `pos` in the current dimension gets `biome`, and
    /// the players who have the chunk get it again.
    pub(in crate::game) fn api_set_biome(&mut self, pos: BlockPos, biome: &str) -> bool {
        let name = full_id(biome);
        let Some(generator) = self.generator_of(self.dim) else {
            return false;
        };
        let known = generator.biome_ids();
        if (!known.is_empty() && !known.contains(&name))
            || (known.is_empty() && !name.starts_with("minecraft:"))
        {
            return false;
        }
        if !self.in_world_height(pos) {
            return false;
        }
        let chunk_pos = pos.chunk();
        if !self.chunks.ensure(chunk_pos) {
            return false;
        }
        let (lx, lz) = (pos.x.rem_euclid(16) as usize, pos.z.rem_euclid(16) as usize);
        let Some(chunk) = self.chunks.edit(chunk_pos) else {
            return false;
        };
        if !chunk.set_biome_at(lx, pos.y, lz, &name) {
            // Already that biome (the height was checked): nothing to resend.
            return true;
        }
        if let Some(chunk) = self.chunks.get(chunk_pos).cloned() {
            for player in &mut self.players {
                if player.sent_chunks.contains(&chunk_pos) {
                    player.send(Self::biome_update(player.profile.edition, &chunk));
                }
            }
        }
        true
    }

    // ---- /enchant ----

    pub(in crate::game) fn cmd_enchant(&mut self, source: CommandSource, rest: &str) {
        match self.enchant(source, rest) {
            Ok((text, count)) => {
                self.reply_success(source, text, true);
                self.finish(count, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn enchant(&mut self, source: CommandSource, rest: &str) -> Result<(String, i32), String> {
        let words = Self::words(rest);
        let (target, name, level) = match words.as_slice() {
            [] | [_] => return Err(INCOMPLETE.to_owned()),
            [target, name] => (*target, *name, None),
            [target, name, level] => (*target, *name, Some(*level)),
            _ => return Err(INCORRECT.to_owned()),
        };
        let bare = name.strip_prefix("minecraft:").unwrap_or(name);
        let Some(id) = composter_data::enchantments::id(&format!("minecraft:{bare}")) else {
            return Err(format!("Unknown enchantment '{name}'"));
        };
        let level: i32 = match level {
            None => 1,
            Some(text) => text
                .parse()
                .map_err(|_| format!("Expected integer, found '{text}'"))?,
        };
        if level < 0 {
            return Err(format!("Integer must not be less than 0, found {level}"));
        }
        let max = i32::from(composter_data::enchantments::max_level(id).unwrap_or(1));
        if level > max {
            return Err(format!("{level} is higher than the maximum level of {max} supported by that enchantment"));
        }
        let found = self.select(source, target, false)?;
        let mut applied = 0;
        let mut first_error: Option<String> = None;
        let mut last = String::new();
        for entity in &found {
            let label = self.ent_label(*entity);
            let Ent::Player(uuid) = entity else {
                first_error
                    .get_or_insert(format!("{label} is not a valid entity for this command"));
                continue;
            };
            let Some(i) = self.player_index(*uuid) else {
                continue;
            };
            let held = usize::from(self.players[i].held);
            let Some(stack) = self.players[i].inventory[held].clone() else {
                first_error.get_or_insert(format!("{label} is not holding any item"));
                continue;
            };
            let item_label = display_name(
                composter_data::items::name(stack.item)
                    .map_or("item", |n| n.strip_prefix("minecraft:").unwrap_or(n)),
            );
            let supported =
                composter_data::enchantments::rules(id).is_some_and(|r| r.supports(stack.item));
            let existing: Vec<composter_world::Enchantment> = stack
                .meta
                .as_ref()
                .map(|m| m.enchantments.clone())
                .unwrap_or_default();
            // EnchantmentHelper.isEnchantmentCompatible also rejects the
            // same enchantment, including an attempted change of level.
            let compatible = existing
                .iter()
                .all(|e| composter_data::enchantments::compatible(u32::from(e.id), id));
            if !supported || !compatible {
                first_error.get_or_insert(format!("{item_label} cannot support that enchantment"));
                continue;
            }
            let mut stack = stack;
            let meta = stack
                .meta
                .get_or_insert_with(|| Arc::new(composter_world::ItemMeta::default()));
            let meta = Arc::make_mut(meta);
            meta.enchantments.retain(|e| u32::from(e.id) != id);
            if level > 0 {
                meta.enchantments.push(composter_world::Enchantment {
                    id: id as u16,
                    level: level as u8,
                });
            }
            if self.api_set_slot(i, Slot::Inventory(held as u8), Some(stack)) {
                applied += 1;
                last = label;
            }
        }
        if applied == 0 {
            return Err(match (found.len(), first_error) {
                (1, Some(error)) => error,
                _ => "Nothing changed. Targets either have no item in their hands or the enchantment could not be applied".into(),
            });
        }
        let title = display_name(bare);
        let full = if max == 1 && level == 1 {
            title
        } else {
            format!("{title} {}", roman(level as u32))
        };
        Ok((
            if applied == 1 {
                format!("Applied enchantment {full} to {last}'s item")
            } else {
                format!("Applied enchantment {full} to {applied} entities")
            },
            applied,
        ))
    }

    // ---- /attribute ----

    pub(in crate::game) fn cmd_attribute(&mut self, source: CommandSource, rest: &str) {
        match self.attribute(source, rest) {
            Ok((text, value)) => {
                self.reply_success(source, text, true);
                self.finish(value, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn attribute_base(&self, entity: Ent, name: &str) -> Option<f64> {
        match entity {
            Ent::Player(uuid) => {
                if !player_has(name) {
                    return None;
                }
                match self.player_index(uuid) {
                    Some(i) => self.players[i].attrs.base(name),
                    None => attribute_default(name, true),
                }
            }
            Ent::Mob(id) => {
                let mob = self.mobs.get(&id)?;
                if !mob_has(name) {
                    return None;
                }
                Some(match name {
                    "max_health" => f64::from(mob.attributes.health),
                    "movement_speed" => f64::from(mob.attributes.speed),
                    "attack_damage" => f64::from(mob.attributes.damage),
                    "armor" => f64::from(mob.attributes.armor),
                    "waypoint_transmit_range" => {
                        self.locator.mob_range.get(&mob.uuid).copied().unwrap_or(0.0)
                    }
                    other => attribute_default(other, false)?,
                })
            }
            Ent::Item(_) | Ent::Special(_) | Ent::Stand(_) => None,
        }
    }

    fn attribute(&mut self, source: CommandSource, rest: &str) -> Result<(String, i32), String> {
        let words = Self::words(rest);
        let [target, attribute, tail @ ..] = words.as_slice() else {
            return Err(INCOMPLETE.to_owned());
        };
        let bare = attribute.strip_prefix("minecraft:").unwrap_or(attribute);
        if !ATTRIBUTES.contains(&bare) {
            return Err(format!("Unknown attribute '{attribute}'"));
        }
        let entity = self.select_one(source, target, false)?;
        let label = self.ent_label(entity);
        let shown = display_name(bare);
        let Some(base) = self.attribute_base(entity, bare) else {
            return Err(if matches!(entity, Ent::Item(_)) {
                format!("{label} is not a valid entity for this command")
            } else {
                format!("Entity {label} has no attribute {shown}")
            });
        };
        let scale = |text: Option<&&str>| -> Result<f64, String> {
            match text {
                None => Ok(1.0),
                Some(t) => t
                    .parse()
                    .map_err(|_| format!("Expected double, found '{t}'")),
            }
        };
        match tail {
            [] => Err(INCOMPLETE.to_owned()),
            ["get", rest @ ..] if rest.len() <= 1 => {
                let effective = match entity {
                    Ent::Player(uuid) => self
                        .player_index(uuid)
                        .and_then(|i| self.player_attribute_value(i, bare))
                        .unwrap_or(base),
                    _ => base,
                };
                let value = effective * scale(rest.first())?;
                Ok((
                    format!(
                        "The value of attribute {shown} for entity {label} is {}",
                        java_double(value)
                    ),
                    value as i32,
                ))
            }
            ["base", "get", rest @ ..] if rest.len() <= 1 => {
                let value = base * scale(rest.first())?;
                Ok((
                    format!(
                        "The base value of attribute {shown} for entity {label} is {}",
                        java_double(value)
                    ),
                    value as i32,
                ))
            }
            ["base", "set", value] => {
                let value: f64 = value
                    .parse()
                    .map_err(|_| format!("Expected double, found '{value}'"))?;
                self.set_attribute_base(entity, bare, value)?;
                Ok((
                    format!(
                        "The base value for attribute {shown} for entity {label} set to {}",
                        java_double(value)
                    ),
                    1,
                ))
            }
            ["base", "reset"] => {
                let default = attribute_default(bare, matches!(entity, Ent::Player(_)))
                    .ok_or_else(|| format!("Entity {label} has no attribute {shown}"))?;
                self.set_attribute_base(entity, bare, default)?;
                Ok((
                    format!(
                        "The base value for attribute {shown} for entity {label} reset to default {}",
                        java_double(default)
                    ),
                    1,
                ))
            }
            [
                "modifier",
                "add",
                id,
                value,
                op @ ("add_value" | "add_multiplied_base" | "add_multiplied_total"),
            ] => {
                let amount: f64 = value
                    .parse()
                    .map_err(|_| format!("Expected double, found '{value}'"))?;
                let op_code = match *op {
                    "add_multiplied_base" => crate::game::attributes::ADD_MULTIPLIED_BASE,
                    "add_multiplied_total" => crate::game::attributes::ADD_MULTIPLIED_TOTAL,
                    _ => crate::game::attributes::ADD_VALUE,
                };
                let full = full_id(id);
                let Ent::Player(uuid) = entity else {
                    return Err("Attribute modifiers are not supported on this server".into());
                };
                let Some(i) = self.player_index(uuid) else {
                    return Err("No entity was found".into());
                };
                if !self.players[i].attrs.add_modifier(
                    bare,
                    crate::game::attributes::AttrMod {
                        id: full.clone(),
                        op: op_code,
                        amount,
                    },
                ) {
                    return Err(format!(
                        "Modifier {full} is already present on attribute {shown} for entity {label}"
                    ));
                }
                self.player_attribute_changed(i, bare);
                Ok((
                    format!("Added modifier {full} to attribute {shown} for entity {label}"),
                    1,
                ))
            }
            ["modifier", "remove", id] => {
                let full = full_id(id);
                if let Ent::Player(uuid) = entity
                    && let Some(i) = self.player_index(uuid)
                    && self.players[i].attrs.remove_modifier(bare, &full)
                {
                    self.player_attribute_changed(i, bare);
                    return Ok((
                        format!(
                            "Removed modifier {full} from attribute {shown} for entity {label}"
                        ),
                        1,
                    ));
                }
                Err(format!(
                    "Attribute {shown} for entity {label} has no modifier {full}"
                ))
            }
            ["modifier", "value", "get", id, rest @ ..] if rest.len() <= 1 => {
                let factor = scale(rest.first())?;
                let full = full_id(id);
                if let Ent::Player(uuid) = entity
                    && let Some(i) = self.player_index(uuid)
                    && let Some(m) = self.players[i]
                        .attrs
                        .modifiers(bare)
                        .iter()
                        .find(|m| m.id == full)
                {
                    let value = m.amount * factor;
                    return Ok((
                        format!(
                            "The value of modifier {full} on attribute {shown} for entity {label} is {}",
                            java_double(value)
                        ),
                        value as i32,
                    ));
                }
                Err(format!(
                    "Attribute {shown} for entity {label} has no modifier {full}"
                ))
            }
            _ => Err(INCORRECT.to_owned()),
        }
    }

    fn set_attribute_base(&mut self, entity: Ent, name: &str, value: f64) -> Result<(), String> {
        let id = match entity {
            Ent::Mob(id) => id,
            Ent::Player(uuid) => {
                let Some(i) = self.player_index(uuid) else {
                    return Err("No entity was found".into());
                };
                if !self.players[i].attrs.set_base(name, value) {
                    return Err(format!(
                        "The base value of attribute {} cannot be changed on this server",
                        display_name(name)
                    ));
                }
                self.player_attribute_changed(i, name);
                return Ok(());
            }
            Ent::Item(_) | Ent::Special(_) | Ent::Stand(_) => {
                return Err("This entity cannot have its attributes changed".into());
            }
        };
        let Some(mob) = self.mobs.get_mut(&id) else {
            return Err("No entity was found".into());
        };
        match name {
            "max_health" => {
                if value < 1.0 {
                    return Err(format!("{} must be at least 1.0", display_name(name)));
                }
                mob.attributes.health = value as f32;
                mob.health = mob.health.min(mob.attributes.health);
            }
            "movement_speed" => mob.attributes.speed = value as f32,
            "attack_damage" => mob.attributes.damage = value as f32,
            "armor" => mob.attributes.armor = value as f32,
            "waypoint_transmit_range" => {
                let uuid = mob.uuid;
                self.locator.mob_range.insert(uuid, value);
            }
            _ => {
                return Err(format!(
                    "The base value of attribute {} cannot be changed on this server",
                    display_name(name)
                ));
            }
        }
        Ok(())
    }

    // ---- /swing ----

    pub(in crate::game) fn cmd_swing(&mut self, source: CommandSource, rest: &str) {
        let words = Self::words(rest);
        let (target, hand, tail) = match words.as_slice() {
            // `swing` alone makes the executing entity swing its main hand.
            [] => match self.ctx(source).executor {
                Some(_) => ("@s", "mainhand", &[][..]),
                None => {
                    return self.fail(source, "An entity is required to run this command here");
                }
            },
            [target] => (*target, "mainhand", &[][..]),
            [target, hand @ ("mainhand" | "offhand"), tail @ ..] if tail.len() <= 2 => {
                (*target, *hand, tail)
            }
            _ => return self.fail(source, INCORRECT),
        };
        if let [animation, ..] = tail
            && !matches!(*animation, "none" | "whack" | "stab")
        {
            return self.fail(source, format!("Unknown swing animation '{animation}'"));
        }
        let found = match self.select(source, target, false) {
            Ok(found) => found,
            Err(error) => return self.fail(source, error),
        };
        let hand = if hand == "offhand" {
            Hand::Off
        } else {
            Hand::Main
        };
        let mut swung = Vec::new();
        for entity in found {
            let id = match entity {
                Ent::Player(uuid) => self.player_index(uuid).map(|i| self.players[i].entity_id),
                Ent::Mob(id) => Some(id),
                Ent::Item(_) | Ent::Special(_) | Ent::Stand(_) => None,
            };
            let Some(id) = id else { continue };
            for observer in &mut self.players {
                if observer.visible.contains(&id) || observer.entity_id == id {
                    observer.send(ViewUpdate::EntitySwing {
                        entity_id: id,
                        hand,
                    });
                }
            }
            swung.push(entity);
        }
        match swung.as_slice() {
            [] => self.fail(source, "No living entities were found to swing"),
            [one] => {
                let label = self.ent_label(*one);
                self.reply_success(source, format!("Made {label} swing an arm"), true);
                self.finish(1, true);
            }
            many => {
                let n = many.len();
                self.reply_success(source, format!("Made {n} entities swing their arms"), true);
                self.finish(n as i32, true);
            }
        }
    }

    // ---- /stopwatch ----

    pub(in crate::game) fn cmd_stopwatch(&mut self, source: CommandSource, rest: &str) {
        let words = Self::words(rest);
        let now = self.world.age;
        let (text, result) = match words.as_slice() {
            [] => return self.fail(source, INCOMPLETE),
            ["create", id] => {
                let id = full_id(id);
                if self.cmd.stopwatches.contains_key(&id) {
                    return self.fail(source, format!("Stopwatch '{id}' already exists"));
                }
                self.cmd.stopwatches.insert(id.clone(), now);
                (format!("Created stopwatch '{id}'"), 1)
            }
            ["remove", id] => {
                let id = full_id(id);
                if self.cmd.stopwatches.remove(&id).is_none() {
                    return self.fail(source, format!("Stopwatch '{id}' does not exist"));
                }
                (format!("Removed stopwatch '{id}'"), 1)
            }
            ["restart", id] => {
                let id = full_id(id);
                let Some(start) = self.cmd.stopwatches.get_mut(&id) else {
                    return self.fail(source, format!("Stopwatch '{id}' does not exist"));
                };
                *start = now;
                (format!("Restarted stopwatch '{id}'"), 1)
            }
            ["query", id, rest @ ..] if rest.len() <= 1 => {
                let id = full_id(id);
                let Some(&start) = self.cmd.stopwatches.get(&id) else {
                    return self.fail(source, format!("Stopwatch '{id}' does not exist"));
                };
                let scale: f64 = match rest.first() {
                    None => 1.0,
                    Some(text) => match text.parse() {
                        Ok(v) => v,
                        Err(_) => {
                            return self.fail(source, format!("Expected double, found '{text}'"));
                        }
                    },
                };
                let seconds = now.saturating_sub(start) as f64 / 20.0;
                (
                    format!("Stopwatch '{id}' has run for {seconds:.3}s"),
                    (seconds * scale) as i32,
                )
            }
            _ => return self.fail(source, INCORRECT),
        };
        self.reply_success(source, text, false);
        self.finish(result, true);
    }

    // ---- /perf, /debug, /jfr ----

    pub(in crate::game) fn cmd_profiler(&mut self, source: CommandSource, name: &str, rest: &str) {
        let mut words = rest.split_whitespace();
        let action = words.next().unwrap_or("");
        let now = self.world.age;
        if name == "jfr" {
            return match action {
                "start" => {
                    if self.cmd.profiler.contains_key("jfr") {
                        self.fail(source, "Failed to start JFR profiling");
                    } else {
                        self.cmd.profiler.insert("jfr".to_owned(), now);
                        self.reply_success(source, "JFR profiling started".to_owned(), false);
                        self.finish(1, true);
                    }
                }
                "stop" => {
                    if self.cmd.profiler.remove("jfr").is_some() {
                        self.reply_success(
                            source,
                            "JFR profiling stopped and dumped to debug/mcs.jfr".to_owned(),
                            false,
                        );
                        self.finish(1, true);
                    } else {
                        self.fail(
                            source,
                            "Failed to dump JFR recording: Not currently profiling",
                        );
                    }
                }
                "" => self.fail(source, INCOMPLETE),
                _ => self.fail(source, INCORRECT),
            };
        }
        let (key, started, stopped, running, idle) = match name {
            "perf" => (
                "perf",
                "Started a 10-second performance profiling run (use '/perf stop' to stop early)",
                "performance profiling",
                "The performance profiler is already started",
                "The performance profiler hasn't started",
            ),
            "debug" => (
                "debug",
                "Started tick profiling",
                "tick profiling",
                "The tick profiler is already started",
                "The tick profiler hasn't started",
            ),
            _ => return self.fail(source, INCORRECT),
        };
        if name == "debug" && action == "function" {
            let Some(target) = words.next() else {
                return self.fail(source, INCOMPLETE);
            };
            return self.fail(
                source,
                format!("Unknown function {}", super::extra::namespaced(target)),
            );
        }
        match action {
            "start" => {
                if self.cmd.profiler.contains_key(key) {
                    return self.fail(source, running);
                }
                self.cmd.profiler.insert(key.to_owned(), now);
                self.reply_success(source, started.to_owned(), false);
                self.finish(1, true);
            }
            "stop" => {
                let Some(start) = self.cmd.profiler.remove(key) else {
                    return self.fail(source, idle);
                };
                let ticks = now.saturating_sub(start);
                let seconds = ticks as f64 / 20.0;
                let rate = if seconds > 0.0 {
                    ticks as f64 / seconds
                } else {
                    0.0
                };
                let _ = stopped;
                let text = if name == "perf" {
                    format!(
                        "Stopped performance profiling after {} second(s) and {ticks} tick(s) ({} tick(s) per second)",
                        java_double(seconds),
                        java_double(rate)
                    )
                } else {
                    format!(
                        "Stopped tick profiling after {} second(s) and {ticks} tick(s) ({} tick(s) per second)",
                        java_double(seconds),
                        java_double(rate)
                    )
                };
                self.reply_success(source, text, false);
                self.finish(ticks as i32, true);
            }
            "" => self.fail(source, INCOMPLETE),
            _ => self.fail(source, INCORRECT),
        }
    }

    // ---- /transfer ----

    pub(in crate::game) fn cmd_transfer(&mut self, source: CommandSource, rest: &str) {
        let words = Self::words(rest);
        let (host, port, targets) = match words.as_slice() {
            [] => return self.fail(source, INCOMPLETE),
            [host] => (*host, "25565", None),
            [host, port] => (*host, *port, None),
            [host, port, targets] => (*host, *port, Some(*targets)),
            _ => return self.fail(source, INCORRECT),
        };
        let port: u16 = match port.parse::<i32>() {
            Ok(p) if (1..=65535).contains(&p) => p as u16,
            Ok(p) if p < 1 => {
                return self.fail(
                    source,
                    format!("Integer must not be less than 1, found {p}"),
                );
            }
            Ok(p) => {
                return self.fail(
                    source,
                    format!("Integer must not be more than 65535, found {p}"),
                );
            }
            Err(_) => return self.fail(source, format!("Expected integer, found '{port}'")),
        };
        let found = match targets {
            Some(selector) => self.select(source, selector, true),
            None => match source {
                CommandSource::Player(uuid) => Ok(vec![Ent::Player(uuid)]),
                CommandSource::Console => {
                    Err("A player is required to run this command here".to_owned())
                }
            },
        };
        let found = match found {
            Ok(found) => found,
            Err(error) => return self.fail(source, error),
        };
        let mut names = Vec::new();
        for entity in found {
            if let Ent::Player(uuid) = entity
                && let Some(i) = self.player_index(uuid)
            {
                names.push(self.players[i].profile.name.clone());
                self.players[i].send(ViewUpdate::Transfer {
                    host: host.to_owned(),
                    port,
                });
            }
        }
        match names.as_slice() {
            [] => self.fail(source, "Must specify at least one player to transfer"),
            [one] => {
                self.reply_success(source, format!("Transferring {one} to {host}:{port}"), true);
                self.finish(1, true);
            }
            many => {
                let n = many.len();
                self.reply_success(
                    source,
                    format!("Transferring {n} players to {host}:{port}"),
                    true,
                );
                self.finish(n as i32, true);
            }
        }
    }
}
