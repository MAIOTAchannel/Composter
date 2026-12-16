//! Player and entity packets: movement, input, spawning, metadata, abilities, the player list.

use super::PacketBody;
use super::inventory::ItemStackRequestEntry;
use super::items::ItemInstance;
use crate::codec::{BlockPos, Reader, Vec2, Vec3, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;
use composter_nbt::Compound;
use uuid::Uuid;

const MAX_ENTITIES_PER_PACKET: usize = 4096;
/// Most inventory actions or legacy slot lists accepted in one item interaction.
const MAX_ITEM_ACTIONS: usize = 64;
/// Most metadata entries one packet may carry (vanilla has a few dozen keys).
const MAX_METADATA_ENTRIES: usize = 256;
const MAX_ENTITY_LINKS: usize = 256;
/// Most block actions accepted in one `PlayerAuthInput` (a client sends a handful per tick).
pub const MAX_BLOCK_ACTIONS: usize = 64;

// ---------------------------------------------------------------------------------------------
// PlayerAuthInput
// ---------------------------------------------------------------------------------------------

/// Input flag ids carried in `PlayerAuthInput`. The wire form is a *list of ids*, not a bitset.
pub mod input_flag {
    pub const ASCEND: i32 = 0;
    pub const DESCEND: i32 = 1;
    pub const JUMP_DOWN: i32 = 3;
    pub const SPRINT_DOWN: i32 = 4;
    pub const JUMPING: i32 = 6;
    pub const SNEAKING: i32 = 8;
    pub const SNEAK_DOWN: i32 = 9;
    pub const UP: i32 = 10;
    pub const DOWN: i32 = 11;
    pub const LEFT: i32 = 12;
    pub const RIGHT: i32 = 13;
    pub const UP_LEFT: i32 = 14;
    pub const UP_RIGHT: i32 = 15;
    pub const SPRINTING: i32 = 20;
    pub const START_SPRINTING: i32 = 25;
    pub const STOP_SPRINTING: i32 = 26;
    pub const START_SNEAKING: i32 = 27;
    pub const STOP_SNEAKING: i32 = 28;
    pub const START_SWIMMING: i32 = 29;
    pub const STOP_SWIMMING: i32 = 30;
    pub const START_JUMPING: i32 = 31;
    pub const START_GLIDING: i32 = 32;
    pub const STOP_GLIDING: i32 = 33;
    pub const PERFORM_ITEM_INTERACTION: i32 = 34;
    pub const PERFORM_BLOCK_ACTIONS: i32 = 35;
    pub const PERFORM_ITEM_STACK_REQUEST: i32 = 36;
    /// The client has applied a server teleport (answer to `MovePlayer` mode Teleport).
    pub const HANDLED_TELEPORT: i32 = 37;
    pub const EMOTING: i32 = 38;
    pub const MISSED_SWING: i32 = 39;
    pub const START_CRAWLING: i32 = 40;
    pub const STOP_CRAWLING: i32 = 41;
    pub const START_FLYING: i32 = 42;
    pub const STOP_FLYING: i32 = 43;
    pub const CLIENT_ACK_SERVER_DATA: i32 = 44;
    /// 2259: the offhand key (`SwapOffhand`; named `InternalUpdate` and never sent in 2225).
    pub const SWAP_OFFHAND: i32 = 65;
    pub const PADDLING_LEFT: i32 = 46;
    pub const PADDLING_RIGHT: i32 = 47;
    pub const DOWN_LEFT: i32 = 51;
    pub const DOWN_RIGHT: i32 = 52;
    pub const HORIZONTAL_COLLISION: i32 = 49;
    /// The client collided along Y this tick (standing on a block, or a ceiling hit).
    pub const VERTICAL_COLLISION: i32 = 50;
    /// Number of flags this crate knows (2225). A list longer than this is rejected.
    pub const COUNT: usize = 69;
}

/// The set of input flags of one tick.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputFlags(Vec<i32>);

impl InputFlags {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with(mut self, flag: i32) -> Self {
        self.insert(flag);
        self
    }
    pub fn insert(&mut self, flag: i32) {
        if !self.0.contains(&flag) {
            self.0.push(flag);
        }
    }
    pub fn contains(&self, flag: i32) -> bool {
        self.0.contains(&flag)
    }
    pub fn iter(&self) -> impl Iterator<Item = i32> + '_ {
        self.0.iter().copied()
    }
}

/// `PlayerBlockAction.action` values (the `PlayerAction` enum).
pub mod player_action {
    pub const START_BREAK: i32 = 0;
    pub const ABORT_BREAK: i32 = 1;
    pub const STOP_BREAK: i32 = 2;
    /// The player asked to get out of the bed (`PlayerActionType.STOP_SLEEPING`).
    pub const STOP_SLEEPING: i32 = 6;
    pub const RESPAWN: i32 = 7;
    /// `StartGliding` / `StopGliding` (elytra).
    pub const START_GLIDING: i32 = 15;
    pub const STOP_GLIDING: i32 = 16;
    /// 2259 `SwapOffhand` (2225 `InternalUpdate`, never sent by clients).
    pub const SWAP_OFFHAND: i32 = 38;
    /// The client has finished changing dimension (`PlayerActionType.DIMENSION_CHANGE_DONE`).
    pub const DIMENSION_CHANGE_DONE: i32 = 14;
    pub const CREATIVE_PLAYER_DESTROY_BLOCK: i32 = 13;
    /// Legacy "crack break"; superseded by `CONTINUE_DESTROY_BLOCK`.
    pub const CRACK_BREAK: i32 = 18;
    pub const PREDICT_DESTROY_BLOCK: i32 = 26;
    pub const CONTINUE_DESTROY_BLOCK: i32 = 27;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerBlockAction {
    pub action: i32,
    pub position: BlockPos,
    pub face: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacySetItemSlot {
    pub container_id: u8,
    pub slots: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryAction {
    pub source_type: u32,
    pub window_id: Option<i8>,
    pub source_flags: Option<u32>,
    pub slot: u32,
    pub old_item: ItemInstance,
    pub new_item: ItemInstance,
}

/// "I used/placed with an item": the `ItemInteractionData` of `PlayerAuthInput`.
#[derive(Debug, Clone, PartialEq)]
pub struct UseItemTransactionData {
    pub legacy_request_id: i32,
    pub legacy_set_item_slots: Option<Vec<LegacySetItemSlot>>,
    pub actions: Vec<InventoryAction>,
    /// 0 click block, 1 click air, 2 break block.
    pub action_type: i32,
    pub trigger_type: u8,
    pub block_position: BlockPos,
    pub block_face: u8,
    pub hotbar_slot: i32,
    pub hand: u8,
    pub held_item: ItemInstance,
    pub position: Vec3,
    pub clicked_position: Vec3,
    pub block_runtime_id: u32,
    pub client_prediction: u8,
    pub client_cooldown_state: u8,
}

impl InventoryAction {
    pub(crate) fn encode(&self, w: &mut Writer) {
        w.var_u32(self.source_type);
        w.optional(&self.window_id, |w, v| w.i8(*v));
        w.optional(&self.source_flags, |w, v| w.var_u32(*v));
        w.var_u32(self.slot);
        self.old_item.encode(w);
        self.new_item.encode(w);
    }

    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            source_type: r.var_u32()?,
            window_id: r.optional(|r| r.i8())?,
            source_flags: r.optional(|r| r.var_u32())?,
            slot: r.var_u32()?,
            old_item: ItemInstance::decode(r)?,
            new_item: ItemInstance::decode(r)?,
        })
    }
}

impl UseItemTransactionData {
    fn encode(&self, w: &mut Writer) {
        w.var_i32(self.legacy_request_id);
        w.optional(&self.legacy_set_item_slots, |w, slots| {
            w.array_with(slots, |w, s| {
                w.u8(s.container_id);
                w.byte_slice(&s.slots);
            })
        });
        w.array_with(&self.actions, |w, a| a.encode(w));
        self.encode_data(w);
    }

