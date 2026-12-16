//! The creeper (`Creeper`, `SwellGoal`): it approaches the nearest player, starts swelling
//! within 3 blocks (`distance² < 9`) and line of sight, deflates again beyond 7 blocks or
//! without sight, and explodes once the swell reaches the 30-tick fuse. The blast has radius 3
//! (6 when charged by lightning). Flint and steel or a fire charge ignite it at once.
//!
//! Natural spawning is not part of this branch: when a spawning module exists, it should call
//! `spawn_mob` with the creeper kind (spawn hook: none yet).

use composter_world::EntityCommon;

use super::super::Game;
use super::super::explosion::{Interaction, Source, Spec};
use super::super::mining::eye_height;
use super::super::phys::{Bx, ray_box, swept};
use crate::session::{CreeperState, GameMode, Position};

pub(super) const DEFAULT_FUSE: i32 = 30;
pub(super) const DEFAULT_RADIUS: i32 = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Creeper {
    pub swell: i32,
    pub swell_dir: i8,
    pub max_swell: i32,
    pub radius: i32,
    pub powered: bool,
    pub ignited: bool,
}

impl Default for Creeper {
    fn default() -> Self {
        Self {
            swell: 0,
            swell_dir: -1,
            max_swell: DEFAULT_FUSE,
            radius: DEFAULT_RADIUS,
            powered: false,
            ignited: false,
        }
    }
}

impl Creeper {
    pub fn state(&self) -> CreeperState {
        CreeperState {
            swell_dir: self.swell_dir,
            powered: self.powered,
            ignited: self.ignited,
        }
    }

    /// Writes `Fuse`, `ExplosionRadius`, `ignited` and `powered` (the saved fields).
    pub fn store(&self, common: &mut EntityCommon) {
        use composter_nbt::Tag;
        let extra = &mut common.extra.0;
        extra.insert("Fuse".into(), Tag::Short(self.max_swell as i16));
        extra.insert("ExplosionRadius".into(), Tag::Byte(self.radius as i8));
        extra.insert("ignited".into(), Tag::Byte(i8::from(self.ignited)));
        extra.insert("powered".into(), Tag::Byte(i8::from(self.powered)));
    }

    /// Reads the saved fields back, removing them from `common.extra`.
    pub fn load(common: &mut EntityCommon) -> Self {
        use composter_nbt::Tag;
        let extra = &mut common.extra.0;
        let mut c = Self::default();
        if let Some(Tag::Short(v)) = extra.remove("Fuse") {
            c.max_swell = i32::from(v).max(1);
        }
        if let Some(Tag::Byte(v)) = extra.remove("ExplosionRadius") {
            c.radius = i32::from(v);
        }
        if let Some(Tag::Byte(v)) = extra.remove("ignited") {
            c.ignited = v != 0;
        }
        if let Some(Tag::Byte(v)) = extra.remove("powered") {
            c.powered = v != 0;
        }
        c
    }
}

impl Game {
    /// A lightning bolt struck near the mob (`Creeper.thunderHit`).
    pub(in crate::game) fn charge_creeper(&mut self, id: i32, bolt: Option<i32>) {
        // `CreeperPowerEvent` (`LIGHTNING`): cancelling leaves the creeper uncharged.
        if self.listening()
            && self.mobs.get(&id).is_some_and(|m| m.creeper.is_some())
            && self.occur("creeper_power", vec!["LIGHTNING".to_owned()], &mut vec![f64::from(id), f64::from(bolt.unwrap_or(-1))])
        {
            return;
        }
        if let Some(c) = self.mobs.get_mut(&id).and_then(|m| m.creeper.as_mut()) {
            c.powered = true;
        }
    }

    /// Flint and steel or a fire charge on a creeper (`Creeper.mobInteract`).
    pub(in crate::game) fn ignite_creeper(&mut self, id: i32) -> bool {
        let Some(mob) = self.mobs.get_mut(&id) else {
            return false;
        };
        let Some(c) = mob.creeper.as_mut() else {
            return false;
        };
        c.ignited = true;
        let position = mob.position;
        self.world_sound("entity.creeper.primed", position, 1.0, 1.0);
        true
    }

    fn can_see(&self, from: Position, from_eye: f64, to: Position, to_eye: f64) -> bool {
        let eye = [from.x, from.y + from_eye, from.z];
        let movement = [to.x - eye[0], to.y + to_eye - eye[1], to.z - eye[2]];
        let region = swept(&Bx { min: eye, max: eye }, movement);
        let mut obstacles = Vec::new();
        self.gather_collision(&region, None, &mut obstacles);
        !obstacles
            .iter()
            .any(|shape| ray_box(eye, movement, shape).is_some())
    }

    /// One tick of `Creeper.tick` with its `SwellGoal`; true when the creeper exploded.
    pub(in crate::game) fn tick_creeper(&mut self, id: i32) -> bool {
        let Some(mob) = self.mobs.get(&id) else {
            return false;
        };
        let Some(creeper) = mob.creeper else {
            return false;
        };
        let (position, height) = (mob.position, mob.height);
        let target = self
            .players
            .iter()
            .filter(|p| {
                p.here && p.loaded
                    && !p.dead
                    && !p.closing
                    && matches!(p.game_mode, GameMode::Survival | GameMode::Adventure)
            })
            .map(|p| {
                let d = (p.position.x - position.x).powi(2)
                    + (p.position.y - position.y).powi(2)
                    + (p.position.z - position.z).powi(2);
                (d, p.position, p.sneaking)
            })
            .filter(|(d, ..)| *d < 16.0 * 16.0)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let sees = target.is_some_and(|(_, at, sneaking)| {
            self.can_see(position, height * 0.85, at, eye_height(sneaking))
        });
        let running = creeper.swell_dir > 0 || target.is_some_and(|(d, ..)| d < 9.0);
        let mut dir = if running {
            match target {
                Some((d, ..)) if d <= 49.0 && sees => 1,
                _ => -1,
            }
        } else {
            -1
        };
        if creeper.ignited {
            dir = 1;
        }
        let mut swell = creeper.swell;
        if dir > 0 && swell == 0 {
            self.world_sound("entity.creeper.primed", position, 1.0, 0.5);
        }
        swell = (swell + i32::from(dir)).max(0);
        let explode = swell >= creeper.max_swell;
        if let Some(c) = self.mobs.get_mut(&id).and_then(|m| m.creeper.as_mut()) {
            c.swell_dir = dir;
            c.swell = swell.min(creeper.max_swell);
        }
        if !explode {
            return false;
        }
        let scale = if creeper.powered { 2.0 } else { 1.0 };
        let interaction = if self.rule(composter_world::gamerules::Rule::MobGriefing) {
            self.destroy_interaction(composter_world::gamerules::Rule::MobExplosionDropDecay)
        } else {
            Interaction::Keep
        };
        self.mobs.remove(&id);
        self.explode(Spec {
            center: [position.x, position.y + height * 0.5, position.z],
            radius: creeper.radius as f32 * scale,
            fire: false,
            interaction,
            source: Source {
                mob: Some(id),
                entity: true,
            },
        });
        true
    }
}
