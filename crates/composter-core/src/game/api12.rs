//! The operations of the twelfth Bukkit API round behind `CoreApi::ext_op`: the mutable recipe registry
//! (`addRecipe`, `removeRecipe`, `clearRecipes`, `resetRecipes`, `craftItem`). Arguments and results are
//! strings (see `natives.rs`); `None` is the failure answer, an empty list plain success.

use composter_data::recipes::{self, CookingKind, NewCooking, NewCrafting, RecipeKind};

use super::Game;
use crate::session::{ItemStack, ViewUpdate};

fn int(a: &[String], i: usize) -> i32 {
    a.get(i).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn text(a: &[String], i: usize) -> &str {
    a.get(i).map(String::as_str).unwrap_or("")
}

fn ok(b: bool) -> Option<Vec<String>> {
    b.then(Vec::new)
}

/// "12,40,41" -> the item ids; "-" is an empty cell (`None`).
fn cell(s: &str) -> Option<Option<Vec<u16>>> {
    if s == "-" {
        return Some(None);
    }
    let ids: Option<Vec<u16>> = s.split(',').map(|n| n.parse().ok()).collect();
    ids.filter(|v| !v.is_empty()).map(Some)
}

impl Game {
    /// The recipe book display ids of these names as they stand now.
    fn display_ids<'a>(names: impl Iterator<Item = &'a str>) -> Vec<u32> {
        names
            .filter_map(composter_data::recipe_book::displays)
            .flatten()
            .map(|(id, _)| id)
            .collect()
    }

    /// After a change of the recipe tables: players forget the recipes that are gone, clients are told, the
    /// crafting grids are matched again. `gone` are the names whose displays were visible before the change and
    /// `ids` their display ids (read before the change).
    fn recipes_changed(&mut self, gone: &[String], ids: Vec<u32>) {
        for p in &mut self.players {
            p.recipe_book.known.retain(|n| !gone.contains(n) || composter_data::recipe_book::known(n));
            p.recipe_book.highlighted.retain(|n| p.recipe_book.known.contains(n));
            p.send(ViewUpdate::RecipesChanged { removed_displays: ids.clone() });
            p.slot_dirty |= super::inventory::CRAFT_MASK;
        }
        // Whoever knew a name that is back (or replaced) gets its display again.
        for i in 0..self.players.len() {
            let again: Vec<(String, bool)> = self.players[i]
                .recipe_book
                .known
                .iter()
                .filter(|n| composter_data::recipe_book::known(n))
                .map(|n| (n.clone(), false))
                .collect();
            if !again.is_empty() {
                self.players[i].send(ViewUpdate::RecipeBookAdd { recipes: again, initial: false });
            }
        }
    }

    pub(super) fn api_op12(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        match op {
            "double_chest" => self.api_double_chest(composter_world::BlockPos::new(
                a.first()?.parse().ok()?,
                a.get(1)?.parse().ok()?,
                a.get(2)?.parse().ok()?,
            )),
            // -> [generation of the recipe tables]
            "recipe_generation" => Some(vec![recipes::generation().to_string()]),
            // name
            "recipe_remove" => {
                let name = text(a, 0).to_owned();
                let ids = Self::display_ids(std::iter::once(name.as_str()));
                let removed = recipes::remove(&name);
                if removed {
                    crate::crafting::forget_recipe_result(Some(&name));
                    self.recipes_changed(&[name], ids);
                }
                ok(removed)
            }
            "recipe_clear" => {
                let mut names: Vec<String> = composter_data::recipe_book::names();
                names.retain(|n| self.players.iter().any(|p| p.recipe_book.known.contains(n)));
                let ids = Self::display_ids(names.iter().map(String::as_str));
                recipes::clear();
                crate::crafting::forget_recipe_result(None);
                self.recipes_changed(&names, ids);
                Some(Vec::new())
            }
            "recipe_reset" => {
                let custom: Vec<String> = recipes::custom_names().into_iter().map(str::to_owned).collect();
                let ids = Self::display_ids(custom.iter().map(String::as_str));
                recipes::reset();
                crate::crafting::forget_recipe_result(None);
                self.recipes_changed(&custom, ids);
                Some(Vec::new())
            }
            op if op.starts_with("map_") || op == "maps_held" => self.api_map_op(op, a),
            _ => self.api_op12_more(op, a),
        }
    }

    pub(super) fn api_op12_items(&mut self, op: &str, a: &[String], items: Vec<Option<ItemStack>>) -> Option<Vec<String>> {
        match op {
            // shaped: name, width, height, cells...; shapeless: name, cells...; the stack is the result.
            // A cell is "-" (empty) or the accepted item ids joined by commas.
            "recipe_add_shaped" | "recipe_add_shapeless" => {
                let shaped = op == "recipe_add_shaped";
                let result = items.into_iter().next().flatten()?;
                let (width, height, first) = if shaped { (int(a, 1), int(a, 2), 3) } else { (0, 0, 1) };
                let ingredients: Option<Vec<_>> = a.get(first..)?.iter().map(|c| cell(c)).collect();
                let name = text(a, 0).to_owned();
                let added = recipes::add_crafting(NewCrafting {
                    name: name.clone(),
                    kind: if shaped { RecipeKind::Shaped } else { RecipeKind::Shapeless },
                    width: u8::try_from(width).ok()?,
                    height: u8::try_from(height).ok()?,
                    ingredients: ingredients?,
                    result_item: result.item,
                    result_count: result.count,
                });
                if added {
                    if result.meta.is_some() {
                        crate::crafting::set_recipe_result(&name, result);
                    }
                    self.recipes_changed(&[], Vec::new());
                }
                ok(added)
            }
            // name, kind (0 smelting, 1 blasting, 2 smoking, 3 campfire), cooking time, experience, ingredient ids
            "recipe_add_cooking" => {
                let result = items.into_iter().next().flatten()?;
                let kind = match int(a, 1) {
                    0 => CookingKind::Smelting,
                    1 => CookingKind::Blasting,
                    2 => CookingKind::Smoking,
                    3 => CookingKind::Campfire,
                    _ => return None,
                };
                let added = recipes::add_cooking(NewCooking {
                    name: text(a, 0).to_owned(),
                    kind,
                    ingredient: cell(text(a, 4))??,
                    result_item: result.item,
                    result_count: result.count,
                    cooking_time: u16::try_from(int(a, 2).clamp(1, i32::from(u16::MAX))).ok()?,
                    experience: text(a, 3).parse().ok()?,
                });
                if added {
                    self.recipes_changed(&[], Vec::new());
                }
                ok(added)
            }
            // name, ingredient item id; the stack is the result
            "recipe_add_stonecutting" => {
                let result = items.into_iter().next().flatten()?;
                let added = recipes::add_stonecutting(text(a, 0), u32::try_from(int(a, 1)).ok()?, result.item, result.count);
                if added {
                    self.recipes_changed(&[], Vec::new());
                }
                ok(added)
            }
            _ => None,
        }
    }
}

