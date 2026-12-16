//! Packet IDs, one table per protocol version.
//!
//! [`BASE_IDS`] is the oldest supported version. Each later version lists only what it adds,
//! changes or removes (see [`VERSION_DELTAS`]); lookups apply the deltas in order.

use crate::version::ProtocolVersion;

macro_rules! packet_kinds {
    ($($kind:ident),* $(,)?) => {
        /// Every packet this crate knows by name.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum PacketKind { $($kind),* }
        impl PacketKind {
            pub const ALL: &'static [PacketKind] = &[$(PacketKind::$kind),*];
            pub fn name(self) -> &'static str {
                match self { $(PacketKind::$kind => stringify!($kind)),* }
            }
        }
    };
}

packet_kinds! {
    Login, PlayStatus, ServerToClientHandshake, ClientToServerHandshake, Disconnect,
    ResourcePacksInfo, ResourcePackStack, ResourcePackClientResponse,
    ResourcePackDataInfo, ResourcePackChunkData, ResourcePackChunkRequest, SetPlayerFurnaceOptions, GuiDataPickItem, Text, GameRulesChanged, BlockPickRequest, ActorPickRequest, SetDifficulty, SetSpawnPosition, SetTime, StartGame,
    AddPlayer, AddActor, RemoveActor, AddItemActor, TakeItemActor, MoveActorAbsolute, MovePlayer,
    SetActorData, SetActorMotion, Animate, Respawn, ChangeDimension, ContainerOpen, VirtualContainerOpen, VirtualContainerClose, ContainerSetData, LevelChunk, PlayerList, PlayerSkin,
    UpdateBlock, BlockActorData, StructureBlockUpdate, StructureTemplateDataRequest, StructureTemplateDataResponse, LevelEvent, LevelEventGeneric, LevelSoundEvent, BlockEvent, ActorEvent, MobEffect, UpdateAttributes, MobArmorEquipment,
    SetPlayerGameType, RequestChunkRadius, ChunkRadiusUpdated, PlaySound, StopSound, OpenSign, SetTitle,
    SetLocalPlayerAsInitialised, AvailableActorIdentifiers, NetworkChunkPublisherUpdate,
    BiomeDefinitionList, ClientCacheStatus, CompletedUsingItem, NetworkSettings, PlayerAuthInput,
    CreativeContent, CraftingData, UnlockedRecipes, CorrectPlayerMovePrediction, ItemRegistry, DimensionData, UpdateAbilities,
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

/// IDs of the oldest supported version (2225 / 1.26.60).
pub const BASE_IDS: &[(PacketKind, u32)] = &[
    (PacketKind::Login, 1),
    (PacketKind::PlayStatus, 2),
    (PacketKind::ServerToClientHandshake, 3),
    (PacketKind::ClientToServerHandshake, 4),
    (PacketKind::Disconnect, 5),
    (PacketKind::ResourcePacksInfo, 6),
    (PacketKind::ResourcePackStack, 7),
    (PacketKind::ResourcePackClientResponse, 8),
    (PacketKind::Text, 9),
    (PacketKind::SetTime, 10),
    (PacketKind::BlockPickRequest, 34),
    (PacketKind::ActorPickRequest, 35),
    (PacketKind::GameRulesChanged, 72),
    (PacketKind::SetDifficulty, 60),
    (PacketKind::SetSpawnPosition, 43),
    (PacketKind::StartGame, 11),
    (PacketKind::AddPlayer, 12),
    (PacketKind::AddActor, 13),
    (PacketKind::RemoveActor, 14),
    (PacketKind::AddItemActor, 15),
    (PacketKind::TakeItemActor, 17),
    (PacketKind::MoveActorAbsolute, 18),
    (PacketKind::MovePlayer, 19),
    (PacketKind::UpdateBlock, 21),
    (PacketKind::LevelEvent, 25),
    (PacketKind::LevelEventGeneric, 124),
    (PacketKind::LevelSoundEvent, 123),
    (PacketKind::BlockEvent, 26),
    (PacketKind::ActorEvent, 27),
    (PacketKind::MobEffect, 28),
    (PacketKind::InventoryTransaction, 30),
    (PacketKind::MobEquipment, 31),
    (PacketKind::PlayerHotbar, 48),
    (PacketKind::MobArmorEquipment, 32),
    (PacketKind::PlayerAction, 36),
    (PacketKind::UpdateAttributes, 29),
    (PacketKind::SetActorData, 39),
    (PacketKind::SetActorMotion, 40),
    (PacketKind::SetActorLink, 41),
    (PacketKind::AddPainting, 22),
    (PacketKind::ClientBoundMapItemData, 67),
    (PacketKind::MapInfoRequest, 68),
    (PacketKind::CurrentStructureFeature, 314),
    (PacketKind::MapCreateLockedCopy, 131),
    (PacketKind::PositionTrackingDBServerBroadcast, 153),
    (PacketKind::PositionTrackingDBClientRequest, 154),
    (PacketKind::Animate, 44),
    (PacketKind::Respawn, 45),
    (PacketKind::ChangeDimension, 61),
    (PacketKind::ContainerOpen, 46),
    (PacketKind::ContainerSetData, 51),
    (PacketKind::ContainerClose, 47),
    (PacketKind::InventoryContent, 49),
    (PacketKind::InventorySlot, 50),
    (PacketKind::ContainerRegistryCleanup, 317),
    (PacketKind::CraftingData, 52),
    (PacketKind::UnlockedRecipes, 199),
    (PacketKind::BlockActorData, 56),
    (PacketKind::StructureBlockUpdate, 90),
    (PacketKind::StructureTemplateDataRequest, 132),
    (PacketKind::StructureTemplateDataResponse, 133),
    (PacketKind::LevelChunk, 58),
    (PacketKind::SetPlayerGameType, 62),
    (PacketKind::PlayerList, 63),
    (PacketKind::AvailableCommands, 76),
    (PacketKind::CommandRequest, 77),
    (PacketKind::CommandBlockUpdate, 78),
    (PacketKind::UpdateTrade, 80),
    (PacketKind::UpdateEquip, 81),
    (PacketKind::RequestChunkRadius, 69),
    (PacketKind::ChunkRadiusUpdated, 70),
    (PacketKind::GuiDataPickItem, 54),
    (PacketKind::ResourcePackDataInfo, 82),
    (PacketKind::ResourcePackChunkData, 83),
    (PacketKind::ResourcePackChunkRequest, 84),
    (PacketKind::Transfer, 85),
    (PacketKind::ClientboundCloseForm, 310),
    (PacketKind::CameraPresets, 198),
    (PacketKind::CameraInstruction, 300),
    (PacketKind::CameraAimAssist, 316),
    (PacketKind::CameraAimAssistPresets, 320),
    (PacketKind::ClientCameraAimAssist, 321),
    (PacketKind::CameraAimAssistActorPriority, 339),
    (PacketKind::PlaySound, 86),
    (PacketKind::StopSound, 87),
    (PacketKind::ToggleCrafterSlotRequest, 306),
    (PacketKind::SpawnParticleEffect, 118),
    (PacketKind::BookEdit, 97),
    (PacketKind::LecternUpdate, 125),
    (PacketKind::OpenSign, 303),
    (PacketKind::SetTitle, 88),
    (PacketKind::BossEvent, 74),
    (PacketKind::RemoveObjective, 106),
    (PacketKind::SetDisplayObjective, 107),
    (PacketKind::SetScore, 108),
    (PacketKind::PlayerStartItemCooldown, 176),
    (PacketKind::ModalFormRequest, 100),
    (PacketKind::ModalFormResponse, 101),
    (PacketKind::Emote, 138),
    (PacketKind::ToastRequest, 186),
    (PacketKind::PlayerSkin, 93),
    (PacketKind::SetLocalPlayerAsInitialised, 113),
    (PacketKind::AvailableActorIdentifiers, 119),
    (PacketKind::NetworkChunkPublisherUpdate, 121),
    (PacketKind::BiomeDefinitionList, 122),
    (PacketKind::ClientCacheStatus, 129),
    (PacketKind::CompletedUsingItem, 142),
    (PacketKind::NetworkSettings, 143),
    (PacketKind::PlayerAuthInput, 144),
    (PacketKind::PlayerEnchantOptions, 146),
    (PacketKind::CreativeContent, 145),
    (PacketKind::ItemStackRequest, 147),
    (PacketKind::ItemStackResponse, 148),
    (PacketKind::CorrectPlayerMovePrediction, 161),
    (PacketKind::ItemRegistry, 162),
    (PacketKind::DimensionData, 180),
    (PacketKind::UpdateAbilities, 187),
    (PacketKind::DeathInfo, 189),
    (PacketKind::RequestNetworkSettings, 193),
    (PacketKind::JigsawStructureData, 313),
    (PacketKind::VoxelShapes, 337),
    (PacketKind::Interact, 33),
    (PacketKind::AnvilDamage, 141),
    (PacketKind::SettingsCommand, 140),
    (PacketKind::RequestAbility, 184),
    (PacketKind::RequestPermissions, 185),
    (PacketKind::PacketViolationWarning, 156),
    (PacketKind::ServerboundLoadingScreen, 312),
    (PacketKind::ServerboundDiagnostics, 315),
    (PacketKind::SetPlayerInventoryOptions, 307),
    (PacketKind::UpdateClientOptions, 323),
    (PacketKind::ClientMovementPredictionSync, 322),
    (PacketKind::EmoteList, 152),
    (PacketKind::ClientCacheBlobStatus, 135),
    (PacketKind::ClientCacheMissResponse, 136),
    (PacketKind::TickingAreasLoadStatus, 179),
    (PacketKind::NetworkStackLatency, 115),
    (PacketKind::ServerSettingsRequest, 102),
    (PacketKind::ServerboundCursorItemDrag, 358),
    (PacketKind::ServerboundStonecutterSetRecipe, 354),
    (PacketKind::ClientboundStonecutterSetRecipe, 355),
    (PacketKind::SetDefaultGameType, 105),
    (PacketKind::SetCommandsEnabled, 59),
    (PacketKind::UpdateAdventureSettings, 188),
    (PacketKind::UpdatePlayerGameType, 151),
    (PacketKind::TrimData, 302),
    (PacketKind::SetPlayerFurnaceOptions, 351),
    (PacketKind::RecordStarted, 352),
    (PacketKind::ShowCredits, 75),
    (PacketKind::CameraShake, 159),
    (PacketKind::PlayerFog, 160),
    (PacketKind::OnScreenTextureAnimation, 130),
    (PacketKind::AnimateEntity, 158),
    (PacketKind::SetLastHurtBy, 96),
    (PacketKind::HurtArmor, 38),
    (PacketKind::SetHealth, 42),
    (PacketKind::SpawnExperienceOrb, 66),
    (PacketKind::MovementEffect, 318),
    (PacketKind::SetHud, 308),
    (PacketKind::PlayerLocation, 326),
    (PacketKind::UpdateClientInputLocks, 196),
    (PacketKind::MotionPredictionHints, 157),
    (PacketKind::UpdateSoftEnum, 114),
    (PacketKind::SimpleEvent, 64),
    (PacketKind::CommandOutput, 79),
    (PacketKind::PlayerArmorDamage, 149),
    (PacketKind::SyncActorProperty, 165),
    (PacketKind::AddVolumeEntity, 166),
    (PacketKind::RemoveVolumeEntity, 167),
    (PacketKind::ChangeMobProperty, 182),
    (PacketKind::PlayerUpdateEntityOverrides, 325),
    (PacketKind::UpdateBlockSynced, 110),
    (PacketKind::MoveActorDelta, 111),
    (PacketKind::SetScoreboardIdentity, 112),
    (PacketKind::ServerSettingsResponse, 103),
    (PacketKind::SyncWorldClocks, 344),
    (PacketKind::UpdateSubChunkBlocks, 172),
    (PacketKind::SubChunk, 174),
    (PacketKind::SubChunkRequest, 175),
];

/// What a version adds or changes relative to the previous one, and what it removes.
pub struct VersionDelta {
    pub version: ProtocolVersion,
    pub set: &'static [(PacketKind, u32)],
    pub removed: &'static [PacketKind],
}

/// Deltas in ascending version order. A new version with no ID changes still needs no row.
pub const VERSION_DELTAS: &[VersionDelta] = &[VersionDelta {
    version: ProtocolVersion::V2259,
    // 2259 registers the signed `Chat` packet (361) and the armor visibility request (364),
    // and introduces the session-based virtual screen lifecycle (366–367).
    // It also removes the legacy volume entity packets (166–167).
    set: &[
        (PacketKind::Chat, 361),
        (PacketKind::PlayerToggleArmorVisibilityRequest, 364),
        (PacketKind::VirtualContainerOpen, 366),
        (PacketKind::VirtualContainerClose, 367),
    ],
    removed: &[PacketKind::AddVolumeEntity, PacketKind::RemoveVolumeEntity],
}];

impl PacketKind {
    /// The ID in the oldest supported version. Only meaningful for packets that exist there
    /// (everything handled before version negotiation does).
    pub fn base_id(self) -> u32 {
        BASE_IDS
            .iter()
            .find(|(k, _)| *k == self)
            .map_or(0, |(_, id)| *id)
    }

    /// The ID of this packet in `version`, or `None` if the version has no such packet.
    pub fn id(self, version: ProtocolVersion) -> Option<u32> {
        let mut id = BASE_IDS.iter().find(|(k, _)| *k == self).map(|(_, id)| *id);
        for delta in VERSION_DELTAS.iter().filter(|d| d.version <= version) {
            if delta.removed.contains(&self) {
                id = None;
            }
            if let Some((_, new)) = delta.set.iter().find(|(k, _)| *k == self) {
                id = Some(*new);
            }
        }
        id
    }

    /// Reverse lookup: which packet has `id` in `version`.
    pub fn from_id(id: u32, version: ProtocolVersion) -> Option<PacketKind> {
        PacketKind::ALL
            .iter()
            .copied()
            .find(|k| k.id(version) == Some(id))
    }
}

/// The complete ID table of a version, sorted by ID. Handy for documentation and tests.
pub fn table(version: ProtocolVersion) -> Vec<(u32, PacketKind)> {
    let mut v: Vec<_> = PacketKind::ALL
        .iter()
        .filter_map(|k| k.id(version).map(|id| (id, *k)))
        .collect();
    v.sort_by_key(|(id, _)| *id);
    v
}
