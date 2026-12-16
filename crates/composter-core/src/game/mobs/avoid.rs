//! `AvoidEntityGoal` for the species whose avoid goals were not modelled yet.
//!
//! Each rule is `(class to avoid, maxDist, walkSpeedModifier, sprintSpeedModifier)` of the vanilla goal:
//!
//! * `AbstractSkeleton` (all skeletons): `Wolf` 6.0, 1.0, 1.2 (priority 3).
//! * `Spider` and cave spider: an `Armadillo` that is not scared 6.0, 1.0, 1.2 (priority 2).
//! * `Wolf` that is not tame: a `Llama` or trader llama 24.0, 1.5, 1.5 when `strength >= nextInt(5)`; the wolf
//!   forgets its target while it runs (`WolfAvoidEntityGoal`, priority 3).
//! * `Cat` that is not tame and `Ocelot` that does not trust (`Trusting`, saved): `Player` 16.0, 0.8, 1.33 (priority 4;
//!   the ocelot's goal stops when it starts to trust).
//! * `Panda` that is worried (`MainGene`/`HiddenGene`, see `panda.rs`) and not scared by thunder: `Player` 8.0 (creative
//!   players too: `NO_SPECTATORS`) and `Monster` 4.0, both 2.0, 2.0 (`PandaAvoidGoal`, priority 6).
//! * Cod, salmon, tropical fish and pufferfish: `Player` 8.0, 1.6, 1.4 (priority 2).
//! * `Rabbit`: `Player` 8.0, `Wolf` 10.0 and `Monster` 4.0, all 2.2, 2.2 (priority 4; not the killer bunny).
//! * `WanderingTrader`: zombies (including husks, drowned, zombie villagers and zombified piglins) 8.0, evoker 12.0,
//!   vindicator 8.0, vex 8.0, pillager 15.0, illusioner 12.0, zoglin 10.0, all 0.5, 0.5 (priority 1).
//!
//! The creeper (`cats.rs`), fox, dolphin and illagers keep their own versions. The rest of the class's
//! `canUse`: the nearest entity of the class in the box inflated by `maxDist` horizontally and 3 vertically that the
//! `TargetingConditions.forCombat().range(maxDist)` accepts (within `maxDist`, times 0.8 for a sneaking player,
//! at least 2; the mob must see it; creative and spectating players are no enemies), a point
//! `DefaultRandomPos.getPosAway(16, 7)` that is not nearer to it, and a path to that point. The goal runs until the
//! navigation is done (here: the point is reached or 100 ticks have passed), at the sprint modifier within 7 blocks of
//! the avoided entity and the walk modifier otherwise.
//!
//! The killer bunny avoids nothing (`RabbitAvoidEntityGoal.canUse`). An ally on the avoider's scoreboard team is not
//! avoided (`forCombat`).

use super::species::dist2;
use crate::game::Game;
use crate::session::Position;

/// The longest a run lasts when the point is never reached.
const RUN_TICKS: u64 = 100;

