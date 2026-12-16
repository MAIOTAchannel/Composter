//! Stored entities: what a chunk's entity file holds, in a form the game can build live
//! entities from and the Anvil crate can write as vanilla NBT.
//!
//! Only the fields the server models are typed. Everything else in an entity's compound is
//! kept in [`EntityCommon::extra`] and written back unchanged, so a field this server does not
//! understand (`Tags`, `CustomName`, `equipment`, ...) survives a round trip. An
//! entity of a type the server does not know is an [`EntityData::Unknown`]: its whole compound
//! (including `id`, `Pos`, ...) is in `extra` and it is never made live.

use composter_nbt::{Compound, Tag};
use uuid::Uuid;

use crate::ItemStack;

/// Fields every entity has (`Entity.saveWithoutId`) that the server stores but does not model
/// beyond keeping them, plus the untouched rest of the compound.
#[derive(Debug, Clone, PartialEq)]
pub struct EntityCommon {
    pub fall_distance: f64,
    pub fire: i16,
    pub air: i16,
    pub invulnerable: bool,
    pub portal_cooldown: i32,
    /// `Passengers`: the entities riding this one, stored nested in it (vanilla `Entity.save`).
    pub passengers: Vec<EntityRecord>,
    /// Keys the typed fields above and [`EntityData`] do not consume.
    pub extra: Compound,
}

impl Default for EntityCommon {
    fn default() -> Self {
        Self {
            fall_distance: 0.0,
            fire: 0,
            air: 300,
            invulnerable: false,
            portal_cooldown: 0,
            passengers: Vec::new(),
            extra: Compound::new(),
        }
    }
}

impl EntityCommon {
    /// `Entity.getCustomName`: the stored `CustomName` component (a string or a compound).
    pub fn custom_name(&self) -> Option<Tag> {
        self.extra.get("CustomName").cloned()
    }

    /// `Entity.setCustomName`; `None` clears the key (`storeNullable`).
    pub fn set_custom_name(&mut self, name: Option<Tag>) {
        match name {
            Some(tag) => {
                self.extra.insert("CustomName", tag);
            }
            None => {
                self.extra.0.remove("CustomName");
            }
        }
    }

    /// `Entity.isCustomNameVisible`.
    pub fn custom_name_visible(&self) -> bool {
        matches!(self.extra.get("CustomNameVisible"), Some(Tag::Byte(b)) if *b != 0)
    }

    /// `Entity.setCustomNameVisible`: vanilla only writes the key when it is true.
    pub fn set_custom_name_visible(&mut self, visible: bool) {
        if visible {
            self.extra.insert("CustomNameVisible", true);
        } else {
            self.extra.0.remove("CustomNameVisible");
        }
    }
}

/// The species-specific part.
#[derive(Debug, Clone, PartialEq)]
pub enum EntityData {
    /// `minecraft:item`
    Item {
        stack: ItemStack,
        age: i16,
        pickup_delay: i16,
    },
    /// A living entity the server simulates (`LivingEntity`, `Mob`, `AgeableMob`, `Animal`).
    Mob {
        health: f32,
        hurt_time: i16,
        death_time: i16,
        persistence_required: bool,
        can_pick_up_loot: bool,
        /// `AgeableMob.Age` (negative: baby, positive: breeding cooldown); `None` if absent.
        age: Option<i32>,
        in_love: Option<i32>,
        /// Chicken `variant`, as a registry id.
        variant: Option<String>,
        /// Slime `Size` (the cube size minus one); `None` for every other species.
        size: Option<i32>,
    },
    /// `minecraft:snowball`, `minecraft:egg`, `minecraft:ender_pearl`
    Projectile {
        stack: ItemStack,
        owner: Option<Uuid>,
        left_owner: bool,
        has_been_shot: bool,
    },
    /// `minecraft:experience_orb`
    Orb {
        /// `Value`: the points one pickup gives.
        value: i16,
        /// `Count`: how many pickups a merged orb still gives.
        count: i32,
        /// `Age`: ticks since it was created (it despawns at 6000).
        age: i16,
        /// `Health`
        health: i16,
    },
    /// `minecraft:tnt`: `fuse` ticks to go and the blast `explosion_power` (4.0 by default).
    PrimedTnt { fuse: i16, explosion_power: f32 },
    /// `minecraft:end_crystal`: `beam_target` is the block the beam points at (`beam_target`),
    /// `show_bottom` whether the bedrock base is drawn (`ShowBottom`).
    EndCrystal {
        beam_target: Option<[i32; 3]>,
        show_bottom: bool,
    },
    /// `minecraft:falling_block` (`FallingBlockEntity`): the block it carries and how long it
    /// has been falling. The block entity data (`TileEntityData`) stays in `common.extra`.
    FallingBlock {
        state: crate::BlockState,
        time: i32,
        drop_item: bool,
        hurt_entities: bool,
        fall_hurt_amount: f32,
        fall_hurt_max: i32,
        cancel_drop: bool,
    },
    /// A boat, chest boat or minecart (`AbstractBoat`, `AbstractMinecart`): everything the
    /// species stores besides the common fields (`Items`, `Fuel`, `TNTFuse`, `Enabled`,
    /// `DisplayState`, ...) stays in `common.extra`.
    Vehicle,
    /// An item frame, glow item frame, painting or cushion (`BlockAttachedEntity`).
    Hanging(HangingData),
    /// `minecraft:armor_stand` (`ArmorStand`).
    ArmorStand(Box<ArmorStandData>),
    /// A simulated entity whose whole species state is vanilla NBT in `common.extra`:
    /// the display entities, `interaction`, `marker`, `evoker_fangs`, `leash_knot` and
    /// `ominous_item_spawner`, and area effect clouds (see [`is_special_id`]).
    Special,
    /// Not modelled: `common.extra` is the complete compound.
    Unknown,
}

