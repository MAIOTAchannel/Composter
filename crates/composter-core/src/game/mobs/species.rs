//! Species added on top of the farm animals and the zombie and husk: spider, cave spider,
//! drowned, enderman, slime, witch, rabbit, horse, donkey, wolf, cat, squid, cod, salmon, bat.
//!
//! Each species has a small goal set restated from the reference (see
//! `docs/parity/game/SPAWNING.md` for what is and is not covered). Movement reuses the
//! collision machinery of the older species through [`Game::move_with_collision`].

use composter_data::blocks::{self, FluidKind};
use composter_data::spawns::Category;
use composter_world::{BlockPos, BlockState, WORLD_HEIGHT, WORLD_MIN_Y};

use super::Mob;
use crate::extension::DamageCause;
use crate::game::phys::{Bx, ray_box, swept};
use crate::game::rng::Rng;
use crate::game::{Game, MAX_HORIZONTAL};
use crate::session::{GameMode, Position, Rotation};

/// How long a hit mob stays angry (or a neutral mob stays aggravated).
pub(super) const PROVOKED_TICKS: u64 = 600;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Species {
    Spider,
    CaveSpider,
    Drowned,
    Enderman,
    Slime,
    Witch,
    Rabbit,
    Horse,
    Donkey,
    Wolf,
    Cat,
    Squid,
    Cod,
    Salmon,
    Bat,
}

impl Species {
    pub(super) fn from_name(name: &str) -> Option<Species> {
        Some(match name {
            "minecraft:spider" => Species::Spider,
            "minecraft:cave_spider" => Species::CaveSpider,
            "minecraft:drowned" => Species::Drowned,
            "minecraft:enderman" => Species::Enderman,
            "minecraft:slime" => Species::Slime,
            "minecraft:witch" => Species::Witch,
            "minecraft:rabbit" => Species::Rabbit,
            "minecraft:horse" => Species::Horse,
            "minecraft:donkey" => Species::Donkey,
            "minecraft:wolf" => Species::Wolf,
            "minecraft:cat" => Species::Cat,
            "minecraft:squid" => Species::Squid,
            "minecraft:cod" => Species::Cod,
            "minecraft:salmon" => Species::Salmon,
            "minecraft:bat" => Species::Bat,
            _ => return None,
        })
    }

    fn category(self) -> Category {
        match self {
            Species::Spider
            | Species::CaveSpider
            | Species::Drowned
            | Species::Enderman
            | Species::Slime
            | Species::Witch => Category::Monster,
            Species::Rabbit | Species::Horse | Species::Donkey | Species::Wolf | Species::Cat => {
                Category::Creature
            }
            Species::Squid => Category::WaterCreature,
            Species::Cod | Species::Salmon => Category::WaterAmbient,
            Species::Bat => Category::Ambient,
        }
    }
}

/// Category of every species with an implemented behaviour (the older ones included); `None`
/// for species that must not be spawned naturally.
pub(in crate::game) fn category_of(name: &str) -> Option<Category> {
    match name {
        "minecraft:cow"
        | "minecraft:mooshroom"
        | "minecraft:pig"
        | "minecraft:sheep"
        | "minecraft:chicken" => Some(Category::Creature),
        "minecraft:zombie" | "minecraft:husk" | "minecraft:creeper" | "minecraft:warden"
        | "minecraft:wither" => Some(Category::Monster),
        other => Species::from_name(other)
            .map(Species::category)
            .or_else(|| super::behaviors::Behavior::from_name(other).map(|b| b.category()))
            .or_else(|| super::wildlife::info(other).map(|w| w.category)),
    }
}

/// Vanilla `removeWhenFarAway`: everything but the land animals can despawn.
pub(super) fn can_despawn(name: &str) -> bool {
    // `Warden.removeWhenFarAway` is false.
    // `WitherBoss.checkDespawn` only discards it in peaceful.
    !matches!(name, "minecraft:warden" | "minecraft:wither") && category_of(name).is_some_and(|c| c != Category::Creature)
}

/// Loot pools `(item, min, max)` of the species added here.
pub(super) fn loot(name: &str) -> Option<&'static [(&'static str, u32, u32)]> {
    Some(match name {
        "minecraft:spider" | "minecraft:cave_spider" => {
            &[("minecraft:string", 0, 2), ("minecraft:spider_eye", 0, 1)]
        }
        "minecraft:enderman" => &[("minecraft:ender_pearl", 0, 1)],
        "minecraft:slime" => &[("minecraft:slime_ball", 0, 2)],
        "minecraft:drowned" => &[("minecraft:rotten_flesh", 0, 2)],
        "minecraft:witch" => &[
            ("minecraft:glowstone_dust", 0, 2),
            ("minecraft:redstone", 0, 2),
            ("minecraft:sugar", 0, 2),
            ("minecraft:stick", 0, 2),
        ],
        "minecraft:rabbit" => &[("minecraft:rabbit_hide", 0, 1), ("minecraft:rabbit", 0, 1)],
        "minecraft:horse" | "minecraft:donkey" => &[("minecraft:leather", 0, 2)],
        "minecraft:squid" => &[("minecraft:ink_sac", 1, 3)],
        "minecraft:cod" => &[("minecraft:cod", 1, 1)],
        "minecraft:salmon" => &[("minecraft:salmon", 1, 1)],
        _ => return None,
    })
}