    /// The fields that follow the legacy request and the actions. `InventoryTransaction` carries
    /// the same fields behind its own header.
    pub(crate) fn encode_data(&self, w: &mut Writer) {
        w.var_i32(self.action_type);
        w.u8(self.trigger_type);
        w.block_pos(self.block_position);
        w.u8(self.block_face);
        w.var_i32(self.hotbar_slot);
        w.u8(self.hand);
        self.held_item.encode(w);
        w.vec3(self.position);
        w.vec3(self.clicked_position);
        w.var_u32(self.block_runtime_id);
        w.u8(self.client_prediction);
        w.u8(self.client_cooldown_state);
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let legacy_request_id = r.var_i32()?;
        let legacy_set_item_slots = r.optional(|r| {
            r.array_with_max(2, MAX_ITEM_ACTIONS, "legacy item slots", |r| {
                Ok(LegacySetItemSlot {
                    container_id: r.u8()?,
                    slots: r.byte_slice_max(MAX_ITEM_ACTIONS)?.to_vec(),
                })
            })
        })?;
        let n = r.count(6)?;
        if n > MAX_ITEM_ACTIONS {
            return Err(ProtocolError::TooLarge {
                what: "item interaction actions",
                len: n,
                max: MAX_ITEM_ACTIONS,
            });
        }
        let mut actions = crate::codec::vec_for_count(n);
        for _ in 0..n {
            actions.push(InventoryAction::decode(r)?);
        }
        Ok(Self {
            legacy_request_id,
            legacy_set_item_slots,
            actions,
            ..Self::decode_data(r)?
        })
    }

    pub(crate) fn decode_data(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            legacy_request_id: 0,
            legacy_set_item_slots: None,
            actions: Vec::new(),
            action_type: r.var_i32()?,
            trigger_type: r.u8()?,
            block_position: r.block_pos()?,
            block_face: r.u8()?,
            hotbar_slot: r.var_i32()?,
            hand: r.u8()?,
            held_item: ItemInstance::decode(r)?,
            position: r.vec3()?,
            clicked_position: r.vec3()?,
            block_runtime_id: r.var_u32()?,
            client_prediction: r.u8()?,
            client_cooldown_state: r.u8()?,
        })
    }
}

/// The client's per-tick input. With server-authoritative movement the server reads `position`
/// (the **eye** position: feet + 1.62 for a standing player) and `delta` from here.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlayerAuthInput {
    pub pitch: f32,
    pub yaw: f32,
    pub position: Vec3,
    pub move_vector: Vec2,
    pub head_yaw: f32,
    pub input_flags: InputFlags,
    pub input_mode: u32,
    pub play_mode: u32,
    pub interaction_model: i32,
    pub interact_pitch: f32,
    pub interact_yaw: f32,
    pub tick: u64,
    pub delta: Vec3,
    pub item_interaction: Option<UseItemTransactionData>,
    /// An inventory request made while mining (`MineBlock`) or in the same tick as other input.
    /// When it uses an action this crate cannot parse (`unsupported`), nothing after it could be
    /// read and the fields below hold their defaults.
    pub item_stack_request: Option<ItemStackRequestEntry>,
    pub block_actions: Option<Vec<PlayerBlockAction>>,
    pub vehicle_rotation: Option<Vec2>,
    pub client_predicted_vehicle: Option<i64>,
    pub analogue_move_vector: Vec2,
    pub camera_orientation: Vec3,
    pub raw_move_vector: Vec2,
}

impl PacketBody for PlayerAuthInput {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.f32(self.pitch);
        w.f32(self.yaw);
        w.vec3(self.position);
        w.vec2(self.move_vector);
        w.f32(self.head_yaw);
        w.array_with(&self.input_flags.0, |w, f| w.var_i32(*f));
        w.var_u32(self.input_mode);
        w.var_u32(self.play_mode);
        w.var_i32(self.interaction_model);
        w.f32(self.interact_pitch);
        w.f32(self.interact_yaw);
        w.var_u64(self.tick);
        w.vec3(self.delta);
        w.optional(&self.item_interaction, |w, d| d.encode(w));
        if let Some(request) = &self.item_stack_request {
            w.bool(true);
            request.encode(w)?;
        } else {
            w.bool(false);
        }
        w.optional(&self.block_actions, |w, actions| {
            w.array_with(actions, |w, a| {
                w.var_i32(a.action);
                w.block_pos(a.position);
                w.var_i32(a.face);
            })
        });
        w.optional(&self.vehicle_rotation, |w, v| w.vec2(*v));
        w.optional(&self.client_predicted_vehicle, |w, v| w.var_i64(*v));
        w.vec2(self.analogue_move_vector);
        w.vec3(self.camera_orientation);
        w.vec2(self.raw_move_vector);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let mut p = PlayerAuthInput {
            pitch: r.f32()?,
            yaw: r.f32()?,
            position: r.vec3()?,
            move_vector: r.vec2()?,
            head_yaw: r.f32()?,
            ..Self::default()
        };
        let n = r.count(1)?;
        if n > input_flag::COUNT {
            return Err(ProtocolError::TooLarge {
                what: "input flags",
                len: n,
                max: input_flag::COUNT,
            });
        }
        for _ in 0..n {
            p.input_flags.insert(r.var_i32()?);
        }
        p.input_mode = r.var_u32()?;
        p.play_mode = r.var_u32()?;
        p.interaction_model = r.var_i32()?;
        p.interact_pitch = r.f32()?;
        p.interact_yaw = r.f32()?;
        p.tick = r.var_u64()?;
        p.delta = r.vec3()?;
        p.item_interaction = r.optional(UseItemTransactionData::decode)?;
        if r.bool()? {
            let request = ItemStackRequestEntry::decode(r)?;
            let unsupported = request.unsupported;
            p.item_stack_request = Some(request);
            if unsupported {
                r.rest();
                return Ok(p);
            }
        }
        p.block_actions = r.optional(|r| {
            let n = r.count(5)?;
            if n > MAX_BLOCK_ACTIONS {
                return Err(ProtocolError::TooLarge {
                    what: "block actions",
                    len: n,
                    max: MAX_BLOCK_ACTIONS,
                });
            }
            let mut out = crate::codec::vec_for_count(n);
            for _ in 0..n {
                out.push(PlayerBlockAction {
                    action: r.var_i32()?,
                    position: r.block_pos()?,
                    face: r.var_i32()?,
                });
            }
            Ok(out)
        })?;
        p.vehicle_rotation = r.optional(|r| r.vec2())?;
        p.client_predicted_vehicle = r.optional(|r| r.var_i64())?;
        p.analogue_move_vector = r.vec2()?;
        p.camera_orientation = r.vec3()?;
        p.raw_move_vector = r.vec2()?;
        Ok(p)
    }
}

// ---------------------------------------------------------------------------------------------
// Movement
// ---------------------------------------------------------------------------------------------

pub mod move_mode {
    pub const NORMAL: u8 = 0;
    pub const RESET: u8 = 1;
    pub const TELEPORT: u8 = 2;
    pub const ROTATION: u8 = 3;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TeleportData {
    pub cause: i32,
    pub source_entity_type: i32,
}

/// Position update of a player (server to client; clients use `PlayerAuthInput`). `position` is
/// the eye position.
#[derive(Debug, Clone, PartialEq)]
pub struct MovePlayer {
    pub entity_runtime_id: u64,
    pub position: Vec3,
    pub pitch: f32,
    pub yaw: f32,
    pub head_yaw: f32,
    pub mode: u8,
    pub on_ground: bool,
    pub ridden_entity_runtime_id: u64,
    /// Present on the wire as an optional; vanilla sets it for mode [`move_mode::TELEPORT`].
    pub teleport: Option<TeleportData>,
    pub tick: u64,
}

impl PacketBody for MovePlayer {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        w.vec3(self.position);
        w.f32(self.pitch);
        w.f32(self.yaw);
        w.f32(self.head_yaw);
        w.u8(self.mode);
        w.bool(self.on_ground);
        w.var_u64(self.ridden_entity_runtime_id);
        w.optional(&self.teleport, |w, t| {
            w.i32(t.cause);
            w.i32(t.source_entity_type);
        });
        w.var_u64(self.tick);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            position: r.vec3()?,
            pitch: r.f32()?,
            yaw: r.f32()?,
            head_yaw: r.f32()?,
            mode: r.u8()?,
            on_ground: r.bool()?,
            ridden_entity_runtime_id: r.var_u64()?,
            teleport: r.optional(|r| {
                Ok(TeleportData {
                    cause: r.i32()?,
                    source_entity_type: r.i32()?,
                })
            })?,
            tick: r.var_u64()?,
        })
    }
}

/// Rewind order for server-authoritative movement: the client replays from this state.
#[derive(Debug, Clone, PartialEq)]
pub struct CorrectPlayerMovePrediction {
    /// 0 player, 1 vehicle.
    pub prediction_type: u8,
    pub position: Vec3,
    pub delta: Vec3,
    pub rotation: Vec2,
    pub vehicle_angular_velocity: Option<f32>,
    pub on_ground: bool,
    pub tick: u64,
}

