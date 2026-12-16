//! Vanilla synced fields in samples-60 and samples-70/behavior_pack/entities.
//! No arbitrary client-written values. Names are used for changes (182), and
//! numeric indices follow the same ordered declarations sent on login (165).
use crate::{Conn, ConnError};
use composter_bedrock_protocol::packets::{
    ChangeMobProperty, EntityProperties, OverrideUpdate, PlayerUpdateEntityOverrides,
};
use composter_core::session::{ChickenVariant, ExtraValue, MobDisplayOverride, MobState, SpeciesPose};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Natural {
    None,
    Bee(bool),
    Climate(ChickenVariant),
    HappyGhast(bool),
    Armadillo(u8),
    Copper { oxidation: u8, interaction: u8 },
    Creaking(u8),
    Nautilus(u8),
}

const CLIMATES: [&str; 3] = ["temperate", "warm", "cold"];
const ARMADILLO: [&str; 5] = [
    "unrolled",
    "rolled_up",
    "rolled_up_peeking",
    "rolled_up_relaxing",
    "rolled_up_unrolling",
];
const COPPER: [&str; 4] = ["unoxidized", "exposed", "weathered", "oxidized"];
const CHEST: [&str; 5] = ["none", "take", "take_fail", "put", "put_fail"];
const CREAKING: [&str; 5] = [
    "neutral",
    "hostile_observed",
    "hostile_unobserved",
    "twitching",
    "crumbling",
];

// SyncActorProperty uses a compound with string type and an ordered list
// of definitions. Indices are assigned in this list, not by hashing the key.
// Layout: GeyserEntityProperties.toNbtMap and PropertyType.nbtMap; values
// and per-version differences: the two official vanilla behavior packs.
use composter_bedrock_protocol::ProtocolVersion;
use composter_bedrock_protocol::packets::SyncActorProperty;
use composter_nbt::{Compound, Tag};

fn boolean(name: &str) -> Tag {
    Tag::Compound(Compound::new().with("name", name).with("type", 2_i32))
}

fn enumeration(name: &str, choices: &[&str]) -> Tag {
    let list = choices
        .iter()
        .map(|s| Tag::String((*s).to_owned()))
        .collect();
    Tag::Compound(
        Compound::new()
            .with("name", name)
            .with("type", 3_i32)
            .with("enum", Tag::List(list)),
    )
}

fn actor(name: &str, fields: Vec<Tag>) -> SyncActorProperty {
    SyncActorProperty {
        properties: Compound::new()
            .with("type", name)
            .with("properties", Tag::List(fields)),
    }
}

pub(crate) fn definitions(version: ProtocolVersion) -> Vec<SyncActorProperty> {
    let climate = || enumeration("minecraft:climate_variant", &CLIMATES);
    let sound = |choices: &[&str]| enumeration("minecraft:sound_variant", choices);
    let mut sulfur = vec![
        "none",
        "bouncy",
        "regular",
        "slow_bouncy",
        "slow_flat",
        "fast_flat",
        "light",
        "fast_sliding",
        "slow_sliding",
        "sticky",
        "high_resistance",
        "explosive",
        "hot",
    ];
    if version.at_least(ProtocolVersion::V2259) {
        sulfur.push("cold");
    }
    let mut registry = vec![
        actor(
            "minecraft:armadillo",
            vec![enumeration("minecraft:armadillo_state", &ARMADILLO)],
        ),
        actor("minecraft:bee", vec![boolean("minecraft:has_nectar")]),
        actor("minecraft:cat", vec![sound(&["default", "royal"])]),
        actor(
            "minecraft:chicken",
            vec![climate(), sound(&["default", "picky"])],
        ),
        actor(
            "minecraft:copper_golem",
            vec![
                enumeration("minecraft:oxidation_level", &COPPER),
                enumeration("minecraft:chest_interaction", &CHEST),
                boolean("minecraft:has_flower"),
            ],
        ),
        actor(
            "minecraft:cow",
            vec![climate(), sound(&["default", "moody"])],
        ),
        actor(
            "minecraft:creaking",
            vec![
                Tag::Compound(
                    Compound::new()
                        .with("name", "minecraft:creaking_swaying_ticks")
                        .with("type", 0_i32)
                        .with("min", 0_i32)
                        .with("max", 6_i32),
                ),
                enumeration("minecraft:creaking_state", &CREAKING),
            ],
        ),
        actor("minecraft:egg", vec![climate()]),
        actor("minecraft:happy_ghast", vec![boolean("minecraft:can_move")]),
        actor(
            "minecraft:pig",
            vec![climate(), sound(&["default", "big", "mini"])],
        ),
        actor(
            "minecraft:sulfur_cube",
            vec![enumeration("minecraft:sulfur_cube_archetype", &sulfur)],
        ),
        actor(
            "minecraft:wolf",
            vec![sound(&[
                "default", "big", "cute", "grumpy", "mad", "puglin", "sad",
            ])],
        ),
        actor(
            "minecraft:zombie_nautilus",
            vec![enumeration("minecraft:variant", &NAUTILUS)],
        ),
    ];
    if version.at_least(ProtocolVersion::V2259) {
        registry.push(actor(
            "minecraft:frostbite",
            vec![boolean("minecraft:is_ranged_mode")],
        ));
    }
    registry
}

