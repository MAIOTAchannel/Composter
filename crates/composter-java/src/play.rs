//! The play state: one task per player multiplexing socket reads, core updates and keep-alives.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use composter_core::session::{
    BorderUpdate, ChickenVariant, ClientAction, EntityKind, EntitySpawn, EntityStatus,
    EquipmentSlot, Face, GameMode, HOTBAR_SLOTS, Hand, JoinInfo, MobState, OFFHAND_SLOT,
    PlayerListEntry, Position, Rotation, Sidebar, Slot, ViewUpdate,
};
use composter_java_protocol::codec::{
    BlockPos as WireBlockPos, ChunkPos as WireChunkPos, Component, GameProfileProperty, Identifier,
};
use composter_java_protocol::generated::registries;
use composter_java_protocol::packets::ServerboundPacket;
use composter_java_protocol::packets::play::clientbound::{
    AddEntity, AddTransientBlock, Animate, AwardStats, BlockChangedAck, BlockDestruction, BlockEntityData, BlockEvent,
    BlockUpdate, BossEvent, BossEventAction, ChangeDifficulty, ChunkBatchFinished, ChunkBatchStart,
    ClearTitles, ClockUpdate, CommandSuggestions, Cooldown, Disconnect, EntityDataValue,
    ChunksBiomes, MinecartStep, MoveMinecartAlongTrack, ProjectilePower, EntityEvent, EntityPositionSync, Explode, SectionBlocksUpdate, MoveEntityPos, MoveEntityPosRot, MoveEntityRot, TeleportEntity, VecDelta, ForgetLevelChunk, GameEvent, GameRuleValues,
    HurtAnimation, InitializeBorder, KeepAlive, LevelChunkWithLight, LevelEvent, LevelParticles,
    LightUpdate, Login, MoveVehicle, OpenBook, OpenSignEditor, PlayerAbilities, PlayerCombatEnd, PlayerCombatEnter, PlayerCombatKill,
    PlayerInfoEntry, PlayerInfoRemove, PlayerInfoUpdate, PlayerPosition, PlayerRotation, RemoveEntities,
    RemoveMobEffect, ResetScore, Respawn, RotateHead, SetActionBarText, SetBorderCenter,
    SetBorderLerpSize, SetBorderSize, SetBorderWarningDelay, SetBorderWarningDistance, SetCamera,
    SetChunkCacheCenter, SetChunkCacheRadius, SetDefaultSpawnPosition, SetDisplayObjective,
    SetEntityData, SetEntityLink, SetEntityMotion, SetEquipment, SetExperience, SetHealth,
    SetHeldSlot, SetObjective, SetPassengers, SetPlayerTeam, SetScore, SetSimulationDistance,
    SetSubtitleText, SetTime, SetTitleText, SetTitlesAnimation, Sound, SoundEntity, StopSound, SwingAnimation,
    SystemChat, TabList, TakeItemEntity, TeamParameters, UpdateAttributeModifiers,
    UpdateAttributes, UpdateMobEffect, player_info_action,
};
use composter_java_protocol::packets::play::{
    self, EffectDetails, SpawnInfo, client_command, entity_data, entity_event, entity_type,
    equipment_slot, game_event, hand, level_event, pack_degrees, particle_type, player_action,
    player_command, pose, respawn_flags, swing,
};
use composter_world::gamerules::{Rule, RuleValue};
use composter_world::{BlockPos, BlockState, Dimension};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, MissedTickBehavior};

use crate::chunk_data::{encode_chunk_in, encode_light_in};
use crate::chunk_sender::{ChunkSender, ChunkState};
/// `minecraft:attribute` registry id of `max_health`.
const ATTRIBUTE_MAX_HEALTH: i32 = 23;
/// `minecraft:entity_type` registry id of `area_effect_cloud`.
const ENTITY_TYPE_AREA_EFFECT_CLOUD: i32 = 3;

use crate::conn::{Conn, ConnError};
use crate::inventory::{
    InventoryMirror, SlotPacket, creative_menu_slot, item_from_untrusted, item_to_wire,
};

const TIMEOUT_MESSAGE: &str = "Timed out";
/// multiplayer.disconnect.chat_validation_failed.
const CHAT_VALIDATION_FAILED: &str = "Chat message validation failure";
const SERVER_CLOSED: &str = "Server closed";
/// Chunk batches are paced per game tick, like vanilla's `PlayerChunkSender`.
const CHUNK_TICK: Duration = Duration::from_millis(50);
const TOO_MANY_ACTIONS: &str = "Too many packets";
/// Reserved [`ClientAction::Sync`] token for inventory/container resynchronization.
const INV_SYNC_TOKEN: u64 = u64::MAX;
/// Scoreboard objective name used for [`ViewUpdate::Sidebar`].
const SIDEBAR_OBJECTIVE: &str = "mcs_sb";
/// Dropped item position quantization resolution (1/64 block) to skip tiny sliding deltas.
const ITEM_POS_SCALE: f64 = 64.0;

/// Keep-alive bookkeeping, mirroring `ServerCommonPacketListenerImpl`: one challenge at a time,
/// answered before the next interval elapses.
#[derive(Debug, Default)]
struct KeepAliveState {
    pending: Option<i64>,
}

enum KeepAliveEvent {
    Send(i64),
    TimedOut,
}

impl KeepAliveState {
    fn on_interval(&mut self, now_millis: i64) -> KeepAliveEvent {
        if self.pending.is_some() {
            KeepAliveEvent::TimedOut
        } else {
            self.pending = Some(now_millis);
            KeepAliveEvent::Send(now_millis)
        }
    }

    /// False when the answer does not match an outstanding challenge.
    fn on_answer(&mut self, id: i64) -> bool {
        if self.pending == Some(id) {
            self.pending = None;
            true
        } else {
            false
        }
    }
}

/// Teleport confirmation: client movement is ignored while a teleport is unconfirmed.
#[derive(Debug, Default)]
struct Teleports {
    next_id: i32,
    awaiting: Option<i32>,
}

impl Teleports {
    fn start(&mut self) -> i32 {
        self.next_id = self.next_id.wrapping_add(1);
        self.awaiting = Some(self.next_id);
        self.next_id
    }

    fn confirm(&mut self, id: i32) {
        if self.awaiting == Some(id) {
            self.awaiting = None;
        }
    }

    fn accepts_movement(&self) -> bool {
        self.awaiting.is_none()
    }
}

/// Acknowledgement of predicted block changes (`block_changed_ack`).
///
/// Vanilla sends the acknowledgement for the highest sequence number at the start of the next
/// server tick, after the corrections of that sequence were sent. Here the corrections come
/// from the core, so a [`ClientAction::Sync`] barrier is sent after the block actions and the
/// acknowledgement is written when the core answers it. One barrier is in flight at a time;
/// sequences that arrive meanwhile are covered by the next one.
#[derive(Debug, Default)]
struct BlockAcks {
    next_token: u64,
    /// Highest sequence not yet covered by a barrier.
    pending: Option<i32>,
    /// The barrier on its way to the core and the sequence it acknowledges.
    in_flight: Option<(u64, i32)>,
}

impl BlockAcks {
    /// Records a sequence. Returns the barrier token to send, if none is in flight.
    fn on_sequence(&mut self, sequence: i32) -> Option<u64> {
        self.pending = Some(self.pending.map_or(sequence, |p| p.max(sequence)));
        self.start()
    }

    fn start(&mut self) -> Option<u64> {
        if self.in_flight.is_some() {
            return None;
        }
        let sequence = self.pending.take()?;
        let token = self.next_token;
        self.next_token += 1;
        self.in_flight = Some((token, sequence));
        Some(token)
    }

    /// The barrier `token` could not be handed to the core. Takes the sequence it covered back
    /// so no state is left in which no barrier is ever sent again (the caller disconnects the
    /// client in this case, but the tracker must not depend on that).
    fn abort(&mut self, token: u64) {
        if let Some((t, sequence)) = self.in_flight
            && t == token
        {
            self.in_flight = None;
            self.pending = Some(self.pending.map_or(sequence, |p| p.max(sequence)));
        }
    }

    /// The core answered a barrier: the sequence to acknowledge now, and the next barrier to
    /// send. Unknown tokens are ignored.
    fn on_synced(&mut self, token: u64) -> (Option<i32>, Option<u64>) {
        match self.in_flight {
            Some((t, sequence)) if t == token => {
                self.in_flight = None;
                (Some(sequence), self.start())
            }
            _ => (None, None),
        }
    }
}

/// Hands an action to the core without blocking. `Some(reason)`: the client must be kicked.
/// The creeper-only entity data of a mob (nothing for other species).
fn creeper_data(mob: &composter_core::session::MobState) -> Vec<(u8, EntityDataValue)> {
    if let Some(phase) = mob.dragon_phase {
        return vec![(
            entity_data::DRAGON_PHASE,
            EntityDataValue::Int(i32::from(phase)),
        )];
    }
    let name = mob_entity_name(mob);
    let Some(c) = mob.creeper else {
        return Vec::new();
    };
    let mut items = Vec::new();
    let mut push = |field: &str, value: EntityDataValue| {
        if let Some(a) = composter_data::entity_data::find(name, "Creeper", field) {
            items.push((a.id, value));
        }
    };
    push(
        "DATA_SWELL_DIR",
        EntityDataValue::Int(i32::from(c.swell_dir)),
    );
    push("DATA_IS_POWERED", EntityDataValue::Boolean(c.powered));
    push("DATA_IS_IGNITED", EntityDataValue::Boolean(c.ignited));
    items
}

/// Registry name of the entity type of a mob.
fn mob_entity_name(mob: &MobState) -> &'static str {
    composter_data::entities::name(mob.kind).unwrap_or("")
}

/// AbstractBoat uses the same boolean fields for all wood variants and rafts.
fn paddle_data(entity_id: i32, left: bool, right: bool) -> SetEntityData {
    use composter_java_protocol::generated::entity_data::accessor::abstract_boat as boat;
    SetEntityData {
        entity_id,
        items: vec![
            (boat::DATA_ID_PADDLE_LEFT, EntityDataValue::Boolean(left)),
            (boat::DATA_ID_PADDLE_RIGHT, EntityDataValue::Boolean(right)),
        ],
    }
}

/// The baby flag of a mob, at the index its entity class declares it at (`AgeableMob` 16,
/// `Zombie` 16, `Piglin` 17, `Zoglin` 16); nothing for species without one.
fn baby_data(mob: &MobState) -> Option<(u8, EntityDataValue)> {
    let accessor = composter_data::entity_data::find_field(mob_entity_name(mob), "DATA_BABY_ID")?;
    Some((accessor.id, EntityDataValue::Boolean(mob.baby)))
}

/// The arm state of a mob: the living "using item" flag (a drawn bow), the mob "aggressive"
/// flag (arms raised) and the pillager's crossbow charging flag. `always` also writes the
/// cleared values (an update after the state ended).
fn pose_data(mob: &MobState, always: bool) -> Vec<(u8, EntityDataValue)> {
    let mut items = Vec::new();
    let name = mob_entity_name(mob);
    if mob.pose.using_item || always {
        items.push((
            entity_data::LIVING_FLAGS,
            EntityDataValue::Byte(if mob.pose.using_item {
                entity_data::LIVING_FLAG_USING
            } else {
                0
            }),
        ));
    }
    if (mob.pose.aggressive || always)
        && let Some(a) = composter_data::entity_data::find_field(name, "DATA_MOB_FLAGS_ID")
    {
        items.push((
            a.id,
            EntityDataValue::Byte(if mob.pose.aggressive { 4 } else { 0 }),
        ));
    }
    if (mob.pose.charging_crossbow || always)
        && let Some(a) = composter_data::entity_data::find(name, "Pillager", "IS_CHARGING_CROSSBOW")
    {
        items.push((a.id, EntityDataValue::Boolean(mob.pose.charging_crossbow)));
    }
    if let Some(a) = composter_data::entity_data::find(name, "Warden", "CLIENT_ANGER_LEVEL") {
        if mob.pose.warden_pose != 0 || always {
            items.push((
                entity_data::POSE,
                EntityDataValue::Pose(i32::from(mob.pose.warden_pose)),
            ));
        }
        items.push((a.id, EntityDataValue::Int(mob.pose.anger_level)));
    }
    items
}

/// `Entity.DATA_CUSTOM_NAME` and `DATA_CUSTOM_NAME_VISIBLE`. A spawn only writes the values that
/// differ from the defaults (no name, hidden); an update (`always`) writes both.
fn custom_name_data(
    name: Option<&composter_nbt::Tag>,
    visible: bool,
    always: bool,
) -> Vec<(u8, EntityDataValue)> {
    let mut items = Vec::new();
    if name.is_some() || always {
        items.push((
            entity_data::CUSTOM_NAME,
            EntityDataValue::OptionalComponent(name.cloned()),
        ));
    }
    if visible || always {
        items.push((
            entity_data::CUSTOM_NAME_VISIBLE,
            EntityDataValue::Boolean(visible),
        ));
    }
    items
}

/// Entity data written when a mob becomes visible.
fn mob_spawn_data(mob: &MobState) -> Vec<(u8, EntityDataValue)> {
    let mut items = vec![(
        entity_data::LIVING_HEALTH,
        EntityDataValue::Float(mob.health),
    )];
    items.extend(custom_name_data(
        mob.custom_name.as_ref(),
        mob.name_visible,
        false,
    ));
    if mob.baby {
        items.extend(baby_data(mob));
    }
    if mob.burning {
        items.push((entity_data::SHARED_FLAGS, EntityDataValue::Byte(1)));
    }
    if mob.ticks_frozen > 0 {
        items.push((
            entity_data::TICKS_FROZEN,
            EntityDataValue::Int(mob.ticks_frozen),
        ));
    }
    items.extend(species_entity_data(mob));
    items.extend(creeper_data(mob));
    items.extend(pose_data(mob, false));
    if let Some(variant) = mob.chicken_variant
        && let Some(a) =
            composter_data::entity_data::find(mob_entity_name(mob), "Chicken", "DATA_VARIANT_ID")
    {
        let variant = match variant {
            ChickenVariant::Temperate => registries::chicken_variant::TEMPERATE,
            ChickenVariant::Cold => registries::chicken_variant::COLD,
            ChickenVariant::Warm => registries::chicken_variant::WARM,
        };
        items.push((a.id, EntityDataValue::ChickenVariant(variant)));
    }
    items
}

/// Entity data of an arrow or trident.
fn shot_entity_data(
    state: &composter_core::session::ProjectileStateData,
    trident: bool,
) -> Vec<(u8, EntityDataValue)> {
    let mut items = vec![
        (
            entity_data::SHARED_FLAGS,
            EntityDataValue::Byte(if state.on_fire {
                entity_data::FLAG_ON_FIRE
            } else {
                0
            }),
        ),
        (
            entity_data::ARROW_FLAGS,
            EntityDataValue::Byte(u8::from(state.crit)),
        ),
        (
            entity_data::ARROW_PIERCE,
            EntityDataValue::Byte(state.pierce_level),
        ),
        (
            entity_data::ARROW_IN_GROUND,
            EntityDataValue::Boolean(state.in_ground),
        ),
    ];
    if trident && (state.loyalty > 0 || state.foil) {
        items.push((
            entity_data::TRIDENT_LOYALTY,
            EntityDataValue::Byte(state.loyalty),
        ));
        items.push((
            entity_data::TRIDENT_FOIL,
            EntityDataValue::Boolean(state.foil),
        ));
    }
    items
}

fn hanging_data(hanging: &composter_core::session::HangingSpawn) -> Vec<(u8, EntityDataValue)> {
    use composter_core::session::HangingAppearance;
    use composter_java_protocol::generated::entity_data::accessor as a;
    let direction = match hanging.facing {
        Face::Down => 0,
        Face::Up => 1,
        Face::North => 2,
        Face::South => 3,
        Face::West => 4,
        Face::East => 5,
    };
    let mut items = vec![(
        a::hanging_entity::DATA_DIRECTION,
        EntityDataValue::Direction(direction),
    )];
    match &hanging.kind {
        HangingAppearance::ItemFrame { item, rotation, .. } => {
            items.push((
                a::item_frame::DATA_ITEM,
                EntityDataValue::ItemStack(item.as_ref().map(|s| Box::new(item_to_wire(s)))),
            ));
            items.push((
                a::item_frame::DATA_ROTATION,
                EntityDataValue::Int(i32::from(*rotation)),
            ));
        }
        HangingAppearance::Painting { variant } => items.push((
            a::painting::DATA_PAINTING_VARIANT_ID,
            EntityDataValue::PaintingVariant(i32::from(*variant)),
        )),
        HangingAppearance::Cushion { color } => {
            items.clear();
            items.push((
                a::cushion::DATA_COLOR,
                EntityDataValue::DyeColor(i32::from(*color)),
            ));
        }
        HangingAppearance::ArmorStand(stand) => {
            items.clear();
            items.extend(armor_stand_data(stand));
        }
    }
    items
}

/// `ArmorStand` synched data: the flags byte and the six pose rotations.
fn armor_stand_data(stand: &composter_core::session::ArmorStandSpawn) -> Vec<(u8, EntityDataValue)> {
    use composter_java_protocol::generated::entity_data::accessor as a;
    let flags = u8::from(stand.small)
        | (u8::from(stand.show_arms) << 2)
        | (u8::from(stand.no_base_plate) << 3)
        | (u8::from(stand.marker) << 4);
    let pose = |index: usize| EntityDataValue::Rotations(stand.pose[index]);
    let mut items = custom_name_data(stand.custom_name.as_ref(), stand.name_visible, true);
    items.extend(vec![
        (
            entity_data::SHARED_FLAGS,
            EntityDataValue::Byte(u8::from(stand.on_fire) | (u8::from(stand.invisible) << 5)),
        ),
        (
            a::armor_stand::DATA_CLIENT_FLAGS,
            EntityDataValue::Byte(flags),
        ),
        (a::armor_stand::DATA_HEAD_POSE, pose(0)),
        (a::armor_stand::DATA_BODY_POSE, pose(1)),
        (a::armor_stand::DATA_LEFT_ARM_POSE, pose(2)),
        (a::armor_stand::DATA_RIGHT_ARM_POSE, pose(3)),
        (a::armor_stand::DATA_LEFT_LEG_POSE, pose(4)),
        (a::armor_stand::DATA_RIGHT_LEG_POSE, pose(5)),
    ]);
    items
}

/// `set_equipment` of everything an armor stand holds.
fn armor_stand_equipment(
    entity_id: i32,
    stand: &composter_core::session::ArmorStandSpawn,
) -> SetEquipment {
    let order = [
        (EquipmentSlot::MainHand, 0),
        (EquipmentSlot::OffHand, 1),
        (EquipmentSlot::Feet, 2),
        (EquipmentSlot::Legs, 3),
        (EquipmentSlot::Chest, 4),
        (EquipmentSlot::Head, 5),
    ];
    SetEquipment {
        entity_id,
        slots: order
            .iter()
            .map(|(slot, index)| {
                (
                    wire_equipment_slot(*slot),
                    stand.equipment[*index].as_ref().map(item_to_wire),
                )
            })
            .collect(),
    }
}

fn map_item_data(map: &composter_core::session::MapUpdate) -> play::clientbound::MapItemData {
    use composter_core::session::MapIconKind;
    use play::clientbound::{MapDecorationWire, MapItemData, MapPatchWire};
    MapItemData {
        map_id: map.map_id,
        scale: map.scale,
        locked: map.locked,
        decorations: map.icons.as_ref().map(|icons| {
            icons
                .iter()
                .map(|i| MapDecorationWire {
                    kind: match i.kind {
                        MapIconKind::Player => 0,
                        MapIconKind::Frame => 1,
                        MapIconKind::PlayerOffMap => 6,
                        MapIconKind::PlayerOffLimits => 7,
                        MapIconKind::Registry(id) => i32::from(id),
                    },
                    x: i.x,
                    y: i.y,
                    rotation: i.rotation,
                })
                .collect()
        }),
        patch: map.patch.as_ref().map(|p| MapPatchWire {
            start_x: p.start_x,
            start_y: p.start_y,
            width: p.width,
            height: p.height,
            colors: p.colors.clone(),
        }),
    }
}

fn wire_block_pos(pos: composter_world::BlockPos) -> composter_java_protocol::codec::BlockPos {
    composter_java_protocol::codec::BlockPos::new(pos.x, pos.y, pos.z)
}

/// The wire form of one core boss bar operation.
fn boss_event_action(update: &composter_core::session::BossBarUpdate) -> BossEventAction {
    use composter_core::session::BossBarUpdate as U;
    match update {
        U::Add {
            name,
            progress,
            color,
            overlay,
            darken_screen,
            play_music,
            create_fog,
        } => BossEventAction::Add {
            name: Component::from_legacy(name),
            progress: *progress,
            color: *color as i32,
            overlay: *overlay as i32,
            flags: u8::from(*darken_screen)
                | (u8::from(*play_music) << 1)
                | (u8::from(*create_fog) << 2),
        },
        U::Remove => BossEventAction::Remove,
        U::Progress(p) => BossEventAction::UpdateProgress(*p),
        U::Name(n) => BossEventAction::UpdateName(Component::from_legacy(n)),
    }
}

fn try_act(actions: &mpsc::Sender<ClientAction>, action: ClientAction) -> Option<String> {
    match actions.try_send(action) {
        Ok(()) => None,
        Err(mpsc::error::TrySendError::Full(_)) => Some(TOO_MANY_ACTIONS.to_string()),
        Err(mpsc::error::TrySendError::Closed(_)) => Some(SERVER_CLOSED.to_string()),
    }
}

/// Sends the barrier `token` of `acks`. On failure (queue full or core gone) the token is
/// handed back to the tracker and the client must be kicked with the returned reason, like
/// for any other action.
fn send_barrier(
    actions: &mpsc::Sender<ClientAction>,
    acks: &mut BlockAcks,
    token: u64,
) -> Option<String> {
    let failure = try_act(actions, ClientAction::Sync(token));
    if failure.is_some() {
        acks.abort(token);
    }
    failure
}

/// `Direction.from3DDataValue`: ids wrap around instead of failing.
fn face_from_id(id: i32) -> Face {
    match id.unsigned_abs() % 6 {
        0 => Face::Down,
        1 => Face::Up,
        2 => Face::North,
        3 => Face::South,
        4 => Face::West,
        _ => Face::East,
    }
}

fn core_pos(pos: WireBlockPos) -> BlockPos {
    BlockPos::new(pos.x, pos.y, pos.z)
}

fn hand_from_id(id: i32) -> Option<Hand> {
    match id {
        hand::MAIN_HAND => Some(Hand::Main),
        hand::OFF_HAND => Some(Hand::Off),
        _ => None,
    }
}

fn wire_equipment_slot(slot: EquipmentSlot) -> u8 {
    match slot {
        EquipmentSlot::MainHand => equipment_slot::MAINHAND,
        EquipmentSlot::OffHand => equipment_slot::OFFHAND,
        EquipmentSlot::Feet => equipment_slot::FEET,
        EquipmentSlot::Legs => equipment_slot::LEGS,
        EquipmentSlot::Chest => equipment_slot::CHEST,
        EquipmentSlot::Head => equipment_slot::HEAD,
        EquipmentSlot::Body => equipment_slot::BODY,
        EquipmentSlot::Saddle => equipment_slot::SADDLE,
    }
}

fn quantize_item_pos(pos: Position) -> (i64, i64, i64) {
    (
        (pos.x * ITEM_POS_SCALE).round() as i64,
        (pos.y * ITEM_POS_SCALE).round() as i64,
        (pos.z * ITEM_POS_SCALE).round() as i64,
    )
}

fn cloud_entity_data(
    radius: f32, visual: Option<&composter_core::session::CloudVisual>,
) -> Vec<(u8, EntityDataValue)> {
    let mut values = vec![(entity_data::CLOUD_RADIUS, EntityDataValue::Float(radius))];
    if let Some(v) = visual {
        values.push((entity_data::CLOUD_WAITING, EntityDataValue::Boolean(v.waiting)));
        values.push((entity_data::CLOUD_PARTICLE, EntityDataValue::Particle {
            kind: v.particle_id,
            options: v.particle_options.clone(),
        }));
    }
    values
}

/// The synched data of a display, interaction, fangs and so on as the wire values.
fn special_entity_data(
    data: &[(u8, composter_core::session::SpecialValue)],
) -> Vec<(u8, EntityDataValue)> {
    use composter_core::session::SpecialValue as V;
    data.iter()
        .map(|(index, value)| {
            let value = match value {
                V::Byte(v) => EntityDataValue::Byte(*v),
                V::Int(v) => EntityDataValue::Int(*v),
                V::Float(v) => EntityDataValue::Float(*v),
                V::Bool(v) => EntityDataValue::Boolean(*v),
                V::Vector3(v) => EntityDataValue::Vector3(*v),
                V::Quaternion(v) => EntityDataValue::Quaternion(*v),
                V::BlockState(id) => {
                    EntityDataValue::Varint(entity_data_serializer_block_state(), *id as i32)
                }
                V::Item(stack) => EntityDataValue::ItemStack(
                    stack.as_ref().map(|s| Box::new(item_to_wire(s))),
                ),
                V::Component(tag) => EntityDataValue::Component(tag.clone()),
            };
            (*index, value)
        })
        .collect()
}

fn entity_data_serializer_block_state() -> i32 {
    composter_java_protocol::generated::entity_data::serializer::BLOCK_STATE
}

/// `AbstractHurtingProjectile.accelerationPower`'s default.
const HURTING_PROJECTILE_POWER: f64 = 0.1;

/// `VecDeltaCodec`: positions travel as multiples of 1/4096 block.
const VEC_DELTA_STEPS: f64 = 4096.0;
/// `ServerEntity`: a position that moved less than this (squared) is not worth a packet.
const POSITION_TOLERANCE_SQR: f64 = 7.629_394_5e-6;
/// `ServerEntity.FORCED_POS_UPDATE_PERIOD`: a position is sent at least this often.
const FORCED_POS_UPDATE_PERIOD: u32 = 60;
/// `ServerEntity.FORCED_TELEPORT_PERIOD`: a full position sync is sent at least this often.
const FORCED_TELEPORT_PERIOD: u32 = 400;

fn vec_delta_encode(v: f64) -> i64 {
    // Java Math.round breaks ties toward positive infinity, including negative halves.
    (v * VEC_DELTA_STEPS + 0.5).floor() as i64
}

/// What the clients of an entity were last told, as `ServerEntity` keeps it.
struct MoveState {
    /// The position the clients hold (the base of the next delta).
    base: Position,
    last_y_rot: i8,
    last_x_rot: i8,
    teleport_delay: u32,
    tick_count: u32,
    was_on_ground: bool,
}

/// The packet `ServerEntity.createMovePacket` picks.
#[derive(Debug, PartialEq)]
enum MoveKind {
    /// Nothing changed enough to say.
    None,
    Rot,
    Pos { delta: [i16; 3] },
    PosRot { delta: [i16; 3] },
    /// A full position and rotation sync (`entity_position_sync`).
    Sync,
    /// The position jumped further than a delta can say: an absolute `teleport_entity`.
    Teleport,
}

