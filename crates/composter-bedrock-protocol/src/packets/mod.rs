//! Typed packets and the [`Packet`] enum that ties them to packet IDs.
//!
//! Every packet is a struct implementing [`PacketBody`]. Version differences live inside the
//! struct's own `encode`/`decode`, as `if version.at_least(ProtocolVersion::V22xx)` next to the
//! affected field (see the crate docs).

use crate::codec::{Reader, Writer};
use crate::error::{ProtocolError, Result};
use crate::ids::PacketKind;
use crate::version::ProtocolVersion;

pub mod actor_property;
pub mod camera;
mod assist_registry;
pub mod crafting;
pub mod feedback;
pub mod forms;
pub mod handshake;
pub mod inventory;
pub mod items;
pub mod map;
pub mod misc;
pub mod player;
pub mod resource_pack;
pub mod session;
pub mod start_game;
pub mod subchunk;
pub mod text;
pub mod virtual_container;
pub mod world;

pub use actor_property::*;
pub use camera::*;
pub use assist_registry::*;
pub use crafting::*;
pub use feedback::*;
pub use forms::*;
pub use handshake::*;
pub use inventory::*;
pub use items::*;
pub use map::*;
pub use misc::*;
pub use player::*;
pub use resource_pack::*;
pub use session::*;
pub use start_game::*;
pub use subchunk::*;
pub use text::*;
pub use virtual_container::*;
pub use world::*;

/// Encode/decode of one packet payload (without the packet header).
pub trait PacketBody: Sized {
    fn encode(&self, w: &mut Writer, version: ProtocolVersion) -> Result<()>;
    fn decode(r: &mut Reader<'_>, version: ProtocolVersion) -> Result<Self>;
}

/// The varuint32 in front of every packet: `id | sender_sub_client << 10 | target_sub_client << 12`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PacketHeader {
    pub id: u32,
    pub sender_sub_client: u8,
    pub target_sub_client: u8,
}

impl PacketHeader {
    pub fn new(id: u32) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }

    pub fn encode(&self, w: &mut Writer) {
        w.var_u32(
            (self.id & 0x3FF)
                | (u32::from(self.sender_sub_client & 3) << 10)
                | (u32::from(self.target_sub_client & 3) << 12),
        );
    }

    pub fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let v = r.var_u32()?;
        Ok(Self {
            id: v & 0x3FF,
            sender_sub_client: ((v >> 10) & 3) as u8,
            target_sub_client: ((v >> 12) & 3) as u8,
        })
    }
}

macro_rules! packets {
    ($($name:ident),* $(,)?) => {
        /// A decoded packet. Packets this crate has no struct for (or whose ID the negotiated
        /// version does not define) are kept as [`Packet::Unknown`] and can simply be skipped.
        #[derive(Debug, Clone, PartialEq)]
        #[non_exhaustive]
        #[allow(clippy::large_enum_variant)]
        pub enum Packet {
            $($name($name),)*
            Unknown { id: u32, payload: Vec<u8> },
        }

        impl Packet {
            /// The kind of a known packet.
            pub fn kind(&self) -> Option<PacketKind> {
                match self {
                    $(Packet::$name(_) => Some(PacketKind::$name),)*
                    Packet::Unknown { .. } => None,
                }
            }

            fn decode_kind(kind: PacketKind, r: &mut Reader<'_>, v: ProtocolVersion) -> Result<Packet> {
                match kind {
                    $(PacketKind::$name => Ok(Packet::$name(<$name as PacketBody>::decode(r, v)?)),)*
                }
            }

            fn encode_body(&self, w: &mut Writer, v: ProtocolVersion) -> Result<()> {
                match self {
                    $(Packet::$name(p) => p.encode(w, v),)*
                    Packet::Unknown { payload, .. } => {
                        w.raw(payload);
                        Ok(())
                    }
                }
            }
        }

        $(impl From<$name> for Packet {
            fn from(p: $name) -> Self { Packet::$name(p) }
        })*
    };
}

