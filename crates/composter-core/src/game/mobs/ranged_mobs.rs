//! Mobs that shoot: skeleton, stray, bogged (`RangedBowAttackGoal`), pillager
//! (`RangedCrossbowAttackGoal`) and snow golem (`RangedAttackGoal` with snowballs).
//!
//! The bow goal keeps `seeTime`: it approaches until the target is within 15 blocks and has
//! been seen for 20 ticks, then stands and strafes (changing direction every 20 ticks with a
//! 30 % chance each); it draws the bow for 20 ticks and shoots, then waits the attack interval
//! (20 ticks on hard, 40 otherwise; 50 and 70 for a bogged). The arrow flies at 1.6 with an
//! inaccuracy of `14 - 4 * difficulty` and carries `2 * power` plus a difficulty term as its
//! base damage. A stray's arrow slows for 600 ticks, a bogged's poisons for 100.

use composter_data::items;
use composter_world::EffectInstance;

use super::behaviors::{Behavior, CrossbowState, MobFoe};
use super::species::Walk;
use crate::game::arrows::{Pickup, ShotSpec};
use crate::game::effects::ids;
use crate::game::projectiles::Projectile;
use crate::game::{EntityState, Game};
use crate::potion::{self, PotionContents};
use crate::session::{ItemStack, Position, ProjectileKind, Rotation, Velocity};

const ARROW_SPEED: f32 = 1.6;
const BOW_RADIUS_SQ: f64 = 15.0 * 15.0;
const DRAW_TICKS: i32 = 20;
const CROSSBOW_CHARGE_TICKS: i32 = 25;
const CROSSBOW_RADIUS_SQ: f64 = 8.0 * 8.0;

impl Game {
    /// Launches a thrown item with an owner that is a mob (the dispenser version has none).
    pub(super) fn launch_mob_projectile(
        &mut self,
        kind: ProjectileKind,
        owner: i32,
        stack: ItemStack,
        position: Position,
        velocity: Velocity,
    ) -> i32 {
        let mut projectile = Projectile {
            uuid: self.rng.uuid(),
            owner,
            kind,
            stack,
            position,
            velocity,
            synced: EntityState {
                position,
                rotation: Rotation::default(),
                on_ground: false,
            },
            rotation: Rotation::default(),
            shot: None,
            created: self.birth_tick(),
            left_owner: true,
            common: Default::default(),
            firework: None,
            eye: None,
            fishing: None,
        };
        projectile.synced = projectile.state();
        let id = self.alloc_entity_id();
        self.projectiles.insert(id, projectile);
        id
    }

    /// The tipped arrow of a stray or a bogged: `effect` for `ticks` (a tipped arrow item
    /// applies an eighth of its stored duration, so the stored value is eight times that).
    fn tipped_arrow(effect: u8, ticks: i32) -> Option<ItemStack> {
        let mut stack = ItemStack::new(items::id("minecraft:tipped_arrow")?, 1);
        let contents = PotionContents {
            custom_effects: vec![EffectInstance::new(effect, ticks * 8, 0)],
            ..PotionContents::default()
        };
        potion::set_contents(&mut stack, Some(&contents));
        Some(stack)
    }