impl MoveState {
    fn new(position: Position, rotation: Rotation, on_ground: bool) -> Self {
        Self {
            base: position,
            last_y_rot: pack_degrees(rotation.yaw),
            last_x_rot: pack_degrees(rotation.pitch),
            teleport_delay: 0,
            tick_count: 0,
            was_on_ground: on_ground,
        }
    }

    /// Decides the packet for the entity now at `position`, and remembers what it says.
    /// `always`: arrows send both position and rotation every time.
    fn next(&mut self, position: Position, rotation: Rotation, on_ground: bool, always: bool) -> MoveKind {
        let y_rot = pack_degrees(rotation.yaw);
        let x_rot = pack_degrees(rotation.pitch);
        let send_rot = (i32::from(y_rot) - i32::from(self.last_y_rot)).abs() >= 1
            || (i32::from(x_rot) - i32::from(self.last_x_rot)).abs() >= 1;
        self.teleport_delay += 1;
        let tick = self.tick_count;
        self.tick_count += 1;
        let changed = {
            let (dx, dy, dz) = (
                position.x - self.base.x,
                position.y - self.base.y,
                position.z - self.base.z,
            );
            dx * dx + dy * dy + dz * dz >= POSITION_TOLERANCE_SQR
        };
        let send_pos = always || changed || tick.is_multiple_of(FORCED_POS_UPDATE_PERIOD);
        let kind = if self.teleport_delay > FORCED_TELEPORT_PERIOD || self.was_on_ground != on_ground {
            self.was_on_ground = on_ground;
            self.teleport_delay = 0;
            MoveKind::Sync
        } else if send_pos {
            let d = [
                vec_delta_encode(position.x) - vec_delta_encode(self.base.x),
                vec_delta_encode(position.y) - vec_delta_encode(self.base.y),
                vec_delta_encode(position.z) - vec_delta_encode(self.base.z),
            ];
            if d.iter().any(|v| !(-32768..=32767).contains(v)) {
                MoveKind::Teleport
            } else {
                let delta = [d[0] as i16, d[1] as i16, d[2] as i16];
                if send_rot || always {
                    MoveKind::PosRot { delta }
                } else {
                    MoveKind::Pos { delta }
                }
            }
        } else if send_rot {
            MoveKind::Rot
        } else {
            MoveKind::None
        };
        match kind {
            MoveKind::Pos { .. } => self.base = position,
            MoveKind::PosRot { .. } | MoveKind::Sync | MoveKind::Teleport => {
                self.base = position;
                self.last_y_rot = y_rot;
                self.last_x_rot = x_rot;
            }
            MoveKind::Rot => {
                self.last_y_rot = y_rot;
                self.last_x_rot = x_rot;
            }
            MoveKind::None => {}
        }
        kind
    }
}

/// State remembered per visible entity.
enum TrackedEntity {
    Player {
        last_head: i8,
    },
    Item {
        last_qpos: (i64, i64, i64),
        last_on_ground: bool,
    },
    Projectile,
    /// An arrow or trident (their entity data carries the stuck state).
    Shot {
        trident: bool,
    },
    ExperienceOrb,
    Mob {
        last_head: i8,
        baby: bool,
    },
    /// A boat: its riding player's client drives it.
    Boat,
}

/// Tracks the currently displayed sidebar objective and line owners so updates can diff/reset.
#[derive(Default)]
struct SidebarState {
    active: bool,
    owners: Vec<String>,
}

/// Why the play loop ended: the client is to be told this reason once the core knows.
enum Exit {
    Kick(String),
    /// The client acknowledged `start_configuration` and is configured again.
    Reconfigure,
}

/// How `run` ended.
pub(crate) enum RunEnd {
    Done,
    /// The client is in the configuration state and has to join the world again.
    Reconfigure,
}

struct Play<'a> {
    conn: &'a mut Conn,
    actions: mpsc::Sender<ClientAction>,
    teleports: Teleports,
    chunks: ChunkSender,
    /// Native client piston events animate for two ticks. Reconcile even cells
    /// whose state id stayed the same after two identical blocks moved.
    piston_updates: HashMap<BlockPos, (Instant, BlockState)>,
    /// Placeholder block entities delivered in a first chunk snapshot.
    snapshot_pistons: HashMap<BlockPos, (u64, BlockState)>,
    keep_alive: KeepAliveState,
    /// The id of the latency `ping` still unanswered.
    ping_sent: Option<i32>,
    acks: BlockAcks,
    inventory: InventoryMirror,
    inv_sync_in_flight: bool,
    inv_sync_pending: bool,
    entity_id: i32,
    game_mode: GameMode,
    flying: bool,
    view_distance: u8,
    /// Weather the client was last told: raining, rain level, thunder level.
    weather: (bool, f32, f32),
    is_op: bool,
    spawn_info: Option<SpawnInfo>,
    /// The dimension the client is in (chunks are encoded for its height).
    dimension: Dimension,
    sneaking: bool,
    /// The movement keys last reported (PlayerInput bits 0..=4).
    input_keys: u8,
    /// The vehicle this player rides.
    riding: Option<i32>,
    sidebar: SidebarState,
    /// The command scoreboard as this client was last told it.
    board: composter_world::scoreboard::Scoreboard,
    /// Entities shown to this client. Moves, swings, and metadata for any other id are dropped.
    entities: HashMap<i32, TrackedEntity>,
    /// Block changes since the last 50 ms tick of the connection that the client has the chunk
    /// for; one section's changes leave together (`ChunkHolder.broadcastChanges`).
    pending_blocks: Vec<(BlockPos, BlockState)>,
    /// Whether the experimental minecart improvements are on (minecarts move by track steps).
    minecart_improvements: bool,
    /// Shown minecarts.
    minecarts: std::collections::HashSet<i32>,
    /// `start_configuration` was sent and the client has not acknowledged it yet.
    awaiting_configuration: bool,
    /// Count of the `player_chat` packets sent to this client (`globalIndex`).
    chat_index: i32,
    /// Lines for the crash reports of the client, sent with the join.
    report_details: Vec<(String, String)>,
    /// The client acknowledged `start_configuration`.
    reconfigured: bool,
    /// Shown projectiles that carry an acceleration power (fireballs, skulls, wind charges).
    hurting: std::collections::HashSet<i32>,
    /// What the client was last told about where each visible entity is.
    moves: HashMap<i32, MoveState>,
    /// Registry names of the mobs shown (for their entity data indices).
    entity_names: HashMap<i32, &'static str>,
    /// The difficulty and its lock as the client was last told (change_difficulty).
    difficulty: i32,
    difficulty_locked: bool,
    /// The message of the day sent in server_data when the player joins.
    motd: String,
    /// `enforce-secure-profile`: chat has to carry a signature.
    enforce_secure: bool,
    chat_verifier: Option<&'a mut crate::secure_chat::Verifier>,
}

impl<'a> Play<'a> {
    fn new(conn: &'a mut Conn, actions: mpsc::Sender<ClientAction>) -> Self {
        Self {
            conn,
            actions,
            teleports: Teleports::default(),
            chunks: ChunkSender::new(),
            piston_updates: HashMap::new(),
            snapshot_pistons: HashMap::new(),
            keep_alive: KeepAliveState::default(),
            ping_sent: None,
            acks: BlockAcks::default(),
            inventory: InventoryMirror::default(),
            inv_sync_in_flight: false,
            inv_sync_pending: false,
            entity_id: 0,
            game_mode: GameMode::Survival,
            flying: false,
            view_distance: 0,
            weather: (false, 0.0, 0.0),
            dimension: Dimension::Overworld,
            is_op: false,
            spawn_info: None,
            sneaking: false,
            input_keys: 0,
            riding: None,
            sidebar: SidebarState::default(),
            board: Default::default(),
            entities: HashMap::new(),
            pending_blocks: Vec::new(),
            hurting: std::collections::HashSet::new(),
            minecart_improvements: false,
            minecarts: std::collections::HashSet::new(),
            awaiting_configuration: false,
            chat_index: 0,
            report_details: Vec::new(),
            reconfigured: false,
            moves: HashMap::new(),
            entity_names: HashMap::new(),
            difficulty: 0,
            difficulty_locked: false,
            motd: String::new(),
            enforce_secure: false,
            chat_verifier: None,
        }
    }
}

/// `multiplayer.disconnect.unsigned_chat`.
const UNSIGNED_CHAT_MESSAGE: &str = "Received chat packet with missing or invalid signature.";

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run(
    conn: &mut Conn,
    name: &str,
    connection: composter_core::session::PlayerConnection,
    keep_alive_interval: Duration,
    motd: &str,
    enforce_secure: bool,
    chat_verifier: Option<&mut crate::secure_chat::Verifier>,
    minecart_improvements: bool,
    report_details: Vec<(String, String)>,
    mut shutdown: watch::Receiver<bool>,
) -> Result<RunEnd, ConnError> {
    let composter_core::session::PlayerConnection {
        actions,
        mut updates,
    } = connection;
    let mut play = Play::new(conn, actions.clone());
    play.motd = motd.to_owned();
    play.enforce_secure = enforce_secure;
    play.chat_verifier = chat_verifier;
    if let Some(verifier) = &mut play.chat_verifier {
        verifier.restart_play();
    }
    play.minecart_improvements = minecart_improvements;
    play.report_details = report_details;
    let mut ticker =
        tokio::time::interval_at(Instant::now() + keep_alive_interval, keep_alive_interval);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut chunk_ticker = tokio::time::interval(CHUNK_TICK);
    chunk_ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);

    let result: Result<Exit, ConnError> = async {
        loop {
            tokio::select! {
                packet = play.conn.recv() => {
                    if let Some(reason) = play.on_packet(packet?)? {
                        return Ok(Exit::Kick(reason));
                    }
                    if play.reconfigured {
                        return Ok(Exit::Reconfigure);
                    }
                }
                update = updates.recv() => match update {
                    Some(first) => {
                        // Take whatever else is already waiting so a burst of chunks forms full batches.
                        let mut next = Some(first);
                        let mut budget = 4096;
                        while let Some(update) = next {
                            if let ViewUpdate::Disconnect { reason } = update {
                                return Ok(Exit::Kick(reason));
                            }
                            if let Some(reason) = play.on_update(update)? {
                                return Ok(Exit::Kick(reason));
                            }
                            budget -= 1;
                            next = if budget > 0 { updates.try_recv().ok() } else { None };
                        }
                    }
                    // The core dropped us without a reason.
                    None => {
                        return Ok(Exit::Kick(SERVER_CLOSED.to_owned()));
                    }
                },
                _ = ticker.tick() => match play.keep_alive.on_interval(now_millis()) {
                    KeepAliveEvent::Send(id) => play.conn.queue(&KeepAlive { id })?,
                    KeepAliveEvent::TimedOut => {
                        return Ok(Exit::Kick(TIMEOUT_MESSAGE.to_owned()));
                    }
                },
                _ = chunk_ticker.tick() => {
                    // The block changes of the last tick go out together.
                    play.flush_blocks()?;
                    play.finish_piston_updates()?;
                    play.pump_chunks();
                }
                _ = shutdown.changed() => {
                    return Ok(Exit::Kick(SERVER_CLOSED.to_owned()));
                }
            }
            play.conn.flush().await?;
        }
    }
    .await;

    // The core learns of the departure before the client sees the notice, so the player is
    // not left in the world (and the online count) while the connection closes.
    // `Disconnected` may be lost when the queue is full; dropping every sender tells the core
    // as well.
    let _ = actions.try_send(ClientAction::Disconnected);
    drop(play);
    drop(actions);
    match result {
        Ok(Exit::Kick(reason)) => {
            let _ = conn.queue(&Disconnect {
                reason: Component::text(&reason),
            });
            conn.close().await;
            tracing::info!(%name, "disconnected by server");
            Ok(RunEnd::Done)
        }
        Ok(Exit::Reconfigure) => {
            tracing::info!(%name, "reconfiguring");
            conn.set_state(composter_java_protocol::State::Configuration);
            Ok(RunEnd::Reconfigure)
        }
        Err(ConnError::Closed) => {
            tracing::info!(%name, "client closed the connection");
            Ok(RunEnd::Done)
        }
        Err(ConnError::RateLimited) => {
            let _ = conn.queue(&Disconnect {
                reason: Component::text(crate::conn::RATE_LIMIT_MESSAGE),
            });
            conn.close().await;
            tracing::info!(%name, "kicked for exceeding the packet rate limit");
            Ok(RunEnd::Done)
        }
        Err(e) => Err(e),
    }
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn wire_mode(mode: GameMode) -> play::GameMode {
    match mode {
        GameMode::Survival => play::GameMode::Survival,
        GameMode::Creative => play::GameMode::Creative,
        GameMode::Adventure => play::GameMode::Adventure,
        GameMode::Spectator => play::GameMode::Spectator,
    }
}

fn abilities(mode: GameMode, flying: bool) -> PlayerAbilities {
    PlayerAbilities {
        invulnerable: matches!(mode, GameMode::Creative | GameMode::Spectator),
        flying,
        can_fly: matches!(mode, GameMode::Creative | GameMode::Spectator),
        instabuild: mode == GameMode::Creative,
        flying_speed: 0.05,
        walking_speed: 0.1,
    }
}

fn info_entry(entry: &PlayerListEntry) -> PlayerInfoEntry {
    let mut e = PlayerInfoEntry::new(entry.profile.uuid, entry.profile.name.clone());
    e.game_mode = wire_mode(entry.game_mode);
    e.display_name = entry.display_name.as_deref().map(Component::from_legacy);
    e.show_hat = entry.profile.skin_parts & composter_core::session::SKIN_PART_HAT != 0;
    e.properties = entry
        .profile
        .properties
        .iter()
        .map(|p| GameProfileProperty {
            name: p.name.clone(),
            value: p.value.clone(),
            signature: p.signature.clone(),
        })
        .collect();
    e
}

/// Characters vanilla refuses in chat (`StringUtil.isAllowedChatCharacter`).
fn is_allowed_chat(message: &str) -> bool {
    message
        .chars()
        .all(|c| c != '\u{a7}' && c >= ' ' && c != '\u{7f}')
}