packets! {
    Login, PlayStatus, ServerToClientHandshake, ClientToServerHandshake, Disconnect,
    ResourcePacksInfo, ResourcePackStack, ResourcePackClientResponse,
    ResourcePackDataInfo, ResourcePackChunkData, ResourcePackChunkRequest, SetPlayerFurnaceOptions, GuiDataPickItem, Text, GameRulesChanged, BlockPickRequest, ActorPickRequest, SetDifficulty, SetSpawnPosition, SetTime, StartGame, CraftingData, UnlockedRecipes,
    AddPlayer, AddActor, RemoveActor, AddItemActor, TakeItemActor, MoveActorAbsolute, MovePlayer,
    SetActorData, SetActorMotion, Animate, Respawn, ChangeDimension, ContainerOpen, VirtualContainerOpen, VirtualContainerClose, ContainerSetData, LevelChunk, PlayerList, PlayerSkin,
    UpdateBlock, BlockActorData, StructureBlockUpdate, StructureTemplateDataRequest, StructureTemplateDataResponse, LevelEvent, LevelEventGeneric, LevelSoundEvent, BlockEvent, ActorEvent, MobEffect, UpdateAttributes, MobArmorEquipment,
    SetPlayerGameType, RequestChunkRadius, ChunkRadiusUpdated, PlaySound, StopSound, OpenSign, SetTitle,
    SetLocalPlayerAsInitialised, AvailableActorIdentifiers, NetworkChunkPublisherUpdate,
    BiomeDefinitionList, ClientCacheStatus, CompletedUsingItem, NetworkSettings, PlayerAuthInput,
    CreativeContent, CorrectPlayerMovePrediction, ItemRegistry, DimensionData, UpdateAbilities,
    DeathInfo, RequestNetworkSettings, JigsawStructureData, VoxelShapes, Chat, PlayerAction,
    InventoryTransaction, MobEquipment, PlayerHotbar, ContainerClose, InventoryContent, InventorySlot,
    ContainerRegistryCleanup,
    AvailableCommands, CommandRequest, ItemStackRequest, ItemStackResponse, UpdateTrade, UpdateEquip, BossEvent,
    PlayerEnchantOptions, SetActorLink, AddPainting, ClientBoundMapItemData, MapInfoRequest,
    PositionTrackingDBServerBroadcast, PositionTrackingDBClientRequest, MapCreateLockedCopy,
    CurrentStructureFeature,
    BookEdit, LecternUpdate, CommandBlockUpdate,
    RemoveObjective, SetDisplayObjective, SetScore, PlayerStartItemCooldown,
    ModalFormRequest, ModalFormResponse, ToastRequest, Emote, SpawnParticleEffect, ToggleCrafterSlotRequest, Transfer,
    ClientboundCloseForm, CameraPresets, CameraInstruction, CameraAimAssist, ClientCameraAimAssist,
    CameraAimAssistPresets, CameraAimAssistActorPriority,
    Interact, AnvilDamage, SettingsCommand, RequestAbility, RequestPermissions, PacketViolationWarning, ServerboundLoadingScreen, ServerboundDiagnostics, SetPlayerInventoryOptions, UpdateClientOptions, ClientMovementPredictionSync, EmoteList, ClientCacheBlobStatus, ClientCacheMissResponse, TickingAreasLoadStatus, NetworkStackLatency, ServerSettingsRequest, ServerboundCursorItemDrag, ServerboundStonecutterSetRecipe, PlayerToggleArmorVisibilityRequest, SetDefaultGameType, SetCommandsEnabled, UpdateAdventureSettings, UpdatePlayerGameType, TrimData, RecordStarted, ShowCredits, CameraShake, PlayerFog, OnScreenTextureAnimation, AnimateEntity, SetLastHurtBy, HurtArmor, SetHealth, SpawnExperienceOrb, MovementEffect, SetHud, PlayerLocation, UpdateClientInputLocks, MotionPredictionHints, UpdateSoftEnum, SimpleEvent,
    CommandOutput, PlayerArmorDamage, ChangeMobProperty, PlayerUpdateEntityOverrides, SyncActorProperty, UpdateBlockSynced, MoveActorDelta, SetScoreboardIdentity, ServerSettingsResponse, SyncWorldClocks,
    ClientboundStonecutterSetRecipe,
    UpdateSubChunkBlocks, SubChunk, SubChunkRequest,
    AddVolumeEntity, RemoveVolumeEntity,
}

impl Packet {
    /// Decode one packet (header and payload) as found inside a batch. Trailing bytes after a
    /// known packet are ignored, because vanilla appends fields between versions; use
    /// [`Packet::decode_strict`] to reject them. IDs without a struct become [`Packet::Unknown`].
    pub fn decode(bytes: &[u8], version: ProtocolVersion) -> Result<(PacketHeader, Packet)> {
        Self::decode_inner(bytes, version, false)
    }

    /// Like [`Packet::decode`] but fails on unread trailing bytes (used by the round-trip tests).
    pub fn decode_strict(bytes: &[u8], version: ProtocolVersion) -> Result<(PacketHeader, Packet)> {
        Self::decode_inner(bytes, version, true)
    }

    fn decode_inner(
        bytes: &[u8],
        version: ProtocolVersion,
        strict: bool,
    ) -> Result<(PacketHeader, Packet)> {
        let mut r = Reader::new(bytes);
        let header = PacketHeader::decode(&mut r)?;
        let Some(kind) = PacketKind::from_id(header.id, version) else {
            let payload = r.rest().to_vec();
            return Ok((
                header,
                Packet::Unknown {
                    id: header.id,
                    payload,
                },
            ));
        };
        let packet = Self::decode_kind(kind, &mut r, version)?;
        if strict && !r.is_empty() {
            return Err(ProtocolError::TrailingBytes(r.remaining()));
        }
        Ok((header, packet))
    }

    /// Encode header (sub-client 0) and payload, ready to be put into a batch.
    pub fn encode(&self, version: ProtocolVersion) -> Result<Vec<u8>> {
        self.encode_with_header(version, 0, 0)
    }

    pub fn encode_with_header(
        &self,
        version: ProtocolVersion,
        sender_sub_client: u8,
        target_sub_client: u8,
    ) -> Result<Vec<u8>> {
        let id = match self {
            Packet::Unknown { id, .. } => *id,
            known => {
                let kind = known.kind().ok_or(ProtocolError::InvalidValue {
                    what: "packet kind",
                    value: -1,
                })?;
                kind.id(version).ok_or(ProtocolError::UnsupportedPacket(
                    kind.name(),
                    version.number(),
                ))?
            }
        };
        let mut w = Writer::new();
        PacketHeader {
            id,
            sender_sub_client,
            target_sub_client,
        }
        .encode(&mut w);
        self.encode_body(&mut w, version)?;
        Ok(w.into_inner())
    }
}
