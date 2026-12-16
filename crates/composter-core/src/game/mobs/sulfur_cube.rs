//! The sulfur cube (`SulfurCube`, `SulfurCubeArchetypes`).
//!
//! A hopping cube that swallows a block item lying within a block of it
//! (`#sulfur_cube_swallowable`, one item, not for 100 ticks after it ejected one) and keeps it in
//! the body slot. The block it holds decides its archetype by item tag
//! (`#sulfur_cube_archetype/regular`, `bouncy`, ..., `explosive`, `hot`):
//!
//! * `explosive`: flint and steel starts a fuse of 120 ticks (`entity.tnt.primed`), then the cube
//!   explodes with power 3 and no fire.
//! * `hot`: players that touch it take 1 damage every 20 ticks.
//! * The others only differ in how they move and sound; those archetype attributes (bounciness,
//!   friction, drag, knockback scale) are not modelled, so every cube hops like a slime.
//!
//! Shears take the held block out again (`entity.sulfur_cube.eject`).
//!
//! * **Size**: an adult is size 2 (health 8), a baby size 1 (health 4); growing up makes it size
//!   2. An adult that dies (not while primed) leaves two babies without a body item, and the
//!   body item it held always drops.
//! * **Physics** (a cube with a body item neither hops nor walks): it only moves by impulses.
//!   Each archetype has a bounciness, ground friction and air drag modifier
//!   (`SulfurCubeArchetypes`): per tick it moves by its velocity, bounces off what it hits with
//!   `-v * bounciness` (the vertical bounce loses the gravity of the tick), then falls by 0.08 and
//!   is slowed by `blockFriction * airDrag` (0.6 on most blocks) with the modifiers applied as
//!   `1 - (1 - f) * modifier`. A player within 1.3 blocks pushes it away (speed 0.3 of the walking
//!   speed, at most 0.5, scaled by `1 - knockback resistance`), buoyant archetypes float up in
//!   water and lava. A swallowable item right-clicked replaces the body item, which drops.
//!
//! * **Ignition** (`primeTime`): flint and steel or a fire charge, burning (a fire damage tick or a
//!   flaming arrow) and a redstone signal at or next to the cube prime an explosive cube with the
//!   full fuse; an explosion primes it with a short fuse (`fuse / 8 + random(fuse / 4)`). A primed
//!   cube is invulnerable. `tnt_explodes` off stops all of it and `mob_griefing` off keeps blocks.
//! * **Hits** (`hurtServer`, `knockback`): a cube holding a block takes no damage from players,
//!   arrows and explosions (`#sulfur_cube_with_block_immune_to`) but is knocked back by the
//!   archetype powers, turned by the angle the attacker looks at it and tilted by the height hit.
//! * **Bucket**: an empty bucket on an unprimed adult catches it (`sulfur_cube_bucket` keeps the
//!   block and health); the bucket lets it out on the clicked block, without water.
//! * **Temptation** (`SulfurCubeTemptGoal`): within 8 blocks a baby follows a slime ball and an
//!   adult a swallowable block held by a player. A slime ball feeds a baby (a tenth of its age).
//!
//! Not modelled: the push sounds and the damage types other than players, arrows and explosions
//! in the immune tag (mob attacks, cactus, falling blocks).

use composter_data::{items, tags};

use super::super::explosion::{Interaction, Source, Spec};
use super::species::{floor_pos, is_water};
use super::species::dist2;
use crate::extension::DamageCause;
use crate::game::Game;
use crate::session::{Hand, ItemStack, MobPose, Position, Velocity};

pub(in crate::game) const NAME: &str = "minecraft:sulfur_cube";
const FUSE: i32 = 120;
const PICKUP_TIMER: u64 = 100;
const EXPLOSION_POWER: f32 = 3.0;

fn archetype(item: u32) -> &'static str {
    [
        "explosive",
        "hot",
        "bouncy",
        "slow_bouncy",
        "slow_flat",
        "fast_flat",
        "light",
        "fast_sliding",
        "slow_sliding",
        "high_resistance",
        "sticky",
    ]
    .into_iter()
    .find(|a| tags::item_has_tag(item, &format!("sulfur_cube_archetype/{a}")))
    .unwrap_or("regular")
}

