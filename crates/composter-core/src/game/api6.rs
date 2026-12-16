//! The operations of the sixth Bukkit API round behind `CoreApi::ext_op`: the stored mob target,
//! sheep, snow golem and bogged state, spawner settings and raid changes. Arguments and results are
//! strings (see `natives.rs`); `None` is the failure answer, an empty list plain success.

use composter_nbt::{Compound, Tag};
use composter_world::{BlockEntity, BlockPos, SpawnPotential};
use uuid::Uuid;

use super::Game;

fn int(a: &[String], i: usize) -> i32 {
    a.get(i).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn text(a: &[String], i: usize) -> &str {
    a.get(i).map(String::as_str).unwrap_or("")
}

fn ok(b: bool) -> Option<Vec<String>> {
    b.then(Vec::new)
}

impl Game {
    pub(super) fn api_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        if op.starts_with("world_") && matches!(op, "world_create" | "world_unload" | "world_list") {
            return self.world_op(op, a);
        }
        if matches!(
            op,
            "sign_get" | "sign_set" | "spawn_particle" | "send_health" | "send_experience" | "resend_inventory" | "plugin_message"
        ) {
            return self.api18_op(op, a);
        }
        if op.starts_with("vehicle_") {
            return self.vehicle_op(op, a);
        }
        if op.starts_with("wither_") || op.starts_with("skull_") {
            return self.wither_op(op, a);
        }
        if matches!(op, "decoration_get" | "decoration_set") {
            return self.decoration_op(op, a);
        }
        if op.starts_with("structblock_") {
            return self.structure_block_op(op, a);
        }
        if op.starts_with("trial_") || op.starts_with("vault_") {
            return self.trial_vault_op(op, a);
        }
        match op {
            // container id -> the station kind of the window (`smithing`, `merchant`, ...), when it is one
            "container_station" => {
                let id = crate::extension::ContainerId(a.first()?.parse().ok()?);
                let kind = self.containers.stations.get(&id)?.kind;
                Some(vec![format!("{kind:?}").to_lowercase()])
            }
            "chunk_forced_list" => Some(self.chunks.forced.iter().map(|(x, z)| format!("{x},{z}")).collect()),
            "chunk_force" | "chunk_forced" | "chunk_finish_unload" | "chunk_take_load" | "chunk_pin" | "chunk_load"
            | "chunk_generated" | "chunk_unload_request" | "chunk_unload" => {
                let pos = composter_world::ChunkPos {
                    x: a.first()?.parse().ok()?,
                    z: a.get(1)?.parse().ok()?,
                };
                if !(-1_875_000..1_875_000).contains(&pos.x) || !(-1_875_000..1_875_000).contains(&pos.z) {
                    return None;
                }
                if op == "chunk_take_load" {
                    let fresh = self.chunks.pending_loads.remove(&pos)?;
                    return Some(vec![u8::from(fresh).to_string()]);
                }
                if op == "chunk_forced" {
                    return ok(self.chunks.forced.contains(&(pos.x, pos.z)));
                }
                if op == "chunk_generated" {
                    return ok(self.chunks.generated(pos));
                }
                if op == "chunk_unload_request" {
                    return ok(self.chunks.request_unload(pos));
                }
                let flag = match text(a, 2) {
                    "1" => true,
                    "0" => false,
                    _ => return None,
                };
                if matches!(op, "chunk_unload" | "chunk_finish_unload") {
                    // A listener may have acquired another reference during ChunkUnloadEvent.
                    if op == "chunk_unload" {
                        self.chunks.request_unload(pos);
                    }
                    if !self.chunks.can_unload(pos) {
                        return None;
                    }
                    self.stash_columns(vec![pos]);
                    if !self.chunks.unload_now(pos, flag) {
                        return None;
                    }
                    self.after_eviction(vec![pos]);
                    return Some(Vec::new());
                }
                if op == "chunk_force" {
                    return ok(self.chunks.set_forced(pos, flag));
                }
                if op == "chunk_load" {
                    return ok(self.chunks.explicit_load(pos, flag));
                }
                ok(self.chunks.bukkit_pin(pos, flag))
            }
            // mob id -> [target uuid] (empty: no target)
            "mob_target" => {
                self.mobs.get(&int(a, 0))?;
                Some(self.mob_target(int(a, 0)).map(|u| u.to_string()).into_iter().collect())
            }
            // mob id, uuid ("" clears)
            "set_mob_target" => {
                let id = int(a, 0);
                self.mobs.get(&id)?;
                let new = match text(a, 1) {
                    "" => None,
                    s => {
                        let u = Uuid::parse_str(s).ok()?;
                        if !self.target_exists(u) {
                            return None;
                        }
                        Some(u)
                    }
                };
                // A plugin's choice is announced like any other target change (reason `unknown`); a plugin
                // that cancels it leaves the old target, and the call still succeeds.
                self.retarget(id, new, "unknown");
                ok(true)
            }
            // block name -> the static facts `BlockType` reports (`block_info.rs`)
            "block_info" => super::block_info::block_info(text(a, 0)),
            // x, y, z -> [loot table, seed] of an unrolled chest-like container (empty: none)
            "container_loot" => {
                let pos = BlockPos::new(int(a, 0), int(a, 1), int(a, 2));
                self.block_at(pos)?;
                match self.chunks.entity(pos) {
                    Some(BlockEntity::Container { loot_table, .. }) => {
                        Some(loot_table.iter().flat_map(|(t, seed)| [t.clone(), seed.to_string()]).collect())
                    }
                    _ => None,
                }
            }
            // x, y, z, table ("" clears), seed: `Lootable.setLootTable`; a new table empties the container
            "set_container_loot" => {
                let pos = BlockPos::new(int(a, 0), int(a, 1), int(a, 2));
                self.block_at(pos)?;
                if !self.chunks.ensure_container(pos) {
                    return None;
                }
                let table = text(a, 3).to_owned();
                let seed = text(a, 4).parse().unwrap_or(0);
                let Some(BlockEntity::Container { loot_table, .. }) = self.chunks.entity_mut(pos) else {
                    return None;
                };
                *loot_table = (!table.is_empty()).then_some((table, seed));
                Some(Vec::new())
            }
            // x, y, z, open (1/0): `Lidded.open`/`close` of a chest, barrel or shulker box (animation and sound)
            "container_lid" => {
                let pos = BlockPos::new(int(a, 0), int(a, 1), int(a, 2));
                self.block_at(pos)?;
                self.container_lid_by(pos, int(a, 3) != 0, None);
                Some(Vec::new())
            }
            // player uuid: opens the player's ender chest window (`Player.openInventory(getEnderChest())`)
            "open_ender" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                ok(self.api_open_ender(i))
            }
            // container id, title: `InventoryView.setTitle` of a window-only container
            // shape (hopper, dispenser, dropper), title -> [container id]: a window-only container of that shape
            "container_create" => {
                let id = self.api_create_shaped_container(text(a, 0), text(a, 1))?;
                Some(vec![id.0.to_string()])
            }
            "container_title" => ok(self.api_set_container_title(crate::extension::ContainerId(text(a, 0).parse().ok()?), text(a, 1))),
            "item_info" => super::block_info::item_info(text(a, 0)),
            // mob id, key [, value]: the species state of the typed entity interfaces (`mobs/api_props.rs`)
            "mob_prop" | "set_mob_prop" => self.mob_prop_op(op, a),
            "allay" => self.allay_op(a),
            "villager_gossip" => self.villager_gossip_op(a),
            "cloud_particle" => self.cloud_particle_op(a),
            // entity id, key (custom_name, custom_name_visible) [, value]: `Entity` data of any entity (`entity_names.rs`)
            "entity_prop" | "set_entity_prop" => self.entity_prop_op(op, a),
            // entity id, key [, hex network NBT of {v: value}]: the vanilla NBT data of any entity (`entity_data.rs`)
            "entity_data" | "set_entity_data" | "entity_data_keys" => self.entity_data_op(op, a),
            // mob id, key [, value on write]. Goat handles also carry their UUID
            // so an old proxy cannot operate on a newly restored mob with a reused id.
            "mob_flag" => {
                let m = self.mobs.get(&int(a, 0))?;
                let v = match (m.name, text(a, 1)) {
                    ("minecraft:sheep" | "minecraft:bogged", "sheared") => m.is_sheared() as i32,
                    ("minecraft:sheep", "color") => i32::from(m.sheep_color()),
                    ("minecraft:snow_golem", "pumpkin") => m.has_pumpkin() as i32,
                    ("minecraft:goat", key) if a.len() == 3 && Uuid::parse_str(&a[2]).ok()? == m.uuid => {
                        // Use the simulation's defaults when an older record omitted a flag.
                        let flag = match key {
                            "HasLeftHorn" => m.goat_horns().0,
                            "HasRightHorn" => m.goat_horns().1,
                            "IsScreamingGoat" => m.screaming_goat(),
                            _ => return None,
                        };
                        i32::from(flag)
                    }
                    (name, "can_break_doors") if super::mobs::behaviors::is_zombie_kind(name) => {
                        m.ai.can_break_doors as i32
                    }
                    _ => return None,
                };
                Some(vec![v.to_string()])
            }
            "set_mob_flag" => {
                let m = self.mobs.get_mut(&int(a, 0))?;
                let v = int(a, 2);
                let name = m.name;
                match (name, text(a, 1)) {
                    ("minecraft:sheep" | "minecraft:bogged", "sheared") => {
                        let key = if name == "minecraft:bogged" { "sheared" } else { "Sheared" };
                        if v != 0 {
                            m.common.extra.insert(key, Tag::Byte(1));
                        } else {
                            m.common.extra.0.remove(key);
                        }
                    }
                    ("minecraft:sheep", "color") => {
                        m.common.extra.insert("Color", Tag::Byte(v.clamp(0, 15) as i8));
                    }
                    ("minecraft:snow_golem", "pumpkin") => {
                        m.common.extra.insert("Pumpkin", Tag::Byte(i8::from(v != 0)));
                    }
                    ("minecraft:goat", key @ ("HasLeftHorn" | "HasRightHorn" | "IsScreamingGoat"))
                        if a.len() == 4 && Uuid::parse_str(&a[3]).ok()? == m.uuid =>
                    {
                        // The same vanilla bytes feed the ram AI, horn drops, mob
                        // appearance and Anvil record. No synthetic bukkit: fields.
                        let flag = match a[2].as_str() {
                            "0" => false,
                            "1" => true,
                            _ => return None,
                        };
                        m.common.extra.insert(key, flag);
                    }
                    // `Zombie.setCanBreakDoors`: saved as `CanBreakDoors` with the mob record.
                    (name, "can_break_doors") if super::mobs::behaviors::is_zombie_kind(name) => {
                        m.ai.can_break_doors = v != 0;
                    }
                    _ => return None,
                }
                ok(true)
            }
            // x, y, z -> [delay, min delay, max delay, spawn count, max nearby, required player range,
            //             spawn range, entity id]
            "spawner_get" => {
                let pos = BlockPos::new(int(a, 0), int(a, 1), int(a, 2));
                self.chunks.ensure(pos.chunk());
                let BlockEntity::Spawner(s) = self.chunks.entity(pos)? else {
                    return None;
                };
                let entity = s
                    .spawn_data
                    .as_ref()
                    .or_else(|| s.spawn_potentials.first().map(|p| &p.data))
                    .and_then(|d| match d.get("entity") {
                        Some(Tag::Compound(e)) => e.get_str("id").map(str::to_owned),
                        _ => None,
                    })
                    .unwrap_or_else(|| "minecraft:pig".to_owned());
                Some(vec![
                    s.delay.to_string(),
                    s.min_delay.to_string(),
                    s.max_delay.to_string(),
                    s.spawn_count.to_string(),
                    s.max_nearby_entities.to_string(),
                    s.required_player_range.to_string(),
                    s.spawn_range.to_string(),
                    entity,
                ])
            }
            // x, y, z, key, value
            "spawner_set" => {
                let pos = BlockPos::new(int(a, 0), int(a, 1), int(a, 2));
                self.chunks.ensure(pos.chunk());
                let v = int(a, 4);
                let BlockEntity::Spawner(s) = self.chunks.entity_mut(pos)? else {
                    return None;
                };
                match text(a, 3) {
                    "delay" => s.delay = v,
                    "min_delay" => s.min_delay = v.max(0),
                    "max_delay" => s.max_delay = v.max(1),
                    "count" => s.spawn_count = v.max(0),
                    "max_nearby" => s.max_nearby_entities = v.max(0),
                    "player_range" => s.required_player_range = v.max(0),
                    "spawn_range" => s.spawn_range = v.max(0),
                    "entity" => {
                        let id = text(a, 4);
                        composter_data::entities::id(id)?;
                        let data = Compound::new().with(
                            "entity",
                            Tag::Compound(Compound::new().with("id", id)),
                        );
                        s.spawn_data = Some(data.clone());
                        s.spawn_potentials = vec![SpawnPotential { weight: 1, data }];
                    }
                    _ => return None,
                }
                
                ok(true)
            }
            // x, y, z -> one "weight;entity id;block min;block max;sky min;sky max" per potential spawn
            // (a light limit that is not set reads -1)
            "spawner_potentials" => {
                let pos = BlockPos::new(int(a, 0), int(a, 1), int(a, 2));
                self.chunks.ensure(pos.chunk());
                let BlockEntity::Spawner(s) = self.chunks.entity(pos)? else {
                    return None;
                };
                if s.spawn_potentials.is_empty() {
                    // `BaseSpawner` falls back to the current spawn data (a pig when there is none).
                    let data = s.spawn_data.clone().unwrap_or_else(|| {
                        Compound::new().with("entity", Tag::Compound(Compound::new().with("id", "minecraft:pig")))
                    });
                    return Some(vec![potential_line(&SpawnPotential { weight: 1, data })]);
                }
                Some(s.spawn_potentials.iter().map(potential_line).collect())
            }
            // x, y, z, then the lines of `spawner_potentials`; replaces the list (and the next spawn)
            "set_spawner_potentials" => {
                let pos = BlockPos::new(int(a, 0), int(a, 1), int(a, 2));
                let mut list = Vec::new();
                for line in a.iter().skip(3) {
                    list.push(parse_potential(line)?);
                }
                self.chunks.ensure(pos.chunk());
                let BlockEntity::Spawner(s) = self.chunks.entity_mut(pos)? else {
                    return None;
                };
                s.spawn_data = list.first().map(|p| p.data.clone());
                s.spawn_potentials = list;
                ok(true)
            }            // player uuid, then "clear" or center x, center z, old size, new size, lerp ticks, warning
            // blocks, warning ticks: the border only this player sees (`Player.setWorldBorder`)
            "player_border" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                if text(a, 1) == "clear" {
                    self.players[i].border_view = None;
                } else {
                    let num = |k: usize| text(a, k).parse::<f64>().ok().filter(|v| v.is_finite());
                    let view = crate::session::BorderUpdate::Initialize {
                        center_x: num(1)?,
                        center_z: num(2)?,
                        old_size: num(3)?.clamp(1.0, 5.9999968e7),
                        new_size: num(4)?.clamp(1.0, 5.9999968e7),
                        lerp_ticks: num(5)? as i64,
                        absolute_max_size: 29999984,
                        warning_blocks: num(6)? as i32,
                        warning_ticks: num(7)? as i32,
                    };
                    self.players[i].border_view = Some(view);
                }
                self.send_border_init(i);
                ok(true)
            }            // -> [new merchant id]: an empty merchant for `Bukkit.createMerchant`
            "merchant_create" => {
                let id = self.next_virtual_merchant;
                self.next_virtual_merchant -= 1;
                let mut npc = super::mobs::villager::Npc::new_trader();
                npc.offers = Some(Vec::new());
                self.virtual_merchants.insert(id, npc);
                Some(vec![id.to_string()])
            }
            // merchant id -> the uses of every offer
            "merchant_uses" => {
                let npc = self.virtual_merchants.get(&int(a, 0))?;
                Some(npc.offers.iter().flatten().map(|o| o.uses.to_string()).collect())
            }
            // merchant id -> the player trading with it, or nothing
            "merchant_trader" => {
                let npc = self.virtual_merchants.get(&int(a, 0))?;
                Some(npc.trading.map(|u| u.to_string()).into_iter().collect())
            }
            // player uuid, merchant id, title: `Player.openMerchant`
            "open_merchant" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                ok(self.open_virtual_merchant(i, int(a, 1), text(a, 2)))
            }
            // max players: `Server.setMaxPlayers`
            "set_max_players" => {
                self.config.max_players = u32::try_from(int(a, 0)).ok()?;
                Some(Vec::new())
            }
            // player uuid -> [gliding, swimming, riptiding, skin parts, attack cooldown]
            "player_state" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let p = &self.players[i];
                let speed: f32 = 4.0 + self
                    .held_item(i)
                    .and_then(|s| composter_data::items::attack(s.item))
                    .map_or(0.0, |atk| atk.speed);
                let cooldown = super::combat::attack_strength_scale(p.attack_ticks, speed.max(0.1));
                Some(vec![
                    u8::from(p.gliding).to_string(),
                    u8::from(p.swimming).to_string(),
                    u8::from(p.spin_ticks > 0).to_string(),
                    p.profile.skin_parts.to_string(),
                    cooldown.to_string(),
                    u8::from(p.api_invisible).to_string(),
                ])
            }
            // player uuid, flag (gliding, swimming, riptiding), on: `LivingEntity.setGliding` and friends
            "set_player_flag" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let on = text(a, 2) == "1";
                let p = &mut self.players[i];
                match text(a, 1) {
                    "gliding" => {
                        p.gliding = on;
                        p.glide_ticks = 0;
                    }
                    "swimming" => p.swimming = on,
                    "riptiding" => p.spin_ticks = if on { 20 } else { 0 },
                    _ => return None,
                }
                Some(Vec::new())
            }
            // player uuid, key, payload as hex: `Player.storeCookie`
            "store_cookie" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let hex = text(a, 2);
                let data = (0..hex.len() / 2)
                    .map(|n| u8::from_str_radix(&hex[n * 2..n * 2 + 2], 16).ok())
                    .collect::<Option<Vec<u8>>>()?;
                ok(self.cookie_request(i, text(a, 1), Some(data)))
            }
            // player uuid, key: `Player.retrieveCookie`
            "retrieve_cookie" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                ok(self.cookie_request(i, text(a, 1), None))
            }
            // player uuid, x, y, z, force: `Player.sleep`
            "sleep" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let pos = BlockPos::new(int(a, 1), int(a, 2), int(a, 3));
                ok(self.sleep_at(i, pos, text(a, 4) == "1"))
            }
            // player uuid, set spawn: `Player.wakeup`
            "wakeup" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                ok(self.wake_up(i, text(a, 1) == "1"))
            }
            // player uuid, mob id: `Player.openMerchant(Villager, ..)`
            "open_villager_merchant" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let mob = int(a, 1);
                self.mobs.get(&mob)?.npc.as_deref()?;
                self.open_merchant(i, mob);
                ok(self.open_merchant_of(i).is_some_and(|(_, m, _)| m == mob))
            }
            // merchant id: the plugin dropped it
            "merchant_drop" => ok(self.virtual_merchants.remove(&int(a, 0)).is_some()),
            // raid id, key (omen, waves, stop), value
            "raid_set" => ok(self.api_raid_op(int(a, 0), text(a, 1), f64::from(int(a, 2)))),
            _ => self.api_op9(op, a),
        }
    }
}


