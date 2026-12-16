//! Flat encodings shared with `dev.composter.bridge.Codec` / `Natives` / `Bridge`.
//!
//! Pure data conversion without JNI types so the layouts can be unit-tested without starting a
//! JVM.

use std::sync::Arc;

use composter_core::extension::{
    DamageCause, EntitySnapshot, InteractAction, InventoryOp, PlayerSnapshot,
};
use composter_core::session::{
    Edition, Enchantment, EntityKind, Face, GameMode, Hand, ItemMeta, ItemStack, Slot,
};
use uuid::Uuid;

/// Flag bits in a packed stack's `flags` word.
const FLAG_UNBREAKABLE: i32 = 1;
const FLAG_HAS_NAME: i32 = 2;
/// The stack carries extra vanilla components (custom model data, attribute modifiers, persistent
/// data of plugins ...) as the hex of their network-NBT bytes, after the name.
const FLAG_HAS_COMPONENTS: i32 = 4;

pub(crate) fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub(crate) fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// The components that travel to the bridge for `meta`: the preserved disk components, with
/// the modelled `stored_enchantments` and `repair_cost` folded in (the bridge stores them
/// opaquely, so a plugin that rewrites a stack keeps them).
fn bridge_components(meta: &ItemMeta) -> Option<Vec<u8>> {
    if meta.stored_enchantments.is_empty() && meta.repair_cost == 0 && meta.container.is_none() {
        return meta.disk_components.as_ref().map(|c| c.as_bytes().to_vec());
    }
    let mut components = meta
        .disk_components
        .as_ref()
        .map(composter_world::ItemDiskComponents::to_nbt)
        .unwrap_or_default();
    if let Some(slots) = meta.container.as_deref() {
        let previous = components.get("minecraft:container").or_else(|| components.get("container"));
        if let Some(contents) = composter_anvil::portable_contents_tag(slots, previous) {
            components.0.remove("container");
            components.insert("minecraft:container", contents);
        }
    }
    if !meta.stored_enchantments.is_empty() {
        let mut stored = composter_nbt::Compound::new();
        for e in &meta.stored_enchantments {
            if let Some(name) = composter_data::enchantments::name(u32::from(e.id)) {
                stored.insert(name, i32::from(e.level));
            }
        }
        components.insert("minecraft:stored_enchantments", stored);
    }
    if meta.repair_cost > 0 {
        components.insert(
            "minecraft:repair_cost",
            i32::try_from(meta.repair_cost).unwrap_or(i32::MAX),
        );
    }
    composter_world::ItemDiskComponents::from_nbt(components)
        .ok()
        .map(|c| c.as_bytes().to_vec())
}

/// Inverse of [`bridge_components`]: the modelled parts and the remaining disk components.
fn unfold_components(
    components: composter_world::ItemDiskComponents,
) -> (Vec<Enchantment>, u32, Option<composter_world::ItemDiskComponents>) {
    let mut nbt = components.to_nbt();
    let mut stored = Vec::new();
    let mut repair_cost = 0;
    let mut touched = false;
    if let Some(composter_nbt::Tag::Compound(map)) = nbt.0.remove("minecraft:stored_enchantments") {
        touched = true;
        for (name, level) in &map.0 {
            let level = match level {
                composter_nbt::Tag::Int(l) => i64::from(*l),
                _ => continue,
            };
            if let Some(id) = composter_data::enchantments::id(name)
                && (1..=255).contains(&level)
            {
                stored.push(Enchantment {
                    id: id as u16,
                    level: level as u8,
                });
            }
        }
    }
    if let Some(composter_nbt::Tag::Int(cost)) = nbt.0.remove("minecraft:repair_cost") {
        touched = true;
        repair_cost = u32::try_from(cost).unwrap_or(0);
    }
    let rest = if !touched {
        // Nothing modelled in there: the components stay exactly as they were.
        Some(components)
    } else if nbt.is_empty() {
        None
    } else {
        composter_world::ItemDiskComponents::from_nbt(nbt).ok()
    };
    (stored, repair_cost, rest)
}

/// Entity kind code for a dropped item (`Dto.EntityInfo.KIND_ITEM`).
const ENTITY_KIND_ITEM: f64 = 1.0;