/// `(bounciness, friction modifier, air drag modifier, buoyant)` of an archetype.
fn physics(archetype: &str) -> (f64, f64, f64, bool) {
    match archetype {
        "bouncy" => (0.9, 0.3, 0.01, true),
        "slow_bouncy" => (0.6, 0.3, 0.05, false),
        "slow_flat" => (0.4, 0.4, 0.1, false),
        "fast_flat" => (0.5, 0.2, 0.01, false),
        "light" => (1.0, 0.3, 1.8, true),
        "fast_sliding" => (0.1, 0.05, 0.01, false),
        "slow_sliding" => (0.1, 0.05, 0.01, false),
        "sticky" => (0.0, 2.0, 0.01, false),
        "high_resistance" => (0.2, 1.0, 0.01, false),
        "explosive" => (0.5, 0.3, 0.3, true),
        // regular and hot
        _ => (0.5, 0.3, 0.1, true),
    }
}

/// `(horizontal, vertical)` power of an archetype (`knockBackHitScale`).
fn knockback_modifiers(archetype: &str) -> (f32, f32) {
    match archetype {
        "bouncy" | "slow_flat" => (0.4125, 0.105),
        "slow_bouncy" => (0.4125, 0.24),
        "fast_flat" => (0.9125, 0.09),
        "light" => (0.4125, 0.18),
        "fast_sliding" => (0.6625, 0.09),
        _ => (0.4125, 0.09),
    }
}

/// `1 - (1 - friction) * modifier`, clamped to 0..1.
fn modified(friction: f64, modifier: f64) -> f64 {
    (1.0 - (1.0 - friction) * modifier).clamp(0.0, 1.0)
}

/// The `speed` of an archetype: the knockback resistance is minus this.
fn speed(archetype: &str) -> f64 {
    match archetype {
        "slow_bouncy" => -0.4,
        "slow_flat" | "fast_sliding" => -0.5,
        "slow_sliding" => -0.8,
        "high_resistance" => -0.7,
        "bouncy" | "sticky" => 2.0,
        _ => 1.0,
    }
}

impl super::Mob {
    /// The block item the cube holds.
    pub(in crate::game) fn cube_block(&self) -> Option<u32> {
        items::id(self.equipment("body")?)
    }

    /// The archetype of the held block, if it holds one.
    pub(in crate::game) fn cube_archetype(&self) -> Option<&'static str> {
        self.cube_block().map(archetype)
    }

    /// `MAX_FUSE` (the fuse of an explosive cube, otherwise -1).
    pub(in crate::game) fn cube_data(&self, pose: MobPose) -> MobPose {
        let max = if self.cube_archetype() == Some("explosive") { FUSE } else { -1 };
        pose.with_extra("SulfurCube", "MAX_FUSE", crate::session::ExtraValue::Int(max))
    }
}

impl Game {
    /// Swallowing, the fuse and the hot touch. Always false: the cube also hops.
    pub(super) fn tick_sulfur_cube(&mut self, id: i32) -> bool {
        // Size follows the age: a baby is size 1, an adult size 2 (`setSize` heals fully).
        {
            let m = self.mobs.get_mut(&id).unwrap();
            let want = if m.baby_ticks > 0 { 1 } else { 2 };
            if m.size != want {
                m.size = want;
                m.attributes.health = f32::from(4 * want);
                m.health = m.attributes.health;
            }
        }
        let now = self.ticks;
        let (at, holding, fuse, ready_at) = {
            let m = &self.mobs[&id];
            (m.position, m.cube_block(), m.beh.fauna.cube_fuse, m.beh.fauna.cube_ready)
        };
        if holding.is_none() && now >= ready_at {
            let found = self
                .items
                .values()
                .filter(|e| {
                    e.pickup_delay == 0
                        && dist2(at, e.position) < 1.0
                        && tags::item_has_tag(e.stack.item, "sulfur_cube_swallowable")
                })
                .map(|e| e.id)
                .next();
            if let Some(item_id) = found {
                let stack = {
                    let e = self.items.get_mut(&item_id).unwrap();
                    e.stack.count -= 1;
                    e.stack.item
                };
                if self.items[&item_id].stack.count == 0 {
                    self.remove_item(item_id);
                }
                if let Some(name) = items::name(stack) {
                    self.mobs.get_mut(&id).unwrap().equip("body", name);
                }
                self.world_sound("entity.sulfur_cube.absorb", at, 1.0, 1.0);
            }
        }
        if self.mobs[&id].cube_archetype() == Some("explosive") && fuse <= 0 {
            // `primeWhenOnPoweredPosition` and fire damage (`hurtServer` IS_FIRE).
            let burning = self.mobs[&id].ai.fire_ticks > 0;
            let powered = composter_blocks::redstone::has_neighbor_signal(&*self, floor_pos(at, 0.0));
            if burning || powered {
                self.prime_cube(id, false);
            }
        }
        let fuse = self.mobs[&id].beh.fauna.cube_fuse;
        match self.mobs[&id].cube_archetype() {
            Some("explosive") if fuse > 0 => {
                self.mobs.get_mut(&id).unwrap().beh.fauna.cube_fuse = fuse - 1;
                if fuse == 1 {
                    let height = self.mobs[&id].height;
                    self.mobs.remove(&id);
                    if self.rule(composter_world::gamerules::Rule::TntExplodes) {
                        let interaction = if self.rule(composter_world::gamerules::Rule::MobGriefing) {
                            Interaction::Destroy
                        } else {
                            Interaction::Keep
                        };
                        self.explode(Spec {
                            center: [at.x, at.y + height * 0.0625, at.z],
                            radius: EXPLOSION_POWER,
                            fire: false,
                            interaction,
                            source: Source { mob: Some(id), entity: true },
                        });
                    }
                    return true;
                }
            }
            Some("hot") if now.is_multiple_of(20) => {
                let uuid = self.mobs[&id].uuid;
                let touching: Vec<usize> = self
                    .prey()
                    .into_iter()
                    .filter(|p| {
                        (p.position.x - at.x).hypot(p.position.z - at.z) < 0.9
                            && (p.position.y - at.y).abs() < 1.5
                    })
                    .map(|p| p.index)
                    .collect();
                for index in touching {
                    self.damage_player(index, DamageCause::Attack { attacker: uuid }, 1.0);
                }
            }
            _ => {}
        }
        if self.mobs[&id].cube_block().is_some() {
            self.cube_physics(id);
            return true;
        }
        self.cube_tempt(id);
        false
    }