impl PacketBody for CorrectPlayerMovePrediction {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.prediction_type);
        w.vec3(self.position);
        w.vec3(self.delta);
        w.vec2(self.rotation);
        w.optional(&self.vehicle_angular_velocity, |w, v| w.f32(*v));
        w.bool(self.on_ground);
        w.var_u64(self.tick);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            prediction_type: r.u8()?,
            position: r.vec3()?,
            delta: r.vec3()?,
            rotation: r.vec2()?,
            vehicle_angular_velocity: r.optional(|r| r.f32())?,
            on_ground: r.bool()?,
            tick: r.var_u64()?,
        })
    }
}

pub mod move_actor_flags {
    pub const ON_GROUND: u8 = 1;
    pub const TELEPORT: u8 = 2;
    pub const FORCE_MOVE: u8 = 4;
}

/// Position of a non-player entity (or a player seen from afar). Angles are quantised to 1/256 turn.
#[derive(Debug, Clone, PartialEq)]
pub struct MoveActorAbsolute {
    pub entity_runtime_id: u64,
    pub flags: u8,
    pub position: Vec3,
    pub pitch: f32,
    pub yaw: f32,
    pub head_yaw: f32,
}

impl PacketBody for MoveActorAbsolute {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        w.u8(self.flags);
        w.vec3(self.position);
        w.byte_angle(self.pitch);
        w.byte_angle(self.yaw);
        w.byte_angle(self.head_yaw);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            flags: r.u8()?,
            position: r.vec3()?,
            pitch: r.byte_angle()?,
            yaw: r.byte_angle()?,
            head_yaw: r.byte_angle()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoveActor {
    pub entity_unique_id: i64,
}

impl PacketBody for RemoveActor {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.entity_unique_id);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_unique_id: r.var_i64()?,
        })
    }
}

pub mod animate_action {
    pub const SWING_ARM: u8 = 1;
    pub const WAKE_UP: u8 = 3;
    pub const CRITICAL_HIT: u8 = 4;
    pub const MAGIC_CRITICAL_HIT: u8 = 5;
}

