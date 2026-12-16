use super::*;
use crate::packets::{ClientInformation, Packet};
use composter_nbt::Tag;

/// Round trip for packets whose body extends to the end of the frame (custom payloads).
fn rt_open<P: Packet + PartialEq + std::fmt::Debug>(p: &P) {
    let body = p.to_body().unwrap();
    assert_eq!(&P::from_body(&body).unwrap(), p);
}

fn rt<P: Packet + PartialEq + std::fmt::Debug>(p: &P) {
    let body = p.to_body().unwrap();
    assert_eq!(&P::from_body(&body).unwrap(), p);
    // truncation must be an error, never a panic
    for cut in 0..body.len() {
        let _ = P::from_body(&body[..cut]);
    }
    // trailing data must be rejected
    let mut extra = body.clone();
    extra.push(0);
    assert!(P::from_body(&extra).is_err());
}

#[test]
fn adventure_direct_holders_have_two_empty_component_matchers() {
    let mut item = ItemStack::new(1, 2);
    item.can_place_on = vec![1, 130];
    item.can_break = vec![10];
    let mut bytes = Vec::new();
    ItemStack::encode_optional(Some(&item), &mut bytes).unwrap();
    assert_eq!(bytes, [
        2, 1, 2, 0,
        14, 1, 1, 3, 1, 0x82, 1, 0, 0, 0, 0,
        15, 1, 1, 2, 10, 0, 0, 0, 0,
    ]);
    rt(&clientbound::SetPlayerInventory { slot: 0, contents: Some(item) });
}

#[test]
fn boss_bar_and_crystal_beam_packets() {
    use clientbound::{BossEvent, BossEventAction, EntityDataValue, SetEntityData};
    let id = uuid::Uuid::from_u128(7);
    for action in [
        BossEventAction::Add {
            name: Component::from_legacy("Ender Dragon"),
            progress: 1.0,
            color: 0,
            overlay: 0,
            flags: 0b110,
        },
        BossEventAction::Remove,
        BossEventAction::UpdateProgress(0.5),
        BossEventAction::UpdateName(Component::from_legacy("Dragon")),
        BossEventAction::UpdateStyle {
            color: 1,
            overlay: 2,
        },
        BossEventAction::UpdateProperties(1),
    ] {
        rt(&BossEvent { id, action });
    }
    // The first bytes of an ADD are the uuid and operation 0.
    let body = BossEvent {
        id,
        action: BossEventAction::Remove,
    }
    .to_body()
    .unwrap();
    assert_eq!(body.len(), 17);
    assert_eq!(body[16], 1);
    // An end crystal's beam target is an optional block position.
    rt(&SetEntityData {
        entity_id: 5,
        items: vec![
            (
                entity_data::CRYSTAL_BEAM_TARGET,
                EntityDataValue::OptionalBlockPos(Some(BlockPos::new(0, 128, 0))),
            ),
            (
                entity_data::CRYSTAL_SHOW_BOTTOM,
                EntityDataValue::Boolean(false),
            ),
        ],
    });
    rt(&SetEntityData {
        entity_id: 5,
        items: vec![(
            entity_data::CRYSTAL_BEAM_TARGET,
            EntityDataValue::OptionalBlockPos(None),
        )],
    });
}

#[test]
fn pet_variant_serializers_use_direct_registry_ids() {
    let packet = clientbound::SetEntityData {
        entity_id: 2,
        items: vec![
            (19, clientbound::EntityDataValue::CatVariant(0)),
            (23, clientbound::EntityDataValue::WolfVariant(5)),
        ],
    };
    rt(&packet);
    assert_eq!(packet.to_body().unwrap(), [2, 19, 21, 0, 23, 25, 5, 255]);
}

#[test]
fn animal_sound_and_climate_fields_use_direct_registry_ids() {
    use clientbound::{EntityDataValue, SetEntityData};
    // 26.3 synced field ID, serializer ID and an example direct (zero-based) registry ID.
    for (field, serializer, value) in [
        (24, 22, 1), // cat, royal
        (18, 23, 1), // cow, temperate
        (19, 24, 0), // cow, classic
        (24, 26, 2), // wolf, classic
        (19, 28, 2), // pig, warm
        (20, 29, 0), // pig, big
        (19, 31, 1), // chicken, picky
        (18, 27, 2), // frog, warm
        (21, 32, 1), // zombie nautilus, warm
        (17, 37, 3), // copper golem, dropping item
        (16, 38, 2), // weathered copper
    ] {
        let packet = SetEntityData {
            entity_id: 2,
            items: vec![(field, EntityDataValue::Varint(serializer, value))],
        };
        rt(&packet);
        assert_eq!(
            packet.to_body().unwrap(),
            [2, field, serializer as u8, value as u8, 255]
        );
    }
}

#[test]
fn custom_name_entity_data_roundtrip() {
    use clientbound::{EntityDataValue, SetEntityData};
    // `Entity.DATA_CUSTOM_NAME` (index 2, optional component) and `DATA_CUSTOM_NAME_VISIBLE` (index 3).
    let styled = composter_nbt::Tag::Compound(
        composter_nbt::Compound::new().with("translate", "entity.minecraft.killer_bunny"),
    );
    for name in [Some(composter_nbt::Tag::String("Dinnerbone".into())), Some(styled), None] {
        let packet = SetEntityData {
            entity_id: 9,
            items: vec![
                (2, EntityDataValue::OptionalComponent(name)),
                (3, EntityDataValue::Boolean(true)),
            ],
        };
        rt(&packet);
    }
}

#[test]
fn map_item_data_and_hanging_entity_metadata() {
    use clientbound::{
        EntityDataValue, MapDecorationWire, MapItemData, MapPatchWire, SetEntityData,
    };
    let patch = MapPatchWire {
        start_x: 4,
        start_y: 8,
        width: 3,
        height: 2,
        colors: vec![1, 2, 3, 4, 5, 6],
    };
    rt(&MapItemData {
        map_id: 300,
        scale: 2,
        locked: true,
        decorations: Some(vec![
            MapDecorationWire {
                kind: 0,
                x: -128,
                y: 127,
                rotation: 15,
            },
            MapDecorationWire {
                kind: 1,
                x: 0,
                y: 3,
                rotation: 0,
            },
        ]),
        patch: Some(patch.clone()),
    });
    rt(&MapItemData {
        map_id: 0,
        scale: 0,
        locked: false,
        decorations: None,
        patch: None,
    });
    // No decorations, one patch: the id, scale, lock flag, "absent", then the patch header.
    let body = MapItemData {
        map_id: 5,
        scale: 1,
        locked: false,
        decorations: None,
        patch: Some(patch),
    }
    .to_body()
    .unwrap();
    assert_eq!(&body[..8], &[5, 1, 0, 0, 3, 2, 4, 8]);
    assert_eq!(MapItemData::ID, 52);
    // A patch whose colour count does not match its size cannot be encoded.
    assert!(
        MapItemData {
            map_id: 1,
            scale: 0,
            locked: false,
            decorations: None,
            patch: Some(MapPatchWire {
                start_x: 0,
                start_y: 0,
                width: 2,
                height: 2,
                colors: vec![0; 3],
            }),
        }
        .to_body()
        .is_err()
    );
    // An item frame carries a direction, its item and a rotation; a painting its variant.
    let apple = ItemStack::new(1, 1);
    rt(&SetEntityData {
        entity_id: 9,
        items: vec![
            (8, EntityDataValue::Direction(3)),
            (9, EntityDataValue::ItemStack(Some(Box::new(apple)))),
            (10, EntityDataValue::Int(5)),
        ],
    });
    rt(&SetEntityData {
        entity_id: 9,
        items: vec![(9, EntityDataValue::PaintingVariant(24))],
    });
    // A framed map carries its id as the `map_id` component.
    let mut map = ItemStack::new(2, 1);
    map.map_id = Some(77);
    let mut bytes = Vec::new();
    ItemStack::encode_optional(Some(&map), &mut bytes).unwrap();
    let mut reader = Reader::new(&bytes);
    assert_eq!(ItemStack::decode_optional(&mut reader).unwrap(), Some(map));
}

fn spawn() -> SpawnInfo {
    SpawnInfo {
        dimension_type: 0,
        dimension: Identifier::minecraft("overworld"),
        seed: -42,
        game_mode: GameMode::Creative,
        previous_game_mode: Some(GameMode::Survival),
        is_debug: false,
        is_flat: true,
        last_death_location: Some((Identifier::minecraft("overworld"), BlockPos::new(1, 2, 3))),
        portal_cooldown: 0,
        sea_level: 63,
    }
}

#[test]
fn login() {
    let p = clientbound::Login {
        entity_id: 1,
        hardcore: false,
        levels: vec![Identifier::minecraft("overworld")],
        max_players: 20,
        view_distance: 10,
        simulation_distance: 8,
        reduced_debug_info: false,
        show_death_screen: true,
        do_limited_crafting: false,
        spawn: spawn(),
        online_mode: false,
        enforces_secure_chat: false,
    };
    rt(&p);
    assert_eq!(clientbound::Login::ID, 50);
    let mut none_prev = p.clone();
    none_prev.spawn.previous_game_mode = None;
    none_prev.spawn.last_death_location = None;
    rt(&none_prev);
}

