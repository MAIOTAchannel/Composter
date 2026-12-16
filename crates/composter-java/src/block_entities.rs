//! The update tags (`BlockEntity.getUpdateTag`) of the block entities a Java client renders
//! from data: signs, campfires and decorated pots. The same tag goes into the chunk packet
//! and into `block_entity_data`.

use composter_data::{blocks, items};
use composter_java_protocol::packets::play::block_entity_type;
use composter_nbt::{Compound, Tag};
use composter_world::{BlockEntity, BlockState, DYE_NAMES, ItemStack, SignText};

fn text_tag(text: &SignText) -> Tag {
    let list = |lines: &[composter_world::Component; 4]| {
        Tag::List(lines.iter().map(|line| line.0.clone()).collect())
    };
    let mut c = Compound::new();
    c.insert("messages", list(&text.messages));
    if let Some(filtered) = text.filtered.as_ref().filter(|f| **f != text.messages) {
        c.insert("filtered_messages", list(filtered));
    }
    c.insert("color", DYE_NAMES[usize::from(text.color).min(15)]);
    c.insert("has_glowing_text", text.glowing);
    Tag::Compound(c)
}

fn stack_tag(stack: &ItemStack, slot: Option<i8>) -> Option<Tag> {
    let mut c = Compound::new();
    if let Some(slot) = slot {
        c.insert("Slot", slot);
    }
    c.insert("id", items::name(stack.item)?);
    c.insert("count", i32::from(stack.count));
    Some(Tag::Compound(c))
}

