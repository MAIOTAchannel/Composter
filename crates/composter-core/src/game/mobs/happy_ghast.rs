//! The happy ghast, the ghastling and the dried ghast block (`HappyGhast`, `DriedGhastBlock`).
//!
//! * **Dried ghast**: a dried ghast that is waterlogged (or has water level above 0) is ticked
//!   every 5000 ticks. Waterlogged it rises one hydration level (sound `dried_ghast.transition`);
//!   at level 3 it turns into a ghastling facing the way the block faces. Out of water the level
//!   drops by one per tick of 5000.
//! * **Ghastling**: a baby happy ghast. Snowballs (`#happy_ghast_food`) speed its growth by a tenth
//!   of the time left. It grows up like any baby.
//! * **Harness** (`*_harness`, body slot): an adult wears one after a right click with it; shears
//!   take it off. A harnessed adult is ridden by up to four players when right clicked without
//!   sneaking; the first rider steers it (the Java client sends the vehicle movement).
//! * **Healing** (`continuousHeal`): 1 health every 600 ticks, every 20 in rain.
//!
//! * **Home** (`checkRestriction`): while neither leashed nor ridden an adult without a harness
//!   keeps a home of radius 64 around the spot, a baby or a harnessed one 32; the home moves when
//!   the ghast is more than radius + 16 away or the radius changes. Wander targets must lie in
//!   the home; riders leaving clear it.
//! * **Still timeout**: a player (not a spectator, not riding a ghast) standing in the box on top
//!   of the ghast sets `still_timeout` to 10; it counts down per tick (after tick 60) and while
//!   it is above 0 the ghast hovers in place (`STAYS_STILL`). Boarding resets it, the last rider
//!   leaving sets 10. It is saved as `still_timeout`.
//! * **Leash**: a ghast on a lead snaps at 16 blocks and is pulled from 10; a quad-leashable mob
//!   (horse, llama, sniffer) led by it sets `IS_LEASH_HOLDER` for 5 ticks. A sneaking right click
//!   ties the leads of the player to the clicked mob.
//!
//! * **Follow** (`HappyGhastAi`): players holding snowballs (a harness too for a bare adult) draw it
//!   within 16 blocks; a ghastling follows the nearest player or adult 3 to 17 blocks away.
//! * **Shears** cut its lead like any leashed mob (`Entity.interact`) before they take the harness.

use composter_data::{blocks, entities, items};
use composter_world::BlockPos;

use crate::game::Game;
use crate::game::fluids::{property, with_property};
use crate::session::{ExtraValue, Hand, MobPose, Position, Velocity};

pub(in crate::game) const NAME: &str = "minecraft:happy_ghast";
pub(in crate::game) const DRIED: &str = "minecraft:dried_ghast";
const HYDRATION_DELAY: u64 = 5000;

const STILL_ON_LOAD_GRACE: u64 = 60;
const MAX_STILL_TIMEOUT: i32 = 10;
const HOME_BUFFER: i32 = 16;
const LEASH_ELASTIC: f64 = 10.0;
const LEASH_SNAP: f64 = 16.0;

/// The runtime state of a happy ghast (not saved apart from `still_timeout`).
#[derive(Clone, Debug, Default)]
pub(in crate::game) struct GhastState {
    pub age: u64,
    pub leash_holder_time: i32,
    pub home: Option<(BlockPos, i32)>,
    pub riders: usize,
}

/// The leash pull and snap distances of a leashed mob (`leashElasticDistance`,
/// `leashSnapDistance`).
pub(in crate::game) fn leash_limits(name: &str) -> (f64, f64) {
    if name == NAME { (LEASH_ELASTIC, LEASH_SNAP) } else { (super::pets::LEASH_PULL, super::pets::LEASH_BREAK) }
}

impl super::Mob {
    /// `serverStillTimeout`.
    pub(in crate::game) fn still_timeout(&self) -> i32 {
        self.common.extra.get_i32("still_timeout").unwrap_or(0)
    }

    fn set_still_timeout(&mut self, v: i32) {
        self.common.extra.insert("still_timeout", composter_nbt::Tag::Int(v));
    }

    /// `STAYS_STILL` and `IS_LEASH_HOLDER`.
    pub(in crate::game) fn ghast_data(&self, pose: MobPose) -> MobPose {
        pose.with_extra("HappyGhast", "STAYS_STILL", ExtraValue::Bool(self.still_timeout() > 0))
            .with_extra(
                "HappyGhast",
                "IS_LEASH_HOLDER",
                ExtraValue::Bool(self.beh.fauna.ghast.leash_holder_time > 0),
            )
    }
}