impl Play<'_> {
    /// Handles one client packet. `Some(reason)` means the client must be kicked.
    fn on_packet(&mut self, packet: ServerboundPacket) -> Result<Option<String>, ConnError> {
        self.flush_blocks()?;
        match packet {
            ServerboundPacket::PlayConfigurationAcknowledged(_) => {
                // Only an answer to `start_configuration` moves the client on.
                if !self.awaiting_configuration {
                    return Ok(Some("Unexpected configuration acknowledgement".to_owned()));
                }
                self.reconfigured = true;
            }
            ServerboundPacket::PlayAcceptTeleportation(t) => self.teleports.confirm(t.teleport_id),
            ServerboundPacket::PlayClientTickEnd(_) => {
                return Ok(self.act(ClientAction::ClientTickEnd));
            }
            ServerboundPacket::PlayPlayerAbilities(a) => {
                return Ok(self.act(ClientAction::SetFlying(a.flying)));
            }
            ServerboundPacket::PlayMovePlayerPos(m) => {
                let position = Position {
                    x: m.x,
                    y: m.y,
                    z: m.z,
                };
                return Ok(self.movement(Some(position), None, m.on_ground));
            }
            ServerboundPacket::PlayMovePlayerPosRot(m) => {
                let position = Position {
                    x: m.x,
                    y: m.y,
                    z: m.z,
                };
                return Ok(self.movement(
                    Some(position),
                    Some(Rotation {
                        yaw: m.yaw,
                        pitch: m.pitch,
                    }),
                    m.on_ground,
                ));
            }
            ServerboundPacket::PlayMovePlayerRot(m) => {
                return Ok(self.movement(
                    None,
                    Some(Rotation {
                        yaw: m.yaw,
                        pitch: m.pitch,
                    }),
                    m.on_ground,
                ));
            }
            ServerboundPacket::PlayMovePlayerStatusOnly(m) => {
                return Ok(self.movement(None, None, m.on_ground));
            }
            // The answer to our latency `ping`; vanilla's handlePong is empty as well.
            ServerboundPacket::PlayPong(pong) => {
                if self.ping_sent == Some(pong.id) {
                    self.ping_sent = None;
                }
            }
            // `ServerGamePacketListenerImpl.handleSetGameRule`: the core checks the permission.
            ServerboundPacket::PlaySetGameRule(packet) => {
                let entries = packet
                    .entries
                    .into_iter()
                    .map(|(key, value)| (key.as_str().to_owned(), value))
                    .collect();
                return Ok(self.act(ClientAction::SetGameRules(entries)));
            }
            ServerboundPacket::PlayPingRequest(ping) => {
                self.conn.queue(
                    &composter_java_protocol::packets::play::clientbound::PlayPongResponse {
                        time: ping.time,
                    },
                )?;
            }
            ServerboundPacket::PlayKeepAlive(k) => {
                if !self.keep_alive.on_answer(k.id) {
                    return Ok(Some(TIMEOUT_MESSAGE.to_string()));
                }
            }
            ServerboundPacket::PlayChat(chat) => {
                if !is_allowed_chat(&chat.message) {
                    return Ok(Some("Illegal characters in chat".to_string()));
                }
                if self.conn.preferences.chat_visibility == 2 {
                    if let Some(verifier) = &mut self.chat_verifier {
                        if let Err(failure) = verifier.hidden_chat(&chat) {
                            return self.reject_chat(failure);
                        }
                    } else if self.enforce_secure && chat.signature.is_none() {
                        return Ok(Some(UNSIGNED_CHAT_MESSAGE.to_string()));
                    }
                    return self.reject_chat(crate::secure_chat::Failure::Feedback(
                        "Chat disabled in client options.",
                    ));
                }
                let proof = if let Some(verifier) = &mut self.chat_verifier {
                    match verifier.chat(&chat, now_millis()) {
                        Ok(proof) => proof,
                        Err(failure) => return self.reject_chat(failure),
                    }
                } else if self.enforce_secure && chat.signature.is_none() {
                    return Ok(Some(UNSIGNED_CHAT_MESSAGE.to_string()));
                } else {
                    None
                };
                if !chat.message.is_empty() {
                    return Ok(self.act(match proof {
                        Some(proof) => ClientAction::VerifiedChat(chat.message, proof),
                        None => ClientAction::Chat(chat.message),
                    }));
                }
            }
            ServerboundPacket::PlayPlayerLoaded(_) => {
                // The loading screen is gone: measure the round trip once with a `ping`.
                let id = (now_millis() & 0x7FFF_FFFF) as i32;
                self.ping_sent = Some(id);
                self.conn
                    .queue(&composter_java_protocol::packets::play::clientbound::Ping { id })?;
                return Ok(self.act(ClientAction::Loaded));
            }
            ServerboundPacket::PlayPunch(_) => {
                return Ok(self.act(ClientAction::SwingArm));
            }
            ServerboundPacket::PlayPlayerAction(a) => {
                let pos = core_pos(a.pos);
                let face = face_from_id(i32::from(a.face));
                match a.action {
                    player_action::START_DESTROY_BLOCK => {
                        return Ok(self
                            .block_action(a.sequence, Some(ClientAction::DigStart { pos, face })));
                    }
                    player_action::ABORT_DESTROY_BLOCK => {
                        return Ok(
                            self.block_action(a.sequence, Some(ClientAction::DigCancel { pos }))
                        );
                    }
                    player_action::STOP_DESTROY_BLOCK => {
                        return Ok(self.block_action(
                            a.sequence,
                            Some(ClientAction::DigFinish { pos, face }),
                        ));
                    }
                    player_action::CHANGE_DESTROY_DIRECTION => {
                        return Ok(self.block_action(
                            a.sequence,
                            Some(ClientAction::DigDirection { pos, face }),
                        ));
                    }
                    player_action::DROP_ITEM => {
                        let slot = Slot::Inventory(self.inventory.held_slot());
                        return Ok(self.act(ClientAction::DropItems {
                            from: slot,
                            count: 1,
                        }));
                    }
                    player_action::DROP_ALL_ITEMS => {
                        let slot = Slot::Inventory(self.inventory.held_slot());
                        return Ok(self.act(ClientAction::DropItems {
                            from: slot,
                            count: 64,
                        }));
                    }
                    player_action::RELEASE_USE_ITEM => {
                        return Ok(self.act(ClientAction::ReleaseItem));
                    }
                    player_action::SWAP_ITEM_WITH_OFFHAND => {
                        let held = Slot::Inventory(self.inventory.held_slot());
                        return Ok(self.act(ClientAction::SwapItems {
                            a: held,
                            b: Slot::Inventory(OFFHAND_SLOT),
                        }));
                    }
                    _ => return Ok(None),
                }
            }
            ServerboundPacket::PlayUseItemOn(u) => {
                // Vanilla acknowledges the sequence before it checks anything else.
                let centered = |c: f32| c.is_finite() && (c - 0.5).abs() < 1.000_000_1;
                let action = hand_from_id(u.hand)
                    .filter(|_| centered(u.click_x) && centered(u.click_y) && centered(u.click_z))
                    .map(|hand| ClientAction::UseItemOn {
                        hand,
                        pos: core_pos(u.pos),
                        face: face_from_id(u.face),
                        cursor: [
                            u.click_x.clamp(0.0, 1.0),
                            u.click_y.clamp(0.0, 1.0),
                            u.click_z.clamp(0.0, 1.0),
                        ],
                    });
                return Ok(self.block_action(u.sequence, action));
            }
            ServerboundPacket::PlayUseItem(u) => {
                let action = hand_from_id(u.hand).map(|hand| ClientAction::UseItemWithRotation {
                    hand,
                    rotation: Rotation {
                        yaw: u.yaw,
                        pitch: u.pitch,
                    },
                });
                return Ok(self.block_action(u.sequence, action));
            }
            ServerboundPacket::PlayAttack(a) => {
                return Ok(self.act(ClientAction::Attack {
                    target: a.entity_id,
                }));
            }
            ServerboundPacket::PlayInteract(a) => {
                if let Some(hand) = hand_from_id(a.hand) {
                    let location = [a.x, a.y, a.z];
                    return Ok(self.act(if location.iter().all(|v| v.is_finite()) {
                        ClientAction::InteractMobAt {
                            target: a.entity_id,
                            hand,
                            location,
                        }
                    } else {
                        ClientAction::InteractMob {
                            target: a.entity_id,
                            hand,
                        }
                    }));
                }
            }
            ServerboundPacket::PlayClientCommand(c) => {
                if c.action == client_command::PERFORM_RESPAWN {
                    return Ok(self.act(ClientAction::Respawn));
                }
                if c.action == client_command::REQUEST_STATS {
                    return Ok(self.act(ClientAction::RequestStats));
                }
                if c.action == client_command::REQUEST_GAMERULE_VALUES {
                    return Ok(self.act(ClientAction::RequestGameRuleValues));
                }
            }
            ServerboundPacket::PlaySeenAdvancements(
                play::serverbound::SeenAdvancements::OpenedTab(tab),
            ) => {
                return Ok(self.act(ClientAction::AdvancementTab(tab.as_str().to_owned())));
            }
            ServerboundPacket::PlayRecipeBookSeenRecipe(seen) => {
                if let Ok(id) = u32::try_from(seen.display)
                    && let Some(name) = composter_data::recipe_book::name_of_display(id)
                {
                    return Ok(self.act(ClientAction::RecipeBookSeen(name.to_owned())));
                }
            }
            ServerboundPacket::PlayPlaceRecipe(place) => {
                if let Ok(id) = u32::try_from(place.recipe)
                    && let Some(name) = composter_data::recipe_book::name_of_display(id)
                {
                    if self.inventory.recipe_menu() != Some(place.container_id) {
                        return Ok(None);
                    }
                    return Ok(self.act(ClientAction::RecipeBookClick {
                        recipe: name.to_owned(),
                        shift: place.use_max_items,
                    }));
                }
            }
            ServerboundPacket::PlayRecipeBookChangeSettings(settings) => {
                if let Ok(book @ 0..=3) = u8::try_from(settings.book) {
                    return Ok(self.act(ClientAction::RecipeBookSettings {
                        book,
                        open: settings.open,
                        filtering: settings.filtering,
                    }));
                }
            }
            ServerboundPacket::PlayCustomPayload(payload) => {
                return Ok(self.act(ClientAction::PluginMessage {
                    channel: payload.channel.as_str().to_owned(),
                    data: payload.data,
                }));
            }
            ServerboundPacket::PlayCookieResponse(response) => {
                return Ok(self.act(ClientAction::CookieResponse {
                    key: response.key.as_str().to_owned(),
                    data: response.payload,
                }));
            }
            ServerboundPacket::PlayCustomClickAction(click) => {
                return Ok(self.act(ClientAction::CustomClick {
                    id: click.id.as_str().to_owned(),
                    payload: click.payload,
                }));
            }
            ServerboundPacket::PlayPlayerInput(i) => {
                self.act(ClientAction::PlayerInput(i.flags));
                let keys = i.flags & 0x1f;
                if keys != self.input_keys {
                    self.input_keys = keys;
                    let has = |bit: u8| keys & bit != 0;
                    self.act(ClientAction::RiderInput(composter_core::session::RiderInput {
                        forward: has(play::serverbound::PlayerInput::FORWARD),
                        back: has(play::serverbound::PlayerInput::BACKWARD),
                        left: has(play::serverbound::PlayerInput::LEFT),
                        right: has(play::serverbound::PlayerInput::RIGHT),
                        jump: has(play::serverbound::PlayerInput::JUMP),
                    }));
                }
                let sneaking = i.shift();
                if sneaking != self.sneaking {
                    self.sneaking = sneaking;
                    return Ok(self.act(ClientAction::SetSneaking(sneaking)));
                }
            }
            ServerboundPacket::PlayPlayerCommand(c) => match c.action {
                player_command::START_SPRINTING => {
                    return Ok(self.act(ClientAction::SetSprinting(true)));
                }
                player_command::STOP_SPRINTING => {
                    return Ok(self.act(ClientAction::SetSprinting(false)));
                }
                player_command::STOP_SLEEPING => {
                    return Ok(self.act(ClientAction::StopSleeping));
                }
                player_command::START_RIDING_JUMP => {
                    let strength = u8::try_from(c.data.clamp(0, 100)).unwrap_or(0);
                    return Ok(self.act(ClientAction::RidingJump { strength }));
                }
                player_command::STOP_RIDING_JUMP => {
                    return Ok(self.act(ClientAction::RidingJump { strength: 0 }));
                }
                player_command::OPEN_INVENTORY => {
                    return Ok(self.act(ClientAction::OpenRiddenInventory));
                }
                player_command::START_FALL_FLYING => {
                    return Ok(self.act(ClientAction::SetGliding(true)));
                }
                _ => {}
            },
            ServerboundPacket::PlayMoveVehicle(m) => {
                return Ok(self.act(ClientAction::VehicleMove {
                    position: Position {
                        x: m.x,
                        y: m.y,
                        z: m.z,
                    },
                    rotation: Rotation {
                        yaw: m.yaw,
                        pitch: m.pitch,
                    },
                    on_ground: m.on_ground,
                }));
            }
            ServerboundPacket::PlayPaddleBoat(p) => {
                return Ok(self.act(ClientAction::PaddleBoat {
                    left: p.left,
                    right: p.right,
                }));
            }
            ServerboundPacket::PlayChangeGameMode(p) => {
                let mode = match p.mode {
                    play::GameMode::Survival => GameMode::Survival,
                    play::GameMode::Creative => GameMode::Creative,
                    play::GameMode::Adventure => GameMode::Adventure,
                    play::GameMode::Spectator => GameMode::Spectator,
                };
                return Ok(self.act(ClientAction::RequestGameMode(mode)));
            }
            ServerboundPacket::PlayTeleportToEntity(p) => {
                return Ok(self.act(ClientAction::SpectatePlayer(p.target)));
            }
            ServerboundPacket::PlayPickItemFromEntity(p) => {
                return Ok(self.act(ClientAction::PickEntity(p.target)));
            }
            ServerboundPacket::PlayPickItemFromBlock(p) => {
                return Ok(self.act(ClientAction::PickBlock(core_pos(p.pos))));
            }
            ServerboundPacket::PlaySetCarriedItem(c) => {
                // Anything outside the hotbar is passed on as 255; the core rejects and corrects it.
                let slot = u8::try_from(c.slot).unwrap_or(u8::MAX);
                if slot < HOTBAR_SLOTS {
                    self.inventory.set_held_slot(slot);
                }
                return Ok(self.act(ClientAction::SetHeldSlot(slot)));
            }
            ServerboundPacket::PlaySetCreativeModeSlot(c) => {
                let item = c.item.as_ref().and_then(item_from_untrusted);
                if c.slot == -1 {
                    if let Some(stack) = item {
                        return Ok(self.act(ClientAction::CreativeDrop(stack)));
                    }
                    return Ok(None);
                }
                let Some(slot) = creative_menu_slot(c.slot) else {
                    return Ok(None);
                };
                return Ok(self.act(ClientAction::CreativeSetSlot { slot, item }));
            }
            ServerboundPacket::PlayContainerClick(click) => {
                let actions = self.inventory.on_container_click(&click, self.game_mode);
                for action in actions {
                    if let Some(reason) = self.act(action) {
                        return Ok(Some(reason));
                    }
                }
                return Ok(self.request_inventory_sync());
            }
            ServerboundPacket::PlayContainerButtonClick(c) => {
                if self.inventory.is_open(c.container_id)
                    && let Ok(button) = u8::try_from(c.button_id)
                {
                    return Ok(self.act(ClientAction::MenuButton(button)));
                }
                return Ok(None);
            }
            ServerboundPacket::PlaySetCommandBlock(update) => {
                return Ok(self.act(ClientAction::SetCommandBlock {
                    pos: BlockPos::new(update.pos.x, update.pos.y, update.pos.z),
                    command: update.command,
                    mode: u8::try_from(update.mode).unwrap_or(2).min(2),
                    track_output: update.flags & 1 != 0,
                    conditional: update.flags & 2 != 0,
                    automatic: update.flags & 4 != 0,
                }));
            }
            ServerboundPacket::PlaySignUpdate(update) => {
                return Ok(self.act(ClientAction::UpdateSign {
                    pos: BlockPos::new(update.pos.x, update.pos.y, update.pos.z),
                    front: update.is_front_text,
                    lines: update.lines,
                }));
            }
            ServerboundPacket::PlaySelectTrade(t) => {
                if let Ok(index) = usize::try_from(t.item) {
                    return Ok(self.act(ClientAction::SelectTrade(index)));
                }
                return Ok(None);
            }
            ServerboundPacket::PlayEditBook(e) => {
                if let Ok(slot) = u8::try_from(e.slot) {
                    return Ok(self.act(ClientAction::EditBook {
                        slot,
                        pages: e.pages,
                        title: e.title,
                    }));
                }
                return Ok(None);
            }
            ServerboundPacket::PlayContainerSlotStateChanged(c) => {
                if self.inventory.is_open(c.container_id)
                    && let Ok(slot) = u8::try_from(c.slot_id)
                {
                    return Ok(self.act(ClientAction::CrafterSlotState {
                        slot,
                        enabled: c.new_state,
                    }));
                }
                return Ok(None);
            }
            ServerboundPacket::PlaySetBeacon(b) => {
                return Ok(self.act(ClientAction::SetBeacon {
                    primary: b.primary,
                    secondary: b.secondary,
                }));
            }
            ServerboundPacket::PlayRenameItem(r) => {
                return Ok(self.act(ClientAction::RenameItem(r.name)));
            }
            ServerboundPacket::PlayContainerClose(c) => {
                self.inventory.on_client_close(c.container_id);
                return Ok(self.act(ClientAction::CloseContainer));
            }
            ServerboundPacket::PlayChatCommand(c) => {
                if !is_allowed_chat(&c.command) {
                    return Ok(Some("Illegal characters in chat".to_string()));
                }
                if let Some(verifier) = &self.chat_verifier
                    && let Err(failure) = verifier.unsigned_command(&c.command)
                {
                    return self.reject_chat(failure);
                }
                return Ok(self.act(ClientAction::Command(c.command)));
            }
            ServerboundPacket::PlayChatCommandSigned(c) => {
                if !is_allowed_chat(&c.command) {
                    return Ok(Some("Illegal characters in chat".to_string()));
                }
                if let Some(verifier) = &mut self.chat_verifier
                    && let Err(failure) = verifier.command(&c, now_millis())
                {
                    return self.reject_chat(failure);
                }
                return Ok(self.act(ClientAction::Command(c.command)));
            }
            ServerboundPacket::PlayCommandSuggestion(c) => {
                if is_allowed_chat(&c.input) {
                    return Ok(self.act(ClientAction::CommandSuggestions {
                        id: c.id,
                        input: c.input,
                    }));
                }
                self.conn.queue(&CommandSuggestions {
                    id: c.id,
                    start: 0,
                    length: 0,
                    matches: Vec::new(),
                })?;
            }
            ServerboundPacket::PlayChunkBatchReceived(b) => {
                self.chunks.batch_received(b.desired_chunks_per_tick)
            }
            ServerboundPacket::PlayClientInformation(info) => {
                self.conn.preferences = info.0.clone();
                let view_distance = u8::try_from(info.0.view_distance).unwrap_or(0);
                return Ok(self
                    .act(ClientAction::ViewDistance(view_distance))
                    .or_else(|| self.act(ClientAction::ReceivePlayerChat(info.0.chat_visibility == 0)))
                    .or_else(|| self.act(ClientAction::SetSkinParts(info.0.model_customisation)))
                    .or_else(|| self.act(ClientAction::Locale(info.0.language.clone())))
                    .or_else(|| {
                        self.act(ClientAction::MainHand {
                            left: info.0.main_hand == 0,
                        })
                    }));
            }
            ServerboundPacket::PlayResourcePackResponse(response) => {
                if let Some(status) =
                    composter_core::session::ResourcePackStatus::from_id(response.action)
                {
                    return Ok(self.act(ClientAction::ResourcePackStatus {
                        pack: response.id,
                        status,
                    }));
                }
            }
            ServerboundPacket::PlayChatAck(ack) => {
                if let Some(verifier) = &mut self.chat_verifier {
                    if let Err(failure) = verifier.acknowledge(ack.offset) {
                        return self.reject_chat(failure);
                    }
                } else if ack.offset != 0 {
                    return Ok(Some(CHAT_VALIDATION_FAILED.to_string()));
                }
            }
            ServerboundPacket::PlayChatSessionUpdate(session) => {
                if let Some(verifier) = &mut self.chat_verifier
                    && let Err(reason) = verifier.update(session, now_millis())
                {
                    return Ok(Some(reason.to_owned()));
                }
            }
            ServerboundPacket::PlayChangeDifficulty(p) => {
                if let Some(difficulty) = composter_world::Difficulty::from_id(p.difficulty) {
                    return Ok(self.act(ClientAction::RequestDifficulty(difficulty)));
                }
            }
            ServerboundPacket::PlayLockDifficulty(p) => {
                return Ok(self.act(ClientAction::LockDifficulty(p.locked)));
            }
            ServerboundPacket::PlayBlockEntityTagQuery(q) => {
                return Ok(self.act(ClientAction::QueryBlockTag {
                    transaction_id: q.transaction_id,
                    pos: core_pos(q.pos),
                }));
            }
            ServerboundPacket::PlayEntityTagQuery(q) => {
                return Ok(self.act(ClientAction::QueryEntityTag {
                    transaction_id: q.transaction_id,
                    entity_id: q.entity_id,
                }));
            }
            ServerboundPacket::PlaySetStructureBlock(c) => {
                use composter_core::session::{StructureAction, StructureBlockEdit};
                let action = match c.update_type {
                    1 => StructureAction::SaveArea,
                    2 => StructureAction::LoadArea,
                    3 => StructureAction::ScanArea,
                    _ => StructureAction::UpdateData,
                };
                let (Some(mode), Some(mirror)) = (
                    composter_world::StructureMode::from_ordinal(c.mode),
                    composter_world::BlockMirror::from_ordinal(c.mirror),
                ) else {
                    return Ok(None);
                };
                let ints = |v: [i8; 3]| [i32::from(v[0]), i32::from(v[1]), i32::from(v[2])];
                return Ok(self.act(ClientAction::SetStructureBlock(Box::new(
                    StructureBlockEdit {
                        pos: core_pos(c.pos),
                        action,
                        mode,
                        name: c.name,
                        offset: ints(c.offset),
                        size: ints(c.size),
                        mirror,
                        rotation: composter_world::BlockRotation::from_ordinal(c.rotation),
                        metadata: c.data,
                        integrity: c.integrity,
                        seed: c.seed,
                        ignore_entities: c.ignore_entities,
                        show_air: c.show_air,
                        show_bounding_box: c.show_bounding_box,
                        strict: c.strict,
                    },
                ))));
            }
            ServerboundPacket::PlaySetJigsawBlock(c) => {
                return Ok(self.act(ClientAction::SetJigsawBlock(Box::new(
                    composter_core::session::JigsawBlockEdit {
                        pos: core_pos(c.pos),
                        name: c.name.as_str().to_owned(),
                        target: c.target.as_str().to_owned(),
                        pool: c.pool.as_str().to_owned(),
                        final_state: c.final_state,
                        // `JointType.CODEC.byName(name, ALIGNED)`.
                        joint: composter_world::JigsawJoint::from_name(&c.joint)
                            .unwrap_or(composter_world::JigsawJoint::Aligned),
                        selection_priority: c.selection_priority,
                        placement_priority: c.placement_priority,
                    },
                ))));
            }
            ServerboundPacket::PlayJigsawGenerate(c) => {
                return Ok(self.act(ClientAction::JigsawGenerate {
                    pos: core_pos(c.pos),
                    levels: c.levels,
                    keep_jigsaws: c.keep_jigsaws,
                }));
            }
            ServerboundPacket::PlaySetCommandMinecart(c) => {
                return Ok(self.act(ClientAction::SetCommandMinecart {
                    entity_id: c.entity_id,
                    command: c.command,
                    track_output: c.track_output,
                }));
            }
            ServerboundPacket::PlaySpectatorAction(a) => {
                if let Some(entity_id) = a.entity_id {
                    return Ok(self.act(ClientAction::SpectatorAction(entity_id)));
                }
            }
            ServerboundPacket::PlayBundleItemSelected(packet) => {
                self.inventory.select_bundle_item(&packet);
            }
            // Tick-end markers, custom payloads and everything we do not model.
            _ => {}
        }
        Ok(None)
    }

    fn reject_chat(
        &mut self,
        failure: crate::secure_chat::Failure,
    ) -> Result<Option<String>, ConnError> {
        match failure {
            crate::secure_chat::Failure::Validation => Ok(Some(CHAT_VALIDATION_FAILED.into())),
            crate::secure_chat::Failure::Feedback(message) => {
                self.conn.queue(&SystemChat {
                    content: Component::colored(message, "red"),
                    overlay: false,
                })?;
                Ok(None)
            }
        }
    }

    /// Hands a block action (if any) to the core and arranges its acknowledgement.
    /// `None` actions (ignored by the server) are acknowledged all the same, like vanilla does.
    fn block_action(&mut self, sequence: i32, action: Option<ClientAction>) -> Option<String> {
        if sequence < 0 {
            return Some("Invalid block change sequence".to_string());
        }
        if let Some(action) = action
            && let Some(reason) = self.act(action)
        {
            return Some(reason);
        }
        let token = self.acks.on_sequence(sequence)?;
        send_barrier(&self.actions, &mut self.acks, token)
    }

    fn request_inventory_sync(&mut self) -> Option<String> {
        if self.inv_sync_in_flight {
            self.inv_sync_pending = true;
            return None;
        }
        self.inv_sync_in_flight = true;
        let failure = self.act(ClientAction::Sync(INV_SYNC_TOKEN));
        if failure.is_some() {
            self.inv_sync_in_flight = false;
        }
        failure
    }

    /// Hands an action to the core without blocking. `Some(reason)` means the client must be
    /// kicked: its queue is full (it sends faster than the core serves) or the core is gone.
    fn act(&self, action: ClientAction) -> Option<String> {
        try_act(&self.actions, action)
    }

    fn movement(
        &mut self,
        position: Option<Position>,
        rotation: Option<Rotation>,
        on_ground: bool,
    ) -> Option<String> {
        if !self.teleports.accepts_movement() {
            return None;
        }
        self.act(ClientAction::Move {
            position,
            rotation,
            on_ground,
        })
    }

    /// Applies one update from the core. `Some(reason)`: the client must be kicked.
    fn on_update(&mut self, update: ViewUpdate) -> Result<Option<String>, ConnError> {
        // Block changes wait for the next tick; anything else keeps its place after them.
        if !matches!(update, ViewUpdate::BlockChange { .. }) {
            self.flush_blocks()?;
        }
        let mut kick = None;
        match update {
            ViewUpdate::Join(info) => {
                self.on_join(&info)?;
                if !self.report_details.is_empty() {
                    self.conn.queue(&composter_java_protocol::packets::play::clientbound::CustomReportDetails {
                        details: std::mem::take(&mut self.report_details),
                    })?;
                }
            }
            ViewUpdate::Teleport { position, rotation }
            | ViewUpdate::RejectedWalk { position, rotation, .. } => self.teleport(position, rotation)?,
            ViewUpdate::Velocity(v) => {
                self.conn.queue(&SetEntityMotion {
                    entity_id: self.entity_id,
                    dx: v.x,
                    dy: v.y,
                    dz: v.z,
                })?;
            }
            ViewUpdate::CenterChunk(pos) => self
                .conn
                .queue(&SetChunkCacheCenter { x: pos.x, z: pos.z })?,
            ViewUpdate::ViewDistance(radius) => {
                self.view_distance = radius;
                self.conn.queue(&SetChunkCacheRadius {
                    radius: i32::from(radius),
                })?;
            }
            ViewUpdate::ChunkLoad(chunk) => self.chunks.load(chunk),
            ViewUpdate::ChunkBiomes(chunk) => match self.chunks.state(chunk.pos) {
                // A chunk still waiting for its batch is replaced by the newer snapshot.
                ChunkState::Queued => self.chunks.load(chunk),
                ChunkState::Absent => {}
                ChunkState::Sent => match crate::chunk_data::encode_chunk_biomes(&chunk, self.dimension) {
                    Ok(buffer) => {
                        self.conn.queue(&ChunksBiomes {
                            chunks: vec![(WireChunkPos::new(chunk.pos.x, chunk.pos.z), buffer)],
                        })?;
                    }
                    Err(error) => tracing::warn!(%error, "cannot encode chunk biomes"),
                },
            },
            ViewUpdate::PistonChunkUpdate(chunk) => match self.chunks.state(chunk.pos) {
                ChunkState::Queued => self.chunks.load(chunk),
                ChunkState::Absent => {}
                ChunkState::Sent => {
                    let finished: Vec<_> = self
                        .snapshot_pistons
                        .extract_if(|p, (order, _)| {
                            p.chunk() == chunk.pos
                                && !chunk
                                    .moving_pistons
                                    .iter()
                                    .any(|m| m.pos == *p && m.order == *order)
                        })
                        .collect();
                    for (pos, _) in finished {
                        let state =
                            chunk.get_block((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize);
                        self.block_change(pos, state)?;
                    }
                }
            },
            ViewUpdate::ChunkUnload(pos) => {
                self.piston_updates.retain(|p, _| p.chunk() != pos);
                self.snapshot_pistons.retain(|p, _| p.chunk() != pos);
                if self.chunks.unload(pos) {
                    self.conn.queue(&ForgetLevelChunk {
                        pos: WireChunkPos::new(pos.x, pos.z),
                    })?;
                }
            }
            ViewUpdate::SystemMessage(_) if self.conn.preferences.chat_visibility == 2 => {}
            ViewUpdate::SystemMessage(text) => {
                self.conn.queue(&SystemChat {
                    content: Component::from_legacy(&text),
                    overlay: false,
                })?;
            }
            ViewUpdate::ActionBar(text) => {
                self.conn.queue(&SetActionBarText {
                    text: Component::from_legacy(&text),
                })?;
            }
            ViewUpdate::Title {
                title,
                subtitle,
                fade_in,
                stay,
                fade_out,
            } => {
                self.conn.queue(&SetTitlesAnimation {
                    fade_in: i32::try_from(fade_in).unwrap_or(i32::MAX),
                    stay: i32::try_from(stay).unwrap_or(i32::MAX),
                    fade_out: i32::try_from(fade_out).unwrap_or(i32::MAX),
                })?;
                self.conn.queue(&SetSubtitleText {
                    text: Component::from_legacy(&subtitle),
                })?;
                self.conn.queue(&SetTitleText {
                    text: Component::from_legacy(&title),
                })?;
            }
            ViewUpdate::TitleClear { reset } => {
                self.conn.queue(&ClearTitles { reset })?;
            }
            ViewUpdate::Scoreboard(board) => self.apply_scoreboard(&board)?,
            ViewUpdate::Transfer { host, port } => {
                self.conn
                    .queue(&composter_java_protocol::packets::play::clientbound::Transfer {
                        host,
                        port: i32::from(port),
                    })?;
            }
            ViewUpdate::StopSound { source, sound } => {
                let source = source.as_deref().and_then(composter_core::session::sound_source_id);
                let sound = sound.and_then(|s| Identifier::parse(&s).ok());
                self.conn.queue(&StopSound { source, sound })?;
            }
            ViewUpdate::Sound {
                source,
                seed,
                sound,
                position,
                volume,
                pitch,
            } => {
                if let Ok(id) = Identifier::parse(&sound) {
                    self.conn.queue(&Sound {
                        sound: id,
                        fixed_range: None,
                        source,
                        x: (position.x * 8.0) as i32,
                        y: (position.y * 8.0) as i32,
                        z: (position.z * 8.0) as i32,
                        volume,
                        pitch,
                        seed,
                    })?;
                }
            }
            ViewUpdate::SoundEntity {
                sound,
                source,
                entity_id,
                volume,
                pitch,
                seed,
                ..
            } => {
                if let Ok(id) = Identifier::parse(&sound) {
                    self.conn.queue(&SoundEntity {
                        sound: id,
                        fixed_range: None,
                        source,
                        entity_id,
                        volume,
                        pitch,
                        seed,
                    })?;
                }
            }
            ViewUpdate::PlayerListAdd(entries) => {
                let entries = entries.iter().map(info_entry).collect();
                self.conn.queue(&PlayerInfoUpdate::initializing(entries))?;
            }
            ViewUpdate::PlayerListRemove(uuids) => {
                if let Some(verifier) = &mut self.chat_verifier {
                    for uuid in &uuids {
                        verifier.forget(uuid);
                    }
                }
                self.conn.queue(&PlayerInfoRemove { uuids })?;
            }
            ViewUpdate::BedrockSkin { .. } => {}
            ViewUpdate::PlayerListUpdate {
                uuid,
                game_mode,
                display_name,
            } => {
                let mut e = PlayerInfoEntry::new(uuid, "");
                e.game_mode = wire_mode(game_mode);
                e.display_name = display_name.as_deref().map(Component::from_legacy);
                self.conn.queue(&PlayerInfoUpdate {
                    actions: player_info_action::UPDATE_GAME_MODE
                        | player_info_action::UPDATE_DISPLAY_NAME,
                    entries: vec![e],
                })?;
            }
            ViewUpdate::PlayerListHat { uuid, show_hat } => {
                let mut entry = PlayerInfoEntry::new(uuid, "");
                entry.show_hat = show_hat;
                self.conn.queue(&PlayerInfoUpdate {
                    actions: player_info_action::UPDATE_HAT,
                    entries: vec![entry],
                })?;
            }
            // Bedrock-only features.
            ViewUpdate::Form { .. } | ViewUpdate::Toast { .. } | ViewUpdate::Emote { .. } | ViewUpdate::MobDisplay { .. } => {}
            ViewUpdate::PluginMessage { channel, data } => {
                if let Ok(channel) = Identifier::parse(&channel) {
                    self.conn
                        .queue(&play::clientbound::CustomPayload { channel, data })?;
                }
            }
            ViewUpdate::StoreCookie { key, data } => {
                if let Ok(key) = Identifier::parse(&key) {
                    self.conn
                        .queue(&play::clientbound::StoreCookie { key, payload: data })?;
                }
            }
            ViewUpdate::RequestCookie { key } => {
                if let Ok(key) = Identifier::parse(&key) {
                    self.conn.queue(&play::clientbound::CookieRequest { key })?;
                }
            }
            ViewUpdate::PlayerListHeaderFooter { header, footer } => {
                self.conn.queue(&TabList {
                    header: Component::from_legacy(&header),
                    footer: Component::from_legacy(&footer),
                })?;
            }
            ViewUpdate::Sidebar(sidebar) => self.update_sidebar(sidebar)?,
            ViewUpdate::Commands(cmds) => self
                .conn
                .queue(&crate::commands::tree(&cmds, self.chat_verifier.is_some()))?,
            ViewUpdate::CommandSuggestions {
                id,
                start,
                length,
                matches,
            } => {
                self.conn.queue(&CommandSuggestions {
                    id,
                    start,
                    length,
                    matches: matches.into_iter().map(|text| (text, None)).collect(),
                })?;
            }
            ViewUpdate::GameRule { rule, value } => {
                let on = matches!(value, RuleValue::Bool(true));
                match rule {
                    Rule::ReducedDebugInfo => self.conn.queue(&EntityEvent {
                        entity_id: self.entity_id,
                        event_id: if on {
                            entity_event::REDUCED_DEBUG_INFO
                        } else {
                            entity_event::FULL_DEBUG_INFO
                        },
                    })?,
                    Rule::ImmediateRespawn | Rule::LimitedCrafting => {
                        self.conn.queue(&GameEvent {
                            event: if rule == Rule::LimitedCrafting {
                                game_event::LIMITED_CRAFTING
                            } else {
                                game_event::IMMEDIATE_RESPAWN
                            },
                            param: if on { 1.0 } else { 0.0 },
                        })?
                    }
                    _ => {}
                }
            }
            ViewUpdate::Stats(stats) => {
                self.conn.queue(&AwardStats { stats })?;
            }
            ViewUpdate::GameRuleValues(rules) => {
                let values = rules
                    .iter()
                    .filter_map(|(rule, value)| {
                        Identifier::parse(&format!("minecraft:{}", rule.name()))
                            .ok()
                            .map(|id| (id, value.serialize()))
                    })
                    .collect();
                self.conn.queue(&GameRuleValues { values })?;
            }
            ViewUpdate::Difficulty(difficulty) => {
                self.difficulty = difficulty as i32;
                self.conn.queue(&ChangeDifficulty {
                    difficulty: self.difficulty,
                    locked: self.difficulty_locked,
                })?;
            }
            ViewUpdate::DifficultyLocked(locked) => {
                self.difficulty_locked = locked;
                self.conn.queue(&ChangeDifficulty {
                    difficulty: self.difficulty,
                    locked,
                })?;
            }
            ViewUpdate::TickingState { rate, frozen } => {
                self.conn.queue(&play::clientbound::TickingState {
                    tick_rate: rate,
                    frozen,
                })?;
            }
            ViewUpdate::TickingStep(steps) => {
                self.conn.queue(&play::clientbound::TickingStep {
                    steps: i32::try_from(steps).unwrap_or(i32::MAX),
                })?;
            }
            ViewUpdate::TagQuery {
                transaction_id,
                tag,
            } => {
                self.conn.queue(&play::clientbound::TagQuery {
                    transaction_id,
                    tag,
                })?;
            }
            ViewUpdate::FurnaceOptions { .. } | ViewUpdate::PickedItem { .. } => {} // Bedrock UI
            ViewUpdate::RecipeBookSettings(books) => {
                self.conn
                    .queue(&play::clientbound::RecipeBookSettings { books })?;
            }
            ViewUpdate::DamageEvent {
                entity_id,
                damage_type,
                cause_id,
                direct_id,
                position,
            } => {
                if (entity_id == self.entity_id || self.entities.contains_key(&entity_id))
                    && let Some(source_type) =
                        registries::entry_id("minecraft:damage_type", damage_type)
                {
                    self.conn.queue(&play::clientbound::DamageEvent {
                        entity_id,
                        source_type,
                        cause_id,
                        direct_id,
                        position,
                    })?;
                }
            }
            ViewUpdate::SpawnPosition { dimension, pos, rotation } => {
                self.conn.queue(&Self::default_spawn_packet(dimension, (pos.x, pos.y, pos.z), rotation)?)?;
            }
            ViewUpdate::Time {
                world_age,
                time_of_day,
                clock,
            } => {
                self.conn.queue(&SetTime {
                    game_time: world_age as i64,
                    clocks: vec![ClockUpdate {
                        clock_id: registries::world_clock::OVERWORLD,
                        total_ticks: time_of_day as i64,
                        partial_tick: clock.partial_tick,
                        rate: if clock.paused { 0.0 } else { clock.rate },
                    }],
                })?;
            }
            ViewUpdate::Weather {
                raining,
                rain_level,
                thunder_level,
            } => {
                let (was_raining, was_rain, was_thunder) = self.weather;
                self.weather = (raining, rain_level, thunder_level);
                let mut events = Vec::new();
                if raining != was_raining {
                    events.push((
                        if raining {
                            game_event::START_RAINING
                        } else {
                            game_event::STOP_RAINING
                        },
                        0.0,
                    ));
                }
                let flipped = !events.is_empty();
                if flipped || rain_level != was_rain {
                    events.push((game_event::RAIN_LEVEL_CHANGE, rain_level));
                }
                if flipped || thunder_level != was_thunder {
                    events.push((game_event::THUNDER_LEVEL_CHANGE, thunder_level));
                }
                for (event, param) in events {
                    self.conn.queue(&GameEvent { event, param })?;
                }
            }
            ViewUpdate::EntitySpawn(spawn) => self.entity_spawn(&spawn)?,
            ViewUpdate::EntitySkinParts { entity_id, parts } => {
                self.conn.queue(&SetEntityData {
                    entity_id,
                    items: vec![(entity_data::PLAYER_SKIN_PARTS, EntityDataValue::Byte(parts))],
                })?;
            }
            ViewUpdate::ShoulderParrots {
                entity_id,
                left,
                right,
            } => {
                if entity_id == self.entity_id || self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: vec![
                            (
                                entity_data::PLAYER_SHOULDER_LEFT,
                                EntityDataValue::OptionalUnsignedInt(left),
                            ),
                            (
                                entity_data::PLAYER_SHOULDER_RIGHT,
                                EntityDataValue::OptionalUnsignedInt(right),
                            ),
                        ],
                    })?;
                }
            }
            ViewUpdate::Experience {
                progress,
                level,
                total,
            } => {
                self.conn.queue(&SetExperience {
                    progress,
                    level,
                    total,
                })?;
            }
            ViewUpdate::Score(score) => {
                self.conn.queue(&SetEntityData {
                    entity_id: self.entity_id,
                    items: vec![(entity_data::PLAYER_SCORE, EntityDataValue::Int(score))],
                })?;
            }
            ViewUpdate::TicksFrozen { entity_id, ticks } => {
                if entity_id == self.entity_id || self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: vec![(entity_data::TICKS_FROZEN, EntityDataValue::Int(ticks))],
                    })?;
                }
            }
            ViewUpdate::AirSupply { ticks, .. } => {
                self.conn.queue(&SetEntityData {
                    entity_id: self.entity_id,
                    items: vec![(
                        entity_data::AIR_SUPPLY,
                        EntityDataValue::Int(i32::from(ticks)),
                    )],
                })?;
            }
            ViewUpdate::SetPassengers {
                vehicle,
                passengers,
            } => {
                if passengers.contains(&self.entity_id) {
                    self.riding = Some(vehicle);
                } else if self.riding == Some(vehicle) {
                    self.riding = None;
                }
                self.conn.queue(&SetPassengers {
                    vehicle,
                    passengers,
                })?;
            }
            ViewUpdate::TameState {
                entity_id,
                sitting,
                tamed,
                collar,
            } => {
                let name = self.entity_names.get(&entity_id).copied();
                if let Some(name) = name
                    && let Some(flags) =
                        composter_data::entity_data::find(name, "TamableAnimal", "DATA_FLAGS_ID")
                {
                    let mut items = vec![(
                        flags.id,
                        EntityDataValue::Byte(u8::from(sitting) | (u8::from(tamed) << 2)),
                    )];
                    if let Some(color) =
                        composter_data::entity_data::find_field(name, "DATA_COLLAR_COLOR")
                    {
                        items.push((color.id, EntityDataValue::Int(i32::from(collar))));
                    }
                    self.conn.queue(&SetEntityData { entity_id, items })?;
                }
            }
            ViewUpdate::SpecialData { entity_id, data } => {
                if self.entities.contains_key(&entity_id) {
                    let items = special_entity_data(&data.data);
                    if !items.is_empty() {
                        self.conn.queue(&SetEntityData { entity_id, items })?;
                    }
                }
            }
            ViewUpdate::Leash { entity_id, holder } => {
                self.conn.queue(&SetEntityLink {
                    source: entity_id,
                    holder: holder.unwrap_or(0),
                })?;
            }
            ViewUpdate::BoatPaddles { entity_id, left, right } => {
                if matches!(self.entities.get(&entity_id), Some(TrackedEntity::Boat)) {
                    self.conn.queue(&paddle_data(entity_id, left, right))?;
                }
            }
            ViewUpdate::VehicleCorrection { position, rotation } => {
                self.conn.queue(&MoveVehicle {
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    yaw: rotation.yaw,
                    pitch: rotation.pitch,
                })?;
            }
            ViewUpdate::EntityDespawn(ids) => {
                for id in &ids {
                    self.entities.remove(id);
                    self.moves.remove(id);
                    self.hurting.remove(id);
                    self.minecarts.remove(id);
                    self.entity_names.remove(id);
                }
                self.conn.queue(&RemoveEntities { entity_ids: ids })?;
            }
            ViewUpdate::EntityMove {
                entity_id,
                position,
                rotation,
                on_ground,
            } => self.entity_move(entity_id, position, rotation, on_ground)?,
            ViewUpdate::EntityVelocity {
                entity_id,
                velocity,
                ..
            } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEntityMotion {
                        entity_id,
                        dx: velocity.x,
                        dy: velocity.y,
                        dz: velocity.z,
                    })?;
                    // `ServerEntity` sends the acceleration power of a fireball or skull with its motion.
                    if self.hurting.contains(&entity_id) {
                        self.conn.queue(&ProjectilePower {
                            entity_id,
                            power: HURTING_PROJECTILE_POWER,
                        })?;
                    }
                }
            }
            ViewUpdate::EntitySwing { entity_id, hand } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SwingAnimation {
                        entity_id,
                        hand: match hand {
                            Hand::Main => swing::MAIN_HAND,
                            Hand::Off => swing::OFF_HAND,
                        },
                        animation: swing::WHACK,
                        duration: swing::DEFAULT_DURATION,
                    })?;
                }
            }
            ViewUpdate::EntityStatus { entity_id, status } => {
                if entity_id == self.entity_id || self.entities.contains_key(&entity_id) {
                    match status {
                        EntityStatus::Hurt => {
                            self.conn.queue(&HurtAnimation {
                                entity_id,
                                yaw: 0.0,
                            })?;
                        }
                        EntityStatus::Death => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: entity_event::DEATH,
                            })?;
                        }
                        EntityStatus::InLove => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: entity_event::IN_LOVE_HEARTS,
                            })?;
                        }
                        EntityStatus::TotemUse => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: entity_event::PROTECTED_FROM_DEATH,
                            })?;
                        }
                        EntityStatus::FireworkExplode => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: entity_event::FIREWORKS_EXPLODE,
                            })?;
                        }
                        EntityStatus::ArmorStandHit => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: 32,
                            })?;
                        }
                        EntityStatus::FishingRodReelIn => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: entity_event::FISHING_ROD_REEL_IN,
                            })?;
                        }
                        EntityStatus::TendrilsShiver => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: entity_event::TENDRILS_SHIVER,
                            })?;
                        }
                        EntityStatus::MeleeAttack => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: entity_event::START_ATTACKING,
                            })?;
                        }
                        EntityStatus::GoatRamStart => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: 58,
                            })?;
                        }
                        EntityStatus::GoatRamStop => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: 59,
                            })?;
                        }
                        EntityStatus::Event(event_id) => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: event_id as _,
                            })?;
                        }
                        EntityStatus::SonicCharge => {
                            self.conn.queue(&EntityEvent {
                                entity_id,
                                event_id: entity_event::SONIC_CHARGE,
                            })?;
                        }
                    }
                }
            }
            ViewUpdate::EntityMobState { entity_id, mob } => {
                if let Some(TrackedEntity::Mob { baby, .. }) = self.entities.get_mut(&entity_id) {
                    let mut items = vec![(
                        entity_data::LIVING_HEALTH,
                        EntityDataValue::Float(mob.health),
                    )];
                    if *baby != mob.baby {
                        *baby = mob.baby;
                        items.extend(baby_data(&mob));
                    }
                    items.push((
                        entity_data::SHARED_FLAGS,
                        EntityDataValue::Byte(u8::from(mob.burning)),
                    ));
                    items.push((
                        entity_data::TICKS_FROZEN,
                        EntityDataValue::Int(mob.ticks_frozen),
                    ));
                    items.extend(custom_name_data(
                        mob.custom_name.as_ref(),
                        mob.name_visible,
                        true,
                    ));
                    items.extend(species_entity_data(&mob));
                    items.extend(creeper_data(&mob));
                    items.extend(pose_data(&mob, true));
                    self.conn.queue(&SetEntityData { entity_id, items })?;
                }
            }
            ViewUpdate::Explosion {
                center,
                radius,
                block_count,
                knockback,
                small,
                wind,
            } => {
                let particle = if wind {
                    particle_type::GUST_EMITTER_SMALL
                } else if small {
                    particle_type::EXPLOSION
                } else {
                    particle_type::EXPLOSION_EMITTER
                };
                self.conn.queue(&Explode {
                    x: center.x,
                    y: center.y,
                    z: center.z,
                    radius,
                    block_count: block_count as i32,
                    player_knockback: knockback.map(|v| [v.x, v.y, v.z]),
                    particle,
                    sound: Identifier::parse(if wind {
                        "minecraft:entity.wind_charge.wind_burst"
                    } else {
                        "minecraft:entity.generic.explode"
                    })
                    .expect("valid sound identifier"),
                    block_particles: if wind {
                        Vec::new()
                    } else {
                        vec![
                            (particle_type::POOF, 0.5, 1.0, 1),
                            (particle_type::SMOKE, 1.0, 1.0, 1),
                        ]
                    },
                    play_sound: true,
                })?;
            }
            ViewUpdate::AttributeModifiers { attributes } => {
                let attributes = attributes
                    .into_iter()
                    .map(|a| {
                        let modifiers = a
                            .modifiers
                            .into_iter()
                            .filter_map(|(id, amount, op)| {
                                Identifier::parse(&id)
                                    .ok()
                                    .map(|id| (id, amount, i32::from(op)))
                            })
                            .collect();
                        (a.attribute, a.base, modifiers)
                    })
                    .collect();
                self.conn.queue(&UpdateAttributeModifiers {
                    entity_id: self.entity_id,
                    attributes,
                })?;
            }
            ViewUpdate::Waypoint {
                op,
                id,
                style,
                color,
                position,
            } => {
                use composter_core::session::{WaypointOp, WaypointPosition};
                use composter_java_protocol::packets::play::clientbound as wp;
                let operation = match op {
                    WaypointOp::Track => wp::WaypointOperation::Track,
                    WaypointOp::Untrack => wp::WaypointOperation::Untrack,
                    WaypointOp::Update => wp::WaypointOperation::Update,
                };
                let data = match position {
                    WaypointPosition::Empty => wp::WaypointData::Empty,
                    WaypointPosition::Block([x, y, z]) => wp::WaypointData::Vec3i { x, y, z },
                    WaypointPosition::Chunk { x, z } => wp::WaypointData::Chunk { x, z },
                    WaypointPosition::Azimuth(angle) => wp::WaypointData::Azimuth(angle),
                };
                let icon = match (op, Identifier::parse(&style)) {
                    (WaypointOp::Untrack, _) | (_, Err(_)) => wp::WaypointIcon::null(),
                    (_, Ok(style)) => wp::WaypointIcon {
                        style,
                        color: color.map(|c| [(c >> 16) as u8, (c >> 8) as u8, c as u8]),
                    },
                };
                self.conn.queue(&wp::TrackedWaypoint {
                    operation,
                    id: wp::WaypointId::Uuid(id),
                    icon,
                    data,
                })?;
            }
            // The Java client flags its own spin attack itself.
            ViewUpdate::SpinAttack { .. } => {}
            ViewUpdate::ItemCooldown { item, ticks } => {
                if let Ok(group) = Identifier::parse(&item) {
                    self.conn.queue(&Cooldown {
                        group,
                        ticks: ticks as i32,
                    })?;
                }
            }
            ViewUpdate::AttackEffect {
                target,
                critical,
                magic,
            } => {
                if target == self.entity_id || self.entities.contains_key(&target) {
                    if critical {
                        self.conn.queue(&Animate {
                            entity_id: target,
                            action: play::animate::CRITICAL_HIT,
                        })?;
                    }
                    if magic {
                        self.conn.queue(&Animate {
                            entity_id: target,
                            action: play::animate::MAGIC_CRITICAL_HIT,
                        })?;
                    }
                }
            }
            ViewUpdate::SweepAttack {
                position,
                direction,
            } => {
                self.conn.queue(&LevelParticles {
                    particle: particle_type::SWEEP_ATTACK,
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    dist: [direction[0] as f32, 0.0, direction[1] as f32],
                    max_speed: 0.0,
                    count: 0,
                    override_limiter: false,
                    options: Vec::new(),
                })?;
            }
            ViewUpdate::Particle {
                id,
                position,
                delta,
                speed,
                count,
                force,
                options,
                ..
            } => {
                self.conn.queue(&LevelParticles {
                    particle: id,
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    dist: delta,
                    max_speed: speed,
                    count,
                    override_limiter: force,
                    options,
                })?;
            }
            ViewUpdate::BedrockFeedback(_) | ViewUpdate::StructureReadResult { .. } => {} // Bedrock-only UI
            ViewUpdate::Camera(entity) => {
                self.conn.queue(&SetCamera {
                    entity_id: entity.unwrap_or(self.entity_id),
                })?;
            }
            ViewUpdate::PostEffects(effects) => {
                self.conn.queue(
                    &composter_java_protocol::packets::play::clientbound::PostEffects {
                        effects: effects
                            .iter()
                            .filter_map(|e| Identifier::parse(e).ok())
                            .collect(),
                    },
                )?;
            }
            ViewUpdate::ShowDialog { registered, inline } => {
                self.conn
                    .queue(&composter_java_protocol::packets::play::clientbound::ShowDialog {
                        registered,
                        inline,
                    })?;
            }
            ViewUpdate::ChatCompletions { action, entries } => {
                self.conn.queue(
                    &composter_java_protocol::packets::play::clientbound::CustomChatCompletions {
                        action: i32::from(action),
                        entries,
                    },
                )?;
            }
            ViewUpdate::DemoScreen => {
                self.conn.queue(&GameEvent {
                    event: 5,
                    param: 0.0,
                })?;
            }
            ViewUpdate::PlayerRotation { yaw, pitch } => {
                self.conn.queue(&PlayerRotation {
                    yaw,
                    relative_yaw: false,
                    pitch,
                    relative_pitch: false,
                })?;
            }
            ViewUpdate::LookAt { x, y, z } => {
                self.conn
                    .queue(&composter_java_protocol::packets::play::clientbound::PlayerLookAt {
                        from_eyes: true,
                        x,
                        y,
                        z,
                        at_entity: None,
                    })?;
            }
            // Do not announce a signing session or advance history for an
            // in-flight message the recipient no longer accepts.
            ViewUpdate::PlayerChat { .. } | ViewUpdate::DisguisedChat { .. }
                if self.conn.preferences.chat_visibility != 0 => {}
            ViewUpdate::PlayerChat { sender, name, message, proof } => {
                use composter_java_protocol::generated::registries::chat_type;
                use composter_java_protocol::packets::play::clientbound as out;
                let global_index = self.chat_index;
                let mut packet = out::PlayerChat {
                    global_index,
                    sender,
                    index: 0,
                    signature: None,
                    content: message,
                    timestamp: now_millis(),
                    salt: 0,
                    last_seen: Vec::new(),
                    unsigned_content: None,
                    filter_mask: out::FilterMask::PassThrough,
                    chat_type: out::BoundChatType {
                        chat_type: chat_type::CHAT,
                        name: Component::text(&name),
                        target: None,
                    },
                };
                if let (Some(verifier), Some(proof)) = (&mut self.chat_verifier, proof)
                    && verifier.relay
                {
                    use crate::secure_chat::Publication;
                    match verifier.relay_to(&proof, &mut packet, now_millis()) {
                        Ok(Publication::Ready(Some(info))) => self.conn.queue(&info)?,
                        Ok(Publication::Ready(None)) => {}
                        Ok(Publication::Skip) => return Ok(None),
                        Err(reason) => return Ok(Some(reason.into())),
                    }
                }
                self.conn.queue(&packet)?;
                self.chat_index = self.chat_index.wrapping_add(1) & i32::MAX;
            }
            ViewUpdate::DisguisedChat { kind, name, message } => {
                use composter_core::session::DisguisedKind;
                use composter_java_protocol::generated::registries::chat_type;
                use composter_java_protocol::packets::play::clientbound as out;
                self.conn.queue(&out::DisguisedChat {
                    message: Component::text(&message),
                    chat_type: out::BoundChatType {
                        chat_type: match kind {
                            DisguisedKind::Say => chat_type::SAY_COMMAND,
                            DisguisedKind::Emote => chat_type::EMOTE_COMMAND,
                        },
                        name: Component::text(&name),
                        target: None,
                    },
                })?;
            }
            ViewUpdate::DeleteChat(signature) => {
                use composter_java_protocol::packets::play::clientbound::{DeleteChat, PackedSignature};
                let signature = match &self.chat_verifier {
                    Some(verifier) if verifier.relay => verifier.pack_deletion(&signature),
                    _ => PackedSignature::Full(signature),
                };
                self.conn.queue(&DeleteChat { signature })?;
            }
            ViewUpdate::TagsReloaded => {
                self.conn.queue(&composter_java_protocol::packets::play::clientbound::UpdateTags(
                    composter_java_protocol::sync::update_tags_packet(),
                ))?;
            }
            ViewUpdate::Reconfigure => {
                if !self.awaiting_configuration {
                    self.awaiting_configuration = true;
                    self.conn
                        .queue(&composter_java_protocol::packets::play::clientbound::StartConfiguration)?;
                }
            }
            ViewUpdate::ResourcePackPop(id) => {
                self.conn
                    .queue(&composter_java_protocol::packets::play::clientbound::ResourcePackPop { id })?;
            }
            ViewUpdate::ClearDialog => {
                self.conn
                    .queue(&composter_java_protocol::packets::play::clientbound::ClearDialog)?;
            }
            ViewUpdate::EntityName { entity_id, custom_name, name_visible } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: custom_name_data(custom_name.as_ref(), name_visible, true),
                    })?;
                }
            }
            ViewUpdate::EntityFire { entity_id, on_fire } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: vec![(
                            entity_data::SHARED_FLAGS,
                            EntityDataValue::Byte(if on_fire {
                                entity_data::FLAG_ON_FIRE
                            } else {
                                0
                            }),
                        )],
                    })?;
                }
            }
            ViewUpdate::EntityFlags {
                entity_id,
                sneaking,
                sprinting,
                swimming,
                gliding,
                invisible,
                glowing,
                on_fire,
            } => {
                if entity_id == self.entity_id || self.entities.contains_key(&entity_id) {
                    let mut flags = 0u8;
                    if on_fire {
                        flags |= entity_data::FLAG_ON_FIRE;
                    }
                    if invisible {
                        flags |= entity_data::FLAG_INVISIBLE;
                    }
                    if glowing {
                        flags |= entity_data::FLAG_GLOWING;
                    }
                    if sneaking {
                        flags |= entity_data::FLAG_SNEAKING;
                    }
                    if sprinting {
                        flags |= entity_data::FLAG_SPRINTING;
                    }
                    if swimming {
                        flags |= entity_data::FLAG_SWIMMING;
                    }
                    if gliding {
                        flags |= entity_data::FLAG_FALL_FLYING;
                    }
                    let pose_id = if gliding {
                        pose::FALL_FLYING
                    } else if swimming {
                        pose::SWIMMING
                    } else if sneaking {
                        pose::CROUCHING
                    } else {
                        pose::STANDING
                    };
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: vec![
                            (entity_data::SHARED_FLAGS, EntityDataValue::Byte(flags)),
                            (entity_data::POSE, EntityDataValue::Pose(pose_id)),
                        ],
                    })?;
                }
            }
            ViewUpdate::EntitySleeping { entity_id, bed } => {
                if entity_id == self.entity_id || self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: vec![
                            (
                                entity_data::POSE,
                                EntityDataValue::Pose(if bed.is_some() {
                                    pose::SLEEPING
                                } else {
                                    pose::STANDING
                                }),
                            ),
                            (
                                entity_data::SLEEPING_POS,
                                EntityDataValue::OptionalBlockPos(
                                    bed.map(|b| WireBlockPos::new(b.x, b.y, b.z)),
                                ),
                            ),
                        ],
                    })?;
                    if bed.is_none() && entity_id == self.entity_id {
                        self.conn.queue(&Animate {
                            entity_id,
                            action: play::animate::WAKE_UP,
                        })?;
                    }
                }
            }
            ViewUpdate::NoRespawnBlock => {
                self.conn.queue(&GameEvent {
                    event: game_event::NO_RESPAWN_BLOCK_AVAILABLE,
                    param: 0.0,
                })?;
            }
            ViewUpdate::Border(update) => match update {
                BorderUpdate::Initialize {
                    center_x,
                    center_z,
                    old_size,
                    new_size,
                    lerp_ticks,
                    absolute_max_size,
                    warning_blocks,
                    warning_ticks,
                } => self.conn.queue(&InitializeBorder {
                    center_x,
                    center_z,
                    old_size,
                    new_size,
                    lerp_ticks,
                    absolute_max_size,
                    warning_blocks,
                    warning_ticks,
                })?,
                BorderUpdate::Center { x, z } => self.conn.queue(&SetBorderCenter { x, z })?,
                BorderUpdate::Size(size) => self.conn.queue(&SetBorderSize { size })?,
                BorderUpdate::Lerp {
                    old_size,
                    new_size,
                    ticks,
                } => self.conn.queue(&SetBorderLerpSize {
                    old_size,
                    new_size,
                    ticks,
                })?,
                BorderUpdate::WarningTime(ticks) => {
                    self.conn.queue(&SetBorderWarningDelay { ticks })?;
                }
                BorderUpdate::WarningBlocks(blocks) => {
                    self.conn.queue(&SetBorderWarningDistance { blocks })?;
                }
            },
            ViewUpdate::EntityUse {
                entity_id,
                using,
                blocking: _,
                spinning,
            } => {
                if matches!(
                    self.entities.get(&entity_id),
                    Some(TrackedEntity::Player { .. } | TrackedEntity::Mob { .. })
                ) {
                    let flags = match using {
                        None => 0,
                        Some(Hand::Main) => entity_data::LIVING_FLAG_USING,
                        Some(Hand::Off) => {
                            entity_data::LIVING_FLAG_USING | entity_data::LIVING_FLAG_OFF_HAND
                        }
                    } | if spinning {
                        entity_data::LIVING_FLAG_SPIN_ATTACK
                    } else {
                        0
                    };
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: vec![(entity_data::LIVING_FLAGS, EntityDataValue::Byte(flags))],
                    })?;
                }
            }
            ViewUpdate::FishingHook {
                entity_id,
                hooked,
                biting,
            } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: vec![
                            (
                                entity_data::FISHING_HOOK_HOOKED_ENTITY,
                                EntityDataValue::Int(hooked.map_or(0, |id| id + 1)),
                            ),
                            (
                                entity_data::FISHING_HOOK_BITING,
                                EntityDataValue::Boolean(biting),
                            ),
                        ],
                    })?;
                }
            }
            ViewUpdate::ProjectileState { entity_id, state } => {
                if let Some(&TrackedEntity::Shot { trident }) = self.entities.get(&entity_id) {
                    let items = shot_entity_data(&state, trident);
                    self.conn.queue(&SetEntityData { entity_id, items })?;
                }
            }
            ViewUpdate::EntityEquipment {
                entity_id,
                slot,
                item,
            } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEquipment {
                        entity_id,
                        slots: vec![(wire_equipment_slot(slot), item.as_ref().map(item_to_wire))],
                    })?;
                }
            }
            ViewUpdate::EntityItem { entity_id, stack } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: vec![(
                            entity_data::ITEM_STACK,
                            EntityDataValue::ItemStack(Some(Box::new(item_to_wire(&stack)))),
                        )],
                    })?;
                }
            }
            ViewUpdate::ItemPickup {
                item,
                collector,
                count,
            } => {
                self.conn.queue(&TakeItemEntity {
                    item_id: item,
                    player_id: collector,
                    amount: i32::from(count),
                })?;
            }
            ViewUpdate::PistonStroke {
                pos,
                piston,
                facing,
                extending,
                leave_pushed_block,
                settled,
                ..
            } => {
                // Without the pre-stroke chunks a client cannot resolve the moved
                // structure. In that case its queued snapshot/normal updates suffice.
                if settled
                    .iter()
                    .all(|(p, _)| self.chunks.state(p.chunk()) == ChunkState::Sent)
                {
                    // Give an overlapping stroke its real starting states first.
                    for &(p, _) in settled.iter() {
                        if let Some((_, state)) = self.snapshot_pistons.remove(&p) {
                            self.block_change(p, state)?;
                        }
                        if let Some((_, state)) = self.piston_updates.remove(&p) {
                            self.block_change(p, state)?;
                        }
                    }
                    let direction = match facing {
                        Face::Down => 0,
                        Face::Up => 1,
                        Face::North => 2,
                        Face::South => 3,
                        Face::West => 4,
                        Face::East => 5,
                    };
                    self.conn.queue(&BlockEvent {
                        pos: WireBlockPos::new(pos.x, pos.y, pos.z),
                        block: i32::from(
                            composter_data::blocks::block_id(piston).expect("piston has a block id"),
                        ),
                        b0: if extending {
                            0
                        } else if leave_pushed_block {
                            2
                        } else {
                            1
                        },
                        b1: direction,
                    })?;
                    let finish = Instant::now() + CHUNK_TICK * 2;
                    self.piston_updates
                        .extend(settled.iter().map(|&(p, s)| (p, (finish, s))));
                }
            }
            ViewUpdate::TransientBlock { pos, state } => {
                // on_update has already flushed the actual block; don't mutate the snapshot.
                if self.chunks.state(pos.chunk()) == ChunkState::Sent {
                    self.conn.queue(&AddTransientBlock {
                        pos: wire_block_pos(pos),
                        state: i32::try_from(state.0).unwrap_or(0),
                    })?;
                }
            }
            ViewUpdate::BlockChange { pos, state } => {
                if self
                    .piston_updates
                    .get(&pos)
                    .is_none_or(|(_, final_state)| *final_state != state)
                {
                    self.piston_updates.remove(&pos);
                    self.snapshot_pistons.remove(&pos);
                    self.batch_block_change(pos, state);
                }
            }
            ViewUpdate::BlockBreakProgress {
                breaker,
                pos,
                stage,
            } => {
                self.conn.queue(&BlockDestruction {
                    entity_id: breaker,
                    pos: WireBlockPos::new(pos.x, pos.y, pos.z),
                    progress: stage.unwrap_or(10),
                })?;
            }
            ViewUpdate::BlockBreakEffect { pos, state } => {
                self.conn.queue(&LevelEvent {
                    event: level_event::PARTICLES_DESTROY_BLOCK,
                    pos: WireBlockPos::new(pos.x, pos.y, pos.z),
                    data: i32::try_from(state.0).unwrap_or(0),
                    global: false,
                })?;
            }
            ViewUpdate::LevelEvent { kind, pos, data } => {
                self.conn.queue(&LevelEvent {
                    event: kind,
                    pos: WireBlockPos::new(pos.x, pos.y, pos.z),
                    data,
                    global: false,
                })?;
            }
            ViewUpdate::RedstoneTorchBurnout(pos) => {
                self.conn.queue(&LevelEvent {
                    event: level_event::REDSTONE_TORCH_BURNOUT,
                    pos: WireBlockPos::new(pos.x, pos.y, pos.z),
                    data: 0,
                    global: false,
                })?;
            }
            ViewUpdate::BlockEntity { pos, state, entity } => {
                if self.chunks.apply_block_entity(pos, &entity) == ChunkState::Sent
                    && let Some((type_id, data)) = crate::block_entities::update_tag(state, &entity)
                {
                    self.conn.queue(&BlockEntityData {
                        pos: WireBlockPos::new(pos.x, pos.y, pos.z),
                        type_id,
                        data,
                    })?;
                }
            }
            ViewUpdate::OpenSignEditor { pos, front } => {
                self.conn.queue(&OpenSignEditor {
                    pos: WireBlockPos::new(pos.x, pos.y, pos.z),
                    is_front_text: front,
                })?;
            }
            ViewUpdate::BlockEvent {
                pos,
                state,
                kind,
                data,
            } => {
                if let Some(block) = composter_data::blocks::block_id(state) {
                    self.conn.queue(&BlockEvent {
                        pos: WireBlockPos::new(pos.x, pos.y, pos.z),
                        b0: kind,
                        b1: data,
                        block: i32::from(block),
                    })?;
                }
            }
            ViewUpdate::Record {
                pos, playing, song, ..
            } => {
                self.conn.queue(&LevelEvent {
                    event: if playing {
                        level_event::JUKEBOX_SONG
                    } else {
                        level_event::STOP_JUKEBOX_SONG
                    },
                    pos: WireBlockPos::new(pos.x, pos.y, pos.z),
                    data: if playing { song } else { 0 },
                    global: false,
                })?;
            }
            ViewUpdate::ContainerLid { pos, state, open } => {
                if let Some(block) = composter_data::blocks::block_id(state) {
                    self.conn.queue(&BlockEvent {
                        pos: WireBlockPos::new(pos.x, pos.y, pos.z),
                        b0: 1,
                        b1: u8::from(open),
                        block: i32::from(block),
                    })?;
                }
            }
            ViewUpdate::LightUpdate(chunk) => match self.chunks.state(chunk.pos) {
                // The newer snapshot replaces the queued one and carries the new light.
                ChunkState::Queued => self.chunks.load(chunk),
                ChunkState::Sent => self.conn.queue(&LightUpdate {
                    x: chunk.pos.x,
                    z: chunk.pos.z,
                    light: encode_light_in(&chunk, self.dimension),
                })?,
                ChunkState::Absent => {}
            },
            ViewUpdate::SetSlot { slot, item } => {
                if let Some(pkt) = self.inventory.on_set_slot(slot, item) {
                    match pkt {
                        SlotPacket::PlayerInventory(p) => self.conn.queue(&p)?,
                        SlotPacket::Cursor(p) => self.conn.queue(&p)?,
                        SlotPacket::ContainerSlot(p) => self.conn.queue(&p)?,
                    }
                }
            }
            // Bedrock opens the window of a vehicle as an entity container; Java sees a chest or a
            // hopper.
            ViewUpdate::VehicleContainer { .. } | ViewUpdate::BundleChest(_) => {}
            ViewUpdate::HeldSlot(slot) => {
                if slot < HOTBAR_SLOTS {
                    self.inventory.set_held_slot(slot);
                    self.conn.queue(&SetHeldSlot {
                        slot: i32::from(slot),
                    })?;
                }
            }
            ViewUpdate::OpenContainer {
                kind,
                title,
                pos: _,
                items,
            } => {
                let (open_screen, content) = self.inventory.on_open_container(kind, &title, items);
                match self.inventory.mount_screen_open() {
                    Some(mount) => self.conn.queue(&mount)?,
                    None => self.conn.queue(&open_screen)?,
                }
                self.conn.queue(&content)?;
            }
            ViewUpdate::CloseContainer => {
                if let Some(close) = self.inventory.on_server_close() {
                    self.conn.queue(&close)?;
                }
            }
            ViewUpdate::FurnaceProgress {
                burn,
                burn_total,
                cook,
                cook_total,
            } => {
                if let Some(packets) = self
                    .inventory
                    .furnace_progress([burn, burn_total, cook, cook_total])
                {
                    for packet in packets {
                        self.conn.queue(&packet)?;
                    }
                }
            }
            ViewUpdate::EnchantOptions { offers, seed } => {
                for packet in self.inventory.enchant_data(&offers, seed) {
                    self.conn.queue(&packet)?;
                }
            }
            ViewUpdate::MerchantOffers(info) => {
                if let Some(packet) = self.inventory.merchant_offers(&info) {
                    self.conn.queue(&packet)?;
                }
            }
            ViewUpdate::AnvilCost(cost) => {
                if let Some(packet) = self.inventory.anvil_cost(cost) {
                    self.conn.queue(&packet)?;
                }
            }
            ViewUpdate::OpenBook { hand } => {
                self.conn.queue(&OpenBook {
                    hand: i32::from(hand == Hand::Off),
                })?;
            }
            ViewUpdate::MenuData { index, value } => {
                if let Some(packet) = self.inventory.menu_data(index, value) {
                    self.conn.queue(&packet)?;
                }
            }
            ViewUpdate::StationData(value) => {
                if let Some(packet) = self.inventory.station_data(value) {
                    self.conn.queue(&packet)?;
                }
            }
            ViewUpdate::BrewingProgress {
                brew_time,
                total_brew_time: _,
                fuel,
                total_fuel: _,
            } => {
                if let Some(packets) = self.inventory.brewing_progress(brew_time, fuel) {
                    for packet in packets {
                        self.conn.queue(&packet)?;
                    }
                }
            }
            ViewUpdate::EffectUpdate(effect) => {
                self.conn.queue(&UpdateMobEffect {
                    entity_id: self.entity_id,
                    effect: i32::from(effect.effect),
                    details: EffectDetails {
                        amplifier: i32::from(effect.amplifier),
                        duration: effect.duration,
                        ambient: effect.ambient,
                        show_particles: effect.show_particles,
                        show_icon: effect.show_icon,
                    },
                })?;
            }
            ViewUpdate::EffectRemoved(effect) => {
                self.conn.queue(&RemoveMobEffect {
                    entity_id: self.entity_id,
                    effect: i32::from(effect),
                })?;
            }
            ViewUpdate::HealthExtras {
                max_health,
                absorption,
            } => {
                self.conn.queue(&UpdateAttributes {
                    entity_id: self.entity_id,
                    attributes: vec![(ATTRIBUTE_MAX_HEALTH, f64::from(max_health))],
                })?;
                self.conn.queue(&SetEntityData {
                    entity_id: self.entity_id,
                    items: vec![(
                        entity_data::PLAYER_ABSORPTION,
                        EntityDataValue::Float(absorption),
                    )],
                })?;
            }
            ViewUpdate::HangingUpdate { entity_id, hanging } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: hanging_data(&hanging),
                    })?;
                    if let composter_core::session::HangingAppearance::ArmorStand(stand) = &hanging.kind {
                        self.conn.queue(&armor_stand_equipment(entity_id, stand))?;
                    }
                }
            }
            ViewUpdate::CurrentStructureFeature(_) => {} // Bedrock-only surface.
            ViewUpdate::MapData(map) => {
                self.conn.queue(&map_item_data(&map))?;
            }
            ViewUpdate::CrystalBeam {
                entity_id,
                beam_target,
            } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: vec![(
                            entity_data::CRYSTAL_BEAM_TARGET,
                            EntityDataValue::OptionalBlockPos(beam_target.map(wire_block_pos)),
                        )],
                    })?;
                }
            }
            ViewUpdate::BossBar { id, update, .. } => {
                self.conn.queue(&BossEvent {
                    id,
                    action: boss_event_action(&update),
                })?;
            }
            ViewUpdate::AreaEffectCloudRadius { entity_id, radius, visual } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(&SetEntityData {
                        entity_id,
                        items: cloud_entity_data(radius, visual.as_ref()),
                    })?;
                }
            }
            ViewUpdate::Health {
                health,
                food,
                saturation,
            } => {
                self.conn.queue(&SetHealth {
                    health,
                    food: i32::from(food),
                    saturation,
                })?;
            }
            ViewUpdate::CombatEnter => {
                self.conn.queue(&PlayerCombatEnter)?;
            }
            ViewUpdate::CombatEnd { duration } => {
                self.conn.queue(&PlayerCombatEnd { duration })?;
            }
            ViewUpdate::Died { message } => {
                self.conn.queue(&PlayerCombatKill {
                    player_id: self.entity_id,
                    message: Component::from_legacy(&message),
                })?;
            }
            ViewUpdate::Respawn { position, rotation, spawn_dimension, spawn, spawn_rotation } => {
                let compass = Self::default_spawn_packet(spawn_dimension, spawn, spawn_rotation)?;
                self.respawn(position, rotation, 0, compass)?;
            }
            ViewUpdate::ChangeDimension(change) => {
                self.dimension = change.dimension;
                let key = change.dimension.key();
                if let Some(spawn) = &mut self.spawn_info
                    && let Ok(dimension) = Identifier::parse(key)
                {
                    spawn.dimension_type = registries::entry_id(
                        "minecraft:dimension_type",
                        change.dimension.type_key(),
                    )
                    .unwrap_or(registries::dimension_type::OVERWORLD);
                    spawn.dimension = dimension;
                    spawn.seed = change.seed;
                    spawn.is_flat = change.is_flat;
                    spawn.sea_level = change.sea_level;
                    spawn.game_mode = wire_mode(self.game_mode);
                }
                let compass = Self::default_spawn_packet(
                    change.spawn_dimension, change.spawn, change.spawn_rotation,
                )?;
                // The new client level has no weather; the core tells it again if it rains.
                self.weather = (false, 0.0, 0.0);
                self.respawn(
                    change.position,
                    change.rotation,
                    if change.keep_data {
                        respawn_flags::KEEP_ALL_DATA
                    } else {
                        0
                    },
                    compass,
                )?;
            }
            ViewUpdate::GameMode(mode, flying) => {
                self.game_mode = mode;
                self.flying = flying;
                if let Some(spawn) = &mut self.spawn_info {
                    spawn.previous_game_mode = Some(spawn.game_mode);
                    spawn.game_mode = wire_mode(mode);
                }
                self.conn.queue(&GameEvent {
                    event: game_event::CHANGE_GAME_MODE,
                    param: wire_mode(mode).id() as f32,
                })?;
                self.conn.queue(&abilities(mode, flying))?;
            }
            ViewUpdate::Flying(flying) => {
                self.flying = flying;
            }
            ViewUpdate::WinGame { credits } => {
                // `GameEvent.WIN_GAME`: 1 rolls the credits, 0 skips to the respawn request.
                self.conn.queue(&GameEvent {
                    event: game_event::WIN_GAME,
                    param: if credits { 1.0 } else { 0.0 },
                })?;
            }
            ViewUpdate::Op(op) => {
                self.is_op = op;
                self.conn.queue(&EntityEvent {
                    entity_id: self.entity_id,
                    event_id: if op {
                        entity_event::PERMISSION_LEVEL_OWNERS
                    } else {
                        entity_event::PERMISSION_LEVEL_ALL
                    },
                })?;
            }
            ViewUpdate::PermissionLevel(level) => {
                self.conn.queue(&EntityEvent {
                    entity_id: self.entity_id,
                    event_id: entity_event::PERMISSION_LEVEL_ALL + level.min(4) as i8,
                })?;
            }
            ViewUpdate::ItemUseFinished { .. } => {
                self.conn.queue(&EntityEvent {
                    entity_id: self.entity_id,
                    event_id: entity_event::USE_ITEM_COMPLETE,
                })?;
            }
            ViewUpdate::Synced(token) => {
                if token == INV_SYNC_TOKEN {
                    self.inv_sync_in_flight = false;
                    let content = self.inventory.full_content();
                    self.conn.queue(&content)?;
                    if self.inv_sync_pending {
                        self.inv_sync_pending = false;
                        kick = self.request_inventory_sync();
                    }
                } else {
                    let (ack, next) = self.acks.on_synced(token);
                    if let Some(sequence) = ack {
                        self.conn.queue(&BlockChangedAck { sequence })?;
                    }
                    if let Some(token) = next {
                        // A full queue disconnects the client; otherwise this acknowledgement and
                        // every later one would never be sent.
                        kick = send_barrier(&self.actions, &mut self.acks, token);
                    }
                }
            }
            // Only Bedrock submits numbered recipe transactions.
            ViewUpdate::CraftRecipeResult { .. } => {}
            ViewUpdate::RecipeBookAdd { recipes, initial } => {
                crate::recipe_book::queue_add(self.conn, &recipes, initial)?;
            }
            ViewUpdate::PlaceGhostRecipe(name) => {
                if let Some(container_id) = self.inventory.recipe_menu()
                    && let Some(display) = composter_data::recipe_book::displays(&name)
                        .and_then(|entries| entries.into_iter().next())
                        .and_then(|(_, entry)| composter_java_protocol::recipe_display::display_of_entry(&entry))
                {
                    self.conn.queue(&composter_java_protocol::packets::play::clientbound::PlaceGhostRecipe {
                        container_id,
                        display,
                    })?;
                }
            }
            ViewUpdate::RecipeBookRemove(recipes) => {
                crate::recipe_book::queue_remove(self.conn, &recipes)?;
            }
            ViewUpdate::EntityEffect { entity, effect } => {
                self.conn.queue(&UpdateMobEffect {
                    entity_id: entity,
                    effect: i32::from(effect.effect),
                    details: EffectDetails {
                        amplifier: i32::from(effect.amplifier),
                        duration: effect.duration,
                        ambient: effect.ambient,
                        show_particles: effect.show_particles,
                        show_icon: effect.show_icon,
                    },
                })?;
            }
            ViewUpdate::EntityEffectRemoved { entity, effect } => {
                self.conn.queue(&RemoveMobEffect {
                    entity_id: entity,
                    effect: i32::from(effect),
                })?;
            }
            ViewUpdate::ServerLinks(links) => {
                use composter_java_protocol::packets::play::clientbound::{ServerLink, ServerLinks};
                self.conn.queue(&ServerLinks {
                    links: links
                        .into_iter()
                        .map(|(known, label, url)| ServerLink {
                            known_type: known.map(i32::from),
                            label: known.is_none().then_some(composter_nbt::Tag::String(label)),
                            url,
                        })
                        .collect(),
                })?;
            }
            ViewUpdate::ResourcePack {
                id,
                url,
                hash,
                required,
                prompt,
            } => {
                self.conn.queue(
                    &composter_java_protocol::packets::play::clientbound::ResourcePackPush {
                        id,
                        url,
                        hash,
                        required,
                        prompt: prompt.map(composter_nbt::Tag::String),
                    },
                )?;
            }
            ViewUpdate::RecipesChanged { removed_displays } => {
                crate::recipe_book::queue_remove_displays(self.conn, &removed_displays)?;
                crate::recipe_book::queue_update(self.conn)?;
            }
            ViewUpdate::Advancements {
                reset,
                added,
                removed,
                progress,
            } => {
                crate::advancements::queue_update(self.conn, reset, &added, &removed, &progress)?;
            }
            ViewUpdate::SelectAdvancementTab(tab) => {
                crate::advancements::queue_select_tab(self.conn, tab.as_deref())?;
            }
            // Handled by the caller (it ends the loop).
            ViewUpdate::Disconnect { .. } => {}
        }
        Ok(kick)
    }

    fn finish_piston_updates(&mut self) -> Result<(), ConnError> {
        let now = Instant::now();
        let due: Vec<_> = self
            .piston_updates
            .extract_if(|_, (deadline, _)| *deadline <= now)
            .collect();
        for (pos, (_, state)) in due {
            self.block_change(pos, state)?;
        }
        Ok(())
    }

    /// Queues a block change for the end of the burst, unless the client has no such chunk yet
    /// (then it is only patched into the waiting snapshot).
    fn batch_block_change(&mut self, pos: BlockPos, state: BlockState) {
        if self.chunks.apply_block(pos, state) == ChunkState::Sent {
            self.pending_blocks.push((pos, state));
        }
    }

    /// Sends the queued block changes: one `block_update` for a section with a single change,
    /// a `section_blocks_update` for a section with several (the last state of a block wins).
    fn flush_blocks(&mut self) -> Result<(), ConnError> {
        if self.pending_blocks.is_empty() {
            return Ok(());
        }
        type SectionChanges = ((i32, i32, i32), Vec<(u16, u32)>);
        let mut sections: Vec<SectionChanges> = Vec::new();
        for (pos, state) in std::mem::take(&mut self.pending_blocks) {
            let section = (pos.x >> 4, pos.y >> 4, pos.z >> 4);
            let local = (((pos.x & 15) << 8) | ((pos.z & 15) << 4) | (pos.y & 15)) as u16;
            let state = state.0;
            let index = match sections.iter().position(|(key, _)| *key == section) {
                Some(index) => index,
                None => {
                    sections.push((section, Vec::new()));
                    sections.len() - 1
                }
            };
            let changes = &mut sections[index].1;
            match changes.iter_mut().find(|(at, _)| *at == local) {
                Some(change) => change.1 = state,
                None => changes.push((local, state)),
            }
        }
        for ((section_x, section_y, section_z), changes) in sections {
            if let [(local, state)] = changes[..] {
                self.conn.queue(&BlockUpdate {
                    pos: WireBlockPos::new(
                        (section_x << 4) + i32::from(local >> 8),
                        (section_y << 4) + i32::from(local & 15),
                        (section_z << 4) + i32::from((local >> 4) & 15),
                    ),
                    state: i32::try_from(state).unwrap_or(0),
                })?;
            } else {
                self.conn.queue(&SectionBlocksUpdate {
                    section_x,
                    section_y,
                    section_z,
                    changes,
                })?;
            }
        }
        Ok(())
    }

    fn block_change(&mut self, pos: BlockPos, state: BlockState) -> Result<(), ConnError> {
        // A chunk still waiting for its batch is patched in place; sending the packet now
        // would be lost on the client, which does not have the chunk yet.
        if self.chunks.apply_block(pos, state) == ChunkState::Sent {
            self.conn.queue(&BlockUpdate {
                pos: WireBlockPos::new(pos.x, pos.y, pos.z),
                state: i32::try_from(state.0).unwrap_or(0),
            })?;
        }
        Ok(())
    }

    /// Sends what differs between the scoreboard this client knows and `new`.
    fn apply_scoreboard(
        &mut self,
        new: &composter_world::scoreboard::Scoreboard,
    ) -> Result<(), ConnError> {
        use composter_world::scoreboard::{
            COLORS, Collision, DISPLAY_SLOTS, RenderType, Team, Visibility,
        };
        let old = std::mem::take(&mut self.board);
        let render = |r: RenderType| i32::from(r == RenderType::Hearts);
        // Objectives.
        for o in &old.objectives {
            if new.objective(&o.name).is_none() {
                self.conn.queue(&SetObjective {
                    name: o.name.clone(),
                    method: 1,
                    display_name: Component::default(),
                    render_type: 0,
                })?;
            }
        }
        let mut dropped_slots = Vec::new();
        for o in &new.objectives {
            match old.objective(&o.name) {
                None => self.conn.queue(&SetObjective {
                    name: o.name.clone(),
                    method: 0,
                    display_name: Component::from_legacy(&o.display_name),
                    render_type: render(o.render),
                })?,
                Some(prev) if prev.display_name != o.display_name || prev.render != o.render => {
                    self.conn.queue(&SetObjective {
                        name: o.name.clone(),
                        method: 2,
                        display_name: Component::from_legacy(&o.display_name),
                        render_type: render(o.render),
                    })?
                }
                Some(_) => {}
            }
        }
        // A removed objective empties its slots on the client.
        for (slot, name) in &old.display {
            if new.objective(name).is_none() {
                dropped_slots.push(slot.clone());
            }
        }
        for (id, slot) in DISPLAY_SLOTS.iter().enumerate() {
            let before = old
                .display
                .get(*slot)
                .filter(|_| !dropped_slots.iter().any(|s| s == slot));
            let after = new.display.get(*slot);
            if before != after {
                self.conn.queue(&SetDisplayObjective {
                    slot: id as i32,
                    objective_name: after.cloned().unwrap_or_default(),
                })?;
            }
        }
        // Scores.
        for (holder, per) in &old.scores {
            for objective in per.keys() {
                let kept = new.objective(objective).is_some();
                if kept && new.score(holder, objective).is_none() {
                    self.conn.queue(&ResetScore {
                        owner: holder.clone(),
                        objective_name: Some(objective.clone()),
                    })?;
                }
            }
        }
        for (holder, per) in &new.scores {
            for (objective, score) in per {
                let known = old
                    .score(holder, objective)
                    .filter(|_| old.objective(objective).is_some());
                if known.map(|s| s.value) != Some(score.value) {
                    self.conn.queue(&SetScore {
                        owner: holder.clone(),
                        objective_name: objective.clone(),
                        score: score.value,
                        display: None,
                    })?;
                }
            }
        }
        // Teams.
        let params = |t: &Team| TeamParameters {
            display_name: Component::from_legacy(&t.display_name),
            prefix: Component::from_legacy(&t.prefix),
            suffix: Component::from_legacy(&t.suffix),
            name_tag_visibility: match t.name_tag_visibility {
                Visibility::Always => 0,
                Visibility::Never => 1,
                Visibility::HideForOtherTeams => 2,
                Visibility::HideForOwnTeam => 3,
            },
            collision_rule: match t.collision {
                Collision::Always => 0,
                Collision::Never => 1,
                Collision::PushOtherTeams => 2,
                Collision::PushOwnTeam => 3,
            },
            color: t
                .color
                .and_then(|c| COLORS.iter().position(|(n, _)| *n == c))
                .map(|i| i as i32),
            options: u8::from(t.friendly_fire) | u8::from(t.see_friendly_invisibles) << 1,
        };
        for t in &old.teams {
            if new.team(&t.name).is_none() {
                self.conn.queue(&SetPlayerTeam {
                    name: t.name.clone(),
                    method: 1,
                    parameters: None,
                    players: Vec::new(),
                })?;
            }
        }
        for t in &new.teams {
            match old.team(&t.name) {
                None => self.conn.queue(&SetPlayerTeam {
                    name: t.name.clone(),
                    method: 0,
                    parameters: Some(params(t)),
                    players: t.members.iter().cloned().collect(),
                })?,
                Some(prev) => {
                    if params(prev) != params(t) {
                        self.conn.queue(&SetPlayerTeam {
                            name: t.name.clone(),
                            method: 2,
                            parameters: Some(params(t)),
                            players: Vec::new(),
                        })?;
                    }
                    let joined: Vec<String> =
                        t.members.difference(&prev.members).cloned().collect();
                    let left: Vec<String> = prev.members.difference(&t.members).cloned().collect();
                    if !joined.is_empty() {
                        self.conn.queue(&SetPlayerTeam {
                            name: t.name.clone(),
                            method: 3,
                            parameters: None,
                            players: joined,
                        })?;
                    }
                    if !left.is_empty() {
                        self.conn.queue(&SetPlayerTeam {
                            name: t.name.clone(),
                            method: 4,
                            parameters: None,
                            players: left,
                        })?;
                    }
                }
            }
        }
        self.board = new.clone();
        Ok(())
    }

    fn update_sidebar(&mut self, sidebar: Option<Sidebar>) -> Result<(), ConnError> {
        let Some(sb) = sidebar else {
            if self.sidebar.active {
                self.conn.queue(&SetObjective {
                    name: SIDEBAR_OBJECTIVE.to_string(),
                    method: 1, // remove
                    display_name: Component::default(),
                    render_type: 0,
                })?;
                self.sidebar.active = false;
                self.sidebar.owners.clear();
            }
            return Ok(());
        };
        let method = if self.sidebar.active { 2 } else { 0 };
        self.conn.queue(&SetObjective {
            name: SIDEBAR_OBJECTIVE.to_string(),
            method,
            display_name: Component::from_legacy(&sb.title),
            render_type: 0,
        })?;
        if !self.sidebar.active {
            self.conn.queue(&SetDisplayObjective {
                slot: 1, // SIDEBAR
                objective_name: SIDEBAR_OBJECTIVE.to_string(),
            })?;
            self.sidebar.active = true;
        }
        // Reset previous line owners before writing the new lines.
        for owner in self.sidebar.owners.drain(..) {
            self.conn.queue(&ResetScore {
                owner,
                objective_name: Some(SIDEBAR_OBJECTIVE.to_string()),
            })?;
        }
        for (i, (text, score)) in sb.lines.into_iter().take(15).enumerate() {
            let owner = format!("mcs_line_{i}");
            self.conn.queue(&SetScore {
                owner: owner.clone(),
                objective_name: SIDEBAR_OBJECTIVE.to_string(),
                score,
                display: Some(Component::from_legacy(&text)),
            })?;
            self.sidebar.owners.push(owner);
        }
        Ok(())
    }

    fn entity_spawn(&mut self, spawn: &EntitySpawn) -> Result<(), ConnError> {
        match &spawn.kind {
            EntityKind::Player => {
                // The core has no separate head yaw yet: the head follows the body.
                let head = pack_degrees(spawn.rotation.yaw);
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type: entity_type::PLAYER,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: spawn.velocity.x,
                    dy: spawn.velocity.y,
                    dz: spawn.velocity.z,
                    x_rot: pack_degrees(spawn.rotation.pitch),
                    y_rot: head,
                    y_head_rot: head,
                    data: 0,
                })?;
                self.entities
                    .insert(spawn.entity_id, TrackedEntity::Player { last_head: head });
            }
            EntityKind::Item { stack } => {
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type: entity_type::ITEM,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: spawn.velocity.x,
                    dy: spawn.velocity.y,
                    dz: spawn.velocity.z,
                    x_rot: 0,
                    y_rot: 0,
                    y_head_rot: 0,
                    data: 0,
                })?;
                self.conn.queue(&SetEntityData {
                    entity_id: spawn.entity_id,
                    items: vec![(
                        entity_data::ITEM_STACK,
                        EntityDataValue::ItemStack(Some(Box::new(item_to_wire(stack)))),
                    )],
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    TrackedEntity::Item {
                        last_qpos: quantize_item_pos(spawn.position),
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::Special(special) => {
                // The markers never get here; the others are plain entities with synched data.
                let Some(entity_type) = composter_data::entities::id(special.kind.name()) else {
                    return Ok(());
                };
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type: entity_type as i32,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: 0.0,
                    dy: 0.0,
                    dz: 0.0,
                    x_rot: pack_degrees(spawn.rotation.pitch),
                    y_rot: pack_degrees(spawn.rotation.yaw),
                    y_head_rot: pack_degrees(spawn.rotation.yaw),
                    data: 0,
                })?;
                let items = special_entity_data(&special.data);
                if !items.is_empty() {
                    self.conn.queue(&SetEntityData {
                        entity_id: spawn.entity_id,
                        items,
                    })?;
                }
                self.entities
                    .insert(spawn.entity_id, TrackedEntity::Projectile);
            }
            EntityKind::Lightning => {
                let entity_type = composter_data::entities::id("minecraft:lightning_bolt")
                    .expect("vanilla lightning bolt type") as i32;
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: 0.0,
                    dy: 0.0,
                    dz: 0.0,
                    x_rot: 0,
                    y_rot: 0,
                    y_head_rot: 0,
                    data: 0,
                })?;
                self.entities
                    .insert(spawn.entity_id, TrackedEntity::Projectile);
            }
            EntityKind::Projectile { kind, owner, stack } => {
                let entity_type = composter_data::entities::id(kind.entity_name())
                    .expect("vanilla projectile type") as i32;
                let yaw = pack_degrees(spawn.rotation.yaw);
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: spawn.velocity.x,
                    dy: spawn.velocity.y,
                    dz: spawn.velocity.z,
                    x_rot: pack_degrees(spawn.rotation.pitch),
                    y_rot: yaw,
                    y_head_rot: yaw,
                    data: *owner,
                })?;
                // Arrows and tridents render from their type; slot 8 is their flags byte, while
                // thrown items and fireballs carry their item stack there.
                if let Some(item_slot) =
                    composter_data::entity_data::find_field(kind.entity_name(), "DATA_ITEM_STACK")
                        .or_else(|| {
                            composter_data::entity_data::find_field(
                                kind.entity_name(),
                                "DATA_ID_FIREWORKS_ITEM",
                            )
                        })
                        .filter(|_| !kind.is_shot())
                {
                    self.conn.queue(&SetEntityData {
                        entity_id: spawn.entity_id,
                        items: vec![(
                            item_slot.id,
                            EntityDataValue::ItemStack(Some(Box::new(item_to_wire(stack)))),
                        )],
                    })?;
                }
                // `WitherSkull.DATA_DANGEROUS`: the blue skull.
                if matches!(kind, composter_core::session::ProjectileKind::DangerousWitherSkull)
                    && let Some(a) = composter_data::entity_data::find_field(kind.entity_name(), "DATA_DANGEROUS")
                {
                    self.conn.queue(&SetEntityData {
                        entity_id: spawn.entity_id,
                        items: vec![(a.id, EntityDataValue::Boolean(true))],
                    })?;
                }
                if matches!(
                    kind,
                    composter_core::session::ProjectileKind::Fireball
                        | composter_core::session::ProjectileKind::SmallFireball
                        | composter_core::session::ProjectileKind::DragonFireball
                        | composter_core::session::ProjectileKind::WindCharge
                        | composter_core::session::ProjectileKind::BreezeWindCharge
                        | composter_core::session::ProjectileKind::WitherSkull
                        | composter_core::session::ProjectileKind::DangerousWitherSkull
                ) {
                    self.hurting.insert(spawn.entity_id);
                }
                self.entities.insert(
                    spawn.entity_id,
                    if kind.is_shot() {
                        TrackedEntity::Shot {
                            trident: matches!(kind, composter_core::session::ProjectileKind::Trident),
                        }
                    } else {
                        TrackedEntity::Projectile
                    },
                );
            }
            EntityKind::Vehicle(vehicle) => {
                let entity_type =
                    composter_data::entities::id(vehicle.name).expect("vanilla vehicle type") as i32;
                let yaw = pack_degrees(spawn.rotation.yaw);
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: spawn.velocity.x,
                    dy: spawn.velocity.y,
                    dz: spawn.velocity.z,
                    x_rot: 0,
                    y_rot: yaw,
                    y_head_rot: yaw,
                    data: 0,
                })?;
                let boat = vehicle.name.ends_with("_boat") || vehicle.name.ends_with("_raft");
                if boat && vehicle.paddles != (false, false) {
                    let (left, right) = vehicle.paddles;
                    self.conn.queue(&paddle_data(spawn.entity_id, left, right))?;
                }
                if vehicle.name.ends_with("minecart") {
                    self.minecarts.insert(spawn.entity_id);
                }
                self.entities.insert(
                    spawn.entity_id,
                    if boat {
                        TrackedEntity::Boat
                    } else {
                        TrackedEntity::Projectile
                    },
                );
            }
            EntityKind::AreaEffectCloud { radius, visual, .. } => {
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type: ENTITY_TYPE_AREA_EFFECT_CLOUD,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: 0.0,
                    dy: 0.0,
                    dz: 0.0,
                    x_rot: 0,
                    y_rot: 0,
                    y_head_rot: 0,
                    data: 0,
                })?;
                self.conn.queue(&SetEntityData {
                    entity_id: spawn.entity_id,
                    items: cloud_entity_data(*radius, Some(visual)),
                })?;
                self.entities
                    .insert(spawn.entity_id, TrackedEntity::Projectile);
            }
            EntityKind::Hanging(hanging) => {
                let name = match &hanging.kind {
                    composter_core::session::HangingAppearance::ItemFrame { glow: true, .. } => {
                        "minecraft:glow_item_frame"
                    }
                    composter_core::session::HangingAppearance::ItemFrame { .. } => {
                        "minecraft:item_frame"
                    }
                    composter_core::session::HangingAppearance::Painting { .. } => "minecraft:painting",
                    composter_core::session::HangingAppearance::Cushion { .. } => "minecraft:cushion",
                    composter_core::session::HangingAppearance::ArmorStand(_) => "minecraft:armor_stand",
                };
                let free = matches!(
                    hanging.kind,
                    composter_core::session::HangingAppearance::Cushion { .. }
                        | composter_core::session::HangingAppearance::ArmorStand(_)
                );
                let (data, x_rot, y_rot) = match hanging.facing {
                    Face::Down => (0, 90.0, 0.0),
                    Face::Up => (1, -90.0, 0.0),
                    Face::North => (2, 0.0, 180.0),
                    Face::South => (3, 0.0, 0.0),
                    Face::West => (4, 0.0, 90.0),
                    Face::East => (5, 0.0, 270.0),
                };
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type: composter_data::entities::id(name).expect("vanilla hanging type") as i32,
                    x: if free {
                        spawn.position.x
                    } else {
                        f64::from(hanging.block_pos.x)
                    },
                    y: if free {
                        spawn.position.y
                    } else {
                        f64::from(hanging.block_pos.y)
                    },
                    z: if free {
                        spawn.position.z
                    } else {
                        f64::from(hanging.block_pos.z)
                    },
                    dx: 0.0,
                    dy: 0.0,
                    dz: 0.0,
                    x_rot: if free { 0 } else { pack_degrees(x_rot) },
                    y_rot: if free {
                        pack_degrees(spawn.rotation.yaw)
                    } else {
                        pack_degrees(y_rot)
                    },
                    y_head_rot: 0,
                    data: if free { 0 } else { data },
                })?;
                self.conn.queue(&SetEntityData {
                    entity_id: spawn.entity_id,
                    items: hanging_data(hanging),
                })?;
                if let composter_core::session::HangingAppearance::ArmorStand(stand) = &hanging.kind {
                    self.conn
                        .queue(&armor_stand_equipment(spawn.entity_id, stand))?;
                }
                self.entities
                    .insert(spawn.entity_id, TrackedEntity::Projectile);
            }
            EntityKind::EndCrystal {
                beam_target,
                show_bottom,
            } => {
                let entity_type = composter_data::entities::id("minecraft:end_crystal")
                    .expect("vanilla end crystal type") as i32;
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: 0.0,
                    dy: 0.0,
                    dz: 0.0,
                    x_rot: 0,
                    y_rot: 0,
                    y_head_rot: 0,
                    data: 0,
                })?;
                self.conn.queue(&SetEntityData {
                    entity_id: spawn.entity_id,
                    items: vec![
                        (
                            entity_data::CRYSTAL_BEAM_TARGET,
                            EntityDataValue::OptionalBlockPos(beam_target.map(wire_block_pos)),
                        ),
                        (
                            entity_data::CRYSTAL_SHOW_BOTTOM,
                            EntityDataValue::Boolean(*show_bottom),
                        ),
                    ],
                })?;
                self.entities
                    .insert(spawn.entity_id, TrackedEntity::Projectile);
            }
            EntityKind::FallingBlock { state } => {
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type: composter_data::entities::id("minecraft:falling_block")
                        .expect("vanilla falling block type")
                        as i32,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: spawn.velocity.x,
                    dy: spawn.velocity.y,
                    dz: spawn.velocity.z,
                    x_rot: 0,
                    y_rot: 0,
                    y_head_rot: 0,
                    data: state.0 as i32,
                })?;
                self.entities
                    .insert(spawn.entity_id, TrackedEntity::Projectile);
            }
            EntityKind::PrimedTnt { fuse } => {
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type: entity_type::TNT,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: spawn.velocity.x,
                    dy: spawn.velocity.y,
                    dz: spawn.velocity.z,
                    x_rot: 0,
                    y_rot: 0,
                    y_head_rot: 0,
                    data: 0,
                })?;
                self.conn.queue(&SetEntityData {
                    entity_id: spawn.entity_id,
                    items: vec![(entity_data::TNT_FUSE, EntityDataValue::Int(*fuse))],
                })?;
                self.entities
                    .insert(spawn.entity_id, TrackedEntity::Projectile);
            }
            EntityKind::ExperienceOrb { value } => {
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type: entity_type::EXPERIENCE_ORB,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: spawn.velocity.x,
                    dy: spawn.velocity.y,
                    dz: spawn.velocity.z,
                    x_rot: 0,
                    y_rot: pack_degrees(spawn.rotation.yaw),
                    y_head_rot: 0,
                    data: 0,
                })?;
                self.conn.queue(&SetEntityData {
                    entity_id: spawn.entity_id,
                    items: vec![(
                        entity_data::EXPERIENCE_ORB_VALUE,
                        EntityDataValue::Int(*value),
                    )],
                })?;
                self.entities
                    .insert(spawn.entity_id, TrackedEntity::ExperienceOrb);
            }
            EntityKind::Mob(mob) => {
                if let Some(name) = composter_data::entities::name(mob.kind) {
                    self.entity_names.insert(spawn.entity_id, name);
                }
                let head = pack_degrees(spawn.rotation.yaw);
                self.conn.queue(&AddEntity {
                    entity_id: spawn.entity_id,
                    uuid: spawn.uuid,
                    entity_type: mob.kind as i32,
                    x: spawn.position.x,
                    y: spawn.position.y,
                    z: spawn.position.z,
                    dx: spawn.velocity.x,
                    dy: spawn.velocity.y,
                    dz: spawn.velocity.z,
                    x_rot: pack_degrees(spawn.rotation.pitch),
                    y_rot: head,
                    y_head_rot: head,
                    data: 0,
                })?;
                self.conn.queue(&SetEntityData {
                    entity_id: spawn.entity_id,
                    items: mob_spawn_data(mob),
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    TrackedEntity::Mob {
                        last_head: head,
                        baby: mob.baby,
                    },
                );
            }
        }
        if self.entities.contains_key(&spawn.entity_id) {
            // The clients now hold the spawn position: the base of the first delta.
            self.moves.insert(
                spawn.entity_id,
                MoveState::new(spawn.position, spawn.rotation, false),
            );
        }
        // `Entity.DATA_CUSTOM_NAME` of everything that is not a mob or an armor stand (those write theirs above).
        if spawn.custom_name.is_some() || spawn.name_visible {
            self.conn.queue(&SetEntityData {
                entity_id: spawn.entity_id,
                items: custom_name_data(spawn.custom_name.as_ref(), spawn.name_visible, false),
            })?;
        }
        Ok(())
    }

    fn entity_move(
        &mut self,
        entity_id: i32,
        position: Position,
        rotation: Rotation,
        on_ground: bool,
    ) -> Result<(), ConnError> {
        let Some(tracked) = self.entities.get_mut(&entity_id) else {
            return Ok(());
        };
        // The core currently publishes one sample at a time. A tracked living
        // entity consumes one interpolation step for that sample. Never invent
        // intermediate waypoints or a duration from elapsed wall-clock time.
        use play::clientbound::{DeltaStep, PositionStep, SteppedEntityPositionSync};
        let stepped = matches!(tracked, TrackedEntity::Player { .. } | TrackedEntity::Mob { .. });
        let path = |[x, y, z]: [i16; 3]| {
            if stepped {
                VecDelta::Stepped(vec![DeltaStep { ticks: 1, x, y, z }])
            } else {
                VecDelta::Linear { x, y, z }
            }
        };
        let mut head_changed = None;
        let mut always = false;
        match tracked {
            TrackedEntity::Player { last_head } | TrackedEntity::Mob { last_head, .. } => {
                let head = pack_degrees(rotation.yaw);
                if head != *last_head {
                    head_changed = Some(head);
                }
                *last_head = head;
            }
            TrackedEntity::Item {
                last_qpos,
                last_on_ground,
            } => {
                let qpos = quantize_item_pos(position);
                if qpos == *last_qpos && on_ground == *last_on_ground {
                    return Ok(());
                }
                *last_qpos = qpos;
                *last_on_ground = on_ground;
            }
            // The client of a boat's rider moves it itself.
            TrackedEntity::Boat if self.riding == Some(entity_id) => return Ok(()),
            // `ServerEntity`: an arrow sends its position and rotation every time.
            TrackedEntity::Shot { .. } => always = true,
            TrackedEntity::Boat | TrackedEntity::Projectile | TrackedEntity::ExperienceOrb => {}
        }
        if self.minecart_improvements && self.minecarts.contains(&entity_id) {
            // `ServerEntity.handleMinecartPosRot`: one interpolation step of the minecart.
            let state = self
                .moves
                .entry(entity_id)
                .or_insert_with(|| MoveState::new(position, rotation, on_ground));
            let movement = [
                position.x - state.base.x,
                position.y - state.base.y,
                position.z - state.base.z,
            ];
            state.base = position;
            self.conn.queue(&MoveMinecartAlongTrack {
                entity_id,
                steps: vec![MinecartStep {
                    position: [position.x, position.y, position.z],
                    movement,
                    y_rot: pack_degrees(rotation.yaw),
                    x_rot: pack_degrees(rotation.pitch),
                    weight: 1.0,
                }],
            })?;
            return Ok(());
        }
        let kind = match self.moves.get_mut(&entity_id) {
            Some(state) => state.next(position, rotation, on_ground, always),
            None => {
                // The first move of an entity the client has only from its spawn packet.
                self.moves
                    .insert(entity_id, MoveState::new(position, rotation, on_ground));
                MoveKind::Sync
            }
        };
        let (y_rot, x_rot) = (pack_degrees(rotation.yaw), pack_degrees(rotation.pitch));
        match kind {
            MoveKind::None => {}
            MoveKind::Rot => self.conn.queue(&MoveEntityRot {
                entity_id,
                y_rot,
                x_rot,
                on_ground,
            })?,
            MoveKind::Pos { delta } => self.conn.queue(&MoveEntityPos {
                entity_id,
                delta: path(delta),
                on_ground,
            })?,
            MoveKind::PosRot { delta } => self.conn.queue(&MoveEntityPosRot {
                entity_id,
                delta: path(delta),
                y_rot,
                x_rot,
                on_ground,
            })?,
            MoveKind::Sync if stepped => self.conn.queue(&SteppedEntityPositionSync {
                entity_id,
                steps: vec![PositionStep {
                    x: position.x,
                    y: position.y,
                    z: position.z,
                    ticks: 1,
                }],
                yaw: rotation.yaw,
                pitch: rotation.pitch,
                on_ground,
            })?,
            MoveKind::Sync => self.conn.queue(&EntityPositionSync {
                entity_id,
                x: position.x,
                y: position.y,
                z: position.z,
                yaw: rotation.yaw,
                pitch: rotation.pitch,
                on_ground,
            })?,
            MoveKind::Teleport => self.conn.queue(&TeleportEntity {
                entity_id,
                x: position.x,
                y: position.y,
                z: position.z,
                dx: 0.0,
                dy: 0.0,
                dz: 0.0,
                yaw: rotation.yaw,
                pitch: rotation.pitch,
                relatives: 0,
                on_ground,
            })?,
        }
        // The sync packet does not carry the head yaw; it is a separate packet.
        if let Some(head) = head_changed {
            self.conn.queue(&RotateHead {
                entity_id,
                y_head_rot: head,
            })?;
        }
        Ok(())
    }

    fn teleport(&mut self, position: Position, rotation: Rotation) -> Result<(), ConnError> {
        let teleport_id = self.teleports.start();
        self.conn.queue(&PlayerPosition {
            teleport_id,
            x: position.x,
            y: position.y,
            z: position.z,
            dx: 0.0,
            dy: 0.0,
            dz: 0.0,
            yaw: rotation.yaw,
            pitch: rotation.pitch,
            relatives: 0,
        })?;
        Ok(())
    }

    /// A `Respawn` packet (a respawn after death, or a dimension change that has already updated
    /// `spawn_info`), then everything a fresh level needs: the client forgets all chunks and
    /// entities.
    fn respawn(
        &mut self,
        position: Position,
        rotation: Rotation,
        data_to_keep: u8,
        compass: SetDefaultSpawnPosition,
    ) -> Result<(), ConnError> {
        self.entities.clear();
        self.moves.clear();
        self.hurting.clear();
        self.minecarts.clear();
        self.chunks.reset();
        self.piston_updates.clear();
        self.snapshot_pistons.clear();
        if let Some(spawn) = self.spawn_info.clone() {
            self.conn.queue(&Respawn {
                spawn,
                data_to_keep,
            })?;
        }
        self.conn.queue(&abilities(self.game_mode, self.flying))?;
        self.teleport(position, rotation)?;
        self.conn.queue(&SetChunkCacheRadius {
            radius: i32::from(self.view_distance),
        })?;
        self.conn.queue(&compass)?;
        self.conn.queue(&SetHeldSlot {
            slot: i32::from(self.inventory.held_slot()),
        })?;
        let content = self.inventory.full_content();
        self.conn.queue(&content)?;
        self.conn.queue(&GameEvent {
            event: game_event::LEVEL_CHUNKS_LOAD_START,
            param: 0.0,
        })?;
        if self.is_op {
            self.conn.queue(&EntityEvent {
                entity_id: self.entity_id,
                event_id: entity_event::PERMISSION_LEVEL_OWNERS,
            })?;
        }
        Ok(())
    }

    /// The level the client is in and the level of its compass target are
    /// independent, including after a portal or a personal-bed respawn.
    fn default_spawn_packet(
        dimension: Dimension,
        (x, y, z): (i32, i32, i32),
        rotation: Rotation,
    ) -> Result<SetDefaultSpawnPosition, ConnError> {
        let dimension = Identifier::parse(dimension.key())
            .map_err(|e| ConnError::Protocol(e.to_string()))?;
        Ok(SetDefaultSpawnPosition {
            dimension,
            pos: composter_java_protocol::codec::BlockPos::new(x, y, z),
            yaw: rotation.yaw,
            pitch: rotation.pitch,
        })
    }

    fn on_join(&mut self, info: &JoinInfo) -> Result<(), ConnError> {
        self.dimension = Dimension::from_key(&info.dimension).unwrap_or(Dimension::Overworld);
        let dimension =
            Identifier::parse(&info.dimension).map_err(|e| ConnError::Protocol(e.to_string()))?;
        let dimension_type =
            registries::entry_id("minecraft:dimension_type", self.dimension.type_key())
                .unwrap_or(registries::dimension_type::OVERWORLD);
        let mode = wire_mode(info.game_mode);
        let spawn = SpawnInfo {
            dimension_type,
            dimension,
            seed: info.seed,
            game_mode: mode,
            previous_game_mode: None,
            is_debug: false,
            is_flat: info.is_flat,
            last_death_location: None,
            portal_cooldown: 0,
            sea_level: info.sea_level,
        };
        self.entity_id = info.entity_id;
        self.game_mode = info.game_mode;
        self.flying = info.flying;
        self.view_distance = info.view_distance;
        self.is_op = info.op;
        self.spawn_info = Some(spawn.clone());
        self.conn.queue(&Login {
            entity_id: info.entity_id,
            hardcore: info.hardcore,
            levels: info
                .levels
                .iter()
                .filter_map(|key| Identifier::parse(key).ok())
                .collect(),
            max_players: i32::try_from(info.max_players).unwrap_or(i32::MAX),
            view_distance: i32::from(info.view_distance),
            simulation_distance: i32::from(info.simulation_distance),
            reduced_debug_info: info.rules.flag(Rule::ReducedDebugInfo),
            show_death_screen: !info.rules.flag(Rule::ImmediateRespawn),
            do_limited_crafting: info.rules.flag(Rule::LimitedCrafting),
            spawn,
            online_mode: false,
            enforces_secure_chat: self.enforce_secure,
        })?;
        self.difficulty = info.difficulty as i32;
        self.conn.queue(&ChangeDifficulty {
            difficulty: self.difficulty,
            locked: false,
        })?;
        self.conn.queue(&play::clientbound::ServerData {
            motd: Component::text(self.motd.clone()),
            icon: None,
        })?;
        self.conn.queue(&abilities(info.game_mode, self.flying))?;
        self.teleport(info.position, info.rotation)?;
        self.conn.queue(&SetChunkCacheRadius {
            radius: i32::from(info.view_distance),
        })?;
        self.conn.queue(&SetSimulationDistance {
            distance: i32::from(info.simulation_distance),
        })?;
        self.conn.queue(&Self::default_spawn_packet(
            info.spawn_dimension, info.spawn, info.spawn_rotation,
        )?)?;
        // Without this event the client waits for chunks forever.
        self.conn.queue(&GameEvent {
            event: game_event::LEVEL_CHUNKS_LOAD_START,
            param: 0.0,
        })?;
        if info.op {
            self.conn.queue(&EntityEvent {
                entity_id: info.entity_id,
                event_id: entity_event::PERMISSION_LEVEL_OWNERS,
            })?;
        }
        Ok(())
    }

    /// Sends the next chunk batch if the client has acknowledged the previous one.
    fn pump_chunks(&mut self) {
        let Some(batch) = self.chunks.next_batch() else {
            return;
        };
        let mut packets: Vec<LevelChunkWithLight> = Vec::with_capacity(batch.len());
        for chunk in &batch {
            match encode_chunk_in(chunk, self.dimension) {
                Ok(packet) => {
                    for motion in &chunk.moving_pistons {
                        let p = motion.pos;
                        let final_state =
                            chunk.get_block((p.x & 15) as usize, p.y, (p.z & 15) as usize);
                        self.snapshot_pistons.insert(p, (motion.order, final_state));
                    }
                    packets.push(packet);
                }
                Err(error) => {
                    tracing::error!(%error, x = chunk.pos.x, z = chunk.pos.z, "cannot encode chunk")
                }
            }
        }
        if packets.is_empty() {
            self.chunks.batch_aborted();
            return;
        }
        let queued = self.conn.queue(&ChunkBatchStart).and_then(|()| {
            for packet in &packets {
                self.conn.queue(packet)?;
            }
            self.conn.queue(&ChunkBatchFinished {
                batch_size: packets.len() as i32,
            })
        });
        if let Err(error) = queued {
            // Encoding failures are bugs on our side, not the client's; the write buffer may now
            // hold a partial batch, so end the connection instead of confusing the client.
            tracing::error!(%error, "cannot queue chunk batch");
            self.chunks.batch_aborted();
        }
    }
}

