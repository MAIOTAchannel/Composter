//! Zombies breaking wooden doors (`Zombie.setCanBreakDoors`, `BreakDoorGoal`, `DoorInteractGoal`).
//!
//! - A zombie, husk, drowned, zombie villager or zombified piglin can break doors when it was
//!   spawned with `random < difficulty.getSpecialMultiplier() * 0.1`, or is a leader zombie's
//!   reinforcement (`CanBreakDoors` is saved). Only such a mob lets its navigation path through
//!   closed wooden doors.
//! - The goal starts when the mob is pushing against something (`horizontalCollision`), mob griefing is
//!   on, the difficulty is Hard and a wooden door that is closed lies on the first nodes of its path
//!   within 1.5 blocks (or in the cell above its feet).
//! - While it runs a tick has a 1 in 20 chance of the attack sound (level event 1019) and a swing; the
//!   crack overlay advances `breakTime / 240 * 10`. At 240 ticks `EntityBreakDoorEvent` fires and the
//!   door is removed (`removeBlock`), with the break sound (1021) and particles (2001). It stops when
//!   the door opens, the mob is 2 blocks or more from it or the difficulty is not Hard any more.
//!
//! The effective difficulty ignores the chunk's inhabited time (always 0).

use composter_data::{blocks, tags};
use composter_world::{BlockPos, BlockState, Difficulty};

use super::behaviors::is_zombie_kind;
use crate::game::Game;
use crate::game::blocks::ContainerFate;
use crate::session::{ViewUpdate};

const DOOR_BREAK_TIME: i32 = 240;
const BREAK_DOOR_CHANCE: f32 = 0.1;

/// A running `BreakDoorGoal`.
#[derive(Clone, Copy, Debug)]
pub(in crate::game) struct DoorGoal {
    pos: BlockPos,
    break_time: i32,
    last_progress: i32,
}

impl super::species::Ai {
    /// The crack stage a running door goal shows (tests).
    #[cfg(test)]
    pub(in crate::game) fn door_progress(&self) -> Option<i32> {
        self.door.map(|d| d.last_progress)
    }
}

pub(in crate::game) fn is_wooden_door(state: BlockState) -> bool {
    tags::block_has_tag(state, "minecraft:wooden_doors")
}

impl Game {
    /// `DifficultyInstance.getSpecialMultiplier` at a spot with no inhabited time.
    pub(in crate::game) fn special_multiplier(&self) -> f32 {
        let difficulty = match self.world.difficulty {
            Difficulty::Peaceful => return 0.0,
            Difficulty::Easy => 1.0_f32,
            Difficulty::Normal => 2.0,
            Difficulty::Hard => 3.0,
        };
        let hard = self.world.difficulty == Difficulty::Hard;
        let mut scale = 0.75_f32;
        let global = ((self.world.age as f32 - 72_000.0) / 1_440_000.0).clamp(0.0, 1.0) * 0.25;
        scale += global;
        let mut local = 0.0_f32;
        local += 0.0 * if hard { 1.0 } else { 0.75 };
        let moon = super::spawning::moon_brightness(self.world.time_of_day / 24_000);
        local += (moon * 0.25).clamp(0.0, global);
        if self.world.difficulty == Difficulty::Easy {
            local *= 0.5;
        }
        scale += local;
        let effective = difficulty * scale;
        if effective < 2.0 {
            0.0
        } else if effective > 4.0 {
            1.0
        } else {
            (effective - 2.0) / 2.0
        }
    }

    /// `Zombie.finalizeSpawn`: the roll for being able to break doors.
    pub(in crate::game) fn roll_can_break_doors(&mut self, id: i32) {
        let chance = self.special_multiplier() * BREAK_DOOR_CHANCE;
        let roll = self.rng.next_f32() < chance;
        if let Some(m) = self.mobs.get_mut(&id) {
            m.ai.can_break_doors = roll;
        }
    }

    fn valid_door_difficulty(&self, name: &str) -> bool {
        let _ = name;
        self.world.difficulty == Difficulty::Hard
    }

    /// One tick of the door goal of the mob `id`.
    pub(in crate::game) fn tick_break_door(&mut self, id: i32) {
        let Some(m) = self.mobs.get(&id) else { return };
        if !is_zombie_kind(m.name) || (!m.ai.can_break_doors && m.ai.door.is_none()) {
            return;
        }
        match m.ai.door {
            None => self.try_start_break_door(id),
            Some(goal) => self.run_break_door(id, goal),
        }
    }