/// Per-mob state of the species behaviours.
#[derive(Default)]
pub(in crate::game) struct Ai {
    pub fire_ticks: u32,
    /// Vanilla `noActionTime`: grows while the mob is alive; resets near players.
    pub provoked_until: u64,
    jump_delay: u32,
    stare_ticks: u32,
    teleport_timer: u32,
    pub hop_cooldown: u32,
    pub(super) garden: Option<Box<super::rabbit::Garden>>,
    pub(super) egg_goal: Option<Box<super::zombie_egg::Goal>>,
    pub dir_y: f64,
    /// The route a chasing mob follows (see `pathing.rs`).
    pub route: super::pathing::Route,
    /// A witch drinking a potion: its name and the tick it is finished (`Witch.usingTime`).
    pub drinking: Option<(&'static str, u64)>,
    /// Arrows in the body (`LivingEntity.getArrowCount`) and `removeArrowTime`.
    pub arrows: i32,
    pub arrow_time: i32,
    /// `Bat.isResting` and the cell it flies to.
    pub bat_resting: bool,
    pub bat_target: Option<[i32; 3]>,
    /// `Zombie.canBreakDoors` and the running `BreakDoorGoal`.
    pub can_break_doors: bool,
    pub door: Option<super::door_breaking::DoorGoal>,
    /// `Mob.horizontalCollision` of the last move.
    pub h_collision: bool,
    /// `SilverfishWakeUpFriendsGoal.lookForFriends`.
    pub friends_timer: u32,
    /// The running monster stroll and `FleeSunGoal` (see `random_pos.rs`).
    pub stroll: Option<super::random_pos::Goal>,
    pub flee_sun: Option<super::random_pos::Goal>,
    /// `Entity.fallDistance`: blocks fallen since the mob last stood on ground or swam.
    pub fall_distance: f64,
    /// `MeleeAttackGoal.lastCanUseCheck` (the goal looks for its target at most once in 20 ticks)
    /// and whether the goal runs.
    pub melee_check: Option<u64>,
    pub melee: bool,
}

impl Mob {
    pub(super) fn species(&self) -> Option<Species> {
        Species::from_name(self.name)
    }

    pub(in crate::game) fn is_monster(&self) -> bool {
        category_of(self.name) == Some(Category::Monster)
    }

    /// `#minecraft:burn_in_daylight` (zombies, drowned, the skeletons, zombie villagers and
    /// phantoms; husks do not), unless a helmet shades the mob.
    fn sun_sensitive(&self) -> bool {
        matches!(
            self.name,
            "minecraft:zombie"
                | "minecraft:drowned"
                | "minecraft:skeleton"
                | "minecraft:stray"
                | "minecraft:bogged"
                | "minecraft:wither_skeleton"
                | "minecraft:zombie_villager"
                | "minecraft:phantom"
        ) && !self.has_helmet()
    }

    pub(super) fn init_species(&mut self, rng: &mut Rng) {
        // `Bat.<init>`: a new bat hangs.
        self.ai.bat_resting = self.species() == Some(Species::Bat);
        if self.species() == Some(Species::Slime) || self.name == "minecraft:magma_cube" {
            self.set_slime_size(1 << rng.below(3));
        }
        self.init_behavior(rng);
        // `Drowned.populateDefaultEquipmentSlots`: one in ten carries a trident (10 of 16) or a
        // fishing rod.
        if self.species() == Some(Species::Drowned) && rng.next_f32() > 0.9 {
            let item = if rng.below(16) < 10 {
                "minecraft:trident"
            } else {
                "minecraft:fishing_rod"
            };
            self.set_equipment("mainhand", item);
        }
    }

