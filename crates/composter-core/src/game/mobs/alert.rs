//! `HurtByTargetGoal` with `setAlertOthers` (`alertOthers`, `alertOther`).
//!
//! A mob that is hurt by a player it may attack remembers the player and, for the classes that
//! call `setAlertOthers`, tells every mob of its class within the follow range
//! (`FOLLOW_RANGE` of the hurt mob) horizontally and 10 blocks vertically that has no target yet.
//! The class is the Java class: a zombie also alerts husks, drowned and zombie villagers (not
//! zombified piglins: `setAlertOthers(ZombifiedPiglin.class)`), a husk only husks, a drowned only
//! drowned. The classes are zombie, husk, drowned, zombie villager, blaze, endermite, silverfish,
//! evoker, illusioner, pillager, vindicator, ravager, vex, shulker and dolphin; the polar bear
//! only alerts when it is a cub, and only adult bears answer (`PolarBearHurtByTargetGoal`). The
//! zombified piglin and the bee alert through their own anger (`update_anger`).
//!
//! An alerted mob gets the hurt player as its target: it is provoked for `PROVOKED_TICKS` and
//! remembers the player (`beh.angry_at`). The species that fight back only when provoked (the dolphin and
//! the polar bear, see `wildlife.rs`) use that directly; a zombie that sees nobody within 16 blocks walks toward the
//! player while the player is inside its follow range (`tick_alert_approach`). Illagers, blazes, shulkers,
//! silverfish, endermites and vexes already attack any player they see, so for them the mark has no effect.
//!
//! The wolf alerts the wolves of the same owner (`revenge.rs` has the fight). The panda alerts the aggressive pandas
//! only and the killer bunny the killer bunnies (`panda.rs`, `hunting.rs`). `!other.isAlliedTo(attacker)` spares the
//! mobs on the attacker's scoreboard team. A target that is not a player is `revenge.rs`.

use composter_world::gamerules::Rule;

use super::species::PROVOKED_TICKS;
use crate::game::Game;

/// The mobs that answer an alert of `name`, by their names, and whether the hurt mob must be an
/// adult (`false`) or a cub (`true`) for the alert to be sent.
pub(super) fn kin_of(name: &str, baby: bool) -> Option<&'static [&'static str]> {
    Some(match name {
        "minecraft:zombie" => &[
            "minecraft:zombie",
            "minecraft:husk",
            "minecraft:drowned",
            "minecraft:zombie_villager",
        ],
        "minecraft:husk" => &["minecraft:husk"],
        "minecraft:drowned" => &["minecraft:drowned"],
        "minecraft:zombie_villager" => &["minecraft:zombie_villager"],
        "minecraft:blaze" => &["minecraft:blaze"],
        "minecraft:endermite" => &["minecraft:endermite"],
        "minecraft:silverfish" => &["minecraft:silverfish"],
        "minecraft:evoker" => &["minecraft:evoker"],
        "minecraft:illusioner" => &["minecraft:illusioner"],
        "minecraft:pillager" => &["minecraft:pillager"],
        "minecraft:vindicator" => &["minecraft:vindicator"],
        "minecraft:ravager" => &["minecraft:ravager"],
        "minecraft:vex" => &["minecraft:vex"],
        "minecraft:shulker" => &["minecraft:shulker"],
        "minecraft:dolphin" => &["minecraft:dolphin"],
        "minecraft:wolf" => &["minecraft:wolf"],
        "minecraft:polar_bear" if baby => &["minecraft:polar_bear"],
        _ => return None,
    })
}

/// The mobs that answer an alert of the hurt mob `m` (`kin_of` plus the panda and the killer bunny).
pub(super) fn kin_of_mob(m: &super::Mob) -> Option<&'static [&'static str]> {
    match m.name {
        // `Panda.PandaHurtByTargetGoal` (`setAlertOthers`), `Rabbit.setVariant(EVIL)`.
        "minecraft:panda" => Some(&["minecraft:panda"]),
        "minecraft:rabbit" if m.is_killer_bunny() => Some(&["minecraft:rabbit"]),
        name => kin_of(name, m.baby_ticks > 0),
    }
}