const NAUTILUS: [&str; 2] = ["default", "coral"];

fn climate(variant: ChickenVariant) -> u8 {
    match variant {
        ChickenVariant::Temperate => 0,
        ChickenVariant::Warm => 1,
        ChickenVariant::Cold => 2,
    }
}

impl Natural {
    fn read(mob: &MobState) -> Self {
        let extra = |class, field| {
            mob.pose
                .extra
                .iter()
                .flatten()
                .find(|e| e.class == class && e.field == field)
                .map(|e| e.value)
        };
        match composter_data::entities::bedrock_mob_name(mob.kind) {
            Some("minecraft:bee") => match mob.pose.species {
                SpeciesPose::Flags(flags) => Self::Bee(flags & 8 != 0),
                _ => Self::None,
            },
            Some("minecraft:chicken") => mob.chicken_variant.map_or(Self::None, Self::Climate),
            Some("minecraft:happy_ghast") => match extra("HappyGhast", "STAYS_STILL") {
                Some(ExtraValue::Bool(still)) => Self::HappyGhast(!still),
                _ => Self::None,
            },
            Some(name @ ("minecraft:cow" | "minecraft:pig")) => {
                let class = if name == "minecraft:cow" {
                    "Cow"
                } else {
                    "Pig"
                };
                match extra(class, "DATA_VARIANT_ID") {
                    Some(ExtraValue::Registry(0)) => Self::Climate(ChickenVariant::Cold),
                    Some(ExtraValue::Registry(1)) => Self::Climate(ChickenVariant::Temperate),
                    Some(ExtraValue::Registry(2)) => Self::Climate(ChickenVariant::Warm),
                    _ => Self::None,
                }
            }
            Some("minecraft:armadillo") => match mob.pose.species {
                SpeciesPose::State(0) => Self::Armadillo(0),
                SpeciesPose::State(1 | 2) => Self::Armadillo(1),
                SpeciesPose::State(3) => Self::Armadillo(4),
                _ => Self::None,
            },
            Some("minecraft:copper_golem") => {
                match (
                    extra("CopperGolem", "DATA_WEATHER_STATE"),
                    extra("CopperGolem", "COPPER_GOLEM_STATE"),
                ) {
                    (
                        Some(ExtraValue::Registry(stage @ 0..=3)),
                        Some(ExtraValue::Registry(state @ 0..=4)),
                    ) => Self::Copper {
                        oxidation: stage as u8,
                        interaction: state as u8,
                    },
                    _ => Self::None,
                }
            }
            Some("minecraft:zombie_nautilus") => match extra("ZombieNautilus", "DATA_VARIANT_ID") {
                Some(ExtraValue::Registry(index @ 0..=1)) => Self::Nautilus(index as u8),
                _ => Self::None,
            },
            Some("minecraft:creaking") => {
                let flag = |key| extra("Creaking", key) == Some(ExtraValue::Bool(true));
                Self::Creaking(if flag("IS_TEARING_DOWN") {
                    4
                } else if !flag("IS_ACTIVE") {
                    0
                } else if !flag("CAN_MOVE") {
                    1
                } else {
                    2
                })
            }
            _ => Self::None,
        }
    }

    fn initial(self) -> EntityProperties {
        let ints = match self {
            Self::Bee(b) | Self::HappyGhast(b) => vec![(0, i32::from(b))],
            Self::Climate(v) => vec![(0, i32::from(climate(v)))],
            Self::Armadillo(s) | Self::Nautilus(s) => vec![(0, i32::from(s))],
            Self::Copper {
                oxidation,
                interaction,
            } => vec![(0, i32::from(oxidation)), (1, i32::from(interaction))],
            Self::Creaking(s) => vec![(1, i32::from(s))],
            Self::None => return EntityProperties::default(),
        };
        EntityProperties {
            ints,
            floats: Vec::new(),
        }
    }