/// The entity data of [`composter_core::session::SpeciesPose`], by the field names of the entity
/// classes.
fn species_pose_data(mob: &MobState) -> Vec<(u8, EntityDataValue)> {
    use composter_core::session::SpeciesPose;
    let name = mob_entity_name(mob);
    let mut items = Vec::new();
    let mut push = |class: &str, field: &str, value: EntityDataValue| {
        if let Some(a) = composter_data::entity_data::find(name, class, field) {
            items.push((a.id, value));
        }
    };
    match mob.pose.species {
        SpeciesPose::None => {}
        SpeciesPose::Pose(pose) => {
            items.push((entity_data::POSE, EntityDataValue::Pose(i32::from(pose))));
        }
        SpeciesPose::Flags(flags) => {
            let class = if name == "bee" { "Bee" } else { "Fox" };
            push(class, "DATA_FLAGS_ID", EntityDataValue::Byte(flags));
        }
        SpeciesPose::State(state) => {
            let (class, field) = if name == "armadillo" {
                ("Armadillo", "ARMADILLO_STATE")
            } else {
                ("Sniffer", "DATA_STATE")
            };
            if let Some(a) = composter_data::entity_data::find(name, class, field) {
                items.push((
                    a.id,
                    EntityDataValue::Varint(a.serializer, i32::from(state)),
                ));
            }
        }
        SpeciesPose::Wool { color, sheared } => {
            push(
                "Sheep",
                "DATA_WOOL_ID",
                EntityDataValue::Byte(color | if sheared { 16 } else { 0 }),
            );
        }
        SpeciesPose::Pumpkin(on) => {
            push(
                "SnowGolem",
                "DATA_PUMPKIN_ID",
                EntityDataValue::Byte(if on { 16 } else { 0 }),
            );
        }
        SpeciesPose::Sheared(sheared) => {
            push("Bogged", "DATA_SHEARED", EntityDataValue::Boolean(sheared));
        }
        SpeciesPose::PlayingDead(dead) => {
            push(
                "Axolotl",
                "DATA_PLAYING_DEAD",
                EntityDataValue::Boolean(dead),
            );
        }
        SpeciesPose::Shulker { face, peek, color } => {
            push(
                "Shulker",
                "DATA_ATTACH_FACE_ID",
                EntityDataValue::Direction(i32::from(face)),
            );
            push("Shulker", "DATA_PEEK_ID", EntityDataValue::Byte(peek));
            push("Shulker", "DATA_COLOR_ID", EntityDataValue::Byte(color));
        }
    }
    for extra in mob.pose.extra.iter().flatten() {
        use composter_core::session::ExtraValue;
        let Some(a) = composter_data::entity_data::find(name, extra.class, extra.field) else {
            continue;
        };
        let value = match extra.value {
            ExtraValue::Bool(v) => EntityDataValue::Boolean(v),
            ExtraValue::Byte(v) => EntityDataValue::Byte(v),
            ExtraValue::Int(v) => EntityDataValue::Int(v),
            ExtraValue::Long(v) => EntityDataValue::Long(v),
            ExtraValue::Pose(v) => EntityDataValue::Pose(i32::from(v)),
            ExtraValue::Registry(v) => EntityDataValue::Varint(a.serializer, v),
            ExtraValue::Optional(v) => EntityDataValue::OptionalUnsignedInt(v),
        };
        items.push((a.id, value));
    }
    items
}

