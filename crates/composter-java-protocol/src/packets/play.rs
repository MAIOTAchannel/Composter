//! Play state.

use uuid::Uuid;

use crate::codec::*;

/// Game mode ids as sent on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMode {
    Survival = 0,
    Creative = 1,
    Adventure = 2,
    Spectator = 3,
}

impl GameMode {
    pub fn from_id(id: i32) -> DecodeResult<Self> {
        Ok(match id {
            0 => GameMode::Survival,
            1 => GameMode::Creative,
            2 => GameMode::Adventure,
            3 => GameMode::Spectator,
            _ => return Err(DecodeError::Invalid("game mode")),
        })
    }
    pub fn id(self) -> i32 {
        self as i32
    }
}

/// `data_to_keep` flags of `respawn` (`ClientboundRespawnPacket`).
pub mod respawn_flags {
    pub const KEEP_ATTRIBUTES: u8 = 1;
    pub const KEEP_ENTITY_DATA: u8 = 2;
    pub const KEEP_ALL_DATA: u8 = 3;
}

/// `game_event` event ids (`ClientboundGameEventPacket`).
pub mod game_event {
    pub const NO_RESPAWN_BLOCK_AVAILABLE: u8 = 0;
    pub const START_RAINING: u8 = 1;
    pub const STOP_RAINING: u8 = 2;
    /// Parameter is the new game mode id.
    pub const CHANGE_GAME_MODE: u8 = 3;
    pub const WIN_GAME: u8 = 4;
    pub const DEMO_EVENT: u8 = 5;
    pub const PLAY_ARROW_HIT_SOUND: u8 = 6;
    pub const RAIN_LEVEL_CHANGE: u8 = 7;
    pub const THUNDER_LEVEL_CHANGE: u8 = 8;
    pub const PUFFER_FISH_STING: u8 = 9;
    pub const GUARDIAN_ELDER_EFFECT: u8 = 10;
    pub const IMMEDIATE_RESPAWN: u8 = 11;
    pub const LIMITED_CRAFTING: u8 = 12;
    /// The client waits for this before it starts to leave the "loading terrain" screen.
    pub const LEVEL_CHUNKS_LOAD_START: u8 = 13;
}

/// Bits of the `relatives` field of [`clientbound::PlayerPosition`].
pub mod relative {
    pub const X: i32 = 1 << 0;
    pub const Y: i32 = 1 << 1;
    pub const Z: i32 = 1 << 2;
    pub const Y_ROT: i32 = 1 << 3;
    pub const X_ROT: i32 = 1 << 4;
    pub const DELTA_X: i32 = 1 << 5;
    pub const DELTA_Y: i32 = 1 << 6;
    pub const DELTA_Z: i32 = 1 << 7;
    pub const ROTATE_DELTA: i32 = 1 << 8;
}

/// Heightmap kinds sent to the client (`Heightmap.Types` ids).
pub mod heightmap {
    pub const WORLD_SURFACE: i32 = 1;
    pub const MOTION_BLOCKING: i32 = 4;
    pub const MOTION_BLOCKING_NO_LEAVES: i32 = 5;
}

/// `CommonPlayerSpawnInfo`: where and in which dimension the player spawns.
#[derive(Debug, Clone, PartialEq)]
pub struct SpawnInfo {
    /// Network id of the dimension type (index in the `minecraft:dimension_type` registry
    /// data sent during configuration, see `generated::registries::dimension_type`).
    pub dimension_type: i32,
    /// Dimension (level) key, e.g. `minecraft:overworld`.
    pub dimension: Identifier,
    pub seed: i64,
    pub game_mode: GameMode,
    pub previous_game_mode: Option<GameMode>,
    pub is_debug: bool,
    pub is_flat: bool,
    pub last_death_location: Option<(Identifier, BlockPos)>,
    pub portal_cooldown: i32,
    pub sea_level: i32,
}

impl Encode for SpawnInfo {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_varint(self.dimension_type);
        self.dimension.encode(out)?;
        out.put_i64(self.seed);
        out.put_varint(self.game_mode.id());
        // Optional game mode: 0 = absent, otherwise id + 1.
        out.put_varint(self.previous_game_mode.map_or(0, |m| m.id() + 1));
        out.put_bool(self.is_debug);
        out.put_bool(self.is_flat);
        match &self.last_death_location {
            Some((dim, pos)) => {
                out.put_bool(true);
                dim.encode(out)?;
                pos.encode(out)?;
            }
            None => out.put_bool(false),
        }
        out.put_varint(self.portal_cooldown);
        out.put_varint(self.sea_level);
        Ok(())
    }
}

impl Decode for SpawnInfo {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(SpawnInfo {
            dimension_type: r.varint()?,
            dimension: Identifier::decode(r)?,
            seed: r.i64()?,
            game_mode: GameMode::from_id(r.varint()?)?,
            previous_game_mode: match r.varint()? {
                0 => None,
                n => Some(GameMode::from_id(n - 1)?),
            },
            is_debug: r.bool()?,
            is_flat: r.bool()?,
            last_death_location: r
                .optional(|r| Ok((Identifier::decode(r)?, BlockPos::decode(r)?)))?,
            portal_cooldown: r.varint()?,
            sea_level: r.varint()?,
        })
    }
}

/// Network ids of the minecraft:entity_type registry (generated).
pub use crate::generated::entity_data::entity_type;

/// `MobEffectInstance.Details` as sent in `potion_contents`, `update_mob_effect` and friends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectDetails {
    pub amplifier: i32,
    pub duration: i32,
    pub ambient: bool,
    pub show_particles: bool,
    pub show_icon: bool,
}

impl EffectDetails {
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.put_varint(self.amplifier);
        out.put_varint(self.duration);
        out.put_bool(self.ambient);
        out.put_bool(self.show_particles);
        out.put_bool(self.show_icon);
        out.put_bool(false); // hidden_effect
    }

    pub fn decode_from(r: &mut Reader<'_>) -> DecodeResult<Self> {
        let details = Self {
            amplifier: r.varint()?,
            duration: r.varint()?,
            ambient: r.bool()?,
            show_particles: r.bool()?,
            show_icon: r.bool()?,
        };
        if r.bool()? {
            return Err(DecodeError::Invalid("nested hidden effect"));
        }
        Ok(details)
    }
}

/// The `potion_contents` item component.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PotionContentsWire {
    /// Registry id of the `minecraft:potion`.
    pub potion: Option<i32>,
    pub custom_color: Option<i32>,
    pub custom_effects: Vec<(i32, EffectDetails)>,
    pub custom_name: Option<String>,
}

/// Indices of synched entity data (`SynchedEntityData` ids follow the class chain), taken from
/// the generated table (`crates/composter-data/data/entity_data.tsv`, `cargo xtask gen-entity-data`).
/// A constant is only valid for entity types whose class chain declares it; senders must check
/// that with `composter_data::entity_data` before writing it.
pub mod entity_data {
    use crate::generated::entity_data::accessor as a;

    /// `Entity.DATA_SHARED_FLAGS_ID` (byte bitmask).
    pub const SHARED_FLAGS: u8 = a::entity::DATA_SHARED_FLAGS_ID;
    /// `Entity.DATA_CUSTOM_NAME` (optional component).
    pub const CUSTOM_NAME: u8 = a::entity::DATA_CUSTOM_NAME;
    /// `Entity.DATA_CUSTOM_NAME_VISIBLE` (boolean).
    pub const CUSTOM_NAME_VISIBLE: u8 = a::entity::DATA_CUSTOM_NAME_VISIBLE;
    /// `Entity.DATA_AIR_SUPPLY_ID` (VarInt).
    pub const AIR_SUPPLY: u8 = a::entity::DATA_AIR_SUPPLY_ID;
    /// `Entity.DATA_TICKS_FROZEN` (VarInt).
    pub const TICKS_FROZEN: u8 = a::entity::DATA_TICKS_FROZEN;
    pub const FLAG_ON_FIRE: u8 = 1;
    pub const FLAG_SNEAKING: u8 = 1 << 1;
    pub const FLAG_SPRINTING: u8 = 1 << 3;
    pub const FLAG_SWIMMING: u8 = 1 << 4;
    pub const FLAG_INVISIBLE: u8 = 1 << 5;
    /// `Entity.SHARED_FLAG_FALL_FLYING` (elytra).
    pub const FLAG_FALL_FLYING: u8 = 1 << 7;
    pub const FLAG_GLOWING: u8 = 1 << 6;
    /// `Player.DATA_PLAYER_ABSORPTION_ID` (float).
    pub const PLAYER_ABSORPTION: u8 = a::player::DATA_PLAYER_ABSORPTION_ID;
    /// `AreaEffectCloud.DATA_RADIUS` (float).
    pub const CLOUD_RADIUS: u8 = a::area_effect_cloud::DATA_RADIUS;
    pub const CLOUD_WAITING: u8 = a::area_effect_cloud::DATA_WAITING;
    pub const CLOUD_PARTICLE: u8 = a::area_effect_cloud::DATA_PARTICLE;
    /// `Entity.DATA_POSE` (Pose enum VarInt).
    pub const POSE: u8 = a::entity::DATA_POSE;
    /// `ItemEntity.DATA_ITEM` (ItemStack).
    pub const ITEM_STACK: u8 = a::item_entity::DATA_ITEM;
    /// `ThrowableItemProjectile.DATA_ITEM_STACK` (ItemStack).
    pub const THROWN_ITEM_STACK: u8 = a::throwable_item_projectile::DATA_ITEM_STACK;
    /// `LivingEntity.DATA_LIVING_ENTITY_FLAGS` (byte): bit 0 using an item, bit 1 off hand.
    pub const LIVING_FLAGS: u8 = a::living_entity::DATA_LIVING_ENTITY_FLAGS;
    /// `LivingEntity.SLEEPING_POS_ID` (optional block position, serializer 11).
    pub const SLEEPING_POS: u8 = a::living_entity::SLEEPING_POS_ID;
    pub const LIVING_FLAG_USING: u8 = 1;
    pub const LIVING_FLAG_OFF_HAND: u8 = 2;
    /// Riptide spin attack.
    pub const LIVING_FLAG_SPIN_ATTACK: u8 = 4;
    /// `AbstractArrow`: flags (bit 0 critical), pierce level, stuck in a block.
    pub const ARROW_FLAGS: u8 = a::abstract_arrow::ID_FLAGS;
    pub const ARROW_PIERCE: u8 = a::abstract_arrow::PIERCE_LEVEL;
    pub const ARROW_IN_GROUND: u8 = a::abstract_arrow::IN_GROUND;
    /// `FishingHook`: the hooked entity's id + 1 (`0` for none) and whether a fish bites.
    pub const FISHING_HOOK_HOOKED_ENTITY: u8 = a::fishing_hook::DATA_HOOKED_ENTITY;
    pub const FISHING_HOOK_BITING: u8 = a::fishing_hook::DATA_BITING;
    /// `ThrownTrident`: Loyalty level and enchantment glint.
    pub const TRIDENT_LOYALTY: u8 = a::thrown_trident::ID_LOYALTY;
    pub const TRIDENT_FOIL: u8 = a::thrown_trident::ID_FOIL;
    /// `ExperienceOrb.DATA_VALUE` (VarInt): the points, which select the icon.
    pub const EXPERIENCE_ORB_VALUE: u8 = a::experience_orb::DATA_VALUE;
    /// `Player.DATA_SCORE_ID` (VarInt).
    pub const PLAYER_SCORE: u8 = a::player::DATA_SCORE_ID;
    pub const PLAYER_SHOULDER_LEFT: u8 = a::player::DATA_SHOULDER_PARROT_LEFT;
    pub const PLAYER_SHOULDER_RIGHT: u8 = a::player::DATA_SHOULDER_PARROT_RIGHT;
    /// `LivingEntity.DATA_HEALTH_ID`.
    pub const LIVING_HEALTH: u8 = a::living_entity::DATA_HEALTH_ID;
    /// `AgeableMob.DATA_BABY_ID` (`Zombie`, `Piglin` and `Zoglin` declare their own).
    pub const AGEABLE_BABY: u8 = a::ageable_mob::DATA_BABY_ID;
    pub const CHICKEN_VARIANT: u8 = a::chicken::DATA_VARIANT_ID;
    /// `AbstractVillager.DATA_UNHAPPY_COUNTER` (VarInt) and `Villager.DATA_VILLAGER_DATA`,
    /// `DATA_VILLAGER_DATA_FINALIZED`.
    pub const VILLAGER_UNHAPPY: u8 = a::abstract_villager::DATA_UNHAPPY_COUNTER;
    pub const VILLAGER_DATA: u8 = a::villager::DATA_VILLAGER_DATA;
    pub const VILLAGER_FINALIZED: u8 = a::villager::DATA_VILLAGER_DATA_FINALIZED;
    /// `Creeper.DATA_SWELL_DIR` (VarInt), `DATA_IS_POWERED`, `DATA_IS_IGNITED` (booleans).
    pub const CREEPER_SWELL_DIR: u8 = a::creeper::DATA_SWELL_DIR;
    pub const CREEPER_POWERED: u8 = a::creeper::DATA_IS_POWERED;
    pub const CREEPER_IGNITED: u8 = a::creeper::DATA_IS_IGNITED;
    /// `PrimedTnt.DATA_FUSE_ID` (VarInt).
    pub const TNT_FUSE: u8 = a::primed_tnt::DATA_FUSE_ID;
    /// `EndCrystal.DATA_BEAM_TARGET` (optional block pos) and `DATA_SHOW_BOTTOM` (boolean).
    pub const CRYSTAL_BEAM_TARGET: u8 = a::end_crystal::DATA_BEAM_TARGET;
    pub const CRYSTAL_SHOW_BOTTOM: u8 = a::end_crystal::DATA_SHOW_BOTTOM;
    /// `EnderDragon.DATA_PHASE` (VarInt).
    pub const DRAGON_PHASE: u8 = a::ender_dragon::DATA_PHASE;
    /// `AbstractCubeMob.ID_SIZE` (VarInt; slime, magma cube, sulfur cube).
    pub const SLIME_SIZE: u8 = a::abstract_cube_mob::ID_SIZE;
    /// `Spider.DATA_FLAGS_ID` (byte, bit 0 = climbing).
    pub const SPIDER_FLAGS: u8 = a::spider::DATA_FLAGS_ID;
    /// `Avatar.DATA_PLAYER_MODE_CUSTOMISATION`: bit mask of visible skin layers.
    pub const PLAYER_SKIN_PARTS: u8 = a::avatar::DATA_PLAYER_MODE_CUSTOMISATION;
    /// Cape, jacket, both sleeves, both pants legs and hat (`PlayerModelPart` bits 0..=6).
    pub const ALL_SKIN_PARTS: u8 = 0x7F;
}
/// `minecraft:particle_type` registry ids used by the explosion packet.
pub mod particle_type {
    pub const EXPLOSION_EMITTER: i32 = 29;
    pub const EXPLOSION: i32 = 30;
    pub const GUST_EMITTER_LARGE: i32 = 33;
    pub const GUST_EMITTER_SMALL: i32 = 34;
    pub const POOF: i32 = 69;
    pub const SMOKE: i32 = 72;
    pub const SWEEP_ATTACK: i32 = 77;
}

/// `EntityDataSerializers` registry ids (generated).
pub use crate::generated::entity_data::serializer as entity_data_serializer;

/// `Pose` enum ids (generated).
pub use crate::generated::entity_data::pose;

/// `ClientboundAnimatePacket` actions.
pub mod animate {
    /// 26.x moved swings to their own packet.
    pub const WAKE_UP: u8 = 0;
    pub const CRITICAL_HIT: u8 = 1;
    pub const MAGIC_CRITICAL_HIT: u8 = 2;
}

/// `EntityEvent` byte ids (generated).
pub use crate::generated::entity_data::event as entity_event;
/// `EquipmentSlot` ordinals used in `set_equipment`.
pub mod equipment_slot {
    pub const MAINHAND: u8 = 0;
    pub const OFFHAND: u8 = 1;
    pub const FEET: u8 = 2;
    pub const LEGS: u8 = 3;
    pub const CHEST: u8 = 4;
    pub const HEAD: u8 = 5;
    pub const BODY: u8 = 6;
    pub const SADDLE: u8 = 7;
}

/// `minecraft:menu` registry ids used in `open_screen` (generated).
pub use crate::generated::entity_data::menu as menu_type;

/// `ContainerInput` enum ids used in `container_click`.
pub mod container_input {
    pub const PICKUP: i32 = 0;
    pub const QUICK_MOVE: i32 = 1;
    pub const SWAP: i32 = 2;
    pub const CLONE: i32 = 3;
    pub const THROW: i32 = 4;
    pub const QUICK_CRAFT: i32 = 5;
    pub const PICKUP_ALL: i32 = 6;
}

/// `ServerboundPlayerCommandPacket.Action` ordinals.
pub mod player_command {
    pub const STOP_SLEEPING: i32 = 0;
    pub const START_SPRINTING: i32 = 1;
    pub const STOP_SPRINTING: i32 = 2;
    pub const START_RIDING_JUMP: i32 = 3;
    pub const STOP_RIDING_JUMP: i32 = 4;
    pub const OPEN_INVENTORY: i32 = 5;
    pub const START_FALL_FLYING: i32 = 6;
}

/// `ServerboundClientCommandPacket.Action` ordinals.
pub mod client_command {
    pub const PERFORM_RESPAWN: i32 = 0;
    pub const REQUEST_STATS: i32 = 1;
    pub const REQUEST_GAMERULE_VALUES: i32 = 2;
}

/// `LevelEvent` ids.
pub mod level_event {
    /// `data` is the id in the `minecraft:jukebox_song` registry.
    pub const JUKEBOX_SONG: i32 = 1010;
    pub const STOP_JUKEBOX_SONG: i32 = 1011;
    pub const REDSTONE_TORCH_BURNOUT: i32 = 1502;
    pub const PARTICLES_DESTROY_BLOCK: i32 = 2001;
    /// `PARTICLES_SCULK_CHARGE`: `data` packs the charge and the faces (see `SculkChargeParticleOptions`).
    pub const PARTICLES_SCULK_CHARGE: i32 = 3006;
    pub const PARTICLES_SHRIEK: i32 = 3007;
}

/// Ids of the static `minecraft:block_entity_type` registry (protocol 777).
pub mod block_entity_type {
    pub const JUKEBOX: i32 = 4;
    pub const MOB_SPAWNER: i32 = 9;
    pub const COMMAND_BLOCK: i32 = 23;
    pub const STRUCTURE_BLOCK: i32 = 21;
    pub const JIGSAW: i32 = 31;
    pub const SIGN: i32 = 7;
    pub const HANGING_SIGN: i32 = 8;
    pub const PISTON: i32 = 11;
    pub const SHULKER_BOX: i32 = 24;
    pub const LECTERN: i32 = 29;
    pub const BELL: i32 = 30;
    pub const CAMPFIRE: i32 = 32;
    pub const CHISELED_BOOKSHELF: i32 = 38;
    pub const BEACON: i32 = 15;
    pub const SKULL: i32 = 16;
    pub const BANNER: i32 = 20;
    pub const CONDUIT: i32 = 25;
    pub const DECORATED_POT: i32 = 41;
    pub const TRIAL_SPAWNER: i32 = 43;
    pub const VAULT: i32 = 44;
}

/// Static `minecraft:block` registry ids used in `block_event`.
pub mod block_id {
    pub const CHEST: i32 = 245;
}

/// `minecraft:data_component_type` registry ids supported by [`ItemStack`].
pub mod data_component {
    pub const DAMAGE: i32 = 3;
    pub const UNBREAKABLE: i32 = 4;
    pub const CUSTOM_NAME: i32 = 6;
    pub const CAN_PLACE_ON: i32 = 14;
    pub const CAN_BREAK: i32 = 15;
    pub const LORE: i32 = 11;
    pub const ENCHANTMENTS: i32 = 13;
    pub const REPAIR_COST: i32 = 19;
    pub const STORED_ENCHANTMENTS: i32 = 45;
    pub const MAP_ID: i32 = 48;
    pub const MAP_POST_PROCESSING: i32 = 50;
    pub const SUSPICIOUS_STEW_EFFECTS: i32 = 55;
    pub const INSTRUMENT: i32 = 63;
    pub const OMINOUS_BOTTLE_AMPLIFIER: i32 = 65;
    pub const LODESTONE_TRACKER: i32 = 69;
    pub const FIREWORK_EXPLOSION: i32 = 70;
    pub const FIREWORKS: i32 = 71;
    pub const CHARGED_PROJECTILES: i32 = 51;
    pub const BUNDLE_CONTENTS: i32 = 52;
    pub const POTION_CONTENTS: i32 = 53;
    pub const CONTAINER: i32 = 77;
    pub const DYED_COLOR: i32 = 47;
    pub const WRITABLE_BOOK_CONTENT: i32 = 56;
    pub const WRITTEN_BOOK_CONTENT: i32 = 57;
    pub const BANNER_PATTERNS: i32 = 74;
    pub const POT_DECORATIONS: i32 = 76;
    pub const BLOCK_STATE: i32 = 78;
    pub const BEES: i32 = 79;
}

/// `LpVec3` encoding used for entity velocity in `add_entity` and `set_entity_motion`.
pub fn encode_lp_vec3(x: f64, y: f64, z: f64, out: &mut Vec<u8>) {
    const ABS_MAX: f64 = 1.717_986_918_3e10;
    const ABS_MIN: f64 = 3.051_944_088_384_301e-5;
    const MAX_QUANT: f64 = 32766.0;
    let sanitize = |v: f64| {
        if v.is_nan() {
            0.0
        } else {
            v.clamp(-ABS_MAX, ABS_MAX)
        }
    };
    let (x, y, z) = (sanitize(x), sanitize(y), sanitize(z));
    let chessboard = x.abs().max(y.abs()).max(z.abs());
    if chessboard < ABS_MIN {
        out.put_u8(0);
        return;
    }
    let scale = chessboard.ceil() as u64;
    let is_partial = (scale & 3) != scale;
    let markers = if is_partial { (scale & 3) | 4 } else { scale };
    let pack = |v: f64| ((v * 0.5 + 0.5) * MAX_QUANT).round() as u64;
    let scale_f = scale as f64;
    let buffer =
        markers | (pack(x / scale_f) << 3) | (pack(y / scale_f) << 18) | (pack(z / scale_f) << 33);
    out.put_u8(buffer as u8);
    out.put_u8((buffer >> 8) as u8);
    out.put_i32((buffer >> 16) as i32);
    if is_partial {
        out.put_varint((scale >> 2) as i32);
    }
}

/// Decodes an `LpVec3` velocity vector.
pub fn decode_lp_vec3(r: &mut Reader<'_>) -> DecodeResult<(f64, f64, f64)> {
    const MAX_QUANT: f64 = 32766.0;
    let lowest = u64::from(r.u8()?);
    if lowest == 0 {
        return Ok((0.0, 0.0, 0.0));
    }
    let middle = u64::from(r.u8()?);
    let highest = u64::from(r.i32()? as u32);
    let buffer = (highest << 16) | (middle << 8) | lowest;
    let mut scale = lowest & 3;
    if (lowest & 4) != 0 {
        scale |= (u64::from(r.varint()? as u32)) << 2;
    }
    let unpack = |v: u64| ((v & 32767) as f64).min(MAX_QUANT) * 2.0 / MAX_QUANT - 1.0;
    let s = scale as f64;
    Ok((
        unpack(buffer >> 3) * s,
        unpack(buffer >> 18) * s,
        unpack(buffer >> 33) * s,
    ))
}

/// `swing_animation` constants (`InteractionHand`, `SwingAnimationType`).
pub mod swing {
    pub const MAIN_HAND: i32 = 0;
    pub const OFF_HAND: i32 = 1;
    pub const NONE: i32 = 0;
    pub const WHACK: i32 = 1;
    pub const STAB: i32 = 2;
    /// `SwingAnimation.DEFAULT` duration in ticks.
    pub const DEFAULT_DURATION: i32 = 6;
}

/// `Mth.packDegrees`: an angle as a signed byte of 1/256 turns (wraps like Java's byte cast).
pub fn pack_degrees(angle: f32) -> i8 {
    (angle * 256.0 / 360.0).floor() as i32 as i8
}

/// `Mth.unpackDegrees`.
pub fn unpack_degrees(packed: i8) -> f32 {
    f32::from(packed) * 360.0 / 256.0
}

/// `ServerboundPlayerActionPacket.Action` ordinals (written as a VarInt).
pub mod player_action {
    pub const START_DESTROY_BLOCK: i32 = 0;
    pub const CHANGE_DESTROY_DIRECTION: i32 = 1;
    pub const ABORT_DESTROY_BLOCK: i32 = 2;
    pub const STOP_DESTROY_BLOCK: i32 = 3;
    pub const DROP_ALL_ITEMS: i32 = 4;
    pub const DROP_ITEM: i32 = 5;
    pub const RELEASE_USE_ITEM: i32 = 6;
    pub const SWAP_ITEM_WITH_OFFHAND: i32 = 7;
    pub const STAB: i32 = 8;
}

/// `Direction` ids (`get3DDataValue`): the block face of player actions and hit results.
pub mod direction {
    pub const DOWN: u8 = 0;
    pub const UP: u8 = 1;
    pub const NORTH: u8 = 2;
    pub const SOUTH: u8 = 3;
    pub const WEST: u8 = 4;
    pub const EAST: u8 = 5;
}

/// `InteractionHand` ids.
pub mod hand {
    pub const MAIN_HAND: i32 = 0;
    pub const OFF_HAND: i32 = 1;
}

/// Decorative shape and RGB lists common to both firework item components.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoration {
    pub shape: i32,
    pub colors: Vec<i32>,
    pub fade_colors: Vec<i32>,
    pub trail: bool,
    pub twinkle: bool,
}

impl Decoration {
    fn write(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_varint(self.shape);
        for colors in [&self.colors, &self.fade_colors] {
            out.put_count(colors.len(), 1024)?;
            for &color in colors { out.put_i32(color); }
        }
        out.put_bool(self.trail);
        out.put_bool(self.twinkle);
        Ok(())
    }

