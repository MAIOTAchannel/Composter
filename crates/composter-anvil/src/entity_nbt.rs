//! Entities <-> the vanilla 26.3 entity storage (`<dimension>/entities/r.X.Z.mca`).
//!
//! One compound per chunk: `{DataVersion, Position: [I; x, z], Entities: [..]}` (see
//! `EntityStorage`). Each entity is what `Entity.saveWithoutId` writes (`id`, `Pos`, `Motion`,
//! `Rotation`, `fall_distance`, `Fire`, `Air`, `OnGround`, `Invulnerable`, `PortalCooldown`,
//! `UUID`) plus the species fields of `ItemEntity`, `LivingEntity`, `Mob`, `AgeableMob`,
//! `Animal`, `Chicken` and `Projectile`/`ThrowableItemProjectile`.
//!
//! Every key the model does not consume stays in `EntityCommon::extra` and is written back, so
//! unmodelled fields (`CustomName`, `Passengers`, `Tags`, ...) are preserved. An entity that
//! cannot be understood (unknown type, no readable `Pos`/`UUID`, an item that does not exist)
//! becomes `EntityData::Unknown` holding its complete compound.

use composter_nbt::{Compound, Limits, Tag, read_named, write_named};
use composter_world::{
    ArmorStandData, ChunkPos, EntityCommon, EntityData, EntityRecord, HangingData, HangingKind, ItemStack,
    StorageError,
};
use uuid::Uuid;

use crate::chunk_nbt::DATA_VERSION;
use crate::item_nbt::{Decoded, decode_stack, encode_stack, int_of};

const ITEM: &str = "minecraft:item";
const ORB: &str = "minecraft:experience_orb";
const TNT: &str = "minecraft:tnt";
const END_CRYSTAL: &str = "minecraft:end_crystal";
const FALLING_BLOCK: &str = "minecraft:falling_block";
const PAINTING: &str = "minecraft:painting";
const GLOW_ITEM_FRAME: &str = "minecraft:glow_item_frame";
const CUSHION: &str = "minecraft:cushion";
const ARMOR_STAND: &str = "minecraft:armor_stand";
/// `DyeColor` names in id order.
const DYE_COLORS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];
/// `EquipmentSlot` names of an armor stand in [`ArmorStandData::equipment`] order.
const STAND_SLOTS: [&str; 6] = ["mainhand", "offhand", "feet", "legs", "chest", "head"];
/// `ArmorStand.ArmorStandPose` keys in [`ArmorStandData::pose`] order.
const STAND_POSE_KEYS: [&str; 6] = ["Head", "Body", "LeftArm", "RightArm", "LeftLeg", "RightLeg"];
/// Projectiles whose carried stack is the lower-case `item` field of `AbstractArrow`; the
/// throwables use `Item` (`ThrowableItemProjectile`).
fn projectile_item_key(id: &str) -> &'static str {
    if matches!(
        id,
        "minecraft:arrow" | "minecraft:spectral_arrow" | "minecraft:trident"
    ) {
        "item"
    } else {
        "Item"
    }
}

const PROJECTILES: [&str; 9] = [
    "minecraft:experience_bottle",
    "minecraft:arrow",
    "minecraft:spectral_arrow",
    "minecraft:trident",
    "minecraft:snowball",
    "minecraft:egg",
    "minecraft:ender_pearl",
    "minecraft:splash_potion",
    "minecraft:lingering_potion",
];

fn is_mob(id: &str) -> bool {
    composter_data::entities::id(id).is_some_and(|kind| composter_data::entities::mob(kind).is_some())
}

pub(crate) fn encode(pos: ChunkPos, entities: &[EntityRecord]) -> Result<Vec<u8>, StorageError> {
    let list = entities
        .iter()
        .map(|e| Tag::Compound(encode_entity(e)))
        .collect::<Vec<_>>();
    let root = Compound::new()
        .with("DataVersion", DATA_VERSION)
        .with("Position", Tag::IntArray(vec![pos.x, pos.z]))
        .with("Entities", Tag::List(list));
    let mut out = Vec::with_capacity(1024);
    write_named("", &Tag::Compound(root), &mut out)
        .map_err(|e| StorageError::corrupt(Some(pos), format!("cannot encode entity NBT: {e}")))?;
    Ok(out)
}

pub(crate) fn decode(pos: ChunkPos, nbt: &[u8]) -> Result<Vec<EntityRecord>, StorageError> {
    let mut input = nbt;
    let limits = Limits {
        max_bytes: crate::region::MAX_UNCOMPRESSED,
        ..Limits::default()
    };
    let (_, Tag::Compound(root)) = read_named(&mut input, limits)
        .map_err(|e| StorageError::corrupt(Some(pos), format!("bad entity NBT: {e}")))?
    else {
        return Err(StorageError::corrupt(
            Some(pos),
            "entity root is not a compound",
        ));
    };
    if root
        .get_i32("DataVersion")
        .is_some_and(|v| v > DATA_VERSION)
    {
        return Err(StorageError::unsupported(
            Some(pos),
            "the entities on disk were written by a newer version; refusing to touch them",
        ));
    }
    if let Some(Tag::IntArray(stored)) = root.get("Position")
        && stored.as_slice() != [pos.x, pos.z]
    {
        tracing::warn!(x = pos.x, z = pos.z, "entity file is in the wrong location");
    }
    let Some(Tag::List(list)) = root.get("Entities") else {
        return Ok(Vec::new());
    };
    Ok(list
        .iter()
        .filter_map(Tag::as_compound)
        .map(|raw| decode_entity(raw, 0))
        .collect())
}