    /// `AbstractSkeleton.performRangedAttack` towards the point `aim` (the target's body).
    fn shoot_mob_arrow(
        &mut self,
        id: i32,
        stack: ItemStack,
        aim: Position,
        power: f32,
        crit: bool,
    ) {
        let m = &self.mobs[&id];
        let from = Position {
            x: m.position.x,
            y: m.position.y + m.height * 0.87 - 0.1,
            z: m.position.z,
        };
        let (owner, uuid) = (id, m.uuid);
        let (dx, dz) = (aim.x - from.x, aim.z - from.z);
        let horizontal = dx.hypot(dz);
        let direction = [dx, aim.y - from.y + horizontal * 0.2, dz];
        let spec = ShotSpec {
            kind: ProjectileKind::Arrow,
            stack,
            owner,
            owner_uuid: Some(uuid),
            position: from,
            direction,
            power: ARROW_SPEED,
            uncertainty: (14 - self.difficulty_id() * 4) as f32,
            inherit: Velocity::default(),
            crit,
            pickup: Pickup::Disallowed,
            weapon: None,
        };
        let arrow = self.spawn_arrow(spec);
        // `AbstractArrow.setBaseDamageFromMob` (the crossbow keeps the default base damage).
        if !crit {
            let triangle = self.rng.next_f64() - self.rng.next_f64();
            let base =
                f64::from(power) * 2.0 + triangle * 0.57 + f64::from(self.difficulty_id()) * 0.11;
            if let Some(shot) = self
                .projectiles
                .get_mut(&arrow)
                .and_then(|p| p.shot.as_mut())
            {
                shot.base_damage = base.max(0.0);
            }
            let pitch = 1.0 / (self.rng.next_f32() * 0.4 + 0.8);
            self.emit_sound("minecraft:entity.skeleton.shoot", from, 1.0, pitch);
        } else {
            self.emit_sound("minecraft:item.crossbow.shoot", from, 1.0, 1.0);
        }
    }

    /// Skeleton, stray and bogged: the bow goal with a bow in hand, melee without.
    pub(super) fn tick_skeleton(&mut self, id: i32, b: Behavior) {
        let (position, height, bow) = {
            let m = &self.mobs[&id];
            (m.position, m.height, m.holds("minecraft:bow"))
        };
        let target = self.nearest_player_for(id, position, 16.0, |_, _| true);
        // `FleeSunGoal` (priority 3) only runs without a target.
        if target.is_none() && self.tick_flee_sun(id) {
            return;
        }
        if !bow {
            self.mobs.get_mut(&id).unwrap().beh.aggressive = false;
            self.chase_and_bite(id, target.map(|t| t.0), 2.0, 20, 1.0);
            return;
        }
        let Some((p, d2)) = target else {
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.drawing = None;
            m.beh.see_time = 0;
            m.beh.attack_time = -1;
            m.beh.aggressive = false;
            let heading = self.monster_stroll_heading(id);
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
            self.walk(id, walk(heading, speed));
            return;
        };
        let los = self.clear_line(
            [position.x, position.y + height * 0.87, position.z],
            [p.position.x, p.eye_y, p.position.z],
        );
        let interval = match (b, self.difficulty_id() == 3) {
            (Behavior::Illusioner, _) => 20,
            (Behavior::Bogged | Behavior::Parched, true) => 50,
            (Behavior::Bogged | Behavior::Parched, false) => 70,
            (_, true) => 20,
            (_, false) => 40,
        };
        let roll_flip = (self.rng.next_f32() < 0.3, self.rng.next_f32() < 0.3);
        let base_speed = f64::from(self.mobs[&id].attributes.speed);
        let m = self.mobs.get_mut(&id).unwrap();
        m.beh.aggressive = true;
        if los != (m.beh.see_time > 0) {
            m.beh.see_time = 0;
        }
        m.beh.see_time += if los { 1 } else { -1 };
        let in_range = d2 <= BOW_RADIUS_SQ && m.beh.see_time >= 20;
        if in_range {
            m.beh.strafe_time += 1;
        } else {
            m.beh.strafe_time = -1;
        }
        if m.beh.strafe_time >= 20 {
            m.beh.clockwise ^= roll_flip.0;
            m.beh.backwards ^= roll_flip.1;
            m.beh.strafe_time = 0;
        }
        if m.beh.strafe_time > -1 {
            if d2 > BOW_RADIUS_SQ * 0.75 {
                m.beh.backwards = false;
            } else if d2 < BOW_RADIUS_SQ * 0.25 {
                m.beh.backwards = true;
            }
        }
        let (strafing, clockwise, backwards) =
            (m.beh.strafe_time > -1, m.beh.clockwise, m.beh.backwards);
        let to_target = (p.position.z - position.z).atan2(p.position.x - position.x);
        let heading = if strafing {
            // `MoveControl.strafe(forward, sideways)` with 0.5 each.
            let forward = if backwards { -0.5 } else { 0.5 };
            let side = if clockwise { 0.5 } else { -0.5 };
            let (fx, fz) = (to_target.cos(), to_target.sin());
            let (sx, sz) = (-fz, fx);
            let (vx, vz) = (fx * forward + sx * side, fz * forward + sz * side);
            // `RangedBowAttackGoal`: strafing stops the navigation.
            self.stop_navigation(id);
            Some(vz.atan2(vx))
        } else {
            // Out of range: `moveTo(target)` along a path.
            Some(self.steer_heading(id, p.position, 1.0, true).0)
        };
        self.walk(id, walk(heading, base_speed * 0.45));
        self.face(id, p.position);

        // Drawing and shooting.
        let m = self.mobs.get_mut(&id).unwrap();
        let see_time = m.beh.see_time;
        if let Some(pull) = m.beh.drawing {
            if !los && see_time < -60 {
                m.beh.drawing = None;
            } else if los {
                m.beh.drawing = Some(pull + 1);
                if pull + 1 >= DRAW_TICKS {
                    m.beh.drawing = None;
                    m.beh.attack_time = interval;
                    let stack = match b {
                        Behavior::Stray => Self::tipped_arrow(ids::SLOWNESS, 600),
                        Behavior::Bogged => Self::tipped_arrow(ids::POISON, 100),
                        Behavior::Parched => Self::tipped_arrow(ids::WEAKNESS, 600),
                        _ => None,
                    }
                    .or_else(|| items::id("minecraft:arrow").map(|a| ItemStack::new(a, 1)));
                    if let Some(stack) = stack {
                        let aim = Position {
                            x: p.position.x,
                            y: p.position.y + 0.6,
                            z: p.position.z,
                        };
                        self.shoot_mob_arrow(id, stack, aim, 1.0, false);
                    }
                }
            } else {
                m.beh.drawing = Some(pull + 1);
            }
        } else if m.beh.attack_time <= 0 && see_time >= -60 {
            m.beh.drawing = Some(0);
        }
    }

