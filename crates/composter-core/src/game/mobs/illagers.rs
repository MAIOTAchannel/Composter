//! Evoker (fangs and vexes), vex (flies through blocks) and ravager (melee, stun and roar).
//!
//! The evoker keeps two combat spell timers. Summon (every 340 ticks, 100 ticks of warm-up, when fewer
//! than 7 vexes are near) brings three vexes that live 30 to 119 seconds; fangs (every 100
//! ticks, 40 ticks of warm-up) are `evoker_fangs` entities (see `specials.rs`): a ring of 13
//! around the evoker when the target is within 3 blocks and otherwise a line of 16 towards the
//! target with a growing warm-up, each standing on the first sturdy block below the caster or
//! the target.
//!
//! A ravager that hits a raised shield is stunned for 40 ticks and then roars: players within
//! 4 blocks take 6 and a strong knock back.

use composter_data::entities;

use super::species::{Walk, dist2};
use crate::extension::DamageCause;
use crate::game::{Game, MAX_HORIZONTAL};
use crate::session::{Position, Velocity};

const FANG_WARMUP: i32 = 40;
const SUMMON_WARMUP: i32 = 100;
const FANG_INTERVAL: i32 = 100;
const SUMMON_INTERVAL: i32 = 340;
const VEX_CAP: usize = 7;
const RAVAGER_STUN: i32 = 40;
const WOLOLO_CAST: u8 = 60;
const WOLOLO_WARMUP: u8 = 40;
const WOLOLO_INTERVAL: u8 = 140;
const BLUE: u8 = 11;
const RED: i8 = 14;

fn walk(heading: Option<f64>, speed: f64) -> Walk {
    Walk {
        heading,
        speed,
        swim_to: None,
        climber: false,
        hop: false,
    }
}

pub(in crate::game) fn is_illager(name: &str) -> bool {
    matches!(
        name,
        "minecraft:evoker"
            | "minecraft:vindicator"
            | "minecraft:pillager"
            | "minecraft:illusioner"
            | "minecraft:ravager"
            | "minecraft:vex"
            | "minecraft:witch"
    )
}

impl Game {
    pub(super) fn tick_evoker(&mut self, id: i32) {
        let (position, height) = {
            let m = &self.mobs[&id];
            (m.position, m.height)
        };
        self.mobs.get_mut(&id).unwrap().beh.summon_cooldown -= 1;
        let target = self.nearest_player_for(id, position, 16.0, |_, _| true);
        let casting = self.mobs[&id].beh.charge;
        let state = &mut self.mobs.get_mut(&id).unwrap().beh;
        state.wololo_cooldown = state.wololo_cooldown.saturating_sub(1);
        if state.wololo_cast > 0
            || (casting == 0 && target.is_none() && state.wololo_cooldown == 0 && self.start_wololo(id))
        {
            self.tick_wololo(id);
            return;
        }
        if casting != 0 {
            // Standing still, facing the target, while the spell warms up.
            self.walk(id, walk(None, 0.0));
            if let Some((p, _)) = target {
                self.face(id, p.position);
            }
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.warmup -= 1;
            if m.beh.warmup > 0 {
                return;
            }
            m.beh.charge = 0;
            // `EntitySpellCastEvent`: a cancelled spell is not cast (its cooldown still runs).
            let spell = if casting == 1 { "FANGS" } else { "SUMMON_VEX" };
            let allowed = self.spell_cast_allowed(id, spell);
            match casting {
                1 => {
                    self.mobs.get_mut(&id).unwrap().beh.cooldown = FANG_INTERVAL;
                    if let Some((p, _)) = target
                        && allowed
                    {
                        self.cast_fangs(id, p.position);
                    }
                }
                _ => {
                    self.mobs.get_mut(&id).unwrap().beh.summon_cooldown = SUMMON_INTERVAL;
                    if allowed {
                        self.cast_summon(id);
                    }
                }
            }
            return;
        }
        let Some((p, d2)) = target else {
            let heading = self.wander_heading(id);
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
            self.walk(id, walk(heading, speed));
            return;
        };
        // `AvoidEntityGoal(Player, 8, 0.6, 1.0)`.
        let heading = (d2 < 64.0).then(|| self.flee_heading(id, p.position, 16.0, 0.6));
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.5;
        self.walk(id, walk(heading, speed));
        self.face(id, p.position);
        let los = self.clear_line(
            [position.x, position.y + height * 0.87, position.z],
            [p.position.x, p.eye_y, p.position.z],
        );
        if !los {
            return;
        }
        let vexes = self.nearby_mobs(id, 16.0, |m| m.name == "minecraft:vex").len();
        let m = self.mobs.get_mut(&id).unwrap();
        if m.beh.summon_cooldown <= 0 && vexes < VEX_CAP {
            m.beh.charge = 2;
            m.beh.warmup = SUMMON_WARMUP;
        } else if m.beh.cooldown <= 0 {
            m.beh.charge = 1;
            m.beh.warmup = FANG_WARMUP;
        }
    }

