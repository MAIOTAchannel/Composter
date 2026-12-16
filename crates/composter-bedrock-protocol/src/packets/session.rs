//! Session and settings packets: what a vanilla client sends on its own during normal play
//! (`Interact`, `SettingsCommand`, `RequestAbility`, the UI option and diagnostics reports) and a
//! few small clientbound state packets (`UpdateAdventureSettings`, `UpdatePlayerGameType`,
//! `SetCommandsEnabled`, `SetDefaultGameType`, `TrimData`).
//!
//! Field order is the `x-ordinal-index` of Mojang's `*Packet*.json` (identical in 1.26.60 and
//! 1.26.70 unless a packet says otherwise); `Compression` fields are zig-zag/plain varints. A
//! field the schema does not list as required is an optional (a presence bool, then the value).
//! Packets the server only has to tolerate are decoded as far as their layout is certain: the
//! decoder tolerates trailing bytes, so unparsed tails (diagnostic arrays) never fail a login.

use uuid::Uuid;

use super::PacketBody;
use crate::codec::{BlockPos, Reader, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;

// ---------------------------------------------------------------------------------------------
// Serverbound
// ---------------------------------------------------------------------------------------------

/// `InteractPacket::Action`.
pub mod interact_action {
    pub const INVALID: u8 = 0;
    pub const STOP_RIDING: u8 = 3;
    pub const INTERACT_UPDATE: u8 = 4;
    pub const NPC_OPEN: u8 = 5;
    pub const OPEN_INVENTORY: u8 = 6;
}

/// `Interact` (ID 33): the client's mouse-over target, leaving a vehicle, opening the inventory.
/// The optional mouse position that may follow the target is not parsed (the server does not use
/// it) and is ignored as trailing bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interact {
    pub action: u8,
    pub target_runtime_id: u64,
}

impl PacketBody for Interact {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.action);
        w.var_u64(self.target_runtime_id);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            action: r.u8()?,
            target_runtime_id: r.var_u64()?,
        })
    }
}

/// `AnvilDamage` (ID 141): only sent when the server has no item stack network manager, which
/// this server always has (anvil wear is decided server-side when the result is taken).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnvilDamage {
    pub position: BlockPos,
}

impl PacketBody for AnvilDamage {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.block_pos(self.position);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.block_pos()?,
        })
    }
}

/// `SettingsCommand` (ID 140): the world settings menu changes a setting with a command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsCommand {
    pub command: String,
    pub suppress_output: bool,
}

impl PacketBody for SettingsCommand {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.command);
        w.bool(self.suppress_output);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            command: r.string()?,
            suppress_output: r.bool()?,
        })
    }
}

/// `RequestAbility::Type`.
pub mod ability_value {
    pub const UNSET: u8 = 0;
    pub const BOOL: u8 = 1;
    pub const FLOAT: u8 = 2;
}

/// Index of an ability in `RequestAbility::ability` (the bit position of the ability flags).
pub mod ability_index {
    pub const FLYING: i32 = 9;
}

/// The value of a requested ability change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AbilityRequestValue {
    Unset,
    Bool(bool),
    Float(f32),
}

/// `RequestAbility` (ID 184): the client asks to change one of its own abilities (flying).
#[derive(Debug, Clone, PartialEq)]
pub struct RequestAbility {
    pub ability: i32,
    pub value: AbilityRequestValue,
}

impl PacketBody for RequestAbility {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.ability);
        match self.value {
            AbilityRequestValue::Unset => w.u8(ability_value::UNSET),
            AbilityRequestValue::Bool(v) => {
                w.u8(ability_value::BOOL);
                w.bool(v);
            }
            AbilityRequestValue::Float(v) => {
                w.u8(ability_value::FLOAT);
                w.f32(v);
            }
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let ability = r.var_i32()?;
        let value = match r.u8()? {
            ability_value::UNSET => AbilityRequestValue::Unset,
            ability_value::BOOL => AbilityRequestValue::Bool(r.bool()?),
            ability_value::FLOAT => AbilityRequestValue::Float(r.f32()?),
            other => {
                return Err(ProtocolError::InvalidValue {
                    what: "ability value type",
                    value: i64::from(other),
                });
            }
        };
        Ok(Self { ability, value })
    }
}

/// `RequestPermissions` (ID 185): the permissions screen of an operator. Permission changes are
/// made with `/op` and `/deop`; the request is read and not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestPermissions {
    pub target_unique_id: i64,
    pub permission_level: i32,
    pub custom_flags: u16,
}

impl PacketBody for RequestPermissions {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.i64(self.target_unique_id);
        w.var_i32(self.permission_level);
        w.u16(self.custom_flags);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            target_unique_id: r.i64()?,
            permission_level: r.var_i32()?,
            custom_flags: r.u16()?,
        })
    }
}