fn uuid_arg(a: &[String], i: usize) -> Option<uuid::Uuid> {
    uuid::Uuid::parse_str(text(a, i)).ok()
}

impl Game {
    fn api_op12_more(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        use composter_world::{BlockPos, Dimension};
        match op {
            // player uuid, x, y, z: `Player.openEnchanting`
            "open_enchanting" => {
                let i = self.player_index(uuid_arg(a, 0)?)?;
                let pos = BlockPos::new(int(a, 1), int(a, 2), int(a, 3));
                self.open_detached_station(i, super::stations::StationKind::Enchanting, pos);
                ok(self.open_station_id(i).is_some_and(|(_, k)| k == super::stations::StationKind::Enchanting))
            }
            // player uuid, entity id, effect name, amplifier, duration, ambient, particles, icon: `sendPotionEffectChange`
            "fake_effect" => {
                let i = self.player_index(uuid_arg(a, 0)?)?;
                let effect = composter_data::alchemy::effect_by_name(text(a, 2))?.id;
                let mut e = crate::session::EffectInstance::new(effect, int(a, 4), u8::try_from(int(a, 3).clamp(0, 255)).ok()?);
                e.ambient = text(a, 5) == "1";
                e.show_particles = text(a, 6) == "1";
                e.show_icon = text(a, 7) == "1";
                self.players[i].send(ViewUpdate::EntityEffect { entity: int(a, 1), effect: e });
                Some(Vec::new())
            }
            // player uuid, entity id, effect name: `sendPotionEffectChangeRemove`
            "fake_effect_remove" => {
                let i = self.player_index(uuid_arg(a, 0)?)?;
                let effect = composter_data::alchemy::effect_by_name(text(a, 2))?.id;
                self.players[i].send(ViewUpdate::EntityEffectRemoved { entity: int(a, 1), effect });
                Some(Vec::new())
            }
            // viewer uuid, entity id, "1" to hide or "0" to show, uuid of the target when it is a player:
            // `Player.hideEntity`/`showEntity`/`hidePlayer`/`showPlayer`. A hidden entity is despawned for the viewer
            // (a player also leaves its tab list) and is not spawned for it again until it is shown.
            "hide_entity" => {
                let i = self.player_index(uuid_arg(a, 0)?)?;
                let id = int(a, 1);
                let hide = text(a, 2) == "1";
                let target = uuid_arg(a, 3).and_then(|u| self.player_index(u));
                if hide {
                    if !self.players[i].hidden.insert(id) {
                        return Some(Vec::new());
                    }
                    let viewer = &mut self.players[i];
                    if viewer.visible.remove(&id) {
                        viewer.send(ViewUpdate::EntityDespawn(vec![id]));
                    }
                    if let Some(t) = target {
                        let uuid = self.players[t].profile.uuid;
                        self.players[i].send(ViewUpdate::PlayerListRemove(vec![uuid]));
                    }
                } else {
                    if !self.players[i].hidden.remove(&id) {
                        return Some(Vec::new());
                    }
                    // The entity spawns again with the next entity sync, when it is in view.
                    if let Some(t) = target {
                        let entry = self.players[t].list_entry();
                        self.players[i].send(ViewUpdate::PlayerListAdd(vec![entry]));
                    }
                }
                Some(Vec::new())
            }
            // player uuid, then (known type id or "", label, url) per link: `Player.sendLinks`
            "server_links" => {
                let i = self.player_index(uuid_arg(a, 0)?)?;
                let links: Option<Vec<_>> = a[1..]
                    .chunks(3)
                    .map(|g| {
                        let [kind, label, url] = g else { return None };
                        let known = if kind.is_empty() { None } else { Some(kind.parse::<u8>().ok().filter(|k| *k <= 9)?) };
                        Some((known, label.clone(), url.clone()))
                    })
                    .collect();
                self.players[i].send(ViewUpdate::ServerLinks(links?));
                Some(Vec::new())
            }
            // player uuid, pack uuid, url, hash, required, prompt ("" none): `Player.addResourcePack`
            "resource_pack" => {
                let i = self.player_index(uuid_arg(a, 0)?)?;
                self.players[i].send(ViewUpdate::ResourcePack {
                    id: uuid_arg(a, 1)?,
                    url: text(a, 2).to_owned(),
                    hash: text(a, 3).to_owned(),
                    required: text(a, 4) == "1",
                    prompt: (!text(a, 5).is_empty()).then(|| text(a, 5).to_owned()),
                });
                Some(Vec::new())
            }
            // player uuid, pack uuid ("" every pack): `Player.removeResourcePack(s)`
            "remove_resource_pack" => {
                let i = self.player_index(uuid_arg(a, 0)?)?;
                let id = if text(a, 1).is_empty() { None } else { Some(uuid_arg(a, 1)?) };
                self.players[i].send(ViewUpdate::ResourcePackPop(id));
                Some(Vec::new())
            }
            // player uuid, the 256 byte signature of a chat message as hex: `Player.deleteMessage`; Java only
            "delete_chat" => {
                let i = self.player_index(uuid_arg(a, 0)?)?;
                let hex = text(a, 1);
                if hex.len() != 512 || !hex.is_ascii() {
                    return None;
                }
                let bytes: Option<Vec<u8>> = (0..256)
                    .map(|n| u8::from_str_radix(&hex[2 * n..2 * n + 2], 16).ok())
                    .collect();
                self.players[i].send(ViewUpdate::DeleteChat(bytes?));
                Some(Vec::new())
            }
            // player uuid: sends a Java client through the configuration state again
            "reconfigure_player" => {
                let i = self.player_index(uuid_arg(a, 0)?)?;
                self.players[i].send(ViewUpdate::Reconfigure);
                Some(Vec::new())
            }
            // player uuid, the dialog as JSON: `Player.showDialog(Dialog)`; Java only
            "show_dialog_json" => {
                let i = self.player_index(uuid_arg(a, 0)?)?;
                let json: serde_json::Value = serde_json::from_str(text(a, 1)).ok()?;
                let tag = super::loot_items::json_to_tag(&json);
                if !matches!(tag, composter_nbt::Tag::Compound(_)) {
                    return None;
                }
                self.players[i].send(ViewUpdate::ShowDialog { registered: None, inline: Some(tag) });
                Some(Vec::new())
            }
            // player uuid: `Player.remove` takes the player out of the world, which ends the session
            "player_remove" => {
                let i = self.player_index(uuid_arg(a, 0)?)?;
                ok(self.kick_evented(i, "Removed from the world"))
            }
            // dimension key, chunk x, chunk z -> one "id|minX;minY;minZ;maxX;maxY;maxZ|piece box|..." per structure start
            "structures" => {
                let dim = Dimension::from_key(text(a, 0))?;
                let (cx, cz) = (int(a, 1), int(a, 2));
                let cache = if dim == self.dim {
                    &self.chunks
                } else {
                    &self.slots[dim.index()].as_ref()?.chunks
                };
                let starts = match super::structures::saved_starts(cache, cx, cz) {
                    Some(starts) => starts,
                    None => self.generator_of(dim)?.structure_starts(cx, cz),
                };
                let boxed = |b: [i32; 6]| b.map(|v| v.to_string()).join(";");
                Some(
                    starts
                        .into_iter()
                        .map(|s| {
                            let mut line = format!("{}|{}", s.id, boxed(s.bounds));
                            for piece in s.pieces {
                                line.push('|');
                                line.push_str(&boxed(piece));
                            }
                            line
                        })
                        .collect(),
                )
            }
            // -> [dragon killed, previously killed, respawn stage, dragon uuid, exit portal "x;y;z", alive crystals, gateways left]
            "dragon_state" => {
                let f = &self.end_fight;
                Some(vec![
                    u8::from(f.dragon_killed).to_string(),
                    u8::from(f.previously_killed).to_string(),
                    f.respawn_stage.map(|s| s.name().to_owned()).unwrap_or_default(),
                    f.dragon_uuid.map(|u| u.to_string()).unwrap_or_default(),
                    f.exit_portal.map(|p| format!("{};{};{}", p.x, p.y, p.z)).unwrap_or_default(),
                    f.alive_crystals.to_string(),
                    f.gateways.len().to_string(),
                ])
            }
            // key (previously_killed, stage), value
            "dragon_set" => match text(a, 0) {
                "previously_killed" => {
                    self.end_fight.previously_killed = text(a, 1) == "1";
                    Some(Vec::new())
                }
                "stage" => {
                    let stage = super::end_fight::RespawnStage::from_name(text(a, 1))?;
                    self.end_fight.respawn_stage = Some(stage);
                    self.end_fight.respawn_time = 0;
                    Some(Vec::new())
                }
                "stage_none" => {
                    self.end_fight.respawn_stage = None;
                    Some(Vec::new())
                }
                _ => None,
            },
            // -> []: `DragonBattle.initiateRespawn`
            "dragon_respawn" => {
                let was = self.end_fight.respawn_stage.is_some();
                self.fight_try_respawn();
                ok(!was && self.end_fight.respawn_stage.is_some())
            }
            // active: `DragonBattle.generateEndPortal`
            "dragon_portal" => {
                self.spawn_exit_portal(text(a, 0) == "1");
                Some(Vec::new())
            }
            _ => self.api_op_structures(op, a),
        }
    }