#[test]
fn spawn_info_wire_layout() {
    let mut s = spawn();
    s.previous_game_mode = None;
    s.last_death_location = None;
    let b = s.encode_to_vec().unwrap();
    // dimension type varint 0, identifier "minecraft:overworld"
    assert_eq!(b[0], 0);
    assert_eq!(b[1] as usize, "minecraft:overworld".len());
    let after_id = 2 + "minecraft:overworld".len();
    // seed (8) then game mode 1, previous (absent) 0, debug 0, flat 1, death none 0, cooldown 0, sea 63
    assert_eq!(&b[after_id + 8..], [1, 0, 0, 1, 0, 0, 63]);
}

#[test]
fn small_clientbound() {
    rt(&clientbound::GameEvent {
        event: game_event::LEVEL_CHUNKS_LOAD_START,
        param: 0.0,
    });
    rt(&clientbound::PlayerPosition {
        teleport_id: 1,
        x: 0.5,
        y: 64.0,
        z: -0.5,
        dx: 0.0,
        dy: 0.0,
        dz: 0.0,
        yaw: 90.0,
        pitch: -10.0,
        relatives: relative::X | relative::Y_ROT,
    });
    rt(&clientbound::SetChunkCacheCenter { x: -3, z: 7 });
    rt(&clientbound::SetChunkCacheRadius { radius: 10 });
    rt(&clientbound::SetSimulationDistance { distance: 8 });
    rt(&clientbound::ChunkBatchStart);
    rt(&clientbound::ChunkBatchFinished { batch_size: 25 });
    rt(&clientbound::ForgetLevelChunk {
        pos: ChunkPos::new(-1, 2),
    });
    rt(&clientbound::KeepAlive { id: i64::MIN });
    rt(&clientbound::Disconnect {
        reason: Component::text("bye"),
    });
    rt_open(&clientbound::CustomPayload::brand("mcs").unwrap());
    rt(&clientbound::SystemChat {
        content: Component::colored("hi", "gold"),
        overlay: true,
    });
    rt(&clientbound::PlayerInfoRemove {
        uuids: vec![Uuid::from_u128(1), Uuid::from_u128(2)],
    });
    rt(&clientbound::PlayerAbilities {
        invulnerable: true,
        flying: false,
        can_fly: true,
        instabuild: true,
        flying_speed: 0.05,
        walking_speed: 0.1,
    });
    rt(&clientbound::SetDefaultSpawnPosition {
        dimension: Identifier::minecraft("overworld"),
        pos: BlockPos::new(0, 64, 0),
        yaw: 0.0,
        pitch: 0.0,
    });
}

#[test]
fn clientbound_ids() {
    use clientbound as c;
    assert_eq!(c::GameEvent::ID, 39);
    assert_eq!(c::PlayerPosition::ID, 73);
    assert_eq!(c::SetChunkCacheCenter::ID, 96);
    assert_eq!(c::SetChunkCacheRadius::ID, 97);
    assert_eq!(c::SetSimulationDistance::ID, 113);
    assert_eq!(c::ChunkBatchStart::ID, 12);
    assert_eq!(c::ChunkBatchFinished::ID, 11);
    assert_eq!(c::LevelChunkWithLight::ID, 46);
    assert_eq!(c::ForgetLevelChunk::ID, 38);
    assert_eq!(c::KeepAlive::ID, 45);
    assert_eq!(c::SystemChat::ID, 124);
    assert_eq!(c::PlayerInfoUpdate::ID, 71);
    assert_eq!(c::PlayerInfoRemove::ID, 70);
    assert_eq!(c::PlayerAbilities::ID, 65);
    assert_eq!(c::SetDefaultSpawnPosition::ID, 99);
    assert_eq!(c::Disconnect::ID, 32);
    assert_eq!(c::CustomPayload::ID, 24);
}

#[test]
fn player_position_layout() {
    let b = clientbound::PlayerPosition {
        teleport_id: 300,
        x: 1.0,
        y: 2.0,
        z: 3.0,
        dx: 0.0,
        dy: 0.0,
        dz: 0.0,
        yaw: 0.0,
        pitch: 0.0,
        relatives: 0,
    }
    .to_body()
    .unwrap();
    // varint(300) = 2 bytes, 6 doubles, 2 floats, 1 int
    assert_eq!(b.len(), 2 + 48 + 8 + 4);
    assert_eq!(&b[..2], [0xAC, 0x02]);
}

fn light_data() -> clientbound::LightData {
    let mut sky = BitSet::new();
    sky.set(0);
    sky.set(2);
    let mut empty_block = BitSet::new();
    empty_block.set(1);
    clientbound::LightData {
        sky_mask: sky,
        block_mask: BitSet::new(),
        empty_sky_mask: BitSet::new(),
        empty_block_mask: empty_block,
        sky_updates: vec![vec![0xFF; 2048], vec![0x0F; 2048]],
        block_updates: vec![],
    }
}

#[test]
fn level_chunk_with_light() {
    let p = clientbound::LevelChunkWithLight {
        x: -2,
        z: 5,
        heightmaps: vec![
            (heightmap::WORLD_SURFACE, vec![1, 2, 3]),
            (heightmap::MOTION_BLOCKING, vec![-1; 37]),
        ],
        sections: vec![0, 1, 2, 3, 4],
        block_entities: vec![
            clientbound::ChunkBlockEntity {
                packed_xz: 0x21,
                y: -60,
                type_id: 7,
                data: None,
            },
            clientbound::ChunkBlockEntity {
                packed_xz: 0x00,
                y: 10,
                type_id: 3,
                data: Some(Tag::Compound(Tag::compound().with("id", "minecraft:chest"))),
            },
        ],
        light: light_data(),
    };
    rt(&p);
    assert_eq!(clientbound::LevelChunkWithLight::ID, 46);
}

#[test]
fn level_chunk_limits() {
    let mut p = clientbound::LevelChunkWithLight {
        x: 0,
        z: 0,
        heightmaps: vec![],
        sections: vec![],
        block_entities: vec![],
        light: clientbound::LightData::default(),
    };
    p.light.sky_updates = vec![vec![0; 2049]];
    assert!(p.to_body().is_err());
    p.light.sky_updates = vec![];
    p.sections = vec![0; 2_097_153];
    assert!(p.to_body().is_err());
}

#[test]
fn player_info_update() {
    let mut e = clientbound::PlayerInfoEntry::new(Uuid::from_u128(5), "Steve");
    e.properties.push(GameProfileProperty {
        name: "textures".into(),
        value: "x".into(),
        signature: None,
    });
    e.game_mode = GameMode::Creative;
    e.latency = 12;
    e.display_name = Some(Component::text("Stevie"));
    e.list_order = 3;
    e.show_hat = false;
    let p = clientbound::PlayerInfoUpdate::initializing(vec![e.clone()]);
    rt(&p);

    // add + game mode + listed (the minimum set), other fields default on decode
    use clientbound::player_info_action as a;
    let p = clientbound::PlayerInfoUpdate {
        actions: a::ADD_PLAYER | a::UPDATE_GAME_MODE | a::UPDATE_LISTED,
        entries: vec![clientbound::PlayerInfoEntry::new(
            Uuid::from_u128(9),
            "Alex",
        )],
    };
    rt(&p);

    // single-action updates
    let p = clientbound::PlayerInfoUpdate {
        actions: a::UPDATE_LISTED,
        entries: vec![e],
    };
    let body = p.to_body().unwrap();
    // actions byte, count, uuid, bool
    assert_eq!(body.len(), 1 + 1 + 16 + 1);
    assert_eq!(body[0], 0b0000_1000);

    // Session registration and removal share the profile action. The
    // optional payload uses the same codec as chat_session_update.
    let mut entry = clientbound::PlayerInfoEntry::new(uuid::Uuid::nil(), "");
    let session = serverbound::ChatSessionUpdate {
        session_id: uuid::Uuid::nil(),
        expires_at: 2_000_000_000_000,
        key: vec![17; 294],
        key_signature: vec![1; 512],
    };
    entry.chat_session = Some(session.clone());
    let p = clientbound::PlayerInfoUpdate {
        actions: a::INITIALIZE_CHAT,
        entries: vec![entry, clientbound::PlayerInfoEntry::new(uuid::Uuid::nil(), "")],
    };
    rt(&p);
    let bytes = p.to_body().unwrap();
    assert_eq!(bytes[18], 1);
    assert_eq!(bytes[19..bytes.len() - 17], session.to_body().unwrap());
    assert_eq!(bytes.last(), Some(&0));
    assert!(clientbound::PlayerInfoUpdate::from_body(&bytes[..bytes.len() - 1]).is_err());
}

#[test]
fn serverbound_move_packets() {
    use serverbound as s;
    rt(&s::AcceptTeleportation {
        teleport_id: 3,
        x: 1.0,
        y: 2.0,
        z: 3.0,
        yaw: 4.0,
        pitch: 5.0,
    });
    rt(&s::MovePlayerPos {
        x: 1.5,
        y: 64.0,
        z: -3.0,
        on_ground: true,
        horizontal_collision: false,
    });
    rt(&s::MovePlayerPosRot {
        x: 1.5,
        y: 64.0,
        z: -3.0,
        yaw: 10.0,
        pitch: 20.0,
        on_ground: false,
        horizontal_collision: true,
    });
    rt(&s::MovePlayerRot {
        yaw: 10.0,
        pitch: 20.0,
        on_ground: true,
        horizontal_collision: true,
    });
    rt(&s::MovePlayerStatusOnly {
        on_ground: true,
        horizontal_collision: false,
    });
    assert_eq!(
        s::MovePlayerStatusOnly {
            on_ground: true,
            horizontal_collision: true
        }
        .to_body()
        .unwrap(),
        [3]
    );
    assert_eq!(
        s::MovePlayerPos {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            on_ground: false,
            horizontal_collision: true
        }
        .to_body()
        .unwrap()
        .len(),
        25
    );
}