    fn door_open(&self, pos: BlockPos) -> bool {
        self.state_at(pos)
            .is_none_or(|s| !is_wooden_door(s) || blocks::properties(s).any(|p| p == ("open", "true")))
    }

    /// `DoorInteractGoal.canUse` and `BreakDoorGoal.canUse`, then `start`.
    fn try_start_break_door(&mut self, id: i32) {
        let m = &self.mobs[&id];
        if !m.ai.h_collision
            || !self.rule(composter_world::gamerules::Rule::MobGriefing)
            || !self.valid_door_difficulty(m.name)
        {
            return;
        }
        let Some(path) = m.ai.route.nav.path.as_ref().filter(|p| !p.is_done()) else {
            return;
        };
        let (x, y, z) = (m.position.x, m.position.y, m.position.z);
        let nodes = path.nodes();
        let count = (path.next_index() + 2).min(nodes.len());
        let mut found = None;
        for node in &nodes[..count] {
            let door = BlockPos::new(node.x, node.y + 1, node.z);
            let (dx, dz) = (f64::from(door.x) - x, f64::from(door.z) - z);
            let dy = f64::from(door.y) * 0.0;
            if dx * dx + dy + dz * dz <= 2.25 && self.state_at(door).is_some_and(is_wooden_door) {
                found = Some(door);
                break;
            }
        }
        let door = found.or_else(|| {
            let above = BlockPos::new(x.floor() as i32, y.floor() as i32 + 1, z.floor() as i32);
            self.state_at(above).is_some_and(is_wooden_door).then_some(above)
        });
        let Some(door) = door else { return };
        if self.door_open(door) {
            return;
        }
        self.mobs.get_mut(&id).unwrap().ai.door = Some(DoorGoal {
            pos: door,
            break_time: 0,
            last_progress: -1,
        });
    }

    fn show_door_progress(&mut self, id: i32, pos: BlockPos, stage: Option<u8>) {
        let chunk = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::BlockBreakProgress { breaker: id, pos, stage });
            }
        }
    }

    fn run_break_door(&mut self, id: i32, mut goal: DoorGoal) {
        let m = &self.mobs[&id];
        let (dx, dy, dz) = (
            m.position.x - (f64::from(goal.pos.x) + 0.5),
            m.position.y - (f64::from(goal.pos.y) + 0.5),
            m.position.z - (f64::from(goal.pos.z) + 0.5),
        );
        let near = dx * dx + dy * dy + dz * dz < 4.0;
        let name = m.name;
        let at = m.position;
        if goal.break_time > DOOR_BREAK_TIME
            || self.door_open(goal.pos)
            || !near
            || !self.valid_door_difficulty(name)
        {
            self.show_door_progress(id, goal.pos, None);
            self.mobs.get_mut(&id).unwrap().ai.door = None;
            return;
        }
        if self.rng.below(20) == 0 {
            let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0;
            self.world_sound("entity.zombie.attack_wooden_door", at, 2.0, pitch);
        }
        goal.break_time += 1;
        let progress = (goal.break_time as f32 / DOOR_BREAK_TIME as f32 * 10.0) as i32;
        if progress != goal.last_progress {
            self.show_door_progress(id, goal.pos, u8::try_from(progress).ok());
            goal.last_progress = progress;
        }
        if goal.break_time == DOOR_BREAK_TIME {
            let door = self.state_at(goal.pos);
            if self.listening()
                && self.occur(
                    "entity_break_door",
                    Vec::new(),
                    &mut vec![
                        f64::from(id),
                        f64::from(goal.pos.x),
                        f64::from(goal.pos.y),
                        f64::from(goal.pos.z),
                    ],
                )
            {
                goal.break_time = 0;
                self.mobs.get_mut(&id).unwrap().ai.door = Some(goal);
                return;
            }
            self.apply_block_changes(&[(goal.pos, BlockState::AIR)], ContainerFate::Discard);
            let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0;
            self.world_sound("entity.zombie.break_wooden_door", at, 2.0, pitch);
            if let Some(state) = door {
                let chunk = goal.pos.chunk();
                for p in &mut self.players {
                    if p.sent_chunks.contains(&chunk) {
                        p.send(ViewUpdate::BlockBreakEffect { pos: goal.pos, state });
                    }
                }
            }
        }
        self.mobs.get_mut(&id).unwrap().ai.door = Some(goal);
    }

    /// `Mob.aiStep` general `canPickUpLoot` gated by `GameRules.MOB_GRIEFING`.
    /// Species with dedicated pickup pipelines (dolphin, fox, allay, piglin, villager, panda)
    /// handle their own loot pickup and are skipped here.
    #[cfg(test)]
    pub(in crate::game) fn tick_mob_pick_up_loot(&mut self, id: i32) {
        if !self.rule(composter_world::gamerules::Rule::MobGriefing) {
            return;
        }
        let Some(mob) = self.mobs.get(&id).filter(|m| m.alive() && m.can_pick_up_loot) else {
            return;
        };
        if matches!(
            mob.name(),
            "minecraft:dolphin"
                | "minecraft:fox"
                | "minecraft:allay"
                | "minecraft:piglin"
                | "minecraft:villager"
                | "minecraft:panda"
        ) {
            return;
        }
        if mob.equipment("mainhand").is_some() {
            return;
        }
        let reach = mob.bbox().inflate(1.0, 0.0, 1.0);
        let found = self
            .items
            .values()
            .filter(|it| it.pickup_delay == 0 && reach.intersects(&it.bbox()))
            .map(|it| it.id)
            .min();
        let Some(iid) = found else {
            return;
        };
        let Some(item) = self.items.remove(&iid) else {
            return;
        };
        for p in &mut self.players {
            if p.visible.contains(&iid) {
                p.send(ViewUpdate::ItemPickup {
                    item: iid,
                    collector: id,
                    count: item.stack.count,
                });
            }
        }
        if let Some(mob) = self.mobs.get_mut(&id) {
            mob.set_equipment_stack("mainhand", Some(&item.stack));
        }
    }
}