/// Packed list of optional item stacks (see `dev.composter.bridge.Codec`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PackedStacks {
    pub ints: Vec<i32>,
    pub strs: Vec<String>,
}

/// Why decoding a packed stack from Java failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StackDecodeError {
    /// Array structure did not match the `Codec` wire layout (bug in the caller).
    Malformed(&'static str),
    /// Well-formed layout, but a numeric field was outside the Rust type's valid range.
    InvalidValue,
}

pub(crate) fn encode_stacks(stacks: &[Option<ItemStack>]) -> PackedStacks {
    let mut ints = Vec::with_capacity(1 + stacks.len());
    let mut strs = Vec::new();
    ints.push(i32::try_from(stacks.len()).unwrap_or(i32::MAX));
    for slot in stacks {
        push_stack(slot.as_ref(), &mut ints, &mut strs);
    }
    PackedStacks { ints, strs }
}

pub(crate) fn encode_stack(stack: Option<&ItemStack>) -> PackedStacks {
    let mut ints = Vec::with_capacity(8);
    let mut strs = Vec::new();
    ints.push(1);
    push_stack(stack, &mut ints, &mut strs);
    PackedStacks { ints, strs }
}

fn push_stack(stack: Option<&ItemStack>, ints: &mut Vec<i32>, strs: &mut Vec<String>) {
    let Some(s) = stack else {
        ints.push(0);
        return;
    };
    let components = s.meta.as_deref().and_then(bridge_components);
    let (flags, lore_len, ench_len) = match s.meta.as_deref() {
        Some(meta) => {
            let mut f = 0;
            if meta.unbreakable {
                f |= FLAG_UNBREAKABLE;
            }
            if meta.custom_name.is_some() {
                f |= FLAG_HAS_NAME;
            }
            if components.is_some() {
                f |= FLAG_HAS_COMPONENTS;
            }
            (
                f,
                i32::try_from(meta.lore.len()).unwrap_or(i32::MAX),
                i32::try_from(meta.enchantments.len()).unwrap_or(i32::MAX),
            )
        }
        None => (0, 0, 0),
    };
    ints.push(1);
    ints.push(i32::try_from(s.item).unwrap_or(i32::MAX));
    ints.push(i32::from(s.count));
    ints.push(i32::from(s.damage));
    ints.push(flags);
    ints.push(lore_len);
    ints.push(ench_len);
    if let Some(meta) = s.meta.as_deref() {
        for ench in &meta.enchantments {
            ints.push(i32::from(ench.id));
            ints.push(i32::from(ench.level));
        }
        if let Some(name) = &meta.custom_name {
            strs.push(name.clone());
        }
        if let Some(components) = components {
            strs.push(to_hex(&components));
        }
        strs.extend(meta.lore.iter().cloned());
    }
}

/// Decodes a packed single stack (`N == 1`).
pub(crate) fn decode_single_stack(
    ints: &[i32],
    strs: &[String],
) -> Result<Option<ItemStack>, StackDecodeError> {
    let mut stacks = decode_stacks(ints, strs)?;
    if stacks.len() != 1 {
        return Err(StackDecodeError::Malformed(
            "expected a packed single stack (N == 1)",
        ));
    }
    Ok(stacks.remove(0))
}

/// Decodes a packed stack list (`N` stacks).
pub(crate) fn decode_stacks(
    ints: &[i32],
    strs: &[String],
) -> Result<Vec<Option<ItemStack>>, StackDecodeError> {
    let (&n, rest) = ints.split_first().ok_or(StackDecodeError::Malformed(
        "packed stack ints array is empty",
    ))?;
    let n = usize::try_from(n).map_err(|_| StackDecodeError::Malformed("negative stack count"))?;
    let (mut at, mut sat) = (0, 0);
    let mut out = Vec::with_capacity(n.min(64));
    for _ in 0..n {
        out.push(decode_stack_at(rest, strs, &mut at, &mut sat)?);
    }
    Ok(out)
}

