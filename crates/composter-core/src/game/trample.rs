//! Landing on farmland and turtle eggs (`FarmlandBlock.fallOn`, `TurtleEggBlock.fallOn`).
//!
//! A player who lands on farmland turns it to dirt with the chance `fall distance - 0.5` (the
//! player's box is bigger than 0.512 blocks cubed whatever the pose), and is lifted onto the
//! dirt. A landing on a turtle egg breaks one egg one time in three. Mobs trample only with
//! `mob_griefing`, using the distance accumulated by mob movement before fall damage.

use composter_data::blocks;
use composter_world::{BlockPos, BlockState};

use super::Game;
use super::blocks::ContainerFate;
use super::fluids::{property, with_property};
use super::sculk::{GameEvent, Source, sensors::block_centre};

impl Game {
    /// `Block.fallOn` of the block player `i` landed on after falling `fall_distance`.
    pub(super) fn land_on_block(&mut self, i: usize, fall_distance: f64) {
        let pos = self.player_pos_below(i);
        if self.players[i].game_mode == crate::session::GameMode::Spectator || self.protected_spawn(i, pos) {
            return;
        }
        let Some(state) = self.block_at(pos) else {
            return;
        };
        match blocks::name(state) {
            Some("minecraft:farmland") => {
                if f64::from(self.rng.next_f32()) < fall_distance - 0.5 {
                    self.turn_farmland_to_dirt(Some(i), pos, state);
                }
            }
            Some("minecraft:turtle_egg") if self.rng.below(3) == 0 => {
                self.decrease_turtle_eggs(pos, state);
            }
            _ => {}
        }
    }

    /// These are fallOn calls, not the separate TurtleEggBlock.stepOn roll.
    pub(super) fn mob_trample_on_landing(&mut self, id: i32, distance: f64) {
        if !self.rule(composter_world::gamerules::Rule::MobGriefing) {
            return;
        }
        let Some(mob) = self.mobs.get(&id).filter(|mob| mob.alive()) else {
            return;
        };
        let at = mob.position;
        let body = mob.bbox();
        let pos = self.supporting_block(body, [0.0; 3], false, None).unwrap_or_else(|| {
            BlockPos::new(at.x.floor() as i32, (at.y - 0.2).floor() as i32, at.z.floor() as i32)
        });
        let Some(state) = self.block_at(pos) else {
            return;
        };
        let uuid = mob.uuid;
        let (next, eggs) = match blocks::name(state) {
            Some("minecraft:farmland") => {
                let width = (body.max[0] - body.min[0]) as f32;
                let height = (body.max[1] - body.min[1]) as f32;
                if f64::from(self.rng.next_f32()) >= distance - 0.5 || width * width * height <= 0.512 {
                    return;
                }
                let Some(dirt) = blocks::default_state("minecraft:dirt") else {
                    return;
                };
                (dirt, false)
            }
            Some("minecraft:turtle_egg") => {
                // Zombie subclasses can step on eggs but not break them on landing.
                if matches!(mob.name(), "minecraft:turtle" | "minecraft:bat" | "minecraft:zombie"
                    | "minecraft:husk" | "minecraft:drowned" | "minecraft:zombie_villager"
                    | "minecraft:zombified_piglin") || self.rng.below(3) != 0
                {
                    return;
                }
                (egg_after_break(state), true)
            }
            _ => return,
        };
        if !self.entity_change_block_allowed(id, pos, next) || self.block_at(pos) != Some(state)
            || !self.mobs.get(&id).is_some_and(|mob| mob.alive() && mob.uuid == uuid)
        {
            return;
        }
        if eggs {
            self.decrease_turtle_eggs(pos, state);
        } else {
            self.farmland_to_dirt(Source::entity(uuid), pos, next);
        }
    }

    /// FarmlandBlock.turnToBaseBlock: dirt, and the entities on it pushed up.
    pub(super) fn turn_farmland_to_dirt(&mut self, player: Option<usize>, pos: BlockPos, state: BlockState) {
        if self.block_at(pos) != Some(state) {
            return;
        }
        let Some(dirt) = blocks::default_state("minecraft:dirt") else {
            return;
        };
        let source = player.map_or_else(Source::none, |i| Source::entity(self.players[i].profile.uuid));
        self.farmland_to_dirt(source, pos, dirt);
    }

    fn farmland_to_dirt(&mut self, source: Source, pos: BlockPos, dirt: BlockState) {
        self.apply_block_changes(&[(pos, dirt)], ContainerFate::Drop);
        self.game_event(GameEvent::BlockChange, block_centre(pos), source);
        // pushEntitiesUp: a mob's centre can be beyond the edge of its support.
        let x = f64::from(pos.x);
        let z = f64::from(pos.z);
        let top = f64::from(pos.y) + 1.0;
        let raised = super::phys::Bx { min: [x, top - 0.0625, z], max: [x + 1.0, top, z + 1.0] };
        for mob in self.mobs.values_mut() {
            if mob.position.y >= top - 0.0625 && mob.bbox().intersects(&raised) {
                mob.position.y = top;
            }
        }
        for i in 0..self.players.len() {
            let at = self.players[i].position;
            if at.x.floor() as i32 == pos.x && at.z.floor() as i32 == pos.z && at.y >= f64::from(pos.y) && at.y < top {
                let rotation = self.players[i].rotation;
                self.teleport_player(i, composter_world::Position { x: at.x, y: top, z: at.z }, rotation);
            }
        }
    }

    /// Stepping, unlike landing, has a 1/100 chance each eligible tick.
    pub(super) fn step_on_turtle_eggs(&mut self, pos: BlockPos, state: BlockState) {
        if self.rng.below(100) == 0 {
            self.decrease_turtle_eggs(pos, state);
        }
    }

    /// `TurtleEggBlock.decreaseEggs`: one egg less, and none left breaks the block
    /// (`destroyBlock(pos, false)`, no drops). Both show the break particles (level event 2001).
    fn decrease_turtle_eggs(&mut self, pos: BlockPos, state: BlockState) {
        let sound_pitch = 0.9 + self.rng.next_f32() * 0.2;
        self.block_sound(pos, "block.turtle_egg.break", 0.7, sound_pitch, None);
        let next = egg_after_break(state);
        let chunk = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(crate::session::ViewUpdate::BlockBreakEffect { pos, state });
            }
        }
        self.apply_block_changes(&[(pos, next)], ContainerFate::Discard);
        if !next.is_air() {
            self.game_event(GameEvent::BlockDestroy, block_centre(pos), Source::none());
        }
    }
}

fn egg_after_break(state: BlockState) -> BlockState {
    let eggs: u8 = property(state, "eggs").and_then(|v| v.parse().ok()).unwrap_or(1);
    if eggs <= 1 {
        BlockState::AIR
    } else {
        with_property(state, "eggs", &(eggs - 1).to_string()).unwrap_or(state)
    }
}
