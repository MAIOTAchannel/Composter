//! Container block entities (chests, barrels and furnaces) in the `block_entities` list
//! of a chunk (`ChestBlockEntity`, `BarrelBlockEntity`, `BaseContainerBlockEntity`,
//! `ContainerHelper`, `RandomizableContainerBlockEntity`).
//!
//! Vanilla stores a container as `{id, x, y, z, keepPacked, Items: [{Slot, id, count,
//! components}], CustomName?, lock?, components?, LootTable?, LootTableSeed?}`. Here:
//!
//! * On load, an entry becomes [`BlockEntity::Container`] (27 slots, `custom_name`) only when
//!   the block at its position really is of that kind (`composter_data::blocks::block_entity_type`).
//!   Entries for other positions are ignored (and dropped on save, like vanilla would).
//!   A chest with an unrolled `LootTable` loads as empty. Shulker boxes with an unrolled
//!   loot table or unreadable slots retain their opaque payload.
//! * On save, the in-memory containers are written back merged into what is on disk, so keys
//!   this crate does not model (`lock`, `components`, ...) survive.
//!   A container that is unchanged compared with the disk entry is left **byte for byte
//!   untouched**, which keeps an unopened loot chest's `LootTable`. A changed container has its
//!   `Items` replaced entirely and its `LootTable`/`LootTableSeed` removed (opening a loot chest
//!   rolls the table in vanilla anyway); unchanged item stacks keep their original compound,
//!   including components this crate does not model.
//! * Comparators round-trip their vanilla integer `OutputSignal`, retaining additional keys.
//! * Furnaces retain their three slots, title, cook timers, burn timers and speed multiplier.
//! * Moving pistons retain their native placeholder and block entity on disk and resume
//!   from the saved progress on load. Unsupported payloads keep their original entry.
//! * Block entities of other kinds stay untouched, except that an entry whose position no
//!   longer holds a block of its kind is dropped, and a modelled container that is no longer
//!   in the chunk disappears from disk.
//!
//! Block entities with `keepPacked: true` (waiting for their chunk neighbours in vanilla) are
//! treated like any other entry and written back with `keepPacked: false` once modified.

use std::collections::HashMap;

use composter_nbt::{Compound, Tag};
use composter_world::{
    BlockEntity, BlockPos, BlockState, BrewingStand, Chunk, ChunkPos, EndGateway, Furnace,
};

use crate::item_nbt::{self, LoadReport};
use crate::misc_block_entities as misc;

/// Slots of a chest-like container.
pub(crate) const CONTAINER_SLOTS: usize = 27;
/// Slots of a hopper.
const HOPPER_SLOTS: usize = 5;
/// Slots of a dropper or dispenser.
const DISPENSER_SLOTS: usize = 9;
const MODELLED: [&str; 11] = [
    "minecraft:crafter",
    "minecraft:end_gateway",
    "minecraft:brewing_stand",
    "minecraft:comparator",
    "minecraft:chest",
    "minecraft:trapped_chest",
    "minecraft:barrel",
    "minecraft:shulker_box",
    "minecraft:hopper",
    "minecraft:dropper",
    "minecraft:dispenser",
];

fn normalized_id(c: &Compound) -> Option<String> {
    let id = c.get_str("id")?;
    Some(if id.contains(':') {
        id.to_string()
    } else {
        format!("minecraft:{id}")
    })
}

/// Whether `id` is a block entity type of a registered block. Entries of any other type come
/// from mods or newer versions and are kept verbatim: they cannot be judged here.
fn is_known_type(id: &str) -> bool {
    static KNOWN: std::sync::LazyLock<std::collections::HashSet<&'static str>> =
        std::sync::LazyLock::new(|| {
            (0..composter_data::blocks::STATE_COUNT)
                .filter_map(|s| composter_data::blocks::block_entity_type(BlockState(s)))
                .collect()
        });
    KNOWN.contains(id)
}

fn is_modelled(id: &str) -> bool {
    MODELLED.contains(&id) || is_furnace(id) || misc::handles(id)
}

fn is_furnace(id: &str) -> bool {
    matches!(
        id,
        "minecraft:furnace" | "minecraft:blast_furnace" | "minecraft:smoker"
    )
}

/// Position of an entry if it has `x`, `y`, `z` ints.
fn position(c: &Compound) -> Option<(i32, i32, i32)> {
    Some((c.get_i32("x")?, c.get_i32("y")?, c.get_i32("z")?))
}

