//! Round trips of the inventory, hotbar and command packets for both protocol versions, the ids,
//! and the limits of their decoders.

use crate::Packet;
use crate::codec::{BlockPos, Reader, Vec3, Writer};
use crate::ids::PacketKind;
use crate::packets::*;
use crate::version::ProtocolVersion;

const V2225: ProtocolVersion = ProtocolVersion::V2225;
const V2259: ProtocolVersion = ProtocolVersion::V2259;

fn instance(id: i16, count: u16, stack_id: Option<i32>, block: u32) -> ItemInstance {
    ItemInstance {
        network_id: id,
        count,
        metadata: 0,
        stack_network_id: stack_id,
        block_runtime_id: block,
        extra: ItemExtra::standard(),
    }
}

fn round_trip(packet: impl Into<Packet>, kind: PacketKind) {
    let packet = packet.into();
    for version in [V2225, V2259] {
        let bytes = packet.encode(version).unwrap();
        let (header, back) = Packet::decode_strict(&bytes, version).unwrap();
        assert_eq!(
            Some(header.id),
            kind.id(version),
            "{kind:?} id in {version:?}"
        );
        assert_eq!(back, packet, "{kind:?} in {version:?}");
        assert_eq!(back.kind(), Some(kind));
    }
}

/// The bytes of `packet` in both versions must be the same: the packets in this module did not
/// change in 2259 (`codec/v2259` has no serializer for them).
fn identical_in_both(packet: impl Into<Packet>) {
    let packet = packet.into();
    assert_eq!(
        packet.encode(V2225).unwrap(),
        packet.encode(V2259).unwrap(),
        "{:?}",
        packet.kind()
    );
}

#[test]
fn registry_cleanup_has_bounded_full_container_names() {
    let name = FullContainerName {
        container_id: container_id::DYNAMIC,
        dynamic_id: Some(0x12345678),
    };
    let packet = Packet::ContainerRegistryCleanup(ContainerRegistryCleanup {
        removed_containers: vec![name, FullContainerName::new(container_id::CURSOR)],
    });
    round_trip(packet.clone(), PacketKind::ContainerRegistryCleanup);
    let max = ContainerRegistryCleanup {
        removed_containers: vec![name; MAX_REMOVED_CONTAINERS],
    };
    round_trip(max, PacketKind::ContainerRegistryCleanup);
    for version in [V2225, V2259] {
        let bytes = packet.encode(version).unwrap();
        assert_eq!(&bytes[..], &[0xbd, 0x02, 2, 63, 1, 0x78, 0x56, 0x34, 0x12, 59, 0]);
        assert!(Packet::decode_strict(&bytes[..8], version).is_err());
        let oversized = Packet::ContainerRegistryCleanup(ContainerRegistryCleanup {
            removed_containers: vec![name; MAX_REMOVED_CONTAINERS + 1],
        });
        assert!(oversized.encode(version).is_err());
        let mut bad = vec![0xbd, 0x02, 0xe9, 0x07];
        bad.resize(4 + 1001 * 2, 0);
        assert!(Packet::decode_strict(&bad, version).is_err());
    }
}

fn slot(container: u8, slot: u8, id: i32) -> StackSlot {
    StackSlot {
        container: FullContainerName::new(container),
        slot,
        stack_network_id: id,
    }
}

fn sample_request() -> ItemStackRequest {
    ItemStackRequest {
        requests: vec![
            ItemStackRequestEntry {
                request_id: -5,
                actions: vec![
                    StackAction::CraftCreative {
                        creative_item_network_id: 9,
                        crafts: 1,
                    },
                    StackAction::Take {
                        count: 64,
                        source: slot(container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT, -5),
                        destination: slot(container_id::CURSOR, 0, 0),
                    },
                    StackAction::Place {
                        count: 64,
                        source: slot(container_id::CURSOR, 0, -5),
                        destination: slot(container_id::HOTBAR, 3, 0),
                    },
                ],
                filter_strings: vec![],
                filter_cause: 0,
                unsupported: false,
            },
            ItemStackRequestEntry {
                request_id: -7,
                actions: vec![
                    StackAction::Swap {
                        source: slot(container_id::HOTBAR, 0, 4),
                        destination: slot(container_id::INVENTORY, 9, 5),
                    },
                    StackAction::Drop {
                        count: 2,
                        source: slot(container_id::INVENTORY, 10, 6),
                        randomly: false,
                    },
                    StackAction::Destroy {
                        count: 1,
                        source: slot(container_id::INVENTORY, 11, 7),
                    },
                    StackAction::Consume {
                        count: 1,
                        source: slot(container_id::CRAFTING_INPUT, 28, 8),
                    },
                    StackAction::Create { results_slot: 0 },
                    StackAction::MineBlock {
                        hotbar_slot: 1,
                        predicted_durability: -3,
                        stack_network_id: 12,
                    },
                ],
                filter_strings: vec!["abc".into()],
                filter_cause: 2,
                unsupported: false,
            },
        ],
    }
}

