//! The status effects that act when their bearer is hurt or killed (`MobEffect.onMobHurt` /
//! `onMobRemoved`): weaving, oozing, wind charged and infested.
//!
//! * **Weaving**: a killed bearer leaves two or three cobwebs on replaceable cells with a sturdy
//!   floor, picked from 15 random cells of the 3x3x3 cube around it (not when `mob_griefing` is
//!   off, unless the bearer is a player).
//! * **Oozing**: a killed bearer releases two slimes of size 2, fewer when `max_entity_cramming`
//!   would be reached by the slimes already within two blocks.
//! * **Wind charged**: a killed bearer bursts as a wind charge of strength 3 to 5 at the middle
//!   of its body (knockback only).
//! * **Infested**: a hurt bearer spawns one or two silverfish with probability 0.1.

use composter_data::{blocks, entities};
use composter_world::{BlockPos, EffectInstance, Position};

use crate::session::Velocity;

use super::Game;
use super::blocks::ContainerFate;
use super::effects::Target;
use super::explosion::{Interaction, Source, Spec};
use crate::session::ViewUpdate;

pub(super) const WEAVING: u8 = 36;
pub(super) const OOZING: u8 = 37;
pub(super) const WIND_CHARGED: u8 = 35;
pub(super) const INFESTED: u8 = 38;

/// `levelEvent(3018, ...)`: the cobweb puff.
const LEVEL_EVENT_COBWEB: i32 = 3018;
/// `InfestedMobEffect` chance per hurt.
const INFESTED_CHANCE: f32 = 0.1;
/// `OozingMobEffect.RADIUS_TO_CHECK_SLIMES` and `SLIME_SIZE`.
const SLIME_RADIUS: f64 = 2.0;
const SLIME_SIZE: u8 = 2;

/// `OozingMobEffect.numberOfSlimesToSpawn`.
pub(super) fn slimes_to_spawn(max_cramming: i32, nearby: i32, requested: i32) -> i32 {
    if max_cramming < 1 {
        requested
    } else {
        (max_cramming - nearby).max(0).min(requested)
    }
}

impl Game {
    fn effect_list(&self, target: Target) -> Vec<EffectInstance> {
        match target {
            Target::Player(i) => self.players.get(i).map(|p| p.effects.clone()).unwrap_or_default(),
            Target::Mob(id) => self.mobs.get(&id).map(|m| m.effects.clone()).unwrap_or_default(),
        }
    }

    /// Position, height and look direction of the bearer.
    fn effect_body(&self, target: Target) -> Option<(Position, f64, composter_world::Rotation)> {
        match target {
            Target::Player(i) => {
                let p = self.players.get(i)?;
                let b = super::items::player_box(p);
                Some((p.position, b.max[1] - b.min[1], p.rotation))
            }
            Target::Mob(id) => {
                let m = self.mobs.get(&id)?;
                Some((m.position, m.bbox().max[1] - m.bbox().min[1], m.rotation))
            }
        }
    }

    /// `LivingEntity.triggerOnDeathMobEffects(KILLED)`.
    pub(super) fn effects_removed_by_death(&mut self, target: Target) {
        let effects = self.effect_list(target);
        let Some((position, height, _)) = self.effect_body(target) else {
            return;
        };
        let is_player = matches!(target, Target::Player(_));
        for e in effects {
            match e.effect {
                WEAVING => {
                    if is_player || self.rule(composter_world::gamerules::Rule::MobGriefing) {
                        self.weave_cobwebs(position);
                    }
                }
                OOZING => self.ooze_slimes(target, position, height),
                WIND_CHARGED => self.wind_charged_burst(position, height),
                _ => {}
            }
        }
    }

    /// `WeavingMobEffect.spawnCobwebsRandomlyAround`.
    fn weave_cobwebs(&mut self, at: Position) {
        let origin = BlockPos::new(at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32);
        let count = 2 + self.rng.below(2) as usize;
        let mut found: Vec<BlockPos> = Vec::new();
        for _ in 0..15 {
            let pos = BlockPos::new(
                origin.x - 1 + self.rng.below(3) as i32,
                origin.y - 1 + self.rng.below(3) as i32,
                origin.z - 1 + self.rng.below(3) as i32,
            );
            let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
            if !found.contains(&pos)
                && self.block_at(pos).is_some_and(blocks::is_replaceable)
                && self
                    .block_at(below)
                    .is_some_and(|s| composter_blocks::is_face_sturdy(s, composter_world::Face::Up))
            {
                found.push(pos);
                if found.len() >= count {
                    break;
                }
            }
        }
        let Some(cobweb) = blocks::default_state("minecraft:cobweb") else {
            return;
        };
        for pos in found {
            self.apply_block_changes(&[(pos, cobweb)], ContainerFate::Drop);
            let chunk = pos.chunk();
            for p in &mut self.players {
                if p.sent_chunks.contains(&chunk) {
                    p.send(ViewUpdate::LevelEvent { kind: LEVEL_EVENT_COBWEB, pos, data: 0 });
                }
            }
        }
    }