/// Local coordinates when the position lies in the chunk's column.
fn local(pos: ChunkPos, (x, _, z): (i32, i32, i32)) -> Option<(usize, usize)> {
    let lx = x.wrapping_sub(pos.x.wrapping_mul(16));
    let lz = z.wrapping_sub(pos.z.wrapping_mul(16));
    ((0..16).contains(&lx) && (0..16).contains(&lz)).then_some((lx as usize, lz as usize))
}

/// The block entity type id of the block currently at `p` in `chunk`.
fn expected_type(chunk: &Chunk, p: (i32, i32, i32)) -> Option<&'static str> {
    let (lx, lz) = local(chunk.pos, p)?;
    if !(chunk.min_y()..chunk.min_y() + chunk.height_blocks()).contains(&p.1) {
        return None;
    }
    let state: BlockState = chunk.get_block(lx, p.1, lz);
    composter_data::blocks::block_entity_type(state)
}

/// Decodes one container entry (no checks of the position).
pub(crate) fn decode_container(entry: &Compound, report: &mut LoadReport) -> BlockEntity {
    decode_container_slots(entry, CONTAINER_SLOTS, report)
}

/// Slots of the container block entity type `id`.
fn slots_of(id: &str) -> usize {
    match id {
        "minecraft:hopper" => HOPPER_SLOTS,
        "minecraft:dropper" | "minecraft:dispenser" | "minecraft:crafter" => DISPENSER_SLOTS,
        "minecraft:brewing_stand" => 5,
        _ => CONTAINER_SLOTS,
    }
}

fn decode_crafter(entry: &Compound, report: &mut LoadReport) -> BlockEntity {
    let BlockEntity::Container {
        items, custom_name, ..
    } = decode_container_slots(entry, DISPENSER_SLOTS, report)
    else {
        unreachable!("decode_container_slots builds a container");
    };
    let mut disabled = 0u16;
    if let Some(Tag::IntArray(slots)) = entry.get("disabled_slots") {
        // `slotCanBeDisabled`: only an empty slot can be disabled.
        for slot in slots {
            if let Ok(n) = usize::try_from(*slot)
                && n < DISPENSER_SLOTS
                && items[n].is_none()
            {
                disabled |= 1 << n;
            }
        }
    }
    BlockEntity::Crafter(composter_world::Crafter {
        items,
        custom_name,
        disabled,
        triggered: entry.get_i32("triggered").unwrap_or(0) != 0,
        crafting_ticks: entry.get_i32("crafting_ticks_remaining").unwrap_or(0),
    })
}

fn decode_hopper(entry: &Compound, report: &mut LoadReport) -> BlockEntity {
    let BlockEntity::Container {
        items, custom_name, ..
    } = decode_container_slots(entry, HOPPER_SLOTS, report)
    else {
        unreachable!("decode_container_slots builds a container");
    };
    BlockEntity::Hopper {
        items,
        custom_name,
        cooldown: entry.get_i32("TransferCooldown").unwrap_or(-1),
    }
}

fn decode_container_slots(entry: &Compound, size: usize, report: &mut LoadReport) -> BlockEntity {
    let mut items = vec![None; size];
    // With a LootTable vanilla does not read Items at all (`tryLoadLootTable`).
    if entry.get("LootTable").is_none() {
        for (slot, stack) in item_nbt::decode_slot_list(entry.get("Items"), size, report) {
            items[slot] = Some(stack);
        }
    }
    let custom_name = entry.get("CustomName").map(item_nbt::flatten_text);
    let loot_table = match entry.get("LootTable") {
        Some(Tag::String(table)) => Some((
            table.clone(),
            match entry.get("LootTableSeed") {
                Some(Tag::Long(seed)) => *seed,
                _ => 0,
            },
        )),
        _ => None,
    };
    BlockEntity::Container {
        items,
        custom_name,
        loot_table,
        metadata: composter_world::ContainerMetadata::capture(entry),
    }
}

fn decode_gateway(entry: &Compound) -> EndGateway {
    let exit_portal = match entry.get("exit_portal") {
        Some(Tag::IntArray(a)) if a.len() == 3 => Some([a[0], a[1], a[2]]),
        _ => None,
    };
    EndGateway {
        age: entry.get("Age").and_then(item_nbt::int_of).unwrap_or(0).max(0),
        exit_portal,
        exact_teleport: entry
            .get("ExactTeleport")
            .and_then(item_nbt::int_of)
            .is_some_and(|v| v != 0),
    }
}