/// The block entity type id and update tag of `entity` at a block `state`, if a Java client
/// needs one.
pub fn update_tag(state: BlockState, entity: &BlockEntity) -> Option<(i32, Tag)> {
    match entity {
        BlockEntity::Decoration(data) if blocks::block_entity_type(state) == Some(data.id()) => {
            let id = match data.id() {
                "minecraft:banner" => block_entity_type::BANNER,
                "minecraft:skull" => block_entity_type::SKULL,
                _ => return None,
            };
            Some((id, Tag::Compound(data.client_fields())))
        }
        BlockEntity::Sign(sign) => {
            let hanging = blocks::block_entity_type(state) == Some("minecraft:hanging_sign");
            let mut c = Compound::new();
            if sign.allow_op_features {
                c.insert("allow_op_features", true);
            }
            c.insert("front_text", text_tag(&sign.front));
            c.insert("back_text", text_tag(&sign.back));
            c.insert("is_waxed", sign.waxed);
            let id = if hanging {
                block_entity_type::HANGING_SIGN
            } else {
                block_entity_type::SIGN
            };
            Some((id, Tag::Compound(c)))
        }
        BlockEntity::Campfire(campfire) => {
            let items = campfire
                .items
                .iter()
                .enumerate()
                .filter_map(|(slot, stack)| stack_tag(stack.as_ref()?, Some(slot as i8)))
                .collect();
            let c = Compound::new().with("Items", Tag::List(items));
            Some((block_entity_type::CAMPFIRE, Tag::Compound(c)))
        }
        BlockEntity::DecoratedPot(pot) => {
            let mut c = Compound::new();
            if let Some(sherds) = &pot.sherds {
                c.insert("sherds", sherds.0.clone());
            }
            if let Some((table, seed)) = &pot.loot_table {
                // `trySaveLootTable` is part of the update tag too.
                c.insert("LootTable", table.as_str());
                if *seed != 0 {
                    c.insert("LootTableSeed", *seed);
                }
            } else if let Some(tag) = pot.item.as_ref().and_then(|i| stack_tag(i, None)) {
                c.insert("item", tag);
            }
            Some((block_entity_type::DECORATED_POT, Tag::Compound(c)))
        }
        BlockEntity::Beacon(beacon) => {
            let mut c = Compound::new();
            c.insert("Levels", beacon.levels);
            if let Some(effect) = &beacon.primary {
                c.insert("primary_effect", effect.as_str());
            }
            if let Some(effect) = &beacon.secondary {
                c.insert("secondary_effect", effect.as_str());
            }
            Some((block_entity_type::BEACON, Tag::Compound(c)))
        }
        BlockEntity::Conduit(conduit) => {
            let mut c = Compound::new();
            if let Some(target) = conduit.target {
                c.insert("Target", Tag::IntArray(target.to_vec()));
            }
            Some((block_entity_type::CONDUIT, Tag::Compound(c)))
        }
        BlockEntity::Structure(s) => {
            // `StructureBlockEntity.saveAdditional` (`getUpdateTag` is `saveCustomOnly`).
            let c = Compound::new()
                .with("name", s.name.as_str())
                .with("author", s.author.as_str())
                .with("metadata", s.metadata.as_str())
                .with("posX", s.offset[0])
                .with("posY", s.offset[1])
                .with("posZ", s.offset[2])
                .with("sizeX", s.size[0])
                .with("sizeY", s.size[1])
                .with("sizeZ", s.size[2])
                .with("rotation", s.rotation.legacy_name())
                .with("mirror", s.mirror.legacy_name())
                .with("mode", s.mode.legacy_name())
                .with("ignoreEntities", s.ignore_entities)
                .with("strict", s.strict)
                .with("powered", s.powered)
                .with("showair", s.show_air)
                .with("showboundingbox", s.show_bounding_box)
                .with("integrity", Tag::Float(s.integrity()))
                .with("seed", Tag::Long(s.seed));
            Some((block_entity_type::STRUCTURE_BLOCK, Tag::Compound(c)))
        }
        BlockEntity::Jigsaw(j) => {
            let c = Compound::new()
                .with("name", j.name.as_str())
                .with("target", j.target.as_str())
                .with("pool", j.pool.as_str())
                .with("final_state", j.final_state.as_str())
                .with("joint", j.joint.name())
                .with("placement_priority", j.placement_priority)
                .with("selection_priority", j.selection_priority);
            Some((block_entity_type::JIGSAW, Tag::Compound(c)))
        }
        BlockEntity::CommandBlock(block) => {
            // `CommandBlockEntity.saveAdditional` (the update tag is `saveCustomOnly`).
            let mut c = Compound::new();
            c.insert("Command", block.command.as_str());
            c.insert("SuccessCount", block.success_count);
            if let Some(name) = &block.custom_name {
                c.insert("CustomName", name.0.clone());
            }
            c.insert("TrackOutput", block.track_output);
            if block.track_output
                && let Some(output) = &block.last_output
            {
                c.insert("LastOutput", output.0.clone());
            }
            c.insert("UpdateLastExecution", block.update_last_execution);
            if block.update_last_execution && block.last_execution != -1 {
                c.insert("LastExecution", Tag::Long(block.last_execution));
            }
            c.insert("powered", block.powered);
            c.insert("conditionMet", block.condition_met);
            c.insert("auto", block.auto);
            Some((block_entity_type::COMMAND_BLOCK, Tag::Compound(c)))
        }
        BlockEntity::Spawner(spawner) => {
            // `SpawnerBlockEntity.getUpdateTag`: everything but `SpawnPotentials`.
            let mut c = Compound::new();
            let short = |v: i32| Tag::Short(v as i16);
            c.insert("Delay", short(spawner.delay));
            c.insert("MinSpawnDelay", short(spawner.min_delay));
            c.insert("MaxSpawnDelay", short(spawner.max_delay));
            c.insert("SpawnCount", short(spawner.spawn_count));
            c.insert("MaxNearbyEntities", short(spawner.max_nearby_entities));
            c.insert("RequiredPlayerRange", short(spawner.required_player_range));
            c.insert("SpawnRange", short(spawner.spawn_range));
            if let Some(data) = &spawner.spawn_data {
                c.insert("SpawnData", Tag::Compound(data.clone()));
            }
            Some((block_entity_type::MOB_SPAWNER, Tag::Compound(c)))
        }
        BlockEntity::TrialSpawner(spawner) => {
            // `TrialSpawnerStateData.getUpdateTag`: the next spawn while active, and `spawn_data`.
            let mut c = Compound::new();
            if blocks::properties(state).any(|(k, v)| k == "trial_spawner_state" && v == "active") {
                c.insert("next_mob_spawns_at", Tag::Long(spawner.next_mob_spawns_at));
            }
            if let Some(data) = &spawner.spawn_data {
                c.insert("spawn_data", Tag::Compound(data.clone()));
            }
            Some((block_entity_type::TRIAL_SPAWNER, Tag::Compound(c)))
        }
        BlockEntity::Vault(vault) => {
            // `VaultBlockEntity.getUpdateTag`: `shared_data` only.
            let mut shared = Compound::new();
            if let Some(tag) = vault.display_item.as_ref().and_then(|d| stack_tag(d, None)) {
                shared.insert("display_item", tag);
            }
            if !vault.connected_players.is_empty() {
                shared.insert(
                    "connected_players",
                    Tag::List(
                        vault.connected_players.iter().map(|u| Tag::IntArray(u.to_vec())).collect(),
                    ),
                );
            }
            shared.insert("connected_particles_range", Tag::Double(vault.connected_particles_range));
            Some((
                block_entity_type::VAULT,
                Tag::Compound(Compound::new().with("shared_data", Tag::Compound(shared))),
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_world::{Campfire, Component, Sign};

    fn state(name: &str) -> BlockState {
        blocks::default_state(name).expect("block")
    }

    #[test]
    fn decoration_tags_use_registry_ids_and_hide_private_plugin_values() {
        for (name, kind, expected, key, payload) in [
            ("minecraft:green_wall_banner", "minecraft:banner", 20, "patterns", Tag::List(vec![
                Tag::Compound(Compound::new().with("pattern", "minecraft:circle").with("color", "red")),
            ])),
            ("minecraft:player_head", "minecraft:skull", 16, "profile", Tag::Compound(Compound::new().with("name", "Alex"))),
        ] {
            let data = Compound::new().with(key, payload.clone())
                .with("PublicBukkitValues", Tag::Compound(Compound::new().with("demo:private", 9)));
            let entity = BlockEntity::Decoration(composter_world::Decoration::capture(kind, &data).unwrap());
            let (id, tag) = update_tag(state(name), &entity).unwrap();
            assert_eq!(id, expected);
            assert_eq!(tag, Tag::Compound(Compound::new().with(key, payload)));
            assert!(update_tag(state("minecraft:stone"), &entity).is_none());
        }
    }

    #[test]
    fn sign_tag_has_both_sides_and_the_wax_flag() {
        let mut sign = Sign::default();
        sign.front.messages[1] = Component::plain("hi");
        sign.front.color = 14;
        sign.front.glowing = true;
        sign.waxed = true;
        let (id, Tag::Compound(tag)) = update_tag(
            state("minecraft:oak_sign"),
            &BlockEntity::Sign(Box::new(sign.clone())),
        )
        .unwrap() else {
            panic!("compound");
        };
        assert_eq!(id, block_entity_type::SIGN);
        assert_eq!(tag.get("is_waxed"), Some(&Tag::Byte(1)));
        assert!(tag.get("allow_op_features").is_none());
        let Some(Tag::Compound(front)) = tag.get("front_text") else {
            panic!("front_text");
        };
        assert_eq!(front.get_str("color"), Some("red"));
        assert_eq!(front.get("has_glowing_text"), Some(&Tag::Byte(1)));
        let (id, _) = update_tag(
            state("minecraft:oak_hanging_sign"),
            &BlockEntity::Sign(Box::new(sign)),
        )
        .unwrap();
        assert_eq!(id, block_entity_type::HANGING_SIGN);
    }

    #[test]
    fn campfire_tag_lists_the_food_with_its_slots() {
        let mut campfire = Campfire::default();
        campfire.items[3] = Some(ItemStack::new(items::id("minecraft:beef").unwrap(), 1));
        let (id, Tag::Compound(tag)) = update_tag(
            state("minecraft:campfire"),
            &BlockEntity::Campfire(campfire),
        )
        .unwrap() else {
            panic!("compound");
        };
        assert_eq!(id, block_entity_type::CAMPFIRE);
        let Some(Tag::List(list)) = tag.get("Items") else {
            panic!("Items");
        };
        let [Tag::Compound(entry)] = list.as_slice() else {
            panic!("one item");
        };
        assert_eq!(entry.get("Slot"), Some(&Tag::Byte(3)));
        assert_eq!(entry.get_str("id"), Some("minecraft:beef"));
    }
}