/// Swing source names accepted on the wire.
pub const SWING_SOURCES: &[&str] = &[
    "none",
    "build",
    "mine",
    "interact",
    "attack",
    "useitem",
    "throwitem",
    "dropitem",
    "event",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Animate {
    pub action: u8,
    pub entity_runtime_id: u64,
    pub data: f32,
    /// One of [`SWING_SOURCES`].
    pub swing_source: Option<String>,
    pub hand: u8,
}

impl Animate {
    pub fn swing_arm(entity_runtime_id: u64) -> Self {
        Self {
            action: animate_action::SWING_ARM,
            entity_runtime_id,
            data: 0.0,
            swing_source: None,
            hand: 0,
        }
    }
}

impl PacketBody for Animate {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.action);
        w.var_u64(self.entity_runtime_id);
        w.f32(self.data);
        w.optional(&self.swing_source, |w, s| w.string(s));
        w.u8(self.hand);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            action: r.u8()?,
            entity_runtime_id: r.var_u64()?,
            data: r.f32()?,
            swing_source: r.optional(|r| r.string_max(32))?,
            hand: r.u8()?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Entity metadata, attributes, abilities
// ---------------------------------------------------------------------------------------------

/// Entity data keys (subset).
pub mod entity_data {
    pub const FLAGS: u32 = 0;
    pub const VARIANT: u32 = 2;
    /// `EntityDataKeyColorIndex` (Byte): a sheep's or shulker's dye colour.
    pub const COLOR_INDEX: u32 = 3;
    /// `EntityDataKeyColorTwoIndex` (Byte): a tropical fish's pattern colour.
    pub const COLOR_TWO_INDEX: u32 = 82;
    /// `EntityDataKeyPeekID` (Int): a shulker's raw peek amount.
    pub const PEEK_ID: u32 = 64;
    /// `EntityDataKeyAttachFace` (Byte): the face a shulker is attached to.
    pub const ATTACH_FACE: u32 = 65;
    pub const NAME: u32 = 4;
    /// `EntityDataKeyAlwaysShowNameTag` (Byte): the name tag is drawn through walls and from afar.
    pub const ALWAYS_SHOW_NAME_TAG: u32 = 81;
    pub const OWNER: u32 = 5;
    /// `EntityDataKeyTarget` (Long): the entity a fishing bobber hangs on (`0` for none).
    pub const TARGET: u32 = 6;
    pub const AIR_SUPPLY: u32 = 7;
    /// 2225/2259 EntityDataKeyEffectColor (Int), EntityDataKeyDataRadius (Float),
    /// EntityDataKeyDataWaiting (Int) and EntityDataKeyDataParticle (Int).
    pub const EFFECT_COLOR: u32 = 8;
    pub const CLOUD_RADIUS: u32 = 61;
    pub const CLOUD_WAITING: u32 = 62;
    pub const CLOUD_PARTICLE: u32 = 63;
    pub const PLAYER_FLAGS: u32 = 26;
    /// `EntityDataKeyBedPosition` (BlockPos): the bed a player lies in.
    pub const BED_POSITION: u32 = 28;
    /// Flags 64 and up (`FLAGS_EXTENDED`): bit n of this value is flag 64 + n.
    pub const FLAGS_EXTENDED: u32 = 92;
    /// `EntityDataKeyValue` (Int): the points of an experience orb.
    pub const VALUE: u32 = 15;
    pub const SCALE: u32 = 38;
    pub const AIR_SUPPLY_MAX: u32 = 42;
    /// `EntityDataKeyMarkVariant` (Int): a villager's biome skin (plains 0 .. taiga 6).
    pub const MARK_VARIANT: u32 = 43;
    /// `EntityDataKeyTradeTier` (Int): a villager's level minus one.
    pub const TRADE_TIER: u32 = 101;
    // Mojang developer_notes/us1477587, ActorDataIDs added in protocol 924.
    // These Int values are the same viewer-local tuple carried in #339.
    pub const ASSIST_PRESET_ID: u32 = 136;
    pub const ASSIST_CATEGORY_ID: u32 = 137;
    pub const ASSIST_ACTOR_ID: u32 = 138;
    /// `EntityDataKeyMaxTradeTier` (Int): the highest tier (4: master).
    pub const MAX_TRADE_TIER: u32 = 102;
    /// `EntityDataKeyTradeExperience` (Int): a villager's trade experience.
    pub const TRADE_EXPERIENCE: u32 = 103;
    pub const WIDTH: u32 = 53;
    pub const HEIGHT: u32 = 54;
    /// `EntityDataKeyFuseTime` (Int): remaining fuse of a primed TNT.
    pub const FUSE_TIME: u32 = 55;
    /// `EntityDataKeySwellDirection` (Int): a creeper's swell direction.
    pub const SWELL_DIRECTION: u32 = 21;
    /// `EntityDataKeyBlockTarget` (BlockPos): where an end crystal's beam points.
    pub const BLOCK_TARGET: u32 = 47;
    /// EntityDataKeyLeashHolder (Long): the actor holding the lead.
    pub const LEASH_HOLDER: u32 = 37;
    /// EntityDataKeyPoseIndex (Int): the preset pose of an armor stand (ARMOR_STAND_POSE_INDEX).
    pub const POSE_INDEX: u32 = 79;
    /// EntityDataKeyStrength / StrengthMax: Int, three storage slots per llama strength.
    pub const STRENGTH: u32 = 74;
    pub const STRENGTH_MAX: u32 = 75;
    /// EntityDataKeyFreezingEffectStrength (Float, `0.0..=1.0`): the powder snow freeze overlay and shivering.
    pub const FREEZING_EFFECT_STRENGTH: u32 = 120;
    /// `wither_invulnerable_ticks` (Int): the charge-up of a wither.
    pub const WITHER_INVULNERABLE_TICKS: u32 = 48;
    /// `wither_target_1..3` (Long): the entities the three heads look at (0 for none).
    pub const WITHER_TARGET_1: u32 = 49;
    pub const WITHER_TARGET_2: u32 = 50;
    pub const WITHER_TARGET_3: u32 = 51;
    /// EntityDataKeyGoatHornCount (Int): the horns a goat still has.
    pub const GOAT_HORN_COUNT: u32 = 122;
}

/// Bit indexes into the `FLAGS` data (key 0 holds bits 0..63).
pub mod entity_flag {
    pub const ON_FIRE: u32 = 0;
    pub const SNEAKING: u32 = 1;
    /// Lying in a bed (`EntityFlag.SLEEPING`).
    pub const SLEEPING: u32 = 2;
    pub const SPRINTING: u32 = 3;
    pub const POWERED: u32 = 9;
    pub const IGNITED: u32 = 10;
    /// End crystal: draw the bedrock base (`ActorFlags::ShowBottom`).
    pub const SHOW_BOTTOM: u32 = 38;
    pub const CHARGED: u32 = 27;
    /// Using an item (drawing a bow, charging a crossbow, raising a shield).
    pub const USING_ITEM: u32 = 4;
    pub const INVISIBLE: u32 = 5;
    pub const BABY: u32 = 11;
    pub const WALL_CLIMBING: u32 = 18;
    /// `EntityDataFlagShowName`: the name tag is shown (when looked at).
    pub const CAN_SHOW_NAME: u32 = 14;
    pub const ALWAYS_SHOW_NAME: u32 = 15;
    pub const NO_AI: u32 = 16;
    pub const GLIDING: u32 = 32;
    /// A riptide spin attack in progress (`ActorFlags::DAMAGENEARBYMOBS`).
    pub const DAMAGE_NEARBY_MOBS: u32 = 56;
    pub const BREATHING: u32 = 35;
    pub const HAS_COLLISION: u32 = 48;
    pub const HAS_GRAVITY: u32 = 49;
    pub const SWIMMING: u32 = 57;
    /// Raised shield (flag 72 in `FLAGS_EXTENDED`; `CAN_DASH` at 46 moved it up from 71).
    pub const BLOCKING: u32 = 72;
    pub const CRAWLING: u32 = 114;
    pub const RESTING: u32 = 23;
    pub const SITTING: u32 = 24;
    pub const TAMED: u32 = 28;
    pub const LEASHED: u32 = 30;
    /// A sheared sheep, bogged or snow golem (ActorFlags::SHEARED).
    pub const SHEARED: u32 = 31;
    /// Allay dancing near a jukebox (EntityDataFlagDancing).
    pub const DANCING: u32 = 51;
    /// A goat charging at its target (EntityDataFlagRamAttack).
    pub const RAM_ATTACK: u32 = 97;
    /// Warden: roaring, emerging, sniffing, digging and the sonic boom charge
    /// (`ActorFlags::ROARING`, `EMERGING`, `SNIFFING`, `DIGGING`, `SONIC_BOOM`).
    pub const ROARING: u32 = 84;
    pub const EMERGING: u32 = 104;
    pub const SNIFFING: u32 = 105;
    pub const DIGGING: u32 = 106;
    pub const SONIC_BOOM: u32 = 107;
    /// `ActorFlags` of the wild animals: sitting 24, interested 26, trusting 66, rolling 67
    /// (armadillo), sleeping 76, stalking 91 (a crouching fox), playing dead 98.
    pub const INTERESTED: u32 = 26;
    pub const TRUSTING: u32 = 66;
    pub const ROLLING: u32 = 67;
    pub const SLEEPING_MOB: u32 = 76;
    pub const STALKING: u32 = 91;
    pub const PLAYING_DEAD: u32 = 98;
    /// A saddled mount (`ActorFlags::SADDLED`).
    pub const SADDLED: u32 = 8;
    /// A llama, donkey or mule with a chest (`ActorFlags::CHESTED`, between `BREATHING` 35
    /// and `SHOW_BOTTOM` 38).
    pub const CHESTED: u32 = 36;
    /// Shivering from the cold (`ActorFlags::SHAKING`): a strider outside lava.
    pub const SHAKING: u32 = 40;
    /// The rider steers with WASD (`WASD_CONTROLLED`), may charge a jump (`CAN_POWER_JUMP`) and
    /// may dash (`CAN_DASH`, just under `HAS_COLLISION` 48): a ridden camel.
    pub const WASD_CONTROLLED: u32 = 44;
    pub const CAN_POWER_JUMP: u32 = 45;
    pub const CAN_DASH: u32 = 46;
    /// A camel that dashed lately (`HAS_DASH_COOLDOWN`, right after `SONIC_BOOM` 107).
    pub const HAS_DASH_COOLDOWN: u32 = 108;
    /// The sniffer states (`SCENTING`, `RISING`, `FEELING_HAPPY`, `SEARCHING`), the four flags
    /// that precede `CRAWLING` 114 after `PUSH_TOWARDS_CLOSEST_SPACE` 109.
    pub const SCENTING: u32 = 110;
    pub const RISING: u32 = 111;
    pub const FEELING_HAPPY: u32 = 112;
    pub const SEARCHING: u32 = 113;
}

#[derive(Debug, Clone, PartialEq)]
pub enum MetadataValue {
    Byte(u8),
    Short(i16),
    Int(i32),
    Float(f32),
    String(String),
    Nbt(Compound),
    BlockPos(BlockPos),
    Long(i64),
    Vec3(Vec3),
}

impl MetadataValue {
    fn type_id(&self) -> u32 {
        match self {
            Self::Byte(_) => 0,
            Self::Short(_) => 1,
            Self::Int(_) => 2,
            Self::Float(_) => 3,
            Self::String(_) => 4,
            Self::Nbt(_) => 5,
            Self::BlockPos(_) => 6,
            Self::Long(_) => 7,
            Self::Vec3(_) => 8,
        }
    }
}

/// Entity metadata: key to value, kept sorted by key (the client needs that order).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EntityMetadata(pub Vec<(u32, MetadataValue)>);

impl EntityMetadata {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert or replace.
    pub fn set(&mut self, key: u32, value: MetadataValue) {
        match self.0.binary_search_by_key(&key, |(k, _)| *k) {
            Ok(i) => self.0[i].1 = value,
            Err(i) => self.0.insert(i, (key, value)),
        }
    }

    pub fn get(&self, key: u32) -> Option<&MetadataValue> {
        self.0.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    /// Set or clear one flag bit. Flags 0..63 live in `FLAGS` (key 0), flags 64 and up in
    /// `FLAGS_EXTENDED` (key 92, bit `n - 64`).
    pub fn set_flag(&mut self, bit: u32, on: bool) {
        let key = if bit >= 64 {
            entity_data::FLAGS_EXTENDED
        } else {
            entity_data::FLAGS
        };
        let mut flags = match self.get(key) {
            Some(MetadataValue::Long(v)) => *v,
            _ => 0,
        };
        if on {
            flags |= 1i64 << (bit % 64);
        } else {
            flags &= !(1i64 << (bit % 64));
        }
        self.set(key, MetadataValue::Long(flags));
    }

    pub(crate) fn encode(&self, w: &mut Writer) -> Result<()> {
        let mut sorted: Vec<&(u32, MetadataValue)> = self.0.iter().collect();
        sorted.sort_by_key(|(k, _)| *k);
        w.count(sorted.len());
        for (key, value) in sorted {
            w.var_u32(*key);
            let t = value.type_id();
            w.var_u32(t);
            // Legacy copy of the type id, kept by the format.
            w.u8(t as u8);
            match value {
                MetadataValue::Byte(v) => w.u8(*v),
                MetadataValue::Short(v) => w.i16(*v),
                MetadataValue::Int(v) => w.var_i32(*v),
                MetadataValue::Float(v) => w.f32(*v),
                MetadataValue::String(v) => w.string(v),
                MetadataValue::Nbt(v) => w.nbt_compound(v)?,
                MetadataValue::BlockPos(v) => w.block_pos(*v),
                MetadataValue::Long(v) => w.var_i64(*v),
                MetadataValue::Vec3(v) => w.vec3(*v),
            }
        }
        Ok(())
    }

    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let n = r.count_max(3, MAX_METADATA_ENTRIES, "entity metadata entries")?;
        let mut out = crate::codec::vec_for_count(n);
        for _ in 0..n {
            let key = r.var_u32()?;
            let t = r.var_u32()?;
            let legacy = r.u8()?;
            if t != u32::from(legacy) {
                return Err(ProtocolError::InvalidValue {
                    what: "entity metadata type",
                    value: i64::from(legacy),
                });
            }
            let value = match t {
                0 => MetadataValue::Byte(r.u8()?),
                1 => MetadataValue::Short(r.i16()?),
                2 => MetadataValue::Int(r.var_i32()?),
                3 => MetadataValue::Float(r.f32()?),
                4 => MetadataValue::String(r.string()?),
                5 => MetadataValue::Nbt(r.nbt_compound()?),
                6 => MetadataValue::BlockPos(r.block_pos()?),
                7 => MetadataValue::Long(r.var_i64()?),
                8 => MetadataValue::Vec3(r.vec3()?),
                other => {
                    return Err(ProtocolError::InvalidValue {
                        what: "entity metadata type",
                        value: i64::from(other),
                    });
                }
            };
            out.push((key, value));
        }
        Ok(Self(out))
    }
}

/// Synced entity properties (data-driven, rarely used by a vanilla-like server).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EntityProperties {
    pub ints: Vec<(u32, i32)>,
    pub floats: Vec<(u32, f32)>,
}