    /// `OozingMobEffect.onMobRemoved`.
    fn ooze_slimes(&mut self, target: Target, at: Position, height: f64) {
        let cramming = self.rule_int(composter_world::gamerules::Rule::MaxEntityCramming);
        let me = match target {
            Target::Mob(id) => Some(id),
            Target::Player(_) => None,
        };
        let r = SLIME_RADIUS;
        let near = |p: Position| {
            p.x > at.x - 0.5 * 0.6 - r && p.x < at.x + 0.5 * 0.6 + r
                && p.z > at.z - 0.5 * 0.6 - r && p.z < at.z + 0.5 * 0.6 + r
                && p.y > at.y - r && p.y < at.y + height + r
        };
        let nearby = self
            .mobs
            .iter()
            .filter(|(id, m)| Some(**id) != me && m.name == "minecraft:slime" && m.alive() && near(m.position))
            .count()
            .min(cramming.max(0) as usize) as i32;
        let n = slimes_to_spawn(cramming, nearby, 2);
        let Some(kind) = entities::id("minecraft:slime") else {
            return;
        };
        for _ in 0..n {
            let spot = Position { x: at.x, y: at.y + 0.5, z: at.z };
            if let Some(id) = self.spawn_mob(kind, spot)
                && let Some(slime) = self.mobs.get_mut(&id)
            {
                slime.set_slime_size(SLIME_SIZE);
                slime.synced_appearance = slime.appearance();
            }
        }
    }

    /// `WindChargedMobEffect.onMobRemoved`.
    fn wind_charged_burst(&mut self, at: Position, height: f64) {
        let strength = 3.0 + self.rng.next_f32() * 2.0;
        self.explode(Spec {
            center: [at.x, at.y + height / 2.0, at.z],
            radius: strength,
            fire: false,
            interaction: Interaction::Trigger { player_charge: true },
            source: Source { mob: None, entity: true },
        });
        self.emit_sound("minecraft:entity.breeze.wind_burst", Position { x: at.x, y: at.y + height / 2.0, z: at.z }, 1.0, 1.0);
    }

    /// `InfestedMobEffect.onMobHurt`.
    pub(super) fn effects_hurt(&mut self, target: Target) {
        if !self.effect_list(target).iter().any(|e| e.effect == INFESTED) {
            return;
        }
        if self.rng.next_f32() > INFESTED_CHANCE {
            return;
        }
        let Some((at, height, rotation)) = self.effect_body(target) else {
            return;
        };
        let count = 1 + self.rng.below(2);
        let Some(kind) = entities::id("minecraft:silverfish") else {
            return;
        };
        for _ in 0..count {
            let random_angle = self.rng.next_f32() * std::f32::consts::PI - std::f32::consts::FRAC_PI_2;
            let (yaw, pitch) = (rotation.yaw.to_radians(), rotation.pitch.to_radians());
            let look = [-yaw.sin() * pitch.cos(), -pitch.sin(), yaw.cos() * pitch.cos()];
            let (x, y, z) = (look[0] * 0.3, look[1] * 0.3 * 1.5, look[2] * 0.3);
            let (s, c) = random_angle.sin_cos();
            let velocity = Velocity {
                x: f64::from(x * c + z * s),
                y: f64::from(y),
                z: f64::from(-x * s + z * c),
            };
            let spot = Position { x: at.x, y: at.y + height / 2.0, z: at.z };
            if let Some(id) = self.spawn_mob(kind, spot)
                && let Some(fish) = self.mobs.get_mut(&id)
            {
                fish.velocity = velocity;
            }
            self.emit_sound("minecraft:entity.silverfish.hurt", spot, 1.0, 1.0);
        }
    }
}
