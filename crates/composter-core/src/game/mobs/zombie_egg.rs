//! Priority four of the Java 26.3 zombie family: choose an uncovered
//! turtle egg, walk to its top, then stomp an egg at the feet. Selection
//! and contact are distinct (a neighbouring egg can be removed first).
use super::species::{Walk, floor_pos};
use crate::game::Game;
use crate::session::{Position, ViewUpdate};
use composter_data::blocks;
use composter_world::{BlockPos, BlockState, ChunkPos, gamerules::Rule};

#[derive(Default)]
pub(super) struct Goal {
    delay: u32,
    check_at: u64,
    target: Option<BlockPos>,
    contacts: u32,
    travel_ticks: i32,
    max_stay: i32,
}

fn egg(s: BlockState) -> bool {
    blocks::name(s) == Some("minecraft:turtle_egg")
}

fn offsets(radius: i32) -> impl Iterator<Item = i32> {
    std::iter::once(0).chain((1..=radius).flat_map(|i| [i, -i]))
}

impl Game {
    fn exposed_egg(&self, p: BlockPos) -> bool {
        self.state_at(p).is_some_and(egg)
            && [1, 2].into_iter().all(|dy| {
                self.state_at(BlockPos::new(p.x, p.y + dy, p.z))
                    .is_some_and(|s| s.is_air())
            })
    }

