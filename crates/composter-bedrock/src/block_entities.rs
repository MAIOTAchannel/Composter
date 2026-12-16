//! Block actor data (`BlockActorData` and the `LevelChunk` actor list) of the block entities a
//! Bedrock client renders from data, and the sign text the client sends back.
//!
//! Signs follow the 1.20.80+ layout: `FrontText` / `BackText` with the lines joined by `\n`
//! in `Text`, the ARGB text colour in `SignTextColor`, `IgnoreLighting` for glow ink and
//! `IsWaxed` for honeycomb.

use composter_data::blocks;
use composter_nbt::{Compound, Tag};
use composter_world::{BlockEntity, BlockPos, BlockState, DYE_TEXT_COLORS, ItemStack, SignText};

use crate::items::trade_item;

fn actor(p: BlockPos, id: &str) -> Compound {
    Compound::new()
        .with("id", id)
        .with("x", p.x)
        .with("y", p.y)
        .with("z", p.z)
        .with("isMovable", Tag::Byte(1))
}

/// `SignTextColor`: the dye's text colour as an ARGB integer. Black is `0xFF000000`, which
/// the client needs to show the text at all.
fn argb(color: u8) -> i32 {
    let rgb = DYE_TEXT_COLORS[usize::from(color).min(15)];
    (0xFF00_0000_u32 | rgb) as i32
}

fn side(text: &SignText) -> Compound {
    let lines: Vec<String> = text.messages.iter().map(|m| m.text()).collect();
    Compound::new()
        .with("Text", lines.join("\n"))
        .with("SignTextColor", Tag::Int(argb(text.color)))
        .with("IgnoreLighting", Tag::Byte(i8::from(text.glowing)))
        .with("HideGlowOutline", Tag::Byte(0))
        .with("PersistFormatting", Tag::Byte(1))
        .with("TextOwner", "")
}

/// Typed connector fields observed in both BDS bastion/mobs/crossbow_piglin
/// structures. No opaque Java NBT, command strings, or lossy priorities.
pub(crate) fn jigsaw_export(pos: BlockPos, j: &composter_world::Jigsaw) -> Option<Compound> {
    if j.placement_priority != 0 || j.selection_priority != 0
        || [&j.name, &j.target, &j.pool, &j.final_state].into_iter()
            .any(|key| key.len() > 256 || !crate::structure::valid_name(key))
    {
        return None;
    }
    // A bare, losslessly named state only. Do not silently strip a Java
    // property list, substitute a placeholder, or serialize an embedded tag.
    let final_state = if j.final_state.contains(':') {
        j.final_state.clone()
    } else {
        format!("minecraft:{}", j.final_state)
    };
    let state = blocks::default_state(&final_state)?;
    let wire = composter_bedrock_protocol::blocks::carried_block(state.0)?;
    if wire.get_str("name")? != final_state {
        return None;
    }
    Some(actor(pos, "JigsawBlock")
        .with("name", j.name.as_str())
        .with("target", j.target.as_str())
        .with("target_pool", j.pool.as_str())
        .with("joint", j.joint.name())
        .with("final_state", final_state))
}