    fn read(r: &mut Reader<'_>) -> DecodeResult<Self> {
        let shape = r.varint()?;
        if !(0..=4).contains(&shape) { return Err(DecodeError::Invalid("decoration shape")); }
        Ok(Self {
            shape,
            colors: r.list(1024, |r| r.i32())?,
            fade_colors: r.list(1024, |r| r.i32())?,
            trail: r.bool()?,
            twinkle: r.bool()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LodestoneTracker {
    pub target: Option<(Identifier, BlockPos)>,
    pub tracked: bool,
}

/// An item stack as the server sends it (`ItemStack.OPTIONAL_STREAM_CODEC`): VarInt count
/// (`<= 0` is the empty stack), VarInt item registry id, then the data component patch.
/// Supports `damage`, `unbreakable`, `custom_name`, `lore`, and `enchantments`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemStack {
    pub item: i32,
    pub count: i32,
    pub damage: i32,
    pub custom_name: Option<Component>,
    /// Literal block registry ids. Empty vectors indicate absent components.
    pub can_place_on: Vec<i32>,
    pub can_break: Vec<i32>,
    pub lore: Vec<Component>,
    pub enchantments: Vec<(i32, i32)>,
    /// `stored_enchantments` (enchanted books).
    pub stored_enchantments: Vec<(i32, i32)>,
    /// `repair_cost` (0 is the default and is not sent).
    pub repair_cost: i32,
    pub unbreakable: bool,
    /// The projectiles a crossbow is loaded with (`charged_projectiles`).
    pub charged_projectiles: Vec<ItemStack>,
    /// Java 26.3 BundleContents: nonempty templates, newest first. The
    /// transient selected position is not part of the network codec.
    pub bundle_contents: Vec<ItemStack>,
    pub container: Vec<Option<ItemStack>>,
    pub potion_contents: Option<Box<PotionContentsWire>>,
    /// `map_id` of a filled map.
    pub map_id: Option<i32>,
    pub map_post_processing: Option<i32>,
    pub suspicious_stew_effects: Option<Vec<(i32, i32)>>,
    pub instrument: Option<i32>,
    pub ominous_bottle_amplifier: Option<i32>,
    pub lodestone_tracker: Option<LodestoneTracker>,
    pub firework_star: Option<Box<Decoration>>,
    pub fireworks: Option<(i32, Vec<Decoration>)>,
    /// `banner_patterns`: `(registry id of the pattern, dye colour id)` per layer.
    pub banner_patterns: Vec<(i32, i32)>,
    /// `dyed_color`: the RGB colour.
    pub dyed_color: Option<i32>,
    /// `writable_book_content`: the pages.
    pub writable_book: Option<Vec<String>>,
    /// `written_book_content`.
    pub written_book: Option<Box<WrittenBookWire>>,
    /// `pot_decorations`: item registry ids of the back, left, right and front sherd.
    pub pot_decorations: Option<[Option<i32>; 4]>,
    /// `bees`: the bees kept in a silk-touched hive (`BeehiveBlockEntity.Occupant`).
    pub bees: Vec<BeeOccupantWire>,
    /// BlockItemStateProperties of a retained hive; other fields are not
    /// promoted from opaque disk data or accepted from the client.
    pub hive_honey: Option<u8>,
}

/// One entry of the `bees` component: `TypedEntityData` (the entity type registry id and the
/// saved compound without its `id`), then `ticks_in_hive` and `min_ticks_in_hive`.
#[derive(Debug, Clone, PartialEq)]
pub struct BeeOccupantWire {
    pub entity_type: i32,
    pub data: composter_nbt::Compound,
    pub ticks_in_hive: i32,
    pub min_ticks_in_hive: i32,
}

// The saved NBT of a bee has no NaN, so the equality is total.
impl Eq for BeeOccupantWire {}

/// The value of the `written_book_content` component (without filtered text).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WrittenBookWire {
    pub title: String,
    pub author: String,
    pub generation: i32,
    pub pages: Vec<Component>,
    pub resolved: bool,
}

fn encode_written_book(b: &WrittenBookWire, out: &mut Vec<u8>) -> EncodeResult {
    out.put_string(&b.title, 32)?;
    out.put_bool(false);
    out.put_string(&b.author, 32767)?;
    out.put_varint(b.generation);
    out.put_count(b.pages.len(), 100)?;
    for page in &b.pages {
        page.encode(out)?;
        out.put_bool(false);
    }
    out.put_bool(b.resolved);
    Ok(())
}

fn decode_written_book(r: &mut Reader<'_>) -> DecodeResult<WrittenBookWire> {
    let title = r.string(32)?;
    if r.bool()? {
        r.string(32)?;
    }
    let author = r.string(32767)?;
    let generation = r.varint()?;
    let pages = r.list(100, |r| {
        let page = Component::decode(r)?;
        if r.bool()? {
            Component::decode(r)?;
        }
        Ok(page)
    })?;
    let resolved = r.bool()?;
    Ok(WrittenBookWire {
        title,
        author,
        generation,
        pages,
        resolved,
    })
}

/// The value of the `potion_contents` component.
fn encode_potion_contents(p: &PotionContentsWire, out: &mut Vec<u8>) -> EncodeResult {
    out.put_bool(p.potion.is_some());
    if let Some(id) = p.potion {
        out.put_varint(id);
    }
    out.put_bool(p.custom_color.is_some());
    if let Some(color) = p.custom_color {
        out.put_i32(color);
    }
    out.put_count(p.custom_effects.len(), 256)?;
    for (effect, details) in &p.custom_effects {
        out.put_varint(*effect);
        details.encode_into(out);
    }
    out.put_bool(p.custom_name.is_some());
    if let Some(name) = &p.custom_name {
        out.put_string(name, 32767)?;
    }
    Ok(())
}
fn decode_potion_contents(r: &mut Reader<'_>) -> DecodeResult<PotionContentsWire> {
    let potion = if r.bool()? { Some(r.varint()?) } else { None };
    let custom_color = if r.bool()? { Some(r.i32()?) } else { None };
    let custom_effects = r.list(256, |r| {
        let effect = r.varint()?;
        Ok((effect, EffectDetails::decode_from(r)?))
    })?;
    let custom_name = if r.bool()? {
        Some(r.string(32767)?)
    } else {
        None
    };
    Ok(PotionContentsWire {
        potion,
        custom_color,
        custom_effects,
        custom_name,
    })
}

impl ItemStack {
    pub fn new(item: i32, count: i32) -> Self {
        Self {
            item,
            count,
            ..Default::default()
        }
    }

    /// Writes `stack`, or the empty stack for `None`.
    pub fn encode_optional(stack: Option<&ItemStack>, out: &mut Vec<u8>) -> EncodeResult {
        match stack {
            Some(s) if s.count > 0 => {
                out.put_varint(s.count);
                out.put_varint(s.item);
                s.encode_components(out)
            }
            _ => {
                out.put_varint(0);
                Ok(())
            }
        }
    }

    /// `ItemStackTemplate.STREAM_CODEC`: VarInt item id, VarInt count, then the component patch
    /// (advancement icons).
    pub fn encode_template(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_varint(self.item);
        out.put_varint(self.count);
        self.encode_components(out)
    }

    pub fn decode_template(r: &mut Reader<'_>) -> DecodeResult<Self> {
        let item = r.varint()?;
        let count = r.varint()?;
        Self::decode_components(r, item, count, true)
    }

    fn encode_components(&self, out: &mut Vec<u8>) -> EncodeResult {
        let s = self;
        let added = i32::from(s.damage > 0)
            + i32::from(s.unbreakable)
            + i32::from(s.custom_name.is_some())
            + i32::from(!s.can_place_on.is_empty())
            + i32::from(!s.can_break.is_empty())
            + i32::from(!s.lore.is_empty())
            + i32::from(!s.enchantments.is_empty())
            + i32::from(!s.stored_enchantments.is_empty())
            + i32::from(s.repair_cost > 0)
            + i32::from(!s.charged_projectiles.is_empty())
            + i32::from(!s.bundle_contents.is_empty())
            + i32::from(!s.container.is_empty())
            + i32::from(s.potion_contents.is_some())
            + i32::from(s.map_id.is_some())
            + i32::from(s.map_post_processing.is_some())
            + i32::from(s.suspicious_stew_effects.is_some())
            + i32::from(s.instrument.is_some())
            + i32::from(s.ominous_bottle_amplifier.is_some())
            + i32::from(s.lodestone_tracker.is_some())
            + i32::from(s.firework_star.is_some())
            + i32::from(s.fireworks.is_some())
            + i32::from(!s.banner_patterns.is_empty())
            + i32::from(s.dyed_color.is_some())
            + i32::from(s.writable_book.is_some())
            + i32::from(s.written_book.is_some())
            + i32::from(s.pot_decorations.is_some())
            + i32::from(s.hive_honey.is_some())
            + i32::from(!s.bees.is_empty());
        out.put_varint(added);
        out.put_varint(0); // components to remove
        if s.damage > 0 {
            out.put_varint(data_component::DAMAGE);
            out.put_varint(s.damage);
        }
        if s.unbreakable {
            out.put_varint(data_component::UNBREAKABLE);
        }
        if let Some(name) = &s.custom_name {
            out.put_varint(data_component::CUSTOM_NAME);
            name.encode(out)?;
        }
        // 26.3 AdventureModePredicate -> one BlockPredicate with a direct
        // holder set. The union of literal alternatives is the same predicate.
        for (id, blocks) in [
            (data_component::CAN_PLACE_ON, &s.can_place_on),
            (data_component::CAN_BREAK, &s.can_break),
        ] {
            if blocks.is_empty() {
                continue;
            }
            if blocks.len() > 16 || blocks.iter().any(|block| *block < 0) {
                return Err(EncodeError::Invalid("adventure literal block set"));
            }
            out.put_varint(id);
            out.put_varint(1);
            out.put_bool(true);
            out.put_varint(blocks.len() as i32 + 1);
            for block in blocks {
                out.put_varint(*block);
            }
            out.put_bool(false); // no state matcher
            out.put_bool(false); // no NBT matcher
            out.put_varint(0); // empty exact component list
            out.put_varint(0); // empty partial component list
        }
        if !s.lore.is_empty() {
            out.put_varint(data_component::LORE);
            out.put_count(s.lore.len(), 256)?;
            for line in &s.lore {
                line.encode(out)?;
            }
        }
        if !s.enchantments.is_empty() {
            out.put_varint(data_component::ENCHANTMENTS);
            out.put_count(s.enchantments.len(), 256)?;
            for &(id, level) in &s.enchantments {
                out.put_varint(id);
                out.put_varint(level);
            }
        }
        if !s.stored_enchantments.is_empty() {
            out.put_varint(data_component::STORED_ENCHANTMENTS);
            out.put_count(s.stored_enchantments.len(), 256)?;
            for &(id, level) in &s.stored_enchantments {
                out.put_varint(id);
                out.put_varint(level);
            }
        }
        if s.repair_cost > 0 {
            out.put_varint(data_component::REPAIR_COST);
            out.put_varint(s.repair_cost);
        }
        if !s.charged_projectiles.is_empty() {
            out.put_varint(data_component::CHARGED_PROJECTILES);
            out.put_count(s.charged_projectiles.len(), 16)?;
            for entry in &s.charged_projectiles {
                if !entry.container.is_empty() || !entry.charged_projectiles.is_empty() || !entry.bundle_contents.is_empty() {
                    return Err(EncodeError::Invalid("nested item container"));
                }
                out.put_varint(entry.count);
                out.put_varint(entry.item);
                entry.encode_components(out)?;
            }
        }
        if !s.bundle_contents.is_empty() {
            out.put_varint(data_component::BUNDLE_CONTENTS);
            out.put_count(s.bundle_contents.len(), 64)?;
            for entry in &s.bundle_contents {
                if entry.count <= 0 || entry.item <= 0 || !entry.bundle_contents.is_empty()
                    || !entry.container.is_empty() || !entry.charged_projectiles.is_empty()
                {
                    return Err(EncodeError::Invalid("invalid bundle child"));
                }
                entry.encode_template(out)?;
            }
        }
        if let Some(p) = &s.potion_contents {
            out.put_varint(data_component::POTION_CONTENTS);
            encode_potion_contents(p, out)?;
        }
        if let Some(star) = &s.firework_star {
            out.put_varint(data_component::FIREWORK_EXPLOSION);
            star.write(out)?;
        }
        if let Some((duration, decorations)) = &s.fireworks {
            out.put_varint(data_component::FIREWORKS);
            out.put_varint(*duration);
            out.put_count(decorations.len(), 256)?;
            for decoration in decorations { decoration.write(out)?; }
        }
        if let Some(t) = &s.lodestone_tracker {
            out.put_varint(data_component::LODESTONE_TRACKER);
            out.put_bool(t.target.is_some());
            if let Some((dim, pos)) = &t.target {
                dim.encode(out)?;
                pos.encode(out)?;
            }
            out.put_bool(t.tracked);
        }
        if let Some(effects) = &s.suspicious_stew_effects {
            out.put_varint(data_component::SUSPICIOUS_STEW_EFFECTS);
            out.put_count(effects.len(), 256)?;
            for &(effect, duration) in effects {
                out.put_varint(effect);
                out.put_varint(duration);
            }
        }
        if let Some(instrument) = s.instrument {
            out.put_varint(data_component::INSTRUMENT);
            out.put_varint(instrument + 1); // zero denotes an inline instrument
        }
        if let Some(level) = s.ominous_bottle_amplifier {
            out.put_varint(data_component::OMINOUS_BOTTLE_AMPLIFIER);
            out.put_varint(level);
        }
        if let Some(op) = s.map_post_processing {
            out.put_varint(data_component::MAP_POST_PROCESSING);
            out.put_varint(op);
        }
        if let Some(id) = s.map_id {
            out.put_varint(data_component::MAP_ID);
            out.put_varint(id);
        }
        if !s.banner_patterns.is_empty() {
            out.put_varint(data_component::BANNER_PATTERNS);
            out.put_count(s.banner_patterns.len(), 1024)?;
            for &(pattern, color) in &s.banner_patterns {
                // A registered pattern is its registry id plus one (0 would be inline).
                out.put_varint(pattern + 1);
                out.put_varint(color);
            }
        }
        if let Some(rgb) = s.dyed_color {
            out.put_varint(data_component::DYED_COLOR);
            out.put_i32(rgb);
        }
        if let Some(pages) = &s.writable_book {
            out.put_varint(data_component::WRITABLE_BOOK_CONTENT);
            out.put_count(pages.len(), 100)?;
            for page in pages {
                out.put_string(page, 1024)?;
                out.put_bool(false);
            }
        }
        if let Some(book) = &s.written_book {
            out.put_varint(data_component::WRITTEN_BOOK_CONTENT);
            encode_written_book(book, out)?;
        }
        if let Some(sherds) = &s.pot_decorations {
            out.put_varint(data_component::POT_DECORATIONS);
            for sherd in sherds {
                out.put_bool(sherd.is_some());
                if let Some(item) = sherd {
                    out.put_varint(*item);
                    out.put_varint(1);
                    out.put_varint(0);
                    out.put_varint(0);
                }
            }
        }
        if let Some(honey) = s.hive_honey {
            if honey > 5 {
                return Err(EncodeError::Invalid("hive honey level"));
            }
            out.put_varint(data_component::BLOCK_STATE);
            out.put_varint(1);
            out.put_string("honey_level", 32767)?;
            out.put_string(&honey.to_string(), 32767)?;
        }
        if !s.bees.is_empty() {
            out.put_varint(data_component::BEES);
            out.put_count(s.bees.len(), 3)?;
            for bee in &s.bees {
                out.put_varint(bee.entity_type);
                out.put_nbt(&composter_nbt::Tag::Compound(bee.data.clone()))?;
                out.put_varint(bee.ticks_in_hive);
                out.put_varint(bee.min_ticks_in_hive);
            }
        }
        if !s.container.is_empty() {
            out.put_varint(data_component::CONTAINER);
            out.put_count(s.container.len(), 27)?;
            for entry in &s.container {
                out.put_bool(entry.is_some());
                if let Some(entry) = entry {
                    if !entry.container.is_empty() || !entry.bundle_contents.is_empty() {
                        return Err(EncodeError::Invalid("nested portable container"));
                    }
                    out.put_varint(entry.item);
                    out.put_varint(entry.count);
                    entry.encode_components(out)?;
                }
            }
        }
        Ok(())
    }

    pub fn decode_optional(r: &mut Reader<'_>) -> DecodeResult<Option<ItemStack>> {
        let count = r.varint()?;
        if count <= 0 {
            return Ok(None);
        }
        let item = r.varint()?;
        Self::decode_components(r, item, count, true).map(Some)
    }

    fn decode_components(
        r: &mut Reader<'_>,
        item: i32,
        count: i32,
        allow_container: bool,
    ) -> DecodeResult<Self> {
        let added = r.count(r.remaining())?;
        let removed = r.varint()?;
        if removed != 0 {
            return Err(DecodeError::Invalid(
                "removed item components are not supported",
            ));
        }
        let mut stack = ItemStack::new(item, count);
        for _ in 0..added {
            match r.varint()? {
                data_component::DAMAGE => stack.damage = r.varint()?,
                data_component::UNBREAKABLE => stack.unbreakable = true,
                data_component::CUSTOM_NAME => stack.custom_name = Some(Component::decode(r)?),
                id @ (data_component::CAN_PLACE_ON | data_component::CAN_BREAK) => {
                    let blocks = if id == data_component::CAN_PLACE_ON {
                        &mut stack.can_place_on
                    } else {
                        &mut stack.can_break
                    };
                    if !blocks.is_empty() || r.varint()? != 1 || !r.bool()? {
                        return Err(DecodeError::Invalid("expected one literal block predicate"));
                    }
                    let size = r.count(17)?;
                    if size < 2 {
                        return Err(DecodeError::Invalid("expected direct block set"));
                    }
                    for _ in 1..size {
                        let block = r.varint()?;
                        if block < 0 {
                            return Err(DecodeError::Invalid("negative block id"));
                        }
                        blocks.push(block);
                    }
                    if r.bool()? || r.bool()? || r.varint()? != 0 || r.varint()? != 0 {
                        return Err(DecodeError::Invalid("unsupported block constraints"));
                    }
                }
                data_component::LORE => stack.lore = r.list(256, Component::decode)?,
                data_component::ENCHANTMENTS => {
                    stack.enchantments = r.list(256, |r| Ok((r.varint()?, r.varint()?)))?;
                }
                data_component::STORED_ENCHANTMENTS => {
                    stack.stored_enchantments = r.list(256, |r| Ok((r.varint()?, r.varint()?)))?;
                }
                data_component::REPAIR_COST => stack.repair_cost = r.varint()?,
                data_component::BUNDLE_CONTENTS if allow_container => {
                    stack.bundle_contents = r.list(64, |r| {
                        let item = r.varint()?;
                        let count = r.varint()?;
                        if item <= 0 || count <= 0 {
                            return Err(DecodeError::Invalid("invalid bundle child"));
                        }
                        Self::decode_components(r, item, count, false)
                    })?;
                }
                data_component::CHARGED_PROJECTILES if allow_container => {
                    stack.charged_projectiles = r.list(16, |r| {
                        let count = r.varint()?;
                        let item = r.varint()?;
                        Self::decode_components(r, item, count, false)
                    })?;
                }
                data_component::POTION_CONTENTS => {
                    stack.potion_contents = Some(Box::new(decode_potion_contents(r)?));
                }
                data_component::MAP_ID => stack.map_id = Some(r.varint()?),
                data_component::MAP_POST_PROCESSING => stack.map_post_processing = Some(r.varint()?),
                data_component::SUSPICIOUS_STEW_EFFECTS => {
                    stack.suspicious_stew_effects = Some(r.list(256, |r| Ok((r.varint()?, r.varint()?)))?);
                }
                data_component::INSTRUMENT => {
                    let value = r.varint()?;
                    if value <= 0 { return Err(DecodeError::Invalid("inline or invalid instrument")); }
                    stack.instrument = Some(value - 1);
                }
                data_component::OMINOUS_BOTTLE_AMPLIFIER => stack.ominous_bottle_amplifier = Some(r.varint()?),
                data_component::FIREWORK_EXPLOSION => {
                    stack.firework_star = Some(Box::new(Decoration::read(r)?));
                }
                data_component::FIREWORKS => {
                    stack.fireworks = Some((r.varint()?, r.list(256, Decoration::read)?));
                }
                data_component::LODESTONE_TRACKER => {
                    stack.lodestone_tracker = Some(LodestoneTracker {
                        target: r.optional(|r| Ok((Identifier::decode(r)?, BlockPos::decode(r)?)))?,
                        tracked: r.bool()?,
                    });
                }
                data_component::BANNER_PATTERNS => {
                    stack.banner_patterns = r.list(1024, |r| {
                        let pattern = r.varint()?;
                        if pattern == 0 {
                            return Err(DecodeError::Invalid("inline banner pattern"));
                        }
                        Ok((pattern - 1, r.varint()?))
                    })?;
                }
                data_component::DYED_COLOR => stack.dyed_color = Some(r.i32()?),
                data_component::WRITABLE_BOOK_CONTENT => {
                    stack.writable_book = Some(r.list(100, |r| {
                        let page = r.string(1024)?;
                        if r.bool()? {
                            r.string(1024)?;
                        }
                        Ok(page)
                    })?);
                }
                data_component::WRITTEN_BOOK_CONTENT => {
                    stack.written_book = Some(Box::new(decode_written_book(r)?));
                }
                data_component::POT_DECORATIONS => {
                    let mut sherds = [None; 4];
                    for sherd in &mut sherds {
                        if r.bool()? {
                            let item = r.varint()?;
                            r.varint()?;
                            if r.varint()? != 0 || r.varint()? != 0 {
                                return Err(DecodeError::Invalid("sherd with components"));
                            }
                            *sherd = Some(item);
                        }
                    }
                    stack.pot_decorations = Some(sherds);
                }
                data_component::BLOCK_STATE => {
                    if stack.hive_honey.is_some() || r.varint()? != 1 || r.string(32)? != "honey_level" {
                        return Err(DecodeError::Invalid("unsupported block state properties"));
                    }
                    stack.hive_honey = match r.string(1)?.as_bytes() {
                        [n @ b'0'..=b'5'] => Some(*n - b'0'),
                        _ => return Err(DecodeError::Invalid("hive honey level")),
                    };
                }
                data_component::BEES => {
                    stack.bees = r.list(3, |r| {
                        let entity_type = r.varint()?;
                        let composter_nbt::Tag::Compound(data) = r.nbt()? else {
                            return Err(DecodeError::Invalid("bee data is not a compound"));
                        };
                        Ok(BeeOccupantWire {
                            entity_type,
                            data,
                            ticks_in_hive: r.varint()?,
                            min_ticks_in_hive: r.varint()?,
                        })
                    })?;
                }
                data_component::CONTAINER if allow_container => {
                    stack.container = r.list(27, |r| {
                        if !r.bool()? {
                            return Ok(None);
                        }
                        let item = r.varint()?;
                        let count = r.varint()?;
                        Self::decode_components(r, item, count, false).map(Some)
                    })?;
                }
                _ => return Err(DecodeError::Invalid("unsupported item component")),
            }
        }
        Ok(stack)
    }
}

/// `HashedStack` sent by the client in `container_click`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashedStack {
    pub item: i32,
    pub count: i32,
    pub added_components: Vec<(i32, i32)>,
    pub removed_components: Vec<i32>,
}

impl HashedStack {
    pub fn encode_optional(stack: Option<&HashedStack>, out: &mut Vec<u8>) -> EncodeResult {
        match stack {
            Some(s) => {
                out.put_bool(true);
                out.put_varint(s.item);
                out.put_varint(s.count);
                out.put_count(s.added_components.len(), 256)?;
                for &(k, v) in &s.added_components {
                    out.put_varint(k);
                    out.put_i32(v);
                }
                out.put_count(s.removed_components.len(), 256)?;
                for &k in &s.removed_components {
                    out.put_varint(k);
                }
                Ok(())
            }
            None => {
                out.put_bool(false);
                Ok(())
            }
        }
    }

    pub fn decode_optional(r: &mut Reader<'_>) -> DecodeResult<Option<HashedStack>> {
        r.optional(|r| {
            let item = r.varint()?;
            let count = r.varint()?;
            let added_components = r.list(256, |r| Ok((r.varint()?, r.i32()?)))?;
            let removed_components = r.list(256, |r| r.varint())?;
            Ok(HashedStack {
                item,
                count,
                added_components,
                removed_components,
            })
        })
    }
}

/// An item stack sent by a client (`ItemStack.OPTIONAL_UNTRUSTED_STREAM_CODEC`). Same layout as
/// [`ItemStack`], but every data component value is length-prefixed ("delimited"), so the
/// components can be skipped without understanding them. They are kept as raw bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UntrustedItemStack {
    pub item: i32,
    pub count: i32,
    /// Added components: `(component type id, raw value bytes)`.
    pub components: Vec<(i32, Vec<u8>)>,
    /// Removed component type ids.
    pub removed: Vec<i32>,
}

impl UntrustedItemStack {
    /// Upper bound for one component value; a client has no reason to send more.
    const MAX_COMPONENT_BYTES: usize = 1 << 20;

    pub fn encode_optional(stack: Option<&UntrustedItemStack>, out: &mut Vec<u8>) -> EncodeResult {
        match stack {
            Some(s) if s.count > 0 => {
                out.put_varint(s.count);
                out.put_varint(s.item);
                out.put_count(s.components.len(), i32::MAX as usize)?;
                out.put_count(s.removed.len(), i32::MAX as usize)?;
                for (id, value) in &s.components {
                    out.put_varint(*id);
                    out.put_byte_array(value, Self::MAX_COMPONENT_BYTES)?;
                }
                for id in &s.removed {
                    out.put_varint(*id);
                }
            }
            _ => out.put_varint(0),
        }
        Ok(())
    }

    pub fn decode_optional(r: &mut Reader<'_>) -> DecodeResult<Option<UntrustedItemStack>> {
        let count = r.varint()?;
        if count <= 0 {
            return Ok(None);
        }
        let item = r.varint()?;
        // Every entry takes at least one byte, which bounds the counts by the frame size.
        let added = r.count(r.remaining())?;
        let removed = r.count(r.remaining())?;
        let mut components = Vec::with_capacity(added);
        for _ in 0..added {
            let id = r.varint()?;
            components.push((id, r.byte_array(Self::MAX_COMPONENT_BYTES)?));
        }
        let mut removed_ids = Vec::with_capacity(removed);
        for _ in 0..removed {
            removed_ids.push(r.varint()?);
        }
        Ok(Some(UntrustedItemStack {
            item,
            count,
            components,
            removed: removed_ids,
        }))
    }
}

pub mod clientbound {
    use super::*;