fn decode_brewing_stand(entry: &Compound, report: &mut LoadReport) -> BrewingStand {
    let mut stand = BrewingStand::default();
    for (slot, stack) in item_nbt::decode_slot_list(entry.get("Items"), 5, report) {
        stand.items[slot] = Some(stack);
    }
    let ticks = |key, default: u32| {
        entry
            .get_i32(key)
            .map_or(default, |v| v.max(0) as u32)
    };
    stand.custom_name = entry.get("CustomName").map(item_nbt::flatten_text);
    stand.brew_time = ticks("BrewTime", 0);
    stand.total_brew_time = ticks("total_brew_time", 400);
    stand.fuel = ticks("Fuel", 0);
    stand.total_fuel = ticks("total_fuel", 20);
    if let Some(Tag::Float(speed)) = entry.get("speed_multiplier") {
        stand.speed_multiplier_bits = speed.to_bits();
    }
    if stand.brew_time > 0 {
        stand.ingredient = stand.items[3].as_ref().map(|s| s.item);
    }
    stand
}

fn decode_furnace(entry: &Compound, report: &mut LoadReport) -> Furnace {
    let mut furnace = Furnace::default();
    for (slot, stack) in item_nbt::decode_slot_list(entry.get("Items"), 3, report) {
        furnace.items[slot] = Some(stack);
    }
    let ticks = |key| entry.get_i32(key).unwrap_or_default().max(0) as u32;
    furnace.custom_name = entry.get("CustomName").map(item_nbt::flatten_text);
    furnace.burn = ticks("lit_time_remaining");
    furnace.burn_total = ticks("lit_total_time");
    furnace.cook = ticks("cooking_time_spent");
    furnace.cook_total = ticks("cooking_total_time");
    if let Some(Tag::Float(speed)) = entry.get("speed_multiplier") {
        furnace.speed_multiplier_bits = speed.to_bits();
    }
    if let Some(Tag::Compound(used)) = entry.get("RecipesUsed") {
        for (recipe, count) in &used.0 {
            if let Some(count) = item_nbt::int_of(count).filter(|c| *c > 0) {
                furnace
                    .recipes_used
                    .insert(recipe.clone(), count.min(i64::from(i32::MAX)) as u32);
            }
        }
    }
    furnace
}