/// `PacketViolationWarning` (ID 156): the client reports a packet of the server it rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketViolationWarning {
    /// -1 unknown, 0 malformed packet.
    pub violation_type: i32,
    /// -1 unknown, 0 warning, 1 final warning, 2 terminating the connection.
    pub severity: i32,
    pub packet_id: i32,
    pub context: String,
}

impl PacketBody for PacketViolationWarning {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.violation_type);
        w.var_i32(self.severity);
        w.var_i32(self.packet_id);
        w.string(&self.context);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            violation_type: r.var_i32()?,
            severity: r.var_i32()?,
            packet_id: r.var_i32()?,
            context: r.string()?,
        })
    }
}

/// `ServerboundLoadingScreen::Type`.
pub mod loading_screen {
    pub const START: i32 = 1;
    pub const END: i32 = 2;
}

/// `ServerboundLoadingScreen` (ID 312): the client's loading screen opened or closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerboundLoadingScreen {
    pub screen_type: i32,
    /// Set when the server gave the screen an id.
    pub screen_id: Option<u32>,
}

impl PacketBody for ServerboundLoadingScreen {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.screen_type);
        w.optional(&self.screen_id, |w, id| w.u32(*id));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            screen_type: r.var_i32()?,
            screen_id: r.optional(|r| r.u32())?,
        })
    }
}

/// `ServerboundDiagnostics` (ID 315): the client's frame timings. Only the nine leading floats
/// are parsed; the memory, entity and system arrays that follow are kept raw in `tail`.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerboundDiagnostics {
    pub avg_fps: f32,
    pub avg_server_sim_tick_ms: f32,
    pub avg_client_sim_tick_ms: f32,
    pub avg_begin_frame_ms: f32,
    pub avg_input_ms: f32,
    pub avg_render_ms: f32,
    pub avg_end_frame_ms: f32,
    pub avg_remainder_percent: f32,
    pub avg_unaccounted_percent: f32,
    /// The arrays after the floats, kept as received.
    pub tail: Vec<u8>,
}

impl PacketBody for ServerboundDiagnostics {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        for v in [
            self.avg_fps,
            self.avg_server_sim_tick_ms,
            self.avg_client_sim_tick_ms,
            self.avg_begin_frame_ms,
            self.avg_input_ms,
            self.avg_render_ms,
            self.avg_end_frame_ms,
            self.avg_remainder_percent,
            self.avg_unaccounted_percent,
        ] {
            w.f32(v);
        }
        w.raw(&self.tail);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            avg_fps: r.f32()?,
            avg_server_sim_tick_ms: r.f32()?,
            avg_client_sim_tick_ms: r.f32()?,
            avg_begin_frame_ms: r.f32()?,
            avg_input_ms: r.f32()?,
            avg_render_ms: r.f32()?,
            avg_end_frame_ms: r.f32()?,
            avg_remainder_percent: r.f32()?,
            avg_unaccounted_percent: r.f32()?,
            tail: r.rest().to_vec(),
        })
    }
}

/// `SetPlayerInventoryOptions` (ID 307): which tabs and layout the client's inventory screen uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetPlayerInventoryOptions {
    pub left_tab: i32,
    pub right_tab: i32,
    pub filtering: bool,
    pub inventory_layout: i32,
    pub crafting_layout: i32,
}

impl PacketBody for SetPlayerInventoryOptions {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.left_tab);
        w.var_i32(self.right_tab);
        w.bool(self.filtering);
        w.var_i32(self.inventory_layout);
        w.var_i32(self.crafting_layout);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            left_tab: r.var_i32()?,
            right_tab: r.var_i32()?,
            filtering: r.bool()?,
            inventory_layout: r.var_i32()?,
            crafting_layout: r.var_i32()?,
        })
    }
}

/// `UpdateClientOptions` (ID 323): the client changed its graphics mode or profanity filter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateClientOptions {
    pub graphics_mode: Option<u8>,
    pub filter_profanity: Option<bool>,
}

impl PacketBody for UpdateClientOptions {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.optional(&self.graphics_mode, |w, v| w.u8(*v));
        w.optional(&self.filter_profanity, |w, v| w.bool(*v));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            graphics_mode: r.optional(|r| r.u8())?,
            filter_profanity: r.optional(|r| r.bool())?,
        })
    }
}

/// `ClientMovementPredictionSync` (ID 322): the client's movement prediction inputs, sent after
/// server corrections. The server's own movement checks do not use them.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientMovementPredictionSync {
    /// The actor flag bitset, one byte per eight flags.
    pub flags: Vec<u8>,
    /// The three bounding box floats the client reports.
    pub bounding_box: [f32; 3],
    /// Nine movement attribute values.
    pub movement_attributes: [f32; 9],
    pub actor_unique_id: i64,
    pub flying: bool,
}