fn number(tag: &Tag) -> Option<f64> {
    match tag {
        Tag::Double(v) => Some(*v),
        Tag::Float(v) => Some(f64::from(*v)),
        Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_) => int_of(tag).map(|v| v as f64),
        _ => None,
    }
}

fn triple(tag: Option<&Tag>) -> Option<[f64; 3]> {
    let Some(Tag::List(list)) = tag else {
        return None;
    };
    let [x, y, z] = list.as_slice() else {
        return None;
    };
    let v = [number(x)?, number(y)?, number(z)?];
    v.iter().all(|c| c.is_finite()).then_some(v)
}

fn uuid_of(tag: Option<&Tag>) -> Option<Uuid> {
    let Some(Tag::IntArray(a)) = tag else {
        return None;
    };
    let [a, b, c, d] = a.as_slice() else {
        return None;
    };
    let bits = (u128::from(*a as u32) << 96)
        | (u128::from(*b as u32) << 64)
        | (u128::from(*c as u32) << 32)
        | u128::from(*d as u32);
    Some(Uuid::from_u128(bits))
}

fn uuid_tag(uuid: Uuid) -> Tag {
    let n = uuid.as_u128();
    Tag::IntArray(vec![
        (n >> 96) as u32 as i32,
        (n >> 64) as u32 as i32,
        (n >> 32) as u32 as i32,
        n as u32 as i32,
    ])
}

fn boolean(c: &Compound, key: &str) -> bool {
    c.get(key).and_then(int_of).is_some_and(|v| v != 0)
}

fn unknown(raw: &Compound) -> EntityRecord {
    // Position and the rest are best effort; the compound itself is what is stored.
    let position = triple(raw.get("Pos")).unwrap_or([0.0; 3]);
    EntityRecord {
        id: raw.get_str("id").unwrap_or("").to_string(),
        uuid: uuid_of(raw.get("UUID")).unwrap_or(Uuid::nil()),
        position,
        motion: [0.0; 3],
        rotation: [0.0; 2],
        on_ground: false,
        common: EntityCommon {
            extra: raw.clone(),
            ..EntityCommon::default()
        },
        data: EntityData::Unknown,
    }
}

/// Keys read by [`decode_entity`] for every entity.
const COMMON_KEYS: [&str; 11] = [
    "id",
    "Pos",
    "Motion",
    "Rotation",
    "OnGround",
    "fall_distance",
    "Fire",
    "Air",
    "Invulnerable",
    "PortalCooldown",
    "UUID",
];

/// How deep `Passengers` may nest before the rest is kept verbatim (vanilla stacks are shallow).
const MAX_PASSENGER_DEPTH: u32 = 8;

/// One entity compound as `Entity.save` writes it (a freshly generated structure entity, a
/// template entity) to the stored form. A type the server cannot model stays a verbatim
/// [`EntityData::Unknown`].
pub fn entity_from_nbt(raw: &Compound) -> EntityRecord {
    decode_entity(raw, 0)
}

fn decode_entity(raw: &Compound, depth: u32) -> EntityRecord {
    let Some(id) = raw.get_str("id") else {
        return unknown(raw);
    };
    let known = id == ITEM
        || id == ORB
        || id == TNT
        || id == END_CRYSTAL
        || id == FALLING_BLOCK
        || PROJECTILES.contains(&id)
        || composter_world::is_vehicle_id(id)
        || composter_world::is_hanging_id(id)
        || id == ARMOR_STAND
        || composter_world::is_special_id(id)
        || is_mob(id);
    let (Some(position), Some(uuid)) = (triple(raw.get("Pos")), uuid_of(raw.get("UUID"))) else {
        return unknown(raw);
    };
    if !known {
        return unknown(raw);
    }
    let mut extra = raw.clone();
    for key in COMMON_KEYS {
        extra.0.remove(key);
    }
    let Some((data, consumed)) = decode_data(id, raw) else {
        return unknown(raw);
    };
    for key in consumed {
        extra.0.remove(key);
    }
    // Only mobs and vehicles restore nested passengers. Preserve other lists and
    // compounds verbatim, including data beyond the supported nesting depth.
    let mut passengers = Vec::new();
    if depth < MAX_PASSENGER_DEPTH
        && matches!(&data, EntityData::Mob { .. } | EntityData::Vehicle)
        && let Some(Tag::List(list)) = extra.get("Passengers")
        && !list.is_empty()
        && let Some(compounds) = list
            .iter()
            .map(Tag::as_compound)
            .collect::<Option<Vec<_>>>()
    {
        passengers = compounds
            .into_iter()
            .map(|c| decode_entity(c, depth + 1))
            .collect();
        extra.0.remove("Passengers");
    }
    let motion = triple(raw.get("Motion")).unwrap_or([0.0; 3]);
    let rotation = match raw.get("Rotation") {
        Some(Tag::List(list)) if list.len() == 2 => {
            let (yaw, pitch) = (number(&list[0]), number(&list[1]));
            match (yaw, pitch) {
                (Some(y), Some(p)) if y.is_finite() && p.is_finite() => [y as f32, p as f32],
                _ => [0.0; 2],
            }
        }
        _ => [0.0; 2],
    };
    EntityRecord {
        id: id.to_string(),
        uuid,
        position,
        motion,
        rotation,
        on_ground: boolean(raw, "OnGround"),
        common: EntityCommon {
            fall_distance: raw.get("fall_distance").and_then(number).unwrap_or(0.0),
            fire: raw.get("Fire").and_then(int_of).unwrap_or(0) as i16,
            air: raw.get("Air").and_then(int_of).unwrap_or(300) as i16,
            invulnerable: boolean(raw, "Invulnerable"),
            portal_cooldown: raw.get("PortalCooldown").and_then(int_of).unwrap_or(0) as i32,
            passengers,
            extra,
        },
        data,
    }
}

