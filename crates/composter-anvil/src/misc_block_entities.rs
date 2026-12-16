//! Signs, jukeboxes, campfires, bells, chiseled bookshelves, lecterns and decorated pots in the
//! `block_entities` list, with the keys vanilla 26.3 writes:
//!
//! * sign / hanging sign (`SignBlockEntity`): `front_text` and `back_text`
//!   (`{messages: [4], filtered_messages?: [4], color, has_glowing_text}`), `is_waxed`,
//!   `allow_op_features` (only when set).
//! * jukebox: `RecordItem` and `ticks_since_song_started` (while a song plays).
//! * campfire / soul campfire: `Items` with `Slot`, `CookingTimes`, `CookingTotalTimes`.
//! * bell: nothing but the common keys.
//! * chiseled bookshelf: `Items` (slots 0..=5) and `last_interacted_slot`.
//! * lectern: `Book` and `Page` (only with a book).
//! * decorated pot: `sherds` (when decorated) and `item`.
//!
//! Every encoder starts from the entry that is on disk, so keys this crate does not model
//! survive, and an entry that already decodes to the same content is kept byte for byte.

use composter_nbt::{Compound, Tag};
use composter_world::{
    Beacon, Beehive, BlockEntity, Brushable, Campfire, ChiseledBookshelf, CommandBlock, Component, Conduit, DYE_NAMES,
    DecoratedPot, HiveBee, Jukebox, Lectern, Sign, SignText, SpawnPotential, Spawner,
};

use crate::item_nbt::{self, Decoded, LoadReport};

pub(crate) const IDS: [&str; 21] = [
    "minecraft:banner",
    "minecraft:skull",
    "minecraft:command_block",
    "minecraft:structure_block",
    "minecraft:jigsaw",
    "minecraft:mob_spawner",
    "minecraft:sign",
    "minecraft:hanging_sign",
    "minecraft:jukebox",
    "minecraft:campfire",
    "minecraft:bell",
    "minecraft:chiseled_bookshelf",
    "minecraft:lectern",
    "minecraft:decorated_pot",
    "minecraft:beacon",
    "minecraft:conduit",
    "minecraft:beehive",
    "minecraft:creaking_heart",
    "minecraft:trial_spawner",
    "minecraft:vault",
    "minecraft:brushable_block",
];

/// Whether `id` is one of the block entity types of this module.
pub(crate) fn handles(id: &str) -> bool {
    IDS.contains(&id)
}

pub(crate) fn single_stack(tag: Option<&Tag>, report: &mut LoadReport) -> Option<composter_world::ItemStack> {
    match item_nbt::decode_stack(tag?) {
        Ok(Decoded::Stack(stack)) => Some(stack),
        Ok(Decoded::Empty) => None,
        Err(why) => {
            report.skip(why);
            None
        }
    }
}

fn decode_text(tag: Option<&Tag>) -> SignText {
    let Some(Tag::Compound(c)) = tag else {
        return SignText::default();
    };
    let lines = |tag: Option<&Tag>| -> Option<[Component; 4]> {
        let Some(Tag::List(list)) = tag else {
            return None;
        };
        let list: &[Tag] = list;
        let [a, b, c, d] = list else { return None };
        Some([a, b, c, d].map(|t| Component(t.clone())))
    };
    // Vanilla needs exactly four messages, else the whole side is dropped.
    let Some(messages) = lines(c.get("messages")) else {
        return SignText::default();
    };
    let filtered = lines(c.get("filtered_messages")).filter(|f| *f != messages);
    let color = c
        .get_str("color")
        .and_then(|name| {
            let name = name.strip_prefix("minecraft:").unwrap_or(name);
            DYE_NAMES.iter().position(|n| *n == name)
        })
        .unwrap_or(15) as u8;
    let glowing = matches!(c.get("has_glowing_text"), Some(Tag::Byte(b)) if *b != 0);
    SignText {
        messages,
        filtered,
        color,
        glowing,
    }
}

fn encode_text(text: &SignText, previous: Option<&Tag>) -> Tag {
    let mut c = match previous {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    };
    c.insert(
        "messages",
        Tag::List(text.messages.iter().map(|m| m.0.clone()).collect()),
    );
    match &text.filtered {
        Some(f) if *f != text.messages => {
            c.insert(
                "filtered_messages",
                Tag::List(f.iter().map(|m| m.0.clone()).collect()),
            );
        }
        _ => {
            c.0.remove("filtered_messages");
        }
    }
    c.insert("color", DYE_NAMES[usize::from(text.color).min(15)]);
    c.insert("has_glowing_text", text.glowing);
    Tag::Compound(c)
}

fn number(tag: Option<&Tag>) -> Option<i64> {
    match tag? {
        Tag::Byte(v) => Some(i64::from(*v)),
        Tag::Short(v) => Some(i64::from(*v)),
        Tag::Int(v) => Some(i64::from(*v)),
        Tag::Long(v) => Some(*v),
        _ => None,
    }
}

fn int_or(entry: &Compound, key: &str, default: i32) -> i32 {
    number(entry.get(key)).map_or(default, |v| v as i32)
}

fn flag_or(entry: &Compound, key: &str, default: bool) -> bool {
    number(entry.get(key)).map_or(default, |v| v != 0)
}

fn compound_of(tag: Option<&Tag>) -> Option<Compound> {
    match tag {
        Some(Tag::Compound(c)) => Some(c.clone()),
        _ => None,
    }
}


