use crate::batch::{BatchCodec, Compression, decode_plain, encode_plain};
use crate::codec::{BlockPos, ChunkPos, Reader, Vec2, Vec3, Writer};
use crate::ids::{self, PacketKind};
use crate::login::{self, Authentication, ChainKind};
use crate::packets::*;
use crate::version::{LoginRefusal, ProtocolVersion};
use composter_nbt::{Compound, Tag};
use uuid::Uuid;

const V2225: ProtocolVersion = ProtocolVersion::V2225;
const V2259: ProtocolVersion = ProtocolVersion::V2259;

#[test]
fn camera_assist_wire_layout() {
    for v in [V2225, V2259] {
        // Varuint packet id 316, empty preset, three LE floats, two byte enums, bool.
        let bytes = [0xbc, 2, 0, 0, 0, 0x20, 0x41, 0, 0, 0xb4, 0x42, 0, 0, 0x80, 0x41, 1, 0, 0];
        let expected: Packet = CameraAimAssist {
            preset: String::new(),
            view_angle: Vec2 { x: 10.0, y: 90.0 },
            distance: 16.0,
            mode: AimAssistMode::Distance,
            action: AimAssistAction::Set,
            debug_render: false,
        }.into();
        assert_eq!(expected.encode(v).unwrap(), bytes);
        assert_eq!(Packet::decode(&bytes, v).unwrap().1, expected);
        for index in [15, 16] {
            let mut invalid = bytes;
            invalid[index] = 2;
            assert!(Packet::decode(&invalid, v).is_err());
        }
    }
}

#[test]
fn client_camera_and_inline_assist_wire_layout() {
    for v in [V2225, V2259] {
        let request: Packet = ClientCameraAimAssist {
            camera_preset_id: "a:b".into(),
            action: ClientAimAssistAction::SetFromCameraPreset,
            allow_aim_assist: true,
        }.into();
        // ID 321, camera name, action and local allowance. Never accept a missing allowance.
        let bytes = [0xc1, 2, 3, b'a', b':', b'b', 0, 1];
        assert_eq!(request.encode(v).unwrap(), bytes);
        assert_eq!(Packet::decode(&bytes, v).unwrap().1, request);
        assert!(Packet::decode(&bytes[..7], v).is_err());
        for position in [6, 7] {
            let mut bad = bytes;
            bad[position] = 2;
            assert!(Packet::decode(&bad, v).is_err());
        }
        let preset: Packet = CameraPresets {
            presets: vec![CameraPreset {
                name: "a".into(), parent: "b".into(),
                aim_assist: Some(CameraPresetAssist {
                    preset_id: None,
                    mode: AimAssistMode::Distance, view_angle: Vec2 { x: 10.0, y: 90.0 },
                    distance: 16.0,
                }),
            }],
        }.into();
        let mut wire = vec![0xc6, 1, 1, 1, b'a', 1, b'b'];
        wire.extend([0; 18]); // indices 2..19
        wire.extend([1, 0, 1, 1, 1]); // inline assist, no asset, mode distance, angle present
        wire.extend([0, 0, 0x20, 0x41, 0, 0, 0xb4, 0x42, 1, 0, 0, 0x80, 0x41]);
        wire.extend([0; 3]); // control scheme, inherited rotation, starting rotation
        assert_eq!(preset.encode(v).unwrap(), wire);
        assert_eq!(Packet::decode(&wire, v).unwrap().1, preset);
    }
}

#[test]
fn camera_registry_and_priority_have_independent_wire_vectors() {
    for v in [V2225, V2259] {
        let packet: Packet = CameraAimAssistPresets {
            categories: vec![AssistCategory {
                name: "a".into(),
                entities: vec![("x:y".into(), 50)],
                block_default: Some(0),
                ..Default::default()
            }],
            presets: vec![AssistPreset {
                identifier: "p:q".into(),
                default_category: Some("a".into()),
                ..Default::default()
            }],
            operation: AssistOperation::Set,
        }.into();
        let mut wire = vec![
            0xc0, 2, 1, 1, b'a', 1, 3, b'x', b':', b'y', 50, 0, 0, 0,
            0, 0, 0, 0, 1, 0, 0, 0, 0, // block, tag, family, no entity default, block default
            1, 3, b'p', b':', b'q', 0, 0, 0, 0, 0, 0, // exclusions, liquid, item settings
            1, 1, b'a', 0, 0, // default, no hand category, Set
        ];
        assert_eq!(packet.encode(v).unwrap(), wire);
        assert_eq!(Packet::decode(&wire, v).unwrap().1, packet);
        wire[10] = 101;
        assert!(Packet::decode(&wire, v).is_err());
        wire[10] = 50;
        *wire.last_mut().unwrap() = 2;
        assert!(Packet::decode(&wire, v).is_err());
        let update: Packet = CameraAimAssistActorPriority {
            entries: vec![AssistActorPriority { preset: 1, category: 2, actor: 257, priority: 100 }],
        }.into();
        let row = [0xd3, 2, 1, 1,0,0,0, 2,0,0,0, 1,1,0,0, 100,0,0,0];
        assert_eq!(update.encode(v).unwrap(), row);
        assert_eq!(Packet::decode(&row, v).unwrap().1, update);
        assert!(Packet::decode(&row[..18], v).is_err());
    }
}

#[test]
fn lodestone_packet_wire_layout() {
    for v in [V2225, V2259] {
        // Unsigned packet header; action byte; zig-zag 129; empty network-LE compound.
        let request: Packet = PositionTrackingDBClientRequest { action: 0, tracking_id: 129 }.into();
        let response: Packet = PositionTrackingDBServerBroadcast {
            action: 2, tracking_id: 129, payload: Compound::new(),
        }.into();
        assert_eq!(request.encode(v).unwrap(), [0x9a, 1, 0, 0x82, 2]);
        assert_eq!(response.encode(v).unwrap(), [0x99, 1, 2, 0x82, 2, 10, 0, 0]);
    }
}

fn uuid(n: u8) -> Uuid {
    Uuid::from_bytes([n; 16])
}

fn sample_skin() -> Skin {
    Skin {
        skin_id: "skin-1".into(),
        resource_patch: br#"{"geometry":{"default":"geometry.humanoid.custom"}}"#.to_vec(),
        image_width: 2,
        image_height: 2,
        image_data: vec![255; 16],
        animations: vec![SkinAnimation {
            image_width: 1,
            image_height: 1,
            image_data: vec![1, 2, 3, 4],
            animation_type: 1,
            frame_count: 2.5f32.to_bits(),
            expression_type: 0,
        }],
        cape_width: 0,
        cape_height: 0,
        cape_data: vec![],
        geometry: b"{}".to_vec(),
        geometry_engine_version: b"1.14.0".to_vec(),
        animation_data: vec![],
        cape_id: "cape".into(),
        full_id: "skin-1cape".into(),
        arm_size: 1,
        colour: 0xff12_3456,
        persona_pieces: vec![PersonaPiece {
            piece_id: "piece".into(),
            piece_type: 3,
            pack_id: uuid(7),
            default: true,
            product_id: String::new(),
        }],
        piece_tints: vec![PersonaTint {
            piece_type: "hair".into(),
            colours: [1, 2, 3, 4],
        }],
        premium: false,
        persona: true,
        cape_on_classic: false,
        primary_user: true,
        override_appearance: false,
        trusted: Some(true),
        profile_hash: "hash".into(),
    }
}

fn sample_metadata() -> EntityMetadata {
    let mut m = EntityMetadata::new();
    m.set_flag(entity_flag::SNEAKING, true);
    m.set(entity_data::NAME, MetadataValue::String("Steve".into()));
    m.set(entity_data::SCALE, MetadataValue::Float(1.0));
    m.set(entity_data::AIR_SUPPLY, MetadataValue::Short(-19));
    m.set(entity_data::AIR_SUPPLY_MAX, MetadataValue::Short(300));
    m.set(entity_data::VARIANT, MetadataValue::Int(-3));
    m.set(100, MetadataValue::Byte(1));
    m.set(101, MetadataValue::BlockPos(BlockPos { x: 1, y: -2, z: 3 }));
    m.set(102, MetadataValue::Vec3(Vec3::new(1.0, 2.0, 3.0)));
    m.set(
        103,
        MetadataValue::Nbt(Compound::new().with("a", Tag::Int(1))),
    );
    m
}

fn sample_item() -> ItemInstance {
    ItemInstance {
        network_id: 5,
        count: 3,
        metadata: 1,
        stack_network_id: Some(9),
        block_runtime_id: 0xdead,
        extra: ItemExtra::from_data(&ItemExtraData {
            nbt: Some(Compound::new().with("Damage", Tag::Int(4))),
            can_place_on: vec!["minecraft:stone".into()],
            can_break: vec![],
            blocking_tick: None,
        })
        .unwrap(),
    }
}

fn sample_ability() -> AbilityData {
    AbilityData::base(1, ability::SURVIVAL | ability::MAY_FLY)
}