fn decode_stack_at(
    rest: &[i32],
    strs: &[String],
    at_ref: &mut usize,
    sat_ref: &mut usize,
) -> Result<Option<ItemStack>, StackDecodeError> {
    let mut at = *at_ref;
    let mut sat = *sat_ref;
    let tag = *rest
        .get(at)
        .ok_or(StackDecodeError::Malformed("missing stack presence tag"))?;
    at += 1;
    if tag == 0 {
        *at_ref = at;
        return Ok(None);
    }
    if tag != 1 {
        return Err(StackDecodeError::Malformed(
            "stack presence tag must be 0 or 1",
        ));
    }
    if rest.len() < at + 6 {
        return Err(StackDecodeError::Malformed("truncated stack header"));
    }
    let raw_item = rest[at];
    let raw_count = rest[at + 1];
    let raw_damage = rest[at + 2];
    let flags = rest[at + 3];
    let raw_lore = rest[at + 4];
    let raw_ench = rest[at + 5];
    at += 6;

    if raw_lore < 0 || raw_ench < 0 {
        return Err(StackDecodeError::Malformed(
            "negative lore or enchantment count",
        ));
    }
    let lore_count = usize::try_from(raw_lore)
        .map_err(|_| StackDecodeError::Malformed("lore count overflow"))?;
    let ench_count = usize::try_from(raw_ench)
        .map_err(|_| StackDecodeError::Malformed("enchantment count overflow"))?;
    let ench_ints = ench_count
        .checked_mul(2)
        .ok_or(StackDecodeError::Malformed("enchantment list overflow"))?;
    if rest.len() < at + ench_ints {
        return Err(StackDecodeError::Malformed("truncated enchantment list"));
    }

    let mut enchantments = Vec::with_capacity(ench_count);
    for _ in 0..ench_count {
        let id = u16::try_from(rest[at]).map_err(|_| StackDecodeError::InvalidValue)?;
        let level = u8::try_from(rest[at + 1]).map_err(|_| StackDecodeError::InvalidValue)?;
        at += 2;
        enchantments.push(Enchantment { id, level });
    }

    let custom_name = if flags & FLAG_HAS_NAME != 0 {
        let s = strs
            .get(sat)
            .ok_or(StackDecodeError::Malformed("missing custom name string"))?;
        sat += 1;
        Some(s.clone())
    } else {
        None
    };

    let disk_components = if flags & FLAG_HAS_COMPONENTS != 0 {
        let hex = strs
            .get(sat)
            .ok_or(StackDecodeError::Malformed("missing components string"))?;
        sat += 1;
        let bytes = from_hex(hex).ok_or(StackDecodeError::Malformed("components are not hex"))?;
        Some(
            composter_world::ItemDiskComponents::from_bytes(&bytes)
                .map_err(|_| StackDecodeError::InvalidValue)?,
        )
    } else {
        None
    };

    if strs.len() < sat + lore_count {
        return Err(StackDecodeError::Malformed("truncated lore lines"));
    }
    let lore = strs[sat..sat + lore_count].to_vec();
    let unbreakable = flags & FLAG_UNBREAKABLE != 0;

    let item = u32::try_from(raw_item).map_err(|_| StackDecodeError::InvalidValue)?;
    let count = u8::try_from(raw_count).map_err(|_| StackDecodeError::InvalidValue)?;
    let damage = u16::try_from(raw_damage).map_err(|_| StackDecodeError::InvalidValue)?;

    let (stored_enchantments, repair_cost, mut disk_components) = match disk_components {
        Some(c) => unfold_components(c),
        None => (Vec::new(), 0, None),
    };
    let mut container = None;
    if composter_data::items::is_shulker_box(item)
        && let Some(raw) = disk_components.as_ref()
    {
        let mut entries = raw.to_nbt();
        if entries.get("!minecraft:container").is_none()
            && entries.get("container").is_none()
            && let Some(value) = entries.get("minecraft:container")
            && let Some(slots) = composter_anvil::canonical_portable_contents(value)
        {
            entries.0.remove("minecraft:container");
            container = Some(slots);
            disk_components = if entries.is_empty() {
                None
            } else {
                Some(composter_world::ItemDiskComponents::from_nbt(entries)
                    .map_err(|_| StackDecodeError::InvalidValue)?)
            };
        }
    }
    let meta = if container.is_none()
        && custom_name.is_none()
        && lore.is_empty()
        && enchantments.is_empty()
        && stored_enchantments.is_empty()
        && repair_cost == 0
        && !unbreakable
        && disk_components.is_none()
    {
        None
    } else {
        Some(Arc::new(ItemMeta {
            custom_name_component: None,
            custom_name,
            lore,
            enchantments,
            stored_enchantments,
            repair_cost,
            unbreakable,
            container,
            disk_components,
        }))
    };

    *at_ref = at;
    *sat_ref = sat + lore_count;
    Ok(Some(ItemStack {
        item,
        count,
        damage,
        meta,
    }))
}