/// The species part and the keys it consumed; `None` when the entity cannot be modelled.
fn decode_data(id: &str, raw: &Compound) -> Option<(EntityData, Vec<&'static str>)> {
    if composter_world::is_special_id(id) {
        // Everything beyond the common keys stays in `extra`.
        return Some((EntityData::Special, Vec::new()));
    }
    if id == ITEM {
        let Ok(Decoded::Stack(stack)) = decode_stack(raw.get("Item")?) else {
            return None;
        };
        return Some((
            EntityData::Item {
                stack,
                age: raw.get("Age").and_then(int_of).unwrap_or(0) as i16,
                pickup_delay: raw.get("PickupDelay").and_then(int_of).unwrap_or(0) as i16,
            },
            vec!["Item", "Age", "PickupDelay"],
        ));
    }
    if id == ORB {
        return Some((
            EntityData::Orb {
                value: raw.get("Value").and_then(int_of).unwrap_or(0) as i16,
                count: raw.get("Count").and_then(int_of).unwrap_or(1) as i32,
                age: raw.get("Age").and_then(int_of).unwrap_or(0) as i16,
                health: raw.get("Health").and_then(int_of).unwrap_or(5) as i16,
            },
            vec!["Value", "Count", "Age", "Health"],
        ));
    }
    if id == TNT {
        let mut consumed = vec!["fuse"];
        let power = match raw.get("explosion_power") {
            Some(Tag::Float(v)) => {
                consumed.push("explosion_power");
                *v
            }
            _ => 4.0,
        };
        return Some((
            EntityData::PrimedTnt {
                fuse: raw.get("fuse").and_then(int_of).unwrap_or(80) as i16,
                explosion_power: power,
            },
            consumed,
        ));
    }
    if id == END_CRYSTAL {
        let beam_target = match raw.get("beam_target") {
            Some(Tag::IntArray(a)) if a.len() == 3 => Some([a[0], a[1], a[2]]),
            _ => None,
        };
        return Some((
            EntityData::EndCrystal {
                beam_target,
                show_bottom: raw.get("ShowBottom").is_none_or(|t| int_of(t) != Some(0)),
            },
            vec!["beam_target", "ShowBottom"],
        ));
    }
    if id == FALLING_BLOCK {
        let mut issue = None;
        let state = crate::chunk_nbt::block_state_from_tag(
            raw.get("BlockState").or_else(|| raw.get("block_state"))?,
            &mut issue,
        )
        .ok()
        .filter(|s| issue.is_none() && !s.is_air())?;
        return Some((
            EntityData::FallingBlock {
                state,
                time: raw.get("Time").and_then(int_of).unwrap_or(0) as i32,
                drop_item: raw.get("DropItem").is_none_or(|t| int_of(t) != Some(0)),
                hurt_entities: boolean(raw, "HurtEntities"),
                fall_hurt_amount: raw.get("FallHurtAmount").and_then(number).unwrap_or(0.0) as f32,
                fall_hurt_max: raw.get("FallHurtMax").and_then(int_of).unwrap_or(40) as i32,
                cancel_drop: boolean(raw, "CancelDrop"),
            },
            vec![
                "BlockState",
                "block_state",
                "Time",
                "DropItem",
                "HurtEntities",
                "FallHurtAmount",
                "FallHurtMax",
                "CancelDrop",
            ],
        ));
    }
    if composter_world::is_vehicle_id(id) {
        return Some((EntityData::Vehicle, Vec::new()));
    }
    if composter_world::is_hanging_id(id) {
        return decode_hanging(id, raw);
    }
    if id == ARMOR_STAND {
        return decode_armor_stand(raw);
    }
    if PROJECTILES.contains(&id) {
        let item_key = projectile_item_key(id);
        let stack = match raw.get(item_key) {
            Some(tag) => match decode_stack(tag) {
                Ok(Decoded::Stack(stack)) => stack,
                _ => return None,
            },
            None => ItemStack::new(composter_data::items::id(id)?, 1),
        };
        let mut consumed = vec![item_key, "LeftOwner", "HasBeenShot"];
        let owner = uuid_of(raw.get("Owner"));
        if owner.is_some() {
            consumed.push("Owner");
        }
        return Some((
            EntityData::Projectile {
                stack,
                owner,
                left_owner: boolean(raw, "LeftOwner"),
                has_been_shot: boolean(raw, "HasBeenShot"),
            },
            consumed,
        ));
    }
    let mut consumed = vec![
        "Health",
        "HurtTime",
        "DeathTime",
        "PersistenceRequired",
        "CanPickUpLoot",
    ];
    let age = raw.get("Age").and_then(|t| match t {
        Tag::Int(v) => Some(*v),
        _ => None,
    });
    if age.is_some() {
        consumed.push("Age");
    }
    let in_love = raw.get("InLove").and_then(|t| match t {
        Tag::Int(v) => Some(*v),
        _ => None,
    });
    if in_love.is_some() {
        consumed.push("InLove");
    }
    let variant = (id == "minecraft:chicken")
        .then(|| raw.get_str("variant").map(str::to_string))
        .flatten();
    if variant.is_some() {
        consumed.push("variant");
    }
    let size = (id == "minecraft:slime")
        .then(|| raw.get("Size").and_then(int_of).map(|v| v as i32))
        .flatten();
    if size.is_some() {
        consumed.push("Size");
    }
    Some((
        EntityData::Mob {
            health: raw.get("Health").and_then(number).unwrap_or(1.0) as f32,
            hurt_time: raw.get("HurtTime").and_then(int_of).unwrap_or(0) as i16,
            death_time: raw.get("DeathTime").and_then(int_of).unwrap_or(0) as i16,
            persistence_required: boolean(raw, "PersistenceRequired"),
            can_pick_up_loot: boolean(raw, "CanPickUpLoot"),
            age,
            in_love,
            variant,
            size,
        },
        consumed,
    ))
}