    pub(in crate::game) fn set_slime_size(&mut self, size: u8) {
        let health = f32::from(size) * f32::from(size);
        self.size = size;
        self.attributes.health = health;
        self.health = health;
    }
}

pub(super) fn is_water(state: BlockState) -> bool {
    blocks::fluid(state).is_some_and(|f| f.kind == FluidKind::Water)
}

pub(super) fn floor_pos(position: Position, dy: f64) -> BlockPos {
    BlockPos::new(
        position.x.floor() as i32,
        (position.y + dy).floor() as i32,
        position.z.floor() as i32,
    )
}

/// Unit view vector of a player (`Entity.calculateViewVector`).
pub(super) fn view_vector(rotation: Rotation) -> [f64; 3] {
    let (yaw, pitch) = (
        f64::from(rotation.yaw).to_radians(),
        f64::from(rotation.pitch).to_radians(),
    );
    [
        -yaw.sin() * pitch.cos(),
        -pitch.sin(),
        yaw.cos() * pitch.cos(),
    ]
}

/// `isLookingAtMe(player, 0.025)` without the line-of-sight part: the player's view direction
/// points at `target` within a tolerance that narrows with the distance.
pub(super) fn looks_at(eye: [f64; 3], rotation: Rotation, target: [f64; 3]) -> bool {
    let view = view_vector(rotation);
    let d = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
    let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if length < 1.0e-6 {
        return true;
    }
    let dot = (view[0] * d[0] + view[1] * d[1] + view[2] * d[2]) / length;
    dot > 1.0 - 0.025 / length
}

/// A player a hostile mob may attack.
#[derive(Clone, Copy)]
pub(in crate::game) struct Prey {
    pub(super) index: usize,
    pub(super) position: Position,
    pub(super) eye_y: f64,
    pub(super) rotation: Rotation,
}

pub(super) struct Walk {
    pub(super) heading: Option<f64>,
    pub(super) speed: f64,
    pub(super) swim_to: Option<f64>,
    pub(super) climber: bool,
    pub(super) hop: bool,
}

impl Game {
    /// Every survival or adventure player that mobs may attack.
    pub(super) fn prey(&self) -> Vec<Prey> {
        self.prey_where(false)
    }