    /// Operations that answer with item stacks (`CoreApi::ext_op_stacks`).
    pub(super) fn api_op_stacks(
        &mut self,
        op: &str,
        a: &[String],
        items: Vec<Option<ItemStack>>,
    ) -> Option<(Vec<String>, Vec<Option<ItemStack>>)> {
        use composter_data::loot_json::{self, JsonContext};
        use composter_world::Dimension;
        match op {
            // InventoryCarrier, not an equipment or merchant window. Never trust
            // a recycled runtime id and apply a whole replacement only after validation.
            "carrier_inventory" if a.len() == 3 => {
                let id = a[0].parse().ok()?;
                let uuid = uuid_arg(a, 1)?;
                let mob = self.mobs.get_mut(&id).filter(|m| m.alive() && m.uuid == uuid)?;
                let slots: &mut [Option<ItemStack>] = match mob.name {
                    "minecraft:allay" => std::slice::from_mut(&mut mob.beh.allay.stored),
                    "minecraft:villager" | "minecraft:wandering_trader" => &mut mob.npc.as_deref_mut()?.inventory,
                    _ => return None,
                };
                if a[2] == "read" && items.is_empty() {
                    return Some((Vec::new(), slots.to_vec()));
                }
                for stack in items.iter().flatten() {
                    let item = stack.item;
                    if composter_data::items::name(item)? == "minecraft:air"
                        || !(1..=composter_data::items::max_stack_size(item)).contains(&stack.count)
                    {
                        return None;
                    }
                }
                if a[2] == "replace" && items.len() == slots.len() {
                    slots.clone_from_slice(&items);
                } else if items.len() == 1 {
                    let index: usize = a[2].parse().ok()?;
                    *slots.get_mut(index)? = items.into_iter().next()?;
                } else {
                    return None;
                }
                Some((Vec::new(), Vec::new()))
            }
            "npc_offers" if a.len() >= 3 => {
                self.npc_offers_op(a[0].parse().ok()?, uuid_arg(a, 1)?, &a[2], &a[3..], items)
            }
            "stand_equipment" if a.len() == 2 && items.is_empty() => {
                let id = a[0].parse().ok()?;
                Some((Vec::new(), self.api_stand_equipment(id, uuid_arg(a, 1)?, None)?))
            }
            "stand_set_equipment" if a.len() == 4 => {
                let id = a[0].parse().ok()?;
                let start = a[2].parse().ok()?;
                let silent = match a[3].as_str() {
                    "0" => false,
                    "1" => true,
                    _ => return None,
                };
                self.api_stand_equipment(id, uuid_arg(a, 1)?, Some((start, silent, items)))?;
                Some((Vec::new(), Vec::new()))
            }
            "container_key" => {
                let key = composter_anvil::container_key(items.first()?.as_ref()?)?;
                let mut bytes = Vec::new();
                composter_nbt::write_network(&composter_nbt::Tag::Compound(key), &mut bytes).ok()?;
                Some((vec![super::structures::hex(&bytes)], Vec::new()))
            }
            "container_update" => {
                let pos = composter_world::BlockPos::new(
                    a.first()?.parse().ok()?,
                    a.get(1)?.parse().ok()?,
                    a.get(2)?.parse().ok()?,
                );
                let name = a.get(3)?.clone();
                let metadata = composter_world::ContainerMetadata::decode(&super::structures::unhex(a.get(4)?)?)?;
                self.apply_container_snapshot(pos, items, (!name.is_empty()).then_some(name), metadata)?;
                Some((Vec::new(), Vec::new()))
            }
            // Reading a copy must not open the inventory and unpack its loot table.
            "container_copy" => {
                let pos = composter_world::BlockPos::new(
                    a.first()?.parse().ok()?,
                    a.get(1)?.parse().ok()?,
                    a.get(2)?.parse().ok()?,
                );
                self.block_at(pos)?;
                match self.chunks.entity(pos) {
                    Some(composter_world::BlockEntity::Container { items, custom_name, metadata, .. }) => {
                        let mut lines = vec![custom_name.clone().unwrap_or_default()];
                        if !metadata.bytes().is_empty() {
                            lines.push(super::structures::hex(metadata.bytes()));
                        }
                        Some((lines, items.clone()))
                    }
                    _ => Some((Vec::new(), Vec::new())),
                }
            }
            "structure_container" => Self::structure_container(a),
            // table, x, y, z, dimension key, luck, killer uuid ("" none), looted entity type ("" none), seed -> the stacks
            "loot_roll" => {
                let mut ctx = JsonContext {
                    origin: Some([text(a, 1).parse().ok()?, text(a, 2).parse().ok()?, text(a, 3).parse().ok()?]),
                    dimension: Some(text(a, 4).to_owned()),
                    luck: text(a, 5).parse().unwrap_or(0.0),
                    ..Default::default()
                };
                if let Some(i) = uuid_arg(a, 6).and_then(|u| self.player_index(u)) {
                    let p = &self.players[i];
                    let info = super::loot_items::player_info(p.inventory[usize::from(p.held)].as_ref());
                    ctx.killer = Some(info.clone());
                    ctx.this_entity = Some(info);
                    ctx.killed_by_player = true;
                }
                if !text(a, 7).is_empty() {
                    ctx.this_entity = Some(loot_json::EntityInfo { kind: text(a, 7).to_owned(), ..Default::default() });
                }
                let id = text(a, 0).strip_prefix("minecraft:").unwrap_or(text(a, 0)).to_owned();
                let dim = Dimension::from_key(text(a, 4)).unwrap_or(self.dim);
                let mut rng = composter_data::loot::SplitMix64(text(a, 8).parse().unwrap_or(0));
                let rolled = {
                    let generator = self.generator_of(dim)?;
                    let mut world = super::loot_items::ChunkWorld::new(&self.chunks, &mut self.maps, &*generator, dim);
                    loot_json::roll_table(&id, &ctx, &mut world, &mut rng)?
                };
                Some((Vec::new(), rolled.iter().filter_map(super::loot_items::new_item).map(Some).collect()))
            }
            // the existence check of a table: name -> one line when there is such a table
            "loot_exists" => {
                let id = text(a, 0).strip_prefix("minecraft:").unwrap_or(text(a, 0));
                composter_data::datapack::loot_table(id).map(|_| (vec![id.to_owned()], Vec::new()))
            }
            // dimension key, x, y, z, structure or #tag, decoration, zoom, radius, skip explored -> [the filled map]
            "explorer_map" => {
                let stack = self.api_explorer_map(a)?;
                Some((Vec::new(), vec![Some(stack)]))
            }
            // level, treasure allowed, seed; the stack: `ItemFactory.enchantItem`
            "enchant_item" => {
                let stack = items.into_iter().next().flatten()?;
                if !super::enchanting::is_enchantable(&stack) {
                    return None;
                }
                let mut random = super::enchanting::JavaRandom::new(text(a, 2).parse().unwrap_or(0));
                let list = super::enchanting::select_enchantments(&mut random, &stack, int(a, 0).max(1));
                Some((Vec::new(), vec![Some(super::enchanting::enchanted(&stack, &list))]))
            }
            _ => self.api_op_stacks_more(op, a, items),
        }
    }
}

