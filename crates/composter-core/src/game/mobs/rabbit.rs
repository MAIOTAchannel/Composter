//! Rabbit.RaidGardenGoal (Java 26.3). The search delay is transient; only
//! MoreCarrotTicks survives a reload. See docs/parity/game/RabbitRaidProbe.java.
use super::Mob;
use super::species::{Walk, floor_pos};
use crate::game::Game;
use crate::game::fluids::{property, with_property};
use crate::game::sculk::{GameEvent, Source, sensors::block_centre};
use crate::session::{Position, ViewUpdate};
use composter_data::{blocks, tags};
use composter_world::{BlockPos, BlockState, gamerules::Rule};

#[derive(Default)]
pub(super) struct Garden {
    /// MoveToBlockGoal.nextStartTick counts full selector passes (every second tick).
    delay: u32,
    next_check: u64,
    /// Navigation can continue after the short-lived goal stops.
    target: Option<BlockPos>,
    can_bite_until: u64,
}

impl Mob {
    pub(in crate::game) fn rabbit_food(&self) -> i32 {
        self.common.extra.get_i32("MoreCarrotTicks").unwrap_or(0)
    }

    #[cfg(test)]
    pub(in crate::game) fn rabbit_search_delay(&self) -> u32 {
        self.ai.garden.as_ref().map_or(0, |g| g.delay)
    }
}

fn offsets(r: i32) -> impl Iterator<Item = i32> {
    std::iter::once(0).chain((1..=r).flat_map(|d| [d, -d]))
}

impl Game {
    /// MoveToBlockGoal.findNearestBlock: prefer the current layer, then one above
    /// and one below. Only inspect loaded cells, in the reference ring order.
    fn rabbit_crop(&self, centre: BlockPos) -> Option<BlockPos> {
        for dy in [0, 1, -1] {
            for r in 0..16 {
                for dx in offsets(r) {
                    // On the interior columns only the two perimeter cells belong to this ring.
                    for dz in offsets(r).filter(|dz| dx.abs() == r || dz.abs() == r) {
                        let pos = BlockPos::new(centre.x + dx, centre.y + dy, centre.z + dz);
                        if let Some(crop) = self.state_at(pos)
                            && blocks::name(crop) == Some("minecraft:carrots")
                            && property(crop, "age") == Some("7")
                            && self
                                .state_at(BlockPos::new(pos.x, pos.y - 1, pos.z))
                                .is_some_and(|s| tags::block_has_tag(s, "minecraft:supports_crops"))
                        {
                            return Some(pos);
                        }
                    }
                }
            }
        }
        None
    }

    /// Rabbit.customServerAiStep also runs while e.g. fleeing or courting.
    pub(super) fn rabbit_food_timer(&mut self, id: i32) {
        let food = self.mobs[&id].rabbit_food();
        if food > 0 {
            let rest = (food - self.rng.below(3) as i32).max(0);
            self.mobs
                .get_mut(&id)
                .unwrap()
                .common
                .extra
                .insert("MoreCarrotTicks", rest);
        }
    }

    /// Goal priority 5, after panic/breeding/avoidance but before idle travel.
    pub(in crate::game) fn rabbit_raid(&mut self, id: i32) -> bool {
        let at = self.mobs[&id].position;
        let mut garden = self
            .mobs
            .get_mut(&id)
            .unwrap()
            .ai
            .garden
            .take()
            .unwrap_or_default();
        if self.ticks > garden.can_bite_until && !self.rule(Rule::MobGriefing) {
            garden.target = None;
        }
        if self.ticks >= garden.next_check {
            garden.next_check = self.ticks + 2;
            if garden.delay > 0 {
                garden.delay -= 1;
            } else if self.rule(Rule::MobGriefing) {
                garden.delay = (200 + self.rng.below(200)).div_ceil(2);
                garden.can_bite_until = self.ticks + 1;
                garden.target = (self.mobs[&id].rabbit_food() <= 0)
                    .then(|| self.rabbit_crop(floor_pos(at, 0.0)))
                    .flatten();
            }
        }
        let Some(pos) = garden.target else {
            self.mobs.get_mut(&id).unwrap().ai.garden = Some(garden);
            return false;
        };
        let goal = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y),
            z: f64::from(pos.z) + 0.5,
        };
        let distance_sq =
            (at.x - goal.x).powi(2) + (at.y - goal.y - 0.5).powi(2) + (at.z - goal.z).powi(2);
        let heading = if distance_sq < 1.0 {
            garden.target = None;
            // isValidTarget sets canRaid on selection, so the next full
            // canContinueToUse check fails. Walking to the destination alone
            // cannot eat a crop until the next successful search.
            if self.ticks <= garden.can_bite_until {
                garden.delay = 10;
                self.rabbit_bite(id, pos);
            }
            None
        } else {
            let (heading, jump) = self.steer_heading_to(id, goal, 0.7, 0, false);
            self.mobs.get_mut(&id).unwrap().ai.route.jump = jump;
            Some(heading)
        };
        let Some(mob) = self.mobs.get_mut(&id) else {
            return true;
        };
        mob.ai.garden = Some(garden);
        let speed = f64::from(mob.attributes.speed) * 0.7;
        self.walk(
            id,
            Walk {
                heading,
                speed,
                swim_to: None,
                climber: false,
                hop: true,
            },
        );
        true
    }

    fn rabbit_bite(&mut self, id: i32, pos: BlockPos) {
        let Some(state) = self
            .state_at(pos)
            .filter(|&s| blocks::name(s) == Some("minecraft:carrots"))
        else {
            return;
        };
        let Some(age) = property(state, "age").and_then(|s| s.parse::<u8>().ok()) else {
            return;
        };
        // A second animal or command can have changed the crop since selection.
        let next = if age == 0 {
            BlockState::AIR
        } else if let Some(next) = with_property(state, "age", &(age - 1).to_string()) {
            next
        } else {
            return;
        };
        if !self.entity_change_block_allowed(id, pos, next)
            || self.state_at(pos) != Some(state)
            || !self.mobs.get(&id).is_some_and(Mob::alive)
            || self.put_block(pos, next).is_none()
        {
            return;
        }
        let m = self.mobs.get_mut(&id).unwrap();
        m.common.extra.insert("MoreCarrotTicks", 40);
        let source = Source::entity(m.uuid);
        if age > 0 {
            self.game_event(GameEvent::BlockChange, block_centre(pos), source);
            for p in &mut self.players {
                if p.sent_chunks.contains(&pos.chunk()) {
                    p.send(ViewUpdate::BlockBreakEffect { pos, state });
                }
            }
        }
    }
}