fn is_harness(item: &str) -> bool {
    item.ends_with("_harness")
}

impl Game {
    /// `DriedGhastBlock.randomTick`: a wet block schedules its next step.
    pub(in crate::game) fn dried_ghast_random_tick(&mut self, pos: BlockPos, state: composter_world::BlockState) {
        let wet = property(state, "waterlogged") == Some("true")
            || property(state, "hydration").is_some_and(|h| h != "0");
        if wet && self.chunks.pending_tick(pos).is_none() {
            self.chunks.schedule_tick(pos, DRIED, HYDRATION_DELAY);
        }
    }

    /// `DriedGhastBlock.tick`.
    pub(in crate::game) fn tick_dried_ghast(&mut self, pos: BlockPos, state: composter_world::BlockState) {
        let level: i32 = property(state, "hydration").and_then(|h| h.parse().ok()).unwrap_or(0);
        let centre = Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y), z: f64::from(pos.z) + 0.5 };
        if property(state, "waterlogged") != Some("true") {
            if level > 0
                && let Some(next) = with_property(state, "hydration", &(level - 1).to_string())
            {
                self.set_block(pos, next);
                if level > 1 {
                    self.chunks.schedule_tick(pos, DRIED, HYDRATION_DELAY);
                }
            }
            return;
        }
        if level < 3 {
            self.world_sound("block.dried_ghast.transition", centre, 1.0, 1.0);
            if let Some(next) = with_property(state, "hydration", &(level + 1).to_string()) {
                self.set_block(pos, next);
            }
            self.chunks.schedule_tick(pos, DRIED, HYDRATION_DELAY);
            return;
        }
        // Ready: a ghastling hatches.
        let facing = property(state, "facing").unwrap_or("north");
        let yaw = match facing {
            "south" => 0.0,
            "west" => 90.0,
            "north" => 180.0,
            _ => 270.0,
        };
        let air = blocks::default_state("minecraft:air").expect("air");
        self.set_block(pos, air);
        if let Some(kind) = entities::id(NAME)
            && let Some(id) = self.spawn_mob(kind, centre)
        {
            let m = self.mobs.get_mut(&id).unwrap();
            m.baby_ticks = 24000;
            m.rotation.yaw = yaw;
            m.persistence_required = true;
            self.world_sound("entity.ghastling.spawn", centre, 1.0, 1.0);
        }
    }

    /// `scanPlayerAboveGhast`: a player standing on top of the ghast or next to its top.
    fn ghast_player_above(&self, id: i32) -> bool {
        let b = self.mobs[&id].bbox();
        let (min, max) = (
            [b.min[0] - 1.0, b.max[1] - 1.0e-5, b.min[2] - 1.0],
            [b.max[0] + 1.0, b.max[1] + (b.max[1] - b.min[1]) / 2.0, b.max[2] + 1.0],
        );
        self.players.iter().any(|p| {
            if !p.here || p.closing || p.game_mode == crate::session::GameMode::Spectator {
                return false;
            }
            let on_ghast = self
                .rides
                .vehicle(p.entity_id)
                .and_then(|v| self.mobs.get(&v))
                .is_some_and(|m| m.name == NAME);
            !on_ghast
                && p.position.x >= min[0]
                && p.position.x <= max[0]
                && p.position.y >= min[1]
                && p.position.y <= max[1]
                && p.position.z >= min[2]
                && p.position.z <= max[2]
        })
    }

    /// The per tick work of a happy ghast (`tick`, `checkRestriction`, the wander target of
    /// `RandomFloatAroundGoal`). True when the ghast hovers and the generic drift is skipped.
    pub(super) fn tick_happy_ghast(&mut self, id: i32) -> bool {
        let riders = self.rides.riders(id).len();
        let above = self.ghast_player_above(id);
        let leashed = self.mobs[&id].holder().is_some();
        let (mut timeout, age, was_riders) = {
            let m = &mut self.mobs.get_mut(&id).unwrap();
            let timeout = m.still_timeout();
            let g = &mut m.beh.fauna.ghast;
            g.age += 1;
            g.leash_holder_time = (g.leash_holder_time - 1).max(0);
            (timeout, g.age, g.riders)
        };
        let at = self.mobs[&id].position;
        if riders > was_riders {
            if was_riders == 0 {
                self.world_sound("entity.happy_ghast.harness_goggles_down", at, 1.0, 1.0);
            }
            timeout = if above { timeout.min(MAX_STILL_TIMEOUT) } else { 0 };
        } else if riders < was_riders {
            timeout = MAX_STILL_TIMEOUT;
            if riders == 0 {
                self.mobs.get_mut(&id).unwrap().beh.fauna.ghast.home = None;
                self.world_sound("entity.happy_ghast.harness_goggles_up", at, 1.0, 1.0);
            }
        }
        if timeout > 0 && age > STILL_ON_LOAD_GRACE {
            timeout -= 1;
        }
        if above {
            timeout = MAX_STILL_TIMEOUT;
        }
        // `checkRestriction`.
        let (baby, worn) = {
            let m = &self.mobs[&id];
            (m.baby_ticks > 0, m.has_equip("body"))
        };
        let m = self.mobs.get_mut(&id).unwrap();
        m.set_still_timeout(timeout);
        m.beh.fauna.ghast.riders = riders;
        if !leashed && riders == 0 {
            let radius = if !baby && !worn { 64 } else { 32 };
            let here = BlockPos::new(at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32);
            let keep = m.beh.fauna.ghast.home.is_some_and(|(home, r)| {
                r == radius && {
                    let (dx, dy, dz) = (home.x - here.x, home.y - here.y, home.z - here.z);
                    let reach = radius + HOME_BUFFER;
                    i64::from(dx * dx + dy * dy + dz * dz) < i64::from(reach) * i64::from(reach)
                }
            });
            if !keep {
                m.beh.fauna.ghast.home = Some((here, radius));
            }
        }
        if timeout > 0 {
            // `GhastMoveControl`: waiting, `stopInPlace`.
            let m = self.mobs.get_mut(&id).unwrap();
            m.velocity = Velocity::default();
            m.heading = None;
            return true;
        }
        if riders == 0 && !leashed && !self.ghast_follow(id) {
            self.ghast_choose_target(id);
        }
        false
    }

    /// `FollowTemptation` and `BabyFollowAdult` of `HappyGhastAi`, and the tempt goal: a player
    /// within 16 blocks holding what tempts it (snowballs for a ghastling or a harnessed ghast, a
    /// harness or snowballs for a bare adult) draws it to within 3 blocks; a ghastling also
    /// follows the nearest player, else the nearest adult, between 3 and 17 blocks away. True when
    /// it steers the ghast this tick.
    fn ghast_follow(&mut self, id: i32) -> bool {
        let (at, baby, worn) = {
            let m = &self.mobs[&id];
            (m.position, m.baby_ticks > 0, m.has_equip("body"))
        };
        let tempts = |item: u32| {
            if baby || worn {
                composter_data::tags::item_has_tag(item, "happy_ghast_food")
            } else {
                composter_data::tags::item_has_tag(item, "happy_ghast_food") || items::name(item).is_some_and(is_harness)
            }
        };
        let d2 = |p: Position| (p.x - at.x).powi(2) + (p.y - at.y).powi(2) + (p.z - at.z).powi(2);
        let mut target = self
            .players
            .iter()
            .filter(|p| p.here && !p.closing && p.game_mode != crate::session::GameMode::Spectator)
            .filter(|p| d2(p.position) < 256.0 && d2(p.position) > 9.0)
            .filter(|p| {
                [usize::from(p.held), usize::from(crate::session::OFFHAND_SLOT)]
                    .iter()
                    .any(|&slot| p.inventory[slot].as_ref().is_some_and(|s| tempts(s.item)))
            })
            .min_by(|a, b| d2(a.position).total_cmp(&d2(b.position)))
            .map(|p| Position { y: p.position.y + 1.0, ..p.position });
        if target.is_none() && baby {
            let near = self
                .players
                .iter()
                .filter(|p| p.here && !p.closing && p.game_mode != crate::session::GameMode::Spectator)
                .filter(|p| d2(p.position) < 289.0)
                .min_by(|a, b| d2(a.position).total_cmp(&d2(b.position)))
                .map(|p| Position { y: p.position.y + 1.0, ..p.position });
            let adult = self
                .mobs
                .iter()
                .filter(|(oid, _)| **oid != id)
                .map(|(_, o)| o)
                .filter(|o| o.baby_ticks == 0 && o.alive() && d2(o.position) < 289.0)
                .min_by(|a, b| d2(a.position).total_cmp(&d2(b.position)))
                .map(|o| o.position);
            target = near.or(adult).filter(|p| d2(*p) > 9.0);
        }
        let Some(target) = target else {
            return false;
        };
        let (dx, dy, dz) = (target.x - at.x, target.y - at.y, target.z - at.z);
        let ticks = self.ticks;
        let m = self.mobs.get_mut(&id).unwrap();
        m.heading = Some(dz.atan2(dx));
        m.ai.dir_y = (dy / dx.hypot(dz).max(1.0)).clamp(-0.4, 0.4);
        m.wander_until = ticks + 2;
        true
    }

    /// `RandomFloatAroundGoal.getSuitableFlyToPosition`: a random heading whose target 16 blocks
    /// away lies inside the home (up to 64 tries).
    fn ghast_choose_target(&mut self, id: i32) {
        if self.ticks < self.mobs[&id].wander_until {
            return;
        }
        let Some((home, radius)) = self.mobs[&id].beh.fauna.ghast.home else {
            return;
        };
        let at = self.mobs[&id].position;
        let inside = |x: f64, y: f64, z: f64| {
            let (dx, dy, dz) = (x - (f64::from(home.x) + 0.5), y - (f64::from(home.y) + 0.5), z - (f64::from(home.z) + 0.5));
            dx * dx + dy * dy + dz * dz < f64::from(radius) * f64::from(radius)
        };
        let mut chosen = None;
        for _ in 0..64 {
            let heading = self.rng.range(-std::f64::consts::PI, std::f64::consts::PI);
            let dir_y = self.rng.range(-0.4, 0.4);
            if inside(at.x + heading.cos() * 16.0, at.y + dir_y * 16.0, at.z + heading.sin() * 16.0) {
                chosen = Some((heading, dir_y));
                break;
            }
        }
        let (heading, dir_y) = chosen.unwrap_or_else(|| {
            let (dx, dy, dz) = (f64::from(home.x) + 0.5 - at.x, f64::from(home.y) + 0.5 - at.y, f64::from(home.z) + 0.5 - at.z);
            (dz.atan2(dx), (dy / dx.hypot(dz).max(1.0)).clamp(-0.4, 0.4))
        });
        let extra = u64::from(self.rng.below(60));
        let ticks = self.ticks;
        let m = self.mobs.get_mut(&id).unwrap();
        m.heading = Some(heading);
        m.ai.dir_y = dir_y;
        m.wander_until = ticks + 20 + extra;
    }

    /// `continuousHeal`.
    pub(super) fn ghast_heal(&mut self, id: i32) {
        let (hurt, age) = {
            let m = &self.mobs[&id];
            (m.health < m.attributes.health, self.ticks)
        };
        if !hurt {
            return;
        }
        let fast = self.dim.has_weather() && self.world.weather.is_raining();
        if age % if fast { 20 } else { 600 } == 0 {
            self.mob_heal(id, 1.0);
        }
    }

    /// `HappyGhast.mobInteract` and the harness. True when handled.
    pub(in crate::game) fn interact_happy_ghast(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
        held: Option<&'static str>,
    ) -> bool {
        let baby = self.mobs[&target].baby_ticks > 0;
        let at = self.mobs[&target].position;
        if baby {
            if held == Some("minecraft:snowball") {
                self.consume_hand_item(i, hand);
                let m = self.mobs.get_mut(&target).unwrap();
                m.baby_ticks -= m.baby_ticks / 10;
                return true;
            }
            return false;
        }
        let worn = self.mobs[&target].has_equip("body");
        if let Some(item) = held {
            if is_harness(item) && !worn {
                self.consume_hand_item(i, hand);
                self.mobs.get_mut(&target).unwrap().equip("body", item);
                self.world_sound("item.armor.equip_generic", at, 1.0, 1.0);
                return true;
            }
            if item == "minecraft:shears" && worn {
                if let Some(name) = self.mobs[&target].equipment("body").map(str::to_owned)
                    && let Some(id) = items::id(&name)
                {
                    self.spawn_item_raw(at, crate::session::ItemStack::new(id, 1), Velocity::default(), 10);
                    self.trigger_sheared_equipment(i, target, crate::session::ItemStack::new(id, 1));
                }
                let m = self.mobs.get_mut(&target).unwrap();
                if let Some(composter_nbt::Tag::Compound(eq)) = m.common.extra.get("equipment").cloned() {
                    let mut eq = eq;
                    eq.0.remove("body");
                    m.common.extra.insert("equipment", composter_nbt::Tag::Compound(eq));
                }
                self.wear_hand_tool(i, hand);
                return true;
            }
        }
        if worn && !self.players[i].sneaking {
            let rider = self.players[i].entity_id;
            return self.mount_entity(rider, target);
        }
        false
    }
}