/// One sample of every packet kind that exists in `version`.
fn samples(version: ProtocolVersion) -> Vec<Packet> {
    let mut v: Vec<Packet> = vec![
        RequestNetworkSettings {
            client_protocol: 2225,
        }
        .into(),
        NetworkSettings::new(Compression::Flate, 256).into(),
        Login {
            client_protocol: 2225,
            connection_request: vec![1, 2, 3],
        }
        .into(),
        PlayStatus {
            status: play_status::PLAYER_SPAWN,
        }
        .into(),
        ServerToClientHandshake {
            jwt: b"a.b.c".to_vec(),
        }
        .into(),
        ClientToServerHandshake.into(),
        Disconnect::new(disconnect_reason::KICKED, "bye").into(),
        ResourcePacksInfo {
            texture_pack_required: true,
            world_template_uuid: uuid(1),
            world_template_version: "1.0".into(),
            texture_packs: vec![TexturePackInfo {
                uuid: uuid(2),
                version: "1.2.3".into(),
                size: 1234,
                content_key: "key".into(),
                sub_pack_name: "sub".into(),
                content_identity: "id".into(),
                has_scripts: true,
                addon_pack: false,
                rtx_enabled: true,
                download_url: "https://example.invalid".into(),
            }],
            ..ResourcePacksInfo::default()
        }
        .into(),
        ResourcePackStack {
            texture_pack_required: false,
            texture_packs: vec![StackResourcePack {
                uuid: "u".into(),
                version: "1".into(),
                sub_pack_name: String::new(),
            }],
            base_game_version: version.game_version().into(),
            experiments: vec![Experiment {
                name: "cameras".into(),
                enabled: true,
            }],
            experiments_previously_toggled: false,
            editor_pack_types: editor_pack::CORE,
        }
        .into(),
        ResourcePackClientResponse {
            response: PackResponse::SendPacks,
            packs_to_download: vec!["a_1".into()],
        }
        .into(),
        ResourcePackDataInfo {
            uuid: "a_1".into(),
            chunk_size: 128 * 1024,
            chunk_count: 1,
            size: 4,
            sha256: vec![0x42; 32],
            premium: false,
            pack_type: 6,
        }.into(),
        ResourcePackChunkRequest { uuid: "a_1".into(), chunk_index: 0 }.into(),
        ResourcePackChunkData {
            uuid: "a_1".into(),
            chunk_index: 0,
            data_offset: 0,
            data: vec![1, 2, 3, 4],
        }.into(),
        SetPlayerFurnaceOptions { furnace_type: 2, left_tab: 4, filtering: true, layout: 1 }.into(),
        GuiDataPickItem { item_name: "Stone".into(), item_effects: String::new(), hotbar_slot: 2 }.into(),
        Text::chat("Steve", "hello").into(),
        Text {
            text_type: text_type::POPUP,
            message: "popup".into(),
            parameters: vec!["x".into(), "y".into()],
            queue: version.at_least(V2259),
            filtered_message: Some("f".into()),
            ..Text::default()
        }
        .into(),
        BlockPickRequest {
            position: BlockPos { x: -2, y: -3, z: 4 },
            include_data: true,
            hotbar_slot: 2,
        }
        .into(),
        BookEdit {
            slot: 2,
            action: BookEditAction::ReplacePage {
                page: 1,
                text: "page".into(),
                photo: String::new(),
            },
        }
        .into(),
        CommandBlockUpdate {
            block: Some(CommandBlockTarget {
                position: BlockPos { x: 1, y: 2, z: 3 },
                mode: 1,
                redstone: false,
                conditional: true,
            }),
            minecart: 0,
            command: "say hi".into(),
            last_output: "out".into(),
            name: "@".into(),
            filtered_name: String::new(),
            track_output: true,
            tick_delay: 0,
            execute_on_first_tick: true,
        }
        .into(),
        LecternUpdate {
            page: 1,
            total_pages: 3,
            position: BlockPos { x: 1, y: 2, z: 3 },
        }
        .into(),
        ActorPickRequest {
            entity_id: 4096,
            hotbar_slot: 8,
            include_data: false,
        }
        .into(),
        GameRulesChanged {
            rules: vec![GameRule::bool("dodaylightcycle", false)],
        }
        .into(),
        SetDifficulty { difficulty: 3 }.into(),
        BossEvent {
            boss_unique_id: 77,
            kind: BossEventKind::Show {
                name: "Ender Dragon".into(),
                percent: 1.0,
                darken: 0,
                color: 0,
                overlay: 0,
            },
        }
        .into(),
        BossEvent {
            boss_unique_id: 77,
            kind: BossEventKind::RegisterPlayer(1),
        }
        .into(),
        BossEvent {
            boss_unique_id: 77,
            kind: BossEventKind::Percent(0.25),
        }
        .into(),
        BossEvent {
            boss_unique_id: 77,
            kind: BossEventKind::Hide,
        }
        .into(),
        RemoveObjective {
            objective_name: "kills".into(),
        }
        .into(),
        SetDisplayObjective {
            display_slot: "sidebar".into(),
            objective_name: "kills".into(),
            display_name: "Kills".into(),
            criteria_name: "dummy".into(),
            sort_order: 1,
        }
        .into(),
        SetScore {
            action_type: 0,
            entries: vec![ScoreEntry {
                scoreboard_id: 1,
                objective_name: "kills".into(),
                score: 3,
                custom_name: "alice".into(),
                identity: None,
            }],
        }
        .into(),
        ChangeDimension {
            dimension: 1,
            position: Vec3 {
                x: 12.5,
                y: 40.0,
                z: -3.0,
            },
            respawn: false,
            loading_screen_id: Some(7),
        }
        .into(),
        UnlockedRecipes {
            action: UnlockedRecipes::ADD,
            recipes: vec!["minecraft:oak_planks".into()],
        }
        .into(),
        ContainerSetData {
            window_id: 1,
            property: 2,
            value: 47,
        }
        .into(),
        MobEffect {
            entity_runtime_id: 3,
            event: MobEffect::ADD,
            effect_id: 10,
            amplifier: 1,
            particles: true,
            duration: 100,
            tick: 0,
            ambient: true,
        }
        .into(),
        SetSpawnPosition {
            kind: 1,
            position: BlockPos { x: -2, y: -3, z: 4 },
            dimension: 0,
            spawn: BlockPos { x: -2, y: -3, z: 4 },
        }
        .into(),
        SetTime { time: 6000 }.into(),
        PlayerStartItemCooldown {
            category: "shield".to_owned(),
            ticks: 100,
        }
        .into(),
        StartGame::builder(1)
            .world_name("test")
            .flat_world()
            .game_rule(GameRule::bool("showcoordinates", true))
            .build(version)
            .into(),
        AddPlayer {
            uuid: uuid(3),
            username: "Alex".into(),
            entity_runtime_id: 2,
            platform_chat_id: String::new(),
            position: Vec3::new(1.0, 65.62, 3.0),
            velocity: Vec3::default(),
            pitch: 10.0,
            yaw: 20.0,
            head_yaw: 30.0,
            held_item: sample_item(),
            game_type: 1,
            metadata: sample_metadata(),
            properties: EntityProperties {
                ints: vec![(1, -1)],
                floats: vec![(2, 0.5)],
            },
            abilities: sample_ability(),
            links: vec![EntityLink {
                ridden_entity_unique_id: 5,
                rider_entity_unique_id: 6,
                link_type: 1,
                immediate: true,
                rider_initiated: false,
                vehicle_angular_velocity: 0.5,
            }],
            device_id: "dev".into(),
            build_platform: 7,
        }
        .into(),
        RemoveActor {
            entity_unique_id: -5,
        }
        .into(),
        MoveActorAbsolute {
            entity_runtime_id: 2,
            flags: move_actor_flags::ON_GROUND,
            position: Vec3::new(1.0, 2.0, 3.0),
            pitch: 0.0,
            yaw: 90.0,
            head_yaw: 180.0,
        }
        .into(),
        MovePlayer {
            entity_runtime_id: 1,
            position: Vec3::new(1.0, 2.0, 3.0),
            pitch: 1.0,
            yaw: 2.0,
            head_yaw: 3.0,
            mode: move_mode::TELEPORT,
            on_ground: true,
            ridden_entity_runtime_id: 0,
            teleport: Some(TeleportData {
                cause: 2,
                source_entity_type: 1,
            }),
            tick: 99,
        }
        .into(),
        UpdateBlock {
            position: BlockPos { x: -1, y: 64, z: 5 },
            block_runtime_id: 0xfedc_ba98,
            flags: block_update_flags::DEFAULT,
            layer: 0,
        }
        .into(),
        UpdateAttributes {
            entity_runtime_id: 1,
            attributes: vec![Attribute::new("minecraft:movement", 0.0, 3.4e38, 0.1, 0.1)],
            tick: 5,
        }
        .into(),
        SetActorData {
            entity_runtime_id: 2,
            metadata: sample_metadata(),
            properties: EntityProperties::default(),
            tick: 6,
        }
        .into(),
        Animate {
            action: animate_action::SWING_ARM,
            entity_runtime_id: 2,
            data: 0.0,
            swing_source: Some("attack".into()),
            hand: 0,
        }
        .into(),
        LevelSoundEvent {
            sound: "attack".into(), position: Vec3::new(1.0, 64.0, -3.0), extra_data: -1,
            entity_type: "minecraft:player".into(), baby: false, global: false,
            entity_unique_id: 0, fire_at_position: None,
        }.into(),
        Animate {
            action: animate_action::CRITICAL_HIT,
            entity_runtime_id: 42,
            data: 55.0,
            swing_source: None,
            hand: 0,
        }.into(),
        Animate {
            action: animate_action::MAGIC_CRITICAL_HIT,
            entity_runtime_id: 42,
            data: 15.0,
            swing_source: None,
            hand: 0,
        }.into(),
        LevelChunk {
            position: ChunkPos { x: -2, z: 3 },
            dimension: 0,
            sub_chunk_count: 0,
            sub_chunk_limit: Some(7),
            cache_enabled: true,
            blob_hashes: vec![1, u64::MAX],
            payload: vec![1, 2, 3],
            client_biome_update: true,
        }
        .into(),
        PlayerList::add(vec![PlayerListAdd {
            uuid: uuid(3),
            entity_unique_id: 2,
            username: "Alex".into(),
            xuid: "2535".into(),
            playfab_id: "pf".into(),
            platform_chat_id: String::new(),
            build_platform: 7,
            skin: sample_skin(),
            teacher: false,
            host: false,
            sub_client: false,
            colour: 0xffff_ffff,
        }])
        .into(),
        PlayerSkin {
            uuid: uuid(3),
            skin: sample_skin(),
            new_name: "new".into(),
            old_name: "old".into(),
        }
        .into(),
        RequestChunkRadius {
            radius: 12,
            max_radius: 12,
        }
        .into(),
        ChunkRadiusUpdated { radius: 8 }.into(),
        SetLocalPlayerAsInitialised {
            entity_runtime_id: 1,
        }
        .into(),
        AvailableActorIdentifiers::from_identifiers(["minecraft:player", "minecraft:item"]).into(),
        NetworkChunkPublisherUpdate {
            position: BlockPos { x: 0, y: 64, z: 0 },
            radius: 128,
            saved_chunks: vec![ChunkPos { x: 1, z: -1 }],
        }
        .into(),
        BiomeDefinitionList {
            definitions: vec![BiomeDefinition {
                name_index: 0,
                biome_id: -1,
                temperature: 0.8,
                downfall: 0.4,
                foliage_snow: 0.0,
                depth: 0.125,
                scale: 0.05,
                map_water_colour: -0x5a_0b0b,
                rain: true,
                tags: Some(vec![1, 2]),
            }],
            string_list: vec!["plains".into(), "animal".into(), "overworld".into()],
        }
        .into(),
        ClientCacheStatus { enabled: false }.into(),
        PlayerAuthInput {
            pitch: 1.0,
            yaw: 2.0,
            position: Vec3::new(0.5, 65.62, 0.5),
            move_vector: Vec2 { x: 0.0, y: 1.0 },
            head_yaw: 2.0,
            input_flags: InputFlags::new()
                .with(input_flag::UP)
                .with(input_flag::PERFORM_BLOCK_ACTIONS)
                .with(input_flag::HANDLED_TELEPORT),
            input_mode: 1,
            play_mode: 0,
            interaction_model: 1,
            interact_pitch: 1.0,
            interact_yaw: 2.0,
            tick: 1234,
            delta: Vec3::new(0.0, -0.08, 0.1),
            item_interaction: Some(UseItemTransactionData {
                legacy_request_id: 0,
                legacy_set_item_slots: Some(vec![LegacySetItemSlot {
                    container_id: 1,
                    slots: vec![2],
                }]),
                actions: vec![InventoryAction {
                    source_type: 0,
                    window_id: Some(-1),
                    source_flags: Some(2),
                    slot: 3,
                    old_item: ItemInstance::AIR,
                    new_item: sample_item(),
                }],
                action_type: 0,
                trigger_type: 1,
                block_position: BlockPos { x: 1, y: 2, z: 3 },
                block_face: 1,
                hotbar_slot: 4,
                hand: 0,
                held_item: sample_item(),
                position: Vec3::new(1.0, 2.0, 3.0),
                clicked_position: Vec3::new(0.5, 0.5, 0.5),
                block_runtime_id: 77,
                client_prediction: 1,
                client_cooldown_state: 0,
            }),
            item_stack_request: None,
            block_actions: Some(vec![PlayerBlockAction {
                action: player_action::START_BREAK,
                position: BlockPos { x: 1, y: 2, z: 3 },
                face: 1,
            }]),
            vehicle_rotation: Some(Vec2 { x: 1.0, y: 2.0 }),
            client_predicted_vehicle: Some(-4),
            analogue_move_vector: Vec2 { x: 0.0, y: 1.0 },
            camera_orientation: Vec3::new(0.0, 0.0, 1.0),
            raw_move_vector: Vec2 { x: 0.0, y: 1.0 },
        }
        .into(),
        CraftingData {
            clear_recipes: true,
            ..CraftingData::default()
        }
        .into(),
        CreativeContent {
            groups: vec![CreativeGroup {
                category: 1,
                name: "itemGroup.name.planks".into(),
                icon: ItemStack {
                    network_id: 5,
                    count: 1,
                    metadata: 0,
                    block_runtime_id: -7,
                    extra: ItemExtra::standard(),
                },
            }],
            items: vec![CreativeItem {
                creative_item_network_id: 1,
                item: ItemStack {
                    network_id: 5,
                    count: 1,
                    metadata: 2,
                    block_runtime_id: 12,
                    extra: ItemExtra::standard(),
                },
                group_index: 0,
            }],
        }
        .into(),
        CorrectPlayerMovePrediction {
            prediction_type: 0,
            position: Vec3::new(1.0, 2.0, 3.0),
            delta: Vec3::new(0.0, -0.1, 0.0),
            rotation: Vec2 { x: 1.0, y: 2.0 },
            vehicle_angular_velocity: Some(0.25),
            on_ground: true,
            tick: 8,
        }
        .into(),
        ItemRegistry {
            items: vec![ItemEntry {
                name: "minecraft:stick".into(),
                runtime_id: -12,
                component_based: false,
                version: 1,
                data: Compound::new().with("k", Tag::String("v".into())),
            }],
        }
        .into(),
        DimensionData {
            definitions: vec![DimensionDefinition {
                name: "minecraft:overworld".into(),
                minimum_y: -64,
                height_range: 384,
                generator: 1,
                dimension_type: 0,
                pack_id: uuid(0),
                default_biome: "plains".into(),
                cloud_height: 192,
                render_clouds: true,
            }],
        }
        .into(),
        JigsawStructureData::empty().into(),
        VoxelShapes {
            shapes: vec![VoxelShape {
                x_size: 1,
                y_size: 1,
                z_size: 1,
                storage: vec![1],
                x_coordinates: vec![0.0, 1.0],
                y_coordinates: vec![0.0, 1.0],
                z_coordinates: vec![0.0, 1.0],
            }],
            names: vec![VoxelShapeName {
                name: "block".into(),
                id: 0,
            }],
            custom_shape_count: 1,
        }
        .into(),
        UpdateAbilities {
            data: sample_ability(),
        }
        .into(),
        AddActor {
            entity_unique_id: 41,
            entity_runtime_id: 41,
            entity_type: "minecraft:chicken".into(),
            position: Vec3::new(1.5, 64.0, -2.5),
            velocity: Vec3::new(0.1, 0.2, -0.1),
            pitch: 0.0,
            yaw: 30.0,
            head_yaw: 31.0,
            body_yaw: 32.0,
            attributes: vec![ActorAttribute {
                name: "minecraft:health".into(),
                min: 0.0,
                value: 4.0,
                max: 4.0,
            }],
            metadata: sample_metadata(),
            properties: EntityProperties {
                ints: vec![(0, 2)],
                floats: Vec::new(),
            },
            links: Vec::new(),
        }
        .into(),
        AddItemActor {
            entity_unique_id: 42,
            entity_runtime_id: 42,
            item: ItemInstance::AIR,
            position: Vec3::new(1.5, 64.0, -2.5),
            velocity: Vec3::new(0.1, 0.2, -0.1),
            metadata: EntityMetadata::new(),
            from_fishing: false,
        }
        .into(),
        AddPainting {
            entity_unique_id: 77,
            entity_runtime_id: 77,
            position: Vec3::new(3.0, 65.0, -4.0),
            direction: 2,
            title: "Kebab".to_string(),
        }
        .into(),
        ClientBoundMapItemData {
            map_id: 5,
            dimension: 0,
            locked: false,
            origin: BlockPos {
                x: 64,
                y: 0,
                z: -64,
            },
            maps_included_in: None,
            scale: Some(1),
            tracked_objects: None,
            decorations: Some(vec![MapDecoration {
                kind: map_decoration::FRAME,
                rotation: 4,
                x: 10,
                y: 20,
                label: String::new(),
                colour: 0xff00_ff00,
            }]),
            width: Some(2),
            height: Some(2),
            x_offset: Some(1),
            y_offset: Some(3),
            pixels: Some(vec![0xff11_2233, 0xff44_5566, 0xff77_8899, 0xffaa_bbcc]),
        }
        .into(),
        PositionTrackingDBClientRequest { action: 0, tracking_id: 129 }.into(),
        PositionTrackingDBServerBroadcast {
            action: 0,
            tracking_id: 129,
            payload: Compound::new().with("pos", Tag::List(vec![Tag::Int(-42), Tag::Int(70), Tag::Int(12)])),
        }.into(),
        MapCreateLockedCopy { original_map_id: 1, new_map_id: 12345 }.into(),
        CurrentStructureFeature { feature: "minecraft:igloo".to_owned() }.into(),
        MapInfoRequest {
            map_id: 5,
            client_pixels: vec![PixelRequest {
                colour: [1, 2, 3, 255],
                index: 9,
            }],
        }
        .into(),
        TakeItemActor {
            item_entity_runtime_id: 42,
            taker_entity_runtime_id: 7,
        }
        .into(),
        LevelEvent {
            event_type: level_event::PARTICLE_DESTROY_BLOCK,
            position: Vec3::new(10.5, 64.5, -3.5),
            data: 12345,
        }
        .into(),
        LevelEventGeneric {
            event_type: level_event::SCULK_CHARGE,
            data: Compound::new().with("x", 3).with("y", -60).with("z", 0)
                .with("charge", Tag::Short(2)).with("facing", Tag::Short(17)),
        }.into(),
        StructureTemplateDataRequest {
            name: "test:hut".into(), position: BlockPos { x: 3, y: -60, z: 1 },
            settings: StructureSettings { integrity: 1.0, ..Default::default() },
            operation: 3,
        }.into(),
        StructureTemplateDataResponse {
            name: "test:hut".into(), response_type: 2,
            template: Some(Compound::new().with("size", Tag::List(vec![1.into(), 2.into(), 3.into()]))),
        }.into(),
        StructureTemplateDataResponse {
            name: "missing".into(), response_type: 1, template: None,
        }.into(),
        StructureBlockUpdate {
            position: BlockPos { x: 1, y: -60, z: -2 },
            name: "a".into(),
            filtered_name: Some("b".into()),
            metadata: String::new(),
            include_players: false,
            show_bounds: true,
            mode: 2,
            settings: StructureSettings {
                palette: "p".into(),
                ignore_entities: true,
                ignore_blocks: false,
                allow_non_ticking: false,
                size: BlockPos { x: 1, y: 2, z: 3 },
                offset: BlockPos { x: -1, y: 0, z: -2 },
                editor: -8,
                rotation: 1,
                mirror: 2,
                animation: 0,
                animation_duration: 0.,
                integrity: 0.75,
                seed: 0x12345678,
                pivot: Vec3::new(1., 0., 2.),
            },
            redstone_save_mode: 0,
            trigger: true,
            waterlogged: false,
            keep_structure_void: version.number() >= 2259,
        }
        .into(),
        BlockActorData {
            position: BlockPos {
                x: 1,
                y: -60,
                z: -2,
            },
            data: Compound::new()
                .with("id", "PistonArm")
                .with("Progress", 0.5_f32),
        }
        .into(),
        BlockEvent {
            position: BlockPos { x: 1, y: 64, z: -2 },
            event_type: block_event::CHANGE_CHEST_STATE,
            event_data: 1,
        }
        .into(),
        ActorEvent {
            entity_runtime_id: 7,
            event_type: actor_event::HURT,
            event_data: 0,
            fire_at_position: None,
        }
        .into(),
        MobArmorEquipment {
            entity_runtime_id: 7,
            helmet: ItemInstance::AIR,
            chestplate: ItemInstance::AIR,
            leggings: ItemInstance::AIR,
            boots: ItemInstance::AIR,
            body: ItemInstance::AIR,
        }
        .into(),
        SetActorMotion {
            entity_runtime_id: 7,
            velocity: Vec3::new(0.5, 0.4, -0.25),
            tick: 12,
        }
        .into(),
        SetActorLink {
            ridden_entity_unique_id: 7,
            rider_entity_unique_id: 9,
            link_type: actor_link_type::RIDER,
            immediate: false,
            rider_initiated: true,
            vehicle_angular_velocity: 0.0,
        }
        .into(),
        Respawn {
            position: Vec3::new(0.5, 65.62, 0.5),
            state: respawn_state::READY_TO_SPAWN,
            entity_runtime_id: 7,
        }
        .into(),
        ContainerOpen {
            window_id: 1,
            container_type: container_type::CONTAINER,
            position: BlockPos { x: 3, y: 64, z: 4 },
            entity_unique_id: -1,
        }
        .into(),
        UpdateEquip {
            window_id: 8,
            window_type: container_type::HORSE,
            size: 16,
            entity_unique_id: 99,
            data: Compound::new().with("slots", Tag::List(vec![])),
        }.into(),
        UpdateTrade {
            window_id: 3,
            window_type: container_type::TRADE,
            size: 2,
            trade_tier: 1,
            villager_unique_id: 17,
            entity_unique_id: 1,
            display_name: "Farmer".into(),
            new_trade_ui: true,
            demand_based_prices: true,
            offers: composter_nbt::Compound::new().with(
                "Recipes",
                composter_nbt::Tag::List(vec![composter_nbt::Tag::Compound(
                    composter_nbt::Compound::new()
                        .with("netId", 5)
                        .with("maxUses", 16),
                )]),
            ),
        }
        .into(),
        PlayerEnchantOptions {
            options: vec![
                EnchantOption {
                    cost: 5,
                    slot: 0,
                    enchantments: [
                        Vec::new(),
                        vec![EnchantInstance { kind: 9, level: 2 }],
                        Vec::new(),
                    ],
                    name: "der bix".into(),
                    recipe_network_id: 70_000,
                },
                EnchantOption::default(),
            ],
        }
        .into(),
        SetPlayerGameType {
            game_type: game_mode::SURVIVAL,
        }
        .into(),
        PlaySound {
            sound_name: "random.pop".into(),
            position: Vec3::new(1.5, 64.0, -2.5),
            volume: 1.0,
            pitch: 1.2,
            loop_count: 0,
            bypass_listener_range_check: false,
            handle: None,
            playback_position_seconds: None,
            start_delay_seconds: version.at_least(V2259).then_some(0.25),
            attach_entity_runtime_id: version.at_least(V2259).then_some(7),
        }
        .into(),
        ClientboundCloseForm.into(),
        CameraAimAssist {
            preset: String::new(),
            view_angle: Vec2 { x: 10.0, y: 10.0 },
            distance: 1.0,
            mode: AimAssistMode::Angle,
            action: AimAssistAction::Clear,
            debug_render: false,
        }
        .into(),
        CameraAimAssistPresets {
            categories: vec![AssistCategory {
                name: "merchant".into(),
                entities: vec![("minecraft:villager_v2".into(), 50)],
                blocks: vec![("minecraft:stone".into(), 5)],
                block_tags: vec![("minecraft:crop".into(), 10)],
                families: vec![("merchant".into(), 90)],
                entity_default: Some(0),
                block_default: None,
            }],
            presets: vec![AssistPreset {
                identifier: "mcs:trading".into(),
                exclude_blocks: vec!["minecraft:air".into()],
                exclude_entities: vec!["minecraft:player".into()],
                exclude_block_tags: vec!["minecraft:leaves".into()],
                exclude_families: vec!["item".into()],
                liquid_items: vec!["minecraft:bucket".into()],
                items: vec![("minecraft:emerald".into(), "merchant".into())],
                default_category: Some("merchant".into()),
                hand_category: Some("merchant".into()),
            }],
            operation: AssistOperation::AddToExisting,
        }
        .into(),
        CameraAimAssistActorPriority {
            entries: vec![AssistActorPriority { preset: 0, category: 0, actor: 1, priority: 80 }],
        }
        .into(),
        ClientCameraAimAssist {
            camera_preset_id: String::new(),
            action: ClientAimAssistAction::Clear,
            allow_aim_assist: false,
        }
        .into(),
        CameraPresets {
            presets: vec![CameraPreset {
                aim_assist: None,
                name: "mcs:spectate".into(),
                parent: "minecraft:free".into(),
            }],
        }
        .into(),
        CameraInstruction {
            set_preset: Some(0),
            attach_to_entity: Some(42),
            ..CameraInstruction::default()
        }
        .into(),
        CameraInstruction {
            set_preset: Some(0),
            position: Some(Vec3::new(1.5, 70.0, -3.0)),
            rotation: Some((10.0, 90.0)),
            facing: Some(Vec3::new(0.0, 64.0, 0.0)),
            ..CameraInstruction::default()
        }
        .into(),
        CameraInstruction {
            clear: true,
            detach_from_entity: true,
            ..CameraInstruction::default()
        }
        .into(),
        Transfer {
            address: "play.example.org".into(),
            port: 19133,
            reload_world: false,
        }
        .into(),
        StopSound {
            sound_name: "record.13".into(),
            stop_all: false,
            stop_music_legacy: false,
        }
        .into(),
        SpawnParticleEffect {
            dimension: 1,
            entity_unique_id: -1,
            position: Vec3::new(1.5, 70.0, -3.25),
            particle_name: "minecraft:sonic_explosion".into(),
            molang_variables: None,
        }
        .into(),
        SpawnParticleEffect {
            dimension: 0,
            entity_unique_id: 42,
            position: Vec3::new(0.0, 1.0, 0.0),
            particle_name: "minecraft:wax_particle".into(),
            molang_variables: Some("{\"variable.color\":1}".into()),
        }
        .into(),
        ToggleCrafterSlotRequest {
            x: -12,
            y: 64,
            z: 300,
            slot: 4,
            disabled: true,
        }
        .into(),
        OpenSign {
            position: BlockPos {
                x: -3,
                y: 70,
                z: 12,
            },
            front: false,
        }
        .into(),
        BlockActorData {
            position: BlockPos { x: 1, y: 64, z: 2 },
            data: Compound::new()
                .with("id", "Sign")
                .with("IsWaxed", Tag::Byte(1))
                .with(
                    "FrontText",
                    Compound::new()
                        .with("Text", "Hello\nworld")
                        .with("SignTextColor", Tag::Int(-65536))
                        .with("IgnoreLighting", Tag::Byte(1)),
                ),
        }
        .into(),
        ModalFormRequest {
            form_id: 7,
            json: r#"{"type":"modal","title":"t","content":"c","button1":"a","button2":"b"}"#.into(),
        }
        .into(),
        ModalFormResponse {
            form_id: 7,
            response: Some("true".into()),
            cancel_reason: None,
        }
        .into(),
        ModalFormResponse {
            form_id: 8,
            response: None,
            cancel_reason: Some(form_cancel::USER_CLOSED),
        }
        .into(),
        ToastRequest {
            title: "Title".into(),
            content: "Content".into(),
        }
        .into(),
        Emote {
            entity_runtime_id: 9,
            emote_id: "4c8ae710-df2e-47cd-814d-cc7bf21a3d67".into(),
            length_ticks: 60,
            xuid: "123".into(),
            platform_id: String::new(),
            flags: EMOTE_FLAG_SERVER_SIDE,
        }
        .into(),
        SetTitle {
            action_type: title_action::SET_TITLE,
            text: "Hello".into(),
            fade_in: 10,
            stay: 70,
            fade_out: 20,
            xuid: String::new(),
            platform_online_id: String::new(),
            filtered_message: String::new(),
        }
        .into(),
        Interact {
            action: interact_action::STOP_RIDING,
            target_runtime_id: 77,
        }
        .into(),
        AnvilDamage {
            position: BlockPos { x: -3, y: 64, z: 9 },
        }
        .into(),
        SettingsCommand {
            command: "/gamerule dodaylightcycle false".into(),
            suppress_output: true,
        }
        .into(),
        RequestAbility {
            ability: ability_index::FLYING,
            value: AbilityRequestValue::Bool(true),
        }
        .into(),
        RequestAbility {
            ability: 13,
            value: AbilityRequestValue::Float(0.25),
        }
        .into(),
        RequestAbility {
            ability: 0,
            value: AbilityRequestValue::Unset,
        }
        .into(),
        RequestPermissions {
            target_unique_id: -4,
            permission_level: 2,
            custom_flags: 0x1234,
        }
        .into(),
        PacketViolationWarning {
            violation_type: 0,
            severity: 1,
            packet_id: 61,
            context: "bad".into(),
        }
        .into(),
        ServerboundLoadingScreen {
            screen_type: loading_screen::START,
            screen_id: Some(5),
        }
        .into(),
        ServerboundLoadingScreen {
            screen_type: loading_screen::END,
            screen_id: None,
        }
        .into(),
        ServerboundDiagnostics {
            avg_fps: 60.0,
            avg_server_sim_tick_ms: 1.5,
            avg_client_sim_tick_ms: 2.5,
            avg_begin_frame_ms: 0.25,
            avg_input_ms: 0.5,
            avg_render_ms: 8.0,
            avg_end_frame_ms: 0.75,
            avg_remainder_percent: 3.0,
            avg_unaccounted_percent: 4.0,
            tail: vec![0, 0, 0, 0, 0],
        }
        .into(),
        SetPlayerInventoryOptions {
            left_tab: 6,
            right_tab: 2,
            filtering: true,
            inventory_layout: 2,
            crafting_layout: 3,
        }
        .into(),
        UpdateClientOptions {
            graphics_mode: Some(2),
            filter_profanity: None,
        }
        .into(),
        ClientMovementPredictionSync {
            flags: vec![0b101, 0, 8],
            bounding_box: [0.6, 1.8, 0.6],
            movement_attributes: [0.1, 0.0, 0.0, 0.0, 0.02, 1.0, 0.0, 0.0, 0.0],
            actor_unique_id: -12,
            flying: true,
        }
        .into(),
        EmoteList {
            entity_runtime_id: 9,
            emote_ids: vec![uuid(1), uuid(2)],
        }
        .into(),
        ClientCacheBlobStatus {
            missing: vec![1, u64::MAX],
            found: vec![7],
        }
        .into(),
        TickingAreasLoadStatus { waiting_for_preload: true }.into(),
        TickingAreasLoadStatus { waiting_for_preload: false }.into(),
        ClientCacheMissResponse {
            blobs: vec![(u64::MAX, vec![0xff, 0, 0x80]), (2, vec![1, 2])],
        }
        .into(),
        NetworkStackLatency {
            timestamp: 123_456,
            from_server: true,
        }
        .into(),
        ServerSettingsRequest.into(),
        ServerboundCursorItemDrag { state: 1 }.into(),
        ClientboundStonecutterSetRecipe {
            player_unique_id: -34567,
            container_id: 3,
            recipe_index: -1,
        }
        .into(),
        ServerboundStonecutterSetRecipe {
            container_id: 3,
            recipe_index: -1,
        }
        .into(),
        SetDefaultGameType {
            game_type: default_game_type::SPECTATOR,
        }
        .into(),
        SetCommandsEnabled { enabled: true }.into(),
        UpdateAdventureSettings {
            no_player_vs_mob: false,
            no_mob_vs_player: true,
            immutable_world: true,
            show_name_tags: true,
            auto_jump: false,
        }
        .into(),
        UpdatePlayerGameType {
            game_type: 6,
            player_unique_id: 42,
            tick: 1000,
        }
        .into(),
        RecordStarted {
            position: BlockPos { x: 5, y: -60, z: -7 },
            handle: 0x0102_0304_0506_0708,
        }
        .into(),
        ShowCredits {
            runtime_id: 77,
            state: credits_state::START,
        }
        .into(),
        UpdateClientInputLocks { locks: 0x1042 }.into(),
        MotionPredictionHints {
            entity_runtime_id: 32769,
            velocity: Vec3::new(-0.25, 0.5, 0.0),
            on_ground: true,
        }.into(),
        CameraShake {
            intensity: 0.75,
            seconds: 2.5,
            shake_type: camera_shake::ROTATIONAL,
            action: camera_shake::STOP,
        }
        .into(),
        PlayerFog {
            stack: vec!["minecraft:fog_hell".into(), "minecraft:fog_end".into()],
        }
        .into(),
        OnScreenTextureAnimation { effect_id: 4 }.into(),
        AnimateEntity {
            animation: "animation.player.swing".into(),
            next_state: "default".into(),
            stop_expression: "query.is_alive".into(),
            stop_expression_version: 16,
            controller: "controller.animation.x".into(),
            blend_out_time: 0.25,
            runtime_ids: vec![3, 1 << 40],
        }
        .into(),
        SetLastHurtBy { actor_type: 0x0001_0033 }.into(),
        HurtArmor {
            cause: 1,
            damage: -7,
            slots: 0b1111,
        }
        .into(),
        SetHealth { health: 20 }.into(),
        PlayerHotbar { selected_slot: 7, container_id: 0, select: true }.into(),
        CommandOutput {
            origin: CommandOrigin {
                origin: "automationplayer".into(),
                uuid: Uuid::from_u128(5),
                request_id: "req".into(),
                player_unique_id: 9,
            },
            output_type: 3,
            success_count: 1,
            messages: vec![CommandOutputMessage {
                internal: true,
                message_id: "commands.tp.success".into(),
                parameters: vec!["a".into(), "b".into()],
                raw_message: if version.at_least(ProtocolVersion::V2259) { Some("{}".into()) } else { None },
            }],
            data_set: Some("x".into()),
        }
        .into(),
        PlayerArmorDamage { damage: vec![(armor_slot::HEAD, 3), (armor_slot::FEET, 1)] }.into(),
        ChangeMobProperty {
            entity_unique_id: 42, property: "minecraft:has_nectar".into(),
            bool_value: true, ..ChangeMobProperty::default()
        }.into(),
        PlayerUpdateEntityOverrides {
            entity_unique_id: 42, property_index: 0, update: OverrideUpdate::Int(1),
        }.into(),
        SyncActorProperty { properties: Compound::new() }.into(),
        UpdateBlockSynced {
            position: BlockPos { x: 1, y: 64, z: -2 },
            runtime_id: 77,
            flags: 3,
            layer: 0,
            entity_unique_id: 12,
            transition: block_transition::ENTITY_TO_BLOCK,
        }
        .into(),
        MoveActorDelta {
            entity_runtime_id: 5,
            x: Some(1.5),
            y: None,
            z: Some(-2.0),
            pitch: None,
            yaw: Some(90.0),
            head_yaw: Some(180.0),
            on_ground: true,
            force_move: false,
            force_move_local_entity: false,
            force_completion: true,
            tick: 9,
        }
        .into(),
        SetScoreboardIdentity {
            action: scoreboard_identity_action::REGISTER,
            entries: vec![(1, 5), (2, 6)],
        }
        .into(),
        ServerSettingsResponse { form_id: 3, form_data: "{\"type\":\"custom_form\"}".into() }.into(),
        SyncWorldClocks {
            payload: WorldClocksPayload::InitializeRegistry(vec![WorldClock {
                id: 1,
                name: "minecraft:overworld".into(),
                time: 6000,
                paused: false,
                markers: vec![TimeMarker { id: 1, name: "noon".into(), time: 6000, period: Some(24000) }],
            }]),
        }
        .into(),
        SyncWorldClocks { payload: WorldClocksPayload::SyncState(vec![(1, 12000, true)]) }.into(),
        SubChunkRequest { dimension: 0, center: [1, 4, -2], offsets: vec![[0, 0, 0], [-1, 2, 1]] }.into(),
        SubChunk {
            cache_enabled: false,
            dimension: 0,
            center: [1, 4, -2],
            entries: vec![
                SubChunkEntry {
                    offset: [0, -1, 2],
                    result: sub_chunk_result::SUCCESS,
                    data: Some(vec![9, 1, 0, 0]),
                    height_map_type: height_map_type::HAS_DATA,
                    height_map: Some((0..256).map(|i| (i % 17) as i8 - 1).collect()),
                    render_height_map_type: height_map_type::TOO_LOW,
                    render_height_map: None,
                    blob_id: None,
                },
                SubChunkEntry {
                    offset: [1, 0, 0],
                    result: sub_chunk_result::SUCCESS_ALL_AIR,
                    blob_id: Some(77),
                    ..SubChunkEntry::default()
                },
            ],
        }
        .into(),
        UpdateSubChunkBlocks {
            position: BlockPos { x: 16, y: -64, z: 32 },
            standard: vec![BlockChange {
                position: BlockPos { x: 17, y: -60, z: 33 },
                runtime_id: 5,
                flags: 3,
                message_entity_id: 0,
                message_type: block_change_message::NONE,
            }],
            extra: vec![BlockChange {
                position: BlockPos { x: 17, y: -60, z: 33 },
                runtime_id: 6,
                flags: 3,
                message_entity_id: 4,
                message_type: block_change_message::CREATE,
            }],
        }
        .into(),
        SpawnExperienceOrb {
            position: Vec3 { x: 1.5, y: 64.0, z: -3.25 },
            xp_value: 11,
        }
        .into(),
        MovementEffect {
            runtime_id: 9,
            effect: movement_effect::GLIDE_BOOST,
            duration: 30,
            tick: 123_456,
        }
        .into(),
        SetHud {
            elements: vec![hud_element::HEALTH, hud_element::HUNGER],
            visible: false,
        }
        .into(),
        PlayerLocation {
            target_unique_id: -5,
            position: Some(Vec3 { x: 1.0, y: 2.0, z: 3.0 }),
        }
        .into(),
        PlayerLocation {
            target_unique_id: 5,
            position: None,
        }
        .into(),
        UpdateSoftEnum {
            name: "Names".into(),
            values: vec!["Alex".into(), "Steve".into()],
            update: soft_enum_update::REPLACE,
        }
        .into(),
        SimpleEvent { event: 2 }.into(),
        TrimData {
            patterns: vec![TrimPattern {
                item_name: "minecraft:sentry_armor_trim_smithing_template".into(),
                pattern_id: "sentry".into(),
            }],
            materials: vec![TrimMaterial {
                material_id: "quartz".into(),
                color: "\u{a7}h".into(),
                item_name: "minecraft:quartz".into(),
            }],
        }
        .into(),
        CompletedUsingItem {
            used_item_id: 260,
            use_method: use_item_method::EAT,
        }
        .into(),
        DeathInfo {
            cause: "Steve fell from a high place".into(),
            messages: vec!["Steve".into()],
        }
        .into(),
    ];
    v.extend(crate::inventory_tests::samples());
    if version == V2225 {
        v.push(
            AddVolumeEntity {
                entity_runtime_id: u32::MAX,
                components: Compound::new(),
                json_identifier: "test:fog".into(),
                instance_name: "mist".into(),
                min_bounds: BlockPos { x: 0, y: -64, z: 0 },
                max_bounds: BlockPos { x: 1, y: 64, z: 1 },
                dimension: 0,
                engine_version: "1.17.0".into(),
            }
            .into(),
        );
        v.push(
            RemoveVolumeEntity {
                entity_runtime_id: u32::MAX,
                dimension: 0,
            }
            .into(),
        );
    }
    if version.at_least(V2259) {
        v.push(VirtualContainerOpen {
            window_id: 4,
            session_id: 128,
            title: "収納".into(),
            slots: vec![ItemInstance::AIR],
        }.into());
        v.push(VirtualContainerClose::Confirmed { session_id: 128 }.into());
        v.push(PlayerToggleArmorVisibilityRequest { hide_armor: true }.into());
        v.push(
            Chat {
                key_id: "k".into(),
                sender_id: "s".into(),
                message_id: "m".into(),
                scan_text: "scan".into(),
                redacted_text: "red".into(),
                author_name: "Steve".into(),
                signature: "sig".into(),
                room_id: Some("room".into()),
                formatting: Some(ChatFormatting {
                    name_prefix: Some("[".into()),
                    name_postfix: None,
                    message_prefix: None,
                    message_postfix: Some("!".into()),
                }),
            }
            .into(),
        );
    }
    v
}