impl EntityProperties {
    pub(crate) fn encode(&self, w: &mut Writer) {
        w.array_with(&self.ints, |w, (i, v)| {
            w.var_u32(*i);
            w.var_i32(*v);
        });
        w.array_with(&self.floats, |w, (i, v)| {
            w.var_u32(*i);
            w.f32(*v);
        });
    }
    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            ints: r.array_with_max(2, MAX_METADATA_ENTRIES, "entity property ints", |r| {
                Ok((r.var_u32()?, r.var_i32()?))
            })?,
            floats: r.array_with_max(5, MAX_METADATA_ENTRIES, "entity property floats", |r| {
                Ok((r.var_u32()?, r.f32()?))
            })?,
        })
    }
}

/// Entity data update. Used for sneaking/sprinting/swimming poses of other players.
#[derive(Debug, Clone, PartialEq)]
pub struct SetActorData {
    pub entity_runtime_id: u64,
    pub metadata: EntityMetadata,
    pub properties: EntityProperties,
    pub tick: u64,
}

impl PacketBody for SetActorData {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        self.metadata.encode(w)?;
        self.properties.encode(w);
        w.var_u64(self.tick);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            metadata: EntityMetadata::decode(r)?,
            properties: EntityProperties::decode(r)?,
            tick: r.var_u64()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub value: f32,
    pub default_min: f32,
    pub default_max: f32,
    pub default: f32,
}

impl Attribute {
    /// An attribute whose default bounds equal its bounds.
    pub fn new(name: &str, min: f32, max: f32, value: f32, default: f32) -> Self {
        Self {
            name: name.to_owned(),
            min,
            max,
            value,
            default_min: min,
            default_max: max,
            default,
        }
    }
}

/// `MobEffect`: an effect was added to, changed on or removed from an entity.
///
/// The layout follows the long-standing wire format (runtime id, event, effect, amplifier,
/// particles, duration, tick). It has not been checked against a 1.26 client.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MobEffect {
    pub entity_runtime_id: u64,
    /// [`MobEffect::ADD`], [`MobEffect::MODIFY`] or [`MobEffect::REMOVE`].
    pub event: u8,
    pub effect_id: i32,
    pub amplifier: i32,
    pub particles: bool,
    pub duration: i32,
    pub tick: u64,
    /// The effect came from a beacon or conduit (shown with fewer particles). Written since
    /// protocol 898 (Cloudburst `MobEffectSerializer_v898`, gophertunnel `MobEffect.Ambient`),
    /// so both supported versions carry it.
    pub ambient: bool,
}

impl MobEffect {
    pub const ADD: u8 = 1;
    pub const MODIFY: u8 = 2;
    pub const REMOVE: u8 = 3;
}

impl PacketBody for MobEffect {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        w.u8(self.event);
        w.var_i32(self.effect_id);
        w.var_i32(self.amplifier);
        w.bool(self.particles);
        w.var_i32(self.duration);
        w.var_u64(self.tick);
        w.bool(self.ambient);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            event: r.u8()?,
            effect_id: r.var_i32()?,
            amplifier: r.var_i32()?,
            particles: r.bool()?,
            duration: r.var_i32()?,
            tick: r.var_u64()?,
            ambient: r.bool()?,
        })
    }
}

/// Attribute update without modifiers (health, movement speed, hunger...). Decoding a packet
/// that carries modifiers fails.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateAttributes {
    pub entity_runtime_id: u64,
    pub attributes: Vec<Attribute>,
    pub tick: u64,
}

impl PacketBody for UpdateAttributes {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        w.array_with(&self.attributes, |w, a| {
            w.f32(a.min);
            w.f32(a.max);
            w.f32(a.value);
            w.f32(a.default_min);
            w.f32(a.default_max);
            w.f32(a.default);
            w.string(&a.name);
            w.count(0);
        });
        w.var_u64(self.tick);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            attributes: r.array_with(26, |r| {
                let a = Attribute {
                    min: r.f32()?,
                    max: r.f32()?,
                    value: r.f32()?,
                    default_min: r.f32()?,
                    default_max: r.f32()?,
                    default: r.f32()?,
                    name: r.string()?,
                };
                if r.var_u32()? != 0 {
                    return Err(ProtocolError::InvalidValue {
                        what: "attribute modifiers (unsupported)",
                        value: 1,
                    });
                }
                Ok(a)
            })?,
            tick: r.var_u64()?,
        })
    }
}

pub mod ability {
    pub const BUILD: u32 = 1 << 0;
    pub const MINE: u32 = 1 << 1;
    pub const DOORS_AND_SWITCHES: u32 = 1 << 2;
    pub const OPEN_CONTAINERS: u32 = 1 << 3;
    pub const ATTACK_PLAYERS: u32 = 1 << 4;
    pub const ATTACK_MOBS: u32 = 1 << 5;
    pub const OPERATOR_COMMANDS: u32 = 1 << 6;
    pub const TELEPORT: u32 = 1 << 7;
    pub const INVULNERABLE: u32 = 1 << 8;
    pub const FLYING: u32 = 1 << 9;
    pub const MAY_FLY: u32 = 1 << 10;
    pub const INSTANT_BUILD: u32 = 1 << 11;
    pub const LIGHTNING: u32 = 1 << 12;
    pub const FLY_SPEED: u32 = 1 << 13;
    pub const WALK_SPEED: u32 = 1 << 14;
    pub const MUTED: u32 = 1 << 15;
    pub const WORLD_BUILDER: u32 = 1 << 16;
    pub const NO_CLIP: u32 = 1 << 17;
    pub const PRIVILEGED_BUILDER: u32 = 1 << 18;
    pub const VERTICAL_FLY_SPEED: u32 = 1 << 19;
    /// The abilities a normal survival player has on the base layer.
    pub const SURVIVAL: u32 =
        BUILD | MINE | DOORS_AND_SWITCHES | OPEN_CONTAINERS | ATTACK_PLAYERS | ATTACK_MOBS;
}

#[derive(Debug, Clone, PartialEq)]
pub struct AbilityLayer {
    /// 0 cache, 1 base, 2 spectator, 3 commands.
    pub layer_type: u16,
    /// Abilities that exist on this layer.
    pub abilities: u32,
    /// Which of them are switched on.
    pub values: u32,
    pub fly_speed: f32,
    pub vertical_fly_speed: f32,
    pub walk_speed: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AbilityData {
    pub entity_unique_id: i64,
    /// 0 visitor, 1 member, 2 operator, 3 custom.
    pub player_permissions: u8,
    /// 0 normal ... 4 internal.
    pub command_permissions: u8,
    pub layers: Vec<AbilityLayer>,
}

impl AbilityData {
    /// Base layer with the given enabled abilities.
    pub fn base(entity_unique_id: i64, values: u32) -> Self {
        Self {
            entity_unique_id,
            player_permissions: 1,
            command_permissions: 0,
            layers: vec![AbilityLayer {
                layer_type: 1,
                abilities: (1 << 20) - 1,
                values,
                fly_speed: 0.05,
                vertical_fly_speed: 1.0,
                walk_speed: 0.1,
            }],
        }
    }