/// Fills `chunk` with the container block entities of `root["block_entities"]`.
pub(crate) fn load_into(chunk: &mut Chunk, root: &Compound, report: &mut LoadReport) {
    let Some(Tag::List(list)) = root.get("block_entities") else {
        return;
    };
    let mut counts = HashMap::new();
    for p in list.iter().filter_map(|tag| position(tag.as_compound()?)) {
        *counts.entry(p).or_insert(0usize) += 1;
    }
    for (index, tag) in list.iter().enumerate() {
        let Tag::Compound(entry) = tag else { continue };
        let (Some(id), Some(p)) = (normalized_id(entry), position(entry)) else {
            continue;
        };
        if id == "minecraft:piston" && expected_type(chunk, p) == Some("minecraft:piston") {
            if counts[&p] == 1
                && let Some((x, z)) = local(chunk.pos, p)
                && let Some((motion, state)) = crate::piston_nbt::decode(
                    entry,
                    BlockPos::new(p.0, p.1, p.2),
                    chunk.get_block(x, p.1, z),
                    index as u64,
                )
            {
                chunk.set_block(x, p.1, z, state);
                chunk.moving_pistons.push(motion);
            }
            continue;
        }
        if expected_type(chunk, p) != Some(id.as_str()) {
            continue;
        }
        if !is_modelled(&id) {
            let (x, z) = local(chunk.pos, p).expect("expected type is in this chunk");
            if composter_data::blocks::push_reaction(chunk.get_block(x, p.1, z))
                != composter_data::blocks::PushReaction::Popped
            {
                continue;
            }
            // Keep opaque content when an unmodeled block is pushed.
            let payload = entry.0.iter().any(|(key, value)| match key.as_str() {
                "id" | "x" | "y" | "z" | "keepPacked" => false,
                "Items" => !matches!(value, Tag::List(v) if v.is_empty()),
                "components" => !matches!(value, Tag::Compound(c) if c.0.is_empty()),
                _ => true,
            });
            if payload {
                chunk.set_block_entity(BlockPos::new(p.0, p.1, p.2), Some(BlockEntity::Opaque));
            }
            continue;
        }
        let entity = if misc::handles(&id) {
            let Some(entity) = misc::decode(&id, entry, report) else {
                continue;
            };
            entity
        } else if id == "minecraft:comparator" {
            BlockEntity::Comparator {
                output: entry.get_i32("OutputSignal").unwrap_or(0).clamp(0, 15) as u8,
            }
        } else if is_furnace(&id) {
            BlockEntity::Furnace(decode_furnace(entry, report))
        } else if id == "minecraft:shulker_box" {
            // Keep an unreadable legacy or external payload on disk without exposing an empty
            // editable box over it. Piston handling also protects opaque block entities.
            let skipped = report.skipped_stacks;
            let decoded = decode_container(entry, report);
            match decoded {
                BlockEntity::Container { ref items, .. }
                    if entry.get("LootTable").is_none()
                        && entry.get("Items").is_none_or(
                            |tag| matches!(tag, Tag::List(entries) if entries.len() <= CONTAINER_SLOTS),
                        )
                        && report.skipped_stacks == skipped
                        && !items
                            .iter()
                            .flatten()
                            .any(|item| composter_data::items::is_shulker_box(item.item)) =>
                {
                    decoded
                }
                _ => BlockEntity::Opaque,
            }
        } else if id == "minecraft:end_gateway" {
            BlockEntity::EndGateway(decode_gateway(entry))
        } else if id == "minecraft:hopper" {
            decode_hopper(entry, report)
        } else if id == "minecraft:crafter" {
            decode_crafter(entry, report)
        } else if id == "minecraft:brewing_stand" {
            BlockEntity::BrewingStand(decode_brewing_stand(entry, report))
        } else {
            decode_container_slots(entry, slots_of(&id), report)
        };
        chunk.set_block_entity(BlockPos::new(p.0, p.1, p.2), Some(entity));
    }
}