#[test]
fn serverbound_misc() {
    use serverbound as s;
    rt(&s::KeepAlive { id: 5 });
    rt(&s::ClientTickEnd);
    rt(&s::PlayerAbilities { flying: true });
    rt(&s::PlayerAbilities { flying: false });
    rt(&s::PlayerLoaded);
    rt(&s::ChunkBatchReceived {
        desired_chunks_per_tick: 7.5,
    });
    rt(&s::ClientInformationPacket(ClientInformation {
        language: "ja_jp".into(),
        view_distance: 12,
        ..Default::default()
    }));
    rt(&s::ResourcePackResponse {
        id: uuid::Uuid::from_u128(0xabcdef),
        action: 3,
    });
    rt_open(&s::CustomPayload {
        channel: Identifier::minecraft("brand"),
        data: vec![1, 2, 3],
    });
    let chat = s::Chat {
        message: "hello".into(),
        timestamp: 1_700_000_000_000,
        salt: -7,
        signature: None,
        last_seen_offset: 0,
        last_seen_acknowledged: [0, 0, 0],
        last_seen_checksum: 0,
    };
    rt(&chat);
    let mut signed = chat.clone();
    signed.signature = Some(vec![9; 256]);
    rt(&signed);
    signed.signature = Some(vec![9; 10]);
    assert!(signed.to_body().is_err());
    let long = s::Chat {
        message: "x".repeat(257),
        ..chat
    };
    assert!(long.to_body().is_err());
}

#[test]
fn serverbound_ids() {
    assert_eq!(serverbound::Chat::ID, 9);
    assert_eq!(serverbound::ClientTickEnd::ID, 13);
}

#[test]
fn angle_packing_matches_vanilla() {
    assert_eq!(pack_degrees(0.0), 0);
    assert_eq!(pack_degrees(90.0), 64);
    assert_eq!(pack_degrees(180.0), -128);
    assert_eq!(pack_degrees(-90.0), -64);
    assert_eq!(pack_degrees(270.0), -64, "wraps like a Java byte cast");
    assert_eq!(pack_degrees(360.0), 0);
    assert_eq!(pack_degrees(-1.0), -1, "floor, not truncation");
    assert_eq!(pack_degrees(f32::NAN), 0);
    assert_eq!(unpack_degrees(64), 90.0);
    assert_eq!(unpack_degrees(-128), -180.0);
    for angle in [-180.0f32, -33.3, 0.0, 12.5, 179.0] {
        let back = unpack_degrees(pack_degrees(angle));
        assert!((back - angle).abs() <= 360.0 / 256.0, "{angle} -> {back}");
    }
}

#[test]
fn entity_packets() {
    use clientbound as c;
    let add = c::AddEntity {
        entity_id: 300,
        uuid: Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef),
        entity_type: entity_type::PLAYER,
        x: 1.5,
        y: -60.0,
        z: -3.25,
        dx: 0.0,
        dy: 0.0,
        dz: 0.0,
        x_rot: 10,
        y_rot: -20,
        y_head_rot: 64,
        data: 0,
    };
    rt(&add);
    let body = add.to_body().unwrap();
    // id (2-byte varint) + uuid + type (2-byte varint) + 3 doubles + zero movement + 3 angles + data
    assert_eq!(body.len(), 2 + 16 + 2 + 24 + 1 + 3 + 1);
    assert_eq!(&body[..2], &[0xAC, 0x02]);
    assert_eq!(&body[2 + 16..2 + 16 + 2], &[0x9F, 0x01]);
    assert_eq!(body[2 + 16 + 2 + 24], 0, "movement");
    assert_eq!(&body[body.len() - 4..], &[10, 0xEC, 64, 0]);
    assert_eq!(c::AddEntity::ID, 1);

    rt(&c::RemoveEntities {
        entity_ids: vec![1, 300, 70_000],
    });
    rt(&c::RemoveEntities { entity_ids: vec![] });
    assert_eq!(
        c::RemoveEntities {
            entity_ids: vec![5, 6]
        }
        .to_body()
        .unwrap(),
        vec![2, 5, 6]
    );
    assert_eq!(c::RemoveEntities::ID, 78);
    assert!(c::RemoveEntities::from_body(&[0xFF, 0xFF, 0xFF, 0xFF, 0x7F]).is_err());

    let sync = c::EntityPositionSync {
        entity_id: 7,
        x: 10.5,
        y: -60.0,
        z: 0.25,
        yaw: 90.0,
        pitch: -15.5,
        on_ground: true,
    };
    rt(&sync);
    let body = sync.to_body().unwrap();
    assert_eq!(body.len(), 1 + 1 + 24 + 4 + 4 + 1);
    assert_eq!(&body[..2], &[7, 0], "id, linear path");
    let mut stepped = body.clone();
    stepped[1] = 1;
    assert!(c::EntityPositionSync::from_body(&stepped).is_err());
    assert_eq!(c::EntityPositionSync::ID, 35);

    let head = c::RotateHead {
        entity_id: 7,
        y_head_rot: -64,
    };
    rt(&head);
    assert_eq!(head.to_body().unwrap(), vec![7, 0xC0]);
    assert_eq!(c::RotateHead::ID, 85);

    let swing = c::SwingAnimation {
        entity_id: 7,
        hand: swing::MAIN_HAND,
        animation: swing::WHACK,
        duration: swing::DEFAULT_DURATION,
    };
    rt(&swing);
    assert_eq!(swing.to_body().unwrap(), vec![7, 0, 1, 6]);
    assert_eq!(c::SwingAnimation::ID, 123);

    let data = c::SetEntityDataBytes {
        entity_id: 7,
        items: vec![(entity_data::PLAYER_SKIN_PARTS, entity_data::ALL_SKIN_PARTS)],
    };
    rt(&data);
    assert_eq!(data.to_body().unwrap(), vec![7, 16, 0, 0x7F, 0xFF]);
    assert_eq!(c::SetEntityDataBytes::ID, 101);
    // `OPTIONAL_UNSIGNED_INT` sends `0` for empty and `value + 1` otherwise.
    let shoulder = c::SetEntityData {
        entity_id: 7,
        items: vec![
            (
                entity_data::PLAYER_SHOULDER_LEFT,
                c::EntityDataValue::OptionalUnsignedInt(Some(3)),
            ),
            (
                entity_data::PLAYER_SHOULDER_RIGHT,
                c::EntityDataValue::OptionalUnsignedInt(None),
            ),
        ],
    };
    rt(&shoulder);
    assert_eq!(
        shoulder.to_body().unwrap(),
        vec![7, 19, 19, 4, 20, 19, 0, 0xFF]
    );
    // Another serializer type is refused instead of misread.
    assert!(c::SetEntityDataBytes::from_body(&[7, 16, 1, 5, 0xFF]).is_err());
    let air = c::SetEntityData {
        entity_id: 7,
        items: vec![(entity_data::AIR_SUPPLY, c::EntityDataValue::Int(-1))],
    };
    rt(&air);
    assert_eq!(
        air.to_body().unwrap(),
        vec![7, 1, 1, 0xFF, 0xFF, 0xFF, 0xFF, 0x0F, 0xFF]
    );
    assert!(
        c::SetEntityDataBytes {
            entity_id: 1,
            items: vec![(0xFF, 0)]
        }
        .to_body()
        .is_err()
    );
}

#[test]
fn punch() {
    rt(&serverbound::Punch);
    assert_eq!(serverbound::Punch::ID, 46);
}

#[test]
fn block_update_and_ack() {
    let p = clientbound::BlockUpdate {
        pos: BlockPos::new(-3, -60, 1_000_000),
        state: 10,
    };
    rt(&p);
    assert_eq!(clientbound::BlockUpdate::ID, 8);
    let visual = clientbound::AddTransientBlock { pos: p.pos, state: p.state };
    rt(&visual);
    assert_eq!(clientbound::AddTransientBlock::ID, 37);
    assert_eq!(visual.to_body().unwrap(), p.to_body().unwrap());
    // pos long, then the state as a VarInt.
    let body = p.to_body().unwrap();
    assert_eq!(body.len(), 8 + 1);
    assert_eq!(&body[..8], &p.pos.pack().to_be_bytes());
    assert_eq!(body[8], 10);
    rt(&clientbound::BlockUpdate {
        pos: BlockPos::new(0, 0, 0),
        state: 29_999,
    });

    let ack = clientbound::BlockChangedAck { sequence: 300 };
    rt(&ack);
    assert_eq!(clientbound::BlockChangedAck::ID, 4);
    assert_eq!(ack.to_body().unwrap(), vec![0xAC, 0x02]);
}

#[test]
fn held_slot_and_inventory_slot() {
    let held = clientbound::SetHeldSlot { slot: 7 };
    rt(&held);
    assert_eq!(clientbound::SetHeldSlot::ID, 107);
    assert_eq!(held.to_body().unwrap(), vec![7]);

    assert_eq!(clientbound::SetPlayerInventory::ID, 110);
    let full = clientbound::SetPlayerInventory {
        slot: 3,
        contents: Some(ItemStack::new(1, 64)),
    };
    rt(&full);
    // slot, count, item id, empty component patch (add count, remove count).
    assert_eq!(full.to_body().unwrap(), vec![3, 64, 1, 0, 0]);
    let empty = clientbound::SetPlayerInventory {
        slot: 40,
        contents: None,
    };
    rt(&empty);
    assert_eq!(empty.to_body().unwrap(), vec![40, 0]);
    // Components in a server-format stack are refused instead of mis-parsed.
    assert!(clientbound::SetPlayerInventory::from_body(&[3, 1, 1, 1, 0, 1, 0]).is_err());
}

