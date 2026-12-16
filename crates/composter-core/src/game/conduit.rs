//! Conduits (`ConduitBlock`, `ConduitBlockEntity`).
//!
//! Every 40 game ticks a conduit rebuilds its frame: the 3x3x3 block around it must be water
//! (waterlogged blocks count), and the frame is the ring of cells at distance 2 along the edges
//! of the 5x5x5 cube whose blocks are `#minecraft:conduit_effect_block` (prismarine family,
//! sea lantern). With 16 or more frame blocks the conduit is active (`block.conduit.activate`
//! and `deactivate` on a change, `ambient` every 80 ticks and a shorter one at random).
//!
//! * An active conduit gives Conduit Power (260 ticks, ambient) to every player within
//!   `frame / 7 * 16` blocks who is in water or rain.
//! * With 42 or more frame blocks it hunts: it picks a random monster in water or rain within
//!   8 blocks, plays `block.conduit.attack.target` and deals 4 magic damage on each pulse as
//!   long as the target lives and stays within 8 blocks. The target is the block entity's
//!   `Target` (and is sent to the client for the beam of particles).

use composter_data::blocks::{self, FluidKind};
use composter_data::tags;
use composter_world::{BlockEntity, BlockPos, Conduit, EffectInstance};
use uuid::Uuid;

use super::Game;
use super::effects::{Target, ids};
use super::phys::Bx;
use crate::extension::DamageCause;

pub(super) const CONDUIT: &str = "minecraft:conduit";
/// The effect duration of `ConduitBlockEntity.EFFECT_DURATION` times 20.
const POWER_TICKS: i32 = 260;

fn uuid_of(target: [i32; 4]) -> Uuid {
    let [a, b, c, d] = target.map(|v| u128::from(v as u32));
    Uuid::from_u128(a << 96 | b << 64 | c << 32 | d)
}

fn uuid_array(uuid: Uuid) -> [i32; 4] {
    let n = uuid.as_u128();
    [
        (n >> 96) as u32 as i32,
        (n >> 64) as u32 as i32,
        (n >> 32) as u32 as i32,
        n as u32 as i32,
    ]
}

impl Game {
    fn conduit_at(&self, pos: BlockPos) -> Option<&Conduit> {
        match self.chunks.entity(pos)? {
            BlockEntity::Conduit(conduit) => Some(conduit),
            _ => None,
        }
    }

    fn water_at(&self, pos: BlockPos) -> bool {
        self.fluid_at(pos)
            .is_some_and(|f| f.kind == FluidKind::Water)
    }

    /// `ConduitBlockEntity.updateShape`: the frame blocks, or `None` when the 3x3x3 core is not
    /// all water.
    pub(super) fn conduit_frame(&self, pos: BlockPos) -> Option<Vec<BlockPos>> {
        for ox in -1..=1 {
            for oy in -1..=1 {
                for oz in -1..=1 {
                    if !self.water_at(BlockPos::new(pos.x + ox, pos.y + oy, pos.z + oz)) {
                        return None;
                    }
                }
            }
        }
        let mut frame = Vec::new();
        for ox in -2i32..=2 {
            for oy in -2i32..=2 {
                for oz in -2i32..=2 {
                    let (ax, ay, az) = (ox.abs(), oy.abs(), oz.abs());
                    let on_edge = (ax > 1 || ay > 1 || az > 1)
                        && (ox == 0 && (ay == 2 || az == 2)
                            || oy == 0 && (ax == 2 || az == 2)
                            || oz == 0 && (ax == 2 || ay == 2));
                    if !on_edge {
                        continue;
                    }
                    let at = BlockPos::new(pos.x + ox, pos.y + oy, pos.z + oz);
                    if self
                        .block_at(at)
                        .is_some_and(|s| tags::block_has_tag(s, "conduit_effect_block"))
                    {
                        frame.push(at);
                    }
                }
            }
        }
        Some(frame)
    }

    fn player_in_water_or_rain(&self, i: usize) -> bool {
        let bx = super::items::player_box(&self.players[i]);
        self.box_in_water(&bx) || self.box_in_rain(&bx)
    }