    /// `SulfurCubeTemptGoal`: a player within 8 blocks (`TEMPT_RANGE`) holding slime balls for a
    /// baby, or a swallowable block for an adult, draws the cube towards them (stop distance 1).
    fn cube_tempt(&mut self, id: i32) {
        let (at, baby) = {
            let m = &self.mobs[&id];
            (m.position, m.baby_ticks > 0)
        };
        let wants = |item: u32| {
            if baby {
                tags::item_has_tag(item, "sulfur_cube_food")
            } else {
                tags::item_has_tag(item, "sulfur_cube_swallowable")
            }
        };
        let near = self
            .players
            .iter()
            .filter(|p| p.here && !p.closing && p.game_mode != crate::session::GameMode::Spectator)
            .filter(|p| dist2(at, p.position) < 64.0 && dist2(at, p.position) > 1.0)
            .filter(|p| {
                [usize::from(p.held), usize::from(crate::session::OFFHAND_SLOT)]
                    .iter()
                    .any(|&slot| p.inventory[slot].as_ref().is_some_and(|s| wants(s.item)))
            })
            .min_by(|a, b| dist2(at, a.position).total_cmp(&dist2(at, b.position)))
            .map(|p| p.position);
        if let Some(target) = near {
            let ticks = self.ticks;
            let m = self.mobs.get_mut(&id).unwrap();
            m.heading = Some((target.z - at.z).atan2(target.x - at.x));
            m.wander_until = ticks + 2;
        }
    }

    /// `SulfurCube.primeTime`: starts the fuse of an explosive cube (a short random one when
    /// `imminent`, as after an explosion). False when it cannot be primed.
    pub(in crate::game) fn prime_cube(&mut self, id: i32, imminent: bool) -> bool {
        let Some(m) = self.mobs.get(&id) else {
            return false;
        };
        if m.cube_archetype() != Some("explosive")
            || !m.alive()
            || m.beh.fauna.cube_fuse > 0
            || !self.rule(composter_world::gamerules::Rule::TntExplodes)
        {
            return false;
        }
        let at = m.position;
        let fuse = if imminent { self.rng.below((FUSE / 4).max(1) as u32) as i32 + FUSE / 8 } else { FUSE };
        self.mobs.get_mut(&id).unwrap().beh.fauna.cube_fuse = fuse;
        self.world_sound("entity.tnt.primed", at, 1.0, 1.0);
        true
    }

    /// An explosion reaches a cube. True when the hit does no damage (a cube with a block is
    /// immune to explosions); an explosive one is primed with a short fuse first.
    pub(in crate::game) fn cube_explosion_hit(&mut self, id: i32) -> bool {
        let Some(m) = self.mobs.get(&id) else {
            return false;
        };
        if m.name != NAME || m.cube_block().is_none() {
            return false;
        }
        self.prime_cube(id, true);
        true
    }