#[test]
fn light_update() {
    let mut light = clientbound::LightData::default();
    light.sky_mask.set(2);
    light.empty_sky_mask.set(0);
    light.empty_block_mask.set(5);
    light.sky_updates = vec![vec![0xAB; 2048]];
    let p = clientbound::LightUpdate {
        x: -4,
        z: 70,
        light,
    };
    rt(&p);
    assert_eq!(clientbound::LightUpdate::ID, 49);
    // Coordinates are VarInts (unlike the chunk packet's ints).
    assert_eq!(
        &p.to_body().unwrap()[..6],
        &[0xFC, 0xFF, 0xFF, 0xFF, 0x0F, 70]
    );
    // Arrays are bounded by 2048 bytes.
    let mut bad = p.clone();
    bad.light.sky_updates = vec![vec![0; 2049]];
    assert!(bad.to_body().is_err());
}

#[test]
fn player_action() {
    let p = serverbound::PlayerAction {
        action: player_action::STOP_DESTROY_BLOCK,
        pos: BlockPos::new(5, -61, -7),
        face: direction::UP,
        sequence: 129,
    };
    rt(&p);
    assert_eq!(serverbound::PlayerAction::ID, 41);
    let body = p.to_body().unwrap();
    // action VarInt, pos long, face unsigned byte, sequence VarInt.
    assert_eq!(body[0], 3);
    assert_eq!(body[9], 1);
    assert_eq!(&body[10..], &[0x81, 0x01]);
}

#[test]
fn chicken_metadata_uses_living_age_and_variant_serializers() {
    let packet = clientbound::SetEntityData {
        entity_id: 1,
        items: vec![
            (
                entity_data::LIVING_HEALTH,
                clientbound::EntityDataValue::Float(4.0),
            ),
            (
                entity_data::AGEABLE_BABY,
                clientbound::EntityDataValue::Boolean(true),
            ),
            (
                entity_data::CHICKEN_VARIANT,
                clientbound::EntityDataValue::ChickenVariant(0),
            ),
        ],
    };
    rt(&packet);
    assert_eq!(
        packet.to_body().unwrap(),
        [1, 9, 3, 0x40, 0x80, 0, 0, 16, 8, 1, 18, 30, 0, 255]
    );
}

#[test]
fn use_item_on() {
    let p = serverbound::UseItemOn {
        hand: hand::MAIN_HAND,
        pos: BlockPos::new(3, -61, 0),
        face: i32::from(direction::UP),
        click_x: 0.25,
        click_y: 1.0,
        click_z: 0.75,
        inside: false,
        world_border_hit: false,
        sequence: 5,
    };
    rt(&p);
    assert_eq!(serverbound::UseItemOn::ID, 66);
    let body = p.to_body().unwrap();
    // hand, pos, face (VarInt here), 3 floats, 2 bools, sequence.
    assert_eq!(body.len(), 1 + 8 + 1 + 12 + 2 + 1);
    assert_eq!(body[9], 1);
}

#[test]
fn carried_item_and_commands() {
    let p = serverbound::SetCarriedItem { slot: 8 };
    rt(&p);
    assert_eq!(serverbound::SetCarriedItem::ID, 54);
    assert_eq!(p.to_body().unwrap(), vec![0, 8]);
    // A negative short decodes (the core rejects it) instead of failing the connection.
    assert_eq!(
        serverbound::SetCarriedItem::from_body(&[0xFF, 0xFF])
            .unwrap()
            .slot,
        -1
    );

    let c = serverbound::ChatCommand {
        command: "gamemode creative".to_string(),
    };
    rt(&c);
    assert_eq!(serverbound::ChatCommand::ID, 7);
    let signed = serverbound::ChatCommandSigned {
        command: "msg bob hi".to_string(),
        // timestamp, salt, zero argument signatures, last-seen update.
        signature_data: [vec![0; 16], vec![0], vec![0, 0, 0, 0], vec![0]].concat(),
    };
    rt_open(&signed);
    assert_eq!(serverbound::ChatCommandSigned::ID, 8);
}

/// Bytes of a creative-slot packet built by hand from the reference's write path
/// (`ItemStack.OPTIONAL_UNTRUSTED_STREAM_CODEC`): count, item, positive and negative component
/// counts, then per added component its type id and the length-prefixed value, then the ids of
/// the removed components.
fn creative_slot_bytes() -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&36i16.to_be_bytes()); // menu slot 36 = hotbar 0
    b.push(5); // count
    b.push(1); // item id
    b.push(2); // two components added
    b.push(1); // one removed
    // minecraft:max_stack_size (1) = VarInt 16, delimited by its byte length
    b.extend_from_slice(&[1, 1, 16]);
    // minecraft:repair_cost (19) = VarInt 300 (two bytes)
    b.extend_from_slice(&[19, 2, 0xAC, 0x02]);
    // minecraft:damage (3) removed
    b.push(3);
    b
}

#[test]
fn creative_slot_with_components() {
    let bytes = creative_slot_bytes();
    let p = serverbound::SetCreativeModeSlot::from_body(&bytes).unwrap();
    assert_eq!(p.slot, 36);
    let item = p.item.as_ref().unwrap();
    assert_eq!((item.item, item.count), (1, 5));
    assert_eq!(item.components, vec![(1, vec![16]), (19, vec![0xAC, 0x02])]);
    assert_eq!(item.removed, vec![3]);
    assert_eq!(p.to_body().unwrap(), bytes, "write path is byte-identical");
    rt(&p);
    assert_eq!(serverbound::SetCreativeModeSlot::ID, 57);

    // The stream stays in sync: a following value is read from the right offset.
    let mut r = Reader::new(&bytes);
    r.i16().unwrap();
    UntrustedItemStack::decode_optional(&mut r).unwrap();
    assert!(r.is_empty());
}

#[test]
fn creative_slot_plain_empty_and_malformed() {
    let plain = serverbound::SetCreativeModeSlot {
        slot: 44,
        item: Some(UntrustedItemStack {
            item: 1,
            count: 64,
            components: vec![],
            removed: vec![],
        }),
    };
    rt(&plain);
    assert_eq!(plain.to_body().unwrap(), vec![0, 44, 64, 1, 0, 0]);
    let empty = serverbound::SetCreativeModeSlot {
        slot: -1,
        item: None,
    };
    rt(&empty);
    assert_eq!(empty.to_body().unwrap(), vec![0xFF, 0xFF, 0]);
    // A negative count (VarInt -1) is the empty stack as well.
    let negative =
        serverbound::SetCreativeModeSlot::from_body(&[0, 9, 0xFF, 0xFF, 0xFF, 0xFF, 0x0F]).unwrap();
    assert_eq!(negative.item, None);

    // A component value claiming more bytes than the packet has, absurd counts, truncation.
    assert!(serverbound::SetCreativeModeSlot::from_body(&[0, 9, 1, 1, 1, 0, 1, 99, 1]).is_err());
    assert!(
        serverbound::SetCreativeModeSlot::from_body(&[0, 9, 1, 1, 0xFF, 0xFF, 0xFF, 0xFF, 0x07, 0])
            .is_err()
    );
    let bytes = creative_slot_bytes();
    for cut in 0..bytes.len() {
        assert!(
            serverbound::SetCreativeModeSlot::from_body(&bytes[..cut]).is_err(),
            "cut at {cut}"
        );
    }
}

