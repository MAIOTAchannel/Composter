//! Hostile and neutral species added after the spider family: the skeletons, the nether mobs,
//! the illagers, the guardians, the phantom and the golems (see `docs/parity/game/MOBS-2.md`).
//!
//! This file holds what they share: the species table, the saved state, equipment kept in the
//! entity's `equipment` compound, the generic melee goal, target selection, loot, natural
//! spawn rules and the entity conversions (piglin to zombified piglin, zombie villager to
//! villager). The species themselves live in the sibling files.

use composter_data::spawns::Category;
use composter_data::{blocks, entities, items};
use composter_nbt::{Compound, Tag};
use composter_world::{BlockPos, Difficulty, EffectInstance, EntityCommon};
use uuid::Uuid;

use super::Mob;
use super::species::{Prey, Walk, dist2};
use super::villager;
use crate::extension::DamageCause;
use crate::game::Game;
use crate::game::effects::Target;
use crate::game::rng::Rng;
use crate::session::{CHEST_SLOT, FEET_SLOT, HEAD_SLOT, ItemStack, LEGS_SLOT, Position};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum Behavior {
    Skeleton,
    Stray,
    Bogged,
    Parched,
    Illusioner,
    Creaking,
    WitherSkeleton,
    Blaze,
    Ghast,
    MagmaCube,
    ZombifiedPiglin,
    Piglin,
    PiglinBrute,
    Hoglin,
    Zoglin,
    ZombieVillager,
    Silverfish,
    Endermite,
    Guardian,
    ElderGuardian,
    Phantom,
    Pillager,
    Vindicator,
    Evoker,
    Vex,
    Ravager,
    IronGolem,
    SnowGolem,
}

impl Behavior {
    pub(in crate::game) fn from_name(name: &str) -> Option<Behavior> {
        Some(match name {
            "minecraft:skeleton" => Behavior::Skeleton,
            "minecraft:stray" => Behavior::Stray,
            "minecraft:bogged" => Behavior::Bogged,
            "minecraft:parched" => Behavior::Parched,
            "minecraft:illusioner" => Behavior::Illusioner,
            "minecraft:creaking" => Behavior::Creaking,
            "minecraft:wither_skeleton" => Behavior::WitherSkeleton,
            "minecraft:blaze" => Behavior::Blaze,
            "minecraft:ghast" => Behavior::Ghast,
            "minecraft:magma_cube" => Behavior::MagmaCube,
            "minecraft:zombified_piglin" => Behavior::ZombifiedPiglin,
            "minecraft:piglin" => Behavior::Piglin,
            "minecraft:piglin_brute" => Behavior::PiglinBrute,
            "minecraft:hoglin" => Behavior::Hoglin,
            "minecraft:zoglin" => Behavior::Zoglin,
            "minecraft:zombie_villager" => Behavior::ZombieVillager,
            "minecraft:silverfish" => Behavior::Silverfish,
            "minecraft:endermite" => Behavior::Endermite,
            "minecraft:guardian" => Behavior::Guardian,
            "minecraft:elder_guardian" => Behavior::ElderGuardian,
            "minecraft:phantom" => Behavior::Phantom,
            "minecraft:pillager" => Behavior::Pillager,
            "minecraft:vindicator" => Behavior::Vindicator,
            "minecraft:evoker" => Behavior::Evoker,
            "minecraft:vex" => Behavior::Vex,
            "minecraft:ravager" => Behavior::Ravager,
            "minecraft:iron_golem" => Behavior::IronGolem,
            "minecraft:snow_golem" => Behavior::SnowGolem,
            _ => return None,
        })
    }

    /// The golems are persistent and never counted against a spawn cap (`MobCategory.MISC`
    /// has no cap and no despawning here).
    pub(in crate::game) fn category(self) -> Category {
        match self {
            Behavior::IronGolem | Behavior::SnowGolem => Category::Creature,
            _ => Category::Monster,
        }
    }
}

