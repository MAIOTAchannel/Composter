//! The operations of the ninth Bukkit API round behind `CoreApi::ext_op`: structure and biome search,
//! waypoint icons, the keys a player holds, the invisible flag, shoulder parrots, thrown ender pearls,
//! dialogs, the spectator camera, block entity updates, raids and window properties. Arguments and results
//! are strings (see `natives.rs`); `None` is the failure answer, an empty list plain success.

use composter_world::{BlockPos, Dimension};
use uuid::Uuid;

use super::Game;
use crate::session::{ProjectileKind, ViewUpdate};

/// `/locate structure`'s search radius in chunks, and `/locate biome`'s in blocks, as the caps of the API.
const MAX_STRUCTURE_RADIUS: i32 = 1000;
const MAX_BIOME_RADIUS: i32 = 12800;

fn int(a: &[String], i: usize) -> i32 {
    a.get(i).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn text(a: &[String], i: usize) -> &str {
    a.get(i).map(String::as_str).unwrap_or("")
}

fn ok(b: bool) -> Option<Vec<String>> {
    b.then(Vec::new)
}

fn full_id(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

impl Game {
    fn raid_line(&self, id: i32) -> Option<String> {
        let r = self.mob_world.raids.map.get(&id)?;
        let status = match r.status {
            super::mobs::raids::RaidStatus::Ongoing => 0,
            super::mobs::raids::RaidStatus::Victory => 1,
            super::mobs::raids::RaidStatus::Loss => 2,
            super::mobs::raids::RaidStatus::Stopped => 3,
        };
        Some(format!(
            "{};{};{};{};{};{};{};{};{};{};{}",
            r.id,
            r.center.x,
            r.center.y,
            r.center.z,
            r.raid_omen_level,
            status,
            r.groups_spawned,
            r.num_groups,
            r.ticks_active,
            u8::from(r.started),
            r.total_health,
        ))
    }

    pub(super) fn api_op9(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        match op {
            // dimension key, structure id, block x, block z, radius in chunks -> [x, z]
            "locate_structure" => {
                let dim = Dimension::from_key(text(a, 0))?;
                let generator = self.generator_of(dim)?;
                let name = full_id(text(a, 1));
                if !generator.knows_structure(&name) {
                    return None;
                }
                let radius = int(a, 4).clamp(1, MAX_STRUCTURE_RADIUS);
                let (x, z) = generator.locate_structure(&name, int(a, 2), int(a, 3), radius)?;
                Some(vec![x.to_string(), z.to_string()])
            }
            // dimension key, biome id, block x, y, z, radius in blocks -> [x, y, z]
            "locate_biome" => {
                let dim = Dimension::from_key(text(a, 0))?;
                let generator = self.generator_of(dim)?;
                let name = full_id(text(a, 1));
                if !generator.knows_biome(&name) {
                    return None;
                }
                let radius = int(a, 5).clamp(1, MAX_BIOME_RADIUS);
                let (x, y, z) =
                    generator.locate_biome(&name, int(a, 2), int(a, 3), int(a, 4), radius)?;
                Some(vec![x.to_string(), y.to_string(), z.to_string()])
            }
            // x, y, z, radius in blocks -> [raid id] of the closest active raid (`Raids.getNearbyRaid`)
            "locate_raid" => {
                let r = f64::from(int(a, 3).max(0));
                let id = self
                    .mob_world
                    .raids
                    .nearby(BlockPos::new(int(a, 0), int(a, 1), int(a, 2)), r * r)?;
                Some(vec![id.to_string()])
            }
            // -> one line per raid: id;x;y;z;omen;status;spawned;total;ticks;started;health
            "raid_list" => Some(
                self.mob_world
                    .raids
                    .map
                    .keys()
                    .copied()
                    .collect::<Vec<_>>()
                    .into_iter()
                    .filter_map(|id| self.raid_line(id))
                    .collect(),
            ),
            // raid id -> [line of raid_list]
            "raid_get" => Some(vec![self.raid_line(int(a, 0))?]),
            // entity uuid -> [color as decimal rgb or "", style or ""]
            "waypoint_get" => {
                let uuid = Uuid::parse_str(text(a, 0)).ok()?;
                if !self.target_exists(uuid) {
                    return None;
                }
                let icon = self.cmd.waypoints.get(&uuid).cloned().unwrap_or_default();
                Some(vec![
                    icon.color.map(|c| c.to_string()).unwrap_or_default(),
                    icon.style.unwrap_or_default(),
                ])
            }
            // entity uuid, key (color, style), value ("" resets)
            "waypoint_set" => {
                let uuid = Uuid::parse_str(text(a, 0)).ok()?;
                if !self.target_exists(uuid) {
                    return None;
                }
                let value = text(a, 2);
                let icon = self.cmd.waypoints.entry(uuid).or_default();
                match text(a, 1) {
                    "color" => {
                        icon.color = if value.is_empty() {
                            None
                        } else {
                            Some(value.parse::<u32>().ok()? & 0xFF_FFFF)
                        };
                    }
                    "style" => {
                        icon.style = if value.is_empty() {
                            None
                        } else {
                            Some(full_id(value))
                        };
                    }
                    _ => return None,
                }
                self.locator_untrack(uuid);
                Some(Vec::new())
            }
            // player uuid -> [forward, back, left, right, jump, sneak, sprint]
            "player_input" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let p = &self.players[i];
                let k = p.input;
                Some(
                    [
                        k.forward,
                        k.back,
                        k.left,
                        k.right,
                        k.jump,
                        p.sneaking,
                        p.sprinting,
                    ]
                    .iter()
                    .map(|b| u8::from(*b).to_string())
                    .collect(),
                )
            }
            // player uuid, on: `Player.setInvisible`
            "set_invisible" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                self.players[i].api_invisible = text(a, 1) == "1";
                Some(Vec::new())
            }
            // player uuid, side (0 left, 1 right) -> [entity type, variant] ([] for an empty shoulder)
            "shoulder_get" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let side = usize::try_from(int(a, 1)).ok().filter(|s| *s < 2)?;
                let p = &self.players[i];
                let variant = p.shoulders.variants()[side];
                Some(
                    p.shoulders.parrots[side]
                        .as_ref()
                        .map(|r| vec![r.id.to_string(), variant.unwrap_or(0).to_string()])
                        .unwrap_or_default(),
                )
            }
            // player uuid, side, mob id ("" empties the shoulder): the mob leaves the world for the shoulder
            "shoulder_set" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let side = usize::try_from(int(a, 1)).ok().filter(|s| *s < 2)?;
                if text(a, 2).is_empty() {
                    self.players[i].shoulders.parrots[side] = None;
                } else {
                    let id = int(a, 2);
                    let record = self
                        .mobs
                        .get(&id)
                        .filter(|m| m.name == "minecraft:parrot")?
                        .to_record(self.ticks)?;
                    self.mobs.remove(&id);
                    let ticks = self.ticks;
                    let shoulders = &mut self.players[i].shoulders;
                    shoulders.parrots[side] = Some(record);
                    shoulders.since = ticks;
                }
                self.sync_shoulders(i);
                Some(Vec::new())
            }
            // player uuid -> the entity ids of the ender pearls it threw that are in flight
            "ender_pearls" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let owner = self.players[i].entity_id;
                let mut ids: Vec<i32> = self
                    .projectiles
                    .iter()
                    .filter(|(_, p)| p.kind == ProjectileKind::EnderPearl && p.owner == owner)
                    .map(|(id, _)| *id)
                    .collect();
                ids.sort_unstable();
                Some(ids.iter().map(i32::to_string).collect())
            }
            // player uuid, namespaced dialog id: `Player.showDialog(NamespacedKey)`
            "show_dialog" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let index = Self::dialog_index(text(a, 1))?;
                self.players[i].send(ViewUpdate::ShowDialog {
                    registered: Some(index),
                    inline: None,
                });
                Some(Vec::new())
            }
            // player uuid, action (add|remove|set), entries...: `Player.add/removeCustomChatCompletions`, `setCustomChatCompletions`; Java only
            "chat_completions" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let action = match text(a, 1) {
                    "add" => 0,
                    "remove" => 1,
                    "set" => 2,
                    _ => return None,
                };
                self.players[i].send(ViewUpdate::ChatCompletions {
                    action,
                    entries: a[2..].to_vec(),
                });
                Some(Vec::new())
            }
            // player uuid: the demo-mode welcome screen (Java only)
            "demo_screen" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                self.players[i].send(ViewUpdate::DemoScreen);
                Some(Vec::new())
            }
            // player uuid, x, y, z: `Block.getBreakSpeed(Player)`, the destroy speed of the held item on that block
            "break_speed" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let state = self
                    .chunks
                    .block_at(BlockPos::new(int(a, 1), int(a, 2), int(a, 3)))?;
                let ctx = self.mining_context(i);
                let speed =
                    composter_data::mining::destroy_speed(state, self.held_item(i).map(|s| s.item), &ctx);
                Some(vec![speed.to_string()])
            }
            "clear_dialog" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                self.players[i].send(ViewUpdate::ClearDialog);
                Some(Vec::new())
            }
            // Groups of ip, reason, source, expiry in Unix seconds ("" = forever): replaces the IP ban list with the
            // bridge's `IpBanList` (which the core then enforces at login)
            "ban_ip_sync" => {
                let mut entries = Vec::new();
                for g in a.chunks(4) {
                    let [ip, reason, source, expiry] = g else {
                        return None;
                    };
                    if ip.parse::<std::net::IpAddr>().is_err() {
                        return None;
                    }
                    let expires = if expiry.is_empty() {
                        "forever".to_owned()
                    } else {
                        super::commands::misc::format_secs(expiry.parse::<u64>().ok()?)
                    };
                    entries.push(composter_world::persist::AccessEntry {
                        ip: Some(ip.clone()),
                        created: super::commands::misc::format_secs(
                            std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map_or(0, |d| d.as_secs()),
                        ),
                        source: source.clone(),
                        expires,
                        reason: reason.clone(),
                        ..Default::default()
                    });
                }
                self.cmd.banned_ips = entries;
                self.access_save(composter_world::persist::AccessList::BannedIps);
                Some(Vec::new())
            } // player uuid: the address the player connected from (empty when the frontend did not report one)
            "player_address" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                Some(vec![
                    self.players[i]
                        .address
                        .map(|ip| ip.to_string())
                        .unwrap_or_default(),
                ])
            }
            // player uuid, entity id ("" returns the camera to the player): `Player.setSpectatorTarget`
            "set_camera" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let camera = match text(a, 1) {
                    "" => None,
                    s => Some(s.parse::<i32>().ok()?),
                };
                self.players[i].camera = camera;
                self.players[i].send(ViewUpdate::Camera(camera));
                Some(Vec::new())
            }
            // player uuid: the entity the spectating player views (empty when none or not spectating)
            "get_camera" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let p = &self.players[i];
                let camera = p
                    .camera
                    .filter(|_| p.game_mode == crate::session::GameMode::Spectator);
                Some(vec![camera.map(|c| c.to_string()).unwrap_or_default()])
            }
            // entity id, memory key: the stored value (no element when unset). A bee's minecraft:angry_at is the bee's own anger.
            "memory_get" => {
                let id = int(a, 0);
                let key = text(a, 1);
                if key == "minecraft:angry_at"
                    && let Some(m) = self
                        .mobs
                        .get(&id)
                        .filter(|m| m.name == super::mobs::bee::NAME)
                {
                    return Some(m.beh.angry_at.map(|u| u.to_string()).into_iter().collect());
                }
                if key == "minecraft:attack_target" && self.mobs.contains_key(&id) {
                    return Some(
                        self.mob_target(id)
                            .map(|u| u.to_string())
                            .into_iter()
                            .collect(),
                    );
                }
                Some(
                    self.api_memories
                        .get(&id)
                        .and_then(|m| m.get(key))
                        .cloned()
                        .into_iter()
                        .collect(),
                )
            }
            // entity id, memory key, value ("" removes): LivingEntity.setMemory; a bee's ngry_at angers or calms it
            "memory_set" => {
                let id = int(a, 0);
                let key = text(a, 1).to_owned();
                let value = text(a, 2).to_owned();
                if !self.mobs.contains_key(&id) && !self.players.iter().any(|p| p.entity_id == id) {
                    return None;
                }
                if key == "minecraft:angry_at"
                    && self
                        .mobs
                        .get(&id)
                        .is_some_and(|m| m.name == super::mobs::bee::NAME)
                {
                    if value.is_empty() {
                        let m = self.mobs.get_mut(&id)?;
                        m.beh.angry_at = None;
                        m.ai.provoked_until = 0;
                    } else {
                        self.anger_bee_at(id, Uuid::parse_str(&value).ok()?);
                    }
                    return Some(Vec::new());
                }
                self.apply_memory(id, &key, &value);
                if value.is_empty() {
                    if let Some(m) = self.api_memories.get_mut(&id) {
                        m.remove(&key);
                    }
                } else {
                    self.api_memories.entry(id).or_default().insert(key, value);
                }
                Some(Vec::new())
            }
            // player uuid, x, y, z: `Player.sendBlockUpdate(Location, TileState)` re-sends the block entity
            "send_block_entity" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let pos = BlockPos::new(int(a, 1), int(a, 2), int(a, 3));
                self.chunks.ensure(pos.chunk());
                let entity = self.chunks.entity(pos).cloned()?;
                let state = self.block_at(pos)?;
                self.players[i].send(ViewUpdate::BlockEntity {
                    pos,
                    state,
                    entity: std::sync::Arc::new(entity),
                });
                Some(Vec::new())
            }
            // player uuid, property id, value: `Player.setWindowProperty` (one data slot of the open window)
            "window_property" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let index = u8::try_from(int(a, 1)).ok()?;
                self.players[i].send(ViewUpdate::MenuData {
                    index,
                    value: int(a, 2),
                });
                Some(Vec::new())
            }
            // chunk x, chunk z -> one "x;y;z" per block entity of the loaded chunk (``Chunk.getTileEntities``)
            "chunk_tiles" => {
                let pos = BlockPos::new(int(a, 0) * 16, 0, int(a, 1) * 16).chunk();
                let chunk = self.chunks.get(pos)?;
                Some(
                    chunk
                        .block_entities()
                        .map(|(p, _)| format!("{};{};{}", p.x, p.y, p.z))
                        .collect(),
                )
            }
            // chunk x, chunk z, min y, max y -> per y from the top down, 256 block state ids (z-major) joined by commas
            "chunk_states" => {
                let (cx, cz) = (int(a, 0), int(a, 1));
                self.chunks
                    .ensure(BlockPos::new(cx * 16, 0, cz * 16).chunk());
                let (lo, hi) = (int(a, 2), int(a, 3));
                if hi < lo || hi - lo > 4096 {
                    return None;
                }
                let mut rows = Vec::new();
                for y in lo..=hi {
                    let mut row = String::with_capacity(256 * 5);
                    for z in 0..16 {
                        for x in 0..16 {
                            let id = self
                                .chunks
                                .block_at(BlockPos::new(cx * 16 + x, y, cz * 16 + z))
                                .map_or(0, |s| s.0);
                            if !(x == 0 && z == 0) {
                                row.push(',');
                            }
                            row.push_str(&id.to_string());
                        }
                    }
                    rows.push(row);
                }
                Some(rows)
            }
            // -> [rate, frozen, ticks left to step, sprinting, ticks left to sprint]: the server tick manager
            "tick_state" => {
                let t = &self.cmd.tick;
                Some(vec![
                    t.rate.to_string(),
                    u8::from(t.frozen).to_string(),
                    t.step.to_string(),
                    u8::from(t.sprint.is_some()).to_string(),
                    t.sprint.as_ref().map_or(0, |s| s.remaining).to_string(),
                ])
            }
            // key (rate, frozen, step, stop_step, sprint, stop_sprint), value -> ["1" or "0": whether it took effect]
            "tick_set" => {
                let t = &mut self.cmd.tick;
                let n = int(a, 1);
                let done = match text(a, 0) {
                    "rate" => {
                        t.rate = text(a, 1)
                            .parse::<f32>()
                            .ok()
                            .filter(|r| (1.0..=10_000.0).contains(r))?;
                        true
                    }
                    "frozen" => {
                        if n != 0 {
                            t.frozen = true;
                            t.sprint = None;
                        } else {
                            t.frozen = false;
                            t.step = 0;
                        }
                        true
                    }
                    "step" if t.frozen && n > 0 => {
                        t.step = n as u32;
                        true
                    }
                    "step" => false,
                    "stop_step" => std::mem::take(&mut t.step) > 0,
                    "sprint" if n > 0 => {
                        let interrupted = t.sprint.is_some();
                        t.frozen = false;
                        t.sprint = Some(super::commands::tick_cmd::Sprint {
                            remaining: n as u32,
                            total: n as u32,
                            started: std::time::Instant::now(),
                            source: crate::extension::CommandSource::Console,
                        });
                        interrupted
                    }
                    "sprint" => return None,
                    "stop_sprint" => t.sprint.take().is_some(),
                    _ => return None,
                };
                match text(a, 0) {
                    "rate" | "frozen" | "sprint" | "stop_sprint" => self.broadcast_ticking_state(),
                    "step" | "stop_step" if done => self.broadcast_ticking_step(),
                    _ => {}
                }
                Some(vec![u8::from(done).to_string()])
            }
            // player uuid, ticks: ``Player.startRiptideAttack``
            "riptide" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let ticks = u8::try_from(int(a, 1)).ok().filter(|t| *t > 0)?;
                let p = &mut self.players[i];
                p.spin_ticks = ticks;
                p.spin_prev = p.position;
                p.using = None;
                Some(Vec::new())
            }
            // owner entity id, kind, x, y, z, vx, vy, vz -> [entity id]: `LivingEntity.launchProjectile`
            "launch_projectile" => self.api_launch_projectile(a).map(|id| vec![id.to_string()]),
            // player uuid, target entity id: `Player.attack` (a melee attack as if the player had hit it)
            "player_attack" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                self.attack(i, int(a, 1));
                ok(true)
            }
            _ => self.api_op12(op, a),
        }
    }
}