#[test]
fn lp_vec3_and_new_packets_roundtrip() {
    use clientbound as c;
    use serverbound as s;

    // LpVec3 zero, small, and large (partial continuation) vectors.
    for (x, y, z) in [(0.0, 0.0, 0.0), (0.25, -0.5, 0.75), (5.0, -10.5, 2.25)] {
        let mut buf = Vec::new();
        encode_lp_vec3(x, y, z, &mut buf);
        let mut r = Reader::new(&buf);
        let (dx, dy, dz) = decode_lp_vec3(&mut r).unwrap();
        assert!(r.is_empty());
        assert!((dx - x).abs() < 0.01 && (dy - y).abs() < 0.01 && (dz - z).abs() < 0.01);
    }

    // ItemStack with all supported components.
    let rich = ItemStack {
        item: 42,
        count: 1,
        damage: 7,
        custom_name: Some(Component::from_legacy("§6Excalibur")),
        lore: vec![
            Component::from_legacy("§7Line 1"),
            Component::text("Line 2"),
        ],
        enchantments: vec![(1, 5), (3, 2)],
        stored_enchantments: Vec::new(),
        repair_cost: 0,
        unbreakable: true,
        container: vec![None, Some(ItemStack::new(42, 3))],
        charged_projectiles: vec![ItemStack::new(7, 1)],
        potion_contents: None,
        map_id: None,
        ..Default::default()
    };
    rt(&c::SetPlayerInventory {
        slot: 0,
        contents: Some(rich.clone()),
    });
    // Banner layers, dye colour, book contents and pot sherds travel as item components.
    let banner = ItemStack {
        item: 5,
        count: 1,
        banner_patterns: vec![(3, 14), (20, 0)],
        dyed_color: Some(0x00AB_CDEF),
        writable_book: Some(vec!["one".into(), String::new(), "three".into()]),
        written_book: Some(Box::new(WrittenBookWire {
            title: "Title".into(),
            author: "Author".into(),
            generation: 1,
            pages: vec![Component::text("p1"), Component::text("p2")],
            resolved: false,
        })),
        pot_decorations: Some([Some(10), None, Some(12), Some(13)]),
        ..Default::default()
    };
    rt(&c::SetPlayerInventory {
        slot: 1,
        contents: Some(banner),
    });
    rt(&c::OpenBook { hand: 1 });
    rt(&serverbound::EditBook {
        slot: 4,
        pages: vec!["a".into(), "b".into()],
        title: Some("Sign".into()),
    });
    rt(&serverbound::EditBook {
        slot: 0,
        pages: Vec::new(),
        title: None,
    });
    rt(&serverbound::SetBeacon {
        primary: Some(0),
        secondary: None,
    });
    rt(&c::SetEntityData {
        entity_id: 9,
        items: vec![
            (
                entity_data::SHARED_FLAGS,
                c::EntityDataValue::Byte(entity_data::FLAG_SNEAKING),
            ),
            (entity_data::POSE, c::EntityDataValue::Pose(pose::CROUCHING)),
            (
                entity_data::ITEM_STACK,
                c::EntityDataValue::ItemStack(Some(Box::new(rich.clone()))),
            ),
        ],
    });
    rt(&c::SetEntityMotion {
        entity_id: 4,
        dx: 0.0,
        dy: 0.0,
        dz: 0.0,
    });
    rt(&c::SetExperience {
        progress: 0.25,
        level: 31,
        total: 1000,
    });
    // Potion contents travel as an item component.
    let potion = ItemStack {
        item: 1271,
        count: 1,
        potion_contents: Some(Box::new(PotionContentsWire {
            potion: Some(14),
            custom_color: Some(0x123456),
            custom_effects: vec![(
                9,
                EffectDetails {
                    amplifier: 1,
                    duration: 200,
                    ambient: false,
                    show_particles: true,
                    show_icon: true,
                },
            )],
            custom_name: Some("brew".into()),
        })),
        ..ItemStack::default()
    };
    rt(&c::SetPlayerInventory {
        slot: 1,
        contents: Some(potion),
    });
    rt(&c::UpdateMobEffect {
        entity_id: 5,
        effect: 10,
        details: EffectDetails {
            amplifier: 2,
            duration: 1200,
            ambient: true,
            show_particles: false,
            show_icon: true,
        },
    });
    rt(&c::RemoveMobEffect {
        entity_id: 5,
        effect: 10,
    });
    rt(&c::ShowDialog {
        registered: Some(2),
        inline: None,
    });
    let mut compound = composter_nbt::Compound::new();
    compound.insert("type", composter_nbt::Tag::String("minecraft:notice".into()));
    rt(&c::ShowDialog {
        registered: None,
        inline: Some(composter_nbt::Tag::Compound(compound)),
    });
    rt(&c::LevelParticles {
        particle: particle_type::SWEEP_ATTACK,
        x: 1.5,
        y: 64.0,
        z: -2.5,
        dist: [0.0, 0.0, 1.0],
        max_speed: 0.0,
        count: 0,
        override_limiter: true,
        options: Vec::new(),
    });
    rt(&c::SetCamera { entity_id: 300 });
    rt(&c::Cooldown {
        group: Identifier::parse("minecraft:shield").unwrap(),
        ticks: 100,
    });
    rt(&c::UpdateAttributeModifiers {
        entity_id: 9,
        attributes: vec![(
            26,
            0.1,
            vec![(
                Identifier::parse("minecraft:enchantment.soul_speed/feet").unwrap(),
                0.0405,
                0,
            )],
        )],
    });
    let uuid = uuid::Uuid::from_u128(0x1234_5678_9abc_def0_1122_3344_5566_7788);
    let icon = c::WaypointIcon {
        style: Identifier::parse("minecraft:bowtie").unwrap(),
        color: Some([0xFF, 0x55, 0x55]),
    };
    for (operation, data) in [
        (
            c::WaypointOperation::Track,
            c::WaypointData::Vec3i { x: -300, y: 64, z: 70_000 },
        ),
        (c::WaypointOperation::Update, c::WaypointData::Chunk { x: -4, z: 17 }),
        (c::WaypointOperation::Track, c::WaypointData::Azimuth(-1.25)),
    ] {
        rt(&c::TrackedWaypoint {
            operation,
            id: c::WaypointId::Uuid(uuid),
            icon: icon.clone(),
            data,
        });
    }
    rt(&c::TrackedWaypoint {
        operation: c::WaypointOperation::Untrack,
        id: c::WaypointId::Name("home".into()),
        icon: c::WaypointIcon::null(),
        data: c::WaypointData::Empty,
    });
    // Wire layout: operation, `true` + UUID, style, `false` (no colour), type 0 (empty).
    let mut wire = Vec::new();
    c::TrackedWaypoint {
        operation: c::WaypointOperation::Untrack,
        id: c::WaypointId::Uuid(uuid),
        icon: c::WaypointIcon::null(),
        data: c::WaypointData::Empty,
    }
    .encode(&mut wire)
    .unwrap();
    assert_eq!(&wire[..2], &[1, 1]);
    assert_eq!(wire.len(), 1 + 1 + 16 + (1 + "minecraft:default".len()) + 1 + 1);
    rt(&c::UpdateAttributes {
        entity_id: 5,
        attributes: vec![(23, 28.0)],
    });
    rt(&c::SetHealth {
        health: 19.5,
        food: 18,
        saturation: 4.5,
    });
    rt(&c::PlayerCombatKill {
        player_id: 1,
        message: Component::text("Steve fell"),
    });
    rt(&c::Respawn {
        spawn: spawn(),
        data_to_keep: 0,
    });
    rt(&c::HurtAnimation {
        entity_id: 2,
        yaw: 0.0,
    });
    rt(&c::EntityEvent {
        entity_id: 2,
        event_id: entity_event::DEATH,
    });
    rt(&c::SetEquipment {
        entity_id: 2,
        slots: vec![
            (equipment_slot::MAINHAND, Some(rich.clone())),
            (equipment_slot::OFFHAND, None),
        ],
    });
    rt(&c::TakeItemEntity {
        item_id: 10,
        player_id: 1,
        amount: 3,
    });
    rt(&c::MerchantOffers {
        container_id: 2,
        offers: vec![
            c::WireTradeOffer {
                cost_a: c::TradeCost {
                    item: 12,
                    count: 20,
                    potion_contents: None,
                },
                result: Some(ItemStack::new(5, 1)),
                cost_b: Some(c::TradeCost {
                    item: 7,
                    count: 1,
                    potion_contents: Some(Box::new(PotionContentsWire {
                        potion: Some(0),
                        ..Default::default()
                    })),
                }),
                out_of_stock: false,
                uses: 3,
                max_uses: 16,
                xp: 2,
                special_price_diff: -4,
                price_multiplier: 0.05,
                demand: 6,
            },
            c::WireTradeOffer::default(),
        ],
        level: 3,
        xp: 77,
        show_progress: true,
        can_restock: true,
    });
    rt(&s::SelectTrade { item: 4 });
    rt(&c::OpenScreen {
        container_id: 1,
        menu_type: menu_type::MERCHANT,
        title: Component::text("Chest"),
    });
    rt(&c::ContainerSetContent {
        container_id: 1,
        state_id: 2,
        items: vec![Some(rich.clone()), None],
        carried_item: Some(ItemStack::new(1, 2)),
    });
    rt(&c::ContainerSetSlot {
        container_id: 1,
        state_id: 3,
        slot: 5,
        item: Some(ItemStack::new(1, 2)),
    });
    rt(&c::SetCursorItem {
        contents: Some(ItemStack::new(1, 2)),
    });
    rt(&c::ContainerClose { container_id: 1 });
    rt(&c::BlockDestruction {
        entity_id: 1,
        pos: BlockPos::new(1, 2, 3),
        progress: 5,
    });
    rt(&c::LevelEvent {
        event: level_event::PARTICLES_DESTROY_BLOCK,
        pos: BlockPos::new(1, 2, 3),
        data: 10,
        global: false,
    });
    rt(&c::BlockEntityData {
        pos: BlockPos::new(1, 2, 3),
        type_id: block_entity_type::SIGN,
        data: composter_nbt::Tag::Compound(
            composter_nbt::Compound::new().with("is_waxed", true).with(
                "front_text",
                composter_nbt::Compound::new()
                    .with("color", "red")
                    .with("has_glowing_text", false)
                    .with(
                        "messages",
                        composter_nbt::Tag::List(vec![
                            composter_nbt::Tag::String("Hello".into()),
                            composter_nbt::Tag::String(String::new()),
                            composter_nbt::Tag::String(String::new()),
                            composter_nbt::Tag::String(String::new()),
                        ]),
                    ),
            ),
        ),
    });
    rt(&c::OpenSignEditor {
        pos: BlockPos::new(-7, 64, 9),
        is_front_text: false,
    });
    rt(&c::BlockEvent {
        pos: BlockPos::new(1, 2, 3),
        b0: 1,
        b1: 1,
        block: block_id::CHEST,
    });
    rt(&c::SetTime {
        game_time: 100,
        clocks: vec![c::ClockUpdate {
            clock_id: 0,
            total_ticks: 6000,
            partial_tick: 0.0,
            rate: 1.0,
        }],
    });
    rt(&c::Sound {
        sound: Identifier::minecraft("entity.experience_orb.pickup"),
        fixed_range: None,
        source: 0,
        x: 8,
        y: 16,
        z: 24,
        volume: 1.0,
        pitch: 1.0,
        seed: 0,
    });
    rt(&c::SetActionBarText {
        text: Component::text("bar"),
    });
    rt(&c::SetTitleText {
        text: Component::text("title"),
    });
    rt(&c::SetSubtitleText {
        text: Component::text("sub"),
    });
    rt(&c::SetTitlesAnimation {
        fade_in: 10,
        stay: 70,
        fade_out: 20,
    });
    rt(&c::TabList {
        header: Component::text("head"),
        footer: Component::text("foot"),
    });
    rt(&c::SetObjective {
        name: "sb".into(),
        method: 0,
        display_name: Component::text("Board"),
        render_type: 0,
    });
    rt(&c::SetDisplayObjective {
        slot: 1,
        objective_name: "sb".into(),
    });
    rt(&c::SetScore {
        owner: "line0".into(),
        objective_name: "sb".into(),
        score: 10,
        display: Some(Component::text("Score")),
    });
    rt(&c::ResetScore {
        owner: "line0".into(),
        objective_name: Some("sb".into()),
    });
    rt(&c::Commands {
        nodes: vec![
            c::CommandNode::Root { children: vec![1] },
            c::CommandNode::Literal {
                name: "help".into(),
                executable: true,
                children: vec![2],
            },
            c::CommandNode::Argument {
                name: "args".into(),
                executable: true,
                children: vec![],
                parser: c::ArgumentParser::GreedyString,
                ask_server: true,
            },
        ],
        root_index: 0,
    });
    rt(&s::CommandSuggestion {
        id: 12,
        input: "/give Alice mine".into(),
    });
    rt(&c::AwardStats {
        stats: vec![(0, 5, 300), (8, 1, 2), (3, 77, 1)],
    });
    rt(&c::AwardStats { stats: Vec::new() });
    rt(&c::CommandSuggestions {
        id: 12,
        start: 12,
        length: 4,
        matches: vec![
            ("minecraft:stone".into(), None),
            ("minecraft:diamond".into(), Some(Component::text("Diamond"))),
        ],
    });

    rt(&s::Attack { entity_id: 5 });
    rt(&s::ClientCommand {
        action: client_command::PERFORM_RESPAWN,
    });
    rt(&s::ContainerClick {
        container_id: 1,
        state_id: 2,
        slot_num: 3,
        button_num: 0,
        mode: container_input::PICKUP,
        changed_slots: vec![
            (
                3,
                Some(HashedStack {
                    item: 1,
                    count: 5,
                    added_components: vec![(3, 12345)],
                    removed_components: vec![4],
                }),
            ),
            (4, None),
        ],
        carried_item: None,
    });
    rt(&s::ContainerClose { container_id: 1 });
    rt(&s::ContainerButtonClick {
        container_id: 3,
        button_id: 2,
    });
    rt(&s::SignUpdate {
        pos: BlockPos::new(4, 70, -2),
        is_front_text: true,
        lines: [
            "one".to_string(),
            String::new(),
            "\u{e9}t\u{e9}".to_string(),
            "x".repeat(384),
        ],
    });
    rt(&s::SetCommandBlock {
        pos: BlockPos::new(4, 70, -2),
        command: "say hi".to_string(),
        mode: 1,
        flags: 0b101,
    });
    rt(&s::RenameItem {
        name: "Excalibur".to_string(),
    });
    rt(&s::PlayerCommand {
        entity_id: 1,
        action: player_command::START_SPRINTING,
        data: 0,
    });
    rt(&s::PlaceRecipe {
        container_id: 3,
        recipe: 300,
        use_max_items: true,
    });
    rt(&s::RecipeBookChangeSettings {
        book: 2,
        open: true,
        filtering: false,
    });
    rt(&s::PlayerInput {
        flags: s::PlayerInput::SHIFT,
    });
    rt(&s::CustomClickAction {
        id: Identifier::minecraft("button"),
        payload: Some(composter_nbt::Tag::String("x".into())),
    });
    rt(&s::CustomClickAction {
        id: Identifier::minecraft("button"),
        payload: None,
    });
    rt(&s::UseItem {
        hand: hand::MAIN_HAND,
        sequence: 7,
        yaw: 0.0,
        pitch: 0.0,
    });
    rt(&s::MoveVehicle {
        x: 1.5,
        y: 64.0,
        z: -3.25,
        yaw: 90.0,
        pitch: 0.0,
        on_ground: true,
    });
    rt(&s::PaddleBoat {
        left: true,
        right: false,
    });
}

