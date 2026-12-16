//! Wild animals and water mobs that natural spawning can now choose: fox, goat, llama, panda,
//! polar bear, ocelot, armadillo, camel, turtle, frog, parrot, strider, sniffer, mule, zombie
//! horse, glow squid, dolphin, nautilus, axolotl, tropical fish and pufferfish.
//!
//! Every species here has a movement kind ([`Move`]), a spawn category and the spawn placement
//! rule of its `SpawnPlacements` entry (a block tag, light and height checks restated in
//! [`Game::wild_spawn_rules`]). The behaviours are the short ones that matter for what a
//! player sees: wandering, swimming and flying, a strider floating on lava, a fox and an axolotl
//! hunting their prey, and the neutral animals (polar bear, panda, goat, dolphin) fighting back
//! once hurt. The polar bear also defends a cub within 8 blocks. Species-specific saved state
//! (a fox's `Type`, a llama's `Variant` and `Strength`, an axolotl's and a parrot's `Variant`)
//! lives in the entity's stored fields, and the enderman's carried block is handled here as
//! well. Breeding, taming of the new animals and special attacks (goat ram, llama spit, panda
//! sneezes, dolphin speed boosts) are not implemented.

use composter_data::spawns::Category;
use composter_data::{blocks, items, tags};
use composter_nbt::{Compound, Tag};
use composter_world::{BlockPos, BlockState};

use super::Mob;
use super::behaviors::MobFoe;
use super::species::{Prey, Walk, dist2, floor_pos, is_water};
use crate::extension::DamageCause;
use crate::game::Game;
use crate::session::{ItemStack, Position};

/// How a species gets around.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Move {
    Walk,
    /// Ground movement with hops (frog).
    Hop,
    Fly,
    Swim,
    /// Walks on lava (strider).
    Lava,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Wild {
    pub category: Category,
    pub motion: Move,
    /// Speed of `drift` for swimmers and flyers (blocks per tick).
    pub drift: f64,
    /// Has an age: babies roll at natural spawn and grow up.
    pub ageable: bool,
}

pub(super) fn info(name: &str) -> Option<Wild> {
    let w = |category, motion, drift, ageable| Wild {
        category,
        motion,
        drift,
        ageable,
    };
    Some(match name {
        "minecraft:fox"
        | "minecraft:goat"
        | "minecraft:llama"
        | "minecraft:trader_llama"
        | "minecraft:panda"
        | "minecraft:polar_bear"
        | "minecraft:ocelot"
        | "minecraft:armadillo"
        | "minecraft:camel"
        | "minecraft:sniffer"
        | "minecraft:mule"
        | "minecraft:turtle" => w(Category::Creature, Move::Walk, 0.0, true),
        // A monster for spawning (`Monster.checkMonsterSpawnRules`), a calm horse otherwise.
        "minecraft:zombie_horse" => w(Category::Monster, Move::Walk, 0.0, false),
        "minecraft:sulfur_cube" => w(Category::Creature, Move::Hop, 0.0, false),
        "minecraft:happy_ghast" => w(Category::Creature, Move::Fly, 0.12, true),
        "minecraft:camel_husk" => w(Category::Monster, Move::Walk, 0.0, false),
        "minecraft:zombie_nautilus" => w(Category::Monster, Move::Swim, 0.06, false),
        "minecraft:frog" => w(Category::Creature, Move::Hop, 0.0, true),
        "minecraft:tadpole" => w(Category::WaterCreature, Move::Swim, 0.06, false),
        "minecraft:parrot" | "minecraft:bee" => w(Category::Creature, Move::Fly, 0.12, true),
        "minecraft:strider" => w(Category::Creature, Move::Lava, 0.0, true),
        "minecraft:glow_squid" => w(Category::UndergroundWaterCreature, Move::Swim, 0.08, false),
        "minecraft:dolphin" => w(Category::WaterCreature, Move::Swim, 0.12, true),
        "minecraft:nautilus" => w(Category::WaterCreature, Move::Swim, 0.06, true),
        "minecraft:axolotl" => w(Category::Axolotls, Move::Swim, 0.08, true),
        "minecraft:tropical_fish" | "minecraft:pufferfish" => {
            w(Category::WaterAmbient, Move::Swim, 0.1, false)
        }
        _ => return None,
    })
}