impl Game {
    /// What a stored brain memory does where the core has an equivalent: `hurt_by` makes a panicking species run (others
    /// take the attacker as target), `attack_target` is the mob's target, `is_panicking` starts or ends a panic and
    /// `home` is a villager's bed. Returns true when the key was applied (it is still stored for `getMemory`).
    pub(super) fn apply_memory(&mut self, id: i32, key: &str, value: &str) -> bool {
        let now = self.ticks;
        let uuid = uuid::Uuid::parse_str(value).ok();
        match key {
            "minecraft:is_panicking" => {
                let Some(m) = self.mobs.get_mut(&id) else { return false };
                if value == "true" {
                    m.beh.fauna.panic_hit = now + 1;
                } else {
                    m.beh.fauna.panic_hit = 0;
                    m.beh.fauna.panic = None;
                }
                true
            }
            "minecraft:hurt_by" | "minecraft:hurt_by_entity" => {
                let panics = self.mobs.get(&id).is_some_and(|m| m.beh.fauna.panic.is_some() || m.can_panic());
                if panics {
                    if let Some(m) = self.mobs.get_mut(&id) {
                        m.beh.fauna.panic_hit = now + 1;
                    }
                    return true;
                }
                match uuid {
                    Some(u) if self.target_exists(u) => self.retarget(id, Some(u), "custom"),
                    _ => false,
                }
            }
            "minecraft:attack_target" => match uuid {
                Some(u) if self.target_exists(u) => self.retarget(id, Some(u), "custom"),
                None if value.is_empty() => self.retarget(id, None, "forgot_target"),
                _ => false,
            },
            "minecraft:home" => {
                let p: Vec<&str> = value.split(';').collect();
                let (Some(x), Some(y), Some(z)) = (
                    p.get(1).and_then(|s| s.parse::<f64>().ok()),
                    p.get(2).and_then(|s| s.parse::<f64>().ok()),
                    p.get(3).and_then(|s| s.parse::<f64>().ok()),
                ) else {
                    return false;
                };
                let pos = composter_world::BlockPos::new(x.floor() as i32, y.floor() as i32, z.floor() as i32);
                match self.mobs.get_mut(&id).and_then(|m| m.npc.as_deref_mut()) {
                    Some(npc) => {
                        npc.home = Some(pos);
                        true
                    }
                    None => false,
                }
            }
            _ => false,
        }
    }
}