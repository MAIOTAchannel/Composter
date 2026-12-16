//! `/data get|merge|modify|remove` on command storage, entities and block entities, and the
//! `execute if data` / `execute store ... data` forms that read and write the same targets.

use composter_nbt::{Compound, Tag};
use composter_world::{BlockEntity, BlockPos};

use super::nbt::{self, Path};
use super::selector::Ent;
use super::{CommandSource, Game, split_first_token};
use crate::game::arrows::{stack_from_nbt, stack_to_nbt};

/// Shared by /summon and /data. Do not pass arbitrary tags into behavior
/// state. Removed properties restore the species default.
pub(super) fn display_key(name: &str, key: &str, value: Option<&Tag>) -> bool {
    match (name, key) {
        ("minecraft:rabbit", "MoreCarrotTicks") => value.is_none_or(|v| matches!(v, Tag::Int(_))),
        ("minecraft:bee", "HasNectar") => value.is_none_or(|v| matches!(v, Tag::Byte(0 | 1))),
        ("minecraft:armadillo", "state") => value.is_none_or(|v| {
            matches!(v.as_str(), Some("idle" | "rolling" | "scared" | "unrolling"))
        }),
        ("minecraft:copper_golem", "weather_state") => value.is_none_or(|v| {
            matches!(v.as_str(), Some("unaffected" | "exposed" | "weathered" | "oxidized"))
        }),
        (_, "sound_variant") => crate::game::mobs::sound_variants(name).is_some_and(|(_, choices)| {
            value.is_none_or(|v| v.as_str().is_some_and(|s| choices.contains(&s.strip_prefix("minecraft:").unwrap_or(s))))
        }),
        ("minecraft:chicken" | "minecraft:cow" | "minecraft:pig", "variant") => value.is_none_or(|v| {
            v.as_str().is_some_and(|s| matches!(
                s.strip_prefix("minecraft:").unwrap_or(s), "temperate" | "warm" | "cold"
            ))
        }),
        _ => false,
    }
}

/// Where `/data` reads and writes.
#[derive(Debug, Clone)]
pub(in crate::game) enum DataTarget {
    Storage(String),
    Entity(Ent),
    Block(BlockPos),
}

fn namespaced(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

fn valid_id(id: &str) -> bool {
    let ok = |s: &str, extra: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.') || extra.contains(c))
    };
    match id.split_once(':') {
        Some((namespace, path)) => ok(namespace, "") && ok(path, "/"),
        None => ok(id, "/"),
    }
}

fn double_list(values: &[f64]) -> Tag {
    Tag::List(values.iter().map(|&v| Tag::Double(v)).collect())
}

fn uuid_tag(uuid: uuid::Uuid) -> Tag {
    let bits = uuid.as_u128();
    Tag::IntArray(vec![
        (bits >> 96) as i32,
        (bits >> 64) as i32,
        (bits >> 32) as i32,
        bits as i32,
    ])
}

