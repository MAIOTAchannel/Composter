//! The illusioner (`Illusioner`, `SpellcasterIllager`).
//!
//! A bow goal (`RangedBowAttackGoal(0.5, 20, 15)`, the shared skeleton code) plus two spells
//! that stand it still while they warm up: the mirror image (every 340 ticks, 20 ticks of
//! warm-up, invisibility for 1200 ticks, only while it is not invisible) and the blindness
//! (every 180 ticks, 20 ticks of warm-up, 400 ticks of blindness on the target, only on hard
//! difficulty and never twice in a row on the same target). The mirror image has priority.
//!
//! Not modelled: the client side clones (`getIllusionOffsets`) and the cloud particles; the avoid
//! goal for creakings.

use composter_world::{Difficulty, EffectInstance};

use super::behaviors::Behavior;
use super::species::Walk;
use crate::game::Game;
use crate::game::effects::{Target, ids};

const MIRROR: i32 = 3;
const BLINDNESS: i32 = 4;
const CAST_TIME: i32 = 20;
const MIRROR_INTERVAL: i32 = 340;
const BLINDNESS_INTERVAL: i32 = 180;
const MIRROR_TICKS: i32 = 1200;
const BLINDNESS_TICKS: i32 = 400;

impl Game {
    pub(super) fn tick_illusioner(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        {
            let b = &mut self.mobs.get_mut(&id).unwrap().beh;
            b.summon_cooldown = b.summon_cooldown.saturating_sub(1);
        }
        let target = self.nearest_player_for(id, position, 18.0, |_, _| true);
        let casting = self.mobs[&id].beh.charge;
        if casting != 0 {
            // `SpellcasterCastingSpellGoal`: still, facing the target.
            self.walk(
                id,
                Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false },
            );
            if let Some((p, _)) = target {
                self.face(id, p.position);
            }
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.warmup -= 1;
            if m.beh.warmup > 0 {
                return;
            }
            m.beh.charge = 0;
            self.world_sound("entity.illusioner.cast_spell", position, 1.0, 1.0);
            match casting {
                MIRROR => {
                    self.add_effect(
                        Target::Mob(id),
                        EffectInstance::new(ids::INVISIBILITY, MIRROR_TICKS, 0),
                    );
                }
                _ => {
                    if let Some((p, _)) = target {
                        let victim = self.players[p.index].profile.uuid;
                        self.add_effect(
                            Target::Player(p.index),
                            EffectInstance::new(ids::BLINDNESS, BLINDNESS_TICKS, 0),
                        );
                        self.mobs.get_mut(&id).unwrap().beh.beam_target = Some(victim);
                    }
                }
            }
            return;
        }
        if let Some((p, _)) = target {
            let m = &self.mobs[&id];
            let invisible = m.has_effect(ids::INVISIBILITY);
            let ready_mirror = m.beh.summon_cooldown <= 0 && !invisible;
            let ready_blind = m.beh.cooldown <= 0
                && self.world.difficulty == Difficulty::Hard
                && m.beh.beam_target != Some(self.players[p.index].profile.uuid);
            if ready_mirror {
                let m = self.mobs.get_mut(&id).unwrap();
                m.beh.summon_cooldown = MIRROR_INTERVAL;
                m.beh.charge = MIRROR;
                m.beh.warmup = CAST_TIME;
                self.world_sound("entity.illusioner.prepare_mirror", position, 1.0, 1.0);
                return;
            }
            if ready_blind {
                let m = self.mobs.get_mut(&id).unwrap();
                m.beh.cooldown = BLINDNESS_INTERVAL;
                m.beh.charge = BLINDNESS;
                m.beh.warmup = CAST_TIME;
                self.world_sound("entity.illusioner.prepare_blindness", position, 1.0, 1.0);
                return;
            }
        }
        self.tick_skeleton(id, Behavior::Illusioner);
    }
}