    /// EvokerWololoSpellGoal: select one visible blue sheep. The gamerule and
    /// the colour are start conditions only, not rechecked during the warm-up.
    fn start_wololo(&mut self, id: i32) -> bool {
        if !self.rule(composter_world::gamerules::Rule::MobGriefing) {
            return false;
        }
        let caster = &self.mobs[&id];
        let at = caster.position;
        let area = caster.bbox().inflate(16.0, 4.0, 16.0);
        let eye = [at.x, at.y + caster.height * 0.85, at.z];
        let mut sheep = Vec::new();
        for (&other, m) in &self.mobs {
            if m.name != "minecraft:sheep" || !m.alive() || m.sheep_color() != BLUE
                || !area.intersects(&m.bbox())
            {
                continue;
            }
            let range = if m.has_effect(crate::game::effects::ids::INVISIBILITY) {
                let covered = ["head", "chest", "legs", "feet"].into_iter()
                    .filter(|slot| m.equipment(slot).is_some()).count();
                (16.0 * 0.7 * (covered as f64 / 4.0)).max(2.0)
            } else {
                16.0
            };
            let to = m.position;
            // Sheep specify a 1.235 eye height, scaled with the baby dimensions.
            let eye_y = to.y + if m.baby_ticks > 0 { 1.235 * 0.5 } else { 1.235 };
            if dist2(at, to) <= range * range
                && self.clear_line(eye, [to.x, eye_y, to.z])
            {
                sheep.push(other);
            }
        }
        if sheep.is_empty() {
            return false;
        }
        sheep.sort_unstable();
        let target = sheep[self.rng.below(sheep.len() as u32) as usize];
        let state = &mut self.mobs.get_mut(&id).unwrap().beh;
        state.wololo_target = Some(target);
        state.wololo_cast = WOLOLO_CAST;
        state.wololo_cooldown = WOLOLO_INTERVAL;
        self.world_sound("entity.evoker.prepare_wololo", at, 1.0, 1.0);
        true
    }

    fn tick_wololo(&mut self, id: i32) {
        self.walk(id, walk(None, 0.0));
        let state = &mut self.mobs.get_mut(&id).unwrap().beh;
        state.wololo_cast -= 1;
        let cast_now = state.wololo_cast == WOLOLO_CAST - WOLOLO_WARMUP;
        let Some(target) = state.wololo_target else { return };
        if let Some(sheep) = self.mobs.get(&target).filter(|m| m.alive()) {
            self.face(id, sheep.position);
        }
        if !cast_now {
            return;
        }
        self.mobs.get_mut(&id).unwrap().beh.wololo_target = None;
        if self.spell_cast_allowed(id, "WOLOLO") {
            if let Some(m) = self.mobs.get_mut(&target)
                && m.alive() && m.name == "minecraft:sheep"
            {
                m.common.extra.insert("Color", composter_nbt::Tag::Byte(RED));
            }
            if let Some(m) = self.mobs.get(&id) {
                self.world_sound("entity.evoker.cast_spell", m.position, 1.0, 1.0);
            }
        }
    }