#[test]
fn packet_ids() {
    let ids = [
        (PacketKind::InventoryTransaction, 30),
        (PacketKind::MobEquipment, 31),
        (PacketKind::PlayerAction, 36),
        (PacketKind::ContainerClose, 47),
        (PacketKind::InventoryContent, 49),
        (PacketKind::InventorySlot, 50),
        (PacketKind::ContainerRegistryCleanup, 317),
        (PacketKind::AvailableCommands, 76),
        (PacketKind::CommandRequest, 77),
        (PacketKind::ItemStackRequest, 147),
        (PacketKind::ItemStackResponse, 148),
    ];
    for (kind, id) in ids {
        for version in [V2225, V2259] {
            assert_eq!(kind.id(version), Some(id), "{kind:?} in {version:?}");
            assert_eq!(PacketKind::from_id(id, version), Some(kind));
        }
    }
}

#[test]
fn player_action_ids_match_the_references() {
    // gophertunnel `PlayerAction*` / Cloudburst `PlayerActionType`.
    assert_eq!(player_action::START_BREAK, 0);
    assert_eq!(player_action::ABORT_BREAK, 1);
    assert_eq!(player_action::STOP_BREAK, 2);
    assert_eq!(player_action::CREATIVE_PLAYER_DESTROY_BLOCK, 13);
    assert_eq!(player_action::CRACK_BREAK, 18);
    assert_eq!(player_action::PREDICT_DESTROY_BLOCK, 26);
    assert_eq!(player_action::CONTINUE_DESTROY_BLOCK, 27);
}

#[test]
fn inventory_content_and_slot_round_trip() {
    round_trip(
        InventoryContent {
            window_id: window_id::INVENTORY,
            content: vec![
                ItemInstance::AIR,
                instance(5, 64, Some(3), 0),
                instance(-12, 1, Some(4), 0xdead_beef),
            ],
            container: FullContainerName::new(container_id::COMBINED_HOTBAR_AND_INVENTORY),
            storage_item: ItemInstance::AIR,
        },
        PacketKind::InventoryContent,
    );
    round_trip(
        InventorySlot {
            window_id: window_id::UI,
            slot: 0,
            container: Some(FullContainerName {
                container_id: container_id::CURSOR,
                dynamic_id: Some(7),
            }),
            storage_item: Some(instance(1, 1, Some(2), 0)),
            item: instance(3, 2, Some(9), 0),
        },
        PacketKind::InventorySlot,
    );
    round_trip(
        InventorySlot {
            window_id: 0,
            slot: 35,
            ..InventorySlot::default()
        },
        PacketKind::InventorySlot,
    );
}

#[test]
fn mob_equipment_and_container_close_round_trip() {
    round_trip(
        MobEquipment {
            entity_runtime_id: 1,
            item: instance(7, 3, Some(11), 0),
            inventory_slot: 4,
            hotbar_slot: 4,
            window_id: 0,
        },
        PacketKind::MobEquipment,
    );
    round_trip(
        ContainerClose {
            window_id: 0,
            container_type: 255,
            server_side: true,
        },
        PacketKind::ContainerClose,
    );
}