/// Species with an age (baby rolls at spawn, `Age` in the save).
pub(super) fn ageable(name: &str) -> bool {
    info(name).is_some_and(|w| w.ageable)
}

/// Mobs a hunter goes after (`NearestAttackableTargetGoal` of the fox and the axolotl).
fn prey_of(name: &str) -> &'static [&'static str] {
    match name {
        "minecraft:axolotl" => &[
            "minecraft:cod",
            "minecraft:salmon",
            "minecraft:tropical_fish",
            "minecraft:pufferfish",
            "minecraft:squid",
            "minecraft:glow_squid",
        ],
        _ => &[],
    }
}

/// Animals that fight back (or defend a cub) with their melee attack.
fn fights_back(name: &str) -> bool {
    matches!(
        name,
        "minecraft:polar_bear"
            | "minecraft:panda"
            | "minecraft:dolphin"
            | "minecraft:fox"
    )
}

/// Loot of the species that drop something: `(item, min, max)`, all rolled independently.
fn fixed_loot(name: &str) -> &'static [(&'static str, u32, u32)] {
    match name {
        "minecraft:llama" | "minecraft:trader_llama" | "minecraft:mule" => {
            &[("minecraft:leather", 0, 2)]
        }
        "minecraft:panda" => &[("minecraft:bamboo", 1, 1)],
        "minecraft:zombie_horse" => &[("minecraft:rotten_flesh", 0, 2)],
        "minecraft:glow_squid" => &[("minecraft:glow_ink_sac", 1, 3)],
        "minecraft:strider" => &[("minecraft:string", 2, 5)],
        "minecraft:parrot" => &[("minecraft:feather", 1, 2)],
        "minecraft:dolphin" => &[("minecraft:cod", 0, 1)],
        "minecraft:tropical_fish" => &[("minecraft:tropical_fish", 1, 1)],
        "minecraft:pufferfish" => &[("minecraft:pufferfish", 1, 1)],
        _ => &[],
    }
}

/// `Fox.Type` as its save name and wire id.
fn fox_type(snow: bool) -> (&'static str, i32) {
    if snow { ("snow", 1) } else { ("red", 0) }
}

/// Biomes of `#minecraft:spawns_snow_foxes`.
fn snow_biome(biome: &str) -> bool {
    matches!(
        biome,
        "minecraft:snowy_plains"
            | "minecraft:ice_spikes"
            | "minecraft:frozen_ocean"
            | "minecraft:snowy_taiga"
            | "minecraft:frozen_river"
            | "minecraft:snowy_beach"
            | "minecraft:frozen_peaks"
            | "minecraft:jagged_peaks"
            | "minecraft:snowy_slopes"
            | "minecraft:grove"
    )
}

impl Mob {
    /// The look both editions show: variant numbering of fox type (red 0, snow 1), llama,
    /// axolotl and parrot, read from the saved fields.
    pub(in crate::game) fn species_variant(&self) -> Option<i32> {
        let extra = &self.common.extra;
        match self.name {
            "minecraft:fox" => Some(match extra.get_str("Type") {
                Some("snow") => 1,
                _ => 0,
            }),
            "minecraft:frog" => Some(self.frog_bedrock_variant()),
            "minecraft:llama"
            | "minecraft:trader_llama"
            | "minecraft:axolotl"
            | "minecraft:parrot" => match extra.get("Variant") {
                Some(Tag::Int(v)) => Some(*v),
                _ => Some(0),
            },
            _ => None,
        }
    }