    /// `EvokerAttackSpellGoal.performSpellCasting`.
    fn cast_fangs(&mut self, owner: i32, target: Position) {
        let origin = self.mobs[&owner].position;
        let (dx, dz) = (target.x - origin.x, target.z - origin.z);
        let angle = dz.atan2(dx) as f32;
        let min_y = origin.y.min(target.y);
        let max_y = origin.y.max(target.y) + 1.0;
        let pi = std::f32::consts::PI;
        if dx * dx + dz * dz < 9.0 {
            for i in 0..5 {
                let a = angle + i as f32 * pi * 0.4;
                self.create_fangs(
                    owner,
                    origin.x + f64::from(a.cos()) * 1.5,
                    origin.z + f64::from(a.sin()) * 1.5,
                    min_y,
                    max_y,
                    a,
                    0,
                );
            }
            for i in 0..8 {
                let a = angle + i as f32 * pi * 2.0 / 8.0 + pi * 2.0 / 5.0;
                self.create_fangs(
                    owner,
                    origin.x + f64::from(a.cos()) * 2.5,
                    origin.z + f64::from(a.sin()) * 2.5,
                    min_y,
                    max_y,
                    a,
                    3,
                );
            }
        } else {
            for i in 0..16 {
                let d = 1.25 * f64::from(i + 1);
                self.create_fangs(
                    owner,
                    origin.x + f64::from(angle.cos()) * d,
                    origin.z + f64::from(angle.sin()) * d,
                    min_y,
                    max_y,
                    angle,
                    i,
                );
            }
        }
    }

    /// `EvokerAttackSpellGoal.createSpellEntity`: fangs on the first block below `max_y` whose top is
    /// sturdy, no lower than a block under `min_y`.
    #[allow(clippy::too_many_arguments)]
    fn create_fangs(&mut self, owner: i32, x: f64, z: f64, min_y: f64, max_y: f64, angle: f32, warmup: i32) {
        use composter_world::BlockPos;
        let mut pos = BlockPos::new(x.floor() as i32, max_y.floor() as i32, z.floor() as i32);
        let mut y_offset = 0.0;
        loop {
            let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
            if self
                .block_at(below)
                .is_some_and(|b| composter_blocks::is_face_sturdy(b, composter_world::Face::Up))
            {
                if let Some(state) = self.block_at(pos).filter(|b| !b.is_air()) {
                    let top = composter_data::blocks::collision_boxes(state)
                        .iter()
                        .map(|b| b.max_y)
                        .fold(0.0, f64::max);
                    y_offset = top;
                }
                break;
            }
            pos = below;
            if pos.y < min_y.floor() as i32 - 1 {
                return;
            }
        }
        let Some(uuid) = self.mobs.get(&owner).map(|m| m.uuid) else {
            return;
        };
        let data = composter_nbt::Compound::new()
            .with("Warmup", warmup)
            .with("Owner", composter_nbt::Tag::IntArray(super::pets::uuid_to_ints(uuid)));
        let at = Position {
            x,
            y: f64::from(pos.y) + y_offset,
            z,
        };
        let rotation = crate::session::Rotation {
            yaw: angle * (180.0 / std::f32::consts::PI),
            pitch: 0.0,
        };
        self.spawn_special(crate::session::SpecialKind::EvokerFangs, at, rotation, data);
    }

    /// `EvokerSummonSpellGoal`: three vexes next to the evoker.
    fn cast_summon(&mut self, owner: i32) {
        let origin = self.mobs[&owner].position;
        let Some(kind) = entities::id("minecraft:vex") else {
            return;
        };
        for _ in 0..3 {
            let at = Position {
                x: origin.x + f64::from(self.rng.below(5)) - 2.0,
                y: origin.y + 0.5,
                z: origin.z + f64::from(self.rng.below(5)) - 2.0,
            };
            let life = 20 * (30 + self.rng.below(90) as i32);
            if let Some(vex) = self.spawn_mob(kind, at) {
                let m = self.mobs.get_mut(&vex).unwrap();
                m.beh.owner = Some(owner);
                m.beh.life_ticks = Some(life);
            }
        }
    }