// ---------------------------------------------------------------------------------------------
// versions and ids
// ---------------------------------------------------------------------------------------------

#[test]
fn version_table_and_refusals() {
    assert_eq!(ProtocolVersion::newest(), V2259);
    assert_eq!(ProtocolVersion::oldest(), V2225);
    assert_eq!(V2225.game_version(), "1.26.60");
    assert_eq!(V2259.game_version(), "1.26.70");
    assert!(ProtocolVersion::is_supported(2225) && ProtocolVersion::is_supported(2259));
    assert!(!ProtocolVersion::is_supported(2226));
    assert_eq!(LoginRefusal::for_protocol(2259), None);
    assert_eq!(
        LoginRefusal::for_protocol(2000),
        Some(LoginRefusal::ClientOutdated)
    );
    assert_eq!(
        LoginRefusal::for_protocol(2226),
        Some(LoginRefusal::ClientOutdated)
    );
    assert_eq!(
        LoginRefusal::for_protocol(9999),
        Some(LoginRefusal::ServerOutdated)
    );
    assert_eq!(LoginRefusal::ClientOutdated.play_status(), 1);
    assert_eq!(LoginRefusal::ServerOutdated.play_status(), 2);
    // The refusal is an uncompressed batch holding PlayStatus.
    let bytes = LoginRefusal::ServerOutdated.response_bytes();
    let packets = decode_plain(&bytes).unwrap();
    let (_, p) = Packet::decode_strict(&packets[0], V2225).unwrap();
    assert_eq!(p, Packet::PlayStatus(PlayStatus { status: 2 }));
}