/// Whether `other` takes the alert of a mob of class `hurt` (`alertOther`): only an aggressive panda does
/// (`PandaHurtByTargetGoal.alertOther`); any other rabbit receives the target but only the killer bunny has a goal
/// that uses it.
pub(super) fn answers_alert(hurt: &str, other: &super::Mob) -> bool {
    match hurt {
        "minecraft:panda" => other.panda_aggressive(),
        "minecraft:rabbit" => other.is_killer_bunny(),
        _ => true,
    }
}

/// The zombies that walk toward an alerting player.
fn approaches(name: &str) -> bool {
    matches!(
        name,
        "minecraft:zombie" | "minecraft:husk" | "minecraft:drowned" | "minecraft:zombie_villager"
    )
}

impl Game {
    /// `HurtByTargetGoal.start` after a hit by a player: remembers the player and alerts the kin.
    pub(in crate::game) fn alert_kin_on_hurt(&mut self, id: i32) {
        let Some(attacker) = self.mob_attacker else {
            return;
        };
        // `HurtByTargetGoal.canUse`: with `universal_anger` the neutral anger takes over.
        if self.rule(Rule::UniversalAnger) {
            return;
        }
        if !self.prey().iter().any(|p| self.players[p.index].profile.uuid == attacker) {
            return;
        }
        let (name, position, owner) = {
            let m = &self.mobs[&id];
            (m.name, m.position, m.owner())
        };
        // `TargetingConditions.forCombat`: no ally is a target.
        if self.mob_allied_to_player(id, attacker) {
            return;
        }
        // `TamableAnimal.canAttack`: a tame wolf never turns on its owner.
        if owner == Some(attacker) {
            return;
        }
        let Some(kin) = kin_of_mob(&self.mobs[&id]) else {
            return;
        };
        let now = self.ticks;
        {
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.angry_at = Some(attacker);
        }
        let within = f64::from(super::pathfinder::profiles::nav_profile(name).follow_range);
        let others: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(other, m)| {
                **other != id
                    && m.alive()
                    && kin.contains(&m.name)
                    && answers_alert(name, m)
                    && !self.mob_allied_to_player(**other, attacker)
                    // `TamableAnimal`: only the pets of the same owner answer.
                    && m.owner() == owner
                    // `getTarget() == null`: no one provoked it yet.
                    && m.ai.provoked_until <= now
                    // Only adult bears answer a cub.
                    && (name != "minecraft:polar_bear" || m.baby_ticks == 0)
                    && (m.position.x - position.x).abs() <= within + 1.0
                    && (m.position.z - position.z).abs() <= within + 1.0
                    && (m.position.y - position.y).abs() <= 10.0
            })
            .map(|(&other, _)| other)
            .collect();
        for other in others {
            let m = self.mobs.get_mut(&other).unwrap();
            m.ai.provoked_until = now + PROVOKED_TICKS;
            m.beh.angry_at = Some(attacker);
        }
    }

    /// A zombie that was alerted (or hurt) walks toward the player while no player is near enough to
    /// be its normal target. True when it spent the tick.
    pub(in crate::game) fn tick_alert_approach(&mut self, id: i32) -> bool {
        let m = &self.mobs[&id];
        if !approaches(m.name) || m.health <= 0.0 || !self.is_angry(id) {
            return false;
        }
        let (Some(uuid), position, name) = (m.beh.angry_at, m.position, m.name) else {
            return false;
        };
        if self.nearest_player(position, 16.0, |_, _| true).is_some() {
            return false;
        }
        let follow = f64::from(super::pathfinder::profiles::nav_profile(name).follow_range);
        let Some((target, _)) =
            self.nearest_player(position, follow, |g, p| g.players[p.index].profile.uuid == uuid)
        else {
            return false;
        };
        self.chase_and_bite(id, Some(target), 2.0, 20, 1.0);
        true
    }
}