    /// `SulfurCube.hurtServer` and `knockback` for a hit by a player or an arrow (the
    /// attacker is in `adv_attacker`): a cube with a block takes no damage, a primed one takes
    /// none at all, and the blow only moves it. True when the hit was handled here.
    pub(in crate::game) fn cube_hurt(&mut self, id: i32, source: Position, damage: f32) -> bool {
        let Some(m) = self.mobs.get(&id) else {
            return false;
        };
        if m.name != NAME {
            return false;
        }
        if m.beh.fauna.cube_fuse > 0 {
            return true;
        }
        if m.cube_block().is_none() || self.adv_attacker.is_none() {
            return false;
        }
        let attacker = self.adv_attacker.as_ref().map(|a| a.player);
        let view = attacker.and_then(|uuid| self.players.iter().find(|p| p.profile.uuid == uuid)).map(|p| {
            let eye = [p.position.x, p.position.y + crate::game::mining::eye_height(p.sneaking), p.position.z];
            (eye, crate::game::ranged::view_vector(p.rotation), [p.position.x, p.position.y, p.position.z])
        });
        self.cube_knockback(id, source, damage, view);
        true
    }

    /// `SulfurCube.knockback` with the archetype powers: the horizontal angle is turned by the
    /// difference between where the attacker looks and where the cube is (scale 1.6), power moves
    /// between horizontal and vertical by the height hit (0.5) and is rotated by the angle of the
    /// attacker's feet to the cube's (0.8).
    pub(in crate::game) fn cube_knockback(
        &mut self,
        id: i32,
        source: Position,
        damage: f32,
        view: Option<([f64; 3], [f64; 3], [f64; 3])>,
    ) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        let (h0, v0) = m.cube_archetype().map_or((0.33, 0.06), knockback_modifiers);
        let (h0, v0) = (f64::from(h0), f64::from(v0));
        let arch = m.cube_archetype().unwrap_or("regular");
        let (position, height, resistance) = (m.position, m.height, 1.0 - (-speed(arch)).clamp(0.0, 1.0));
        let centre = [position.x, position.y + height / 2.0, position.z];
        let mut xd = source.x - position.x;
        let mut zd = source.z - position.z;
        let (mut h, mut v) = (h0, v0);
        if let Some((eye, look, feet)) = view {
            let norm = |a: [f64; 3]| {
                let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1.0e-9);
                [a[0] / l, a[1] / l, a[2] / l]
            };
            let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
            let look = norm(look);
            // Horizontal angle: `applyHorizontalHitAngleScale`.
            let to = norm(sub(centre, eye));
            let diff = (look[0] * to[2] - look[2] * to[0]).atan2(look[0] * to[0] + look[2] * to[2]);
            let (s, c) = (diff * 1.6).sin_cos();
            (xd, zd) = (xd * c - zd * s, zd * c + xd * s);
            // Power transfer by the height hit: `applyVerticalHitAnglePowerTransfer`.
            let top = norm(sub([centre[0], centre[1] + height / 2.0, centre[2]], eye));
            let bottom = norm(sub([centre[0], centre[1] - height / 2.0, centre[2]], eye));
            let factor = if (bottom[1] - top[1]).abs() < 1.0e-9 {
                -1.0
            } else {
                (-1.0 + (look[1] - top[1]) / (bottom[1] - top[1]) * 2.0).clamp(-1.0, 1.0)
            };
            let mut ratio = (factor * 0.5).abs();
            if factor < 0.0 {
                ratio = -ratio;
            }
            h *= 1.0 - ratio;
            v *= 1.0 + ratio;
            // Rotation by the position angle: `applyVerticalPositionAnglePowerRotation`.
            let delta = sub([position.x, position.y, position.z], feet);
            let angle = (-delta[1]).atan2(delta[0].hypot(delta[2]));
            let (s, c) = (-angle * 0.8).sin_cos();
            let (mut rh, mut rv) = (h * c - v * s, v * c + h * s);
            let hr = if h0 > 0.0 { rh.abs() / h0 } else { 0.0 };
            let vr = if v0 > 0.0 { rv.abs() / v0 } else { 0.0 };
            let max = hr.max(vr);
            if max > 1.0 {
                rh /= max;
                rv /= max;
            }
            (h, v) = (rh, rv);
        }
        let scale = f64::from(damage).sqrt() * resistance.max(0.0);
        let h = (h * scale * 0.4).clamp(-128.0, 128.0);
        let v = (v * scale).clamp(-128.0, 128.0);
        let len = xd.hypot(zd);
        let (nx, nz) = if len > 1.0e-9 { (xd / len, zd / len) } else { (0.0, 0.0) };
        let m = self.mobs.get_mut(&id).unwrap();
        m.velocity.x -= nx * h;
        m.velocity.y += v * 1.2;
        m.velocity.z -= nz * h;
        self.world_sound(&format!("entity.sulfur_cube.{arch}.hit"), position, 1.0, 1.0);
    }

    /// The motion of a cube that holds a block (see the module comment).
    fn cube_physics(&mut self, id: i32) {
        let archetype = self.mobs[&id].cube_archetype().unwrap_or("regular");
        let (bounce, fm, dm, buoyant) = physics(archetype);
        let (at, v, grounded, body) = {
            let m = &self.mobs[&id];
            (m.position, m.velocity, m.on_ground, m.bbox())
        };
        let below = floor_pos(at, -0.2);
        let block = self.state_at(below);
        let in_water = self.state_at(floor_pos(at, 0.1)).is_some_and(is_water);
        let block_f = if grounded {
            modified(block.map_or(0.6, crate::game::items::friction_of), fm)
        } else {
            1.0
        };
        let air = modified(0.91, dm);
        // Players push it (`playerPush`).
        let mut v = [v.x, v.y, v.z];
        let power = 1.0 - (-speed(archetype)).clamp(0.0, 1.0);
        let pushers: Vec<(f64, f64, f64)> = self
            .players
            .iter()
            .filter(|p| p.here && !p.closing && p.game_mode != crate::session::GameMode::Spectator)
            .filter(|p| {
                (p.position.x - at.x).hypot(p.position.z - at.z) < 1.3
                    && p.position.y <= at.y + body.max[1] - body.min[1]
                    && p.position.y + 1.8 > at.y
            })
            .map(|p| (at.x - p.position.x, at.z - p.position.z, 0.1))
            .collect();
        for (dx, dz, walking) in pushers {
            let len = dx.hypot(dz).max(1.0e-6);
            let pace = (walking * 2.0 * 0.3).clamp(0.0, 0.5);
            v[0] += dx / len * power * pace;
            v[2] += dz / len * power * pace;
            if grounded {
                v[1] += power * 0.3 * pace;
            }
        }
        let blocked = self.move_with_collision(id, body, v, false);
        let moved_y = self.mobs[&id].position.y - at.y;
        let landing = v[1] < 0.0 && blocked[1];
        let mut out = v;
        for axis in [0, 2] {
            if blocked[axis] {
                out[axis] = -v[axis] * bounce;
            }
        }
        if blocked[1] {
            let slime = block.and_then(composter_data::blocks::name) == Some("minecraft:slime_block");
            let rest = if landing && -v[1] > 0.08 { bounce.max(if slime { 1.0 } else { 0.0 }) } else if landing { 0.0 } else { bounce };
            out[1] = if rest > 0.0 && v[1] != 0.0 {
                let portion = moved_y / v[1];
                (portion * 0.08 - v[1]) * (1.0 + portion * (air - 1.0)) * rest
            } else {
                0.0
            };
        }
        let in_fluid = in_water || self.state_at(floor_pos(at, 0.1)).is_some_and(crate::game::fluids::is_lava);
        if in_fluid {
            // Fluids slow it; buoyant archetypes float.
            for o in &mut out {
                *o *= 0.8;
            }
            if buoyant {
                let vibe = 0.2 * (self.ticks as f64 * 0.4).sin();
                let immersion = 0.5 + vibe;
                out[1] += immersion.clamp(0.0, 1.0) * 0.04;
            } else {
                out[1] -= 0.02;
            }
        } else {
            out[1] -= 0.08;
            out[1] *= air;
            out[0] *= block_f * air;
            out[2] *= block_f * air;
        }
        for o in &mut out {
            if o.abs() < 0.003 {
                *o = 0.0;
            }
        }
        let m = self.mobs.get_mut(&id).unwrap();
        m.on_ground = landing;
        m.velocity = Velocity { x: out[0], y: out[1], z: out[2] };
    }

    /// `AbstractCubeMob.remove`: an adult that died (and is not primed) leaves two babies.
    pub(super) fn split_sulfur_cube(&mut self, id: i32) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        if m.name != NAME || m.size <= 1 || m.health > 0.0 || m.beh.fauna.cube_fuse > 0 {
            return;
        }
        let (kind, at, width, persistent) = (m.kind, m.position, m.width * f64::from(m.size), m.persistence_required);
        let mut count = 2;
        // `CubeMobSplitEvent` (the base of `SlimeSplitEvent`).
        if self.listening() {
            let mut nums = vec![f64::from(id), f64::from(count), at.x, at.y, at.z];
            let uuid = self.mobs[&id].uuid.to_string();
            if self.occur("cube_split", vec![NAME.to_owned(), uuid], &mut nums) || nums[1] < 1.0 {
                return;
            }
            count = nums[1].min(64.0) as i32;
        }
        for i in 0..count {
            let xd = (f64::from(i % 2) - 0.5) * width / 2.0;
            let zd = (f64::from(i / 2) - 0.5) * width / 2.0;
            if let Some(child) = self.spawn_mob(kind, Position { x: at.x + xd, y: at.y + 0.5, z: at.z + zd }) {
                let c = self.mobs.get_mut(&child).unwrap();
                c.baby_ticks = 24000;
                c.size = 1;
                c.attributes.health = 4.0;
                c.health = 4.0;
                c.persistence_required = persistent;
                c.synced_appearance = c.appearance();
            }
        }
    }

    /// `setItemSlotAndDropWhenKilled(BODY)`: the held block drops when the cube dies.
    pub(in crate::game) fn cube_drop_body(&mut self, id: i32) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        if m.name != NAME {
            return;
        }
        let (at, block) = (m.position, m.cube_block());
        if let Some(block) = block {
            self.spawn_item_raw(at, ItemStack::new(block, 1), Velocity::default(), 10);
            self.mobs.get_mut(&id).unwrap().common.extra.insert("equipment", composter_nbt::Tag::Compound(composter_nbt::Compound::new()));
        }
    }

    /// Flint and steel on an explosive cube, shears on one with a block. True when handled.
    pub(in crate::game) fn interact_sulfur_cube(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
        held: Option<&'static str>,
    ) -> bool {
        let at = self.mobs[&target].position;
        let archetype = self.mobs[&target].cube_archetype();
        if self.mobs[&target].baby_ticks > 0 {
            // `isFood && canAgeUp`: a slime ball takes a tenth off the time to grow up.
            if held == Some("minecraft:slime_ball") {
                self.consume_hand_item(i, hand);
                let m = self.mobs.get_mut(&target).unwrap();
                m.baby_ticks -= m.baby_ticks / 10;
                return true;
            }
            return false;
        }
        if self.mobs[&target].beh.fauna.cube_fuse > 0 {
            return false;
        }
        match held {
            Some(tool @ ("minecraft:flint_and_steel" | "minecraft:fire_charge")) if archetype == Some("explosive") => {
                if !self.rule(composter_world::gamerules::Rule::TntExplodes) {
                    return false;
                }
                self.prime_cube(target, false);
                if tool == "minecraft:flint_and_steel" {
                    self.wear_hand_tool(i, hand);
                } else {
                    self.consume_hand_item(i, hand);
                }
                true
            }
            Some(item) if items::id(item).is_some_and(|i| tags::item_has_tag(i, "sulfur_cube_swallowable"))
                && self.mobs[&target].cube_block().is_none() =>
            {
                self.consume_hand_item(i, hand);
                self.mobs.get_mut(&target).unwrap().equip("body", item);
                self.world_sound("entity.sulfur_cube.absorb", at, 1.0, 1.0);
                true
            }
            Some("minecraft:shears") if archetype.is_some() => {
                if let Some(block) = self.mobs[&target].cube_block() {
                    self.spawn_item_raw(
                        Position { x: at.x, y: at.y + 0.5, z: at.z },
                        ItemStack::new(block, 1),
                        Velocity::default(),
                        10,
                    );
                }
                let m = self.mobs.get_mut(&target).unwrap();
                if let Some(composter_nbt::Tag::Compound(eq)) = m.common.extra.get("equipment").cloned() {
                    let mut eq = eq;
                    eq.0.remove("body");
                    m.common.extra.insert("equipment", composter_nbt::Tag::Compound(eq));
                }
                m.beh.fauna.cube_fuse = 0;
                m.beh.fauna.cube_ready = self.ticks + PICKUP_TIMER;
                self.world_sound("entity.sulfur_cube.eject", at, 1.0, 1.0);
                self.wear_hand_tool(i, hand);
                true
            }
            Some("minecraft:bucket") => self.catch_sulfur_cube(i, target, hand),
            _ => false,
        }
    }
}
