//! The operations of the eighteenth Bukkit API round behind `CoreApi::ext_op`: the text, colour,
//! glow and wax of a sign (`SignBlockEntity`, read and written as a whole) and the particles of
//! `World.spawnParticle` / `Player.spawnParticle` (the packet of `/particle`).

use composter_world::{BlockEntity, BlockPos};
use uuid::Uuid;

use super::Game;
use super::commands::{nbt, particle_opts};
use crate::session::{Position, ViewUpdate};

fn int(a: &[String], i: usize) -> i32 {
    a.get(i).and_then(|s| s.parse().ok()).unwrap_or(0)
}

fn num(a: &[String], i: usize) -> f64 {
    a.get(i).and_then(|s| s.parse().ok()).unwrap_or(0.0)
}

fn text(a: &[String], i: usize) -> &str {
    a.get(i).map(String::as_str).unwrap_or("")
}

impl Game {
    pub(super) fn api18_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        match op {
            // x, y, z -> front lines 0..3, back lines 4..7, front colour, front glow, back colour, back glow, waxed
            "sign_get" => {
                let pos = BlockPos::new(int(a, 0), int(a, 1), int(a, 2));
                self.chunks.ensure(pos.chunk());
                if !self.chunks.ensure_data_entity(pos) {
                    return None;
                }
                let BlockEntity::Sign(sign) = self.chunks.entity(pos)? else {
                    return None;
                };
                let mut out: Vec<String> = Vec::with_capacity(13);
                for side in [&sign.front, &sign.back] {
                    out.extend(side.messages.iter().map(|line| line.text()));
                }
                for side in [&sign.front, &sign.back] {
                    out.push(side.color.to_string());
                    out.push(u8::from(side.glowing).to_string());
                }
                out.push(u8::from(sign.waxed).to_string());
                Some(out)
            }
            // x, y, z, then the 13 values of `sign_get`
            "sign_set" => {
                let pos = BlockPos::new(int(a, 0), int(a, 1), int(a, 2));
                self.chunks.ensure(pos.chunk());
                if a.len() < 16 || !self.chunks.ensure_data_entity(pos) {
                    return None;
                }
                let BlockEntity::Sign(sign) = self.chunks.entity_mut(pos)? else {
                    return None;
                };
                for (n, side) in [&mut sign.front, &mut sign.back].into_iter().enumerate() {
                    for (k, msg) in side.messages.iter_mut().enumerate() {
                        *msg = msg.with_text(text(a, 3 + n * 4 + k));
                    }
                    side.filtered = None;
                    side.color = int(a, 11 + n * 2).clamp(0, 15) as u8;
                    side.glowing = int(a, 12 + n * 2) != 0;
                }
                sign.waxed = int(a, 15) != 0;
                self.send_block_entity(pos);
                Some(Vec::new())
            }
            // viewer ("*" = everybody in this dimension within range, else a player uuid), particle name,
            // options as SNBT (may be empty), x, y, z, dx, dy, dz, speed, count, force -> viewers reached
            "spawn_particle" => {
                let name = text(a, 1);
                let name = name.strip_prefix("minecraft:").unwrap_or(name);
                let particle = composter_data::particles::find(name)?;
                let options = if particle_opts::takes_options(particle.name) {
                    let given = match text(a, 2) {
                        "" => None,
                        snbt => match nbt::parse_snbt(snbt).ok()? {
                            composter_nbt::Tag::Compound(c) => Some(c),
                            _ => return None,
                        },
                    };
                    particle_opts::encode(particle.name, given.as_ref()).ok()?
                } else {
                    Vec::new()
                };
                let position = Position { x: num(a, 3), y: num(a, 4), z: num(a, 5) };
                let delta = [num(a, 6) as f32, num(a, 7) as f32, num(a, 8) as f32];
                let (speed, count, force) = (num(a, 9) as f32, int(a, 10), int(a, 11) != 0);
                let viewer = text(a, 0);
                let limit: f64 = if force { 512.0 } else { 32.0 };
                let targets: Vec<usize> = if viewer == "*" {
                    (0..self.players.len())
                        .filter(|&i| {
                            let p = &self.players[i];
                            let (dx, dy, dz) =
                                (p.position.x - position.x, p.position.y - position.y, p.position.z - position.z);
                            !p.closing && p.dim == self.dim && dx * dx + dy * dy + dz * dz < limit * limit
                        })
                        .collect()
                } else {
                    let uuid = Uuid::parse_str(viewer).ok()?;
                    vec![self.player_index(uuid).filter(|&i| !self.players[i].closing)?]
                };
                for &i in &targets {
                    self.players[i].send(ViewUpdate::Particle {
                        id: particle.id,
                        name: particle.name,
                        position,
                        delta,
                        speed,
                        count,
                        force,
                        options: options.clone(),
                    });
                }
                Some(vec![targets.len().to_string()])
            }
            // player uuid, health, food, saturation: `Player.sendHealthUpdate(double, int, float)`. Only the client
            // is told; the real values are sent again when they next change.
            "send_health" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                self.players[i].send(ViewUpdate::Health {
                    health: num(a, 1) as f32,
                    food: int(a, 2).clamp(0, 255) as u8,
                    saturation: num(a, 3) as f32,
                });
                Some(Vec::new())
            }
            // player uuid, progress, level, total points: `Player.sendExperienceChange`
            "send_experience" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                self.players[i].send(ViewUpdate::Experience {
                    progress: num(a, 1) as f32,
                    level: int(a, 2),
                    total: int(a, 3),
                });
                Some(Vec::new())
            }
            // player uuid: `Player.updateInventory` sends every inventory slot again
            "resend_inventory" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let p = &mut self.players[i];
                for slot in 0..crate::session::INVENTORY_SLOTS {
                    let item = p.inventory[usize::from(slot)].clone();
                    p.send(ViewUpdate::SetSlot { slot: crate::session::Slot::Inventory(slot), item });
                }
                Some(Vec::new())
            }
            // player uuid, channel, data as hex: `Player.sendPluginMessage` (Java clients only)
            "plugin_message" => {
                let i = self.player_index(Uuid::parse_str(text(a, 0)).ok()?)?;
                let hex = text(a, 2);
                if !hex.len().is_multiple_of(2) || !hex.is_ascii() {
                    return None;
                }
                let data = (0..hex.len() / 2)
                    .map(|k| u8::from_str_radix(&hex[2 * k..2 * k + 2], 16))
                    .collect::<Result<Vec<u8>, _>>()
                    .ok()?;
                self.players[i].send(ViewUpdate::PluginMessage { channel: text(a, 1).to_owned(), data });
                Some(Vec::new())
            }
            _ => None,
        }
    }
}