    /// Skip the entire ring walk in the ordinary case. At most 16 loaded
    /// columns and two of their palettes are inspected. A stale palette
    /// entry can only cause a redundant walk, never a false positive.
    fn eggs_in_view(&self, feet: BlockPos) -> bool {
        for x in ((feet.x - 23) >> 4)..=((feet.x + 23) >> 4) {
            for z in ((feet.z - 23) >> 4)..=((feet.z + 23) >> 4) {
                let Some(c) = self.chunks.get(ChunkPos { x, z }) else {
                    continue;
                };
                let y = feet.y - c.min_y();
                for index in ((y - 4) >> 4)..=((y + 2) >> 4) {
                    if c.sections
                        .get(index as usize)
                        .is_some_and(|section| section.blocks.palette().iter().copied().any(egg))
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn nearest_exposed_egg(&self, feet: BlockPos) -> Option<BlockPos> {
        if !(-30_000_000..=30_000_000).contains(&feet.x)
            || !(-30_000_000..=30_000_000).contains(&feet.z)
            || !(-30_000_000..=30_000_000).contains(&feet.y)
            || !self.eggs_in_view(feet)
        {
            return None;
        }
        for dy in offsets(3) {
            for ring in 0..24 {
                for dx in offsets(ring) {
                    for dz in offsets(ring).filter(|z| dx.abs() == ring || z.abs() == ring) {
                        let p = BlockPos::new(feet.x + dx, feet.y - 1 + dy, feet.z + dz);
                        if self.exposed_egg(p) {
                            return Some(p);
                        }
                    }
                }
            }
        }
        None
    }

    /// Like ServerLevel.sendParticles, deliver only to nearby players.
    fn egg_particles(
        &mut self,
        name: &str,
        position: Position,
        delta: [f32; 3],
        count: i32,
        options: Vec<u8>,
    ) {
        let Some(particle) = composter_data::particles::find(name) else {
            return;
        };
        for p in &mut self.players {
            if !p.here || p.closing || p.dim != self.dim {
                continue;
            }
            let dx = p.position.x.floor() + 0.5 - position.x;
            let dy = p.position.y.floor() + 0.5 - position.y;
            let dz = p.position.z.floor() + 0.5 - position.z;
            if dx * dx + dy * dy + dz * dz < 32.0 * 32.0 {
                p.send(ViewUpdate::Particle {
                    id: particle.id,
                    name: particle.name,
                    position,
                    delta,
                    speed: 0.15,
                    count,
                    force: false,
                    options: options.clone(),
                });
            }
        }
    }

    fn egg_contact(&mut self, id: i32, feet: BlockPos, selected: BlockPos, contacts: u32) -> bool {
        let Some(hit) = [
            (0, 0, 0),
            (0, -1, 0),
            (-1, 0, 0),
            (1, 0, 0),
            (0, 0, -1),
            (0, 0, 1),
            (0, -2, 0),
        ]
        .into_iter()
        .map(|(x, y, z)| BlockPos::new(feet.x + x, feet.y + y, feet.z + z))
        .find(|&p| self.state_at(p).is_some_and(egg)) else {
            return false;
        };
        if contacts > 0 {
            let mut data = composter_nbt::Compound::default();
            data.insert("item", composter_nbt::Tag::String("minecraft:egg".into()));
            if let Ok(options) = crate::game::commands::particle_opts::encode("item", Some(&data)) {
                let delta =
                    self.mob_rng(id, |r| std::array::from_fn(|_| (r.next_f32() - 0.5) * 0.08));
                let position = Position {
                    x: hit.x as f64 + 0.5,
                    y: hit.y as f64 + 0.7,
                    z: hit.z as f64 + 0.5,
                };
                self.egg_particles("item", position, delta, 3, options);
            }
        }
        self.mobs.get_mut(&id).unwrap().velocity.y = if contacts.is_multiple_of(2) {
            -0.3
        } else {
            0.3
        };
        if contacts.is_multiple_of(6) {
            let pitch = self.mob_rng(id, |rng| 0.9 + rng.next_f32() * 0.2);
            self.world_sound(
                "minecraft:entity.zombie.destroy_egg",
                Position {
                    x: selected.x as f64 + 0.5,
                    y: selected.y as f64 + 0.5,
                    z: selected.z as f64 + 0.5,
                },
                0.5,
                pitch,
            );
        }
        let Some(state) = self.state_at(hit) else {
            return false;
        };
        if contacts > 60
            && self.entity_change_block_allowed(id, hit, BlockState::AIR)
            && self.state_at(hit) == Some(state)
            && self.mobs.get(&id).is_some_and(|m| m.alive())
        {
            // Remove the entire clutch, not one egg as for an accidental step.
            self.apply_block_changes(
                &[(hit, BlockState::AIR)],
                crate::game::blocks::ContainerFate::Drop,
            );
            let at = Position {
                x: hit.x as f64 + 0.5,
                y: hit.y as f64,
                z: hit.z as f64 + 0.5,
            };
            let pitch = 0.9 + self.rng.next_f32() * 0.2;
            for _ in 0..20 {
                let delta =
                    std::array::from_fn(|_| (super::breeze::gaussian(&mut self.rng) * 0.02) as f32);
                self.egg_particles("poof", at, delta, 1, Vec::new());
            }
            self.world_sound("minecraft:entity.turtle.egg_break", at, 0.7, pitch);
        }
        true
    }

    /// Rule gate is on start, not continuation. Count selector passes
    /// for the search cooldown but real ticks for the running goal.
    fn advance_egg_goal(&mut self, id: i32, busy: bool, goal: &mut Goal) -> Option<Position> {
        let at = self.mobs[&id].position;
        let feet = floor_pos(at, 0.0);
        if let Some(p) = goal.target
            && (busy
                || goal.travel_ticks > 1200
                || goal.travel_ticks < -goal.max_stay
                || !self.exposed_egg(p))
        {
            goal.target = None;
            self.mobs.get_mut(&id).unwrap().ai.fall_distance = 1.0;
            return None;
        }
        if goal.target.is_none() {
            if busy || self.ticks < goal.check_at || !self.rule(Rule::MobGriefing) {
                return None;
            }
            goal.check_at = self.ticks + 2;
            if goal.delay > 0 {
                goal.delay -= 1;
                return None;
            }
            let Some(p) = self.nearest_exposed_egg(feet) else {
                goal.delay = self.mob_rng(id, |r| (200 + r.below(200)).div_ceil(2));
                return None;
            };
            goal.target = Some(p);
            goal.delay = 10;
            goal.contacts = 0;
            goal.travel_ticks = 0;
            goal.max_stay = self.mob_rng(id, |r| {
                let cap = 1200 + r.below(1200);
                1200 + r.below(cap) as i32
            });
        }
        let p = goal.target?;
        let destination = Position {
            x: p.x as f64 + 0.5,
            y: p.y as f64 + 1.0,
            z: p.z as f64 + 0.5,
        };
        if (at.x - destination.x).powi(2)
            + (at.y - destination.y - 0.5).powi(2)
            + (at.z - destination.z).powi(2)
            < 1.14 * 1.14
        {
            goal.travel_ticks -= 1;
            if self.egg_contact(id, feet, p, goal.contacts) {
                goal.contacts += 1;
                None
            } else {
                // Even in the accepted radius navigation continues until
                // the feet can actually reach the selected cell.
                Some(destination)
            }
        } else {
            goal.travel_ticks += 1;
            Some(destination)
        }
    }

    pub(super) fn zombie_egg_goal(&mut self, id: i32, busy: bool) -> bool {
        let m = &self.mobs[&id];
        let busy = busy || m.ai.door.is_some();
        if m.ai.egg_goal.is_none() && (busy || !self.rule(Rule::MobGriefing)) {
            return false;
        }
        let mut goal = self
            .mobs
            .get_mut(&id)
            .unwrap()
            .ai
            .egg_goal
            .take()
            .unwrap_or_default();
        let destination = self.advance_egg_goal(id, busy, &mut goal);
        let Some(m) = self.mobs.get_mut(&id) else {
            return true;
        };
        let active = goal.target.is_some();
        m.ai.egg_goal = Some(goal);
        if !active {
            return false;
        }
        let speed = f64::from(m.attributes.speed);
        let heading = destination.map(|at| {
            let (heading, jump) = self.steer_heading_to(id, at, 1.0, 0, false);
            self.mobs.get_mut(&id).unwrap().ai.route.jump = jump;
            heading
        });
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
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::tests::{game, loaded, set_mode};
    use crate::session::GameMode;

    fn at(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(8 + x, -44 + y, 8 + z)
    }

    #[test]
    fn zombie_egg_matches_fixed_feet_goal_26_3() {
        let mut g = game(2, 4);
        let _c = loaded(&mut g, "watch", 3);
        let stone = blocks::default_state("minecraft:stone").unwrap();
        let normal = blocks::default_state("minecraft:turtle_egg").unwrap();
        for (name, dx, dy, offset) in [
            ("at", 0, 0, 0.),
            ("baby", 0, 0, 0.),
            ("four", 0, 0, 0.),
            ("disabled", 0, 0, 0.),
            ("toggle", 0, 0, 0.),
            ("first", 0, 0, 0.),
            ("second", 0, 0, 0.),
            ("third", 0, 0, 0.),
            ("remove", 0, 0, 0.),
            ("late_cover", 0, 0, 0.),
            ("d1", 1, 0, 0.),
            ("d2", 2, 0, 0.),
            ("near", 1, 1, -0.01),
            ("far", 1, 1, -0.02),
            ("h23", 23, 0, 0.),
            ("h24", 24, 0, 0.),
            ("up2", 0, 2, 0.),
            ("up3", 0, 3, 0.),
            ("up4", 0, 4, 0.),
            ("down1", 0, -1, 0.),
            ("down2", 0, -2, 0.),
            ("down3", 0, -3, 0.),
            ("down4", 0, -4, 0.),
            ("down5", 0, -5, 0.),
            ("order", 0, 0, 0.),
            ("layers", 0, 0, 0.),
        ] {
            let pos = at(dx, dy, 0);
            let cells = match name {
                "order" => vec![at(-1, 0, 0), at(1, 0, 0), at(0, 0, 1), at(0, 0, -1)],
                "layers" => vec![at(0, -1, 0), at(5, -1, 0), at(1, 0, 0)],
                _ => vec![pos],
            };
            for &p in &cells {
                g.set_block(
                    p,
                    if name == "four" {
                        blocks::state_from_properties(
                            "minecraft:turtle_egg",
                            &[("eggs", "4"), ("hatch", "0")],
                        )
                        .unwrap()
                    } else {
                        normal
                    },
                );
            }
            let cover = match name {
                "first" => 1,
                "second" => 2,
                "third" => 3,
                _ => 0,
            };
            if cover > 0 {
                g.set_block(at(dx, dy + cover, 0), stone);
            }
            g.world
                .rules
                .set_flag(Rule::MobGriefing, name != "disabled");
            let id = g
                .spawn_mob(
                    composter_data::entities::id("minecraft:zombie").unwrap(),
                    Position {
                        x: 8.5 + offset,
                        y: if offset == 0.0 { -43.0 } else { -42.01 },
                        z: 8.5,
                    },
                )
                .unwrap();
            if name == "baby" {
                g.mobs.get_mut(&id).unwrap().baby_ticks = 100;
            }
            let mut goal = Goal::default();
            let mut selected = None;
            let mut ticks = 0;
            let mut vel = String::new();
            for i in 1..=62 {
                if i == 3 {
                    match name {
                        "toggle" => {
                            g.world.rules.set_flag(Rule::MobGriefing, false);
                        }
                        "remove" => {
                            g.set_block(pos, BlockState::AIR);
                        }
                        "late_cover" => {
                            g.set_block(at(0, 2, 0), stone);
                        }
                        _ => {}
                    }
                }
                g.mobs.get_mut(&id).unwrap().velocity.y = 0.0;
                g.advance_egg_goal(id, false, &mut goal);
                if i == 1 {
                    selected = goal.target;
                }
                if goal.target.is_none() {
                    break;
                }
                ticks = i;
                if i <= 4 || i >= 61 {
                    vel += &format!("{},", (g.mobs[&id].velocity.y * 10.).round() as i32);
                }
                if i == 61 && name == "four" {
                    assert!(g.state_at(pos).is_some_and(egg));
                }
                g.ticks += 1;
            }
            let eggs = cells
                .iter()
                .filter(|&&p| g.state_at(p).is_some_and(egg))
                .count();
            let picked = selected.map_or_else(
                || "-".to_owned(),
                |p| format!("{},{},{}", p.x - 8, p.y + 44, p.z - 8),
            );
            let delay = if (100..=200).contains(&goal.delay) {
                "search".to_owned()
            } else {
                goal.delay.to_string()
            };
            eprintln!("eggs\t{name}\t{picked}\t{delay}\t{ticks}\t{vel}\t{eggs}");
            let absent = matches!(
                name,
                "disabled" | "first" | "second" | "h24" | "up4" | "down4" | "down5"
            );
            assert_eq!(
                selected,
                match name {
                    "order" => Some(at(0, 0, 1)),
                    "layers" => Some(at(1, 0, 0)),
                    _ => (!absent).then_some(pos),
                },
                "{name}"
            );
            assert_eq!(
                delay,
                if name == "disabled" {
                    "0"
                } else if absent {
                    "search"
                } else {
                    "10"
                }
            );
            assert_eq!(
                ticks,
                if absent {
                    0
                } else if matches!(name, "remove" | "late_cover") {
                    2
                } else {
                    62
                }
            );
            let clear = matches!(
                name,
                "at" | "baby" | "four" | "toggle" | "third" | "near" | "down1" | "layers"
            );
            assert_eq!(
                eggs,
                cells.len() - usize::from(clear || name == "remove"),
                "{name}"
            );
            if clear {
                assert_eq!(vel, "-3,3,-3,3,-3,3,");
            }
            for p in cells {
                g.set_block(p, BlockState::AIR);
            }
            for j in 1..=3 {
                g.set_block(at(dx, dy + j, 0), BlockState::AIR);
            }
            g.mobs.remove(&id);
        }
    }

    #[test]
    fn zombie_egg_enters_through_live_movement_for_each_zombie_kind() {
        for species in [
            "zombie",
            "husk",
            "zombie_villager",
            "zombified_piglin",
            "drowned",
        ] {
            let mut g = game(2, 3);
            let mut c = loaded(&mut g, "observer", 2);
            g.players[0].position = Position {
                x: 4.5,
                y: -60.,
                z: 6.5,
            };
            set_mode(&mut g, &c, GameMode::Creative);
            g.world.time_of_day = 16_000;
            let egg_pos = BlockPos::new(12, -60, 8);
            let eggs = blocks::state_from_properties(
                "minecraft:turtle_egg",
                &[("eggs", "4"), ("hatch", "0")],
            )
            .unwrap();
            g.set_block(egg_pos, eggs);
            let id = g
                .spawn_mob(
                    composter_data::entities::id(&format!("minecraft:{species}")).unwrap(),
                    Position {
                        x: 8.5,
                        y: -60.,
                        z: 8.5,
                    },
                )
                .unwrap();
            g.mobs.get_mut(&id).unwrap().on_ground = true;
            for _ in 0..220 {
                g.ticks += 1;
                g.tick_mobs();
                if g.state_at(egg_pos) != Some(eggs) {
                    break;
                }
            }
            assert_eq!(
                g.state_at(egg_pos),
                Some(BlockState::AIR),
                "{species} {:?} at {:?}",
                g.mobs[&id].ai.egg_goal.as_ref().map(|goal| (
                    goal.target,
                    goal.contacts,
                    goal.travel_ticks
                )),
                g.mobs[&id].position
            );
            assert!(g.items.is_empty());
            let updates = c.drain();
            let count = updates
                .iter()
                .filter(|u| {
                    matches!(
                        u,
                        ViewUpdate::Particle {
                            name: "poof",
                            count: 1,
                            force: false,
                            ..
                        }
                    )
                })
                .count();
            assert_eq!(count, 20, "{species}");
            let crumbs=updates.iter().filter(|u|matches!(u, ViewUpdate::Particle{name:"item",count:3,force:false,options,..} if !options.is_empty())).count();
            assert_eq!(crumbs, 61, "{species}");
        }
    }

    #[test]
    fn zombie_egg_preemption_and_veto_prevent_unowned_changes() {
        use crate::extension::{CoreApi, Event, Extension};
        struct Veto(bool);
        impl Extension for Veto {
            fn on_event(&mut self, api: &mut dyn CoreApi, event: &mut Event) {
                if let Event::EntityChangeBlock {
                    entity_id,
                    cancelled,
                    ..
                } = event
                {
                    if self.0 {
                        api.remove_entity(*entity_id);
                    } else {
                        *cancelled = true;
                    }
                }
            }
        }
        for remove in [false, true] {
            let mut g = game(2, 3);
            let _c = loaded(&mut g, "observer", 2);
            let normal = blocks::default_state("minecraft:turtle_egg").unwrap();
            let cell = at(0, 0, 0);
            g.set_block(cell, normal);
            let id = g
                .spawn_mob(
                    composter_data::entities::id("minecraft:zombie").unwrap(),
                    Position {
                        x: 8.5,
                        y: -43.,
                        z: 8.5,
                    },
                )
                .unwrap();
            let mut goal = Goal::default();
            g.advance_egg_goal(id, false, &mut goal);
            g.advance_egg_goal(id, true, &mut goal);
            assert!(goal.target.is_none());
            assert_eq!(g.mobs[&id].ai.fall_distance, 1.);
            g.set_extension(Some(Box::new(Veto(remove))));
            g.start_extension();
            let pending = Box::new(Goal {
                target: Some(cell),
                contacts: 61,
                max_stay: 1200,
                ..Goal::default()
            });
            g.mobs.get_mut(&id).unwrap().ai.egg_goal = Some(pending);
            assert!(g.zombie_egg_goal(id, false));
            assert_eq!(g.state_at(cell), Some(normal));
            assert_eq!(g.mobs.contains_key(&id), !remove);
        }
    }
}