/// `ItemFrame`, `GlowItemFrame` and `Painting` (`addAdditionalSaveData` / `readAdditionalSaveData`).
/// An entity without a readable `block_pos` stays an unmodelled compound, as does a painting whose
/// variant this server does not know.
fn decode_hanging(id: &str, raw: &Compound) -> Option<(EntityData, Vec<&'static str>)> {
    let Some(Tag::IntArray(pos)) = raw.get("block_pos") else {
        return None;
    };
    let [x, y, z] = pos[..] else {
        return None;
    };
    let mut consumed = vec!["block_pos"];
    if id == CUSHION {
        let color = raw
            .get_str("color")
            .and_then(|name| DYE_COLORS.iter().position(|c| *c == name))
            .unwrap_or(0) as u8;
        consumed.push("color");
        return Some((
            EntityData::Hanging(HangingData {
                block_pos: [x, y, z],
                facing: 0,
                kind: HangingKind::Cushion { color },
            }),
            consumed,
        ));
    }
    if id == PAINTING {
        let variant = raw.get_str("variant")?;
        composter_data::paintings::VARIANTS
            .iter()
            .find(|v| format!("minecraft:{}", v.name) == variant)?;
        let facing = raw.get("facing").and_then(int_of).unwrap_or(0) as i8;
        consumed.extend(["variant", "facing"]);
        return Some((
            EntityData::Hanging(HangingData {
                block_pos: [x, y, z],
                facing: facing.rem_euclid(4),
                kind: HangingKind::Painting {
                    variant: variant.to_string(),
                },
            }),
            consumed,
        ));
    }
    let item = match raw.get("Item") {
        None => None,
        Some(tag) => match decode_stack(tag) {
            Ok(Decoded::Stack(stack)) => Some(stack),
            _ => return None,
        },
    };
    consumed.extend([
        "Item",
        "ItemRotation",
        "ItemDropChance",
        "Facing",
        "Invisible",
        "Fixed",
    ]);
    // `Facing` defaults to down when absent (`Direction.DOWN`).
    let facing = raw.get("Facing").and_then(int_of).unwrap_or(0) as i8;
    Some((
        EntityData::Hanging(HangingData {
            block_pos: [x, y, z],
            facing: facing.clamp(0, 5),
            kind: HangingKind::ItemFrame {
                glow: id == GLOW_ITEM_FRAME,
                item,
                rotation: raw
                    .get("ItemRotation")
                    .and_then(int_of)
                    .unwrap_or(0)
                    .rem_euclid(8) as u8,
                drop_chance: match raw.get("ItemDropChance") {
                    Some(Tag::Float(v)) if v.is_finite() => *v,
                    _ => 1.0,
                },
                invisible: boolean(raw, "Invisible"),
                fixed: boolean(raw, "Fixed"),
            },
        }),
        consumed,
    ))
}