/// Per-mob state of these species. Only the fields written by [`Mob::store_behavior`] survive a
/// save; the rest is the goals' working state.
#[derive(Default, Clone, Debug)]
pub(in crate::game) struct Beh {
    /// Allay state.
    pub allay: super::allay::AllayState,
    /// Parrot state.
    pub parrot: super::parrot::ParrotState,
    /// `Cat.hissCountdown` as the tick it ends, and a swooping phantom's next cat search.
    pub hiss_until: u64,
    pub cat_search_tick: u64,
    /// Goat ram state.
    pub goat: super::goat::GoatState,
    /// Breeze target and behaviour state.
    pub breeze: super::breeze::BreezeState,
    /// Shulker target, attack and peek state.
    pub shulker: super::shulker::ShulkerState,
    /// Transient state of the animals of `fauna.rs`.
    pub fauna: super::fauna::FaunaState,
    /// The mob's own random source (seeded by its uuid), for the species whose goals roll
    /// every tick.
    pub rng: Option<Rng>,
    /// `AngryAt`: the player a neutral mob is angry at.
    pub angry_at: Option<Uuid>,
    /// The anger was noticed (group alert sent) for the current provocation.
    pub alerted: bool,
    /// `TimeInOverworld` (piglins, hoglins).
    pub time_in_overworld: u32,
    /// `IsImmuneToZombification`.
    pub immune_zombification: bool,
    /// `PlayerCreated` (golems).
    pub player_created: bool,
    /// `ConversionTime` of a zombie villager: ticks until it is cured, 0 when it is not.
    pub conversion: i32,
    /// `LifeTicks` of a vex, `None` for unlimited.
    pub life_ticks: Option<i32>,
    pub age: u32,
    /// Ticks until the next attack of the ranged goals.
    pub attack_time: i32,
    pub see_time: i32,
    pub strafe_time: i32,
    pub clockwise: bool,
    pub backwards: bool,
    /// Ticks the bow or crossbow has been drawn; `None` when it is not.
    pub drawing: Option<i32>,
    /// `RangedCrossbowAttackGoal` state of a pillager.
    pub crossbow: CrossbowState,
    /// Ticks the loaded crossbow waits before it fires (`attackDelay`).
    pub attack_delay: i32,
    /// `Mob.isAggressive`, set while a ranged goal runs.
    pub aggressive: bool,
    /// What the clients were last told the mob holds and wears, in `EQUIPMENT_ORDER`.
    pub equip_synced: [Option<crate::session::ItemStack>; 8],
    /// Creaking: active and frozen.
    pub creaking: super::creaking::CreakingState,
    /// Ghast and blaze: attack charge and step.
    pub charge: i32,
    pub step: u32,
    /// Guardian laser warm-up, evoker spell time.
    pub warmup: i32,
    /// The entity the guardian's beam is on (a player index is not stable, so the uuid).
    pub beam_target: Option<Uuid>,
    pub cooldown: i32,
    pub summon_cooldown: i32,
    /// Evoker's non-combat spell: a remembered sheep, channel and start-to-start delay.
    pub wololo_target: Option<i32>,
    pub wololo_cast: u8,
    pub wololo_cooldown: u8,
    /// Ticks a piglin admires a gold ingot before it throws its barter.
    pub admiring: u32,
    pub admire_for: Option<Uuid>,
    /// The admired item is barter currency (a gold ingot), not just a loved item.
    pub admire_barter: bool,
    /// `HUNTED_RECENTLY` until this tick and the hoglin (entity id) being hunted.
    pub hunted_until: u64,
    pub hunt_target: Option<i32>,
    /// Ravager: ticks stunned; roars when it ends.
    pub stunned: i32,
    /// Flying mobs: the point they drift towards.
    pub dest: Option<[f64; 3]>,
    pub swoop: u8,
    /// The evoker (entity id) that summoned a vex.
    pub owner: Option<i32>,
    /// `Raider.raid` (the raid id), `wave`, `canJoinRaid` and `ticksOutsideRaid`.
    pub raid_id: Option<i32>,
    pub wave: i32,
    pub can_join_raid: bool,
    pub ticks_outside_raid: i32,
    /// `PatrollingMonster`: `PatrolLeader`, `Patrolling`, `patrol_target`.
    pub patrol_leader: bool,
    pub patrolling: bool,
    pub patrol_target: Option<[i32; 3]>,
    /// The point 10 blocks ahead the patrol currently walks to (`LongDistancePatrolGoal`).
    pub patrol_dest: Option<[f64; 3]>,
    pub patrol_dest_at: u64,
}

/// `RangedCrossbowAttackGoal.CrossbowState`.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum CrossbowState {
    #[default]
    Uncharged,
    Charging,
    Charged,
    ReadyToAttack,
}

/// The zombie family (`Zombie` and its subclasses): babies stay babies.
pub(in crate::game) fn is_zombie_kind(name: &str) -> bool {
    matches!(
        name,
        "minecraft:zombie"
            | "minecraft:husk"
            | "minecraft:drowned"
            | "minecraft:zombie_villager"
            | "minecraft:zombified_piglin"
    )
}

impl Beh {
    /// The arm state the clients show.
    pub(in crate::game) fn pose(&self) -> crate::session::MobPose {
        crate::session::MobPose {
            using_item: self.drawing.is_some(),
            aggressive: self.aggressive,
            charging_crossbow: self.crossbow == CrossbowState::Charging,
            ..Default::default()
        }
    }
}

/// A target of a melee or ranged attack that is not a player.
#[derive(Clone, Copy, Debug)]
pub(super) struct MobFoe {
    pub id: i32,
    pub position: Position,
    pub height: f64,
}

impl Mob {
    pub(in crate::game) fn behavior(&self) -> Option<Behavior> {
        Behavior::from_name(self.name)
    }

    /// `fireImmune` entity types among the ones simulated.
    pub(in crate::game) fn fire_immune(&self) -> bool {
        matches!(
            self.name,
            "minecraft:blaze"
                | "minecraft:ghast"
                | "minecraft:magma_cube"
                | "minecraft:wither_skeleton"
                | "minecraft:zombified_piglin"
                | "minecraft:warden"
        )
    }

    /// The item id kept in an equipment slot (`mainhand`, `head`, ...).
    pub(in crate::game) fn equipment(&self, slot: &str) -> Option<&str> {
        match self.common.extra.get("equipment")? {
            Tag::Compound(c) => match c.get(slot)? {
                Tag::Compound(item) => item.get_str("id"),
                _ => None,
            },
            _ => None,
        }
    }

    /// What the mob holds and wears as item stacks, in `EQUIPMENT_ORDER`. A pillager's loaded
    /// crossbow carries its arrow so clients draw it ready.
    pub(in crate::game) fn equipment_stacks(&self) -> [Option<crate::session::ItemStack>; 8] {
        const SLOTS: [&str; 8] = [
            "mainhand", "offhand", "feet", "legs", "chest", "head", "body", "saddle",
        ];
        let loaded = matches!(
            self.beh.crossbow,
            CrossbowState::Charged | CrossbowState::ReadyToAttack
        );
        SLOTS.map(|slot| {
            let name = self.equipment(slot)?;
            let mut stack = crate::session::ItemStack::new(items::id(name)?, 1);
            if slot == "mainhand"
                && loaded
                && name == "minecraft:crossbow"
                && let Some(arrow) = items::id("minecraft:arrow")
            {
                crate::charged::set_charged_projectiles(
                    &mut stack,
                    &[crate::charged::ChargedProjectile {
                        stack: crate::session::ItemStack::new(arrow, 1),
                        intangible: false,
                    }],
                );
            }
            Some(stack)
        })
    }