    pub(crate) fn encode(&self, w: &mut Writer) {
        w.i64(self.entity_unique_id);
        w.u8(self.player_permissions);
        w.u8(self.command_permissions);
        w.array_with(&self.layers, |w, l| {
            w.u16(l.layer_type);
            w.u32(l.abilities);
            w.u32(l.values);
            w.f32(l.fly_speed);
            w.f32(l.vertical_fly_speed);
            w.f32(l.walk_speed);
        });
    }

    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            entity_unique_id: r.i64()?,
            player_permissions: r.u8()?,
            command_permissions: r.u8()?,
            layers: r.array_with(22, |r| {
                Ok(AbilityLayer {
                    layer_type: r.u16()?,
                    abilities: r.u32()?,
                    values: r.u32()?,
                    fly_speed: r.f32()?,
                    vertical_fly_speed: r.f32()?,
                    walk_speed: r.f32()?,
                })
            })?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UpdateAbilities {
    pub data: AbilityData,
}

impl PacketBody for UpdateAbilities {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        self.data.encode(w);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            data: AbilityData::decode(r)?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Skin, player list, AddPlayer
// ---------------------------------------------------------------------------------------------

const MAX_SKIN_BLOB: usize = 4 * 1024 * 1024;

/// An animated skin layer. `frame_count` holds the IEEE bits of the wire float (keeps `Eq`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SkinAnimation {
    pub image_width: u32,
    pub image_height: u32,
    pub image_data: Vec<u8>,
    pub animation_type: u32,
    pub frame_count: u32,
    pub expression_type: u32,
}

impl SkinAnimation {
    pub fn frames(&self) -> f32 {
        f32::from_bits(self.frame_count)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PersonaPiece {
    pub piece_id: String,
    pub piece_type: u32,
    pub pack_id: Uuid,
    pub default: bool,
    pub product_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PersonaTint {
    /// Wire name, e.g. `hair`, `hands`, `facialhair`.
    pub piece_type: String,
    /// Four ARGB colours.
    pub colours: [u32; 4],
}

/// The skin structure of `PlayerList`. Colours are ARGB (alpha in the top byte).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Skin {
    pub skin_id: String,
    pub resource_patch: Vec<u8>,
    pub image_width: u32,
    pub image_height: u32,
    pub image_data: Vec<u8>,
    pub animations: Vec<SkinAnimation>,
    pub cape_width: u32,
    pub cape_height: u32,
    pub cape_data: Vec<u8>,
    pub geometry: Vec<u8>,
    pub geometry_engine_version: Vec<u8>,
    pub animation_data: Vec<u8>,
    pub cape_id: String,
    pub full_id: String,
    /// 0 slim ("Alex"), 1 wide ("Steve").
    pub arm_size: u8,
    pub colour: u32,
    pub persona_pieces: Vec<PersonaPiece>,
    pub piece_tints: Vec<PersonaTint>,
    pub premium: bool,
    pub persona: bool,
    pub cape_on_classic: bool,
    pub primary_user: bool,
    pub override_appearance: bool,
    /// `None` is "Unset".
    pub trusted: Option<bool>,
    pub profile_hash: String,
}

impl Skin {
    /// Both supported versions share the serialized skin layout.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = Writer::new();
        self.encode(&mut w);
        w.into_inner()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader::new(bytes);
        let skin = Self::decode(&mut r)?;
        if !r.is_empty() {
            return Err(ProtocolError::TrailingBytes(r.remaining()));
        }
        Ok(skin)
    }

    pub(crate) fn encode(&self, w: &mut Writer) {
        w.string(&self.skin_id);
        w.byte_slice(&self.resource_patch);
        w.u32(self.image_width);
        w.u32(self.image_height);
        w.byte_slice(&self.image_data);
        w.array_with(&self.animations, |w, a| {
            w.u32(a.image_width);
            w.u32(a.image_height);
            w.byte_slice(&a.image_data);
            w.var_u32(a.animation_type);
            w.u32(a.frame_count);
            w.var_u32(a.expression_type);
        });
        w.u32(self.cape_width);
        w.u32(self.cape_height);
        w.byte_slice(&self.cape_data);
        w.byte_slice(&self.geometry);
        w.byte_slice(&self.geometry_engine_version);
        w.byte_slice(&self.animation_data);
        w.string(&self.cape_id);
        w.string(&self.full_id);
        w.u8(self.arm_size);
        // gophertunnel writes a big-endian int whose value is A | R<<8 | G<<16 | B<<24, so the
        // bytes on the wire are B, G, R, A: exactly a little-endian ARGB u32.
        w.u32(self.colour);
        w.array_with(&self.persona_pieces, |w, p| {
            w.string(&p.piece_id);
            w.u32(p.piece_type);
            w.uuid(&p.pack_id);
            w.bool(p.default);
            w.string(&p.product_id);
        });
        w.array_with(&self.piece_tints, |w, t| {
            w.string(&t.piece_type);
            for c in t.colours {
                w.u32(c);
            }
        });
        w.bool(self.premium);
        w.bool(self.persona);
        w.bool(self.cape_on_classic);
        w.bool(self.primary_user);
        w.bool(self.override_appearance);
        w.string(match self.trusted {
            None => "Unset",
            Some(true) => "True",
            Some(false) => "False",
        });
        w.string(&self.profile_hash);
    }

    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let skin_id = r.string()?;
        let resource_patch = r.byte_slice_max(MAX_SKIN_BLOB)?.to_vec();
        let image_width = r.u32()?;
        let image_height = r.u32()?;
        let image_data = r.byte_slice_max(MAX_SKIN_BLOB)?.to_vec();
        let animations = r.array_with(13, |r| {
            Ok(SkinAnimation {
                image_width: r.u32()?,
                image_height: r.u32()?,
                image_data: r.byte_slice_max(MAX_SKIN_BLOB)?.to_vec(),
                animation_type: r.var_u32()?,
                frame_count: r.u32()?,
                expression_type: r.var_u32()?,
            })
        })?;
        let cape_width = r.u32()?;
        let cape_height = r.u32()?;
        let cape_data = r.byte_slice_max(MAX_SKIN_BLOB)?.to_vec();
        let geometry = r.byte_slice_max(MAX_SKIN_BLOB)?.to_vec();
        let geometry_engine_version = r.byte_slice_max(1024)?.to_vec();
        let animation_data = r.byte_slice_max(MAX_SKIN_BLOB)?.to_vec();
        let cape_id = r.string()?;
        let full_id = r.string()?;
        let arm_size = r.u8()?;
        let colour = r.u32()?;
        let persona_pieces = r.array_with(23, |r| {
            Ok(PersonaPiece {
                piece_id: r.string()?,
                piece_type: r.u32()?,
                pack_id: r.uuid()?,
                default: r.bool()?,
                product_id: r.string()?,
            })
        })?;
        let piece_tints = r.array_with(17, |r| {
            Ok(PersonaTint {
                piece_type: r.string()?,
                colours: [r.u32()?, r.u32()?, r.u32()?, r.u32()?],
            })
        })?;
        let premium = r.bool()?;
        let persona = r.bool()?;
        let cape_on_classic = r.bool()?;
        let primary_user = r.bool()?;
        let override_appearance = r.bool()?;
        let trusted = match r.string_max(16)?.to_ascii_lowercase().as_str() {
            "unset" => None,
            "true" => Some(true),
            "false" => Some(false),
            _ => {
                return Err(ProtocolError::InvalidValue {
                    what: "skin trusted flag",
                    value: -1,
                });
            }
        };
        Ok(Self {
            skin_id,
            resource_patch,
            image_width,
            image_height,
            image_data,
            animations,
            cape_width,
            cape_height,
            cape_data,
            geometry,
            geometry_engine_version,
            animation_data,
            cape_id,
            full_id,
            arm_size,
            colour,
            persona_pieces,
            piece_tints,
            premium,
            persona,
            cape_on_classic,
            primary_user,
            override_appearance,
            trusted,
            profile_hash: r.string()?,
        })
    }
}

/// A connected player changed appearance. Applies to players already in the player list.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSkin {
    pub uuid: Uuid,
    pub skin: Skin,
    pub new_name: String,
    pub old_name: String,
}

impl PacketBody for PlayerSkin {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.uuid(&self.uuid);
        self.skin.encode(w);
        w.string(&self.new_name);
        w.string(&self.old_name);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            uuid: r.uuid()?,
            skin: Skin::decode(r)?,
            new_name: r.string()?,
            old_name: r.string()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerListAdd {
    pub uuid: Uuid,
    pub entity_unique_id: i64,
    pub username: String,
    pub xuid: String,
    pub playfab_id: String,
    pub platform_chat_id: String,
    pub build_platform: i32,
    pub skin: Skin,
    pub teacher: bool,
    pub host: bool,
    pub sub_client: bool,
    /// ARGB.
    pub colour: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlayerListEntry {
    Add(Box<PlayerListAdd>),
    Remove(Uuid),
}

/// Tab-list entries. Players must be added here before an `AddPlayer` can show them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlayerList {
    pub entries: Vec<PlayerListEntry>,
}

impl PlayerList {
    pub fn add(entries: Vec<PlayerListAdd>) -> Self {
        Self {
            entries: entries
                .into_iter()
                .map(|e| PlayerListEntry::Add(Box::new(e)))
                .collect(),
        }
    }
    pub fn remove(uuids: impl IntoIterator<Item = Uuid>) -> Self {
        Self {
            entries: uuids.into_iter().map(PlayerListEntry::Remove).collect(),
        }
    }
}

impl PacketBody for PlayerList {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.count(self.entries.len());
        for entry in &self.entries {
            match entry {
                PlayerListEntry::Add(e) => {
                    w.var_u32(1); // variant: add
                    w.u8(0); // legacy action: add
                    w.uuid(&e.uuid);
                    w.var_i64(e.entity_unique_id);
                    w.string(&e.username);
                    w.string(&e.xuid);
                    w.string(&e.playfab_id);
                    w.string(&e.platform_chat_id);
                    w.i32(e.build_platform);
                    e.skin.encode(w);
                    w.bool(e.teacher);
                    w.bool(e.host);
                    w.bool(e.sub_client);
                    w.u32(e.colour);
                }
                PlayerListEntry::Remove(uuid) => {
                    w.var_u32(0);
                    w.u8(1); // legacy action: remove
                    w.uuid(uuid);
                }
            }
        }
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let n = r.count(18)?;
        if n > MAX_ENTITIES_PER_PACKET {
            return Err(ProtocolError::TooLarge {
                what: "player list entries",
                len: n,
                max: MAX_ENTITIES_PER_PACKET,
            });
        }
        let mut entries = crate::codec::vec_for_count(n);
        for _ in 0..n {
            let variant = r.var_u32()?;
            let _legacy = r.u8()?;
            let uuid = r.uuid()?;
            match variant {
                0 => entries.push(PlayerListEntry::Remove(uuid)),
                1 => entries.push(PlayerListEntry::Add(Box::new(PlayerListAdd {
                    uuid,
                    entity_unique_id: r.var_i64()?,
                    username: r.string()?,
                    xuid: r.string()?,
                    playfab_id: r.string()?,
                    platform_chat_id: r.string()?,
                    build_platform: r.i32()?,
                    skin: Skin::decode(r)?,
                    teacher: r.bool()?,
                    host: r.bool()?,
                    sub_client: r.bool()?,
                    colour: r.u32()?,
                }))),
                other => {
                    return Err(ProtocolError::InvalidValue {
                        what: "player list variant",
                        value: i64::from(other),
                    });
                }
            }
        }
        Ok(Self { entries })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EntityLink {
    pub ridden_entity_unique_id: i64,
    pub rider_entity_unique_id: i64,
    pub link_type: u8,
    pub immediate: bool,
    pub rider_initiated: bool,
    pub vehicle_angular_velocity: f32,
}

/// Spawns another player in the client's world. The player must be in the tab list first.
#[derive(Debug, Clone, PartialEq)]
pub struct AddPlayer {
    pub uuid: Uuid,
    pub username: String,
    pub entity_runtime_id: u64,
    pub platform_chat_id: String,
    pub position: Vec3,
    pub velocity: Vec3,
    pub pitch: f32,
    pub yaw: f32,
    pub head_yaw: f32,
    pub held_item: ItemInstance,
    pub game_type: i32,
    pub metadata: EntityMetadata,
    pub properties: EntityProperties,
    pub abilities: AbilityData,
    pub links: Vec<EntityLink>,
    pub device_id: String,
    pub build_platform: i32,
}

impl PacketBody for AddPlayer {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.uuid(&self.uuid);
        w.string(&self.username);
        w.var_u64(self.entity_runtime_id);
        w.string(&self.platform_chat_id);
        w.vec3(self.position);
        w.vec3(self.velocity);
        w.f32(self.pitch);
        w.f32(self.yaw);
        w.f32(self.head_yaw);
        self.held_item.encode(w);
        w.var_i32(self.game_type);
        self.metadata.encode(w)?;
        self.properties.encode(w);
        self.abilities.encode(w);
        w.array_with(&self.links, |w, l| {
            w.var_i64(l.ridden_entity_unique_id);
            w.var_i64(l.rider_entity_unique_id);
            w.u8(l.link_type);
            w.bool(l.immediate);
            w.bool(l.rider_initiated);
            w.f32(l.vehicle_angular_velocity);
        });
        w.bool(false); // not riding a block
        w.string(&self.device_id);
        w.i32(self.build_platform);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let uuid = r.uuid()?;
        let username = r.string()?;
        let entity_runtime_id = r.var_u64()?;
        let platform_chat_id = r.string()?;
        let position = r.vec3()?;
        let velocity = r.vec3()?;
        let pitch = r.f32()?;
        let yaw = r.f32()?;
        let head_yaw = r.f32()?;
        let held_item = ItemInstance::decode(r)?;
        let game_type = r.var_i32()?;
        let metadata = EntityMetadata::decode(r)?;
        let properties = EntityProperties::decode(r)?;
        let abilities = AbilityData::decode(r)?;
        let links = r.array_with_max(9, MAX_ENTITY_LINKS, "entity links", |r| {
            Ok(EntityLink {
                ridden_entity_unique_id: r.var_i64()?,
                rider_entity_unique_id: r.var_i64()?,
                link_type: r.u8()?,
                immediate: r.bool()?,
                rider_initiated: r.bool()?,
                vehicle_angular_velocity: r.f32()?,
            })
        })?;
        if r.bool()? {
            return Err(ProtocolError::InvalidValue {
                what: "passenger-of-block data (unsupported)",
                value: 1,
            });
        }
        Ok(Self {
            uuid,
            username,
            entity_runtime_id,
            platform_chat_id,
            position,
            velocity,
            pitch,
            yaw,
            head_yaw,
            held_item,
            game_type,
            metadata,
            properties,
            abilities,
            links,
            device_id: r.string()?,
            build_platform: r.i32()?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Items, combat, armor, motion, death & respawn
// ---------------------------------------------------------------------------------------------

/// An attribute value in an `AddActor` snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct ActorAttribute {
    pub name: String,
    pub min: f32,
    pub value: f32,
    pub max: f32,
}

/// Spawns a non-player actor (ID 13).
#[derive(Debug, Clone, PartialEq)]
pub struct AddActor {
    pub entity_unique_id: i64,
    pub entity_runtime_id: u64,
    pub entity_type: String,
    pub position: Vec3,
    pub velocity: Vec3,
    pub pitch: f32,
    pub yaw: f32,
    pub head_yaw: f32,
    pub body_yaw: f32,
    pub attributes: Vec<ActorAttribute>,
    pub metadata: EntityMetadata,
    pub properties: EntityProperties,
    pub links: Vec<EntityLink>,
}

impl PacketBody for AddActor {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.entity_unique_id);
        w.var_u64(self.entity_runtime_id);
        w.string(&self.entity_type);
        w.vec3(self.position);
        w.vec3(self.velocity);
        w.f32(self.pitch);
        w.f32(self.yaw);
        w.f32(self.head_yaw);
        w.f32(self.body_yaw);
        w.array_with(&self.attributes, |w, attr| {
            w.string(&attr.name);
            w.f32(attr.min);
            w.f32(attr.value);
            w.f32(attr.max);
        });
        self.metadata.encode(w)?;
        self.properties.encode(w);
        w.array_with(&self.links, |w, link| {
            w.var_i64(link.ridden_entity_unique_id);
            w.var_i64(link.rider_entity_unique_id);
            w.u8(link.link_type);
            w.bool(link.immediate);
            w.bool(link.rider_initiated);
            w.f32(link.vehicle_angular_velocity);
        });
        w.bool(false); // not riding a block
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let actor = Self {
            entity_unique_id: r.var_i64()?,
            entity_runtime_id: r.var_u64()?,
            entity_type: r.string()?,
            position: r.vec3()?,
            velocity: r.vec3()?,
            pitch: r.f32()?,
            yaw: r.f32()?,
            head_yaw: r.f32()?,
            body_yaw: r.f32()?,
            attributes: r.array_with_max(13, MAX_METADATA_ENTRIES, "actor attributes", |r| {
                Ok(ActorAttribute {
                    name: r.string()?,
                    min: r.f32()?,
                    value: r.f32()?,
                    max: r.f32()?,
                })
            })?,
            metadata: EntityMetadata::decode(r)?,
            properties: EntityProperties::decode(r)?,
            links: r.array_with_max(9, MAX_ENTITY_LINKS, "entity links", |r| {
                Ok(EntityLink {
                    ridden_entity_unique_id: r.var_i64()?,
                    rider_entity_unique_id: r.var_i64()?,
                    link_type: r.u8()?,
                    immediate: r.bool()?,
                    rider_initiated: r.bool()?,
                    vehicle_angular_velocity: r.f32()?,
                })
            })?,
        };
        if r.bool()? {
            return Err(ProtocolError::InvalidValue {
                what: "passenger-of-block data (unsupported)",
                value: 1,
            });
        }
        Ok(actor)
    }
}

/// Spawns a dropped item entity in the world (ID 15).
#[derive(Debug, Clone, PartialEq)]
pub struct AddItemActor {
    pub entity_unique_id: i64,
    pub entity_runtime_id: u64,
    pub item: ItemInstance,
    pub position: Vec3,
    pub velocity: Vec3,
    pub metadata: EntityMetadata,
    pub from_fishing: bool,
}

impl PacketBody for AddItemActor {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.entity_unique_id);
        w.var_u64(self.entity_runtime_id);
        self.item.encode(w);
        w.vec3(self.position);
        w.vec3(self.velocity);
        self.metadata.encode(w)?;
        w.bool(self.from_fishing);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_unique_id: r.var_i64()?,
            entity_runtime_id: r.var_u64()?,
            item: ItemInstance::decode(r)?,
            position: r.vec3()?,
            velocity: r.vec3()?,
            metadata: EntityMetadata::decode(r)?,
            from_fishing: r.bool()?,
        })
    }
}

