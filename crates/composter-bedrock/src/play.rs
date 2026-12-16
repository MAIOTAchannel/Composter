//! The play state: one task per player multiplexing client packets, core updates and chunk pacing.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::time::Duration;

use composter_bedrock_protocol::ProtocolVersion;
use composter_bedrock_protocol::blocks::{
    air_block, java_state_has_water, java_state_to_bedrock, water_layer_block,
};
use composter_bedrock_protocol::codec::{BlockPos, Vec3};
use composter_bedrock_protocol::packets::inventory::MAX_STACK_REQUESTS;
use composter_bedrock_protocol::packets::{VirtualContainerOpen, VirtualContainerClose, VIRTUAL_TITLE_LIMIT};
use composter_bedrock_protocol::packets::{
    AbilityData, ActorAttribute, ActorEvent, AddActor, AddItemActor, AddPlayer, Animate, Attribute,
    AvailableCommands, BlockActorData, BlockEvent, BossEvent, BossEventKind, ChangeDimension,
    ChunkRadiusUpdated, CompletedUsingItem, ContainerClose, ContainerOpen, ContainerSetData,
    ContainerRegistryCleanup, MAX_REMOVED_CONTAINERS,
    DeathInfo, EntityMetadata, EntityProperties, FullContainerName, InventoryContent,
    InventorySlot, ItemInstance, ItemStackRequestEntry, ItemStackResponse, LevelEvent, LevelSoundEvent,
    MetadataValue, MobArmorEquipment, MobEffect, MobEquipment, MoveActorAbsolute, MovePlayer,
    NetworkChunkPublisherUpdate, Packet, PlaySound, PlayStatus, PlayerAuthInput, PlayerBlockAction,
    PlayerHotbar, PlayerList, SetScoreboardIdentity, scoreboard_identity_action, PlayerListAdd, RemoveActor, RemoveObjective, Respawn, ScoreEntry, SetActorData,
    SetActorLink, SetActorMotion, SetDifficulty, SetDisplayObjective, SetPlayerGameType, SetScore,
    SetSpawnPosition, SetTime, SetTitle, Skin, SpawnParticleEffect, StopSound, TakeItemActor, TeleportData, Text, TransactionData,
    UpdateAbilities, UpdateAttributes, UpdateBlock, UpdatePlayerGameType, UseItemTransactionData, RecordStarted, ShowCredits, credits_state, AbilityRequestValue, actor_event, ability_index, default_game_type, interact_action,
    actor_link_type, animate_action, block_event, block_update_flags, brewing_data, container_id,
    disconnect_reason, entity_data, entity_flag, furnace_data, input_flag, level_event,
    move_actor_flags, move_mode, play_status, player_action, respawn_state, text_type,
    title_action, use_item_action, use_item_method, window_id,
};
use composter_core::session::{
    ClientAction, ContainerKind, EntityKind, EntitySpawn, EntityStatus,
    EquipmentSlot, Face, FurnaceKind, GameMode, HOTBAR_SLOTS, Hand, INVENTORY_SLOTS, ItemStack,
    MAIN_INVENTORY_SLOTS, MobState, OFFHAND_SLOT, PlayerConnection, PlayerListEntry, Position,
    Slot, Velocity, ViewUpdate,
};
use composter_world::{ChunkPos, Dimension};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, MissedTickBehavior};
use uuid::Uuid;

use crate::chunk_encode::encode_chunk_in;
use crate::chunk_sender::ChunkSender;
use crate::conn::{Conn, ConnError};
use crate::convert::{
    from_bedrock_position, from_bedrock_rotation, to_bedrock_feet, to_bedrock_game_mode,
    to_bedrock_position, to_bedrock_rotation,
};
use crate::inventory::{CraftResponse, InventoryView, Place, RequestLimit, StationResponse};
use crate::items;
use crate::screens;
use crate::setup::{Joined, abilities_for, ability_data_for, adventure_settings_for};
use crate::skin::{default_skin, from_core_skin, signable_pixels};

const SERVER_CLOSED: &str = "Server closed";
const TIMEOUT_MESSAGE: &str = "Timed out";
const TOO_MANY_ACTIONS: &str = "Too many packets";
/// Chunk packets are paced per game tick.
const CHUNK_TICK: Duration = Duration::from_millis(50);
const JAVA_SKIN_REFRESH_DELAY: Duration = Duration::from_millis(100);
/// Largest chat message accepted from a client, in bytes (the core drops longer ones anyway).
const MAX_CHAT_BYTES: usize = 1024;
/// A teleport counts as acknowledged when the client reports a position this close (in blocks)
/// to the target, as an alternative to the `HANDLED_TELEPORT` flag (dragonfly does the same).
const TELEPORT_TOLERANCE: f64 = 1.0;
/// Client movement stays suppressed for at most this long after a teleport.
const TELEPORT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long chunks of a new dimension wait for the client's `DIMENSION_CHANGE_DONE`.
const DIMENSION_ACK_TIMEOUT: Duration = Duration::from_secs(3);
/// Player entity dimensions.
const PLAYER_WIDTH: f32 = 0.6;
const PLAYER_HEIGHT: f32 = 1.8;

mod prediction;
pub(crate) use prediction::REWIND_HISTORY;

struct PendingTeleport {
    target: Position,
    deadline: Instant,
}

/// Minimum distance (in blocks) a dropped item must move before another `MoveActorAbsolute` is
/// sent (sliding items otherwise emit tiny sub-centimetre moves for ~200 ticks).
const ITEM_MOVE_THRESHOLD: f64 = 0.03;

#[allow(clippy::large_enum_variant)]
enum ShownKind {
    Player {
        /// Armor slots: `[head, chest, legs, feet]`.
        armor: [Option<ItemStack>; 4],
    },
    Item,
    Projectile,
    ExperienceOrb,
    /// A painting, or an item frame (which is drawn as a block, see `decor`).
    Hanging,
    Mob {
        actor_type: Option<i32>,
        display: crate::actor_properties::Display,
        baby: bool,
        /// Slime size, climbing and burning as last sent.
        look: (u8, bool, bool, composter_core::session::MobPose, i32),
        creeper: Option<composter_core::session::CreeperState>,
        npc: Option<composter_core::session::NpcState>,
        /// The custom name and its visibility as last sent.
        name: (Option<composter_nbt::Tag>, bool),
        /// Worn armor as last sent (feet to head are mapped like a player's).
        armor: [Option<ItemStack>; 4],
    },
}

/// Both protocol revisions use actor metadata for the live cloud. Never send a
/// Java particle id as a Bedrock particle id. Radius-only ticks keep the colour.
fn cloud_metadata(radius: f32, visual: Option<&composter_core::session::CloudVisual>) -> EntityMetadata {
    let mut metadata = EntityMetadata::new();
    metadata.set(entity_data::CLOUD_RADIUS, MetadataValue::Float(radius));
    if let Some(v) = visual {
        metadata.set(entity_data::CLOUD_WAITING, MetadataValue::Int(i32::from(v.waiting)));
        if let Some((particle, argb)) = crate::particles::cloud_particle(v.particle_id, &v.particle_options) {
            metadata.set(entity_data::CLOUD_PARTICLE, MetadataValue::Int(particle));
            metadata.set(entity_data::EFFECT_COLOR, MetadataValue::Int(argb));
        }
    }
    metadata
}

/// Metadata of an end crystal: the bedrock base flag and the beam target.
fn crystal_metadata(show_bottom: bool, beam_target: Option<composter_world::BlockPos>) -> EntityMetadata {
    let mut metadata = EntityMetadata::new();
    metadata.set_flag(entity_flag::SHOW_BOTTOM, show_bottom);
    metadata.set_flag(entity_flag::HAS_COLLISION, true);
    if let Some(p) = beam_target {
        metadata.set(
            entity_data::BLOCK_TARGET,
            MetadataValue::BlockPos(composter_bedrock_protocol::codec::BlockPos {
                x: p.x,
                y: p.y,
                z: p.z,
            }),
        );
    }
    metadata
}

/// The Bedrock `BossEvent` packets of one core boss bar operation; `player` is the viewer's
/// unique id (the bar must be registered to them after it is shown).
fn boss_event_kinds(update: &composter_core::session::BossBarUpdate, player: i64) -> Vec<BossEventKind> {
    use composter_core::session::BossBarUpdate as U;
    match update {
        U::Add {
            name,
            progress,
            color,
            overlay,
            darken_screen,
            ..
        } => vec![
            BossEventKind::Show {
                name: name.clone(),
                percent: *progress,
                darken: i16::from(*darken_screen),
                color: boss_color(*color),
                overlay: *overlay as u32,
            },
            BossEventKind::RegisterPlayer(player),
        ],
        U::Remove => vec![BossEventKind::Hide],
        U::Progress(p) => vec![BossEventKind::Percent(*p)],
        U::Name(n) => vec![BossEventKind::Title(n.clone())],
    }
}

/// The flags and size of an armor stand actor. Bedrock poses a stand with presets, not with
/// per-limb angles, so the pose itself is not sent.
fn armor_stand_metadata(stand: &composter_core::session::ArmorStandSpawn) -> EntityMetadata {
    let mut metadata = EntityMetadata::new();
    write_name_tag(&mut metadata, stand.custom_name.as_ref(), stand.name_visible);
    metadata.set_flag(entity_flag::HAS_COLLISION, !stand.marker);
    metadata.set_flag(entity_flag::ON_FIRE, stand.on_fire);
    metadata.set_flag(entity_flag::INVISIBLE, stand.invisible);
    let scale = if stand.small { 0.5 } else { 1.0 };
    metadata.set(entity_data::SCALE, MetadataValue::Float(scale));
    let (width, height) = if stand.marker { (0.0, 0.0) } else { (0.5, 1.975) };
    metadata.set(entity_data::WIDTH, MetadataValue::Float(width * scale));
    metadata.set(entity_data::HEIGHT, MetadataValue::Float(height * scale));
    metadata
}

/// What an armor stand holds, as the packets that show it.
enum StandEquipment {
    Hand(MobEquipment),
    Armor(MobArmorEquipment),
}

fn armor_stand_equipment(
    entity_id: i32,
    stand: &composter_core::session::ArmorStandSpawn,
) -> Vec<StandEquipment> {
    let to_inst = |s: &Option<ItemStack>| items::to_instance(s.clone().map(|x| (x, 0)));
    // Equipment order: main hand, off hand, feet, legs, chest, head.
    vec![
        StandEquipment::Hand(MobEquipment {
            entity_runtime_id: entity_id as u64,
            item: to_inst(&stand.equipment[0]),
            inventory_slot: 0,
            hotbar_slot: 0,
            window_id: 0,
        }),
        StandEquipment::Hand(MobEquipment {
            entity_runtime_id: entity_id as u64,
            item: to_inst(&stand.equipment[1]),
            inventory_slot: 0,
            hotbar_slot: 0,
            window_id: window_id::OFFHAND as u8,
        }),
        StandEquipment::Armor(MobArmorEquipment {
            entity_runtime_id: entity_id as u64,
            helmet: to_inst(&stand.equipment[5]),
            chestplate: to_inst(&stand.equipment[4]),
            leggings: to_inst(&stand.equipment[3]),
            boots: to_inst(&stand.equipment[2]),
            body: ItemInstance::AIR,
        }),
    ]
}

/// `Entity.DATA_CUSTOM_NAME` / `DATA_CUSTOM_NAME_VISIBLE` as the Bedrock name tag: the `NAME`
/// string, the `CAN_SHOW_NAME` and `ALWAYS_SHOW_NAME` flags and the `ALWAYS_SHOW_NAME_TAG` byte.
fn write_name_tag(metadata: &mut EntityMetadata, name: Option<&composter_nbt::Tag>, visible: bool) {
    let text = name.map(composter_core::session::custom_name_text).unwrap_or_default();
    let show = !text.is_empty();
    metadata.set(entity_data::NAME, MetadataValue::String(text));
    metadata.set(
        entity_data::ALWAYS_SHOW_NAME_TAG,
        MetadataValue::Byte(u8::from(show && visible)),
    );
    metadata.set_flag(entity_flag::CAN_SHOW_NAME, show);
    metadata.set_flag(entity_flag::ALWAYS_SHOW_NAME, show && visible);
}

fn mob_metadata(mob: MobState) -> EntityMetadata {
    let scale = if mob.baby { 0.5 } else { 1.0 };
    let mut metadata = EntityMetadata::new();
    write_name_tag(&mut metadata, mob.custom_name.as_ref(), mob.name_visible);
    metadata.set_flag(entity_flag::HAS_COLLISION, true);
    metadata.set_flag(entity_flag::BABY, mob.baby);
    metadata.set_flag(entity_flag::ON_FIRE, mob.burning);
    metadata.set_flag(entity_flag::WALL_CLIMBING, mob.climbing);
    // A drawn bow or a charging crossbow.
    metadata.set_flag(entity_flag::USING_ITEM, mob.pose.using_item);
    metadata.set_flag(entity_flag::ROARING, mob.pose.warden_pose == 11);
    metadata.set_flag(entity_flag::SNIFFING, mob.pose.warden_pose == 12);
    metadata.set_flag(entity_flag::EMERGING, mob.pose.warden_pose == 13);
    metadata.set_flag(entity_flag::DIGGING, mob.pose.warden_pose == 14);
    metadata.set_flag(entity_flag::SONIC_BOOM, mob.pose.sonic_boom);
    let scale = if mob.size > 0 {
        let size = f32::from(mob.size);
        metadata.set(entity_data::SCALE, MetadataValue::Float(size));
        metadata.set(
            entity_data::VARIANT,
            MetadataValue::Int(i32::from(mob.size)),
        );
        size
    } else {
        scale
    };
    if let Some(pet) = mob.pose.pet {
        // Variant values from the pinned 1.26.60/70 behavior packs.
        let variant = if composter_data::entities::id("minecraft:cat") == Some(mob.kind) {
            match pet.variant {
                "white" => 0, "red" => 2, "siamese" => 3, "british_shorthair" => 4,
                "calico" => 5, "persian" => 6, "ragdoll" => 7, "tabby" => 8,
                "all_black" => 9, "jellie" => 10, _ => 1, // tuxedo
            }
        } else {
            match pet.variant {
                "ashen" => 1, "black" => 2, "chestnut" => 3, "rusty" => 4, "snowy" => 5,
                "spotted" => 6, "striped" => 7, "woods" => 8, _ => 0,
            }
        };
        metadata.set(entity_data::VARIANT, MetadataValue::Int(variant));
        metadata.set(entity_data::COLOR_INDEX, MetadataValue::Byte(pet.collar));
        metadata.set_flag(entity_flag::SITTING, pet.sitting);
        metadata.set_flag(entity_flag::TAMED, pet.tamed);
    }
    if let Some(variant) = mob.pose.variant {
        metadata.set(entity_data::VARIANT, MetadataValue::Int(variant));
    }
    if let Some([shape, pattern, base, accent]) = mob.pose.tropical_fish {
        // `minecraft:variant` is the shape, `mark_variant` the pattern, `color` and `color2` the
        // two dyes (numbered as in Java).
        metadata.set(entity_data::VARIANT, MetadataValue::Int(i32::from(shape)));
        metadata.set(entity_data::MARK_VARIANT, MetadataValue::Int(i32::from(pattern)));
        metadata.set(entity_data::COLOR_INDEX, MetadataValue::Byte(base));
        metadata.set(entity_data::COLOR_TWO_INDEX, MetadataValue::Byte(accent));
    }
    match mob.pose.species {
        composter_core::session::SpeciesPose::None | composter_core::session::SpeciesPose::Pose(_) => {}
        composter_core::session::SpeciesPose::Flags(flags)
            if composter_data::entities::id("minecraft:fox") == Some(mob.kind) =>
        {
            // The fox flag byte: sitting 1, crouching 4, interested 8, sleeping 32.
            metadata.set_flag(entity_flag::SITTING, flags & 1 != 0);
            metadata.set_flag(entity_flag::STALKING, flags & 4 != 0);
            metadata.set_flag(entity_flag::INTERESTED, flags & 8 != 0);
            metadata.set_flag(entity_flag::SLEEPING_MOB, flags & 32 != 0);
        }
        composter_core::session::SpeciesPose::Flags(_) => {}
        composter_core::session::SpeciesPose::State(state)
            if composter_data::entities::id("minecraft:armadillo") == Some(mob.kind) =>
        {
            // Armadillo: rolling, scared and unrolling all show the ball.
            metadata.set_flag(entity_flag::ROLLING, state != 0);
        }
        composter_core::session::SpeciesPose::State(_) => {}
        composter_core::session::SpeciesPose::PlayingDead(dead) => {
            metadata.set_flag(entity_flag::PLAYING_DEAD, dead);
        }
        composter_core::session::SpeciesPose::Wool { color, sheared } => {
            metadata.set(entity_data::COLOR_INDEX, MetadataValue::Byte(color));
            metadata.set_flag(entity_flag::SHEARED, sheared);
        }
        composter_core::session::SpeciesPose::Pumpkin(on) => {
            metadata.set_flag(entity_flag::SHEARED, !on);
        }
        composter_core::session::SpeciesPose::Sheared(sheared) => {
            metadata.set_flag(entity_flag::SHEARED, sheared);
        }
        composter_core::session::SpeciesPose::Shulker { face, peek, color } => {
            metadata.set(entity_data::ATTACH_FACE, MetadataValue::Byte(face));
            metadata.set(entity_data::PEEK_ID, MetadataValue::Int(i32::from(peek)));
            metadata.set(entity_data::COLOR_INDEX, MetadataValue::Byte(color));
        }
    }
    metadata.set(
        entity_data::FREEZING_EFFECT_STRENGTH,
        MetadataValue::Float(freezing_strength(mob.ticks_frozen)),
    );
    if let Some((screaming, left, right)) = mob.pose.goat {
        // The behaviour pack's goat_screamer group sets minecraft:variant to 1.
        metadata.set(entity_data::VARIANT, MetadataValue::Int(i32::from(screaming)));
        metadata.set(
            entity_data::GOAT_HORN_COUNT,
            MetadataValue::Int(i32::from(left) + i32::from(right)),
        );
    }
    metadata.set_flag(entity_flag::RAM_ATTACK, mob.pose.ramming);
    for flag in 0..128u32 {
        if mob.pose.actor_flags >> flag & 1 != 0 {
            metadata.set_flag(flag, true);
        }
    }
    metadata.set_flag(entity_flag::DANCING, mob.pose.dancing);
    if let Some(creeper) = mob.creeper {
        metadata.set_flag(entity_flag::POWERED, creeper.powered);
        metadata.set_flag(entity_flag::CHARGED, creeper.powered);
        metadata.set_flag(entity_flag::IGNITED, creeper.ignited);
        metadata.set(
            entity_data::SWELL_DIRECTION,
            MetadataValue::Int(i32::from(creeper.swell_dir)),
        );
    }
    if let Some(npc) = mob.npc {
        let (variant, mark, tier, xp) = screens::trade_state(&npc);
        metadata.set(entity_data::VARIANT, MetadataValue::Int(variant));
        metadata.set(entity_data::MARK_VARIANT, MetadataValue::Int(mark));
        metadata.set(entity_data::TRADE_TIER, MetadataValue::Int(tier));
        metadata.set(entity_data::MAX_TRADE_TIER, MetadataValue::Int(4));
        metadata.set(entity_data::TRADE_EXPERIENCE, MetadataValue::Int(xp));
    }
    // Vanilla behavior_pack/entities/llama.json: strength ranges from 1 to 5.
    // UpdateEquip advertises the actual menu size; publish the same trait to
    // observers even before a chest is attached.
    if let Some(strength) = mob.pose.extra.iter().flatten().find_map(|entry| {
        match (entry.class, entry.field, entry.value) {
            ("Llama", "DATA_STRENGTH_ID", composter_core::session::ExtraValue::Int(n)) => Some(n),
            _ => None,
        }
    }) {
        metadata.set(entity_data::STRENGTH, MetadataValue::Int(strength));
        metadata.set(entity_data::STRENGTH_MAX, MetadataValue::Int(5));
    }
    let mut wither = false;
    for extra in mob.pose.extra.iter().flatten().filter(|e| e.class == "WitherBoss") {
        wither = true;
        let composter_core::session::ExtraValue::Int(v) = extra.value else {
            continue;
        };
        match extra.field {
            "DATA_ID_INV" => metadata.set(entity_data::WITHER_INVULNERABLE_TICKS, MetadataValue::Int(v)),
            "DATA_TARGET_A" => metadata.set(entity_data::WITHER_TARGET_1, MetadataValue::Long(i64::from(v))),
            "DATA_TARGET_B" => metadata.set(entity_data::WITHER_TARGET_2, MetadataValue::Long(i64::from(v))),
            "DATA_TARGET_C" => metadata.set(entity_data::WITHER_TARGET_3, MetadataValue::Long(i64::from(v))),
            _ => {}
        }
    }
    if wither {
        // `WitherBoss.isPowered`: the armor shows at half health or less.
        metadata.set_flag(entity_flag::POWERED, mob.health <= mob.max_health / 2.0);
    }
    if let Some(width) = composter_data::entities::width(mob.kind) {
        metadata.set(entity_data::WIDTH, MetadataValue::Float(width * scale));
    }
    if let Some(height) = composter_data::entities::height(mob.kind) {
        metadata.set(entity_data::HEIGHT, MetadataValue::Float(height * scale));
    }
    metadata
}

/// `TICKS_REQUIRED_TO_FREEZE`: the frozen ticks at which the freeze overlay is complete.
const TICKS_TO_FREEZE: i32 = 140;

/// `FREEZING_EFFECT_STRENGTH`: the share of the full freeze, 0.0..=1.0.
fn freezing_strength(ticks_frozen: i32) -> f32 {
    ticks_frozen.clamp(0, TICKS_TO_FREEZE) as f32 / TICKS_TO_FREEZE as f32
}

/// The frozen ticks of a mob in steps of 5, so a freezing mob is not rewritten every tick.
fn frozen_step(ticks_frozen: i32) -> i32 {
    ticks_frozen.clamp(0, TICKS_TO_FREEZE) / 5
}

/// The cracks along a block another player mines. Java reports the stage `0..=9` (a tenth of
/// the mining time each); the Bedrock client advances the cracks itself at the rate of the start
/// event (`65535 / ticks to break`), so the rate is taken from how long the last stage lasted.
fn crack_events(
    cracks: &mut HashMap<i32, (composter_world::BlockPos, Instant)>,
    breaker: i32,
    pos: composter_world::BlockPos,
    stage: Option<u8>,
    now: Instant,
) -> Vec<LevelEvent> {
    let centre = |p: composter_world::BlockPos| Vec3::new(p.x as f32 + 0.5, p.y as f32 + 0.5, p.z as f32 + 0.5);
    let event = |p: composter_world::BlockPos, event_type, data| LevelEvent {
        event_type,
        position: centre(p),
        data,
    };
    let previous = cracks.get(&breaker).copied();
    if stage.is_none() {
        cracks.remove(&breaker);
        return vec![event(pos, level_event::BLOCK_STOP_BREAK, 0)];
    }
    match previous {
        Some((old, since)) if old == pos => {
            let ticks = now.duration_since(since).as_secs_f32() * 20.0;
            cracks.insert(breaker, (pos, now));
            vec![event(pos, level_event::BLOCK_UPDATE_BREAK, crack_rate(ticks))]
        }
        other => {
            cracks.insert(breaker, (pos, now));
            let mut events = Vec::new();
            if let Some((old, _)) = other {
                events.push(event(old, level_event::BLOCK_STOP_BREAK, 0));
            }
            events.push(event(
                pos,
                level_event::BLOCK_START_BREAK,
                crack_rate(DEFAULT_STAGE_TICKS),
            ));
            events
        }
    }
}

/// Ticks per crack stage assumed until two stages of a block were seen (a stage is a tenth of the
/// mining time; 4 ticks is roughly hand mining of dirt).
const DEFAULT_STAGE_TICKS: f32 = 4.0;

/// The `data` of a start or update crack event for a block whose stage lasts `stage_ticks`:
/// `65535 / ticks to break` (Mojang `BlockBreakingOverview.md`), the whole break being ten stages.
fn crack_rate(stage_ticks: f32) -> i32 {
    (65535.0 / (stage_ticks * 10.0).max(1.0)) as i32
}

/// The Bedrock boss bar colour of a Java one. Bedrock inserts `REBECCA_PURPLE` before white.
fn boss_color(color: composter_core::session::BossBarColor) -> u32 {
    use composter_core::session::BossBarColor as C;
    match color {
        C::Pink => 0,
        C::Blue => 1,
        C::Red => 2,
        C::Green => 3,
        C::Yellow => 4,
        C::Purple => 5,
        C::White => 7,
    }
}

/// The Bedrock sound name of a Java sound event or music disc, for StopSound.
fn bedrock_sound_name(java: &str) -> Option<String> {
    let name = java.strip_prefix("minecraft:").unwrap_or(java);
    if let Some(disc) = name.strip_prefix("music_disc.") {
        return Some(format!("record.{disc}"));
    }
    map_sound_name(java).map(str::to_owned)
}

/// Actor ids of the shoulder parrots start here, far above every core entity id.
const SHOULDER_PARROT_BASE: i64 = 1 << 40;

/// The Bedrock dimension id.
fn dimension_wire(dimension: Dimension) -> u8 {
    dimension.bedrock_id() as u8
}

/// The state flags of another entity, as the client was last told.
#[derive(Debug, Clone, Copy, Default)]
struct EntityFlagBits {
    sneaking: bool,
    sprinting: bool,
    swimming: bool,
    using: bool,
    blocking: bool,
    /// Riptide spin attack.
    spinning: bool,
    on_fire: bool,
    invisible: bool,
    gliding: bool,
    /// The bed the player lies in.
    sleeping: Option<BlockPos>,
}

/// `PLAYER_FLAGS` bit of a player lying in a bed.
const PLAYER_FLAG_SLEEP: u8 = 1 << 1;

#[cfg(test)]
#[test]
fn standing_player_metadata_keeps_gravity_enabled() {
    // NetherNet carries the whole actor flag word even for a pose-only update.
    let metadata = EntityFlagBits::default().metadata();
    let Some(MetadataValue::Long(flags)) = metadata
        .0
        .iter()
        .find_map(|(id, value)| (*id == entity_data::FLAGS).then_some(value))
    else {
        panic!("missing actor flags");
    };
    assert_ne!(flags & (1_i64 << 49), 0, "player updates must not disable gravity");
}

impl EntityFlagBits {
    fn metadata(self) -> EntityMetadata {
        let mut metadata = EntityMetadata::new();
        metadata.set_flag(entity_flag::SLEEPING, self.sleeping.is_some());
        if let Some(bed) = self.sleeping {
            metadata.set(entity_data::BED_POSITION, MetadataValue::BlockPos(bed));
            metadata.set(
                entity_data::PLAYER_FLAGS,
                MetadataValue::Byte(PLAYER_FLAG_SLEEP),
            );
        } else {
            metadata.set(entity_data::PLAYER_FLAGS, MetadataValue::Byte(0));
        }
        metadata.set_flag(entity_flag::ON_FIRE, self.on_fire);
        metadata.set_flag(entity_flag::BREATHING, true);
        metadata.set_flag(entity_flag::HAS_COLLISION, true);
        // This is the whole flag word, including for the local player. Flight
        // remains controlled separately by UpdateAbilities.
        metadata.set_flag(entity_flag::HAS_GRAVITY, true);
        metadata.set_flag(entity_flag::SNEAKING, self.sneaking);
        metadata.set_flag(entity_flag::SPRINTING, self.sprinting);
        metadata.set_flag(entity_flag::SWIMMING, self.swimming);
        metadata.set_flag(entity_flag::INVISIBLE, self.invisible);
        metadata.set_flag(entity_flag::GLIDING, self.gliding);
        metadata.set_flag(entity_flag::USING_ITEM, self.using);
        metadata.set_flag(entity_flag::DAMAGE_NEARBY_MOBS, self.spinning);
        // Flags from 64 on live in a second bit field.
        metadata.set(
            entity_data::FLAGS_EXTENDED,
            MetadataValue::Long(i64::from(self.blocking) << (entity_flag::BLOCKING - 64)),
        );
        metadata
    }
}

/// The chunk a frame at `pos` belongs to.
fn frame_chunk(pos: composter_world::BlockPos) -> ChunkPos {
    ChunkPos {
        x: pos.x >> 4,
        z: pos.z >> 4,
    }
}

/// An entity shown to the client and the position last sent for it.
struct ShownEntity {
    kind: ShownKind,
    last_position: Position,
    last_on_ground: bool,
}