impl Game {
    /// `launchProjectile`: a thrown item or a fireball of the shooter `a[0]` (a player or mob entity id).
    fn api_launch_projectile(&mut self, a: &[String]) -> Option<i32> {
        use super::projectiles::Projectile;
        use crate::session::{ItemStack, Position, Rotation, Velocity};
        let owner = int(a, 0);
        if !self.mobs.contains_key(&owner) && !self.players.iter().any(|p| p.entity_id == owner) {
            return None;
        }
        let f = |i: usize| a.get(i).and_then(|s| s.parse::<f64>().ok());
        let position = Position {
            x: f(2)?,
            y: f(3)?,
            z: f(4)?,
        };
        let velocity = Velocity {
            x: f(5)?,
            y: f(6)?,
            z: f(7)?,
        };
        let (kind, item) = match text(a, 1) {
            "snowball" => (ProjectileKind::Snowball, "minecraft:snowball"),
            "egg" => (ProjectileKind::Egg, "minecraft:egg"),
            "ender_pearl" => (ProjectileKind::EnderPearl, "minecraft:ender_pearl"),
            "experience_bottle" => (
                ProjectileKind::ExperienceBottle,
                "minecraft:experience_bottle",
            ),
            "splash_potion" => (ProjectileKind::SplashPotion, "minecraft:splash_potion"),
            "lingering_potion" => (
                ProjectileKind::LingeringPotion,
                "minecraft:lingering_potion",
            ),
            "fireball" | "small_fireball" | "dragon_fireball" => {
                let kind = match text(a, 1) {
                    "fireball" => ProjectileKind::Fireball,
                    "small_fireball" => ProjectileKind::SmallFireball,
                    _ => ProjectileKind::DragonFireball,
                };
                return Some(self.launch_fireball(
                    kind,
                    owner,
                    position,
                    [velocity.x, velocity.y, velocity.z],
                    1,
                ));
            }
            _ => return None,
        };
        let mut projectile = Projectile {
            uuid: self.rng.uuid(),
            owner,
            kind,
            stack: ItemStack::new(composter_data::items::id(item)?, 1),
            position,
            velocity,
            synced: super::EntityState {
                position,
                rotation: Rotation::default(),
                on_ground: false,
            },
            rotation: Rotation::default(),
            shot: None,
            created: self.birth_tick(),
            left_owner: false,
            common: Default::default(),
            firework: None,
            eye: None,
            fishing: None,
        };
        projectile.synced = projectile.state();
        let id = self.alloc_entity_id();
        self.launch_projectile_entity(id, projectile).then_some(id)
    }
}