fn number_key(entry: &Compound, key: &str, default: i64) -> i64 {
    number(entry.get(key)).unwrap_or(default)
}

use composter_world::{BlockMirror, BlockRotation, Jigsaw, JigsawJoint, StructureBlock, StructureMode};

fn decode_structure_block(entry: &Compound) -> StructureBlock {
    let mut s = StructureBlock::new(StructureMode::Data);
    s.name = entry.get_str("name").unwrap_or("").to_string();
    s.author = entry.get_str("author").unwrap_or("").to_string();
    s.metadata = entry.get_str("metadata").unwrap_or("").to_string();
    s.offset = [
        int_or(entry, "posX", 0).clamp(-48, 48),
        int_or(entry, "posY", 1).clamp(-48, 48),
        int_or(entry, "posZ", 0).clamp(-48, 48),
    ];
    s.size = [
        int_or(entry, "sizeX", 0).clamp(0, 48),
        int_or(entry, "sizeY", 0).clamp(0, 48),
        int_or(entry, "sizeZ", 0).clamp(0, 48),
    ];
    s.rotation = entry
        .get_str("rotation")
        .and_then(BlockRotation::from_legacy_name)
        .unwrap_or_default();
    s.mirror = entry
        .get_str("mirror")
        .and_then(BlockMirror::from_legacy_name)
        .unwrap_or_default();
    s.mode = entry
        .get_str("mode")
        .and_then(StructureMode::from_legacy_name)
        .unwrap_or(StructureMode::Data);
    s.ignore_entities = flag_or(entry, "ignoreEntities", true);
    s.strict = flag_or(entry, "strict", false);
    s.powered = flag_or(entry, "powered", false);
    s.show_air = flag_or(entry, "showair", false);
    s.show_bounding_box = flag_or(entry, "showboundingbox", true);
    if let Some(Tag::Float(v)) = entry.get("integrity") {
        s.integrity_bits = v.to_bits();
    }
    s.seed = number_key(entry, "seed", 0);
    s
}

fn encode_structure_block(entry: &mut Compound, s: &StructureBlock) {
    entry.insert("name", Tag::string(&s.name));
    entry.insert("author", Tag::string(&s.author));
    entry.insert("metadata", Tag::string(&s.metadata));
    entry.insert("posX", s.offset[0]);
    entry.insert("posY", s.offset[1]);
    entry.insert("posZ", s.offset[2]);
    entry.insert("sizeX", s.size[0]);
    entry.insert("sizeY", s.size[1]);
    entry.insert("sizeZ", s.size[2]);
    entry.insert("rotation", Tag::string(s.rotation.legacy_name()));
    entry.insert("mirror", Tag::string(s.mirror.legacy_name()));
    entry.insert("mode", Tag::string(s.mode.legacy_name()));
    entry.insert("ignoreEntities", Tag::bool(s.ignore_entities));
    entry.insert("strict", Tag::bool(s.strict));
    entry.insert("powered", Tag::bool(s.powered));
    entry.insert("showair", Tag::bool(s.show_air));
    entry.insert("showboundingbox", Tag::bool(s.show_bounding_box));
    entry.insert("integrity", Tag::Float(s.integrity()));
    entry.insert("seed", s.seed);
}

fn decode_jigsaw(entry: &Compound) -> Jigsaw {
    let d = Jigsaw::default();
    let id = |key: &str, default: &str| {
        entry
            .get_str(key)
            .filter(|v| !v.is_empty())
            .map_or_else(|| default.to_string(), qualify)
    };
    Jigsaw {
        name: id("name", &d.name),
        target: id("target", &d.target),
        pool: id("pool", &d.pool),
        joint: entry
            .get_str("joint")
            .and_then(JigsawJoint::from_name)
            .unwrap_or(d.joint),
        final_state: entry
            .get_str("final_state")
            .map_or(d.final_state, str::to_string),
        placement_priority: int_or(entry, "placement_priority", 0),
        selection_priority: int_or(entry, "selection_priority", 0),
    }
}

fn qualify(id: &str) -> String {
    if id.contains(':') {
        id.to_string()
    } else {
        format!("minecraft:{id}")
    }
}

fn encode_jigsaw(entry: &mut Compound, j: &Jigsaw) {
    entry.insert("name", Tag::string(&j.name));
    entry.insert("target", Tag::string(&j.target));
    entry.insert("pool", Tag::string(&j.pool));
    entry.insert("final_state", Tag::string(&j.final_state));
    entry.insert("joint", Tag::string(j.joint.name()));
    entry.insert("placement_priority", j.placement_priority);
    entry.insert("selection_priority", j.selection_priority);
}

/// `BaseCommandBlock.load` and the three flags of `CommandBlockEntity.loadAdditional`.
fn decode_command_block(entry: &Compound) -> CommandBlock {
    let track_output = flag_or(entry, "TrackOutput", true);
    let update_last_execution = flag_or(entry, "UpdateLastExecution", true);
    CommandBlock {
        command: entry.get_str("Command").unwrap_or("").to_owned(),
        success_count: int_or(entry, "SuccessCount", 0),
        custom_name: entry.get("CustomName").cloned().map(Component),
        track_output,
        last_output: if track_output {
            entry.get("LastOutput").cloned().map(Component)
        } else {
            None
        },
        update_last_execution,
        last_execution: if update_last_execution {
            number(entry.get("LastExecution")).unwrap_or(-1)
        } else {
            -1
        },
        powered: flag_or(entry, "powered", false),
        condition_met: flag_or(entry, "conditionMet", false),
        auto: flag_or(entry, "auto", false),
    }
}