/// `ArmorStand.readAdditionalSaveData` and the `equipment` of `LivingEntity`.
fn decode_armor_stand(raw: &Compound) -> Option<(EntityData, Vec<&'static str>)> {
    let mut equipment: [Option<ItemStack>; 6] = Default::default();
    if let Some(Tag::Compound(stored)) = raw.get("equipment") {
        for (slot, name) in STAND_SLOTS.iter().enumerate() {
            if let Some(tag) = stored.get(name) {
                match decode_stack(tag) {
                    Ok(Decoded::Stack(stack)) => equipment[slot] = Some(stack),
                    _ => return None,
                }
            }
        }
    }
    let mut pose = DEFAULT_STAND_POSE;
    if let Some(Tag::Compound(stored)) = raw.get("Pose") {
        for (index, key) in STAND_POSE_KEYS.iter().enumerate() {
            if let Some(angles) = triple(stored.get(key)) {
                pose[index] = [angles[0] as f32, angles[1] as f32, angles[2] as f32];
            }
        }
    }
    Some((
        EntityData::ArmorStand(Box::new(ArmorStandData {
            equipment,
            health: raw.get("Health").and_then(number).unwrap_or(20.0) as f32,
            invisible: boolean(raw, "Invisible"),
            small: boolean(raw, "Small"),
            show_arms: boolean(raw, "ShowArms"),
            no_base_plate: boolean(raw, "NoBasePlate"),
            marker: boolean(raw, "Marker"),
            disabled_slots: raw.get("DisabledSlots").and_then(int_of).unwrap_or(0) as i32,
            pose,
        })),
        vec![
            "equipment",
            "Pose",
            "Health",
            "Invisible",
            "Small",
            "ShowArms",
            "NoBasePlate",
            "Marker",
            "DisabledSlots",
        ],
    ))
}

/// `ArmorStand.DEFAULT_*_POSE`.
const DEFAULT_STAND_POSE: [[f32; 3]; 6] = [
    [0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0],
    [-10.0, 0.0, -10.0],
    [-15.0, 0.0, 10.0],
    [-1.0, 0.0, -1.0],
    [1.0, 0.0, 1.0],
];

/// The compound `Entity.save` writes for one stored entity (the shoulder parrots of a player).
pub fn entity_to_nbt(e: &EntityRecord) -> Compound {
    encode_entity(e)
}