impl PacketBody for ClientMovementPredictionSync {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.count(self.flags.len());
        w.raw(&self.flags);
        for v in self.bounding_box {
            w.f32(v);
        }
        for v in self.movement_attributes {
            w.f32(v);
        }
        w.var_i64(self.actor_unique_id);
        w.bool(self.flying);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let n = r.count(1)?;
        let flags = r.take(n)?.to_vec();
        let mut bounding_box = [0.0; 3];
        for v in &mut bounding_box {
            *v = r.f32()?;
        }
        let mut movement_attributes = [0.0; 9];
        for v in &mut movement_attributes {
            *v = r.f32()?;
        }
        Ok(Self {
            flags,
            bounding_box,
            movement_attributes,
            actor_unique_id: r.var_i64()?,
            flying: r.bool()?,
        })
    }
}

/// `EmoteList` (ID 152): the emote pieces the player has equipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmoteList {
    pub entity_runtime_id: u64,
    pub emote_ids: Vec<Uuid>,
}

impl PacketBody for EmoteList {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        w.array_with(&self.emote_ids, |w, id| w.uuid(id));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            emote_ids: r.array_with(16, |r| r.uuid())?,
        })
    }
}

/// `ClientCacheBlobStatus` (ID 135): which chunk blobs the client has cached.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClientCacheBlobStatus {
    pub missing: Vec<u64>,
    pub found: Vec<u64>,
}

impl PacketBody for ClientCacheBlobStatus {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.missing, |w, id| w.u64(*id));
        w.array_with(&self.found, |w, id| w.u64(*id));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            missing: r.array_with_max(8, 4095, "cache ids", |r| r.u64())?,
            found: r.array_with_max(8, 4095, "cache ids", |r| r.u64())?,
        })
    }
}

/// Initial ticking-area load status (ID 179), before StartGame.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TickingAreasLoadStatus {
    pub waiting_for_preload: bool,
}

impl PacketBody for TickingAreasLoadStatus {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.bool(self.waiting_for_preload);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self { waiting_for_preload: r.bool()? })
    }
}

/// `ClientCacheMissResponse` (ID 136). A blob is binary data, not a UTF-8 string.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClientCacheMissResponse {
    pub blobs: Vec<(u64, Vec<u8>)>,
}

impl PacketBody for ClientCacheMissResponse {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        if self.blobs.len() > 4095 {
            return Err(ProtocolError::InvalidValue {
                what: "cache blobs",
                value: self.blobs.len() as i64,
            });
        }
        w.array_with(&self.blobs, |w, (id, data)| {
            w.u64(*id);
            w.byte_slice(data);
        });
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            blobs: r.array_with_max(9, 4095, "cache blobs", |r| {
                Ok((r.u64()?, r.byte_slice_max(2 * 1024 * 1024)?.to_vec()))
            })?,
        })
    }
}

/// `NetworkStackLatency` (ID 115): a ping. The client answers one marked "from server" with the
/// same timestamp; the server sends none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkStackLatency {
    pub timestamp: u64,
    pub from_server: bool,
}

impl PacketBody for NetworkStackLatency {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u64(self.timestamp);
        w.bool(self.from_server);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            timestamp: r.u64()?,
            from_server: r.bool()?,
        })
    }
}

/// `ServerSettingsRequest` (ID 102): the client opens the server settings tab. It has no body;
/// this server has no settings form.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerSettingsRequest;

impl PacketBody for ServerSettingsRequest {
    fn encode(&self, _: &mut Writer, _: ProtocolVersion) -> Result<()> {
        Ok(())
    }
    fn decode(_: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self)
    }
}

/// `ServerboundCursorItemDrag` (ID 358): a drag-split of the cursor item started or stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerboundCursorItemDrag {
    /// 0 start, 1 stop.
    pub state: u8,
}

impl PacketBody for ServerboundCursorItemDrag {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.state);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self { state: r.u8()? })
    }
}

/// `ServerboundStonecutterSetRecipe` (ID 354): the player picked a recipe in the stonecutter
/// screen. The crafting itself arrives as an item stack request that names the recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerboundStonecutterSetRecipe {
    pub container_id: u8,
    pub recipe_index: i32,
}

impl PacketBody for ServerboundStonecutterSetRecipe {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.container_id);
        w.var_i32(self.recipe_index);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            container_id: r.u8()?,
            recipe_index: r.var_i32()?,
        })
    }
}

/// The server-selected recipe in this player's stonecutter (ID 355).
/// This is a UI index, not the network recipe id supplied when taking a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientboundStonecutterSetRecipe {
    pub player_unique_id: i64,
    pub container_id: u8,
    pub recipe_index: i32,
}