pub(crate) fn encode_game_mode(mode: GameMode) -> i32 {
    match mode {
        GameMode::Survival => 0,
        GameMode::Creative => 1,
        GameMode::Adventure => 2,
        GameMode::Spectator => 3,
    }
}

pub(crate) fn decode_game_mode(mode: i32) -> Option<GameMode> {
    match mode {
        0 => Some(GameMode::Survival),
        1 => Some(GameMode::Creative),
        2 => Some(GameMode::Adventure),
        3 => Some(GameMode::Spectator),
        _ => None,
    }
}

pub(crate) fn encode_edition(edition: Edition) -> i32 {
    match edition {
        Edition::Java => 0,
        Edition::Bedrock => 1,
    }
}

pub(crate) fn encode_hand(hand: Hand) -> i32 {
    match hand {
        Hand::Main => 0,
        Hand::Off => 1,
    }
}

pub(crate) fn encode_face(face: Option<Face>) -> i32 {
    match face {
        Some(Face::Down) => 0,
        Some(Face::Up) => 1,
        Some(Face::North) => 2,
        Some(Face::South) => 3,
        Some(Face::West) => 4,
        Some(Face::East) => 5,
        None => -1,
    }
}

pub(crate) fn encode_interact_action(action: InteractAction) -> i32 {
    match action {
        InteractAction::LeftClickBlock => 0,
        InteractAction::RightClickBlock => 1,
        InteractAction::LeftClickAir => 2,
        InteractAction::RightClickAir => 3,
    }
}

pub(crate) fn encode_damage_cause(cause: DamageCause) -> (i32, Option<Uuid>) {
    match cause {
        DamageCause::Fall | DamageCause::EnderPearl => (0, None),
        DamageCause::Void => (1, None),
        DamageCause::Starvation => (2, None),
        DamageCause::Attack { attacker } => (3, Some(attacker)),
        DamageCause::Projectile { shooter } => (15, shooter),
        DamageCause::Kill => (4, None),
        DamageCause::Custom | DamageCause::Generic => (5, None),
        DamageCause::Magic => (13, None),
        DamageCause::Wither => (14, None),
        DamageCause::Drowning => (6, None),
        DamageCause::Fire => (7, None),
        DamageCause::OnFire => (8, None),
        DamageCause::Explosion => (9, None),
        DamageCause::Lightning => (10, None),
        DamageCause::Border => (11, None),
        DamageCause::Lava => (12, None),
        DamageCause::FallingBlock => (16, None),
        DamageCause::Cramming => (17, None),
        DamageCause::Freeze => (18, None),
        DamageCause::SonicBoom { attacker } => (19, Some(attacker)),
        DamageCause::Cactus | DamageCause::SweetBerryBush | DamageCause::Stalagmite => (20, None),
        DamageCause::HotFloor => (21, None),
        DamageCause::FallingStalactite => (16, None),
    }
}

pub(crate) fn encode_slot(slot: Slot) -> (i32, i32) {
    match slot {
        Slot::Cursor => (0, 0),
        Slot::Inventory(i) => (1, i32::from(i)),
        Slot::Craft(i) => (2, i32::from(i)),
        Slot::CraftResult => (3, 0),
        Slot::Container(i) => (4, i32::from(i)),
    }
}