/// Fly-to-player animation when an entity picks up a dropped item (ID 17).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeItemActor {
    pub item_entity_runtime_id: u64,
    pub taker_entity_runtime_id: u64,
}

impl PacketBody for TakeItemActor {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.item_entity_runtime_id);
        w.var_u64(self.taker_entity_runtime_id);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            item_entity_runtime_id: r.var_u64()?,
            taker_entity_runtime_id: r.var_u64()?,
        })
    }
}

pub mod actor_event {
    pub const HURT: u8 = 2;
    pub const DEATH: u8 = 3;
    pub const USE_ITEM: u8 = 9;
    /// `FISHHOOK_TEASE` (gophertunnel `ActorEventFishhookTease`): a fish bites, the bobber dips.
    pub const FISHHOOK_TEASE: u8 = 14;
    /// `FIREWORKS_EXPLODE`: the burst of a firework rocket's item.
    pub const FIREWORK_PARTICLES: u8 = 25;
    pub const IN_LOVE: u8 = 26;
    /// `CONSUME_TOTEM`: the totem of undying animation.
    pub const CONSUME_TOTEM: u8 = 65;
    /// `VIBRATION_DETECTED`: a sculk sensor's tendrils shiver.
    pub const VIBRATION_DETECTED: u8 = 58;
}