/// `BaseSpawner.load`. An entry of `SpawnData` or `SpawnPotentials` without an `entity` is
/// dropped, like a failed codec.
fn decode_spawner(entry: &Compound) -> Spawner {
    let defaults = Spawner::default();
    let spawn_data = compound_of(entry.get("SpawnData")).filter(|d| d.get("entity").is_some());
    let mut potentials = Vec::new();
    if let Some(Tag::List(list)) = entry.get("SpawnPotentials") {
        for item in list {
            if let Tag::Compound(c) = item
                && let Some(data) = compound_of(c.get("data")).filter(|d| d.get("entity").is_some())
            {
                potentials.push(SpawnPotential {
                    weight: int_or(c, "weight", 1).max(1),
                    data,
                });
            }
        }
    } else {
        // Without a list the only potential is the configured or empty `SpawnData`.
        potentials.push(SpawnPotential {
            weight: 1,
            data: spawn_data
                .clone()
                .unwrap_or_else(Spawner::default_spawn_data),
        });
    }
    Spawner {
        delay: int_or(entry, "Delay", defaults.delay),
        min_delay: int_or(entry, "MinSpawnDelay", defaults.min_delay),
        max_delay: int_or(entry, "MaxSpawnDelay", defaults.max_delay),
        spawn_count: int_or(entry, "SpawnCount", defaults.spawn_count),
        max_nearby_entities: int_or(entry, "MaxNearbyEntities", defaults.max_nearby_entities),
        required_player_range: int_or(
            entry,
            "RequiredPlayerRange",
            defaults.required_player_range,
        ),
        spawn_range: int_or(entry, "SpawnRange", defaults.spawn_range),
        spawn_data,
        spawn_potentials: potentials,
    }
}

/// Decodes the entry of block entity type `id`; `None` when the content cannot be read.
pub(crate) fn decode(id: &str, entry: &Compound, report: &mut LoadReport) -> Option<BlockEntity> {
    Some(match id {
        "minecraft:banner" | "minecraft:skull" => composter_world::Decoration::capture(id, entry)
            .map(BlockEntity::Decoration)
            .unwrap_or(BlockEntity::Opaque),
        "minecraft:sign" | "minecraft:hanging_sign" => BlockEntity::Sign(Box::new(Sign {
            front: decode_text(entry.get("front_text")),
            back: decode_text(entry.get("back_text")),
            waxed: matches!(entry.get("is_waxed"), Some(Tag::Byte(b)) if *b != 0),
            allow_op_features: matches!(entry.get("allow_op_features"), Some(Tag::Byte(b)) if *b != 0),
            editor: None,
        })),
        "minecraft:jukebox" => {
            let skipped = report.skipped_stacks;
            let record = single_stack(entry.get("RecordItem"), report);
            if report.skipped_stacks != skipped {
                return Some(BlockEntity::Opaque);
            }
            let ticks = match entry.get("ticks_since_song_started") {
                Some(Tag::Long(t)) => Some(*t),
                Some(Tag::Int(t)) => Some(i64::from(*t)),
                _ => None,
            };
            BlockEntity::Jukebox(Jukebox {
                record,
                ticks_since_started: ticks,
            })
        }
        "minecraft:campfire" => {
            let skipped = report.skipped_stacks;
            let mut campfire = Campfire::default();
            for (slot, stack) in item_nbt::decode_slot_list(entry.get("Items"), 4, report) {
                campfire.items[slot] = Some(stack);
            }
            if report.skipped_stacks != skipped {
                return Some(BlockEntity::Opaque);
            }
            for (key, target) in [
                ("CookingTimes", &mut campfire.progress),
                ("CookingTotalTimes", &mut campfire.total),
            ] {
                if let Some(Tag::IntArray(values)) = entry.get(key) {
                    for (slot, value) in values.iter().take(4).enumerate() {
                        target[slot] = *value;
                    }
                }
            }
            BlockEntity::Campfire(campfire)
        }
        "minecraft:bell" => BlockEntity::Bell,
        "minecraft:chiseled_bookshelf" => {
            let skipped = report.skipped_stacks;
            let mut shelf = ChiseledBookshelf::default();
            for (slot, stack) in item_nbt::decode_slot_list(entry.get("Items"), 6, report) {
                shelf.items[slot] = Some(stack);
            }
            if report.skipped_stacks != skipped {
                return Some(BlockEntity::Opaque);
            }
            shelf.last_interacted_slot = entry.get_i32("last_interacted_slot").unwrap_or(-1);
            BlockEntity::ChiseledBookshelf(shelf)
        }
        "minecraft:lectern" => {
            let skipped = report.skipped_stacks;
            let book = single_stack(entry.get("Book"), report);
            if report.skipped_stacks != skipped {
                return Some(BlockEntity::Opaque);
            }
            BlockEntity::Lectern(Lectern {
                page: entry.get_i32("Page").unwrap_or(0).max(0),
                book,
            })
        }
        "minecraft:decorated_pot" => {
            // `tryLoadLootTable`: a pot waiting for its loot table holds no item yet.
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
            let skipped = report.skipped_stacks;
            let item = if loot_table.is_some() { None } else { single_stack(entry.get("item"), report) };
            if report.skipped_stacks != skipped {
                return Some(BlockEntity::Opaque);
            }
            BlockEntity::DecoratedPot(DecoratedPot {
                sherds: entry.get("sherds").cloned().map(Component),
                item,
                loot_table,
            })
        }
        "minecraft:beacon" => BlockEntity::Beacon(Beacon {
            levels: entry.get_i32("Levels").unwrap_or(0).clamp(0, 4),
            primary: entry.get_str("primary_effect").map(str::to_owned),
            secondary: entry.get_str("secondary_effect").map(str::to_owned),
        }),
        "minecraft:conduit" => BlockEntity::Conduit(Conduit {
            target: match entry.get("Target") {
                Some(Tag::IntArray(v)) if v.len() == 4 => Some([v[0], v[1], v[2], v[3]]),
                _ => None,
            },
        }),
        "minecraft:beehive" => BlockEntity::Beehive(decode_beehive(entry)),
        "minecraft:creaking_heart" => BlockEntity::CreakingHeart(composter_world::CreakingHeart {
            creaking: match entry.get("creaking") {
                Some(Tag::IntArray(v)) if v.len() == 4 => Some([v[0], v[1], v[2], v[3]]),
                _ => None,
            },
        }),
        "minecraft:brushable_block" => {
            let loot_table = entry.get_str("LootTable").map(|t| {
                (t.to_owned(), number(entry.get("LootTableSeed")).unwrap_or(0))
            });
            let skipped = report.skipped_stacks;
            let item = if loot_table.is_some() { None } else { single_stack(entry.get("item"), report) };
            if report.skipped_stacks != skipped {
                return Some(BlockEntity::Opaque);
            }
            BlockEntity::Brushable(Brushable { loot_table, item, ..Brushable::default() })
        }
        "minecraft:command_block" => BlockEntity::CommandBlock(Box::new(decode_command_block(entry))),
        "minecraft:structure_block" => BlockEntity::Structure(Box::new(decode_structure_block(entry))),
        "minecraft:jigsaw" => BlockEntity::Jigsaw(Box::new(decode_jigsaw(entry))),
        "minecraft:mob_spawner" => BlockEntity::Spawner(Box::new(decode_spawner(entry))),
        "minecraft:trial_spawner" => BlockEntity::TrialSpawner(Box::new(
            crate::trial_block_entities::decode_trial_spawner(entry),
        )),
        "minecraft:vault" => {
            let skipped = report.skipped_stacks;
            let vault = crate::trial_block_entities::decode_vault(entry, report);
            if report.skipped_stacks != skipped {
                // Items this build cannot read stay on disk untouched.
                return Some(BlockEntity::Opaque);
            }
            BlockEntity::Vault(Box::new(vault))
        }
        _ => return None,
    })
}