#[test]
fn inventory_transaction_round_trip() {
    let use_item = UseItemTransactionData {
        legacy_request_id: 0,
        legacy_set_item_slots: None,
        actions: Vec::new(),
        action_type: use_item_action::CLICK_BLOCK,
        trigger_type: 1,
        block_position: BlockPos {
            x: 3,
            y: -61,
            z: -4,
        },
        block_face: 1,
        hotbar_slot: 2,
        hand: 0,
        held_item: instance(8, 1, Some(5), 77),
        position: Vec3::new(0.5, -58.38, 0.5),
        clicked_position: Vec3::new(0.5, 1.0, 0.5),
        block_runtime_id: 99,
        client_prediction: 1,
        client_cooldown_state: 0,
    };
    let action = InventoryAction {
        source_type: 0,
        window_id: Some(-1),
        source_flags: Some(1),
        slot: 4,
        old_item: instance(1, 4, Some(2), 0),
        new_item: ItemInstance::AIR,
    };
    for data in [
        TransactionData::Normal,
        TransactionData::Mismatch,
        TransactionData::UseItem(use_item),
        TransactionData::UseItemOnEntity(UseItemOnEntityData {
            target_runtime_id: 9,
            action_type: 1,
            hotbar_slot: 0,
            hand: 0,
            held_item: ItemInstance::AIR,
            position: Vec3::new(1.0, 2.0, 3.0),
            clicked_position: Vec3::new(0.0, 0.5, 0.0),
        }),
        TransactionData::ReleaseItem(ReleaseItemData {
            action_type: 0,
            hotbar_slot: 8,
            held_item: instance(2, 1, None, 0),
            head_position: Vec3::new(1.0, 1.62, 3.0),
            hand: 0,
        }),
    ] {
        round_trip(
            InventoryTransaction {
                legacy_request_id: 0,
                legacy_set_item_slots: None,
                actions: vec![action.clone()],
                data,
            },
            PacketKind::InventoryTransaction,
        );
    }
    round_trip(
        InventoryTransaction {
            legacy_request_id: -2,
            legacy_set_item_slots: Some(vec![LegacySetItemSlot {
                container_id: container_id::HOTBAR,
                slots: vec![0, 1],
            }]),
            actions: vec![action],
            data: TransactionData::Normal,
        },
        PacketKind::InventoryTransaction,
    );
}

#[test]
fn item_stack_request_round_trip() {
    round_trip(sample_request(), PacketKind::ItemStackRequest);
}

#[test]
fn item_stack_response_round_trip() {
    round_trip(
        ItemStackResponse {
            responses: vec![
                StackResponse {
                    status: stack_status::OK,
                    request_id: -5,
                    containers: vec![
                        StackResponseContainer {
                            container: FullContainerName::new(container_id::HOTBAR),
                            slots: vec![
                                StackResponseSlot {
                                    slot: 3,
                                    hotbar_slot: 3,
                                    count: 64,
                                    stack_network_id: 21,
                                    ..StackResponseSlot::default()
                                },
                                StackResponseSlot {
                                    slot: 4,
                                    hotbar_slot: 4,
                                    count: 0,
                                    stack_network_id: 0,
                                    custom_name: "x".into(),
                                    filtered_custom_name: Some("y".into()),
                                    durability_correction: -2,
                                },
                            ],
                        },
                        StackResponseContainer {
                            container: FullContainerName::new(container_id::CREATED_OUTPUT),
                            slots: vec![],
                        },
                    ],
                },
                StackResponse {
                    status: stack_status::ERROR,
                    request_id: -7,
                    containers: vec![],
                },
            ],
        },
        PacketKind::ItemStackResponse,
    );
}

#[test]
fn player_action_and_commands_round_trip() {
    round_trip(
        PlayerAction {
            entity_runtime_id: 1,
            action: player_action::START_BREAK,
            block_position: BlockPos {
                x: -1,
                y: -61,
                z: 8,
            },
            result_position: BlockPos::default(),
            face: 3,
        },
        PacketKind::PlayerAction,
    );
    round_trip(
        CommandRequest {
            command: "/abc def".into(),
            origin: CommandOrigin {
                origin: "player".into(),
                uuid: uuid::Uuid::from_bytes([3; 16]),
                request_id: "r".into(),
                player_unique_id: -1,
            },
            internal: false,
            version: "latest".into(),
        },
        PacketKind::CommandRequest,
    );
    round_trip(AvailableCommands::default(), PacketKind::AvailableCommands);
}

#[test]
fn available_commands_preserves_soft_enum_suggestions() {
    let mut command = Command::simple("gamemode", "Change game mode");
    command.overloads[0].parameters[0].param_type = 0x0410_0000;
    let packet = AvailableCommands {
        commands: vec![command],
        soft_enums: vec![CommandSoftEnum {
            name: "GameMode".into(),
            values: vec!["survival".into(), "creative".into()],
        }],
        ..Default::default()
    };
    round_trip(packet.clone(), PacketKind::AvailableCommands);
    identical_in_both(packet);
}

#[test]
fn available_commands_empty_is_eight_zero_counts() {
    let bytes = body_of(&AvailableCommands::default());
    assert_eq!(bytes, vec![0u8; 8]);
}