/// The block actor compound of `entity`, if a Bedrock client needs one.
pub(crate) fn actor_tag(p: BlockPos, state: BlockState, entity: &BlockEntity) -> Option<Compound> {
    match entity {
        BlockEntity::Sign(sign) => {
            let id = if blocks::block_entity_type(state) == Some("minecraft:hanging_sign") {
                "HangingSign"
            } else {
                "Sign"
            };
            Some(
                actor(p, id)
                    .with("IsWaxed", Tag::Byte(i8::from(sign.waxed)))
                    .with("FrontText", side(&sign.front))
                    .with("BackText", side(&sign.back)),
            )
        }
        BlockEntity::Campfire(campfire) => {
            let mut c = actor(p, "Campfire");
            for (slot, stack) in campfire.items.iter().enumerate() {
                if let Some(stack) = stack {
                    c.insert(format!("Item{}", slot + 1), trade_item(stack));
                    c.insert(format!("ItemTime{}", slot + 1), campfire.progress[slot]);
                }
            }
            Some(c)
        }
        BlockEntity::Jukebox(jukebox) => {
            let mut c = actor(p, "Jukebox");
            if let Some(record) = &jukebox.record {
                c.insert("RecordItem", trade_item(record));
            }
            Some(c)
        }
        BlockEntity::Bell => Some(actor(p, "Bell")),
        BlockEntity::ChiseledBookshelf(shelf) => {
            let items = shelf
                .items
                .iter()
                .enumerate()
                .map(|(slot, stack)| {
                    let mut c = stack
                        .as_ref()
                        .map_or_else(Compound::new, |s: &ItemStack| trade_item(s));
                    c.insert("Slot", Tag::Byte(slot as i8));
                    Tag::Compound(c)
                })
                .collect();
            Some(
                actor(p, "ChiseledBookshelf")
                    .with("Items", Tag::List(items))
                    .with("LastInteractedSlot", shelf.last_interacted_slot),
            )
        }
        BlockEntity::Lectern(lectern) => {
            let mut c = actor(p, "Lectern")
                .with("hasBook", Tag::Byte(i8::from(lectern.book.is_some())))
                .with("page", lectern.page);
            if let Some(book) = &lectern.book {
                c.insert("book", trade_item(book));
            }
            Some(c)
        }
        BlockEntity::DecoratedPot(pot) => {
            let mut c = actor(p, "DecoratedPot");
            if let Some(item) = &pot.item {
                c.insert("item", trade_item(item));
            }
            // `sherds`: the four side items, back, left, right, front; a plain side is a brick.
            let sides = ["back", "left", "right", "front"].map(|side| {
                let name = match pot.sherds.as_ref().map(|s| &s.0) {
                    Some(Tag::Compound(sherds)) => match sherds.get(side) {
                        Some(Tag::String(id)) => Some(id.clone()),
                        Some(Tag::Compound(entry)) => entry.get_str("id").map(str::to_owned),
                        _ => None,
                    },
                    _ => None,
                };
                Tag::String(name.unwrap_or_else(|| "minecraft:brick".to_owned()))
            });
            c.insert("sherds", Tag::List(sides.into_iter().collect()));
            Some(c)
        }
        BlockEntity::Beacon(beacon) => {
            let effect = |name: &Option<String>| {
                name.as_deref()
                    .and_then(|n| {
                        composter_data::alchemy::effect_by_name(n.trim_start_matches("minecraft:"))
                    })
                    .and_then(|def| crate::items::bedrock_effect_id(def.id))
                    .unwrap_or(0)
            };
            Some(
                actor(p, "Beacon")
                    .with("primary", effect(&beacon.primary))
                    .with("secondary", effect(&beacon.secondary))
                    .with("Levels", beacon.levels),
            )
        }
        BlockEntity::Structure(block) => {
            Some(crate::structure::actor_data(actor(p, "StructureBlock"), block))
        }
        BlockEntity::CommandBlock(block) => {
            let conditional = blocks::properties(state).any(|p| p == ("conditional", "true"));
            let byte = |v: bool| Tag::Byte(i8::from(v));
            Some(
                actor(p, "CommandBlock")
                    .with("Command", block.command.as_str())
                    .with(
                        "CustomName",
                        block
                            .custom_name
                            .as_ref()
                            .map(|n| n.text())
                            .unwrap_or_default(),
                    )
                    .with(
                        "LastOutput",
                        block
                            .last_output
                            .as_ref()
                            .map(|o| o.text())
                            .unwrap_or_default(),
                    )
                    .with("LastOutputParams", Tag::List(Vec::new()))
                    .with("SuccessCount", block.success_count)
                    .with("TrackOutput", byte(block.track_output))
                    .with("conditionalMode", byte(conditional))
                    .with("auto", byte(block.auto))
                    .with("powered", byte(block.powered))
                    .with("conditionMet", byte(block.condition_met))
                    .with("TickDelay", 0)
                    .with("ExecuteOnFirstTick", byte(true))
                    .with("LastExecution", Tag::Long(block.last_execution.max(0))),
            )
        }
        BlockEntity::Spawner(spawner) => {
            let short = |v: i32| Tag::Short(v as i16);
            Some(
                actor(p, "MobSpawner")
                    .with("EntityIdentifier", spawner.entity_id().unwrap_or(""))
                    .with("Delay", short(spawner.delay))
                    .with("MinSpawnDelay", short(spawner.min_delay))
                    .with("MaxSpawnDelay", short(spawner.max_delay))
                    .with("SpawnCount", short(spawner.spawn_count))
                    .with("MaxNearbyEntities", short(spawner.max_nearby_entities))
                    .with("RequiredPlayerRange", short(spawner.required_player_range))
                    .with("SpawnRange", short(spawner.spawn_range)),
            )
        }
        BlockEntity::Conduit(_) => Some(
            actor(p, "Conduit")
                .with("Active", Tag::Byte(0))
                .with("Target", Tag::Long(-1)),
        ),
        _ => None,
    }
}