/// The `block_entities` list for saving `chunk`, given the list that is on disk.
pub(crate) fn merge_for_save(chunk: &Chunk, previous: Option<&Tag>) -> Vec<Tag> {
    let mut out = Vec::new();
    // Modelled entries on disk by position, for merging.
    let mut disk: HashMap<(i32, i32, i32), &Compound> = HashMap::new();
    if let Some(Tag::List(list)) = previous {
        for tag in list {
            let Tag::Compound(entry) = tag else {
                out.push(tag.clone());
                continue;
            };
            let (Some(id), Some(p)) = (normalized_id(entry), position(entry)) else {
                // Cannot be judged (vanilla ignores such entries); leave it alone.
                out.push(tag.clone());
                continue;
            };
            if local(chunk.pos, p).is_none() {
                out.push(tag.clone());
                continue;
            }
            if expected_type(chunk, p) == Some("minecraft:piston") {
                // Unsupported or ambiguous entries were left packed alongside their placeholder.
                out.push(tag.clone());
                continue;
            }
            if is_modelled(&id) {
                if expected_type(chunk, p) == Some(id.as_str())
                    && chunk.block_entity(BlockPos::new(p.0, p.1, p.2))
                        == Some(&BlockEntity::Opaque)
                {
                    out.push(tag.clone());
                    continue;
                }
                disk.insert(p, entry);
                continue;
            }
            if expected_type(chunk, p) == Some(id.as_str()) || !is_known_type(&id) {
                out.push(tag.clone());
            }
        }
    }
    // Block entities the generator produced that are not on disk yet (structure loot chests).
    for entry in &chunk.generated_block_entities {
        let (Some(id), Some(p)) = (normalized_id(entry), position(entry)) else { continue };
        if local(chunk.pos, p).is_none() || disk.contains_key(&p) || expected_type(chunk, p) != Some(id.as_str()) {
            continue;
        }
        if is_modelled(&id) && chunk.block_entity(BlockPos::new(p.0, p.1, p.2)) != Some(&BlockEntity::Opaque) {
            disk.insert(p, entry);
        } else {
            // Not modelled, or kept opaque (a pot still waiting for its loot table): written as generated.
            out.push(Tag::Compound(entry.clone()));
        }
    }
    let mut motions: Vec<_> = chunk.moving_pistons.iter().collect();
    motions.sort_by_key(|motion| motion.order);
    out.extend(motions.into_iter().map(crate::piston_nbt::encode));
    for (pos, entity) in chunk.block_entities() {
        if entity == &BlockEntity::Opaque {
            continue;
        }
        let p = (pos.x, pos.y, pos.z);
        let Some(id) = expected_type(chunk, p).filter(|id| is_modelled(id)) else {
            tracing::debug!(
                x = pos.x,
                y = pos.y,
                z = pos.z,
                "container block entity without a matching block is not saved"
            );
            continue;
        };
        let previous = disk
            .get(&p)
            .copied()
            .filter(|c| normalized_id(c).as_deref() == Some(id));
        match entity {
            other if misc::handles(id) => {
                if let Some(entry) = misc::encode(id, p, other, previous) {
                    out.push(Tag::Compound(entry));
                }
            }
            BlockEntity::Comparator { output } if id == "minecraft:comparator" => {
                let mut entry = previous.cloned().unwrap_or_default();
                entry.insert("id", id);
                entry.insert("x", p.0);
                entry.insert("y", p.1);
                entry.insert("z", p.2);
                entry.insert("OutputSignal", i32::from(*output));
                out.push(Tag::Compound(entry));
            }
            BlockEntity::Container {
                items,
                custom_name,
                loot_table,
                metadata,
            } if MODELLED.contains(&id) && id != "minecraft:comparator" =>
            {
                let mut entry = merge_container_loot(
                    previous,
                    id,
                    p,
                    items,
                    custom_name.as_deref(),
                    loot_table.as_ref(),
                );
                metadata.apply(&mut entry);
                out.push(Tag::Compound(entry));
            }
            BlockEntity::EndGateway(gateway) if id == "minecraft:end_gateway" => {
                let mut entry = previous.cloned().unwrap_or_default();
                entry.insert("id", id);
                entry.insert("x", p.0);
                entry.insert("y", p.1);
                entry.insert("z", p.2);
                entry.insert("Age", gateway.age);
                match gateway.exit_portal {
                    Some([x, y, z]) => {
                        entry.insert("exit_portal", Tag::IntArray(vec![x, y, z]));
                    }
                    None => {
                        entry.0.remove("exit_portal");
                    }
                }
                if gateway.exact_teleport {
                    entry.insert("ExactTeleport", true);
                } else {
                    entry.0.remove("ExactTeleport");
                }
                out.push(Tag::Compound(entry));
            }
            BlockEntity::Hopper {
                items,
                custom_name,
                cooldown,
            } if id == "minecraft:hopper" => {
                let mut entry = merge_container(previous, id, p, items, custom_name.as_deref());
                entry.insert("TransferCooldown", *cooldown);
                out.push(Tag::Compound(entry));
            }
            BlockEntity::Crafter(crafter) if id == "minecraft:crafter" => {
                if let Some(entry) = previous
                    && decode_crafter(entry, &mut LoadReport::default())
                        == BlockEntity::Crafter(crafter.clone())
                {
                    out.push(Tag::Compound(entry.clone()));
                    continue;
                }
                let mut entry =
                    merge_container(previous, id, p, &crafter.items, crafter.custom_name.as_deref());
                entry.insert("crafting_ticks_remaining", crafter.crafting_ticks);
                entry.insert(
                    "disabled_slots",
                    Tag::IntArray(
                        (0..DISPENSER_SLOTS as i32)
                            .filter(|n| crafter.disabled >> n & 1 == 1)
                            .collect(),
                    ),
                );
                entry.insert("triggered", i32::from(crafter.triggered));
                out.push(Tag::Compound(entry));
            }
            BlockEntity::BrewingStand(stand) if id == "minecraft:brewing_stand" => {
                if let Some(entry) = previous
                    && decode_brewing_stand(entry, &mut LoadReport::default()) == *stand
                {
                    out.push(Tag::Compound(entry.clone()));
                    continue;
                }
                let mut entry =
                    merge_container(previous, id, p, &stand.items, stand.custom_name.as_deref());
                entry.insert("keepPacked", false);
                entry.insert(
                    "speed_multiplier",
                    Tag::Float(f32::from_bits(stand.speed_multiplier_bits)),
                );
                for (key, value) in [
                    ("BrewTime", stand.brew_time),
                    ("total_brew_time", stand.total_brew_time),
                    ("Fuel", stand.fuel),
                    ("total_fuel", stand.total_fuel),
                ] {
                    entry.insert(key, value.min(i32::MAX as u32) as i32);
                }
                out.push(Tag::Compound(entry));
            }
            BlockEntity::Furnace(furnace) if is_furnace(id) => {
                if let Some(entry) = previous
                    && decode_furnace(entry, &mut LoadReport::default()) == *furnace
                {
                    out.push(Tag::Compound(entry.clone()));
                    continue;
                }
                let mut entry = merge_container(
                    previous,
                    id,
                    p,
                    &furnace.items,
                    furnace.custom_name.as_deref(),
                );
                entry.insert("keepPacked", false);
                entry.insert(
                    "speed_multiplier",
                    Tag::Float(f32::from_bits(furnace.speed_multiplier_bits)),
                );
                for (key, value) in [
                    ("lit_time_remaining", furnace.burn),
                    ("lit_total_time", furnace.burn_total),
                    ("cooking_time_spent", furnace.cook),
                    ("cooking_total_time", furnace.cook_total),
                ] {
                    entry.insert(key, value.min(i32::MAX as u32) as i32);
                }
                if furnace.recipes_used.is_empty() {
                    entry.0.remove("RecipesUsed");
                } else {
                    let mut used = Compound::new();
                    for (recipe, count) in &furnace.recipes_used {
                        used.insert(recipe.clone(), (*count).min(i32::MAX as u32) as i32);
                    }
                    entry.insert("RecipesUsed", used);
                }
                out.push(Tag::Compound(entry));
            }
            _ => {}
        }
    }
    out
}