fn body_of<P: PacketBody>(p: &P) -> Vec<u8> {
    let mut w = Writer::new();
    p.encode(&mut w, V2225).unwrap();
    w.into_inner()
}

#[test]
fn inventory_packets_are_identical_in_2225_and_2259() {
    identical_in_both(InventoryContent {
        window_id: 0,
        content: vec![instance(5, 64, Some(3), 0)],
        container: FullContainerName::new(container_id::INVENTORY),
        storage_item: ItemInstance::AIR,
    });
    identical_in_both(InventorySlot {
        window_id: 0,
        slot: 1,
        container: None,
        storage_item: None,
        item: instance(5, 1, Some(3), 0),
    });
    identical_in_both(MobEquipment {
        entity_runtime_id: 1,
        item: instance(5, 1, Some(3), 0),
        inventory_slot: 1,
        hotbar_slot: 1,
        window_id: 0,
    });
    identical_in_both(ContainerClose::default());
    identical_in_both(PlayerAction::default());
    identical_in_both(AvailableCommands::default());
    identical_in_both(CommandRequest {
        command: "/x".into(),
        version: "latest".into(),
        ..CommandRequest::default()
    });
    identical_in_both(InventoryTransaction {
        legacy_request_id: 0,
        legacy_set_item_slots: None,
        actions: vec![],
        data: TransactionData::ReleaseItem(ReleaseItemData {
            action_type: 0,
            hotbar_slot: 0,
            held_item: ItemInstance::AIR,
            head_position: Vec3::default(),
            hand: 0,
        }),
    });
}

#[test]
fn item_stack_packets_are_identical_in_2225_and_2259() {
    identical_in_both(sample_request());
    identical_in_both(ItemStackResponse {
        responses: vec![StackResponse {
            status: 0,
            request_id: 1,
            containers: vec![StackResponseContainer {
                container: FullContainerName::new(container_id::HOTBAR),
                slots: vec![StackResponseSlot {
                    slot: 0,
                    hotbar_slot: 0,
                    count: 1,
                    stack_network_id: 4,
                    ..StackResponseSlot::default()
                }],
            }],
        }],
    });
}

#[test]
fn stack_request_wire_layout() {
    // variant (varuint), legacy id (u8), then the payload: the layout both references agree on.
    let request = ItemStackRequest {
        requests: vec![ItemStackRequestEntry {
            request_id: -1,
            actions: vec![StackAction::CraftCreative {
                creative_item_network_id: 300,
                crafts: 1,
            }],
            ..ItemStackRequestEntry::default()
        }],
    };
    let bytes = body_of(&request);
    assert_eq!(
        bytes,
        vec![
            1,    // one request
            0x01, // request id -1 (zigzag)
            1,    // one action
            12,   // variant: CraftCreative
            14,   // legacy id
            0xac, 0x02, // creative item id 300
            1,    // crafts
            0,    // no filter strings
            0, 0, 0, 0, // filter cause
        ]
    );
}

#[test]
fn unsupported_actions_are_flagged_not_fatal() {
    // Variant 17 (CraftNonImplemented) is not parsed; the remainder is dropped.
    let mut w = Writer::new();
    w.count(2);
    w.var_i32(-9);
    w.count(1);
    w.var_u32(17);
    w.u8(19);
    w.var_u32(5);
    w.u8(1);
    w.raw(&[0xff; 7]);
    let mut r = Reader::new(w.as_slice());
    let request = ItemStackRequest::decode(&mut r, V2225).unwrap();
    assert_eq!(request.requests.len(), 1);
    assert!(request.requests[0].unsupported);
    assert_eq!(request.requests[0].request_id, -9);
}

