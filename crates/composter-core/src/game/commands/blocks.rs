use super::{CommandSource, Game, MAX_HORIZONTAL, parse_block_coord};
use composter_data::blocks;
use composter_world::{BlockPos, BlockState};

pub(super) struct BlockSpec<'a> {
    pub(super) state: BlockState,
    properties: Vec<(&'a str, &'a str)>,
}

impl<'a> BlockSpec<'a> {
    pub(super) fn parse(token: &'a str) -> Result<Self, String> {
        let mut properties = Vec::new();
        let name = if let Some((name, list)) = token.split_once('[') {
            let list = list.strip_suffix(']').ok_or("Unclosed block properties")?;
            if !list.is_empty() {
                for part in list.split(',') {
                    let (key, value) = part
                        .split_once('=')
                        .ok_or("Expected a block property and value")?;
                    if properties.iter().any(|(k, _)| *k == key) {
                        return Err(format!("Duplicate block property {key}"));
                    }
                    properties.push((key, value));
                }
            }
            name
        } else {
            token
        };
        let id = if name.contains(':') {
            name.to_owned()
        } else {
            format!("minecraft:{name}")
        };
        let state = blocks::state_from_properties(&id, &properties)
            .ok_or_else(|| format!("Unknown block or properties: {token}"))?;
        Ok(Self { state, properties })
    }
    /// `BlockInput.overwriteWithDefinedProperties`.
    pub(super) fn overwrite_defined(&self, state: BlockState) -> BlockState {
        if self.properties.is_empty() || blocks::block_id(state) != blocks::block_id(self.state) {
            return state;
        }
        let mut props: Vec<(&str, &str)> = blocks::properties(state).collect();
        for (k, v) in &self.properties {
            if let Some(p) = props.iter_mut().find(|p| p.0 == *k) {
                p.1 = v;
            }
        }
        blocks::name(state)
            .and_then(|name| blocks::state_from_properties(name, &props))
            .unwrap_or(state)
    }
    pub(super) fn matches(&self, state: BlockState) -> bool {
        blocks::block_id(self.state) == blocks::block_id(state)
            && self
                .properties
                .iter()
                .all(|property| blocks::properties(state).any(|other| other == *property))
    }
}