#[test]
fn vehicle_clientbound_packets_round_trip() {
    use clientbound as c;
    rt(&c::SetPassengers {
        vehicle: 10,
        passengers: vec![11, 12],
    });
    rt(&c::SetPassengers {
        vehicle: 10,
        passengers: Vec::new(),
    });
    rt(&c::SetEntityLink {
        source: 4,
        holder: 9,
    });
    rt(&c::MoveVehicle {
        x: 0.5,
        y: 70.0,
        z: 0.5,
        yaw: 45.0,
        pitch: 5.0,
    });
}

#[test]
fn advancement_packets_round_trip() {
    use clientbound::{
        AdvancementDisplay, PositionedAdvancement, SelectAdvancementsTab, UpdateAdvancements,
    };
    let translate = |key: &str| Tag::Compound(composter_nbt::Compound::new().with("translate", key));
    let mut icon = ItemStack::new(12, 1);
    icon.banner_patterns = vec![(3, 5)];
    let root = PositionedAdvancement {
        id: Identifier::minecraft("story/root"),
        parent: None,
        display: Some(AdvancementDisplay {
            title: translate("advancements.story.root.title"),
            description: translate("advancements.story.root.description"),
            icon,
            frame: 0,
            background: Some(Identifier::minecraft("gui/advancements/backgrounds/stone")),
            show_toast: false,
            hidden: false,
        }),
        requirements: vec![vec!["crafting_table".to_owned()]],
        sends_telemetry_event: true,
        x: 0.0,
        y: 1.5,
    };
    let child = PositionedAdvancement {
        id: Identifier::minecraft("story/mine_stone"),
        parent: Some(Identifier::minecraft("story/root")),
        display: Some(AdvancementDisplay {
            title: translate("t"),
            description: translate("d"),
            icon: ItemStack::new(7, 1),
            frame: 2,
            background: None,
            show_toast: true,
            hidden: true,
        }),
        requirements: vec![vec!["a".to_owned(), "b".to_owned()], vec!["c".to_owned()]],
        sends_telemetry_event: false,
        x: 1.0,
        y: 0.0,
    };
    let hidden_node = PositionedAdvancement {
        id: Identifier::minecraft("recipes/misc/stick"),
        parent: Some(Identifier::minecraft("recipes/root")),
        display: None,
        requirements: vec![vec!["has_the_recipe".to_owned()]],
        sends_telemetry_event: false,
        x: 0.0,
        y: 0.0,
    };
    rt(&UpdateAdvancements {
        reset: true,
        added: vec![root, child, hidden_node],
        removed: vec![Identifier::minecraft("nether/root")],
        progress: vec![
            (
                Identifier::minecraft("story/mine_stone"),
                vec![
                    ("a".to_owned(), Some(1_700_000_000_123)),
                    ("b".to_owned(), None),
                ],
            ),
            (Identifier::minecraft("end/root"), Vec::new()),
        ],
        show_advancements: true,
    });
    rt(&UpdateAdvancements {
        reset: false,
        added: Vec::new(),
        removed: Vec::new(),
        progress: Vec::new(),
        show_advancements: false,
    });
    rt(&SelectAdvancementsTab {
        tab: Some(Identifier::minecraft("story/root")),
    });
    rt(&SelectAdvancementsTab { tab: None });
    rt(&serverbound::SeenAdvancements::OpenedTab(
        Identifier::minecraft("nether/root"),
    ));
    rt(&serverbound::SeenAdvancements::ClosedScreen);
    // The empty update is a reset flag, three empty lists and the show flag.
    let body = UpdateAdvancements {
        reset: true,
        added: Vec::new(),
        removed: Vec::new(),
        progress: Vec::new(),
        show_advancements: true,
    }
    .to_body()
    .unwrap();
    assert_eq!(body, [1, 0, 0, 0, 1]);
    assert!(serverbound::SeenAdvancements::from_body(&[2]).is_err());
}

#[test]
fn ticking_server_data_and_combat_packets_round_trip() {
    use clientbound::{PlayerCombatEnd, PlayerCombatEnter, ServerData, TickingState, TickingStep};
    rt(&TickingState {
        tick_rate: 20.0,
        frozen: false,
    });
    rt(&TickingState {
        tick_rate: 0.5,
        frozen: true,
    });
    assert_eq!(
        TickingState {
            tick_rate: 20.0,
            frozen: true
        }
        .to_body()
        .unwrap(),
        [0x41, 0xa0, 0, 0, 1]
    );
    rt(&TickingStep { steps: 0 });
    rt(&TickingStep { steps: 300 });
    rt(&PlayerCombatEnter);
    assert!(PlayerCombatEnter.to_body().unwrap().is_empty());
    rt(&PlayerCombatEnd { duration: 123 });
    rt(&ServerData {
        motd: Component::text("A Rust Minecraft server"),
        icon: None,
    });
    rt(&ServerData {
        motd: Component::text("icon"),
        icon: Some(vec![0x89, b'P', b'N', b'G']),
    });
}