/// Entity data of the species that have their own (slime size, spider climbing flag).
fn species_entity_data(mob: &MobState) -> Vec<(u8, EntityDataValue)> {
    let name = mob_entity_name(mob);
    let find = |class: &str, field: &str| composter_data::entity_data::find(name, class, field);
    let mut items = Vec::new();
    if let Some(npc) = mob.npc {
        if let Some(a) = find("AbstractVillager", "DATA_UNHAPPY_COUNTER") {
            items.push((a.id, EntityDataValue::Int(i32::from(npc.unhappy) * 40)));
        }
        if npc.villager {
            if let Some(a) = find("Villager", "DATA_VILLAGER_DATA") {
                items.push((
                    a.id,
                    EntityDataValue::VillagerData(
                        i32::from(npc.villager_type),
                        i32::from(npc.profession),
                        npc.level,
                    ),
                ));
            }
            if let Some(a) = find("Villager", "DATA_VILLAGER_DATA_FINALIZED") {
                items.push((a.id, EntityDataValue::Boolean(true)));
            }
        }
    } else if mob.size > 0 {
        if let Some(a) = find("AbstractCubeMob", "ID_SIZE") {
            items.push((a.id, EntityDataValue::Int(i32::from(mob.size))));
        }
    } else if let Some(a) = find("Spider", "DATA_FLAGS_ID") {
        items.push((a.id, EntityDataValue::Byte(u8::from(mob.climbing))));
    }
    if let Some(pet) = mob.pose.pet
        && let Some(a) = composter_data::entity_data::find_field(name, "DATA_VARIANT_ID")
    {
        let value = if name == "minecraft:cat" {
            use registries::cat_variant as id;
            EntityDataValue::CatVariant(match pet.variant {
                "all_black" => id::ALL_BLACK, "british_shorthair" => id::BRITISH_SHORTHAIR,
                "calico" => id::CALICO, "jellie" => id::JELLIE, "persian" => id::PERSIAN,
                "ragdoll" => id::RAGDOLL, "red" => id::RED, "siamese" => id::SIAMESE,
                "tabby" => id::TABBY, "white" => id::WHITE, _ => id::BLACK,
            })
        } else {
            use registries::wolf_variant as id;
            EntityDataValue::WolfVariant(match pet.variant {
                "ashen" => id::ASHEN, "black" => id::BLACK, "chestnut" => id::CHESTNUT,
                "rusty" => id::RUSTY, "snowy" => id::SNOWY, "spotted" => id::SPOTTED,
                "striped" => id::STRIPED, "woods" => id::WOODS, _ => id::PALE,
            })
        };
        items.push((a.id, value));
    }
    // Fox type, llama, axolotl and parrot variants are plain ints on their own class.
    if let Some(variant) = mob.pose.variant
        && let Some(a) = ["DATA_TYPE_ID", "DATA_VARIANT_ID", "DATA_VARIANT"]
            .iter()
            .filter_map(|field| composter_data::entity_data::find_field(name, field))
            .find(|a| a.serializer == composter_java_protocol::generated::entity_data::serializer::INT)
    {
        items.push((a.id, EntityDataValue::Int(variant)));
    }
    if let Some((screaming, left, right)) = mob.pose.goat {
        for (field, value) in [
            ("DATA_IS_SCREAMING_GOAT", screaming),
            ("DATA_HAS_LEFT_HORN", left),
            ("DATA_HAS_RIGHT_HORN", right),
        ] {
            if let Some(a) = find("Goat", field) {
                items.push((a.id, EntityDataValue::Boolean(value)));
            }
        }
    }
    items.extend(species_pose_data(mob));
    if let Some(state) = mob.pose.carried
        && let Some(a) = composter_data::entity_data::find_field(name, "DATA_CARRY_STATE")
    {
        items.push((a.id, EntityDataValue::OptionalBlockState(state as i32)));
    }
    items
}