    /// Cows, mooshrooms, sheep, pigs and chickens (the animals with an age).
    pub(in crate::game) fn is_ageable_animal(&self) -> bool {
        self.food().is_some() || super::wildlife::ageable(self.name)
    }

    /// An animal that was born a baby (`setAge(-24000)`).
    pub(in crate::game) fn make_baby(&mut self) {
        self.baby_ticks = super::BABY_TICKS;
    }

    /// `Zombie.setBaby(true)`: a permanent baby that moves 50 % faster
    /// (`SPEED_MODIFIER_BABY`, +0.5 as a multiplier of the base).
    pub(in crate::game) fn make_baby_zombie(&mut self) {
        if self.baby_ticks == 0 {
            self.baby_ticks = 1;
            self.attributes.speed *= 1.5;
        }
    }

    pub(in crate::game) fn has_helmet(&self) -> bool {
        self.equipment("head").is_some()
    }

    pub(in crate::game) fn set_equipment(&mut self, slot: &str, item: &str) {
        let mut slots = match self.common.extra.get("equipment") {
            Some(Tag::Compound(c)) => c.clone(),
            _ => Compound::new(),
        };
        slots.insert(
            slot,
            Tag::Compound(Compound::new().with("id", item).with("count", Tag::Int(1))),
        );
        self.common.extra.insert("equipment", Tag::Compound(slots));
    }

    pub(in crate::game) fn holds(&self, item: &str) -> bool {
        self.equipment("mainhand") == Some(item)
    }

    /// Damage of a melee hit: the attribute plus what the held weapon adds.
    pub(in crate::game) fn melee_damage(&self) -> f32 {
        let weapon = self
            .equipment("mainhand")
            .and_then(items::id)
            .and_then(items::attack)
            .map_or(0.0, |a| a.damage);
        self.attributes.damage + weapon
    }

    /// Default equipment (`populateDefaultEquipmentSlots`) of a new mob.
    pub(super) fn init_behavior(&mut self, rng: &mut Rng) {
        let weapon = match self.name {
            "minecraft:skeleton" | "minecraft:stray" | "minecraft:bogged" | "minecraft:parched" => {
                Some("minecraft:bow")
            }
            "minecraft:wither_skeleton" => Some("minecraft:stone_sword"),
            "minecraft:zombified_piglin" | "minecraft:piglin" => Some("minecraft:golden_sword"),
            "minecraft:pillager" => Some("minecraft:crossbow"),
            "minecraft:illusioner" => Some("minecraft:bow"),
            "minecraft:vindicator" => Some("minecraft:iron_axe"),
            "minecraft:piglin_brute" => Some("minecraft:golden_axe"),
            _ => None,
        };
        if let Some(weapon) = weapon {
            self.set_equipment("mainhand", weapon);
        }
        if self.name == "minecraft:vex" {
            self.set_equipment("mainhand", "minecraft:iron_sword");
        }
        if self.behavior().is_some() {
            self.beh.attack_time = rng.below(20) as i32;
        }
        if matches!(
            self.behavior(),
            Some(Behavior::IronGolem | Behavior::SnowGolem)
        ) {
            self.persistence_required = true;
        }
    }

    /// Writes the saved fields (`AngerTime`, `AngryAt`, `TimeInOverworld`,
    /// `IsImmuneToZombification`, `PlayerCreated`, `ConversionTime`, `LifeTicks`).
    pub(super) fn store_behavior(&self, now: u64, common: &mut EntityCommon) {
        if is_zombie_kind(self.name) {
            common.extra.0.insert(
                "IsBaby".into(),
                Tag::Byte(u8::from(self.baby_ticks > 0) as i8),
            );
        }
        if self.name == super::bee::NAME {
            self.store_bee(now, common);
        }
        let Some(b) = self.behavior() else {
            return;
        };
        let extra = &mut common.extra.0;
        let b_ = &self.beh;
        if matches!(
            b,
            Behavior::ZombifiedPiglin
                | Behavior::IronGolem
                | Behavior::Hoglin
                | Behavior::Piglin
                | Behavior::PiglinBrute
        ) {
            let remaining = self
                .ai
                .provoked_until
                .saturating_sub(now)
                .min(i32::MAX as u64);
            extra.insert("AngerTime".into(), Tag::Int(remaining as i32));
            match b_.angry_at {
                Some(uuid) if remaining > 0 => {
                    let (hi, lo) = uuid.as_u64_pair();
                    extra.insert(
                        "AngryAt".into(),
                        Tag::IntArray(vec![
                            (hi >> 32) as i32,
                            hi as i32,
                            (lo >> 32) as i32,
                            lo as i32,
                        ]),
                    );
                }
                _ => {
                    extra.remove("AngryAt");
                }
            }
        }
        if matches!(b, Behavior::Piglin | Behavior::PiglinBrute | Behavior::Hoglin) {
            extra.insert(
                "TimeInOverworld".into(),
                Tag::Int(b_.time_in_overworld.min(i32::MAX as u32) as i32),
            );
            extra.insert(
                "IsImmuneToZombification".into(),
                Tag::Byte(i8::from(b_.immune_zombification)),
            );
        }
        if b == Behavior::IronGolem {
            extra.insert(
                "PlayerCreated".into(),
                Tag::Byte(i8::from(b_.player_created)),
            );
        }
        if b == Behavior::ZombieVillager {
            extra.insert(
                "ConversionTime".into(),
                Tag::Int(if b_.conversion > 0 { b_.conversion } else { -1 }),
            );
        }
        if b == Behavior::Vex
            && let Some(life) = b_.life_ticks
        {
            extra.insert("life_ticks".into(), Tag::Int(life));
        }
        if super::raids::is_raider_kind(self.name) {
            extra.insert("Wave".into(), Tag::Int(b_.wave));
            extra.insert("CanJoinRaid".into(), Tag::Byte(i8::from(b_.can_join_raid)));
            match b_.raid_id {
                Some(id) => {
                    extra.insert("RaidId".into(), Tag::Int(id));
                }
                None => {
                    extra.remove("RaidId");
                }
            }
            extra.insert("PatrolLeader".into(), Tag::Byte(i8::from(b_.patrol_leader)));
            extra.insert("Patrolling".into(), Tag::Byte(i8::from(b_.patrolling)));
            match b_.patrol_target {
                Some(t) => {
                    extra.insert("patrol_target".into(), Tag::IntArray(t.to_vec()));
                }
                None => {
                    extra.remove("patrol_target");
                }
            }
        }
    }