    // ---- vex ----

    pub(super) fn tick_vex(&mut self, id: i32) {
        let (position, owner) = {
            let m = &mut self.mobs.get_mut(&id).unwrap();
            if let Some(life) = m.beh.life_ticks.as_mut() {
                *life -= 1;
            }
            (m.position, m.beh.owner)
        };
        if self.mobs[&id].beh.life_ticks.is_some_and(|l| l <= 0) {
            // `Vex.tick`: past its time it starves.
            self.mob_effect_damage(id, 1.0);
            if !self.mobs.get(&id).is_some_and(|m| m.alive()) {
                return;
            }
        }
        let target = self.nearest_player_for(id, position, 16.0, |_, _| true);
        let anchor = owner.and_then(|o| self.mobs.get(&o)).map(|m| m.position);
        let goal = match (target, anchor) {
            (Some((p, _)), _) => [p.position.x, p.position.y + 1.0, p.position.z],
            (None, Some(a)) => [a.x, a.y + 1.5, a.z],
            (None, None) => {
                if self.mobs[&id].beh.dest.is_none_or(|d| {
                    dist2(position, Position { x: d[0], y: d[1], z: d[2] }) < 1.0
                }) {
                    let wander = [
                        position.x + (self.rng.next_f64() * 2.0 - 1.0) * 7.0,
                        position.y + (self.rng.next_f64() * 2.0 - 1.0) * 5.0,
                        position.z + (self.rng.next_f64() * 2.0 - 1.0) * 7.0,
                    ];
                    self.mobs.get_mut(&id).unwrap().beh.dest = Some(wander);
                }
                self.mobs[&id].beh.dest.unwrap()
            }
        };
        let speed = if target.is_some() { 0.3 } else { 0.12 };
        self.fly_through_blocks(id, goal, speed);
        if let Some((p, _)) = target {
            let m = self.mobs.get_mut(&id).unwrap();
            let near = dist2(m.position, p.position).sqrt() < 1.4
                || (m.position.x - p.position.x).abs() < 0.9
                    && (m.position.z - p.position.z).abs() < 0.9
                    && m.position.y > p.position.y - 1.0
                    && m.position.y < p.position.y + 1.8;
            if near && m.beh.attack_time <= 0 {
                m.beh.attack_time = 20;
                let (attacker, damage, from) = (m.uuid, m.melee_damage(), m.position);
                self.damage_player_from(
                    p.index,
                    DamageCause::Attack { attacker },
                    damage,
                    Some(from),
                    false,
                );
            }
        }
    }