#[test]
fn station_crafting_actions_wire_layout() {
    let request = ItemStackRequest {
        requests: vec![ItemStackRequestEntry {
            request_id: -1,
            actions: vec![
                StackAction::CraftRecipeOptional {
                    recipe_network_id: 300,
                    filter_string_index: 0,
                },
                StackAction::CraftGrindstone {
                    recipe_network_id: -2,
                    crafts: 1,
                    repair_cost: 7,
                },
                StackAction::CraftLoom {
                    pattern: "x".to_owned(),
                    crafts: 1,
                },
            ],
            filter_strings: vec!["Hi".to_owned()],
            ..ItemStackRequestEntry::default()
        }],
    };
    let expected = [
        0x93, 0x01, // packet ID 147
        1, 1, 3, // one request, ID -1, three actions
        13, 15, 0xac, 0x02, 0, 0, 0, 0, // optional: recipe 300, filter index 0 (int32)
        14, 16, 0xfe, 0xff, 0xff, 0xff, 1,
        14, // grindstone: int32 -2, one craft, cost 7 (zigzag)
        15, 17, 1, b'x', 1, // loom: pattern "x", one craft
        1, 2, b'H', b'i', 0, 0, 0, 0, // one filter string, filter cause
    ];
    for version in [V2225, V2259] {
        let packet = Packet::from(request.clone());
        assert_eq!(packet.encode(version).unwrap(), expected);
        assert_eq!(Packet::decode_strict(&expected, version).unwrap().1, packet);
    }
}

#[test]
fn beacon_payment_wire_layout() {
    let request = ItemStackRequest {
        requests: vec![ItemStackRequestEntry {
            request_id: -1,
            actions: vec![StackAction::BeaconPayment {
                primary_effect: 1,
                secondary_effect: 10,
            }],
            ..ItemStackRequestEntry::default()
        }],
    };
    // Variant 8, legacy id 10, then both effects as zigzag varints (1 and 10).
    let expected = [0x93, 0x01, 1, 1, 1, 8, 10, 2, 20, 0, 0, 0, 0, 0];
    for version in [V2225, V2259] {
        let packet = Packet::from(request.clone());
        assert_eq!(packet.encode(version).unwrap(), expected);
        assert_eq!(Packet::decode_strict(&expected, version).unwrap().1, packet);
    }
}

#[test]
fn book_edit_and_lectern_update_round_trip() {
    use crate::packets::{BookEdit, BookEditAction, LecternUpdate};
    let packets: Vec<Packet> = vec![
        BookEdit {
            slot: 3,
            action: BookEditAction::ReplacePage {
                page: 1,
                text: "text".into(),
                photo: String::new(),
            },
        }
        .into(),
        BookEdit {
            slot: 0,
            action: BookEditAction::AddPage {
                page: 0,
                text: "new".into(),
                photo: String::new(),
            },
        }
        .into(),
        BookEdit {
            slot: 8,
            action: BookEditAction::DeletePage { page: 4 },
        }
        .into(),
        BookEdit {
            slot: 8,
            action: BookEditAction::SwapPages { page: 1, other: 2 },
        }
        .into(),
        BookEdit {
            slot: 2,
            action: BookEditAction::Sign {
                title: "T".into(),
                author: "A".into(),
                xuid: "123".into(),
            },
        }
        .into(),
        LecternUpdate {
            page: 2,
            total_pages: 7,
            position: BlockPos { x: -5, y: 64, z: 9 },
        }
        .into(),
    ];
    for version in [V2225, V2259] {
        for packet in &packets {
            let bytes = packet.encode(version).unwrap();
            assert_eq!(&Packet::decode_strict(&bytes, version).unwrap().1, packet);
        }
    }
    // The packet ids are 97 (book edit) and 125 (lectern update).
    assert_eq!(packets[0].encode(V2225).unwrap()[0], 97);
    assert_eq!(packets[5].encode(V2225).unwrap()[0], 125);
}

#[test]
fn container_ids_follow_the_protocol_enum() {
    // ContainerEnumName: the recipe book entry sits at 21, which moves everything after it.
    assert_eq!(container_id::ENCHANTING_INPUT, 22);
    assert_eq!(container_id::FURNACE_FUEL, 24);
    assert_eq!(container_id::HOTBAR, 28);
    assert_eq!(container_id::INVENTORY, 29);
    assert_eq!(container_id::OFFHAND, 34);
    assert_eq!(container_id::BLAST_FURNACE_INGREDIENT, 45);
    assert_eq!(container_id::TRADE2_INGREDIENT_1, 47);
    assert_eq!(container_id::GRINDSTONE_INPUT, 50);
    assert_eq!(container_id::CURSOR, 59);
    assert_eq!(container_id::CREATED_OUTPUT, 60);
}