#[cfg(test)]
mod tests {
    #[test]
    fn move_state_follows_server_entity() {
        let at = |x: f64, y: f64, z: f64| Position { x, y, z };
        let rot = |yaw: f32, pitch: f32| Rotation { yaw, pitch };
        let mut m = MoveState::new(at(0.0, 64.0, 0.0), rot(0.0, 0.0), true);
        // A step of a quarter block is a relative move in 1/4096 blocks.
        assert_eq!(
            m.next(at(0.25, 64.0, 0.0), rot(0.0, 0.0), true, false),
            MoveKind::Pos { delta: [1024, 0, 0] }
        );
        // Standing still sends nothing (the forced update falls on tick 0 only).
        assert_eq!(m.next(at(0.25, 64.0, 0.0), rot(0.0, 0.0), true, false), MoveKind::None);
        // A turn alone is a rotation packet; a step while turning carries both.
        assert_eq!(m.next(at(0.25, 64.0, 0.0), rot(90.0, 0.0), true, false), MoveKind::Rot);
        assert_eq!(
            m.next(at(0.25, 65.0, 0.0), rot(180.0, 0.0), true, false),
            MoveKind::PosRot { delta: [0, 4096, 0] }
        );
        // Leaving the ground is a full sync; so is landing.
        assert_eq!(m.next(at(0.25, 65.0, 0.0), rot(180.0, 0.0), false, false), MoveKind::Sync);
        // A jump of more than 8 blocks does not fit a delta of shorts.
        assert_eq!(m.next(at(20.0, 65.0, 0.0), rot(180.0, 0.0), false, false), MoveKind::Teleport);
        // After the teleport the base is the new position.
        assert_eq!(
            m.next(at(20.5, 65.0, 0.0), rot(180.0, 0.0), false, false),
            MoveKind::Pos { delta: [2048, 0, 0] }
        );
        // An arrow always says both.
        assert!(matches!(
            m.next(at(20.5, 65.0, 0.0), rot(180.0, 0.0), false, true),
            MoveKind::PosRot { delta: [0, 0, 0] }
        ));
        // A full sync is forced every 400 moves.
        let mut m = MoveState::new(at(0.0, 0.0, 0.0), rot(0.0, 0.0), true);
        let mut syncs = 0;
        for _ in 0..401 {
            if m.next(at(0.0, 0.0, 0.0), rot(0.0, 0.0), true, false) == MoveKind::Sync {
                syncs += 1;
            }
        }
        assert_eq!(syncs, 1);
    }