#[test]
fn packet_ids_are_unique_and_known() {
    for v in ProtocolVersion::all() {
        let table = ids::table(v);
        let mut seen = std::collections::HashSet::new();
        for (id, kind) in &table {
            assert!(seen.insert(*id), "duplicate id {id} in {v:?}");
            assert_eq!(PacketKind::from_id(*id, v), Some(*kind));
        }
    }
    let expected: &[(PacketKind, u32)] = &[
        (PacketKind::Login, 1),
        (PacketKind::PlayStatus, 2),
        (PacketKind::StartGame, 11),
        (PacketKind::MovePlayer, 19),
        (PacketKind::LevelChunk, 58),
        (PacketKind::RequestChunkRadius, 69),
        (PacketKind::NetworkSettings, 143),
        (PacketKind::PlayerAuthInput, 144),
        (PacketKind::RequestNetworkSettings, 193),
        (PacketKind::JigsawStructureData, 313),
        (PacketKind::VoxelShapes, 337),
    ];
    for v in ProtocolVersion::all() {
        for (k, id) in expected {
            assert_eq!(k.id(v), Some(*id), "{} in {v:?}", k.name());
        }
    }
}

#[test]
fn diff_chat_packet_exists_only_in_2259() {
    assert_eq!(PacketKind::Chat.id(V2225), None);
    assert_eq!(PacketKind::Chat.id(V2259), Some(361));
    let chat = samples(V2259).pop().unwrap();
    assert!(matches!(chat, Packet::Chat(_)));
    assert!(matches!(
        chat.encode(V2225),
        Err(crate::ProtocolError::UnsupportedPacket("Chat", 2225))
    ));
    // In 2225, id 361 is just an unknown packet.
    let mut w = Writer::new();
    PacketHeader::new(361).encode(&mut w);
    w.raw(&[1, 2, 3]);
    let (_, p) = Packet::decode(w.as_slice(), V2225).unwrap();
    assert!(matches!(p, Packet::Unknown { id: 361, .. }));
}

#[test]
fn diff_armor_visibility_request_exists_only_in_2259() {
    let packet = Packet::from(PlayerToggleArmorVisibilityRequest { hide_armor: true });
    assert_eq!(PacketKind::PlayerToggleArmorVisibilityRequest.id(V2225), None);
    assert_eq!(
        PacketKind::PlayerToggleArmorVisibilityRequest.id(V2259),
        Some(364)
    );
    assert!(matches!(
        packet.encode(V2225),
        Err(crate::ProtocolError::UnsupportedPacket(_, 2225))
    ));
    let bytes = packet.encode(V2259).unwrap();
    // 364 does not fit the 10-bit packet id of the header: id 364 | 0 sub clients.
    assert_eq!(bytes, vec![0xEC, 0x02, 1]);
    // In 2225 the same bytes are an unknown packet that the connection skips.
    assert!(matches!(
        Packet::decode(&bytes, V2225).unwrap().1,
        Packet::Unknown { id: 364, .. }
    ));
}

#[test]
fn volume_entity_packets_use_2225_wire_layouts_and_are_removed_in_2259() {
    let mut components = Compound::new();
    components.insert("x", Tag::Int(-7));
    let add = Packet::from(AddVolumeEntity {
        entity_runtime_id: 300,
        components,
        json_identifier: "test:fog".into(),
        instance_name: "mist".into(),
        min_bounds: BlockPos {
            x: -2,
            y: -60,
            z: -5,
        },
        max_bounds: BlockPos {
            x: 130,
            y: 70,
            z: 5,
        },
        dimension: 2,
        engine_version: "1.17.0".into(),
    });
    let add_bytes = [
        0xa6, 0x01, 0xac, 0x02, // Header 166 and unsigned runtime ID 300.
        0x0a, 0x00, 0x03, 0x01, b'x', 0x0d, 0x00, // Root compound with one signed NBT int.
        8, b't', b'e', b's', b't', b':', b'f', b'o', b'g',
        4, b'm', b'i', b's', b't',
        0x03, 0x77, 0x09, // Minimum XYZ, including negative Y.
        0x84, 0x02, 0x8c, 0x01, 0x0a, // Maximum XYZ.
        0x04, 6, b'1', b'.', b'1', b'7', b'.', b'0', // Signed dimension and engine version.
    ];
    let remove = Packet::from(RemoveVolumeEntity {
        entity_runtime_id: 300,
        dimension: 2,
    });
    let remove_bytes = [0xa7, 0x01, 0xac, 0x02, 0x04];

    for (id, kind, packet, bytes) in [
        (166, PacketKind::AddVolumeEntity, add, add_bytes.as_slice()),
        (
            167,
            PacketKind::RemoveVolumeEntity,
            remove,
            remove_bytes.as_slice(),
        ),
    ] {
        assert_eq!(kind.id(V2225), Some(id));
        assert_eq!(kind.id(V2259), None);
        assert_eq!(packet.encode(V2225).unwrap(), bytes);
        let (header, decoded) = Packet::decode_strict(bytes, V2225).unwrap();
        assert_eq!(header.id, id);
        assert_eq!(decoded, packet);
        assert!(Packet::decode_strict(&bytes[..bytes.len() - 1], V2225).is_err());
        assert!(matches!(
            packet.encode(V2259),
            Err(crate::ProtocolError::UnsupportedPacket(name, 2259)) if name == kind.name()
        ));
        assert_eq!(
            Packet::decode_strict(bytes, V2259).unwrap(),
            (
                PacketHeader::new(id),
                Packet::Unknown {
                    id,
                    payload: bytes[2..].to_vec(),
                },
            )
        );
    }
}

#[test]
fn add_volume_entity_requires_a_rooted_nbt_compound() {
    let invalid_root = [0xa6, 0x01, 0x01, 0x01, 0x00, 0x00];
    assert!(matches!(
        Packet::decode_strict(&invalid_root, V2225),
        Err(crate::ProtocolError::InvalidValue {
            what: "volume entity components NBT root type",
            value: 1,
        })
    ));
}

#[test]
fn session_packets_use_the_documented_wire_layouts() {
    let encode = |p: Packet| p.encode(V2259).unwrap();
    // Interact: id 33, action u8, target runtime id as a varuint64.
    assert_eq!(
        encode(Interact { action: 3, target_runtime_id: 300 }.into()),
        vec![33, 3, 0xAC, 0x02]
    );
    // RequestAbility: id 184 (two header bytes), ability varint, value type, then the value.
    assert_eq!(
        encode(RequestAbility { ability: 9, value: AbilityRequestValue::Bool(true) }.into()),
        vec![0xB8, 0x01, 18, 1, 1]
    );
    // A float value follows the type byte; an unknown type is refused.
    let mut r = Reader::new(&[18, 2, 0, 0, 0x80, 0x3f]);
    assert_eq!(
        RequestAbility::decode(&mut r, V2259).unwrap().value,
        AbilityRequestValue::Float(1.0)
    );
    assert!(RequestAbility::decode(&mut Reader::new(&[18, 9]), V2259).is_err());
    // Optionals are a presence bool and the value: no screen id is a single 0 byte.
    assert_eq!(
        encode(ServerboundLoadingScreen { screen_type: 2, screen_id: None }.into()),
        vec![0xB8, 0x02, 4, 0]
    );
    // The adventure settings are five plain bools in the schema order.
    assert_eq!(
        encode(
            UpdateAdventureSettings {
                no_player_vs_mob: true,
                no_mob_vs_player: false,
                immutable_world: true,
                show_name_tags: false,
                auto_jump: true,
            }
            .into()
        ),
        vec![0xBC, 0x01, 1, 0, 1, 0, 1]
    );
    // Reports that arrive with more fields than are read still decode.
    let mut with_tail = encode(
        ServerboundDiagnostics {
            avg_fps: 1.0,
            avg_server_sim_tick_ms: 0.0,
            avg_client_sim_tick_ms: 0.0,
            avg_begin_frame_ms: 0.0,
            avg_input_ms: 0.0,
            avg_render_ms: 0.0,
            avg_end_frame_ms: 0.0,
            avg_remainder_percent: 0.0,
            avg_unaccounted_percent: 0.0,
            tail: Vec::new(),
        }
        .into(),
    );
    with_tail.extend_from_slice(&[9, 9, 9]);
    assert!(matches!(
        Packet::decode(&with_tail, V2259).unwrap().1,
        Packet::ServerboundDiagnostics(_)
    ));
    assert!(
        matches!(Packet::decode_strict(&with_tail, V2259).unwrap().1, Packet::ServerboundDiagnostics(d) if d.tail == [9, 9, 9])
    );
    let plain = Packet::from(ServerboundDiagnostics {
        avg_fps: 59.5,
        avg_server_sim_tick_ms: 1.0,
        avg_client_sim_tick_ms: 2.0,
        avg_begin_frame_ms: 3.0,
        avg_input_ms: 4.0,
        avg_render_ms: 5.0,
        avg_end_frame_ms: 6.0,
        avg_remainder_percent: 7.0,
        avg_unaccounted_percent: 8.0,
        tail: vec![0, 0, 0, 0, 0],
    });
    for v in ProtocolVersion::all() {
        let bytes = plain.encode(v).unwrap();
        assert_eq!(Packet::decode(&bytes, v).unwrap().1, plain);
    }
}