/// `BeehiveBlockEntity.loadAdditional`: `bees` (`entity_data`, `ticks_in_hive`,
/// `min_ticks_in_hive`) and `flower_pos` (an int array).
fn decode_beehive(entry: &Compound) -> Beehive {
    let mut hive = Beehive::default();
    if let Some(Tag::List(list)) = entry.get("bees") {
        for tag in list.iter() {
            let Tag::Compound(c) = tag else { continue };
            let Some(Tag::Compound(data)) = c.get("entity_data") else {
                continue;
            };
            hive.bees.push(HiveBee {
                entity: Component(Tag::Compound(data.clone())),
                ticks_in_hive: int_or(c, "ticks_in_hive", 0),
                min_ticks_in_hive: int_or(c, "min_ticks_in_hive", 0),
            });
        }
    }
    if let Some(Tag::IntArray(v)) = entry.get("flower_pos")
        && v.len() == 3
    {
        hive.flower_pos = Some([v[0], v[1], v[2]]);
    }
    hive
}

fn encode_beehive(hive: &Beehive, out: &mut Compound) {
    let bees = hive
        .bees
        .iter()
        .map(|bee| {
            Tag::Compound(
                Compound::new()
                    .with("entity_data", bee.entity.0.clone())
                    .with("ticks_in_hive", bee.ticks_in_hive)
                    .with("min_ticks_in_hive", bee.min_ticks_in_hive),
            )
        })
        .collect();
    out.insert("bees", Tag::List(bees));
    match hive.flower_pos {
        Some(p) => {
            out.insert("flower_pos", Tag::IntArray(p.to_vec()));
        }
        None => {
            out.0.remove("flower_pos");
        }
    }
}

pub(crate) fn stack_tag(stack: &composter_world::ItemStack, previous: Option<&Tag>) -> Option<Tag> {
    let previous = match previous {
        Some(Tag::Compound(c)) => Some(c),
        _ => None,
    };
    item_nbt::encode_stack(stack, previous).map(Tag::Compound)
}

fn slots_tag(items: &[Option<composter_world::ItemStack>], previous: Option<&Tag>) -> Tag {
    let previous = item_nbt::previous_by_slot(previous);
    let stacks: Vec<(usize, &composter_world::ItemStack)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.as_ref().map(|s| (i, s)))
        .collect();
    item_nbt::encode_slot_list(&stacks, &previous)
}