    use super::*;

    #[test]
    fn creative_abilities_preserve_actual_flight_state() {
        let airborne = abilities(GameMode::Creative, true);
        assert!(airborne.can_fly && airborne.flying);
        let grounded = abilities(GameMode::Creative, false);
        assert!(grounded.can_fly && !grounded.flying);
    }

    #[tokio::test]
    async fn options_screen_queries_and_tick_manager_packets_are_wired() {
        use composter_java_protocol::packets::Packet;
        use composter_java_protocol::packets::play::{clientbound as out, serverbound as inb};
        use tokio::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (client, server) = tokio::join!(
            TcpStream::connect(listener.local_addr().unwrap()),
            listener.accept()
        );
        let mut client = client.unwrap();
        let mut conn = Conn::new(server.unwrap().0);
        conn.set_state(composter_java_protocol::State::Play);
        let (actions, mut seen) = mpsc::channel(32);
        let mut play = Play::new(&mut conn, actions);
        play.entity_id = 7;
        play.entities.insert(9, TrackedEntity::Projectile);

        // Chat acknowledgements: this server sends no signed chat, so only 0 is valid.
        assert_eq!(
            play.on_packet(ServerboundPacket::PlayChatAck(inb::ChatAck { offset: 0 }))
                .unwrap(),
            None
        );
        assert_eq!(
            play.on_packet(ServerboundPacket::PlayChatAck(inb::ChatAck { offset: 1 }))
                .unwrap()
                .as_deref(),
            Some("Chat message validation failure")
        );
        let session = inb::ChatSessionUpdate {
            session_id: uuid::Uuid::nil(),
            expires_at: 0,
            key: vec![1; 8],
            key_signature: vec![2; 8],
        };
        assert_eq!(
            play.on_packet(ServerboundPacket::PlayChatSessionUpdate(session))
                .unwrap(),
            None
        );
        assert!(seen.try_recv().is_err());

        // Requests turn into core actions.
        play.on_packet(ServerboundPacket::PlayChangeDifficulty(
            inb::ChangeDifficulty { difficulty: 3 },
        ))
        .unwrap();
        play.on_packet(ServerboundPacket::PlayChangeDifficulty(
            inb::ChangeDifficulty { difficulty: 9 },
        ))
        .unwrap();
        play.on_packet(ServerboundPacket::PlayLockDifficulty(inb::LockDifficulty {
            locked: true,
        }))
        .unwrap();
        play.on_packet(ServerboundPacket::PlayBlockEntityTagQuery(
            inb::BlockEntityTagQuery {
                transaction_id: 4,
                pos: WireBlockPos::new(1, 2, 3),
            },
        ))
        .unwrap();
        play.on_packet(ServerboundPacket::PlayEntityTagQuery(inb::EntityTagQuery {
            transaction_id: 5,
            entity_id: 9,
        }))
        .unwrap();
        play.on_packet(ServerboundPacket::PlaySetCommandMinecart(
            inb::SetCommandMinecart {
                entity_id: 9,
                command: "say hi".into(),
                track_output: false,
            },
        ))
        .unwrap();
        play.on_packet(ServerboundPacket::PlaySpectatorAction(
            inb::SpectatorAction { entity_id: Some(9) },
        ))
        .unwrap();
        play.on_packet(ServerboundPacket::PlaySpectatorAction(
            inb::SpectatorAction { entity_id: None },
        ))
        .unwrap();
        play.on_packet(ServerboundPacket::PlayBundleItemSelected(
            inb::BundleItemSelected {
                slot_id: 1,
                selected_item_index: 0,
            },
        ))
        .unwrap();
        let mut got = Vec::new();
        while let Ok(action) = seen.try_recv() {
            got.push(action);
        }
        assert!(matches!(
            got[0],
            ClientAction::RequestDifficulty(composter_world::Difficulty::Hard)
        ));
        assert!(matches!(got[1], ClientAction::LockDifficulty(true)));
        assert!(
            matches!(got[2], ClientAction::QueryBlockTag { transaction_id: 4, pos } if pos == BlockPos::new(1, 2, 3))
        );
        assert!(matches!(
            got[3],
            ClientAction::QueryEntityTag {
                transaction_id: 5,
                entity_id: 9
            }
        ));
        assert!(
            matches!(&got[4], ClientAction::SetCommandMinecart { entity_id: 9, command, track_output: false } if command == "say hi")
        );
        assert!(matches!(got[5], ClientAction::SpectatorAction(9)));
        // An invalid difficulty, an empty spectator action and a selection outside a carried bundle do nothing.
        assert_eq!(got.len(), 6);

        // Updates turn into packets.
        play.on_update(ViewUpdate::Difficulty(composter_world::Difficulty::Easy))
            .unwrap();
        play.on_update(ViewUpdate::DifficultyLocked(true)).unwrap();
        play.on_update(ViewUpdate::TickingState {
            rate: 30.0,
            frozen: true,
        })
        .unwrap();
        play.on_update(ViewUpdate::TickingStep(4)).unwrap();
        play.on_update(ViewUpdate::TagQuery {
            transaction_id: 5,
            tag: Some(composter_nbt::Tag::Compound(
                composter_nbt::Compound::new().with("Health", 20.0f32),
            )),
        })
        .unwrap();
        play.on_update(ViewUpdate::RecipeBookSettings([
            (true, false),
            (false, false),
            (false, false),
            (false, true),
        ]))
        .unwrap();
        play.on_update(ViewUpdate::DamageEvent {
            entity_id: 7,
            damage_type: "minecraft:fall",
            cause_id: None,
            direct_id: Some(9),
            position: None,
        })
        .unwrap();
        // Entities the client does not know are not mentioned.
        play.on_update(ViewUpdate::DamageEvent {
            entity_id: 77,
            damage_type: "minecraft:fall",
            cause_id: None,
            direct_id: None,
            position: None,
        })
        .unwrap();
        play.conn.flush().await.unwrap();
        let packets = drain_packets(&mut client).await;
        let ids: Vec<i32> = packets.iter().map(|(id, _)| *id).collect();
        assert_eq!(
            ids,
            [
                out::ChangeDifficulty::ID,
                out::ChangeDifficulty::ID,
                out::TickingState::ID,
                out::TickingStep::ID,
                out::TagQuery::ID,
                out::RecipeBookSettings::ID,
                out::DamageEvent::ID,
            ]
        );
        let locked = out::ChangeDifficulty::from_body(&packets[1].1).unwrap();
        assert_eq!((locked.difficulty, locked.locked), (1, true));
        let state = out::TickingState::from_body(&packets[2].1).unwrap();
        assert_eq!((state.tick_rate, state.frozen), (30.0, true));
        assert_eq!(out::TickingStep::from_body(&packets[3].1).unwrap().steps, 4);
        let query = out::TagQuery::from_body(&packets[4].1).unwrap();
        assert_eq!(query.transaction_id, 5);
        let damage = out::DamageEvent::from_body(&packets[6].1).unwrap();
        assert_eq!(damage.entity_id, 7);
        assert_eq!(
            Some(damage.source_type),
            registries::entry_id("minecraft:damage_type", "minecraft:fall")
        );
        assert_eq!((damage.cause_id, damage.direct_id), (None, Some(9)));
    }
    #[tokio::test]
    async fn look_rotation_pack_projectile_and_block_batches_become_packets() {
        use composter_java_protocol::packets::Packet;
        use composter_java_protocol::packets::play::clientbound as out;
        use tokio::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (client, server) = tokio::join!(
            TcpStream::connect(listener.local_addr().unwrap()),
            listener.accept()
        );
        let mut client = client.unwrap();
        let mut conn = Conn::new(server.unwrap().0);
        conn.set_state(composter_java_protocol::State::Play);
        let (actions, _seen) = mpsc::channel(32);
        let mut play = Play::new(&mut conn, actions);
        play.entities.insert(9, TrackedEntity::Projectile);
        play.hurting.insert(9);
        play.on_update(ViewUpdate::PlayerRotation { yaw: 45.0, pitch: -5.0 }).unwrap();
        play.on_update(ViewUpdate::LookAt { x: 1.0, y: 2.0, z: 3.0 }).unwrap();
        let pack = uuid::Uuid::from_u128(3);
        play.on_update(ViewUpdate::ResourcePackPop(Some(pack))).unwrap();
        play.on_update(ViewUpdate::ResourcePackPop(None)).unwrap();
        play.on_update(ViewUpdate::DeleteChat(vec![3; 256])).unwrap();
        play.on_update(ViewUpdate::EntityVelocity {
            entity_id: 9,
            velocity: composter_core::session::Velocity { x: 0.0, y: 0.0, z: 1.0 },
            prediction_ground: None,
        })
        .unwrap();
        // A fireball's motion carries its acceleration power; an unknown entity gets nothing.
        play.on_update(ViewUpdate::EntityVelocity {
            entity_id: 77,
            velocity: composter_core::session::Velocity { x: 0.0, y: 0.0, z: 1.0 },
            prediction_ground: None,
        })
        .unwrap();
        // Two changes of a section leave as one packet, a lone change of another as a plain update.
        play.chunks.load(std::sync::Arc::new(composter_world::Chunk::new(composter_world::ChunkPos { x: 0, z: 0 }, "minecraft:plains")));
        play.pump_chunks();
        let stone = BlockState(1);
        play.on_update(ViewUpdate::BlockChange { pos: BlockPos::new(1, 2, 3), state: stone }).unwrap();
        play.on_update(ViewUpdate::BlockChange { pos: BlockPos::new(4, 2, 3), state: stone }).unwrap();
        play.on_update(ViewUpdate::BlockChange { pos: BlockPos::new(1, 40, 3), state: stone }).unwrap();
        play.on_update(ViewUpdate::BlockChange { pos: BlockPos::new(1, 2, 3), state: BlockState(2) }).unwrap();
        play.on_update(ViewUpdate::TransientBlock { pos: BlockPos::new(1, 40, 3), state: stone }).unwrap();
        // A delayed landing for a chunk the client cannot see must not create a ghost block.
        play.on_update(ViewUpdate::TransientBlock { pos: BlockPos::new(50, 40, 3), state: stone }).unwrap();
        play.flush_blocks().unwrap();
        play.conn.flush().await.unwrap();
        let packets: Vec<_> = drain_packets(&mut client)
            .await
            .into_iter()
            .filter(|(id, _)| {
                ![
                    out::ChunkBatchStart::ID,
                    out::LevelChunkWithLight::ID,
                    out::ChunkBatchFinished::ID,
                ]
                .contains(id)
            })
            .collect();
        let ids: Vec<i32> = packets.iter().map(|(id, _)| *id).collect();
        assert_eq!(
            ids,
            [
                out::PlayerRotation::ID,
                out::PlayerLookAt::ID,
                out::ResourcePackPop::ID,
                out::ResourcePackPop::ID,
                out::DeleteChat::ID,
                out::SetEntityMotion::ID,
                out::ProjectilePower::ID,
                out::SectionBlocksUpdate::ID,
                out::BlockUpdate::ID,
                out::AddTransientBlock::ID,
            ]
        );
        let look = out::PlayerLookAt::from_body(&packets[1].1).unwrap();
        assert_eq!((look.x, look.y, look.z, look.from_eyes), (1.0, 2.0, 3.0, true));
        let power = out::ProjectilePower::from_body(&packets[6].1).unwrap();
        assert_eq!((power.entity_id, power.power), (9, 0.1));
        let section = out::SectionBlocksUpdate::from_body(&packets[7].1).unwrap();
        // The later state of the same block wins; two blocks in section (0, 0, 0).
        assert_eq!(section.changes, vec![(0x132, 2), (0x432, 1)]);
        let single = out::BlockUpdate::from_body(&packets[8].1).unwrap();
        assert_eq!((single.pos.y, single.state), (40, 1));
        let visual = out::AddTransientBlock::from_body(&packets[9].1).unwrap();
        assert_eq!((visual.pos, visual.state), (single.pos, single.state));
    }

    #[test]
    fn keep_alive_cycle() {
        let mut k = KeepAliveState::default();
        assert!(!k.on_answer(5), "no challenge outstanding");
        assert!(matches!(k.on_interval(100), KeepAliveEvent::Send(100)));
        assert!(!k.on_answer(99));
        assert!(k.on_answer(100));
        assert!(!k.on_answer(100), "answers count once");
        assert!(matches!(k.on_interval(200), KeepAliveEvent::Send(200)));
        assert!(matches!(k.on_interval(300), KeepAliveEvent::TimedOut));
    }

    #[test]
    fn teleport_gates_movement() {
        let mut t = Teleports::default();
        assert!(t.accepts_movement());
        let first = t.start();
        assert!(!t.accepts_movement());
        t.confirm(first + 1);
        assert!(!t.accepts_movement(), "wrong id does not confirm");
        let second = t.start();
        assert_ne!(first, second);
        t.confirm(first);
        assert!(!t.accepts_movement(), "stale confirmation");
        t.confirm(second);
        assert!(t.accepts_movement());
    }

    #[test]
    fn block_acks_follow_the_core_barrier() {
        let mut a = BlockAcks::default();
        let first = a.on_sequence(4).expect("first barrier");
        // More sequences while a barrier is out: no new barrier, the highest one is kept.
        assert_eq!(a.on_sequence(6), None);
        assert_eq!(a.on_sequence(5), None);
        // A foreign or stale token does nothing.
        assert_eq!(a.on_synced(first + 7), (None, None));
        let (ack, next) = a.on_synced(first);
        assert_eq!(ack, Some(4), "only what the barrier covered");
        let second = next.expect("second barrier for the later sequences");
        assert_ne!(first, second);
        assert_eq!(a.on_synced(first), (None, None), "answers count once");
        assert_eq!(a.on_synced(second), (Some(6), None));
        assert!(a.on_sequence(0).is_some(), "idle again");
    }

    #[test]
    fn an_aborted_barrier_does_not_stall_the_tracker() {
        let mut a = BlockAcks::default();
        let first = a.on_sequence(4).unwrap();
        assert_eq!(a.on_sequence(6), None);
        // The barrier never reached the core: its sequence goes back, nothing stays in flight.
        a.abort(first);
        assert!(a.in_flight.is_none());
        let again = a.on_sequence(5).expect("a new barrier can be sent");
        assert_ne!(again, first);
        assert_eq!(
            a.on_synced(again),
            (Some(6), None),
            "the highest sequence is kept"
        );
        // Aborting an unknown or already answered token changes nothing.
        a.abort(again);
        a.abort(first);
        assert!(a.in_flight.is_none() && a.pending.is_none());
    }

    #[test]
    fn a_full_action_queue_disconnects_instead_of_dropping_the_barrier() {
        let (tx, mut rx) = mpsc::channel(1);
        let mut acks = BlockAcks::default();
        assert_eq!(try_act(&tx, ClientAction::SwingArm), None);
        let token = acks.on_sequence(3).unwrap();
        // The queue is full: the client is kicked and the tracker is left clean.
        assert_eq!(
            send_barrier(&tx, &mut acks, token).as_deref(),
            Some(TOO_MANY_ACTIONS)
        );
        assert!(acks.in_flight.is_none());
        assert_eq!(acks.pending, Some(3));
        // With room again the same sequence is covered by the next barrier.
        assert!(matches!(rx.try_recv(), Ok(ClientAction::SwingArm)));
        let token = acks.on_sequence(2).unwrap();
        assert_eq!(send_barrier(&tx, &mut acks, token), None);
        assert!(matches!(rx.try_recv(), Ok(ClientAction::Sync(t)) if t == token));
        assert_eq!(acks.on_synced(token), (Some(3), None));
        // A closed queue (the core is gone) is reported as well.
        drop(rx);
        let token = acks.on_sequence(9).unwrap();
        assert_eq!(
            send_barrier(&tx, &mut acks, token).as_deref(),
            Some(SERVER_CLOSED)
        );
        assert!(acks.in_flight.is_none());
    }

    #[test]
    fn faces_and_slots_convert() {
        assert_eq!(face_from_id(0), Face::Down);
        assert_eq!(face_from_id(1), Face::Up);
        assert_eq!(face_from_id(5), Face::East);
        assert_eq!(face_from_id(6), Face::Down, "wraps like Direction.BY_ID");
        assert_eq!(face_from_id(-1), Face::Up);
        assert_eq!(creative_menu_slot(36), Some(Slot::Inventory(0)));
        assert_eq!(creative_menu_slot(44), Some(Slot::Inventory(8)));
        assert_eq!(creative_menu_slot(9), Some(Slot::Inventory(9)));
        assert_eq!(creative_menu_slot(35), Some(Slot::Inventory(35)));
        assert_eq!(creative_menu_slot(45), Some(Slot::Inventory(OFFHAND_SLOT)));
        for ignored in [-1, 46, 100, i16::MAX, i16::MIN] {
            assert_eq!(creative_menu_slot(ignored), None, "{ignored}");
        }
    }

    #[test]
    fn item_position_quantization_skips_tiny_deltas() {
        let a = quantize_item_pos(Position {
            x: 1.0,
            y: 64.0,
            z: 2.0,
        });
        let tiny = quantize_item_pos(Position {
            x: 1.001,
            y: 64.0,
            z: 2.002,
        });
        let moved = quantize_item_pos(Position {
            x: 1.05,
            y: 64.0,
            z: 2.0,
        });
        assert_eq!(a, tiny);
        assert_ne!(a, moved);
    }

    #[test]
    fn chat_characters() {
        assert!(is_allowed_chat("hello, world! \u{e9}"));
        assert!(!is_allowed_chat("bad \u{a7}c colour"));
        assert!(!is_allowed_chat("new\nline"));
        assert!(!is_allowed_chat("del\u{7f}"));
    }

    async fn drain_packets(stream: &mut tokio::net::TcpStream) -> Vec<(i32, Vec<u8>)> {
        use tokio::io::AsyncReadExt;
        let mut raw = bytes::BytesMut::new();
        let mut buf = [0u8; 4096];
        loop {
            match tokio::time::timeout(Duration::from_millis(50), stream.read(&mut buf)).await {
                Ok(Ok(0)) | Err(_) => break,
                Ok(Ok(n)) => raw.extend_from_slice(&buf[..n]),
                Ok(Err(e)) => panic!("read failed: {e}"),
            }
        }
        let mut dec = composter_java_protocol::frame::FrameDecoder::new();
        let mut packets = Vec::new();
        while let Some((id, body)) = dec.decode(&mut raw).unwrap() {
            packets.push((id, body.to_vec()));
        }
        packets
    }