    /// Reads those fields back (they stay in `extra` so that the next save sees them).
    pub(super) fn load_behavior(&mut self, now: u64) {
        let extra = &self.common.extra.0;
        let int = |key: &str| match extra.get(key) {
            Some(Tag::Int(v)) => Some(*v),
            Some(Tag::Short(v)) => Some(i32::from(*v)),
            Some(Tag::Byte(v)) => Some(i32::from(*v)),
            _ => None,
        };
        if let Some(anger) = int("AngerTime").filter(|v| *v > 0) {
            self.ai.provoked_until = now + anger as u64;
        }
        if let Some(Tag::IntArray(a)) = extra.get("AngryAt")
            && a.len() == 4
        {
            let hi = (u64::from(a[0] as u32) << 32) | u64::from(a[1] as u32);
            let lo = (u64::from(a[2] as u32) << 32) | u64::from(a[3] as u32);
            self.beh.angry_at = Some(Uuid::from_u64_pair(hi, lo));
            self.beh.alerted = true;
        }
        let baby_zombie = is_zombie_kind(self.name) && int("IsBaby") == Some(1);
        self.beh.time_in_overworld = int("TimeInOverworld").unwrap_or(0).max(0) as u32;
        self.beh.immune_zombification = int("IsImmuneToZombification") == Some(1);
        self.beh.player_created = int("PlayerCreated") == Some(1);
        self.beh.conversion = int("ConversionTime").unwrap_or(-1).max(0);
        self.beh.life_ticks = int("life_ticks");
        if super::raids::is_raider_kind(self.name) {
            self.beh.wave = int("Wave").unwrap_or(0);
            self.beh.can_join_raid = int("CanJoinRaid") == Some(1);
            self.beh.raid_id = int("RaidId");
            self.beh.patrol_leader = int("PatrolLeader") == Some(1);
            self.beh.patrolling = int("Patrolling") == Some(1);
            self.beh.patrol_target = match extra.get("patrol_target") {
                Some(Tag::IntArray(a)) if a.len() == 3 => Some([a[0], a[1], a[2]]),
                _ => None,
            };
        }
        if baby_zombie {
            self.make_baby_zombie();
        }
    }
}

// ---- loot ----

struct Drop {
    item: &'static str,
    min: i32,
    max: i32,
    /// Chance of the pool, 1.0 for always.
    chance: f32,
    /// `killed_by_player` condition.
    player: bool,
}

macro_rules! drop {
    ($item:expr, $min:expr, $max:expr) => {
        Drop {
            item: $item,
            min: $min,
            max: $max,
            chance: 1.0,
            player: false,
        }
    };
}

macro_rules! rare {
    ($item:expr, $chance:expr, $player:expr) => {
        Drop {
            item: $item,
            min: 1,
            max: 1,
            chance: $chance,
            player: $player,
        }
    };
}

fn loot_table(name: &str) -> &'static [Drop] {
    match name {
        "minecraft:skeleton" | "minecraft:stray" | "minecraft:bogged" | "minecraft:parched" => &[
            drop!("minecraft:arrow", 0, 2),
            drop!("minecraft:bone", 0, 2),
        ],
        "minecraft:wither_skeleton" => &[
            drop!("minecraft:coal", -1, 1),
            drop!("minecraft:bone", 0, 2),
            rare!("minecraft:wither_skeleton_skull", 0.025, true),
        ],
        "minecraft:blaze" => &[Drop {
            item: "minecraft:blaze_rod",
            min: 0,
            max: 1,
            chance: 1.0,
            player: true,
        }],
        "minecraft:ghast" => &[
            drop!("minecraft:ghast_tear", 0, 1),
            drop!("minecraft:gunpowder", 0, 2),
        ],
        "minecraft:zombified_piglin" => &[
            drop!("minecraft:rotten_flesh", 0, 1),
            drop!("minecraft:gold_nugget", 0, 1),
            rare!("minecraft:gold_ingot", 0.025, true),
        ],
        "minecraft:hoglin" => &[
            drop!("minecraft:porkchop", 2, 4),
            drop!("minecraft:leather", 0, 1),
        ],
        "minecraft:zombie_villager" => &[
            drop!("minecraft:rotten_flesh", 0, 2),
            rare!("minecraft:iron_ingot", 0.025 / 3.0, true),
            rare!("minecraft:carrot", 0.025 / 3.0, true),
            rare!("minecraft:potato", 0.025 / 3.0, true),
        ],
        "minecraft:guardian" => &[
            drop!("minecraft:prismarine_shard", 0, 2),
            rare!("minecraft:cod", 0.4, false),
            rare!("minecraft:prismarine_crystals", 0.4, false),
        ],
        "minecraft:elder_guardian" => &[
            drop!("minecraft:prismarine_shard", 0, 2),
            rare!("minecraft:cod", 0.5, false),
            rare!("minecraft:prismarine_crystals", 1.0 / 3.0, false),
            rare!("minecraft:wet_sponge", 1.0, true),
        ],
        "minecraft:phantom" => &[Drop {
            item: "minecraft:phantom_membrane",
            min: 0,
            max: 1,
            chance: 1.0,
            player: true,
        }],
        "minecraft:evoker" => &[
            drop!("minecraft:totem_of_undying", 1, 1),
            Drop {
                item: "minecraft:emerald",
                min: 0,
                max: 1,
                chance: 1.0,
                player: true,
            },
        ],
        "minecraft:ravager" => &[drop!("minecraft:saddle", 1, 1)],
        "minecraft:iron_golem" => &[
            drop!("minecraft:poppy", 0, 2),
            drop!("minecraft:iron_ingot", 3, 5),
        ],
        "minecraft:snow_golem" => &[drop!("minecraft:snowball", 0, 15)],
        _ => &[],
    }
}