    /// `player_look_at`: the client turns to face a point (`from_eyes` picks the anchor of the
    /// player the angles are computed from; `at_entity` is an entity id and its anchor).
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct PlayerLookAt {
        pub from_eyes: bool,
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub at_entity: Option<(i32, bool)>,
    }
    impl Encode for PlayerLookAt {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(i32::from(self.from_eyes));
            out.put_f64(self.x);
            out.put_f64(self.y);
            out.put_f64(self.z);
            out.put_bool(self.at_entity.is_some());
            if let Some((entity, to_eyes)) = self.at_entity {
                out.put_varint(entity);
                out.put_varint(i32::from(to_eyes));
            }
            Ok(())
        }
    }
    impl Decode for PlayerLookAt {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let anchor = |v: i32| match v {
                0 => Ok(false),
                1 => Ok(true),
                _ => Err(DecodeError::Invalid("entity anchor")),
            };
            let from_eyes = anchor(r.varint()?)?;
            let (x, y, z) = (r.f64()?, r.f64()?, r.f64()?);
            let at_entity = if r.bool()? {
                Some((r.varint()?, anchor(r.varint()?)?))
            } else {
                None
            };
            Ok(PlayerLookAt {
                from_eyes,
                x,
                y,
                z,
                at_entity,
            })
        }
    }
    packet!(
        PlayerLookAt,
        Play,
        Clientbound,
        play::clientbound::PLAYER_LOOK_AT
    );

    /// `projectile_power`: the acceleration power of a hurting projectile (fireball, wither skull).
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct ProjectilePower {
        pub entity_id: i32,
        pub power: f64,
    }
    impl Encode for ProjectilePower {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_f64(self.power);
            Ok(())
        }
    }
    impl Decode for ProjectilePower {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ProjectilePower {
                entity_id: r.varint()?,
                power: r.f64()?,
            })
        }
    }
    packet!(
        ProjectilePower,
        Play,
        Clientbound,
        play::clientbound::PROJECTILE_POWER
    );

    unit_packet!(
        /// `start_configuration`: the client leaves the play state; it answers with
        /// `configuration_acknowledged` and the server repeats the configuration.
        StartConfiguration
    );
    packet!(
        StartConfiguration,
        Play,
        Clientbound,
        play::clientbound::START_CONFIGURATION
    );

    /// `update_tags` (play): the same body as the configuration packet, sent again after `/reload`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct UpdateTags(pub crate::packets::configuration::clientbound::UpdateTags);
    impl Encode for UpdateTags {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.0.encode(out)
        }
    }
    impl Decode for UpdateTags {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(UpdateTags(
                crate::packets::configuration::clientbound::UpdateTags::decode(r)?,
            ))
        }
    }
    packet!(UpdateTags, Play, Clientbound, play::clientbound::UPDATE_TAGS);

    /// `chunks_biomes`: the biome palettes of chunks, in the chunk section format of the chunk packet.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ChunksBiomes {
        pub chunks: Vec<(ChunkPos, Vec<u8>)>,
    }
    impl ChunksBiomes {
        pub const MAX_BUFFER: usize = 2_097_152;
    }
    impl Encode for ChunksBiomes {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.chunks.len(), i32::MAX as usize)?;
            for (pos, buffer) in &self.chunks {
                pos.encode(out)?;
                out.put_byte_array(buffer, Self::MAX_BUFFER)?;
            }
            Ok(())
        }
    }
    impl Decode for ChunksBiomes {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ChunksBiomes {
                chunks: r.list(i32::MAX as usize, |r| {
                    Ok((ChunkPos::decode(r)?, r.byte_array(Self::MAX_BUFFER)?))
                })?,
            })
        }
    }
    packet!(
        ChunksBiomes,
        Play,
        Clientbound,
        play::clientbound::CHUNKS_BIOMES
    );

    /// `section_blocks_update`: several block changes inside one 16x16x16 section. `changes` are
    /// `(packed local position, block state id)`; the local position is `x << 8 | z << 4 | y`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SectionBlocksUpdate {
        pub section_x: i32,
        pub section_y: i32,
        pub section_z: i32,
        pub changes: Vec<(u16, u32)>,
    }
    impl SectionBlocksUpdate {
        /// `SectionPos.asLong`: x and z take 22 bits, y 20 bits.
        pub fn packed_section(&self) -> i64 {
            ((i64::from(self.section_x) & 0x3F_FFFF) << 42)
                | (i64::from(self.section_y) & 0xF_FFFF)
                | ((i64::from(self.section_z) & 0x3F_FFFF) << 20)
        }
    }
    impl Encode for SectionBlocksUpdate {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i64(self.packed_section());
            out.put_count(self.changes.len(), i32::MAX as usize)?;
            for (local, state) in &self.changes {
                out.put_varlong((i64::from(*state) << 12) | i64::from(*local & 0xFFF));
            }
            Ok(())
        }
    }
    impl Decode for SectionBlocksUpdate {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let packed = r.i64()?;
            // Sign extension of the 22 and 20 bit fields.
            let section_x = (packed >> 42) as i32;
            let section_y = ((packed << 44) >> 44) as i32;
            let section_z = ((packed << 22) >> 42) as i32;
            let changes = r.list(i32::MAX as usize, |r| {
                let v = r.varlong()?;
                Ok(((v & 0xFFF) as u16, (v >> 12) as u32))
            })?;
            Ok(SectionBlocksUpdate {
                section_x,
                section_y,
                section_z,
                changes,
            })
        }
    }
    packet!(
        SectionBlocksUpdate,
        Play,
        Clientbound,
        play::clientbound::SECTION_BLOCKS_UPDATE
    );

    /// How far an entity moved since the last position the clients know: a single step in 1/4096
    /// blocks, or a path of steps each applied after `ticks` (`VecDelta`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum VecDelta {
        Linear { x: i16, y: i16, z: i16 },
        Stepped(Vec<DeltaStep>),
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct DeltaStep {
        pub ticks: i32,
        pub x: i16,
        pub y: i16,
        pub z: i16,
    }
    impl VecDelta {
        fn step_count(&self) -> i32 {
            match self {
                VecDelta::Linear { .. } => 0,
                VecDelta::Stepped(steps) => steps.len() as i32,
            }
        }
        fn write(&self, out: &mut Vec<u8>) {
            match self {
                VecDelta::Linear { x, y, z } => {
                    out.put_i16(*x);
                    out.put_i16(*y);
                    out.put_i16(*z);
                }
                VecDelta::Stepped(steps) => {
                    for step in steps {
                        out.put_varint(step.ticks);
                        out.put_i16(step.x);
                        out.put_i16(step.y);
                        out.put_i16(step.z);
                    }
                }
            }
        }
        fn read(r: &mut Reader<'_>, step_count: usize) -> DecodeResult<Self> {
            if step_count == 0 {
                return Ok(VecDelta::Linear {
                    x: r.i16()?,
                    y: r.i16()?,
                    z: r.i16()?,
                });
            }
            // A step takes at least seven bytes.
            if step_count > r.remaining() / 7 {
                return Err(DecodeError::Invalid("too many delta steps"));
            }
            let mut steps = Vec::with_capacity(step_count);
            for _ in 0..step_count {
                steps.push(DeltaStep {
                    ticks: r.varint()?,
                    x: r.i16()?,
                    y: r.i16()?,
                    z: r.i16()?,
                });
            }
            Ok(VecDelta::Stepped(steps))
        }
    }
    fn pack_properties(delta: &VecDelta, on_ground: bool) -> i32 {
        i32::from(on_ground) | (delta.step_count() << 1)
    }

    /// `move_entity_pos`: a position change as a delta from the last position sent.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct MoveEntityPos {
        pub entity_id: i32,
        pub delta: VecDelta,
        pub on_ground: bool,
    }
    impl Encode for MoveEntityPos {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_varint(pack_properties(&self.delta, self.on_ground));
            self.delta.write(out);
            Ok(())
        }
    }
    impl Decode for MoveEntityPos {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let properties = r.varint()? as u32;
            Ok(MoveEntityPos {
                entity_id,
                delta: VecDelta::read(r, (properties >> 1) as usize)?,
                on_ground: properties & 1 != 0,
            })
        }
    }
    packet!(
        MoveEntityPos,
        Play,
        Clientbound,
        play::clientbound::MOVE_ENTITY_POS
    );

    /// `move_entity_pos_rot`: a position delta and the new rotation (packed bytes of 1/256 turns).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct MoveEntityPosRot {
        pub entity_id: i32,
        pub delta: VecDelta,
        pub y_rot: i8,
        pub x_rot: i8,
        pub on_ground: bool,
    }
    impl Encode for MoveEntityPosRot {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_varint(pack_properties(&self.delta, self.on_ground));
            self.delta.write(out);
            out.put_u8(self.y_rot as u8);
            out.put_u8(self.x_rot as u8);
            Ok(())
        }
    }
    impl Decode for MoveEntityPosRot {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let properties = r.varint()? as u32;
            let delta = VecDelta::read(r, (properties >> 1) as usize)?;
            Ok(MoveEntityPosRot {
                entity_id,
                delta,
                y_rot: r.u8()? as i8,
                x_rot: r.u8()? as i8,
                on_ground: properties & 1 != 0,
            })
        }
    }
    packet!(
        MoveEntityPosRot,
        Play,
        Clientbound,
        play::clientbound::MOVE_ENTITY_POS_ROT
    );

    /// `move_entity_rot`: a rotation change only.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct MoveEntityRot {
        pub entity_id: i32,
        pub y_rot: i8,
        pub x_rot: i8,
        pub on_ground: bool,
    }
    impl Encode for MoveEntityRot {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_bool(self.on_ground);
            out.put_u8(self.y_rot as u8);
            out.put_u8(self.x_rot as u8);
            Ok(())
        }
    }
    impl Decode for MoveEntityRot {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(MoveEntityRot {
                entity_id: r.varint()?,
                on_ground: r.bool()?,
                y_rot: r.u8()? as i8,
                x_rot: r.u8()? as i8,
            })
        }
    }
    packet!(
        MoveEntityRot,
        Play,
        Clientbound,
        play::clientbound::MOVE_ENTITY_ROT
    );

    /// `teleport_entity`: position, movement and rotation set (or added, with `relatives` bits
    /// as in [`PlayerPosition`]) in one packet; used when a relative move cannot say it.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct TeleportEntity {
        pub entity_id: i32,
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub dx: f64,
        pub dy: f64,
        pub dz: f64,
        pub yaw: f32,
        pub pitch: f32,
        pub relatives: i32,
        pub on_ground: bool,
    }
    impl Encode for TeleportEntity {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            for v in [self.x, self.y, self.z, self.dx, self.dy, self.dz] {
                out.put_f64(v);
            }
            out.put_f32(self.yaw);
            out.put_f32(self.pitch);
            out.put_i32(self.relatives);
            out.put_bool(self.on_ground);
            Ok(())
        }
    }
    impl Decode for TeleportEntity {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(TeleportEntity {
                entity_id: r.varint()?,
                x: r.f64()?,
                y: r.f64()?,
                z: r.f64()?,
                dx: r.f64()?,
                dy: r.f64()?,
                dz: r.f64()?,
                yaw: r.f32()?,
                pitch: r.f32()?,
                relatives: r.i32()?,
                on_ground: r.bool()?,
            })
        }
    }
    packet!(
        TeleportEntity,
        Play,
        Clientbound,
        play::clientbound::TELEPORT_ENTITY
    );

    /// One interpolation step of a minecart on a rail (`NewMinecartBehavior.MinecartStep`).
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct MinecartStep {
        pub position: [f64; 3],
        pub movement: [f64; 3],
        pub y_rot: i8,
        pub x_rot: i8,
        pub weight: f32,
    }
    /// `move_minecart_along_track`: the interpolation steps of a minecart of the experimental
    /// minecart improvements.
    #[derive(Debug, Clone, PartialEq)]
    pub struct MoveMinecartAlongTrack {
        pub entity_id: i32,
        pub steps: Vec<MinecartStep>,
    }
    impl Encode for MoveMinecartAlongTrack {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_count(self.steps.len(), i32::MAX as usize)?;
            for step in &self.steps {
                step.position.iter().for_each(|v| out.put_f64(*v));
                step.movement.iter().for_each(|v| out.put_f64(*v));
                out.put_u8(step.y_rot as u8);
                out.put_u8(step.x_rot as u8);
                out.put_f32(step.weight);
            }
            Ok(())
        }
    }
    impl Decode for MoveMinecartAlongTrack {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let steps = r.list(i32::MAX as usize, |r| {
                Ok(MinecartStep {
                    position: [r.f64()?, r.f64()?, r.f64()?],
                    movement: [r.f64()?, r.f64()?, r.f64()?],
                    y_rot: r.u8()? as i8,
                    x_rot: r.u8()? as i8,
                    weight: r.f32()?,
                })
            })?;
            Ok(MoveMinecartAlongTrack { entity_id, steps })
        }
    }
    packet!(
        MoveMinecartAlongTrack,
        Play,
        Clientbound,
        play::clientbound::MOVE_MINECART_ALONG_TRACK
    );

    /// `place_ghost_recipe`: shows a recipe as a ghost in the open crafting grid; `display` is the
    /// `RecipeDisplay` wire form (it fills the rest of the packet).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PlaceGhostRecipe {
        pub container_id: i32,
        pub display: Vec<u8>,
    }
    impl Encode for PlaceGhostRecipe {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.container_id);
            out.extend_from_slice(&self.display);
            Ok(())
        }
    }
    impl Decode for PlaceGhostRecipe {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(PlaceGhostRecipe {
                container_id: r.varint()?,
                display: r.take_rest().to_vec(),
            })
        }
    }
    packet!(
        PlaceGhostRecipe,
        Play,
        Clientbound,
        play::clientbound::PLACE_GHOST_RECIPE
    );

    /// `pong_response` (play): the answer to a `ping_request`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PlayPongResponse {
        pub time: i64,
    }
    impl Encode for PlayPongResponse {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i64(self.time);
            Ok(())
        }
    }
    impl Decode for PlayPongResponse {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self { time: r.i64()? })
        }
    }
    packet!(
        PlayPongResponse,
        Play,
        Clientbound,
        play::clientbound::PONG_RESPONSE
    );

    /// `ping` (common packet): the client answers with a `pong` carrying the same id.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Ping {
        pub id: i32,
    }
    impl Encode for Ping {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i32(self.id);
            Ok(())
        }
    }
    impl Decode for Ping {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self { id: r.i32()? })
        }
    }
    packet!(Ping, Play, Clientbound, play::clientbound::PING);

    /// `resource_pack_pop` (common packet): removes the pack with this id, or every pushed pack.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ResourcePackPop {
        pub id: Option<Uuid>,
    }
    impl Encode for ResourcePackPop {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_bool(self.id.is_some());
            if let Some(id) = &self.id {
                out.put_uuid(id);
            }
            Ok(())
        }
    }
    impl Decode for ResourcePackPop {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                id: if r.bool()? { Some(r.uuid()?) } else { None },
            })
        }
    }
    packet!(
        ResourcePackPop,
        Play,
        Clientbound,
        play::clientbound::RESOURCE_PACK_POP
    );

    /// `custom_report_details` (common packet): extra key/value lines for the client's crash
    /// reports (at most 32 entries, keys up to 128 and values up to 4096 characters).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct CustomReportDetails {
        pub details: Vec<(String, String)>,
    }
    impl CustomReportDetails {
        pub const MAX_ENTRIES: usize = 32;
        pub const MAX_KEY: usize = 128;
        pub const MAX_VALUE: usize = 4096;
    }
    impl Encode for CustomReportDetails {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.details.len(), Self::MAX_ENTRIES)?;
            for (key, value) in &self.details {
                out.put_string(key, Self::MAX_KEY)?;
                out.put_string(value, Self::MAX_VALUE)?;
            }
            Ok(())
        }
    }
    impl Decode for CustomReportDetails {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                details: r.list(Self::MAX_ENTRIES, |r| {
                    Ok((r.string(Self::MAX_KEY)?, r.string(Self::MAX_VALUE)?))
                })?,
            })
        }
    }
    packet!(
        CustomReportDetails,
        Play,
        Clientbound,
        play::clientbound::CUSTOM_REPORT_DETAILS
    );


    /// `login` (play): first play packet.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Login {
        pub entity_id: i32,
        pub hardcore: bool,
        /// All dimension keys of the server.
        pub levels: Vec<Identifier>,
        pub max_players: i32,
        /// Server view distance in chunks.
        pub view_distance: i32,
        pub simulation_distance: i32,
        pub reduced_debug_info: bool,
        pub show_death_screen: bool,
        pub do_limited_crafting: bool,
        pub spawn: SpawnInfo,
        pub online_mode: bool,
        pub enforces_secure_chat: bool,
    }
    impl Encode for Login {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i32(self.entity_id);
            out.put_bool(self.hardcore);
            out.put_count(self.levels.len(), i32::MAX as usize)?;
            self.levels.iter().try_for_each(|l| l.encode(out))?;
            out.put_varint(self.max_players);
            out.put_varint(self.view_distance);
            out.put_varint(self.simulation_distance);
            out.put_bool(self.reduced_debug_info);
            out.put_bool(self.show_death_screen);
            out.put_bool(self.do_limited_crafting);
            self.spawn.encode(out)?;
            out.put_bool(self.online_mode);
            out.put_bool(self.enforces_secure_chat);
            Ok(())
        }
    }
    impl Decode for Login {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Login {
                entity_id: r.i32()?,
                hardcore: r.bool()?,
                levels: r.list(i32::MAX as usize, Identifier::decode)?,
                max_players: r.varint()?,
                view_distance: r.varint()?,
                simulation_distance: r.varint()?,
                reduced_debug_info: r.bool()?,
                show_death_screen: r.bool()?,
                do_limited_crafting: r.bool()?,
                spawn: SpawnInfo::decode(r)?,
                online_mode: r.bool()?,
                enforces_secure_chat: r.bool()?,
            })
        }
    }
    packet!(Login, Play, Clientbound, play::clientbound::LOGIN);

    /// `game_event`
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct GameEvent {
        pub event: u8,
        pub param: f32,
    }
    impl Encode for GameEvent {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_u8(self.event);
            out.put_f32(self.param);
            Ok(())
        }
    }
    impl Decode for GameEvent {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(GameEvent {
                event: r.u8()?,
                param: r.f32()?,
            })
        }
    }
    packet!(GameEvent, Play, Clientbound, play::clientbound::GAME_EVENT);

    /// `animate`: `ClientboundAnimatePacket` (leaving a bed).
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Animate {
        pub entity_id: i32,
        pub action: u8,
    }
    impl Encode for Animate {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_u8(self.action);
            Ok(())
        }
    }
    impl Decode for Animate {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Animate {
                entity_id: r.varint()?,
                action: r.u8()?,
            })
        }
    }
    packet!(Animate, Play, Clientbound, play::clientbound::ANIMATE);

    /// `initialize_border`
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct InitializeBorder {
        pub center_x: f64,
        pub center_z: f64,
        pub old_size: f64,
        pub new_size: f64,
        pub lerp_ticks: i64,
        pub absolute_max_size: i32,
        pub warning_blocks: i32,
        pub warning_ticks: i32,
    }
    impl Encode for InitializeBorder {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f64(self.center_x);
            out.put_f64(self.center_z);
            out.put_f64(self.old_size);
            out.put_f64(self.new_size);
            out.put_varlong(self.lerp_ticks);
            out.put_varint(self.absolute_max_size);
            out.put_varint(self.warning_blocks);
            out.put_varint(self.warning_ticks);
            Ok(())
        }
    }
    impl Decode for InitializeBorder {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(InitializeBorder {
                center_x: r.f64()?,
                center_z: r.f64()?,
                old_size: r.f64()?,
                new_size: r.f64()?,
                lerp_ticks: r.varlong()?,
                absolute_max_size: r.varint()?,
                warning_blocks: r.varint()?,
                warning_ticks: r.varint()?,
            })
        }
    }
    packet!(
        InitializeBorder,
        Play,
        Clientbound,
        play::clientbound::INITIALIZE_BORDER
    );

    /// `set_border_center`
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SetBorderCenter {
        pub x: f64,
        pub z: f64,
    }
    impl Encode for SetBorderCenter {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f64(self.x);
            out.put_f64(self.z);
            Ok(())
        }
    }
    impl Decode for SetBorderCenter {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetBorderCenter {
                x: r.f64()?,
                z: r.f64()?,
            })
        }
    }
    packet!(
        SetBorderCenter,
        Play,
        Clientbound,
        play::clientbound::SET_BORDER_CENTER
    );

    /// `set_border_lerp_size`
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SetBorderLerpSize {
        pub old_size: f64,
        pub new_size: f64,
        pub ticks: i64,
    }
    impl Encode for SetBorderLerpSize {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f64(self.old_size);
            out.put_f64(self.new_size);
            out.put_varlong(self.ticks);
            Ok(())
        }
    }
    impl Decode for SetBorderLerpSize {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetBorderLerpSize {
                old_size: r.f64()?,
                new_size: r.f64()?,
                ticks: r.varlong()?,
            })
        }
    }
    packet!(
        SetBorderLerpSize,
        Play,
        Clientbound,
        play::clientbound::SET_BORDER_LERP_SIZE
    );

    /// `set_border_size`
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SetBorderSize {
        pub size: f64,
    }
    impl Encode for SetBorderSize {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f64(self.size);
            Ok(())
        }
    }
    impl Decode for SetBorderSize {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetBorderSize { size: r.f64()? })
        }
    }
    packet!(
        SetBorderSize,
        Play,
        Clientbound,
        play::clientbound::SET_BORDER_SIZE
    );

    /// `set_border_warning_delay`
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SetBorderWarningDelay {
        pub ticks: i32,
    }
    impl Encode for SetBorderWarningDelay {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.ticks);
            Ok(())
        }
    }
    impl Decode for SetBorderWarningDelay {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetBorderWarningDelay { ticks: r.varint()? })
        }
    }
    packet!(
        SetBorderWarningDelay,
        Play,
        Clientbound,
        play::clientbound::SET_BORDER_WARNING_DELAY
    );

    /// `set_border_warning_distance`
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SetBorderWarningDistance {
        pub blocks: i32,
    }
    impl Encode for SetBorderWarningDistance {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.blocks);
            Ok(())
        }
    }
    impl Decode for SetBorderWarningDistance {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetBorderWarningDistance {
                blocks: r.varint()?,
            })
        }
    }
    packet!(
        SetBorderWarningDistance,
        Play,
        Clientbound,
        play::clientbound::SET_BORDER_WARNING_DISTANCE
    );

    /// `game_rule_values`: the answer to `REQUEST_GAMERULE_VALUES`, rule id -> serialized value.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct GameRuleValues {
        pub values: Vec<(Identifier, String)>,
    }
    impl Encode for GameRuleValues {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.values.len(), i32::MAX as usize)?;
            for (rule, value) in &self.values {
                rule.encode(out)?;
                out.put_string(value, 32767)?;
            }
            Ok(())
        }
    }
    impl Decode for GameRuleValues {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(GameRuleValues {
                values: r.list(i32::MAX as usize, |r| {
                    Ok((Identifier::decode(r)?, r.string(32767)?))
                })?,
            })
        }
    }
    packet!(
        GameRuleValues,
        Play,
        Clientbound,
        play::clientbound::GAME_RULE_VALUES
    );

    /// `award_stats`: statistics as `(stat type id in minecraft:stat_type, stat value id in the
    /// registry of the type, count)`; the client replaces the counts it has.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct AwardStats {
        pub stats: Vec<(i32, i32, i32)>,
    }
    impl Encode for AwardStats {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.stats.len(), i32::MAX as usize)?;
            for (kind, value, count) in &self.stats {
                out.put_varint(*kind);
                out.put_varint(*value);
                out.put_varint(*count);
            }
            Ok(())
        }
    }
    impl Decode for AwardStats {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(AwardStats {
                stats: r.list(i32::MAX as usize, |r| {
                    Ok((r.varint()?, r.varint()?, r.varint()?))
                })?,
            })
        }
    }
    packet!(
        AwardStats,
        Play,
        Clientbound,
        play::clientbound::AWARD_STATS
    );

    /// `player_position`: teleport / position sync. The client must answer with
    /// `accept_teleportation` carrying `teleport_id`.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct PlayerPosition {
        pub teleport_id: i32,
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub dx: f64,
        pub dy: f64,
        pub dz: f64,
        pub yaw: f32,
        pub pitch: f32,
        /// Bit set of [`relative`] flags (a field is relative to the current value if set).
        pub relatives: i32,
    }
    impl Encode for PlayerPosition {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.teleport_id);
            for v in [self.x, self.y, self.z, self.dx, self.dy, self.dz] {
                out.put_f64(v);
            }
            out.put_f32(self.yaw);
            out.put_f32(self.pitch);
            out.put_i32(self.relatives);
            Ok(())
        }
    }
    impl Decode for PlayerPosition {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(PlayerPosition {
                teleport_id: r.varint()?,
                x: r.f64()?,
                y: r.f64()?,
                z: r.f64()?,
                dx: r.f64()?,
                dy: r.f64()?,
                dz: r.f64()?,
                yaw: r.f32()?,
                pitch: r.f32()?,
                relatives: r.i32()?,
            })
        }
    }
    packet!(
        PlayerPosition,
        Play,
        Clientbound,
        play::clientbound::PLAYER_POSITION
    );

    macro_rules! varint_pair_packet {
        ($(#[$m:meta])* $name:ident, $a:ident, $b:ident, $id:ident) => {
            $(#[$m])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub struct $name {
                pub $a: i32,
                pub $b: i32,
            }
            impl Encode for $name {
                fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
                    out.put_varint(self.$a);
                    out.put_varint(self.$b);
                    Ok(())
                }
            }
            impl Decode for $name {
                fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
                    Ok($name { $a: r.varint()?, $b: r.varint()? })
                }
            }
            packet!($name, Play, Clientbound, play::clientbound::$id);
        };
    }
    macro_rules! varint_packet {
        ($(#[$m:meta])* $name:ident, $a:ident, $id:ident) => {
            $(#[$m])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub struct $name {
                pub $a: i32,
            }
            impl Encode for $name {
                fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
                    out.put_varint(self.$a);
                    Ok(())
                }
            }
            impl Decode for $name {
                fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
                    Ok($name { $a: r.varint()? })
                }
            }
            packet!($name, Play, Clientbound, play::clientbound::$id);
        };
    }

    varint_pair_packet!(
        /// `set_chunk_cache_center` (chunk coordinates). Send before the chunks around it.
        SetChunkCacheCenter,
        x,
        z,
        SET_CHUNK_CACHE_CENTER
    );
    varint_packet!(
        /// `set_chunk_cache_radius`
        SetChunkCacheRadius,
        radius,
        SET_CHUNK_CACHE_RADIUS
    );
    varint_packet!(
        /// `set_simulation_distance`
        SetSimulationDistance,
        distance,
        SET_SIMULATION_DISTANCE
    );
    varint_packet!(
        /// `chunk_batch_finished`: number of chunks in the batch just sent.
        ChunkBatchFinished,
        batch_size,
        CHUNK_BATCH_FINISHED
    );

    unit_packet!(
        /// `chunk_batch_start`
        ChunkBatchStart
    );
    packet!(
        ChunkBatchStart,
        Play,
        Clientbound,
        play::clientbound::CHUNK_BATCH_START
    );

    /// A block entity inside a chunk packet.
    #[derive(Debug, Clone, PartialEq)]
    pub struct ChunkBlockEntity {
        /// `(x & 15) << 4 | (z & 15)` section-relative coordinates.
        pub packed_xz: u8,
        pub y: i16,
        /// Network id in the static `minecraft:block_entity_type` registry.
        pub type_id: i32,
        /// Update tag; `None` is sent as END.
        pub data: Option<composter_nbt::Tag>,
    }

    /// Light data of a chunk. Masks are indexed by light section (bottom to top, including
    /// the extra section below and above the world); arrays hold 2048 bytes each, one per set
    /// bit of the corresponding mask in ascending order.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct LightData {
        pub sky_mask: BitSet,
        pub block_mask: BitSet,
        pub empty_sky_mask: BitSet,
        pub empty_block_mask: BitSet,
        pub sky_updates: Vec<Vec<u8>>,
        pub block_updates: Vec<Vec<u8>>,
    }

    fn encode_light_arrays(arrays: &[Vec<u8>], out: &mut Vec<u8>) -> EncodeResult {
        out.put_count(arrays.len(), i32::MAX as usize)?;
        for a in arrays {
            out.put_byte_array(a, 2048)?;
        }
        Ok(())
    }

    fn decode_light_arrays(r: &mut Reader<'_>) -> DecodeResult<Vec<Vec<u8>>> {
        r.list(i32::MAX as usize, |r| r.byte_array(2048))
    }

    /// `level_chunk_with_light`
    #[derive(Debug, Clone, PartialEq)]
    pub struct LevelChunkWithLight {
        pub x: i32,
        pub z: i32,
        /// `(heightmap kind, packed longs)`; see [`heightmap`] for the kinds the client reads.
        pub heightmaps: Vec<(i32, Vec<i64>)>,
        /// Concatenated serialized chunk sections (built by the caller). Per section:
        /// non-empty block count (i16), fluid count (i16), block-state paletted container,
        /// biome paletted container.
        pub sections: Vec<u8>,
        pub block_entities: Vec<ChunkBlockEntity>,
        pub light: LightData,
    }
    impl Encode for LevelChunkWithLight {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i32(self.x);
            out.put_i32(self.z);
            out.put_count(self.heightmaps.len(), i32::MAX as usize)?;
            for (kind, longs) in &self.heightmaps {
                out.put_varint(*kind);
                out.put_count(longs.len(), i32::MAX as usize)?;
                for l in longs {
                    out.put_i64(*l);
                }
            }
            out.put_byte_array(&self.sections, 2_097_152)?;
            out.put_count(self.block_entities.len(), i32::MAX as usize)?;
            for be in &self.block_entities {
                out.put_u8(be.packed_xz);
                out.put_i16(be.y);
                out.put_varint(be.type_id);
                out.put_nbt_optional(be.data.as_ref())?;
            }
            self.light.sky_mask.encode(out)?;
            self.light.block_mask.encode(out)?;
            self.light.empty_sky_mask.encode(out)?;
            self.light.empty_block_mask.encode(out)?;
            encode_light_arrays(&self.light.sky_updates, out)?;
            encode_light_arrays(&self.light.block_updates, out)
        }
    }
    impl Decode for LevelChunkWithLight {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let x = r.i32()?;
            let z = r.i32()?;
            let heightmaps = r.list(i32::MAX as usize, |r| {
                let kind = r.varint()?;
                let n = r.count(r.remaining() / 8)?;
                let mut longs = Vec::with_capacity(n);
                for _ in 0..n {
                    longs.push(r.i64()?);
                }
                Ok((kind, longs))
            })?;
            let sections = r.byte_array(2_097_152)?;
            let block_entities = r.list(i32::MAX as usize, |r| {
                Ok(ChunkBlockEntity {
                    packed_xz: r.u8()?,
                    y: r.i16()?,
                    type_id: r.varint()?,
                    data: r.nbt_optional()?,
                })
            })?;
            let light = LightData {
                sky_mask: BitSet::decode(r)?,
                block_mask: BitSet::decode(r)?,
                empty_sky_mask: BitSet::decode(r)?,
                empty_block_mask: BitSet::decode(r)?,
                sky_updates: decode_light_arrays(r)?,
                block_updates: decode_light_arrays(r)?,
            };
            Ok(LevelChunkWithLight {
                x,
                z,
                heightmaps,
                sections,
                block_entities,
                light,
            })
        }
    }
    packet!(
        LevelChunkWithLight,
        Play,
        Clientbound,
        play::clientbound::LEVEL_CHUNK_WITH_LIGHT
    );

    /// `forget_level_chunk`
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ForgetLevelChunk {
        pub pos: ChunkPos,
    }
    impl Encode for ForgetLevelChunk {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.pos.encode(out)
        }
    }
    impl Decode for ForgetLevelChunk {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ForgetLevelChunk {
                pos: ChunkPos::decode(r)?,
            })
        }
    }
    packet!(
        ForgetLevelChunk,
        Play,
        Clientbound,
        play::clientbound::FORGET_LEVEL_CHUNK
    );

    keep_alive!();
    packet!(KeepAlive, Play, Clientbound, play::clientbound::KEEP_ALIVE);

    disconnect!();
    packet!(Disconnect, Play, Clientbound, play::clientbound::DISCONNECT);

    cookie_request!();
    packet!(
        CookieRequest,
        Play,
        Clientbound,
        play::clientbound::COOKIE_REQUEST
    );

    store_cookie!();
    packet!(
        StoreCookie,
        Play,
        Clientbound,
        play::clientbound::STORE_COOKIE
    );

    custom_payload!(1_048_576);
    packet!(
        CustomPayload,
        Play,
        Clientbound,
        play::clientbound::CUSTOM_PAYLOAD
    );

    /// `system_chat`: `overlay` shows it on the action bar.
    #[derive(Debug, Clone, PartialEq)]
    pub struct SystemChat {
        pub content: Component,
        pub overlay: bool,
    }
    impl Encode for SystemChat {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.content.encode(out)?;
            out.put_bool(self.overlay);
            Ok(())
        }
    }
    impl Decode for SystemChat {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SystemChat {
                content: Component::decode(r)?,
                overlay: r.bool()?,
            })
        }
    }
    packet!(
        SystemChat,
        Play,
        Clientbound,
        play::clientbound::SYSTEM_CHAT
    );

    /// `MessageSignature.Packed`: the index of a signature both sides remember, or the signature itself.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum PackedSignature {
        Id(i32),
        Full(Vec<u8>),
    }
    impl PackedSignature {
        /// Bytes of a message signature.
        pub const BYTES: usize = 256;

        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            match self {
                PackedSignature::Id(id) => out.put_varint(id.saturating_add(1)),
                PackedSignature::Full(bytes) => {
                    if bytes.len() != Self::BYTES {
                        return Err(EncodeError::Invalid("message signature size"));
                    }
                    out.put_varint(0);
                    out.extend_from_slice(bytes);
                }
            }
            Ok(())
        }

        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            match r.varint()? {
                0 => Ok(PackedSignature::Full(r.take(Self::BYTES)?.to_vec())),
                n if n > 0 => Ok(PackedSignature::Id(n - 1)),
                _ => Err(DecodeError::Invalid("message signature id")),
            }
        }
    }

    /// `FilterMask`: which characters a chat filter replaced.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum FilterMask {
        PassThrough,
        FullyFiltered,
        /// The bit set of the filtered characters, as `BitSet.toLongArray`.
        Partial(Vec<i64>),
    }

    /// `ChatType.Bound`: a registered chat type with the sender's (and a target's) display name.
    #[derive(Debug, Clone, PartialEq)]
    pub struct BoundChatType {
        /// Entry of the `minecraft:chat_type` registry.
        pub chat_type: i32,
        pub name: Component,
        pub target: Option<Component>,
    }
    impl BoundChatType {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            // a registered holder: its id plus one
            out.put_varint(self.chat_type + 1);
            self.name.encode(out)?;
            match &self.target {
                Some(c) => {
                    out.put_bool(true);
                    c.encode(out)?;
                }
                None => out.put_bool(false),
            }
            Ok(())
        }

        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let holder = r.varint()?;
            if holder <= 0 {
                return Err(DecodeError::Invalid("inline chat type"));
            }
            Ok(BoundChatType {
                chat_type: holder - 1,
                name: Component::decode(r)?,
                target: r.optional(Component::decode)?,
            })
        }
    }

    /// `player_chat`: a chat message of a player. `signature` is absent for unsigned messages, which
    /// carry an empty last-seen list.
    #[derive(Debug, Clone, PartialEq)]
    pub struct PlayerChat {
        pub global_index: i32,
        pub sender: Uuid,
        pub index: i32,
        pub signature: Option<Vec<u8>>,
        pub content: String,
        /// Milliseconds since the epoch.
        pub timestamp: i64,
        pub salt: i64,
        pub last_seen: Vec<PackedSignature>,
        pub unsigned_content: Option<Component>,
        pub filter_mask: FilterMask,
        pub chat_type: BoundChatType,
    }
    impl Encode for PlayerChat {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.global_index);
            out.put_uuid(&self.sender);
            out.put_varint(self.index);
            match &self.signature {
                Some(bytes) => {
                    if bytes.len() != PackedSignature::BYTES {
                        return Err(EncodeError::Invalid("message signature size"));
                    }
                    out.put_bool(true);
                    out.extend_from_slice(bytes);
                }
                None => out.put_bool(false),
            }
            out.put_string(&self.content, 256)?;
            out.put_i64(self.timestamp);
            out.put_i64(self.salt);
            if self.last_seen.len() > 20 {
                return Err(EncodeError::Invalid("too many last seen messages"));
            }
            out.put_varint(self.last_seen.len() as i32);
            for signature in &self.last_seen {
                signature.encode(out)?;
            }
            match &self.unsigned_content {
                Some(c) => {
                    out.put_bool(true);
                    c.encode(out)?;
                }
                None => out.put_bool(false),
            }
            match &self.filter_mask {
                FilterMask::PassThrough => out.put_varint(0),
                FilterMask::FullyFiltered => out.put_varint(1),
                FilterMask::Partial(words) => {
                    out.put_varint(2);
                    out.put_varint(words.len() as i32);
                    for w in words {
                        out.put_i64(*w);
                    }
                }
            }
            self.chat_type.encode(out)
        }
    }
    impl Decode for PlayerChat {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let global_index = r.varint()?;
            let sender = r.uuid()?;
            let index = r.varint()?;
            let signature = r.optional(|r| Ok(r.take(PackedSignature::BYTES)?.to_vec()))?;
            let content = r.string(256)?;
            let timestamp = r.i64()?;
            let salt = r.i64()?;
            let count = r.varint()?;
            if !(0..=20).contains(&count) {
                return Err(DecodeError::Invalid("too many last seen messages"));
            }
            let last_seen = (0..count)
                .map(|_| PackedSignature::decode(r))
                .collect::<DecodeResult<Vec<_>>>()?;
            let unsigned_content = r.optional(Component::decode)?;
            let filter_mask = match r.varint()? {
                0 => FilterMask::PassThrough,
                1 => FilterMask::FullyFiltered,
                2 => {
                    let words = r.varint()?;
                    if !(0..=64).contains(&words) {
                        return Err(DecodeError::Invalid("filter mask size"));
                    }
                    FilterMask::Partial((0..words).map(|_| r.i64()).collect::<DecodeResult<_>>()?)
                }
                _ => return Err(DecodeError::Invalid("filter mask type")),
            };
            Ok(PlayerChat {
                global_index,
                sender,
                index,
                signature,
                content,
                timestamp,
                salt,
                last_seen,
                unsigned_content,
                filter_mask,
                chat_type: BoundChatType::decode(r)?,
            })
        }
    }
    packet!(PlayerChat, Play, Clientbound, play::clientbound::PLAYER_CHAT);

    /// `disguised_chat`: a message shown in a chat type's format without a signed origin (`/say`,
    /// `/me`, `/msg`).
    #[derive(Debug, Clone, PartialEq)]
    pub struct DisguisedChat {
        pub message: Component,
        pub chat_type: BoundChatType,
    }
    impl Encode for DisguisedChat {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.message.encode(out)?;
            self.chat_type.encode(out)
        }
    }
    impl Decode for DisguisedChat {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(DisguisedChat {
                message: Component::decode(r)?,
                chat_type: BoundChatType::decode(r)?,
            })
        }
    }
    packet!(DisguisedChat, Play, Clientbound, play::clientbound::DISGUISED_CHAT);

    /// `delete_chat`: the client removes the message with this signature from its chat.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct DeleteChat {
        pub signature: PackedSignature,
    }
    impl Encode for DeleteChat {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.signature.encode(out)
        }
    }
    impl Decode for DeleteChat {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(DeleteChat {
                signature: PackedSignature::decode(r)?,
            })
        }
    }
    packet!(DeleteChat, Play, Clientbound, play::clientbound::DELETE_CHAT);

    /// Action bits of `player_info_update` (bit i = action ordinal i, in this write order).
    pub mod player_info_action {
        pub const ADD_PLAYER: u8 = 1 << 0;
        /// Optional RemoteChatSession.Data follows the ADD_PLAYER fields.
        pub const INITIALIZE_CHAT: u8 = 1 << 1;
        pub const UPDATE_GAME_MODE: u8 = 1 << 2;
        pub const UPDATE_LISTED: u8 = 1 << 3;
        pub const UPDATE_LATENCY: u8 = 1 << 4;
        pub const UPDATE_DISPLAY_NAME: u8 = 1 << 5;
        pub const UPDATE_LIST_ORDER: u8 = 1 << 6;
        pub const UPDATE_HAT: u8 = 1 << 7;
    }

    /// One player in a `player_info_update`. Only the fields selected by the packet's
    /// action bits are written; the others are ignored (and default on decode).
    #[derive(Debug, Clone, PartialEq)]
    pub struct PlayerInfoEntry {
        pub uuid: Uuid,
        pub chat_session: Option<serverbound::ChatSessionUpdate>,
        pub name: String,
        pub properties: Vec<GameProfileProperty>,
        pub game_mode: GameMode,
        pub listed: bool,
        pub latency: i32,
        pub display_name: Option<Component>,
        pub list_order: i32,
        pub show_hat: bool,
    }

    impl PlayerInfoEntry {
        pub fn new(uuid: Uuid, name: impl Into<String>) -> Self {
            PlayerInfoEntry {
                uuid,
                chat_session: None,
                name: name.into(),
                properties: Vec::new(),
                game_mode: GameMode::Survival,
                listed: true,
                latency: 0,
                display_name: None,
                list_order: 0,
                show_hat: true,
            }
        }
    }

    /// `player_info_update`
    #[derive(Debug, Clone, PartialEq)]
    pub struct PlayerInfoUpdate {
        /// OR of [`player_info_action`] bits.
        pub actions: u8,
        pub entries: Vec<PlayerInfoEntry>,
    }

    impl PlayerInfoUpdate {
        /// Everything vanilla sends when a player joins (all actions except chat session).
        pub const INITIALIZING: u8 = player_info_action::ADD_PLAYER
            | player_info_action::UPDATE_GAME_MODE
            | player_info_action::UPDATE_LISTED
            | player_info_action::UPDATE_LATENCY
            | player_info_action::UPDATE_DISPLAY_NAME
            | player_info_action::UPDATE_LIST_ORDER
            | player_info_action::UPDATE_HAT;

        pub fn initializing(entries: Vec<PlayerInfoEntry>) -> Self {
            PlayerInfoUpdate {
                actions: Self::INITIALIZING,
                entries,
            }
        }
    }

    impl Encode for PlayerInfoUpdate {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            use player_info_action::*;
            // Fixed bit set of 8 bits = one byte.
            out.put_u8(self.actions);
            out.put_count(self.entries.len(), i32::MAX as usize)?;
            for e in &self.entries {
                out.put_uuid(&e.uuid);
                if self.actions & ADD_PLAYER != 0 {
                    out.put_string(&e.name, 16)?;
                    encode_properties(&e.properties, out)?;
                }
                if self.actions & INITIALIZE_CHAT != 0 {
                    out.put_bool(e.chat_session.is_some());
                    if let Some(session) = &e.chat_session {
                        session.encode(out)?;
                    }
                }
                if self.actions & UPDATE_GAME_MODE != 0 {
                    out.put_varint(e.game_mode.id());
                }
                if self.actions & UPDATE_LISTED != 0 {
                    out.put_bool(e.listed);
                }
                if self.actions & UPDATE_LATENCY != 0 {
                    out.put_varint(e.latency);
                }
                if self.actions & UPDATE_DISPLAY_NAME != 0 {
                    match &e.display_name {
                        Some(c) => {
                            out.put_bool(true);
                            c.encode(out)?;
                        }
                        None => out.put_bool(false),
                    }
                }
                if self.actions & UPDATE_LIST_ORDER != 0 {
                    out.put_varint(e.list_order);
                }
                if self.actions & UPDATE_HAT != 0 {
                    out.put_bool(e.show_hat);
                }
            }
            Ok(())
        }
    }

    impl Decode for PlayerInfoUpdate {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            use player_info_action::*;
            let actions = r.u8()?;
            let entries = r.list(i32::MAX as usize, |r| {
                let mut e = PlayerInfoEntry::new(r.uuid()?, "");
                if actions & ADD_PLAYER != 0 {
                    e.name = r.string(16)?;
                    e.properties = decode_properties(r)?;
                }
                if actions & INITIALIZE_CHAT != 0 {
                    e.chat_session = r.optional(serverbound::ChatSessionUpdate::decode)?;
                }
                if actions & UPDATE_GAME_MODE != 0 {
                    e.game_mode = GameMode::from_id(r.varint()?)?;
                }
                if actions & UPDATE_LISTED != 0 {
                    e.listed = r.bool()?;
                }
                if actions & UPDATE_LATENCY != 0 {
                    e.latency = r.varint()?;
                }
                if actions & UPDATE_DISPLAY_NAME != 0 {
                    e.display_name = r.optional(Component::decode)?;
                }
                if actions & UPDATE_LIST_ORDER != 0 {
                    e.list_order = r.varint()?;
                }
                if actions & UPDATE_HAT != 0 {
                    e.show_hat = r.bool()?;
                }
                Ok(e)
            })?;
            Ok(PlayerInfoUpdate { actions, entries })
        }
    }
    packet!(
        PlayerInfoUpdate,
        Play,
        Clientbound,
        play::clientbound::PLAYER_INFO_UPDATE
    );

    /// `player_info_remove`
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PlayerInfoRemove {
        pub uuids: Vec<Uuid>,
    }
    impl Encode for PlayerInfoRemove {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.uuids.len(), i32::MAX as usize)?;
            self.uuids.iter().for_each(|u| out.put_uuid(u));
            Ok(())
        }
    }
    impl Decode for PlayerInfoRemove {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let n = r.count(r.remaining() / 16)?;
            let mut uuids = Vec::with_capacity(n);
            for _ in 0..n {
                uuids.push(r.uuid()?);
            }
            Ok(PlayerInfoRemove { uuids })
        }
    }
    packet!(
        PlayerInfoRemove,
        Play,
        Clientbound,
        play::clientbound::PLAYER_INFO_REMOVE
    );

    /// `player_abilities`
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct PlayerAbilities {
        pub invulnerable: bool,
        pub flying: bool,
        pub can_fly: bool,
        pub instabuild: bool,
        /// Vanilla default 0.05.
        pub flying_speed: f32,
        /// Vanilla default 0.1.
        pub walking_speed: f32,
    }
    impl Encode for PlayerAbilities {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            let flags = u8::from(self.invulnerable)
                | u8::from(self.flying) << 1
                | u8::from(self.can_fly) << 2
                | u8::from(self.instabuild) << 3;
            out.put_u8(flags);
            out.put_f32(self.flying_speed);
            out.put_f32(self.walking_speed);
            Ok(())
        }
    }
    impl Decode for PlayerAbilities {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let flags = r.u8()?;
            Ok(PlayerAbilities {
                invulnerable: flags & 1 != 0,
                flying: flags & 2 != 0,
                can_fly: flags & 4 != 0,
                instabuild: flags & 8 != 0,
                flying_speed: r.f32()?,
                walking_speed: r.f32()?,
            })
        }
    }
    packet!(
        PlayerAbilities,
        Play,
        Clientbound,
        play::clientbound::PLAYER_ABILITIES
    );

    /// `add_entity`.
    #[derive(Debug, Clone, PartialEq)]
    pub struct AddEntity {
        pub entity_id: i32,
        pub uuid: Uuid,
        /// Network id in the static `minecraft:entity_type` registry, see [`entity_type`].
        pub entity_type: i32,
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub dx: f64,
        pub dy: f64,
        pub dz: f64,
        /// Packed angles, see [`pack_degrees`].
        pub x_rot: i8,
        pub y_rot: i8,
        pub y_head_rot: i8,
        /// Entity-specific data (0 for players and items).
        pub data: i32,
    }
    impl Encode for AddEntity {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_uuid(&self.uuid);
            out.put_varint(self.entity_type);
            out.put_f64(self.x);
            out.put_f64(self.y);
            out.put_f64(self.z);
            encode_lp_vec3(self.dx, self.dy, self.dz, out);
            out.put_u8(self.x_rot as u8);
            out.put_u8(self.y_rot as u8);
            out.put_u8(self.y_head_rot as u8);
            out.put_varint(self.data);
            Ok(())
        }
    }
    impl Decode for AddEntity {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let uuid = r.uuid()?;
            let entity_type = r.varint()?;
            let (x, y, z) = (r.f64()?, r.f64()?, r.f64()?);
            let (dx, dy, dz) = decode_lp_vec3(r)?;
            Ok(AddEntity {
                entity_id,
                uuid,
                entity_type,
                x,
                y,
                z,
                dx,
                dy,
                dz,
                x_rot: r.i8()?,
                y_rot: r.i8()?,
                y_head_rot: r.i8()?,
                data: r.varint()?,
            })
        }
    }
    packet!(AddEntity, Play, Clientbound, play::clientbound::ADD_ENTITY);

    /// `remove_entities`
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RemoveEntities {
        pub entity_ids: Vec<i32>,
    }
    impl Encode for RemoveEntities {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.entity_ids.len(), i32::MAX as usize)?;
            self.entity_ids.iter().for_each(|id| out.put_varint(*id));
            Ok(())
        }
    }
    impl Decode for RemoveEntities {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(RemoveEntities {
                entity_ids: r.list(i32::MAX as usize, |r| r.varint())?,
            })
        }
    }
    packet!(
        RemoveEntities,
        Play,
        Clientbound,
        play::clientbound::REMOVE_ENTITIES
    );

    /// Absolute PositionPath.STEPPED. Position comes before tickOffset, unlike
    /// the relative DeltaStep wire format. Offsets are per step, not cumulative.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct PositionStep {
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub ticks: i32,
    }

    /// Same wire packet as EntityPositionSync, retaining all interpolation
    /// points for callers that need more than just the resolved endpoint.
    #[derive(Debug, Clone, PartialEq)]
    pub struct SteppedEntityPositionSync {
        pub entity_id: i32,
        pub steps: Vec<PositionStep>,
        pub yaw: f32,
        pub pitch: f32,
        pub on_ground: bool,
    }
    impl SteppedEntityPositionSync {
        fn read_steps(entity_id: i32, r: &mut Reader<'_>) -> DecodeResult<Self> {
            let n = r.count(r.remaining().saturating_sub(9) / 25)?;
            if n == 0 {
                return Err(DecodeError::Invalid("empty position path"));
            }
            let mut steps = Vec::with_capacity(n);
            for _ in 0..n {
                let step = PositionStep {
                    x: r.f64()?,
                    y: r.f64()?,
                    z: r.f64()?,
                    ticks: r.varint()?,
                };
                if step.ticks <= 0 {
                    return Err(DecodeError::Invalid("invalid position step duration"));
                }
                steps.push(step);
            }
            Ok(Self {
                entity_id,
                steps,
                yaw: r.f32()?,
                pitch: r.f32()?,
                on_ground: r.bool()?,
            })
        }
    }
    impl Encode for SteppedEntityPositionSync {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            if self.steps.is_empty() || self.steps.iter().any(|s| s.ticks <= 0) {
                return Err(EncodeError::Invalid("empty or invalid position path"));
            }
            out.put_varint(self.entity_id);
            out.put_varint(1);
            out.put_count(self.steps.len(), i32::MAX as usize)?;
            for step in &self.steps {
                out.put_f64(step.x);
                out.put_f64(step.y);
                out.put_f64(step.z);
                out.put_varint(step.ticks);
            }
            out.put_f32(self.yaw);
            out.put_f32(self.pitch);
            out.put_bool(self.on_ground);
            Ok(())
        }
    }
    impl Decode for SteppedEntityPositionSync {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let id = r.varint()?;
            if r.varint()? != 1 {
                return Err(DecodeError::Invalid("expected stepped position path"));
            }
            Self::read_steps(id, r)
        }
    }
    packet!(
        SteppedEntityPositionSync,
        Play,
        Clientbound,
        play::clientbound::ENTITY_POSITION_SYNC
    );

    /// Endpoint view of entity_position_sync: emit a linear path and read
    /// either valid path type. Use SteppedEntityPositionSync for complete steps.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct EntityPositionSync {
        pub entity_id: i32,
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub yaw: f32,
        pub pitch: f32,
        pub on_ground: bool,
    }
    impl Encode for EntityPositionSync {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_varint(0); // PositionPath.Type.LINEAR
            out.put_f64(self.x);
            out.put_f64(self.y);
            out.put_f64(self.z);
            out.put_f32(self.yaw);
            out.put_f32(self.pitch);
            out.put_bool(self.on_ground);
            Ok(())
        }
    }
    impl Decode for EntityPositionSync {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            match r.varint()? {
                0 => {}
                1 => {
                    let path = SteppedEntityPositionSync::read_steps(entity_id, r)?;
                    let end = path.steps.last().ok_or(DecodeError::Invalid("empty position path"))?;
                    return Ok(Self {
                        entity_id,
                        x: end.x,
                        y: end.y,
                        z: end.z,
                        yaw: path.yaw,
                        pitch: path.pitch,
                        on_ground: path.on_ground,
                    });
                }
                _ => return Err(DecodeError::Invalid("unknown position path")),
            }
            Ok(EntityPositionSync {
                entity_id,
                x: r.f64()?,
                y: r.f64()?,
                z: r.f64()?,
                yaw: r.f32()?,
                pitch: r.f32()?,
                on_ground: r.bool()?,
            })
        }
    }
    packet!(
        EntityPositionSync,
        Play,
        Clientbound,
        play::clientbound::ENTITY_POSITION_SYNC
    );

    /// `set_passengers`: the complete passenger list of a vehicle.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetPassengers {
        pub vehicle: i32,
        pub passengers: Vec<i32>,
    }
    impl Encode for SetPassengers {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.vehicle);
            out.put_count(self.passengers.len(), i32::MAX as usize)?;
            self.passengers.iter().for_each(|id| out.put_varint(*id));
            Ok(())
        }
    }
    impl Decode for SetPassengers {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetPassengers {
                vehicle: r.varint()?,
                passengers: r.list(i32::MAX as usize, |r| r.varint())?,
            })
        }
    }
    packet!(
        SetPassengers,
        Play,
        Clientbound,
        play::clientbound::SET_PASSENGERS
    );

    /// `set_entity_link`: a lead from `source` to `holder` (`0` clears it).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SetEntityLink {
        pub source: i32,
        pub holder: i32,
    }
    impl Encode for SetEntityLink {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i32(self.source);
            out.put_i32(self.holder);
            Ok(())
        }
    }
    impl Decode for SetEntityLink {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetEntityLink {
                source: r.i32()?,
                holder: r.i32()?,
            })
        }
    }
    packet!(
        SetEntityLink,
        Play,
        Clientbound,
        play::clientbound::SET_ENTITY_LINK
    );

    /// `move_vehicle` (clientbound): corrects the ridden vehicle's position.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct MoveVehicle {
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub yaw: f32,
        pub pitch: f32,
    }
    impl Encode for MoveVehicle {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f64(self.x);
            out.put_f64(self.y);
            out.put_f64(self.z);
            out.put_f32(self.yaw);
            out.put_f32(self.pitch);
            Ok(())
        }
    }
    impl Decode for MoveVehicle {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(MoveVehicle {
                x: r.f64()?,
                y: r.f64()?,
                z: r.f64()?,
                yaw: r.f32()?,
                pitch: r.f32()?,
            })
        }
    }
    packet!(
        MoveVehicle,
        Play,
        Clientbound,
        play::clientbound::MOVE_VEHICLE
    );

    /// `rotate_head`: head yaw as a packed angle, see [`pack_degrees`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct RotateHead {
        pub entity_id: i32,
        pub y_head_rot: i8,
    }
    impl Encode for RotateHead {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_u8(self.y_head_rot as u8);
            Ok(())
        }
    }
    impl Decode for RotateHead {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(RotateHead {
                entity_id: r.varint()?,
                y_head_rot: r.i8()?,
            })
        }
    }
    packet!(
        RotateHead,
        Play,
        Clientbound,
        play::clientbound::ROTATE_HEAD
    );

    /// `swing_animation`: see [`swing`] for the values. (`animate`, a different packet, only
    /// carries wake-up and critical-hit effects.)
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SwingAnimation {
        pub entity_id: i32,
        pub hand: i32,
        pub animation: i32,
        pub duration: i32,
    }
    impl Encode for SwingAnimation {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_varint(self.hand);
            out.put_varint(self.animation);
            out.put_varint(self.duration);
            Ok(())
        }
    }
    impl Decode for SwingAnimation {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SwingAnimation {
                entity_id: r.varint()?,
                hand: r.varint()?,
                animation: r.varint()?,
                duration: r.varint()?,
            })
        }
    }
    packet!(
        SwingAnimation,
        Play,
        Clientbound,
        play::clientbound::SWING_ANIMATION
    );

    /// `set_entity_data` restricted to byte-typed values (serializer id 0), which is all this
    /// server sends. Each item is `(index, value)`; the list ends with an `0xFF` marker.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetEntityDataBytes {
        pub entity_id: i32,
        pub items: Vec<(u8, u8)>,
    }
    impl Encode for SetEntityDataBytes {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            for (index, value) in &self.items {
                if *index == 0xFF {
                    return Err(EncodeError::Invalid(
                        "entity data index 255 is the end marker",
                    ));
                }
                out.put_u8(*index);
                out.put_varint(0); // EntityDataSerializers.BYTE
                out.put_u8(*value);
            }
            out.put_u8(0xFF);
            Ok(())
        }
    }
    impl Decode for SetEntityDataBytes {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let mut items = Vec::new();
            loop {
                let index = r.u8()?;
                if index == 0xFF {
                    break;
                }
                if r.varint()? != 0 {
                    return Err(DecodeError::Invalid("unsupported entity data type"));
                }
                items.push((index, r.u8()?));
            }
            Ok(SetEntityDataBytes { entity_id, items })
        }
    }
    packet!(
        SetEntityDataBytes,
        Play,
        Clientbound,
        play::clientbound::SET_ENTITY_DATA
    );

    /// Landing visual, after the authoritative block update. Same wire body, distinct ID.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct AddTransientBlock {
        pub pos: BlockPos,
        pub state: i32,
    }
    impl Encode for AddTransientBlock {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            BlockUpdate { pos: self.pos, state: self.state }.encode(out)
        }
    }
    impl Decode for AddTransientBlock {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let BlockUpdate { pos, state } = BlockUpdate::decode(r)?;
            Ok(Self { pos, state })
        }
    }
    packet!(
        AddTransientBlock,
        Play,
        Clientbound,
        play::clientbound::ADD_TRANSIENT_BLOCK
    );

    /// `block_update`: one block changed (`state` is the global block state id).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct BlockUpdate {
        pub pos: BlockPos,
        pub state: i32,
    }
    impl Encode for BlockUpdate {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.pos.encode(out)?;
            out.put_varint(self.state);
            Ok(())
        }
    }
    impl Decode for BlockUpdate {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(BlockUpdate {
                pos: BlockPos::decode(r)?,
                state: r.varint()?,
            })
        }
    }
    packet!(
        BlockUpdate,
        Play,
        Clientbound,
        play::clientbound::BLOCK_UPDATE
    );

    /// `block_entity_data`: the update tag of one block entity (a sign's text, a campfire's food).
    #[derive(Debug, Clone, PartialEq)]
    pub struct BlockEntityData {
        pub pos: BlockPos,
        /// Network id in the static `minecraft:block_entity_type` registry.
        pub type_id: i32,
        pub data: composter_nbt::Tag,
    }
    impl Encode for BlockEntityData {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.pos.encode(out)?;
            out.put_varint(self.type_id);
            out.put_nbt(&self.data)
        }
    }
    impl Decode for BlockEntityData {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(BlockEntityData {
                pos: BlockPos::decode(r)?,
                type_id: r.varint()?,
                data: r.nbt()?,
            })
        }
    }
    packet!(
        BlockEntityData,
        Play,
        Clientbound,
        play::clientbound::BLOCK_ENTITY_DATA
    );

    /// `open_book`: the client opens the reading screen of the written book in `hand`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct OpenBook {
        /// 0 main hand, 1 off hand.
        pub hand: i32,
    }
    impl Encode for OpenBook {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.hand);
            Ok(())
        }
    }
    impl Decode for OpenBook {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(OpenBook { hand: r.varint()? })
        }
    }
    packet!(OpenBook, Play, Clientbound, play::clientbound::OPEN_BOOK);

    /// `open_sign_editor`: the client opens the sign editor for one side.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct OpenSignEditor {
        pub pos: BlockPos,
        pub is_front_text: bool,
    }
    impl Encode for OpenSignEditor {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.pos.encode(out)?;
            out.put_bool(self.is_front_text);
            Ok(())
        }
    }
    impl Decode for OpenSignEditor {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(OpenSignEditor {
                pos: BlockPos::decode(r)?,
                is_front_text: r.bool()?,
            })
        }
    }
    packet!(
        OpenSignEditor,
        Play,
        Clientbound,
        play::clientbound::OPEN_SIGN_EDITOR
    );

    varint_packet!(
        /// `block_changed_ack`: the server has handled every block action up to `sequence`.
        BlockChangedAck,
        sequence,
        BLOCK_CHANGED_ACK
    );
    varint_packet!(
        /// `set_held_slot`: the server selects a hotbar slot (0..=8).
        SetHeldSlot,
        slot,
        SET_HELD_SLOT
    );

    /// `set_player_inventory`: one slot of the player's own inventory (`Inventory` numbering:
    /// 0..=8 hotbar, 9..=35 storage, 36..=39 armor, 40 off-hand). `None` empties the slot.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetPlayerInventory {
        pub slot: i32,
        pub contents: Option<ItemStack>,
    }
    impl Encode for SetPlayerInventory {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.slot);
            ItemStack::encode_optional(self.contents.as_ref(), out)
        }
    }
    impl Decode for SetPlayerInventory {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetPlayerInventory {
                slot: r.varint()?,
                contents: ItemStack::decode_optional(r)?,
            })
        }
    }
    packet!(
        SetPlayerInventory,
        Play,
        Clientbound,
        play::clientbound::SET_PLAYER_INVENTORY
    );

    /// `light_update`: the light of an already sent chunk (same light data as
    /// `level_chunk_with_light`).
    #[derive(Debug, Clone, PartialEq)]
    pub struct LightUpdate {
        pub x: i32,
        pub z: i32,
        pub light: LightData,
    }
    impl Encode for LightUpdate {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.x);
            out.put_varint(self.z);
            self.light.sky_mask.encode(out)?;
            self.light.block_mask.encode(out)?;
            self.light.empty_sky_mask.encode(out)?;
            self.light.empty_block_mask.encode(out)?;
            encode_light_arrays(&self.light.sky_updates, out)?;
            encode_light_arrays(&self.light.block_updates, out)
        }
    }
    impl Decode for LightUpdate {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(LightUpdate {
                x: r.varint()?,
                z: r.varint()?,
                light: LightData {
                    sky_mask: BitSet::decode(r)?,
                    block_mask: BitSet::decode(r)?,
                    empty_sky_mask: BitSet::decode(r)?,
                    empty_block_mask: BitSet::decode(r)?,
                    sky_updates: decode_light_arrays(r)?,
                    block_updates: decode_light_arrays(r)?,
                },
            })
        }
    }
    packet!(
        LightUpdate,
        Play,
        Clientbound,
        play::clientbound::LIGHT_UPDATE
    );

    /// `set_default_spawn_position`
    #[derive(Debug, Clone, PartialEq)]
    pub struct SetDefaultSpawnPosition {
        pub dimension: Identifier,
        pub pos: BlockPos,
        pub yaw: f32,
        pub pitch: f32,
    }
    impl Encode for SetDefaultSpawnPosition {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.dimension.encode(out)?;
            self.pos.encode(out)?;
            out.put_f32(self.yaw);
            out.put_f32(self.pitch);
            Ok(())
        }
    }
    impl Decode for SetDefaultSpawnPosition {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetDefaultSpawnPosition {
                dimension: Identifier::decode(r)?,
                pos: BlockPos::decode(r)?,
                yaw: r.f32()?,
                pitch: r.f32()?,
            })
        }
    }
    packet!(
        SetDefaultSpawnPosition,
        Play,
        Clientbound,
        play::clientbound::SET_DEFAULT_SPAWN_POSITION
    );

    /// Typed value inside [`SetEntityData`].
    #[derive(Debug, Clone, PartialEq)]
    pub enum EntityDataValue {
        /// 26.3 ParticleTypes.STREAM_CODEC: registry id followed by its typed options.
        Particle { kind: i32, options: Vec<u8> },
        Byte(u8),
        Int(i32),
        /// `EntityDataSerializers.LONG`.
        Long(i64),
        Float(f32),
        Boolean(bool),
        ChickenVariant(i32),
        CatVariant(i32),
        WolfVariant(i32),
        ItemStack(Option<Box<ItemStack>>),
        Pose(i32),
        /// `EntityDataSerializers.OPTIONAL_BLOCK_POS`.
        OptionalBlockPos(Option<BlockPos>),
        /// `EntityDataSerializers.OPTIONAL_BLOCK_STATE`: the state id, 0 for none (an
        /// enderman's carried block).
        OptionalBlockState(i32),
        /// `VillagerData`: villager type, profession and level.
        VillagerData(i32, i32, i32),
        /// `EntityDataSerializers.DIRECTION`: the 3D data value (`0` down to `5` east).
        Direction(i32),
        /// `EntityDataSerializers.PAINTING_VARIANT`: a registered variant by registry id.
        PaintingVariant(i32),
        /// `EntityDataSerializers.ROTATIONS`: three angles in degrees (an armor stand's pose).
        Rotations([f32; 3]),
        /// `EntityDataSerializers.DYE_COLOR`: the `DyeColor` id (`0` white to `15` black).
        DyeColor(i32),
        /// `EntityDataSerializers.OPTIONAL_UNSIGNED_INT`: `None` is sent as `0`, a value as
        /// `value + 1` (a shoulder parrot's variant).
        OptionalUnsignedInt(Option<i32>),
        /// `EntityDataSerializers.OPTIONAL_COMPONENT`: a presence boolean and the component as
        /// network NBT (an entity's custom name). The component is kept as raw NBT so translatable
        /// and styled names are forwarded unchanged.
        OptionalComponent(Option<composter_nbt::Tag>),
        /// A serializer that carries one varint (an enum such as the armadillo or sniffer
        /// state): the serializer id from the entity data table and the value.
        Varint(i32, i32),
        /// `EntityDataSerializers.VECTOR3` (a display's translation and scale).
        Vector3([f32; 3]),
        /// `EntityDataSerializers.QUATERNION` (a display's rotations).
        Quaternion([f32; 4]),
        /// `EntityDataSerializers.COMPONENT`: the component as network NBT (a text display's text).
        Component(composter_nbt::Tag),
    }

    /// Operation of a `boss_event` packet.
    #[derive(Debug, Clone, PartialEq)]
    pub enum BossEventAction {
        Add {
            name: Component,
            progress: f32,
            color: i32,
            overlay: i32,
            flags: u8,
        },
        Remove,
        UpdateProgress(f32),
        UpdateName(Component),
        UpdateStyle {
            color: i32,
            overlay: i32,
        },
        UpdateProperties(u8),
    }

    /// `boss_event`: the boss bar shown at the top of the screen.
    #[derive(Debug, Clone, PartialEq)]
    pub struct BossEvent {
        pub id: Uuid,
        pub action: BossEventAction,
    }
    impl Encode for BossEvent {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_uuid(&self.id);
            match &self.action {
                BossEventAction::Add {
                    name,
                    progress,
                    color,
                    overlay,
                    flags,
                } => {
                    out.put_varint(0);
                    name.encode(out)?;
                    out.put_f32(*progress);
                    out.put_varint(*color);
                    out.put_varint(*overlay);
                    out.put_u8(*flags);
                }
                BossEventAction::Remove => out.put_varint(1),
                BossEventAction::UpdateProgress(progress) => {
                    out.put_varint(2);
                    out.put_f32(*progress);
                }
                BossEventAction::UpdateName(name) => {
                    out.put_varint(3);
                    name.encode(out)?;
                }
                BossEventAction::UpdateStyle { color, overlay } => {
                    out.put_varint(4);
                    out.put_varint(*color);
                    out.put_varint(*overlay);
                }
                BossEventAction::UpdateProperties(flags) => {
                    out.put_varint(5);
                    out.put_u8(*flags);
                }
            }
            Ok(())
        }
    }
    impl Decode for BossEvent {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let id = r.uuid()?;
            let action = match r.varint()? {
                0 => BossEventAction::Add {
                    name: Component::decode(r)?,
                    progress: r.f32()?,
                    color: r.varint()?,
                    overlay: r.varint()?,
                    flags: r.u8()?,
                },
                1 => BossEventAction::Remove,
                2 => BossEventAction::UpdateProgress(r.f32()?),
                3 => BossEventAction::UpdateName(Component::decode(r)?),
                4 => BossEventAction::UpdateStyle {
                    color: r.varint()?,
                    overlay: r.varint()?,
                },
                5 => BossEventAction::UpdateProperties(r.u8()?),
                _ => return Err(DecodeError::Invalid("unknown boss event operation")),
            };
            Ok(BossEvent { id, action })
        }
    }
    packet!(BossEvent, Play, Clientbound, play::clientbound::BOSS_EVENT);

    /// `set_entity_data` supporting the metadata serializers used by the frontend.
    #[derive(Debug, Clone, PartialEq)]
    pub struct SetEntityData {
        pub entity_id: i32,
        pub items: Vec<(u8, EntityDataValue)>,
    }
    /// Particles are not length-prefixed. Consume exactly one set of ParticleOptions
    /// so a later metadata field (or a 0xff byte in a colour) is not a terminator.
    /// Ids are those of the 26.3 registry, composter-data/data/particles.tsv.
    fn particle_options<'a>(r: &mut Reader<'a>, kind: i32) -> DecodeResult<&'a [u8]> {
        let before = r.peek_rest();
        match kind {
            1 | 2 | 36 | 115 | 121 | 125 => { r.varint()?; } // block states, shriek
            7 | 10 | 15 | 28 | 46 | 48 | 52 => { r.take(4)?; }
            8 | 9 | 21 | 23 | 56 => { r.take(8)?; }
            22 => { r.take(12)?; } // dust transition
            57 => { ItemStack::decode_template(r)?; }
            58 => { // vibration: PositionSource followed by travel time
                match r.varint()? {
                    0 => { r.take(8)?; }
                    1 => { r.varint()?; r.f32()?; }
                    _ => return Err(DecodeError::Invalid("unknown particle position source")),
                }
                r.varint()?;
            }
            59 => { r.take(28)?; r.varint()?; } // trail
            0..=127 => {}
            _ => return Err(DecodeError::Invalid("unknown particle type")),
        }
        Ok(&before[..before.len() - r.remaining()])
    }

    impl Encode for SetEntityData {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            for (index, value) in &self.items {
                if *index == 0xFF {
                    return Err(EncodeError::Invalid(
                        "entity data index 255 is the end marker",
                    ));
                }
                out.put_u8(*index);
                match value {
                    EntityDataValue::Particle { kind, options } => {
                        let mut check = Reader::new(options);
                        if particle_options(&mut check, *kind).is_err() || !check.is_empty() {
                            return Err(EncodeError::Invalid("invalid entity particle options"));
                        }
                        out.put_varint(entity_data_serializer::PARTICLE);
                        out.put_varint(*kind);
                        out.extend_from_slice(options);
                    }
                    EntityDataValue::Byte(v) => {
                        out.put_varint(entity_data_serializer::BYTE);
                        out.put_u8(*v);
                    }
                    EntityDataValue::Int(v) => {
                        out.put_varint(entity_data_serializer::INT);
                        out.put_varint(*v);
                    }
                    EntityDataValue::Long(v) => {
                        out.put_varint(entity_data_serializer::LONG);
                        out.put_varlong(*v);
                    }
                    EntityDataValue::Float(v) => {
                        out.put_varint(entity_data_serializer::FLOAT);
                        out.put_f32(*v);
                    }
                    EntityDataValue::Boolean(v) => {
                        out.put_varint(entity_data_serializer::BOOLEAN);
                        out.put_bool(*v);
                    }
                    EntityDataValue::CatVariant(v) => {
                        out.put_varint(entity_data_serializer::CAT_VARIANT);
                        out.put_varint(*v);
                    }
                    EntityDataValue::WolfVariant(v) => {
                        out.put_varint(entity_data_serializer::WOLF_VARIANT);
                        out.put_varint(*v);
                    }
                    EntityDataValue::ChickenVariant(v) => {
                        out.put_varint(entity_data_serializer::CHICKEN_VARIANT);
                        out.put_varint(*v);
                    }
                    EntityDataValue::ItemStack(stack) => {
                        out.put_varint(entity_data_serializer::ITEM_STACK);
                        ItemStack::encode_optional(stack.as_deref(), out)?;
                    }
                    EntityDataValue::Pose(pose_id) => {
                        out.put_varint(entity_data_serializer::POSE);
                        out.put_varint(*pose_id);
                    }
                    EntityDataValue::OptionalBlockPos(pos) => {
                        out.put_varint(entity_data_serializer::OPTIONAL_BLOCK_POS);
                        out.put_bool(pos.is_some());
                        if let Some(pos) = pos {
                            pos.encode(out)?;
                        }
                    }
                    EntityDataValue::OptionalBlockState(state) => {
                        out.put_varint(entity_data_serializer::OPTIONAL_BLOCK_STATE);
                        out.put_varint(*state);
                    }
                    EntityDataValue::VillagerData(kind, profession, level) => {
                        out.put_varint(entity_data_serializer::VILLAGER_DATA);
                        out.put_varint(*kind);
                        out.put_varint(*profession);
                        out.put_varint(*level);
                    }
                    EntityDataValue::Direction(face) => {
                        out.put_varint(entity_data_serializer::DIRECTION);
                        out.put_varint(*face);
                    }
                    EntityDataValue::PaintingVariant(id) => {
                        out.put_varint(entity_data_serializer::PAINTING_VARIANT);
                        // `ByteBufCodecs.holder`: `0` would announce a direct holder.
                        out.put_varint(*id + 1);
                    }
                    EntityDataValue::Rotations(angles) => {
                        out.put_varint(entity_data_serializer::ROTATIONS);
                        for angle in angles {
                            out.put_f32(*angle);
                        }
                    }
                    EntityDataValue::Varint(serializer, value) => {
                        out.put_varint(*serializer);
                        out.put_varint(*value);
                    }
                    EntityDataValue::DyeColor(id) => {
                        out.put_varint(entity_data_serializer::DYE_COLOR);
                        out.put_varint(*id);
                    }
                    EntityDataValue::OptionalUnsignedInt(value) => {
                        out.put_varint(entity_data_serializer::OPTIONAL_UNSIGNED_INT);
                        out.put_varint(value.map_or(0, |v| v + 1));
                    }
                    EntityDataValue::Vector3(v) => {
                        out.put_varint(entity_data_serializer::VECTOR3);
                        for f in v {
                            out.put_f32(*f);
                        }
                    }
                    EntityDataValue::Quaternion(v) => {
                        out.put_varint(entity_data_serializer::QUATERNION);
                        for f in v {
                            out.put_f32(*f);
                        }
                    }
                    EntityDataValue::Component(tag) => {
                        out.put_varint(entity_data_serializer::COMPONENT);
                        out.put_nbt(tag)?;
                    }
                    EntityDataValue::OptionalComponent(name) => {
                        out.put_varint(entity_data_serializer::OPTIONAL_COMPONENT);
                        out.put_bool(name.is_some());
                        if let Some(tag) = name {
                            out.put_nbt(tag)?;
                        }
                    }
                }
            }
            out.put_u8(0xFF);
            Ok(())
        }
    }
    impl Decode for SetEntityData {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let mut items = Vec::new();
            loop {
                let index = r.u8()?;
                if index == 0xFF {
                    break;
                }
                let val = match r.varint()? {
                    entity_data_serializer::PARTICLE => {
                        let kind = r.varint()?;
                        EntityDataValue::Particle { kind, options: particle_options(r, kind)?.to_vec() }
                    }
                    entity_data_serializer::BYTE => EntityDataValue::Byte(r.u8()?),
                    entity_data_serializer::INT => EntityDataValue::Int(r.varint()?),
                    entity_data_serializer::LONG => EntityDataValue::Long(r.varlong()?),
                    entity_data_serializer::FLOAT => EntityDataValue::Float(r.f32()?),
                    entity_data_serializer::BOOLEAN => EntityDataValue::Boolean(r.bool()?),
                    entity_data_serializer::CAT_VARIANT => EntityDataValue::CatVariant(r.varint()?),
                    entity_data_serializer::WOLF_VARIANT => EntityDataValue::WolfVariant(r.varint()?),
                    entity_data_serializer::CHICKEN_VARIANT => {
                        EntityDataValue::ChickenVariant(r.varint()?)
                    }
                    serializer @ (entity_data_serializer::CAT_SOUND_VARIANT
                    | entity_data_serializer::COW_VARIANT
                    | entity_data_serializer::COW_SOUND_VARIANT
                    | entity_data_serializer::WOLF_SOUND_VARIANT
                    | entity_data_serializer::PIG_VARIANT
                    | entity_data_serializer::PIG_SOUND_VARIANT
                    | entity_data_serializer::CHICKEN_SOUND_VARIANT
                    | entity_data_serializer::FROG_VARIANT
                    | entity_data_serializer::ZOMBIE_NAUTILUS_VARIANT
                    | entity_data_serializer::COPPER_GOLEM_STATE
                    | entity_data_serializer::WEATHERING_COPPER_STATE) => {
                        EntityDataValue::Varint(serializer, r.varint()?)
                    }
                    entity_data_serializer::ITEM_STACK => {
                        EntityDataValue::ItemStack(ItemStack::decode_optional(r)?.map(Box::new))
                    }
                    entity_data_serializer::POSE => EntityDataValue::Pose(r.varint()?),
                    entity_data_serializer::OPTIONAL_BLOCK_POS => {
                        EntityDataValue::OptionalBlockPos(if r.bool()? {
                            Some(BlockPos::decode(r)?)
                        } else {
                            None
                        })
                    }
                    entity_data_serializer::OPTIONAL_BLOCK_STATE => {
                        EntityDataValue::OptionalBlockState(r.varint()?)
                    }
                    entity_data_serializer::VILLAGER_DATA => {
                        EntityDataValue::VillagerData(r.varint()?, r.varint()?, r.varint()?)
                    }
                    entity_data_serializer::DIRECTION => EntityDataValue::Direction(r.varint()?),
                    entity_data_serializer::PAINTING_VARIANT => match r.varint()? {
                        0 => {
                            return Err(DecodeError::Invalid("direct painting variants"));
                        }
                        id => EntityDataValue::PaintingVariant(id - 1),
                    },
                    entity_data_serializer::ROTATIONS => {
                        EntityDataValue::Rotations([r.f32()?, r.f32()?, r.f32()?])
                    }
                    entity_data_serializer::DYE_COLOR => EntityDataValue::DyeColor(r.varint()?),
                    entity_data_serializer::OPTIONAL_UNSIGNED_INT => {
                        EntityDataValue::OptionalUnsignedInt(match r.varint()? {
                            0 => None,
                            v => Some(v - 1),
                        })
                    }
                    entity_data_serializer::VECTOR3 => {
                        EntityDataValue::Vector3([r.f32()?, r.f32()?, r.f32()?])
                    }
                    entity_data_serializer::QUATERNION => {
                        EntityDataValue::Quaternion([r.f32()?, r.f32()?, r.f32()?, r.f32()?])
                    }
                    entity_data_serializer::COMPONENT => EntityDataValue::Component(r.nbt()?),
                    entity_data_serializer::OPTIONAL_COMPONENT => {
                        EntityDataValue::OptionalComponent(if r.bool()? { Some(r.nbt()?) } else { None })
                    }
                    _ => return Err(DecodeError::Invalid("unsupported entity data type")),
                };
                items.push((index, val));
            }
            Ok(SetEntityData { entity_id, items })
        }
    }
    packet!(
        SetEntityData,
        Play,
        Clientbound,
        play::clientbound::SET_ENTITY_DATA
    );

    /// One decoration of a `map_item_data` packet (`MapDecoration`). The name is not sent.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct MapDecorationWire {
        /// `minecraft:map_decoration_type` registry id.
        pub kind: i32,
        pub x: i8,
        pub y: i8,
        /// `0..16`.
        pub rotation: u8,
    }

    /// The colour patch of a `map_item_data` packet (`MapItemSavedData.MapPatch`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct MapPatchWire {
        pub start_x: u8,
        pub start_y: u8,
        pub width: u8,
        pub height: u8,
        pub colors: Vec<u8>,
    }

    /// `map_item_data` (`ClientboundMapItemDataPacket`): map pixels and decorations.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct MapItemData {
        pub map_id: i32,
        pub scale: u8,
        pub locked: bool,
        pub decorations: Option<Vec<MapDecorationWire>>,
        pub patch: Option<MapPatchWire>,
    }
    impl Encode for MapItemData {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.map_id);
            out.put_u8(self.scale);
            out.put_bool(self.locked);
            out.put_bool(self.decorations.is_some());
            if let Some(list) = &self.decorations {
                out.put_count(list.len(), 1024)?;
                for d in list {
                    out.put_varint(d.kind);
                    out.put_u8(d.x as u8);
                    out.put_u8(d.y as u8);
                    out.put_u8(d.rotation & 15);
                    out.put_bool(false); // no name
                }
            }
            match &self.patch {
                Some(patch) if patch.width > 0 => {
                    if patch.colors.len() != usize::from(patch.width) * usize::from(patch.height) {
                        return Err(EncodeError::Invalid("map patch size"));
                    }
                    out.put_u8(patch.width);
                    out.put_u8(patch.height);
                    out.put_u8(patch.start_x);
                    out.put_u8(patch.start_y);
                    out.put_byte_array(&patch.colors, 16384)?;
                }
                _ => out.put_u8(0),
            }
            Ok(())
        }
    }
    impl Decode for MapItemData {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let map_id = r.varint()?;
            let scale = r.u8()?;
            let locked = r.bool()?;
            let decorations = r.optional(|r| {
                r.list(1024, |r| {
                    let kind = r.varint()?;
                    let x = r.i8()?;
                    let y = r.i8()?;
                    let rotation = r.u8()? & 15;
                    if r.bool()? {
                        return Err(DecodeError::Invalid("named map decorations"));
                    }
                    Ok(MapDecorationWire {
                        kind,
                        x,
                        y,
                        rotation,
                    })
                })
            })?;
            let width = r.u8()?;
            let patch = if width > 0 {
                let height = r.u8()?;
                let start_x = r.u8()?;
                let start_y = r.u8()?;
                let colors = r.byte_array(16384)?;
                Some(MapPatchWire {
                    start_x,
                    start_y,
                    width,
                    height,
                    colors,
                })
            } else {
                None
            };
            Ok(MapItemData {
                map_id,
                scale,
                locked,
                decorations,
                patch,
            })
        }
    }
    packet!(
        MapItemData,
        Play,
        Clientbound,
        play::clientbound::MAP_ITEM_DATA
    );

    /// `set_entity_motion`: entity velocity in blocks per tick (LpVec3).
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SetEntityMotion {
        pub entity_id: i32,
        pub dx: f64,
        pub dy: f64,
        pub dz: f64,
    }
    impl Encode for SetEntityMotion {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            encode_lp_vec3(self.dx, self.dy, self.dz, out);
            Ok(())
        }
    }
    impl Decode for SetEntityMotion {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let (dx, dy, dz) = decode_lp_vec3(r)?;
            Ok(SetEntityMotion {
                entity_id,
                dx,
                dy,
                dz,
            })
        }
    }
    packet!(
        SetEntityMotion,
        Play,
        Clientbound,
        play::clientbound::SET_ENTITY_MOTION
    );

    /// `update_mob_effect`: a mob effect was added to (or changed on) an entity.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct UpdateMobEffect {
        pub entity_id: i32,
        pub effect: i32,
        pub details: EffectDetails,
    }
    impl Encode for UpdateMobEffect {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_varint(self.effect);
            out.put_varint(self.details.amplifier);
            out.put_varint(self.details.duration);
            let mut flags = 0u8;
            if self.details.ambient {
                flags |= 1;
            }
            if self.details.show_particles {
                flags |= 2;
            }
            if self.details.show_icon {
                flags |= 4;
            }
            out.put_u8(flags);
            Ok(())
        }
    }
    impl Decode for UpdateMobEffect {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let effect = r.varint()?;
            let amplifier = r.varint()?;
            let duration = r.varint()?;
            let flags = r.u8()?;
            Ok(Self {
                entity_id,
                effect,
                details: EffectDetails {
                    amplifier,
                    duration,
                    ambient: flags & 1 != 0,
                    show_particles: flags & 2 != 0,
                    show_icon: flags & 4 != 0,
                },
            })
        }
    }
    packet!(
        UpdateMobEffect,
        Play,
        Clientbound,
        play::clientbound::UPDATE_MOB_EFFECT
    );

    /// `remove_mob_effect`
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct RemoveMobEffect {
        pub entity_id: i32,
        pub effect: i32,
    }
    impl Encode for RemoveMobEffect {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_varint(self.effect);
            Ok(())
        }
    }
    impl Decode for RemoveMobEffect {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                entity_id: r.varint()?,
                effect: r.varint()?,
            })
        }
    }
    packet!(
        RemoveMobEffect,
        Play,
        Clientbound,
        play::clientbound::REMOVE_MOB_EFFECT
    );

    /// `update_attributes` with one base value per attribute and no modifiers.
    #[derive(Debug, Clone, PartialEq)]
    pub struct UpdateAttributes {
        pub entity_id: i32,
        /// `(attribute registry id, base value)`.
        pub attributes: Vec<(i32, f64)>,
    }
    impl Encode for UpdateAttributes {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_count(self.attributes.len(), 64)?;
            for (id, base) in &self.attributes {
                out.put_varint(*id);
                out.put_f64(*base);
                out.put_varint(0);
            }
            Ok(())
        }
    }
    impl Decode for UpdateAttributes {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let attributes = r.list(64, |r| {
                let id = r.varint()?;
                let base = r.f64()?;
                if r.varint()? != 0 {
                    return Err(DecodeError::Invalid(
                        "attribute modifiers are not supported",
                    ));
                }
                Ok((id, base))
            })?;
            Ok(Self {
                entity_id,
                attributes,
            })
        }
    }
    /// `update_attributes` with modifiers: `(attribute registry id, base value, [(modifier id,
    /// amount, operation)])`. The client replaces the modifier list of each attribute.
    #[derive(Debug, Clone, PartialEq)]
    pub struct UpdateAttributeModifiers {
        pub entity_id: i32,
        pub attributes: Vec<AttributeWithModifiers>,
    }
    /// `(attribute registry id, base value, [(modifier id, amount, operation)])`.
    pub type AttributeWithModifiers = (i32, f64, Vec<(Identifier, f64, i32)>);
    impl Encode for UpdateAttributeModifiers {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_count(self.attributes.len(), 128)?;
            for (id, base, modifiers) in &self.attributes {
                out.put_varint(*id);
                out.put_f64(*base);
                out.put_count(modifiers.len(), 64)?;
                for (modifier, amount, operation) in modifiers {
                    modifier.encode(out)?;
                    out.put_f64(*amount);
                    out.put_varint(*operation);
                }
            }
            Ok(())
        }
    }
    impl Decode for UpdateAttributeModifiers {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let attributes = r.list(128, |r| {
                let id = r.varint()?;
                let base = r.f64()?;
                let modifiers =
                    r.list(64, |r| Ok((Identifier::decode(r)?, r.f64()?, r.varint()?)))?;
                Ok((id, base, modifiers))
            })?;
            Ok(Self {
                entity_id,
                attributes,
            })
        }
    }
    packet!(
        UpdateAttributeModifiers,
        Play,
        Clientbound,
        play::clientbound::UPDATE_ATTRIBUTES
    );
    packet!(
        UpdateAttributes,
        Play,
        Clientbound,
        play::clientbound::UPDATE_ATTRIBUTES
    );

    /// The operation of a `waypoint` packet (`ClientboundTrackedWaypointPacket.Operation`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum WaypointOperation {
        Track = 0,
        Untrack = 1,
        Update = 2,
    }
    /// The identifier of a tracked waypoint (`Either<UUID, String>`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum WaypointId {
        Uuid(Uuid),
        Name(String),
    }
    /// `Waypoint.Icon`: the style asset and the optional RGB colour.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct WaypointIcon {
        pub style: Identifier,
        pub color: Option<[u8; 3]>,
    }
    impl WaypointIcon {
        /// `Waypoint.Icon.NULL`: the default style without a colour.
        pub fn null() -> Self {
            Self {
                style: Identifier::parse("minecraft:default").expect("valid identifier"),
                color: None,
            }
        }
    }
    /// The position part of a `TrackedWaypoint`, by its `Type` (`EMPTY`, `VEC3I`, `CHUNK`, `AZIMUTH`).
    #[derive(Debug, Clone, PartialEq)]
    pub enum WaypointData {
        Empty,
        Vec3i { x: i32, y: i32, z: i32 },
        Chunk { x: i32, z: i32 },
        Azimuth(f32),
    }
    /// `waypoint` (`ClientboundTrackedWaypointPacket`): track, untrack or update one locator bar waypoint.
    #[derive(Debug, Clone, PartialEq)]
    pub struct TrackedWaypoint {
        pub operation: WaypointOperation,
        pub id: WaypointId,
        pub icon: WaypointIcon,
        pub data: WaypointData,
    }
    impl Encode for TrackedWaypoint {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.operation as i32);
            match &self.id {
                WaypointId::Uuid(uuid) => {
                    out.put_bool(true);
                    out.put_uuid(uuid);
                }
                WaypointId::Name(name) => {
                    out.put_bool(false);
                    out.put_string(name, 32767)?;
                }
            }
            self.icon.style.encode(out)?;
            match self.icon.color {
                Some([r, g, b]) => {
                    out.put_bool(true);
                    out.put_u8(r);
                    out.put_u8(g);
                    out.put_u8(b);
                }
                None => out.put_bool(false),
            }
            match &self.data {
                WaypointData::Empty => out.put_varint(0),
                WaypointData::Vec3i { x, y, z } => {
                    out.put_varint(1);
                    out.put_varint(*x);
                    out.put_varint(*y);
                    out.put_varint(*z);
                }
                WaypointData::Chunk { x, z } => {
                    out.put_varint(2);
                    out.put_varint(*x);
                    out.put_varint(*z);
                }
                WaypointData::Azimuth(angle) => {
                    out.put_varint(3);
                    out.put_f32(*angle);
                }
            }
            Ok(())
        }
    }
    impl Decode for TrackedWaypoint {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let operation = match r.varint()? {
                0 => WaypointOperation::Track,
                1 => WaypointOperation::Untrack,
                2 => WaypointOperation::Update,
                _ => return Err(DecodeError::Invalid("waypoint operation")),
            };
            let id = if r.bool()? {
                WaypointId::Uuid(r.uuid()?)
            } else {
                WaypointId::Name(r.string(32767)?)
            };
            let style = Identifier::decode(r)?;
            let color = if r.bool()? {
                Some([r.u8()?, r.u8()?, r.u8()?])
            } else {
                None
            };
            let data = match r.varint()? {
                0 => WaypointData::Empty,
                1 => WaypointData::Vec3i {
                    x: r.varint()?,
                    y: r.varint()?,
                    z: r.varint()?,
                },
                2 => WaypointData::Chunk {
                    x: r.varint()?,
                    z: r.varint()?,
                },
                3 => WaypointData::Azimuth(r.f32()?),
                _ => return Err(DecodeError::Invalid("waypoint type")),
            };
            Ok(Self {
                operation,
                id,
                icon: WaypointIcon { style, color },
                data,
            })
        }
    }
    packet!(TrackedWaypoint, Play, Clientbound, play::clientbound::WAYPOINT);

    /// `set_health`
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SetHealth {
        pub health: f32,
        pub food: i32,
        pub saturation: f32,
    }
    impl Encode for SetHealth {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f32(self.health);
            out.put_varint(self.food);
            out.put_f32(self.saturation);
            Ok(())
        }
    }
    impl Decode for SetHealth {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetHealth {
                health: r.f32()?,
                food: r.varint()?,
                saturation: r.f32()?,
            })
        }
    }
    packet!(SetHealth, Play, Clientbound, play::clientbound::SET_HEALTH);

    /// `set_experience`: the experience bar (`progress`), level and total points.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SetExperience {
        pub progress: f32,
        pub level: i32,
        pub total: i32,
    }
    impl Encode for SetExperience {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f32(self.progress);
            out.put_varint(self.level);
            out.put_varint(self.total);
            Ok(())
        }
    }
    impl Decode for SetExperience {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetExperience {
                progress: r.f32()?,
                level: r.varint()?,
                total: r.varint()?,
            })
        }
    }
    packet!(
        SetExperience,
        Play,
        Clientbound,
        play::clientbound::SET_EXPERIENCE
    );

    /// `player_combat_kill`: triggers the client's death screen.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PlayerCombatKill {
        pub player_id: i32,
        pub message: Component,
    }
    impl Encode for PlayerCombatKill {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.player_id);
            self.message.encode(out)
        }
    }
    impl Decode for PlayerCombatKill {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(PlayerCombatKill {
                player_id: r.varint()?,
                message: Component::decode(r)?,
            })
        }
    }
    packet!(
        PlayerCombatKill,
        Play,
        Clientbound,
        play::clientbound::PLAYER_COMBAT_KILL
    );

    /// `respawn`
    #[derive(Debug, Clone, PartialEq)]
    pub struct Respawn {
        pub spawn: SpawnInfo,
        pub data_to_keep: u8,
    }
    impl Encode for Respawn {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.spawn.encode(out)?;
            out.put_u8(self.data_to_keep);
            Ok(())
        }
    }
    impl Decode for Respawn {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Respawn {
                spawn: SpawnInfo::decode(r)?,
                data_to_keep: r.u8()?,
            })
        }
    }
    packet!(Respawn, Play, Clientbound, play::clientbound::RESPAWN);

    /// `hurt_animation`
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct HurtAnimation {
        pub entity_id: i32,
        pub yaw: f32,
    }
    impl Encode for HurtAnimation {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_f32(self.yaw);
            Ok(())
        }
    }
    impl Decode for HurtAnimation {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(HurtAnimation {
                entity_id: r.varint()?,
                yaw: r.f32()?,
            })
        }
    }
    packet!(
        HurtAnimation,
        Play,
        Clientbound,
        play::clientbound::HURT_ANIMATION
    );

    /// `entity_event`: entity id (4-byte int) + status byte.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct EntityEvent {
        pub entity_id: i32,
        pub event_id: i8,
    }
    impl Encode for EntityEvent {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i32(self.entity_id);
            out.put_u8(self.event_id as u8);
            Ok(())
        }
    }
    impl Decode for EntityEvent {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(EntityEvent {
                entity_id: r.i32()?,
                event_id: r.i8()?,
            })
        }
    }
    packet!(
        EntityEvent,
        Play,
        Clientbound,
        play::clientbound::ENTITY_EVENT
    );

    /// `set_equipment`: non-empty list of `(equipment_slot, item)`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetEquipment {
        pub entity_id: i32,
        pub slots: Vec<(u8, Option<ItemStack>)>,
    }
    impl Encode for SetEquipment {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            if self.slots.is_empty() {
                return Err(EncodeError::Invalid(
                    "set_equipment requires at least one slot",
                ));
            }
            out.put_varint(self.entity_id);
            let last = self.slots.len() - 1;
            for (i, (slot, item)) in self.slots.iter().enumerate() {
                let byte = if i < last { *slot | 0x80 } else { *slot & 0x7F };
                out.put_u8(byte);
                ItemStack::encode_optional(item.as_ref(), out)?;
            }
            Ok(())
        }
    }
    impl Decode for SetEquipment {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let mut slots = Vec::new();
            loop {
                let b = r.u8()?;
                let item = ItemStack::decode_optional(r)?;
                slots.push((b & 0x7F, item));
                if b & 0x80 == 0 {
                    break;
                }
            }
            Ok(SetEquipment { entity_id, slots })
        }
    }
    packet!(
        SetEquipment,
        Play,
        Clientbound,
        play::clientbound::SET_EQUIPMENT
    );

    /// `take_item_entity`
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct TakeItemEntity {
        pub item_id: i32,
        pub player_id: i32,
        pub amount: i32,
    }
    impl Encode for TakeItemEntity {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.item_id);
            out.put_varint(self.player_id);
            out.put_varint(self.amount);
            Ok(())
        }
    }
    impl Decode for TakeItemEntity {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(TakeItemEntity {
                item_id: r.varint()?,
                player_id: r.varint()?,
                amount: r.varint()?,
            })
        }
    }
    packet!(
        TakeItemEntity,
        Play,
        Clientbound,
        play::clientbound::TAKE_ITEM_ENTITY
    );

    /// `open_screen`
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct OpenScreen {
        pub container_id: i32,
        pub menu_type: i32,
        pub title: Component,
    }
    impl Encode for OpenScreen {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.container_id);
            out.put_varint(self.menu_type);
            self.title.encode(out)
        }
    }
    impl Decode for OpenScreen {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(OpenScreen {
                container_id: r.varint()?,
                menu_type: r.varint()?,
                title: Component::decode(r)?,
            })
        }
    }
    packet!(
        OpenScreen,
        Play,
        Clientbound,
        play::clientbound::OPEN_SCREEN
    );

    /// mount_screen_open: opens the horse inventory screen of a mount (the menu has no
    /// minecraft:menu type, so there is no open_screen).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct MountScreenOpen {
        pub container_id: i32,
        pub inventory_columns: i32,
        pub entity_id: i32,
    }
    impl Encode for MountScreenOpen {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.container_id);
            out.put_varint(self.inventory_columns);
            out.put_i32(self.entity_id);
            Ok(())
        }
    }
    impl Decode for MountScreenOpen {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(MountScreenOpen {
                container_id: r.varint()?,
                inventory_columns: r.varint()?,
                entity_id: r.i32()?,
            })
        }
    }
    packet!(
        MountScreenOpen,
        Play,
        Clientbound,
        play::clientbound::MOUNT_SCREEN_OPEN
    );

    /// What a trade asks for (`ItemCost`): an item, its count and, for the water bottle,
    /// the exact `potion_contents` it must carry.
    #[derive(Debug, Clone, PartialEq, Eq, Default)]
    pub struct TradeCost {
        pub item: i32,
        pub count: i32,
        pub potion_contents: Option<Box<PotionContentsWire>>,
    }
    impl TradeCost {
        fn encode_into(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.item);
            out.put_varint(self.count);
            match &self.potion_contents {
                None => out.put_varint(0),
                Some(p) => {
                    out.put_varint(1);
                    out.put_varint(data_component::POTION_CONTENTS);
                    encode_potion_contents(p, out)?;
                }
            }
            Ok(())
        }
        fn decode_from(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let item = r.varint()?;
            let count = r.varint()?;
            let entries = r.varint()?;
            let mut potion_contents = None;
            for _ in 0..entries {
                match r.varint()? {
                    data_component::POTION_CONTENTS => {
                        potion_contents = Some(Box::new(decode_potion_contents(r)?));
                    }
                    _ => return Err(DecodeError::Invalid("unsupported cost component")),
                }
            }
            Ok(TradeCost {
                item,
                count,
                potion_contents,
            })
        }
    }

    /// One `MerchantOffer` as it travels in `merchant_offers`.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct WireTradeOffer {
        pub cost_a: TradeCost,
        pub result: Option<ItemStack>,
        pub cost_b: Option<TradeCost>,
        pub out_of_stock: bool,
        pub uses: i32,
        pub max_uses: i32,
        pub xp: i32,
        pub special_price_diff: i32,
        pub price_multiplier: f32,
        pub demand: i32,
    }

    /// `merchant_offers`
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct MerchantOffers {
        pub container_id: i32,
        pub offers: Vec<WireTradeOffer>,
        pub level: i32,
        pub xp: i32,
        pub show_progress: bool,
        pub can_restock: bool,
    }
    impl Encode for MerchantOffers {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.container_id);
            out.put_count(self.offers.len(), 64)?;
            for o in &self.offers {
                o.cost_a.encode_into(out)?;
                ItemStack::encode_optional(o.result.as_ref(), out)?;
                out.put_bool(o.cost_b.is_some());
                if let Some(b) = &o.cost_b {
                    b.encode_into(out)?;
                }
                out.put_bool(o.out_of_stock);
                out.put_i32(o.uses);
                out.put_i32(o.max_uses);
                out.put_i32(o.xp);
                out.put_i32(o.special_price_diff);
                out.put_f32(o.price_multiplier);
                out.put_i32(o.demand);
            }
            out.put_varint(self.level);
            out.put_varint(self.xp);
            out.put_bool(self.show_progress);
            out.put_bool(self.can_restock);
            Ok(())
        }
    }
    impl Decode for MerchantOffers {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let container_id = r.varint()?;
            let offers = r.list(64, |r| {
                let cost_a = TradeCost::decode_from(r)?;
                let result = ItemStack::decode_optional(r)?;
                let cost_b = if r.bool()? {
                    Some(TradeCost::decode_from(r)?)
                } else {
                    None
                };
                Ok(WireTradeOffer {
                    cost_a,
                    result,
                    cost_b,
                    out_of_stock: r.bool()?,
                    uses: r.i32()?,
                    max_uses: r.i32()?,
                    xp: r.i32()?,
                    special_price_diff: r.i32()?,
                    price_multiplier: r.f32()?,
                    demand: r.i32()?,
                })
            })?;
            Ok(MerchantOffers {
                container_id,
                offers,
                level: r.varint()?,
                xp: r.varint()?,
                show_progress: r.bool()?,
                can_restock: r.bool()?,
            })
        }
    }
    packet!(
        MerchantOffers,
        Play,
        Clientbound,
        play::clientbound::MERCHANT_OFFERS
    );

    /// `container_set_data`
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ContainerSetData {
        pub container_id: i32,
        pub property: i16,
        pub value: i16,
    }
    impl Encode for ContainerSetData {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.container_id);
            out.put_i16(self.property);
            out.put_i16(self.value);
            Ok(())
        }
    }
    impl Decode for ContainerSetData {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                container_id: r.varint()?,
                property: r.i16()?,
                value: r.i16()?,
            })
        }
    }
    packet!(
        ContainerSetData,
        Play,
        Clientbound,
        play::clientbound::CONTAINER_SET_DATA
    );

    /// `container_set_content`
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ContainerSetContent {
        pub container_id: i32,
        pub state_id: i32,
        pub items: Vec<Option<ItemStack>>,
        pub carried_item: Option<ItemStack>,
    }
    impl Encode for ContainerSetContent {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.container_id);
            out.put_varint(self.state_id);
            out.put_count(self.items.len(), i32::MAX as usize)?;
            for item in &self.items {
                ItemStack::encode_optional(item.as_ref(), out)?;
            }
            ItemStack::encode_optional(self.carried_item.as_ref(), out)
        }
    }
    impl Decode for ContainerSetContent {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ContainerSetContent {
                container_id: r.varint()?,
                state_id: r.varint()?,
                items: r.list(i32::MAX as usize, ItemStack::decode_optional)?,
                carried_item: ItemStack::decode_optional(r)?,
            })
        }
    }
    packet!(
        ContainerSetContent,
        Play,
        Clientbound,
        play::clientbound::CONTAINER_SET_CONTENT
    );

    /// `container_set_slot`
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ContainerSetSlot {
        pub container_id: i32,
        pub state_id: i32,
        pub slot: i16,
        pub item: Option<ItemStack>,
    }
    impl Encode for ContainerSetSlot {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.container_id);
            out.put_varint(self.state_id);
            out.put_i16(self.slot);
            ItemStack::encode_optional(self.item.as_ref(), out)
        }
    }
    impl Decode for ContainerSetSlot {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ContainerSetSlot {
                container_id: r.varint()?,
                state_id: r.varint()?,
                slot: r.i16()?,
                item: ItemStack::decode_optional(r)?,
            })
        }
    }
    packet!(
        ContainerSetSlot,
        Play,
        Clientbound,
        play::clientbound::CONTAINER_SET_SLOT
    );

    /// `set_cursor_item`
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetCursorItem {
        pub contents: Option<ItemStack>,
    }
    impl Encode for SetCursorItem {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            ItemStack::encode_optional(self.contents.as_ref(), out)
        }
    }
    impl Decode for SetCursorItem {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetCursorItem {
                contents: ItemStack::decode_optional(r)?,
            })
        }
    }
    packet!(
        SetCursorItem,
        Play,
        Clientbound,
        play::clientbound::SET_CURSOR_ITEM
    );

    varint_packet!(
        /// `container_close` (clientbound)
        ContainerClose,
        container_id,
        CONTAINER_CLOSE
    );

    /// `block_destruction`: mining crack overlay (`progress` 0..=9; anything else removes).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct BlockDestruction {
        pub entity_id: i32,
        pub pos: BlockPos,
        pub progress: u8,
    }
    impl Encode for BlockDestruction {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            self.pos.encode(out)?;
            out.put_u8(self.progress);
            Ok(())
        }
    }
    impl Decode for BlockDestruction {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(BlockDestruction {
                entity_id: r.varint()?,
                pos: BlockPos::decode(r)?,
                progress: r.u8()?,
            })
        }
    }
    packet!(
        BlockDestruction,
        Play,
        Clientbound,
        play::clientbound::BLOCK_DESTRUCTION
    );

    /// `level_event`
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct LevelEvent {
        pub event: i32,
        pub pos: BlockPos,
        pub data: i32,
        pub global: bool,
    }
    impl Encode for LevelEvent {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i32(self.event);
            self.pos.encode(out)?;
            out.put_i32(self.data);
            out.put_bool(self.global);
            Ok(())
        }
    }
    impl Decode for LevelEvent {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(LevelEvent {
                event: r.i32()?,
                pos: BlockPos::decode(r)?,
                data: r.i32()?,
                global: r.bool()?,
            })
        }
    }
    packet!(
        LevelEvent,
        Play,
        Clientbound,
        play::clientbound::LEVEL_EVENT
    );

    /// `block_event`
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct BlockEvent {
        pub pos: BlockPos,
        pub b0: u8,
        pub b1: u8,
        pub block: i32,
    }
    impl Encode for BlockEvent {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.pos.encode(out)?;
            out.put_u8(self.b0);
            out.put_u8(self.b1);
            out.put_varint(self.block);
            Ok(())
        }
    }
    impl Decode for BlockEvent {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(BlockEvent {
                pos: BlockPos::decode(r)?,
                b0: r.u8()?,
                b1: r.u8()?,
                block: r.varint()?,
            })
        }
    }
    packet!(
        BlockEvent,
        Play,
        Clientbound,
        play::clientbound::BLOCK_EVENT
    );

    /// One clock entry in [`SetTime`].
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct ClockUpdate {
        pub clock_id: i32,
        pub total_ticks: i64,
        pub partial_tick: f32,
        pub rate: f32,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ChangeDifficulty {
        pub difficulty: i32,
        pub locked: bool,
    }
    impl Encode for ChangeDifficulty {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.difficulty);
            out.put_bool(self.locked);
            Ok(())
        }
    }
    impl Decode for ChangeDifficulty {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let difficulty = r.varint()?;
            if !(0..=3).contains(&difficulty) {
                return Err(DecodeError::Invalid("invalid difficulty"));
            }
            Ok(Self {
                difficulty,
                locked: r.bool()?,
            })
        }
    }
    packet!(
        ChangeDifficulty,
        Play,
        Clientbound,
        play::clientbound::CHANGE_DIFFICULTY
    );

    /// `set_time` (26.3 format: game time + world clock updates).
    #[derive(Debug, Clone, PartialEq)]
    pub struct SetTime {
        pub game_time: i64,
        pub clocks: Vec<ClockUpdate>,
    }
    impl Encode for SetTime {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i64(self.game_time);
            out.put_count(self.clocks.len(), i32::MAX as usize)?;
            for c in &self.clocks {
                out.put_varint(c.clock_id);
                out.put_varlong(c.total_ticks);
                out.put_f32(c.partial_tick);
                out.put_f32(c.rate);
            }
            Ok(())
        }
    }
    impl Decode for SetTime {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let game_time = r.i64()?;
            let clocks = r.list(i32::MAX as usize, |r| {
                Ok(ClockUpdate {
                    clock_id: r.varint()?,
                    total_ticks: r.varlong()?,
                    partial_tick: r.f32()?,
                    rate: r.f32()?,
                })
            })?;
            Ok(SetTime { game_time, clocks })
        }
    }
    packet!(SetTime, Play, Clientbound, play::clientbound::SET_TIME);

    /// `sound` (direct `SoundEvent` holder).
    #[derive(Debug, Clone, PartialEq)]
    pub struct Sound {
        pub sound: Identifier,
        pub fixed_range: Option<f32>,
        /// `SoundSource` ordinal (0 = MASTER).
        pub source: i32,
        /// Fixed-point coordinates (`pos * 8.0`).
        pub x: i32,
        pub y: i32,
        pub z: i32,
        pub volume: f32,
        pub pitch: f32,
        pub seed: i64,
    }
    impl Encode for Sound {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(0); // direct holder
            self.sound.encode(out)?;
            match self.fixed_range {
                Some(r) => {
                    out.put_bool(true);
                    out.put_f32(r);
                }
                None => out.put_bool(false),
            }
            out.put_varint(self.source);
            out.put_i32(self.x);
            out.put_i32(self.y);
            out.put_i32(self.z);
            out.put_f32(self.volume);
            out.put_f32(self.pitch);
            out.put_i64(self.seed);
            Ok(())
        }
    }
    impl Decode for Sound {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            if r.varint()? != 0 {
                return Err(DecodeError::Invalid(
                    "only direct sound events are supported",
                ));
            }
            Ok(Sound {
                sound: Identifier::decode(r)?,
                fixed_range: r.optional(|r| r.f32())?,
                source: r.varint()?,
                x: r.i32()?,
                y: r.i32()?,
                z: r.i32()?,
                volume: r.f32()?,
                pitch: r.f32()?,
                seed: r.i64()?,
            })
        }
    }
    packet!(Sound, Play, Clientbound, play::clientbound::SOUND);

    /// `explode` (`ClientboundExplodePacket`) with the simple particles and the direct
    /// `entity.generic.explode` sound the server always sends.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Explode {
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub radius: f32,
        pub block_count: i32,
        pub player_knockback: Option<[f64; 3]>,
        /// `minecraft:particle_type` registry id of the explosion particle.
        pub particle: i32,
        pub sound: Identifier,
        /// `(particle type id, scaling, speed, weight)` of the particles per destroyed block.
        pub block_particles: Vec<(i32, f32, f32, i32)>,
        pub play_sound: bool,
    }
    impl Encode for Explode {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f64(self.x);
            out.put_f64(self.y);
            out.put_f64(self.z);
            out.put_f32(self.radius);
            out.put_i32(self.block_count);
            match self.player_knockback {
                Some([x, y, z]) => {
                    out.put_bool(true);
                    out.put_f64(x);
                    out.put_f64(y);
                    out.put_f64(z);
                }
                None => out.put_bool(false),
            }
            out.put_varint(self.particle);
            out.put_varint(0); // direct sound holder
            self.sound.encode(out)?;
            out.put_bool(false); // no fixed range
            out.put_varint(self.block_particles.len() as i32);
            for &(particle, scaling, speed, weight) in &self.block_particles {
                out.put_varint(particle);
                out.put_f32(scaling);
                out.put_f32(speed);
                out.put_varint(weight);
            }
            out.put_bool(self.play_sound);
            Ok(())
        }
    }
    impl Decode for Explode {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let (x, y, z) = (r.f64()?, r.f64()?, r.f64()?);
            let radius = r.f32()?;
            let block_count = r.i32()?;
            let player_knockback = r.optional(|r| Ok([r.f64()?, r.f64()?, r.f64()?]))?;
            let particle = r.varint()?;
            if r.varint()? != 0 {
                return Err(DecodeError::Invalid(
                    "only direct sound events are supported",
                ));
            }
            let sound = Identifier::decode(r)?;
            r.optional(|r| r.f32())?;
            let n = r.varint()?.max(0) as usize;
            let mut block_particles = Vec::new();
            for _ in 0..n.min(64) {
                block_particles.push((r.varint()?, r.f32()?, r.f32()?, r.varint()?));
            }
            Ok(Explode {
                x,
                y,
                z,
                radius,
                block_count,
                player_knockback,
                particle,
                sound,
                block_particles,
                play_sound: r.bool()?,
            })
        }
    }
    packet!(Explode, Play, Clientbound, play::clientbound::EXPLODE);

    /// `level_particles` (`ClientboundLevelParticlesPacket`) for a particle without extra data.
    /// With `count` 0 the three distances are the particle's velocity direction (`SWEEP_ATTACK`).
    #[derive(Debug, Clone, PartialEq)]
    pub struct LevelParticles {
        /// `minecraft:particle_type` registry id.
        pub particle: i32,
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub dist: [f32; 3],
        pub max_speed: f32,
        pub count: i32,
        /// The limiter override flag (`/particle ... force`): shown far away and when particles
        /// are reduced.
        pub override_limiter: bool,
        /// The ParticleOptions bytes of a particle with extra data (empty for a simple one).
        pub options: Vec<u8>,
    }
    impl Encode for LevelParticles {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.particle);
            out.extend_from_slice(&self.options);
            out.put_bool(self.override_limiter);
            out.put_bool(false); // always show
            out.put_f64(self.x);
            out.put_f64(self.y);
            out.put_f64(self.z);
            for d in self.dist {
                out.put_f32(d);
            }
            for _ in 0..3 {
                out.put_f32(self.max_speed);
            }
            out.put_varint(self.count);
            out.put_varint(0); // default randomization
            Ok(())
        }
    }
    impl Decode for LevelParticles {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let particle = r.varint()?;
            let override_limiter = r.bool()?;
            let _ = r.bool()?;
            let (x, y, z) = (r.f64()?, r.f64()?, r.f64()?);
            let dist = [r.f32()?, r.f32()?, r.f32()?];
            let max_speed = r.f32()?;
            let _ = (r.f32()?, r.f32()?);
            let count = r.varint()?;
            let _ = r.varint()?;
            Ok(LevelParticles {
                particle,
                x,
                y,
                z,
                dist,
                max_speed,
                count,
                override_limiter,
                options: Vec::new(),
            })
        }
    }

    /// `set_camera`: the entity whose view the (spectating) player sees; the player's own id
    /// ends it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SetCamera {
        pub entity_id: i32,
    }
    impl Encode for SetCamera {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            Ok(())
        }
    }
    impl Decode for SetCamera {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetCamera {
                entity_id: r.varint()?,
            })
        }
    }
    packet!(SetCamera, Play, Clientbound, play::clientbound::SET_CAMERA);

    /// `ClientboundClearDialogPacket`: closes the dialog screen (no fields).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ClearDialog;
    impl Encode for ClearDialog {
        fn encode(&self, _out: &mut Vec<u8>) -> EncodeResult {
            Ok(())
        }
    }
    impl Decode for ClearDialog {
        fn decode(_r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ClearDialog)
        }
    }
    packet!(
        ClearDialog,
        Play,
        Clientbound,
        play::clientbound::CLEAR_DIALOG
    );

    /// `ClientboundCustomChatCompletionsPacket`: `action` 0 adds, 1 removes and 2 replaces the extra chat suggestions.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct CustomChatCompletions {
        pub action: i32,
        pub entries: Vec<String>,
    }
    impl Encode for CustomChatCompletions {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.action);
            out.put_varint(self.entries.len() as i32);
            for e in &self.entries {
                out.put_string(e, 32767)?;
            }
            Ok(())
        }
    }
    impl Decode for CustomChatCompletions {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let action = r.varint()?;
            let n = r.varint()?.max(0) as usize;
            let mut entries = Vec::new();
            for _ in 0..n.min(4096) {
                entries.push(r.string(32767)?);
            }
            Ok(CustomChatCompletions { action, entries })
        }
    }
    packet!(
        CustomChatCompletions,
        Play,
        Clientbound,
        play::clientbound::CUSTOM_CHAT_COMPLETIONS
    );

    /// `ClientboundShowDialogPacket`: opens a dialog screen. A registered dialog is sent as its
    /// registry network id plus one (`ByteBufCodecs.holder`), an inline one as `0` and the dialog NBT.
    #[derive(Debug, Clone, PartialEq)]
    pub struct ShowDialog {
        pub registered: Option<i32>,
        pub inline: Option<composter_nbt::Tag>,
    }
    impl Encode for ShowDialog {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            match (&self.registered, &self.inline) {
                (Some(id), _) => {
                    out.put_varint(id + 1);
                    Ok(())
                }
                (None, Some(tag)) => {
                    out.put_varint(0);
                    out.put_nbt(tag)
                }
                (None, None) => Err(EncodeError::Invalid(
                    "a dialog needs an id or an inline definition",
                )),
            }
        }
    }
    impl Decode for ShowDialog {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            match r.varint()? {
                0 => Ok(ShowDialog {
                    registered: None,
                    inline: Some(r.nbt()?),
                }),
                id => Ok(ShowDialog {
                    registered: Some(id - 1),
                    inline: None,
                }),
            }
        }
    }
    packet!(
        ShowDialog,
        Play,
        Clientbound,
        play::clientbound::SHOW_DIALOG
    );

    /// One link of [`ServerLinks`]: a known type (its id) or a custom label, and the URL.
    #[derive(Debug, Clone, PartialEq)]
    pub struct ServerLink {
        pub known_type: Option<i32>,
        pub label: Option<composter_nbt::Tag>,
        pub url: String,
    }

    /// `ClientboundServerLinksPacket`: the links of the pause screen.
    #[derive(Debug, Clone, PartialEq)]
    pub struct ServerLinks {
        pub links: Vec<ServerLink>,
    }
    impl Encode for ServerLinks {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.links.len(), 4096)?;
            for link in &self.links {
                match (&link.known_type, &link.label) {
                    (Some(id), _) => {
                        out.put_bool(true);
                        out.put_varint(*id);
                    }
                    (None, Some(label)) => {
                        out.put_bool(false);
                        out.put_nbt(label)?;
                    }
                    (None, None) => {
                        return Err(EncodeError::Invalid(
                            "a server link needs a type or a label",
                        ));
                    }
                }
                out.put_string(&link.url, 32767)?;
            }
            Ok(())
        }
    }
    impl Decode for ServerLinks {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let n = r.varint()?.max(0) as usize;
            let mut links = Vec::new();
            for _ in 0..n.min(4096) {
                let (known_type, label) = if r.bool()? {
                    (Some(r.varint()?), None)
                } else {
                    (None, Some(r.nbt()?))
                };
                links.push(ServerLink {
                    known_type,
                    label,
                    url: r.string(32767)?,
                });
            }
            Ok(ServerLinks { links })
        }
    }
    packet!(
        ServerLinks,
        Play,
        Clientbound,
        play::clientbound::SERVER_LINKS
    );

    /// `ClientboundResourcePackPushPacket`: asks the client to load a resource pack.
    #[derive(Debug, Clone, PartialEq)]
    pub struct ResourcePackPush {
        pub id: Uuid,
        pub url: String,
        pub hash: String,
        pub required: bool,
        pub prompt: Option<composter_nbt::Tag>,
    }
    impl Encode for ResourcePackPush {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_uuid(&self.id);
            out.put_string(&self.url, 32767)?;
            out.put_string(&self.hash, 40)?;
            out.put_bool(self.required);
            out.put_bool(self.prompt.is_some());
            if let Some(prompt) = &self.prompt {
                out.put_nbt(prompt)?;
            }
            Ok(())
        }
    }
    impl Decode for ResourcePackPush {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ResourcePackPush {
                id: r.uuid()?,
                url: r.string(32767)?,
                hash: r.string(40)?,
                required: r.bool()?,
                prompt: if r.bool()? { Some(r.nbt()?) } else { None },
            })
        }
    }
    packet!(
        ResourcePackPush,
        Play,
        Clientbound,
        play::clientbound::RESOURCE_PACK_PUSH
    );
    /// `ClientboundPostEffectsPacket`: the post-processing effects (`/posteffect`) the client applies.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PostEffects {
        pub effects: Vec<Identifier>,
    }
    impl Encode for PostEffects {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.effects.len(), i32::MAX as usize)?;
            self.effects.iter().try_for_each(|e| e.encode(out))
        }
    }
    impl Decode for PostEffects {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(PostEffects {
                effects: r.list(i32::MAX as usize, Identifier::decode)?,
            })
        }
    }
    packet!(
        PostEffects,
        Play,
        Clientbound,
        play::clientbound::POST_EFFECTS
    );

    /// `cooldown` (`ClientboundCooldownPacket`): an item's use cooldown group (the item id
    /// unless the item has a `use_cooldown` group) is on cooldown for `ticks` (0 ends it).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Cooldown {
        pub group: Identifier,
        pub ticks: i32,
    }
    impl Encode for Cooldown {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.group.encode(out)?;
            out.put_varint(self.ticks);
            Ok(())
        }
    }
    impl Decode for Cooldown {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Cooldown {
                group: Identifier::decode(r)?,
                ticks: r.varint()?,
            })
        }
    }
    packet!(Cooldown, Play, Clientbound, play::clientbound::COOLDOWN);

    packet!(
        LevelParticles,
        Play,
        Clientbound,
        play::clientbound::LEVEL_PARTICLES
    );

    macro_rules! component_packet {
        ($(#[$m:meta])* $name:ident, $id:ident) => {
            $(#[$m])*
            #[derive(Debug, Clone, PartialEq, Eq)]
            pub struct $name {
                pub text: Component,
            }
            impl Encode for $name {
                fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
                    self.text.encode(out)
                }
            }
            impl Decode for $name {
                fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
                    Ok($name { text: Component::decode(r)? })
                }
            }
            packet!($name, Play, Clientbound, play::clientbound::$id);
        };
    }

    component_packet!(
        /// `set_action_bar_text`
        SetActionBarText,
        SET_ACTION_BAR_TEXT
    );
    component_packet!(
        /// `set_title_text`
        SetTitleText,
        SET_TITLE_TEXT
    );
    component_packet!(
        /// `set_subtitle_text`
        SetSubtitleText,
        SET_SUBTITLE_TEXT
    );

    /// `clear_titles`
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ClearTitles {
        pub reset: bool,
    }
    impl Encode for ClearTitles {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_bool(self.reset);
            Ok(())
        }
    }
    impl Decode for ClearTitles {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ClearTitles { reset: r.bool()? })
        }
    }
    packet!(
        ClearTitles,
        Play,
        Clientbound,
        play::clientbound::CLEAR_TITLES
    );

    /// `stop_sound`: flags (1 = source, 2 = name) then the optional fields.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct StopSound {
        /// `SoundSource` ordinal.
        pub source: Option<i32>,
        pub sound: Option<Identifier>,
    }
    impl Encode for StopSound {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_u8(u8::from(self.source.is_some()) | u8::from(self.sound.is_some()) << 1);
            if let Some(source) = self.source {
                out.put_varint(source);
            }
            if let Some(sound) = &self.sound {
                sound.encode(out)?;
            }
            Ok(())
        }
    }
    impl Decode for StopSound {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let flags = r.u8()?;
            let source = if flags & 1 != 0 {
                Some(r.varint()?)
            } else {
                None
            };
            let sound = if flags & 2 != 0 {
                Some(Identifier::decode(r)?)
            } else {
                None
            };
            Ok(StopSound { source, sound })
        }
    }
    packet!(StopSound, Play, Clientbound, play::clientbound::STOP_SOUND);

    /// `transfer`: the client reconnects to `host:port`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Transfer {
        pub host: String,
        pub port: i32,
    }
    impl Encode for Transfer {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_string(&self.host, 32767)?;
            out.put_varint(self.port);
            Ok(())
        }
    }
    impl Decode for Transfer {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Transfer {
                host: r.string(32767)?,
                port: r.varint()?,
            })
        }
    }
    packet!(Transfer, Play, Clientbound, play::clientbound::TRANSFER);

    /// `set_titles_animation`
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SetTitlesAnimation {
        pub fade_in: i32,
        pub stay: i32,
        pub fade_out: i32,
    }
    impl Encode for SetTitlesAnimation {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i32(self.fade_in);
            out.put_i32(self.stay);
            out.put_i32(self.fade_out);
            Ok(())
        }
    }
    impl Decode for SetTitlesAnimation {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetTitlesAnimation {
                fade_in: r.i32()?,
                stay: r.i32()?,
                fade_out: r.i32()?,
            })
        }
    }
    packet!(
        SetTitlesAnimation,
        Play,
        Clientbound,
        play::clientbound::SET_TITLES_ANIMATION
    );

    /// `tab_list`: header and footer above/below the player list.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct TabList {
        pub header: Component,
        pub footer: Component,
    }
    impl Encode for TabList {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.header.encode(out)?;
            self.footer.encode(out)
        }
    }
    impl Decode for TabList {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(TabList {
                header: Component::decode(r)?,
                footer: Component::decode(r)?,
            })
        }
    }
    packet!(TabList, Play, Clientbound, play::clientbound::TAB_LIST);

    /// `set_objective`: scoreboard objective add/remove/update.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetObjective {
        pub name: String,
        /// 0 = add, 1 = remove, 2 = update.
        pub method: u8,
        pub display_name: Component,
        /// 0 = integer, 1 = hearts.
        pub render_type: i32,
    }
    impl Encode for SetObjective {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_string(&self.name, MAX_STRING)?;
            out.put_u8(self.method);
            if self.method == 0 || self.method == 2 {
                self.display_name.encode(out)?;
                out.put_varint(self.render_type);
                out.put_bool(false); // no custom number format
            }
            Ok(())
        }
    }
    impl Decode for SetObjective {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let name = r.string(MAX_STRING)?;
            let method = r.u8()?;
            let (display_name, render_type) = if method == 0 || method == 2 {
                let dn = Component::decode(r)?;
                let rt = r.varint()?;
                if r.bool()? {
                    return Err(DecodeError::Invalid("number format is not supported"));
                }
                (dn, rt)
            } else {
                (Component::default(), 0)
            };
            Ok(SetObjective {
                name,
                method,
                display_name,
                render_type,
            })
        }
    }
    packet!(
        SetObjective,
        Play,
        Clientbound,
        play::clientbound::SET_OBJECTIVE
    );

    /// `set_display_objective`: binds an objective to a display slot (1 = sidebar).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetDisplayObjective {
        pub slot: i32,
        pub objective_name: String,
    }
    impl Encode for SetDisplayObjective {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.slot);
            out.put_string(&self.objective_name, MAX_STRING)
        }
    }
    impl Decode for SetDisplayObjective {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetDisplayObjective {
                slot: r.varint()?,
                objective_name: r.string(MAX_STRING)?,
            })
        }
    }
    packet!(
        SetDisplayObjective,
        Play,
        Clientbound,
        play::clientbound::SET_DISPLAY_OBJECTIVE
    );

    /// `set_score`: one line on a scoreboard objective.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetScore {
        pub owner: String,
        pub objective_name: String,
        pub score: i32,
        pub display: Option<Component>,
    }
    impl Encode for SetScore {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_string(&self.owner, MAX_STRING)?;
            out.put_string(&self.objective_name, MAX_STRING)?;
            out.put_varint(self.score);
            match &self.display {
                Some(c) => {
                    out.put_bool(true);
                    c.encode(out)?;
                }
                None => out.put_bool(false),
            }
            out.put_bool(false); // no custom number format
            Ok(())
        }
    }
    impl Decode for SetScore {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let owner = r.string(MAX_STRING)?;
            let objective_name = r.string(MAX_STRING)?;
            let score = r.varint()?;
            let display = r.optional(Component::decode)?;
            if r.bool()? {
                return Err(DecodeError::Invalid("number format is not supported"));
            }
            Ok(SetScore {
                owner,
                objective_name,
                score,
                display,
            })
        }
    }
    packet!(SetScore, Play, Clientbound, play::clientbound::SET_SCORE);

    /// The team settings of a `set_player_team` add or change.
    #[derive(Debug, Clone, PartialEq, Eq, Default)]
    pub struct TeamParameters {
        pub display_name: Component,
        pub prefix: Component,
        pub suffix: Component,
        /// `Team.Visibility` id.
        pub name_tag_visibility: i32,
        /// `Team.CollisionRule` id.
        pub collision_rule: i32,
        /// `TeamColor` id; none is `reset`.
        pub color: Option<i32>,
        /// Bit 0 friendly fire, bit 1 see friendly invisibles.
        pub options: u8,
    }

    /// `set_player_team`: 0 add, 1 remove, 2 change, 3 add players, 4 remove players.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetPlayerTeam {
        pub name: String,
        pub method: u8,
        pub parameters: Option<TeamParameters>,
        pub players: Vec<String>,
    }
    impl Encode for SetPlayerTeam {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_string(&self.name, MAX_STRING)?;
            out.put_u8(self.method);
            if matches!(self.method, 0 | 2) {
                let p = self.parameters.clone().unwrap_or_default();
                p.display_name.encode(out)?;
                p.prefix.encode(out)?;
                p.suffix.encode(out)?;
                out.put_varint(p.name_tag_visibility);
                out.put_varint(p.collision_rule);
                match p.color {
                    Some(c) => {
                        out.put_bool(true);
                        out.put_varint(c);
                    }
                    None => out.put_bool(false),
                }
                out.put_u8(p.options);
            }
            if matches!(self.method, 0 | 3 | 4) {
                out.put_varint(self.players.len() as i32);
                for p in &self.players {
                    out.put_string(p, MAX_STRING)?;
                }
            }
            Ok(())
        }
    }
    impl Decode for SetPlayerTeam {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let name = r.string(MAX_STRING)?;
            let method = r.u8()?;
            let parameters = if matches!(method, 0 | 2) {
                Some(TeamParameters {
                    display_name: Component::decode(r)?,
                    prefix: Component::decode(r)?,
                    suffix: Component::decode(r)?,
                    name_tag_visibility: r.varint()?,
                    collision_rule: r.varint()?,
                    color: r.optional(|r| r.varint())?,
                    options: r.u8()?,
                })
            } else {
                None
            };
            let mut players = Vec::new();
            if matches!(method, 0 | 3 | 4) {
                let n = r.varint()?;
                for _ in 0..n.clamp(0, 4096) {
                    players.push(r.string(MAX_STRING)?);
                }
            }
            Ok(SetPlayerTeam {
                name,
                method,
                parameters,
                players,
            })
        }
    }
    packet!(
        SetPlayerTeam,
        Play,
        Clientbound,
        play::clientbound::SET_PLAYER_TEAM
    );

    /// `reset_score`
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ResetScore {
        pub owner: String,
        pub objective_name: Option<String>,
    }
    impl Encode for ResetScore {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_string(&self.owner, MAX_STRING)?;
            match &self.objective_name {
                Some(name) => {
                    out.put_bool(true);
                    out.put_string(name, MAX_STRING)
                }
                None => {
                    out.put_bool(false);
                    Ok(())
                }
            }
        }
    }
    impl Decode for ResetScore {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ResetScore {
                owner: r.string(MAX_STRING)?,
                objective_name: r.optional(|r| r.string(MAX_STRING))?,
            })
        }
    }
    packet!(
        ResetScore,
        Play,
        Clientbound,
        play::clientbound::RESET_SCORE
    );

    /// The subset of Brigadier parsers used by the server's command tree.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ArgumentParser {
        Bool,
        Word,
        GreedyString,
        /// minecraft:message: unlike a greedy string, this requests a signed argument.
        Message,
        PositiveInteger,
        NonnegativeInteger,
        Integer { minimum: i32, maximum: i32 },
        BlockState,
        BlockPredicate,
        ItemStack,
        ItemPredicate,
        Time { minimum: i32 },
        Rotation,
        Entities,
        GameProfile,
        Players { single: bool },
        BlockPos,
        Vec3,
        ResourceLocation,
    }

    impl Encode for ArgumentParser {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            match self {
                Self::Bool => out.put_varint(0), // brigadier:bool
                Self::Word | Self::GreedyString => {
                    out.put_varint(5); // brigadier:string
                    out.put_varint(if *self == Self::Word { 0 } else { 2 });
                }
                Self::PositiveInteger | Self::NonnegativeInteger => {
                    out.put_varint(3); // brigadier:integer
                    out.put_u8(1); // minimum present
                    out.put_i32(i32::from(*self == Self::PositiveInteger));
                }
                Self::Integer { minimum, maximum } => {
                    let has_min = *minimum != i32::MIN;
                    let has_max = *maximum != i32::MAX;
                    out.put_varint(3); // brigadier:integer
                    out.put_u8(u8::from(has_min) | (u8::from(has_max) << 1));
                    if has_min {
                        out.put_i32(*minimum);
                    }
                    if has_max {
                        out.put_i32(*maximum);
                    }
                }
                Self::BlockState => out.put_varint(12),
                Self::BlockPredicate => out.put_varint(13),
                Self::ItemStack => out.put_varint(14),
                Self::ItemPredicate => out.put_varint(15),
                Self::GameProfile => out.put_varint(7),
                Self::Message => out.put_varint(20),
                Self::Time { minimum } => {
                    out.put_varint(43);
                    out.put_i32(*minimum);
                }
                Self::Rotation => out.put_varint(29),
                Self::Entities => {
                    out.put_varint(6);
                    out.put_u8(0);
                }
                Self::Players { single } => {
                    out.put_varint(6); // minecraft:entity
                    out.put_u8(2 | u8::from(*single)); // players only
                }
                Self::BlockPos => out.put_varint(8),
                Self::Vec3 => out.put_varint(10),
                Self::ResourceLocation => out.put_varint(36),
            }
            Ok(())
        }
    }

    impl Decode for ArgumentParser {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            match r.varint()? {
                0 => Ok(Self::Bool),
                3 => {
                    let flags = r.u8()?;
                    if flags & !3 != 0 {
                        return Err(DecodeError::Invalid("invalid integer bounds flags"));
                    }
                    let minimum = if flags & 1 != 0 { r.i32()? } else { i32::MIN };
                    let maximum = if flags & 2 != 0 { r.i32()? } else { i32::MAX };
                    match (minimum, maximum) {
                        (0, i32::MAX) => Ok(Self::NonnegativeInteger),
                        (1, i32::MAX) => Ok(Self::PositiveInteger),
                        _ => Ok(Self::Integer { minimum, maximum }),
                    }
                }
                12 => Ok(Self::BlockState),
                13 => Ok(Self::BlockPredicate),
                14 => Ok(Self::ItemStack),
                15 => Ok(Self::ItemPredicate),
                7 => Ok(Self::GameProfile),
                20 => Ok(Self::Message),
                43 => Ok(Self::Time { minimum: r.i32()? }),
                29 => Ok(Self::Rotation),
                5 => match r.varint()? {
                    0 => Ok(Self::Word),
                    2 => Ok(Self::GreedyString),
                    _ => Err(DecodeError::Invalid("unsupported Brigadier string mode")),
                },
                6 => match r.u8()? {
                    0 => Ok(Self::Entities),
                    2 => Ok(Self::Players { single: false }),
                    3 => Ok(Self::Players { single: true }),
                    _ => Err(DecodeError::Invalid("unsupported entity selector flags")),
                },
                8 => Ok(Self::BlockPos),
                10 => Ok(Self::Vec3),
                36 => Ok(Self::ResourceLocation),
                _ => Err(DecodeError::Invalid("unsupported command argument parser")),
            }
        }
    }

    /// A command tree node for [`Commands`].
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum CommandNode {
        Root {
            children: Vec<i32>,
        },
        Literal {
            name: String,
            executable: bool,
            children: Vec<i32>,
        },
        Argument {
            name: String,
            executable: bool,
            children: Vec<i32>,
            parser: ArgumentParser,
            ask_server: bool,
        },
    }

    /// `commands`: Brigadier command tree sent to the client for completion.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Commands {
        pub nodes: Vec<CommandNode>,
        pub root_index: i32,
    }
    impl Encode for Commands {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.nodes.len(), i32::MAX as usize)?;
            for node in &self.nodes {
                match node {
                    CommandNode::Root { children } => {
                        out.put_u8(0);
                        out.put_count(children.len(), i32::MAX as usize)?;
                        for &c in children {
                            out.put_varint(c);
                        }
                    }
                    CommandNode::Literal {
                        name,
                        executable,
                        children,
                    } => {
                        out.put_u8(1 | if *executable { 4 } else { 0 });
                        out.put_count(children.len(), i32::MAX as usize)?;
                        for &c in children {
                            out.put_varint(c);
                        }
                        out.put_string(name, MAX_STRING)?;
                    }
                    CommandNode::Argument {
                        name,
                        executable,
                        children,
                        parser,
                        ask_server,
                    } => {
                        out.put_u8(
                            2 | if *executable { 4 } else { 0 } | if *ask_server { 16 } else { 0 },
                        );
                        out.put_count(children.len(), i32::MAX as usize)?;
                        for &c in children {
                            out.put_varint(c);
                        }
                        out.put_string(name, MAX_STRING)?;
                        parser.encode(out)?;
                        if *ask_server {
                            out.put_string("minecraft:ask_server", MAX_STRING)?;
                        }
                    }
                }
            }
            out.put_varint(self.root_index);
            Ok(())
        }
    }
    impl Decode for Commands {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let nodes = r.list(i32::MAX as usize, |r| {
                let flags = r.u8()?;
                let children = r.list(i32::MAX as usize, |r| r.varint())?;
                if flags & 8 != 0 {
                    return Err(DecodeError::Invalid("command redirects are not supported"));
                }
                let executable = flags & 4 != 0;
                match flags & 3 {
                    0 => Ok(CommandNode::Root { children }),
                    1 => Ok(CommandNode::Literal {
                        name: r.string(MAX_STRING)?,
                        executable,
                        children,
                    }),
                    2 => {
                        let name = r.string(MAX_STRING)?;
                        let parser = ArgumentParser::decode(r)?;
                        let ask_server = flags & 16 != 0;
                        if ask_server && r.string(MAX_STRING)? != "minecraft:ask_server" {
                            return Err(DecodeError::Invalid(
                                "unsupported command suggestion provider",
                            ));
                        }
                        Ok(CommandNode::Argument {
                            name,
                            executable,
                            children,
                            parser,
                            ask_server,
                        })
                    }
                    _ => Err(DecodeError::Invalid("unknown command node type")),
                }
            })?;
            Ok(Commands {
                nodes,
                root_index: r.varint()?,
            })
        }
    }
    packet!(Commands, Play, Clientbound, play::clientbound::COMMANDS);

    /// `command_suggestions`: replacements for a request's range, in UTF-16 code units.
    #[derive(Debug, Clone, PartialEq)]
    pub struct CommandSuggestions {
        pub id: i32,
        pub start: i32,
        pub length: i32,
        pub matches: Vec<(String, Option<Component>)>,
    }
    impl Encode for CommandSuggestions {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.id);
            out.put_varint(self.start);
            out.put_varint(self.length);
            out.put_count(self.matches.len(), i32::MAX as usize)?;
            for (text, tooltip) in &self.matches {
                out.put_string(text, MAX_STRING)?;
                out.put_bool(tooltip.is_some());
                if let Some(tooltip) = tooltip {
                    tooltip.encode(out)?;
                }
            }
            Ok(())
        }
    }
    impl Decode for CommandSuggestions {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let id = r.varint()?;
            let start = r.varint()?;
            let length = r.varint()?;
            let matches = r.list(i32::MAX as usize, |r| {
                let text = r.string(MAX_STRING)?;
                let tooltip = r.bool()?.then(|| Component::decode(r)).transpose()?;
                Ok((text, tooltip))
            })?;
            Ok(Self {
                id,
                start,
                length,
                matches,
            })
        }
    }
    packet!(
        CommandSuggestions,
        Play,
        Clientbound,
        play::clientbound::COMMAND_SUGGESTIONS
    );

    /// One advancement of `update_advancements`: `AdvancementHolder` (id and `Advancement`) with
    /// the tree position the server computed (`PositionedAdvancement`).
    #[derive(Debug, Clone, PartialEq)]
    pub struct PositionedAdvancement {
        pub id: Identifier,
        pub parent: Option<Identifier>,
        pub display: Option<AdvancementDisplay>,
        /// `AdvancementRequirements`: groups of criteria of which one each must be obtained.
        pub requirements: Vec<Vec<String>>,
        pub sends_telemetry_event: bool,
        pub x: f32,
        pub y: f32,
    }

    /// `DisplayInfo` as sent on the wire (`serializeToNetwork`). The components are NBT tags
    /// (`{translate: "..."}` for the vanilla advancements).
    #[derive(Debug, Clone, PartialEq)]
    pub struct AdvancementDisplay {
        pub title: composter_nbt::Tag,
        pub description: composter_nbt::Tag,
        pub icon: ItemStack,
        /// `AdvancementType` id: 0 task, 1 challenge, 2 goal.
        pub frame: i32,
        /// The background texture of a root advancement.
        pub background: Option<Identifier>,
        pub show_toast: bool,
        pub hidden: bool,
    }

    impl AdvancementDisplay {
        pub const FLAG_BACKGROUND: i32 = 1;
        pub const FLAG_SHOW_TOAST: i32 = 2;
        pub const FLAG_HIDDEN: i32 = 4;

        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_nbt(&self.title)?;
            out.put_nbt(&self.description)?;
            self.icon.encode_template(out)?;
            out.put_varint(self.frame);
            let mut flags = 0;
            if self.background.is_some() {
                flags |= Self::FLAG_BACKGROUND;
            }
            if self.show_toast {
                flags |= Self::FLAG_SHOW_TOAST;
            }
            if self.hidden {
                flags |= Self::FLAG_HIDDEN;
            }
            out.put_i32(flags);
            if let Some(background) = &self.background {
                background.encode(out)?;
            }
            Ok(())
        }

        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let title = r.nbt()?;
            let description = r.nbt()?;
            let icon = ItemStack::decode_template(r)?;
            let frame = r.varint()?;
            let flags = r.i32()?;
            let background = if flags & Self::FLAG_BACKGROUND != 0 {
                Some(Identifier::decode(r)?)
            } else {
                None
            };
            Ok(Self {
                title,
                description,
                icon,
                frame,
                background,
                show_toast: flags & Self::FLAG_SHOW_TOAST != 0,
                hidden: flags & Self::FLAG_HIDDEN != 0,
            })
        }
    }

    impl PositionedAdvancement {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.id.encode(out)?;
            out.put_bool(self.parent.is_some());
            if let Some(parent) = &self.parent {
                parent.encode(out)?;
            }
            out.put_bool(self.display.is_some());
            if let Some(display) = &self.display {
                display.encode(out)?;
            }
            out.put_count(self.requirements.len(), 65_536)?;
            for group in &self.requirements {
                out.put_count(group.len(), 65_536)?;
                for criterion in group {
                    out.put_string(criterion, MAX_STRING)?;
                }
            }
            out.put_bool(self.sends_telemetry_event);
            out.put_f32(self.x);
            out.put_f32(self.y);
            Ok(())
        }

        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let id = Identifier::decode(r)?;
            let parent = r.optional(Identifier::decode)?;
            let display = r.optional(AdvancementDisplay::decode)?;
            let requirements = r.list(65_536, |r| r.list(65_536, |r| r.string(MAX_STRING)))?;
            Ok(Self {
                id,
                parent,
                display,
                requirements,
                sends_telemetry_event: r.bool()?,
                x: r.f32()?,
                y: r.f32()?,
            })
        }
    }

    /// `update_advancements` (`ClientboundUpdateAdvancementsPacket`).
    #[derive(Debug, Clone, PartialEq)]
    pub struct UpdateAdvancements {
        /// The client forgets every advancement it knows first.
        pub reset: bool,
        pub added: Vec<PositionedAdvancement>,
        pub removed: Vec<Identifier>,
        /// `AdvancementProgress` per advancement: every criterion with the time it was obtained
        /// (epoch milliseconds), or `None` while it is open.
        #[allow(clippy::type_complexity)]
        pub progress: Vec<(Identifier, Vec<(String, Option<i64>)>)>,
        pub show_advancements: bool,
    }
    impl Encode for UpdateAdvancements {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_bool(self.reset);
            out.put_count(self.added.len(), 65_536)?;
            for advancement in &self.added {
                advancement.encode(out)?;
            }
            out.put_count(self.removed.len(), 65_536)?;
            for id in &self.removed {
                id.encode(out)?;
            }
            out.put_count(self.progress.len(), 65_536)?;
            for (id, criteria) in &self.progress {
                id.encode(out)?;
                out.put_count(criteria.len(), 65_536)?;
                for (name, obtained) in criteria {
                    out.put_string(name, MAX_STRING)?;
                    out.put_bool(obtained.is_some());
                    if let Some(millis) = obtained {
                        out.put_i64(*millis);
                    }
                }
            }
            out.put_bool(self.show_advancements);
            Ok(())
        }
    }
    impl Decode for UpdateAdvancements {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let reset = r.bool()?;
            let added = r.list(65_536, PositionedAdvancement::decode)?;
            let removed = r.list(65_536, Identifier::decode)?;
            let progress = r.list(65_536, |r| {
                let id = Identifier::decode(r)?;
                let criteria = r.list(65_536, |r| {
                    let name = r.string(MAX_STRING)?;
                    let obtained = r.optional(|r| r.i64())?;
                    Ok((name, obtained))
                })?;
                Ok((id, criteria))
            })?;
            Ok(Self {
                reset,
                added,
                removed,
                progress,
                show_advancements: r.bool()?,
            })
        }
    }
    packet!(
        UpdateAdvancements,
        Play,
        Clientbound,
        play::clientbound::UPDATE_ADVANCEMENTS
    );

    /// `select_advancements_tab`: the tab the client shows (`None` clears the selection).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SelectAdvancementsTab {
        pub tab: Option<Identifier>,
    }
    impl Encode for SelectAdvancementsTab {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_bool(self.tab.is_some());
            if let Some(tab) = &self.tab {
                tab.encode(out)?;
            }
            Ok(())
        }
    }
    impl Decode for SelectAdvancementsTab {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                tab: r.optional(Identifier::decode)?,
            })
        }
    }
    packet!(
        SelectAdvancementsTab,
        Play,
        Clientbound,
        play::clientbound::SELECT_ADVANCEMENTS_TAB
    );
    /// `ticking_state` (`/tick`): the tick rate (ticks per second) and whether the game is frozen.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct TickingState {
        pub tick_rate: f32,
        pub frozen: bool,
    }
    impl Encode for TickingState {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f32(self.tick_rate);
            out.put_bool(self.frozen);
            Ok(())
        }
    }
    impl Decode for TickingState {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(TickingState {
                tick_rate: r.f32()?,
                frozen: r.bool()?,
            })
        }
    }
    packet!(
        TickingState,
        Play,
        Clientbound,
        play::clientbound::TICKING_STATE
    );

    varint_packet!(
        /// `ticking_step`: the ticks a frozen game still has to run (`/tick step`).
        TickingStep,
        steps,
        TICKING_STEP
    );

    varint_packet!(
        /// `player_combat_end`: the combat lasted `duration` ticks.
        PlayerCombatEnd,
        duration,
        PLAYER_COMBAT_END
    );

    unit_packet!(
        /// `player_combat_enter`: the player started fighting.
        PlayerCombatEnter
    );
    packet!(
        PlayerCombatEnter,
        Play,
        Clientbound,
        play::clientbound::PLAYER_COMBAT_ENTER
    );

    /// `server_data`: the message of the day and the optional server icon (PNG bytes).
    #[derive(Debug, Clone, PartialEq)]
    pub struct ServerData {
        pub motd: Component,
        pub icon: Option<Vec<u8>>,
    }
    impl Encode for ServerData {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.motd.encode(out)?;
            out.put_bool(self.icon.is_some());
            if let Some(icon) = &self.icon {
                out.put_byte_array(icon, 1 << 21)?;
            }
            Ok(())
        }
    }
    impl Decode for ServerData {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ServerData {
                motd: Component::decode(r)?,
                icon: r.optional(|r| r.byte_array(1 << 21))?,
            })
        }
    }
    packet!(
        ServerData,
        Play,
        Clientbound,
        play::clientbound::SERVER_DATA
    );

    /// `tag_query`: the answer to a block entity or entity tag query; `None` when there was
    /// nothing to report.
    #[derive(Debug, Clone, PartialEq)]
    pub struct TagQuery {
        pub transaction_id: i32,
        pub tag: Option<composter_nbt::Tag>,
    }
    impl Encode for TagQuery {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.transaction_id);
            out.put_nbt_optional(self.tag.as_ref())
        }
    }
    impl Decode for TagQuery {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(TagQuery {
                transaction_id: r.varint()?,
                tag: r.nbt_optional()?,
            })
        }
    }
    packet!(TagQuery, Play, Clientbound, play::clientbound::TAG_QUERY);

    /// `damage_event`: an entity took damage. `source_type` is the `minecraft:damage_type`
    /// registry id; the cause and direct entity ids are `None` when there is no such entity.
    #[derive(Debug, Clone, PartialEq)]
    pub struct DamageEvent {
        pub entity_id: i32,
        pub source_type: i32,
        pub cause_id: Option<i32>,
        pub direct_id: Option<i32>,
        pub position: Option<[f64; 3]>,
    }
    impl Encode for DamageEvent {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            // `ByteBufCodecs.holder`: the registry id plus one.
            out.put_varint(self.source_type + 1);
            out.put_varint(self.cause_id.map_or(0, |id| id + 1));
            out.put_varint(self.direct_id.map_or(0, |id| id + 1));
            match self.position {
                Some([x, y, z]) => {
                    out.put_bool(true);
                    out.put_f64(x);
                    out.put_f64(y);
                    out.put_f64(z);
                }
                None => out.put_bool(false),
            }
            Ok(())
        }
    }
    impl Decode for DamageEvent {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let holder = r.varint()?;
            if holder == 0 {
                return Err(DecodeError::Invalid(
                    "only registered damage types are supported",
                ));
            }
            let entity = |r: &mut Reader<'_>| -> DecodeResult<Option<i32>> {
                let id = r.varint()?.wrapping_sub(1);
                Ok((id >= 0).then_some(id))
            };
            Ok(DamageEvent {
                entity_id,
                source_type: holder - 1,
                cause_id: entity(r)?,
                direct_id: entity(r)?,
                position: r.optional(|r| Ok([r.f64()?, r.f64()?, r.f64()?]))?,
            })
        }
    }
    packet!(
        DamageEvent,
        Play,
        Clientbound,
        play::clientbound::DAMAGE_EVENT
    );

    /// `sound_entity` (direct `SoundEvent` holder): a sound that follows an entity.
    #[derive(Debug, Clone, PartialEq)]
    pub struct SoundEntity {
        pub sound: Identifier,
        pub fixed_range: Option<f32>,
        /// `SoundSource` ordinal (0 = MASTER).
        pub source: i32,
        pub entity_id: i32,
        pub volume: f32,
        pub pitch: f32,
        pub seed: i64,
    }
    impl Encode for SoundEntity {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(0); // direct holder
            self.sound.encode(out)?;
            match self.fixed_range {
                Some(r) => {
                    out.put_bool(true);
                    out.put_f32(r);
                }
                None => out.put_bool(false),
            }
            out.put_varint(self.source);
            out.put_varint(self.entity_id);
            out.put_f32(self.volume);
            out.put_f32(self.pitch);
            out.put_i64(self.seed);
            Ok(())
        }
    }
    impl Decode for SoundEntity {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            if r.varint()? != 0 {
                return Err(DecodeError::Invalid(
                    "only direct sound events are supported",
                ));
            }
            Ok(SoundEntity {
                sound: Identifier::decode(r)?,
                fixed_range: r.optional(|r| r.f32())?,
                source: r.varint()?,
                entity_id: r.varint()?,
                volume: r.f32()?,
                pitch: r.f32()?,
                seed: r.i64()?,
            })
        }
    }
    packet!(
        SoundEntity,
        Play,
        Clientbound,
        play::clientbound::SOUND_ENTITY
    );

    /// `recipe_book_settings`: `(open, filtering)` of the crafting, furnace, blast furnace and
    /// smoker books.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct RecipeBookSettings {
        pub books: [(bool, bool); 4],
    }
    impl Encode for RecipeBookSettings {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            for (open, filtering) in self.books {
                out.put_bool(open);
                out.put_bool(filtering);
            }
            Ok(())
        }
    }
    impl Decode for RecipeBookSettings {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let mut books = [(false, false); 4];
            for book in &mut books {
                *book = (r.bool()?, r.bool()?);
            }
            Ok(RecipeBookSettings { books })
        }
    }
    packet!(
        RecipeBookSettings,
        Play,
        Clientbound,
        play::clientbound::RECIPE_BOOK_SETTINGS
    );

    /// `player_rotation`: turns the player without moving it (`relative_*` add to the current
    /// angle).
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct PlayerRotation {
        pub yaw: f32,
        pub relative_yaw: bool,
        pub pitch: f32,
        pub relative_pitch: bool,
    }
    impl Encode for PlayerRotation {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f32(self.yaw);
            out.put_bool(self.relative_yaw);
            out.put_f32(self.pitch);
            out.put_bool(self.relative_pitch);
            Ok(())
        }
    }
    impl Decode for PlayerRotation {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(PlayerRotation {
                yaw: r.f32()?,
                relative_yaw: r.bool()?,
                pitch: r.f32()?,
                relative_pitch: r.bool()?,
            })
        }
    }
    packet!(
        PlayerRotation,
        Play,
        Clientbound,
        play::clientbound::PLAYER_ROTATION
    );
}