    /// The players a mob may see: survival and adventure ones, and creative ones when `creative` (the selector
    /// `NO_SPECTATORS` instead of `NO_CREATIVE_OR_SPECTATOR`).
    pub(super) fn prey_where(&self, creative: bool) -> Vec<Prey> {
        self.players
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.here && p.loaded
                    && !p.dead
                    && !p.closing
                    && (matches!(p.game_mode, GameMode::Survival | GameMode::Adventure)
                        || (creative && p.game_mode == GameMode::Creative))
            })
            .map(|(index, p)| Prey {
                index,
                position: p.position,
                eye_y: p.position.y + crate::game::mining::eye_height(p.sneaking),
                rotation: p.rotation,
            })
            .collect()
    }

    pub(super) fn state_at(&self, pos: BlockPos) -> Option<BlockState> {
        self.chunks.block_at(pos)
    }

    /// Whether nothing solid lies between two points (`hasLineOfSight`, restated).
    pub(super) fn clear_line(&self, from: [f64; 3], to: [f64; 3]) -> bool {
        let movement = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
        let region = swept(
            &Bx {
                min: from,
                max: from,
            },
            movement,
        );
        let mut obstacles = Vec::new();
        self.gather_collision(&region, None, &mut obstacles);
        !obstacles
            .iter()
            .any(|shape| ray_box(from, movement, shape).is_some())
    }

    /// `Level.getLightLevelDependentMagicValue`: 0..=1 from the raw light of the block.
    pub(super) fn brightness(&self, pos: BlockPos) -> f32 {
        let f = f32::from(self.raw_light(pos)) / 15.0;
        f / (4.0 - 3.0 * f)
    }

    pub(super) fn sees_sky(&self, pos: BlockPos) -> bool {
        self.chunks.get(pos.chunk()).is_some_and(|chunk| {
            let top = WORLD_MIN_Y
                + i32::from(chunk.height(
                    composter_world::HeightmapKind::WorldSurface,
                    (pos.x & 15) as usize,
                    (pos.z & 15) as usize,
                ));
            top <= pos.y
        })
    }

    /// Fire handling for every mob that takes part: noActionTime, sun burning of zombies and
    /// drowned, and the one point of fire damage each second.
    pub(super) fn tick_burning(&mut self, id: i32) {
        let mob = &self.mobs[&id];
        let (position, height, sun, mut fire, monster) = (
            mob.position,
            mob.height,
            mob.sun_sensitive(),
            mob.ai.fire_ticks,
            mob.is_monster(),
        );
        let eye = floor_pos(position, height * 0.85);
        let bright = self.brightness(eye);
        let in_water = self
            .state_at(floor_pos(position, 0.1))
            .is_some_and(is_water);
        // `Entity.baseTick`: water puts the fire out, then a burning mob takes 1 every 20 ticks
        // (counted before the decrement); `Mob.aiStep` sets a sunburnt one alight for 8 seconds
        // afterwards, so the first hurt follows on the next tick.
        if in_water {
            fire = 0;
        }
        let mut burn = false;
        if self.mobs[&id].fire_immune()
            || self.mobs[&id].has_effect(super::super::effects::ids::FIRE_RESISTANCE)
        {
            fire = 0;
        }
        if fire > 0 {
            burn = fire % 20 == 0;
            fire -= 1;
        }
        if sun
            && !in_water
            && self.sky_darkness() < 4
            && bright > 0.5
            && self.sees_sky(eye)
            && self.rng.next_f32() * 30.0 < (bright - 0.4) * 2.0
        {
            fire = fire.max(160);
        }
        let mob = self.mobs.get_mut(&id).unwrap();
        mob.ai.fire_ticks = fire;
        // `Monster.updateNoActionTime`: bright light ages a monster's idle counter faster.
        if monster && bright > 0.5 {
            mob.no_action_time = mob.no_action_time.saturating_add(2);
        }
        if burn {
            // `minecraft:on_fire` is in `#bypasses_armor`.
            self.mob_bypass_armor = true;
            self.hurt_mob(id, position, 1.0);
            self.mob_bypass_armor = false;
        }
    }

    pub(super) fn wander_heading(&mut self, id: i32) -> Option<f64> {
        let ticks = self.ticks;
        let roll = self.rng.range(-std::f64::consts::PI, std::f64::consts::PI);
        let extra = u64::from(self.rng.below(90));
        let mob = self.mobs.get_mut(&id).unwrap();
        if ticks >= mob.wander_until {
            mob.heading = if mob.heading.is_none() {
                Some(roll)
            } else {
                None
            };
            mob.wander_until = ticks + 30 + extra;
        }
        mob.heading
    }

    /// One tick of ground movement. Returns the axes along which the mob was blocked.
    pub(super) fn walk(&mut self, id: i32, w: Walk) {
        let (body, grounded, velocity, climbing, position) = {
            let mob = &self.mobs[&id];
            (
                mob.bbox(),
                mob.on_ground,
                mob.velocity,
                mob.climbing,
                mob.position,
            )
        };
        let in_water = self
            .state_at(floor_pos(position, 0.1))
            .is_some_and(is_water);
        let drag = if in_water {
            0.8
        } else if grounded {
            0.65
        } else {
            0.91
        };
        let (mut vx, mut vz) = (velocity.x * drag, velocity.z * drag);
        if let Some(h) = w.heading {
            let mob = &self.mobs[&id];
            let speed = if mob.ticks_frozen > 0 && mob.attributes.speed > 0.0 {
                w.speed * f64::from(self.frosted_speed(mob) / mob.attributes.speed)
            } else {
                w.speed
            };
            vx += h.cos() * speed * 0.35;
            vz += h.sin() * speed * 0.35;
        }
        let mut vy = if climbing && w.climber {
            0.2
        } else if in_water {
            let lift = match w.swim_to {
                Some(y) => (y - position.y).clamp(-1.0, 1.0) * 0.04,
                None => 0.03,
            };
            (velocity.y * 0.8 + lift).clamp(-0.3, 0.25)
        } else {
            (velocity.y - 0.08).max(-3.92)
        };
        // `JumpControl`: the navigation asked for a jump (a ledge on the path).
        if std::mem::take(&mut self.mobs.get_mut(&id).unwrap().ai.route.jump) && grounded {
            vy = 0.42;
        }
        if w.hop && grounded && w.heading.is_some() && self.mobs[&id].ai.hop_cooldown == 0 {
            vy = 0.42;
            self.mobs.get_mut(&id).unwrap().ai.hop_cooldown = 8 + self.rng.below(8);
        }
        let blocked = self.move_with_collision(id, body, [vx, vy, vz], grounded);
        // A block contact hook can remove the moving entity.
        let Some(mob) = self.mobs.get_mut(&id) else {
            return;
        };
        if let Some(h) = w.heading {
            mob.rotation.yaw = h.to_degrees() as f32 - 90.0;
        }
        mob.climbing = w.climber && w.heading.is_some() && (blocked[0] || blocked[2]);
    }

    /// Free 3D movement of fish, squid and bats. Swimmers turn around at the water's edge.
    pub(super) fn drift(&mut self, id: i32, speed: f64, swims: bool) {
        let ticks = self.ticks;
        let (heading, dir_y, extra) = (
            self.rng.range(-std::f64::consts::PI, std::f64::consts::PI),
            self.rng.range(-0.4, 0.4),
            u64::from(self.rng.below(60)),
        );
        let (body, position, velocity) = {
            let mob = &mut self.mobs.get_mut(&id).unwrap();
            if ticks >= mob.wander_until {
                mob.heading = Some(heading);
                mob.ai.dir_y = dir_y;
                mob.wander_until = ticks + 20 + extra;
            }
            (mob.bbox(), mob.position, mob.velocity)
        };
        let in_water = self
            .state_at(floor_pos(position, 0.2))
            .is_some_and(is_water);
        let mob = &self.mobs[&id];
        let h = mob.heading.unwrap_or(0.0);
        let dir_y = mob.ai.dir_y;
        let motion = if swims && !in_water {
            // Stranded: gravity and a clumsy flop.
            [
                velocity.x * 0.6,
                (velocity.y - 0.08).max(-3.92),
                velocity.z * 0.6,
            ]
        } else {
            let mut target = [h.cos() * speed, dir_y * speed, h.sin() * speed];
            if swims {
                let ahead = Position {
                    x: position.x + target[0] * 8.0,
                    y: position.y + target[1] * 8.0 + 0.2,
                    z: position.z + target[2] * 8.0,
                };
                if !self.state_at(floor_pos(ahead, 0.0)).is_some_and(is_water) {
                    let m = self.mobs.get_mut(&id).unwrap();
                    m.heading = Some(h + std::f64::consts::PI);
                    m.ai.dir_y = -dir_y;
                    target = [-target[0], -target[1], -target[2]];
                }
            }
            [
                velocity.x * 0.8 + target[0] * 0.2,
                velocity.y * 0.8 + target[1] * 0.2,
                velocity.z * 0.8 + target[2] * 0.2,
            ]
        };
        self.move_with_collision(id, body, motion, false);
        let m = self.mobs.get_mut(&id).unwrap();
        // Undo the per-tick 0.98 damping of vy so the stored velocity stays the real one.
        m.velocity.y /= 0.98;
        if motion[0].hypot(motion[2]) > 1.0e-3 {
            m.rotation.yaw = motion[2].atan2(motion[0]).to_degrees() as f32 - 90.0;
        }
    }

    pub(super) fn tick_species(&mut self, id: i32) {
        self.tick_burning(id);
        let Some(mob) = self.mobs.get_mut(&id) else {
            return;
        };
        if mob.health <= 0.0 {
            return;
        }
        mob.ai.hop_cooldown = mob.ai.hop_cooldown.saturating_sub(1);
        let species = mob.species().unwrap();
        if species == Species::Witch {
            self.witch_drink(id);
            self.witch_throw(id);
        }
        match species {
            Species::Spider | Species::CaveSpider | Species::Drowned => {
                self.tick_melee(id, species)
            }
            Species::Enderman => self.tick_enderman(id),
            Species::Slime => self.tick_slime(id),
            Species::Squid => self.drift(id, 0.08, true),
            Species::Cod | Species::Salmon => self.nav_swim_wander(id, 0.1),
            Species::Bat => self.tick_bat(id),
            Species::Witch
            | Species::Rabbit
            | Species::Horse
            | Species::Donkey
            | Species::Wolf
            | Species::Cat => {
                if species == Species::Wolf && self.wolf_fight(id) {
                    return;
                }
                // `NonTameRandomTargetGoal`s, `LeapAtTargetGoal` and `OcelotAttackGoal` of a wild cat.
                if species == Species::Cat && !self.mobs[&id].tamed() && self.feline_hunt(id) {
                    return;
                }
                if species == Species::Rabbit
                    && self.mobs[&id].is_killer_bunny()
                    && self.killer_bunny_fight(id)
                {
                    return;
                }
                if species == Species::Rabbit && self.rabbit_raid(id) {
                    return;
                }
                let heading = self.wander_heading(id);
                let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
                self.walk(
                    id,
                    Walk {
                        heading,
                        speed,
                        swim_to: None,
                        climber: false,
                        hop: species == Species::Rabbit,
                    },
                );
            }
        }
    }

    /// Spider, cave spider and drowned: chase the nearest allowed player and bite.
    fn tick_melee(&mut self, id: i32, species: Species) {
        let mob = &self.mobs[&id];
        let position = mob.position;
        let spider = matches!(species, Species::Spider | Species::CaveSpider);
        // Spiders only hunt in the dark unless a hit made them angry.
        let provoked = mob.ai.provoked_until > self.ticks;
        let active = !spider || provoked || self.brightness(floor_pos(position, 0.5)) < 0.5;
        let reach: f64 = match species {
            Species::Spider => 2.5,
            Species::CaveSpider => 1.8,
            _ => 2.0,
        };
        let target = if active {
            self.prey_for(id)
                .into_iter()
                .map(|p| (p, dist2(position, p.position)))
                .filter(|(_, d)| *d < 16.0 * 16.0)
                .min_by(|a, b| a.1.total_cmp(&b.1))
        } else {
            None
        };
        // `Drowned.okTarget`: by day only a player in the water is a target.
        let target = target.filter(|(p, _)| {
            species != Species::Drowned
                || self.sky_darkness() >= 4
                || self
                    .state_at(floor_pos(p.position, 0.1))
                    .is_some_and(is_water)
        });
        let mob = &self.mobs[&id];
        let on_ground = mob.on_ground;
        let trident = species == Species::Drowned && mob.holds("minecraft:trident");
        if species == Species::Drowned && self.zombie_egg_goal(id, target.is_some()) {
            return;
        }
        let mob = &self.mobs[&id];
        let attack = target.filter(|(p, d)| {
            if *d >= reach * reach || self.ticks < mob.next_attack_at {
                return false;
            }
            let from = [position.x, position.y + mob.height * 0.87, position.z];
            self.clear_line(from, [p.position.x, p.eye_y, p.position.z])
        });
        let mut heading = None;
        let mut swim_to = None;
        let mut leap = false;
        if let Some((p, d)) = target {
            if d > 2.25 {
                // Spiders path with the wall-climber navigation, drowned with the amphibious
                // one (see `pathing.rs`).
                heading = Some(self.steer_heading(id, p.position, 1.0, true).0);
            }
            swim_to = Some(p.position.y);
            if species == Species::Drowned
                && d > 2.25
                && self
                    .state_at(floor_pos(position, 0.1))
                    .is_some_and(is_water)
            {
                // Swimming follows the path's waypoints vertically too (`DrownedMoveControl`).
                if let Some(route) = self.mobs[&id].ai.route.nav.current_waypoint() {
                    swim_to = Some(f64::from(route[1]) + 0.5);
                }
            }
            leap = spider && on_ground && (4.0..16.0).contains(&d) && self.rng.below(5) == 0;
            if species == Species::Drowned && on_ground {
                swim_to = None;
            }
            // `DrownedTridentAttackGoal`: stands and throws from within 10 blocks.
            if trident && d <= 100.0 {
                heading = None;
            }
        } else {
            heading = self.monster_stroll_heading(id);
        }
        let speed =
            f64::from(self.mobs[&id].attributes.speed) * if target.is_some() { 0.55 } else { 0.30 };
        if leap && let Some((p, d)) = target {
            // `LeapAtTargetGoal(0.4)`.
            let length = d.sqrt().max(1.0e-6);
            let mob = self.mobs.get_mut(&id).unwrap();
            mob.velocity.x = (p.position.x - position.x) / length * 0.4 + mob.velocity.x * 0.2;
            mob.velocity.z = (p.position.z - position.z) / length * 0.4 + mob.velocity.z * 0.2;
            mob.velocity.y = 0.4 + 0.08;
            mob.on_ground = false;
        }
        self.walk(
            id,
            Walk {
                heading,
                speed,
                swim_to,
                climber: spider,
                hop: false,
            },
        );
        if trident && let Some((p, d)) = target {
            self.drowned_throw(id, p, d);
        }
        if let Some((p, _)) = attack {
            let mob = self.mobs.get_mut(&id).unwrap();
            mob.next_attack_at = self.ticks + 20;
            let (attacker, damage) = (mob.uuid, mob.attributes.damage);
            let hurt = self.damage_player(p.index, DamageCause::Attack { attacker }, damage);
            if hurt && species == Species::CaveSpider {
                self.cave_spider_poison(p.index);
            }
        }
    }

    /// `Drowned.performRangedAttack`: every 40 ticks a thrown trident at 1.6 speed, aimed at a
    /// third of the target's height and lobbed by a fifth of the distance.
    fn drowned_throw(&mut self, id: i32, p: Prey, d: f64) {
        let mob = self.mobs.get_mut(&id).unwrap();
        if d > 100.0 {
            return;
        }
        mob.beh.attack_time -= 1;
        if mob.beh.attack_time > 0 {
            return;
        }
        mob.beh.attack_time = 40;
        let (uuid, from) = (
            mob.uuid,
            Position {
                x: mob.position.x,
                y: mob.position.y + mob.height * 0.87 - 0.1,
                z: mob.position.z,
            },
        );
        let (from_eye, to) = (
            [from.x, from.y, from.z],
            [p.position.x, p.position.y + 1.8 * 0.3333, p.position.z],
        );
        if !self.clear_line(from_eye, [p.position.x, p.eye_y, p.position.z]) {
            return;
        }
        let Some(trident) = composter_data::items::id("minecraft:trident") else {
            return;
        };
        let (dx, dz) = (to[0] - from.x, to[2] - from.z);
        let spec = crate::game::arrows::ShotSpec {
            kind: crate::session::ProjectileKind::Trident,
            stack: crate::session::ItemStack::new(trident, 1),
            owner: id,
            owner_uuid: Some(uuid),
            position: from,
            direction: [dx, to[1] - from.y + dx.hypot(dz) * 0.2, dz],
            power: 1.6,
            uncertainty: (14 - self.difficulty_id() * 4) as f32,
            inherit: crate::session::Velocity::default(),
            crit: false,
            pickup: crate::game::arrows::Pickup::Disallowed,
            weapon: None,
        };
        self.spawn_arrow(spec);
        self.emit_sound("minecraft:entity.drowned.shoot", from, 1.0, 1.0);
    }

    /// `EnderMan`: neutral until stared at (or hit), then it hunts; it teleports away from
    /// water and the stare of its target, and towards a far target.
    fn tick_enderman(&mut self, id: i32) {
        self.enderman_blocks(id);
        let (position, height) = {
            let m = &self.mobs[&id];
            (m.position, m.height)
        };
        let in_water = self
            .state_at(floor_pos(position, 0.1))
            .is_some_and(is_water)
            || self.precipitation_at(floor_pos(position, 0.5))
                == crate::game::weather::Precipitation::Rain;
        if in_water {
            self.hurt_mob(id, position, 1.0);
            self.teleport_randomly(id);
            if self.mobs.get(&id).is_none_or(|m| m.health <= 0.0) {
                return;
            }
        }
        let eye = [position.x, position.y + height * 0.9, position.z];
        let prey = self.prey();
        let staring_at = |game: &Game, p: &Prey| {
            let d = dist2(position, p.position);
            d < 64.0 * 64.0
                && looks_at([p.position.x, p.eye_y, p.position.z], p.rotation, eye)
                && game.clear_line([p.position.x, p.eye_y, p.position.z], eye)
        };
        let anyone_staring = prey.iter().any(|p| staring_at(self, p));
        let mob = self.mobs.get_mut(&id).unwrap();
        let mut angry = mob.ai.provoked_until > self.ticks;
        if !angry {
            if anyone_staring {
                mob.ai.stare_ticks += 1;
                if mob.ai.stare_ticks >= 5 {
                    mob.ai.provoked_until = self.ticks + 2400;
                    angry = true;
                }
            } else {
                mob.ai.stare_ticks = 0;
            }
        }
        if !angry {
            // Frozen while being looked at, otherwise it wanders.
            if anyone_staring && self.mobs[&id].ai.stare_ticks > 0 {
                self.walk(
                    id,
                    Walk {
                        heading: None,
                        speed: 0.0,
                        swim_to: None,
                        climber: false,
                        hop: false,
                    },
                );
                return;
            }
            let heading = self.wander_heading(id);
            let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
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
            return;
        }
        let target = prey
            .iter()
            .map(|p| (*p, dist2(position, p.position)))
            .filter(|(_, d)| *d < 64.0 * 64.0)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((p, d)) = target else {
            let mob = self.mobs.get_mut(&id).unwrap();
            mob.ai.provoked_until = 0;
            return;
        };
        if staring_at(self, &p) {
            if d < 16.0 {
                self.teleport_randomly(id);
            }
            self.mobs.get_mut(&id).unwrap().ai.teleport_timer = 0;
        } else if d > 256.0 {
            let mob = self.mobs.get_mut(&id).unwrap();
            mob.ai.teleport_timer += 1;
            if mob.ai.teleport_timer >= 30 {
                mob.ai.teleport_timer = 0;
                self.teleport_towards(id, p.position);
            }
        }
        let Some(mob) = self.mobs.get(&id) else {
            return;
        };
        let position = mob.position;
        let d = dist2(position, p.position);
        let attack = d < 2.25 * 2.25
            && self.ticks >= mob.next_attack_at
            && self.clear_line(
                [position.x, position.y + height * 0.9, position.z],
                [p.position.x, p.eye_y, p.position.z],
            );
        let speed = f64::from(mob.attributes.speed) * 0.55;
        let heading = (d > 2.25).then(|| self.steer_heading(id, p.position, 1.0, true).0);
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
        if attack {
            let mob = self.mobs.get_mut(&id).unwrap();
            mob.next_attack_at = self.ticks + 20;
            let (attacker, damage) = (mob.uuid, mob.attributes.damage);
            self.damage_player(p.index, DamageCause::Attack { attacker }, damage);
        }
    }

    /// `EnderMan.teleport()` with up to 64 attempts.
    pub(in crate::game) fn teleport_randomly(&mut self, id: i32) -> bool {
        for _ in 0..64 {
            let p = self.mobs[&id].position;
            let x = p.x + (self.rng.next_f64() - 0.5) * 64.0;
            let y = p.y + f64::from(self.rng.below(64)) - 32.0;
            let z = p.z + (self.rng.next_f64() - 0.5) * 64.0;
            if self.teleport_mob(id, x, y, z) {
                return true;
            }
        }
        false
    }

    fn teleport_towards(&mut self, id: i32, target: Position) -> bool {
        let p = self.mobs[&id].position;
        let mut d = [
            p.x - target.x,
            p.y + 1.4 - (target.y + 1.62),
            p.z - target.z,
        ];
        let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1.0e-6);
        d = [d[0] / length, d[1] / length, d[2] / length];
        let x = p.x + (self.rng.next_f64() - 0.5) * 8.0 - d[0] * 16.0;
        let y = p.y + f64::from(self.rng.below(16)) - 8.0 - d[1] * 16.0;
        let z = p.z + (self.rng.next_f64() - 0.5) * 8.0 - d[2] * 16.0;
        self.teleport_mob(id, x, y, z)
    }

    /// `LivingEntity.randomTeleport`: drop to the ground below the wanted point and accept it
    /// when the body fits and the ground is not a fluid.
    pub(in crate::game) fn teleport_mob(&mut self, id: i32, x: f64, y: f64, z: f64) -> bool {
        if !x.is_finite() || !z.is_finite() || x.abs() > MAX_HORIZONTAL || z.abs() > MAX_HORIZONTAL
        {
            return false;
        }
        let top = WORLD_MIN_Y + WORLD_HEIGHT - 2;
        let mut by = (y.floor() as i32).clamp(WORLD_MIN_Y + 1, top);
        let (bx, bz) = (x.floor() as i32, z.floor() as i32);
        loop {
            if by <= WORLD_MIN_Y {
                return false;
            }
            match self.state_at(BlockPos::new(bx, by - 1, bz)) {
                None => return false,
                Some(below) if blocks::blocks_motion(below) || is_water(below) => {
                    if is_water(below) {
                        return false;
                    }
                    break;
                }
                Some(_) => by -= 1,
            }
        }
        let height = (self.mobs[&id].height.ceil() as i32).max(1);
        for dy in 0..height {
            match self.state_at(BlockPos::new(bx, by + dy, bz)) {
                Some(s) if !blocks::blocks_motion(s) && !is_water(s) => {}
                _ => return false,
            }
        }
        let mob = self.mobs.get_mut(&id).unwrap();
        mob.position = Position {
            x: f64::from(bx) + 0.5,
            y: f64::from(by),
            z: f64::from(bz) + 0.5,
        };
        mob.velocity = crate::session::Velocity::default();
        mob.on_ground = false;
        true
    }

    /// `Slime`: hop towards the nearest player (or in a random direction) and hurt on touch.
    pub(super) fn tick_slime(&mut self, id: i32) {
        let mob = &self.mobs[&id];
        let (position, size, grounded, velocity, body) = (
            mob.position,
            mob.size.max(1),
            mob.on_ground,
            mob.velocity,
            mob.bbox(),
        );
        let target = self
            .prey_for(id)
            .into_iter()
            .map(|p| (p, dist2(position, p.position)))
            .filter(|(_, d)| *d < 16.0 * 16.0)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let heading = match target {
            Some((p, _)) => Some((p.position.z - position.z).atan2(p.position.x - position.x)),
            None => self.wander_heading(id),
        };
        let speed = 0.2 + 0.1 * f64::from(size);
        let mut jump = false;
        let delay = 10 + self.rng.below(20);
        {
            let mob = self.mobs.get_mut(&id).unwrap();
            if grounded {
                if mob.ai.jump_delay == 0 {
                    mob.ai.jump_delay = if target.is_some() { delay / 3 } else { delay };
                    jump = heading.is_some();
                } else {
                    mob.ai.jump_delay -= 1;
                }
            }
        }
        let motion = if jump {
            let h = heading.unwrap();
            [h.cos() * speed * 0.6, 0.42, h.sin() * speed * 0.6]
        } else if grounded {
            [0.0, (velocity.y - 0.08).max(-3.92), 0.0]
        } else {
            [
                velocity.x * 0.91,
                (velocity.y - 0.08).max(-3.92),
                velocity.z * 0.91,
            ]
        };
        self.move_with_collision(id, body, motion, false);
        let mob = self.mobs.get_mut(&id).unwrap();
        if let Some(h) = heading {
            mob.rotation.yaw = h.to_degrees() as f32 - 90.0;
        }
        // Only slimes above the tiny size hurt (`canDealDamage`).
        if size > 1
            && let Some((p, _)) = target
            && self.ticks >= mob.next_attack_at
        {
            let position = mob.position;
            let reach = 0.26 * f64::from(size) + 0.6;
            let dy = p.position.y - position.y;
            if dist2(position, p.position) < reach * reach + dy * dy && dy.abs() < 1.0 {
                mob.next_attack_at = self.ticks + 20;
                // A magma cube bites 2 harder than a slime of its size.
                let bonus = if mob.name == "minecraft:magma_cube" { 2.0 } else { 0.0 };
                let (attacker, damage) = (mob.uuid, f32::from(size) + bonus);
                self.damage_player(p.index, DamageCause::Attack { attacker }, damage);
            }
        }
    }

    /// A dead slime above the tiny size leaves two to four half-size slimes when it is removed.
    pub(super) fn split_slime(&mut self, id: i32) {
        let Some(mob) = self.mobs.get(&id) else {
            return;
        };
        if !(mob.species() == Some(Species::Slime) || mob.name == "minecraft:magma_cube")
            || mob.size <= 1
            || mob.health > 0.0
        {
            return;
        }
        let (kind, position, half, persistent, name) = (
            mob.kind,
            mob.position,
            mob.size / 2,
            mob.persistence_required,
            mob.name,
        );
        let offset = mob.bbox().max[0] - mob.bbox().min[0];
        let mut count = 2 + self.rng.below(3) as i32;
        // `SlimeSplitEvent`: a plugin may change the number of children, or cancel (and 0 or fewer) to leave none.
        if self.listening() {
            let mut nums = vec![f64::from(id), f64::from(count), position.x, position.y, position.z];
            let uuid = self.mobs[&id].uuid.to_string();
            if self.occur("cube_split", vec![name.to_owned(), uuid], &mut nums) || nums[1] < 1.0 {
                return;
            }
            count = nums[1].min(64.0) as i32;
        }
        for i in 0..count {
            let xd = (f64::from(i % 2) - 0.5) * offset / 2.0;
            let zd = (f64::from(i / 2) - 0.5) * offset / 2.0;
            let at = Position {
                x: position.x + xd,
                y: position.y + 0.5,
                z: position.z + zd,
            };
            if let Some(child) = self.spawn_mob(kind, at) {
                let child = self.mobs.get_mut(&child).unwrap();
                child.set_slime_size(half);
                child.persistence_required = persistent;
                child.synced_appearance = child.appearance();
            }
        }
    }
}

pub(super) fn dist2(a: Position, b: Position) -> f64 {
    (a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)
}