    /// `ConduitBlockEntity.applyEffects`.
    fn conduit_apply_effects(&mut self, pos: BlockPos, frame_size: usize) {
        let range = (frame_size / 7 * 16) as f64;
        let area = Bx {
            min: [
                f64::from(pos.x) - range,
                f64::from(pos.y) - range,
                f64::from(pos.z) - range,
            ],
            max: [
                f64::from(pos.x) + 1.0 + range,
                f64::from(pos.y) + 1.0 + range + f64::from(composter_world::WORLD_HEIGHT),
                f64::from(pos.z) + 1.0 + range,
            ],
        };
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if !p.loaded || p.dead || p.closing || p.dim != self.dim {
                continue;
            }
            if !super::items::player_box(p).intersects(&area) {
                continue;
            }
            let feet = BlockPos::new(
                p.position.x.floor() as i32,
                p.position.y.floor() as i32,
                p.position.z.floor() as i32,
            );
            let (dx, dy, dz) = (
                f64::from(pos.x - feet.x),
                f64::from(pos.y - feet.y),
                f64::from(pos.z - feet.z),
            );
            if dx * dx + dy * dy + dz * dz < range * range && self.player_in_water_or_rain(i) {
                let mut power = EffectInstance::new(ids::CONDUIT_POWER, POWER_TICKS, 0);
                power.ambient = true;
                self.add_effect(Target::Player(i), power);
            }
        }
    }

    /// `ConduitBlockEntity.updateAndAttackTarget`.
    fn conduit_hunt(&mut self, pos: BlockPos, hunting: bool) {
        let current = self.conduit_at(pos).and_then(|c| c.target);
        let in_reach = |game: &Game, id: i32| {
            game.mobs.get(&id).is_some_and(|m| {
                m.alive() && {
                    let (dx, dy, dz) = (
                        m.position.x.floor() - f64::from(pos.x),
                        m.position.y.floor() - f64::from(pos.y),
                        m.position.z.floor() - f64::from(pos.z),
                    );
                    dx * dx + dy * dy + dz * dz < 64.0
                }
            })
        };
        let current_id = current.map(uuid_of).and_then(|u| {
            self.mobs
                .iter()
                .find_map(|(id, m)| (m.uuid == u).then_some(*id))
        });
        let next: Option<i32> = if !hunting {
            None
        } else if let Some(id) = current_id {
            in_reach(self, id).then_some(id)
        } else if current.is_some() {
            None
        } else {
            let area = Bx {
                min: [
                    f64::from(pos.x) - 8.0,
                    f64::from(pos.y) - 8.0,
                    f64::from(pos.z) - 8.0,
                ],
                max: [
                    f64::from(pos.x) + 9.0,
                    f64::from(pos.y) + 9.0,
                    f64::from(pos.z) + 9.0,
                ],
            };
            let candidates: Vec<i32> = self
                .mobs
                .iter()
                .filter(|(_, m)| {
                    m.alive() && m.is_monster() && m.bbox().intersects(&area) && {
                        let bx = m.bbox();
                        self.box_in_water(&bx) || self.box_in_rain(&bx)
                    }
                })
                .map(|(id, _)| *id)
                .collect();
            if candidates.is_empty() {
                None
            } else {
                Some(candidates[self.rng.below(candidates.len() as u32) as usize])
            }
        };
        let next_uuid = next.and_then(|id| self.mobs.get(&id).map(|m| uuid_array(m.uuid)));
        if let Some(id) = next {
            let at = self.mobs[&id].position;
            let at = BlockPos::new(
                at.x.floor() as i32,
                at.y.floor() as i32,
                at.z.floor() as i32,
            );
            self.block_sound(at, "block.conduit.attack.target", 1.0, 1.0, None);
            self.harm_target(Target::Mob(id), DamageCause::Magic, 4.0);
        }
        // A target that died in this very hit is gone at the next pulse.
        if next_uuid != current
            && let Some(BlockEntity::Conduit(conduit)) = self.chunks.entity_mut(pos)
        {
            conduit.target = next_uuid;
            self.send_block_entity(pos);
        }
    }

    /// `ConduitBlockEntity.serverTick` for every loaded conduit.
    pub(super) fn tick_conduits(&mut self) {
        let game_time = self.chunks.tick;
        let active: Vec<BlockPos> = self.chunks.tickers.iter().copied().collect();
        for pos in active {
            if self.conduit_at(pos).is_none() || self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            if !self
                .block_at(pos)
                .is_some_and(|s| blocks::name(s) == Some(CONDUIT))
            {
                self.chunks.tickers.remove(&pos);
                self.chunks.conduits.remove(&pos);
                continue;
            }
            let (mut was_active, mut next_ambient) = self
                .chunks
                .conduits
                .get(&pos)
                .copied()
                .unwrap_or((false, 0));
            if game_time.is_multiple_of(40) {
                let frame = self.conduit_frame(pos);
                let size = frame.as_ref().map_or(0, Vec::len);
                let now_active = frame.is_some() && size >= 16;
                if now_active != was_active {
                    let sound = if now_active {
                        "block.conduit.activate"
                    } else {
                        "block.conduit.deactivate"
                    };
                    self.block_sound(pos, sound, 1.0, 1.0, None);
                }
                was_active = now_active;
                if now_active {
                    self.conduit_apply_effects(pos, size);
                    self.conduit_hunt(pos, size >= 42);
                }
            }
            if was_active {
                if game_time.is_multiple_of(80) {
                    self.block_sound(pos, "block.conduit.ambient", 1.0, 1.0, None);
                }
                if game_time > next_ambient {
                    next_ambient = game_time + 60 + u64::from(self.rng.below(40));
                    self.block_sound(pos, "block.conduit.ambient_short", 1.0, 1.0, None);
                }
            }
            self.chunks.conduits.insert(pos, (was_active, next_ambient));
        }
    }
}