pub mod serverbound {
    use super::*;

    /// `pong` (common packet): the answer to a clientbound `ping`; vanilla ignores it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Pong {
        pub id: i32,
    }
    impl Encode for Pong {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i32(self.id);
            Ok(())
        }
    }
    impl Decode for Pong {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self { id: r.i32()? })
        }
    }
    packet!(Pong, Play, Serverbound, play::serverbound::PONG);

    /// `set_game_rule`: game rule changes made on the operator's game rule screen.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetGameRule {
        pub entries: Vec<(Identifier, String)>,
    }
    impl Encode for SetGameRule {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_count(self.entries.len(), i32::MAX as usize)?;
            for (key, value) in &self.entries {
                key.encode(out)?;
                out.put_string(value, MAX_STRING)?;
            }
            Ok(())
        }
    }
    impl Decode for SetGameRule {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                entries: r.list(1024, |r| Ok((Identifier::decode(r)?, r.string(MAX_STRING)?)))?,
            })
        }
    }
    packet!(
        SetGameRule,
        Play,
        Serverbound,
        play::serverbound::SET_GAME_RULE
    );

    /// `ping_request` (play): latency probe answered with a `pong_response`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PingRequest {
        pub time: i64,
    }
    impl Encode for PingRequest {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i64(self.time);
            Ok(())
        }
    }
    impl Decode for PingRequest {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self { time: r.i64()? })
        }
    }
    packet!(
        PingRequest,
        Play,
        Serverbound,
        play::serverbound::PING_REQUEST
    );

    unit_packet!(
        /// `configuration_acknowledged`: the client entered the configuration state again.
        ConfigurationAcknowledged
    );
    packet!(
        ConfigurationAcknowledged,
        Play,
        Serverbound,
        play::serverbound::CONFIGURATION_ACKNOWLEDGED
    );

    use crate::packets::ClientInformation;

    /// `seen_advancements`: the client opened an advancement tab or closed the screen.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum SeenAdvancements {
        OpenedTab(Identifier),
        ClosedScreen,
    }
    impl Encode for SeenAdvancements {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            match self {
                Self::OpenedTab(tab) => {
                    out.put_varint(0);
                    tab.encode(out)
                }
                Self::ClosedScreen => {
                    out.put_varint(1);
                    Ok(())
                }
            }
        }
    }
    impl Decode for SeenAdvancements {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            match r.varint()? {
                0 => Ok(Self::OpenedTab(Identifier::decode(r)?)),
                1 => Ok(Self::ClosedScreen),
                _ => Err(DecodeError::Invalid("seen_advancements action")),
            }
        }
    }
    packet!(
        SeenAdvancements,
        Play,
        Serverbound,
        play::serverbound::SEEN_ADVANCEMENTS
    );

    /// `accept_teleportation`: confirms a `player_position`; also carries the client's
    /// resulting position.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct AcceptTeleportation {
        pub teleport_id: i32,
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub yaw: f32,
        pub pitch: f32,
    }
    impl Encode for AcceptTeleportation {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.teleport_id);
            out.put_f64(self.x);
            out.put_f64(self.y);
            out.put_f64(self.z);
            out.put_f32(self.yaw);
            out.put_f32(self.pitch);
            Ok(())
        }
    }
    impl Decode for AcceptTeleportation {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(AcceptTeleportation {
                teleport_id: r.varint()?,
                x: r.f64()?,
                y: r.f64()?,
                z: r.f64()?,
                yaw: r.f32()?,
                pitch: r.f32()?,
            })
        }
    }
    packet!(
        AcceptTeleportation,
        Play,
        Serverbound,
        play::serverbound::ACCEPT_TELEPORTATION
    );

    fn flags(on_ground: bool, horizontal_collision: bool) -> u8 {
        u8::from(on_ground) | u8::from(horizontal_collision) << 1
    }

    macro_rules! move_packet {
        ($(#[$m:meta])* $name:ident, $id:ident, { $($f:ident: $t:ty = $rd:ident / $wr:ident),* }) => {
            $(#[$m])*
            #[derive(Debug, Clone, Copy, PartialEq)]
            pub struct $name {
                $(pub $f: $t,)*
                pub on_ground: bool,
                pub horizontal_collision: bool,
            }
            impl Encode for $name {
                fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
                    $(out.$wr(self.$f);)*
                    out.put_u8(flags(self.on_ground, self.horizontal_collision));
                    Ok(())
                }
            }
            impl Decode for $name {
                fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
                    $(let $f = r.$rd()?;)*
                    let f = r.u8()?;
                    Ok($name { $($f,)* on_ground: f & 1 != 0, horizontal_collision: f & 2 != 0 })
                }
            }
            packet!($name, Play, Serverbound, play::serverbound::$id);
        };
    }

    move_packet!(
        /// `move_player_pos`
        MovePlayerPos, MOVE_PLAYER_POS, { x: f64 = f64 / put_f64, y: f64 = f64 / put_f64, z: f64 = f64 / put_f64 }
    );
    move_packet!(
        /// `move_player_pos_rot`
        MovePlayerPosRot, MOVE_PLAYER_POS_ROT,
        { x: f64 = f64 / put_f64, y: f64 = f64 / put_f64, z: f64 = f64 / put_f64, yaw: f32 = f32 / put_f32, pitch: f32 = f32 / put_f32 }
    );
    move_packet!(
        /// `move_player_rot`
        MovePlayerRot, MOVE_PLAYER_ROT, { yaw: f32 = f32 / put_f32, pitch: f32 = f32 / put_f32 }
    );
    move_packet!(
        /// `move_player_status_only`: only the ground / collision flags changed.
        MovePlayerStatusOnly,
        MOVE_PLAYER_STATUS_ONLY,
        {}
    );

    keep_alive!();
    packet!(KeepAlive, Play, Serverbound, play::serverbound::KEEP_ALIVE);

    /// `chat`: an unsigned or signed chat message (signature checking is not done here).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Chat {
        pub message: String,
        /// Epoch milliseconds.
        pub timestamp: i64,
        pub salt: i64,
        /// 256 bytes if present.
        pub signature: Option<Vec<u8>>,
        pub last_seen_offset: i32,
        /// 20-bit fixed bit set (3 bytes).
        pub last_seen_acknowledged: [u8; 3],
        pub last_seen_checksum: i8,
    }
    impl Encode for Chat {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_string(&self.message, 256)?;
            out.put_i64(self.timestamp);
            out.put_i64(self.salt);
            match &self.signature {
                Some(sig) => {
                    if sig.len() != 256 {
                        return Err(EncodeError::Invalid("message signature length"));
                    }
                    out.put_bool(true);
                    out.extend_from_slice(sig);
                }
                None => out.put_bool(false),
            }
            out.put_varint(self.last_seen_offset);
            out.extend_from_slice(&self.last_seen_acknowledged);
            out.put_u8(self.last_seen_checksum as u8);
            Ok(())
        }
    }
    impl Decode for Chat {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Chat {
                message: r.string(256)?,
                timestamp: r.i64()?,
                salt: r.i64()?,
                signature: r.optional(|r| Ok(r.take(256)?.to_vec()))?,
                last_seen_offset: r.varint()?,
                last_seen_acknowledged: {
                    let b = r.take(3)?;
                    [b[0], b[1], b[2]]
                },
                last_seen_checksum: r.i8()?,
            })
        }
    }
    packet!(Chat, Play, Serverbound, play::serverbound::CHAT);

    unit_packet!(
        /// `client_tick_end`: sent by the client at the end of each client tick.
        ClientTickEnd
    );
    packet!(
        ClientTickEnd,
        Play,
        Serverbound,
        play::serverbound::CLIENT_TICK_END
    );

    unit_packet!(
        /// `player_loaded`: the client finished loading the terrain around it.
        PlayerLoaded
    );
    packet!(
        PlayerLoaded,
        Play,
        Serverbound,
        play::serverbound::PLAYER_LOADED
    );

    unit_packet!(
        /// `punch`: the client swung its arm at nothing (the server swings the main hand).
        Punch
    );
    packet!(Punch, Play, Serverbound, play::serverbound::PUNCH);

    /// `chunk_batch_received`: client feedback for chunk pacing.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct ChunkBatchReceived {
        pub desired_chunks_per_tick: f32,
    }
    impl Encode for ChunkBatchReceived {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f32(self.desired_chunks_per_tick);
            Ok(())
        }
    }
    impl Decode for ChunkBatchReceived {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ChunkBatchReceived {
                desired_chunks_per_tick: r.f32()?,
            })
        }
    }
    packet!(
        ChunkBatchReceived,
        Play,
        Serverbound,
        play::serverbound::CHUNK_BATCH_RECEIVED
    );

    /// `resource_pack` (`ServerboundResourcePackPacket`): how the client got on with a pushed pack.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ResourcePackResponse {
        pub id: Uuid,
        /// 0 loaded, 1 declined, 2 failed download, 3 accepted, 4 downloaded, 5 invalid URL,
        /// 6 failed reload, 7 discarded.
        pub action: i32,
    }
    impl Encode for ResourcePackResponse {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_uuid(&self.id);
            out.put_varint(self.action);
            Ok(())
        }
    }
    impl Decode for ResourcePackResponse {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ResourcePackResponse {
                id: r.uuid()?,
                action: r.varint()?,
            })
        }
    }
    packet!(
        ResourcePackResponse,
        Play,
        Serverbound,
        play::serverbound::RESOURCE_PACK
    );

    /// `client_information` in the play state.
    #[derive(Debug, Clone, PartialEq)]
    pub struct ClientInformationPacket(pub ClientInformation);
    impl Encode for ClientInformationPacket {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.0.encode(out)
        }
    }
    impl Decode for ClientInformationPacket {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ClientInformationPacket(ClientInformation::decode(r)?))
        }
    }
    packet!(
        ClientInformationPacket,
        Play,
        Serverbound,
        play::serverbound::CLIENT_INFORMATION
    );

    /// `player_action`: block breaking progress (see [`player_action`]); the other actions
    /// (drop, swap, release, stab) carry no block.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PlayerAction {
        pub action: i32,
        pub pos: BlockPos,
        /// A [`direction`] id, written as an unsigned byte.
        pub face: u8,
        pub sequence: i32,
    }
    impl Encode for PlayerAction {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.action);
            self.pos.encode(out)?;
            out.put_u8(self.face);
            out.put_varint(self.sequence);
            Ok(())
        }
    }
    impl Decode for PlayerAction {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(PlayerAction {
                action: r.varint()?,
                pos: BlockPos::decode(r)?,
                face: r.u8()?,
                sequence: r.varint()?,
            })
        }
    }
    packet!(
        PlayerAction,
        Play,
        Serverbound,
        play::serverbound::PLAYER_ACTION
    );

    /// `use_item_on`: the client used the item in `hand` on a block (`BlockHitResult`).
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct UseItemOn {
        /// An [`hand`] id.
        pub hand: i32,
        pub pos: BlockPos,
        /// A [`direction`] id, written as a VarInt here.
        pub face: i32,
        /// Where the block was hit, relative to the block's corner.
        pub click_x: f32,
        pub click_y: f32,
        pub click_z: f32,
        pub inside: bool,
        pub world_border_hit: bool,
        pub sequence: i32,
    }
    impl Encode for UseItemOn {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.hand);
            self.pos.encode(out)?;
            out.put_varint(self.face);
            out.put_f32(self.click_x);
            out.put_f32(self.click_y);
            out.put_f32(self.click_z);
            out.put_bool(self.inside);
            out.put_bool(self.world_border_hit);
            out.put_varint(self.sequence);
            Ok(())
        }
    }
    impl Decode for UseItemOn {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(UseItemOn {
                hand: r.varint()?,
                pos: BlockPos::decode(r)?,
                face: r.varint()?,
                click_x: r.f32()?,
                click_y: r.f32()?,
                click_z: r.f32()?,
                inside: r.bool()?,
                world_border_hit: r.bool()?,
                sequence: r.varint()?,
            })
        }
    }
    packet!(UseItemOn, Play, Serverbound, play::serverbound::USE_ITEM_ON);

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ChangeGameMode {
        pub mode: GameMode,
    }
    impl Encode for ChangeGameMode {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.mode.id());
            Ok(())
        }
    }
    impl Decode for ChangeGameMode {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                mode: GameMode::from_id(r.varint()?)?,
            })
        }
    }
    packet!(
        ChangeGameMode,
        Play,
        Serverbound,
        play::serverbound::CHANGE_GAME_MODE
    );

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct TeleportToEntity {
        pub target: Uuid,
    }
    impl Encode for TeleportToEntity {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_uuid(&self.target);
            Ok(())
        }
    }
    impl Decode for TeleportToEntity {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self { target: r.uuid()? })
        }
    }
    packet!(
        TeleportToEntity,
        Play,
        Serverbound,
        play::serverbound::TELEPORT_TO_ENTITY
    );

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PickItemFromBlock {
        pub pos: BlockPos,
        pub include_data: bool,
    }
    impl Encode for PickItemFromBlock {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.pos.encode(out)?;
            out.put_bool(self.include_data);
            Ok(())
        }
    }
    impl Decode for PickItemFromBlock {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                pos: BlockPos::decode(r)?,
                include_data: r.bool()?,
            })
        }
    }
    packet!(
        PickItemFromBlock,
        Play,
        Serverbound,
        play::serverbound::PICK_ITEM_FROM_BLOCK
    );

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PickItemFromEntity {
        pub target: i32,
        pub include_data: bool,
    }
    impl Encode for PickItemFromEntity {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.target);
            out.put_bool(self.include_data);
            Ok(())
        }
    }
    impl Decode for PickItemFromEntity {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                target: r.varint()?,
                include_data: r.bool()?,
            })
        }
    }
    packet!(
        PickItemFromEntity,
        Play,
        Serverbound,
        play::serverbound::PICK_ITEM_FROM_ENTITY
    );
    /// `set_carried_item`: the selected hotbar slot, as a short.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SetCarriedItem {
        pub slot: i16,
    }
    impl Encode for SetCarriedItem {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i16(self.slot);
            Ok(())
        }
    }
    impl Decode for SetCarriedItem {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetCarriedItem { slot: r.i16()? })
        }
    }
    packet!(
        SetCarriedItem,
        Play,
        Serverbound,
        play::serverbound::SET_CARRIED_ITEM
    );

    /// `set_creative_mode_slot`: `slot` is an inventory *menu* slot (36..=44 hotbar, 9..=35
    /// storage, `-1` = drop). `item` is `None` for the empty stack.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetCreativeModeSlot {
        pub slot: i16,
        pub item: Option<UntrustedItemStack>,
    }
    impl Encode for SetCreativeModeSlot {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_i16(self.slot);
            UntrustedItemStack::encode_optional(self.item.as_ref(), out)
        }
    }
    impl Decode for SetCreativeModeSlot {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetCreativeModeSlot {
                slot: r.i16()?,
                item: UntrustedItemStack::decode_optional(r)?,
            })
        }
    }
    packet!(
        SetCreativeModeSlot,
        Play,
        Serverbound,
        play::serverbound::SET_CREATIVE_MODE_SLOT
    );

    /// `command_suggestion`: a partially entered command and its client-chosen request ID.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct CommandSuggestion {
        pub id: i32,
        pub input: String,
    }
    impl Encode for CommandSuggestion {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.id);
            out.put_string(&self.input, 32_500)
        }
    }
    impl Decode for CommandSuggestion {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                id: r.varint()?,
                input: r.string(32_500)?,
            })
        }
    }
    packet!(
        CommandSuggestion,
        Play,
        Serverbound,
        play::serverbound::COMMAND_SUGGESTION
    );

    /// `chat_command`: a command line without the leading slash.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ChatCommand {
        pub command: String,
    }
    impl Encode for ChatCommand {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_string(&self.command, MAX_STRING)
        }
    }
    impl Decode for ChatCommand {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ChatCommand {
                command: r.string(MAX_STRING)?,
            })
        }
    }
    packet!(
        ChatCommand,
        Play,
        Serverbound,
        play::serverbound::CHAT_COMMAND
    );

    /// `chat_command_signed`: a command with signed arguments. Only the command is read; the
    /// timestamp, salt, argument signatures and last-seen update stay raw in `signature_data`
    /// (the frame delimits the packet, and signatures are not verified in offline mode).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ChatCommandSigned {
        pub command: String,
        pub signature_data: Vec<u8>,
    }
    impl Encode for ChatCommandSigned {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_string(&self.command, MAX_STRING)?;
            out.extend_from_slice(&self.signature_data);
            Ok(())
        }
    }
    impl Decode for ChatCommandSigned {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ChatCommandSigned {
                command: r.string(MAX_STRING)?,
                signature_data: r.take_rest().to_vec(),
            })
        }
    }
    packet!(
        ChatCommandSigned,
        Play,
        Serverbound,
        play::serverbound::CHAT_COMMAND_SIGNED
    );

    cookie_response!();
    packet!(
        CookieResponse,
        Play,
        Serverbound,
        play::serverbound::COOKIE_RESPONSE
    );

    custom_payload!(32767);
    packet!(
        CustomPayload,
        Play,
        Serverbound,
        play::serverbound::CUSTOM_PAYLOAD
    );

    /// `attack`: melee attack on an entity.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Attack {
        pub entity_id: i32,
    }
    impl Encode for Attack {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            Ok(())
        }
    }
    impl Decode for Attack {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Attack {
                entity_id: r.varint()?,
            })
        }
    }
    packet!(Attack, Play, Serverbound, play::serverbound::ATTACK);

    /// `interact`: use a hand at a point relative to a target entity.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Interact {
        pub entity_id: i32,
        pub hand: i32,
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub secondary: bool,
    }
    impl Encode for Interact {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_varint(self.hand);
            encode_lp_vec3(self.x, self.y, self.z, out);
            out.put_bool(self.secondary);
            Ok(())
        }
    }
    impl Decode for Interact {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let entity_id = r.varint()?;
            let hand = r.varint()?;
            let (x, y, z) = decode_lp_vec3(r)?;
            Ok(Self {
                entity_id,
                hand,
                x,
                y,
                z,
                secondary: r.bool()?,
            })
        }
    }
    packet!(Interact, Play, Serverbound, play::serverbound::INTERACT);

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct RecipeBookSeenRecipe {
        pub display: i32,
    }
    impl Encode for RecipeBookSeenRecipe {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.display);
            Ok(())
        }
    }
    impl Decode for RecipeBookSeenRecipe {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                display: r.varint()?,
            })
        }
    }
    packet!(
        RecipeBookSeenRecipe,
        Play,
        Serverbound,
        play::serverbound::RECIPE_BOOK_SEEN_RECIPE
    );

    /// `place_recipe`: the recipe book asks the server to fill the open crafting grid with a recipe.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PlaceRecipe {
        pub container_id: i32,
        /// The recipe display id (the number the `recipe_book_add` packet gave the entry).
        pub recipe: i32,
        /// Shift was held: the client wants as many crafts as the ingredients allow.
        pub use_max_items: bool,
    }
    impl Encode for PlaceRecipe {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.container_id);
            out.put_varint(self.recipe);
            out.put_bool(self.use_max_items);
            Ok(())
        }
    }
    impl Decode for PlaceRecipe {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                container_id: r.varint()?,
                recipe: r.varint()?,
                use_max_items: r.bool()?,
            })
        }
    }
    packet!(
        PlaceRecipe,
        Play,
        Serverbound,
        play::serverbound::PLACE_RECIPE
    );

    /// `recipe_book_change_settings`: the open and filter state of one recipe book.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct RecipeBookChangeSettings {
        /// 0 crafting, 1 furnace, 2 blast furnace, 3 smoker.
        pub book: i32,
        pub open: bool,
        pub filtering: bool,
    }
    impl Encode for RecipeBookChangeSettings {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.book);
            out.put_bool(self.open);
            out.put_bool(self.filtering);
            Ok(())
        }
    }
    impl Decode for RecipeBookChangeSettings {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                book: r.varint()?,
                open: r.bool()?,
                filtering: r.bool()?,
            })
        }
    }
    packet!(
        RecipeBookChangeSettings,
        Play,
        Serverbound,
        play::serverbound::RECIPE_BOOK_CHANGE_SETTINGS
    );
    /// `client_command` (e.g. respawn).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ClientCommand {
        pub action: i32,
    }
    impl Encode for ClientCommand {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.action);
            Ok(())
        }
    }
    impl Decode for ClientCommand {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ClientCommand {
                action: r.varint()?,
            })
        }
    }
    packet!(
        ClientCommand,
        Play,
        Serverbound,
        play::serverbound::CLIENT_COMMAND
    );

    /// `container_click`
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ContainerClick {
        pub container_id: i32,
        pub state_id: i32,
        pub slot_num: i16,
        pub button_num: i8,
        pub mode: i32,
        pub changed_slots: Vec<(i16, Option<HashedStack>)>,
        pub carried_item: Option<HashedStack>,
    }
    impl Encode for ContainerClick {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.container_id);
            out.put_varint(self.state_id);
            out.put_i16(self.slot_num);
            out.put_u8(self.button_num as u8);
            out.put_varint(self.mode);
            out.put_count(self.changed_slots.len(), 128)?;
            for (slot, stack) in &self.changed_slots {
                out.put_i16(*slot);
                HashedStack::encode_optional(stack.as_ref(), out)?;
            }
            HashedStack::encode_optional(self.carried_item.as_ref(), out)
        }
    }
    impl Decode for ContainerClick {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ContainerClick {
                container_id: r.varint()?,
                state_id: r.varint()?,
                slot_num: r.i16()?,
                button_num: r.i8()?,
                mode: r.varint()?,
                changed_slots: r.list(128, |r| Ok((r.i16()?, HashedStack::decode_optional(r)?)))?,
                carried_item: HashedStack::decode_optional(r)?,
            })
        }
    }
    packet!(
        ContainerClick,
        Play,
        Serverbound,
        play::serverbound::CONTAINER_CLICK
    );

    /// `container_close` (serverbound)
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ContainerClose {
        pub container_id: i32,
    }
    impl Encode for ContainerClose {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.container_id);
            Ok(())
        }
    }
    impl Decode for ContainerClose {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ContainerClose {
                container_id: r.varint()?,
            })
        }
    }
    packet!(
        ContainerClose,
        Play,
        Serverbound,
        play::serverbound::CONTAINER_CLOSE
    );

    /// `container_button_click`: a button of the open menu (an enchanting table offer).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ContainerButtonClick {
        pub container_id: i32,
        pub button_id: i32,
    }
    impl Encode for ContainerButtonClick {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.container_id);
            out.put_varint(self.button_id);
            Ok(())
        }
    }
    impl Decode for ContainerButtonClick {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ContainerButtonClick {
                container_id: r.varint()?,
                button_id: r.varint()?,
            })
        }
    }
    packet!(
        ContainerButtonClick,
        Play,
        Serverbound,
        play::serverbound::CONTAINER_BUTTON_CLICK
    );

    /// `rename_item`: the text of an anvil's rename field.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RenameItem {
        pub name: String,
    }
    impl Encode for RenameItem {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_string(&self.name, MAX_STRING)
        }
    }
    impl Decode for RenameItem {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(RenameItem {
                name: r.string(MAX_STRING)?,
            })
        }
    }
    packet!(
        RenameItem,
        Play,
        Serverbound,
        play::serverbound::RENAME_ITEM
    );

    /// `sign_update`: the four lines the player typed (at most 384 characters each).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SignUpdate {
        pub pos: BlockPos,
        pub is_front_text: bool,
        pub lines: [String; 4],
    }
    impl Encode for SignUpdate {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.pos.encode(out)?;
            out.put_bool(self.is_front_text);
            for line in &self.lines {
                out.put_string(line, 384)?;
            }
            Ok(())
        }
    }
    impl Decode for SignUpdate {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SignUpdate {
                pos: BlockPos::decode(r)?,
                is_front_text: r.bool()?,
                lines: [
                    r.string(384)?,
                    r.string(384)?,
                    r.string(384)?,
                    r.string(384)?,
                ],
            })
        }
    }
    packet!(
        SignUpdate,
        Play,
        Serverbound,
        play::serverbound::SIGN_UPDATE
    );

    /// `set_command_block`: the edit screen of a command block. `mode` is the
    /// `CommandBlockEntity.Mode` ordinal (0 sequence, 1 auto, 2 redstone); `flags` bit 0 is
    /// "track output", bit 1 "conditional" and bit 2 "always active".
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetCommandBlock {
        pub pos: BlockPos,
        pub command: String,
        pub mode: i32,
        pub flags: u8,
    }
    impl Encode for SetCommandBlock {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.pos.encode(out)?;
            out.put_string(&self.command, 32767)?;
            out.put_varint(self.mode);
            out.put_u8(self.flags);
            Ok(())
        }
    }
    impl Decode for SetCommandBlock {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetCommandBlock {
                pos: BlockPos::decode(r)?,
                command: r.string(32767)?,
                mode: r.varint()?,
                flags: r.u8()?,
            })
        }
    }
    packet!(
        SetCommandBlock,
        Play,
        Serverbound,
        play::serverbound::SET_COMMAND_BLOCK
    );

    /// `edit_book`: the pages of a writable book, and the title when the player signs it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct EditBook {
        pub slot: i32,
        pub pages: Vec<String>,
        pub title: Option<String>,
    }
    impl Encode for EditBook {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.slot);
            out.put_count(self.pages.len(), 100)?;
            for page in &self.pages {
                out.put_string(page, 1024)?;
            }
            out.put_bool(self.title.is_some());
            if let Some(title) = &self.title {
                out.put_string(title, 32)?;
            }
            Ok(())
        }
    }
    impl Decode for EditBook {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(EditBook {
                slot: r.varint()?,
                pages: r.list(100, |r| r.string(1024))?,
                title: r.optional(|r| r.string(32))?,
            })
        }
    }
    packet!(EditBook, Play, Serverbound, play::serverbound::EDIT_BOOK);

    /// `container_slot_state_changed`: the player switched a crafter slot on or off.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ContainerSlotStateChanged {
        pub slot_id: i32,
        pub container_id: i32,
        pub new_state: bool,
    }
    impl Encode for ContainerSlotStateChanged {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.slot_id);
            out.put_varint(self.container_id);
            out.put_bool(self.new_state);
            Ok(())
        }
    }
    impl Decode for ContainerSlotStateChanged {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ContainerSlotStateChanged {
                slot_id: r.varint()?,
                container_id: r.varint()?,
                new_state: r.bool()?,
            })
        }
    }
    packet!(
        ContainerSlotStateChanged,
        Play,
        Serverbound,
        play::serverbound::CONTAINER_SLOT_STATE_CHANGED
    );

    /// `set_beacon`: the mob effect registry ids the player picked.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SetBeacon {
        pub primary: Option<i32>,
        pub secondary: Option<i32>,
    }
    impl Encode for SetBeacon {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            for effect in [self.primary, self.secondary] {
                out.put_bool(effect.is_some());
                if let Some(id) = effect {
                    out.put_varint(id);
                }
            }
            Ok(())
        }
    }
    impl Decode for SetBeacon {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetBeacon {
                primary: r.optional(|r| r.varint())?,
                secondary: r.optional(|r| r.varint())?,
            })
        }
    }
    packet!(SetBeacon, Play, Serverbound, play::serverbound::SET_BEACON);

    /// `select_trade`: the index of the offer the player picked.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SelectTrade {
        pub item: i32,
    }
    impl Encode for SelectTrade {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.item);
            Ok(())
        }
    }
    impl Decode for SelectTrade {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SelectTrade { item: r.varint()? })
        }
    }
    packet!(
        SelectTrade,
        Play,
        Serverbound,
        play::serverbound::SELECT_TRADE
    );

    /// `player_command` (sprinting, etc.)
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PlayerCommand {
        pub entity_id: i32,
        pub action: i32,
        pub data: i32,
    }
    impl Encode for PlayerCommand {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_varint(self.action);
            out.put_varint(self.data);
            Ok(())
        }
    }
    impl Decode for PlayerCommand {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(PlayerCommand {
                entity_id: r.varint()?,
                action: r.varint()?,
                data: r.varint()?,
            })
        }
    }
    packet!(
        PlayerCommand,
        Play,
        Serverbound,
        play::serverbound::PLAYER_COMMAND
    );

    /// Serverbound player abilities; bit 1 requests flying.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PlayerAbilities {
        pub flying: bool,
    }
    impl Encode for PlayerAbilities {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_u8(if self.flying { 2 } else { 0 });
            Ok(())
        }
    }
    impl Decode for PlayerAbilities {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(Self {
                flying: r.u8()? & 2 != 0,
            })
        }
    }
    packet!(
        PlayerAbilities,
        Play,
        Serverbound,
        play::serverbound::PLAYER_ABILITIES
    );

    /// `player_input`: movement key bitfield (bit 5 = shift/sneak, bit 6 = sprint).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct PlayerInput {
        pub flags: u8,
    }
    impl PlayerInput {
        pub const FORWARD: u8 = 1;
        pub const BACKWARD: u8 = 2;
        pub const LEFT: u8 = 4;
        pub const RIGHT: u8 = 8;
        pub const JUMP: u8 = 16;
        pub const SHIFT: u8 = 32;
        pub const SPRINT: u8 = 64;

        pub fn shift(self) -> bool {
            self.flags & Self::SHIFT != 0
        }
    }
    impl Encode for PlayerInput {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_u8(self.flags);
            Ok(())
        }
    }
    impl Decode for PlayerInput {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(PlayerInput { flags: r.u8()? })
        }
    }
    packet!(
        PlayerInput,
        Play,
        Serverbound,
        play::serverbound::PLAYER_INPUT
    );

    /// `custom_click_action`: a dialog button or a `custom` click event reporting its identifier and an
    /// optional NBT payload.
    #[derive(Debug, Clone, PartialEq)]
    pub struct CustomClickAction {
        pub id: Identifier,
        pub payload: Option<composter_nbt::Tag>,
    }
    impl Encode for CustomClickAction {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.id.encode(out)?;
            out.put_bool(self.payload.is_some());
            if let Some(tag) = &self.payload {
                out.put_nbt(tag)?;
            }
            Ok(())
        }
    }
    impl Decode for CustomClickAction {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(CustomClickAction {
                id: Identifier::decode(r)?,
                payload: if r.bool()? { Some(r.nbt()?) } else { None },
            })
        }
    }
    packet!(
        CustomClickAction,
        Play,
        Serverbound,
        play::serverbound::CUSTOM_CLICK_ACTION
    );

    /// `move_vehicle` (serverbound): the ridden vehicle's client-side position.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct MoveVehicle {
        pub x: f64,
        pub y: f64,
        pub z: f64,
        pub yaw: f32,
        pub pitch: f32,
        pub on_ground: bool,
    }
    impl Encode for MoveVehicle {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_f64(self.x);
            out.put_f64(self.y);
            out.put_f64(self.z);
            out.put_f32(self.yaw);
            out.put_f32(self.pitch);
            out.put_bool(self.on_ground);
            Ok(())
        }
    }
    impl Decode for MoveVehicle {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(MoveVehicle {
                x: r.f64()?,
                y: r.f64()?,
                z: r.f64()?,
                yaw: r.f32()?,
                pitch: r.f32()?,
                on_ground: r.bool()?,
            })
        }
    }
    packet!(
        MoveVehicle,
        Play,
        Serverbound,
        play::serverbound::MOVE_VEHICLE
    );

    /// `paddle_boat`: which paddles the rider moves.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PaddleBoat {
        pub left: bool,
        pub right: bool,
    }
    impl Encode for PaddleBoat {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_bool(self.left);
            out.put_bool(self.right);
            Ok(())
        }
    }
    impl Decode for PaddleBoat {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(PaddleBoat {
                left: r.bool()?,
                right: r.bool()?,
            })
        }
    }
    packet!(
        PaddleBoat,
        Play,
        Serverbound,
        play::serverbound::PADDLE_BOAT
    );

    /// `use_item`: use held item without a block target.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct UseItem {
        pub hand: i32,
        pub sequence: i32,
        pub yaw: f32,
        pub pitch: f32,
    }
    impl Encode for UseItem {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.hand);
            out.put_varint(self.sequence);
            out.put_f32(self.yaw);
            out.put_f32(self.pitch);
            Ok(())
        }
    }
    impl Decode for UseItem {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(UseItem {
                hand: r.varint()?,
                sequence: r.varint()?,
                yaw: r.f32()?,
                pitch: r.f32()?,
            })
        }
    }
    packet!(UseItem, Play, Serverbound, play::serverbound::USE_ITEM);
    /// `chat_ack`: the client acknowledges `offset` signed messages it received.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ChatAck {
        pub offset: i32,
    }
    impl Encode for ChatAck {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.offset);
            Ok(())
        }
    }
    impl Decode for ChatAck {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ChatAck {
                offset: r.varint()?,
            })
        }
    }
    packet!(ChatAck, Play, Serverbound, play::serverbound::CHAT_ACK);

    /// `chat_session_update`: the public key a client signs its chat with.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ChatSessionUpdate {
        pub session_id: Uuid,
        /// `Instant` as epoch milliseconds.
        pub expires_at: i64,
        /// The X.509 encoded RSA public key.
        pub key: Vec<u8>,
        pub key_signature: Vec<u8>,
    }
    impl ChatSessionUpdate {
        pub const MAX_KEY: usize = 512;
        pub const MAX_KEY_SIGNATURE: usize = 4096;
    }
    impl Encode for ChatSessionUpdate {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_uuid(&self.session_id);
            out.put_i64(self.expires_at);
            out.put_byte_array(&self.key, Self::MAX_KEY)?;
            out.put_byte_array(&self.key_signature, Self::MAX_KEY_SIGNATURE)
        }
    }
    impl Decode for ChatSessionUpdate {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ChatSessionUpdate {
                session_id: r.uuid()?,
                expires_at: r.i64()?,
                key: r.byte_array(Self::MAX_KEY)?,
                key_signature: r.byte_array(Self::MAX_KEY_SIGNATURE)?,
            })
        }
    }
    packet!(
        ChatSessionUpdate,
        Play,
        Serverbound,
        play::serverbound::CHAT_SESSION_UPDATE
    );

    /// `change_difficulty`: the difficulty button of the options screen (0 to 3).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ChangeDifficulty {
        pub difficulty: i32,
    }
    impl Encode for ChangeDifficulty {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.difficulty);
            Ok(())
        }
    }
    impl Decode for ChangeDifficulty {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(ChangeDifficulty {
                difficulty: r.varint()?,
            })
        }
    }
    packet!(
        ChangeDifficulty,
        Play,
        Serverbound,
        play::serverbound::CHANGE_DIFFICULTY
    );

    /// `lock_difficulty`: the lock button of the options screen.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct LockDifficulty {
        pub locked: bool,
    }
    impl Encode for LockDifficulty {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_bool(self.locked);
            Ok(())
        }
    }
    impl Decode for LockDifficulty {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(LockDifficulty { locked: r.bool()? })
        }
    }
    packet!(
        LockDifficulty,
        Play,
        Serverbound,
        play::serverbound::LOCK_DIFFICULTY
    );

    /// `set_command_minecart`: the edit screen of a command block minecart.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetCommandMinecart {
        pub entity_id: i32,
        pub command: String,
        pub track_output: bool,
    }
    impl Encode for SetCommandMinecart {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id);
            out.put_string(&self.command, 32767)?;
            out.put_bool(self.track_output);
            Ok(())
        }
    }
    impl Decode for SetCommandMinecart {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetCommandMinecart {
                entity_id: r.varint()?,
                command: r.string(32767)?,
                track_output: r.bool()?,
            })
        }
    }
    packet!(
        SetCommandMinecart,
        Play,
        Serverbound,
        play::serverbound::SET_COMMAND_MINECART
    );

    /// `block_entity_tag_query`: the F3+I copy of a block entity's data.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct BlockEntityTagQuery {
        pub transaction_id: i32,
        pub pos: BlockPos,
    }
    impl Encode for BlockEntityTagQuery {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.transaction_id);
            self.pos.encode(out)
        }
    }
    impl Decode for BlockEntityTagQuery {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(BlockEntityTagQuery {
                transaction_id: r.varint()?,
                pos: BlockPos::decode(r)?,
            })
        }
    }
    packet!(
        BlockEntityTagQuery,
        Play,
        Serverbound,
        play::serverbound::BLOCK_ENTITY_TAG_QUERY
    );

    /// `entity_tag_query`: the F3+I copy of an entity's data.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct EntityTagQuery {
        pub transaction_id: i32,
        pub entity_id: i32,
    }
    impl Encode for EntityTagQuery {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.transaction_id);
            out.put_varint(self.entity_id);
            Ok(())
        }
    }
    impl Decode for EntityTagQuery {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(EntityTagQuery {
                transaction_id: r.varint()?,
                entity_id: r.varint()?,
            })
        }
    }
    packet!(
        EntityTagQuery,
        Play,
        Serverbound,
        play::serverbound::ENTITY_TAG_QUERY
    );

    /// `spectator_action`: a spectator picks an entity to spectate (`Some`) or leaves the one
    /// it spectates (`None`). On the wire `OPTIONAL_VAR_INT` is `0` for empty and `id + 1`
    /// otherwise.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SpectatorAction {
        pub entity_id: Option<i32>,
    }
    impl Encode for SpectatorAction {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.entity_id.map_or(0, |id| id.wrapping_add(1)));
            Ok(())
        }
    }
    impl Decode for SpectatorAction {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let raw = r.varint()?;
            Ok(SpectatorAction {
                entity_id: (raw != 0).then(|| raw.wrapping_sub(1)),
            })
        }
    }
    packet!(
        SpectatorAction,
        Play,
        Serverbound,
        play::serverbound::SPECTATOR_ACTION
    );

    /// `bundle_item_selected`: the client picked an entry (`-1` for none) of the bundle in
    /// the container slot `slot_id`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct BundleItemSelected {
        pub slot_id: i32,
        pub selected_item_index: i32,
    }
    impl Encode for BundleItemSelected {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            out.put_varint(self.slot_id);
            out.put_varint(self.selected_item_index);
            Ok(())
        }
    }
    impl Decode for BundleItemSelected {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let slot_id = r.varint()?;
            let selected_item_index = r.varint()?;
            if selected_item_index < -1 {
                return Err(DecodeError::Invalid("bundle selected item index"));
            }
            Ok(BundleItemSelected {
                slot_id,
                selected_item_index,
            })
        }
    }
    packet!(
        BundleItemSelected,
        Play,
        Serverbound,
        play::serverbound::BUNDLE_ITEM_SELECTED
    );

    /// `StructureBlockEntity.UpdateType` ordinals.
    pub mod structure_update {
        pub const UPDATE_DATA: i32 = 0;
        pub const SAVE_AREA: i32 = 1;
        pub const LOAD_AREA: i32 = 2;
        pub const SCAN_AREA: i32 = 3;
    }

    /// `set_structure_block` (`ServerboundSetStructureBlockPacket`). Offsets and sizes are
    /// clamped like vanilla does when reading (offset -48..=48, size 0..=48, integrity 0..=1).
    #[derive(Debug, Clone, PartialEq)]
    pub struct SetStructureBlock {
        pub pos: BlockPos,
        /// A [`structure_update`] ordinal.
        pub update_type: i32,
        /// `StructureMode` ordinal: 0 save, 1 load, 2 corner, 3 data.
        pub mode: i32,
        pub name: String,
        pub offset: [i8; 3],
        pub size: [i8; 3],
        /// `Mirror` ordinal: 0 none, 1 left_right, 2 front_back.
        pub mirror: i32,
        /// `Rotation` ordinal: 0 none, 1 clockwise_90, 2 clockwise_180, 3 counterclockwise_90.
        pub rotation: i32,
        pub data: String,
        pub integrity: f32,
        pub seed: i64,
        pub ignore_entities: bool,
        pub show_air: bool,
        pub show_bounding_box: bool,
        pub strict: bool,
    }
    impl Encode for SetStructureBlock {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.pos.encode(out)?;
            out.put_varint(self.update_type);
            out.put_varint(self.mode);
            out.put_string(&self.name, MAX_STRING)?;
            for v in self.offset.iter().chain(self.size.iter()) {
                out.put_u8(*v as u8);
            }
            out.put_varint(self.mirror);
            out.put_varint(self.rotation);
            out.put_string(&self.data, 128)?;
            out.put_f32(self.integrity);
            out.put_varlong(self.seed);
            out.put_u8(
                u8::from(self.ignore_entities)
                    | u8::from(self.show_air) << 1
                    | u8::from(self.show_bounding_box) << 2
                    | u8::from(self.strict) << 3,
            );
            Ok(())
        }
    }
    impl Decode for SetStructureBlock {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            let pos = BlockPos::decode(r)?;
            let update_type = r.varint()?;
            let mode = r.varint()?;
            if !(0..=3).contains(&update_type) || !(0..=3).contains(&mode) {
                return Err(DecodeError::Invalid("structure block enum"));
            }
            let name = r.string(MAX_STRING)?;
            let offset = [
                r.i8()?.clamp(-48, 48),
                r.i8()?.clamp(-48, 48),
                r.i8()?.clamp(-48, 48),
            ];
            let size = [
                r.i8()?.clamp(0, 48),
                r.i8()?.clamp(0, 48),
                r.i8()?.clamp(0, 48),
            ];
            let mirror = r.varint()?;
            if !(0..=2).contains(&mirror) {
                return Err(DecodeError::Invalid("mirror"));
            }
            // `ByIdMap.continuous(.., WRAP)`.
            let rotation = r.varint()?.rem_euclid(4);
            let data = r.string(128)?;
            let integrity = r.f32()?;
            // `Mth.clamp(NaN, 0, 1)` is NaN in Java; keep it finite for the core.
            let integrity = if integrity.is_nan() {
                0.0
            } else {
                integrity.clamp(0.0, 1.0)
            };
            let seed = r.varlong()?;
            let flags = r.u8()?;
            Ok(SetStructureBlock {
                pos,
                update_type,
                mode,
                name,
                offset,
                size,
                mirror,
                rotation,
                data,
                integrity,
                seed,
                ignore_entities: flags & 1 != 0,
                show_air: flags & 2 != 0,
                show_bounding_box: flags & 4 != 0,
                strict: flags & 8 != 0,
            })
        }
    }
    packet!(
        SetStructureBlock,
        Play,
        Serverbound,
        play::serverbound::SET_STRUCTURE_BLOCK
    );

    /// `set_jigsaw_block` (`ServerboundSetJigsawBlockPacket`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct SetJigsawBlock {
        pub pos: BlockPos,
        pub name: Identifier,
        pub target: Identifier,
        pub pool: Identifier,
        pub final_state: String,
        /// `rollable` or `aligned`; anything else decodes as `aligned` like vanilla.
        pub joint: String,
        pub selection_priority: i32,
        pub placement_priority: i32,
    }
    impl Encode for SetJigsawBlock {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.pos.encode(out)?;
            self.name.encode(out)?;
            self.target.encode(out)?;
            self.pool.encode(out)?;
            out.put_string(&self.final_state, MAX_STRING)?;
            out.put_string(&self.joint, MAX_STRING)?;
            out.put_varint(self.selection_priority);
            out.put_varint(self.placement_priority);
            Ok(())
        }
    }
    impl Decode for SetJigsawBlock {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(SetJigsawBlock {
                pos: BlockPos::decode(r)?,
                name: Identifier::decode(r)?,
                target: Identifier::decode(r)?,
                pool: Identifier::decode(r)?,
                final_state: r.string(MAX_STRING)?,
                joint: r.string(MAX_STRING)?,
                selection_priority: r.varint()?,
                placement_priority: r.varint()?,
            })
        }
    }
    packet!(
        SetJigsawBlock,
        Play,
        Serverbound,
        play::serverbound::SET_JIGSAW_BLOCK
    );

    /// `jigsaw_generate` (`ServerboundJigsawGeneratePacket`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct JigsawGenerate {
        pub pos: BlockPos,
        pub levels: i32,
        pub keep_jigsaws: bool,
    }
    impl Encode for JigsawGenerate {
        fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
            self.pos.encode(out)?;
            out.put_varint(self.levels);
            out.put_bool(self.keep_jigsaws);
            Ok(())
        }
    }
    impl Decode for JigsawGenerate {
        fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
            Ok(JigsawGenerate {
                pos: BlockPos::decode(r)?,
                levels: r.varint()?,
                keep_jigsaws: r.bool()?,
            })
        }
    }
    packet!(
        JigsawGenerate,
        Play,
        Serverbound,
        play::serverbound::JIGSAW_GENERATE
    );

}

#[cfg(test)]
mod tests;