// ---- entity helpers ----

/// A player may be a target: Survival or Adventure, loaded, alive.
pub(super) fn hit_gold_armor(item: u32) -> bool {
    matches!(
        items::name(item),
        Some(
            "minecraft:golden_helmet"
                | "minecraft:golden_chestplate"
                | "minecraft:golden_leggings"
                | "minecraft:golden_boots"
        )
    )
}

/// The species that are `NeutralMob`s here.
const NEUTRAL: [&str; 6] = [
    "minecraft:zombified_piglin",
    "minecraft:iron_golem",
    "minecraft:wolf",
    "minecraft:bee",
    "minecraft:polar_bear",
    "minecraft:enderman",
];

impl Game {
    /// Runs `f` with the mob's own random source, created from its uuid on first use.
    pub(in crate::game) fn mob_rng<T>(&mut self, id: i32, f: impl FnOnce(&mut Rng) -> T) -> T {
        let m = self.mobs.get_mut(&id).expect("live mob");
        let seed = m.uuid.as_u128() as i64;
        f(m.beh.rng.get_or_insert_with(|| Rng::new(seed)))
    }

    /// `PiglinAi.isWearingSafeArmor`: any piece of gold armor.
    pub(super) fn wears_gold(&self, i: usize) -> bool {
        [HEAD_SLOT, CHEST_SLOT, LEGS_SLOT, FEET_SLOT]
            .iter()
            .any(|&slot| {
                self.players[i].inventory[usize::from(slot)]
                    .as_ref()
                    .is_some_and(|s| hit_gold_armor(s.item))
            })
    }

    /// Items a dying mob of these species leaves. `size` is the cube size (0 for the rest).
    pub(super) fn drop_behavior_loot(
        &mut self,
        name: &str,
        position: Position,
        by_player: bool,
        size: i32,
        looting: u8,
        captain: bool,
    ) {
        if name == "minecraft:magma_cube" {
            // Only a cube of size two or more leaves magma cream.
            if size >= 2
                && let Some(item) = items::id("minecraft:magma_cream")
            {
                let mut count = self.rng.below(4) as i32 - 2;
                count += self.rng.below(u32::from(looting) + 1) as i32;
                self.drop_stack(position, item, count.max(0));
            }
            return;
        }
        // Vanilla's own entity table, through the same evaluator as `/loot`.
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        let ctx = composter_data::loot_json::JsonContext {
            killed_by_player: by_player,
            looting,
            origin: Some([position.x, position.y, position.z]),
            this_entity: Some(composter_data::loot_json::EntityInfo {
                kind: name.to_owned(),
                raid_captain: captain,
                ..Default::default()
            }),
            ..Default::default()
        };
        let rolled = {
            let mut world = crate::game::loot_items::ChunkWorld::new(&self.chunks, &mut self.maps, &*self.generator, self.dim);
            composter_data::loot_json::roll_table(&format!("entities/{short}"), &ctx, &mut world, &mut self.rng)
        };
        if let Some(rolled) = rolled {
            for stack in rolled {
                if let Some(item) = items::id(&stack.name) {
                    self.drop_stack(position, item, stack.count);
                }
            }
            return;
        }
        for d in loot_table(name) {
            // Looting adds 1 % to a rare drop and up to its level to a counted one.
            let chance = d.chance
                + if d.chance < 1.0 {
                    0.01 * f32::from(looting)
                } else {
                    0.0
                };
            if (d.player && !by_player) || (d.chance < 1.0 && self.rng.next_f32() >= chance) {
                continue;
            }
            let span = (d.max - d.min + 1).max(1) as u32;
            let mut count = d.min + self.rng.below(span) as i32;
            if looting > 0 && d.max > 1 {
                count += self.rng.below(u32::from(looting) + 1) as i32;
            }
            if let Some(item) = items::id(d.item) {
                self.drop_stack(position, item, count);
            }
        }
    }

    pub(super) fn drop_stack(&mut self, position: Position, item: u32, count: i32) {
        self.drop_stack_from(None, position, item, count);
    }

    /// [drop_stack] for an item the entity `dropper` drops itself (`EntityDropItemEvent`).
    pub(super) fn drop_stack_from(&mut self, dropper: Option<i32>, position: Position, item: u32, count: i32) {
        if count <= 0 {
            return;
        }
        let stack = ItemStack::new(item, count.min(64) as u8);
        let velocity = self.drop_velocity();
        match dropper {
            Some(dropper) => {
                self.drop_item_from(dropper, position, stack, velocity, 10);
            }
            None => {
                self.spawn_item_raw(position, stack, velocity, 10);
            }
        }
    }