    /// `Enderman.carriedBlockState`.
    pub(in crate::game) fn carried_block(&self) -> Option<BlockState> {
        let Some(Tag::Compound(c)) = self.common.extra.get("carriedBlockState") else {
            return None;
        };
        let name = c.get_str("Name")?;
        let props: Vec<(&str, &str)> = match c.get("Properties") {
            Some(Tag::Compound(p)) => {
                p.0.iter()
                    .filter_map(|(k, v)| match v {
                        Tag::String(v) => Some((k.as_str(), v.as_str())),
                        _ => None,
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        blocks::state_from_properties(name, &props)
    }

    fn set_carried_block(&mut self, state: Option<BlockState>) {
        let Some(state) = state else {
            self.common.extra.0.remove("carriedBlockState");
            return;
        };
        let Some(name) = blocks::name(state) else {
            return;
        };
        let mut compound = Compound::new().with("Name", name);
        let props: Vec<_> = blocks::properties(state).collect();
        if !props.is_empty() {
            let mut p = Compound::new();
            for (k, v) in props {
                p.insert(k, v);
            }
            compound.insert("Properties", Tag::Compound(p));
        }
        self.common
            .extra
            .insert("carriedBlockState", Tag::Compound(compound));
    }
}

/// What a wild animal fights.
enum Foe {
    Player(Prey),
    Mob(MobFoe),
}

impl Foe {
    fn position(&self) -> Position {
        match self {
            Foe::Player(p) => p.position,
            Foe::Mob(m) => m.position,
        }
    }
}

pub(super) fn is_lava(state: BlockState) -> bool {
    blocks::fluid(state).is_some_and(|f| f.kind == blocks::FluidKind::Lava)
}

impl Game {
    /// Rolls the species-specific saved fields of a new mob (`finalizeSpawn`).
    pub(super) fn init_wild(&mut self, id: i32) {
        let Some(mob) = self.mobs.get(&id) else {
            return;
        };
        let (name, position) = (mob.name, mob.position);
        match name {
            "minecraft:fox" => {
                let snow = self
                    .biome_at(floor_pos(position, 0.0))
                    .is_some_and(|b| snow_biome(&b));
                let (save, _) = fox_type(snow);
                self.mobs
                    .get_mut(&id)
                    .unwrap()
                    .common
                    .extra
                    .insert("Type", save);
                self.init_fox_mouth(id);
            }
            "minecraft:goat" => self.init_goat(id),
            "minecraft:panda" => self.init_panda(id),
            "minecraft:frog" => self.init_frog(id),
            "minecraft:zombie_nautilus" => self.init_zombie_nautilus(id),
            "minecraft:copper_golem" => self.init_copper_golem(id),
            "minecraft:tropical_fish" => self.init_tropical_fish(id),
            "minecraft:shulker" => self.init_shulker(id),
            "minecraft:armadillo" => self.init_armadillo(id),
            "minecraft:llama" | "minecraft:trader_llama" => self.init_llama(id),
            super::dolphin::NAME => {
                // `Dolphin.<init>` sets `canPickUpLoot`; the saved fields start at their defaults.
                let m = self.mobs.get_mut(&id).unwrap();
                m.can_pick_up_loot = true;
                m.set_dolphin_got_fish(false);
                m.set_dolphin_moistness(super::dolphin::TOTAL_MOISTNESS);
            }
            "minecraft:axolotl" => {
                // `Axolotl.Variant.getSpawnVariant`: blue is 1 in 1200, the rest are common.
                let variant = if self.rng.below(1200) == 0 {
                    4
                } else {
                    self.rng.below(4) as i32
                };
                self.mobs
                    .get_mut(&id)
                    .unwrap()
                    .common
                    .extra
                    .insert("Variant", variant);
            }
            "minecraft:parrot" => {
                let variant = self.rng.below(5) as i32;
                self.mobs
                    .get_mut(&id)
                    .unwrap()
                    .common
                    .extra
                    .insert("Variant", variant);
            }
            _ => {}
        }
    }

    /// The species specific `checkSpawnRules` of the wild animals and water mobs.
    pub(super) fn wild_spawn_rules(&mut self, name: &str, pos: BlockPos) -> bool {
        let sea = self.generator.sea_level();
        let below = self.state_at(BlockPos::new(pos.x, pos.y - 1, pos.z));
        let on = |tag: &str| below.is_some_and(|b| tags::block_has_tag(b, tag));
        let above_water = self
            .state_at(BlockPos::new(pos.x, pos.y + 1, pos.z))
            .is_some_and(is_water);
        match name {
            "minecraft:fox" => on("foxes_spawnable_on") && self.bright_enough_for_animals(pos),
            "minecraft:goat" => on("goats_spawnable_on") && self.bright_enough_for_animals(pos),
            "minecraft:frog" => on("frogs_spawnable_on") && self.bright_enough_for_animals(pos),
            "minecraft:armadillo" => {
                on("armadillo_spawnable_on") && self.bright_enough_for_animals(pos)
            }
            "minecraft:camel" => on("camels_spawnable_on") && self.bright_enough_for_animals(pos),
            "minecraft:parrot" => on("parrots_spawnable_on") && self.bright_enough_for_animals(pos),
            // `PolarBear.checkPolarBearSpawnRules`: ice needs no light.
            "minecraft:polar_bear" => {
                on("polar_bears_spawnable_on_alternate")
                    || (on("animals_spawnable_on") && self.bright_enough_for_animals(pos))
            }
            "minecraft:turtle" => {
                pos.y < sea + 4 && on("sand") && self.bright_enough_for_animals(pos)
            }
            "minecraft:ocelot" => {
                self.rng.below(3) != 0
                    && (on("animals_spawnable_on")
                        || below.is_some_and(|b| tags::block_has_tag(b, "minecraft:leaves")))
                    && self.bright_enough_for_animals(pos)
            }
            "minecraft:axolotl" => on("axolotls_spawnable_on"),
            // `Strider.checkStriderSpawnRules`: the surface of a lava lake.
            "minecraft:strider" => true,
            // Bees have no placement rule of their own (`SpawnPlacements` has no entry).
            "minecraft:bee" => true,
            // `GlowSquid.checkGlowSquidSpawnRules`: dark water 33 blocks under the sea.
            "minecraft:glow_squid" => {
                pos.y <= sea - 33
                    && self.raw_light(pos) == 0
                    && self.state_at(pos).is_some_and(is_water)
            }
            "minecraft:dolphin" | "minecraft:nautilus" => pos.y > 45 && pos.y < sea && above_water,
            // `WaterAnimal.checkSurfaceWaterAnimalSpawnRules`.
            "minecraft:tropical_fish" | "minecraft:pufferfish" => {
                pos.y >= sea - 13 && pos.y <= sea && below.is_some_and(is_water) && above_water
            }
            _ => on("animals_spawnable_on") && self.bright_enough_for_animals(pos),
        }
    }

    pub(super) fn wild_placement_water(name: &str) -> bool {
        info(name).is_some_and(|w| w.motion == Move::Swim)
    }

    /// Per tick behaviour of the species in this file.
    pub(super) fn tick_wild(&mut self, id: i32) {
        self.tick_burning(id);
        let Some(mob) = self.mobs.get_mut(&id) else {
            return;
        };
        if mob.health <= 0.0 {
            return;
        }
        let w = info(mob.name).expect("wild species");
        mob.ai.hop_cooldown = mob.ai.hop_cooldown.saturating_sub(1);
        if w.ageable && mob.baby_ticks > 0 && !mob.flag("AgeLocked") {
            mob.baby_ticks -= 1;
        }
        if self.mobs[&id].name == super::goat::NAME && self.tick_goat(id) {
            return;
        }
        if self.mobs[&id].name == "minecraft:turtle" && self.tick_turtle(id) {
            return;
        }
        if self.mobs[&id].name == "minecraft:ocelot" && self.feline_hunt(id) {
            return;
        }
        if self.mobs[&id].name == "minecraft:panda" && self.tick_panda_goals(id) {
            return;
        }
        if self.tick_fauna(id) {
            return;
        }
        let foe = self.wild_foe(id);
        let foe = self.report_foe(id, foe);
        match w.motion {
            Move::Walk | Move::Hop => self.wild_walk(id, w.motion == Move::Hop, foe.as_ref()),
            Move::Fly => self.wild_drift(id, w.drift, false, None),
            Move::Swim => self.wild_drift(id, w.drift, true, foe.as_ref()),
            Move::Lava => self.tick_strider(id),
        }
        if let Some(foe) = foe {
            self.wild_bite(id, &foe);
        }
    }

    /// Reports the chosen foe to the stored target (`closest_player` / `closest_entity`).
    fn report_foe(&mut self, id: i32, foe: Option<Foe>) -> Option<Foe> {
        self.drop_dead_target(id);
        let Some(f) = foe else {
            self.retarget(id, None, "forgot_target");
            return None;
        };
        let (uuid, reason) = match &f {
            Foe::Player(p) => (self.players.get(p.index).map(|p| p.profile.uuid), "closest_player"),
            Foe::Mob(m) => (self.mobs.get(&m.id).map(|m| m.uuid), "closest_entity"),
        };
        match uuid {
            Some(u) => self.retarget(id, Some(u), reason).then_some(f),
            None => Some(f),
        }
    }

    /// The nearest thing this animal wants to bite, within 16 blocks.
    fn wild_foe(&mut self, id: i32) -> Option<Foe> {
        let mob = &self.mobs[&id];
        if mob.baby_ticks > 0 || mob.attributes.damage <= 0.0 {
            return None;
        }
        let (name, position) = (mob.name, mob.position);
        // `Panda.canPerformAction`: a worried panda in thunder sits and does not attack.
        if name == "minecraft:panda" && self.panda_scared(id) {
            return None;
        }
        let mut provoked = mob.ai.provoked_until > self.ticks && fights_back(name);
        if name == "minecraft:polar_bear" && !provoked {
            // `PolarBearAttackPlayersGoal`: a cub within 8 blocks makes the mother attack.
            provoked = !self
                .nearby_mobs(id, 8.0, |m| {
                    m.name == "minecraft:polar_bear" && m.baby_ticks > 0
                })
                .is_empty();
        }
        if provoked && let Some((p, _)) = self.nearest_player(position, 16.0, |_, _| true) {
            return Some(Foe::Player(p));
        }
        let prey = prey_of(name);
        if prey.is_empty() {
            return None;
        }
        self.nearby_mobs(id, 16.0, |m| prey.contains(&m.name))
            .into_iter()
            .next()
            .map(|(foe, _)| Foe::Mob(foe))
    }

    fn wild_bite(&mut self, id: i32, foe: &Foe) {
        let mob = &self.mobs[&id];
        let (position, width, uuid, damage) =
            (mob.position, mob.width, mob.uuid, mob.attributes.damage);
        let at = foe.position();
        let reach = 1.2 + width * 0.5;
        if self.ticks < mob.next_attack_at
            || (at.x - position.x).hypot(at.z - position.z) > reach
            || (at.y - position.y).abs() > 2.0
        {
            return;
        }
        self.mobs.get_mut(&id).unwrap().next_attack_at = self.ticks + 20;
        match foe {
            Foe::Player(p) => {
                self.damage_player(p.index, DamageCause::Attack { attacker: uuid }, damage);
            }
            Foe::Mob(m) => {
                self.hurt_mob_by(id, m.id, position, damage);
            }
        }
        // `Panda.doHurtTarget`: a panda that is not aggressive bites once (`didBite` ends `PandaHurtByTargetGoal`).
        if self.mobs[&id].name == "minecraft:panda" && !self.mobs[&id].panda_aggressive() {
            self.mobs.get_mut(&id).unwrap().ai.provoked_until = 0;
        }
    }

    fn wild_walk(&mut self, id: i32, hop: bool, foe: Option<&Foe>) {
        let position = self.mobs[&id].position;
        let (heading, pace) = match foe {
            Some(foe) => {
                let at = foe.position();
                let heading = if dist2(position, at) > 1.5 {
                    Some(self.steer_heading(id, at, 1.0, true).0)
                } else {
                    None
                };
                (heading, 0.55)
            }
            None => (self.wander_heading(id), 0.3),
        };
        let speed = f64::from(self.mobs[&id].attributes.speed) * pace;
        self.walk(
            id,
            Walk {
                heading,
                speed,
                swim_to: foe.map(|f| f.position().y),
                climber: false,
                hop,
            },
        );
    }

    /// Swimmers and flyers: free movement, charging a foe at twice the pace.
    fn wild_drift(&mut self, id: i32, speed: f64, swims: bool, foe: Option<&Foe>) {
        let mut speed = speed;
        if let Some(foe) = foe {
            // Swimmers hunt along their `WaterBoundPathNavigation` / `AmphibiousPathNavigation`
            // path (the waypoint replaces the foe's position while a path exists).
            let at = match self.nav_steer(id, foe.position(), 1.0, 1, true) {
                Some(steer) => steer.waypoint,
                None => foe.position(),
            };
            let mob = &mut self.mobs.get_mut(&id).unwrap();
            let (dx, dy, dz) = (
                at.x - mob.position.x,
                at.y + 0.3 - mob.position.y,
                at.z - mob.position.z,
            );
            let length = (dx * dx + dy * dy + dz * dz).sqrt().max(1.0e-6);
            mob.heading = Some(dz.atan2(dx));
            mob.ai.dir_y = dy / length;
            mob.wander_until = self.ticks + 4;
            speed *= 2.0;
        }
        if swims && foe.is_none() && self.mobs[&id].name != "minecraft:glow_squid" {
            self.nav_swim_wander(id, speed);
        } else {
            self.drift(id, speed, swims);
        }
    }

    /// A strider floats on lava and wanders on the shore; it is hurt by water.
    fn tick_strider(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        if self
            .state_at(floor_pos(position, 0.1))
            .is_some_and(is_water)
        {
            self.hurt_mob(id, position, 1.0);
        }
        let heading = self.wander_heading(id);
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.3;
        self.strider_step(id, heading, speed);
    }

    /// One tick of a strider's movement along `heading`: held on the lava surface, walking on land.
    pub(super) fn strider_step(&mut self, id: i32, heading: Option<f64>, speed: f64) {
        let (position, velocity) = {
            let m = &self.mobs[&id];
            (m.position, m.velocity)
        };
        let lava_at =
            |game: &Game, dy: f64| game.state_at(floor_pos(position, dy)).is_some_and(is_lava);
        let in_lava = lava_at(self, 0.1);
        let on_lava = lava_at(self, -0.1);
        if in_lava || on_lava {
            // Lava has no collision for a strider: hold the surface.
            let vy = if in_lava { 0.08 } else { 0.0 };
            let body = self.mobs[&id].bbox();
            let (mut vx, mut vz) = (velocity.x * 0.8, velocity.z * 0.8);
            if let Some(h) = heading {
                vx += h.cos() * speed * 0.5;
                vz += h.sin() * speed * 0.5;
            }
            self.move_with_collision(id, body, [vx, vy, vz], false);
            let m = self.mobs.get_mut(&id).unwrap();
            m.on_ground = !in_lava;
            if let Some(h) = heading {
                m.rotation.yaw = h.to_degrees() as f32 - 90.0;
            }
        } else {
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
        }
    }

    /// Drops of the species in this file.
    pub(super) fn drop_wild_loot(&mut self, name: &str, position: Position, looting: u8) {
        let mut drops: Vec<(&str, u32)> = Vec::new();
        for &(item, min, max) in fixed_loot(name) {
            let mut count = min + self.rng.below(max + 1 - min);
            if looting > 0 && max > min {
                count += self.rng.below(u32::from(looting) + 1);
            }
            drops.push((item, count));
        }
        match name {
            // `entities/polar_bear`: cod three times out of four, otherwise salmon.
            "minecraft:polar_bear" => {
                let item = if self.rng.below(4) < 3 {
                    "minecraft:cod"
                } else {
                    "minecraft:salmon"
                };
                let count = self.rng.below(3) + self.rng.below(u32::from(looting) + 1);
                drops.push((item, count));
            }
            // The fish: a 5 % bone meal.
            "minecraft:tropical_fish" | "minecraft:pufferfish" if self.rng.below(20) == 0 => {
                drops.push(("minecraft:bone_meal", 1));
            }
            _ => {}
        }
        for (item, count) in drops {
            if count == 0 {
                continue;
            }
            if let Some(item) = items::id(item) {
                self.spawn_dropped_item(position, ItemStack::new(item, count.min(64) as u8));
            }
        }
    }

    /// `EndermanTakeBlockGoal` and `EndermanLeaveBlockGoal`: with mob griefing on, an enderman
    /// that holds nothing picks up a holdable block near it (1 in 20 ticks) and one that
    /// carries a block puts it down (1 in 2000 ticks).
    pub(in crate::game) fn enderman_blocks(&mut self, id: i32) {
        if !self.rule(composter_world::gamerules::Rule::MobGriefing) {
            return;
        }
        let (position, carried) = {
            let m = &self.mobs[&id];
            (m.position, m.carried_block())
        };
        if carried.is_none() {
            if self.rng.below(20) != 0 {
                return;
            }
            let pos = BlockPos::new(
                (position.x - 2.0 + self.rng.next_f64() * 4.0).floor() as i32,
                (position.y + self.rng.next_f64() * 3.0).floor() as i32,
                (position.z - 2.0 + self.rng.next_f64() * 4.0).floor() as i32,
            );
            let Some(state) = self.state_at(pos) else {
                return;
            };
            if !tags::block_has_tag(state, "minecraft:enderman_holdable") {
                return;
            }
            // The ray from the enderman's eye must hit that block, not another one.
            let from = [position.x, position.y + 1.7, position.z];
            let to = [
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ];
            // Stop short of the block itself: the ray must reach it unobstructed.
            let reach = (0..3)
                .map(|i| (to[i] - from[i]).powi(2))
                .sum::<f64>()
                .sqrt();
            let k = if reach > 0.9 {
                (reach - 0.9) / reach
            } else {
                0.0
            };
            let short = [
                from[0] + (to[0] - from[0]) * k,
                from[1] + (to[1] - from[1]) * k,
                from[2] + (to[2] - from[2]) * k,
            ];
            if !self.clear_line(from, short) {
                return;
            }
            if self.set_block(pos, BlockState::AIR) {
                self.mobs
                    .get_mut(&id)
                    .unwrap()
                    .set_carried_block(Some(state));
            }
        } else if let Some(state) = carried {
            if self.rng.below(2000) != 0 {
                return;
            }
            let pos = BlockPos::new(
                (position.x - 1.0 + self.rng.next_f64() * 2.0).floor() as i32,
                (position.y + self.rng.next_f64() * 2.0).floor() as i32,
                (position.z - 1.0 + self.rng.next_f64() * 2.0).floor() as i32,
            );
            let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
            let (Some(at), Some(floor)) = (self.state_at(pos), self.state_at(below)) else {
                return;
            };
            if at == BlockState::AIR
                && blocks::blocks_motion(floor)
                && blocks::name(floor) != Some("minecraft:bedrock")
                && self.set_block(pos, state)
            {
                self.mobs.get_mut(&id).unwrap().set_carried_block(None);
            }
        }
    }

    /// An enderman that dies drops the block it carries.
    pub(super) fn drop_carried_block(&mut self, id: i32) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        let (position, carried) = (m.position, m.carried_block());
        if let Some(state) = carried
            && let Some(item) = blocks::name(state).and_then(items::id)
        {
            self.spawn_dropped_item(position, ItemStack::new(item, 1));
            self.mobs.get_mut(&id).unwrap().set_carried_block(None);
        }
    }
}
