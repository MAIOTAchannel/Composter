//! `/loot <target> <source>` (`LootCommand`): rolls a loot table and puts the result into a
//! container, an inventory slot, a player's inventory or the world.
//!
//! Block loot (`mine`) uses the block loot evaluator the game breaks blocks with; every other
//! table is rolled by `composter_data::loot_json`, whose stacks carry their data components (see
//! `game::loot_items` for the conversion to item stacks).

use composter_data::items::max_stack_size;
use composter_data::loot_json::{self, DamageInfo, EntityInfo, JsonContext};
use composter_world::{BlockPos, Dimension};

use super::effect::display_name;
use super::item_cmd::{item_label, slot_set};
use super::selector::Ent;
use super::{CommandSource, Game, Position, Slot, Velocity};
use crate::game::inventory::{add_to_main, enchant_level};
use crate::game::loot_items::{ChunkWorld, enchantment_list, new_item, player_info, tag_to_json};
use crate::session::ItemStack;

const INCOMPLETE: &str = "Unknown or incomplete command, see below for error";

enum Target {
    ReplaceEntity(Vec<usize>, String, Option<i32>),
    ReplaceBlock(BlockPos, String, Option<i32>),
    Insert(BlockPos),
    Give(Vec<usize>),
    Spawn(Position),
}

