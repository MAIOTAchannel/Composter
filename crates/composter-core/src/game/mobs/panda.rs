//! The panda's genes (`Panda.Gene`, saved as `MainGene` and `HiddenGene`) and what they decide.
//!
//! The variant (`getVariantFromGenes`) is the main gene, unless that is recessive (brown, weak): then it needs the
//! hidden gene to be the same, or the panda is normal. A worried panda (`isWorried`) is `isScared` in thunder: it sits
//! (`Panda.tick`: `sit(true)` while thundering and not in water), cannot attack or avoid (`canPerformAction`) and
//! its panic goal stops. A worried panda that can act avoids players (8 blocks, also creative ones) and monsters
//! (4 blocks) at 2.0 (`PandaAvoidGoal`, in `avoid.rs`). An aggressive panda is the only one that answers the alert of
//! `PandaHurtByTargetGoal`, and it keeps biting; any other panda stops targeting after its first bite (`didBite`).
//! A weak panda has 10 health and a lazy one 0.07 speed (`setAttributes`); a new panda gets two random genes
//! (`Gene.getRandom`).
//!
//! Breeding, the idle goals (sit and eat, lie on the back, sneeze, roll) and `gotBamboo` are in `panda_goals.rs`.

use crate::game::Game;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum Gene {
    Normal,
    Lazy,
    Worried,
    Playful,
    Brown,
    Weak,
    Aggressive,
}

impl Gene {
    pub(super) fn name(self) -> &'static str {
        match self {
            Gene::Normal => "normal",
            Gene::Lazy => "lazy",
            Gene::Worried => "worried",
            Gene::Playful => "playful",
            Gene::Brown => "brown",
            Gene::Weak => "weak",
            Gene::Aggressive => "aggressive",
        }
    }

    pub(super) fn from_name(name: &str) -> Gene {
        [Gene::Normal, Gene::Lazy, Gene::Worried, Gene::Playful, Gene::Brown, Gene::Weak, Gene::Aggressive]
            .into_iter()
            .find(|g| g.name() == name)
            .unwrap_or(Gene::Normal)
    }

    pub(super) fn id(self) -> u8 {
        match self {
            Gene::Normal => 0,
            Gene::Lazy => 1,
            Gene::Worried => 2,
            Gene::Playful => 3,
            Gene::Brown => 4,
            Gene::Weak => 5,
            Gene::Aggressive => 6,
        }
    }

    fn recessive(self) -> bool {
        matches!(self, Gene::Brown | Gene::Weak)
    }

    /// `Gene.getRandom`.
    pub(super) fn random(roll: u32) -> Gene {
        match roll {
            0 => Gene::Lazy,
            1 => Gene::Worried,
            2 => Gene::Playful,
            4 => Gene::Aggressive,
            n if n < 9 => Gene::Weak,
            n if n < 11 => Gene::Brown,
            _ => Gene::Normal,
        }
    }
}

impl super::Mob {
    /// `Panda.getVariant`.
    pub(in crate::game) fn panda_variant(&self) -> Gene {
        let read = |key: &str| self.common.extra.get_str(key).map_or(Gene::Normal, Gene::from_name);
        let (main, hidden) = (read("MainGene"), read("HiddenGene"));
        if main.recessive() {
            if main == hidden { main } else { Gene::Normal }
        } else {
            main
        }
    }

    pub(in crate::game) fn panda_aggressive(&self) -> bool {
        self.name == "minecraft:panda" && self.panda_variant() == Gene::Aggressive
    }

    pub(in crate::game) fn panda_worried(&self) -> bool {
        self.name == "minecraft:panda" && self.panda_variant() == Gene::Worried
    }
}

impl Game {
    /// `Panda.finalizeSpawn`: two random genes, then `setAttributes`.
    pub(super) fn init_panda(&mut self, id: i32) {
        let (main, hidden) = {
            let a = Gene::random(self.mob_rng(id, |r| r.below(16)));
            let b = Gene::random(self.mob_rng(id, |r| r.below(16)));
            (a, b)
        };
        let m = self.mobs.get_mut(&id).unwrap();
        m.common.extra.insert("MainGene", main.name());
        m.common.extra.insert("HiddenGene", hidden.name());
        self.panda_set_attributes(id);
    }

    /// `Panda.setAttributes`.
    pub(in crate::game) fn panda_set_attributes(&mut self, id: i32) {
        let m = self.mobs.get_mut(&id).unwrap();
        match m.panda_variant() {
            Gene::Weak => {
                m.attributes.health = 10.0;
                m.health = m.health.min(10.0);
            }
            Gene::Lazy => m.attributes.speed = 0.07,
            _ => {}
        }
    }

    /// `Panda.isScared`: a worried panda in thunder.
    pub(in crate::game) fn panda_scared(&self, id: i32) -> bool {
        self.mobs.get(&id).is_some_and(|m| m.panda_worried()) && self.thundering_here()
    }

    /// `Panda.isSitting`: the flag (`panda_goals.rs`), or a scared panda out of the water (which `Panda.tick` makes sit).
    pub(in crate::game) fn panda_sitting(&self, id: i32) -> bool {
        self.mobs.get(&id).is_some_and(|m| m.beh.fauna.panda.sitting)
            || (self.panda_scared(id)
                && !self.mobs.get(&id).is_some_and(|m| {
                    self.state_at(super::species::floor_pos(m.position, 0.1)).is_some_and(super::species::is_water)
                }))
    }
}