#[test]
fn normal_crafting_actions_wire_layout() {
    let request = ItemStackRequest {
        requests: vec![ItemStackRequestEntry {
            request_id: -1,
            actions: vec![
                StackAction::CraftRecipe {
                    recipe_network_id: 300,
                    number_of_crafts: 2,
                },
                StackAction::CraftRecipeAuto {
                    recipe_network_id: 300,
                    number_of_crafts: 3,
                    ingredients: vec![ItemDescriptorCount {
                        descriptor: ItemDescriptor::Tag("x".to_owned()),
                        count: 2,
                    }],
                },
                StackAction::CraftResultsDeprecated {
                    result_items: vec![StackRequestItem {
                        item: Some(("x".to_owned(), 0)),
                        count: 3,
                        block_runtime_id: 0,
                        extra: ItemExtra::standard(),
                    }],
                    times_crafted: 3,
                },
            ],
            ..ItemStackRequestEntry::default()
        }],
    };
    let expected = [
        0x93, 0x01, // packet ID 147
        1, 1, 3, // one request, ID -1, three actions
        10, 12, 0xac, 0x02, 2, // manual: recipe 300, two crafts
        11, 13, 0xac, 0x02, 3, 1, // auto: recipe 300, three crafts, one ingredient
        3, 3, 1, b'x', 2, 0, // tag descriptor with count 2
        18, 20, 1, 1, 1, 1, b'x', 0, 3, 0, 0, // predicted output, named item, count 3
        10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // default user data
        3, 0, 0, 0, 0, 0, // craft count, no filters, filter cause
    ];
    for version in [V2225, V2259] {
        let packet = Packet::from(request.clone());
        assert_eq!(packet.encode(version).unwrap(), expected);
        assert_eq!(Packet::decode_strict(&expected, version).unwrap().1, packet);
    }
}

#[test]
fn normal_crafting_data_wire_layout() {
    let recipe = CraftingRecipe {
        id: "r".to_owned(),
        shape: Some((2, 1)),
        ingredients: vec![
            ItemDescriptorCount {
                descriptor: ItemDescriptor::Item {
                    name: "x".to_owned(),
                    metadata: 0,
                },
                count: 1,
            },
            ItemDescriptorCount {
                descriptor: ItemDescriptor::Empty,
                count: 0,
            },
        ],
        outputs: vec![ItemStack {
            network_id: 4,
            count: 1,
            ..ItemStack::default()
        }],
        network_id: 1,
        tag: "crafting_table".to_owned(),
    };
    let packet = Packet::from(CraftingData {
        shaped: vec![recipe],
        clear_recipes: true,
        ..CraftingData::default()
    });
    let mut expected = vec![
        52, 1, 1, b'r', 4, 2,
        2, // packet ID, one shaped recipe, id, width/height, ingredients
        1, 4, b'n', b'a', b'm', b'e', 1, b'x', 0, 2, // exact named descriptor
        0, 0xfe, 0xff, 0x03, 0, // empty descriptor and count
        1, 8, 1, 0, 0, 0,
        10, // one output, network ID 4, count 1, metadata/hash 0, user data length
    ];
    expected.extend_from_slice(&[0; 26]); // output user data and zero recipe UUID
    expected.extend_from_slice(b"\x0ecrafting_table");
    expected.extend_from_slice(&[0, 1, 0, 1]); // priority, symmetry, separate unlock state, network ID
    expected.extend_from_slice(&[0; 10]); // remaining typed vectors
    expected.push(1); // clear
    for version in [V2225, V2259] {
        assert_eq!(packet.encode(version).unwrap(), expected);
        assert_eq!(Packet::decode_strict(&expected, version).unwrap().1, packet);
    }
}