    /// Pillager (`RangedCrossbowAttackGoal` with a radius of 8): walks up to the target until
    /// it is seen for 5 ticks within 8 blocks, charges the crossbow for 25 ticks (half speed
    /// while it is loaded), waits `20 + random(20)` ticks and shoots.
    pub(super) fn tick_pillager(&mut self, id: i32) {
        let (position, height, crossbow) = {
            let m = &self.mobs[&id];
            (m.position, m.height, m.holds("minecraft:crossbow"))
        };
        let target = self.nearest_player_for(id, position, 32.0, |_, _| true);
        if !crossbow {
            self.mobs.get_mut(&id).unwrap().beh.aggressive = false;
            self.chase_and_bite(id, target.map(|t| t.0), 2.0, 20, 1.0);
            return;
        }
        let Some((p, d2)) = target else {
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.drawing = None;
            m.beh.see_time = 0;
            m.beh.aggressive = false;
            let heading = self.wander_heading(id);
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
            self.walk(id, walk(heading, speed));
            return;
        };
        let los = self.clear_line(
            [position.x, position.y + height * 0.87, position.z],
            [p.position.x, p.eye_y, p.position.z],
        );
        let delay = 20 + self.rng.below(20) as i32;
        let base_speed = f64::from(self.mobs[&id].attributes.speed);
        let m = self.mobs.get_mut(&id).unwrap();
        m.beh.aggressive = true;
        if los != (m.beh.see_time > 0) {
            m.beh.see_time = 0;
        }
        m.beh.see_time += if los { 1 } else { -1 };
        let approach = (d2 > CROSSBOW_RADIUS_SQ || m.beh.see_time < 5) && m.beh.attack_delay == 0;
        let uncharged = m.beh.crossbow == CrossbowState::Uncharged;
        let heading = if approach {
            Some(self.steer_heading(id, p.position, 1.0, true).0)
        } else {
            self.stop_navigation(id);
            None
        };
        let pace = 0.55 * if uncharged { 1.0 } else { 0.5 };
        self.walk(id, walk(heading, base_speed * pace));
        self.face(id, p.position);
        let m = self.mobs.get_mut(&id).unwrap();
        match m.beh.crossbow {
            CrossbowState::Uncharged => {
                if !approach {
                    m.beh.drawing = Some(0);
                    m.beh.crossbow = CrossbowState::Charging;
                }
            }
            CrossbowState::Charging => match m.beh.drawing {
                None => m.beh.crossbow = CrossbowState::Uncharged,
                Some(n) => {
                    // `getTicksUsingItem` counts the ticks since the draw started.
                    if n + 1 >= CROSSBOW_CHARGE_TICKS {
                        m.beh.drawing = None;
                        m.beh.crossbow = CrossbowState::Charged;
                        m.beh.attack_delay = delay;
                    } else {
                        m.beh.drawing = Some(n + 1);
                    }
                }
            },
            CrossbowState::Charged => {
                m.beh.attack_delay -= 1;
                if m.beh.attack_delay == 0 {
                    m.beh.crossbow = CrossbowState::ReadyToAttack;
                }
            }
            CrossbowState::ReadyToAttack => {
                if los {
                    m.beh.crossbow = CrossbowState::Uncharged;
                    if let Some(arrow) = items::id("minecraft:arrow") {
                        let aim = Position {
                            x: p.position.x,
                            y: p.position.y + 0.6,
                            z: p.position.z,
                        };
                        self.shoot_mob_arrow(id, ItemStack::new(arrow, 1), aim, 1.0, true);
                    }
                }
            }
        }
    }