pub(crate) fn decode_slot(kind: i32, index: i32) -> Option<Slot> {
    match kind {
        0 => (index == 0).then_some(Slot::Cursor),
        1 => u8::try_from(index).ok().map(Slot::Inventory),
        2 => u8::try_from(index).ok().map(Slot::Craft),
        3 => (index == 0).then_some(Slot::CraftResult),
        4 => u8::try_from(index).ok().map(Slot::Container),
        _ => None,
    }
}

pub(crate) fn encode_inventory_op(op: &InventoryOp) -> (Vec<i32>, PackedStacks) {
    match op {
        InventoryOp::Move { from, to, count } => {
            let (fk, fi) = encode_slot(*from);
            let (tk, ti) = encode_slot(*to);
            (
                vec![0, fk, fi, tk, ti, i32::from(*count)],
                encode_stack(None),
            )
        }
        InventoryOp::Swap { a, b } => {
            let (ak, ai) = encode_slot(*a);
            let (bk, bi) = encode_slot(*b);
            (vec![1, ak, ai, bk, bi], encode_stack(None))
        }
        InventoryOp::Drop { from, count } => {
            let (fk, fi) = encode_slot(*from);
            (vec![2, fk, fi, i32::from(*count)], encode_stack(None))
        }
        InventoryOp::Craft { times, to, result } => {
            let (has_to, tk, ti) = match to {
                Some(slot) => {
                    let (k, i) = encode_slot(*slot);
                    (1, k, i)
                }
                None => (0, 0, 0),
            };
            (
                vec![3, i32::from(*times), has_to, tk, ti],
                encode_stack(Some(result)),
            )
        }
        InventoryOp::CreativeSet { slot, item } => {
            let (k, i) = encode_slot(*slot);
            (
                vec![4, k, i, i32::from(item.is_some())],
                encode_stack(item.as_ref()),
            )
        }
    }
}

/// 17-element player state array matching `Codec.PLAYER_NUMBERS`.
pub(crate) fn player_state_array(s: &PlayerSnapshot) -> [f64; 17] {
    [
        s.position.x,
        s.position.y,
        s.position.z,
        f64::from(s.rotation.yaw),
        f64::from(s.rotation.pitch),
        if s.on_ground { 1.0 } else { 0.0 },
        f64::from(encode_game_mode(s.game_mode)),
        f64::from(s.entity_id),
        f64::from(s.health),
        f64::from(s.food),
        f64::from(s.saturation),
        if s.dead { 1.0 } else { 0.0 },
        if s.sneaking { 1.0 } else { 0.0 },
        if s.sprinting { 1.0 } else { 0.0 },
        f64::from(s.held_slot),
        if s.op { 1.0 } else { 0.0 },
        f64::from(encode_edition(s.profile.edition)),
    ]
}