#[test]
fn tag_query_damage_event_and_sound_entity_round_trip() {
    use clientbound::{DamageEvent, RecipeBookSettings, SoundEntity, TagQuery};
    rt(&TagQuery {
        transaction_id: 7,
        tag: Some(Tag::Compound(Tag::compound().with("id", "minecraft:chest"))),
    });
    rt(&TagQuery {
        transaction_id: 0,
        tag: None,
    });
    // A missing tag is the bare END byte after the transaction id.
    assert_eq!(
        TagQuery {
            transaction_id: 3,
            tag: None
        }
        .to_body()
        .unwrap(),
        [3, 0]
    );
    rt(&DamageEvent {
        entity_id: 12,
        source_type: 31,
        cause_id: Some(4),
        direct_id: None,
        position: Some([1.5, 64.0, -2.25]),
    });
    rt(&DamageEvent {
        entity_id: 1,
        source_type: 0,
        cause_id: None,
        direct_id: None,
        position: None,
    });
    // Holder id `type + 1`, optional entity ids `id + 1` (0 for none) and no position.
    assert_eq!(
        DamageEvent {
            entity_id: 5,
            source_type: 9,
            cause_id: Some(2),
            direct_id: None,
            position: None
        }
        .to_body()
        .unwrap(),
        [5, 10, 3, 0, 0]
    );
    rt(&SoundEntity {
        sound: Identifier::minecraft("entity.pig.ambient"),
        fixed_range: None,
        source: 4,
        entity_id: 77,
        volume: 1.0,
        pitch: 0.9,
        seed: -5,
    });
    rt(&RecipeBookSettings {
        books: [(true, false), (false, true), (true, true), (false, false)],
    });
    rt(&clientbound::PlayerRotation {
        yaw: 90.0,
        relative_yaw: false,
        pitch: -10.0,
        relative_pitch: true,
    });
}

#[test]
fn chat_session_difficulty_and_query_requests_round_trip() {
    use serverbound::{
        BlockEntityTagQuery, BundleItemSelected, ChangeDifficulty, ChatAck, ChatSessionUpdate,
        EntityTagQuery, LockDifficulty, SetCommandMinecart, SpectatorAction,
    };
    rt(&ChatAck { offset: 0 });
    rt(&ChatAck { offset: 20 });
    rt(&ChatSessionUpdate {
        session_id: uuid::Uuid::from_u128(9),
        expires_at: 1_700_000_000_000,
        key: vec![1; 294],
        key_signature: vec![2; 512],
    });
    // The key is bounded to 512 bytes and the key signature to 4096.
    let mut oversized = Vec::new();
    oversized.put_uuid(&uuid::Uuid::nil());
    oversized.put_i64(0);
    oversized.put_varint(513);
    oversized.extend(std::iter::repeat_n(0, 513));
    oversized.put_varint(0);
    assert!(ChatSessionUpdate::from_body(&oversized).is_err());
    rt(&ChangeDifficulty { difficulty: 3 });
    assert_eq!(ChangeDifficulty { difficulty: 2 }.to_body().unwrap(), [2]);
    rt(&LockDifficulty { locked: true });
    rt(&SetCommandMinecart {
        entity_id: 300,
        command: "say hi".into(),
        track_output: true,
    });
    rt(&BlockEntityTagQuery {
        transaction_id: 2,
        pos: BlockPos::new(-3, 64, 9),
    });
    rt(&EntityTagQuery {
        transaction_id: 5,
        entity_id: 1234,
    });
    rt(&SpectatorAction { entity_id: None });
    rt(&SpectatorAction {
        entity_id: Some(41),
    });
    assert_eq!(SpectatorAction { entity_id: None }.to_body().unwrap(), [0]);
    assert_eq!(
        SpectatorAction { entity_id: Some(0) }.to_body().unwrap(),
        [1]
    );
    rt(&BundleItemSelected {
        slot_id: 36,
        selected_item_index: -1,
    });
    rt(&BundleItemSelected {
        slot_id: 9,
        selected_item_index: 3,
    });
    // Only -1 means "no selection"; other negative indices are malformed.
    assert!(BundleItemSelected::from_body(&[9, 0x7f]).is_ok());
    assert!(BundleItemSelected::from_body(&[9, 0xfe, 0xff, 0xff, 0xff, 0x0f]).is_err());
}

#[test]
fn structure_and_jigsaw_editor_packets_round_trip() {
    let pos = BlockPos::new(-5, 70, 9);
    let structure = serverbound::SetStructureBlock {
        pos,
        update_type: serverbound::structure_update::SAVE_AREA,
        mode: 0,
        name: "minecraft:house".into(),
        offset: [-48, 1, 48],
        size: [0, 5, 48],
        mirror: 2,
        rotation: 3,
        data: "meta".into(),
        integrity: 0.5,
        seed: -77,
        ignore_entities: true,
        show_air: false,
        show_bounding_box: true,
        strict: true,
    };
    rt(&structure);
    assert_eq!(serverbound::SetStructureBlock::ID, 60);
    // Values outside the vanilla limits are clamped on read.
    let mut wide = structure.clone();
    wide.offset = [100, -100, 7];
    wide.size = [-3, 120, 48];
    wide.integrity = 7.0;
    let decoded = serverbound::SetStructureBlock::from_body(&wide.to_body().unwrap()).unwrap();
    assert_eq!(decoded.offset, [48, -48, 7]);
    assert_eq!(decoded.size, [0, 48, 48]);
    assert_eq!(decoded.integrity, 1.0);

    rt(&serverbound::SetJigsawBlock {
        pos,
        name: Identifier::minecraft("bottom"),
        target: Identifier::minecraft("top"),
        pool: Identifier::minecraft("empty"),
        final_state: "minecraft:stone".into(),
        joint: "aligned".into(),
        selection_priority: 3,
        placement_priority: -2,
    });
    assert_eq!(serverbound::SetJigsawBlock::ID, 59);
    rt(&serverbound::JigsawGenerate {
        pos,
        levels: 7,
        keep_jigsaws: true,
    });
    assert_eq!(serverbound::JigsawGenerate::ID, 27);
}

#[test]
fn cloud_particle_metadata_roundtrip_preserves_following_fields() {
    use clientbound::{EntityDataValue, SetEntityData};
    for (kind, options) in [
        (28, vec![0xff, 0x12, 0x34, 0xff]),
        (21, vec![0xff, 1, 2, 3, 0x3f, 0x80, 0, 0]),
        (22, vec![0xff; 12]),
        (1, vec![0xc0, 1]),
        (57, vec![1, 1, 0, 0]),
        (58, vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 20]),
        (59, vec![0; 29]),
        (72, vec![]),
    ] {
        rt(&SetEntityData {
            entity_id: 11,
            items: vec![
                (entity_data::CLOUD_RADIUS, EntityDataValue::Float(3.0)),
                (entity_data::CLOUD_PARTICLE, EntityDataValue::Particle { kind, options }),
                (entity_data::CLOUD_WAITING, EntityDataValue::Boolean(true)),
            ],
        });
    }
}

#[test]
fn display_entity_data_roundtrip() {
    use clientbound::{EntityDataValue, SetEntityData};
    rt(&SetEntityData {
        entity_id: 12,
        items: vec![
            (11, EntityDataValue::Vector3([0.5, -1.0, 2.0])),
            (13, EntityDataValue::Quaternion([0.0, 0.0, 0.0, 1.0])),
            (23, EntityDataValue::Component(composter_nbt::Tag::String("hello".into()))),
        ],
    });
}

#[test]
fn ping_pong_and_game_rule_packets_round_trip() {
    rt(&serverbound::PingRequest { time: i64::MIN });
    rt(&serverbound::Pong { id: i32::MIN });
    rt(&serverbound::SetGameRule {
        entries: vec![(Identifier::minecraft("keep_inventory"), "true".into())],
    });
    rt(&clientbound::PlayPongResponse { time: i64::MAX });
    rt(&clientbound::Ping { id: -7 });
    rt(&serverbound::ConfigurationAcknowledged);
    rt(&clientbound::StartConfiguration);
    assert_eq!(clientbound::Ping::ID, 62);
    assert_eq!(serverbound::Pong::ID, 45);
    assert_eq!(clientbound::PlayPongResponse::ID, 63);
    assert_eq!(serverbound::PingRequest::ID, 38);
    assert_eq!(serverbound::ConfigurationAcknowledged::ID, 16);
    assert_eq!(clientbound::StartConfiguration::ID, 120);
}

#[test]
fn common_play_packets_round_trip() {
    let id = uuid::Uuid::from_u128(9);
    rt(&clientbound::ResourcePackPop { id: Some(id) });
    rt(&clientbound::ResourcePackPop { id: None });
    rt(&clientbound::CustomReportDetails {
        details: vec![("server".into(), "mcs".into())],
    });
    let too_many = clientbound::CustomReportDetails {
        details: (0..33).map(|i| (i.to_string(), String::new())).collect(),
    };
    assert!(too_many.to_body().is_err());
    rt(&clientbound::UpdateTags(
        crate::packets::configuration::clientbound::UpdateTags {
            registries: vec![crate::packets::configuration::clientbound::RegistryTags {
                registry: Identifier::minecraft("block"),
                tags: vec![],
            }],
        },
    ));
    assert_eq!(clientbound::UpdateTags::ID, 137);
}