fn merge_container(
    previous: Option<&Compound>,
    id: &str,
    p: (i32, i32, i32),
    items: &[Option<composter_world::ItemStack>],
    custom_name: Option<&str>,
) -> Compound {
    merge_container_loot(previous, id, p, items, custom_name, None)
}

fn merge_container_loot(
    previous: Option<&Compound>,
    id: &str,
    (x, y, z): (i32, i32, i32),
    items: &[Option<composter_world::ItemStack>],
    custom_name: Option<&str>,
    loot_table: Option<&(String, i64)>,
) -> Compound {
    let mut quiet = LoadReport::default();
    if let Some(prev) = previous
        && let BlockEntity::Container {
            items: old_items,
            custom_name: old_name,
            loot_table: old_loot,
            ..
        } = decode_container_slots(prev, items.len(), &mut quiet)
    {
        let same_items =
            old_items.len() == items.len() && old_items.iter().zip(items).all(|(a, b)| a == b);
        if same_items && old_name.as_deref() == custom_name && old_loot.as_ref() == loot_table {
            return prev.clone();
        }
    }
    let mut out = previous.cloned().unwrap_or_default();
    out.insert("id", id);
    out.insert("x", x);
    out.insert("y", y);
    out.insert("z", z);
    out.insert("keepPacked", false);
    out.0.remove("LootTable");
    out.0.remove("LootTableSeed");
    if let Some((table, seed)) = loot_table {
        // `trySaveLootTable`: a pending loot table is stored instead of the items.
        out.insert("LootTable", table.as_str());
        if *seed != 0 {
            out.insert("LootTableSeed", *seed);
        }
        out.0.remove("Items");
        let original_name = previous
            .and_then(|entry| entry.get("CustomName"))
            .map(item_nbt::flatten_text);
        match custom_name {
            Some(name) if original_name.as_deref() == Some(name) => {}
            Some(name) => {
                out.insert("CustomName", name.chars().take(8192).collect::<String>());
            }
            None => {
                out.0.remove("CustomName");
            }
        }
        return out;
    }
    let previous_slots = item_nbt::previous_by_slot(previous.and_then(|p| p.get("Items")));
    let stacks: Vec<(usize, &composter_world::ItemStack)> = items
        .iter()
        .take(CONTAINER_SLOTS)
        .enumerate()
        .filter_map(|(i, s)| s.as_ref().map(|s| (i, s)))
        .collect();
    // With a `LootTable` the `Items` were never read, so there is nothing unreadable to keep.
    let previous_list = previous
        .filter(|prev| prev.get("LootTable").is_none())
        .and_then(|prev| prev.get("Items"));
    out.insert(
        "Items",
        item_nbt::encode_slot_list_keeping(previous_list, items.len(), &stacks, &previous_slots),
    );
    let original_name = previous
        .and_then(|entry| entry.get("CustomName"))
        .map(item_nbt::flatten_text);
    match custom_name {
        Some(name) if original_name.as_deref() == Some(name) => {}
        Some(name) => {
            out.insert("CustomName", name.chars().take(8192).collect::<String>());
        }
        None => {
            out.0.remove("CustomName");
        }
    }
    out
}