/// The lines of one side of a sign in a client's `BlockActorData`: the text split at `\n`,
/// at most four lines, with trailing blank lines dropped (`Text` is bounded by the caller).
fn lines_of(side: &Compound) -> Option<[String; 4]> {
    let text = side.get_str("Text")?;
    let text = text.trim_end_matches('\n');
    let mut lines = text.split('\n').map(str::to_owned);
    Some(std::array::from_fn(|_| lines.next().unwrap_or_default()))
}

/// What a sign editor sent: `(front lines, back lines)` when the actor is a sign.
pub(crate) fn sign_update(data: &Compound) -> Option<([String; 4], [String; 4])> {
    if !matches!(data.get_str("id")?, "Sign" | "HangingSign") {
        return None;
    }
    let Some(Tag::Compound(front)) = data.get("FrontText") else {
        return None;
    };
    let Some(Tag::Compound(back)) = data.get("BackText") else {
        return None;
    };
    Some((lines_of(front)?, lines_of(back)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_world::{Component, Sign};

    #[test]
    fn jigsaw_export_preserves_connector_ids_and_rejects_lossy_fields() {
        let pos = BlockPos::new(-12, 40, -11);
        let mut j = composter_world::Jigsaw {
            name: "test:entry".into(),
            target: "test:exit".into(),
            pool: "test:village/pool".into(),
            joint: composter_world::JigsawJoint::Aligned,
            final_state: "minecraft:stone".into(),
            ..Default::default()
        };
        let tag = jigsaw_export(pos, &j).unwrap();
        assert_eq!(tag.get_str("name"), Some("test:entry"));
        assert_eq!(tag.get_str("target"), Some("test:exit"));
        assert_eq!(tag.get_str("target_pool"), Some("test:village/pool"));
        assert_eq!(tag.get_str("joint"), Some("aligned"));
        assert_eq!(tag.get_str("final_state"), Some("minecraft:stone"));
        assert_eq!(tag.get_i32("x"), Some(-12));
        j.selection_priority = 2;
        assert!(jigsaw_export(pos, &j).is_none());
        j.selection_priority = 0;
        j.pool = "test:../path".into();
        assert!(jigsaw_export(pos, &j).is_none());
        j.pool = "minecraft:empty".into();
        for invalid in ["minecraft:unknown", "minecraft:stone{}", "minecraft:oak_log[axis=x]"] {
            j.final_state = invalid.into();
            assert!(jigsaw_export(pos, &j).is_none());
        }
    }

    #[test]
    fn sign_actor_has_text_colour_glow_and_wax() {
        let mut sign = Sign::default();
        sign.front.messages[0] = Component::plain("Hello");
        sign.front.messages[2] = Component::plain("you");
        sign.front.color = 14;
        sign.front.glowing = true;
        sign.waxed = true;
        let state = blocks::default_state("minecraft:oak_sign").unwrap();
        let tag = actor_tag(
            BlockPos::new(1, 2, 3),
            state,
            &BlockEntity::Sign(Box::new(sign)),
        )
        .unwrap();
        assert_eq!(tag.get_str("id"), Some("Sign"));
        assert_eq!(tag.get("IsWaxed"), Some(&Tag::Byte(1)));
        let Some(Tag::Compound(front)) = tag.get("FrontText") else {
            panic!("FrontText");
        };
        assert_eq!(front.get_str("Text"), Some("Hello\n\nyou\n"));
        assert_eq!(
            front.get("SignTextColor"),
            Some(&Tag::Int(0xFFFF0000_u32 as i32))
        );
        assert_eq!(front.get("IgnoreLighting"), Some(&Tag::Byte(1)));
        let Some(Tag::Compound(back)) = tag.get("BackText") else {
            panic!("BackText");
        };
        assert_eq!(
            back.get("SignTextColor"),
            Some(&Tag::Int(0xFF000000_u32 as i32))
        );
    }

    #[test]
    fn hanging_signs_use_their_own_actor_id() {
        let state = blocks::default_state("minecraft:oak_hanging_sign").unwrap();
        let tag = actor_tag(
            BlockPos::new(0, 0, 0),
            state,
            &BlockEntity::Sign(Box::default()),
        )
        .unwrap();
        assert_eq!(tag.get_str("id"), Some("HangingSign"));
    }

    #[test]
    fn the_editor_answer_is_split_into_lines() {
        let side = |text: &str| Compound::new().with("Text", text);
        let data = Compound::new()
            .with("id", "Sign")
            .with("FrontText", side("one\ntwo\n\nfour\n"))
            .with("BackText", side(""));
        let (front, back) = sign_update(&data).unwrap();
        assert_eq!(front, ["one", "two", "", "four"].map(String::from));
        assert_eq!(back, [""; 4].map(String::from));
        assert!(sign_update(&Compound::new().with("id", "Chest")).is_none());
    }
}