/// Entity animation / status event (ID 27).
#[derive(Debug, Clone, PartialEq)]
pub struct ActorEvent {
    pub entity_runtime_id: u64,
    pub event_type: u8,
    pub event_data: i32,
    pub fire_at_position: Option<Vec3>,
}

impl PacketBody for ActorEvent {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        w.u8(self.event_type);
        w.var_i32(self.event_data);
        w.optional(&self.fire_at_position, |w, p| w.vec3(*p));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            event_type: r.u8()?,
            event_data: r.var_i32()?,
            fire_at_position: r.optional(|r| r.vec3())?,
        })
    }
}

/// Armor worn by a visible entity (ID 32).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MobArmorEquipment {
    pub entity_runtime_id: u64,
    pub helmet: ItemInstance,
    pub chestplate: ItemInstance,
    pub leggings: ItemInstance,
    pub boots: ItemInstance,
    pub body: ItemInstance,
}

impl PacketBody for MobArmorEquipment {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        self.helmet.encode(w);
        self.chestplate.encode(w);
        self.leggings.encode(w);
        self.boots.encode(w);
        self.body.encode(w);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            helmet: ItemInstance::decode(r)?,
            chestplate: ItemInstance::decode(r)?,
            leggings: ItemInstance::decode(r)?,
            boots: ItemInstance::decode(r)?,
            body: ItemInstance::decode(r)?,
        })
    }
}

/// Velocity update for a player or entity (ID 40).
#[derive(Debug, Clone, PartialEq)]
pub struct SetActorMotion {
    pub entity_runtime_id: u64,
    pub velocity: Vec3,
    pub tick: u64,
}

impl PacketBody for SetActorMotion {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        w.vec3(self.velocity);
        w.var_u64(self.tick);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            velocity: r.vec3()?,
            tick: r.var_u64()?,
        })
    }
}

/// `EntityLink.Type`.
pub mod actor_link_type {
    pub const REMOVE: u8 = 0;
    pub const RIDER: u8 = 1;
    pub const PASSENGER: u8 = 2;
}

/// Mounts or dismounts an entity (ID 41). `ridden` is the vehicle, `rider` the passenger.
#[derive(Debug, Clone, PartialEq)]
pub struct SetActorLink {
    pub ridden_entity_unique_id: i64,
    pub rider_entity_unique_id: i64,
    pub link_type: u8,
    pub immediate: bool,
    pub rider_initiated: bool,
    pub vehicle_angular_velocity: f32,
}

impl PacketBody for SetActorLink {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.ridden_entity_unique_id);
        w.var_i64(self.rider_entity_unique_id);
        w.u8(self.link_type);
        w.bool(self.immediate);
        w.bool(self.rider_initiated);
        w.f32(self.vehicle_angular_velocity);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            ridden_entity_unique_id: r.var_i64()?,
            rider_entity_unique_id: r.var_i64()?,
            link_type: r.u8()?,
            immediate: r.bool()?,
            rider_initiated: r.bool()?,
            vehicle_angular_velocity: r.f32()?,
        })
    }
}

pub mod respawn_state {
    pub const SEARCHING_FOR_SPAWN: u8 = 0;
    pub const READY_TO_SPAWN: u8 = 1;
    pub const CLIENT_READY_TO_SPAWN: u8 = 2;
}

/// Respawn handshake between server and client (ID 45).
#[derive(Debug, Clone, PartialEq)]
pub struct Respawn {
    pub position: Vec3,
    pub state: u8,
    pub entity_runtime_id: u64,
}

impl PacketBody for Respawn {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.vec3(self.position);
        w.u8(self.state);
        w.var_u64(self.entity_runtime_id);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.vec3()?,
            state: r.u8()?,
            entity_runtime_id: r.var_u64()?,
        })
    }
}

/// Updates the player's own game mode (ID 62).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetPlayerGameType {
    pub game_type: i32,
}

impl PacketBody for SetPlayerGameType {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.game_type);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            game_type: r.var_i32()?,
        })
    }
}

pub mod use_item_method {
    pub const EAT: i32 = 1;
    pub const CONSUME: i32 = 3;
}

/// Notifies the client that it finished using/eating an item (ID 142).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedUsingItem {
    pub used_item_id: i16,
    pub use_method: i32,
}

impl PacketBody for CompletedUsingItem {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.i16(self.used_item_id);
        w.i32(self.use_method);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            used_item_id: r.i16()?,
            use_method: r.i32()?,
        })
    }
}

/// Death screen message sent when a player dies (ID 189).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeathInfo {
    pub cause: String,
    pub messages: Vec<String>,
}

impl PacketBody for DeathInfo {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.cause);
        w.array_with(&self.messages, |w, m| w.string(m));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            cause: r.string_max(1024)?,
            messages: r.array_with_max(1, 16, "death info messages", |r| r.string_max(256))?,
        })
    }
}

#[cfg(test)]
mod count_tests {
    use super::*;

    /// varuint32 `u32::MAX`: five bytes.
    const HUGE: [u8; 5] = [0xff, 0xff, 0xff, 0xff, 0x0f];

    #[test]
    fn use_item_data_rejects_huge_counts_without_allocating() {
        // legacy request id 0, present flag, then a huge list of legacy slots.
        let mut body = vec![0u8, 1];
        body.extend_from_slice(&HUGE);
        assert!(UseItemTransactionData::decode(&mut Reader::new(&body)).is_err());
        // The same with a count that fits the remaining input but not the limit.
        let mut body = vec![0u8, 1, (MAX_ITEM_ACTIONS + 1) as u8];
        body.extend_from_slice(&[0u8; 2 * (MAX_ITEM_ACTIONS + 1)]);
        assert!(matches!(
            UseItemTransactionData::decode(&mut Reader::new(&body)),
            Err(ProtocolError::TooLarge { .. })
        ));
        // No present flag: the actions count is next.
        let mut body = vec![0u8, 0];
        body.extend_from_slice(&HUGE);
        assert!(UseItemTransactionData::decode(&mut Reader::new(&body)).is_err());
    }
}