    /// Snow golem: a snowball every 20 ticks at the nearest hostile mob within 10 blocks,
    /// and a layer of snow under its feet (`SnowGolem.aiStep`, when mob griefing is on).
    pub(super) fn tick_snow_golem(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        let foe: Option<(MobFoe, f64)> = self
            .nearby_mobs(id, 10.0, |m| {
                m.is_monster() && m.name != "minecraft:creeper"
            })
            .into_iter()
            .next();
        let heading = match foe {
            Some(_) => None,
            None => self.wander_heading(id),
        };
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
        self.walk(id, walk(heading, speed));
        if let Some((f, _)) = foe {
            self.face(id, f.position);
            if self.mobs[&id].beh.attack_time <= 0 {
                self.mobs.get_mut(&id).unwrap().beh.attack_time = 20;
                if let Some(snowball) = items::id("minecraft:snowball") {
                    let from = Position {
                        x: position.x,
                        y: position.y + 1.7 - 0.1,
                        z: position.z,
                    };
                    let (dx, dz) = (f.position.x - from.x, f.position.z - from.z);
                    let dy = f.position.y + f.height * 0.5 - from.y + dx.hypot(dz) * 0.2;
                    let length = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0e-6);
                    let spread = 12.0 * 0.007_499_999_8;
                    let jitter =
                        |g: &mut crate::game::rng::Rng| (g.next_f64() - g.next_f64()) * spread;
                    let velocity = Velocity {
                        x: dx / length * 1.6 + jitter(&mut self.rng),
                        y: dy / length * 1.6 + jitter(&mut self.rng),
                        z: dz / length * 1.6 + jitter(&mut self.rng),
                    };
                    self.launch_mob_projectile(
                        ProjectileKind::Snowball,
                        id,
                        ItemStack::new(snowball, 1),
                        from,
                        velocity,
                    );
                }
            }
        }
        self.snow_golem_environment(id);
    }

    /// SnowGolem.aiStep follows the base tick even with NoAI. Only forming
    /// snow is conditional on the game rule, not melting or water damage.
    pub(super) fn snow_golem_environment(&mut self, id: i32) {
        self.snow_golem_melts(id);
        if self.rule(composter_world::gamerules::Rule::MobGriefing) {
            self.snow_trail(id);
        }
    }

    /// `Snowball.onHitEntity`: no damage, but 3 for a blaze.
    pub(in crate::game) fn snowball_hit(&mut self, at: Position, entity: Option<crate::extension::EntityRef>) {
        if let Some(crate::extension::EntityRef::Entity(id)) = entity
            && self.mobs.get(&id).is_some_and(|m| m.name == "minecraft:blaze")
        {
            self.hurt_mob(id, at, 3.0);
        }
    }

    /// `SnowGolem.aiStep`: it takes 1 fire damage where `snow_golem_melts` holds (the nether and
    /// the hot biomes) and 1 damage from water and rain (`isSensitiveToWater`).
    fn snow_golem_melts(&mut self, id: i32) {
        const HOT: [&str; 7] = [
            "minecraft:badlands",
            "minecraft:desert",
            "minecraft:eroded_badlands",
            "minecraft:savanna_plateau",
            "minecraft:savanna",
            "minecraft:windswept_savanna",
            "minecraft:wooded_badlands",
        ];
        let (position, height) = (self.mobs[&id].position, self.mobs[&id].height);
        let block = composter_world::BlockPos::new(position.x.floor() as i32, position.y.floor() as i32, position.z.floor() as i32);
        let hot = self.dim == composter_world::Dimension::Nether
            || self.biome_at(block).is_some_and(|b| HOT.contains(&b.as_str()));
        if hot || self.wet(position, height) {
            self.hurt_mob(id, position, 1.0);
        }
    }

    /// The four quarter-block samples may address the same cell. Commit
    /// successful changes in order and do not retry a veto in the same tick.
    fn snow_trail(&mut self, id: i32) {
        use crate::game::sculk::{GameEvent, Source, sensors::block_centre};
        use composter_world::BlockPos;
        let Some(m) = self.mobs.get(&id) else { return };
        let (position, uuid) = (m.position, m.uuid);
        let Some(snow) = composter_data::blocks::default_state("minecraft:snow") else {
            return;
        };
        let mut sampled = [None; 4];
        for i in 0..4 {
            let cell = BlockPos::new(
                (position.x + if i & 1 == 0 { -0.25 } else { 0.25 }).floor() as i32,
                position.y.floor() as i32,
                (position.z + if i & 2 == 0 { -0.25 } else { 0.25 }).floor() as i32,
            );
            if sampled[..i].contains(&Some(cell)) {
                continue;
            }
            sampled[i] = Some(cell);
            if !self.state_at(cell).is_some_and(|s| s.is_air())
                || !composter_blocks::can_survive(&*self, cell, snow)
                || !self.entity_block_form_allowed(None, id, cell, snow)
            {
                continue;
            }
            // The extension can mutate the world or remove the source.
            if self.mobs.get(&id).is_none_or(|m| m.uuid != uuid)
                || !self.state_at(cell).is_some_and(|s| s.is_air())
                || !composter_blocks::can_survive(&*self, cell, snow)
            {
                continue;
            }
            let applied = self.apply_block_changes(&[(cell, snow)], crate::game::blocks::ContainerFate::Drop);
            if applied.first().is_some_and(|change| change.pos == cell) {
                self.game_event(GameEvent::BlockPlace, block_centre(cell), Source::entity_state(uuid, snow));
            }
        }
    }
}

fn walk(heading: Option<f64>, speed: f64) -> Walk {
    Walk {
        heading,
        speed,
        swim_to: None,
        climber: false,
        hop: false,
    }
}