pub(super) enum Filter<'a> {
    Block(BlockSpec<'a>),
    Tag(&'static [u16]),
}
impl<'a> Filter<'a> {
    pub(super) fn parse(value: &'a str) -> Result<Self, String> {
        if value.starts_with('#') {
            composter_data::tags::block_tag(value)
                .map(Self::Tag)
                .ok_or_else(|| format!("Unknown block tag: {value}"))
        } else {
            BlockSpec::parse(value).map(Self::Block)
        }
    }
    pub(super) fn matches(&self, state: BlockState) -> bool {
        match self {
            Self::Block(spec) => spec.matches(state),
            Self::Tag(ids) => {
                blocks::block_id(state).is_some_and(|id| ids.binary_search(&id).is_ok())
            }
        }
    }
}

impl Game {
    fn command_block_pos(
        &self,
        source: CommandSource,
        coords: &[&str],
    ) -> Result<BlockPos, String> {
        let horizontal = MAX_HORIZONTAL as i32;
        if coords.iter().any(|v| v.starts_with('^')) {
            let p = self.exec_vec3(&self.ctx(source), coords)?;
            if !p.x.is_finite() || !p.y.is_finite() || !p.z.is_finite()
                || p.x.floor().abs() > MAX_HORIZONTAL || p.z.floor().abs() > MAX_HORIZONTAL
            {
                return Err("Position is outside the world".into());
            }
            let pos = BlockPos::new(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32);
            if !self.in_world_height(pos) {
                return Err("Position is outside the build height".into());
            }
            return Ok(pos);
        }
        let base = self.source_position(source);
        let pos = BlockPos::new(
            parse_block_coord(coords[0], base.map(|p| p.x.floor() as i32), horizontal)?,
            parse_block_coord(coords[1], base.map(|p| p.y.floor() as i32), 4096)?,
            parse_block_coord(coords[2], base.map(|p| p.z.floor() as i32), horizontal)?,
        );
        if !self.in_world_height(pos) {
            return Err("Position is outside the build height".into());
        }
        Ok(pos)
    }

    pub(super) fn edit_command_blocks(
        &mut self,
        source: CommandSource,
        command: &str,
        args: &str,
    ) -> Result<(String, i32), String> {
        // The execute context can name a different vanilla dimension from the
        // active tick. Bounds, loaded chunks, neighbour updates and dirty state
        // must all refer to the target, including for relative coordinates.
        let target = self.ctx(source).dim;
        if target == self.dim {
            return self.edit_blocks_here(source, command, args);
        }
        if !self.has_world(target) {
            return Err("Target dimension is not loaded".into());
        }
        let previous = self.dim;
        self.enter(target);
        let result = self.edit_blocks_here(source, command, args);
        self.enter(previous);
        result
    }

    fn edit_blocks_here(
        &mut self,
        source: CommandSource,
        command: &str,
        args: &str,
    ) -> Result<(String, i32), String> {
        let words: Vec<_> = args.split_whitespace().collect();
        let is_fill = command == "fill";
        let co = if is_fill { 6 } else { 3 };
        if words.len() <= co {
            return Err(if is_fill {
                "Usage: /fill <from> <to> <block> [replace|keep|outline|hollow]"
            } else {
                "Usage: /setblock <pos> <block> [replace|keep]"
            }
            .into());
        }
        let start = self.command_block_pos(source, &words[..3])?;
        let end = if is_fill {
            self.command_block_pos(source, &words[3..6])?
        } else {
            start
        };
        let requested = BlockSpec::parse(words[co])?;
        let (mode, filter) = match &words[co + 1..] {
            [] | ["replace"] => ("replace", None),
            ["replace", filter] if is_fill => ("replace", Some(Filter::parse(filter)?)),
            [mode @ ("keep" | "destroy" | "strict")] => (*mode, None),
            [mode @ ("hollow" | "outline")] if is_fill => (*mode, None),
            _ => return Err("Unsupported block edit mode or arguments".into()),
        };
        let (x0, x1) = (start.x.min(end.x), start.x.max(end.x));
        let (y0, y1) = (start.y.min(end.y), start.y.max(end.y));
        let (z0, z1) = (start.z.min(end.z), start.z.max(end.z));
        if self.chunks.get(BlockPos::new(x0, 0, z0).chunk()).is_none()
            || self.chunks.get(BlockPos::new(x1, 0, z1).chunk()).is_none()
        {
            return Err("That position is not loaded".into());
        }
        let size = i64::from(x1 - x0 + 1) * i64::from(y1 - y0 + 1) * i64::from(z1 - z0 + 1);
        let limit = i64::from(self.world.rules.int(composter_world::gamerules::Rule::MaxBlockModifications));
        if size > limit {
            return Err(format!("Too many blocks in the specified area (maximum {limit}, specified {size})"));
        }
        let mut edits = Vec::new();
        for z in z0..=z1 {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let pos = BlockPos::new(x, y, z);
                    let old = self.block_at(pos).ok_or("Position is not loaded")?;
                    let interior = x > x0 && x < x1 && y > y0 && y < y1 && z > z0 && z < z1;
                    if mode == "keep" && !old.is_air()
                        || mode == "outline" && interior
                        || filter.as_ref().is_some_and(|f| !f.matches(old))
                    {
                        continue;
                    }
                    let new = if mode == "hollow" && interior {
                        BlockState::AIR
                    } else {
                        requested.state
                    };
                    if old != new || mode == "destroy" && !old.is_air() {
                        edits.push((pos, new));
                    }
                }
            }
        }
        if edits.is_empty() {
            return Err(if is_fill {
                "No blocks were filled"
            } else {
                "Could not set the block"
            }.into());
        }
        let count = edits.len();
        for (pos, state) in edits {
            if mode == "strict" {
                if let Some(Some(_)) = self.write_block(pos, state, false) {
                    self.container_block_removed(pos, Vec::new());
                }
                continue;
            }
            if mode == "destroy"
                && let Some(old) = self.block_at(pos).filter(|s| !s.is_air())
            {
                let (applied, partners) = self.break_with_cascade(pos, old);
                let context = composter_data::loot::LootContext::player(None, false, 0);
                self.drop_loot(pos, old, &context, &applied);
                for (at, half) in partners {
                    self.drop_loot(at, half, &context, &[]);
                }
                self.spawn_after_break(pos, old, None, true);
                for viewer in &mut self.players {
                    if viewer.sent_chunks.contains(&pos.chunk()) {
                        viewer
                            .send(crate::session::ViewUpdate::BlockBreakEffect { pos, state: old });
                    }
                }
            }
            // `BlockInput.place` without UPDATE_KNOWN_SHAPE: the state follows its neighbours'
            // shapes, then the properties the command names are written back over it.
            let state = if state.is_air() {
                state
            } else {
                let shaped = composter_blocks::update_from_neighbour_shapes(&*self, pos, state);
                let shaped = if shaped.is_air() { state } else { shaped };
                requested.overwrite_defined(shaped)
            };
            self.api_set_block(pos, state);
            // `ObserverBlock.updateShape` from its facing side starts a pulse whenever the
            // placed observer is unpowered, so a placed (not strict) observer always fires.
            if blocks::name(state) == Some("minecraft:observer")
                && blocks::properties(state).any(|p| p == ("powered", "false"))
                && self.block_at(pos) == Some(state)
            {
                self.schedule_circuit_tick(pos, 2);
            }
        }
        let text = if is_fill {
            format!("Successfully filled {count} block(s)")
        } else {
            format!("Changed the block at {}, {}, {}", start.x, start.y, start.z)
        };
        Ok((text, count as i32))
    }
}