/// The entry for `entity`, starting from the `previous` entry on disk. `None` when `entity`
/// is not of this module's kinds.
pub(crate) fn encode(
    id: &str,
    (x, y, z): (i32, i32, i32),
    entity: &BlockEntity,
    previous: Option<&Compound>,
) -> Option<Compound> {
    if !handles(id) {
        return None;
    }
    // The player who may edit a sign is runtime state, never stored.
    let stored = match entity {
        BlockEntity::Sign(sign) if sign.editor.is_some() => {
            let mut sign = sign.clone();
            sign.editor = None;
            BlockEntity::Sign(sign)
        }
        other => other.clone(),
    };
    if let Some(prev) = previous
        && decode(id, prev, &mut LoadReport::default()).as_ref() == Some(&stored)
    {
        return Some(prev.clone());
    }
    let mut out = previous.cloned().unwrap_or_default();
    out.insert("id", id);
    out.insert("x", x);
    out.insert("y", y);
    out.insert("z", z);
    out.insert("keepPacked", false);
    let prev_tag = |key: &str| previous.and_then(|p| p.get(key));
    match entity {
        BlockEntity::Decoration(data) if data.id() == id => data.apply(&mut out),
        BlockEntity::Sign(sign) => {
            if sign.allow_op_features {
                out.insert("allow_op_features", true);
            } else {
                out.0.remove("allow_op_features");
            }
            out.insert(
                "front_text",
                encode_text(&sign.front, prev_tag("front_text")),
            );
            out.insert("back_text", encode_text(&sign.back, prev_tag("back_text")));
            out.insert("is_waxed", sign.waxed);
        }
        BlockEntity::Jukebox(jukebox) => {
            match jukebox
                .record
                .as_ref()
                .and_then(|r| stack_tag(r, prev_tag("RecordItem")))
            {
                Some(tag) => {
                    out.insert("RecordItem", tag);
                }
                None => {
                    out.0.remove("RecordItem");
                }
            }
            match jukebox.ticks_since_started {
                Some(ticks) => {
                    out.insert("ticks_since_song_started", Tag::Long(ticks));
                }
                None => {
                    out.0.remove("ticks_since_song_started");
                }
            }
        }
        BlockEntity::Campfire(campfire) => {
            out.insert("Items", slots_tag(&campfire.items, prev_tag("Items")));
            out.insert("CookingTimes", Tag::IntArray(campfire.progress.to_vec()));
            out.insert("CookingTotalTimes", Tag::IntArray(campfire.total.to_vec()));
        }
        BlockEntity::Beehive(hive) => encode_beehive(hive, &mut out),
        BlockEntity::CreakingHeart(heart) => {
            if let Some(id) = heart.creaking {
                out.insert("creaking", Tag::IntArray(id.to_vec()));
            }
        }
        BlockEntity::Bell => {}
        BlockEntity::Brushable(b) => match &b.loot_table {
            Some((table, seed)) => {
                out.insert("LootTable", table.as_str());
                if *seed != 0 {
                    out.insert("LootTableSeed", Tag::Long(*seed));
                } else {
                    out.0.remove("LootTableSeed");
                }
                out.0.remove("item");
            }
            None => {
                out.0.remove("LootTable");
                out.0.remove("LootTableSeed");
                match b.item.as_ref().and_then(|i| stack_tag(i, prev_tag("item"))) {
                    Some(tag) => {
                        out.insert("item", tag);
                    }
                    None => {
                        out.0.remove("item");
                    }
                }
            }
        },
        BlockEntity::ChiseledBookshelf(shelf) => {
            out.insert("Items", slots_tag(&shelf.items, prev_tag("Items")));
            out.insert("last_interacted_slot", shelf.last_interacted_slot);
        }
        BlockEntity::Lectern(lectern) => {
            match lectern
                .book
                .as_ref()
                .and_then(|b| stack_tag(b, prev_tag("Book")))
            {
                Some(tag) => {
                    out.insert("Book", tag);
                    out.insert("Page", lectern.page);
                }
                None => {
                    out.0.remove("Book");
                    out.0.remove("Page");
                }
            }
        }
        BlockEntity::DecoratedPot(pot) => {
            match &pot.sherds {
                Some(sherds) => {
                    out.insert("sherds", sherds.0.clone());
                }
                None => {
                    out.0.remove("sherds");
                }
            }
            // `trySaveLootTable`: a pending loot table is stored instead of the item.
            out.0.remove("LootTable");
            out.0.remove("LootTableSeed");
            if let Some((table, seed)) = &pot.loot_table {
                out.insert("LootTable", table.as_str());
                if *seed != 0 {
                    out.insert("LootTableSeed", *seed);
                }
                out.0.remove("item");
            } else {
                match pot
                    .item
                    .as_ref()
                    .and_then(|i| stack_tag(i, prev_tag("item")))
                {
                    Some(tag) => {
                        out.insert("item", tag);
                    }
                    None => {
                        out.0.remove("item");
                    }
                }
            }
        }
        BlockEntity::Beacon(beacon) => {
            for (key, value) in [
                ("primary_effect", &beacon.primary),
                ("secondary_effect", &beacon.secondary),
            ] {
                match value {
                    Some(name) => {
                        out.insert(key, name.as_str());
                    }
                    None => {
                        out.0.remove(key);
                    }
                }
            }
            out.insert("Levels", beacon.levels);
        }
        BlockEntity::Conduit(conduit) => match conduit.target {
            Some(t) => {
                out.insert("Target", Tag::IntArray(t.to_vec()));
            }
            None => {
                out.0.remove("Target");
            }
        },
        BlockEntity::CommandBlock(block) => {
            out.insert("Command", block.command.as_str());
            out.insert("SuccessCount", block.success_count);
            match &block.custom_name {
                Some(name) => {
                    out.insert("CustomName", name.0.clone());
                }
                None => {
                    out.0.remove("CustomName");
                }
            }
            out.insert("TrackOutput", block.track_output);
            match &block.last_output {
                Some(output) if block.track_output => {
                    out.insert("LastOutput", output.0.clone());
                }
                _ => {
                    out.0.remove("LastOutput");
                }
            }
            out.insert("UpdateLastExecution", block.update_last_execution);
            if block.update_last_execution && block.last_execution != -1 {
                out.insert("LastExecution", Tag::Long(block.last_execution));
            } else {
                out.0.remove("LastExecution");
            }
            out.insert("powered", block.powered);
            out.insert("conditionMet", block.condition_met);
            out.insert("auto", block.auto);
        }
        BlockEntity::Structure(structure) => encode_structure_block(&mut out, structure),
        BlockEntity::Jigsaw(jigsaw) => encode_jigsaw(&mut out, jigsaw),
        BlockEntity::Spawner(spawner) => {
            let short = |v: i32| Tag::Short(v as i16);
            out.insert("Delay", short(spawner.delay));
            out.insert("MinSpawnDelay", short(spawner.min_delay));
            out.insert("MaxSpawnDelay", short(spawner.max_delay));
            out.insert("SpawnCount", short(spawner.spawn_count));
            out.insert("MaxNearbyEntities", short(spawner.max_nearby_entities));
            out.insert("RequiredPlayerRange", short(spawner.required_player_range));
            out.insert("SpawnRange", short(spawner.spawn_range));
            match &spawner.spawn_data {
                Some(data) => {
                    out.insert("SpawnData", Tag::Compound(data.clone()));
                }
                None => {
                    out.0.remove("SpawnData");
                }
            }
            out.insert(
                "SpawnPotentials",
                Tag::List(
                    spawner
                        .spawn_potentials
                        .iter()
                        .map(|p| {
                            Tag::Compound(
                                Compound::new()
                                    .with("data", Tag::Compound(p.data.clone()))
                                    .with("weight", p.weight),
                            )
                        })
                        .collect(),
                ),
            );
        }
        BlockEntity::TrialSpawner(spawner) => {
            crate::trial_block_entities::encode_trial_spawner(spawner, &mut out);
        }
        BlockEntity::Vault(vault) => {
            crate::trial_block_entities::encode_vault(vault, previous, &mut out);
        }
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(id: &str) -> Compound {
        Compound::new()
            .with("id", id)
            .with("x", 1)
            .with("y", 2)
            .with("z", 3)
    }

    fn roundtrip(id: &str, entity: &BlockEntity) -> BlockEntity {
        let entry = encode(id, (1, 2, 3), entity, None).expect("encodes");
        decode(id, &entry, &mut LoadReport::default()).expect("decodes")
    }

    #[test]
    fn decoration_updates_keep_foreign_tags_and_unedited_profile_properties() {
        let id = "minecraft:skull";
        let profile = Compound::new()
            .with("name", "Alex")
            .with("properties", Tag::List(vec![Tag::Compound(Compound::new()
                .with("name", "textures").with("value", "opaque").with("signature", "kept"))]));
        let original = at(id)
            .with("profile", Tag::Compound(profile))
            .with("custom_name", "Name")
            .with("PublicBukkitValues", Tag::Compound(Compound::new().with("example:key", 17)))
            .with("foreign", 42);
        let decoded = decode(id, &original, &mut LoadReport::default()).unwrap();
        assert_eq!(encode(id, (1, 2, 3), &decoded, Some(&original)).unwrap(), original);
        let BlockEntity::Decoration(data) = decoded else { panic!() };
        let mut bytes = Vec::new();
        composter_nbt::write_network(&Tag::Compound(Compound::new().with("note_block_sound", "custom:test")), &mut bytes).unwrap();
        let changed = BlockEntity::Decoration(data.updated(&bytes).unwrap());
        let out = encode(id, (1, 2, 3), &changed, Some(&original)).unwrap();
        assert_eq!(out.get_str("note_block_sound"), Some("custom:test"));
        for key in ["profile", "custom_name", "PublicBukkitValues", "foreign"] {
            assert_eq!(out.get(key), original.get(key), "{key}");
        }
        assert_eq!(decode(id, &out, &mut LoadReport::default()), Some(changed));
        for (id, key) in [("minecraft:skull", "SkullOwner"), ("minecraft:banner", "Patterns"), ("minecraft:banner", "patterns")] {
            assert_eq!(decode(id, &at(id).with(key, "legacy"), &mut LoadReport::default()), Some(BlockEntity::Opaque));
        }
    }

    #[test]
    fn sign_text_uses_the_vanilla_keys_and_survives_a_round_trip() {
        let mut sign = Sign::default();
        sign.front.messages[0] = Component::plain("Hello");
        sign.front.messages[2] = Component::plain("world");
        sign.front.color = 14;
        sign.front.glowing = true;
        sign.back.messages[1] = Component::plain("back");
        sign.waxed = true;
        let entity = BlockEntity::Sign(Box::new(sign));
        let entry = encode("minecraft:sign", (1, 2, 3), &entity, None).unwrap();
        let Some(Tag::Compound(front)) = entry.get("front_text") else {
            panic!("front_text");
        };
        assert_eq!(front.get_str("color"), Some("red"));
        assert_eq!(front.get("has_glowing_text"), Some(&Tag::Byte(1)));
        let Some(Tag::List(messages)) = front.get("messages") else {
            panic!("messages");
        };
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0], Tag::String("Hello".into()));
        assert_eq!(entry.get("is_waxed"), Some(&Tag::Byte(1)));
        assert_eq!(entry.get("allow_op_features"), None);
        assert_eq!(roundtrip("minecraft:sign", &entity), entity);
    }

    #[test]
    fn a_sign_entry_that_already_matches_is_kept_verbatim() {
        let mut entry = at("minecraft:sign");
        entry.insert("custom_unmodelled", 7);
        let entity = decode("minecraft:sign", &entry, &mut LoadReport::default()).unwrap();
        assert_eq!(
            encode("minecraft:sign", (1, 2, 3), &entity, Some(&entry)),
            Some(entry)
        );
    }

    #[test]
    fn sign_side_with_a_wrong_line_count_loads_blank() {
        let mut entry = at("minecraft:hanging_sign");
        entry.insert(
            "front_text",
            Compound::new().with("messages", Tag::List(vec![Tag::String("x".into())])),
        );
        let Some(BlockEntity::Sign(sign)) =
            decode("minecraft:hanging_sign", &entry, &mut LoadReport::default())
        else {
            panic!("sign");
        };
        assert_eq!(sign.front, SignText::default());
    }

    #[test]
    fn jukebox_keeps_the_record_and_the_song_clock() {
        let disc = composter_data::items::id("minecraft:music_disc_13").unwrap();
        let entity = BlockEntity::Jukebox(Jukebox {
            record: Some(composter_world::ItemStack::new(disc, 1)),
            ticks_since_started: Some(120),
        });
        let entry = encode("minecraft:jukebox", (1, 2, 3), &entity, None).unwrap();
        assert_eq!(entry.get("ticks_since_song_started"), Some(&Tag::Long(120)));
        let Some(Tag::Compound(record)) = entry.get("RecordItem") else {
            panic!("RecordItem");
        };
        assert_eq!(record.get_str("id"), Some("minecraft:music_disc_13"));
        assert_eq!(roundtrip("minecraft:jukebox", &entity), entity);
    }

    #[test]
    fn campfire_stores_items_and_cooking_arrays() {
        let beef = composter_data::items::id("minecraft:beef").unwrap();
        let mut campfire = Campfire::default();
        campfire.items[2] = Some(composter_world::ItemStack::new(beef, 1));
        campfire.progress[2] = 40;
        campfire.total[2] = 600;
        let entity = BlockEntity::Campfire(campfire);
        let entry = encode("minecraft:campfire", (1, 2, 3), &entity, None).unwrap();
        assert_eq!(
            entry.get("CookingTimes"),
            Some(&Tag::IntArray(vec![0, 0, 40, 0]))
        );
        assert_eq!(
            entry.get("CookingTotalTimes"),
            Some(&Tag::IntArray(vec![0, 0, 600, 0]))
        );
        let Some(Tag::List(items)) = entry.get("Items") else {
            panic!("Items");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(roundtrip("minecraft:campfire", &entity), entity);
    }

    #[test]
    fn a_beehive_keeps_its_bees_and_flower_through_a_save() {
        let bee = Compound::new().with("id", "minecraft:bee").with("HasNectar", Tag::Byte(1));
        let entity = BlockEntity::Beehive(Beehive {
            bees: vec![HiveBee {
                entity: Component(Tag::Compound(bee)),
                ticks_in_hive: 17,
                min_ticks_in_hive: 2400,
            }],
            flower_pos: Some([4, 70, -9]),
        });
        assert_eq!(roundtrip("minecraft:beehive", &entity), entity);
    }

    #[test]
    fn bookshelf_lectern_and_pot_round_trip() {
        let book = composter_data::items::id("minecraft:book").unwrap();
        let mut shelf = ChiseledBookshelf::default();
        shelf.items[4] = Some(composter_world::ItemStack::new(book, 1));
        shelf.last_interacted_slot = 4;
        let entity = BlockEntity::ChiseledBookshelf(shelf);
        assert_eq!(roundtrip("minecraft:chiseled_bookshelf", &entity), entity);

        let lectern = BlockEntity::Lectern(Lectern {
            book: Some(composter_world::ItemStack::new(book, 1)),
            page: 3,
        });
        let entry = encode("minecraft:lectern", (1, 2, 3), &lectern, None).unwrap();
        assert_eq!(entry.get("Page"), Some(&Tag::Int(3)));
        assert_eq!(roundtrip("minecraft:lectern", &lectern), lectern);
        let empty = BlockEntity::Lectern(Lectern::default());
        let entry = encode("minecraft:lectern", (1, 2, 3), &empty, None).unwrap();
        assert!(entry.get("Book").is_none() && entry.get("Page").is_none());

        let pot = BlockEntity::DecoratedPot(DecoratedPot {
            sherds: Some(Component(Tag::Compound(Compound::new().with(
                "back",
                Compound::new().with("id", "minecraft:angler_pottery_sherd"),
            )))),
            item: Some(composter_world::ItemStack::new(book, 1)),
            loot_table: None,
        });
        assert_eq!(roundtrip("minecraft:decorated_pot", &pot), pot);

        // A pot with a pending loot table keeps it (and no item) through a save and a load.
        let pending = BlockEntity::DecoratedPot(DecoratedPot {
            sherds: None,
            item: None,
            loot_table: Some(("minecraft:pots/trial_chambers/corridor".into(), -42)),
        });
        assert_eq!(roundtrip("minecraft:decorated_pot", &pending), pending);
        let entry = encode("minecraft:decorated_pot", (1, 2, 3), &pending, None).unwrap();
        assert!(matches!(entry.get("LootTableSeed"), Some(Tag::Long(-42))) && entry.get("item").is_none());
    }

    #[test]
    fn beacon_and_conduit_keep_their_vanilla_keys() {
        let beacon = BlockEntity::Beacon(Beacon {
            levels: 4,
            primary: Some("minecraft:speed".into()),
            secondary: Some("minecraft:regeneration".into()),
        });
        let entry = encode("minecraft:beacon", (1, 2, 3), &beacon, None).unwrap();
        assert_eq!(entry.get("Levels"), Some(&Tag::Int(4)));
        assert_eq!(entry.get_str("primary_effect"), Some("minecraft:speed"));
        assert_eq!(
            entry.get_str("secondary_effect"),
            Some("minecraft:regeneration")
        );
        assert_eq!(roundtrip("minecraft:beacon", &beacon), beacon);
        let plain = BlockEntity::Beacon(Beacon::default());
        let entry = encode("minecraft:beacon", (1, 2, 3), &plain, None).unwrap();
        assert!(entry.get("primary_effect").is_none() && entry.get("secondary_effect").is_none());

        let conduit = BlockEntity::Conduit(Conduit {
            target: Some([1, 2, 3, 4]),
        });
        let entry = encode("minecraft:conduit", (1, 2, 3), &conduit, None).unwrap();
        assert_eq!(entry.get("Target"), Some(&Tag::IntArray(vec![1, 2, 3, 4])));
        assert_eq!(roundtrip("minecraft:conduit", &conduit), conduit);
        let idle = BlockEntity::Conduit(Conduit::default());
        let entry = encode("minecraft:conduit", (1, 2, 3), &idle, None).unwrap();
        assert!(entry.get("Target").is_none());
    }

    #[test]
    fn a_command_block_keeps_its_vanilla_keys_and_round_trips() {
        let block = CommandBlock {
            command: "say hi".into(),
            success_count: 3,
            custom_name: Some(Component::plain("Boss")),
            track_output: true,
            last_output: Some(Component::plain("[12:00:00] hi")),
            update_last_execution: true,
            last_execution: 42,
            powered: true,
            condition_met: true,
            auto: true,
        };
        let entity = BlockEntity::CommandBlock(Box::new(block));
        let entry = encode("minecraft:command_block", (1, 2, 3), &entity, None).unwrap();
        assert_eq!(entry.get_str("Command"), Some("say hi"));
        assert_eq!(entry.get("SuccessCount"), Some(&Tag::Int(3)));
        assert_eq!(entry.get("LastExecution"), Some(&Tag::Long(42)));
        assert_eq!(entry.get("auto"), Some(&Tag::Byte(1)));
        assert_eq!(roundtrip("minecraft:command_block", &entity), entity);
        // Untracked output is not kept.
        let mut quiet = entry.clone();
        quiet.insert("TrackOutput", Tag::Byte(0));
        let Some(BlockEntity::CommandBlock(loaded)) =
            decode("minecraft:command_block", &quiet, &mut LoadReport::default())
        else {
            panic!("command block");
        };
        assert!(!loaded.track_output && loaded.last_output.is_none());
        // An empty entry has the vanilla defaults.
        let Some(BlockEntity::CommandBlock(empty)) = decode(
            "minecraft:command_block",
            &at("minecraft:command_block"),
            &mut LoadReport::default(),
        ) else {
            panic!("command block");
        };
        assert!(empty.track_output && empty.update_last_execution);
        assert_eq!(empty.last_execution, -1);
    }

    #[test]
    fn a_spawner_round_trips_with_potentials_and_keeps_the_defaults() {
        let data = Compound::new().with("entity", Compound::new().with("id", "minecraft:cow"));
        let spawner = Spawner {
            delay: 7,
            min_delay: 10,
            max_delay: 20,
            spawn_count: 2,
            max_nearby_entities: 3,
            required_player_range: 9,
            spawn_range: 5,
            spawn_data: Some(data.clone()),
            spawn_potentials: vec![SpawnPotential { weight: 4, data }],
        };
        let entity = BlockEntity::Spawner(Box::new(spawner));
        let entry = encode("minecraft:mob_spawner", (1, 2, 3), &entity, None).unwrap();
        assert_eq!(entry.get("Delay"), Some(&Tag::Short(7)));
        assert!(matches!(entry.get("SpawnPotentials"), Some(Tag::List(l)) if l.len() == 1));
        assert_eq!(roundtrip("minecraft:mob_spawner", &entity), entity);
        let Some(BlockEntity::Spawner(plain)) = decode(
            "minecraft:mob_spawner",
            &at("minecraft:mob_spawner"),
            &mut LoadReport::default(),
        ) else {
            panic!("spawner");
        };
        assert_eq!(plain.min_delay, 200);
        assert_eq!(plain.max_delay, 800);
        assert_eq!(plain.spawn_count, 4);
        assert_eq!(plain.required_player_range, 16);
    }

    #[test]
    fn unreadable_record_keeps_the_entry_opaque() {
        let mut entry = at("minecraft:jukebox");
        entry.insert(
            "RecordItem",
            Compound::new().with("id", "minecraft:no_such_item"),
        );
        assert_eq!(
            decode("minecraft:jukebox", &entry, &mut LoadReport::default()),
            Some(BlockEntity::Opaque)
        );
    }
}