#[cfg(test)]
mod mob_griefing_tests {
    use composter_data::{entities, items};
    use composter_world::gamerules::{Rule, RuleValue};

    use crate::game::Game;
    use crate::game::tests::{Client, fresh_uuid, game, join_as, settle};
    use crate::session::{ClientAction, GameMode, ItemStack, Position, Velocity};

    fn setup() -> (Game, Client) {
        let mut g = game(4, 4);
        let client = join_as(&mut g, "bob", fresh_uuid(), 2);
        settle(&mut g);
        client.send(ClientAction::Loaded);
        for _ in 0..4 {
            g.tick();
        }
        g.players[0].game_mode = GameMode::Spectator;
        (g, client)
    }

    #[test]
    fn general_mob_can_pick_up_loot_respects_mob_griefing() {
        let sword = items::id("minecraft:iron_sword").unwrap();
        let zombie_kind = entities::id("minecraft:zombie").unwrap();
        for allow in [false, true] {
            let (mut g, _c) = setup();
            g.set_game_rule(Rule::MobGriefing, RuleValue::Bool(allow));
            let pos = Position { x: 6.5, y: -60.0, z: 6.5 };
            let id = g.spawn_mob(zombie_kind, pos).expect("zombie");
            g.mobs.get_mut(&id).unwrap().can_pick_up_loot = true;
            g.spawn_item_raw(pos, ItemStack::new(sword, 1), Velocity::default(), 0);
            g.tick_mob_pick_up_loot(id);
            assert_eq!(
                g.mobs[&id].equipment("mainhand").is_some(),
                allow,
                "mob_griefing={allow}"
            );
            assert_eq!(g.items.is_empty(), allow, "mob_griefing={allow}");
        }
    }

    #[test]
    fn piglin_and_allay_pickup_respect_mob_griefing() {
        let gold = items::id("minecraft:gold_ingot").unwrap();
        let apple = items::id("minecraft:apple").unwrap();
        let piglin_kind = entities::id("minecraft:piglin").unwrap();
        let allay_kind = entities::id("minecraft:allay").unwrap();
        for allow in [false, true] {
            let (mut g, _c) = setup();
            g.set_game_rule(Rule::MobGriefing, RuleValue::Bool(allow));
            let pos = Position { x: 8.5, y: -60.0, z: 8.5 };
            let piglin = g.spawn_mob(piglin_kind, pos).expect("piglin");
            g.spawn_item_raw(pos, ItemStack::new(gold, 1), Velocity::default(), 0);
            g.tick_mobs();
            assert_eq!(g.mobs[&piglin].beh.admiring > 0, allow, "piglin mob_griefing={allow}");

            let pos2 = Position { x: 10.5, y: -59.0, z: 10.5 };
            let allay = g.spawn_mob(allay_kind, pos2).expect("allay");
            g.mobs.get_mut(&allay).unwrap().beh.allay.held = Some(ItemStack::new(apple, 1));
            g.spawn_item_raw(pos2, ItemStack::new(apple, 1), Velocity::default(), 0);
            g.tick_mobs();
            assert_eq!(
                g.mobs[&allay].beh.allay.stored.is_some(),
                allow,
                "allay mob_griefing={allow}"
            );
        }
    }
}