#[cfg(test)]
mod preservation_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_loot_table_is_written_without_items() {
        let lt = ("minecraft:chests/simple_dungeon".to_owned(), 77_i64);
        let empty: Vec<Option<composter_world::ItemStack>> = vec![None; 27];
        let c = merge_container_loot(None, "minecraft:chest", (1, 2, 3), &empty, None, Some(&lt));
        assert_eq!(c.get_str("LootTable"), Some("minecraft:chests/simple_dungeon"));
        assert!(matches!(c.get("LootTableSeed"), Some(Tag::Long(77))));
        assert!(c.get("Items").is_none());
        let again = merge_container_loot(Some(&c), "minecraft:chest", (1, 2, 3), &empty, None, Some(&lt));
        assert_eq!(again, c);
    }

    #[test]
    fn end_gateway_reads_its_exit_and_age() {
        let mut entry = Compound::new();
        entry.insert("id", "minecraft:end_gateway");
        entry.insert("Age", 12);
        entry.insert("ExactTeleport", Tag::Byte(1));
        entry.insert("exit_portal", Tag::IntArray(vec![30, 90, -30]));
        assert_eq!(
            decode_gateway(&entry),
            EndGateway {
                age: 12,
                exit_portal: Some([30, 90, -30]),
                exact_teleport: true,
            }
        );
        assert_eq!(decode_gateway(&Compound::new()), EndGateway::default());
    }

    #[test]
    fn furnace_merge_preserves_native_metadata_and_item_components_while_ticking() {
        let pos = BlockPos::new(1, 70, 2);
        let mut chunk = Chunk::new(pos.chunk(), "minecraft:plains");
        chunk.set_block(
            1,
            pos.y,
            2,
            composter_data::blocks::default_state("minecraft:blast_furnace").unwrap(),
        );
        let mut input = Compound::new();
        input.insert("Slot", Tag::Byte(0));
        input.insert("id", "minecraft:raw_iron");
        input.insert("count", 2);
        let mut components = Compound::new();
        components.insert("minecraft:enchantment_glint_override", Tag::Byte(1));
        input.insert("components", Tag::Compound(components));
        let mut recipes_used = Compound::new();
        recipes_used.insert("minecraft:iron_ingot_from_blasting_raw_iron", 5);
        let mut entry = Compound::new();
        entry.insert("id", "minecraft:blast_furnace");
        entry.insert("x", pos.x);
        entry.insert("y", pos.y);
        entry.insert("z", pos.z);
        entry.insert("Items", Tag::List(vec![Tag::Compound(input)]));
        entry.insert("RecipesUsed", Tag::Compound(recipes_used));
        entry.insert("cooking_time_spent", 17);
        entry.insert("cooking_total_time", 100);
        entry.insert("lit_time_remaining", 600);
        entry.insert("lit_total_time", 800);
        entry.insert("speed_multiplier", Tag::Float(2.0));
        let previous = Tag::List(vec![Tag::Compound(entry.clone())]);
        let mut world = Compound::new();
        world.insert("block_entities", previous.clone());
        load_into(&mut chunk, &world, &mut LoadReport::default());
        assert_eq!(
            merge_for_save(&chunk, Some(&previous)),
            [Tag::Compound(entry.clone())]
        );
        let Some(BlockEntity::Furnace(furnace)) = chunk.block_entity_mut(pos) else {
            panic!("native blast furnace did not load");
        };
        assert_eq!(furnace.items[0].as_ref().unwrap().count, 2);
        furnace.cook += 1;
        furnace.burn -= 1;
        let out = merge_for_save(&chunk, Some(&previous));
        let cooked = out[0].as_compound().unwrap();
        assert_eq!(cooked.get_i32("cooking_time_spent"), Some(18));
        assert_eq!(cooked.get_i32("lit_time_remaining"), Some(599));
        assert_eq!(
            cooked.get("speed_multiplier"),
            entry.get("speed_multiplier")
        );
        assert_eq!(cooked.get("Items"), entry.get("Items"));
        assert_eq!(cooked.get("RecipesUsed"), entry.get("RecipesUsed"));
    }
}