/// 8-element entity state array matching `Codec.ENTITY_NUMBERS`.
pub(crate) fn entity_state_array(e: &EntitySnapshot) -> [f64; 8] {
    let kind = match e.kind {
        EntityKind::Item { .. } => ENTITY_KIND_ITEM,
        EntityKind::Player
        | EntityKind::Projectile { .. }
        | EntityKind::Mob(_)
        | EntityKind::PrimedTnt { .. }
        | EntityKind::FallingBlock { .. }
        | EntityKind::Lightning
        | EntityKind::AreaEffectCloud { .. }
        | EntityKind::EndCrystal { .. }
        | EntityKind::Vehicle(_)
        | EntityKind::Hanging(_)
        | EntityKind::Special(_)
        | EntityKind::ExperienceOrb { .. } => 0.0,
    };
    [
        kind,
        e.position.x,
        e.position.y,
        e.position.z,
        e.velocity.x,
        e.velocity.y,
        e.velocity.z,
        f64::from(e.age),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_and_unpack_empty_stack() {
        let p = encode_stack(None);
        assert_eq!(p.ints, [1, 0]);
        assert!(p.strs.is_empty());
        assert_eq!(decode_single_stack(&p.ints, &p.strs), Ok(None));
    }

    #[test]
    fn shulker_templates_preserve_real_children_and_reject_opaque_projection() {
        let mut child = ItemStack::new(composter_data::items::id("minecraft:apple").unwrap(), 3);
        child.meta = Some(Arc::new(ItemMeta {
            custom_name: Some("orchard".into()),
            lore: vec!["test".into()],
            ..Default::default()
        }));
        let mut slots = vec![None; 27];
        slots[26] = Some(child);
        let mut stack = ItemStack::new(composter_data::items::id("minecraft:blue_shulker_box").unwrap(), 1);
        stack.meta = Some(Arc::new(ItemMeta {
            container: Some(slots.clone().into()),
            ..Default::default()
        }));
        let packed = encode_stack(Some(&stack));
        assert_eq!(decode_single_stack(&packed.ints, &packed.strs).unwrap(), Some(stack.clone()));
        let composter_nbt::Tag::List(mut entries) = composter_anvil::portable_contents_tag(&slots, None).unwrap() else {
            panic!("container list");
        };
        let mut changed = slots.clone();
        changed[26].as_mut().unwrap().count = 1;
        let previous = composter_nbt::Tag::List(entries.clone());
        assert_eq!(composter_anvil::portable_contents_tag(&slots, Some(&previous)), Some(previous.clone()));
        assert_eq!(composter_anvil::portable_contents_tag(&changed, Some(&previous)),
            composter_anvil::portable_contents_tag(&changed, None));
        assert_ne!(composter_anvil::portable_contents_tag(&changed, Some(&previous)), Some(previous));
        entries.push(entries[0].clone());
        let nbt = composter_nbt::Compound::new().with("minecraft:container", composter_nbt::Tag::List(entries));
        stack.meta = Some(Arc::new(ItemMeta {
            disk_components: Some(composter_world::ItemDiskComponents::from_nbt(nbt).unwrap()),
            ..Default::default()
        }));
        let packed = encode_stack(Some(&stack));
        assert_eq!(decode_single_stack(&packed.ints, &packed.strs).unwrap(), Some(stack));
    }

    #[test]
    fn pack_and_unpack_plain_stack_keeps_meta_none() {
        let stack = ItemStack {
            item: 42,
            count: 16,
            damage: 3,
            meta: None,
        };
        let p = encode_stack(Some(&stack));
        assert_eq!(p.ints, [1, 1, 42, 16, 3, 0, 0, 0]);
        assert!(p.strs.is_empty());
        assert_eq!(decode_single_stack(&p.ints, &p.strs), Ok(Some(stack)));
    }

    #[test]
    fn pack_and_unpack_rich_stack() {
        let stack = ItemStack {
            item: 99,
            count: 1,
            damage: 12,
            meta: Some(Arc::new(ItemMeta {
                custom_name_component: None,
                custom_name: Some("§6Excalibur".into()),
                lore: vec!["Line 1".into(), "Line 2".into()],
                enchantments: vec![
                    Enchantment { id: 5, level: 3 },
                    Enchantment { id: 12, level: 1 },
                ],
                stored_enchantments: Vec::new(),
                repair_cost: 0,
                unbreakable: true,
                container: None,
                disk_components: None,
            })),
        };
        let p = encode_stack(Some(&stack));
        assert_eq!(p.ints, [1, 1, 99, 1, 12, 3, 2, 2, 5, 3, 12, 1]);
        assert_eq!(p.strs, ["§6Excalibur", "Line 1", "Line 2"]);
        assert_eq!(decode_single_stack(&p.ints, &p.strs), Ok(Some(stack)));
    }

    #[test]
    fn unmodelled_components_ride_along_as_hex() {
        let bytes = [10u8, 0];
        let stack = ItemStack {
            item: 7,
            count: 1,
            damage: 0,
            meta: Some(Arc::new(ItemMeta {
                custom_name_component: None,
                custom_name: None,
                lore: Vec::new(),
                enchantments: Vec::new(),
                stored_enchantments: Vec::new(),
                repair_cost: 0,
                unbreakable: false,
                container: None,
                disk_components: Some(composter_world::ItemDiskComponents::from_bytes(&bytes).unwrap()),
            })),
        };
        let p = encode_stack(Some(&stack));
        assert_eq!(p.ints[5] & 4, 4, "the components flag is set");
        assert!(p.strs.iter().any(|s| s == "0a00"), "{:?}", p.strs);
        let back = decode_single_stack(&p.ints, &p.strs).unwrap().unwrap();
        assert_eq!(back, stack);
        assert_eq!(
            back.meta
                .as_ref()
                .unwrap()
                .disk_components
                .as_ref()
                .unwrap()
                .as_bytes(),
            bytes
        );
    }

    #[test]
    fn encode_multiple_stacks_preserves_order_and_empties() {
        let a = ItemStack::new(1, 5);
        let b = ItemStack {
            item: 2,
            count: 1,
            damage: 0,
            meta: Some(Arc::new(ItemMeta {
                custom_name_component: None,
                custom_name: None,
                lore: vec!["only lore".into()],
                enchantments: Vec::new(),
                stored_enchantments: Vec::new(),
                repair_cost: 0,
                unbreakable: false,
                container: None,
                disk_components: None,
            })),
        };
        let p = encode_stacks(&[Some(a), None, Some(b)]);
        assert_eq!(
            p.ints,
            [
                3, // N = 3
                1, 1, 5, 0, 0, 0, 0, // slot 0
                0, // slot 1 (empty)
                1, 2, 1, 0, 0, 1, 0, // slot 2
            ]
        );
        assert_eq!(p.strs, ["only lore"]);
    }

    #[test]
    fn decode_rejects_malformed_and_out_of_range() {
        assert!(matches!(
            decode_single_stack(&[], &[]),
            Err(StackDecodeError::Malformed(_))
        ));
        assert!(matches!(
            decode_single_stack(&[2, 0, 0], &[]),
            Err(StackDecodeError::Malformed(_))
        ));
        assert!(matches!(
            decode_single_stack(&[1, 1, 10, 1, 0, 2, 0, 0], &[]),
            Err(StackDecodeError::Malformed(_))
        ));
        assert_eq!(
            decode_single_stack(&[1, 1, -1, 1, 0, 0, 0, 0], &[]),
            Err(StackDecodeError::InvalidValue)
        );
        assert_eq!(
            decode_single_stack(&[1, 1, 10, 300, 0, 0, 0, 0], &[]),
            Err(StackDecodeError::InvalidValue)
        );
    }

    #[test]
    fn slot_round_trip() {
        for slot in [
            Slot::Cursor,
            Slot::Inventory(0),
            Slot::Inventory(40),
            Slot::Craft(3),
            Slot::CraftResult,
            Slot::Container(53),
        ] {
            let (k, i) = encode_slot(slot);
            assert_eq!(decode_slot(k, i), Some(slot));
        }
        assert_eq!(decode_slot(0, 1), None);
        assert_eq!(decode_slot(3, 1), None);
        assert_eq!(decode_slot(5, 0), None);
        assert_eq!(decode_slot(1, -1), None);
        assert_eq!(decode_slot(1, 256), None);
    }

    #[test]
    fn inventory_ops_encode_to_documented_layout() {
        let (op, stack) = encode_inventory_op(&InventoryOp::Move {
            from: Slot::Inventory(0),
            to: Slot::Cursor,
            count: 4,
        });
        assert_eq!(op, [0, 1, 0, 0, 0, 4]);
        assert_eq!(stack.ints, [1, 0]);

        let (op, _) = encode_inventory_op(&InventoryOp::Swap {
            a: Slot::Inventory(0),
            b: Slot::Inventory(40),
        });
        assert_eq!(op, [1, 1, 0, 1, 40]);

        let (op, _) = encode_inventory_op(&InventoryOp::Drop {
            from: Slot::Container(5),
            count: 2,
        });
        assert_eq!(op, [2, 4, 5, 2]);

        let result = ItemStack::new(7, 4);
        let (op, stack) = encode_inventory_op(&InventoryOp::Craft {
            times: 1,
            to: Some(Slot::Cursor),
            result: result.clone(),
        });
        assert_eq!(op, [3, 1, 1, 0, 0]);
        assert_eq!(
            decode_single_stack(&stack.ints, &stack.strs),
            Ok(Some(result))
        );

        let (op, stack) = encode_inventory_op(&InventoryOp::CreativeSet {
            slot: Slot::Inventory(8),
            item: None,
        });
        assert_eq!(op, [4, 1, 8, 0]);
        assert_eq!(stack.ints, [1, 0]);
    }
}