impl PacketBody for ClientboundStonecutterSetRecipe {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.player_unique_id);
        w.u8(self.container_id);
        w.var_i32(self.recipe_index);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            player_unique_id: r.var_i64()?,
            container_id: r.u8()?,
            recipe_index: r.var_i32()?,
        })
    }
}

/// `PlayerToggleArmorVisibilityRequest` (ID 364, 2259 only): hide or show the player's armor.
/// The core has no per-player armor visibility, so the request is read and not applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerToggleArmorVisibilityRequest {
    pub hide_armor: bool,
}

impl PacketBody for PlayerToggleArmorVisibilityRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.bool(self.hide_armor);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            hide_armor: r.bool()?,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Both directions
// ---------------------------------------------------------------------------------------------

/// `GameType` values of `SetDefaultGameType`: -1 undefined, 0 survival, 1 creative, 2 adventure,
/// 5 default, 6 spectator (0 again for "world default").
pub mod default_game_type {
    pub const SURVIVAL: i32 = 0;
    pub const CREATIVE: i32 = 1;
    pub const ADVENTURE: i32 = 2;
    pub const DEFAULT: i32 = 5;
    pub const SPECTATOR: i32 = 6;
}

/// `SetDefaultGameType` (ID 105): the world's default game mode. The client sends it from the
/// world settings; the server announces it on join.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetDefaultGameType {
    pub game_type: i32,
}

impl PacketBody for SetDefaultGameType {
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

// ---------------------------------------------------------------------------------------------
// Clientbound
// ---------------------------------------------------------------------------------------------

/// `SetCommandsEnabled` (ID 59).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetCommandsEnabled {
    pub enabled: bool,
}

impl PacketBody for SetCommandsEnabled {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.bool(self.enabled);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self { enabled: r.bool()? })
    }
}

/// `UpdateAdventureSettings` (ID 188): the world rules that restrict the player's interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateAdventureSettings {
    pub no_player_vs_mob: bool,
    pub no_mob_vs_player: bool,
    pub immutable_world: bool,
    pub show_name_tags: bool,
    pub auto_jump: bool,
}

impl PacketBody for UpdateAdventureSettings {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.bool(self.no_player_vs_mob);
        w.bool(self.no_mob_vs_player);
        w.bool(self.immutable_world);
        w.bool(self.show_name_tags);
        w.bool(self.auto_jump);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            no_player_vs_mob: r.bool()?,
            no_mob_vs_player: r.bool()?,
            immutable_world: r.bool()?,
            show_name_tags: r.bool()?,
            auto_jump: r.bool()?,
        })
    }
}

/// `UpdatePlayerGameType` (ID 151): a player's game mode changed (the player list of the other
/// clients follows it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePlayerGameType {
    /// `GameType` value: 0 survival, 1 creative, 2 adventure, 6 spectator.
    pub game_type: i32,
    pub player_unique_id: i64,
    /// The input tick of the change (0 outside server authoritative movement bookkeeping).
    pub tick: u64,
}

impl PacketBody for UpdatePlayerGameType {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.game_type);
        w.var_i64(self.player_unique_id);
        w.var_u64(self.tick);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            game_type: r.var_i32()?,
            player_unique_id: r.var_i64()?,
            tick: r.var_u64()?,
        })
    }
}

/// One armor trim pattern of [`TrimData`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimPattern {
    pub item_name: String,
    pub pattern_id: String,
}

/// One armor trim material of [`TrimData`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrimMaterial {
    pub material_id: String,
    /// The formatting code colour of the material (for example `§h`).
    pub color: String,
    pub item_name: String,
}

/// `TrimData` (ID 302): every armor trim pattern and material, sent once on join.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrimData {
    pub patterns: Vec<TrimPattern>,
    pub materials: Vec<TrimMaterial>,
}

impl PacketBody for TrimData {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.array_with(&self.patterns, |w, p| {
            w.string(&p.item_name);
            w.string(&p.pattern_id);
        });
        w.array_with(&self.materials, |w, m| {
            w.string(&m.material_id);
            w.string(&m.color);
            w.string(&m.item_name);
        });
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let patterns = r.array_with(2, |r| {
            Ok(TrimPattern {
                item_name: r.string()?,
                pattern_id: r.string()?,
            })
        })?;
        let materials = r.array_with(3, |r| {
            Ok(TrimMaterial {
                material_id: r.string()?,
                color: r.string()?,
                item_name: r.string()?,
            })
        })?;
        Ok(Self {
            patterns,
            materials,
        })
    }
}

/// `RecordStarted` (ID 352): a record started playing in the jukebox at `position`. `handle` is
/// the `PlaySound::handle` of the sound that carries the music.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordStarted {
    pub position: BlockPos,
    pub handle: u64,
}

impl PacketBody for RecordStarted {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.block_pos(self.position);
        w.u64(self.handle);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            position: r.block_pos()?,
            handle: r.u64()?,
        })
    }
}