impl Game {
    /// `/clone <begin> <end> <destination> [replace|masked|filtered <filter>] [normal|force|move]`.
    pub(super) fn cmd_clone(&mut self, source: CommandSource, rest: &str) {
        match self.clone_blocks(source, rest) {
            Ok(n) => {
                self.reply_success(source, format!("Successfully cloned {n} block(s)"), true);
                self.finish(n, true);
            }
            Err(e) => self.fail(source, e),
        }
    }

    fn clone_blocks(&mut self, source: CommandSource, rest: &str) -> Result<i32, String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let usage = "Usage: /clone [from <dimension>] <begin> <end> [to <dimension>] <destination> [strict] [replace|masked|filtered <filter>] [normal|force|move]";
        let exec = self.ctx(source);
        let dimension = |name: &str| -> Result<composter_world::Dimension, String> {
            let key = if name.contains(':') {
                name.to_owned()
            } else {
                format!("minecraft:{name}")
            };
            composter_world::Dimension::from_key(&key).ok_or_else(|| format!("Unknown dimension '{name}'"))
        };
        let mut at = 0;
        let mut from_dim = exec.dim;
        if words.first() == Some(&"from") {
            from_dim = dimension(words.get(1).ok_or(usage)?)?;
            at = 2;
        }
        if words.len() < at + 6 {
            return Err(usage.into());
        }
        let begin = self.exec_block_pos(&exec, &words[at..at + 3])?;
        let end = self.exec_block_pos(&exec, &words[at + 3..at + 6])?;
        at += 6;
        let mut to_dim = exec.dim;
        if words.get(at) == Some(&"to") {
            to_dim = dimension(words.get(at + 1).ok_or(usage)?)?;
            at += 2;
        }
        if words.len() < at + 3 {
            return Err(usage.into());
        }
        let dest = self.exec_block_pos(&exec, &words[at..at + 3])?;
        if from_dim != self.dim || to_dim != self.dim {
            return Err("Cloning between or inside inactive dimensions is not supported".into());
        }
        let mut tail = &words[at + 3..];
        if tail.first() == Some(&"strict") {
            tail = &tail[1..];
        }
        let mut mask = "replace";
        let mut filter = None;
        match tail {
            [m @ ("replace" | "masked"), after @ ..] => {
                mask = m;
                tail = after;
            }
            ["filtered", f, after @ ..] => {
                mask = "filtered";
                filter = Some(Filter::parse(f)?);
                tail = after;
            }
            _ => {}
        }
        let mode = match tail {
            [] | ["normal"] => "normal",
            [m @ ("force" | "move")] => m,
            _ => return Err("Incorrect argument for command".into()),
        };
        let (x0, x1) = (begin.x.min(end.x), begin.x.max(end.x));
        let (y0, y1) = (begin.y.min(end.y), begin.y.max(end.y));
        let (z0, z1) = (begin.z.min(end.z), begin.z.max(end.z));
        let (dx, dy, dz) = (x1 - x0, y1 - y0, z1 - z0);
        let size = i64::from(dx + 1) * i64::from(dy + 1) * i64::from(dz + 1);
        let limit = i64::from(self.world.rules.int(composter_world::gamerules::Rule::MaxBlockModifications));
        if size > limit {
            return Err(format!("Too many blocks in the specified area (maximum {limit}, specified {size})"));
        }
        let overlaps = dest.x <= x1
            && dest.x + dx >= x0
            && dest.y <= y1
            && dest.y + dy >= y0
            && dest.z <= z1
            && dest.z + dz >= z0;
        if overlaps && mode != "force" && mode != "move" {
            return Err("Source and destination can't overlap".into());
        }
        let mut copies = Vec::new();
        for z in z0..=z1 {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let from = BlockPos::new(x, y, z);
                    let state = self.block_at(from).ok_or("That position is not loaded")?;
                    let to = BlockPos::new(dest.x + (x - x0), dest.y + (y - y0), dest.z + (z - z0));
                    self.block_at(to).ok_or("That position is not loaded")?;
                    if !self.in_world_height(to) {
                        continue;
                    }
                    let pass = match mask {
                        "masked" => !state.is_air(),
                        "filtered" => filter.as_ref().is_some_and(|f| f.matches(state)),
                        _ => true,
                    };
                    if pass {
                        copies.push((from, to, state));
                    }
                }
            }
        }
        if copies.is_empty() {
            return Err("No blocks were cloned".into());
        }
        // Block entities travel with their blocks (`CloneCommands`).
        let entities: Vec<_> = copies
            .iter()
            .map(|(from, _, _)| self.chunks.entity(*from).cloned())
            .collect();
        if mode == "move" {
            for (from, _, _) in &copies {
                self.api_set_block(*from, BlockState::AIR);
            }
        }
        for ((_, to, state), entity) in copies.iter().zip(entities) {
            self.api_set_block(*to, *state);
            if let Some(entity) = entity
                && let Some(chunk) = self.chunks.edit(to.chunk())
            {
                chunk.set_block_entity(*to, Some(entity));
            }
        }
        Ok(copies.len() as i32)
    }
}