fn should_send_item_move(from: Position, to: Position, prev_ground: bool, on_ground: bool) -> bool {
    if on_ground != prev_ground || is_teleport_move(from, to) {
        return true;
    }
    let (dx, dy, dz) = (to.x - from.x, to.y - from.y, to.z - from.z);
    dx * dx + dy * dy + dz * dz >= ITEM_MOVE_THRESHOLD * ITEM_MOVE_THRESHOLD
}

fn to_bedrock_velocity(v: Velocity) -> Vec3 {
    Vec3::new(v.x as f32, v.y as f32, v.z as f32)
}

/// Maps a Java Edition sound event name (e.g. `minecraft:entity.item.pickup`) to a Bedrock sound
/// name. Returns `None` when there is no known mapping.
fn map_sound_name(java: &str) -> Option<&'static str> {
    if let Some(name) = crate::sound_map::playsound_name(java) {
        return Some(name);
    }
    let name = java.strip_prefix("minecraft:").unwrap_or(java);
    Some(match name {
        "entity.item.pickup" => "random.pop",
        "entity.experience_orb.pickup" => "random.orb",
        "entity.player.levelup" => "random.levelup",
        "entity.player.attack.crit" => "game.player.attack.critical",
        "entity.player.attack.nodamage" => "game.player.attack.nodamage",
        "entity.player.attack.strong" => "game.player.attack.strong",
        "entity.player.hurt" => "damage.hit",
        "entity.player.death" => "damage.hit",
        "entity.player.burp" => "random.burp",
        "entity.generic.eat" => "random.eat",
        "entity.generic.drink" => "random.drink",
        "entity.generic.explode" => "random.explode",
        "entity.tnt.primed" | "entity.creeper.primed" => "random.fuse",
        "item.flintandsteel.use" => "fire.ignite",
        "item.firecharge.use" => "mob.ghast.fireball",
        "block.chest.open" => "random.chestopen",
        "block.chest.close" => "random.chestclosed",
        "block.piston.extend" => "tile.piston.out",
        "block.piston.contract" => "tile.piston.in",
        "block.wooden_door.open" | "block.iron_door.open" => "random.door_open",
        "block.wooden_door.close" | "block.iron_door.close" => "random.door_close",
        "ui.button.click" | "block.lever.click" => "random.click",
        "entity.arrow.shoot" => "random.bow",
        "entity.arrow.hit" | "entity.arrow.hit_player" => "random.bowhit",
        "item.shield.block" => "item.shield.block",
        "entity.item.break" => "random.break",
        "block.dispenser.dispense" => "dispenser.dispense",
        "block.dispenser.fail" => "dispenser.fail",
        "block.dispenser.launch" => "dispenser.launch",
        "block.bell.use" | "block.bell.resonate" => "block.bell.hit",
        "block.campfire.crackle" => "block.campfire.crackle",
        "item.dye.use" => "sign.dye.use",
        "item.glow_ink_sac.use" | "item.ink_sac.use" => "sign.ink_sac.use",
        "item.honeycomb.wax_on" => "copper.wax.on",
        "block.sign.waxed_interact_fail" | "block.hanging_sign.waxed_interact_fail" => {
            "block.sign.waxed_interact_fail"
        }
        "block.fire.extinguish" | "entity.generic.extinguish_fire" => "random.fizz",

        _ => return None,
    })
}

/// A move of at least this many blocks since the last position sent is flagged as a teleport.
/// The core's `EntityMove` does not say whether the server moved the entity abruptly, while
/// dragonfly sets `MoveFlagTeleport` for server-driven displacement (`ViewEntityDisplacement`)
/// and not for normal movement (`ViewEntityMovement`). Eight blocks is where Java stops using
/// relative moves and sends a teleport; ordinary walking, sprinting or falling stays far below
/// it per tick, so the flag only marks jumps and the client does not interpolate across them.
const TELEPORT_FLAG_DISTANCE: f64 = 8.0;

fn is_teleport_move(from: Position, to: Position) -> bool {
    let (dx, dy, dz) = (to.x - from.x, to.y - from.y, to.z - from.z);
    dx * dx + dy * dy + dz * dz >= TELEPORT_FLAG_DISTANCE * TELEPORT_FLAG_DISTANCE
}

struct Listed {
    /// PlayerList identity, including players outside the entity tracking radius.
    unique_id: i64,
    name: String,
    game_mode: GameMode,
    java_skin: Option<std::sync::Arc<composter_core::session::Skin>>,
}

fn wire_skin(
    uuid: Uuid,
    native: Option<&[u8]>,
    pixels: Option<&composter_core::session::Skin>,
    budget: usize,
    game_version: &str,
) -> Skin {
    if let Some(skin) = native
        .filter(|b| b.len() <= budget)
        .and_then(|b| Skin::from_bytes(b).ok())
    {
        return skin;
    }
    let mut skin = pixels.map_or_else(default_skin, |s| from_core_skin(s, uuid));
    skin.geometry_engine_version = game_version.as_bytes().to_vec();
    if pixels.is_some() && skin.to_bytes().len() > budget {
        skin = default_skin();
        skin.geometry_engine_version = game_version.as_bytes().to_vec();
    }
    skin
}

struct Play<'a> {
    conn: &'a mut Conn,
    actions: mpsc::Sender<ClientAction>,
    runtime_id: u64,
    own_skin: Option<Skin>,
    java_pixels: Option<std::sync::Arc<composter_core::session::Skin>>,
    skin_changed: bool,
    skin_limit: RequestLimit,
    /// Full inventory resends asked for by the client.
    resync_limit: RequestLimit,
    structure_limit: RequestLimit,
    chunks: ChunkSender,
    volumes: crate::volumes::Subscriptions<'a>,
    blob_cache: Option<crate::blob_cache::BlobCache>,
    pistons: crate::piston::Pistons,
    /// The sign the server asked this client to edit, and the side.
    sign_editing: Option<(composter_world::BlockPos, bool)>,
    /// Item frames shown as blocks, by entity id.
    frames: HashMap<i32, crate::decor::ShownFrame>,
    /// Radius last announced to the client.
    view_distance: u8,
    /// Largest radius the core has granted so far (an upper bound for answering requests).
    max_view_distance: u8,
    center: ChunkPos,
    publish_y: i32,
    /// The dimension the client is in (chunks are encoded for its height).
    dimension: Dimension,
    /// After a `ChangeDimension`: chunks are held back until the client acknowledges the new
    /// level or this instant passes.
    dimension_ack_due: Option<Instant>,
    teleport: Option<PendingTeleport>,
    predictions: prediction::History,
    last_input_tick: u64,
    /// What the core knows about this player's movement, in Bedrock terms.
    last_position: Vec3,
    last_rotation: (f32, f32),
    last_on_ground: bool,
    last_sneaking: bool,
    /// The last `PlaySound` handle given to a sound the client may need to refer to again.
    next_sound_handle: u64,
    last_sprinting: bool,
    /// Air and pose use the same metadata bitset; never clear one by writing the other.
    breathing: bool,
    /// When the offhand was last swapped (the key may arrive as both an action and an input flag).
    last_swap: Option<Instant>,
    /// The keys last reported to the core for riding.
    last_rider_keys: composter_core::session::RiderInput,
    last_paddles: (bool, bool),
    /// The riders last announced per vehicle.
    ride_links: HashMap<i32, Vec<i32>>,
    /// The parrots shown on the shoulders of a player entity: actor id and variant. Bedrock has no
    /// shoulder entity data; a tame parrot rides the player (`player.json` `minecraft:rideable`).
    shoulder_parrots: HashMap<i32, Vec<(i64, i32)>>,
    /// The open crafter and its disabled slots (bit n = slot n), as the client was last told.
    crafter: Option<(BlockPos, u16)>,
    /// The vehicle whose inventory the next `OpenContainer` shows (entity id, chest boat).
    vehicle_screen: Option<(i32, bool)>,
    /// The real chest storage that the next `OpenContainer` opens for bundle edits.
    bundle_chest: Option<composter_core::bundle_move::ChestSession>,
    /// The stonecutter station id that the next `OpenContainer` binds.
    stonecutter_open: Option<composter_core::extension::ContainerId>,
    virtual_screens: VirtualScreens,
    /// Own health and maximum health as last sent (health boost raises the maximum).
    health: f32,
    max_health: f32,
    initialised: bool,
    /// Bedrock effect ids currently active on this player, so `OnScreenTextureAnimation`
    /// fires only when an eligible effect is newly applied after join.
    active_effects: HashSet<i32>,
    /// Our own name, to match score holders that are this player.
    own_name: String,
    /// The origin of the running command when it did not come from the player itself, and when
    /// the answer is no longer expected: its feedback goes out as `CommandOutput`.
    remote_command: Option<(composter_bedrock_protocol::packets::CommandOrigin, Instant)>,
    /// Falling block entities in view, and the blocks (with the entity) that landed lately.
    falling_blocks: HashSet<i32>,
    landed_blocks: Vec<(BlockPos, i32, Instant)>,
    /// Block updates of consecutive changes, sent as one packet per sub-chunk when there are
    /// enough of them.
    block_batch: Vec<UpdateBlock>,
    /// The world clock registry was sent.
    clocks_sent: bool,
    players: HashMap<Uuid, Listed>,
    skin_refresh: HashMap<Uuid, Instant>,
    dig_target: Option<BlockPos>,
    /// The entity id of every other player in view, by profile id (locator bar targets).
    player_entities: HashMap<Uuid, i32>,
    /// Entities shown to this client: moves and swings for other ids are dropped.
    entities: HashMap<i32, ShownEntity>,
    /// The flag bits last sent per entity (one bit field: every change rewrites it whole).
    entity_flags: HashMap<i32, EntityFlagBits>,
    game_mode: GameMode,
    flying: bool,
    daylight_cycle: bool,
    /// Rain and thunder levels the client was last told.
    weather: (f32, f32),
    op: bool,
    creative: bool,
    held_slot: u8,
    inventory: InventoryView,
    recipe_book: crate::crafting::RecipeBook,
    /// The remainder of one packet. Receiving is paused while its current request settles.
    stack_requests: VecDeque<ItemStackRequestEntry>,
    pending_craft: Option<CraftResponse>,
    deferred_slots: BTreeSet<Place>,
    pending_stack_sync: bool,
    /// A request of a station screen whose actions wait for the core's answer (the sync).
    pending_station: Option<StationResponse>,
    pending_bundle: Option<crate::inventory::BundleResponse>,
    /// What the client currently shows of the scoreboard, to diff the next snapshot against.
    board: BoardView,
    /// The block cracks other players cause: breaker to (block, when it last changed).
    cracks: HashMap<i32, (composter_world::BlockPos, Instant)>,
    /// Dialog forms the client may still answer, by form id.
    dialogs: HashMap<u32, (crate::dialogs::Pending, Option<composter_nbt::Tag>)>,
    next_dialog_form: u32,
    assist: crate::camera_assist::AssistState,
    stack_slot_updates: BTreeMap<Slot, Option<ItemStack>>,
    request_limit: RequestLimit,
    /// All packets in the play state. A client sends about 20 inputs per second plus a few
    /// others; the burst covers packets that arrive together after a network stall.
    packet_limit: RequestLimit,
    /// Item stack requests answered with an error so far; a client that keeps sending requests
    /// the server refuses is cut off.
    refused_requests: u32,
}

/// Refused item stack requests tolerated per session (a lagging client causes a few).
const MAX_REFUSED_REQUESTS: u32 = 200;
/// How long the feedback of a command from another origin goes to that origin.
/// How long a landed falling block stays associated with the block change that follows.
const LANDING_WINDOW: std::time::Duration = std::time::Duration::from_millis(500);
/// Changes in one sub-chunk (in a row) that are sent as `UpdateSubChunkBlocks`.
const BATCH_MIN: usize = 4;
const OVERWORLD_CLOCK: u64 = 1;
const END_CLOCK: u64 = 2;
const REMOTE_COMMAND_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);
/// Packet budget per session in the play state (see `Play::packet_limit`).
const PACKET_BURST: f64 = 400.0;
const PACKETS_PER_SECOND: f64 = 200.0;
const TOO_MANY_REQUESTS: &str = "Too many inventory requests";
const BAD_REQUESTS: &str = "Invalid inventory requests";
const INVENTORY_SYNC: u64 = 0;
const VIRTUAL_CLOSE_SYNC: u64 = 1;

/// A late close outcome for a retired screen must never close its replacement.
#[derive(Default)]
struct VirtualScreens {
    last: u64,
    active: Option<u64>,
    retired: BTreeSet<u64>,
    confirming: Option<u64>,
}

/// The `UpdateBlock` pair for one block change: the liquid layer first (water for waterlogged
/// states, air otherwise, so a stale layer-1 water never survives), then the block, like
/// dragonfly's `world.go` (`ViewBlockUpdate` with layer 1, then 0).
pub(crate) fn block_updates(
    pos: composter_world::BlockPos,
    state: composter_world::BlockState,
) -> [UpdateBlock; 2] {
    let position = BlockPos {
        x: pos.x,
        y: pos.y,
        z: pos.z,
    };
    let liquid = if java_state_has_water(state.0) {
        water_layer_block()
    } else {
        air_block()
    };
    [
        UpdateBlock {
            position,
            block_runtime_id: liquid,
            flags: block_update_flags::DEFAULT,
            layer: 1,
        },
        UpdateBlock {
            position,
            block_runtime_id: java_state_to_bedrock(state.0),
            flags: block_update_flags::DEFAULT,
            layer: 0,
        },
    ]
}

/// Bedrock face index (same order as the core: down, up, north, south, west, east).
fn face_from_bedrock(face: i32) -> Option<Face> {
    Some(match face {
        0 => Face::Down,
        1 => Face::Up,
        2 => Face::North,
        3 => Face::South,
        4 => Face::West,
        5 => Face::East,
        _ => return None,
    })
}

/// Java packs the particle count above six face bits. Bedrock stores a
/// separate short with faces ordered down, up, south, west, north, east.
fn sculk_event(pos: composter_world::BlockPos, data: i32) -> composter_bedrock_protocol::packets::LevelEventGeneric {
    use composter_nbt::{Compound, Tag};
    let mut body = Compound::new().with("x", pos.x).with("y", pos.y).with("z", pos.z);
    let count = data >> 6;
    let event_type = if count > 0 {
        let facing = (data & 0b100011) | ((data & 0b011000) >> 1) | ((data & 4) << 2);
        body.insert("charge", Tag::Short(count.min(i32::from(i16::MAX)) as i16));
        body.insert("facing", Tag::Short(facing as i16));
        level_event::SCULK_CHARGE
    } else {
        level_event::SCULK_CHARGE_POP
    };
    composter_bedrock_protocol::packets::LevelEventGeneric { event_type, data: body }
}

fn mining_action(
    target: &mut Option<BlockPos>, creative: bool, action: i32, pos: BlockPos, face: i32,
) -> Option<ClientAction> {
    let face = face_from_bedrock(face);
    match action {
        player_action::START_BREAK if !creative => {
            let face = face?;
            *target = Some(pos);
            Some(ClientAction::DigStart { pos: core_pos(pos), face })
        }
        player_action::CONTINUE_DESTROY_BLOCK if !creative && *target != Some(pos) => {
            let face = face?;
            *target = Some(pos);
            Some(ClientAction::DigStart { pos: core_pos(pos), face })
        }
        player_action::CREATIVE_PLAYER_DESTROY_BLOCK if creative => Some(ClientAction::DigStart {
            pos: core_pos(pos), face: face.unwrap_or(Face::Up),
        }),
        player_action::PREDICT_DESTROY_BLOCK if !creative => Some(ClientAction::DigFinish {
            // The core uses its accepted start target and tool, not the predicted hit face.
            pos: core_pos(pos), face: face.unwrap_or(Face::Up),
        }),
        player_action::ABORT_BREAK | player_action::STOP_BREAK => {
            if *target == Some(pos) {
                *target = None;
            }
            Some(ClientAction::DigCancel { pos: core_pos(pos) })
        }
        _ => None,
    }
}

fn core_pos(p: BlockPos) -> composter_world::BlockPos {
    composter_world::BlockPos {
        x: p.x,
        y: p.y,
        z: p.z,
    }
}

fn bedrock_mode(mode: GameMode) -> i32 {
    to_bedrock_game_mode(mode)
}

async fn signed_skin(
    bridge: Option<std::sync::Arc<composter_skins::SkinBridge>>,
    pixels: Option<std::sync::Arc<composter_core::session::Skin>>,
) -> Option<composter_core::session::ProfileProperty> {
    bridge?.for_java(pixels.as_deref()?).await
}