#[test]
fn look_rotation_and_projectile_packets_round_trip() {
    rt(&clientbound::PlayerLookAt {
        from_eyes: true,
        x: 1.5,
        y: -2.0,
        z: 3.25,
        at_entity: None,
    });
    rt(&clientbound::PlayerLookAt {
        from_eyes: false,
        x: 1.5,
        y: -2.0,
        z: 3.25,
        at_entity: Some((77, true)),
    });
    // an anchor other than feet (0) and eyes (1) is refused
    let mut body = clientbound::PlayerLookAt {
        from_eyes: false,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        at_entity: None,
    }
    .to_body()
    .unwrap();
    body[0] = 2;
    assert!(clientbound::PlayerLookAt::from_body(&body).is_err());
    rt(&clientbound::PlayerRotation {
        yaw: 90.0,
        relative_yaw: false,
        pitch: -10.0,
        relative_pitch: true,
    });
    rt(&clientbound::ProjectilePower {
        entity_id: 12,
        power: 0.1,
    });
    assert_eq!(
        (
            clientbound::PlayerLookAt::ID,
            clientbound::PlayerRotation::ID,
            clientbound::ProjectilePower::ID
        ),
        (72, 74, 138)
    );
}

#[test]
fn entity_movement_packets_round_trip() {
    use clientbound::{DeltaStep, VecDelta};
    let linear = VecDelta::Linear {
        x: -32768,
        y: 0,
        z: 32767,
    };
    rt(&clientbound::MoveEntityPos {
        entity_id: 300,
        delta: linear.clone(),
        on_ground: true,
    });
    rt(&clientbound::MoveEntityPosRot {
        entity_id: 3,
        delta: linear,
        y_rot: -128,
        x_rot: 127,
        on_ground: false,
    });
    rt(&clientbound::MoveEntityPos {
        entity_id: 1,
        delta: VecDelta::Stepped(vec![
            DeltaStep {
                ticks: 1,
                x: 4096,
                y: 0,
                z: -1,
            },
            DeltaStep {
                ticks: 300,
                x: 0,
                y: 5,
                z: 0,
            },
        ]),
        on_ground: true,
    });
    rt(&clientbound::MoveEntityRot {
        entity_id: 5,
        y_rot: 64,
        x_rot: -64,
        on_ground: true,
    });
    // linear: varint id, varint properties (on ground), three shorts
    let body = clientbound::MoveEntityPos {
        entity_id: 1,
        delta: VecDelta::Linear { x: 1, y: 2, z: 3 },
        on_ground: true,
    }
    .to_body()
    .unwrap();
    assert_eq!(body, [1, 1, 0, 1, 0, 2, 0, 3]);
    // a step count that cannot fit in the remaining bytes is refused
    assert!(clientbound::MoveEntityPos::from_body(&[1, 0b1010, 0]).is_err());
    rt(&clientbound::TeleportEntity {
        entity_id: 9,
        x: 1.0,
        y: 2.0,
        z: 3.0,
        dx: 0.1,
        dy: 0.0,
        dz: -0.1,
        yaw: 45.0,
        pitch: 10.0,
        relatives: 0,
        on_ground: true,
    });
    rt(&clientbound::MoveMinecartAlongTrack {
        entity_id: 4,
        steps: vec![clientbound::MinecartStep {
            position: [1.0, 2.0, 3.0],
            movement: [0.0, 0.0, 0.5],
            y_rot: 10,
            x_rot: -3,
            weight: 1.0,
        }],
    });
    assert_eq!(
        (
            clientbound::MoveEntityPos::ID,
            clientbound::MoveEntityPosRot::ID,
            clientbound::MoveEntityRot::ID,
            clientbound::TeleportEntity::ID,
            clientbound::MoveMinecartAlongTrack::ID
        ),
        (54, 55, 57, 128, 56)
    );
}

#[test]
fn block_biome_and_ghost_recipe_packets_round_trip() {
    let update = clientbound::SectionBlocksUpdate {
        section_x: -3,
        section_y: -4,
        section_z: 1_000,
        changes: vec![(0x123, 1), (0xFFF, 30_000)],
    };
    rt(&update);
    // x takes the top 22 bits, z the middle 22 and y the low 20
    assert_eq!(
        update.packed_section(),
        ((-3i64 & 0x3F_FFFF) << 42) | ((1_000i64) << 20) | (-4i64 & 0xF_FFFF)
    );
    rt(&clientbound::ChunksBiomes {
        chunks: vec![(ChunkPos::new(-1, 2), vec![0, 0, 0, 1, 0])],
    });
    let big = clientbound::ChunksBiomes {
        chunks: vec![(ChunkPos::new(0, 0), vec![0; 2_097_153])],
    };
    assert!(big.to_body().is_err());
    rt_open(&clientbound::PlaceGhostRecipe {
        container_id: 3,
        display: vec![1, 2, 3],
    });
    assert_eq!(
        (
            clientbound::SectionBlocksUpdate::ID,
            clientbound::ChunksBiomes::ID,
            clientbound::PlaceGhostRecipe::ID
        ),
        (86, 13, 64)
    );
}

#[test]
fn player_chat_disguised_chat_and_delete_chat_round_trip() {
    let bound = clientbound::BoundChatType {
        chat_type: 0,
        name: Component::text("Steve"),
        target: None,
    };
    let unsigned = clientbound::PlayerChat {
        global_index: 3,
        sender: uuid::Uuid::from_u128(5),
        index: 0,
        signature: None,
        content: "hello".into(),
        timestamp: 1_700_000_000_000,
        salt: -7,
        last_seen: vec![],
        unsigned_content: None,
        filter_mask: clientbound::FilterMask::PassThrough,
        chat_type: bound.clone(),
    };
    rt(&unsigned);
    // a signed message with a remembered and a full signature, a filter and a target
    rt(&clientbound::PlayerChat {
        signature: Some(vec![7; 256]),
        last_seen: vec![
            clientbound::PackedSignature::Id(4),
            clientbound::PackedSignature::Full(vec![9; 256]),
        ],
        unsigned_content: Some(Component::text("shown instead")),
        filter_mask: clientbound::FilterMask::Partial(vec![0b101]),
        chat_type: clientbound::BoundChatType {
            chat_type: 2,
            name: Component::text("Alex"),
            target: Some(Component::text("Steve")),
        },
        ..unsigned.clone()
    });
    rt(&clientbound::PlayerChat {
        filter_mask: clientbound::FilterMask::FullyFiltered,
        ..unsigned.clone()
    });
    let wrong_size = clientbound::PlayerChat {
        signature: Some(vec![0; 3]),
        ..unsigned
    };
    assert!(wrong_size.to_body().is_err());
    rt(&clientbound::DisguisedChat {
        message: Component::text("hi"),
        chat_type: clientbound::BoundChatType {
            chat_type: 4,
            name: Component::text("Server"),
            target: None,
        },
    });
    rt(&clientbound::DeleteChat {
        signature: clientbound::PackedSignature::Id(12),
    });
    rt(&clientbound::DeleteChat {
        signature: clientbound::PackedSignature::Full(vec![1; 256]),
    });
    assert_eq!(clientbound::PlayerChat::ID, 66);
    assert_eq!(clientbound::DisguisedChat::ID, 33);
    assert_eq!(clientbound::DeleteChat::ID, 31);
}

// Reproduce with docs/parity/network/PositionPathProbe.java. The six byte
// strings come from 26.3's actual STREAM_CODECs, not local encoders.
#[test]
fn linear_and_stepped_position_path_vectors() {
    use clientbound as c;

    fn bytes(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }
    let absolute = [
        "11003ff80000000000004008000000000000bff000000000000042b40000c234000001",
        "1101013ff80000000000004008000000000000bff00000000000000142b40000c234000001",
        concat!(
            "1101023ff80000000000004008000000000000bff000000000000001",
            "400400000000000040100000000000003fd00000000000000242b40000c234000001"
        ),
    ];
    let relative = [
        "110118003000f000",
        "11030118003000f000",
        "11050118003000f00002100010001400",
    ];
    for (i, wire) in absolute.map(bytes).iter().enumerate() {
        let endpoint = c::EntityPositionSync::from_body(wire).unwrap();
        let expected = if i == 2 {
            (2.5, 4.0, 0.25)
        } else {
            (1.5, 3.0, -1.0)
        };
        assert_eq!((endpoint.x, endpoint.y, endpoint.z), expected);
        assert_eq!(
            (
                endpoint.entity_id,
                endpoint.yaw,
                endpoint.pitch,
                endpoint.on_ground
            ),
            (17, 90.0, -45.0, true)
        );
        if i == 0 {
            assert_eq!(endpoint.to_body().unwrap(), *wire);
            assert!(c::SteppedEntityPositionSync::from_body(wire).is_err());
        } else {
            let mut path = c::SteppedEntityPositionSync::from_body(wire).unwrap();
            assert_eq!(path.steps.len(), i);
            assert_eq!(path.steps.last().unwrap().ticks, i as i32);
            assert_eq!(path.to_body().unwrap(), *wire);
            rt(&path);
            path.steps[0].ticks = 0;
            assert!(path.to_body().is_err());
            path.steps.clear();
            assert!(path.to_body().is_err());
        }
        let wire = bytes(relative[i]);
        let delta = c::MoveEntityPos::from_body(&wire).unwrap();
        assert_eq!(delta.to_body().unwrap(), wire);
        match delta.delta {
            c::VecDelta::Linear { .. } => assert_eq!(i, 0),
            c::VecDelta::Stepped(v) => assert_eq!(v.len(), i),
        }
    }
    let mut bad = bytes(absolute[1]);
    bad[27] = 0;
    assert!(c::EntityPositionSync::from_body(&bad).is_err());
    bad[2] = 127;
    assert!(c::EntityPositionSync::from_body(&bad).is_err());
}