fn limit(rules: Option<&Compound>, key: &str) -> (i32, i32) {
    let Some(Tag::Compound(range)) = rules.and_then(|r| r.get(key)) else {
        return (-1, -1);
    };
    let n = |k: &str| match range.get(k) {
        Some(Tag::Int(v)) => *v,
        Some(Tag::Byte(v)) => i32::from(*v),
        _ => -1,
    };
    (n("min_inclusive"), n("max_inclusive"))
}

fn potential_line(p: &SpawnPotential) -> String {
    let id = match p.data.get("entity") {
        Some(Tag::Compound(e)) => e.get_str("id").unwrap_or("minecraft:pig").to_owned(),
        _ => "minecraft:pig".to_owned(),
    };
    let rules = match p.data.get("custom_spawn_rules") {
        Some(Tag::Compound(r)) => Some(r),
        _ => None,
    };
    let (b0, b1) = limit(rules, "block_light_limit");
    let (s0, s1) = limit(rules, "sky_light_limit");
    format!("{};{id};{b0};{b1};{s0};{s1}", p.weight)
}

fn parse_potential(line: &str) -> Option<SpawnPotential> {
    let f: Vec<&str> = line.split(';').collect();
    let [weight, id, b0, b1, s0, s1] = f.as_slice() else {
        return None;
    };
    composter_data::entities::id(id)?;
    let weight: i32 = weight.parse().ok()?;
    if weight < 1 {
        return None;
    }
    let mut data = Compound::new().with("entity", Tag::Compound(Compound::new().with("id", *id)));
    let range = |lo: &str, hi: &str| -> Option<Tag> {
        let (lo, hi): (i32, i32) = (lo.parse().ok()?, hi.parse().ok()?);
        (lo >= 0).then(|| {
            Tag::Compound(
                Compound::new().with("min_inclusive", Tag::Int(lo)).with("max_inclusive", Tag::Int(hi)),
            )
        })
    };
    let (block, sky) = (range(b0, b1), range(s0, s1));
    if block.is_some() || sky.is_some() {
        let mut rules = Compound::new();
        if let Some(b) = block {
            rules.insert("block_light_limit", b);
        }
        if let Some(s) = sky {
            rules.insert("sky_light_limit", s);
        }
        data.insert("custom_spawn_rules", Tag::Compound(rules));
    }
    Some(SpawnPotential { weight, data })
}
impl Game {
    /// The operations of the string protocol that carry item stacks (`CoreApi::ext_op_items`).
    pub(super) fn api_op_items(
        &mut self,
        op: &str,
        a: &[String],
        items: Vec<Option<composter_world::ItemStack>>,
    ) -> Option<Vec<String>> {
        match op {
            // merchant id, then per offer "max uses;uses;xp;reward;price multiplier;demand;special price";
            // the items are, per offer, the first cost, the second cost (may be empty) and the result
            "merchant_set_offers" => {
                use super::trading::{Cost, Offer};
                let id = int(a, 0);
                let lines = &a[1..];
                if items.len() != lines.len() * 3 {
                    return None;
                }
                let mut offers = Vec::new();
                for (line, trio) in lines.iter().zip(items.chunks(3)) {
                    let f: Vec<&str> = line.split(';').collect();
                    let [max_uses, uses, xp, reward, mult, demand, special] = f.as_slice() else {
                        return None;
                    };
                    let (cost_a, result) = (trio[0].as_ref()?, trio[2].as_ref()?);
                    let cost_b = trio[1].as_ref().map(|s| Cost::new(s.item, s.count));
                    let mut offer = Offer::new(
                        Cost::new(cost_a.item, cost_a.count),
                        cost_b,
                        result.clone(),
                        max_uses.parse().ok()?,
                        xp.parse().ok()?,
                        mult.parse().ok()?,
                    );
                    offer.uses = uses.parse().ok()?;
                    offer.reward_exp = *reward == "1";
                    offer.demand = demand.parse().ok()?;
                    offer.special_price_diff = special.parse().ok()?;
                    offers.push(offer);
                }
                let npc = self.virtual_merchants.get_mut(&id)?;
                npc.offers = Some(offers);
                // A trader at the window sees the change at once.
                let watcher = npc.trading.and_then(|u| self.player_index(u));
                if let Some(i) = watcher {
                    self.send_merchant_info_to(i, id);
                }
                ok(true)
            }
            // player uuid: ``Player.fireworkBoost``; the stack is the rocket -> [entity id]
            "firework_boost" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let stack = items.into_iter().next().flatten()?;
                if !super::fireworks::is_rocket(stack.item) || !self.players[i].gliding {
                    return None;
                }
                let (owner, position) = (self.players[i].entity_id, self.players[i].position);
                Some(vec![self.spawn_firework(owner, stack, position, None, true).to_string()])
            }
            _ => self.api_op12_items(op, a, items),
        }
    }
}