pub(crate) async fn run(
    conn: &mut Conn,
    joined: Joined,
    spawn_timeout: Duration,
    skin_bridge: Option<std::sync::Arc<composter_skins::SkinBridge>>,
    sub_chunk_requests: bool,
    volumes: &[crate::BedrockVolume],
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), ConnError> {
    let Joined {
        name,
        own_skin,
        info,
        view_distance,
        connection,
        // Held until the session ends, so the name stays taken.
        name_guard: _name_guard,
    } = joined;
    let PlayerConnection {
        actions,
        mut updates,
    } = connection;
    let (pitch, yaw, _) = to_bedrock_rotation(info.rotation);
    // Resolution may wait for a signer. Poll it alongside gameplay and discard it on departure.
    let java_pixels = signable_pixels(own_skin.as_ref());
    let signing = signed_skin(skin_bridge.clone(), java_pixels.clone());
    tokio::pin!(signing);
    let mut awaiting_skin = true;
    let mut play = Play {
        volumes: crate::volumes::Subscriptions::new(conn.version(), volumes),
        blob_cache: (sub_chunk_requests && conn.client_cache).then(Default::default),
        conn,
        actions: actions.clone(),
        runtime_id: info.entity_id as u64,
        own_skin,
        java_pixels,
        skin_changed: false,
        skin_limit: RequestLimit::with(4.0, 1.0),
        resync_limit: RequestLimit::with(4.0, 1.0),
        structure_limit: RequestLimit::with(8.0, 2.0),
        chunks: ChunkSender::with_requests(sub_chunk_requests),
        pistons: Default::default(),
        sign_editing: None,
        frames: HashMap::new(),
        view_distance,
        max_view_distance: view_distance.max(info.view_distance),
        center: info.position.chunk(),
        publish_y: info.position.y.floor() as i32,
        dimension: Dimension::from_key(&info.dimension).unwrap_or_default(),
        dimension_ack_due: None,
        teleport: None,
        predictions: prediction::History::default(),
        last_input_tick: 0,
        last_position: to_bedrock_position(info.position),
        last_rotation: (pitch, yaw),
        last_on_ground: true,
        last_sneaking: false,
        next_sound_handle: 0,
        last_sprinting: false,
        breathing: true,
        last_swap: None,
        last_rider_keys: Default::default(),
        last_paddles: (false, false),
        ride_links: HashMap::new(),
        shoulder_parrots: HashMap::new(),
        crafter: None,
        vehicle_screen: None,
        bundle_chest: None,
        stonecutter_open: None,
        virtual_screens: VirtualScreens::default(),
        health: 20.0,
        max_health: 20.0,
        initialised: false,
        active_effects: HashSet::new(),
        players: HashMap::new(),
        skin_refresh: HashMap::new(),
        dig_target: None,
        entities: HashMap::new(),
        entity_flags: HashMap::new(),
        game_mode: info.game_mode,
        flying: info.flying,
        daylight_cycle: true,
        weather: (0.0, 0.0),
        op: info.op,
        creative: info.game_mode == GameMode::Creative,
        held_slot: 0,
        inventory: InventoryView::new(info.game_mode == GameMode::Creative),
        recipe_book: crate::crafting::RecipeBook::default(),
        stack_requests: VecDeque::new(),
        pending_craft: None,
        deferred_slots: BTreeSet::new(),
        pending_stack_sync: false,
        pending_station: None,
        pending_bundle: None,
        board: BoardView::default(),
        own_name: name.clone(),
        remote_command: None,
        falling_blocks: HashSet::new(),
        landed_blocks: Vec::new(),
        clocks_sent: false,
        block_batch: Vec::new(),
        player_entities: HashMap::new(),
            cracks: HashMap::new(),
            dialogs: HashMap::new(),
            next_dialog_form: crate::dialogs::FORM_ID_BASE,
            assist: Default::default(),
        stack_slot_updates: BTreeMap::new(),
        request_limit: RequestLimit::new(),
        packet_limit: RequestLimit::with(PACKET_BURST, PACKETS_PER_SECOND),
        refused_requests: 0,
    };
    play.send_initial_inventory()?;
    let mut chunk_ticker = tokio::time::interval(CHUNK_TICK);
    chunk_ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let spawn_deadline = Instant::now() + spawn_timeout;

    let result: Result<Option<(i32, String)>, ConnError> = async {
        loop {
            tokio::select! {
                result = &mut signing, if awaiting_skin => {
                    awaiting_skin = false;
                    if let Some(property) = result
                        && actions.send(ClientAction::SignedSkin(property)).await.is_err()
                    {
                        return Ok(None);
                    }
                }
                packet = play.conn.recv(), if play.pending_craft.is_none() && !play.pending_stack_sync
                    && play.virtual_screens.confirming.is_none() => {
                    if let Some(reason) = play.on_packet(packet?)? {
                        return Ok(Some((disconnect_reason::KICKED, reason)));
                    }
                    if std::mem::take(&mut play.skin_changed) {
                        // The old future cannot enqueue a stale property after this action. Both
                        // changes and completed signatures use the same session's FIFO channel.
                        signing.set(signed_skin(skin_bridge.clone(), play.java_pixels.clone()));
                        awaiting_skin = true;
                    }
                }
                update = updates.recv() => match update {
                    Some(first) => {
                        // Take whatever else is already waiting so bursts share frames.
                        let mut next = Some(first);
                        let mut budget = 4096;
                        while let Some(update) = next {
                            if let ViewUpdate::Disconnect { reason } = update {
                                let code = if reason == SERVER_CLOSED {
                                    disconnect_reason::SHUTDOWN
                                } else {
                                    disconnect_reason::KICKED
                                };
                                return Ok(Some((code, reason)));
                            }
                            let reason = match update {
                                ViewUpdate::CraftRecipeResult { request_id, accepted } => {
                                    play.finish_craft(request_id, accepted)?
                                }
                                ViewUpdate::Synced(INVENTORY_SYNC) if play.pending_stack_sync => {
                                    play.finish_stack_sync()?
                                }
                                update => {
                                    play.on_update(update)?;
                                    None
                                }
                            };
                            if let Some(reason) = reason {
                                return Ok(Some((disconnect_reason::KICKED, reason)));
                            }
                            budget -= 1;
                            next = if budget > 0 { updates.try_recv().ok() } else { None };
                        }
                    }
                    // The core dropped us without a reason.
                    None => {
                        return Ok(Some((disconnect_reason::SHUTDOWN, SERVER_CLOSED.to_string())));
                    }
                },
                _ = chunk_ticker.tick() => {
                    play.pump_chunks()?;
                    play.refresh_java_skins()?;
                },
                _ = tokio::time::sleep_until(spawn_deadline), if !play.initialised => {
                    return Ok(Some((disconnect_reason::TIMEOUT, TIMEOUT_MESSAGE.to_string())));
                }
                _ = shutdown.changed() => {
                    return Ok(Some((disconnect_reason::SHUTDOWN, SERVER_CLOSED.to_string())));
                }
            }
            play.conn.flush()?;
        }
    }
    .await;

    // The core learns of the departure before the client sees the notice: closing the
    // connection waits for RakNet, and the player must not stay in the world (and the online
    // count) meanwhile. `Disconnected` may be lost when the queue is full; dropping every
    // sender tells the core as well.
    let _ = actions.try_send(ClientAction::Disconnected);
    drop(play);
    drop(actions);
    let result = match result {
        Ok(Some((code, reason))) => {
            conn.kick(code, &reason).await;
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => {
            tracing::info!(%name, "disconnected by server");
            Ok(())
        }
        Err(ConnError::Closed) => {
            tracing::info!(%name, "client closed the connection");
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// Characters vanilla refuses in chat (`StringUtil.isAllowedChatCharacter`).
fn is_allowed_chat(message: &str) -> bool {
    message
        .chars()
        .all(|c| c != '\u{a7}' && c >= ' ' && c != '\u{7f}')
}

/// The scoreboard as one Bedrock client shows it.
#[derive(Default)]
struct BoardView {
    /// Bedrock display slot to (objective, display name, sort order).
    slots: BTreeMap<&'static str, (String, String, i32)>,
    /// (holder, objective) to (score, scoreboard id).
    scores: BTreeMap<(String, String), (i32, i64)>,
    next_id: i64,
    /// The objective and team names the client's command soft enums hold.
    soft_enums: BTreeMap<&'static str, Vec<String>>,
    /// The scoreboard ids registered with an identity.
    identities: BTreeSet<i64>,
}

impl Play<'_> {
    /// Hands an action to the core without blocking. `Some(reason)` means the client must be
    /// kicked: its queue is full (it sends faster than the core serves) or the core is gone.
    fn act(&self, action: ClientAction) -> Option<String> {
        match self.actions.try_send(action) {
            Ok(()) => None,
            Err(mpsc::error::TrySendError::Full(_)) => Some(TOO_MANY_ACTIONS.to_string()),
            Err(mpsc::error::TrySendError::Closed(_)) => Some(SERVER_CLOSED.to_string()),
        }
    }

    /// Close an old virtual screen on server close or replacement. The core
    /// already closed its inventory; only the client's outcome is outstanding.
    fn retire_virtual(&mut self) -> Result<bool, ConnError> {
        let Some(session_id) = self.virtual_screens.active.take() else {
            return Ok(false);
        };
        if self.virtual_screens.retired.len() >= 32 {
            return Err(ConnError::Protocol("unacknowledged virtual containers".into()));
        }
        self.virtual_screens.retired.insert(session_id);
        self.conn.queue(VirtualContainerClose::Request { session_id })?;
        Ok(true)
    }

    fn virtual_closed(&mut self, session_id: u64) -> Result<Option<String>, ConnError> {
        // recv is paused while crafting or inventory work is pending. A sync
        // after the close also drains cursor returns and the core's close event.
        if self.virtual_screens.active == Some(session_id) {
            self.flush_stack_slots()?;
            self.virtual_screens.active = None;
            self.inventory.close_container();
            self.sync_bundles()?;
            if let Some(reason) = self.act(ClientAction::CloseContainer) {
                return Ok(Some(reason));
            }
        } else if !self.virtual_screens.retired.remove(&session_id) {
            return Ok(None);
        }
        self.virtual_screens.confirming = Some(session_id);
        Ok(self.act(ClientAction::Sync(VIRTUAL_CLOSE_SYNC)))
    }

    /// Initial snapshot for an already populated view. Subsequent updates come
    /// from mob spawn/state/remove; repeated client requests never rescan the view.
    fn sync_merchants(&mut self) -> Result<(), ConnError> {
        if !self.assist.need_snapshot() { return Ok(()); }
        for (&id, shown) in &self.entities {
            if let ShownKind::Mob { npc: Some(npc), baby, .. } = &shown.kind {
                self.assist.merchant(self.conn, id, npc, *baby)?;
            }
        }
        Ok(())
    }

    /// Handles one client packet. `Some(reason)` means the client must be kicked.
    fn on_packet(&mut self, packet: Packet) -> Result<Option<String>, ConnError> {
        if !self.packet_limit.allow(Instant::now(), 1) {
            return Ok(Some(TOO_MANY_ACTIONS.to_string()));
        }
        match packet {
            Packet::PlayerSkin(change) => {
                if !self.skin_limit.allow(Instant::now(), 1) {
                    return Ok(Some(TOO_MANY_ACTIONS.to_string()));
                }
                if let Some(skin) = crate::skin::validated_skin(change.skin)
                    && self.own_skin.as_ref() != Some(&skin)
                {
                    // Offline logins use a server-assigned UUID. A client-supplied UUID
                    // can never select a different subject.
                    let pixels = signable_pixels(Some(&skin));
                    self.skin_changed = self.java_pixels != pixels;
                    self.java_pixels = pixels.clone();
                    let action = ClientAction::BedrockSkin {
                        native: skin.to_bytes().into(),
                        pixels,
                    };
                    self.own_skin = Some(skin);
                    return Ok(self.act(action));
                }
            }
            Packet::PlayerAuthInput(input) => {
                if let Some(reason) = self.input_actions(&input)? {
                    return Ok(Some(reason));
                }
                return Ok(self.on_input(&input));
            }
            Packet::Text(text) => {
                if text.text_type == text_type::CHAT {
                    return Ok(self.chat(text.message));
                }
            }
            // 2259: a client that is signed in to the chat service sends this instead of `Text`.
            Packet::Chat(chat) => return Ok(self.chat(chat.scan_text)),
            Packet::Animate(animate) => {
                if animate.action == animate_action::SWING_ARM {
                    return Ok(self.act(ClientAction::SwingArm));
                }
            }
            Packet::ModalFormResponse(response) => {
                if self.initialised && self.dialogs.contains_key(&response.form_id) {
                    return self.dialog_answer(response.form_id, response.response.as_deref());
                }
                if self.initialised {
                    return Ok(self.act(ClientAction::FormResponse {
                        id: response.form_id,
                        response: response.response,
                    }));
                }
            }
            Packet::Emote(emote) => {
                if self.initialised && emote.entity_runtime_id == self.runtime_id {
                    return Ok(self.act(ClientAction::Emote {
                        emote: emote.emote_id,
                        ticks: emote.length_ticks,
                    }));
                }
            }
            Packet::SetLocalPlayerAsInitialised(done) => {
                if done.entity_runtime_id != self.runtime_id {
                    return Ok(Some("Wrong entity id".to_string()));
                }
                if !self.initialised {
                    self.initialised = true;
                    return Ok(self.act(ClientAction::Loaded));
                }
            }
            Packet::RequestChunkRadius(request) => {
                let wanted = u8::try_from(request.radius.clamp(2, 255)).unwrap_or(u8::MAX);
                if let Some(reason) = self.act(ClientAction::ViewDistance(wanted)) {
                    return Ok(Some(reason));
                }
                // The core answers with `ViewDistance` when it grants something else; until then
                // tell the client what we know.
                let granted = wanted.min(self.max_view_distance);
                self.conn.queue(ChunkRadiusUpdated {
                    radius: i32::from(granted),
                })?;
            }
            Packet::SetPlayerFurnaceOptions(options) => {
                if (1..=3).contains(&options.furnace_type)
                    && (0..=5).contains(&options.left_tab)
                    && (0..=2).contains(&options.layout)
                {
                    return Ok(self.act(ClientAction::FurnaceOptions {
                        book: options.furnace_type,
                        left_tab: options.left_tab as u8,
                        filtering: options.filtering,
                        layout: options.layout as u8,
                    }));
                }
            }
            Packet::BlockPickRequest(packet)
                if self.initialised && packet.hotbar_slot < HOTBAR_SLOTS =>
            {
                return Ok(self.act(ClientAction::PickBlock(core_pos(packet.position))));
            }
            Packet::ActorPickRequest(packet)
                if self.initialised && packet.hotbar_slot < HOTBAR_SLOTS =>
            {
                if let Ok(id) = i32::try_from(packet.entity_id) {
                    return Ok(self.act(ClientAction::PickEntity(id)));
                }
            }
            Packet::PlayerAction(action) => {
                if !self.initialised {
                    return Ok(None);
                }
                if action.action == player_action::DIMENSION_CHANGE_DONE {
                    self.dimension_ack_due = None;
                    return Ok(None);
                }
                if action.action == player_action::START_GLIDING {
                    return Ok(self.act(ClientAction::SetGliding(true)));
                }
                if action.action == player_action::STOP_GLIDING {
                    return Ok(self.act(ClientAction::SetGliding(false)));
                }
                if action.action == player_action::SWAP_OFFHAND
                    && self.conn.version().at_least(ProtocolVersion::V2259)
                {
                    return Ok(self.swap_offhand());
                }
                if action.action == player_action::STOP_SLEEPING {
                    return Ok(self.act(ClientAction::StopSleeping));
                }
                if action.action == player_action::RESPAWN {
                    return Ok(self.act(ClientAction::Respawn));
                }
                return Ok(self.block_action(action.action, action.block_position, action.face));
            }
            Packet::ShowCredits(credits) => {
                // The client finished the credits it was shown after leaving the End.
                if self.initialised
                    && credits.runtime_id == self.runtime_id
                    && credits.state == credits_state::END
                {
                    return Ok(self.act(ClientAction::Respawn));
                }
            }
            Packet::Respawn(respawn) => {
                if self.initialised
                    && respawn.entity_runtime_id == self.runtime_id
                    && respawn.state == respawn_state::CLIENT_READY_TO_SPAWN
                {
                    return Ok(self.act(ClientAction::Respawn));
                }
            }
            Packet::InventoryTransaction(transaction) => {
                if !self.initialised {
                    return Ok(None);
                }
                match &transaction.data {
                    TransactionData::UseItem(data) => return Ok(self.use_item(data)),
                    TransactionData::UseItemOnEntity(data) => {
                        if let Ok(target) = i32::try_from(data.target_runtime_id) {
                            match data.action_type {
                                0 if data.hand <= 1 => {
                                    let hand = if data.hand == 0 {
                                        Hand::Main
                                    } else {
                                        Hand::Off
                                    };
                                    let at = data.clicked_position;
                                    let location = [f64::from(at.x), f64::from(at.y), f64::from(at.z)];
                                    return Ok(self.act(if location.iter().all(|v| v.is_finite()) {
                                        ClientAction::InteractMobAt {
                                            target,
                                            hand,
                                            location,
                                        }
                                    } else {
                                        ClientAction::InteractMob { target, hand }
                                    }));
                                }
                                1 => return Ok(self.act(ClientAction::Attack { target })),
                                _ => {}
                            }
                        }
                    }
                    TransactionData::ReleaseItem(release) => {
                        // ItemReleaseActionType: Release=0 / Use=1. Ignore
                        // unknown tags and never derive the stack from the client.
                        if !matches!(release.action_type, 0 | 1) {
                            return Ok(None);
                        }
                        let (hand, slot) = match release.hand {
                            0 if (0..i32::from(HOTBAR_SLOTS)).contains(&release.hotbar_slot) => {
                                (Hand::Main, release.hotbar_slot as u8)
                            }
                            1 => (Hand::Off, OFFHAND_SLOT),
                            _ => return Ok(None),
                        };
                        return Ok(self.act(ClientAction::ReleaseHeldItem {
                            hand,
                            slot,
                            completed_charge: release.action_type == 1,
                        }));
                    }
                    // The client's view of its inventory differs from what the server told it
                    // (`Mismatch`), or it applied a legacy change on its own (`Normal`): tell
                    // it what is really there.
                    TransactionData::Mismatch | TransactionData::Normal => {
                        self.resend_inventory()?;
                    }
                }
            }
            Packet::PositionTrackingDBClientRequest(request) => {
                if self.initialised && request.action == 0 {
                    let id = request.tracking_id;
                    let mut target = None;
                    for slot in 0..INVENTORY_SLOTS {
                        let Some((stack, _)) = self.inventory.item(Place::Slot(slot)) else { continue };
                        let Some((handle, Some(pos))) = items::lodestone(&stack) else { continue };
                        if handle == id {
                            // Never report the wrong target even on a hash collision.
                            if target.is_some_and(|old| old != pos) {
                                target = None;
                                break;
                            }
                            target = Some(pos);
                        }
                    }
                    let mut payload = composter_nbt::Compound::new();
                    if let Some((dim, pos)) = target {
                        use composter_nbt::Tag;
                        payload.insert("dim", Tag::Int(dim));
                        payload.insert("id", Tag::String(format!("0x{id:08X}")));
                        payload.insert("version", Tag::Byte(1));
                        payload.insert("status", Tag::Byte(0));
                        payload.insert("pos", Tag::List(vec![Tag::Int(pos.x), Tag::Int(pos.y), Tag::Int(pos.z)]));
                    }
                    self.conn.queue(composter_bedrock_protocol::packets::PositionTrackingDBServerBroadcast {
                        action: if target.is_some() { 0 } else { 2 },
                        tracking_id: id,
                        payload,
                    })?;
                }
            }
            Packet::MapCreateLockedCopy(request) => {
                if self.initialised
                    && let (Ok(original), Ok(copy)) = (
                        i32::try_from(request.original_map_id),
                        i32::try_from(request.new_map_id),
                    )
                {
                    return Ok(self.act(ClientAction::RefreshLockedMap { original, copy }));
                }
            }
            Packet::MapInfoRequest(request) => {
                if self.initialised
                    && let Ok(id) = i32::try_from(request.map_id)
                {
                    return Ok(self.act(ClientAction::MapInfoRequest(id)));
                }
            }
            Packet::MobEquipment(equipment) => {
                // Only the hotbar of the player's own inventory window can be selected.
                if self.initialised
                    && equipment.window_id == 0
                    && equipment.hotbar_slot < HOTBAR_SLOTS
                {
                    self.held_slot = equipment.hotbar_slot;
                    return Ok(self.act(ClientAction::SetHeldSlot(equipment.hotbar_slot)));
                }
            }
            Packet::ItemStackRequest(request) => {
                if !self.initialised {
                    return Ok(None);
                }
                return self.stack_requests(&request.requests);
            }
            Packet::BookEdit(edit) => {
                if !self.initialised || edit.slot > 8 {
                    return Ok(None);
                }
                let Some(book) = self.inventory.slot_item(edit.slot) else {
                    return Ok(None);
                };
                let pages = crate::books::pages_of(book);
                if let Some((pages, title)) = crate::books::apply(pages, &edit.action) {
                    return Ok(self.act(ClientAction::EditBook {
                        slot: edit.slot,
                        pages,
                        title,
                    }));
                }
            }
            Packet::ToggleCrafterSlotRequest(toggle) => {
                // The core only honours the crafter this player has open, so the position is
                // not needed.
                if self.initialised
                    && self
                        .inventory
                        .open()
                        .is_some_and(|o| o.kind == ContainerKind::Crafter)
                {
                    return Ok(self.act(ClientAction::CrafterSlotState {
                        slot: toggle.slot,
                        enabled: !toggle.disabled,
                    }));
                }
            }
            Packet::LecternUpdate(update) => {
                if self.initialised {
                    return Ok(self.act(ClientAction::LecternUpdate {
                        pos: core_pos(update.position),
                        page: i32::from(update.page),
                        take: false,
                    }));
                }
            }
            Packet::CommandBlockUpdate(update) => {
                // Bedrock modes: 0 impulse, 1 repeat, 2 chain; the core's: 0 chain, 1 repeating,
                // 2 impulse. A command block minecart has no counterpart here.
                if self.initialised
                    && let Some(block) = update.block
                {
                    return Ok(self.act(ClientAction::SetCommandBlock {
                        pos: core_pos(block.position),
                        command: update.command,
                        mode: match block.mode {
                            1 => 1,
                            2 => 0,
                            _ => 2,
                        },
                        track_output: update.track_output,
                        conditional: block.conditional,
                        automatic: !block.redstone,
                    }));
                }
            }
            Packet::StructureTemplateDataRequest(request) if self.initialised => {
                use composter_core::session::StructureRead;
                let s = request.settings;
                let operation = match request.operation {
                    3 => Some(StructureRead::Query),
                    1 if !s.ignore_blocks && !s.allow_non_ticking => Some(StructureRead::ExportArea {
                        size: [s.size.x, s.size.y, s.size.z],
                        offset: [s.offset.x, s.offset.y, s.offset.z],
                        include_entities: !s.ignore_entities,
                    }),
                    2 if !s.ignore_blocks => Some(StructureRead::ExportSaved {
                        include_entities: !s.ignore_entities,
                    }),
                    _ => None,
                };
                if let Some(operation) = operation
                    && crate::structure::valid_name(&request.name)
                    && matches!(s.palette.as_str(), "" | "default")
                    && self.structure_limit.allow(Instant::now(), 1)
                {
                    return Ok(self.act(ClientAction::ReadStructure {
                        pos: core_pos(request.position), name: request.name, operation,
                    }));
                }
                self.conn.queue(composter_bedrock_protocol::packets::StructureTemplateDataResponse {
                    name: request.name, template: None, response_type: if request.operation == 3 { 2 } else { 1 },
                })?;
            }
            Packet::StructureBlockUpdate(update) if self.initialised => {
                match crate::structure::edit(update) {
                    Some(edit) => return Ok(self.act(ClientAction::SetStructureBlock(Box::new(edit)))),
                    None => self.conn.queue(Text::raw("Unsupported structure editor settings"))?,
                }
            }
            Packet::BlockActorData(actor) => {
                if let Some((front, back)) = crate::block_entities::sign_update(&actor.data)
                    && let Some((pos, is_front)) = self.sign_editing
                    && pos.x == actor.position.x
                    && pos.y == actor.position.y
                    && pos.z == actor.position.z
                {
                    self.sign_editing = None;
                    return Ok(self.act(ClientAction::UpdateSign {
                        pos,
                        front: is_front,
                        lines: if is_front { front } else { back },
                    }));
                }
            }
            Packet::VirtualContainerClose(VirtualContainerClose::Closed { session_id, .. }) => {
                return self.virtual_closed(session_id);
            }
            // A virtual window is identified by session, never by a recycled legacy id.
            Packet::ContainerClose(_) if self.virtual_screens.active.is_some() => {}
            Packet::ContainerClose(close) => {
                // A late echo for a previous window must not erase the new window's
                // mirror (or its registered bundles). 0/255 are player UI closes.
                match self.inventory.open() {
                    Some(open) if open.window_id != close.window_id => return Ok(None),
                    None if !matches!(close.window_id, 0 | 255) => return Ok(None),
                    _ => {}
                }
                self.inventory.close_container();
                self.sync_bundles()?;
                // The client waits for the server to confirm that it closed the window.
                self.conn.queue(ContainerClose {
                    window_id: close.window_id,
                    container_type: close.container_type,
                    server_side: false,
                })?;
                if self.initialised {
                    return Ok(self.act(ClientAction::CloseContainer));
                }
            }
            Packet::SubChunkRequest(request) => self.sub_chunks(&request)?,
            Packet::ClientCacheBlobStatus(status) => {
                if let Some(response) = self.blob_cache.as_mut().and_then(|cache| cache.resolve(&status)) {
                    self.conn.queue(response)?;
                }
            }
            Packet::CommandRequest(request) => {
                // A command from another origin (a websocket client, a command block ...) gets
                // its feedback as `CommandOutput`; the player's own is shown as chat.
                self.remote_command = (request.origin.origin != "player")
                    .then(|| (request.origin.clone(), Instant::now() + REMOTE_COMMAND_WINDOW));
                return Ok(self.run_command(&request.command));
            }
            // The world settings menu changes a setting with a command; the core applies the
            // same permission rules as for a typed command (the output is shown as chat).
            Packet::SettingsCommand(request) => return Ok(self.run_command(&request.command)),
            Packet::Interact(interact) => {
                // Leaving a vehicle with the dismount button: the same as a sneak press. The
                // sneak state the client reported through its input is restored afterwards.
                if self.initialised && interact.action == interact_action::STOP_RIDING {
                    if let Some(reason) = self.act(ClientAction::SetSneaking(true)) {
                        return Ok(Some(reason));
                    }
                    return Ok(self.act(ClientAction::SetSneaking(self.last_sneaking)));
                }
                // The ordinary inventory opens locally. The core resolves the
                // player's own vehicle (never an arbitrary target from the packet).
                if self.initialised && interact.action == interact_action::OPEN_INVENTORY {
                    return Ok(self.act(ClientAction::OpenRiddenInventory));
                }
            }
            Packet::ClientCameraAimAssist(request) => {
                if self.initialised {
                    let trading = self.assist.trading();
                    self.assist.request(self.conn, request)?;
                    if !trading && self.assist.trading() {
                        self.sync_merchants()?;
                    }
                }
            }
            Packet::RequestAbility(request) => {
                if self.initialised
                    && request.ability == ability_index::FLYING
                    && let AbilityRequestValue::Bool(flying) = request.value
                {
                    return Ok(self.act(ClientAction::SetFlying(flying)));
                }
            }
            Packet::SetPlayerGameType(request) if self.initialised => {
                let action = match request.game_type {
                    default_game_type::SURVIVAL => ClientAction::RequestGameMode(GameMode::Survival),
                    default_game_type::CREATIVE => ClientAction::RequestGameMode(GameMode::Creative),
                    default_game_type::ADVENTURE => ClientAction::RequestGameMode(GameMode::Adventure),
                    default_game_type::SPECTATOR => ClientAction::RequestGameMode(GameMode::Spectator),
                    default_game_type::DEFAULT => ClientAction::RequestOwnDefaultGameMode,
                    _ => return Ok(None),
                };
                return Ok(self.act(action));
            }
            Packet::SetDefaultGameType(request) if self.initialised => {
                let mode = match request.game_type {
                    default_game_type::SURVIVAL => Some("survival"),
                    default_game_type::CREATIVE => Some("creative"),
                    default_game_type::ADVENTURE => Some("adventure"),
                    default_game_type::SPECTATOR => Some("spectator"),
                    _ => None,
                };
                if let Some(mode) = mode {
                    return Ok(self.run_command(&format!("defaultgamemode {mode}")));
                }
            }
            Packet::PacketViolationWarning(warning) => {
                tracing::warn!(
                    packet = warning.packet_id,
                    severity = warning.severity,
                    context = %warning.context,
                    "the client rejected a packet"
                );
            }
            Packet::ServerboundStonecutterSetRecipe(packet) => {
                if self.initialised
                    && let Some(action) = self.inventory.stonecutter_preview(
                        packet.container_id, packet.recipe_index,
                    )
                {
                    return Ok(self.act(action));
                }
            }
            // Read and deliberately not acted on, each for its own reason:
            // - anvil wear is decided by the server when the result is taken;
            // - the loading screen, diagnostics, UI options and cursor drag only describe the
            //   client's own UI state; the movement prediction sync is not used because the
            //   server checks movement with its own model;
            // - the equipped emote list is not needed to relay an `Emote`;
            // - permission edits and the server settings screen have no counterpart in the core
            //   (use `/op`, `/deop`); there is no per-player armor visibility;
            // - the server never sends latency pings, so there is no answer to a ping response;
            // - experience orbs are server-authoritative via `AddActor` (`minecraft:xp_orb`),
            //   so client-sent `SpawnExperienceOrb` requests are ignored.
            Packet::AnvilDamage(_)
            | Packet::ServerboundLoadingScreen(_)
            | Packet::ServerboundDiagnostics(_)
            | Packet::SetPlayerInventoryOptions(_)
            | Packet::UpdateClientOptions(_)
            | Packet::ClientMovementPredictionSync(_)
            | Packet::EmoteList(_)
            | Packet::NetworkStackLatency(_)
            | Packet::ServerboundCursorItemDrag(_)
            | Packet::PlayerToggleArmorVisibilityRequest(_)
            | Packet::RequestPermissions(_)
            | Packet::SpawnExperienceOrb(_) => {}
            // The server settings tab: the server has nothing to set, the form tells what it is.
            Packet::ServerSettingsRequest(_) => {
                let id = self.next_dialog_form;
                self.next_dialog_form = self
                    .next_dialog_form
                    .checked_add(1)
                    .unwrap_or(crate::dialogs::FORM_ID_BASE);
                let form = format!(
                    r#"{{"type":"custom_form","title":"Server","content":[{{"type":"label","text":"Composter for Minecraft {}"}}]}}"#,
                    self.conn.version().game_version()
                );
                self.conn.queue(composter_bedrock_protocol::packets::ServerSettingsResponse {
                    form_id: id,
                    form_data: form,
                })?;
            }
            // The client asks for the command state (`SimpleEvent`): commands are always enabled.
            Packet::SimpleEvent(event)
                if event.event == composter_bedrock_protocol::packets::simple_event::ENABLE_COMMANDS =>
            {
                self.conn.queue(composter_bedrock_protocol::packets::SetCommandsEnabled {
                    enabled: true,
                })?;
            }
            // Cache status, resource pack answers and everything else we do not model.
            _ => {}
        }
        Ok(None)
    }

    /// A command line from `CommandRequest` or `SettingsCommand`.
    fn run_command(&mut self, command: &str) -> Option<String> {
        if !self.initialised {
            return None;
        }
        let line = command.strip_prefix('/').unwrap_or(command).trim();
        if line.is_empty() || !is_allowed_chat(line) {
            return None;
        }
        self.act(ClientAction::Command(line.to_string()))
    }

    /// Break actions, from `PlayerAuthInput` or a `PlayerAction` packet.
    ///
    /// Creative: the client sends `CREATIVE_PLAYER_DESTROY_BLOCK` for the block it breaks (a
    /// `START_BREAK` may precede it and is ignored so the block is not broken twice).
    /// Held input may change targets via CONTINUE_DESTROY_BLOCK, which starts a new
    /// server-side dig only on target change. Core still checks progress, reach and permissions.
    fn block_action(&mut self, action: i32, pos: BlockPos, face: i32) -> Option<String> {
        let block = mining_action(&mut self.dig_target, self.creative, action, pos, face);
        tracing::debug!(target: "composter_bedrock::mining", action, ?pos, face,
            creative = self.creative, forwarded = block.is_some(), "block input");
        block.and_then(|cmd| self.act(cmd))
    }

    /// "Use the held item": clicks on a block or in the air.
    fn use_item(&mut self, data: &UseItemTransactionData) -> Option<String> {
        let hand = match data.hand {
            0 => Hand::Main,
            1 => Hand::Off,
            _ => return None,
        };
        match data.action_type {
            use_item_action::CLICK_BLOCK => {
                let face = face_from_bedrock(i32::from(data.block_face))?;
                let clamp = |v: f32| {
                    if v.is_finite() {
                        v.clamp(0.0, 1.0)
                    } else {
                        0.5
                    }
                };
                let cursor = [
                    clamp(data.clicked_position.x),
                    clamp(data.clicked_position.y),
                    clamp(data.clicked_position.z),
                ];
                self.act(ClientAction::UseItemOn {
                    hand,
                    pos: core_pos(data.block_position),
                    face,
                    cursor,
                })
            }
            use_item_action::CLICK_AIR => self.act(ClientAction::UseItem { hand }),
            _ => None,
        }
    }

    /// Answers item stack requests and forwards the core actions they produced.
    fn stack_requests(
        &mut self,
        requests: &[ItemStackRequestEntry],
    ) -> Result<Option<String>, ConnError> {
        if requests.is_empty() {
            return Ok(None);
        }
        if requests.len() > MAX_STACK_REQUESTS.saturating_sub(self.stack_requests.len())
            || !self.request_limit.allow(Instant::now(), requests.len())
        {
            return Ok(Some(TOO_MANY_REQUESTS.to_string()));
        }
        self.stack_requests.extend(requests.iter().cloned());
        self.pump_stack_requests()
    }

    fn pump_stack_requests(&mut self) -> Result<Option<String>, ConnError> {
        let mut responses = Vec::new();
        let mut resend = Vec::new();
        while let Some(request) = self.stack_requests.pop_front() {
            let outcome = if let Some(bundle) = self.inventory.prepare_bundle(&request) {
                match bundle {
                    Ok((action, response)) => {
                        if let Some(reason) = self.act(action)
                            .or_else(|| self.act(ClientAction::Sync(INVENTORY_SYNC)))
                        {
                            return Ok(Some(reason));
                        }
                        self.pending_stack_sync = true;
                        self.pending_bundle = Some(response);
                        break;
                    }
                    Err(outcome) => outcome,
                }
            } else if let Some(station) = self.inventory.prepare_station(&request) {
                match station {
                    Ok((actions, response)) => {
                        for action in actions {
                            if let Some(reason) = self.act(action) {
                                return Ok(Some(reason));
                            }
                        }
                        if let Some(reason) = self.act(ClientAction::Sync(INVENTORY_SYNC)) {
                            return Ok(Some(reason));
                        }
                        self.pending_stack_sync = true;
                        self.pending_station = Some(response);
                        break;
                    }
                    Err(outcome) => outcome,
                }
            } else if let Some(recipe) = self.inventory.prepare_craft(&request) {
                match recipe {
                    Ok((action, response)) => {
                        if let Some(reason) = self.act(action) {
                            return Ok(Some(reason));
                        }
                        self.pending_craft = Some(response);
                        // Later requests may address this craft's result by its request id.
                        break;
                    }
                    Err(outcome) => outcome,
                }
            } else {
                self.inventory.process(&request)
            };
            if outcome.response.status != composter_bedrock_protocol::packets::stack_status::OK {
                self.refused_requests += 1;
                if self.refused_requests > MAX_REFUSED_REQUESTS {
                    return Ok(Some(BAD_REQUESTS.to_string()));
                }
            }
            let needs_sync = !outcome.actions.is_empty();
            for action in outcome.actions {
                if let Some(reason) = self.act(action) {
                    return Ok(Some(reason));
                }
            }
            responses.push(outcome.response);
            resend.extend(outcome.resend);
            if needs_sync {
                if let Some(reason) = self.act(ClientAction::Sync(INVENTORY_SYNC)) {
                    return Ok(Some(reason));
                }
                self.pending_stack_sync = true;
                break;
            }
        }
        self.send_stack_responses(responses, resend)?;
        Ok(None)
    }

    fn finish_craft(
        &mut self,
        request_id: i32,
        accepted: bool,
    ) -> Result<Option<String>, ConnError> {
        let craft = self
            .pending_craft
            .take()
            .filter(|craft| craft.request_id == request_id)
            .ok_or_else(|| {
                ConnError::Protocol("unexpected crafting acknowledgement".to_string())
            })?;
        let outcome = self.inventory.complete_craft(craft, accepted);
        if !accepted {
            self.refused_requests += 1;
            if self.refused_requests > MAX_REFUSED_REQUESTS {
                return Ok(Some(BAD_REQUESTS.to_string()));
            }
        }
        let mut resend = outcome.resend;
        resend.extend(std::mem::take(&mut self.deferred_slots));
        self.send_stack_responses(vec![outcome.response], resend)?;
        self.pump_stack_requests()
    }

    fn send_stack_responses(
        &mut self,
        responses: Vec<composter_bedrock_protocol::packets::StackResponse>,
        mut resend: Vec<Place>,
    ) -> Result<(), ConnError> {
        if responses.is_empty() {
            return Ok(());
        }
        self.conn.queue(ItemStackResponse { responses })?;
        // Accepted predictions can create stacks without a changed core slot.
        resend.extend(self.sync_bundles()?);
        // After a refusal the client must see the real content again, after it saw the refusal.
        resend.sort();
        resend.dedup();
        for place in resend {
            self.resend(place)?;
        }
        Ok(())
    }

    fn finish_stack_sync(&mut self) -> Result<Option<String>, ConnError> {
        self.pending_stack_sync = false;
        if self.pending_station.is_some() || self.pending_bundle.is_some() {
            // The answer is built from what changed, so the updates go in silently.
            let mut changed = Vec::new();
            for (slot, item) in std::mem::take(&mut self.stack_slot_updates) {
                if let Some(place) = self.inventory.set_from_core(slot, item) {
                    changed.push(place);
                }
            }
            let outcome = if let Some(bundle) = self.pending_bundle.take() {
                self.deferred_slots.extend(changed);
                self.inventory.complete_bundle(bundle)
            } else {
                let station = self.pending_station.take()
                    .ok_or_else(|| ConnError::Protocol("missing station sync".into()))?;
                self.inventory.complete_station(station)
            };
            if outcome.response.status != composter_bedrock_protocol::packets::stack_status::OK {
                self.refused_requests += 1;
                if self.refused_requests > MAX_REFUSED_REQUESTS {
                    return Ok(Some(BAD_REQUESTS.to_string()));
                }
            }
            let mut resend = outcome.resend;
            resend.extend(std::mem::take(&mut self.deferred_slots));
            self.send_stack_responses(vec![outcome.response], resend)?;
            return self.pump_stack_requests();
        }
        self.flush_stack_slots()?;
        self.pump_stack_requests()
    }

    fn flush_stack_slots(&mut self) -> Result<(), ConnError> {
        // The core can emit intermediate results for a multi-action request. Apply only the
        // last update per slot so a successful request keeps the stack ids in its response.
        for (slot, item) in std::mem::take(&mut self.stack_slot_updates) {
            if let Some(place) = self.inventory.set_from_core(slot, item) {
                self.resend(place)?;
            }
        }
        Ok(())
    }

    /// Tells the client what is really in every slot of its inventory and the cursor.
    fn resend_inventory(&mut self) -> Result<(), ConnError> {
        if !self.resync_limit.allow(Instant::now(), 1) {
            return Ok(());
        }
        for slot in 0..INVENTORY_SLOTS {
            self.resend(Place::Slot(slot))?;
        }
        self.resend(Place::Cursor)
    }

    /// Register child inventories before the item that refers to them. Only
    /// previously published names are eligible for removal on this connection.
    fn sync_bundles(&mut self) -> Result<Vec<Place>, ConnError> {
        let changes = self.inventory.bundle_changes();
        for content in changes.content {
            self.conn.queue(content)?;
        }
        for names in changes.removed.chunks(MAX_REMOVED_CONTAINERS) {
            self.conn.queue(ContainerRegistryCleanup {
                removed_containers: names.to_vec(),
            })?;
        }
        Ok(changes.resend)
    }

    /// Tells the client what is really in `place`.
    fn resend(&mut self, place: Place) -> Result<(), ConnError> {
        self.sync_bundles()?;
        let Some((window_id, slot, container, item)) = self.inventory.resend(place) else {
            return Ok(());
        };
        self.conn.queue(InventorySlot {
            window_id,
            slot,
            container,
            storage_item: None,
            item,
        })
    }

    /// The empty inventory and the (empty) command list the client needs for its UI.
    fn send_initial_inventory(&mut self) -> Result<(), ConnError> {
        self.conn.queue(InventoryContent {
            window_id: window_id::INVENTORY,
            content: vec![ItemInstance::AIR; usize::from(MAIN_INVENTORY_SLOTS)],
            container: FullContainerName::default(),
            storage_item: ItemInstance::AIR,
        })?;
        self.conn.queue(AvailableCommands::default())
    }

    /// The block, item and inventory parts of a `PlayerAuthInput`.
    fn input_actions(&mut self, input: &PlayerAuthInput) -> Result<Option<String>, ConnError> {
        if !self.initialised {
            return Ok(None);
        }
        if let Some(actions) = &input.block_actions
            && let Some(reason) = self.block_actions(actions)
        {
            return Ok(Some(reason));
        }
        if let Some(data) = &input.item_interaction
            && let Some(reason) = self.use_item(data)
        {
            return Ok(Some(reason));
        }
        if let Some(request) = &input.item_stack_request {
            return self.stack_requests(std::slice::from_ref(request));
        }
        Ok(None)
    }

    /// 2259 offhand key: swaps the held item with the offhand, as the Java `F` key does.
    fn swap_offhand(&mut self) -> Option<String> {
        let now = Instant::now();
        if self
            .last_swap
            .is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(100))
        {
            return None;
        }
        self.last_swap = Some(now);
        self.act(ClientAction::SwapItems {
            a: Slot::Inventory(self.held_slot),
            b: Slot::Inventory(OFFHAND_SLOT),
        })
    }

    fn block_actions(&mut self, actions: &[PlayerBlockAction]) -> Option<String> {
        for a in actions {
            if let Some(reason) = self.block_action(a.action, a.position, a.face) {
                return Some(reason);
            }
        }
        None
    }

    fn chat(&self, message: String) -> Option<String> {
        if message.is_empty() || message.len() > MAX_CHAT_BYTES {
            return None;
        }
        if !is_allowed_chat(&message) {
            return Some("Illegal characters in chat".to_string());
        }
        self.act(ClientAction::Chat(message))
    }

    fn on_input(&mut self, input: &PlayerAuthInput) -> Option<String> {
        let flags = &input.input_flags;
        if !self.initialised {
            return None;
        }
        if !self.predictions.observe(input.tick) {
            return None;
        }
        self.last_input_tick = input.tick;
        if flags.contains(input_flag::START_FLYING)
            && let Some(reason) = self.act(ClientAction::SetFlying(true))
        {
            return Some(reason);
        }
        if flags.contains(input_flag::STOP_FLYING)
            && let Some(reason) = self.act(ClientAction::SetFlying(false))
        {
            return Some(reason);
        }
        if flags.contains(input_flag::MISSED_SWING)
            && let Some(reason) = self.act(ClientAction::SwingArm)
        {
            return Some(reason);
        }
        let sneaking = if flags.contains(input_flag::START_SNEAKING) {
            true
        } else if flags.contains(input_flag::STOP_SNEAKING) {
            false
        } else {
            flags.contains(input_flag::SNEAKING)
        };
        if sneaking != self.last_sneaking {
            self.last_sneaking = sneaking;
            if let Some(reason) = self.act(ClientAction::SetSneaking(sneaking)) {
                return Some(reason);
            }
        }
        let sprinting = if flags.contains(input_flag::START_SPRINTING) {
            true
        } else if flags.contains(input_flag::STOP_SPRINTING) {
            false
        } else {
            flags.contains(input_flag::SPRINTING)
        };
        if sprinting != self.last_sprinting {
            self.last_sprinting = sprinting;
            if let Some(reason) = self.act(ClientAction::SetSprinting(sprinting)) {
                return Some(reason);
            }
        }
        if flags.contains(input_flag::START_GLIDING) {
            if let Some(reason) = self.act(ClientAction::SetGliding(true)) {
                return Some(reason);
            }
        } else if flags.contains(input_flag::STOP_GLIDING)
            && let Some(reason) = self.act(ClientAction::SetGliding(false))
        {
            return Some(reason);
        }
        if flags.contains(input_flag::SWAP_OFFHAND)
            && self.conn.version().at_least(ProtocolVersion::V2259)
            && let Some(reason) = self.swap_offhand()
        {
            return Some(reason);
        }
        let up_left = flags.contains(input_flag::UP_LEFT);
        let up_right = flags.contains(input_flag::UP_RIGHT);
        let down_left = flags.contains(input_flag::DOWN_LEFT);
        let down_right = flags.contains(input_flag::DOWN_RIGHT);
        let keys = composter_core::session::RiderInput {
            forward: flags.contains(input_flag::UP) || up_left || up_right,
            back: flags.contains(input_flag::DOWN) || down_left || down_right,
            left: flags.contains(input_flag::LEFT) || up_left || down_left,
            right: flags.contains(input_flag::RIGHT) || up_right || down_right,
            jump: flags.contains(input_flag::JUMPING),
        };
        if keys != self.last_rider_keys {
            self.last_rider_keys = keys;
            if let Some(reason) = self.act(ClientAction::RiderInput(keys)) {
                return Some(reason);
            }
        }
        let paddles = (
            flags.contains(input_flag::PADDLING_LEFT),
            flags.contains(input_flag::PADDLING_RIGHT),
        );
        if paddles != self.last_paddles {
            self.last_paddles = paddles;
            if let Some(reason) = self.act(ClientAction::PaddleBoat {
                left: paddles.0,
                right: paddles.1,
            }) {
                return Some(reason);
            }
        }
        // Swim transitions follow accepted sprinting, water and riding state in
        // the core, not a client hint (which may be out of date or cancelled).
        let p = input.position;
        let finite = [p.x, p.y, p.z, input.pitch, input.yaw]
            .iter()
            .all(|v| v.is_finite());
        if !finite {
            // Clients send NaN right after a teleport; keep the tracked values (dragonfly does too).
            return None;
        }
        let feet = from_bedrock_position(p);
        if !self.movement_accepted(flags.contains(input_flag::HANDLED_TELEPORT), feet) {
            return None;
        }
        let rotation_changed = (input.pitch, input.yaw) != self.last_rotation;
        let position_changed = p != self.last_position;
        // The client reports a collision along Y (`VERTICAL_COLLISION`, Cloudburst
        // `PlayerAuthInputData`); it also fires when the head hits a ceiling, so only a
        // collision while not moving up counts as standing on something.
        let on_ground = flags.contains(input_flag::VERTICAL_COLLISION) && input.delta.y <= 1e-3;
        if !position_changed && !rotation_changed && on_ground == self.last_on_ground {
            return None;
        }
        self.last_position = p;
        self.last_rotation = (input.pitch, input.yaw);
        self.last_on_ground = on_ground;
        let rotation = rotation_changed.then(|| from_bedrock_rotation(input.pitch, input.yaw));
        if position_changed && input.tick != 0 {
            self.predictions.record(input.tick);
            self.act(ClientAction::PredictedMove {
                tick: input.tick,
                position: feet,
                rotation,
                on_ground,
            })
        } else {
            self.act(ClientAction::Move {
                position: position_changed.then_some(feet),
                rotation,
                on_ground,
            })
        }
    }

    /// False while a server teleport is unacknowledged and `feet` is stale client movement.
    fn movement_accepted(&mut self, handled: bool, feet: Position) -> bool {
        let Some(teleport) = &self.teleport else {
            return true;
        };
        let (dx, dy, dz) = (
            feet.x - teleport.target.x,
            feet.y - teleport.target.y,
            feet.z - teleport.target.z,
        );
        let near = dx * dx + dy * dy + dz * dz <= TELEPORT_TOLERANCE * TELEPORT_TOLERANCE;
        if handled || near || Instant::now() >= teleport.deadline {
            self.teleport = None;
            return true;
        }
        false
    }

    fn on_update(&mut self, update: ViewUpdate) -> Result<(), ConnError> {
        // Block changes are held back to batch them; anything else goes after them.
        if !matches!(update, ViewUpdate::BlockChange { .. }) {
            self.flush_blocks()?;
        }
        // Bedrock has no entity-bound sound: it plays where the entity was.
        let update = match update {
            ViewUpdate::SoundEntity { sound, position, volume, pitch, source, seed, .. } => {
                ViewUpdate::Sound { sound, position, volume, pitch, source, seed }
            }
            other => other,
        };
        match update {
            ViewUpdate::Teleport { position, rotation } => self.teleport(position, rotation)?,
            ViewUpdate::RejectedWalk { tick, position, rotation, on_ground } => {
                use composter_bedrock_protocol::packets::CorrectPlayerMovePrediction;
                match self.predictions.correction(tick) {
                    prediction::Correction::Replay { latest } => {
                        let eye = to_bedrock_position(position);
                        let (pitch, yaw, _) = to_bedrock_rotation(rotation);
                        self.conn.queue(CorrectPlayerMovePrediction {
                            prediction_type: 0,
                            position: eye,
                            delta: Vec3::default(),
                            rotation: composter_bedrock_protocol::codec::Vec2 { x: pitch, y: yaw },
                            vehicle_angular_velocity: None,
                            on_ground,
                            tick,
                        })?;
                        // Do not overwrite a later prediction in flight. That
                        // input has its own authoritative decision from the core.
                        if latest {
                            self.last_position = eye;
                            self.last_on_ground = on_ground;
                        }
                    }
                    prediction::Correction::Reset => self.teleport(position, rotation)?,
                    prediction::Correction::Stale => {}
                }
            }
            ViewUpdate::Velocity(velocity) => {
                self.conn.queue(SetActorMotion {
                    entity_runtime_id: self.runtime_id,
                    velocity: to_bedrock_velocity(velocity),
                    tick: 0,
                })?;
            }
            ViewUpdate::CenterChunk(pos) => {
                self.center = pos;
                self.publish()?;
            }
            ViewUpdate::ChunkLoad(chunk) => {
                self.chunks
                    .load(chunk)
                    .map_err(|_| ConnError::Protocol("too many queued chunks".into()))?;
            }
            ViewUpdate::PistonChunkUpdate(chunk) => {
                self.chunks.refresh_retained(&chunk);
                if !self.chunks.refresh_pending(&chunk) && self.chunks.sent(chunk.pos) {
                    for packet in self
                        .pistons
                        .snapshot(&chunk, false, |p| self.chunks.sent(p))
                    {
                        self.conn.queue(packet)?;
                    }
                }
            }
            ViewUpdate::ChunkUnload(pos) => {
                self.volumes.unload(self.conn, pos)?;
                self.chunks.unload(pos);
                for packet in self.pistons.unload(pos) {
                    self.conn.queue(packet)?;
                }
            }
            ViewUpdate::ViewDistance(radius) => {
                self.view_distance = radius;
                self.max_view_distance = self.max_view_distance.max(radius);
                self.conn.queue(ChunkRadiusUpdated {
                    radius: i32::from(radius),
                })?;
                self.publish()?;
            }
            ViewUpdate::SystemMessage(text) => {
                // An empty message is not encodable and would show nothing anyway.
                if !text.is_empty() {
                    match self.remote_command.clone() {
                        Some((origin, until)) if Instant::now() < until => {
                            self.conn.queue(composter_bedrock_protocol::packets::CommandOutput {
                                origin,
                                output_type: 3,
                                success_count: 1,
                                messages: vec![composter_bedrock_protocol::packets::CommandOutputMessage {
                                    internal: true,
                                    message_id: text,
                                    parameters: Vec::new(),
                                    raw_message: None,
                                }],
                                data_set: None,
                            })?;
                        }
                        _ => self.conn.queue(Text::raw(text))?,
                    }
                }
            }
            ViewUpdate::ActionBar(text) => {
                if !text.is_empty() {
                    self.conn.queue(Text {
                        text_type: text_type::TIP,
                        message: text,
                        ..Text::default()
                    })?;
                }
            }
            ViewUpdate::Title {
                title,
                subtitle,
                fade_in,
                stay,
                fade_out,
            } => {
                let (fi, st, fo) = (fade_in as i32, stay as i32, fade_out as i32);
                self.conn.queue(SetTitle {
                    action_type: title_action::SET_DURATIONS,
                    fade_in: fi,
                    stay: st,
                    fade_out: fo,
                    ..SetTitle::default()
                })?;
                if !subtitle.is_empty() {
                    self.conn.queue(SetTitle {
                        action_type: title_action::SET_SUBTITLE,
                        text: subtitle,
                        fade_in: fi,
                        stay: st,
                        fade_out: fo,
                        ..SetTitle::default()
                    })?;
                }
                self.conn.queue(SetTitle {
                    action_type: title_action::SET_TITLE,
                    text: title,
                    fade_in: fi,
                    stay: st,
                    fade_out: fo,
                    ..SetTitle::default()
                })?;
            }
            ViewUpdate::TitleClear { reset } => {
                self.conn.queue(SetTitle {
                    action_type: if reset {
                        title_action::RESET
                    } else {
                        title_action::CLEAR
                    },
                    ..SetTitle::default()
                })?;
            }
            ViewUpdate::Scoreboard(board) => {
                self.apply_scoreboard(&board)?;
                self.update_soft_enums(&board)?;
            }
            ViewUpdate::BedrockFeedback(effect) => {
                use composter_bedrock_protocol::packets::{AnimateEntity, CameraShake, PlayerFog, SetHud, camera_shake};
                use composter_core::session::BedrockFeedback;
                match effect {
                    BedrockFeedback::StonecutterOpened(id) => {
                        self.stonecutter_open = Some(id);
                    }
                    BedrockFeedback::DefaultGameMode(mode) => {
                        self.conn.queue(composter_bedrock_protocol::packets::SetDefaultGameType {
                            game_type: bedrock_mode(mode),
                        })?;
                    }
                    BedrockFeedback::Hud { elements, reset } => {
                        self.conn.queue(SetHud { elements, visible: reset })?;
                    }
                    BedrockFeedback::InputLocks(locks) => {
                        self.conn.queue(composter_bedrock_protocol::packets::UpdateClientInputLocks { locks })?;
                    }
                    BedrockFeedback::Fog(stack) => self.conn.queue(PlayerFog { stack })?,
                    BedrockFeedback::AimAssist { x, y, distance, by_distance, trading } => {
                        use composter_bedrock_protocol::packets::{AimAssistMode, CameraPresetAssist};
                        let previous = self.assist.trading();
                        self.assist.grant(self.conn, CameraPresetAssist {
                            preset_id: trading.then(|| composter_core::session::TRADING_ASSIST.to_owned()),
                            mode: if by_distance { AimAssistMode::Distance } else { AimAssistMode::Angle },
                            view_angle: composter_bedrock_protocol::codec::Vec2 { x, y },
                            distance,
                        })?;
                        if !previous && self.assist.trading() {
                            self.sync_merchants()?;
                        }
                    }
                    BedrockFeedback::ClearAimAssist => self.assist.revoke(self.conn)?,
                    BedrockFeedback::AssistCamera(true) => self.assist.select(self.conn)?,
                    BedrockFeedback::AssistCamera(false) => self.assist.release(self.conn)?,
                    BedrockFeedback::Shake { intensity, seconds, rotational, stop } => {
                        self.conn.queue(CameraShake {
                            intensity, seconds,
                            shake_type: if rotational { camera_shake::ROTATIONAL } else { camera_shake::POSITIONAL },
                            action: if stop { camera_shake::STOP } else { camera_shake::ADD },
                        })?;
                    }
                    BedrockFeedback::Animation { entities, animation, next_state, blend_out_time, stop_expression, controller } => {
                        let runtime_ids: Vec<_> = entities.into_iter()
                            .filter(|id| *id as u64 == self.runtime_id || self.entities.contains_key(id))
                            .map(|id| id as u64).collect();
                        if !runtime_ids.is_empty() {
                            self.conn.queue(AnimateEntity {
                                animation, next_state, blend_out_time, stop_expression,
                                stop_expression_version: 0, controller, runtime_ids,
                            })?;
                        }
                    }
                }
            }
            // `/spectate`: a camera preset (a free camera) and the camera attached to the entity;
            // without a target the camera is released again.
            ViewUpdate::Camera(target) => {
                self.assist.replaced(self.conn)?;
                use composter_bedrock_protocol::packets::{CameraInstruction, CameraPreset, CameraPresets};
                match target {
                    Some(entity) => {
                        // The camera starts at the eyes of the target (when it is in view), looking
                        // where the target looks, so that it does not swing in from the player.
                        let eyes = self.entities.get(&entity).map(|shown| {
                            to_bedrock_feet(shown.last_position)
                        });
                        self.conn.queue(CameraPresets {
                            presets: vec![CameraPreset {
                                name: "mcs:spectate".into(),
                                aim_assist: None,
                                parent: "minecraft:free".into(),
                            }],
                        })?;
                        self.conn.queue(CameraInstruction {
                            set_preset: Some(0),
                            position: eyes.map(|feet| Vec3::new(feet.x, feet.y + 1.62, feet.z)),
                            attach_to_entity: Some(i64::from(entity)),
                            ..CameraInstruction::default()
                        })?;
                    }
                    None => self.conn.queue(CameraInstruction {
                        clear: true,
                        detach_from_entity: true,
                        ..CameraInstruction::default()
                    })?,
                }
            }
            ViewUpdate::ShowDialog { registered, inline } => {
                let dialog = match (registered, inline) {
                    (_, Some(inline)) => Some(inline),
                    (Some(index), None) => usize::try_from(index)
                        .ok()
                        .and_then(crate::dialogs::registered),
                    (None, None) => None,
                };
                if let Some(dialog) = dialog {
                    self.show_dialog(&dialog)?;
                }
            }
            ViewUpdate::ClearDialog => {
                self.dialogs.clear();
                self.conn
                    .queue(composter_bedrock_protocol::packets::ClientboundCloseForm)?;
            }
            ViewUpdate::Transfer { host, port } => {
                self.conn.queue(composter_bedrock_protocol::packets::Transfer {
                    address: host,
                    port,
                    reload_world: false,
                })?;
            }
            ViewUpdate::BlockBreakProgress {
                breaker,
                pos,
                stage,
            } => {
                for packet in crack_events(&mut self.cracks, breaker, pos, stage, Instant::now()) {
                    self.conn.queue(packet)?;
                }
            }
            ViewUpdate::StopSound { sound, .. } => {
                // Bedrock has no sound categories: an empty name stops every sound, a Java
                // name stops the Bedrock sound it maps to (a name without a mapping never played).
                match sound.as_deref().filter(|s| !s.is_empty()) {
                    None => self.conn.queue(StopSound {
                        sound_name: String::new(),
                        stop_all: true,
                        stop_music_legacy: false,
                    })?,
                    Some(java) => {
                        if let Some(name) = bedrock_sound_name(java) {
                            self.conn.queue(StopSound {
                                sound_name: name,
                                stop_all: false,
                                stop_music_legacy: false,
                            })?;
                        }
                    }
                }
            }
            ViewUpdate::Sound {
                sound,
                position,
                volume,
                pitch,
                ..
            } => {
                if matches!(sound.as_str(), "minecraft:entity.player.attack.weak" | "minecraft:entity.player.attack.sweep" | "minecraft:entity.player.attack.knockback") {
                    self.conn.queue(LevelSoundEvent {
                        sound: "attack".into(), position: to_bedrock_feet(position),
                        extra_data: -1, entity_type: "minecraft:player".into(),
                        baby: false, global: false, entity_unique_id: 0, fire_at_position: None,
                    })?;
                } else if let Some(bedrock_name) = map_sound_name(&sound) {
                    self.conn.queue(PlaySound {
                        sound_name: bedrock_name.to_owned(),
                        position: to_bedrock_feet(position),
                        volume,
                        pitch: pitch + crate::sound_map::pitch_adjust(&sound),
                        ..PlaySound::default()
                    })?;
                } else if let Some(level) = crate::sound_map::level_sound(&sound) {
                    // A sound only a `LevelSoundEvent` plays (a block placed, an imitation ...).
                    let extra_data = if level.block.is_empty() {
                        -1
                    } else {
                        composter_bedrock_protocol::blocks::network_block_hash_simple(level.block) as i32
                    };
                    self.conn.queue(LevelSoundEvent {
                        sound: level.event.into(),
                        position: to_bedrock_feet(position),
                        extra_data,
                        entity_type: level.entity.into(),
                        baby: false,
                        global: false,
                        entity_unique_id: 0,
                        fire_at_position: None,
                    })?;
                }
            }
            ViewUpdate::PlayerListAdd(entries) => self.list_add(&entries)?,
            ViewUpdate::BedrockSkin {
                uuid,
                native,
                pixels,
            } => {
                if let Some(listed) = self.players.get(&uuid) {
                    // Modern retail clients apply appearance from the list entry, including
                    // updates for players already listed. Keep the same identity and name.
                    self.send_list_skin(uuid, listed.unique_id, &listed.name.clone(),
                        Some(&native), pixels.as_deref())?;
                }
            }
            ViewUpdate::PlayerListRemove(uuids) => {
                for uuid in &uuids {
                    self.players.remove(uuid);
                    self.skin_refresh.remove(uuid);
                }
                self.conn.queue(PlayerList::remove(uuids))?;
            }
            ViewUpdate::PlayerListUpdate {
                uuid,
                game_mode,
                display_name,
            } => {
                if let Some(listed) = self.players.get_mut(&uuid) {
                    // #151 is broadcast to all clients with the cached player.
                    // The subject already gets the authoritative GameMode update.
                    if listed.game_mode != game_mode && listed.unique_id != self.runtime_id as i64 {
                        self.conn.queue(UpdatePlayerGameType {
                            game_type: bedrock_mode(game_mode),
                            player_unique_id: listed.unique_id,
                            tick: 0,
                        })?;
                    }
                    listed.game_mode = game_mode;
                    if let Some(name) = display_name {
                        listed.name = name;
                    }
                }
            }
            ViewUpdate::Commands(commands) => {
                self.conn.queue(crate::commands::available(commands))?;
                // The soft enums start empty: tell the client the current names again.
                for (name, values) in self.board.soft_enums.clone() {
                    self.send_soft_enum(name, values)?;
                }
            }
            ViewUpdate::SpawnPosition { dimension, pos, .. } => {
                self.world_spawn(dimension, (pos.x, pos.y, pos.z))?;
            }
            ViewUpdate::GameRule { rule, value } => {
                // The clock rule is announced with the time updates.
                if rule != composter_world::gamerules::Rule::AdvanceTime
                    && let Some(rule) = crate::rules::bedrock_rule(rule, value)
                {
                    self.conn
                        .queue(composter_bedrock_protocol::packets::GameRulesChanged {
                            rules: vec![rule],
                        })?;
                }
            }
            ViewUpdate::Difficulty(level) => {
                self.conn.queue(SetDifficulty {
                    difficulty: level as u32,
                })?;
            }
            ViewUpdate::Time {
                time_of_day, clock, ..
            } => {
                let advance = !clock.paused && clock.rate == 1.0;
                if advance != self.daylight_cycle {
                    self.conn
                        .queue(composter_bedrock_protocol::packets::GameRulesChanged {
                            rules: vec![composter_bedrock_protocol::packets::GameRule::bool(
                                "dodaylightcycle",
                                advance,
                            )],
                        })?;
                    self.daylight_cycle = advance;
                }
                let day_time = (time_of_day % 24000) as i32;
                self.conn.queue(SetTime { time: day_time })?;
                self.sync_clocks(day_time, !advance)?;
            }
            ViewUpdate::Weather {
                rain_level,
                thunder_level,
                ..
            } => {
                let (was_rain, was_thunder) = self.weather;
                self.weather = (rain_level, thunder_level);
                for (now, was, start, stop) in [
                    (
                        rain_level,
                        was_rain,
                        level_event::START_RAINING,
                        level_event::STOP_RAINING,
                    ),
                    (
                        thunder_level,
                        was_thunder,
                        level_event::START_THUNDERSTORM,
                        level_event::STOP_THUNDERSTORM,
                    ),
                ] {
                    if now == was {
                        continue;
                    }
                    // The intensity is the level scaled to 0..=65535.
                    let (event_type, data) = if now > 0.0 {
                        (start, (now * 65535.0) as i32)
                    } else {
                        (stop, 0)
                    };
                    self.conn.queue(LevelEvent {
                        event_type,
                        position: Vec3::new(0.0, 0.0, 0.0),
                        data,
                    })?;
                }
            }
            ViewUpdate::EntitySpawn(spawn) => self.entity_spawn(&spawn)?,
            ViewUpdate::SetPassengers {
                vehicle,
                passengers,
            } => {
                let old = self.ride_links.remove(&vehicle).unwrap_or_default();
                if old.first() != passengers.first()
                    && passengers.first().is_some_and(|id| *id as u64 == self.runtime_id)
                {
                    // Re-submit held controls after mounting/changing seats;
                    // the core rejects input received before acquiring the seat.
                    self.last_rider_keys = Default::default();
                    self.last_paddles = (false, false);
                }
                let link = |rider: i32, link_type: u8| SetActorLink {
                    ridden_entity_unique_id: i64::from(vehicle),
                    rider_entity_unique_id: i64::from(rider),
                    link_type,
                    immediate: true,
                    rider_initiated: false,
                    vehicle_angular_velocity: 0.0,
                };
                let role_changed = |r: &i32| (old.first() == Some(r)) != (passengers.first() == Some(r));
                for gone in old.iter().filter(|r| !passengers.contains(r) || role_changed(r)) {
                    self.conn.queue(link(*gone, actor_link_type::REMOVE))?;
                }
                for (index, rider) in passengers.iter().enumerate() {
                    if !old.contains(rider) || role_changed(rider) {
                        let kind = if index == 0 {
                            actor_link_type::RIDER
                        } else {
                            actor_link_type::PASSENGER
                        };
                        self.conn.queue(link(*rider, kind))?;
                    }
                }
                if !passengers.is_empty() {
                    self.ride_links.insert(vehicle, passengers);
                }
            }
            ViewUpdate::BoatPaddles { .. } => {} // Java's synced-data fields only.
            ViewUpdate::VehicleCorrection { .. } | ViewUpdate::Leash { .. } => {}
            ViewUpdate::EntityDespawn(ids) => {
                self.player_entities.retain(|_, entity| !ids.contains(entity));
                for id in ids {
                    if self.falling_blocks.remove(&id)
                        && let Some(shown) = self.entities.get(&id)
                    {
                        let at = shown.last_position;
                        self.landed_blocks.push((
                            BlockPos {
                                x: at.x.floor() as i32,
                                y: (at.y + 0.01).floor() as i32,
                                z: at.z.floor() as i32,
                            },
                            id,
                            Instant::now(),
                        ));
                    }
                    self.ride_links.remove(&id);
                    self.entity_flags.remove(&id);
                    self.clear_shoulders(id)?;
                    if let Some(frame) = self.frames.remove(&id) {
                        self.entities.remove(&id);
                        if self.chunks.sent(frame_chunk(frame.pos)) {
                            self.conn.queue(crate::decor::frame_clear(frame.pos))?;
                        }
                    } else if let Some(shown) = self.entities.remove(&id) {
                        if let ShownKind::Mob { display, .. } = shown.kind {
                            self.assist.retire(id);
                            display.retire(id, self.conn)?;
                        }
                        self.conn.queue(RemoveActor {
                            entity_unique_id: i64::from(id),
                        })?;
                    }
                }
            }
            ViewUpdate::HangingUpdate { entity_id, hanging } => {
                use composter_core::session::HangingAppearance;
                if let HangingAppearance::ArmorStand(stand) = &hanging.kind
                    && self.entities.contains_key(&entity_id)
                {
                    self.conn.queue(SetActorData {
                        entity_runtime_id: entity_id as u64,
                        metadata: armor_stand_metadata(stand),
                        properties: EntityProperties::default(),
                        tick: 0,
                    })?;
                    for packet in armor_stand_equipment(entity_id, stand) {
                        match packet {
                                StandEquipment::Hand(p) => self.conn.queue(p)?,
                                StandEquipment::Armor(p) => self.conn.queue(p)?,
                            }
                    }
                }
                if let HangingAppearance::ItemFrame {
                    glow,
                    item,
                    rotation,
                    ..
                } = hanging.kind
                    && let Some(shown) = self.frames.get_mut(&entity_id)
                {
                    shown.glow = glow;
                    shown.item = item;
                    shown.rotation = rotation;
                    let shown = shown.clone();
                    if self.chunks.sent(frame_chunk(shown.pos)) {
                        for packet in crate::decor::frame_packets(&shown) {
                            self.conn.queue(packet)?;
                        }
                    }
                }
            }
            ViewUpdate::CurrentStructureFeature(feature) => {
                self.conn.queue(composter_bedrock_protocol::packets::CurrentStructureFeature { feature })?;
            }
            ViewUpdate::MapData(map) => {
                self.conn.queue(crate::decor::map_packet(&map))?;
            }
            ViewUpdate::EntityMove {
                entity_id,
                position,
                rotation,
                on_ground,
            } => {
                if let Some(shown) = self.entities.get_mut(&entity_id) {
                    let is_item = matches!(shown.kind, ShownKind::Item);
                    if is_item
                        && !should_send_item_move(
                            shown.last_position,
                            position,
                            shown.last_on_ground,
                            on_ground,
                        )
                    {
                        return Ok(());
                    }
                    let mut flags = if on_ground {
                        move_actor_flags::ON_GROUND
                    } else {
                        0
                    };
                    if is_teleport_move(shown.last_position, position) {
                        flags |= move_actor_flags::TELEPORT;
                    }
                    let previous = shown.last_position;
                    shown.last_position = position;
                    shown.last_on_ground = on_ground;
                    let (pitch, yaw, head_yaw) = to_bedrock_rotation(rotation);
                    let wire_pos = match shown.kind {
                        ShownKind::Item
                        | ShownKind::Hanging
                        | ShownKind::Projectile
                        | ShownKind::ExperienceOrb
                        | ShownKind::Mob { .. } => to_bedrock_feet(position),
                        ShownKind::Player { .. } => to_bedrock_position(position),
                    };
                    // Mobs move by delta, like on the vanilla server: only the axes that changed
                    // are sent. A teleport (or anything else) is an absolute move.
                    if matches!(shown.kind, ShownKind::Mob { .. })
                        && flags & move_actor_flags::TELEPORT == 0
                    {
                        let before = to_bedrock_feet(previous);
                        let changed = |old: f32, new: f32| (old != new).then_some(new);
                        self.conn.queue(composter_bedrock_protocol::packets::MoveActorDelta {
                            entity_runtime_id: entity_id as u64,
                            x: changed(before.x, wire_pos.x),
                            y: changed(before.y, wire_pos.y),
                            z: changed(before.z, wire_pos.z),
                            pitch: Some(pitch),
                            yaw: Some(yaw),
                            head_yaw: Some(head_yaw),
                            on_ground,
                            force_move: false,
                            force_move_local_entity: false,
                            force_completion: false,
                            tick: 0,
                        })?;
                        return Ok(());
                    }
                    self.conn.queue(MoveActorAbsolute {
                        entity_runtime_id: entity_id as u64,
                        flags,
                        position: wire_pos,
                        pitch,
                        yaw,
                        head_yaw,
                    })?;
                }
            }
            ViewUpdate::EntityVelocity {
                entity_id,
                velocity,
                prediction_ground,
            } if self.entities.contains_key(&entity_id) => {
                if let Some(on_ground) = prediction_ground {
                    self.conn.queue(composter_bedrock_protocol::packets::MotionPredictionHints {
                        entity_runtime_id: entity_id as u64,
                        velocity: to_bedrock_velocity(velocity),
                        on_ground,
                    })?;
                } else {
                    self.conn.queue(SetActorMotion {
                        entity_runtime_id: entity_id as u64,
                        velocity: to_bedrock_velocity(velocity),
                        tick: 0,
                    })?;
                }
            }
            // Only the damaged player receives the attacker *type*. The network entity
            // id on the damage event is not itself an ActorType.
            ViewUpdate::DamageEvent { entity_id, cause_id: Some(attacker), .. }
                if entity_id as u64 == self.runtime_id =>
            {
                let actor_type = match self.entities.get(&attacker).map(|s| &s.kind) {
                    Some(ShownKind::Mob { actor_type, .. }) => *actor_type,
                    Some(ShownKind::Player { .. }) => crate::actor_types::actor_type("minecraft:player"),
                    _ if attacker as u64 == self.runtime_id => crate::actor_types::actor_type("minecraft:player"),
                    _ => None,
                };
                if let Some(actor_type) = actor_type {
                    self.conn.queue(composter_bedrock_protocol::packets::SetLastHurtBy { actor_type })?;
                }
            }
            ViewUpdate::AttackEffect { target, critical, magic }
                if target as u64 == self.runtime_id || self.entities.contains_key(&target) =>
            {
                for animation in hit_animations(target as u64, critical, magic) {
                    self.conn.queue(animation)?;
                }
            }
            ViewUpdate::EntitySwing { entity_id, hand }
                if self.entities.contains_key(&entity_id) =>
            {
                let mut swing = Animate::swing_arm(entity_id as u64);
                swing.hand = match hand {
                    Hand::Main => 0,
                    Hand::Off => 1,
                };
                self.conn.queue(swing)?;
            }
            ViewUpdate::EntityStatus { entity_id, status }
                if entity_id as u64 == self.runtime_id
                    || self.entities.contains_key(&entity_id) =>
            {
                let event_type = match status {
                    EntityStatus::Hurt => actor_event::HURT,
                    EntityStatus::Death => actor_event::DEATH,
                    EntityStatus::InLove => actor_event::IN_LOVE,
                    EntityStatus::FireworkExplode => actor_event::FIREWORK_PARTICLES,
                    EntityStatus::TotemUse => actor_event::CONSUME_TOTEM,
                    EntityStatus::ArmorStandHit => actor_event::HURT,
                    // Bedrock shows the pull from the bobber's target; there is no event for it.
                    EntityStatus::FishingRodReelIn => return Ok(()),
                    EntityStatus::TendrilsShiver => actor_event::VIBRATION_DETECTED,
                    // Bedrock shows the charge through the `SONIC_BOOM` actor flag.
                    EntityStatus::SonicCharge => return Ok(()),
                    // Bedrock plays the ram animation on its own from the goat's movement.
                    EntityStatus::GoatRamStart | EntityStatus::GoatRamStop => return Ok(()),
                    // A raw Java entity event (armadillo peek, fox mouth, bee sting): Bedrock
                    // derives these from the entity flags.
                    EntityStatus::Event(_) => return Ok(()),
                    EntityStatus::MeleeAttack => {
                        let swing = Animate::swing_arm(entity_id as u64);
                        self.conn.queue(swing)?;
                        return Ok(());
                    }
                };
                self.conn.queue(ActorEvent {
                    entity_runtime_id: entity_id as u64,
                    event_type,
                    event_data: 0,
                    fire_at_position: None,
                })?;
            }
            ViewUpdate::MobDisplay { entity_id, change } => {
                if let Some(ShownEntity { kind: ShownKind::Mob { display, .. }, .. }) =
                    self.entities.get_mut(&entity_id)
                {
                    display.change(entity_id, change, self.conn)?;
                }
            }
            ViewUpdate::EntityMobState { entity_id, mob } => {
                if let Some(ShownEntity {
                    kind:
                        ShownKind::Mob {
                            display,
                            baby,
                            look,
                            creeper,
                            npc,
                            name,
                            ..
                        },
                    ..
                }) = self.entities.get_mut(&entity_id)
                {
                    display.update(entity_id, &mob, self.conn)?;
                    if (*baby != mob.baby || *npc != mob.npc) && let Some(current) = &mob.npc {
                        self.assist.merchant(self.conn, entity_id, current, mob.baby)?;
                    }
                    let now = (
                        mob.size,
                        mob.climbing,
                        mob.burning,
                        mob.pose,
                        frozen_step(mob.ticks_frozen),
                    );
                    if *baby != mob.baby
                        || *look != now
                        || *creeper != mob.creeper
                        || *npc != mob.npc
                        || name.0 != mob.custom_name
                        || name.1 != mob.name_visible
                    {
                        *name = (mob.custom_name.clone(), mob.name_visible);
                        *baby = mob.baby;
                        *look = now;
                        *creeper = mob.creeper;
                        *npc = mob.npc;
                        self.conn.queue(SetActorData {
                            entity_runtime_id: entity_id as u64,
                            metadata: mob_metadata(mob.clone()),
                            properties: EntityProperties::default(),
                            tick: 0,
                        })?;
                    }
                    self.conn.queue(UpdateAttributes {
                        entity_runtime_id: entity_id as u64,
                        attributes: vec![Attribute::new(
                            "minecraft:health",
                            0.0,
                            mob.max_health,
                            mob.health,
                            mob.max_health,
                        )],
                        tick: 0,
                    })?;
                }
            }
            ViewUpdate::Explosion {
                center,
                radius: _,
                block_count: _,
                knockback,
                small: _,
                wind,
            } => {
                let at = to_bedrock_feet(center);
                if !wind {
                    self.conn.queue(LevelEvent {
                        event_type: level_event::PARTICLES_EXPLOSION,
                        position: at,
                        data: 0,
                    })?;
                }
                self.conn.queue(PlaySound {
                    sound_name: if wind { "wind_charge.burst" } else { "random.explode" }.to_owned(),
                    position: at,
                    volume: 4.0,
                    pitch: 1.0,
                    ..PlaySound::default()
                })?;
                if let Some(velocity) = knockback {
                    self.conn.queue(SetActorMotion {
                        entity_runtime_id: self.runtime_id,
                        velocity: to_bedrock_velocity(velocity),
                        tick: 0,
                    })?;
                }
            }
            // The locator bar: Bedrock's `PlayerLocation` places or hides the marker of another
            // player (it has no marker for mobs or for directions only).
            ViewUpdate::Waypoint { op, id, position, .. } => {
                if let Some(&entity) = self.player_entities.get(&id) {
                    let position = match (op, position) {
                        (
                            composter_core::session::WaypointOp::Track
                            | composter_core::session::WaypointOp::Update,
                            composter_core::session::WaypointPosition::Block([x, y, z]),
                        ) => Some(Vec3 {
                            x: x as f32 + 0.5,
                            y: y as f32,
                            z: z as f32 + 0.5,
                        }),
                        _ => None,
                    };
                    self.conn.queue(composter_bedrock_protocol::packets::PlayerLocation {
                        target_unique_id: i64::from(entity),
                        position,
                    })?;
                }
            }
            ViewUpdate::SpinAttack { active } => {
                // The spinning player's own client is told (`StartSpinAttack` is answered with
                // `DAMAGENEARBYMOBS`).
                let mut metadata = EntityMetadata::new();
                metadata.set_flag(entity_flag::DAMAGE_NEARBY_MOBS, active);
                self.conn.queue(SetActorData {
                    entity_runtime_id: self.runtime_id,
                    metadata,
                    properties: EntityProperties::default(),
                    tick: 0,
                })?;
            }
            ViewUpdate::ItemCooldown { item, ticks } => {
                let category = item.strip_prefix("minecraft:").unwrap_or(&item).to_owned();
                self.conn
                    .queue(composter_bedrock_protocol::packets::PlayerStartItemCooldown {
                        category,
                        ticks: ticks as i32,
                    })?;
            }
            ViewUpdate::EntityName { entity_id, custom_name, name_visible } => {
                self.send_entity_name(entity_id, custom_name.as_ref(), name_visible)?;
            }
            ViewUpdate::EntityFire { entity_id, on_fire }
                if self.entities.contains_key(&entity_id) =>
            {
                let mut metadata = EntityMetadata::new();
                metadata.set_flag(entity_flag::ON_FIRE, on_fire);
                self.conn.queue(SetActorData {
                    entity_runtime_id: entity_id as u64,
                    metadata,
                    properties: EntityProperties::default(),
                    tick: 0,
                })?;
            }
            ViewUpdate::Form { id, json } => {
                self.conn
                    .queue(composter_bedrock_protocol::packets::ModalFormRequest { form_id: id, json })?;
            }
            ViewUpdate::Toast { title, content } => {
                self.conn
                    .queue(composter_bedrock_protocol::packets::ToastRequest { title, content })?;
            }
            ViewUpdate::Emote {
                entity_id,
                emote,
                ticks,
            } if self.entities.contains_key(&entity_id) || entity_id as u64 == self.runtime_id => {
                self.conn.queue(composter_bedrock_protocol::packets::Emote {
                    entity_runtime_id: entity_id as u64,
                    emote_id: emote,
                    length_ticks: ticks,
                    xuid: String::new(),
                    platform_id: String::new(),
                    flags: composter_bedrock_protocol::packets::EMOTE_FLAG_SERVER_SIDE,
                })?;
            }
            ViewUpdate::EntityFlags {
                entity_id,
                sneaking,
                sprinting,
                swimming,
                gliding,
                invisible,
                // Bedrock has no glowing flag.
                glowing: _,
                on_fire,
            } if self.entities.contains_key(&entity_id)
                || entity_id as u64 == self.runtime_id =>
            {
                let flags = self.entity_flags.entry(entity_id).or_default();
                flags.sneaking = sneaking;
                flags.sprinting = sprinting;
                flags.swimming = swimming;
                flags.invisible = invisible;
                flags.gliding = gliding;
                flags.on_fire = on_fire;
                self.send_entity_flags(entity_id)?;
            }
            ViewUpdate::EntitySleeping { entity_id, bed }
                if self.entities.contains_key(&entity_id)
                    || entity_id as u64 == self.runtime_id =>
            {
                let own = entity_id as u64 == self.runtime_id;
                let flags = self.entity_flags.entry(entity_id).or_default();
                flags.sleeping = bed.map(|b| BlockPos {
                    x: b.x,
                    y: b.y,
                    z: b.z,
                });
                self.send_entity_flags(entity_id)?;
                if own && bed.is_none() {
                    self.conn.queue(Animate {
                        action: composter_bedrock_protocol::packets::animate_action::WAKE_UP,
                        entity_runtime_id: entity_id as u64,
                        data: 0.0,
                        swing_source: None,
                        hand: 0,
                    })?;
                }
            }
            ViewUpdate::NoRespawnBlock => {
                self.conn.queue(Text::raw(
                    "You have no home bed or charged respawn anchor, or it was obstructed"
                        .to_string(),
                ))?;
            }
            // Bedrock has no world border screen effect: the border is only enforced by the
            // server (see `docs/parity/game/BEDS-RESPAWN.md`).
            ViewUpdate::Border(_) => {}
            ViewUpdate::EntityUse {
                entity_id,
                using,
                blocking,
                spinning,
            } if self.entities.contains_key(&entity_id) => {
                let flags = self.entity_flags.entry(entity_id).or_default();
                flags.using = using.is_some();
                flags.blocking = blocking;
                flags.spinning = spinning;
                self.send_entity_flags(entity_id)?;
            }
            ViewUpdate::FishingHook {
                entity_id,
                hooked,
                biting,
            } if self.entities.contains_key(&entity_id) => {
                if biting {
                    // The dip of the bobber is played by the client from this event
                    // (unverified against a real client).
                    self.conn.queue(ActorEvent {
                        entity_runtime_id: entity_id as u64,
                        event_type: actor_event::FISHHOOK_TEASE,
                        event_data: 0,
                        fire_at_position: None,
                    })?;
                }
                let mut metadata = EntityMetadata::new();
                metadata.set(
                    entity_data::TARGET,
                    MetadataValue::Long(hooked.map_or(0, i64::from)),
                );
                self.conn.queue(SetActorData {
                    entity_runtime_id: entity_id as u64,
                    metadata,
                    properties: EntityProperties::default(),
                    tick: 0,
                })?;
            }
            ViewUpdate::ProjectileState { entity_id, state }
                if self.entities.contains_key(&entity_id) =>
            {
                let flags = self.entity_flags.entry(entity_id).or_default();
                flags.on_fire = state.on_fire;
                self.send_entity_flags(entity_id)?;
            }
            ViewUpdate::Experience {
                progress, level, ..
            } => {
                self.conn.queue(UpdateAttributes {
                    entity_runtime_id: self.runtime_id,
                    attributes: vec![
                        Attribute::new(
                            "minecraft:player.level",
                            0.0,
                            24791.0,
                            level.clamp(0, 24791) as f32,
                            0.0,
                        ),
                        Attribute::new(
                            "minecraft:player.experience",
                            0.0,
                            1.0,
                            progress.clamp(0.0, 1.0),
                            0.0,
                        ),
                    ],
                    tick: 0,
                })?;
            }
            // The Bedrock death screen does not show a score.
            ViewUpdate::Score(_) => {}
            ViewUpdate::TicksFrozen { entity_id, ticks }
                if self.entities.contains_key(&entity_id)
                    || entity_id as u64 == self.runtime_id =>
            {
                let mut metadata = EntityMetadata::new();
                metadata.set(
                    entity_data::FREEZING_EFFECT_STRENGTH,
                    MetadataValue::Float(freezing_strength(ticks)),
                );
                self.conn.queue(SetActorData {
                    entity_runtime_id: entity_id as u64,
                    metadata,
                    properties: EntityProperties::default(),
                    tick: 0,
                })?;
            }
            ViewUpdate::TicksFrozen { .. } => {}
            ViewUpdate::AirSupply { ticks, max_ticks } => {
                self.breathing = ticks == max_ticks;
                let mut metadata = self.player_metadata(self.runtime_id as i32);
                metadata.set(entity_data::AIR_SUPPLY, MetadataValue::Short(ticks));
                metadata.set(entity_data::AIR_SUPPLY_MAX, MetadataValue::Short(max_ticks));
                self.conn.queue(SetActorData {
                    entity_runtime_id: self.runtime_id,
                    metadata,
                    properties: EntityProperties::default(),
                    tick: 0,
                })?;
            }
            ViewUpdate::EntityEquipment {
                entity_id,
                slot,
                item,
            } => {
                if let Some(shown) = self.entities.get_mut(&entity_id) {
                    match slot {
                        EquipmentSlot::MainHand => {
                            self.conn.queue(MobEquipment {
                                entity_runtime_id: entity_id as u64,
                                item: items::to_instance(item.map(|s| (s, 0))),
                                inventory_slot: 0,
                                hotbar_slot: 0,
                                window_id: 0,
                            })?;
                        }
                        EquipmentSlot::OffHand => {
                            self.conn.queue(MobEquipment {
                                entity_runtime_id: entity_id as u64,
                                item: items::to_instance(item.map(|s| (s, 0))),
                                inventory_slot: 0,
                                hotbar_slot: 0,
                                window_id: window_id::OFFHAND as u8,
                            })?;
                        }
                        // The saddle is the SADDLED flag of the mob's metadata.
                        EquipmentSlot::Saddle => {}
                        EquipmentSlot::Body => {
                            if let ShownKind::Player { armor } | ShownKind::Mob { armor, .. } =
                                &shown.kind
                            {
                                let to_inst = |s: &Option<ItemStack>| {
                                    items::to_instance(s.clone().map(|x| (x, 0)))
                                };
                                self.conn.queue(MobArmorEquipment {
                                    entity_runtime_id: entity_id as u64,
                                    helmet: to_inst(&armor[0]),
                                    chestplate: to_inst(&armor[1]),
                                    leggings: to_inst(&armor[2]),
                                    boots: to_inst(&armor[3]),
                                    body: items::to_instance(item.map(|x| (x, 0))),
                                })?;
                            }
                        }
                        EquipmentSlot::Head
                        | EquipmentSlot::Chest
                        | EquipmentSlot::Legs
                        | EquipmentSlot::Feet => {
                            if let ShownKind::Player { armor } | ShownKind::Mob { armor, .. } =
                                &mut shown.kind
                            {
                                let idx = match slot {
                                    EquipmentSlot::Head => 0,
                                    EquipmentSlot::Chest => 1,
                                    EquipmentSlot::Legs => 2,
                                    EquipmentSlot::Feet => 3,
                                    _ => unreachable!(),
                                };
                                armor[idx] = item;
                                let to_inst = |s: &Option<ItemStack>| {
                                    items::to_instance(s.clone().map(|x| (x, 0)))
                                };
                                self.conn.queue(MobArmorEquipment {
                                    entity_runtime_id: entity_id as u64,
                                    helmet: to_inst(&armor[0]),
                                    chestplate: to_inst(&armor[1]),
                                    leggings: to_inst(&armor[2]),
                                    boots: to_inst(&armor[3]),
                                    body: ItemInstance::AIR,
                                })?;
                            }
                        }
                    }
                }
            }
            ViewUpdate::EntityItem { entity_id, stack } => {
                if let Some(shown) = self.entities.get(&entity_id)
                    && matches!(shown.kind, ShownKind::Item)
                {
                    let pos = shown.last_position;
                    self.conn.queue(RemoveActor {
                        entity_unique_id: i64::from(entity_id),
                    })?;
                    self.conn.queue(AddItemActor {
                        entity_unique_id: i64::from(entity_id),
                        entity_runtime_id: entity_id as u64,
                        item: items::to_instance(Some((stack, 0))),
                        position: to_bedrock_feet(pos),
                        velocity: Vec3::default(),
                        metadata: EntityMetadata::new(),
                        from_fishing: false,
                    })?;
                }
            }
            ViewUpdate::ItemPickup { item, .. }
                if self
                    .entities
                    .get(&item)
                    .is_some_and(|shown| matches!(shown.kind, ShownKind::ExperienceOrb)) =>
            {
                // Bedrock has no pickup animation for orbs; the despawn that follows removes
                // the orb. The sound is the server's job.
                let position = self.entities[&item].last_position;
                self.conn.queue(PlaySound {
                    sound_name: "random.orb".to_owned(),
                    position: to_bedrock_feet(position),
                    volume: 1.0,
                    pitch: 1.0,
                    ..PlaySound::default()
                })?;
            }
            ViewUpdate::ItemPickup {
                item, collector, ..
            } if self.entities.contains_key(&item) => {
                self.conn.queue(TakeItemActor {
                    item_entity_runtime_id: item as u64,
                    taker_entity_runtime_id: collector as u64,
                })?;
            }
            ViewUpdate::PistonStroke {
                pos,
                piston,
                facing,
                extending,
                leave_pushed_block,
                moved,
                settled,
            } => {
                if settled.iter().all(|(p, _)| self.chunks.sent(p.chunk())) {
                    for packet in self.pistons.start(
                        pos,
                        piston,
                        facing,
                        crate::piston::Motion::from_event(extending, leave_pushed_block),
                        &moved,
                        settled,
                    ) {
                        self.conn.queue(packet)?;
                    }
                } else {
                    for packet in self.pistons.interrupt(&settled) {
                        self.conn.queue(packet)?;
                    }
                }
            }
            ViewUpdate::BlockChange { pos, state } => {
                if !self.chunks.update_pending(pos, state) {
                    // A falling block that landed or disappeared into this block: the client
                    // swaps the entity for the block in one step.
                    let now = Instant::now();
                    self.landed_blocks
                        .retain(|(_, _, at)| now.duration_since(*at) < LANDING_WINDOW);
                    let landed = self
                        .landed_blocks
                        .iter()
                        .position(|(at, ..)| *at == BlockPos { x: pos.x, y: pos.y, z: pos.z })
                        .map(|i| self.landed_blocks.remove(i).1);
                    for packet in self.pistons.change(pos, state) {
                        match (packet, landed) {
                            (Packet::UpdateBlock(update), Some(entity)) if update.layer == 0 => {
                                self.conn.queue(composter_bedrock_protocol::packets::UpdateBlockSynced {
                                    position: update.position,
                                    runtime_id: update.block_runtime_id,
                                    flags: update.flags,
                                    layer: update.layer,
                                    entity_unique_id: entity as u64,
                                    transition: composter_bedrock_protocol::packets::block_transition::ENTITY_TO_BLOCK,
                                })?;
                            }
                            (Packet::UpdateBlock(update), None) => self.block_batch.push(update),
                            (packet, _) => self.conn.queue(packet)?,
                        }
                    }
                }
                self.chunks.apply_change(pos, state);
            }
            // Java-only visual. The Bedrock branch uses UpdateBlockSynced for landings.
            ViewUpdate::TransientBlock { .. } => {}
            ViewUpdate::BlockBreakEffect { pos, state } => {
                self.conn.queue(LevelEvent {
                    event_type: level_event::PARTICLE_DESTROY_BLOCK,
                    position: Vec3::new(pos.x as f32 + 0.5, pos.y as f32 + 0.5, pos.z as f32 + 0.5),
                    data: java_state_to_bedrock(state.0) as i32,
                })?;
            }
            ViewUpdate::LevelEvent { kind, pos, data } => {
                let (event_type, data) = match kind {
                    3006 => {
                        self.conn.queue(sculk_event(pos, data))?;
                        return Ok(());
                    }
                    3007 => (level_event::PARTICLE_SCULK_SHRIEK, 0),
                    // A broken eye of ender.
                    2003 => (level_event::PARTICLES_EYE_OF_ENDER_DEATH, 0),
                    _ => return Ok(()),
                };
                self.conn.queue(LevelEvent {
                    event_type,
                    position: Vec3::new(pos.x as f32 + 0.5, pos.y as f32 + 0.5, pos.z as f32 + 0.5),
                    data,
                })?;
            }
            // `/particle` and the particles of sculk, fishing and the warden: a vanilla Bedrock
            // effect by name (see `particles`); Java particles without one are dropped.
            ViewUpdate::Particle {
                name,
                position,
                delta,
                count,
                options,
                ..
            } => {
                let at = to_bedrock_feet(position);
                let seed = (position.x.to_bits() ^ position.z.to_bits().rotate_left(7)) as u32;
                let offsets = crate::particles::offsets(count, delta, seed);
                if let Some((event_type, data)) = crate::particles::parameterised(name, &options) {
                    let copies = crate::particles::dust_copies(name, &options);
                    for offset in offsets {
                        for _ in 0..copies {
                            self.conn.queue(LevelEvent {
                                event_type,
                                position: Vec3::new(
                                    at.x + offset[0],
                                    at.y + offset[1],
                                    at.z + offset[2],
                                ),
                                data,
                            })?;
                        }
                    }
                } else if let Some(event_type) = crate::particles::level_event(name) {
                    self.conn.queue(LevelEvent {
                        event_type,
                        position: at,
                        data: 0,
                    })?;
                } else if let Some(effect) = crate::particles::effect(name) {
                    let molang = crate::particles::molang(name, count, delta);
                    for offset in offsets {
                        let mut spawn = SpawnParticleEffect::at(
                            dimension_wire(self.dimension),
                            Vec3::new(at.x + offset[0], at.y + offset[1], at.z + offset[2]),
                            effect,
                        );
                        spawn.molang_variables = molang.clone();
                        self.conn.queue(spawn)?;
                    }
                }
            }
            ViewUpdate::RedstoneTorchBurnout(pos) => {
                for event_type in [level_event::SOUND_FIZZ, level_event::PARTICLES_FIZZ_EFFECT] {
                    self.conn.queue(LevelEvent {
                        event_type,
                        position: Vec3::new(
                            pos.x as f32 + 0.5,
                            pos.y as f32 + 0.5,
                            pos.z as f32 + 0.5,
                        ),
                        data: 0,
                    })?;
                }
            }
            ViewUpdate::StructureReadResult { name, query, snapshot } => {
                self.conn.queue(composter_bedrock_protocol::packets::StructureTemplateDataResponse {
                    name,
                    template: snapshot.as_deref().and_then(crate::structure::template_data),
                    response_type: if query { 2 } else { 1 },
                })?;
            }
            ViewUpdate::BlockEntity { pos, state, entity } => {
                if let Some(data) = crate::block_entities::actor_tag(pos, state, &entity) {
                    self.conn.queue(BlockActorData {
                        position: BlockPos {
                            x: pos.x,
                            y: pos.y,
                            z: pos.z,
                        },
                        data,
                    })?;
                }
            }
            ViewUpdate::OpenSignEditor { pos, front } => {
                self.sign_editing = Some((pos, front));
                self.conn.queue(composter_bedrock_protocol::packets::OpenSign {
                    position: BlockPos {
                        x: pos.x,
                        y: pos.y,
                        z: pos.z,
                    },
                    front,
                })?;
            }
            ViewUpdate::BlockEvent {
                pos, kind, data, ..
            } => {
                self.conn.queue(BlockEvent {
                    position: BlockPos {
                        x: pos.x,
                        y: pos.y,
                        z: pos.z,
                    },
                    event_type: i32::from(kind),
                    event_data: i32::from(data),
                })?;
            }
            ViewUpdate::Record {
                pos,
                playing,
                sound,
                ..
            } => {
                // `minecraft:music_disc.13` plays as `record.13`.
                let name = sound
                    .strip_prefix("minecraft:music_disc.")
                    .map(|disc| format!("record.{disc}"));
                if let Some(name) = name {
                    if playing {
                        // The sound handle ties the music to the jukebox that plays it.
                        self.next_sound_handle += 1;
                        let handle = self.next_sound_handle;
                        self.conn.queue(PlaySound {
                            sound_name: name,
                            position: to_bedrock_feet(composter_world::Position {
                                x: f64::from(pos.x) + 0.5,
                                y: f64::from(pos.y) + 0.5,
                                z: f64::from(pos.z) + 0.5,
                            }),
                            volume: 4.0,
                            pitch: 1.0,
                            handle: Some(handle),
                            ..PlaySound::default()
                        })?;
                        self.conn.queue(RecordStarted {
                            position: BlockPos {
                                x: pos.x,
                                y: pos.y,
                                z: pos.z,
                            },
                            handle,
                        })?;
                    } else {
                        self.conn.queue(composter_bedrock_protocol::packets::StopSound {
                            sound_name: name,
                            stop_all: false,
                            stop_music_legacy: false,
                        })?;
                    }
                }
            }
            ViewUpdate::ContainerLid { pos, open, .. } => {
                self.conn.queue(BlockEvent {
                    position: BlockPos {
                        x: pos.x,
                        y: pos.y,
                        z: pos.z,
                    },
                    event_type: block_event::CHANGE_CHEST_STATE,
                    event_data: i32::from(open),
                })?;
            }
            ViewUpdate::SetSlot { slot, item } => {
                self.armor_damage(slot, item.as_ref())?;
                if self.pending_stack_sync {
                    self.stack_slot_updates.insert(slot, item);
                } else if let Some(place) = self.inventory.set_from_core(slot, item) {
                    if self.pending_craft.is_some() {
                        self.deferred_slots.insert(place);
                    } else {
                        self.resend(place)?;
                    }
                }
            }
            ViewUpdate::PickedItem { slot, label } => {
                self.conn.queue(composter_bedrock_protocol::packets::GuiDataPickItem {
                    item_name: label,
                    item_effects: String::new(),
                    hotbar_slot: i32::from(slot),
                })?;
            }
            ViewUpdate::HeldSlot(slot) if slot < HOTBAR_SLOTS => {
                self.held_slot = slot;
                self.conn.queue(PlayerHotbar {
                    selected_slot: u32::from(slot),
                    container_id: window_id::INVENTORY as u8,
                    select: true,
                })?;
                let item = self.inventory.place_instance(Place::Slot(slot));
                self.conn.queue(MobEquipment {
                    entity_runtime_id: self.runtime_id,
                    item,
                    inventory_slot: slot,
                    hotbar_slot: slot,
                    window_id: 0,
                })?;
            }
            ViewUpdate::OpenContainer {
                kind,
                title,
                pos,
                items,
            } => {
                self.flush_stack_slots()?;
                self.retire_virtual()?;
                let mut open = self.inventory.open_container(kind, &items);
                if let Some(chest) = self.bundle_chest.take() {
                    self.inventory.bind_bundle_chest(chest);
                }
                if let Some(id) = self.stonecutter_open.take() {
                    self.inventory.bind_stonecutter(id);
                }
                if kind == ContainerKind::Merchant {
                    let end = title.floor_char_boundary(VIRTUAL_TITLE_LIMIT);
                    self.inventory.merchant_title.push_str(&title[..end]);
                }
                self.sync_bundles()?;
                // A vehicle's inventory opens as an entity container, not as a block.
                let vehicle = self.vehicle_screen.take().filter(|_| {
                    matches!(kind, ContainerKind::Generic { .. } | ContainerKind::Hopper)
                });
                // A plugin grid (including a remotely opened ender chest)
                // has no world position. Do not invent a chest under the player's
                // feet on 2259. Actual block and vehicle screens stay unchanged.
                if pos.is_none() && vehicle.is_none()
                    && matches!(kind, ContainerKind::Generic { .. })
                    && self.conn.version().at_least(ProtocolVersion::V2259)
                {
                    let session_id = self.virtual_screens.last.checked_add(1)
                        .ok_or_else(|| ConnError::Protocol("virtual session counter exhausted".into()))?;
                    self.virtual_screens.last = session_id;
                    self.virtual_screens.active = Some(session_id);
                    let mut title = title;
                    title.truncate(title.floor_char_boundary(VIRTUAL_TITLE_LIMIT));
                    self.conn.queue(VirtualContainerOpen {
                        window_id: open.window_id,
                        session_id,
                        title,
                        slots: self.inventory.container_content(),
                    })?;
                    return Ok(());
                }
                if let Some((_, boat)) = vehicle {
                    let ctype = match (boat, kind) {
                        (true, _) => composter_bedrock_protocol::packets::inventory::container_type::CHEST_BOAT,
                        (false, ContainerKind::Hopper) => composter_bedrock_protocol::packets::inventory::container_type::MINECART_HOPPER,
                        (false, _) => composter_bedrock_protocol::packets::inventory::container_type::MINECART_CHEST,
                    };
                    open = self.inventory.retype_open_container(ctype).unwrap_or(open);
                }
                let position = pos.map_or(
                    BlockPos {
                        x: self.last_position.x.floor() as i32,
                        y: self.last_position.y.floor() as i32,
                        z: self.last_position.z.floor() as i32,
                    },
                    |p| BlockPos {
                        x: p.x,
                        y: p.y,
                        z: p.z,
                    },
                );
                if let Some(actor_id) = match kind {
                    _ if vehicle.is_some() => None,
                    ContainerKind::ShulkerBox { .. } => Some("ShulkerBox"),
                    ContainerKind::Furnace(FurnaceKind::Furnace) => Some("Furnace"),
                    ContainerKind::Furnace(FurnaceKind::Smoker) => Some("Smoker"),
                    ContainerKind::Furnace(FurnaceKind::BlastFurnace) => Some("BlastFurnace"),
                    ContainerKind::Hopper => Some("Hopper"),
                    ContainerKind::BrewingStand => Some("BrewingStand"),
                    ContainerKind::Dropper => Some("Dropper"),
                    ContainerKind::Dispenser => Some("Dispenser"),
                    ContainerKind::Crafter => Some("Crafter"),
                    _ => None,
                } {
                    use composter_nbt::{Compound, Tag};
                    let mut data = Compound::new();
                    data.insert("id", Tag::String(actor_id.into()));
                    data.insert("x", Tag::Int(position.x));
                    data.insert("y", Tag::Int(position.y));
                    data.insert("z", Tag::Int(position.z));
                    data.insert("isMovable", Tag::Byte(1));
                    if let ContainerKind::ShulkerBox { facing } = kind {
                        let wire = match facing {
                            Face::Down => 0,
                            Face::Up => 1,
                            Face::North => 2,
                            Face::South => 3,
                            Face::West => 4,
                            Face::East => 5,
                        };
                        data.insert("facing", Tag::Byte(wire));
                    }
                    if kind == ContainerKind::Crafter {
                        // The Bedrock crafter keeps its disabled slots as a bit mask in the block
                        // entity (`disabled_slots`, unverified); the core's slot states follow as
                        // `MenuData`.
                        self.crafter = Some((position, 0));
                        data.insert("disabled_slots", Tag::Short(0));
                    }
                    data.insert("CustomName", Tag::String(title));
                    self.conn.queue(BlockActorData { position, data })?;
                }
                // The merchant window opens with its `UpdateTrade` once the offers are known.
                if kind != ContainerKind::Merchant {
                    self.conn.queue(ContainerOpen {
                        window_id: open.window_id,
                        container_type: open.container_type,
                        position,
                        entity_unique_id: match (kind, vehicle) {
                            (_, Some((entity, _))) => i64::from(entity),
                            (ContainerKind::Mount { mob, .. }, _) => i64::from(mob),
                            _ => -1,
                        },
                    })?;
                }
                if let ContainerKind::Mount { saddle, armor, .. } = kind {
                    self.conn.queue(crate::screens::mount_equipment(open.window_id, kind))?;
                    let mut content = self.inventory.container_content();
                    let chest = content.split_off(2.min(content.len()));
                    if !armor && content.len() == 2 { content.pop(); }
                    if !saddle && !content.is_empty() { content.remove(0); }
                    for (id, content) in [
                        (container_id::HORSE_EQUIP, content),
                        (container_id::LEVEL_ENTITY, chest),
                    ] {
                        self.conn.queue(InventoryContent {
                            window_id: u32::from(open.window_id),
                            content,
                            container: FullContainerName::new(id),
                            storage_item: ItemInstance::AIR,
                        })?;
                    }
                }
                if matches!(
                    kind,
                    ContainerKind::Generic { .. }
                        | ContainerKind::Furnace(_)
                        | ContainerKind::ShulkerBox { .. }
                        | ContainerKind::Hopper
                        | ContainerKind::BrewingStand
                        | ContainerKind::Dropper
                        | ContainerKind::Dispenser
                        | ContainerKind::Crafter
                ) {
                    self.conn.queue(InventoryContent {
                        window_id: u32::from(open.window_id),
                        content: self.inventory.container_content(),
                        container: FullContainerName::new(if kind == ContainerKind::Crafter {
                            container_id::CRAFTER_LEVEL_ENTITY
                        } else {
                            container_id::LEVEL_ENTITY
                        }),
                        storage_item: ItemInstance::AIR,
                    })?;
                }
            }
            ViewUpdate::BundleChest(id) => {
                self.bundle_chest = Some(id);
            }
            ViewUpdate::VehicleContainer { entity_id, boat } => {
                self.vehicle_screen = Some((entity_id, boat));
            }
            ViewUpdate::EnchantOptions { offers, seed } => {
                if self
                    .inventory
                    .open()
                    .is_some_and(|o| o.kind == ContainerKind::Enchanting)
                {
                    self.conn.queue(screens::enchant_options(&offers, seed))?;
                }
            }
            ViewUpdate::StationData(value) => {
                if let Some((container_id, recipe_index)) = self.inventory.stonecutter_selection(value) {
                    self.conn.queue(composter_bedrock_protocol::packets::ClientboundStonecutterSetRecipe {
                        player_unique_id: self.runtime_id as i64,
                        container_id,
                        recipe_index,
                    })?;
                }
            }
            // The anvil cost is part of the result the client computes itself.
            ViewUpdate::AnvilCost(_) => {}
            // Crafter slot states (`0..9`, 1 = disabled): the block entity's disabled mask.
            // Index 9 (triggered) and the beacon's data slots have no Bedrock counterpart here.
            ViewUpdate::MenuData { index, value } if index < 9 => {
                if let Some((position, mask)) = self.crafter.as_mut()
                    && self
                        .inventory
                        .open()
                        .is_some_and(|o| o.kind == ContainerKind::Crafter)
                {
                    let bit = 1u16 << index;
                    let next = if value != 0 { *mask | bit } else { *mask & !bit };
                    if next != *mask {
                        *mask = next;
                        use composter_nbt::{Compound, Tag};
                        let mut data = Compound::new();
                        data.insert("id", Tag::String("Crafter".into()));
                        data.insert("x", Tag::Int(position.x));
                        data.insert("y", Tag::Int(position.y));
                        data.insert("z", Tag::Int(position.z));
                        data.insert("isMovable", Tag::Byte(1));
                        data.insert("disabled_slots", Tag::Short(next as i16));
                        let position = *position;
                        self.conn.queue(BlockActorData { position, data })?;
                    }
                }
            }
            ViewUpdate::MerchantOffers(info) => {
                if let Some(open) = self
                    .inventory
                    .open()
                    .filter(|o| o.kind == ContainerKind::Merchant)
                {
                    self.inventory.set_merchant_offers(info.offers.clone());
                    self.conn.queue(screens::update_trade(
                        open.window_id,
                        &info,
                        self.runtime_id as i64,
                        &self.inventory.merchant_title,
                    ))?;
                }
            }
            ViewUpdate::CloseContainer => {
                self.flush_stack_slots()?;
                let closed = self.inventory.close_container();
                self.sync_bundles()?;
                if let Some(closed) = closed
                    && !self.retire_virtual()?
                {
                    self.conn.queue(ContainerClose {
                        window_id: closed.window_id,
                        container_type: closed.container_type,
                        server_side: true,
                    })?;
                }
            }
            ViewUpdate::FurnaceProgress {
                burn,
                burn_total,
                cook,
                cook_total: _,
            } => {
                if let Some(window_id) = self.inventory.furnace_window() {
                    for (property, value) in [
                        (furnace_data::LIT_TIME, burn),
                        (furnace_data::LIT_DURATION, burn_total),
                        (furnace_data::COOK_TIME, cook),
                    ] {
                        self.conn.queue(ContainerSetData {
                            window_id,
                            property,
                            value: value.min(i32::MAX as u32) as i32,
                        })?;
                    }
                }
            }
            ViewUpdate::BrewingProgress {
                brew_time,
                total_brew_time: _,
                fuel,
                total_fuel,
            } => {
                if let Some(window_id) = self.inventory.brewing_window() {
                    for (property, value) in [
                        (brewing_data::BREW_TIME, brew_time),
                        (brewing_data::FUEL_AMOUNT, fuel),
                        (brewing_data::FUEL_TOTAL, total_fuel),
                    ] {
                        self.conn.queue(ContainerSetData {
                            window_id,
                            property,
                            value: value.min(i32::MAX as u32) as i32,
                        })?;
                    }
                }
            }
            ViewUpdate::EffectUpdate(effect) => {
                if composter_data::alchemy::effect(effect.effect).is_some_and(|e| e.name == "dolphins_grace") {
                    self.dolphin_boost(effect.duration)?;
                } else if let Some(effect_id) = crate::items::bedrock_effect_id(effect.effect) {
                    self.conn.queue(MobEffect {
                        entity_runtime_id: self.runtime_id,
                        event: MobEffect::ADD,
                        effect_id,
                        amplifier: i32::from(effect.amplifier),
                        particles: effect.show_particles,
                        duration: effect.duration,
                        tick: 0,
                        ambient: effect.ambient,
                    })?;
                    let newly_applied = self.active_effects.insert(effect_id);
                    if self.initialised && newly_applied && matches!(effect_id, 28 | 29) {
                        self.conn.queue(
                            composter_bedrock_protocol::packets::OnScreenTextureAnimation {
                                effect_id: effect_id as u32,
                            },
                        )?;
                    }
                }
            }
            ViewUpdate::EffectRemoved(effect) => {
                if composter_data::alchemy::effect(effect).is_some_and(|e| e.name == "dolphins_grace") {
                    self.dolphin_boost(0)?;
                } else if let Some(effect_id) = crate::items::bedrock_effect_id(effect) {
                    self.active_effects.remove(&effect_id);
                    self.conn.queue(MobEffect {
                        entity_runtime_id: self.runtime_id,
                        event: MobEffect::REMOVE,
                        effect_id,
                        ..MobEffect::default()
                    })?;
                }
            }
            ViewUpdate::HealthExtras {
                max_health,
                absorption,
            } => {
                self.max_health = max_health;
                self.conn.queue(UpdateAttributes {
                    entity_runtime_id: self.runtime_id,
                    attributes: vec![
                        Attribute::new(
                            "minecraft:health",
                            0.0,
                            max_health,
                            self.health.clamp(0.0, max_health),
                            20.0,
                        ),
                        Attribute::new("minecraft:absorption", 0.0, 16.0, absorption, 0.0),
                    ],
                    tick: 0,
                })?;
            }
            ViewUpdate::AreaEffectCloudRadius { entity_id, radius, visual } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(SetActorData {
                        entity_runtime_id: entity_id as u64,
                        metadata: cloud_metadata(radius, visual.as_ref()),
                        properties: EntityProperties::default(),
                        tick: 0,
                    })?;
                }
            }
            ViewUpdate::ShoulderParrots {
                entity_id,
                left,
                right,
            } if self.entities.contains_key(&entity_id) || entity_id as u64 == self.runtime_id => {
                self.set_shoulders(entity_id, [left, right])?;
            }
            ViewUpdate::CrystalBeam {
                entity_id,
                beam_target,
            } => {
                if self.entities.contains_key(&entity_id) {
                    self.conn.queue(SetActorData {
                        entity_runtime_id: entity_id as u64,
                        metadata: crystal_metadata(true, beam_target),
                        properties: EntityProperties::default(),
                        tick: 0,
                    })?;
                }
            }
            ViewUpdate::BossBar {
                entity_id, update, ..
            } => {
                let boss = i64::from(entity_id);
                for kind in boss_event_kinds(&update, self.runtime_id as i64) {
                    self.conn.queue(BossEvent {
                        boss_unique_id: boss,
                        kind,
                    })?;
                }
            }
            ViewUpdate::Health {
                health,
                food,
                saturation,
            } => {
                self.health = health;
                self.conn
                    .queue(composter_bedrock_protocol::packets::SetHealth {
                        health: health.clamp(0.0, self.max_health).ceil() as i32,
                    })?;
                self.conn.queue(UpdateAttributes {
                    entity_runtime_id: self.runtime_id,
                    attributes: vec![
                        Attribute::new(
                            "minecraft:health",
                            0.0,
                            self.max_health,
                            health.clamp(0.0, self.max_health),
                            20.0,
                        ),
                        Attribute::new(
                            "minecraft:player.hunger",
                            0.0,
                            20.0,
                            f32::from(food).clamp(0.0, 20.0),
                            20.0,
                        ),
                        Attribute::new(
                            "minecraft:player.saturation",
                            0.0,
                            20.0,
                            saturation.clamp(0.0, 20.0),
                            5.0,
                        ),
                    ],
                    tick: 0,
                })?;
            }
            ViewUpdate::Died { message } => {
                self.conn.queue(DeathInfo {
                    cause: message,
                    messages: Vec::new(),
                })?;
                self.conn.queue(Respawn {
                    position: self.last_position,
                    state: respawn_state::READY_TO_SPAWN,
                    entity_runtime_id: self.runtime_id,
                })?;
            }
            ViewUpdate::Respawn { position, rotation, spawn_dimension, spawn, .. } => {
                self.last_sneaking = false;
                self.last_sprinting = false;
                self.breathing = true;
                self.entity_flags.remove(&(self.runtime_id as i32));
                self.conn.queue(Respawn {
                    position: to_bedrock_position(position),
                    state: respawn_state::READY_TO_SPAWN,
                    entity_runtime_id: self.runtime_id,
                })?;
                self.conn.queue(PlayStatus {
                    status: play_status::PLAYER_SPAWN,
                })?;
                self.teleport(position, rotation)?;
                self.world_spawn(spawn_dimension, spawn)?;
            }
            ViewUpdate::ChangeDimension(change) => {
                self.assist.release(self.conn)?;
                // The client drops its chunks and entities; chunks of the new dimension are
                // held back until it reports the new level (`DIMENSION_CHANGE_DONE`) or a
                // timeout passes.
                for (&id, shown) in &self.entities {
                    if let ShownKind::Mob { display, .. } = &shown.kind {
                        display.retire(id, self.conn)?;
                    }
                }
                self.volumes.clear(self.conn)?;
                let previous = std::mem::replace(&mut self.dimension, change.dimension);
                let eye = to_bedrock_position(change.position);
                // Bedrock has only its three dimensions: a created world is shown as the one of
                // its environment. A client ignores a change to the dimension it is in, so a
                // move between two levels of the same Bedrock dimension passes through another
                // one first (what Geyser does).
                if previous != change.dimension
                    && previous.bedrock_id() == change.dimension.bedrock_id()
                {
                    self.conn.queue(ChangeDimension {
                        dimension: if change.dimension.bedrock_id() == 0 { 1 } else { 0 },
                        position: eye,
                        respawn: false,
                        loading_screen_id: None,
                    })?;
                }
                self.chunks = ChunkSender::with_requests(self.chunks.requests());
                if let Some(cache) = &mut self.blob_cache {
                    *cache = Default::default();
                }
                self.pistons = Default::default();
                self.frames.clear();
                self.assist.reset_actors();
                self.entities.clear();
                self.entity_flags.clear();
                self.last_sneaking = false;
                self.last_sprinting = false;
                self.breathing = true;
                self.publish_y = change.position.y.floor() as i32;
                self.center = change.position.chunk();
                self.conn.queue(ChangeDimension {
                    dimension: change.dimension.bedrock_id(),
                    position: eye,
                    respawn: !change.keep_data,
                    loading_screen_id: None,
                })?;
                if !change.keep_data {
                    self.conn.queue(Respawn {
                        position: eye,
                        state: respawn_state::READY_TO_SPAWN,
                        entity_runtime_id: self.runtime_id,
                    })?;
                    self.conn.queue(PlayStatus {
                        status: play_status::PLAYER_SPAWN,
                    })?;
                }
                let (pitch, yaw, _) = to_bedrock_rotation(change.rotation);
                self.last_position = eye;
                self.last_rotation = (pitch, yaw);
                self.predictions = prediction::History::default();
                self.teleport = Some(PendingTeleport {
                    target: change.position,
                    deadline: Instant::now() + TELEPORT_TIMEOUT,
                });
                self.world_spawn(change.spawn_dimension, change.spawn)?;
                self.dimension_ack_due = Some(Instant::now() + DIMENSION_ACK_TIMEOUT);
                self.publish()?;
            }
            ViewUpdate::GameMode(mode, flying) => {
                self.game_mode = mode;
                self.flying = flying;
                self.creative = mode == GameMode::Creative;
                self.inventory.set_creative(self.creative);
                self.conn.queue(SetPlayerGameType {
                    game_type: bedrock_mode(mode),
                })?;
                self.conn.queue(UpdatePlayerGameType {
                    game_type: bedrock_mode(mode),
                    player_unique_id: self.runtime_id as i64,
                    tick: 0,
                })?;
                self.conn.queue(UpdateAbilities {
                    data: ability_data_for(self.runtime_id as i64, mode, self.op, flying),
                })?;
                self.conn.queue(adventure_settings_for(mode))?;
            }
            ViewUpdate::Flying(flying) => {
                self.flying = flying;
            }
            ViewUpdate::WinGame { credits } => {
                if credits {
                    self.conn.queue(ShowCredits {
                        runtime_id: self.runtime_id,
                        state: credits_state::START,
                    })?;
                } else {
                    // Nothing to roll: ask for the respawn the finished credits would.
                    let _ = self.act(ClientAction::Respawn);
                }
            }
            ViewUpdate::Op(op) => {
                self.op = op;
                self.conn.queue(UpdateAbilities {
                    data: ability_data_for(self.runtime_id as i64, self.game_mode, op, self.flying),
                })?;
            }
            ViewUpdate::ItemUseFinished { item, drinks } => {
                self.conn.queue(ActorEvent {
                    entity_runtime_id: self.runtime_id,
                    event_type: actor_event::USE_ITEM,
                    event_data: 0,
                    fire_at_position: None,
                })?;
                // The slot has already changed to air or a remainder. It
                // might also have been the offhand rather than the selected slot.
                let used_item_id = items::bedrock_item(item).0.network_id;
                if used_item_id != 0 {
                    self.conn.queue(CompletedUsingItem {
                        used_item_id,
                        use_method: if drinks { use_item_method::CONSUME } else { use_item_method::EAT },
                    })?;
                }
            }
            // Block updates override the client's predictions. The client computes light.
            // The loop above handles inventory barriers.
            ViewUpdate::Synced(VIRTUAL_CLOSE_SYNC) => {
                if let Some(session_id) = self.virtual_screens.confirming.take() {
                    self.flush_stack_slots()?;
                    self.conn.queue(VirtualContainerClose::Confirmed { session_id })?;
                }
            }
            ViewUpdate::LightUpdate(_) | ViewUpdate::Synced(_) => {}
            ViewUpdate::FurnaceOptions { book, left_tab, filtering, layout } => {
                self.conn.queue(composter_bedrock_protocol::packets::SetPlayerFurnaceOptions {
                    furnace_type: book,
                    left_tab: i32::from(left_tab),
                    filtering,
                    layout: i32::from(layout),
                })?;
            }
            ViewUpdate::RecipeBookAdd { recipes, initial } => {
                for packet in self.recipe_book.update(recipes.into_iter().map(|(name, _)| name), true, initial) {
                    self.conn.queue(packet)?;
                }
            }
            ViewUpdate::EntityEffect { entity, effect } => {
                if let Some(effect_id) = crate::items::bedrock_effect_id(effect.effect) {
                    self.conn.queue(MobEffect {
                        entity_runtime_id: entity as u64,
                        event: MobEffect::ADD,
                        effect_id,
                        amplifier: i32::from(effect.amplifier),
                        particles: effect.show_particles,
                        duration: effect.duration,
                        tick: 0,
                        ambient: effect.ambient,
                    })?;
                }
            }
            ViewUpdate::EntityEffectRemoved { entity, effect } => {
                if let Some(effect_id) = crate::items::bedrock_effect_id(effect) {
                    self.conn.queue(MobEffect {
                        entity_runtime_id: entity as u64,
                        event: MobEffect::REMOVE,
                        effect_id,
                        ..MobEffect::default()
                    })?;
                }
            }
            // Java only: the pause screen links and resource packs have no Bedrock counterpart here.
            ViewUpdate::ServerLinks(_) | ViewUpdate::ResourcePack { .. } => {}
            ViewUpdate::RecipesChanged { .. } => {
                for packet in crate::crafting::crafting_data().iter() {
                    self.conn.queue(packet.clone())?;
                }
                for packet in self.recipe_book.sync(true) {
                    self.conn.queue(packet)?;
                }
            }
            ViewUpdate::PlaceGhostRecipe(_) => {}
            ViewUpdate::RecipeBookRemove(names) => {
                for packet in self.recipe_book.update(names, false, false) {
                    self.conn.queue(packet)?;
                }
            }
            // The attributes the Bedrock client models (movement, luck, knockback resistance) get
            // their effective value; its own sprint and effect modifiers apply on top.
            ViewUpdate::AttributeModifiers { attributes } => {
                let list: Vec<Attribute> = attributes
                    .iter()
                    .filter_map(|a| {
                        let name = a.bedrock_name()?;
                        let value = a.value() as f32;
                        let (min, max, default) = match name {
                            "minecraft:movement" => (0.0, f32::MAX, 0.1),
                            "minecraft:luck" => (-1024.0, 1024.0, 0.0),
                            _ => (0.0, 1.0, 0.0),
                        };
                        Some(Attribute::new(name, min, max, value, default))
                    })
                    .collect();
                if !list.is_empty() {
                    self.conn.queue(UpdateAttributes {
                        entity_runtime_id: self.runtime_id,
                        attributes: list,
                        tick: 0,
                    })?;
                }
            }
            // `Join` only comes first (handled during setup), `Disconnect` ends the loop in
            // the caller, and Java-only HUD elements (header/footer, sidebar, crack progress)
            // are ignored.
            _ => {}
        }
        Ok(())
    }

    fn world_spawn(&mut self, dimension: Dimension, (x, y, z): (i32, i32, i32)) -> Result<(), ConnError> {
        let spawn = composter_bedrock_protocol::codec::BlockPos { x, y, z };
        self.conn.queue(SetSpawnPosition {
            kind: 1,
            position: spawn,
            dimension: dimension.bedrock_id(),
            spawn,
        })?;
        Ok(())
    }

    /// `NetworkChunkPublisherUpdate`: the client keeps the chunks inside this area and drops the
    /// rest, which is how Bedrock unloads chunks.
    fn publish(&mut self) -> Result<(), ConnError> {
        self.conn.queue(NetworkChunkPublisherUpdate::new(
            BlockPos {
                x: self.center.x * 16 + 8,
                y: self.publish_y,
                z: self.center.z * 16 + 8,
            },
            u32::from(self.view_distance),
        ))
    }

    /// A server-initiated move the client must accept. Client movement that was sent before the
    /// client applied it is dropped until it acknowledges (`HANDLED_TELEPORT`) or reports a
    /// position near the target.
    fn teleport(
        &mut self,
        position: Position,
        rotation: composter_core::session::Rotation,
    ) -> Result<(), ConnError> {
        let eye = to_bedrock_position(position);
        let (pitch, yaw, head_yaw) = to_bedrock_rotation(rotation);
        self.conn.queue(MovePlayer {
            entity_runtime_id: self.runtime_id,
            position: eye,
            pitch,
            yaw,
            head_yaw,
            mode: move_mode::TELEPORT,
            on_ground: false,
            ridden_entity_runtime_id: 0,
            teleport: Some(TeleportData {
                cause: 0,
                source_entity_type: 0,
            }),
            tick: 0,
        })?;
        self.last_position = eye;
        self.last_rotation = (pitch, yaw);
        self.predictions = prediction::History::default();
        self.teleport = Some(PendingTeleport {
            target: position,
            deadline: Instant::now() + TELEPORT_TIMEOUT,
        });
        Ok(())
    }

    /// Sends the held back block updates: the changes of one sub-chunk go out as one
    /// `UpdateSubChunkBlocks` when there are at least [`BATCH_MIN`], else one by one.
    fn flush_blocks(&mut self) -> Result<(), ConnError> {
        use composter_bedrock_protocol::packets::{BlockChange, UpdateSubChunkBlocks, block_change_message};
        if self.block_batch.is_empty() {
            return Ok(());
        }
        let updates = std::mem::take(&mut self.block_batch);
        let key = |u: &UpdateBlock| (u.position.x >> 4, u.position.y >> 4, u.position.z >> 4);
        let mut groups: BTreeMap<(i32, i32, i32), usize> = BTreeMap::new();
        for update in &updates {
            *groups.entry(key(update)).or_default() += 1;
        }
        let mut batches: BTreeMap<(i32, i32, i32), UpdateSubChunkBlocks> = BTreeMap::new();
        for update in updates {
            let k = key(&update);
            if groups[&k] < BATCH_MIN {
                self.conn.queue(update)?;
                continue;
            }
            let batch = batches.entry(k).or_insert_with(|| UpdateSubChunkBlocks {
                position: composter_bedrock_protocol::codec::BlockPos {
                    x: k.0 * 16,
                    y: k.1 * 16,
                    z: k.2 * 16,
                },
                ..UpdateSubChunkBlocks::default()
            });
            let change = BlockChange {
                position: update.position,
                runtime_id: update.block_runtime_id,
                flags: update.flags,
                message_entity_id: 0,
                message_type: block_change_message::NONE,
            };
            if update.layer == 0 {
                batch.standard.push(change);
            } else {
                batch.extra.push(change);
            }
        }
        for (_, batch) in batches {
            self.conn.queue(batch)?;
        }
        Ok(())
    }

    /// `SubChunkRequest`: the sub-chunks of retained columns, as the vanilla server answers.
    fn sub_chunks(
        &mut self,
        request: &composter_bedrock_protocol::packets::SubChunkRequest,
    ) -> Result<(), ConnError> {
        use composter_bedrock_protocol::packets::{SubChunk, SubChunkEntry, sub_chunk_result};
        let answer = |entries| SubChunk {
            cache_enabled: false,
            dimension: request.dimension,
            center: request.center,
            entries,
        };
        if request.dimension != self.dimension.bedrock_id() {
            // An outdated request from before a dimension change.
            return self.conn.queue(answer(Vec::new()));
        }
        let [cx, cy, cz] = request.center;
        let mut entries = Vec::with_capacity(request.offsets.len());
        let mut lengths = vec![0; request.offsets.len()];
        for (&offset, length) in request.offsets.iter().zip(&mut lengths) {
            let at = ChunkPos {
                x: cx + i32::from(offset[0]),
                z: cz + i32::from(offset[2]),
            };
            let entry = match self.chunks.retained(at) {
                Some(chunk) => crate::chunk_encode::encode_sub_chunk_entry(
                    chunk,
                    self.dimension,
                    offset,
                    cy + i32::from(offset[1]),
                    length,
                )
                .map_err(|e| ConnError::Protocol(e.to_string()))?,
                None => SubChunkEntry {
                    offset,
                    result: sub_chunk_result::CHUNK_NOT_FOUND,
                    ..SubChunkEntry::default()
                },
            };
            entries.push(entry);
        }
        let mut packet = answer(entries);
        if let Some(cache) = &mut self.blob_cache {
            cache.sections(&mut packet, &lengths);
        }
        self.conn.queue(packet)
    }

    /// Bedrock has no MobEffect for Dolphin's Grace. Its prediction effect is keyed
    /// to this player's input tick; an explicit removal must also clear the boost.
    fn dolphin_boost(&mut self, duration: i32) -> Result<(), ConnError> {
        self.conn.queue(composter_bedrock_protocol::packets::MovementEffect {
            runtime_id: self.runtime_id,
            effect: composter_bedrock_protocol::packets::movement_effect::DOLPHIN_BOOST,
            duration: if duration < 0 { i32::MAX } else { duration },
            tick: self.last_input_tick,
        })
    }

    /// A worn armor piece that lost durability (`PlayerArmorDamage`). Slots 36 to 39 are feet,
    /// legs, chest and head.
    fn armor_damage(&mut self, slot: Slot, item: Option<&ItemStack>) -> Result<(), ConnError> {
        use composter_bedrock_protocol::packets::armor_slot;
        let Slot::Inventory(index @ 36..=39) = slot else {
            return Ok(());
        };
        let (Some((old, _)), Some(new)) = (self.inventory.item(Place::Slot(index)), item) else {
            return Ok(());
        };
        if old.item != new.item || new.damage <= old.damage {
            return Ok(());
        }
        let bedrock_slot = match index {
            36 => armor_slot::FEET,
            37 => armor_slot::LEGS,
            38 => armor_slot::TORSO,
            _ => armor_slot::HEAD,
        };
        let lost = i16::try_from(new.damage - old.damage).unwrap_or(i16::MAX);
        self.conn.queue(composter_bedrock_protocol::packets::PlayerArmorDamage {
            damage: vec![(bedrock_slot, lost)],
        })
    }

    /// The world clocks (`SyncWorldClocks`): the registry once, then the overworld clock state.
    fn sync_clocks(&mut self, day_time: i32, paused: bool) -> Result<(), ConnError> {
        use composter_bedrock_protocol::packets::{SyncWorldClocks, WorldClock, WorldClocksPayload};
        if !self.clocks_sent {
            self.clocks_sent = true;
            let clock = |id, name: &str, paused| WorldClock {
                id,
                name: name.to_owned(),
                time: day_time,
                paused,
                markers: Vec::new(),
            };
            self.conn.queue(SyncWorldClocks {
                payload: WorldClocksPayload::InitializeRegistry(vec![
                    clock(OVERWORLD_CLOCK, "minecraft:overworld", paused),
                    // The end has a fixed time of day.
                    clock(END_CLOCK, "minecraft:the_end", true),
                ]),
            })?;
        }
        self.conn.queue(SyncWorldClocks {
            payload: WorldClocksPayload::SyncState(vec![(OVERWORLD_CLOCK, day_time, paused)]),
        })
    }

    /// The unique id of the player a score holder name stands for, when that player is in view.
    fn identity_of(&self, holder: &str) -> Option<i64> {
        if holder == self.own_name {
            return Some(self.runtime_id as i64);
        }
        let (uuid, _) = self.players.iter().find(|(_, listed)| listed.name == holder)?;
        self.player_entities.get(uuid).map(|&entity| i64::from(entity))
    }

    /// Sets the values of a command soft enum on the client.
    fn send_soft_enum(&mut self, name: &str, values: Vec<String>) -> Result<(), ConnError> {
        self.conn.queue(composter_bedrock_protocol::packets::UpdateSoftEnum {
            name: name.to_owned(),
            values,
            update: composter_bedrock_protocol::packets::soft_enum_update::REPLACE,
        })
    }

    /// Keeps the objective and team names of the command suggestions current.
    fn update_soft_enums(
        &mut self,
        board: &composter_world::scoreboard::Scoreboard,
    ) -> Result<(), ConnError> {
        let names = [
            (
                crate::commands::OBJECTIVE_ENUM,
                board.objectives.iter().map(|o| o.name.clone()).collect::<Vec<_>>(),
            ),
            (
                crate::commands::TEAM_ENUM,
                board.teams.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
            ),
        ];
        for (name, values) in names {
            if self.board.soft_enums.get(name) != Some(&values) {
                self.send_soft_enum(name, values.clone())?;
                self.board.soft_enums.insert(name, values);
            }
        }
        Ok(())
    }

    /// Sends the difference between the scoreboard the client shows and `board`. Bedrock knows
    /// only the objectives that sit in a display slot, so the others, and teams, stay server side.
    fn apply_scoreboard(
        &mut self,
        board: &composter_world::scoreboard::Scoreboard,
    ) -> Result<(), ConnError> {
        let mut want_slots: BTreeMap<&'static str, (String, String, i32)> = BTreeMap::new();
        for (java_slot, bedrock_slot, sort) in [
            ("list", "list", 1),
            ("sidebar", "sidebar", 1),
            ("below_name", "belowname", 0),
        ] {
            let Some(name) = board.display.get(java_slot) else {
                continue;
            };
            let Some(objective) = board.objective(name) else {
                continue;
            };
            want_slots.insert(
                bedrock_slot,
                (name.clone(), objective.display_name.clone(), sort),
            );
        }
        let shown = |slots: &BTreeMap<&'static str, (String, String, i32)>, name: &str| {
            slots.values().any(|(n, ..)| n == name)
        };
        let old_slots = std::mem::take(&mut self.board.slots);
        for (slot, (name, ..)) in &old_slots {
            if want_slots.get(slot).is_none_or(|(n, ..)| n != name) && !shown(&want_slots, name) {
                self.conn.queue(RemoveObjective {
                    objective_name: name.clone(),
                })?;
                self.board.scores.retain(|(_, o), _| o != name);
            }
        }
        for (slot, entry) in &want_slots {
            if old_slots.get(slot) != Some(entry) {
                self.conn.queue(SetDisplayObjective {
                    display_slot: (*slot).to_owned(),
                    objective_name: entry.0.clone(),
                    display_name: entry.1.clone(),
                    criteria_name: "dummy".to_owned(),
                    sort_order: entry.2,
                })?;
            }
        }
        let mut want_scores: BTreeMap<(String, String), i32> = BTreeMap::new();
        for (holder, objectives) in &board.scores {
            for (objective, score) in objectives {
                if shown(&want_slots, objective) {
                    want_scores.insert((holder.clone(), objective.clone()), score.value);
                }
            }
        }
        let gone: Vec<ScoreEntry> = self
            .board
            .scores
            .iter()
            .filter(|(key, _)| !want_scores.contains_key(*key))
            .map(|((holder, objective), (value, id))| ScoreEntry {
                scoreboard_id: *id,
                objective_name: objective.clone(),
                score: *value,
                custom_name: holder.clone(),
                identity: None,
            })
            .collect();
        for e in &gone {
            self.board
                .scores
                .remove(&(e.custom_name.clone(), e.objective_name.clone()));
        }
        let mut set = Vec::new();
        let mut registrations = Vec::new();
        for (key, value) in want_scores {
            let known = self.board.scores.get(&key).copied();
            if known.is_some_and(|(v, _)| v == value) {
                continue;
            }
            let id = known.map_or_else(
                || {
                    self.board.next_id += 1;
                    self.board.next_id
                },
                |(_, id)| id,
            );
            let identity = self.identity_of(&key.0);
            if let Some(unique) = identity
                && self.board.identities.insert(id)
            {
                registrations.push((id, unique));
            }
            set.push(ScoreEntry {
                scoreboard_id: id,
                objective_name: key.1.clone(),
                score: value,
                custom_name: key.0.clone(),
                identity,
            });
            self.board.scores.insert(key, (value, id));
        }
        self.board.slots = want_slots;
        for chunk in gone.chunks(256) {
            self.conn.queue(SetScore {
                action_type: 1,
                entries: chunk.to_vec(),
            })?;
        }
        let cleared: Vec<(i64, i64)> = gone
            .iter()
            .filter(|e| self.board.identities.remove(&e.scoreboard_id))
            .map(|e| (e.scoreboard_id, 0))
            .collect();
        for (action, entries) in [
            (scoreboard_identity_action::CLEAR, cleared),
            (scoreboard_identity_action::REGISTER, registrations),
        ] {
            for chunk in entries.chunks(256) {
                self.conn.queue(SetScoreboardIdentity {
                    action,
                    entries: chunk.to_vec(),
                })?;
            }
        }
        for chunk in set.chunks(256) {
            self.conn.queue(SetScore {
                action_type: 0,
                entries: chunk.to_vec(),
            })?;
        }
        Ok(())
    }

    /// Shows a dialog as a form (see [`crate::dialogs`]); a dialog type without a form is dropped.
    fn show_dialog(&mut self, dialog: &composter_nbt::Tag) -> Result<(), ConnError> {
        let Some(built) = crate::dialogs::build(dialog) else {
            return Ok(());
        };
        // A few forms at most wait for an answer: the oldest are forgotten first.
        if self.dialogs.len() >= 8
            && let Some(oldest) = self.dialogs.keys().min().copied()
        {
            self.dialogs.remove(&oldest);
        }
        let id = self.next_dialog_form;
        self.next_dialog_form = self
            .next_dialog_form
            .checked_add(1)
            .unwrap_or(crate::dialogs::FORM_ID_BASE);
        // A dialog that stays open after its action (`after_action: none`) is kept to show again.
        self.dialogs
            .insert(id, (built.pending, built.reshow.then(|| dialog.clone())));
        self.conn.queue(composter_bedrock_protocol::packets::ModalFormRequest {
            form_id: id,
            json: built.json,
        })?;
        Ok(())
    }

    /// The answer to a dialog form: its action runs as a command of the player, opens another
    /// dialog or says a line.
    fn dialog_answer(
        &mut self,
        id: u32,
        response: Option<&str>,
    ) -> Result<Option<String>, ConnError> {
        let Some((pending, again)) = self.dialogs.remove(&id) else {
            return Ok(None);
        };
        let answered = response.is_some();
        let result = match crate::dialogs::respond(&pending, response) {
            Some(crate::dialogs::Outcome::Run(line)) => Ok(self.act(ClientAction::Command(line))),
            Some(crate::dialogs::Outcome::Open(reference)) => {
                if let Some(dialog) = crate::dialogs::resolve(&reference) {
                    self.show_dialog(&dialog)?;
                }
                Ok(None)
            }
            Some(crate::dialogs::Outcome::Say(line)) => {
                self.conn.queue(Text::raw(line))?;
                Ok(None)
            }
            None => Ok(None),
        };
        // The dialog stays open after an answer: the form comes back (not after closing it).
        if let (true, Some(dialog)) = (answered, again) {
            self.show_dialog(&dialog)?;
        }
        result
    }

    fn list_add(&mut self, entries: &[PlayerListEntry]) -> Result<(), ConnError> {
        // Each list packet is independently batchable, even when eight entries each carry
        // half a MiB of native appearance. Conn combines small packets up to its MTU budget.
        for entry in entries {
            let profile = &entry.profile;
            let display_name = entry
                .display_name
                .clone()
                .unwrap_or_else(|| profile.name.clone());
            let listed = Listed {
                unique_id: i64::from(entry.entity_id),
                name: display_name.clone(),
                game_mode: entry.game_mode,
                java_skin: if profile.bedrock_skin.is_none() { profile.skin.clone() } else { None },
            };
            self.send_list_skin(
                profile.uuid,
                listed.unique_id,
                &display_name,
                profile.bedrock_skin.as_deref(),
                profile.skin.as_deref(),
            )?;
            self.players.insert(profile.uuid, listed);
        }
        Ok(())
    }

    fn refresh_java_skins(&mut self) -> Result<(), ConnError> {
        let now = Instant::now();
        let mut due = Vec::new();
        self.skin_refresh.retain(|uuid, when| {
            if *when > now {
                true
            } else {
                due.push(*uuid);
                false
            }
        });
        for uuid in due {
            if !self.player_entities.contains_key(&uuid) {
                continue; // The entity left view before the delayed refresh.
            }
            if let Some(entry) = self.players.get(&uuid)
                && let Some(pixels) = entry.java_skin.clone()
            {
                let (id, name) = (entry.unique_id, entry.name.clone());
                tracing::debug!("refreshing Java appearance after Bedrock actor spawn");
                self.send_list_skin(uuid, id, &name, None, Some(&pixels))?;
            }
        }
        Ok(())
    }

    fn send_list_skin(
        &mut self,
        uuid: Uuid,
        unique_id: i64,
        display_name: &str,
        native: Option<&[u8]>,
        pixels: Option<&composter_core::session::Skin>,
    ) -> Result<(), ConnError> {
        let budget = self.conn.packet_budget().saturating_sub(display_name.len() + 128);
        let skin = wire_skin(uuid, native, pixels, budget, self.conn.version().game_version());
        tracing::debug!(native = native.is_some(), pixels = pixels.is_some(),
            width = skin.image_width, height = skin.image_height,
            fallback = skin.skin_id == "mcs:default", "sending listed player appearance");
        self.conn.queue(PlayerList::add(vec![PlayerListAdd {
            uuid,
            entity_unique_id: unique_id,
            username: display_name.to_owned(),
            xuid: String::new(),
            playfab_id: String::new(),
            platform_chat_id: String::new(),
            build_platform: -1,
            skin,
            teacher: false,
            host: false,
            sub_client: false,
            colour: 0xffc0_c0c0,
        }]))
    }

    /// Removes the parrots on the shoulders of a player entity.
    fn clear_shoulders(&mut self, entity_id: i32) -> Result<(), ConnError> {
        for (id, _) in self.shoulder_parrots.remove(&entity_id).unwrap_or_default() {
            self.conn.queue(RemoveActor {
                entity_unique_id: id,
            })?;
        }
        Ok(())
    }

    /// Shows the parrots on a player's shoulders as parrot actors riding the player. The first
    /// rider takes the first seat of the player's `minecraft:rideable` (x +0.4, the left
    /// shoulder), the second the other one; a lone right parrot therefore shows on the left
    /// (unverified: the seat choice of the client).
    fn set_shoulders(&mut self, entity_id: i32, sides: [Option<i32>; 2]) -> Result<(), ConnError> {
        let wanted: Vec<i32> = sides.into_iter().flatten().collect();
        let have: Vec<i32> = self
            .shoulder_parrots
            .get(&entity_id)
            .map(|v| v.iter().map(|(_, variant)| *variant).collect())
            .unwrap_or_default();
        if wanted == have {
            return Ok(());
        }
        self.clear_shoulders(entity_id)?;
        let at = self
            .entities
            .get(&entity_id)
            .map_or(self.last_position, |e| to_bedrock_feet(e.last_position));
        let mut shown = Vec::new();
        for (index, variant) in wanted.into_iter().enumerate() {
            let id = SHOULDER_PARROT_BASE + i64::from(entity_id) * 2 + index as i64;
            let mut metadata = EntityMetadata::new();
            metadata.set_flag(entity_flag::HAS_COLLISION, true);
            metadata.set(entity_data::VARIANT, MetadataValue::Int(variant));
            metadata.set(entity_data::WIDTH, MetadataValue::Float(0.5));
            metadata.set(entity_data::HEIGHT, MetadataValue::Float(0.9));
            self.conn.queue(AddActor {
                entity_unique_id: id,
                entity_runtime_id: id as u64,
                entity_type: "minecraft:parrot".to_owned(),
                position: at,
                velocity: Vec3::new(0.0, 0.0, 0.0),
                pitch: 0.0,
                yaw: 0.0,
                head_yaw: 0.0,
                body_yaw: 0.0,
                attributes: Vec::new(),
                metadata,
                properties: EntityProperties::default(),
                links: Vec::new(),
            })?;
            self.conn.queue(SetActorLink {
                ridden_entity_unique_id: i64::from(entity_id),
                rider_entity_unique_id: id,
                link_type: if index == 0 {
                    actor_link_type::RIDER
                } else {
                    actor_link_type::PASSENGER
                },
                immediate: true,
                rider_initiated: false,
                vehicle_angular_velocity: 0.0,
            })?;
            shown.push((id, variant));
        }
        if !shown.is_empty() {
            self.shoulder_parrots.insert(entity_id, shown);
        }
        Ok(())
    }

    fn player_metadata(&self, entity_id: i32) -> EntityMetadata {
        let mut flags = self.entity_flags.get(&entity_id).copied().unwrap_or_default();
        let own = entity_id as u64 == self.runtime_id;
        if own {
            flags.sneaking = self.last_sneaking;
            flags.sprinting = self.last_sprinting;
        }
        let mut metadata = flags.metadata();
        if own {
            metadata.set_flag(entity_flag::BREATHING, self.breathing);
            metadata.set_flag(entity_flag::HAS_COLLISION, self.game_mode != GameMode::Spectator);
        }
        metadata
    }

    /// Rewrite the whole flag field from the latest accepted state.
    fn send_entity_flags(&mut self, entity_id: i32) -> Result<(), ConnError> {
        self.conn.queue(SetActorData {
            entity_runtime_id: entity_id as u64,
            metadata: self.player_metadata(entity_id),
            properties: EntityProperties::default(),
            tick: 0,
        })?;
        Ok(())
    }

    fn entity_spawn(&mut self, spawn: &EntitySpawn) -> Result<(), ConnError> {
        match &spawn.kind {
            EntityKind::Player => {
                let uuid = spawn.uuid;
                let (name, mode) = match self.players.get(&uuid) {
                    Some(listed) => (listed.name.clone(), listed.game_mode),
                    // The core always announces the profile first; without it the client would not
                    // show the player at all.
                    None => {
                        tracing::warn!(%uuid, "entity spawn without a player list entry");
                        return Ok(());
                    }
                };
                let (pitch, yaw, head_yaw) = to_bedrock_rotation(spawn.rotation);
                let mut metadata = EntityMetadata::new();
                metadata.set_flag(entity_flag::BREATHING, true);
                metadata.set_flag(entity_flag::HAS_COLLISION, true);
                metadata.set_flag(entity_flag::HAS_GRAVITY, true);
                metadata.set(entity_data::SCALE, MetadataValue::Float(1.0));
                metadata.set(entity_data::WIDTH, MetadataValue::Float(PLAYER_WIDTH));
                metadata.set(entity_data::HEIGHT, MetadataValue::Float(PLAYER_HEIGHT));
                let id = i64::from(spawn.entity_id);
                self.player_entities.insert(uuid, spawn.entity_id);
                if self.players.get(&uuid).is_some_and(|e| e.java_skin.is_some()) {
                    // The initial list entry is required before AddPlayer; refresh once the
                    // client has installed the player actor that consumes its appearance.
                    self.skin_refresh.insert(uuid, Instant::now() + JAVA_SKIN_REFRESH_DELAY);
                }
                self.conn.queue(AddPlayer {
                    uuid,
                    username: name,
                    entity_runtime_id: spawn.entity_id as u64,
                    platform_chat_id: String::new(),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    pitch,
                    yaw,
                    head_yaw,
                    held_item: ItemInstance::default(),
                    game_type: bedrock_mode(mode),
                    metadata,
                    properties: EntityProperties::default(),
                    abilities: AbilityData::base(id, abilities_for(mode)),
                    links: Vec::new(),
                    device_id: String::new(),
                    build_platform: -1,
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Player {
                            armor: [None, None, None, None],
                        },
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::Item { stack } => {
                self.conn.queue(AddItemActor {
                    entity_unique_id: i64::from(spawn.entity_id),
                    entity_runtime_id: spawn.entity_id as u64,
                    item: items::to_instance(Some((stack.clone(), 0))),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    metadata: EntityMetadata::new(),
                    from_fishing: false,
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Item,
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::Special(special) => {
                use composter_core::session::SpecialKind;
                // Only the fangs and the leash knot have a Bedrock counterpart; displays, the
                // interaction and the item spawner stay invisible there.
                let entity_type = match special.kind {
                    SpecialKind::EvokerFangs => "minecraft:evocation_fang",
                    SpecialKind::LeashKnot => "minecraft:leash_knot",
                    _ => return Ok(()),
                };
                let (pitch, yaw, head_yaw) = to_bedrock_rotation(spawn.rotation);
                self.conn.queue(AddActor {
                    entity_unique_id: i64::from(spawn.entity_id),
                    entity_runtime_id: spawn.entity_id as u64,
                    entity_type: entity_type.to_owned(),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    pitch,
                    yaw,
                    head_yaw,
                    body_yaw: yaw,
                    attributes: Vec::new(),
                    metadata: EntityMetadata::new(),
                    properties: EntityProperties::default(),
                    links: Vec::new(),
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Projectile,
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::Hanging(hanging) => {
                use composter_core::session::HangingAppearance;
                match &hanging.kind {
                    HangingAppearance::Painting { variant } => {
                        self.conn
                            .queue(composter_bedrock_protocol::packets::AddPainting {
                                entity_unique_id: i64::from(spawn.entity_id),
                                entity_runtime_id: spawn.entity_id as u64,
                                position: Vec3::new(
                                    hanging.block_pos.x as f32,
                                    hanging.block_pos.y as f32,
                                    hanging.block_pos.z as f32,
                                ),
                                direction: crate::decor::painting_direction(hanging.facing),
                                title: crate::decor::painting_title(*variant),
                            })?;
                    }
                    HangingAppearance::Cushion { color } => {
                        // `minecraft:cushion` (behaviour pack `cushion.json`, experimental): a
                        // 0.999 x 0.249 seat whose `variant` is the dye colour (default 15).
                        let (pitch, yaw, head_yaw) = to_bedrock_rotation(spawn.rotation);
                        let mut metadata = EntityMetadata::new();
                        metadata.set_flag(entity_flag::HAS_COLLISION, true);
                        metadata.set(entity_data::VARIANT, MetadataValue::Int(i32::from(*color)));
                        metadata.set(entity_data::WIDTH, MetadataValue::Float(0.999));
                        metadata.set(entity_data::HEIGHT, MetadataValue::Float(0.249));
                        self.conn.queue(AddActor {
                            entity_unique_id: i64::from(spawn.entity_id),
                            entity_runtime_id: spawn.entity_id as u64,
                            entity_type: "minecraft:cushion".to_owned(),
                            position: to_bedrock_feet(spawn.position),
                            velocity: to_bedrock_velocity(spawn.velocity),
                            pitch,
                            yaw,
                            head_yaw,
                            body_yaw: yaw,
                            attributes: Vec::new(),
                            metadata,
                            properties: EntityProperties::default(),
                            links: Vec::new(),
                        })?;
                    }
                    HangingAppearance::ArmorStand(stand) => {
                        let (pitch, yaw, head_yaw) = to_bedrock_rotation(spawn.rotation);
                        self.conn.queue(AddActor {
                            entity_unique_id: i64::from(spawn.entity_id),
                            entity_runtime_id: spawn.entity_id as u64,
                            entity_type: "minecraft:armor_stand".to_owned(),
                            position: to_bedrock_feet(spawn.position),
                            velocity: to_bedrock_velocity(spawn.velocity),
                            pitch,
                            yaw,
                            head_yaw,
                            body_yaw: yaw,
                            attributes: Vec::new(),
                            metadata: armor_stand_metadata(stand),
                            properties: EntityProperties::default(),
                            links: Vec::new(),
                        })?;
                        for packet in armor_stand_equipment(spawn.entity_id, stand) {
                            match packet {
                                StandEquipment::Hand(p) => self.conn.queue(p)?,
                                StandEquipment::Armor(p) => self.conn.queue(p)?,
                            }
                        }
                    }
                    HangingAppearance::ItemFrame {
                        glow,
                        item,
                        rotation,
                        ..
                    } => {
                        let frame = crate::decor::ShownFrame {
                            pos: hanging.block_pos,
                            facing: hanging.facing,
                            glow: *glow,
                            item: item.clone(),
                            rotation: *rotation,
                        };
                        if self.chunks.sent(frame_chunk(frame.pos)) {
                            for packet in crate::decor::frame_packets(&frame) {
                                self.conn.queue(packet)?;
                            }
                        }
                        self.frames.insert(spawn.entity_id, frame);
                    }
                }
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Hanging,
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::Vehicle(vehicle) => {
                let (pitch, yaw, head_yaw) = to_bedrock_rotation(spawn.rotation);
                let short = vehicle.name.trim_start_matches("minecraft:");
                let (entity_type, variant) = if short.ends_with("_boat") || short.ends_with("_raft")
                {
                    // Bedrock numbers the woods differently from the registry order here.
                    let variant = match vehicle.boat_variant {
                        0..=6 => vehicle.boat_variant,
                        7 => 8,
                        8 => 9,
                        _ => 7,
                    };
                    (
                        if short.contains("chest") {
                            "minecraft:chest_boat"
                        } else {
                            "minecraft:boat"
                        },
                        Some(i32::from(variant)),
                    )
                } else if short == "furnace_minecart" {
                    // Bedrock has no furnace minecart.
                    ("minecraft:minecart", None)
                } else {
                    (vehicle.name, None)
                };
                let mut metadata = EntityMetadata::new();
                if let Some(variant) = variant {
                    metadata.set(entity_data::VARIANT, MetadataValue::Int(variant));
                }
                self.conn.queue(AddActor {
                    entity_unique_id: i64::from(spawn.entity_id),
                    entity_runtime_id: spawn.entity_id as u64,
                    entity_type: entity_type.to_owned(),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    pitch,
                    yaw,
                    head_yaw,
                    body_yaw: yaw,
                    attributes: Vec::new(),
                    metadata,
                    properties: EntityProperties::default(),
                    links: Vec::new(),
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Projectile,
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::AreaEffectCloud { radius, visual, .. } => {
                self.conn.queue(AddActor {
                    entity_unique_id: i64::from(spawn.entity_id),
                    entity_runtime_id: spawn.entity_id as u64,
                    entity_type: "minecraft:area_effect_cloud".to_owned(),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    pitch: 0.0,
                    yaw: 0.0,
                    head_yaw: 0.0,
                    body_yaw: 0.0,
                    attributes: Vec::new(),
                    metadata: cloud_metadata(*radius, Some(visual)),
                    properties: EntityProperties::default(),
                    links: Vec::new(),
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Projectile,
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::Lightning => {
                self.conn.queue(AddActor {
                    entity_unique_id: i64::from(spawn.entity_id),
                    entity_runtime_id: spawn.entity_id as u64,
                    entity_type: "minecraft:lightning_bolt".to_owned(),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    pitch: 0.0,
                    yaw: 0.0,
                    head_yaw: 0.0,
                    body_yaw: 0.0,
                    attributes: Vec::new(),
                    metadata: EntityMetadata::new(),
                    properties: EntityProperties::default(),
                    links: Vec::new(),
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Projectile,
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::Projectile { kind, owner, .. } => {
                let (pitch, yaw, head_yaw) = to_bedrock_rotation(spawn.rotation);
                let mut metadata = EntityMetadata::new();
                metadata.set(entity_data::OWNER, MetadataValue::Long(i64::from(*owner)));
                self.conn.queue(AddActor {
                    entity_unique_id: i64::from(spawn.entity_id),
                    entity_runtime_id: spawn.entity_id as u64,
                    entity_type: kind.bedrock_name().to_owned(),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    pitch,
                    yaw,
                    head_yaw,
                    body_yaw: yaw,
                    attributes: Vec::new(),
                    metadata,
                    properties: EntityProperties::default(),
                    links: Vec::new(),
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Projectile,
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::EndCrystal {
                beam_target,
                show_bottom,
            } => {
                self.conn.queue(AddActor {
                    entity_unique_id: i64::from(spawn.entity_id),
                    entity_runtime_id: spawn.entity_id as u64,
                    entity_type: "minecraft:ender_crystal".to_owned(),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    pitch: 0.0,
                    yaw: 0.0,
                    head_yaw: 0.0,
                    body_yaw: 0.0,
                    attributes: Vec::new(),
                    metadata: crystal_metadata(*show_bottom, *beam_target),
                    properties: EntityProperties::default(),
                    links: Vec::new(),
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Projectile,
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::FallingBlock { state } => {
                let mut metadata = EntityMetadata::new();
                // `EntityDataKeyVariant`: the runtime id of the block that falls.
                metadata.set(
                    entity_data::VARIANT,
                    MetadataValue::Int(java_state_to_bedrock(state.0) as i32),
                );
                metadata.set_flag(entity_flag::HAS_COLLISION, true);
                self.conn.queue(AddActor {
                    entity_unique_id: i64::from(spawn.entity_id),
                    entity_runtime_id: spawn.entity_id as u64,
                    entity_type: "minecraft:falling_block".to_owned(),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    pitch: 0.0,
                    yaw: 0.0,
                    head_yaw: 0.0,
                    body_yaw: 0.0,
                    attributes: Vec::new(),
                    metadata,
                    properties: EntityProperties::default(),
                    links: Vec::new(),
                })?;
                self.falling_blocks.insert(spawn.entity_id);
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Projectile,
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::PrimedTnt { fuse } => {
                let mut metadata = EntityMetadata::new();
                metadata.set(entity_data::FUSE_TIME, MetadataValue::Int(*fuse));
                metadata.set_flag(entity_flag::IGNITED, true);
                metadata.set_flag(entity_flag::HAS_COLLISION, true);
                self.conn.queue(AddActor {
                    entity_unique_id: i64::from(spawn.entity_id),
                    entity_runtime_id: spawn.entity_id as u64,
                    entity_type: "minecraft:tnt".to_owned(),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    pitch: 0.0,
                    yaw: 0.0,
                    head_yaw: 0.0,
                    body_yaw: 0.0,
                    attributes: Vec::new(),
                    metadata,
                    properties: EntityProperties::default(),
                    links: Vec::new(),
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Projectile,
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::ExperienceOrb { value } => {
                let (pitch, yaw, head_yaw) = to_bedrock_rotation(spawn.rotation);
                let mut metadata = EntityMetadata::new();
                // `EntityDataKeyValue`: the points select the size of the orb.
                metadata.set(entity_data::VALUE, MetadataValue::Int(*value));
                self.conn.queue(AddActor {
                    entity_unique_id: i64::from(spawn.entity_id),
                    entity_runtime_id: spawn.entity_id as u64,
                    entity_type: "minecraft:xp_orb".to_owned(),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    pitch,
                    yaw,
                    head_yaw,
                    body_yaw: yaw,
                    attributes: Vec::new(),
                    metadata,
                    properties: EntityProperties::default(),
                    links: Vec::new(),
                })?;
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::ExperienceOrb,
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
            EntityKind::Mob(mob) => {
                let display = crate::actor_properties::Display::new(mob);
                let Some(name) = composter_data::entities::bedrock_mob_name(mob.kind) else {
                    return Ok(());
                };
                let (pitch, yaw, head_yaw) = to_bedrock_rotation(spawn.rotation);
                self.conn.queue(AddActor {
                    entity_unique_id: i64::from(spawn.entity_id),
                    entity_runtime_id: spawn.entity_id as u64,
                    entity_type: name.to_owned(),
                    position: to_bedrock_feet(spawn.position),
                    velocity: to_bedrock_velocity(spawn.velocity),
                    pitch,
                    yaw,
                    head_yaw,
                    body_yaw: yaw,
                    attributes: vec![ActorAttribute {
                        name: "minecraft:health".to_owned(),
                        min: 0.0,
                        max: mob.max_health,
                        value: mob.health,
                    }],
                    metadata: mob_metadata(mob.clone()),
                    properties: display.initial(),
                    links: Vec::new(),
                })?;
                if let Some(npc) = &mob.npc {
                    self.assist.merchant(self.conn, spawn.entity_id, npc, mob.baby)?;
                }
                self.entities.insert(
                    spawn.entity_id,
                    ShownEntity {
                        kind: ShownKind::Mob {
                            display,
                            actor_type: crate::actor_types::actor_type(name),
                            baby: mob.baby,
                            look: (
                                mob.size,
                                mob.climbing,
                                mob.burning,
                                mob.pose,
                                frozen_step(mob.ticks_frozen),
                            ),
                            creeper: mob.creeper,
                            npc: mob.npc,
                            name: (mob.custom_name.clone(), mob.name_visible),
                            armor: [None, None, None, None],
                        },
                        last_position: spawn.position,
                        last_on_ground: false,
                    },
                );
            }
        }
        if spawn.custom_name.is_some() || spawn.name_visible {
            self.send_entity_name(spawn.entity_id, spawn.custom_name.as_ref(), spawn.name_visible)?;
        }
        Ok(())
    }

    /// `Entity.DATA_CUSTOM_NAME` of an actor that is not a mob or an armor stand as the Bedrock name tag. Players,
    /// mobs (their own state carries the name) and item frames (drawn as blocks, no actor) are left out.
    fn send_entity_name(
        &mut self,
        entity_id: i32,
        name: Option<&composter_nbt::Tag>,
        visible: bool,
    ) -> Result<(), ConnError> {
        let named = self
            .entities
            .get(&entity_id)
            .is_some_and(|e| !matches!(e.kind, ShownKind::Player { .. } | ShownKind::Mob { .. }));
        if !named || self.frames.contains_key(&entity_id) {
            return Ok(());
        }
        let mut metadata = EntityMetadata::new();
        write_name_tag(&mut metadata, name, visible);
        self.conn.queue(SetActorData {
            entity_runtime_id: entity_id as u64,
            metadata,
            properties: EntityProperties::default(),
            tick: 0,
        })?;
        Ok(())
    }

    /// Sends the next batch of chunks.
    fn pump_chunks(&mut self) -> Result<(), ConnError> {
        self.flush_blocks()?;
        for packet in self.pistons.advance(Instant::now()) {
            self.conn.queue(packet)?;
        }
        if let Some(due) = self.dimension_ack_due {
            if Instant::now() < due {
                return Ok(());
            }
            self.dimension_ack_due = None;
        }
        let requests = self.chunks.requests();
        for chunk in self.chunks.next_batch() {
            let encoded = if requests {
                crate::chunk_encode::encode_request_chunk(&chunk, self.dimension)
            } else {
                encode_chunk_in(&chunk, self.dimension)
            };
            match encoded {
                Ok(mut packet) => {
                    if let Some(cache) = &mut self.blob_cache {
                        cache.column(&mut packet);
                    }
                    self.conn.queue(packet)?;
                    self.volumes.load(self.conn, self.dimension, chunk.pos)?;
                    for packet in self.pistons.snapshot(&chunk, true, |p| self.chunks.sent(p)) {
                        self.conn.queue(packet)?;
                    }
                    for frame in self
                        .frames
                        .values()
                        .filter(|f| frame_chunk(f.pos) == chunk.pos)
                    {
                        for packet in crate::decor::frame_packets(frame) {
                            self.conn.queue(packet)?;
                        }
                    }
                }
                Err(error) => {
                    tracing::error!(%error, x = chunk.pos.x, z = chunk.pos.z, "cannot encode chunk")
                }
            }
        }
        Ok(())
    }
}

fn hit_animations(target: u64, critical: bool, magic: bool) -> Vec<Animate> {
    [(critical, animate_action::CRITICAL_HIT, 55.0),
     (magic, animate_action::MAGIC_CRITICAL_HIT, 15.0)]
        .into_iter()
        .filter_map(|(enabled, action, data)| enabled.then_some(Animate {
            action, entity_runtime_id: target, data, swing_source: None, hand: 0,
        }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_effects_use_target_and_bedrock_particle_counts() {
        assert_eq!(map_sound_name("minecraft:entity.player.attack.crit"), Some("game.player.attack.critical"));
        assert_eq!(map_sound_name("minecraft:entity.player.attack.strong"), Some("game.player.attack.strong"));
        assert_eq!(map_sound_name("minecraft:entity.player.attack.nodamage"), Some("game.player.attack.nodamage"));
        let animations = hit_animations(42, true, true);
        assert_eq!(animations.len(), 2);
        assert_eq!((animations[0].entity_runtime_id, animations[0].action, animations[0].data), (42, animate_action::CRITICAL_HIT, 55.0));
        assert_eq!((animations[1].entity_runtime_id, animations[1].action, animations[1].data), (42, animate_action::MAGIC_CRITICAL_HIT, 15.0));
        assert!(hit_animations(42, false, false).is_empty());
    }


    #[test]
    fn boss_bar_white_skips_rebecca_purple() {
        use composter_core::session::BossBarColor as C;
        let wire: Vec<u32> = [C::Pink, C::Blue, C::Red, C::Green, C::Yellow, C::Purple, C::White]
            .into_iter()
            .map(boss_color)
            .collect();
        assert_eq!(wire, [0, 1, 2, 3, 4, 5, 7]);
    }

    #[test]
    fn cracks_start_update_and_stop_per_breaker() {
        let mut cracks = HashMap::new();
        let (a, b) = (composter_world::BlockPos::new(1, 64, 2), composter_world::BlockPos::new(5, 64, 5));
        let t0 = Instant::now();
        let kinds = |events: &[LevelEvent]| events.iter().map(|e| e.event_type).collect::<Vec<_>>();
        let first = crack_events(&mut cracks, 7, a, Some(0), t0);
        assert_eq!(kinds(&first), [level_event::BLOCK_START_BREAK]);
        assert_eq!(first[0].position, Vec3::new(1.5, 64.5, 2.5));
        let later = t0 + std::time::Duration::from_millis(200);
        let next = crack_events(&mut cracks, 7, a, Some(1), later);
        assert_eq!(kinds(&next), [level_event::BLOCK_UPDATE_BREAK]);
        // 4 ticks per stage: 65535 / 40.
        assert_eq!(next[0].data, crack_rate(4.0));
        // Another block: the old crack stops first.
        let moved = crack_events(&mut cracks, 7, b, Some(0), later);
        assert_eq!(kinds(&moved), [level_event::BLOCK_STOP_BREAK, level_event::BLOCK_START_BREAK]);
        assert_eq!(moved[0].position, Vec3::new(1.5, 64.5, 2.5));
        let stop = crack_events(&mut cracks, 7, b, None, later);
        assert_eq!(kinds(&stop), [level_event::BLOCK_STOP_BREAK]);
        assert!(cracks.is_empty());
    }
    #[test]
    fn held_mining_starts_the_next_block_without_restarting_the_current_one() {
        let mut target = None;
        let a = BlockPos { x: 1, y: -61, z: 0 };
        let b = BlockPos { x: 2, ..a };
        assert!(matches!(mining_action(&mut target, false, player_action::START_BREAK, a, 1),
            Some(ClientAction::DigStart { pos, .. }) if pos == core_pos(a)));
        assert!(mining_action(&mut target, false, player_action::CONTINUE_DESTROY_BLOCK, a, 1).is_none());
        assert!(matches!(mining_action(&mut target, false, player_action::PREDICT_DESTROY_BLOCK, a, -1),
            Some(ClientAction::DigFinish { pos, .. }) if pos == core_pos(a)));
        assert!(matches!(mining_action(&mut target, false, player_action::CONTINUE_DESTROY_BLOCK, b, 1),
            Some(ClientAction::DigStart { pos, .. }) if pos == core_pos(b)));
        assert!(mining_action(&mut target, false, player_action::CONTINUE_DESTROY_BLOCK, b, 1).is_none());
        assert!(matches!(mining_action(&mut target, false, player_action::STOP_BREAK, a, 1),
            Some(ClientAction::DigCancel { pos }) if pos == core_pos(a)));
        assert_eq!(target, Some(b));
    }

    #[test]
    fn crack_rate_is_65535_over_the_break_time() {
        assert_eq!(crack_rate(4.0), 65535 / 40);
        assert_eq!(crack_rate(0.0), 65535);
        assert!(crack_rate(100.0) < crack_rate(1.0));
    }

    #[test]
    fn chat_characters() {
        assert!(is_allowed_chat("hello, world! \u{e9}"));
        assert!(!is_allowed_chat("bad \u{a7}c colour"));
        assert!(!is_allowed_chat("new\nline"));
        assert!(!is_allowed_chat("del\u{7f}"));
    }

    #[test]
    fn sculk_charge_uses_bedrock_face_order_and_distinguishes_pop() {
        let pos = composter_world::BlockPos::new(1, -60, 3);
        for (java, bedrock) in [1i16, 2, 16, 4, 8, 32].into_iter().enumerate() {
            let event = sculk_event(pos, (3 << 6) | (1 << java));
            assert_eq!(event.event_type, 2037);
            assert_eq!(event.data.get("facing"), Some(&composter_nbt::Tag::Short(bedrock)));
            assert_eq!(event.data.get("charge"), Some(&composter_nbt::Tag::Short(3)));
        }
        let pop = sculk_event(pos, 0);
        assert_eq!(pop.event_type, 2038);
        assert_eq!(pop.data.get_i32("y"), Some(-60));
        assert!(pop.data.get("facing").is_none() && pop.data.get("charge").is_none());
    }

    #[test]
    fn mob_metadata_uses_the_protocol_keys() {
        let mob = MobState {
            kind: composter_data::entities::id("minecraft:slime").unwrap(),
            health: 4.0,
            max_health: 4.0,
            baby: false,
            chicken_variant: None,
            size: 4,
            climbing: false,
            burning: true,
            ticks_frozen: 0,
            invisible: false,
            glowing: false,
            creeper: None,
            dragon_phase: None,
            npc: None,
            pose: Default::default(),
            custom_name: None,
            name_visible: false,
        };
        let metadata = mob_metadata(mob);
        assert_eq!(
            metadata.get(entity_data::SCALE),
            Some(&MetadataValue::Float(4.0))
        );
        assert_eq!(
            metadata.get(entity_data::VARIANT),
            Some(&MetadataValue::Int(4))
        );
        let Some(MetadataValue::Long(flags)) = metadata.get(entity_data::FLAGS) else {
            panic!("flags are always sent");
        };
        assert_eq!(
            *flags,
            (1 << entity_flag::HAS_COLLISION) | (1 << entity_flag::ON_FIRE)
        );
    }

    #[test]
    fn custom_names_become_the_name_tag_and_its_visibility() {
        fn plain_mob(name: &str) -> MobState {
            MobState {
                kind: composter_data::entities::id(name).unwrap(),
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
        let mut named = plain_mob("minecraft:cow");
        named.custom_name = Some(composter_nbt::Tag::String("Dinnerbone".into()));
        let metadata = mob_metadata(named.clone());
        assert_eq!(
            metadata.get(entity_data::NAME),
            Some(&MetadataValue::String("Dinnerbone".into()))
        );
        assert_eq!(metadata.get(entity_data::ALWAYS_SHOW_NAME_TAG), Some(&MetadataValue::Byte(0)));
        let flags = |m: &EntityMetadata| match m.get(entity_data::FLAGS) {
            Some(MetadataValue::Long(f)) => *f,
            other => panic!("flags are always sent, got {other:?}"),
        };
        assert_ne!(flags(&metadata) & (1 << entity_flag::CAN_SHOW_NAME), 0);
        assert_eq!(flags(&metadata) & (1 << entity_flag::ALWAYS_SHOW_NAME), 0);
        named.name_visible = true;
        let visible = mob_metadata(named);
        assert_eq!(visible.get(entity_data::ALWAYS_SHOW_NAME_TAG), Some(&MetadataValue::Byte(1)));
        assert_ne!(flags(&visible) & (1 << entity_flag::ALWAYS_SHOW_NAME), 0);
        // Translatable names (the killer bunny) are resolved to text; an unnamed mob clears the tag.
        let mut bunny = plain_mob("minecraft:rabbit");
        bunny.custom_name = Some(composter_nbt::Tag::Compound(
            composter_nbt::Compound::new().with("translate", "entity.minecraft.killer_bunny"),
        ));
        assert_eq!(
            mob_metadata(bunny).get(entity_data::NAME),
            Some(&MetadataValue::String("The Killer Bunny".into()))
        );
        let plain = mob_metadata(plain_mob("minecraft:cow"));
        assert_eq!(plain.get(entity_data::NAME), Some(&MetadataValue::String(String::new())));
        assert_eq!(flags(&plain) & (1 << entity_flag::CAN_SHOW_NAME), 0);
    }

    #[test]
    fn shield_flag_lives_in_the_second_bit_field() {
        let metadata = EntityFlagBits {
            blocking: true,
            ..Default::default()
        }
        .metadata();
        assert_eq!(
            metadata.get(entity_data::FLAGS_EXTENDED),
            Some(&MetadataValue::Long(1 << 8))
        );
    }

    fn state(name: &str, props: &[(&str, &str)]) -> composter_world::BlockState {
        let s = composter_data::blocks::state_from_properties(name, props).unwrap();
        composter_world::BlockState(s.0)
    }

    #[test]
    fn block_changes_always_set_the_liquid_layer() {
        let pos = composter_world::BlockPos { x: 1, y: 70, z: -3 };
        let (water, air) = (water_layer_block(), air_block());
        let wet = state(
            "minecraft:oak_stairs",
            &[("waterlogged", "true"), ("facing", "south")],
        );
        let dry = state("minecraft:oak_stairs", &[("waterlogged", "false")]);
        // dry -> waterlogged: layer 1 gets water, layer 0 the stairs.
        let [liquid, block] = block_updates(pos, wet);
        assert_eq!((liquid.layer, liquid.block_runtime_id), (1, water));
        assert_eq!(
            (block.layer, block.block_runtime_id),
            (0, java_state_to_bedrock(wet.0))
        );
        assert_eq!(liquid.position, block.position);
        // waterlogged -> dry (or broken to air): layer 1 is cleared again.
        for next in [dry, composter_world::BlockState::AIR] {
            let [liquid, block] = block_updates(pos, next);
            assert_eq!((liquid.layer, liquid.block_runtime_id), (1, air));
            assert_eq!(block.block_runtime_id, java_state_to_bedrock(next.0));
        }
        // Kelp is submerged by definition.
        let [liquid, _] = block_updates(pos, state("minecraft:kelp", &[]));
        assert_eq!(liquid.block_runtime_id, water);
    }

    #[test]
    fn teleport_flag_follows_the_distance() {
        let at = |x: f64, y: f64| Position { x, y, z: 0.0 };
        assert!(!is_teleport_move(at(0.0, 0.0), at(0.4, 0.0)), "walking");
        assert!(!is_teleport_move(at(0.0, 80.0), at(0.0, 76.0)), "falling");
        assert!(!is_teleport_move(at(0.0, 0.0), at(7.9, 0.0)));
        assert!(is_teleport_move(at(0.0, 0.0), at(8.0, 0.0)));
        assert!(is_teleport_move(at(0.0, 0.0), at(0.0, 100.0)));
    }

    #[test]
    fn native_skin_uses_humanoid_fallback_only_when_over_peer_budget() {
        let mut skin = default_skin();
        skin.cape_width = 256;
        skin.cape_height = 256;
        skin.cape_data = vec![1; 256 * 256 * 4];
        let bytes = skin.to_bytes();
        let pixels = signable_pixels(Some(&skin));
        let uuid = Uuid::from_u128(1);
        assert_eq!(
            wire_skin(uuid, Some(&bytes), pixels.as_deref(), bytes.len(), "1.26.70"),
            skin
        );
        let small = wire_skin(uuid, Some(&bytes), pixels.as_deref(), 170_000, "1.26.70");
        assert!(small.cape_data.is_empty());
        assert_eq!(small.image_data, skin.image_data);
    }
}

#[cfg(test)]
mod interaction_tests {
    use super::*;

    #[test]
    fn faces_follow_the_core_order() {
        let faces = [
            Face::Down,
            Face::Up,
            Face::North,
            Face::South,
            Face::West,
            Face::East,
        ];
        for (i, face) in faces.iter().enumerate() {
            assert_eq!(face_from_bedrock(i as i32), Some(*face));
        }
        assert_eq!(face_from_bedrock(-1), None);
        assert_eq!(face_from_bedrock(6), None);
        assert_eq!(face_from_bedrock(i32::MAX), None);
    }

    #[test]
    fn item_moves_suppress_tiny_sliding_steps() {
        let a = Position {
            x: 1.0,
            y: 64.0,
            z: 2.0,
        };
        let tiny = Position {
            x: 1.005,
            y: 64.0,
            z: 2.005,
        };
        assert!(!should_send_item_move(a, tiny, true, true));
        // Landing/leaving ground always sends.
        assert!(should_send_item_move(a, tiny, false, true));
        // Crossing the threshold sends.
        let moved = Position {
            x: 1.04,
            y: 64.0,
            z: 2.0,
        };
        assert!(should_send_item_move(a, moved, true, true));
        // Teleports always send.
        let far = Position {
            x: 20.0,
            y: 64.0,
            z: 2.0,
        };
        assert!(should_send_item_move(a, far, true, true));
    }

    #[test]
    fn sound_mapping_translates_known_java_sounds() {
        assert_eq!(
            map_sound_name("minecraft:entity.item.pickup"),
            Some("random.pop")
        );
        assert_eq!(map_sound_name("block.chest.open"), Some("random.chestopen"));
        assert_eq!(map_sound_name("minecraft:unknown.sound.xyz"), None);
    }
}

#[cfg(test)]
mod sync_tests {
    use super::*;

    #[test]
    fn cloud_particle_actor_updates_have_bedrock_ids_and_typed_fields_in_both_revisions() {
        use composter_bedrock_protocol::packets::Packet;
        let mut visual = composter_core::session::CloudVisual {
            waiting: true,
            particle_id: composter_data::particles::find("entity_effect").unwrap().id,
            particle_options: vec![0xff, 0x10, 0x20, 0x30],
        };
        let metadata = cloud_metadata(3.25, Some(&visual));
        assert_eq!(metadata.get(61), Some(&MetadataValue::Float(3.25)));
        assert_eq!(metadata.get(62), Some(&MetadataValue::Int(1)));
        assert_eq!(metadata.get(63), Some(&MetadataValue::Int(32)));
        assert_eq!(metadata.get(8), Some(&MetadataValue::Int(0xff10_2030_u32 as i32)));
        visual.particle_id = composter_data::particles::find("dust").unwrap().id;
        visual.waiting = false;
        visual.particle_options.extend(1.5_f32.to_be_bytes());
        let dust = cloud_metadata(3.0, Some(&visual));
        assert_eq!(dust.get(62), Some(&MetadataValue::Int(0)));
        assert_eq!(dust.get(63), Some(&MetadataValue::Int(11)));
        let radius = cloud_metadata(2.5, None);
        assert_eq!(radius.0, [(61, MetadataValue::Float(2.5))]);
        for data in [metadata, dust, radius] {
            let update = Packet::SetActorData(SetActorData {
                entity_runtime_id: 100,
                metadata: data,
                properties: EntityProperties::default(),
                tick: 0,
            });
            for version in [ProtocolVersion::V2225, ProtocolVersion::V2259] {
                let bytes = update.encode(version).unwrap();
                assert_eq!(Packet::decode_strict(&bytes, version).unwrap().1, update);
            }
        }
    }

    fn state(name: &str) -> MobState {
        MobState {
            kind: composter_data::entities::id(name).unwrap(),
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
    fn powder_snow_freezing_is_a_share_of_140_ticks() {
        assert_eq!(freezing_strength(0), 0.0);
        assert_eq!(freezing_strength(70), 0.5);
        assert_eq!(freezing_strength(500), 1.0);
        assert_eq!(freezing_strength(-3), 0.0);
        let mut mob = state("minecraft:zombie");
        mob.ticks_frozen = 140;
        assert_eq!(
            mob_metadata(mob).get(entity_data::FREEZING_EFFECT_STRENGTH),
            Some(&MetadataValue::Float(1.0))
        );
    }

    #[test]
    fn goat_and_allay_flags_use_the_bedrock_keys() {
        let mut goat = state("minecraft:goat");
        goat.pose.goat = Some((true, true, false));
        goat.pose.ramming = true;
        let metadata = mob_metadata(goat);
        assert_eq!(metadata.get(entity_data::VARIANT), Some(&MetadataValue::Int(1)));
        assert_eq!(metadata.get(entity_data::GOAT_HORN_COUNT), Some(&MetadataValue::Int(1)));
        let Some(MetadataValue::Long(extended)) = metadata.get(entity_data::FLAGS_EXTENDED) else {
            panic!("ram attack is flag 97");
        };
        assert_ne!(extended & (1 << (entity_flag::RAM_ATTACK - 64)), 0);

        let mut allay = state("minecraft:allay");
        allay.pose.dancing = true;
        let Some(MetadataValue::Long(flags)) = mob_metadata(allay).get(entity_data::FLAGS).cloned()
        else {
            panic!("flags");
        };
        assert_ne!(flags & (1 << entity_flag::DANCING), 0);
    }

    #[test]
    fn a_warden_pose_sets_extended_flags_not_the_first_word() {
        let mut warden = state("minecraft:warden");
        warden.pose.warden_pose = 14;
        let metadata = mob_metadata(warden);
        let Some(MetadataValue::Long(extended)) = metadata.get(entity_data::FLAGS_EXTENDED) else {
            panic!("digging is flag 106");
        };
        assert_ne!(extended & (1 << (entity_flag::DIGGING - 64)), 0);
        let Some(MetadataValue::Long(flags)) = metadata.get(entity_data::FLAGS) else {
            panic!("flags");
        };
        // Bit 42 would be `DIGGING % 64`: the old behaviour wrote the flag into the wrong word.
        assert_eq!(flags & (1 << (entity_flag::DIGGING % 64)), 0);
    }

    #[test]
    fn stop_sound_names_follow_the_play_mapping() {
        assert_eq!(bedrock_sound_name("minecraft:entity.item.pickup").as_deref(), Some("random.pop"));
        assert_eq!(bedrock_sound_name("minecraft:music_disc.13").as_deref(), Some("record.13"));
        assert_eq!(bedrock_sound_name("minecraft:entity.unmapped_thing"), None);
    }

    #[test]
    fn frozen_steps_are_coarse() {
        assert_eq!(frozen_step(0), 0);
        assert_eq!(frozen_step(4), 0);
        assert_eq!(frozen_step(5), 1);
        assert_eq!(frozen_step(999), 28);
    }
}