    fn send(self, id: i32, previous: Self, conn: &mut Conn) -> Result<(), ConnError> {
        if self == previous {
            return Ok(());
        }
        let named = |property: &str, value: &str| ChangeMobProperty {
            entity_unique_id: i64::from(id),
            property: property.to_owned(),
            string_value: value.to_owned(),
            ..Default::default()
        };
        match self {
            Self::None => {}
            Self::HappyGhast(value) => conn.queue(ChangeMobProperty {
                bool_value: value,
                ..named("minecraft:can_move", "")
            })?,
            Self::Bee(value) => conn.queue(ChangeMobProperty {
                bool_value: value,
                ..named("minecraft:has_nectar", "")
            })?,
            Self::Climate(variant) => conn.queue(named(
                "minecraft:climate_variant",
                CLIMATES[climate(variant) as usize],
            ))?,
            Self::Armadillo(state) => conn.queue(named(
                "minecraft:armadillo_state",
                ARMADILLO[state as usize],
            ))?,
            Self::Nautilus(v) => conn.queue(named("minecraft:variant", NAUTILUS[v as usize]))?,
            Self::Creaking(state) => {
                conn.queue(named("minecraft:creaking_state", CREAKING[state as usize]))?
            }
            Self::Copper {
                oxidation,
                interaction,
            } => {
                if !matches!(previous, Self::Copper { oxidation: prev, .. } if prev == oxidation) {
                    conn.queue(named(
                        "minecraft:oxidation_level",
                        COPPER[oxidation as usize],
                    ))?;
                }
                if !matches!(previous, Self::Copper { interaction: prev, .. } if prev == interaction)
                {
                    conn.queue(named(
                        "minecraft:chest_interaction",
                        CHEST[interaction as usize],
                    ))?;
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sound {
    slot: u32,
    index: i32,
    name: &'static str,
}

fn sound(mob: &MobState) -> Option<Sound> {
    let field = mob
        .pose
        .extra
        .iter()
        .flatten()
        .find(|e| e.field == "DATA_SOUND_VARIANT_ID")?;
    let ExtraValue::Registry(java) = field.value else {
        return None;
    };
    let (slot, table): (u32, &[(i32, &str)]) = match field.class {
        "Cat" => (0, &[(0, "default"), (1, "royal")]),
        "Chicken" => (1, &[(0, "default"), (1, "picky")]),
        "Cow" => (1, &[(0, "default"), (1, "moody")]),
        "Pig" => (1, &[(1, "big"), (0, "default"), (2, "mini")]),
        "Wolf" => (
            0,
            &[
                (4, "mad"),
                (1, "big"),
                (0, "default"),
                (2, "cute"),
                (3, "grumpy"),
                (5, "puglin"),
                (6, "sad"),
            ],
        ),
        _ => return None,
    };
    let &(index, name) = table.get(usize::try_from(java).ok()?)?;
    Some(Sound { slot, index, name })
}

/// Stored on ShownKind::Mob, so a new watcher, disconnect, or dimension
/// transition cannot inherit another viewer's overlay or cached base state.
pub(crate) struct Display {
    natural: Natural,
    sound: Option<Sound>,
    overlay: Option<i32>,
}

impl Display {
    pub(crate) fn new(mob: &MobState) -> Self {
        Self {
            natural: Natural::read(mob),
            sound: sound(mob),
            overlay: None,
        }
    }

    pub(crate) fn initial(&self) -> EntityProperties {
        let mut properties = self.natural.initial();
        if let Some(s) = self.sound {
            properties.ints.push((s.slot, s.index));
        }
        properties
    }

    pub(crate) fn update(
        &mut self,
        id: i32,
        mob: &MobState,
        conn: &mut Conn,
    ) -> Result<(), ConnError> {
        let next_sound = sound(mob);
        if let Some(s) = next_sound
            && next_sound != self.sound
        {
            // A climate overlay never hides sound changes on a different index.
            conn.queue(ChangeMobProperty {
                entity_unique_id: i64::from(id),
                property: "minecraft:sound_variant".into(),
                string_value: s.name.into(),
                ..Default::default()
            })?;
        }
        self.sound = next_sound;
        let previous = std::mem::replace(&mut self.natural, Natural::read(mob));
        if self.overlay.is_none() {
            self.natural.send(id, previous, conn)?;
        }
        Ok(())
    }

    fn packet(id: i32, update: OverrideUpdate) -> PlayerUpdateEntityOverrides {
        PlayerUpdateEntityOverrides {
            entity_unique_id: i64::from(id),
            property_index: 0,
            update,
        }
    }

    pub(crate) fn change(
        &mut self,
        id: i32,
        change: MobDisplayOverride,
        conn: &mut Conn,
    ) -> Result<(), ConnError> {
        use MobDisplayOverride as D;
        let value = match (self.natural, change) {
            (Natural::Bee(_), D::BeeNectar(value)) => value.map(i32::from),
            (Natural::Climate(_), D::ChickenClimate(value)) => value.map(|v| i32::from(climate(v))),
            (Natural::Bee(_) | Natural::Climate(_), D::Clear) => None,
            _ => return Ok(()),
        };
        if self.overlay == value {
            return Ok(());
        }
        let op = match value {
            Some(n) => OverrideUpdate::Int(n),
            None if change == D::Clear => OverrideUpdate::Clear,
            None => OverrideUpdate::Remove,
        };
        conn.queue(Self::packet(id, op))?;
        self.overlay = value;
        if value.is_none() {
            // Authoritative changes were hidden from this viewer; replay the latest one.
            self.natural.send(id, Natural::None, conn)?;
        }
        Ok(())
    }

    pub(crate) fn retire(&self, id: i32, conn: &mut Conn) -> Result<(), ConnError> {
        if self.overlay.is_some() {
            conn.queue(Self::packet(id, OverrideUpdate::Clear))?;
        }
        Ok(())
    }
}