    #[tokio::test]
    async fn java_first_piston_snapshot_tracks_queued_phase_and_settles_without_replaying() {
        use composter_java_protocol::packets::Packet;
        use composter_world::{Chunk, ChunkPos, PistonMotion};
        use std::sync::Arc;
        use tokio::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (client, server) = tokio::join!(
            TcpStream::connect(listener.local_addr().unwrap()),
            listener.accept()
        );
        let mut client = client.unwrap();
        let mut conn = Conn::new(server.unwrap().0);
        conn.set_state(composter_java_protocol::State::Play);
        let (actions, _rx) = mpsc::channel(16);
        let mut play = Play::new(&mut conn, actions);
        let pos = BlockPos::new(5, -50, 9);
        let mut chunk = Chunk::new(ChunkPos { x: 0, z: 0 }, "minecraft:plains");
        chunk.set_block(5, -50, 9, BlockState::DIRT);
        let settled = Arc::new(chunk.clone());
        chunk.moving_pistons.push(PistonMotion {
            pos,
            state: BlockState::DIRT,
            facing: Face::West,
            extending: true,
            source: false,
            base: Some(BlockPos::new(7, -50, 9)),
            order: 42,
            step: 0,
            current_step: 1,
        });
        play.on_update(ViewUpdate::ChunkLoad(Arc::new(chunk.clone())))
            .unwrap();
        chunk.moving_pistons[0].step = 1;
        chunk.moving_pistons[0].current_step = 2;
        let active = Arc::new(chunk);
        play.on_update(ViewUpdate::PistonChunkUpdate(active.clone()))
            .unwrap();
        play.pump_chunks();
        play.on_update(ViewUpdate::PistonChunkUpdate(active))
            .unwrap();
        play.on_update(ViewUpdate::PistonChunkUpdate(settled.clone()))
            .unwrap();
        play.on_update(ViewUpdate::PistonChunkUpdate(settled))
            .unwrap();
        play.conn.flush().await.unwrap();
        let packets = drain_packets(&mut client).await;
        let ids: Vec<_> = packets.iter().map(|(id, _)| *id).collect();
        assert_eq!(
            ids,
            [
                ChunkBatchStart::ID,
                LevelChunkWithLight::ID,
                ChunkBatchFinished::ID,
                BlockUpdate::ID
            ]
        );
        let packet = LevelChunkWithLight::from_body(&packets[1].1).unwrap();
        let [be] = packet.block_entities.as_slice() else {
            panic!("expected one moving piston")
        };
        assert_eq!((be.type_id, be.y, be.packed_xz), (11, -50, 0x59));
        let Some(composter_nbt::Tag::Compound(tag)) = &be.data else {
            panic!("expected piston custom tag")
        };
        assert_eq!(tag.0.len(), 5);
        assert_eq!(tag.get("progress"), Some(&composter_nbt::Tag::Float(0.5)));
        assert_eq!(tag.get("facing"), Some(&composter_nbt::Tag::Byte(4)));
        assert_eq!(tag.get_str("blockState"), Some("minecraft:dirt"));
        let final_update = BlockUpdate::from_body(&packets[3].1).unwrap();
        assert_eq!(final_update.pos, WireBlockPos::new(5, -50, 9));
        assert_eq!(final_update.state, BlockState::DIRT.0 as i32);
    }
    #[tokio::test]
    async fn respawn_resets_caches_resends_level_state_and_reaccepts_chunks_and_entities() {
        use std::sync::Arc;

        use composter_core::session::Velocity;
        use composter_java_protocol::packets::Packet;
        use composter_world::{Chunk, ChunkPos};
        use tokio::net::{TcpListener, TcpStream};
        use uuid::Uuid;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (client_res, server_res) = tokio::join!(TcpStream::connect(addr), listener.accept());
        let mut client = client_res.unwrap();
        let (server_stream, _) = server_res.unwrap();

        let mut conn = Conn::new(server_stream);
        conn.set_state(composter_java_protocol::State::Play);
        let (actions, _rx) = mpsc::channel(16);
        let mut play = Play::new(&mut conn, actions);

        play.on_update(ViewUpdate::Join(JoinInfo {
            world_age: 0,
            default_game_mode: GameMode::Survival,
            rain_level: 0.0,
            thunder_level: 0.0,
            flying: false,
            hardcore: false,
            difficulty: Default::default(),
            spawn_dimension: Dimension::Overworld,
            spawn_rotation: Default::default(),
            entity_id: 7,
            dimension: "minecraft:overworld".into(),
            levels: vec!["minecraft:overworld".into()],
            seed: 0,
            is_flat: true,
            sea_level: 63,
            game_mode: GameMode::Survival,
            max_players: 20,
            view_distance: 8,
            simulation_distance: 8,
            position: Position {
                x: 0.0,
                y: 64.0,
                z: 0.0,
            },
            rotation: Rotation {
                yaw: 0.0,
                pitch: 0.0,
            },
            spawn: (12, 64, -5),
            op: true,
            rules: Default::default(),
        }))
        .unwrap();

        let chunk_pos = ChunkPos { x: 1, z: -2 };
        let chunk = Arc::new(Chunk::new(chunk_pos, "minecraft:plains"));
        play.on_update(ViewUpdate::ChunkLoad(Arc::clone(&chunk)))
            .unwrap();
        play.pump_chunks();
        assert_eq!(play.chunks.state(chunk_pos), ChunkState::Sent);

        let peer_entity = EntitySpawn {
            entity_id: 42,
            uuid: Uuid::from_u128(42),
            kind: EntityKind::Player,
            position: Position {
                x: 4.0,
                y: 64.0,
                z: 4.0,
            },
            rotation: Rotation {
                yaw: 0.0,
                pitch: 0.0,
            },
            velocity: Velocity {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            custom_name: None,
            name_visible: false,
        };
        play.on_update(ViewUpdate::EntitySpawn(peer_entity.clone()))
            .unwrap();
        assert!(play.entities.contains_key(&42));
        play.conn.flush().await.unwrap();
        let _ = drain_packets(&mut client).await;

        // A dropped item carries its item stack in one data packet; a custom name adds a second one (the name is
        // written for every entity that is not a mob), and a later change is a third.
        let dropped = |id: i32, name: Option<&str>| EntitySpawn {
            entity_id: id,
            uuid: Uuid::from_u128(id as u128),
            kind: EntityKind::Item { stack: composter_world::ItemStack::new(1, 1) },
            position: Position { x: 4.0, y: 64.0, z: 4.0 },
            rotation: Rotation { yaw: 0.0, pitch: 0.0 },
            velocity: Velocity { x: 0.0, y: 0.0, z: 0.0 },
            custom_name: name.map(|n| composter_nbt::Tag::String(n.into())),
            name_visible: name.is_some(),
        };
        let data_packets = |packets: &[(i32, Vec<u8>)]| packets.iter().filter(|(id, _)| *id == SetEntityData::ID).count();
        play.on_update(ViewUpdate::EntitySpawn(dropped(60, None))).unwrap();
        play.conn.flush().await.unwrap();
        assert_eq!(data_packets(&drain_packets(&mut client).await), 1);
        play.on_update(ViewUpdate::EntitySpawn(dropped(61, Some("Gem")))).unwrap();
        play.conn.flush().await.unwrap();
        assert_eq!(data_packets(&drain_packets(&mut client).await), 2);
        play.on_update(ViewUpdate::EntityName {
            entity_id: 61,
            custom_name: None,
            name_visible: false,
        })
        .unwrap();
        play.on_update(ViewUpdate::EntityName {
            entity_id: 999,
            custom_name: None,
            name_visible: false,
        })
        .unwrap();
        play.conn.flush().await.unwrap();
        assert_eq!(data_packets(&drain_packets(&mut client).await), 1, "only the entity the client knows");

        // A display is an entity with its synched data; a change of the data is one more packet.
        let display = EntitySpawn {
            entity_id: 70,
            uuid: Uuid::from_u128(70),
            kind: EntityKind::Special(composter_core::session::SpecialSpawn {
                kind: composter_core::session::SpecialKind::TextDisplay,
                data: vec![(24, composter_core::session::SpecialValue::Int(77))],
            }),
            position: Position { x: 4.0, y: 64.0, z: 4.0 },
            rotation: Rotation { yaw: 0.0, pitch: 0.0 },
            velocity: Velocity { x: 0.0, y: 0.0, z: 0.0 },
            custom_name: None,
            name_visible: false,
        };
        play.on_update(ViewUpdate::EntitySpawn(display)).unwrap();
        assert!(play.entities.contains_key(&70));
        play.conn.flush().await.unwrap();
        let sent = drain_packets(&mut client).await;
        assert_eq!(sent.iter().filter(|(id, _)| *id == AddEntity::ID).count(), 1);
        assert!(data_packets(&sent) >= 1);
        play.on_update(ViewUpdate::SpecialData {
            entity_id: 70,
            data: composter_core::session::SpecialSpawn {
                kind: composter_core::session::SpecialKind::TextDisplay,
                data: vec![(24, composter_core::session::SpecialValue::Int(99))],
            },
        })
        .unwrap();
        play.conn.flush().await.unwrap();
        assert_eq!(data_packets(&drain_packets(&mut client).await), 1);

        // Respawn must clear entities & chunks and resend Respawn + radius + default spawn + OP.
        play.on_update(ViewUpdate::Respawn {
            spawn_dimension: Dimension::Overworld,
            spawn: (12, 64, -5),
            spawn_rotation: Rotation::default(),
            position: Position {
                x: 12.0,
                y: 64.0,
                z: -5.0,
            },
            rotation: Rotation {
                yaw: 0.0,
                pitch: 0.0,
            },
        })
        .unwrap();
        assert!(play.entities.is_empty());
        assert_eq!(play.chunks.state(chunk_pos), ChunkState::Absent);

        play.conn.flush().await.unwrap();
        let packets = drain_packets(&mut client).await;
        let ids: Vec<i32> = packets.iter().map(|(id, _)| *id).collect();
        assert!(ids.contains(&Respawn::ID), "expected Respawn: {ids:?}");
        let radius_body = packets
            .iter()
            .find(|(id, _)| *id == SetChunkCacheRadius::ID)
            .map(|(_, b)| b)
            .expect("expected SetChunkCacheRadius after Respawn");
        assert_eq!(
            SetChunkCacheRadius::from_body(radius_body).unwrap().radius,
            8
        );
        let spawn_body = packets
            .iter()
            .find(|(id, _)| *id == SetDefaultSpawnPosition::ID)
            .map(|(_, b)| b)
            .expect("expected SetDefaultSpawnPosition after Respawn");
        let spawn_pkt = SetDefaultSpawnPosition::from_body(spawn_body).unwrap();
        assert_eq!(spawn_pkt.pos, WireBlockPos::new(12, 64, -5));
        let op_event = packets
            .iter()
            .filter(|(id, _)| *id == EntityEvent::ID)
            .map(|(_, b)| EntityEvent::from_body(b).unwrap())
            .find(|e| e.entity_id == 7 && e.event_id == entity_event::PERMISSION_LEVEL_OWNERS);
        assert!(op_event.is_some(), "expected OP_LEVEL_4 after Respawn");

        // Previously sent chunk and entity are accepted and sent again after Respawn.
        play.on_update(ViewUpdate::ChunkLoad(chunk)).unwrap();
        play.pump_chunks();
        assert_eq!(play.chunks.state(chunk_pos), ChunkState::Sent);
        play.on_update(ViewUpdate::EntitySpawn(peer_entity))
            .unwrap();
        assert!(play.entities.contains_key(&42));
        play.conn.flush().await.unwrap();
        let resent = drain_packets(&mut client).await;
        let resent_ids: Vec<i32> = resent.iter().map(|(id, _)| *id).collect();
        assert!(
            resent_ids.contains(&LevelChunkWithLight::ID),
            "expected chunk to be re-sent: {resent_ids:?}"
        );
        assert!(
            resent_ids.contains(&AddEntity::ID),
            "expected entity to be re-sent: {resent_ids:?}"
        );

        // When de-opped, Respawn must not resend OP_LEVEL_4.
        play.on_update(ViewUpdate::Op(false)).unwrap();
        play.conn.flush().await.unwrap();
        let _ = drain_packets(&mut client).await;
        // A player can respawn in an Overworld bed after the compass target moved.
        play.on_update(ViewUpdate::Respawn {
            spawn_dimension: Dimension::Nether,
            spawn: (8, 32, -4),
            spawn_rotation: Rotation { yaw: 90.0, pitch: -20.0 },
            position: Position {
                x: 12.0,
                y: 64.0,
                z: -5.0,
            },
            rotation: Rotation {
                yaw: 0.0,
                pitch: 0.0,
            },
        })
        .unwrap();
        play.conn.flush().await.unwrap();
        let after_deop = drain_packets(&mut client).await;
        let compass = after_deop.iter().find_map(|(id, body)| {
            (*id == SetDefaultSpawnPosition::ID)
                .then(|| SetDefaultSpawnPosition::from_body(body).unwrap())
        }).unwrap();
        assert_eq!(compass.dimension.as_str(), "minecraft:the_nether");
        assert_eq!(compass.pos, WireBlockPos::new(8, 32, -4));
        assert_eq!((compass.yaw, compass.pitch), (90.0, -20.0));
        let has_op4 = after_deop
            .iter()
            .filter(|(id, _)| *id == EntityEvent::ID)
            .map(|(_, b)| EntityEvent::from_body(b).unwrap())
            .any(|e| e.entity_id == 7 && e.event_id == entity_event::PERMISSION_LEVEL_OWNERS);
        assert!(!has_op4, "de-opped player must not receive OP_LEVEL_4");
    }

    mod entity_data_table {
        use super::*;
        use composter_core::session::{CreeperState, NpcState, ProjectileStateData};
        use composter_data::entity_data as table;
        use composter_java_protocol::generated::entity_data::serializer;

        fn serializer_of(value: &EntityDataValue) -> i32 {
            match value {
                EntityDataValue::Particle { .. } => serializer::PARTICLE,
                EntityDataValue::Byte(_) => serializer::BYTE,
                EntityDataValue::Int(_) => serializer::INT,
                EntityDataValue::Long(_) => serializer::LONG,
                EntityDataValue::Float(_) => serializer::FLOAT,
                EntityDataValue::Boolean(_) => serializer::BOOLEAN,
                EntityDataValue::ChickenVariant(_) => serializer::CHICKEN_VARIANT,
                EntityDataValue::CatVariant(_) => serializer::CAT_VARIANT,
                EntityDataValue::WolfVariant(_) => serializer::WOLF_VARIANT,
                EntityDataValue::ItemStack(_) => serializer::ITEM_STACK,
                EntityDataValue::Pose(_) => serializer::POSE,
                EntityDataValue::VillagerData(..) => serializer::VILLAGER_DATA,
                EntityDataValue::OptionalBlockPos(_) => serializer::OPTIONAL_BLOCK_POS,
                EntityDataValue::Direction(_) => serializer::DIRECTION,
                EntityDataValue::PaintingVariant(_) => serializer::PAINTING_VARIANT,
                EntityDataValue::OptionalBlockState(_) => serializer::OPTIONAL_BLOCK_STATE,
                EntityDataValue::Rotations(_) => serializer::ROTATIONS,
                EntityDataValue::DyeColor(_) => serializer::DYE_COLOR,
                EntityDataValue::OptionalUnsignedInt(_) => serializer::OPTIONAL_UNSIGNED_INT,
                EntityDataValue::OptionalComponent(_) => serializer::OPTIONAL_COMPONENT,
                EntityDataValue::Varint(serializer, _) => *serializer,
                EntityDataValue::Vector3(_) => serializer::VECTOR3,
                EntityDataValue::Quaternion(_) => serializer::QUATERNION,
                EntityDataValue::Component(_) => serializer::COMPONENT,
            }
        }

        #[test]
        fn cloud_particle_and_waiting_match_the_26_3_table() {
            use composter_core::session::CloudVisual;
            let visual = CloudVisual {
                waiting: true,
                particle_id: composter_data::particles::find("entity_effect").unwrap().id,
                particle_options: vec![0xff, 0x10, 0x20, 0x30],
            };
            let values = cloud_entity_data(3.0, Some(&visual));
            for ((index, value), field) in values.iter().zip(["DATA_RADIUS", "DATA_WAITING", "DATA_PARTICLE"]) {
                let entry = table::find_field("minecraft:area_effect_cloud", field).unwrap();
                assert_eq!((*index, serializer_of(value)), (entry.id, entry.serializer));
            }
            assert_eq!(values.len(), 3);
            assert_eq!(cloud_entity_data(2.0, None).len(), 1);
        }

        #[test]
        fn every_special_species_writes_valid_entity_data() {
            use composter_core::session::{SpecialKind, SpecialValue};
            for kind in SpecialKind::ALL {
                let data = match kind {
                    SpecialKind::BlockDisplay => vec![
                        (11, SpecialValue::Vector3([0.0; 3])),
                        (13, SpecialValue::Quaternion([0.0, 0.0, 0.0, 1.0])),
                        (15, SpecialValue::Byte(1)),
                        (17, SpecialValue::Float(1.0)),
                        (23, SpecialValue::BlockState(1)),
                    ],
                    SpecialKind::ItemDisplay => vec![
                        (23, SpecialValue::Item(None)),
                        (24, SpecialValue::Byte(0)),
                    ],
                    SpecialKind::TextDisplay => vec![
                        (23, SpecialValue::Component(composter_nbt::Tag::String("x".into()))),
                        (24, SpecialValue::Int(200)),
                        (25, SpecialValue::Int(0)),
                        (26, SpecialValue::Byte(255)),
                        (27, SpecialValue::Byte(0)),
                    ],
                    SpecialKind::Interaction => vec![
                        (8, SpecialValue::Float(1.0)),
                        (9, SpecialValue::Float(1.0)),
                        (10, SpecialValue::Bool(false)),
                    ],
                    _ => vec![],
                };
                let items = special_entity_data(&data);
                assert_valid(kind.name(), &items);
            }
        }

        /// Every item must exist in the entity's class chain with the same serializer.
        fn assert_valid(entity: &str, items: &[(u8, EntityDataValue)]) {
            for (index, value) in items {
                let accessor = table::at(entity, *index)
                    .unwrap_or_else(|| panic!("{entity} has no entity data index {index}"));
                assert_eq!(
                    accessor.serializer,
                    serializer_of(value),
                    "{entity} index {index} ({}.{}) written as {value:?}",
                    accessor.class,
                    accessor.field
                );
            }
        }

        fn mob(name: &str) -> MobState {
            MobState {
                kind: composter_data::entities::id(name).expect("entity type"),
                health: 10.0,
                max_health: 10.0,
                baby: false,
                chicken_variant: None,
                size: 0,
                climbing: false,
                burning: false,
                ticks_frozen: 0,
                invisible: false,
                glowing: false,
                creeper: None,
                dragon_phase: None,
                npc: None,
                pose: Default::default(),
            custom_name: None,
            name_visible: false,
            }
        }

        #[test]
        fn hanging_entity_data_matches_the_entity_table() {
            use composter_core::session::{HangingAppearance, HangingSpawn};
            let at = composter_world::BlockPos { x: 1, y: 64, z: 2 };
            let frame = |glow| HangingSpawn {
                block_pos: at,
                facing: Face::East,
                kind: HangingAppearance::ItemFrame {
                    glow,
                    item: Some(composter_core::session::ItemStack::new(1, 1)),
                    rotation: 3,
                    invisible: false,
                },
            };
            assert_valid("minecraft:item_frame", &hanging_data(&frame(false)));
            assert_valid("minecraft:glow_item_frame", &hanging_data(&frame(true)));
            let painting = HangingSpawn {
                block_pos: at,
                facing: Face::North,
                kind: HangingAppearance::Painting { variant: 4 },
            };
            assert_valid("minecraft:painting", &hanging_data(&painting));
            let cushion = HangingSpawn {
                block_pos: at,
                facing: Face::Up,
                kind: HangingAppearance::Cushion { color: 11 },
            };
            assert_valid("minecraft:cushion", &hanging_data(&cushion));
            let stand = HangingSpawn {
                block_pos: at,
                facing: Face::South,
                kind: HangingAppearance::ArmorStand(Box::new(composter_core::session::ArmorStandSpawn {
                    small: true,
                    show_arms: true,
                    no_base_plate: false,
                    marker: false,
                    invisible: true,
                    on_fire: false,
                    pose: [[0.0; 3]; 6],
                    equipment: Default::default(),
                    custom_name: Some(composter_nbt::Tag::String("Dinnerbone".into())),
                    name_visible: true,
                })),
            };
            assert_valid("minecraft:armor_stand", &hanging_data(&stand));
        }

        #[test]
        fn custom_names_match_the_entity_table() {
            let name = composter_nbt::Tag::String("Grumm".into());
            let mut named = mob("minecraft:cow");
            named.custom_name = Some(name.clone());
            named.name_visible = true;
            let spawn = mob_spawn_data(&named);
            assert_valid("minecraft:cow", &spawn);
            assert!(spawn.contains(&(
                entity_data::CUSTOM_NAME,
                EntityDataValue::OptionalComponent(Some(name))
            )));
            assert!(spawn.contains(&(entity_data::CUSTOM_NAME_VISIBLE, EntityDataValue::Boolean(true))));
            // An unnamed mob writes nothing at spawn; an update clears both.
            assert!(!mob_spawn_data(&mob("minecraft:cow")).iter().any(|(i, _)| *i == entity_data::CUSTOM_NAME));
            let cleared = custom_name_data(None, false, true);
            assert_valid("minecraft:cow", &cleared);
            assert_eq!(cleared.len(), 2);
        }

        #[test]
        fn pet_variant_metadata_uses_the_named_java_registry() {
            for (species, variant, expected) in [
                ("minecraft:cat", "all_black", EntityDataValue::CatVariant(0)),
                ("minecraft:cat", "white", EntityDataValue::CatVariant(10)),
                ("minecraft:wolf", "pale", EntityDataValue::WolfVariant(3)),
                ("minecraft:wolf", "snowy", EntityDataValue::WolfVariant(5)),
            ] {
                let mut m = mob(species);
                m.pose.pet = Some(composter_core::session::PetAppearance {
                    variant, tamed: false, sitting: false, collar: 14,
                });
                let data = species_entity_data(&m);
                assert_valid(species, &data);
                assert!(data.iter().any(|(_, v)| *v == expected), "{data:?}");
            }
        }

        #[test]
        fn species_variants_and_carried_blocks_match_the_entity_table() {
            for name in [
                "minecraft:fox",
                "minecraft:llama",
                "minecraft:axolotl",
                "minecraft:parrot",
            ] {
                let state = MobState {
                    pose: composter_core::session::MobPose {
                        variant: Some(1),
                        ..Default::default()
                    },
                    ..mob(name)
                };
                let items = species_entity_data(&state);
                assert_eq!(items.len(), 1, "{name}");
                assert_valid(name, &items);
            }
            let enderman = MobState {
                pose: composter_core::session::MobPose {
                    carried: Some(9),
                    ..Default::default()
                },
                ..mob("minecraft:enderman")
            };
            let items = species_entity_data(&enderman);
            assert_eq!(items, vec![(16, EntityDataValue::OptionalBlockState(9))]);
            assert_valid("minecraft:enderman", &items);
        }

        #[test]
        fn dragon_phase_and_crystal_data_match_the_entity_table() {
            let dragon = MobState {
                dragon_phase: Some(3),
                ..mob("minecraft:ender_dragon")
            };
            assert_valid("minecraft:ender_dragon", &creeper_data(&dragon));
            assert_eq!(
                indexes(&creeper_data(&dragon)),
                vec![entity_data::DRAGON_PHASE]
            );
            assert_valid(
                "minecraft:end_crystal",
                &[
                    (
                        entity_data::CRYSTAL_BEAM_TARGET,
                        EntityDataValue::OptionalBlockPos(None),
                    ),
                    (
                        entity_data::CRYSTAL_SHOW_BOTTOM,
                        EntityDataValue::Boolean(true),
                    ),
                ],
            );
        }

        fn indexes(items: &[(u8, EntityDataValue)]) -> Vec<u8> {
            items.iter().map(|(i, _)| *i).collect()
        }

        #[test]
        fn chicken_variant_comes_after_the_age_lock() {
            let mut chicken = mob("minecraft:chicken");
            chicken.baby = true;
            chicken.chicken_variant = Some(ChickenVariant::Cold);
            let items = mob_spawn_data(&chicken);
            assert_valid("chicken", &items);
            assert_eq!(indexes(&items), [9, 16, 18]);
            assert_eq!(entity_data::CHICKEN_VARIANT, 18);
        }

        #[test]
        fn villager_and_trader_data() {
            let npc = NpcState {
                villager: true,
                profession: 3,
                villager_type: 1,
                level: 2,
                xp: 0,
                unhappy: true,
            };
            let mut villager = mob("minecraft:villager");
            villager.npc = Some(npc);
            let items = mob_spawn_data(&villager);
            assert_valid("villager", &items);
            assert_eq!(indexes(&items), [9, 18, 19, 20]);
            let mut trader = mob("minecraft:wandering_trader");
            trader.npc = Some(NpcState {
                villager: false,
                ..npc
            });
            let items = mob_spawn_data(&trader);
            assert_valid("wandering_trader", &items);
            assert_eq!(indexes(&items), [9, 18]);
        }

        #[test]
        fn creeper_slime_spider_fields() {
            let mut creeper = mob("minecraft:creeper");
            creeper.creeper = Some(CreeperState {
                swell_dir: 1,
                powered: true,
                ignited: true,
            });
            let items = mob_spawn_data(&creeper);
            assert_valid("creeper", &items);
            assert_eq!(indexes(&items), [9, 16, 17, 18]);
            for name in ["minecraft:slime", "minecraft:magma_cube"] {
                let mut cube = mob(name);
                cube.size = 4;
                cube.baby = true;
                let items = mob_spawn_data(&cube);
                assert_valid(name, &items);
                assert_eq!(indexes(&items), [9, 16, 18], "{name}");
            }
            for name in ["minecraft:spider", "minecraft:cave_spider"] {
                let mut spider = mob(name);
                spider.climbing = true;
                let items = mob_spawn_data(&spider);
                assert_valid(name, &items);
                assert_eq!(indexes(&items), [9, 16], "{name}");
            }
        }

        #[test]
        fn baby_flag_follows_the_species_class() {
            for (name, index) in [
                ("minecraft:cow", Some(16)),
                ("minecraft:zombie", Some(16)),
                ("minecraft:zoglin", Some(16)),
                ("minecraft:piglin", Some(17)),
                ("minecraft:skeleton", None),
                ("minecraft:creeper", None),
                ("minecraft:iron_golem", None),
                ("minecraft:ghast", None),
            ] {
                let mut m = mob(name);
                m.baby = true;
                let items = mob_spawn_data(&m);
                assert_valid(name, &items);
                assert_eq!(
                    baby_data(&m).map(|(i, _)| i),
                    index,
                    "{name} baby flag index"
                );
                assert_eq!(items.len(), 1 + usize::from(index.is_some()), "{name}");
            }
        }

        #[test]
        fn plain_species_only_send_living_data() {
            for name in [
                "minecraft:skeleton",
                "minecraft:iron_golem",
                "minecraft:ghast",
                "minecraft:blaze",
                "minecraft:guardian",
                "minecraft:phantom",
                "minecraft:snow_golem",
                "minecraft:enderman",
            ] {
                let mut m = mob(name);
                m.burning = true;
                let items = mob_spawn_data(&m);
                assert_valid(name, &items);
                assert_eq!(indexes(&items), [9, 0], "{name}");
            }
        }

        #[test]
        fn arrows_and_tridents() {
            let state = ProjectileStateData {
                crit: true,
                in_ground: true,
                pierce_level: 2,
                on_fire: true,
                loyalty: 3,
                foil: true,
            };
            let arrow = shot_entity_data(&state, false);
            assert_valid("arrow", &arrow);
            assert_eq!(indexes(&arrow), [0, 8, 9, 10]);
            let trident = shot_entity_data(&state, true);
            assert_valid("trident", &trident);
            assert_eq!(indexes(&trident), [0, 8, 9, 10, 11, 12]);
        }

        #[test]
    fn most_catalog_recipe_displays_can_be_cut_out_of_their_entries() {
        let (mut understood, mut total) = (0, 0);
        for name in composter_data::recipe_book::names() {
            for (_, entry) in composter_data::recipe_book::displays(&name).into_iter().flatten() {
                total += 1;
                if composter_java_protocol::recipe_display::display_of_entry(&entry).is_some() {
                    understood += 1;
                }
            }
        }
        assert!(total > 100);
        // Only displays with item components (potions, fireworks) are left out.
        assert!(understood * 10 >= total * 9, "{understood} of {total}");
    }

    #[test]
        fn named_constants_match_their_entity_types() {
            let cases: [(&str, u8, u8); 14] = [
                ("player", entity_data::PLAYER_SKIN_PARTS, 16),
                ("player", entity_data::PLAYER_ABSORPTION, 17),
                ("player", entity_data::PLAYER_SCORE, 18),
                ("item", entity_data::ITEM_STACK, 8),
                ("experience_orb", entity_data::EXPERIENCE_ORB_VALUE, 8),
                ("tnt", entity_data::TNT_FUSE, 8),
                ("area_effect_cloud", entity_data::CLOUD_RADIUS, 8),
                ("snowball", entity_data::THROWN_ITEM_STACK, 8),
                ("arrow", entity_data::ARROW_PIERCE, 9),
                ("trident", entity_data::TRIDENT_FOIL, 12),
                ("chicken", entity_data::LIVING_HEALTH, 9),
                ("slime", entity_data::SLIME_SIZE, 18),
                ("villager", entity_data::VILLAGER_FINALIZED, 20),
                ("spider", entity_data::SPIDER_FLAGS, 16),
            ];
            for (entity, constant, expected) in cases {
                assert_eq!(constant, expected, "{entity}");
                assert!(table::at(entity, constant).is_some(), "{entity} {constant}");
            }
        }
    }
}