impl Game {
    /// Splits a `entity <selector> | block <x y z> | storage <id>` target off `rest`.
    pub(in crate::game) fn parse_data_target<'a>(
        &mut self,
        source: CommandSource,
        rest: &'a str,
    ) -> Result<(DataTarget, &'a str), String> {
        let (kind, rest) = nbt::split_arg(rest);
        self.parse_data_target_kind(source, kind, rest)
    }

    /// [`Self::parse_data_target`] with the kind word already split off.
    pub(in crate::game) fn parse_data_target_kind<'a>(
        &mut self,
        source: CommandSource,
        kind: &str,
        rest: &'a str,
    ) -> Result<(DataTarget, &'a str), String> {
        let incomplete = || "Unknown or incomplete command, see below for error".to_owned();
        match kind {
            "entity" => {
                let (selector, rest) = nbt::split_arg(rest);
                if selector.is_empty() {
                    return Err(incomplete());
                }
                let target = self.select_one(source, selector, false)?;
                Ok((DataTarget::Entity(target), rest))
            }
            "block" => {
                let mut tokens = Vec::new();
                let mut rest = rest;
                for _ in 0..3 {
                    let (token, after) = nbt::split_arg(rest);
                    if token.is_empty() {
                        return Err(incomplete());
                    }
                    tokens.push(token);
                    rest = after;
                }
                let exec = self.ctx(source);
                let pos = self.exec_block_pos(&exec, &tokens)?;
                Ok((DataTarget::Block(pos), rest))
            }
            "storage" => {
                let (id, rest) = nbt::split_arg(rest);
                if id.is_empty() {
                    return Err(incomplete());
                }
                if !valid_id(id) {
                    return Err(format!("Invalid ID {id}"));
                }
                Ok((DataTarget::Storage(namespaced(id)), rest))
            }
            "" => Err(incomplete()),
            _ => Err("Incorrect argument for command".into()),
        }
    }

    pub(in crate::game) fn entity_nbt(&self, entity: Ent) -> Option<Compound> {
        let pos = self.ent_pos(entity)?;
        let rotation = self.ent_rot(entity);
        let tags: Vec<Tag> = self
            .ent_uuid(entity)
            .and_then(|u| self.cmd.tags.get(&u))
            .map(|tags| tags.iter().map(|t| Tag::String(t.clone())).collect())
            .unwrap_or_default();
        let mut out = Compound::new()
            .with("id", Tag::string(self.ent_type(entity)))
            .with("Pos", double_list(&[pos.x, pos.y, pos.z]))
            .with(
                "Rotation",
                Tag::List(vec![Tag::Float(rotation.yaw), Tag::Float(rotation.pitch)]),
            )
            .with("Tags", Tag::List(tags));
        if let Some(uuid) = self.ent_uuid(entity) {
            out.insert("UUID", uuid_tag(uuid));
        }
        match entity {
            Ent::Player(uuid) => {
                let i = self.player_index(uuid)?;
                let p = &self.players[i];
                let mut inventory = Vec::new();
                for (slot, stack) in p.inventory.iter().enumerate() {
                    let Some(compound) = stack.as_ref().and_then(stack_to_nbt) else {
                        continue;
                    };
                    let number = match slot {
                        0..=35 => slot as i8,
                        36..=39 => 100 + (slot as i8 - 36),
                        _ => -106,
                    };
                    inventory.push(Tag::Compound(compound.with("Slot", Tag::Byte(number))));
                }
                out.insert("Inventory", Tag::List(inventory));
                out.insert("Health", p.health);
                out.insert("foodLevel", i32::from(p.food));
                out.insert("foodSaturationLevel", p.saturation);
                out.insert("Air", p.air_supply);
                out.insert("SelectedItemSlot", i32::from(p.held));
                out.insert("XpLevel", p.xp.level);
                out.insert("XpP", p.xp.progress);
                out.insert("XpTotal", p.xp.total);
                out.insert("Dimension", Tag::string(p.dim.key()));
                out.insert("OnGround", Tag::bool(true));
                out.insert("playerGameType", p.game_mode as i32);
            }
            Ent::Mob(id) => {
                let mob = self.mobs.get(&id)?;
                out.insert("Health", mob.health);
                out.insert(
                    "Motion",
                    double_list(&[mob.velocity.x, mob.velocity.y, mob.velocity.z]),
                );
                out.insert("OnGround", Tag::bool(mob.on_ground));
                out.insert("PersistenceRequired", Tag::bool(mob.persistence_required));
                out.insert("Fire", mob.ai.fire_ticks as i16);
                if let Some(variant) = mob.chicken_variant {
                    out.insert("variant", crate::game::mobs::variant_id(variant));
                }
                if mob.name == "minecraft:rabbit" {
                    out.insert("MoreCarrotTicks", mob.rabbit_food());
                }
                for (key, value) in &mob.common.extra.0 {
                    out.0.entry(key.clone()).or_insert_with(|| value.clone());
                }
            }
            Ent::Stand(id) => {
                let stand = self.hangings.get(&id)?.stand()?;
                out.insert("Health", stand.health);
                out.insert("Small", Tag::bool(stand.small));
                out.insert("ShowArms", Tag::bool(stand.show_arms));
                out.insert("Marker", Tag::bool(stand.marker));
                out.insert("Invisible", Tag::bool(stand.invisible));
                out.insert("NoBasePlate", Tag::bool(stand.no_base_plate));
                out.insert("DisabledSlots", stand.disabled_slots);
            }
            Ent::Special(id) => {
                let special = self.specials.get(&id)?;
                for (key, value) in &special.common.extra.0 {
                    out.0.entry(key.clone()).or_insert_with(|| value.clone());
                }
            }
            Ent::Item(id) => {
                let item = self.items.get(&id)?;
                if let Some(stack) = stack_to_nbt(&item.stack) {
                    out.insert("Item", Tag::Compound(stack));
                }
            }
        }
        Some(out)
    }

    /// The data of the block entity at pos for a client tag query.
    pub(in crate::game) fn queried_block_tag(&self, pos: BlockPos) -> Option<Compound> {
        self.block_nbt(pos)
    }

    fn block_nbt(&self, pos: BlockPos) -> Option<Compound> {
        let entity = self.chunks.entity(pos)?;
        let state = self.block_at(pos)?;
        let id = composter_data::blocks::block_entity_type(state)?;
        let mut out = Compound::new()
            .with("id", Tag::string(id))
            .with("x", pos.x)
            .with("y", pos.y)
            .with("z", pos.z);
        let items = |items: &[Option<composter_world::ItemStack>]| {
            Tag::List(
                items
                    .iter()
                    .enumerate()
                    .filter_map(|(slot, stack)| {
                        let compound = stack.as_ref().and_then(stack_to_nbt)?;
                        Some(Tag::Compound(compound.with("Slot", Tag::Byte(slot as i8))))
                    })
                    .collect(),
            )
        };
        match entity {
            BlockEntity::Container {
                items: stacks,
                custom_name,
                loot_table,
                metadata,
            } => {
                metadata.apply(&mut out);
                if let Some((table, seed)) = loot_table {
                    out.insert("LootTable", Tag::string(table.clone()));
                    if *seed != 0 {
                        out.insert("LootTableSeed", Tag::Long(*seed));
                    }
                } else {
                    out.insert("Items", items(stacks));
                }
                if let Some(name) = custom_name {
                    out.insert("CustomName", Tag::string(name.clone()));
                }
            }
            BlockEntity::Hopper {
                items: stacks,
                custom_name,
                cooldown,
            } => {
                out.insert("Items", items(stacks));
                out.insert("TransferCooldown", *cooldown);
                if let Some(name) = custom_name {
                    out.insert("CustomName", Tag::string(name.clone()));
                }
            }
            BlockEntity::Furnace(furnace) => {
                out.insert("Items", items(&furnace.items));
            }
            BlockEntity::BrewingStand(stand) => {
                out.insert("Items", items(&stand.items));
            }
            BlockEntity::CommandBlock(block) => {
                out.insert("Command", Tag::string(block.command.clone()));
                out.insert("SuccessCount", block.success_count);
                out.insert("TrackOutput", Tag::Byte(i8::from(block.track_output)));
                out.insert("UpdateLastExecution", Tag::Byte(i8::from(block.update_last_execution)));
                if block.last_execution >= 0 {
                    out.insert("LastExecution", Tag::Long(block.last_execution));
                }
                out.insert("powered", Tag::Byte(i8::from(block.powered)));
                out.insert("conditionMet", Tag::Byte(i8::from(block.condition_met)));
                out.insert("auto", Tag::Byte(i8::from(block.auto)));
            }
            _ => {}
        }
        Some(out)
    }

    /// The data of a target as a compound.
    pub(in crate::game) fn read_data(&self, target: &DataTarget) -> Result<Compound, String> {
        match target {
            DataTarget::Storage(id) => Ok(self.cmd.storage.get(id).cloned().unwrap_or_default()),
            DataTarget::Entity(entity) => self
                .entity_nbt(*entity)
                .ok_or_else(|| "No entity was found".to_owned()),
            DataTarget::Block(pos) => self
                .block_nbt(*pos)
                .ok_or_else(|| "The target block is not a block entity".to_owned()),
        }
    }

    /// Stores a modified compound back into its target.
    pub(in crate::game) fn write_data(
        &mut self,
        target: &DataTarget,
        old: &Compound,
        new: Compound,
    ) -> Result<(), String> {
        match target {
            DataTarget::Storage(id) => {
                if new.is_empty() {
                    self.cmd.storage.remove(id);
                } else {
                    self.cmd.storage.insert(id.clone(), new);
                }
                Ok(())
            }
            DataTarget::Entity(Ent::Player(_)) => Err("Unable to modify player data".into()),
            DataTarget::Entity(entity) => self.write_entity(*entity, old, &new),
            DataTarget::Block(pos) => self.write_block_data(*pos, old, &new),
        }
    }

    fn write_entity(&mut self, entity: Ent, old: &Compound, new: &Compound) -> Result<(), String> {
        if let Ent::Special(id) = entity {
            return self.write_special(id, old, new);
        }
        let Ent::Mob(id) = entity else {
            return Err("This entity's data cannot be modified on this server".into());
        };
        let changed: Vec<&String> = new
            .0
            .keys()
            .chain(old.0.keys())
            .filter(|key| old.get(key) != new.get(key))
            .collect();
        for key in changed {
            match key.as_str() {
                "Pos" | "Rotation" | "Health" | "Tags" | "CustomName" | "CustomNameVisible"
                | "NoAI" | "Motion" => {}
                key if self.mobs.get(&id).is_some_and(|m| display_key(m.name, key, new.get(key))) => {}
                "variant" if self.mobs.get(&id).is_some_and(|m| {
                    m.pet_appearance().is_some() && (new.get("variant").is_none()
                        || new.get_str("variant").and_then(|v| crate::game::mobs::pets::pet_variant(m.name, v)).is_some())
                }) => {}
                "Tame" if self.mobs.get(&id).is_some_and(|m| {
                    crate::game::mobs::mount_screen::has_mount_screen(m.name)
                }) && new.get("Tame").is_none_or(|v| nbt::number(v).is_some()) => {}
                "Offers" | "VillagerData" if self.npc_of(id).is_some() => {}
                other => {
                    return Err(format!(
                        "The entity tag '{other}' cannot be modified on this server"
                    ));
                }
            }
        }
        let number = |tag: Option<&Tag>| tag.and_then(nbt::number);
        // `Entity.setCustomName` / `setCustomNameVisible` (a removed key clears them).
        if new.get("CustomName") != old.get("CustomName")
            && let Some(mob) = self.mobs.get_mut(&id)
        {
            mob.apply_custom_name(new.get("CustomName").cloned());
        }
        if new.get("CustomNameVisible") != old.get("CustomNameVisible")
            && let Some(mob) = self.mobs.get_mut(&id)
        {
            mob.common.set_custom_name_visible(number(new.get("CustomNameVisible")).is_some_and(|v| v != 0.0));
        }
        if let Some(Tag::List(pos)) = new.get("Pos") {
            let values: Vec<f64> = pos.iter().filter_map(nbt::number).collect();
            let [x, y, z] = values[..] else {
                return Err("Pos must hold three numbers".into());
            };
            if !self.teleport_mob(id, x, y, z) {
                return Err("Unable to move the entity there".into());
            }
        }
        if let Some(Tag::List(rotation)) = new.get("Rotation") {
            let values: Vec<f64> = rotation.iter().filter_map(nbt::number).collect();
            if let (Some(mob), [yaw, pitch]) = (self.mobs.get_mut(&id), values[..].as_ref()) {
                mob.rotation.yaw = *yaw as f32;
                mob.rotation.pitch = *pitch as f32;
            }
        }
        if new.get("variant") != old.get("variant")
            && let Some(mob) = self.mobs.get_mut(&id)
        {
            if mob.name == "minecraft:chicken" {
                mob.chicken_variant = Some(crate::game::mobs::variant_from_id(
                    new.get_str("variant").unwrap_or("minecraft:temperate")
                ));
            } else if matches!(mob.name, "minecraft:cow" | "minecraft:pig") {
                if let Some(key) = new.get_str("variant") {
                    mob.common.extra.insert("variant", namespaced(key));
                } else {
                    mob.common.extra.0.remove("variant");
                }
            } else if let Some(key) = new.get_str("variant")
                .and_then(|v| crate::game::mobs::pets::pet_variant(mob.name, v))
            {
                mob.common.extra.insert("variant", format!("minecraft:{key}"));
            } else {
                mob.common.extra.0.remove("variant");
            }
        }
        if let Some(mob) = self.mobs.get_mut(&id) {
            if new.get("sound_variant") != old.get("sound_variant") {
                if let Some(key) = new.get_str("sound_variant") {
                    mob.common.extra.insert("sound_variant", namespaced(key));
                } else {
                    mob.common.extra.0.remove("sound_variant");
                }
            }
            for key in ["HasNectar", "weather_state", "state", "MoreCarrotTicks"] {
                if new.get(key) == old.get(key) || !display_key(mob.name, key, new.get(key)) {
                    continue;
                }
                if let Some(value) = new.get(key) {
                    mob.common.extra.insert(key, value.clone());
                } else {
                    mob.common.extra.0.remove(key);
                }
                if key == "state" {
                    mob.beh.fauna.state_since = self.ticks;
                }
            }
        }
        if new.get("Tame") != old.get("Tame")
            && let Some(mob) = self.mobs.get_mut(&id)
        {
            let tamed = number(new.get("Tame")).is_some_and(|v| v != 0.0);
            mob.set_flag("Tame", tamed);
            if !tamed { mob.common.extra.0.remove("Owner"); }
            self.announce_tame(id);
        }
        if new.get("NoAI") != old.get("NoAI")
            && let Some(mob) = self.mobs.get_mut(&id)
        {
            // `Mob.setNoAi`: only a set flag is stored.
            if number(new.get("NoAI")).is_some_and(|v| v != 0.0) {
                mob.common.extra.insert("NoAI", Tag::Byte(1));
            } else {
                mob.common.extra.0.remove("NoAI");
            }
        }
        if new.get("Motion") != old.get("Motion")
            && let Some(Tag::List(motion)) = new.get("Motion")
            && let Some(mob) = self.mobs.get_mut(&id)
        {
            let values: Vec<f64> = motion.iter().filter_map(nbt::number).collect();
            let [x, y, z] = values[..] else {
                return Err("Motion must hold three numbers".into());
            };
            // `Entity.load`: each component beyond 10 is dropped to 0.
            let clamp = |v: f64| if v.abs() > 10.0 { 0.0 } else { v };
            mob.velocity = crate::session::Velocity { x: clamp(x), y: clamp(y), z: clamp(z) };
        }
        if let Some(health) = number(new.get("Health"))
            && let Some(mob) = self.mobs.get_mut(&id)
        {
            mob.health = (health as f32).min(mob.attributes.health);
        }
        if let Some(Tag::Compound(d)) = new.get("VillagerData")
            && let Some(npc) = self.npc_of_mut(id)
        {
            if let Some(p) = d
                .get_str("profession")
                .and_then(crate::game::trading::Profession::from_name)
            {
                npc.profession = p;
            }
            if let Some(l) = d.get_i32("level") {
                npc.level = l.clamp(1, 5);
            }
        }
        if let Some(Tag::Compound(offers)) = new.get("Offers")
            && let Some(npc) = self.npc_of_mut(id)
        {
            npc.offers = Some(crate::game::trading::offers_from_nbt(offers));
        }
        if let Some(uuid) = self.ent_uuid(entity) {
            let tags: std::collections::BTreeSet<String> = match new.get("Tags") {
                Some(Tag::List(list)) => list
                    .iter()
                    .filter_map(|t| t.as_str().map(str::to_owned))
                    .collect(),
                _ => Default::default(),
            };
            if tags.is_empty() {
                self.cmd.tags.remove(&uuid);
            } else {
                self.cmd.tags.insert(uuid, tags);
            }
        }
        Ok(())
    }

    /// `/data merge entity` on a special entity: the vanilla keys live in its saved compound.
    fn write_special(&mut self, id: i32, old: &Compound, new: &Compound) -> Result<(), String> {
        let uuid = self.specials.get(&id).map(|s| s.uuid).ok_or("No entity was found")?;
        let Some(special) = self.specials.get_mut(&id) else {
            return Err("No entity was found".into());
        };
        for key in new.0.keys().chain(old.0.keys()) {
            if old.get(key) == new.get(key) {
                continue;
            }
            match key.as_str() {
                "id" | "UUID" | "Pos" | "Rotation" | "Tags" => {}
                other => match new.get(other) {
                    Some(value) => {
                        special.common.extra.insert(other.to_owned(), value.clone());
                    }
                    None => {
                        special.common.extra.0.remove(other);
                    }
                },
            }
        }
        let number = |tag: &Tag| nbt::number(tag);
        if let Some(Tag::List(pos)) = new.get("Pos") {
            let values: Vec<f64> = pos.iter().filter_map(number).collect();
            let [x, y, z] = values[..] else {
                return Err("Pos must hold three numbers".into());
            };
            special.position = composter_world::Position { x, y, z };
        }
        if let Some(Tag::List(rotation)) = new.get("Rotation") {
            let values: Vec<f64> = rotation.iter().filter_map(number).collect();
            if let [yaw, pitch] = values[..] {
                special.rotation.yaw = yaw as f32;
                special.rotation.pitch = pitch as f32;
            }
        }
        let tags: std::collections::BTreeSet<String> = match new.get("Tags") {
            Some(Tag::List(list)) => list.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect(),
            _ => Default::default(),
        };
        if tags.is_empty() {
            self.cmd.tags.remove(&uuid);
        } else {
            self.cmd.tags.insert(uuid, tags);
        }
        Ok(())
    }

    fn write_block_data(
        &mut self,
        pos: BlockPos,
        old: &Compound,
        new: &Compound,
    ) -> Result<(), String> {
        if let Some(BlockEntity::CommandBlock(_)) = self.chunks.entity(pos) {
            return self.write_command_block_data(pos, new);
        }
        for key in new.0.keys().chain(old.0.keys()) {
            if old.get(key) != new.get(key) && key != "Items" {
                return Err(format!(
                    "The block entity tag '{key}' cannot be modified on this server"
                ));
            }
        }
        if old.get("Items") == new.get("Items") {
            return Ok(());
        }
        let Some((stacks, _)) = self.chunks.container_mut(pos) else {
            return Err("This block entity's contents cannot be modified on this server".into());
        };
        for slot in stacks.iter_mut() {
            *slot = None;
        }
        if let Some(Tag::List(list)) = new.get("Items") {
            for entry in list {
                let Tag::Compound(entry) = entry else {
                    continue;
                };
                let slot = match entry.get("Slot") {
                    Some(Tag::Byte(s)) => usize::try_from(*s).ok(),
                    _ => None,
                };
                if let (Some(slot), Some(stack)) = (slot, stack_from_nbt(entry))
                    && slot < stacks.len()
                {
                    stacks[slot] = Some(stack);
                }
            }
        }
        Ok(())
    }

    /// `CommandBlockEntity.loadAdditional` (through `BaseCommandBlock.load`): `/data` on a command
    /// block rewrites its command and redstone bookkeeping without running it.
    fn write_command_block_data(&mut self, pos: BlockPos, new: &Compound) -> Result<(), String> {
        let flag = |key: &str, default: bool| match new.get(key) {
            Some(Tag::Byte(b)) => *b != 0,
            Some(Tag::Int(i)) => *i != 0,
            _ => default,
        };
        let command = match new.get("Command") {
            Some(Tag::String(c)) => c.clone(),
            _ => String::new(),
        };
        let success = match new.get("SuccessCount") {
            Some(Tag::Int(n)) => *n,
            _ => 0,
        };
        let last = match new.get("LastExecution") {
            Some(Tag::Long(n)) => *n,
            _ => -1,
        };
        let (track, update) = (flag("TrackOutput", true), flag("UpdateLastExecution", true));
        let (powered, met, auto) = (flag("powered", false), flag("conditionMet", false), flag("auto", false));
        if let Some(BlockEntity::CommandBlock(block)) = self.chunks.entity_mut(pos) {
            block.command = command;
            block.success_count = success;
            block.track_output = track;
            if !track {
                block.last_output = None;
            }
            block.update_last_execution = update;
            block.last_execution = last;
            block.powered = powered;
            block.condition_met = met;
            block.auto = auto;
        }
        self.send_block_entity(pos);
        Ok(())
    }

    fn data_label(&self, target: &DataTarget) -> String {
        match target {
            DataTarget::Storage(id) => id.clone(),
            DataTarget::Entity(entity) => self.ent_label(*entity),
            DataTarget::Block(pos) => format!("{}, {}, {}", pos.x, pos.y, pos.z),
        }
    }

    fn query_text(&self, target: &DataTarget, tag: &Tag) -> String {
        let label = self.data_label(target);
        // Command feedback uses the display visitor, not the compact
        // serialization used for paths, storage and command arguments.
        let text = match tag {
            Tag::List(items) => format!("[{}]", items.iter().map(nbt::snbt).collect::<Vec<_>>().join(", ")),
            _ => nbt::snbt(tag),
        };
        match target {
            DataTarget::Storage(_) => format!("Storage {label} has the following contents: {text}"),
            DataTarget::Entity(_) => format!("{label} has the following entity data: {text}"),
            DataTarget::Block(_) => format!("{label} has the following block data: {text}"),
        }
    }

    fn modified_text(&self, target: &DataTarget) -> String {
        let label = self.data_label(target);
        match target {
            DataTarget::Storage(_) => format!("Modified storage {label}"),
            DataTarget::Entity(_) => format!("Modified entity data of {label}"),
            DataTarget::Block(_) => format!("Modified block data of {label}"),
        }
    }

    pub(in crate::game) fn cmd_data(&mut self, source: CommandSource, rest: &str) {
        match self.run_data(source, rest) {
            Ok((text, result, show)) => {
                if show {
                    self.reply_success(source, text, true);
                }
                self.finish(result, true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    /// `(feedback, result, whether the feedback goes to the admins too)`.
    fn run_data(
        &mut self,
        source: CommandSource,
        rest: &str,
    ) -> Result<(String, i32, bool), String> {
        let incomplete = || "Unknown or incomplete command, see below for error".to_owned();
        let (sub, rest) = split_first_token(rest).ok_or_else(incomplete)?;
        match sub {
            "get" => {
                let (target, rest) = self.parse_data_target(source, rest)?;
                let data = Tag::Compound(self.read_data(&target)?);
                let (path_text, rest) = nbt::split_arg(rest);
                if path_text.is_empty() {
                    return Ok((self.query_text(&target, &data), 1, true));
                }
                let path = Path::parse(path_text)?;
                let (scale_text, trailing) = nbt::split_arg(rest);
                if !trailing.is_empty() {
                    return Err("Incorrect argument for command".into());
                }
                let tag = single(&data, &path)?;
                if scale_text.is_empty() {
                    let result = match &tag {
                        Tag::List(v) => v.len() as i32,
                        Tag::ByteArray(v) => v.len() as i32,
                        Tag::IntArray(v) => v.len() as i32,
                        Tag::LongArray(v) => v.len() as i32,
                        Tag::Compound(c) => c.len() as i32,
                        Tag::String(s) => s.chars().count() as i32,
                        other => nbt::number(other)
                            .map(|n| n.floor() as i32)
                            .ok_or_else(|| {
                                format!("Found no elements matching {}", path.text())
                            })?,
                    };
                    return Ok((self.query_text(&target, &tag), result, true));
                }
                let scale: f64 = scale_text
                    .parse()
                    .map_err(|_| format!("Expected double, found '{scale_text}'"))?;
                let value = nbt::number(&tag).ok_or_else(|| {
                    format!("Can't get {}; only numeric tags are allowed", path.text())
                })?;
                let result = (value * scale).floor() as i32;
                let location = match &target {
                    DataTarget::Storage(id) => format!(" in storage {id}"),
                    DataTarget::Block(pos) => format!(" at {}, {}, {}", pos.x, pos.y, pos.z),
                    DataTarget::Entity(_) => String::new(),
                };
                Ok((
                    format!(
                        "{}{location} after scale factor of {scale:.2} is {result}",
                        path.text()
                    ),
                    result,
                    true,
                ))
            }
            "merge" => {
                let (target, rest) = self.parse_data_target(source, rest)?;
                let (text, trailing) = nbt::split_arg(rest);
                if text.is_empty() {
                    return Err(incomplete());
                }
                if !trailing.is_empty() {
                    return Err("Incorrect argument for command".into());
                }
                let patch = nbt::parse_compound(text)?;
                let old = self.read_data(&target)?;
                let mut new = old.clone();
                nbt::merge(&mut new, &patch);
                if new == old {
                    return Err(
                        "Nothing changed. The specified properties already have these values"
                            .into(),
                    );
                }
                self.write_data(&target, &old, new)?;
                Ok((self.modified_text(&target), 1, true))
            }
            "remove" => {
                let (target, rest) = self.parse_data_target(source, rest)?;
                let (path_text, trailing) = nbt::split_arg(rest);
                if path_text.is_empty() {
                    return Err(incomplete());
                }
                if !trailing.is_empty() {
                    return Err("Incorrect argument for command".into());
                }
                let path = Path::parse(path_text)?;
                let old = self.read_data(&target)?;
                let mut root = Tag::Compound(old.clone());
                let removed = nbt::remove(&mut root, &path.nodes);
                let Tag::Compound(new) = root else {
                    return Err(
                        "Nothing changed. The specified properties already have these values"
                            .into(),
                    );
                };
                if removed == 0 {
                    return Err(
                        "Nothing changed. The specified properties already have these values"
                            .into(),
                    );
                }
                self.write_data(&target, &old, new)?;
                Ok((self.modified_text(&target), removed as i32, true))
            }
            "modify" => self.data_modify(source, rest),
            _ => Err("Incorrect argument for command".into()),
        }
    }

    fn data_modify(
        &mut self,
        source: CommandSource,
        rest: &str,
    ) -> Result<(String, i32, bool), String> {
        let incomplete = || "Unknown or incomplete command, see below for error".to_owned();
        let (target, rest) = self.parse_data_target(source, rest)?;
        let (path_text, rest) = nbt::split_arg(rest);
        if path_text.is_empty() {
            return Err(incomplete());
        }
        let path = Path::parse(path_text)?;
        let (op, rest) = nbt::split_arg(rest);
        let (op, rest, index) = match op {
            "insert" => {
                let (index_text, rest) = nbt::split_arg(rest);
                let index: i32 = index_text
                    .parse()
                    .map_err(|_| format!("Expected integer, found '{index_text}'"))?;
                ("insert", rest, Some(index))
            }
            "append" | "prepend" | "merge" | "set" => (op, rest, None),
            "" => return Err(incomplete()),
            _ => return Err("Incorrect argument for command".into()),
        };
        let (source_kind, rest) = nbt::split_arg(rest);
        let values: Vec<Tag> = match source_kind {
            "value" => {
                let (text, trailing) = nbt::split_arg(rest);
                if text.is_empty() {
                    return Err(incomplete());
                }
                if !trailing.is_empty() {
                    return Err("Incorrect argument for command".into());
                }
                vec![nbt::parse_snbt(text)?]
            }
            "compute" => {
                let (tag, trailing) = self.compute_data_source(source, rest)?;
                if !trailing.trim().is_empty() {
                    return Err("Incorrect argument for command".into());
                }
                vec![tag]
            }
            "from" | "string" => {
                let (other, rest) = self.parse_data_target(source, rest)?;
                let data = Tag::Compound(self.read_data(&other)?);
                let (other_path, rest) = nbt::split_arg(rest);
                let other_text = other_path.to_owned();
                let found = if other_path.is_empty() {
                    vec![data]
                } else {
                    let other_path = Path::parse(other_path)?;
                    nbt::get(&data, &other_path.nodes)
                };
                if source_kind == "from" {
                    if !rest.trim().is_empty() {
                        return Err("Incorrect argument for command".into());
                    }
                    found
                } else {
                    let (start, rest) = nbt::split_arg(rest);
                    let (end, trailing) = nbt::split_arg(rest);
                    if !trailing.is_empty() {
                        return Err("Incorrect argument for command".into());
                    }
                    let start = start
                        .parse::<i32>()
                        .map(Some)
                        .or_else(|e| if start.is_empty() { Ok(None) } else { Err(e) })
                        .map_err(|_| format!("Expected integer, found '{start}'"))?;
                    let end = end
                        .parse::<i32>()
                        .map(Some)
                        .or_else(|e| if end.is_empty() { Ok(None) } else { Err(e) })
                        .map_err(|_| format!("Expected integer, found '{end}'"))?;
                    let [Tag::String(text)] = found.as_slice() else {
                        return Err(match found.first() {
                            Some(other) => format!("Expected a value: got {}", nbt::snbt(other)),
                            None => format!("Can't get {other_text}; tag doesn't exist"),
                        });
                    };
                    let chars: Vec<char> = text.chars().collect();
                    let len = chars.len() as i32;
                    let clamp = |v: i32| if v < 0 { len + v } else { v };
                    let (from, to) = (clamp(start.unwrap_or(0)), clamp(end.unwrap_or(len)));
                    if from < 0 || to > len || from > to {
                        return Err(format!(
                            "Invalid substring range {from}..{to} for string of length {len}"
                        ));
                    }
                    vec![Tag::String(
                        chars[from as usize..to as usize].iter().collect(),
                    )]
                }
            }
            "" => return Err(incomplete()),
            _ => return Err("Incorrect argument for command".into()),
        };
        if values.is_empty() {
            return Err("Can't get the source; tag doesn't exist".into());
        }
        let old = self.read_data(&target)?;
        let mut root = Tag::Compound(old.clone());
        let mut failure: Option<String> = None;
        let mut changed = 0usize;
        for value in &values {
            let before = root.clone();
            let visited = nbt::walk(&mut root, &path.nodes, true, &mut |node| {
                if failure.is_some() {
                    return;
                }
                match op {
                    "set" => *node = value.clone(),
                    "merge" => match (&mut *node, value) {
                        (Tag::Compound(t), Tag::Compound(s)) => nbt::merge(t, s),
                        (Tag::Compound(_), other) => {
                            failure = Some(format!("Expected an object: got {}", nbt::snbt(other)));
                        }
                        (other, _) => {
                            failure = Some(format!("Expected an object: got {}", nbt::snbt(other)));
                        }
                    },
                    _ => {
                        let at = match op {
                            "prepend" => Some(0),
                            "insert" => index,
                            _ => None,
                        };
                        if let Err(e) = nbt::insert_into(node, at, std::slice::from_ref(value)) {
                            failure = Some(e);
                        }
                    }
                }
            });
            if let Some(error) = failure {
                return Err(error);
            }
            if visited > 0 && (root != before || matches!(op, "append" | "prepend" | "insert")) {
                changed += visited;
            }
        }
        if changed == 0 {
            return Err(
                "Nothing changed. The specified properties already have these values".into(),
            );
        }
        let Tag::Compound(new) = root else {
            return Err("Expected object".into());
        };
        self.write_data(&target, &old, new)?;
        Ok((self.modified_text(&target), changed as i32, true))
    }

    /// `execute if data <target> <path>`: how many values the path selects.
    pub(in crate::game) fn data_count(
        &self,
        target: &DataTarget,
        path: &Path,
    ) -> Result<i32, String> {
        let data = match self.read_data(target) {
            Ok(data) => Tag::Compound(data),
            Err(e) if e.starts_with("No ") || e.starts_with("The target block") => return Ok(0),
            Err(e) => return Err(e),
        };
        Ok(nbt::get(&data, &path.nodes).len() as i32)
    }

    /// `execute store ... <target> <path> <type> <scale>`.
    pub(in crate::game) fn data_store(
        &mut self,
        target: &DataTarget,
        path: &Path,
        kind: &str,
        scale: f64,
        value: i32,
    ) -> Result<(), String> {
        let old = self.read_data(target)?;
        let scaled = f64::from(value) * scale;
        let tag = match kind {
            "byte" => Tag::Byte(scaled as i32 as i8),
            "short" => Tag::Short(scaled as i32 as i16),
            "int" => Tag::Int(scaled as i32),
            "long" => Tag::Long(scaled as i64),
            "float" => Tag::Float(scaled as f32),
            _ => Tag::Double(scaled),
        };
        let mut root = Tag::Compound(old.clone());
        nbt::walk(&mut root, &path.nodes, true, &mut |node| {
            *node = tag.clone()
        });
        if let Tag::Compound(new) = root
            && new != old
        {
            self.write_data(target, &old, new)?;
        }
        Ok(())
    }
}

/// The one value a path selects.
fn single(data: &Tag, path: &Path) -> Result<Tag, String> {
    let mut found = nbt::get(data, &path.nodes);
    match found.len() {
        0 => Err(format!("Found no elements matching {}", path.text())),
        1 => Ok(found.remove(0)),
        _ => Err("This argument accepts a single NBT value".into()),
    }
}