#[derive(Clone, Copy, Debug)]
pub(in crate::game) struct AvoidRun {
    goal: [f64; 3],
    until: u64,
    from: [f64; 3],
    walk: f64,
    sprint: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Who {
    Player,
    /// `EntitySelector.NO_SPECTATORS`: creative players count too.
    PlayerAny,
    Monster,
    Wolf,
    Llama,
    Armadillo,
    Named(&'static str),
    Zombie,
}

#[derive(Clone, Copy)]
struct Rule {
    who: Who,
    max: f64,
    walk: f64,
    sprint: f64,
}

const fn rule(who: Who, max: f64, walk: f64, sprint: f64) -> Rule {
    Rule { who, max, walk, sprint }
}

fn rules_of(m: &super::Mob, thundering: bool) -> Vec<Rule> {
    match m.name {
        "minecraft:ocelot" if !m.flag("Trusting") => vec![rule(Who::Player, 16.0, 0.8, 1.33)],
        // `PandaAvoidGoal.canUse`: `isWorried() && canPerformAction()` (not scared, which is worried in thunder).
        "minecraft:panda" if m.panda_worried() && !thundering => {
            vec![rule(Who::PlayerAny, 8.0, 2.0, 2.0), rule(Who::Monster, 4.0, 2.0, 2.0)]
        }
        "minecraft:rabbit" if m.is_killer_bunny() => vec![],
        n if super::random_pos::is_skeleton_kind(n) => vec![rule(Who::Wolf, 6.0, 1.0, 1.2)],
        "minecraft:spider" | "minecraft:cave_spider" => vec![rule(Who::Armadillo, 6.0, 1.0, 1.2)],
        "minecraft:wolf" if !m.tamed() => vec![rule(Who::Llama, 24.0, 1.5, 1.5)],
        "minecraft:cat" if !m.tamed() => vec![rule(Who::Player, 16.0, 0.8, 1.33)],
        "minecraft:cod" | "minecraft:salmon" | "minecraft:tropical_fish" | "minecraft:pufferfish" => {
            vec![rule(Who::Player, 8.0, 1.6, 1.4)]
        }
        "minecraft:rabbit" => vec![
            rule(Who::Player, 8.0, 2.2, 2.2),
            rule(Who::Wolf, 10.0, 2.2, 2.2),
            rule(Who::Monster, 4.0, 2.2, 2.2),
        ],
        "minecraft:wandering_trader" => vec![
            rule(Who::Zombie, 8.0, 0.5, 0.5),
            rule(Who::Named("minecraft:evoker"), 12.0, 0.5, 0.5),
            rule(Who::Named("minecraft:vindicator"), 8.0, 0.5, 0.5),
            rule(Who::Named("minecraft:vex"), 8.0, 0.5, 0.5),
            rule(Who::Named("minecraft:pillager"), 15.0, 0.5, 0.5),
            rule(Who::Named("minecraft:illusioner"), 12.0, 0.5, 0.5),
            rule(Who::Named("minecraft:zoglin"), 10.0, 0.5, 0.5),
        ],
        _ => vec![],
    }
}

fn is_zombie(name: &str) -> bool {
    matches!(
        name,
        "minecraft:zombie"
            | "minecraft:husk"
            | "minecraft:drowned"
            | "minecraft:zombie_villager"
            | "minecraft:zombified_piglin"
    )
}

impl Game {
    /// The nearest avoidable entity of `rule`'s class: its squared distance, position and mob id (when a mob).
    fn avoid_candidate(&self, id: i32, rule: Rule) -> Option<(f64, Position, Option<i32>)> {
        let me = &self.mobs[&id];
        let eye = [me.position.x, me.position.y + me.height * 0.85, me.position.z];
        let mut best: Option<(f64, Position, Option<i32>)> = None;
        let consider = |d: f64, at: Position, who: Option<i32>, best: &mut Option<(f64, Position, Option<i32>)>| {
            if best.is_none_or(|(b, _, _)| d < b) {
                *best = Some((d, at, who));
            }
        };
        if matches!(rule.who, Who::Player | Who::PlayerAny) {
            for p in self.prey_where(rule.who == Who::PlayerAny) {
                if self.mob_allied_to_player(id, self.players[p.index].profile.uuid) {
                    continue;
                }
                let sneaking = self.players[p.index].sneaking;
                let range = (rule.max * if sneaking { 0.8 } else { 1.0 }).max(2.0);
                let d = dist2(me.position, p.position);
                // The box inflated by `maxDist` and 3 vertically.
                if d > range * range || p.position.y > me.position.y + me.height + 3.0 || p.position.y + 1.8 < me.position.y - 3.0 {
                    continue;
                }
                if !self.clear_line(eye, [p.position.x, p.eye_y, p.position.z]) {
                    continue;
                }
                consider(d, p.position, None, &mut best);
            }
            return best;
        }
        for (&other, o) in &self.mobs {
            if other == id || !o.alive() {
                continue;
            }
            let fits = match rule.who {
                Who::Monster => o.is_monster(),
                Who::Wolf => o.name == "minecraft:wolf",
                Who::Llama => matches!(o.name, "minecraft:llama" | "minecraft:trader_llama"),
                Who::Armadillo => o.name == "minecraft:armadillo" && !o.armadillo_scared(),
                Who::Named(n) => o.name == n,
                Who::Zombie => is_zombie(o.name),
                Who::Player | Who::PlayerAny => false,
            };
            if !fits || self.mobs_allied(id, other) {
                continue;
            }
            let d = dist2(me.position, o.position);
            if d > rule.max * rule.max
                || o.position.y > me.position.y + me.height + 3.0
                || o.position.y + o.height < me.position.y - 3.0
            {
                continue;
            }
            if !self.clear_line(eye, [o.position.x, o.position.y + o.height * 0.85, o.position.z]) {
                continue;
            }
            consider(d, o.position, Some(other), &mut best);
        }
        best
    }

    /// The avoid goals of the species above. True when the mob spent the tick running away.
    pub(in crate::game) fn tick_avoid(&mut self, id: i32) -> bool {
        let Some(m) = self.mobs.get(&id) else {
            return false;
        };
        let rules = rules_of(m, self.thundering_here());
        if rules.is_empty() || !m.alive() {
            if m.beh.fauna.avoid.is_some() {
                self.mobs.get_mut(&id).unwrap().beh.fauna.avoid = None;
            }
            return false;
        }
        if self.rides.vehicle(id).is_some() || self.rides.is_ridden(id) || m.sitting() {
            self.mobs.get_mut(&id).unwrap().beh.fauna.avoid = None;
            return false;
        }
        let now = self.ticks;
        let position = m.position;
        let mut run = m.beh.fauna.avoid;
        if let Some(r) = run
            && (now >= r.until || (r.goal[0] - position.x).hypot(r.goal[2] - position.z) < 1.0)
        {
            run = None;
        }
        if run.is_none() {
            // `canUse`: the first rule with something to avoid and a point away from it.
            for &rule in &rules {
                let Some((d, from, _)) = self.avoid_candidate(id, rule) else {
                    continue;
                };
                // `WolfAvoidEntityGoal.avoidLlama`: `strength >= nextInt(5)`.
                if rule.who == Who::Llama {
                    let strength = self
                        .avoid_candidate_llama_strength(id, rule)
                        .unwrap_or(1);
                    if strength < self.mob_rng(id, |r| r.below(5)) as i32 {
                        continue;
                    }
                }
                let Some(goal) = self.random_pos_away(id, 16, 7, from, false) else {
                    continue;
                };
                let d_goal = dist2(from, Position { x: goal[0], y: goal[1], z: goal[2] });
                if d_goal < d {
                    continue;
                }
                run = Some(AvoidRun {
                    goal,
                    until: now + RUN_TICKS,
                    from: [from.x, from.y, from.z],
                    walk: rule.walk,
                    sprint: rule.sprint,
                });
                break;
            }
        }
        let Some(mut r) = run else {
            self.mobs.get_mut(&id).unwrap().beh.fauna.avoid = None;
            return false;
        };
        // `tick`: the sprint modifier within 7 blocks of the avoided entity.
        if let Some((_, at, _)) = rules.iter().find_map(|&rule| self.avoid_candidate(id, rule)) {
            r.from = [at.x, at.y, at.z];
        }
        let from = Position { x: r.from[0], y: r.from[1], z: r.from[2] };
        let modifier = if dist2(position, from) < 49.0 { r.sprint } else { r.walk };
        if self.mobs[&id].name == "minecraft:wolf" {
            self.retarget(id, None, "forgot_target");
        }
        self.mobs.get_mut(&id).unwrap().beh.fauna.avoid = Some(r);
        let at = Position { x: r.goal[0], y: r.goal[1], z: r.goal[2] };
        self.panic_move(id, at, modifier);
        true
    }

    fn avoid_candidate_llama_strength(&self, id: i32, rule: Rule) -> Option<i32> {
        let (_, _, who) = self.avoid_candidate(id, rule)?;
        self.mobs.get(&who?).map(|m| m.llama_strength())
    }
}