/// What a hanging entity stores besides the common fields (`BlockAttachedEntity`,
/// `HangingEntity`, `ItemFrame`, `Painting`). Keys the model does not consume (`CustomName`, `Tags`,
/// ...) stay in [`EntityCommon::extra`].
#[derive(Debug, Clone, PartialEq)]
pub struct HangingData {
    /// `block_pos`: the block cell the entity occupies.
    pub block_pos: [i32; 3],
    /// The facing in the legacy byte form vanilla writes: `Facing` (3D data value, `0` down to
    /// `5` east) for a frame, `facing` (2D data value, `0` south, `1` west, `2` north, `3` east)
    /// for a painting.
    pub facing: i8,
    pub kind: HangingKind,
}

/// The species-specific part of a [`HangingData`].
#[derive(Debug, Clone, PartialEq)]
pub enum HangingKind {
    /// `minecraft:item_frame` (`glow` false) or `minecraft:glow_item_frame`.
    ItemFrame {
        glow: bool,
        /// `Item`: the framed stack (count 1).
        item: Option<ItemStack>,
        /// `ItemRotation`: eighths of a turn, `0..8`.
        rotation: u8,
        /// `ItemDropChance`.
        drop_chance: f32,
        /// `Invisible`.
        invisible: bool,
        /// `Fixed`: nothing can be taken out or turned.
        fixed: bool,
    },
    /// `minecraft:painting`: `variant` is the registry id (`minecraft:kebab`).
    Painting { variant: String },
    /// `minecraft:cushion`: `color` is the `DyeColor` id (`0` white .. `15` black).
    Cushion { color: u8 },
}

/// What an armor stand stores besides the common fields (`ArmorStand`, `LivingEntity`).
#[derive(Debug, Clone, PartialEq)]
pub struct ArmorStandData {
    /// `equipment`: main hand, off hand, feet, legs, chest and head, in that order.
    pub equipment: [Option<ItemStack>; 6],
    /// `Health`.
    pub health: f32,
    pub invisible: bool,
    pub small: bool,
    pub show_arms: bool,
    pub no_base_plate: bool,
    pub marker: bool,
    /// `DisabledSlots`: bit `slot` locks the slot, `slot + 8` forbids taking and `slot + 16`
    /// forbids putting (bits by `EquipmentSlot.getFilterBit`).
    pub disabled_slots: i32,
    /// `Pose`: head, body, left arm, right arm, left leg and right leg, in degrees.
    pub pose: [[f32; 3]; 6],
}

/// Whether `id` is an item frame, glow item frame or painting type.
pub fn is_hanging_id(id: &str) -> bool {
    matches!(
        id,
        "minecraft:item_frame"
            | "minecraft:glow_item_frame"
            | "minecraft:painting"
            | "minecraft:cushion"
    )
}

/// Whether `id` is one of the entity types stored as [`EntityData::Special`].
pub fn is_special_id(id: &str) -> bool {
    matches!(
        id,
        "minecraft:area_effect_cloud"
            | "minecraft:block_display"
            | "minecraft:item_display"
            | "minecraft:text_display"
            | "minecraft:interaction"
            | "minecraft:marker"
            | "minecraft:evoker_fangs"
            | "minecraft:leash_knot"
            | "minecraft:ominous_item_spawner"
    )
}

/// Whether `id` is a boat, chest boat, raft or minecart type.
pub fn is_vehicle_id(id: &str) -> bool {
    let Some(name) = id.strip_prefix("minecraft:") else {
        return false;
    };
    name.ends_with("_boat")
        || name.ends_with("_raft")
        || name == "minecart"
        || name.ends_with("_minecart")
}

/// One stored entity.
#[derive(Debug, Clone, PartialEq)]
pub struct EntityRecord {
    /// Registry id, e.g. `minecraft:cow` (empty for an entity without a readable id).
    pub id: String,
    pub uuid: Uuid,
    pub position: [f64; 3],
    pub motion: [f64; 3],
    /// Yaw, pitch.
    pub rotation: [f32; 2],
    pub on_ground: bool,
    pub common: EntityCommon,
    pub data: EntityData,
}

impl EntityRecord {
    /// An entity the server cannot simulate: it stays in its chunk's entity file as it is.
    pub fn is_unknown(&self) -> bool {
        matches!(self.data, EntityData::Unknown)
    }
}
