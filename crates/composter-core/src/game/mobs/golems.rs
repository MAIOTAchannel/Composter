//! Iron golem and the way both golems are built.
//!
//! - **Iron golem** (`IronGolem`): attacks every hostile mob within 16 blocks (not creepers) and
//!   attacks players only while it is angry (after a hit). A hit deals `7.5 + random(15)` and
//!   throws the victim 0.4 upwards. It leaves `PlayerCreated` in its save data.
//! - **Building** (`CarvedPumpkinBlock.trySpawnGolem`): placing a carved pumpkin or jack o'lantern
//!   on a vertical pair of snow blocks makes a snow golem; on the top of a T of four iron
//!   blocks (a column of three with an arm on each side of the middle one, along either
//!   horizontal axis; every other cell of the 3 x 3 pattern air) it makes a player-created iron
//!   golem. The blocks are removed and the golem appears on the lowest one.

use composter_data::{blocks, entities};
use composter_world::{BlockPos, BlockState};

use super::species::{Walk, dist2};
use crate::game::Game;
use crate::game::blocks::ContainerFate;
use crate::session::{Position, Velocity, ViewUpdate};

const REACH: f64 = 2.8;

fn is_pumpkin(state: BlockState) -> bool {
    matches!(
        blocks::name(state),
        Some("minecraft:carved_pumpkin" | "minecraft:jack_o_lantern")
    )
}

impl Game {
    fn block_is(&self, pos: BlockPos, name: &str) -> bool {
        self.state_at(pos).and_then(blocks::name) == Some(name)
    }

    fn cell_is_air(&self, pos: BlockPos) -> bool {
        self.state_at(pos).is_some_and(|s| s.is_air())
    }