#[test]
fn diff_play_sound_extra_optionals_in_2259() {
    let sound = PlaySound {
        sound_name: "random.pop".into(),
        position: Vec3::new(2.0, 64.0, -4.0),
        volume: 1.0,
        pitch: 1.0,
        loop_count: 0,
        bypass_listener_range_check: false,
        handle: None,
        playback_position_seconds: None,
        start_delay_seconds: None,
        attach_entity_runtime_id: None,
    };
    let b2225 = Packet::from(sound.clone()).encode(V2225).unwrap();
    let b2259 = Packet::from(sound).encode(V2259).unwrap();
    // 2259 appends two false presence bytes for start_delay_seconds and attach_entity_runtime_id.
    assert_eq!(b2259.len(), b2225.len() + 2);
}

#[test]
fn every_kind_is_sampled() {
    for v in ProtocolVersion::all() {
        let kinds: Vec<_> = samples(v).iter().filter_map(Packet::kind).collect();
        for k in PacketKind::ALL {
            if k.id(v).is_some() {
                assert!(kinds.contains(k), "no sample for {} in {v:?}", k.name());
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// round trips
// ---------------------------------------------------------------------------------------------

#[test]
fn player_hotbar_uses_official_wire_order_in_both_versions() {
    for version in [V2225, V2259] {
        let packet = Packet::from(PlayerHotbar {
            selected_slot: 7,
            container_id: 0,
            select: true,
        });
        assert_eq!(packet.encode(version).unwrap(), vec![48, 7, 0, 1]);
        assert_eq!(Packet::decode_strict(&[48, 7, 0, 1], version).unwrap().1, packet);
    }
}

#[test]
fn lock_mask_has_no_position_and_prediction_preserves_ground_and_velocity() {
    for version in ProtocolVersion::all() {
        let locks = Packet::from(UpdateClientInputLocks { locks: 4098 });
        assert_eq!(&locks.encode(version).unwrap()[..], &[0xc4, 0x01, 0x82, 0x20]);
        let packet = Packet::from(MotionPredictionHints {
            entity_runtime_id: 513, velocity: Vec3::new(-1.0, 0.0, 0.5), on_ground: true,
        });
        let mut expected = vec![0x9d, 0x01, 0x81, 0x04];
        for v in [-1.0f32, 0.0, 0.5] {
            expected.extend(v.to_le_bytes());
        }
        expected.push(1);
        assert_eq!(&packet.encode(version).unwrap()[..], expected);
    }
}

#[test]
fn level_event_generic_uses_an_unnamed_compound_value() {
    for v in ProtocolVersion::all() {
        let event = Packet::from(LevelEventGeneric {
            event_type: 2038,
            data: Compound::new().with("y", -60),
        });
        let bytes = event.encode(v).unwrap();
        // zigzag event ID, int tag, length-prefixed name, zigzag value, End
        assert_eq!(bytes.as_ref(), [124, 0xec, 0x1f, 3, 1, b'y', 119, 0]);
        assert!(Packet::decode_strict(&bytes[..bytes.len()-1], v).is_err());
    }
}

#[test]
fn structure_editor_wire_has_an_optional_filter_and_versioned_void_flag() {
    for v in ProtocolVersion::all() {
        let packet = samples(v).into_iter().find(|p| matches!(p, Packet::StructureBlockUpdate(_))).unwrap();
        let mut expected = vec![
            90, 2, 119, 3, 1, b'a', 1, 1, b'b', 0, 0, 1, 4, 1, b'p', 1, 0, 0,
            2, 4, 6, 1, 0, 3, 15, 1, 2, 0,
        ];
        expected.extend(0f32.to_le_bytes());
        expected.extend(0.75f32.to_le_bytes());
        expected.extend(0x12345678u32.to_le_bytes());
        for n in [1f32, 0., 2.] { expected.extend(n.to_le_bytes()); }
        expected.extend([0, 1, 0]);
        if v.number() == 2259 { expected.push(1); }
        assert_eq!(packet.encode(v).unwrap().as_ref(), expected);
        expected.pop();
        assert!(Packet::decode_strict(&expected, v).is_err());
    }
}

#[test]
fn every_packet_round_trips_in_every_version() {
    for v in ProtocolVersion::all() {
        for p in samples(v) {
            let bytes = p
                .encode(v)
                .unwrap_or_else(|e| panic!("encode {:?} {v:?}: {e}", p.kind()));
            let (header, back) = Packet::decode_strict(&bytes, v)
                .unwrap_or_else(|e| panic!("decode {:?} {v:?}: {e}", p.kind()));
            assert_eq!(back, p, "{:?} in {v:?}", p.kind());
            assert_eq!(Some(header.id), p.kind().and_then(|k| k.id(v)));
        }
    }
}

#[test]
fn sub_client_bits_in_header() {
    let p = Packet::from(SetTime { time: 1 });
    let bytes = p.encode_with_header(V2225, 2, 1).unwrap();
    let (h, _) = Packet::decode(&bytes, V2225).unwrap();
    assert_eq!((h.id, h.sender_sub_client, h.target_sub_client), (10, 2, 1));
}

#[test]
fn unknown_packets_are_kept_and_skippable() {
    let mut w = Writer::new();
    PacketHeader::new(94).encode(&mut w); // SubClientLogin: not implemented
    w.raw(&[9, 9, 9]);
    let (h, p) = Packet::decode(w.as_slice(), V2259).unwrap();
    assert_eq!(h.id, 94);
    assert_eq!(
        p,
        Packet::Unknown {
            id: 94,
            payload: vec![9, 9, 9]
        }
    );
    assert_eq!(p.encode(V2259).unwrap(), w.as_slice());
}

#[test]
fn level_sound_attack_wire_layout() {
    let packet = LevelSoundEvent {
        sound: "attack".into(), position: Vec3::new(0.0, 0.0, 0.0), extra_data: -1,
        entity_type: "minecraft:player".into(), baby: false, global: false,
        entity_unique_id: 0, fire_at_position: None,
    };
    let mut expected = vec![123, 6];
    expected.extend_from_slice(b"attack");
    expected.extend_from_slice(&[0; 12]);
    expected.push(1);
    expected.push(16);
    expected.extend_from_slice(b"minecraft:player");
    expected.extend_from_slice(&[0; 11]);
    for version in ProtocolVersion::all() {
        assert_eq!(Packet::from(packet.clone()).encode(version).unwrap(), expected);
    }
}

#[test]
fn trailing_bytes_lenient_vs_strict() {
    let mut bytes = Packet::from(SetTime { time: 5 }).encode(V2225).unwrap();
    bytes.push(0);
    assert!(Packet::decode(&bytes, V2225).is_ok());
    assert_eq!(
        Packet::decode_strict(&bytes, V2225).unwrap_err(),
        crate::ProtocolError::TrailingBytes(1)
    );
}

// ---------------------------------------------------------------------------------------------
// explicit 2225 <-> 2259 differences
// ---------------------------------------------------------------------------------------------

fn body<P: PacketBody>(p: &P, v: ProtocolVersion) -> Vec<u8> {
    let mut w = Writer::new();
    p.encode(&mut w, v).unwrap();
    w.into_inner()
}

#[test]
fn diff_network_settings_sctp_profile_byte() {
    let mut s = NetworkSettings::new(Compression::Snappy, 100);
    s.sctp_recovery_profile = SctpRecoveryProfile::Balanced;
    let a = body(&s, V2225);
    let b = body(&s, V2259);
    assert_eq!(b.len(), a.len() + 1);
    assert_eq!(&b[..a.len()], &a[..]);
    assert_eq!(*b.last().unwrap(), 2);
    let mut r = Reader::new(&b);
    assert_eq!(NetworkSettings::decode(&mut r, V2259).unwrap(), s);
    // A 2225 reader does not know the byte, so the profile falls back to the default.
    let mut r = Reader::new(&a);
    let old = NetworkSettings::decode(&mut r, V2225).unwrap();
    assert_eq!(old.sctp_recovery_profile, SctpRecoveryProfile::Default);
    assert!(r.is_empty());
}

#[test]
fn diff_resource_pack_stack_editor_packs_bool_vs_bitset() {
    let s = ResourcePackStack {
        editor_pack_types: editor_pack::CORE | editor_pack::ANNOTATION,
        ..ResourcePackStack::default()
    };
    let old = body(&s, V2225);
    let new = body(&s, V2259);
    assert_eq!(old.len(), new.len());
    assert_eq!(*old.last().unwrap(), 1, "2225 writes a bool");
    assert_eq!(*new.last().unwrap(), 3, "2259 writes the bit set");
    let mut r = Reader::new(&old);
    assert_eq!(
        ResourcePackStack::decode(&mut r, V2225)
            .unwrap()
            .editor_pack_types,
        editor_pack::CORE
    );
    let mut r = Reader::new(&new);
    assert_eq!(
        ResourcePackStack::decode(&mut r, V2259)
            .unwrap()
            .editor_pack_types,
        3
    );
}

#[test]
fn diff_start_game_managed_chat() {
    let mut sg = StartGame::builder(1).build(V2259);
    sg.server_join_information = Some(ServerJoinInformation {
        managed_chat: Some(true),
        ..ServerJoinInformation::default()
    });
    let new = body(&sg, V2259);
    let old = body(&sg, V2225);
    assert!(
        new.len() > old.len(),
        "2259 appends the managed chat optional"
    );
    let mut r = Reader::new(&new);
    assert_eq!(StartGame::decode(&mut r, V2259).unwrap(), sg);
    // Without the field the 2225 form round-trips to `None`.
    let mut r = Reader::new(&old);
    let back = StartGame::decode(&mut r, V2225).unwrap();
    assert_eq!(back.server_join_information.unwrap().managed_chat, None);
}

#[test]
fn diff_text_queue_flag_for_parameter_messages() {
    let t = Text {
        text_type: text_type::TRANSLATION,
        message: "m".into(),
        parameters: vec!["a".into()],
        queue: true,
        ..Text::default()
    };
    let old = body(&t, V2225);
    let new = body(&t, V2259);
    assert_eq!(new.len(), old.len() + 1);
    let mut r = Reader::new(&new);
    assert!(Text::decode(&mut r, V2259).unwrap().queue);
    let mut r = Reader::new(&old);
    assert!(!Text::decode(&mut r, V2225).unwrap().queue);
    // Authored and plain messages are unaffected.
    let chat = Text::chat("a", "b");
    assert_eq!(body(&chat, V2225), body(&chat, V2259));
}

#[test]
fn text_rejects_empty_and_unknown_types() {
    assert!(Packet::from(Text::raw("")).encode(V2225).is_err());
    let t = Text {
        text_type: 77,
        message: "x".into(),
        ..Text::default()
    };
    assert!(Packet::from(t).encode(V2225).is_err());
}

// ---------------------------------------------------------------------------------------------
// wire facts
// ---------------------------------------------------------------------------------------------

#[test]
fn known_wire_bytes() {
    assert_eq!(
        body(
            &RequestNetworkSettings {
                client_protocol: 2225
            },
            V2225
        ),
        2225i32.to_be_bytes()
    );
    assert_eq!(body(&PlayStatus { status: 3 }, V2225), [0, 0, 0, 3]);
    assert_eq!(body(&SetTime { time: -1 }, V2225), [1]); // zigzag
    assert_eq!(body(&ChunkRadiusUpdated { radius: 8 }, V2225), [16]);
    let n = NetworkSettings::new(Compression::Flate, 256);
    assert_eq!(body(&n, V2225)[..2], 256u16.to_le_bytes());
    // Header: id | sender << 10 | target << 12.
    let mut w = Writer::new();
    PacketHeader {
        id: 144,
        sender_sub_client: 1,
        target_sub_client: 2,
    }
    .encode(&mut w);
    assert_eq!(
        Reader::new(w.as_slice()).var_u32().unwrap(),
        144 | (1 << 10) | (2 << 12)
    );
}

#[test]
fn player_auth_input_item_stack_request_is_parsed() {
    let request = ItemStackRequestEntry {
        request_id: -3,
        actions: vec![StackAction::MineBlock {
            hotbar_slot: 2,
            predicted_durability: 0,
            stack_network_id: 17,
        }],
        filter_strings: vec![],
        filter_cause: 0,
        unsupported: false,
    };
    let input = PlayerAuthInput {
        item_stack_request: Some(request),
        block_actions: Some(vec![PlayerBlockAction {
            action: player_action::PREDICT_DESTROY_BLOCK,
            position: BlockPos { x: 1, y: -60, z: 2 },
            face: 1,
        }]),
        ..PlayerAuthInput::default()
    };
    for version in [V2225, V2259] {
        let bytes = body(&input, version);
        let mut r = Reader::new(&bytes);
        let back = PlayerAuthInput::decode(&mut r, version).unwrap();
        assert_eq!(back, input);
        assert!(r.is_empty());
    }
}

#[test]
fn player_auth_input_rejects_too_many_flags() {
    let mut w = Writer::new();
    w.f32(0.0);
    w.f32(0.0);
    w.vec3(Vec3::default());
    w.vec2(Vec2::default());
    w.f32(0.0);
    w.var_u32(10_000);
    let mut r = Reader::new(w.as_slice());
    assert!(PlayerAuthInput::decode(&mut r, V2225).is_err());
}

#[test]
fn entity_metadata_is_sorted_and_flags_work() {
    let mut m = EntityMetadata::new();
    m.set(50, MetadataValue::Byte(1));
    m.set(2, MetadataValue::Int(1));
    m.set_flag(entity_flag::SPRINTING, true);
    m.set_flag(entity_flag::SNEAKING, true);
    m.set_flag(entity_flag::SNEAKING, false);
    let keys: Vec<u32> = m.0.iter().map(|(k, _)| *k).collect();
    assert_eq!(keys, vec![0, 2, 50]);
    assert_eq!(
        m.get(entity_data::FLAGS),
        Some(&MetadataValue::Long(1 << 3))
    );
}

#[test]
fn movement_angles_are_quantised() {
    let p = MoveActorAbsolute {
        entity_runtime_id: 1,
        flags: 0,
        position: Vec3::default(),
        pitch: 45.0,
        yaw: 90.0,
        head_yaw: 359.0,
    };
    let b = body(&p, V2225);
    let back = MoveActorAbsolute::decode(&mut Reader::new(&b), V2225).unwrap();
    assert!((back.yaw - 90.0).abs() < 1.5 && (back.head_yaw - 359.0).abs() < 1.5);
}

#[test]
fn start_game_builder_defaults() {
    let sg = StartGame::builder(7)
        .world_name("w")
        .flat_world()
        .build(V2225);
    assert_eq!(sg.entity_runtime_id, 7);
    assert_eq!(sg.entity_unique_id, 7);
    assert_eq!(sg.generator, 2);
    assert!(sg.server_authoritative_inventory);
    assert!(sg.server_authoritative_block_breaking);
    assert_eq!(sg.world_name, "w");
    assert_eq!(sg.base_game_version, "1.26.60");
}

#[test]
fn start_game_integer_and_float_rules_are_fixed_width() {
    for version in [V2225, V2259] {
        let sg = StartGame::builder(7)
            .game_rule(GameRule {
                name: "i".into(),
                editable: false,
                value: GameRuleValue::Int(-300),
            })
            .game_rule(GameRule {
                name: "f".into(),
                editable: true,
                value: GameRuleValue::Float(1.5),
            })
            .game_rule(GameRule::bool("z", true))
            .build(version);
        let bytes = Packet::from(sg.clone()).encode(version).unwrap();
        let find = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        // name (len 1), editable, type 2, i32 little-endian
        assert!(find(&[1, b'i', 0, 2, 0xd4, 0xfe, 0xff, 0xff]));
        // name, editable, type 3, f32 little-endian
        assert!(find(&[1, b'f', 1, 3, 0, 0, 0xc0, 0x3f]));
        let (_, back) = Packet::decode_strict(&bytes, version).unwrap();
        assert_eq!(
            back,
            Packet::from(sg),
            "fields after the rules must not shift"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// batches
// ---------------------------------------------------------------------------------------------

fn packets_for_batch() -> Vec<Vec<u8>> {
    samples(V2259)
        .iter()
        .map(|p| p.encode(V2259).unwrap())
        .collect()
}

#[test]
fn batch_plain_before_network_settings() {
    let packets = packets_for_batch();
    let frame = BatchCodec::new().encode(&packets).unwrap();
    assert_eq!(frame[0], 0xFE);
    assert_eq!(BatchCodec::new().decode(&frame).unwrap(), packets);
    assert_eq!(decode_plain(&encode_plain(&packets)).unwrap(), packets);
}

#[test]
fn batch_each_compression_mode_round_trips() {
    let mut big = packets_for_batch();
    big.push(vec![7; 20_000]); // compressible
    for algo in [Compression::Flate, Compression::Snappy, Compression::None] {
        let mut enc = BatchCodec::new();
        enc.enable_compression(algo, 64);
        let mut dec = BatchCodec::new();
        dec.enable_compression(algo, 64);
        let frame = enc.encode(&big).unwrap();
        assert_eq!(dec.decode(&frame).unwrap(), big, "{algo:?}");
        let marker = frame[1];
        match algo {
            Compression::Flate => assert_eq!(marker, 0x00),
            Compression::Snappy => assert_eq!(marker, 0x01),
            Compression::None => assert_eq!(marker, 0xFF),
        }
        if algo == Compression::Flate {
            assert!(
                frame.len() < 5_000,
                "flate should shrink the repetitive batch"
            );
        }
    }
}

#[test]
fn batch_below_threshold_is_marked_uncompressed() {
    let mut enc = BatchCodec::new();
    enc.enable_compression(Compression::Flate, 256);
    let small = vec![vec![1, 2, 3]];
    let frame = enc.encode(&small).unwrap();
    assert_eq!(frame[1], 0xFF);
    let mut dec = BatchCodec::new();
    dec.enable_compression(Compression::Flate, 256);
    assert_eq!(dec.decode(&frame).unwrap(), small);
}

#[test]
fn batch_decompression_bomb_is_rejected() {
    let mut enc = BatchCodec::new();
    enc.enable_compression(Compression::Flate, 0);
    let frame = enc.encode(&[vec![0u8; 1_000_000]]).unwrap();
    assert!(frame.len() < 5_000);
    let mut dec = BatchCodec::new();
    dec.enable_compression(Compression::Flate, 0);
    dec.set_max_decompressed(100_000);
    assert!(dec.decode(&frame).is_err());
}

#[test]
fn batch_packet_count_and_garbage_are_rejected() {
    let many: Vec<Vec<u8>> = (0..crate::batch::MAX_PACKETS_PER_BATCH + 1)
        .map(|_| vec![1])
        .collect();
    let frame = encode_plain(&many);
    assert!(decode_plain(&frame).is_err());
    assert!(decode_plain(&[]).is_err());
    assert!(decode_plain(&[0x00]).is_err());
    assert!(decode_plain(&[0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0x0F]).is_err());
    let mut dec = BatchCodec::new();
    dec.enable_compression(Compression::Flate, 0);
    assert!(dec.decode(&[0xFE, 0x00, 1, 2, 3]).is_err());
    assert!(dec.decode(&[0xFE, 0x01, 0xff, 0xff]).is_err());
    assert!(dec.decode(&[0xFE, 0x42, 1, 2, 3]).is_err());
}

struct XorCipher(u8);
impl crate::batch::BatchCipher for XorCipher {
    fn encrypt(&mut self, payload: Vec<u8>) -> Vec<u8> {
        payload.into_iter().map(|b| b ^ self.0).collect()
    }
    fn decrypt(&mut self, payload: Vec<u8>) -> crate::Result<Vec<u8>> {
        Ok(payload.into_iter().map(|b| b ^ self.0).collect())
    }
}

#[test]
fn batch_cipher_seam_wraps_everything_after_the_frame_byte() {
    let packets = vec![vec![1, 2, 3], vec![4, 5]];
    let mut enc = BatchCodec::new();
    enc.enable_compression(Compression::Flate, 0);
    enc.set_cipher(Box::new(XorCipher(0x5a)));
    let frame = enc.encode(&packets).unwrap();
    assert_eq!(frame[0], 0xFE);
    let mut dec = BatchCodec::new();
    dec.enable_compression(Compression::Flate, 0);
    dec.set_cipher(Box::new(XorCipher(0x5a)));
    assert_eq!(dec.decode(&frame).unwrap(), packets);
}

// ---------------------------------------------------------------------------------------------
// codec
// ---------------------------------------------------------------------------------------------

#[test]
fn varints_round_trip_and_reject_overlong() {
    let mut w = Writer::new();
    for v in [0u32, 1, 127, 128, 300, u32::MAX] {
        w.var_u32(v);
    }
    for v in [0i32, -1, 1, i32::MIN, i32::MAX] {
        w.var_i32(v);
    }
    for v in [0i64, -1, i64::MIN, i64::MAX] {
        w.var_i64(v);
    }
    let mut r = Reader::new(w.as_slice());
    for v in [0u32, 1, 127, 128, 300, u32::MAX] {
        assert_eq!(r.var_u32().unwrap(), v);
    }
    for v in [0i32, -1, 1, i32::MIN, i32::MAX] {
        assert_eq!(r.var_i32().unwrap(), v);
    }
    for v in [0i64, -1, i64::MIN, i64::MAX] {
        assert_eq!(r.var_i64().unwrap(), v);
    }
    assert!(Reader::new(&[0x80; 6]).var_u32().is_err());
    assert!(Reader::new(&[0x80; 11]).var_u64().is_err());
}

#[test]
fn uuid_wire_order_is_two_little_endian_halves() {
    let id = Uuid::from_bytes([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]);
    let mut w = Writer::new();
    w.uuid(&id);
    assert_eq!(
        w.as_slice(),
        [7, 6, 5, 4, 3, 2, 1, 0, 15, 14, 13, 12, 11, 10, 9, 8]
    );
    assert_eq!(Reader::new(w.as_slice()).uuid().unwrap(), id);
}

// ---------------------------------------------------------------------------------------------
// malformed input never panics
// ---------------------------------------------------------------------------------------------

#[test]
fn truncated_packets_never_panic() {
    for v in ProtocolVersion::all() {
        for p in samples(v) {
            let bytes = p.encode(v).unwrap();
            for cut in 0..bytes.len() {
                let _ = Packet::decode(&bytes[..cut], v);
                let _ = Packet::decode_strict(&bytes[..cut], v);
            }
        }
    }
}

#[test]
fn random_bytes_never_panic() {
    // xorshift, deterministic
    let mut s: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    for v in ProtocolVersion::all() {
        for _ in 0..3000 {
            let len = (next() % 200) as usize;
            let mut data: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            // Bias the id so every packet decoder gets exercised.
            let kinds = PacketKind::ALL;
            let kind = kinds[(next() % kinds.len() as u64) as usize];
            if let Some(id) = kind.id(v) {
                let mut w = Writer::new();
                PacketHeader::new(id).encode(&mut w);
                w.raw(&data);
                data = w.into_inner();
            }
            let _ = Packet::decode(&data, v);
        }
    }
    let mut dec = BatchCodec::new();
    dec.enable_compression(Compression::Flate, 0);
    for _ in 0..2000 {
        let len = (next() % 100) as usize;
        let data: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        let _ = dec.decode(&data);
        let _ = decode_plain(&data);
        let _ = login::parse_connection_request(&data);
    }
}

#[test]
fn huge_declared_counts_do_not_allocate() {
    // varuint32 count of 4 billion followed by nothing.
    let mut w = Writer::new();
    w.var_u32(u32::MAX);
    let mut r = Reader::new(w.as_slice());
    assert!(r.array_with(1, |r| r.u8()).is_err());
    let mut w = Writer::new();
    PacketHeader::new(PacketKind::PlayerList.id(V2225).unwrap()).encode(&mut w);
    w.var_u32(u32::MAX);
    assert!(Packet::decode(w.as_slice(), V2225).is_err());
}

// ---------------------------------------------------------------------------------------------
// login
// ---------------------------------------------------------------------------------------------

fn client_data_json() -> serde_json::Value {
    use base64::Engine as _;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    serde_json::json!({
        "DeviceOS": 7,
        "DeviceModel": "PC",
        "DeviceId": "dev-id",
        "GameVersion": "1.26.60",
        "LanguageCode": "ja_JP",
        "ServerAddress": "127.0.0.1:19132",
        "ClientRandomId": 123456789,
        "CurrentInputMode": 1,
        "DefaultInputMode": 1,
        "GuiScale": -1,
        "UIProfile": 0,
        "SkinId": "skin-id",
        "SkinData": b64(&[1; 16]),
        "SkinImageWidth": 2,
        "SkinImageHeight": 2,
        "SkinResourcePatch": b64(b"{}"),
        "SkinGeometryData": b64(b"{}"),
        "SkinGeometryDataEngineVersion": b64(b"1.14.0"),
        "SkinAnimationData": "",
        "AnimatedImageData": [],
        "CapeData": "",
        "CapeId": "",
        "CapeImageWidth": 0,
        "CapeImageHeight": 0,
        "PremiumSkin": false,
        "PersonaSkin": true,
        "CapeOnClassicSkin": false,
        "SkinColor": "#ff0000ff",
        "ArmSize": "wide",
        "PersonaPieces": [{
            "IsDefault": true, "PackId": uuid(5).to_string(), "PieceId": "p1",
            "PieceType": "persona_hair", "ProductId": ""
        }],
        "PieceTintColors": [{
            "PieceType": "persona_hair", "Colors": ["#ff000000", "#ff111111", "#ff222222", "#ff333333"]
        }],
        "TrustedSkin": true,
        "OverrideSkin": false,
        "ProfileHash": "",
    })
}

#[test]
fn login_self_signed_chain() {
    let id = uuid(9);
    let request = login::build_unsigned_request("Steve", id, "", &client_data_json());
    let parsed = login::parse_connection_request(&request).unwrap();
    assert_eq!(parsed.identity.display_name, "Steve");
    assert_eq!(parsed.identity.uuid, id);
    assert!(parsed.identity.xuid.is_empty());
    assert!(!parsed.identity.client_public_key.is_empty());
    assert_eq!(parsed.client.device_os, 7);
    assert_eq!(parsed.client.language_code, "ja_JP");
    assert_eq!(parsed.client.server_address, "127.0.0.1:19132");
    assert_eq!(parsed.client.client_random_id, 123_456_789);
    assert_eq!(parsed.skin.skin_id, "skin-id");
    assert_eq!(parsed.skin.image_data, vec![1; 16]);
    assert_eq!(parsed.skin.persona_pieces[0].piece_type, "persona_hair");
    let Authentication::Unverified(auth) = &parsed.authentication;
    assert_eq!(auth.kind, ChainKind::SelfSigned);
    assert!(!auth.claims_xbox_live);
    assert_eq!(auth.jwts.len(), 2, "one chain element plus the client data");
    assert!(auth.jwts[0].signing_input.contains('.'));
    assert!(auth.jwts[0].x5u.is_some());
    // The wire skin converts without losing the essentials.
    let skin = parsed.skin.to_wire_skin();
    assert_eq!(skin.skin_id, "skin-id");
    assert_eq!(skin.arm_size, 1);
    assert_eq!(skin.colour, 0xff00_00ff);
    assert_eq!(
        skin.persona_pieces[0].piece_type,
        login::persona_piece_type("persona_hair")
    );
    assert_eq!(skin.piece_tints[0].piece_type, "hair");
    assert_eq!(skin.piece_tints[0].colours[1], 0xff11_1111);
}

#[test]
fn login_xbox_claim_is_flagged_but_not_verified() {
    let request =
        login::build_unsigned_request("Steve", uuid(9), "2535428000000000", &client_data_json());
    let parsed = login::parse_connection_request(&request).unwrap();
    assert_eq!(parsed.identity.xuid, "2535428000000000");
    assert!(parsed.authentication.claims_xbox_live());
}

fn jwt(payload: serde_json::Value) -> String {
    use base64::Engine as _;
    let e = |v: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
    format!(
        "{}.{}.{}",
        e(r#"{"alg":"ES384"}"#),
        e(&payload.to_string()),
        e("sig")
    )
}

fn framed(chain_json: &str, client: &str) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(chain_json.len() as i32).to_le_bytes());
    out.extend_from_slice(chain_json.as_bytes());
    out.extend_from_slice(&(client.len() as i32).to_le_bytes());
    out.extend_from_slice(client.as_bytes());
    out
}

#[test]
fn login_token_form_derives_identity_from_xuid() {
    let token = jwt(serde_json::json!({
        "xid": "2535428000000000", "xname": "TokenSteve", "mid": "playfab", "tid": "20CA2",
        "cpk": "cHVibGlja2V5", "ipt": "PlayFab"
    }));
    let outer = serde_json::json!({
        "Certificate": serde_json::json!({"chain": []}).to_string(),
        "AuthenticationType": 0,
        "Token": token,
    });
    let request = framed(&outer.to_string(), &jwt(client_data_json()));
    let parsed = login::parse_connection_request(&request).unwrap();
    assert_eq!(parsed.identity.display_name, "TokenSteve");
    assert_eq!(parsed.identity.xuid, "2535428000000000");
    assert_eq!(parsed.identity.playfab_id, "playfab");
    assert_eq!(parsed.identity.client_public_key, "cHVibGlja2V5");
    assert_eq!(
        parsed.identity.uuid,
        login::identity_from_xuid("2535428000000000")
    );
    assert_eq!(parsed.identity.uuid.get_version_num(), 3);
    let Authentication::Unverified(auth) = &parsed.authentication;
    assert_eq!(auth.kind, ChainKind::Token);
    assert!(auth.claims_xbox_live);

    // An explicit leguuid wins.
    let token = jwt(serde_json::json!({
        "xname": "Offline", "leguuid": uuid(4).to_string(), "cpk": "a2V5"
    }));
    let outer = serde_json::json!({ "AuthenticationType": 2, "Token": token });
    let parsed =
        login::parse_connection_request(&framed(&outer.to_string(), &jwt(client_data_json())))
            .unwrap();
    assert_eq!(parsed.identity.uuid, uuid(4));
    assert!(!parsed.authentication.claims_xbox_live());
}

#[test]
fn login_legacy_three_element_chain() {
    let first = jwt(serde_json::json!({"identityPublicKey": "a2V5MQ=="}));
    let second = jwt(serde_json::json!({"identityPublicKey": "a2V5Mg=="}));
    let third = jwt(serde_json::json!({
        "identityPublicKey": "a2V5Mw==",
        "extraData": {"displayName": "Chain", "identity": uuid(6).to_string(), "XUID": "42", "titleId": "896928775"}
    }));
    let chain = serde_json::json!({"chain": [first, second, third]}).to_string();
    let parsed =
        login::parse_connection_request(&framed(&chain, &jwt(client_data_json()))).unwrap();
    assert_eq!(parsed.identity.title_id, "896928775");
    assert_eq!(parsed.identity.client_public_key, "a2V5Mw==");
    let Authentication::Unverified(auth) = &parsed.authentication;
    assert_eq!(auth.kind, ChainKind::MojangChain);
    assert_eq!(auth.jwts.len(), 4);
}

#[test]
fn login_rejects_bad_input() {
    let good = login::build_unsigned_request("Steve", uuid(9), "", &client_data_json());
    // Every truncation fails or parses, never panics; the full request still parses.
    for cut in 0..good.len() {
        let _ = login::parse_connection_request(&good[..cut]);
    }
    assert!(login::parse_connection_request(&good[..good.len() - 1]).is_err());
    let mut trailing = good.clone();
    trailing.push(0);
    assert!(login::parse_connection_request(&trailing).is_err());
    // Guest authentication, bad chain length, nil uuid, empty name, negative length.
    let guest = serde_json::json!({"AuthenticationType": 1, "chain": []}).to_string();
    assert!(login::parse_connection_request(&framed(&guest, &jwt(client_data_json()))).is_err());
    let two =
        serde_json::json!({"chain": [jwt(serde_json::json!({})), jwt(serde_json::json!({}))]})
            .to_string();
    assert!(login::parse_connection_request(&framed(&two, &jwt(client_data_json()))).is_err());
    assert!(
        login::parse_connection_request(&login::build_unsigned_request(
            "Steve",
            Uuid::nil(),
            "",
            &client_data_json()
        ))
        .is_err()
    );
    assert!(
        login::parse_connection_request(&login::build_unsigned_request(
            "",
            uuid(1),
            "",
            &client_data_json()
        ))
        .is_err()
    );
    assert!(login::parse_connection_request(&(-1i32).to_le_bytes()).is_err());
    assert!(login::parse_connection_request(&[]).is_err());
}

#[test]
fn md5_known_vectors() {
    let hex = |d: [u8; 16]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(hex(login::md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(hex(login::md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(
        hex(login::md5(b"The quick brown fox jumps over the lazy dog")),
        "9e107d9d372bb6826bd81d3542a419d6"
    );
    // A message longer than one block.
    assert_eq!(
        hex(login::md5(&[b'a'; 100])),
        "36a92cc94a9e0fa21f625f8bfb007adf"
    );
}

// ---------------------------------------------------------------------------------------------
// data tables
// ---------------------------------------------------------------------------------------------

use crate::blocks::{self, StateValue};
use std::collections::BTreeMap;

/// Java ids from `blocks.json` of 26.3: air 0, stone 1, grass_block 8 (snowy) / 9, dirt 10,
/// bedrock 88.
///
/// What this checks against: the hash input bytes are rebuilt here by hand from the layout of
/// dragonfly's `networkBlockHash` (server/world/network_block_hash.go) and the Bedrock state of each
/// block as listed in dragonfly's `block_states.nbt` (air, stone, grass_block and dirt have no
/// states, bedrock has the byte state `infiniburn_bit`). No Go toolchain or real client was
/// available, so the only outside anchor is the widely known Bedrock network id of air
/// (-604749536), which the table reproduces.
#[test]
fn block_table_end_to_end_for_basic_blocks() {
    fn manual(name: &str, byte_props: &[(&str, u8)]) -> u32 {
        let mut d: Vec<u8> = vec![10, 0, 0, 8];
        let s = |d: &mut Vec<u8>, t: &str| {
            d.extend((t.len() as u16).to_le_bytes());
            d.extend(t.as_bytes());
        };
        s(&mut d, "name");
        s(&mut d, name);
        d.push(10);
        s(&mut d, "states");
        for (k, v) in byte_props {
            d.push(1);
            s(&mut d, k);
            d.push(*v);
        }
        d.extend([0, 0]);
        let mut h: u32 = 2_166_136_261;
        for b in d {
            h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
        }
        h
    }
    assert_eq!(blocks::java_state_to_bedrock(0) as i32, -604_749_536, "air");
    assert_eq!(
        blocks::java_state_to_bedrock(0),
        manual("minecraft:air", &[])
    );
    assert_eq!(
        blocks::java_state_to_bedrock(1),
        manual("minecraft:stone", &[])
    );
    assert_eq!(
        blocks::java_state_to_bedrock(10),
        manual("minecraft:dirt", &[])
    );
    assert_eq!(
        blocks::java_state_to_bedrock(88),
        manual("minecraft:bedrock", &[("infiniburn_bit", 0)])
    );
    // Both snowy variants of grass collapse to the same Bedrock state.
    let grass = manual("minecraft:grass_block", &[]);
    assert_eq!(blocks::java_state_to_bedrock(8), grass);
    assert_eq!(blocks::java_state_to_bedrock(9), grass);
    // The public hash function agrees with the manual construction.
    let mut states = BTreeMap::new();
    states.insert("infiniburn_bit".to_owned(), StateValue::Byte(0));
    assert_eq!(
        blocks::network_block_hash("minecraft:bedrock", &states),
        blocks::java_state_to_bedrock(88)
    );
    assert_eq!(
        blocks::network_block_hash("minecraft:unknown", &BTreeMap::new()),
        0xffff_fffe
    );
}

#[test]
fn block_table_shape() {
    assert!(blocks::try_java_state_to_bedrock(blocks::JAVA_STATE_COUNT - 1).is_some());
    assert_eq!(
        blocks::try_java_state_to_bedrock(blocks::JAVA_STATE_COUNT),
        None
    );
    assert_eq!(
        blocks::java_state_to_bedrock(u32::MAX),
        blocks::UNKNOWN_BLOCK
    );
    // Only the Java-only test blocks (test_block 25095..=25098, test_instance_block 25099) have
    // no Bedrock counterpart.
    let unknown: Vec<u32> = (0..blocks::JAVA_STATE_COUNT)
        .filter(|s| blocks::java_state_to_bedrock(*s) == blocks::UNKNOWN_BLOCK)
        .collect();
    assert_eq!(unknown, (25095..=25099).collect::<Vec<_>>());
    // Water levels 0..16 are distinct Bedrock states.
    let water: std::collections::HashSet<u32> =
        (89..105).map(blocks::java_state_to_bedrock).collect();
    assert_eq!(water.len(), 16);
}

#[test]
fn biome_table() {
    assert_eq!(
        crate::biomes::java_biome_to_bedrock("minecraft:plains"),
        Some(crate::biomes::PLAINS)
    );
    assert_eq!(crate::biomes::java_biome_to_bedrock("minecraft:nope"), None);
    assert!(crate::biomes::all().count() > 60);
}

#[test]
fn generated_payloads_decode_and_re_encode_identically() {
    use crate::data;
    let v = ProtocolVersion::newest();
    let reg = data::item_registry();
    assert!(reg.items.len() > 1000);
    assert!(reg.items.iter().any(|i| i.name == "minecraft:stone"));
    let cc = data::creative_content();
    assert!(cc.items.len() > 1000 && !cc.groups.is_empty());
    assert!(
        cc.items
            .iter()
            .all(|i| (i.group_index as usize) < cc.groups.len())
    );
    let bd = data::biome_definition_list();
    assert!(bd.definitions.len() > 60);
    assert!(bd.string_list.iter().any(|s| s == "plains"));
    let ids = data::available_actor_identifiers();
    assert!(ids.identifiers.get("idlist").is_some());
    // Re-encoding gives back the committed bytes (the decoders are lossless for this data).
    assert_eq!(body(reg, v), data::ITEM_REGISTRY_BODY);
    assert_eq!(body(cc, v), data::CREATIVE_CONTENT_BODY);
    assert_eq!(body(bd, v), data::BIOME_DEFINITION_LIST_BODY);
    assert_eq!(body(ids, v), data::AVAILABLE_ACTOR_IDENTIFIERS_BODY);
    // Item names resolve to the registry ids.
    let stone = reg
        .items
        .iter()
        .find(|i| i.name == "minecraft:stone")
        .unwrap();
    assert_eq!(
        data::java_item_to_bedrock("minecraft:stone").map(|x| x.0),
        Some(stone.runtime_id)
    );
}

// ---------------------------------------------------------------------------------------------
// chunks
// ---------------------------------------------------------------------------------------------

#[test]
fn chunk_storage_encoding() {
    use crate::chunk::*;
    // Uniform storage: header 1, then the single palette entry (zigzag varint).
    let mut w = Writer::new();
    encode_storage(&mut w, &vec![5u32; STORAGE_LEN]).unwrap();
    assert_eq!(w.as_slice(), [1, 10]);
    // Two values: 1 bit per block -> 128 words of 32 blocks.
    let mut values = vec![0u32; STORAGE_LEN];
    values[storage_index(0, 1, 0)] = 7;
    let mut w = Writer::new();
    encode_storage(&mut w, &values).unwrap();
    let b = w.into_inner();
    assert_eq!(b[0], (1 << 1) | 1);
    assert_eq!(b.len(), 1 + 128 * 4 + 1 + 2);
    // Block index 1 (x=0,z=0,y=1) is bit 1 of the first word.
    assert_eq!(u32::from_le_bytes([b[1], b[2], b[3], b[4]]), 0b10);
    assert_eq!(b[1 + 512], 4); // palette count 2, zigzag
    // Wrong length is an error.
    assert!(encode_storage(&mut Writer::new(), &[0; 3]).is_err());
    // Many distinct values pick a wider format.
    let many: Vec<u32> = (0..STORAGE_LEN as u32).map(|i| i % 20).collect();
    let mut w = Writer::new();
    encode_storage(&mut w, &many).unwrap();
    assert_eq!(w.as_slice()[0], (5 << 1) | 1);
}

#[test]
fn chunk_column_payload_layout() {
    use crate::chunk::*;
    let stone = blocks::java_state_to_bedrock(1);
    let payload = encode_column(-4, 24, 1, |_, _, _, _| stone).unwrap();
    // Every sub-chunk is uniform: version 9, 1 layer, signed index, header 1, palette entry.
    let first = uniform_sub_chunk(-4, stone);
    assert_eq!(&payload[..first.len()], &first[..]);
    assert_eq!(first[0], 9);
    assert_eq!(first[2] as i8, -4);
    let sub_len = first.len();
    // After 24 sub-chunks: 24 biome storages (first uniform, rest "copy previous"), border byte.
    let biomes = &payload[24 * sub_len..];
    assert_eq!(biomes[0], 1);
    assert_eq!(biomes[2], 0xFF);
    assert_eq!(*biomes.last().unwrap(), 0);
    let lc = LevelChunk::full(ChunkPos { x: 0, z: 0 }, 0, 24, payload);
    let p: Packet = lc.into();
    assert!(Packet::decode_strict(&p.encode(V2225).unwrap(), V2225).is_ok());
}

mod item_extra {
    use super::*;

    fn stack_bytes(network_id: i32, extra: ItemExtra) -> Vec<u8> {
        let mut w = Writer::new();
        ItemStack {
            network_id,
            count: 1,
            metadata: 0,
            block_runtime_id: 0,
            extra,
        }
        .encode(&mut w);
        w.into_inner()
    }

    fn instance_bytes(network_id: i16, extra: ItemExtra) -> Vec<u8> {
        let mut w = Writer::new();
        ItemInstance {
            network_id,
            count: 1,
            metadata: 0,
            stack_network_id: None,
            block_runtime_id: 0,
            extra,
        }
        .encode(&mut w);
        w.into_inner()
    }

    #[test]
    fn non_air_items_always_get_the_default_blob() {
        // varint id 5, u16 count, varint meta 0, varint block 0, then len 10 + ten zero bytes.
        let b = stack_bytes(5, ItemExtra::standard());
        assert_eq!(b[b.len() - 11..], [10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let b = instance_bytes(5, ItemExtra::standard());
        assert_eq!(b[b.len() - 11..], [10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        // Air carries a zero length blob, whatever the extra says.
        assert_eq!(*instance_bytes(0, ItemExtra::standard()).last().unwrap(), 0);
        assert_eq!(
            *stack_bytes(0, ItemExtra::shield(3)).last().unwrap(),
            0,
            "air never writes user data"
        );
    }

    #[test]
    fn default_blob_decodes_back_to_the_standard_value() {
        let b = instance_bytes(5, ItemExtra::standard());
        let mut r = Reader::new(&b);
        let back = ItemInstance::decode(&mut r).unwrap();
        assert_eq!(back.extra, ItemExtra::standard());
        assert_eq!(back.extra.data().unwrap(), ItemExtraData::default());
    }

    #[test]
    fn shield_blob_has_the_blocking_tick() {
        let b = instance_bytes(5, ItemExtra::shield(-7));
        assert_eq!(b[b.len() - 19], 18);
        let mut r = Reader::new(&b);
        let back = ItemInstance::decode(&mut r).unwrap();
        assert!(r.is_empty());
        assert_eq!(back.extra.data().unwrap().blocking_tick, Some(-7));
    }

    #[test]
    fn full_data_round_trips_and_garbage_is_rejected() {
        let data = ItemExtraData {
            nbt: Some(Compound::new().with("Damage", Tag::Int(4))),
            can_place_on: vec!["minecraft:stone".into()],
            can_break: vec!["minecraft:dirt".into(), "minecraft:sand".into()],
            blocking_tick: None,
        };
        let extra = ItemExtra::from_data(&data).unwrap();
        assert_eq!(extra.data().unwrap(), data);
        // A blob that does not parse (bad marker) must not decode.
        let mut w = Writer::new();
        w.var_i32(5);
        w.u16(1);
        w.var_u32(0);
        w.var_i32(0);
        w.byte_slice(&[9, 9, 0, 0]);
        let b = w.into_inner();
        assert!(ItemStack::decode(&mut Reader::new(&b)).is_err());
    }
}

#[test]
fn creative_block_items_without_states_carry_their_block_hash() {
    let registry = crate::data::item_registry();
    let creative = crate::data::creative_content();
    for name in ["minecraft:stone", "minecraft:dirt"] {
        let id = i32::from(
            registry
                .items
                .iter()
                .find(|i| i.name == name)
                .unwrap_or_else(|| panic!("{name} not in registry"))
                .runtime_id,
        );
        let entry = creative
            .items
            .iter()
            .find(|e| e.item.network_id == id)
            .unwrap_or_else(|| panic!("{name} not in creative content"));
        assert_eq!(
            entry.item.block_runtime_id,
            crate::blocks::network_block_hash_simple(name) as i32,
            "{name}"
        );
    }
    // Bedrock has one state (`infiniburn_bit`), so it was already handled; check it still is.
    let bedrock = registry
        .items
        .iter()
        .find(|i| i.name == "minecraft:bedrock")
        .unwrap();
    let entry = creative
        .items
        .iter()
        .find(|e| e.item.network_id == i32::from(bedrock.runtime_id))
        .unwrap();
    let states = BTreeMap::from([("infiniburn_bit".to_owned(), blocks::StateValue::Byte(0))]);
    assert_eq!(
        entry.item.block_runtime_id,
        blocks::network_block_hash("minecraft:bedrock", &states) as i32
    );
    // A non-block item keeps 0.
    let stick = registry
        .items
        .iter()
        .find(|i| i.name == "minecraft:stick")
        .unwrap();
    let entry = creative
        .items
        .iter()
        .find(|e| e.item.network_id == i32::from(stick.runtime_id))
        .unwrap();
    assert_eq!(entry.item.block_runtime_id, 0);
}

/// A count read from the wire must never size an allocation: every packet below gets a huge
/// count (and the largest legal-looking one) with almost no data behind it and must fail
/// cleanly.
#[test]
fn huge_counts_with_tiny_bodies_are_rejected() {
    const HUGE: [u8; 5] = [0xff, 0xff, 0xff, 0xff, 0x0f];
    let packet = |kind: PacketKind, version: ProtocolVersion, body: &[u8]| {
        let mut w = Writer::new();
        PacketHeader::new(kind.id(version).unwrap()).encode(&mut w);
        w.raw(body);
        w.into_inner()
    };
    for version in ProtocolVersion::all() {
        let mut cases: Vec<(PacketKind, Vec<u8>)> = Vec::new();
        // Text (translation): needs_translation, category 2, type 2, message "a", parameter count.
        let mut text = vec![0, 2, text_type::TRANSLATION, 1, b'a'];
        text.extend_from_slice(&HUGE);
        cases.push((PacketKind::Text, text));
        // The same with a count the remaining input could satisfy but the limit forbids.
        let mut text = vec![0, 2, text_type::TRANSLATION, 1, b'a', 5];
        text.extend_from_slice(&[1, b'p', 1, b'p', 1, b'p', 1, b'p', 1, b'p']);
        cases.push((PacketKind::Text, text));
        // InventoryTransaction: legacy id, legacy slots present + huge count.
        let mut tx = vec![0, 1];
        tx.extend_from_slice(&HUGE);
        cases.push((PacketKind::InventoryTransaction, tx));
        // InventoryTransaction: no legacy slots, kind 0, huge action count.
        let mut tx = vec![0, 0, 0];
        tx.extend_from_slice(&HUGE);
        cases.push((PacketKind::InventoryTransaction, tx));
        // ItemStackRequest, ResourcePackClientResponse (send packs), PlayerList.
        cases.push((PacketKind::ItemStackRequest, HUGE.to_vec()));
        let mut rp = vec![2, 0, 0];
        rp.extend_from_slice(&HUGE);
        cases.push((PacketKind::ResourcePackClientResponse, rp));
        cases.push((PacketKind::PlayerList, HUGE.to_vec()));
        cases.push((PacketKind::SetActorData, {
            let mut v = vec![1];
            v.extend_from_slice(&HUGE);
            v
        }));
        for (kind, body) in cases {
            let Some(_) = kind.id(version) else { continue };
            let bytes = packet(kind, version, &body);
            assert!(
                Packet::decode_strict(&bytes, version).is_err(),
                "{kind:?} accepted a huge count in {version:?}"
            );
        }
    }
}

/// Actor data keys and flag bits as listed by gophertunnel's `entity_metadata.go` (protocol
/// 2225, the order of the vanilla `ActorDataIDs` / `ActorFlags`); Cloudburst's version-by-version
/// `insert(...)` history confirms the flag shifts (`CAN_DASH` inserted at 46 in 1.19.x).
#[test]
fn actor_data_keys_and_flags_match_the_protocol_tables() {
    assert_eq!(entity_data::FLAGS, 0);
    assert_eq!(entity_data::VARIANT, 2);
    assert_eq!(entity_data::NAME, 4);
    assert_eq!(entity_data::OWNER, 5);
    assert_eq!(entity_data::AIR_SUPPLY, 7);
    assert_eq!(entity_data::VALUE, 15);
    assert_eq!(entity_data::SWELL_DIRECTION, 21);
    assert_eq!(entity_data::PLAYER_FLAGS, 26);
    assert_eq!(entity_data::SCALE, 38);
    assert_eq!(entity_data::AIR_SUPPLY_MAX, 42);
    assert_eq!(entity_data::WIDTH, 53);
    assert_eq!(entity_data::HEIGHT, 54);
    assert_eq!(entity_data::FUSE_TIME, 55);
    assert_eq!(entity_data::FLAGS_EXTENDED, 92);
    assert_eq!(entity_flag::ON_FIRE, 0);
    assert_eq!(entity_flag::SNEAKING, 1);
    assert_eq!(entity_flag::SPRINTING, 3);
    assert_eq!(entity_flag::USING_ITEM, 4);
    assert_eq!(entity_flag::INVISIBLE, 5);
    assert_eq!(entity_flag::POWERED, 9);
    assert_eq!(entity_flag::IGNITED, 10);
    assert_eq!(entity_flag::BABY, 11);
    assert_eq!(entity_flag::ALWAYS_SHOW_NAME, 15);
    assert_eq!(entity_flag::NO_AI, 16);
    assert_eq!(entity_flag::WALL_CLIMBING, 18);
    assert_eq!(entity_flag::CHARGED, 27);
    assert_eq!(entity_flag::GLIDING, 32);
    assert_eq!(entity_flag::BREATHING, 35);
    assert_eq!(entity_flag::HAS_COLLISION, 48);
    assert_eq!(entity_flag::SWIMMING, 57);
    assert_eq!(entity_flag::BLOCKING, 72);
    assert_eq!(entity_flag::CRAWLING, 114);
    // The derived mob flags sit between anchors that the assertions above pin down.
    assert_eq!(entity_flag::CHESTED, entity_flag::BREATHING + 1);
    assert_eq!(entity_flag::CAN_DASH + 2, entity_flag::HAS_COLLISION);
    assert_eq!(entity_flag::HAS_DASH_COOLDOWN, entity_flag::SONIC_BOOM + 1);
    assert_eq!(entity_flag::SEARCHING + 1, entity_flag::CRAWLING);
    assert_eq!(entity_flag::SCENTING, entity_flag::SEARCHING - 3);
}

#[test]
fn flags_from_64_live_in_the_extended_field() {
    use crate::packets::{EntityMetadata, MetadataValue, entity_data, entity_flag};
    let mut m = EntityMetadata::new();
    m.set_flag(entity_flag::SNEAKING, true);
    m.set_flag(entity_flag::RAM_ATTACK, true);
    m.set_flag(entity_flag::DIGGING, true);
    assert_eq!(m.get(entity_data::FLAGS), Some(&MetadataValue::Long(1 << 1)));
    assert_eq!(
        m.get(entity_data::FLAGS_EXTENDED),
        Some(&MetadataValue::Long((1 << (97 - 64)) | (1 << (106 - 64))))
    );
    m.set_flag(entity_flag::RAM_ATTACK, false);
    assert_eq!(
        m.get(entity_data::FLAGS_EXTENDED),
        Some(&MetadataValue::Long(1 << (106 - 64)))
    );
}

#[test]
fn entity_data_keys_match_the_gophertunnel_table() {
    use crate::packets::entity_data;
    assert_eq!(entity_data::FREEZING_EFFECT_STRENGTH, 120);
    assert_eq!(entity_data::GOAT_HORN_COUNT, 122);
    assert_eq!(entity_data::POSE_INDEX, 79);
    assert_eq!(entity_data::LEASH_HOLDER, 37);
}

#[test]
fn transfer_wire_layout() {
    let packet = Transfer {
        address: "a.b".into(),
        port: 19132,
        reload_world: false,
    };
    // string, u16 little endian, bool, then the absent optionals (one in 2225, two in 2259).
    let expected = |optionals: usize| {
        let mut bytes = vec![3, b'a', b'.', b'b', 0xBC, 0x4A, 0];
        bytes.extend(std::iter::repeat_n(0, optionals));
        bytes
    };
    for (version, optionals) in [(V2225, 1), (V2259, 2)] {
        let mut w = Writer::new();
        packet.encode(&mut w, version).unwrap();
        assert_eq!(w.as_slice(), expected(optionals).as_slice(), "{version:?}");
    }
}

#[test]
fn camera_packet_wire_layout() {
    for version in [V2225, V2259] {
        let mut w = Writer::new();
        CameraInstruction {
            set_preset: Some(3),
            attach_to_entity: Some(9),
            ..CameraInstruction::default()
        }
        .encode(&mut w, version)
        .unwrap();
        let mut expected = vec![1, 3, 0, 0, 0];
        expected.extend([0; 7]); // ease, pos, rot, facing, view offset, entity offset, default
        expected.push(0); // removeIgnoreStartingValuesComponent
        expected.extend([0, 0, 0, 0, 0, 0]); // clear, fade, target, remove target, fov, spline
        expected.push(1);
        expected.extend(9i64.to_le_bytes());
        expected.push(0); // detach
        assert_eq!(w.as_slice(), expected.as_slice(), "{version:?}");

        // A set instruction with a position, a rotation and a point to face.
        let mut w = Writer::new();
        CameraInstruction {
            set_preset: Some(1),
            position: Some(Vec3::new(1.0, 2.0, 3.0)),
            rotation: Some((4.0, 5.0)),
            facing: Some(Vec3::new(6.0, 7.0, 8.0)),
            ..CameraInstruction::default()
        }
        .encode(&mut w, version)
        .unwrap();
        let mut expected = vec![1, 1, 0, 0, 0, 0]; // present, preset, ease absent
        expected.push(1);
        for v in [1.0f32, 2.0, 3.0] {
            expected.extend(v.to_le_bytes());
        }
        expected.push(1);
        for v in [4.0f32, 5.0] {
            expected.extend(v.to_le_bytes());
        }
        expected.push(1);
        for v in [6.0f32, 7.0, 8.0] {
            expected.extend(v.to_le_bytes());
        }
        expected.extend([0; 3]); // view offset, entity offset, default
        expected.push(0); // removeIgnoreStartingValuesComponent
        expected.extend([0; 6]); // clear, fade, target, remove target, fov, spline
        expected.extend([0, 0]); // attach, detach
        assert_eq!(w.as_slice(), expected.as_slice(), "{version:?}");

        let mut w = Writer::new();
        CameraPresets {
            presets: vec![CameraPreset { name: "a".into(), parent: "b".into(), aim_assist: None }],
        }
        .encode(&mut w, version)
        .unwrap();
        // One preset, its two names, 20 absent optionals, the rotation flag and the absent rotation.
        let mut expected = vec![1, 1, b'a', 1, b'b'];
        expected.extend([0; 22]);
        assert_eq!(w.as_slice(), expected.as_slice(), "{version:?}");
    }
}

#[test]
fn every_mapped_block_state_has_a_palette_entry() {
    let no_palette: Vec<u32> = (0..blocks::JAVA_STATE_COUNT)
        .filter(|s| blocks::java_state_to_bedrock(*s) != blocks::UNKNOWN_BLOCK)
        .filter(|s| blocks::carried_block(*s).is_none())
        .collect();
    assert!(no_palette.is_empty(), "{} states without a Bedrock palette entry", no_palette.len());
}

#[test]
fn pack_ui_and_furnace_wire_layouts_match_both_protocols() {
    // Independent fixtures: fixed-width little-endian pack fields and hotbar slot;
    // furnace enums are signed ZigZag varints, unlike the unsigned packet ID 351.
    for v in [V2225, V2259] {
        let encode = |p: Packet| p.encode(v).unwrap();
        assert_eq!(encode(ResourcePackChunkRequest { uuid: "a".into(), chunk_index: 258 }.into()),
            vec![84, 1, 97, 2, 1, 0, 0]);
        assert_eq!(encode(ResourcePackChunkData {
            uuid: "a".into(), chunk_index: 1, data_offset: 256, data: vec![9, 8],
        }.into()), vec![83, 1, 97, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 2, 9, 8]);
        let mut info = vec![82, 1, 97, 0, 1, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 32];
        info.extend([0x11; 32]);
        info.extend([0, 6]);
        assert_eq!(encode(ResourcePackDataInfo {
            uuid: "a".into(), chunk_size: 256, chunk_count: 1, size: 2, sha256: vec![0x11; 32],
            premium: false, pack_type: 6,
        }.into()), info);
        assert_eq!(encode(GuiDataPickItem {
            item_name: "a".into(), item_effects: "".into(), hotbar_slot: 2,
        }.into()), vec![54, 1, 97, 0, 2, 0, 0, 0]);
        assert_eq!(encode(SetPlayerFurnaceOptions {
            furnace_type: 3, left_tab: 5, filtering: true, layout: 2,
        }.into()), vec![0xdf, 2, 3, 10, 1, 4]);
    }
}