fn encode_entity(e: &EntityRecord) -> Compound {
    if e.is_unknown() {
        return e.common.extra.clone();
    }
    let mut c = e.common.extra.clone();
    c.insert("id", e.id.as_str());
    c.insert(
        "Pos",
        Tag::List(e.position.iter().map(|&v| Tag::Double(v)).collect()),
    );
    c.insert(
        "Motion",
        Tag::List(e.motion.iter().map(|&v| Tag::Double(v)).collect()),
    );
    c.insert(
        "Rotation",
        Tag::List(e.rotation.iter().map(|&v| Tag::Float(v)).collect()),
    );
    c.insert("OnGround", e.on_ground);
    c.insert("fall_distance", e.common.fall_distance);
    c.insert("Fire", e.common.fire);
    c.insert("Air", e.common.air);
    c.insert("Invulnerable", e.common.invulnerable);
    c.insert("PortalCooldown", e.common.portal_cooldown);
    c.insert("UUID", uuid_tag(e.uuid));
    if !e.common.passengers.is_empty() {
        let list = e
            .common
            .passengers
            .iter()
            .map(|p| Tag::Compound(encode_entity(p)))
            .collect();
        c.insert("Passengers", Tag::List(list));
    }
    match &e.data {
        EntityData::Item {
            stack,
            age,
            pickup_delay,
        } => {
            if let Some(item) = encode_stack(stack, None) {
                c.insert("Item", item);
            }
            c.insert("Age", *age);
            c.insert("PickupDelay", *pickup_delay);
            if c.get("Health").is_none() {
                c.insert("Health", 5i16);
            }
        }
        EntityData::Orb {
            value,
            count,
            age,
            health,
        } => {
            c.insert("Value", *value);
            c.insert("Count", *count);
            c.insert("Age", *age);
            c.insert("Health", *health);
        }
        EntityData::PrimedTnt {
            fuse,
            explosion_power,
        } => {
            c.insert("fuse", *fuse);
            if *explosion_power != 4.0 {
                c.insert("explosion_power", *explosion_power);
            }
        }
        EntityData::Hanging(hanging) => {
            c.insert("block_pos", Tag::IntArray(hanging.block_pos.to_vec()));
            match &hanging.kind {
                HangingKind::Painting { variant } => {
                    c.insert("facing", hanging.facing);
                    c.insert("variant", variant.as_str());
                }
                HangingKind::Cushion { color } => {
                    c.insert("color", DYE_COLORS[usize::from(*color).min(15)]);
                }
                HangingKind::ItemFrame {
                    item,
                    rotation,
                    drop_chance,
                    invisible,
                    fixed,
                    ..
                } => {
                    if let Some(item) = item.as_ref().and_then(|s| encode_stack(s, None)) {
                        c.insert("Item", item);
                    }
                    c.insert("ItemRotation", *rotation as i8);
                    c.insert("ItemDropChance", *drop_chance);
                    c.insert("Facing", hanging.facing);
                    c.insert("Invisible", *invisible);
                    c.insert("Fixed", *fixed);
                }
            }
        }
        EntityData::ArmorStand(stand) => {
            let mut equipment = Compound::new();
            for (slot, name) in STAND_SLOTS.iter().enumerate() {
                if let Some(item) = stand.equipment[slot]
                    .as_ref()
                    .and_then(|s| encode_stack(s, None))
                {
                    equipment.insert(*name, item);
                }
            }
            if !equipment.0.is_empty() {
                c.insert("equipment", equipment);
            }
            let mut pose = Compound::new();
            for (index, key) in STAND_POSE_KEYS.iter().enumerate() {
                if stand.pose[index] != DEFAULT_STAND_POSE[index] {
                    pose.insert(
                        *key,
                        Tag::List(stand.pose[index].iter().map(|&v| Tag::Float(v)).collect()),
                    );
                }
            }
            c.insert("Pose", pose);
            c.insert("Health", stand.health);
            c.insert("Invisible", stand.invisible);
            c.insert("Small", stand.small);
            c.insert("ShowArms", stand.show_arms);
            c.insert("DisabledSlots", stand.disabled_slots);
            c.insert("NoBasePlate", stand.no_base_plate);
            if stand.marker {
                c.insert("Marker", true);
            }
        }
        EntityData::EndCrystal {
            beam_target,
            show_bottom,
        } => {
            if let Some([x, y, z]) = beam_target {
                c.insert("beam_target", Tag::IntArray(vec![*x, *y, *z]));
            }
            c.insert("ShowBottom", *show_bottom);
        }
        EntityData::FallingBlock {
            state,
            time,
            drop_item,
            hurt_entities,
            fall_hurt_amount,
            fall_hurt_max,
            cancel_drop,
        } => {
            c.0.remove("block_state");
            c.insert("BlockState", composter_data::piston::block_state_tag(*state));
            c.insert("Time", *time);
            c.insert("DropItem", *drop_item);
            c.insert("HurtEntities", *hurt_entities);
            c.insert("FallHurtAmount", *fall_hurt_amount);
            c.insert("FallHurtMax", *fall_hurt_max);
            c.insert("CancelDrop", *cancel_drop);
        }
        EntityData::Projectile {
            stack,
            owner,
            left_owner,
            has_been_shot,
        } => {
            if let Some(item) = encode_stack(stack, None) {
                c.insert(projectile_item_key(&e.id), item);
            }
            if let Some(owner) = owner {
                c.insert("Owner", uuid_tag(*owner));
            }
            if *left_owner {
                c.insert("LeftOwner", true);
            }
            c.insert("HasBeenShot", *has_been_shot);
        }
        EntityData::Mob {
            health,
            hurt_time,
            death_time,
            persistence_required,
            can_pick_up_loot,
            age,
            in_love,
            variant,
            size,
        } => {
            c.insert("Health", *health);
            c.insert("HurtTime", *hurt_time);
            c.insert("DeathTime", *death_time);
            c.insert("PersistenceRequired", *persistence_required);
            c.insert("CanPickUpLoot", *can_pick_up_loot);
            if let Some(age) = age {
                c.insert("Age", *age);
                if c.get("ForcedAge").is_none() {
                    c.insert("ForcedAge", 0i32);
                }
                if c.get("AgeLocked").is_none() {
                    c.insert("AgeLocked", false);
                }
            }
            if let Some(love) = in_love {
                c.insert("InLove", *love);
            }
            if let Some(variant) = variant {
                c.insert("variant", variant.as_str());
            }
            if let Some(size) = size {
                c.insert("Size", *size);
            }
        }
        EntityData::Vehicle | EntityData::Special | EntityData::Unknown => {}
    }
    c
}