#[test]
fn smithing_recipes_round_trip_in_their_vector_positions() {
    let part = |descriptor| ItemDescriptorCount {
        descriptor,
        count: 1,
    };
    let item = |name: &str| ItemDescriptor::Item {
        name: name.to_owned(),
        metadata: 0,
    };
    let transform = SmithingRecipe {
        id: "minecraft:netherite_pickaxe_smithing".to_owned(),
        template: part(item("minecraft:netherite_upgrade_smithing_template")),
        base: part(item("minecraft:diamond_pickaxe")),
        addition: part(item("minecraft:netherite_ingot")),
        result: Some(ItemStack {
            network_id: 9,
            count: 1,
            ..ItemStack::default()
        }),
        tag: "smithing_table".to_owned(),
        network_id: 3_000_001,
    };
    let trim = SmithingRecipe {
        id: "minecraft:smithing_armor_trim".to_owned(),
        template: part(ItemDescriptor::Tag("minecraft:trim_templates".to_owned())),
        base: part(ItemDescriptor::Tag("minecraft:trimmable_armors".to_owned())),
        addition: part(ItemDescriptor::Tag("minecraft:trim_materials".to_owned())),
        result: None,
        tag: "smithing_table".to_owned(),
        network_id: 3_000_002,
    };
    let stonecutter = CraftingRecipe {
        id: "minecraft:stone_slab_from_stone_stonecutting".to_owned(),
        shape: None,
        ingredients: vec![part(item("minecraft:stone"))],
        outputs: vec![ItemStack {
            network_id: 5,
            count: 2,
            ..ItemStack::default()
        }],
        network_id: 2_000_001,
        tag: "stonecutter".to_owned(),
    };
    let packet = CraftingData {
        shapeless: vec![stonecutter],
        smithing_transform: vec![transform],
        smithing_trim: vec![trim],
        ..CraftingData::default()
    };
    for version in [V2225, V2259] {
        let bytes = Packet::from(packet.clone()).encode(version).unwrap();
        match Packet::decode_strict(&bytes, version).unwrap().1 {
            Packet::CraftingData(back) => assert_eq!(back, packet),
            other => panic!("{other:?}"),
        }
    }
    // A smithing recipe without a network id is refused.
    let mut bad = packet;
    bad.smithing_trim[0].network_id = 0;
    assert!(Packet::from(bad).encode(V2225).is_err());
}

#[test]
fn decoders_are_bounded() {
    // Too many requests, actions and filter strings.
    for (requests, actions) in [(MAX_STACK_REQUESTS + 1, 0), (1, MAX_STACK_ACTIONS + 1)] {
        let mut w = Writer::new();
        w.count(requests);
        for _ in 0..requests {
            w.var_i32(1);
            w.count(actions);
            for _ in 0..actions {
                w.var_u32(11);
                w.u8(0);
            }
            w.count(0);
            w.i32(0);
        }
        let mut r = Reader::new(w.as_slice());
        assert!(ItemStackRequest::decode(&mut r, V2225).is_err());
    }
    // A huge declared count with no data behind it.
    let mut w = Writer::new();
    w.var_u32(u32::MAX);
    let mut r = Reader::new(w.as_slice());
    assert!(ItemStackRequest::decode(&mut r, V2225).is_err());
    let mut r = Reader::new(w.as_slice());
    assert!(InventoryContent::decode(&mut r, V2225).is_err());
    // Unknown transaction type.
    let mut w = Writer::new();
    w.var_i32(0);
    w.bool(false);
    w.var_u32(9);
    w.count(0);
    let mut r = Reader::new(w.as_slice());
    assert!(InventoryTransaction::decode(&mut r, V2225).is_err());
    // Over-long command.
    let mut w = Writer::new();
    w.string(&"x".repeat(MAX_COMMAND_BYTES + 1));
    let mut r = Reader::new(w.as_slice());
    assert!(CommandRequest::decode(&mut r, V2225).is_err());
}

#[test]
fn truncated_input_never_panics() {
    let request = body_of(&sample_request());
    for len in 0..request.len() {
        let mut r = Reader::new(&request[..len]);
        let _ = ItemStackRequest::decode(&mut r, V2225);
    }
    let tx = body_of(&InventoryTransaction {
        legacy_request_id: 0,
        legacy_set_item_slots: None,
        actions: vec![],
        data: TransactionData::Normal,
    });
    for len in 0..tx.len() {
        let mut r = Reader::new(&tx[..len]);
        let _ = InventoryTransaction::decode(&mut r, V2225);
    }
}

/// One sample of every packet of this module, for the all-packets tests in `tests.rs`.
pub(crate) fn samples() -> Vec<Packet> {
    vec![
        sample_request().into(),
        ContainerRegistryCleanup {
            removed_containers: vec![FullContainerName {
                container_id: container_id::DYNAMIC,
                dynamic_id: Some(7),
            }],
        }
        .into(),
        ItemStackResponse {
            responses: vec![StackResponse {
                status: 0,
                request_id: -5,
                containers: vec![StackResponseContainer {
                    container: FullContainerName::new(container_id::HOTBAR),
                    slots: vec![StackResponseSlot {
                        slot: 3,
                        hotbar_slot: 3,
                        count: 2,
                        stack_network_id: 21,
                        ..StackResponseSlot::default()
                    }],
                }],
            }],
        }
        .into(),
        InventoryContent {
            window_id: 0,
            content: vec![ItemInstance::AIR, instance(5, 64, Some(3), 0)],
            container: FullContainerName::new(container_id::INVENTORY),
            storage_item: ItemInstance::AIR,
        }
        .into(),
        InventorySlot {
            window_id: 0,
            slot: 2,
            container: None,
            storage_item: None,
            item: instance(5, 1, Some(3), 0),
        }
        .into(),
        MobEquipment {
            entity_runtime_id: 1,
            item: instance(5, 1, Some(3), 0),
            inventory_slot: 1,
            hotbar_slot: 1,
            window_id: 0,
        }
        .into(),
        ContainerClose::default().into(),
        PlayerAction::default().into(),
        CommandRequest {
            command: "/x".into(),
            version: "latest".into(),
            ..CommandRequest::default()
        }
        .into(),
        AvailableCommands::default().into(),
        InventoryTransaction {
            legacy_request_id: 0,
            legacy_set_item_slots: None,
            actions: vec![],
            data: TransactionData::Mismatch,
        }
        .into(),
    ]
}