impl Game {
    pub(in crate::game) fn cmd_loot(&mut self, source: CommandSource, rest: &str) {
        match self.loot_command(source, rest) {
            Ok((text, count)) => {
                self.reply_success(source, text, false);
                self.finish(count, true);
            }
            Err(error) if error.starts_with("Can't find element '") || error.starts_with("Failed to parse structure:") => {
                self.registry_failure(source, "loot", rest, error)
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn loot_command(&mut self, source: CommandSource, rest: &str) -> Result<(String, i32), String> {
        let words: Vec<&str> = rest.split_whitespace().collect();
        let exec = self.ctx(source);
        let mut at = 0;
        let mut take = |n: usize| -> Result<&[&str], String> {
            let slice = words.get(at..at + n).ok_or(INCOMPLETE)?;
            at += n;
            Ok(slice)
        };
        let optional_count = |words: &[&str], at: &mut usize| -> Result<Option<i32>, String> {
            match words.get(*at).and_then(|w| w.parse::<i32>().ok()) {
                Some(n) if n < 0 => Err(format!("Integer must not be less than 0, found {n}")),
                Some(n) => {
                    *at += 1;
                    Ok(Some(n))
                }
                None => Ok(None),
            }
        };
        let players_of = |game: &mut Game, text: &str| -> Result<Vec<usize>, String> {
            Ok(game
                .select(source, text, true)?
                .iter()
                .filter_map(|e| match e {
                    Ent::Player(u) => game.player_index(*u),
                    _ => None,
                })
                .collect())
        };
        let kind = take(1)?[0];
        let target = match kind {
            "replace" => match take(1)?[0] {
                "entity" => {
                    let who = take(1)?[0];
                    let players = {
                        let found = self.select(source, who, false)?;
                        found
                            .iter()
                            .filter_map(|e| match e {
                                Ent::Player(u) => self.player_index(*u),
                                _ => None,
                            })
                            .collect()
                    };
                    let slot = take(1)?[0].to_owned();
                    let count = optional_count(&words, &mut at)?;
                    Target::ReplaceEntity(players, slot, count)
                }
                "block" => {
                    let pos = self.exec_block_pos(&exec, take(3)?)?;
                    let slot = take(1)?[0].to_owned();
                    let count = optional_count(&words, &mut at)?;
                    Target::ReplaceBlock(pos, slot, count)
                }
                _ => return Err("Incorrect argument for command".into()),
            },
            "insert" => Target::Insert(self.exec_block_pos(&exec, take(3)?)?),
            "give" => {
                let who = take(1)?[0];
                Target::Give(players_of(self, who)?)
            }
            "spawn" => Target::Spawn(self.exec_vec3(&exec, take(3)?)?),
            _ => return Err("Incorrect argument for command".into()),
        };
        // The source.
        let source_kind = *words.get(at).ok_or(INCOMPLETE)?;
        at += 1;
        let tail = &words[at..];
        let mut rng_ctx = JsonContext::default();
        let mut from_table: Option<String> = None;
        let drops: Vec<ItemStack> = match source_kind {
            "loot" => {
                rng_ctx.origin = Some([exec.pos.x, exec.pos.y, exec.pos.z]);
                rng_ctx.this_entity = self.loot_executor_info(&exec);
                if tail.first().is_some_and(|t| t.starts_with('{')) {
                    // An inline table (`ResourceOrIdArgument`).
                    let table = super::nbt::parse_snbt(&tail.join(" "))?;
                    let table = tag_to_json(&table);
                    validate_table_tags(&table)?;
                    self.roll_inline(&table, &rng_ctx)
                } else {
                    let [table] = tail else {
                        return Err(INCOMPLETE.into());
                    };
                    self.roll_table(table, &rng_ctx)?
                }
            }
            "fish" => {
                let [table, x, y, z, tool @ ..] = tail else {
                    return Err(INCOMPLETE.into());
                };
                let pos = self.exec_block_pos(&exec, &[x, y, z])?;
                let tool = self.tool_context(source, tool)?;
                let origin = [f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5];
                let this_entity = self.loot_executor_info(&exec);
                // The same roll as a bobber's catch (`LootContextParamSets.FISHING`), at no luck.
                self.fishing_loot(table, origin, tool.as_ref(), this_entity)?
            }
            "kill" => {
                let [who] = tail else {
                    return Err(INCOMPLETE.into());
                };
                let target_entity = self.single_entity(source, who)?;
                let name = self.ent_type(target_entity);
                let table = name.strip_prefix("minecraft:").unwrap_or(&name).to_owned();
                let id = format!("entities/{table}");
                if matches!(target_entity, Ent::Player(_) | Ent::Item(_))
                    || composter_data::datapack::loot_table(&id).is_none()
                {
                    return Err(format!(
                        "Entity {} has no loot table",
                        self.ent_label(target_entity)
                    ));
                }
                rng_ctx.killed_by_player = matches!(exec.executor, Some(Ent::Player(_)));
                rng_ctx.origin = Some([exec.pos.x, exec.pos.y, exec.pos.z]);
                rng_ctx.this_entity = Some(EntityInfo {
                    kind: self.ent_type(target_entity),
                    ..Default::default()
                });
                if let Some(Ent::Player(uuid)) = exec.executor
                    && let Some(i) = self.player_index(uuid)
                {
                    let held = self.players[i].inventory[usize::from(self.players[i].held)].clone();
                    rng_ctx.looting = held.as_ref().map_or(0, |s| enchant_level(s, "minecraft:looting"));
                    rng_ctx.killer_enchantments = held.as_ref().map(enchantment_list).unwrap_or_default();
                    let killer = player_info(held.as_ref());
                    rng_ctx.damage = Some(DamageInfo {
                        tags: vec!["minecraft:is_player_attack".into()],
                        source_entity: Some(killer.clone()),
                        direct_entity: Some(killer.clone()),
                    });
                    rng_ctx.direct_killer = Some(killer.clone());
                    rng_ctx.killer = Some(killer);
                }
                from_table = Some(format!("minecraft:{id}"));
                self.roll_table(&id, &rng_ctx)?
            }
            "mine" => {
                let [x, y, z, tool @ ..] = tail else {
                    return Err(INCOMPLETE.into());
                };
                let pos = self.exec_block_pos(&exec, &[x, y, z])?;
                if !self.chunks.ensure(pos.chunk()) {
                    return Err("That position is not loaded".into());
                }
                let tool = self.tool_context(source, tool)?;
                let state = self.block_at(pos).unwrap_or_default();
                let block = composter_data::blocks::name(state).unwrap_or("minecraft:air");
                if !composter_data::loot::has_table(state) {
                    return Err(format!(
                        "Block {} has no loot table",
                        display_name(block.strip_prefix("minecraft:").unwrap_or(block))
                    ));
                }
                from_table = Some(format!("minecraft:blocks/{}", block.strip_prefix("minecraft:").unwrap_or(block)));
                let ctx = match &tool {
                    Some(s) => composter_data::loot::LootContext::player(
                        Some(s.item),
                        enchant_level(s, "minecraft:silk_touch") > 0,
                        enchant_level(s, "minecraft:fortune"),
                    ),
                    None => composter_data::loot::LootContext::player(None, false, 0),
                };
                let found = {
                    let chunks = &self.chunks;
                    let block_at = |p| chunks.block_at(p);
                    composter_data::loot::block_drops_at(state, &ctx, pos, &block_at, &mut self.rng)
                };
                let mut out = Vec::new();
                for (item, count) in found {
                    let max = u32::from(max_stack_size(item).max(1));
                    let mut left = count;
                    while left > 0 {
                        let n = left.min(max);
                        left -= n;
                        out.push(ItemStack::new(item, n as u8));
                    }
                }
                out
            }
            _ => return Err("Incorrect argument for command".into()),
        };
        let used = self.loot_deliver(&exec.dim, target, drops)?;
        let text = match (used.as_slice(), &from_table) {
            ([one], None) => format!("Dropped {} {}", one.as_ref().map_or(0, |s| s.count), stack_label(one)),
            ([one], Some(table)) => format!(
                "Dropped {} {} from loot table {table}",
                one.as_ref().map_or(0, |s| s.count),
                stack_label(one)
            ),
            (many, None) => format!("Dropped {} items", many.len()),
            (many, Some(table)) => format!("Dropped {} items from loot table {table}", many.len()),
        };
        Ok((text, used.len() as i32))
    }

    /// The tool of `fish` and `mine`: nothing (bare hand), an item, `mainhand` or `offhand`.
    fn tool_context(&self, source: CommandSource, tool: &[&str]) -> Result<Option<ItemStack>, String> {
        match tool {
            [] => Ok(None),
            [hand @ ("mainhand" | "offhand")] => {
                let exec = self.ctx(source);
                let Some(Ent::Player(uuid)) = exec.executor else {
                    return Err(if exec.executor.is_none() {
                        "That command cannot be run from the console or a command block without an entity".to_owned()
                    } else {
                        "Entity can't hold any items".to_owned()
                    });
                };
                let i = self.player_index(uuid).ok_or("No player was found")?;
                Ok(if *hand == "mainhand" {
                    self.players[i].inventory[usize::from(self.players[i].held)].clone()
                } else {
                    self.players[i].inventory[40].clone()
                })
            }
            [item] => super::item::parse(item).map(Some),
            _ => Err("Incorrect argument for command".into()),
        }
    }

    /// The entity facts of the command's executor.
    fn loot_executor_info(&self, exec: &super::selector::Exec) -> Option<EntityInfo> {
        match exec.executor? {
            Ent::Player(uuid) => {
                let i = self.player_index(uuid)?;
                Some(player_info(self.players[i].inventory[usize::from(self.players[i].held)].as_ref()))
            }
            other => Some(EntityInfo {
                kind: self.ent_type(other),
                ..Default::default()
            }),
        }
    }

    fn roll_inline(&mut self, table: &serde_json::Value, ctx: &JsonContext) -> Vec<ItemStack> {
        let rolled = {
            let mut world = ChunkWorld::new(&self.chunks, &mut self.maps, &*self.generator, self.dim);
            loot_json::roll_value(table, ctx, &mut world, &mut self.rng)
        };
        rolled.iter().filter_map(new_item).collect()
    }

    fn roll_table(&mut self, table: &str, ctx: &JsonContext) -> Result<Vec<ItemStack>, String> {
        let id = table.strip_prefix("minecraft:").unwrap_or(table);
        let rolled = {
            let mut world = ChunkWorld::new(&self.chunks, &mut self.maps, &*self.generator, self.dim);
            loot_json::roll_table(id, ctx, &mut world, &mut self.rng)
                .filter(|_| !table.contains(':') || table.starts_with("minecraft:"))
        };
        let rolled = rolled.ok_or_else(|| {
            format!(
                "Can't find element '{}' in registry 'minecraft:loot_table'",
                if table.contains(':') { table.to_owned() } else { format!("minecraft:{table}") }
            )
        })?;
        Ok(rolled.iter().filter_map(new_item).collect())
    }

    /// Puts the drops where the target says; returns the stacks that were used (an empty slot
    /// filler counts as `None`).
    fn loot_deliver(
        &mut self,
        dim: &Dimension,
        target: Target,
        drops: Vec<ItemStack>,
    ) -> Result<Vec<Option<ItemStack>>, String> {
        let _ = dim;
        let mut used: Vec<Option<ItemStack>> = Vec::new();
        match target {
            Target::Give(players) => {
                for drop in &drops {
                    for &i in &players {
                        if add_to_main(&mut self.players[i], drop.clone()) == 0 {
                            used.push(Some(drop.clone()));
                        }
                    }
                }
                for &i in &players {
                    self.flush_slots(i);
                }
            }
            Target::Spawn(position) => {
                for drop in drops {
                    if self
                        .spawn_item_raw(position, drop.clone(), Velocity::default(), 10)
                        .is_some()
                    {
                        used.push(Some(drop));
                    }
                }
            }
            Target::Insert(pos) => {
                let Some((stacks, _)) = self.chunks.container_mut(pos) else {
                    return Err(format!(
                        "Target position {}, {}, {} is not a container",
                        pos.x, pos.y, pos.z
                    ));
                };
                for drop in drops {
                    let mut left = drop.clone();
                    let mut changed = false;
                    for slot in stacks.iter_mut() {
                        if left.count == 0 {
                            break;
                        }
                        match slot {
                            None => {
                                *slot = Some(left.clone());
                                left.count = 0;
                                changed = true;
                                break;
                            }
                            Some(current) if current.stacks_with(&left) => {
                                let max = max_stack_size(current.item);
                                let moved = left.count.min(max.saturating_sub(current.count));
                                current.count += moved;
                                left.count -= moved;
                                changed |= moved > 0;
                            }
                            Some(_) => {}
                        }
                    }
                    if changed {
                        used.push(Some(drop));
                    }
                }
            }
            Target::ReplaceBlock(pos, slot_name, count) => {
                let Some((size, _)) = self.chunks.container(pos).map(|(s, n)| (s.len(), n)) else {
                    return Err(format!(
                        "Target position {}, {}, {} is not a container",
                        pos.x, pos.y, pos.z
                    ));
                };
                let slots = slot_set(&slot_name, Some(size))
                    .ok_or_else(|| format!("The target does not have slot {slot_name}"))?;
                let start = usize::from(slots[0]);
                let count = count.map_or(drops.len(), |c| c as usize);
                let (stacks, _) = self.chunks.container_mut(pos).ok_or("not a container")?;
                for k in 0..count {
                    let slot = start + k;
                    if slot >= stacks.len() {
                        break;
                    }
                    let item = drops.get(k).cloned();
                    stacks[slot] = item.clone();
                    used.push(item);
                }
            }
            Target::ReplaceEntity(players, slot_name, count) => {
                let slots = slot_set(&slot_name, None)
                    .ok_or_else(|| format!("The target does not have slot {slot_name}"))?;
                let start = slots[0];
                let count = count.map_or(drops.len(), |c| c as usize);
                for &i in &players {
                    for k in 0..count {
                        let slot = usize::from(start) + k;
                        if slot >= 41 {
                            break;
                        }
                        let item = drops.get(k).cloned();
                        self.players[i].put_slot(Slot::Inventory(slot as u8), item.clone());
                        used.push(item);
                    }
                    self.flush_slots(i);
                }
            }
        }
        Ok(used)
    }
}

/// Inline loot tables resolve item tags before rolling a pool (including
/// alternatives that happen not to be selected on this roll).
fn validate_table_tags(table: &serde_json::Value) -> Result<(), String> {
    fn entry(value: &serde_json::Value) -> Result<(), String> {
        if matches!(value["type"].as_str(), Some("tag" | "minecraft:tag"))
            && let Some(name) = value["items"].as_str().and_then(|s| s.strip_prefix('#'))
            && composter_data::tags::item_tag(name).is_none()
        {
            let id = super::world_cmds::full_id(name);
            return Err(format!("Failed to parse structure: Missing tag: '{id}' in 'minecraft:item'"));
        }
        for child in value["children"].as_array().into_iter().flatten() {
            entry(child)?;
        }
        if let Some(nested) = value.get("value").filter(|v| v.is_object()) {
            validate_table_tags(nested)?;
        }
        Ok(())
    }
    for pool in table["pools"].as_array().into_iter().flatten() {
        for value in pool["entries"].as_array().into_iter().flatten() {
            entry(value)?;
        }
    }
    Ok(())
}

fn stack_label(stack: &Option<ItemStack>) -> String {
    match stack {
        Some(s) => item_label(s),
        None => "[Air]".to_owned(),
    }
}