    /// The nearest attackable player in `range` blocks that `keep` accepts.
    pub(in crate::game) fn nearest_player(
        &self,
        from: Position,
        range: f64,
        keep: impl Fn(&Game, &Prey) -> bool,
    ) -> Option<(Prey, f64)> {
        self.prey()
            .into_iter()
            .filter(|p| keep(self, p))
            .map(|p| {
                let d = dist2(from, p.position);
                (p, d)
            })
            .filter(|(_, d)| *d < range * range)
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// [Game::prey] for the target selection of mob `id`, without the players it `isAlliedTo`.
    pub(in crate::game) fn prey_for(&self, id: i32) -> Vec<Prey> {
        self.prey()
            .into_iter()
            .filter(|p| {
                !self.players.get(p.index).is_some_and(|pl| self.mob_allied_to_player(id, pl.profile.uuid))
            })
            .collect()
    }

    /// [nearest_player] for the player target selection of mob `id`: `NearestAttackableTargetGoal` uses
    /// `TargetingConditions.forCombat`, which refuses a player that `isAlliedTo` the mob (same scoreboard team).
    pub(in crate::game) fn nearest_player_for(
        &self,
        id: i32,
        from: Position,
        range: f64,
        keep: impl Fn(&Game, &Prey) -> bool,
    ) -> Option<(Prey, f64)> {
        self.nearest_player(from, range, |g, p| {
            keep(g, p) && !g.players.get(p.index).is_some_and(|pl| g.mob_allied_to_player(id, pl.profile.uuid))
        })
    }

    /// Living mobs within `range` that `keep` accepts, nearest first.
    pub(super) fn nearby_mobs(
        &self,
        id: i32,
        range: f64,
        keep: impl Fn(&Mob) -> bool,
    ) -> Vec<(MobFoe, f64)> {
        let from = self.mobs[&id].position;
        let mut found: Vec<_> = self
            .mobs
            .iter()
            .filter(|(other, m)| **other != id && m.alive() && keep(m))
            .map(|(&other, m)| {
                (
                    MobFoe {
                        id: other,
                        position: m.position,
                        height: m.height,
                    },
                    dist2(from, m.position),
                )
            })
            .filter(|(_, d)| *d < range * range)
            .collect();
        found.sort_by(|a, b| a.1.total_cmp(&b.1));
        found
    }

    /// `NearestAttackableTargetGoal<AbstractVillager>` of the zombies: the nearest villager or
    /// wandering trader within `range` (squared distance and position), seen or not.
    pub(in crate::game) fn villager_prey(&self, id: i32, range: f64) -> Option<(f64, Position)> {
        self.nearby_mobs(id, range, |m| {
            matches!(m.name, "minecraft:villager" | "minecraft:wandering_trader")
        })
        .into_iter()
        .next()
        .map(|(foe, d)| (d, foe.position))
    }

    /// Whether the mob has been provoked and is still angry (`NeutralMob.isAngry`).
    pub(in crate::game) fn is_angry(&self, id: i32) -> bool {
        self.mobs[&id].ai.provoked_until > self.ticks
    }

    /// `NeutralMob.isAngryAt` for player `uuid`: an angry mob is angry at the player it
    /// remembers, or at every player with `universal_anger` (or when it remembers nobody).
    pub(in crate::game) fn angry_at_player(&self, id: i32, uuid: Uuid) -> bool {
        self.is_angry(id)
            && (self.mobs[&id]
                .beh
                .angry_at
                .is_none_or(|wanted| wanted == uuid)
                || self.rule(composter_world::gamerules::Rule::UniversalAnger))
    }

    /// `ServerPlayer.tellNeutralMobsThatIDied` + `NeutralMob.playerDied`: with
    /// `forgive_dead_players` the neutral mobs within 32 x 10 x 32 blocks that were angry at
    /// the dead player calm down.
    pub(in crate::game) fn forgive_dead_player(&mut self, position: Position, uuid: Uuid) {
        if !self.rule(composter_world::gamerules::Rule::ForgiveDeadPlayers) {
            return;
        }
        let ids: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| {
                m.alive()
                    && NEUTRAL.contains(&m.name)
                    && (m.position.x - position.x).abs() <= 32.0
                    && (m.position.z - position.z).abs() <= 32.0
                    && (m.position.y - position.y).abs() <= 10.0
            })
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            if self.angry_at_player(id, uuid) {
                let m = self.mobs.get_mut(&id).unwrap();
                m.ai.provoked_until = 0;
                m.beh.angry_at = None;
                m.beh.alerted = false;
            }
        }
    }

    /// Notices a fresh provocation: remembers who to be angry at and, for the species that
    /// alert their kin (`alertOthers`), wakes every same-species mob within 32 blocks.
    pub(super) fn update_anger(&mut self, id: i32, alert_kin: bool) {
        let angry = self.is_angry(id);
        let (name, position, alerted) = {
            let m = &self.mobs[&id];
            (m.name, m.position, m.beh.alerted)
        };
        if !angry {
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.alerted = false;
            m.beh.angry_at = None;
            return;
        }
        if alerted {
            return;
        }
        let culprit = self
            .nearest_player(position, 64.0, |_, _| true)
            .map(|(p, _)| self.players[p.index].profile.uuid);
        {
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.alerted = true;
            m.beh.angry_at = culprit;
        }
        if !alert_kin {
            return;
        }
        let kin: Vec<i32> = self
            .nearby_mobs(id, 32.0, |m| m.name == name)
            .into_iter()
            .map(|(f, _)| f.id)
            .collect();
        for other in kin {
            let mut duration = 400 + u64::from(self.rng.below(380));
            // `PigZombieAngerEvent`: a plugin may calm a zombified piglin or change how long it stays angry.
            if name == "minecraft:zombified_piglin" {
                match self.pig_zombie_anger(other, culprit, duration) {
                    Some(d) => duration = d,
                    None => continue,
                }
            }
            let until = self.ticks + duration;
            let m = self.mobs.get_mut(&other).unwrap();
            if m.ai.provoked_until <= self.ticks {
                m.ai.provoked_until = until;
                m.beh.angry_at = culprit;
                m.beh.alerted = true;
            }
        }
    }

    /// Replaces a mob by another species at the same place (`Mob.convertTo`). The new mob's
    /// id is returned; the old one is gone. `reason` is the `EntityTransformEvent.TransformReason`
    /// name that is announced first; a plugin that cancels it keeps the old mob (`None` is returned).
    pub(in crate::game) fn convert_mob_because(
        &mut self,
        id: i32,
        new_name: &str,
        reason: &'static str,
    ) -> Option<i32> {
        let kind = entities::id(new_name)?;
        let carried = villager::take_conversion_data(self.mobs.get(&id)?);
        let (position, rotation, persistent, baby) = {
            let old = self.mobs.get(&id)?;
            (
                old.position,
                old.rotation,
                old.persistence_required,
                old.baby_ticks,
            )
        };
        if self.listening()
            && self.occur(
                "entity_transform",
                vec![reason.to_owned(), new_name.to_owned()],
                &mut vec![f64::from(id), position.x, position.y, position.z],
            )
        {
            return None;
        }
        let new = self.spawn_mob(kind, position)?;
        self.announce_removal(id, "TRANSFORMATION", None);
        self.mobs.remove(&id);
        let m = self.mobs.get_mut(&new)?;
        m.rotation = rotation;
        m.persistence_required = persistent;
        m.baby_ticks = baby;
        m.synced_appearance = m.appearance();
        self.apply_conversion_data(new, carried);
        Some(new)
    }

    // ---- shared goals ----

    /// Walks towards `target` (or wanders without one) and bites when within `reach`, once
    /// per `interval` ticks and with a clear line. Returns the player index and whether the
    /// bite landed.
    pub(super) fn chase_and_bite(
        &mut self,
        id: i32,
        target: Option<Prey>,
        reach: f64,
        interval: u64,
        speed: f64,
    ) -> Option<(usize, bool)> {
        let (position, mob_height, next_attack_at) = {
            let mob = &self.mobs[&id];
            (mob.position, mob.height, mob.next_attack_at)
        };
        let target = self.report_player_target(id, target);
        let mut heading = None;
        let mut swim_to = None;
        let mut attack = None;
        match target {
            Some(p) => {
                let d = dist2(position, p.position);
                if d > (reach * 0.8).powi(2) {
                    heading = Some(self.steer_heading(id, p.position, speed, true).0);
                }
                swim_to = Some(p.position.y);
                if d < reach * reach
                    && self.ticks >= next_attack_at
                    && self.clear_line(
                        [position.x, position.y + mob_height * 0.87, position.z],
                        [p.position.x, p.eye_y, p.position.z],
                    )
                {
                    attack = Some(p.index);
                }
            }
            None => heading = self.monster_stroll_heading(id),
        }
        let pace = if target.is_some() { 0.55 * speed } else { 0.30 };
        let walk_speed = f64::from(self.mobs[&id].attributes.speed) * pace;
        self.walk(
            id,
            Walk {
                heading,
                speed: walk_speed,
                swim_to,
                climber: false,
                hop: false,
            },
        );
        let index = attack?;
        let mob = self.mobs.get_mut(&id)?;
        mob.next_attack_at = self.ticks + interval;
        let (attacker, damage, from) = (mob.uuid, mob.melee_damage(), mob.position);
        let hurt = self.damage_player_from(
            index,
            DamageCause::Attack { attacker },
            damage,
            Some(from),
            false,
        );
        Some((index, hurt))
    }

    /// `MeleeAttackGoal` against another mob.
    pub(super) fn chase_and_bite_mob(
        &mut self,
        id: i32,
        foe: Option<MobFoe>,
        reach: f64,
        interval: u64,
        damage: f32,
    ) -> bool {
        let position = self.mobs[&id].position;
        let mut heading = None;
        let mut hit = false;
        match foe {
            Some(f) => {
                let d = dist2(position, f.position);
                if d > (reach * 0.8).powi(2) {
                    heading = Some(self.steer_heading(id, f.position, 1.0, true).0);
                }
                hit = d < reach * reach && self.ticks >= self.mobs[&id].next_attack_at;
            }
            None => heading = self.monster_stroll_heading(id),
        }
        let pace = if foe.is_some() { 0.55 } else { 0.30 };
        let speed = f64::from(self.mobs[&id].attributes.speed) * pace;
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
        if let (true, Some(f)) = (hit, foe) {
            let from = {
                let m = self.mobs.get_mut(&id).unwrap();
                m.next_attack_at = self.ticks + interval;
                m.position
            };
            return self.hurt_mob_by(id, f.id, from, damage);
        }
        false
    }

    /// Free flight: eases the velocity towards `goal` at `speed` blocks per tick and moves with
    /// collision (`FlyingMoveControl` in a simplified form). `faces` rotates the mob.
    pub(super) fn fly_towards(&mut self, id: i32, goal: [f64; 3], speed: f64) {
        // Flyers and swimmers with a navigation (bees, guardians, ...) follow its path.
        let goal = self.navigated_goal(id, goal);
        let (body, position, velocity) = {
            let m = &self.mobs[&id];
            (m.bbox(), m.position, m.velocity)
        };
        let d = [
            goal[0] - position.x,
            goal[1] - position.y,
            goal[2] - position.z,
        ];
        let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1.0e-6);
        let scale = speed.min(length) / length;
        let motion = [
            velocity.x * 0.8 + d[0] * scale * 0.2,
            velocity.y * 0.8 + d[1] * scale * 0.2,
            velocity.z * 0.8 + d[2] * scale * 0.2,
        ];
        self.move_with_collision(id, body, motion, false);
        let m = self.mobs.get_mut(&id).unwrap();
        // The stored velocity keeps no gravity damping.
        m.velocity.y /= 0.98;
        if motion[0].hypot(motion[2]) > 1.0e-3 {
            m.rotation.yaw = motion[2].atan2(motion[0]).to_degrees() as f32 - 90.0;
        }
    }

    pub(super) fn face(&mut self, id: i32, at: Position) {
        let m = self.mobs.get_mut(&id).unwrap();
        let (dx, dz) = (at.x - m.position.x, at.z - m.position.z);
        if dx.hypot(dz) > 1.0e-6 {
            m.rotation.yaw = dz.atan2(dx).to_degrees() as f32 - 90.0;
        }
    }

    pub(super) fn add_player_effect(&mut self, i: usize, effect: u8, duration: i32, amp: u8) {
        self.add_effect(
            Target::Player(i),
            EffectInstance::new(effect, duration, amp),
        );
    }

    /// Difficulty as the numeric id used by `14 - difficulty * 4` style formulas.
    pub(super) fn difficulty_id(&self) -> i32 {
        match self.world.difficulty {
            Difficulty::Peaceful => 0,
            Difficulty::Easy => 1,
            Difficulty::Normal => 2,
            Difficulty::Hard => 3,
        }
    }

    // ---- ticking ----

    pub(super) fn tick_behavior(&mut self, id: i32, b: Behavior) {
        self.tick_burning(id);
        let Some(mob) = self.mobs.get_mut(&id) else {
            return;
        };
        if !mob.alive() {
            return;
        }
        mob.beh.age = mob.beh.age.saturating_add(1);
        mob.beh.attack_time -= 1;
        mob.beh.cooldown = mob.beh.cooldown.saturating_sub(1);
        if matches!(
            b,
            Behavior::Pillager
                | Behavior::Vindicator
                | Behavior::Evoker
                | Behavior::Ravager
                | Behavior::Illusioner
        ) {
            // Raid membership and movement, then the patrol, when no player is near.
            if self.tick_raider(id) {
                return;
            }
            let (position, patrolling) = {
                let m = &self.mobs[&id];
                (m.position, m.beh.patrolling)
            };
            if patrolling
                && self.nearest_player(position, 32.0, |_, _| true).is_none()
                && self.tick_patrol(id)
            {
                return;
            }
        }
        match b {
            Behavior::Illusioner => self.tick_illusioner(id),
            Behavior::Creaking => self.tick_creaking(id),
            Behavior::Skeleton | Behavior::Stray | Behavior::Bogged | Behavior::Parched => {
                self.tick_skeleton(id, b)
            }
            Behavior::Pillager => self.tick_pillager(id),
            Behavior::SnowGolem => self.tick_snow_golem(id),
            Behavior::WitherSkeleton => {
                let target = self.nearest_player_for(id, self.mobs[&id].position, 16.0, |_, _| true);
                if let Some((i, true)) = self.chase_and_bite(id, target.map(|t| t.0), 2.0, 20, 1.0)
                {
                    self.add_player_effect(i, crate::game::effects::ids::WITHER, 200, 0);
                }
            }
            Behavior::Blaze => self.tick_blaze(id),
            Behavior::Ghast => self.tick_ghast(id),
            Behavior::MagmaCube => self.tick_slime(id),
            Behavior::ZombifiedPiglin => self.tick_zombified_piglin(id),
            Behavior::Piglin => self.tick_piglin(id),
            Behavior::PiglinBrute => self.tick_piglin_brute(id),
            Behavior::Hoglin => self.tick_hoglin(id),
            Behavior::Zoglin => self.tick_zoglin(id),
            Behavior::ZombieVillager => self.tick_zombie_villager(id),
            Behavior::Silverfish => self.tick_silverfish(id),
            Behavior::Endermite => self.tick_endermite(id),
            Behavior::Guardian | Behavior::ElderGuardian => self.tick_guardian(id, b),
            Behavior::Phantom => self.tick_phantom(id),
            Behavior::Vindicator => {
                let target = self.nearest_player_for(id, self.mobs[&id].position, 16.0, |_, _| true);
                // `VindicatorJohnnyAttackGoal` (target priority 4, after the players): a vindicator
                // named "Johnny" attacks every other living mob within its follow range of 12.
                let johnny = target.is_none()
                    && (self.mobs[&id].flag("Johnny")
                        || self.mobs[&id].common.custom_name().is_some_and(|n| crate::session::custom_name_text(&n) == "Johnny"));
                if johnny
                    && let Some((foe, _)) = self.nearby_mobs(id, 12.0, |m| m.health > 0.0).into_iter().next()
                {
                    let damage = self.mobs[&id].melee_damage();
                    self.chase_and_bite_mob(id, Some(foe), 2.0, 20, damage);
                } else {
                    self.chase_and_bite(id, target.map(|t| t.0), 2.0, 20, 1.15);
                }
            }
            Behavior::Evoker => self.tick_evoker(id),
            Behavior::Vex => self.tick_vex(id),
            Behavior::Ravager => self.tick_ravager(id),
            Behavior::IronGolem => self.tick_iron_golem(id),
        }
    }

    // ---- natural spawning ----

    /// `checkSpawnRules` of the species with biome spawner entries (the rest spawn through
    /// structures, raids, pearls, sleeping players or blocks).
    pub(in crate::game) fn behavior_spawn_rules(&mut self, name: &str, pos: BlockPos) -> bool {
        let peaceful = self.world.difficulty == Difficulty::Peaceful;
        let below = self
            .state_at(BlockPos::new(pos.x, pos.y - 1, pos.z))
            .and_then(blocks::name)
            .unwrap_or("");
        match name {
            "minecraft:skeleton" | "minecraft:bogged" | "minecraft:zombie_villager" => {
                !peaceful && self.is_dark_enough(pos)
            }
            // `Monster.checkSurfaceMonstersSpawnRules`: the same light test, and the sky above.
            "minecraft:stray" | "minecraft:parched" => {
                !peaceful && self.is_dark_enough(pos) && self.sees_sky(pos)
            }
            "minecraft:wither_skeleton" | "minecraft:blaze" | "minecraft:magma_cube" => !peaceful,
            "minecraft:ghast" => !peaceful && self.rng.below(20) == 0,
            "minecraft:zombified_piglin" | "minecraft:piglin" => {
                !peaceful && below != "minecraft:nether_wart_block"
            }
            "minecraft:hoglin" => below != "minecraft:nether_wart_block",
            _ => false,
        }
    }
}