/// An empty slot is a single byte, so a full inventory of air is far smaller than a count of
/// non-empty items would suggest (regression: the decoder demanded nine bytes per slot).
#[test]
fn inventory_content_of_empty_slots_decodes() {
    round_trip(
        InventoryContent {
            window_id: window_id::INVENTORY,
            content: vec![ItemInstance::AIR; 36],
            container: FullContainerName::default(),
            storage_item: ItemInstance::AIR,
        },
        PacketKind::InventoryContent,
    );
}

/// The smallest possible inventory action (empty items, no window) must pass the size check.
#[test]
fn smallest_inventory_actions_decode() {
    let action = InventoryAction {
        source_type: 0,
        window_id: None,
        source_flags: None,
        slot: 0,
        old_item: ItemInstance::AIR,
        new_item: ItemInstance::AIR,
    };
    round_trip(
        InventoryTransaction {
            legacy_request_id: 0,
            legacy_set_item_slots: None,
            actions: vec![action.clone(), action.clone(), action],
            data: TransactionData::Normal,
        },
        PacketKind::InventoryTransaction,
    );
}

#[test]
fn scoreboard_packets_round_trip() {
    round_trip(
        RemoveObjective {
            objective_name: "kills".into(),
        },
        PacketKind::RemoveObjective,
    );
    round_trip(
        SetDisplayObjective {
            display_slot: "sidebar".into(),
            objective_name: "kills".into(),
            display_name: "Kills".into(),
            criteria_name: "dummy".into(),
            sort_order: 1,
        },
        PacketKind::SetDisplayObjective,
    );
    let entry = |id, name: &str, score| ScoreEntry {
        scoreboard_id: id,
        objective_name: "kills".into(),
        score,
        custom_name: name.into(),
        identity: None,
    };
    round_trip(
        SetScore {
            action_type: 0,
            entries: vec![entry(1, "alice", 3), entry(2, "bob", -4)],
        },
        PacketKind::SetScore,
    );
    // A player entry carries the unique id its scoreboard identity maps to, not a name.
    round_trip(
        SetScore {
            action_type: 0,
            entries: vec![ScoreEntry {
                custom_name: String::new(),
                identity: Some(77),
                ..entry(3, "", 9)
            }],
        },
        PacketKind::SetScore,
    );
    // A removal carries no name; the client knows the id.
    round_trip(
        SetScore {
            action_type: 1,
            entries: vec![ScoreEntry {
                custom_name: String::new(),
                ..entry(1, "", 3)
            }],
        },
        PacketKind::SetScore,
    );
}

#[test]
fn crafting_data_encodes_brewing_vectors_after_smithing() {
    use crate::packets::{CraftingData, PotionContainerMix, PotionMix};
    let packet = CraftingData {
        potion_mixes: vec![PotionMix {
            input: 2, input_metadata: 1, reagent: -4, reagent_metadata: 0,
            output: 2, output_metadata: 4,
        }],
        container_mixes: vec![PotionContainerMix { input: 2, reagent: 3, output: 5 }],
        clear_recipes: true,
        ..Default::default()
    };
    let wire = vec![52, 0, 0, 0, 0, 0, 0, 0, 0, 1, 4, 2, 7, 0, 4, 8, 1, 4, 6, 10, 0, 1];
    for version in [V2225, V2259] {
        assert_eq!(Packet::from(packet.clone()).encode(version).unwrap(), wire);
        let Packet::CraftingData(back) = Packet::decode_strict(&wire, version).unwrap().1 else { panic!() };
        assert_eq!(back, packet);
    }
}