#[cfg(test)]
mod item_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn cow(uuid: Uuid) -> EntityRecord {
        EntityRecord {
            id: "minecraft:cow".into(),
            uuid,
            position: [1.5, -60.0, 2.5],
            motion: [0.0, -0.08, 0.0],
            rotation: [90.0, 0.0],
            on_ground: true,
            common: EntityCommon {
                extra: Compound::new()
                    .with("CustomName", "\"Bessie\"")
                    .with("ForcedAge", 0i32)
                    .with("AgeLocked", false),
                ..EntityCommon::default()
            },
            data: EntityData::Mob {
                health: 7.0,
                hurt_time: 0,
                death_time: 0,
                persistence_required: true,
                can_pick_up_loot: false,
                age: Some(-100),
                in_love: Some(0),
                variant: None,
                size: None,
            },
        }
    }

    #[test]
    fn mob_round_trips_with_unmodelled_fields() {
        let pos = ChunkPos { x: 0, z: 0 };
        let record = cow(Uuid::from_u128(0x0123_4567_89ab_cdef_0011_2233_4455_6677));
        let bytes = encode(pos, std::slice::from_ref(&record)).unwrap();
        assert_eq!(decode(pos, &bytes).unwrap(), vec![record]);
    }

    #[test]
    fn boat_with_nested_passengers_round_trips() {
        let pos = ChunkPos { x: 0, z: 0 };
        let rider = cow(Uuid::from_u128(77));
        let mut boat = EntityRecord {
            id: "minecraft:oak_chest_boat".into(),
            uuid: Uuid::from_u128(76),
            position: [4.5, 63.0, 4.5],
            motion: [0.0; 3],
            rotation: [10.0, 0.0],
            on_ground: false,
            common: EntityCommon {
                extra: Compound::new().with("Items", Tag::List(Vec::new())),
                ..EntityCommon::default()
            },
            data: EntityData::Vehicle,
        };
        boat.common.passengers.push(rider);
        let bytes = encode(pos, std::slice::from_ref(&boat)).unwrap();
        let back = decode(pos, &bytes).unwrap();
        assert_eq!(back, vec![boat]);
        assert_eq!(back[0].common.passengers[0].id, "minecraft:cow");
    }

    #[test]
    fn primed_tnt_round_trips() {
        let pos = ChunkPos { x: 0, z: 0 };
        for power in [4.0, 6.5] {
            let record = EntityRecord {
                id: "minecraft:tnt".into(),
                uuid: Uuid::from_u128(9),
                position: [1.5, 64.0, 2.5],
                motion: [0.0, 0.2, 0.0],
                rotation: [0.0, 0.0],
                on_ground: false,
                common: EntityCommon::default(),
                data: EntityData::PrimedTnt {
                    fuse: 37,
                    explosion_power: power,
                },
            };
            let bytes = encode(pos, std::slice::from_ref(&record)).unwrap();
            assert_eq!(decode(pos, &bytes).unwrap(), vec![record]);
        }
    }

    #[test]
    fn end_crystal_round_trips_with_its_beam_target() {
        let pos = ChunkPos { x: 0, z: 0 };
        for beam_target in [None, Some([0, 128, 0])] {
            let record = EntityRecord {
                id: "minecraft:end_crystal".into(),
                uuid: Uuid::from_u128(11),
                position: [10.5, 80.0, -3.5],
                motion: [0.0, 0.0, 0.0],
                rotation: [0.0, 0.0],
                on_ground: false,
                common: EntityCommon::default(),
                data: EntityData::EndCrystal {
                    beam_target,
                    show_bottom: beam_target.is_none(),
                },
            };
            let bytes = encode(pos, std::slice::from_ref(&record)).unwrap();
            assert_eq!(decode(pos, &bytes).unwrap(), vec![record]);
        }
    }

    fn hanging_record(id: &str, data: composter_world::HangingData) -> EntityRecord {
        EntityRecord {
            id: id.into(),
            uuid: Uuid::from_u128(31),
            position: [3.5, 65.5, 8.03125],
            motion: [0.0; 3],
            rotation: [0.0, 0.0],
            on_ground: false,
            common: EntityCommon {
                extra: Compound::new().with("Tags", Tag::List(vec![Tag::string("kept")])),
                ..EntityCommon::default()
            },
            data: EntityData::Hanging(data),
        }
    }

    #[test]
    fn item_frame_round_trips_with_vanilla_keys() {
        let pos = ChunkPos { x: 0, z: 0 };
        let record = hanging_record(
            "minecraft:glow_item_frame",
            composter_world::HangingData {
                block_pos: [3, 65, 8],
                facing: 3,
                kind: composter_world::HangingKind::ItemFrame {
                    glow: true,
                    item: Some(ItemStack::new(
                        composter_data::items::id("minecraft:apple").unwrap(),
                        1,
                    )),
                    rotation: 5,
                    drop_chance: 0.5,
                    invisible: true,
                    fixed: false,
                },
            },
        );
        let bytes = encode(pos, std::slice::from_ref(&record)).unwrap();
        assert_eq!(decode(pos, &bytes).unwrap(), vec![record.clone()]);
        let raw = encode_entity(&record);
        assert_eq!(raw.get("Facing"), Some(&Tag::Byte(3)));
        assert_eq!(raw.get("ItemRotation"), Some(&Tag::Byte(5)));
        assert_eq!(raw.get("ItemDropChance"), Some(&Tag::Float(0.5)));
        assert_eq!(raw.get("Invisible"), Some(&Tag::Byte(1)));
        assert_eq!(raw.get("block_pos"), Some(&Tag::IntArray(vec![3, 65, 8])));
        assert!(raw.get("Item").is_some());
    }

    #[test]
    fn painting_round_trips_with_a_two_dimensional_facing() {
        let pos = ChunkPos { x: 0, z: 0 };
        let record = hanging_record(
            "minecraft:painting",
            composter_world::HangingData {
                block_pos: [3, 65, 8],
                facing: 2,
                kind: composter_world::HangingKind::Painting {
                    variant: "minecraft:kebab".into(),
                },
            },
        );
        let bytes = encode(pos, std::slice::from_ref(&record)).unwrap();
        assert_eq!(decode(pos, &bytes).unwrap(), vec![record.clone()]);
        let raw = encode_entity(&record);
        assert_eq!(raw.get("facing"), Some(&Tag::Byte(2)));
        assert_eq!(raw.get_str("variant"), Some("minecraft:kebab"));
    }

    #[test]
    fn cushion_round_trips_with_its_dye_colour() {
        let pos = ChunkPos { x: 0, z: 0 };
        let record = hanging_record(
            "minecraft:cushion",
            composter_world::HangingData {
                block_pos: [3, 65, 8],
                facing: 0,
                kind: composter_world::HangingKind::Cushion { color: 11 },
            },
        );
        let bytes = encode(pos, std::slice::from_ref(&record)).unwrap();
        assert_eq!(decode(pos, &bytes).unwrap(), vec![record.clone()]);
        assert_eq!(encode_entity(&record).get_str("color"), Some("blue"));
    }

    #[test]
    fn armor_stand_round_trips_with_equipment_and_pose() {
        let pos = ChunkPos { x: 0, z: 0 };
        let mut equipment: [Option<ItemStack>; 6] = Default::default();
        equipment[5] = Some(ItemStack::new(
            composter_data::items::id("minecraft:iron_helmet").unwrap(),
            1,
        ));
        let mut pose = [[0.0f32; 3]; 6];
        pose[0] = [10.0, 20.0, 30.0];
        let record = EntityRecord {
            id: "minecraft:armor_stand".into(),
            uuid: uuid::Uuid::from_u128(9),
            position: [3.5, 65.0, 8.5],
            motion: [0.0; 3],
            rotation: [45.0, 0.0],
            on_ground: true,
            common: EntityCommon::default(),
            data: EntityData::ArmorStand(Box::new(composter_world::ArmorStandData {
                equipment,
                health: 12.0,
                invisible: true,
                small: true,
                show_arms: true,
                no_base_plate: true,
                marker: false,
                disabled_slots: 0x0f0f,
                pose,
            })),
        };
        let bytes = encode(pos, std::slice::from_ref(&record)).unwrap();
        assert_eq!(decode(pos, &bytes).unwrap(), vec![record.clone()]);
        let raw = encode_entity(&record);
        assert_eq!(raw.get("ShowArms"), Some(&Tag::Byte(1)));
        assert_eq!(raw.get("DisabledSlots"), Some(&Tag::Int(0x0f0f)));
        assert!(raw.get("Pose").is_some());
        assert!(raw.get("equipment").is_some());
    }

    #[test]
    fn a_painting_of_an_unknown_variant_stays_untouched() {
        let pos = ChunkPos { x: 0, z: 0 };
        let mut record = hanging_record(
            "minecraft:painting",
            composter_world::HangingData {
                block_pos: [0, 64, 0],
                facing: 0,
                kind: composter_world::HangingKind::Painting {
                    variant: "minecraft:kebab".into(),
                },
            },
        );
        let mut raw = encode_entity(&record);
        raw.insert("variant", "minecraft:from_a_mod");
        let bytes = encode_raw(pos, raw.clone());
        record = decode(pos, &bytes).unwrap().remove(0);
        assert!(record.is_unknown());
        assert_eq!(encode_entity(&record), raw);
    }

    fn encode_raw(pos: ChunkPos, entity: Compound) -> Vec<u8> {
        let root = Compound::new()
            .with("DataVersion", DATA_VERSION)
            .with("Position", Tag::IntArray(vec![pos.x, pos.z]))
            .with("Entities", Tag::List(vec![Tag::Compound(entity)]));
        let mut out = Vec::new();
        write_named("", &Tag::Compound(root), &mut out).unwrap();
        out
    }

    #[test]
    fn falling_block_round_trips_with_its_state_and_extra_data() {
        let pos = ChunkPos { x: 0, z: 0 };
        let state = composter_data::blocks::default_state("minecraft:anvil").unwrap();
        let record = EntityRecord {
            id: "minecraft:falling_block".into(),
            uuid: Uuid::from_u128(21),
            position: [4.5, 90.01, 4.5],
            motion: [0.0, -1.2, 0.0],
            rotation: [0.0, 0.0],
            on_ground: false,
            common: EntityCommon {
                extra: Compound::new().with("TileEntityData", Tag::Compound(Compound::new())),
                ..EntityCommon::default()
            },
            data: EntityData::FallingBlock {
                state,
                time: 17,
                drop_item: true,
                hurt_entities: true,
                fall_hurt_amount: 2.0,
                fall_hurt_max: 40,
                cancel_drop: false,
            },
        };
        let bytes = encode(pos, std::slice::from_ref(&record)).unwrap();
        assert_eq!(decode(pos, &bytes).unwrap(), vec![record]);
    }

    #[test]
    fn unknown_type_is_kept_verbatim() {
        let pos = ChunkPos { x: 3, z: -1 };
        let raw = Compound::new()
            .with("id", "mcs:mystery")
            .with("Pos", Tag::List(vec![Tag::Double(1.0); 3]))
            .with("UUID", Tag::IntArray(vec![1, 2, 3, 4]))
            .with("Mystery", 7i32);
        let root = Compound::new()
            .with("DataVersion", DATA_VERSION)
            .with("Position", Tag::IntArray(vec![3, -1]))
            .with("Entities", Tag::List(vec![Tag::Compound(raw.clone())]));
        let mut bytes = Vec::new();
        write_named("", &Tag::Compound(root), &mut bytes).unwrap();
        let decoded = decode(pos, &bytes).unwrap();
        assert!(decoded[0].is_unknown());
        let again = decode(pos, &encode(pos, &decoded).unwrap()).unwrap();
        assert_eq!(again[0].common.extra, raw);
    }
}