    /// A pumpkin was placed at `pos`: builds the golem it completes, if any. True if one was.
    pub(in crate::game) fn try_build_golem(&mut self, pos: BlockPos) -> bool {
        if !self.state_at(pos).is_some_and(is_pumpkin) {
            return false;
        }
        let at = |dx: i32, dy: i32, dz: i32| BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz);
        // Snow golem: two snow blocks below.
        if self.block_is(at(0, -1, 0), "minecraft:snow_block")
            && self.block_is(at(0, -2, 0), "minecraft:snow_block")
        {
            return self.spawn_golem(
                "minecraft:snow_golem",
                &[at(0, 0, 0), at(0, -1, 0), at(0, -2, 0)],
                at(0, -2, 0),
                false,
            );
        }
        if self.try_build_copper_golem(pos) {
            return true;
        }
        // Iron golem: arms along x or along z.
        for (ax, az) in [(1, 0), (0, 1)] {
            let iron = |p: BlockPos| self.block_is(p, "minecraft:iron_block");
            let body = [at(0, -1, 0), at(0, -2, 0)];
            let arms = [at(ax, -1, az), at(-ax, -1, -az)];
            let air = [at(ax, 0, az), at(-ax, 0, -az), at(ax, -2, az), at(-ax, -2, -az)];
            if body.iter().chain(&arms).all(|p| iron(*p)) && air.iter().all(|p| self.cell_is_air(*p))
            {
                let cleared = [at(0, 0, 0), body[0], body[1], arms[0], arms[1]];
                return self.spawn_golem("minecraft:iron_golem", &cleared, at(0, -2, 0), true);
            }
        }
        false
    }

    fn spawn_golem(
        &mut self,
        name: &str,
        cleared: &[BlockPos],
        base: BlockPos,
        player_created: bool,
    ) -> bool {
        let Some(kind) = entities::id(name) else {
            return false;
        };
        let air = blocks::default_state("minecraft:air").expect("air");
        let changes: Vec<_> = cleared.iter().map(|p| (*p, air)).collect();
        let position = Position {
            x: f64::from(base.x) + 0.5,
            y: f64::from(base.y) + 0.05,
            z: f64::from(base.z) + 0.5,
        };
        let Some(id) = self.spawn_mob(kind, position) else {
            return false;
        };
        self.apply_block_changes(&changes, ContainerFate::Drop);
        let m = self.mobs.get_mut(&id).unwrap();
        m.beh.player_created = player_created;
        m.persistence_required = true;
        if let Some(facts) = self.mob_facts(id) {
            // `CriteriaTriggers.SUMMONED_ENTITY` for the players within 5 blocks of the base.
            let near: Vec<usize> = (0..self.players.len())
                .filter(|&n| {
                    let p = &self.players[n];
                    let (dx, dy, dz) = (
                        p.position.x - position.x,
                        p.position.y - position.y,
                        p.position.z - position.z,
                    );
                    p.dim == self.dim && dx * dx + dy * dy + dz * dz < 25.0
                })
                .collect();
            for n in near {
                self.fire_trigger(
                    n,
                    "summoned_entity",
                    &crate::game::triggers::Ctx {
                        entities: vec![("entity", facts.clone())],
                        ..Default::default()
                    },
                );
            }
        }
        true
    }

    pub(super) fn tick_iron_golem(&mut self, id: i32) {
        self.update_anger(id, false);
        let angry = self.is_angry(id);
        let position = self.mobs[&id].position;
        // `HurtByTargetGoal` (target priority 2) comes before the nearest hostile mob (`NearestAttackableTargetGoal<Mob>`).
        let foe = self
            .golem_revenge(id)
            .map(|f| (f, dist2(position, f.position)))
            .or_else(|| {
                self.nearby_mobs(id, 16.0, |m| m.is_monster() && m.name != "minecraft:creeper")
                    .into_iter()
                    .next()
            });
        let player = if angry {
            self.nearest_player(position, 16.0, |g, p| {
                g.angry_at_player(id, g.players[p.index].profile.uuid)
            })
        } else {
            None
        };
        // The nearer of the two.
        let use_player = match (&foe, &player) {
            (Some((_, dm)), Some((_, dp))) => dp < dm,
            (None, Some(_)) => true,
            _ => false,
        };
        let ready = self.ticks >= self.mobs[&id].next_attack_at;
        let attack = self.mobs[&id].attributes.damage;
        let damage = if ready && attack >= 1.0 {
            attack / 2.0 + self.rng.below(attack as u32) as f32
        } else {
            attack
        };
        if use_player {
            let (p, _) = player.unwrap();
            let hit = self.chase_and_bite_player_with(id, p, damage);
            if hit {
                // `doHurtTarget`: it throws the victim up.
                self.players[p.index].send(ViewUpdate::Velocity(Velocity {
                    x: 0.0,
                    y: 0.4,
                    z: 0.0,
                }));
            }
            return;
        }
        let foe_mob = foe.map(|(f, _)| f);
        if self.chase_and_bite_mob(id, foe_mob, REACH, 20, damage)
            && let Some(f) = foe_mob
            && let Some(victim) = self.mobs.get_mut(&f.id)
        {
            victim.velocity.y += 0.4;
        }
    }

    /// Melee on a player with an explicit damage; true if it landed.
    fn chase_and_bite_player_with(&mut self, id: i32, p: super::species::Prey, damage: f32) -> bool {
        let position = self.mobs[&id].position;
        let d = super::species::dist2(position, p.position);
        let heading = if d > (REACH * 0.8).powi(2) {
            Some(self.steer_heading(id, p.position, 1.0, true).0)
        } else {
            None
        };
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.55;
        self.walk(
            id,
            Walk {
                heading,
                speed,
                swim_to: None,
                climber: false,
                hop: false,
            },
        );
        let m = &self.mobs[&id];
        if d >= REACH * REACH || self.ticks < m.next_attack_at {
            return false;
        }
        let (attacker, from) = (m.uuid, m.position);
        self.mobs.get_mut(&id).unwrap().next_attack_at = self.ticks + 20;
        self.damage_player_from(
            p.index,
            crate::extension::DamageCause::Attack { attacker },
            damage,
            Some(from),
            false,
        )
    }
}