    /// Vexes have `noPhysics`: they move straight through blocks.
    fn fly_through_blocks(&mut self, id: i32, goal: [f64; 3], speed: f64) {
        let m = self.mobs.get_mut(&id).unwrap();
        let d = [
            goal[0] - m.position.x,
            goal[1] - m.position.y,
            goal[2] - m.position.z,
        ];
        let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1.0e-6);
        let step = speed.min(length);
        let v = Velocity {
            x: m.velocity.x * 0.7 + d[0] / length * step * 0.3,
            y: m.velocity.y * 0.7 + d[1] / length * step * 0.3,
            z: m.velocity.z * 0.7 + d[2] / length * step * 0.3,
        };
        let next = Position {
            x: (m.position.x + v.x).clamp(-MAX_HORIZONTAL, MAX_HORIZONTAL),
            y: m.position.y + v.y,
            z: (m.position.z + v.z).clamp(-MAX_HORIZONTAL, MAX_HORIZONTAL),
        };
        m.velocity = v;
        m.position = next;
        m.on_ground = false;
        if v.x.hypot(v.z) > 1.0e-3 {
            m.rotation.yaw = v.z.atan2(v.x).to_degrees() as f32 - 90.0;
        }
    }

    // ---- ravager ----

    pub(super) fn tick_ravager(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        if self.mobs[&id].beh.stunned > 0 {
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.stunned -= 1;
            let roar = m.beh.stunned == 0;
            self.walk(id, walk(None, 0.0));
            self.ravager_collision(id);
            if roar && self.mobs.get(&id).is_some_and(super::Mob::alive) {
                self.ravager_roar(id);
            }
            return;
        }
        let target = self.nearest_player_for(id, position, 32.0, |_, _| true);
        if let Some((i, false)) = self.chase_and_bite(id, target.map(|t| t.0), 2.8, 20, 1.0)
            && self.shield_blocks(i, Some(position))
        {
            // The shield stopped the bite: it staggers, then roars.
            self.mobs.get_mut(&id).unwrap().beh.stunned = RAVAGER_STUN;
        }
        self.ravager_collision(id);
    }

    /// Ravager.aiStep, after travel. It is the horizontal collision that
    /// triggers the search, not a specific path target. Even a leaf below
    /// the mob counts; a successful break suppresses the fallback jump.
    fn ravager_collision(&mut self, id: i32) {
        use crate::game::effects::{ids, level};
        use crate::game::sculk::{GameEvent, Source, sensors::block_centre};
        use composter_world::{BlockPos, gamerules::Rule};

        let Some(mob) = self.mobs.get(&id).filter(|m| m.alive() && m.ai.h_collision) else {
            return;
        };
        if !self.rule(Rule::MobGriefing) {
            return;
        }
        let uuid = mob.uuid;
        let bounds = mob.bbox().inflate(0.2, 0.2, 0.2);
        let lo = bounds.min.map(|v| v.floor() as i32);
        let hi = bounds.max.map(|v| v.floor() as i32);
        let mut destroyed = false;
        // BlockPos.betweenClosed iterates X first, then Y, then Z.
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    let pos = BlockPos::new(x, y, z);
                    let Some(state) = self.state_at(pos).filter(|&s| {
                        composter_data::tags::block_has_tag(s, "minecraft:leaves")
                    }) else {
                        continue;
                    };
                    let replacement = self.after_removal(state);
                    let allowed = self.entity_change_block_allowed(id, pos, replacement);
                    if !self.mobs.get(&id).is_some_and(|m| m.uuid == uuid && m.alive()) {
                        return;
                    }
                    if allowed && self.state_at(pos) == Some(state) && self.destroy_block_dropping(pos) {
                        destroyed = true;
                        self.game_event(GameEvent::BlockDestroy, block_centre(pos), Source::entity(uuid));
                    }
                }
            }
        }
        let Some(mob) = self.mobs.get(&id) else {
            return;
        };
        if !destroyed && mob.on_ground {
            let support = self.supporting_block(mob.bbox(), [0.0; 3], false, None);
            let below = self.item_floor(mob.position, support);
            let honey = self.state_at(below).and_then(composter_data::blocks::name) == Some("minecraft:honey_block");
            let boost = level(&mob.effects, ids::JUMP_BOOST).unwrap_or(0) as f32;
            let power = 0.42_f32 * if honey { 0.5 } else { 1.0 } + 0.1 * boost;
            let velocity = &mut self.mobs.get_mut(&id).unwrap().velocity;
            velocity.y = velocity.y.max(f64::from(power));
        }
    }

    fn ravager_roar(&mut self, id: i32) {
        let (position, uuid) = {
            let m = &self.mobs[&id];
            (m.position, m.uuid)
        };
        let hit: Vec<usize> = self
            .prey()
            .into_iter()
            .filter(|p| dist2(position, p.position) < 16.0)
            .map(|p| p.index)
            .collect();
        for i in hit {
            self.damage_player_from(
                i,
                DamageCause::Attack { attacker: uuid },
                6.0,
                Some(position),
                false,
            );
            self.knock_player(i, position, 1.5, (0.0, 0.0));
        }
        self.emit_sound("minecraft:entity.ravager.roar", position, 1.0, 1.0);
    }
}
