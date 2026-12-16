//! End-to-end tests: real core + real frontend on a loopback UDP socket, driven by the test
//! client of this crate. Every scenario runs for both supported protocol versions.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use composter_bedrock::test_client::{
    BedrockClient, ClientConfig, ClientError, Defect, Spawned, TestAuthority, decode_level_chunk,
    ping, refused_status,
};
use composter_bedrock::{
    AuthTrust, BedrockConfig, BedrockFrontend, KeyError, StartError, TokenKeySource, offline_uuid,
    online_uuid,
};
use composter_bedrock_protocol::blocks::java_state_to_bedrock;
use composter_bedrock_protocol::codec::{BlockPos, Vec3};
use composter_bedrock_protocol::data;
use composter_bedrock_protocol::packets::{
    CREATED_OUTPUT_SLOT, Chat, CommandRequest, FullContainerName, InventoryTransaction,
    ItemInstance, ItemStackRequest, ItemStackRequestEntry, MetadataValue, MobEquipment,
    MoveActorAbsolute, MovePlayer, Packet, PlayerAction, PlayerAuthInput, PlayerBlockAction,
    PlayerListEntry, RequestChunkRadius, StackAction, StackResponse, StackResponseSlot, StackSlot,
    Text, TransactionData, UseItemOnEntityData, UseItemTransactionData, actor_event, container_id,
    entity_data, entity_flag, game_mode, input_flag, move_actor_flags, move_mode, player_action,
    stack_status, use_item_action,
};
use composter_core::session::GameMode;
use composter_core::{CoreConfig, Server, ServerHandle};
use composter_raknet::Reliability;
use composter_world::{BlockState, FlatGenerator};

const VIEW: u8 = 3;
/// Chunks in a square of radius `VIEW`.
const CHUNKS: usize = (2 * VIEW as usize + 1) * (2 * VIEW as usize + 1);
const V2225: u32 = 2225;
const V2259: u32 = 2259;
/// Eye position of a player standing on the flat world's spawn (feet at y = -60).
const SPAWN_EYE: Vec3 = Vec3::new(0.5, -58.38, 0.5);
/// The same player as `AddPlayer` shows it: feet position, without the eye offset.
const SPAWN_FEET: Vec3 = Vec3::new(0.5, -60.0, 0.5);

struct TestServer {
    core: ServerHandle,
    frontend: Option<BedrockFrontend>,
    addr: SocketAddr,
}

impl TestServer {
    async fn start() -> Self {
        Self::start_with(|_| {}).await
    }

    async fn start_creative() -> Self {
        Self::start_in(GameMode::Creative, |_| {}).await
    }

    async fn start_with(tweak: impl FnOnce(&mut BedrockConfig)) -> Self {
        Self::start_in(GameMode::Survival, tweak).await
    }

    async fn start_in(mode: GameMode, tweak: impl FnOnce(&mut BedrockConfig)) -> Self {
        Self::start_trusting(mode, tweak, None).await
    }

    /// An online-mode server that trusts `authority`.
    async fn start_online(authority: &TestAuthority) -> Self {
        Self::start_online_with(authority.trust()).await
    }

    async fn start_online_with(trust: AuthTrust) -> Self {
        Self::start_trusting(GameMode::Survival, |c| c.online_mode = true, Some(trust)).await
    }

    async fn start_trusting(
        mode: GameMode,
        tweak: impl FnOnce(&mut BedrockConfig),
        trust: Option<AuthTrust>,
    ) -> Self {
        Self::start_capacity(mode, tweak, trust, 7).await
    }

    async fn start_capacity(
        mode: GameMode,
        tweak: impl FnOnce(&mut BedrockConfig),
        trust: Option<AuthTrust>,
        max_players: u32,
    ) -> Self {
        let core = Server::spawn(
            CoreConfig {
                max_players,
                max_view_distance: VIEW,
                default_game_mode: mode,
                ..CoreConfig::default()
            },
            Arc::new(FlatGenerator),
        );
        let mut config = BedrockConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            motd: "e2e test server".into(),
            advertisement_interval: Duration::from_millis(100),
            ..BedrockConfig::default()
        };
        tweak(&mut config);
        let frontend = match trust {
            Some(trust) => BedrockFrontend::bind_with_trust(config, core.clone(), trust).await,
            None => BedrockFrontend::bind(config, core.clone()).await,
        }
        .expect("frontend starts");
        let addr = frontend.local_addr();
        Self {
            core,
            frontend: Some(frontend),
            addr,
        }
    }

    async fn stop(mut self) {
        if let Some(frontend) = self.frontend.take() {
            frontend.shutdown().await;
        }
        self.core.shutdown();
        let core = self.core.clone();
        tokio::task::spawn_blocking(move || core.wait())
            .await
            .unwrap();
    }

    async fn join(&self, protocol: u32, name: &str) -> (BedrockClient, Spawned) {
        let mut client = BedrockClient::connect(self.addr, &ClientConfig::new(protocol, name))
            .await
            .expect("login");
        let spawned = client
            .spawn(i32::from(VIEW), CHUNKS)
            .await
            .unwrap_or_else(|e| panic!("spawn: {e}, RakNet {:?}", client.rak().close_reason()));
        (client, spawned)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn negotiated_cache_resolves_biomes_and_terrain_without_replaying_acknowledged_blobs() {
    use composter_bedrock_protocol::packets::{ClientCacheBlobStatus, SubChunkRequest};
    for version in [V2225, V2259] {
        let server = TestServer::start_with(|cfg| cfg.sub_chunk_requests = true).await;
        let (mut plain, raw) = server.join(version, "Plain").await;
        let mut config = ClientConfig::new(version, "Cached");
        config.client_cache = true;
        let mut c = BedrockClient::connect(server.addr, &config).await.unwrap();
        let cached = c.spawn(i32::from(VIEW), CHUNKS).await.unwrap();
        assert!(cached.chunks.iter().all(|col| col.cache_enabled && col.blob_hashes.len() == 1));
        let column = cached.chunks.iter().find(|col| col.position.x == 0 && col.position.z == 0).unwrap();
        let expected = raw.chunks.iter().find(|col| col.position == column.position).unwrap();
        assert_eq!(column.payload, [0]);
        let biomes = column.blob_hashes[0];
        c.send(ClientCacheBlobStatus { missing: vec![biomes, biomes], found: vec![] }).await.unwrap();
        let response = c.recv_until(|p| match p {
            Packet::ClientCacheMissResponse(r) => Some(r.clone()),
            _ => None,
        }).await.unwrap();
        assert_eq!(response.blobs.len(), 1);
        assert_eq!(response.blobs[0].0, biomes);
        assert_eq!([response.blobs[0].1.as_slice(), column.payload.as_slice()].concat(), expected.payload);
        let request = || SubChunkRequest {
            dimension: 0, center: [0, -4, 0], offsets: vec![[0, 0, 0], [0, 1, 0]],
        };
        plain.send(request()).await.unwrap();
        let raw = plain.recv_until(|p| match p {
            Packet::SubChunk(s) => Some(s.clone()),
            _ => None,
        }).await.unwrap();
        assert!(!raw.cache_enabled);
        c.send(request()).await.unwrap();
        let cached = c.recv_until(|p| match p {
            Packet::SubChunk(s) => Some(s.clone()),
            _ => None,
        }).await.unwrap();
        assert!(cached.cache_enabled);
        assert_eq!(cached.entries[1].blob_id, None); // all air
        let terrain = cached.entries[0].blob_id.unwrap();
        c.send(ClientCacheBlobStatus { missing: vec![biomes, terrain, terrain], found: vec![] }).await.unwrap();
        let response = c.recv_until(|p| match p {
            Packet::ClientCacheMissResponse(r) => Some(r.clone()),
            _ => None,
        }).await.unwrap();
        assert_eq!(response.blobs.len(), 1);
        assert_eq!(response.blobs[0].0, terrain);
        let inline = cached.entries[0].data.as_deref().unwrap();
        assert_eq!([response.blobs[0].1.as_slice(), inline].concat(), *raw.entries[0].data.as_ref().unwrap());
        drop((plain, c));
        server.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requested_subchunks_serve_both_versions_and_reflect_later_changes() {
    use composter_bedrock_protocol::packets::{SubChunkRequest, sub_chunk_result as result};
    for version in [V2225, V2259] {
        let server = TestServer::start_with(|cfg| cfg.sub_chunk_requests = true).await;
        let (mut c, spawn) = server.join(version, "Request").await;
        assert!(spawn.chunks.iter().all(|col| col.sub_chunk_limit.is_some()));
        let request = || SubChunkRequest {
            dimension: 0,
            center: [0, -4, 0],
            offsets: vec![[0, 0, 0], [0, 1, 0], [0, -1, 0], [30, 0, 0]],
        };
        let mut before = None;
        for changed in [false, true] {
            if changed {
                assert!(server.core.console_command("setblock 3 -60 0 stone".into()));
                assert_eq!(block_at(&mut c, ABOVE).await, item_state("minecraft:stone"));
            }
            c.send(request()).await.unwrap();
            let reply = tokio::time::timeout(Duration::from_secs(10), c.recv_until(|p| {
                if let Packet::SubChunk(s) = p { Some(s.clone()) } else { None }
            })).await.expect("waiting for requested subchunks").unwrap();
            assert_eq!(reply.center, request().center);
            assert!(!reply.cache_enabled);
            assert_eq!(reply.entries.iter().map(|e| e.offset).collect::<Vec<_>>(), request().offsets);
            assert_eq!(reply.entries.iter().map(|e| e.result).collect::<Vec<_>>(), [
                result::SUCCESS, result::SUCCESS_ALL_AIR, result::INDEX_OUT_OF_BOUNDS, result::CHUNK_NOT_FOUND,
            ]);
            let data = reply.entries[0].data.as_ref().expect("terrain payload");
            assert!(!data.is_empty());
            if changed {
                assert_ne!(before.as_ref(), Some(data), "retained snapshot is stale");
            } else {
                before = Some(data.clone());
            }
        }
        drop(c);
        server.stop().await;
    }
}

/// Runs `$body` once per protocol version as two tests.
macro_rules! for_versions {
    ($name:ident, |$server:ident, $protocol:ident| $body:expr) => {
        mod $name {
            use super::*;

            async fn scenario($server: TestServer, $protocol: u32) {
                $body
                $server.stop().await;
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn v2225() {
                scenario(TestServer::start().await, V2225).await;
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn v2259() {
                scenario(TestServer::start().await, V2259).await;
            }
        }
    };
}

#[path = "e2e/cloud.rs"]
mod cloud;

for_versions!(crafting_recipe_advertisement, |server, protocol| {
    let (_, spawned) = server.join(protocol, "Recipes").await;
    let packets: Vec<_> = spawned
        .other
        .iter()
        .filter_map(|packet| match packet {
            Packet::CraftingData(data) => Some(data),
            _ => None,
        })
        .collect();
    assert!(packets.first().is_some_and(|packet| packet.clear_recipes));
    assert!(packets.iter().skip(1).all(|packet| !packet.clear_recipes));
    let mixes: Vec<_> = packets.iter().flat_map(|p| p.potion_mixes.iter()).collect();
    let changes: Vec<_> = packets.iter().flat_map(|p| p.container_mixes.iter()).collect();
    assert_eq!(mixes.len(), 189);
    assert_eq!(changes.len(), 2);
    let id = |name: &str| i32::from(data::java_item_to_bedrock_item(name).unwrap().network_id);
    let potion = id("minecraft:potion");
    assert!(mixes.iter().any(|m| {
        m.input == potion && m.input_metadata == 0 && m.reagent == id("minecraft:nether_wart")
            && m.output == potion && m.output_metadata == 4
    }));
    assert!(changes.iter().any(|m| m.input == potion && m.output == id("minecraft:splash_potion")));
    let mut network_ids = HashSet::new();
    let mut ids = HashSet::new();
    for packet in packets {
        assert!(packet.shaped.iter().all(|recipe| recipe.shape.is_some()));
        assert!(packet.shapeless.iter().all(|recipe| recipe.shape.is_none()));
        for recipe in packet.shaped.iter().chain(&packet.shapeless) {
            assert_ne!(recipe.network_id, 0);
            assert!(network_ids.insert(recipe.network_id));
            assert!(ids.insert(recipe.id.as_str()));
        }
    }
    assert!(ids.contains("minecraft:oak_planks"));
    assert!(ids.contains("minecraft:stick"));
    assert!(ids.contains("minecraft:crafting_table"));
});

fn text_of(packet: &Packet) -> Option<&str> {
    match packet {
        Packet::Text(t) => Some(&t.message),
        _ => None,
    }
}

/// Reads until a chat line equal to `line` arrives; every packet before it goes through `seen`.
async fn until_text(client: &mut BedrockClient, line: &str, mut seen: impl FnMut(&Packet)) {
    loop {
        let packet = client.recv().await.expect("packet");
        if text_of(&packet) == Some(line) {
            return;
        }
        seen(&packet);
    }
}

/// The `AddPlayer` of `uuid`, whether it came during the spawn sequence or later.
async fn see_player(
    client: &mut BedrockClient,
    spawned: &Spawned,
    uuid: uuid::Uuid,
) -> composter_bedrock_protocol::packets::AddPlayer {
    for p in &spawned.other {
        if let Packet::AddPlayer(add) = p
            && add.uuid == uuid
        {
            return add.clone();
        }
    }
    client
        .recv_until(|p| match p {
            Packet::AddPlayer(add) if add.uuid == uuid => Some(add.clone()),
            _ => None,
        })
        .await
        .unwrap()
}

/// A mob moved: mobs move by `MoveActorDelta`, a teleport is an absolute move.
fn mob_moved(packet: &Packet, runtime_id: u64) -> Option<()> {
    match packet {
        Packet::MoveActorDelta(m) if m.entity_runtime_id == runtime_id => Some(()),
        Packet::MoveActorAbsolute(m) if m.entity_runtime_id == runtime_id => Some(()),
        _ => None,
    }
}

fn move_actor(packet: &Packet, runtime_id: u64) -> Option<&MoveActorAbsolute> {
    match packet {
        Packet::MoveActorAbsolute(m) if m.entity_runtime_id == runtime_id => Some(m),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn large_native_skins_arrive_in_separate_join_packets() {
    use composter_bedrock_protocol::packets::Skin;
    use composter_core::session::{ALL_SKIN_PARTS, Edition, JoinRequest, PlayerProfile};
    let server = TestServer::start_capacity(GameMode::Survival, |_| {}, None, 10).await;
    let mut peers = Vec::new();
    let mut random = 910291u32;
    for i in 1..=8 {
        // Incompressible near-limit textures exercise the negotiated RakNet split cap.
        let mut pixels = vec![0; 256 * 256 * 4];
        for b in &mut pixels {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            *b = random as u8;
        }
        let skin = Skin {
            skin_id: format!("large-{i}"),
            image_width: 256,
            image_height: 256,
            cape_width: 256,
            cape_height: 255,
            cape_data: pixels[..256 * 255 * 4].to_vec(),
            image_data: pixels,
            ..Default::default()
        };
        let (reply, joined) = tokio::sync::oneshot::channel();
        server.core.join(JoinRequest {
            address: None,
            profile: PlayerProfile {
                uuid: uuid::Uuid::from_u128(i),
                name: format!("Artist{i}"),
                edition: Edition::Bedrock,
                properties: Vec::new(),
                skin: None,
                bedrock_skin: Some(skin.to_bytes().into()),
                skin_parts: ALL_SKIN_PARTS,
            },
            view_distance: 2,
            reply,
        });
        peers.push(joined.await.unwrap().unwrap());
    }
    let (_viewer, joined) = server.join(V2259, "Spectator").await;
    let ids: HashSet<_> = joined
        .other
        .iter()
        .filter_map(|p| {
            let Packet::PlayerList(list) = p else {
                return None;
            };
            list.entries.iter().find_map(|e| match e {
                PlayerListEntry::Add(a) if a.skin.skin_id.starts_with("large-") => {
                    assert_eq!(a.skin.cape_data.len(), 256 * 255 * 4);
                    Some(a.skin.skin_id.clone())
                }
                _ => None,
            })
        })
        .collect();
    assert_eq!(ids.len(), 8);
    server.stop().await;
}

for_versions!(
    live_skin_change_reaches_listed_and_late_viewers,
    |server, protocol| {
        use composter_bedrock_protocol::packets::{PlayerSkin, Skin};
        let (mut source, _) = server.join(protocol, "Artist").await;
        let (mut viewer, _) = server.join(protocol, "Viewer").await;
        let uuid = offline_uuid(".Artist");
        let skin = Skin {
            skin_id: "painted".into(),
            full_id: "painted-cape".into(),
            resource_patch: br#"{"geometry":{"default":"geometry.humanoid.custom"}}"#.to_vec(),
            image_width: 64,
            image_height: 64,
            image_data: vec![156; 64 * 64 * 4],
            cape_width: 64,
            cape_height: 32,
            cape_data: vec![201; 64 * 32 * 4],
            arm_size: 1,
            primary_user: true,
            trusted: Some(true),
            override_appearance: true,
            ..Default::default()
        };
        let update = |skin| PlayerSkin {
            // The client cannot change another player by naming it in the packet.
            uuid: offline_uuid(".Viewer"),
            skin,
            new_name: String::new(),
            old_name: String::new(),
        };
        let mut malformed = skin.clone();
        malformed.image_height = u32::MAX;
        source.send(update(malformed)).await.unwrap();
        source.send(update(skin.clone())).await.unwrap();
        let broadcast = viewer
            .recv_until(|packet| match packet {
                Packet::PlayerList(list) => list.entries.iter().find_map(|entry| match entry {
                    PlayerListEntry::Add(add) if add.uuid == uuid && add.skin.skin_id == "painted" => {
                        Some(add.clone())
                    }
                    _ => None,
                }),
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(broadcast.uuid, uuid);
        assert_eq!(broadcast.username, ".Artist");
        assert_eq!(broadcast.skin, skin);
        let other_version = if protocol == V2259 { V2225 } else { V2259 };
        let (_late, joined) = server.join(other_version, "Late").await;
        let current = joined.other.iter().find_map(|p| match p {
            Packet::PlayerList(list) => list.entries.iter().find_map(|e| match e {
                PlayerListEntry::Add(add) if add.uuid == uuid => Some(&add.skin),
                _ => None,
            }),
            _ => None,
        });
        assert_eq!(current, Some(&skin));
    }
);

#[tokio::test]
async fn ping_shows_the_advertisement_with_live_counts() {
    let server = TestServer::start().await;
    let text = String::from_utf8(ping(server.addr).await.unwrap().to_vec()).unwrap();
    let fields: Vec<&str> = text.split(';').collect();
    assert_eq!(fields[0], "MCPE");
    assert_eq!(fields[1], "e2e test server");
    assert_eq!(fields[2], "2259", "newest protocol");
    assert_eq!(fields[3], "1.26.70");
    assert_eq!(fields[4], "0");
    assert_eq!(fields[5], "7");
    assert_eq!(fields[8], "Survival");
    assert_eq!(fields[9], "1");
    assert_eq!(fields[10], server.addr.port().to_string());

    let (_client, _) = server.join(V2259, "Counted").await;
    // The count refreshes periodically; poll with a deadline instead of sleeping.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let text = String::from_utf8(ping(server.addr).await.unwrap().to_vec()).unwrap();
        if text.split(';').nth(4) == Some("1") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "count never updated: {text}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    server.stop().await;
}

for_versions!(network_settings_match_dedicated_server_compression, |server, protocol| {
    use composter_bedrock_protocol::packets::RequestNetworkSettings;
    let version = composter_bedrock_protocol::ProtocolVersion::from_number(protocol).unwrap();
    let rak = BedrockClient::connect_rak(server.addr).await.unwrap();
    let mut c = BedrockClient::from_rak(rak, version, Duration::from_secs(10));
    c.send(RequestNetworkSettings { client_protocol: protocol as i32 }).await.unwrap();
    let Packet::NetworkSettings(settings) = c.recv().await.unwrap() else {
        panic!("expected NetworkSettings");
    };
    assert_eq!(settings.compression_threshold, 1);
    assert_eq!(settings.compression_algorithm, 0);
    assert!(!settings.client_throttle);
});

for_versions!(full_join_until_spawn, |server, protocol| {
    let (client, spawned) = server.join(protocol, "Alice").await;
    let start = client.start_game.as_ref().unwrap();
    let version = client.version();
    assert_eq!(start.entity_runtime_id, 1);
    assert_eq!(start.entity_unique_id, 1);
    assert_eq!(start.player_game_mode, game_mode::SURVIVAL);
    assert_eq!(start.player_position, SPAWN_EYE);
    assert_eq!(start.server_chunk_tick_radius, i32::from(CoreConfig::default().simulation_distance));
    assert_eq!(start.world_game_mode, game_mode::SURVIVAL);
    assert_eq!(start.player_permissions, 1);
    assert!(start.time >= 0 && start.time < 6000, "fresh world age, not noon");
    assert_eq!((start.rain_level, start.lightning_level), (0.0, 0.0));
    assert_eq!(
        (
            start.world_spawn.x,
            start.world_spawn.y,
            start.world_spawn.z
        ),
        (0, -60, 0)
    );
    assert_eq!(start.game_version, version.game_version());
    assert!(start.use_block_network_id_hashes);

    // Chunks: exactly the square around the origin, every block through the block table.
    let positions: HashSet<(i32, i32)> = spawned
        .chunks
        .iter()
        .map(|c| (c.position.x, c.position.z))
        .collect();
    let want: HashSet<(i32, i32)> = (-3..=3)
        .flat_map(|x| (-3..=3).map(move |z| (x, z)))
        .collect();
    assert_eq!(positions, want);
    let expected = |state: BlockState| java_state_to_bedrock(state.0);
    for chunk in &spawned.chunks {
        let column = decode_level_chunk(chunk).unwrap();
        assert_eq!(column.sub_chunks.len(), 24);
        let first = &column.sub_chunks[0];
        assert_eq!(first.index, -4);
        let at = |x: usize, y: usize, z: usize| first.layers[0][(x << 8) | (z << 4) | y];
        assert_eq!(at(3, 0, 4), expected(BlockState::BEDROCK));
        assert_eq!(at(3, 1, 4), expected(BlockState::DIRT));
        assert_eq!(at(3, 2, 4), expected(BlockState::DIRT));
        assert_eq!(at(3, 3, 4), expected(BlockState::GRASS_BLOCK));
        assert_eq!(at(3, 4, 4), expected(BlockState::AIR));
        assert_eq!(column.sub_chunks[5].layers[0][0], expected(BlockState::AIR));
    }

    // The sequence's other packets: spawn status, player list with the client itself, and the
    // join message.
    let uuid = offline_uuid(".Alice");
    let listed = spawned.other.iter().any(|p| {
        match p {
        Packet::PlayerList(list) => list.entries.iter().any(|e| {
            matches!(e, PlayerListEntry::Add(add) if add.uuid == uuid && add.username == ".Alice")
        }),
        _ => false,
    }
    });
    assert!(listed, "own player list entry");
    let own_id = spawned.other.iter().find_map(|p| match p {
        Packet::PlayerList(list) => list.entries.iter().find_map(|e| match e {
            PlayerListEntry::Add(add) if add.uuid == uuid => Some(add.entity_unique_id),
            _ => None,
        }),
        _ => None,
    });
    assert_eq!(
        own_id,
        Some(client.start_game.as_ref().unwrap().entity_unique_id),
        "own list entry uses the StartGame entity id"
    );
    assert!(
        spawned
            .other
            .iter()
            .any(|p| matches!(p, Packet::CreativeContent(_)))
    );
    assert!(
        spawned
            .other
            .iter()
            .any(|p| matches!(p, Packet::UpdateAbilities(_)))
    );
    assert!(
        spawned
            .other
            .iter()
            .any(|p| matches!(p, Packet::NetworkChunkPublisherUpdate(u)
        if u.radius == 48 && u.position.x == 8 && u.position.z == 8))
    );
    assert!(
        spawned
            .other
            .iter()
            .any(|p| matches!(p, Packet::ChunkRadiusUpdated(r) if r.radius == 3))
    );
    use composter_bedrock_protocol::packets::{MetadataValue, entity_data, entity_flag};
    assert!(spawned.other.iter().any(|packet| {
        let Packet::SetActorData(update) = packet else {
            return false;
        };
        let keys = &update.metadata.0;
        let flag = |bit| keys.iter().any(|(key, value)| {
            *key == entity_data::FLAGS
                && matches!(value, MetadataValue::Long(flags) if flags & (1_i64 << bit) != 0)
        });
        update.entity_runtime_id == start.entity_runtime_id
            && flag(entity_flag::BREATHING)
            && flag(entity_flag::HAS_GRAVITY)
            && keys.contains(&(entity_data::AIR_SUPPLY, MetadataValue::Short(300)))
            && keys.contains(&(entity_data::AIR_SUPPLY_MAX, MetadataValue::Short(300)))
    }), "a dry player starts with full air, breathing enabled and gravity enabled");
    drop(client);
});

for_versions!(two_clients_see_each_other, |server, protocol| {
    let (mut a, _) = server.join(protocol, "Ann").await;
    let (mut b, b_spawn) = server.join(protocol, "Bob").await;

    // Bob's join sequence already lists both players.
    let names: HashSet<String> = b_spawn
        .other
        .iter()
        .filter_map(|p| match p {
            Packet::PlayerList(l) => Some(l),
            _ => None,
        })
        .flat_map(|l| l.entries.iter())
        .filter_map(|e| match e {
            PlayerListEntry::Add(add) => Some(add.username.clone()),
            PlayerListEntry::Remove(_) => None,
        })
        .collect();
    assert!(
        names.contains(".Ann") && names.contains(".Bob"),
        "{names:?}"
    );

    // Ann sees Bob: list entry, then AddPlayer at the feet position (no eye offset), rotation 0.
    let bob_uuid = offline_uuid(".Bob");
    let ann_uuid = offline_uuid(".Ann");
    let mut bob_list_id = None;
    let (bob_rt, add) = loop {
        let p = a.recv().await.unwrap();
        match p {
            Packet::PlayerList(l) => {
                for e in &l.entries {
                    if let PlayerListEntry::Add(entry) = e
                        && entry.uuid == bob_uuid
                    {
                        bob_list_id = Some(entry.entity_unique_id);
                    }
                }
            }
            Packet::AddPlayer(add) => break (add.entity_runtime_id, add),
            _ => {}
        }
    };
    // The list entry of another player carries the entity's real id, as in dragonfly.
    assert_eq!(bob_list_id, Some(bob_rt as i64));
    assert_eq!(add.uuid, bob_uuid);
    assert_eq!(add.username, ".Bob");
    assert_eq!(add.position, SPAWN_FEET);
    assert_eq!((add.pitch, add.yaw, add.head_yaw), (0.0, 0.0, 0.0));
    let ann_rt = see_player(&mut b, &b_spawn, ann_uuid)
        .await
        .entity_runtime_id;
    assert_ne!(ann_rt, bob_rt);
    assert_eq!(ann_rt, a.start_game.as_ref().unwrap().entity_runtime_id);

    // Ann walks and turns: Bob sees the exact absolute state.
    let target = Vec3::new(3.5, -58.38, -2.25);
    // Entity rotations travel as bytes (1.40625 degree steps); 11.25 and 90 are exact.
    a.send_input(target, 11.25, 90.0, &[input_flag::VERTICAL_COLLISION])
        .await
        .unwrap();
    let moved = b
        .recv_until(|p| move_actor(p, ann_rt).cloned())
        .await
        .unwrap();
    assert_eq!(moved.position, target);
    assert_eq!(
        (moved.pitch, moved.yaw, moved.head_yaw),
        (11.25, 90.0, 90.0)
    );
    assert_eq!(
        moved.flags & move_actor_flags::ON_GROUND,
        move_actor_flags::ON_GROUND
    );

    // Without the vertical-collision flag she is in the air.
    let airborne = Vec3::new(3.5, -57.0, -2.25);
    a.send_input(airborne, 11.25, 90.0, &[]).await.unwrap();
    let moved = b
        .recv_until(|p| move_actor(p, ann_rt).cloned())
        .await
        .unwrap();
    assert_eq!(moved.position, airborne);
    assert_eq!(moved.flags & move_actor_flags::ON_GROUND, 0);
    // Back on the ground for the rest of the test.
    a.send_input(target, 11.25, 90.0, &[input_flag::VERTICAL_COLLISION])
        .await
        .unwrap();
    b.recv_until(|p| {
        move_actor(p, ann_rt)
            .filter(|m| m.position == target)
            .cloned()
    })
    .await
    .unwrap();

    // Ann swings her arm: Bob sees it, Ann does not (checked by the chat echo below).
    a.send_input(target, 11.25, 90.0, &[input_flag::MISSED_SWING])
        .await
        .unwrap();
    let swing = b
        .recv_until(|p| match p {
            Packet::Animate(an) if an.entity_runtime_id == ann_rt => Some(an.action),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(swing, 1);

    // Chat reaches both; the line is the core's `<name> text`.
    a.send(Text::chat(".Ann", "hello there")).await.unwrap();
    let mut a_saw_own_swing = false;
    until_text(&mut a, "<.Ann> hello there", |p| {
        a_saw_own_swing |= matches!(p, Packet::Animate(_));
    })
    .await;
    assert!(!a_saw_own_swing, "the swinger gets no swing of its own");
    until_text(&mut b, "<.Ann> hello there", |_| {}).await;

    // Bob answers; 2259 clients that use the signed chat packet are understood as well.
    if protocol == V2259 {
        b.send(Chat {
            scan_text: "via chat packet".into(),
            ..Chat::default()
        })
        .await
        .unwrap();
        until_text(&mut a, "<.Bob> via chat packet", |_| {}).await;
    }

    // Ann leaves: Bob gets the despawn, the list removal and the farewell.
    drop(a);
    let mut removed_actor = false;
    let mut removed_listing = false;
    until_text(&mut b, ".Ann left the game", |p| match p {
        Packet::RemoveActor(r) if r.entity_unique_id == ann_rt as i64 => removed_actor = true,
        Packet::PlayerList(l) => {
            removed_listing |= l
                .entries
                .iter()
                .any(|e| matches!(e, PlayerListEntry::Remove(u) if *u == ann_uuid))
        }
        _ => {}
    })
    .await;
    assert!(removed_actor && removed_listing);
});

#[path = "e2e/prediction.rs"]
mod prediction;

/// Keep a passive observer close enough to track the actor, without spawning the
/// two players in contact while an unrelated movement protocol is tested.
async fn isolated_observer(server: &TestServer, protocol: u32, name: &str) -> (BedrockClient, Spawned) {
    let (mut client, spawn) = server.join(protocol, name).await;
    assert!(server.core.console_command(format!("tp .{name} 0.5 -60 4.5")));
    let target = client.recv_until(|p| match p {
        Packet::MovePlayer(m) if m.mode == move_mode::TELEPORT => Some(m.position),
        _ => None,
    }).await.unwrap();
    client.send_input(target, 0.0, 0.0, &[input_flag::HANDLED_TELEPORT]).await.unwrap();
    (client, spawn)
}

for_versions!(contact_push_does_not_wait_for_a_teleport_ack, |server, protocol| {
    let (mut a, _) = server.join(protocol, "Pushed").await;
    let (mut b, b_spawn) = server.join(protocol, "Witness").await;
    let runtime_id = a.start_game.as_ref().unwrap().entity_runtime_id;
    see_player(&mut b, &b_spawn, offline_uuid(".Pushed")).await;
    a.recv_until(|p| match p {
        Packet::MovePlayer(m) if m.entity_runtime_id == runtime_id && m.mode == move_mode::TELEPORT => {
            panic!("ordinary body contact must not start a teleport handshake");
        }
        Packet::SetActorMotion(m) if m.entity_runtime_id == runtime_id
            && (m.velocity.x != 0.0 || m.velocity.z != 0.0) => Some(()),
        _ => None,
    }).await.unwrap();

    let step = Vec3::new(2.5, -58.38, 0.5);
    a.send_input(step, 0.0, 0.0, &[]).await.unwrap();
    b.recv_until(|p| move_actor(p, runtime_id)
        .filter(|m| m.position == step).map(|_| ()))
        .await.unwrap();
});

for_versions!(
    teleport_correction_drops_stale_movement,
    |server, protocol| {
        let (mut b, b_spawn) = isolated_observer(&server, protocol, "Obs").await;
        let (mut a, _) = server.join(protocol, "Tele").await;
        let a_rt = a.start_game.as_ref().unwrap().entity_runtime_id;
        see_player(&mut b, &b_spawn, offline_uuid(".Tele")).await;

        // 100 blocks in one step is far beyond what the core accepts: it sends the player back.
        a.send_input(Vec3::new(100.5, -58.38, 0.5), 0.0, 0.0, &[])
            .await
            .unwrap();
        let back: MovePlayer = a
            .recv_until(|p| match p {
                Packet::MovePlayer(m) => Some(m.clone()),
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(back.mode, move_mode::TELEPORT);
        assert_eq!(back.position, SPAWN_EYE);
        assert_eq!(back.entity_runtime_id, a_rt);
        assert!(back.teleport.is_some());

        // Input that was already on its way (far from the target, no acknowledgement) is dropped: no
        // second correction follows, and Obs never sees the bogus position.
        a.send_input(Vec3::new(100.5, -58.38, 0.5), 0.0, 0.0, &[])
            .await
            .unwrap();
        a.send_input(Vec3::new(50.5, -58.38, 0.5), 0.0, 0.0, &[])
            .await
            .unwrap();
        // The acknowledgement carries the position the client now has.
        a.send_input(SPAWN_EYE, 0.0, 0.0, &[input_flag::HANDLED_TELEPORT])
            .await
            .unwrap();
        // Normal movement is accepted again.
        let step = Vec3::new(1.5, -58.38, 0.5);
        a.send_input(step, 0.0, 0.0, &[]).await.unwrap();
        let seen = b
            .recv_until(|p| move_actor(p, a_rt).cloned())
            .await
            .unwrap();
        assert_eq!(
            seen.position, step,
            "the first movement Obs sees is the legal step"
        );

        a.send(Text::chat(".Tele", "sync")).await.unwrap();
        until_text(&mut a, "<.Tele> sync", |p| {
            assert!(
                !matches!(p, Packet::MovePlayer(_)),
                "dropped input must not cause a second teleport"
            );
        })
        .await;
    }
);

for_versions!(view_distance_requests_are_answered, |server, protocol| {
    let (mut a, _) = server.join(protocol, "Radius").await;
    a.send(RequestChunkRadius {
        radius: 2,
        max_radius: 32,
    })
    .await
    .unwrap();
    let mut publisher_radius = None;
    // The immediate answer, then the core's confirmation with a smaller publisher area.
    a.recv_until(|p| {
        if let Packet::NetworkChunkPublisherUpdate(u) = p {
            publisher_radius = Some(u.radius);
        }
        matches!(p, Packet::ChunkRadiusUpdated(r) if r.radius == 2).then_some(())
    })
    .await
    .unwrap();
    a.recv_until(|p| {
        matches!(p, Packet::NetworkChunkPublisherUpdate(u) if u.radius == 32).then_some(())
    })
    .await
    .unwrap();
    let _ = publisher_radius;
});

for_versions!(identity_rules, |server, protocol| {
    let (_a, _) = server.join(protocol, "Same Name").await;
    // The same name again is the same player: the core refuses the second login.
    let mut again =
        BedrockClient::connect(server.addr, &ClientConfig::new(protocol, "Same Name")).await;
    match again.as_mut() {
        // The refusal arrives after the resource pack handshake, before StartGame.
        Err(_) => {}
        Ok(client) => {
            let message = client.wait_closed().await.unwrap();
            assert!(
                message.is_some_and(|m| m.contains("same identity")),
                "duplicate refused"
            );
        }
    }

    // Names that cannot be shown to Java clients are refused with a readable message.
    for bad in ["a;b", "this name is way too long", "caf\u{e9}", ""] {
        let rak = BedrockClient::connect_rak(server.addr).await.unwrap();
        let cfg = ClientConfig::new(protocol, bad);
        let mut c = BedrockClient::from_rak(
            rak,
            composter_bedrock_protocol::ProtocolVersion::from_number(protocol).unwrap(),
            Duration::from_secs(10),
        );
        c.negotiate(&cfg).await.unwrap();
        let login = c.login_with(&cfg, server.addr).await;
        assert!(login.is_err(), "{bad:?} must not log in");
    }
});

#[tokio::test]
async fn unsupported_protocols_get_the_matching_refusal() {
    let server = TestServer::start().await;
    for (protocol, status) in [
        (924, 1),   // older: the client is outdated
        (2224, 1),  // just below the oldest supported
        (2230, 1),  // between the supported versions
        (2260, 2),  // just above the newest: the server is outdated
        (99999, 2), // far newer
    ] {
        let result = refused_status(server.addr, protocol).await;
        assert!(
            matches!(result, Err(ClientError::Refused(s)) if s == status),
            "protocol {protocol}: {result:?}"
        );
    }
    // Supported numbers are not refused; the server keeps working afterwards.
    let (_c, _) = server.join(V2225, "Fine").await;
    server.stop().await;
}

#[tokio::test]
async fn rapid_refusals_release_the_only_pending_login_slot() {
    let server = TestServer::start_with(|c| c.max_pending_per_ip = 1).await;
    for _ in 0..4 {
        let result = refused_status(server.addr, 2224).await;
        assert!(matches!(result, Err(ClientError::Refused(1))), "{result:?}");
    }
    server.stop().await;
}

for_versions!(
    hostile_input_is_disconnected_and_harmless,
    |server, protocol| {
        let version = composter_bedrock_protocol::ProtocolVersion::from_number(protocol).unwrap();
        let timeout = Duration::from_secs(10);

        // Garbage that is not even a game packet frame.
        let rak = BedrockClient::connect_rak(server.addr).await.unwrap();
        rak.send(
            Bytes::from_static(&[0x00, 1, 2, 3, 4, 5]),
            Reliability::ReliableOrdered,
        )
        .unwrap();
        let mut c = BedrockClient::from_rak(rak, version, timeout);
        assert!(c.wait_closed().await.is_ok());

        // A first packet that is not RequestNetworkSettings.
        let rak = BedrockClient::connect_rak(server.addr).await.unwrap();
        let mut c = BedrockClient::from_rak(rak, version, timeout);
        c.send(Text::raw("hi")).await.unwrap();
        assert!(c.wait_closed().await.is_ok());

        // Malformed login payloads.
        for payload in [
            vec![],
            vec![0xff; 40],
            vec![4, 0, 0, 0, b'{', b'}', b'x', b'y'],
        ] {
            let rak = BedrockClient::connect_rak(server.addr).await.unwrap();
            let mut c = BedrockClient::from_rak(rak, version, timeout);
            c.negotiate(&ClientConfig::new(protocol, "X"))
                .await
                .unwrap();
            c.send(composter_bedrock_protocol::packets::Login {
                client_protocol: protocol as i32,
                connection_request: payload,
            })
            .await
            .unwrap();
            assert!(c.wait_closed().await.is_ok());
        }

        // A flood of movement after a proper join.
        let (mut flooder, _) = server.join(protocol, "Flood").await;
        for i in 0..4000 {
            let x = 0.5 + (i % 2) as f32 * 0.25;
            if flooder
                .send_input(Vec3::new(x, -58.38, 0.5), 0.0, 0.0, &[])
                .await
                .is_err()
            {
                break;
            }
        }
        let message = flooder.wait_closed().await.unwrap();
        let closed = flooder.rak().close_reason();
        // RakNet can hit its own limits before the game can deliver its disconnect notice.
        use composter_raknet::CloseReason::{ProtocolViolation, ReceiveQueueFull, TimedOut, Unreachable};
        match message {
            Some(message) => assert_eq!(message, "Too many packets", "RakNet {closed:?}"),
            None => assert!(
                matches!(
                    closed,
                    Some(ReceiveQueueFull | ProtocolViolation | Unreachable | TimedOut)
                ),
                "missing packet-limit notice on RakNet close {closed:?}"
            ),
        }

        // Nothing above hurt the server.
        let (_ok, _) = server.join(protocol, "Survivor").await;
        assert_eq!(
            server.core.player_count(),
            1,
            "the flooder was removed from the world"
        );
    }
);

for_versions!(shutdown_tells_players, |server, protocol| {
    let (mut a, _) = server.join(protocol, "Closing").await;
    let frontend = server.frontend.as_ref().map(|f| f.local_addr());
    assert!(frontend.is_some());
    // The server goes down with the player still connected.
    let waiter = tokio::spawn(async move { a.wait_closed().await });
    server.core.shutdown();
    let message = waiter.await.unwrap().unwrap();
    assert!(message.is_some_and(|m| m.contains("Server closed")));
});

#[tokio::test]
async fn startup_errors_are_clear() {
    let core = Server::spawn(CoreConfig::default(), Arc::new(FlatGenerator));
    let bad = |tweak: fn(&mut BedrockConfig)| {
        let mut c = BedrockConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            ..BedrockConfig::default()
        };
        tweak(&mut c);
        c
    };
    let e = BedrockFrontend::bind(bad(|c| c.xbox_auth = true), core.clone()).await;
    assert!(matches!(e, Err(StartError::XboxAuthUnsupported)));
    let e = BedrockFrontend::bind(bad(|c| c.name_prefix = "has space".into()), core.clone()).await;
    assert!(matches!(e, Err(StartError::InvalidPrefix(_))));
    // Port already taken: a clear bind error.
    let first = BedrockFrontend::bind(bad(|_| {}), core.clone())
        .await
        .unwrap();
    let taken = first.local_addr();
    let config = BedrockConfig {
        bind: taken,
        ..BedrockConfig::default()
    };
    let e = BedrockFrontend::bind(config, core.clone()).await;
    assert!(matches!(e, Err(StartError::Bind { .. })), "{:?}", e.err());
    first.shutdown().await;
    core.shutdown();
    let core2 = core.clone();
    tokio::task::spawn_blocking(move || core2.wait())
        .await
        .unwrap();
}

// ---------------------------------------------------------------------------------------------
// Block interaction and inventory (creative server)
// ---------------------------------------------------------------------------------------------

/// Like `for_versions!`, on a server whose players start in creative mode.
macro_rules! for_versions_creative {
    ($name:ident, |$server:ident, $protocol:ident| $body:expr) => {
        mod $name {
            use super::*;

            async fn scenario($server: TestServer, $protocol: u32) {
                $body
                $server.stop().await;
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn v2225() {
                scenario(TestServer::start_creative().await, V2225).await;
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn v2259() {
                scenario(TestServer::start_creative().await, V2259).await;
            }
        }
    };
}

fn stack_slot(container: u8, slot: u8, stack_network_id: i32) -> StackSlot {
    StackSlot {
        container: FullContainerName::new(container),
        slot,
        stack_network_id,
    }
}

/// The creative id of a Java item, found the way a client does: in the `CreativeContent` it got.
fn creative_id(spawned: &Spawned, java: &str) -> u32 {
    let content = spawned
        .other
        .iter()
        .find_map(|p| match p {
            Packet::CreativeContent(c) => Some(c),
            _ => None,
        })
        .expect("the spawn sequence carries the creative content");
    content
        .items
        .iter()
        .find(|e| {
            i16::try_from(e.item.network_id)
                .ok()
                .and_then(|id| data::bedrock_item_to_java(id, e.item.metadata))
                == Some(java)
        })
        .unwrap_or_else(|| panic!("{java} is not in the creative menu"))
        .creative_item_network_id
}

/// Creates `count` of `java` from the creative menu and places them in `container`/`slot`.
fn pick(
    request_id: i32,
    creative_item_network_id: u32,
    count: u8,
    container: u8,
    slot: u8,
) -> ItemStackRequestEntry {
    ItemStackRequestEntry {
        request_id,
        actions: vec![
            StackAction::CraftCreative {
                creative_item_network_id,
                crafts: 1,
            },
            StackAction::Place {
                count,
                source: stack_slot(
                    container_id::CREATED_OUTPUT,
                    CREATED_OUTPUT_SLOT,
                    request_id,
                ),
                destination: stack_slot(container, slot, 0),
            },
        ],
        ..ItemStackRequestEntry::default()
    }
}

async fn send_requests(client: &mut BedrockClient, requests: Vec<ItemStackRequestEntry>) {
    client.send(ItemStackRequest { requests }).await.unwrap();
}

/// The server's answer to `request_id`.
async fn response_to(client: &mut BedrockClient, request_id: i32) -> StackResponse {
    client
        .recv_until(|p| match p {
            Packet::ItemStackResponse(r) => r
                .responses
                .iter()
                .find(|resp| resp.request_id == request_id)
                .cloned(),
            _ => None,
        })
        .await
        .unwrap()
}

fn slot_info(resp: &StackResponse, container: u8, slot: u8) -> &StackResponseSlot {
    resp.containers
        .iter()
        .filter(|c| c.container.container_id == container)
        .flat_map(|c| c.slots.iter())
        .find(|s| s.slot == slot)
        .unwrap_or_else(|| panic!("no slot {slot} of container {container} in {resp:?}"))
}

#[path = "e2e/bundles.rs"]
mod bundles;

async fn inventory_slot(client: &mut BedrockClient, window: u32, slot: u32) -> ItemInstance {
    client
        .recv_until(|p| match p {
            Packet::InventorySlot(update) if update.window_id == window && update.slot == slot => {
                Some(update.item.clone())
            }
            _ => None,
        })
        .await
        .unwrap()
}

for_versions!(camera_assist_requires_the_selected_camera_and_client_consent, |server, protocol| {
    use composter_bedrock_protocol::packets::{
        AimAssistAction, AimAssistMode, ClientAimAssistAction, ClientCameraAimAssist,
    };
    use composter_core::session::ASSISTED_FIRST_PERSON as ID;
    tokio::time::timeout(Duration::from_secs(16), async {
        let (mut guest, _) = server.join(protocol, "Viewer").await;
        let (mut other, _) = server.join(protocol, "Other").await;
        let request = |name: &str, allow| ClientCameraAimAssist {
            camera_preset_id: name.into(),
            action: ClientAimAssistAction::SetFromCameraPreset,
            allow_aim_assist: allow,
        };
        let clear = ClientCameraAimAssist {
            camera_preset_id: String::new(),
            action: ClientAimAssistAction::Clear,
            allow_aim_assist: false,
        };
        let absent = |p: &Packet| assert!(!matches!(p,
            Packet::CameraAimAssist(_) | Packet::CameraPresets(_) | Packet::CameraInstruction(_)
        ), "unexpected camera packet: {p:?}");
        let command = |line: &str| assert!(server.core.console_command(line.into()));
        let select = format!("camera .Viewer set {ID}");
        let read_assist = |p: &Packet| match p {
            Packet::CameraAimAssist(a) => Some(a.clone()),
            Packet::CameraInstruction(_) | Packet::CameraPresets(_) => panic!("assist expected first"),
            _ => None,
        };
        let read_camera = |p: &Packet| match p {
            Packet::CameraInstruction(c) => Some(c.clone()),
            Packet::CameraAimAssist(_) | Packet::CameraPresets(_) => panic!("instruction expected first"),
            _ => None,
        };
        let read_preset = |p: &Packet| match p {
            Packet::CameraPresets(c) => Some(c.clone()),
            Packet::CameraAimAssist(_) | Packet::CameraInstruction(_) => panic!("preset expected first"),
            _ => None,
        };
        guest.send(request(ID, true)).await.unwrap();
        guest.send(Text::chat(".Viewer", "initial")).await.unwrap();
        until_text(&mut guest, "<.Viewer> initial", absent).await;
        command("aimassist .Viewer set 20 30 8 distance");
        let direct = guest.recv_until(read_assist).await.unwrap();
        assert_eq!(direct.action, AimAssistAction::Set);
        // An ordinary command alone has not selected a camera. The same ID is not a grant.
        guest.send(request(ID, false)).await.unwrap();
        guest.send(Text::chat(".Viewer", "direct")).await.unwrap();
        until_text(&mut guest, "<.Viewer> direct", absent).await;
        command(&select);
        assert_eq!(guest.recv_until(read_assist).await.unwrap().action, AimAssistAction::Clear);
        let presets = guest.recv_until(read_preset).await.unwrap().presets;
        assert_eq!(presets.len(), 1);
        assert_eq!(presets[0].name, ID);
        assert_eq!(presets[0].parent, "minecraft:first_person");
        let fields = presets[0].aim_assist.as_ref().unwrap();
        assert_eq!(fields.mode, AimAssistMode::Distance);
        assert_eq!((fields.view_angle.x, fields.view_angle.y, fields.distance), (20.0, 30.0, 8.0));
        assert_eq!(guest.recv_until(read_camera).await.unwrap().set_preset, Some(0));
        guest.send(request(ID, false)).await.unwrap();
        guest.send(request("example:unregistered", true)).await.unwrap();
        guest.send(Text::chat(".Viewer", "declined")).await.unwrap();
        until_text(&mut guest, "<.Viewer> declined", absent).await;
        other.send(request(ID, true)).await.unwrap();
        other.send(Text::chat(".Other", "separate")).await.unwrap();
        until_text(&mut guest, "<.Other> separate", absent).await;
        until_text(&mut other, "<.Other> separate", absent).await;
        guest.send(request(ID, true)).await.unwrap();
        assert_eq!(guest.recv_until(read_assist).await.unwrap(), direct);
        guest.send(request(ID, true)).await.unwrap();
        guest.send(Text::chat(".Viewer", "repeat")).await.unwrap();
        until_text(&mut guest, "<.Viewer> repeat", absent).await;
        guest.send(request(ID, false)).await.unwrap();
        assert_eq!(guest.recv_until(read_assist).await.unwrap().action, AimAssistAction::Clear);
        // A new grant replaces the actual definition but does not override the client's opt-out.
        command("aimassist .Viewer set 11 12 4 angle");
        let replacement = guest.recv_until(read_preset).await.unwrap().presets[0].aim_assist.clone().unwrap();
        assert_eq!(replacement.mode, AimAssistMode::Angle);
        assert_eq!(replacement.distance, 4.0);
        assert_eq!(guest.recv_until(read_camera).await.unwrap().set_preset, Some(0));
        guest.send(request(ID, true)).await.unwrap();
        let refreshed = guest.recv_until(read_assist).await.unwrap();
        assert_eq!(refreshed.mode, AimAssistMode::Angle);
        assert_eq!((refreshed.view_angle.x, refreshed.view_angle.y, refreshed.distance), (11.0, 12.0, 4.0));
        guest.send(clear.clone()).await.unwrap();
        assert_eq!(guest.recv_until(read_assist).await.unwrap().action, AimAssistAction::Clear);
        guest.send(clear).await.unwrap();
        guest.send(Text::chat(".Viewer", "cleared")).await.unwrap();
        until_text(&mut guest, "<.Viewer> cleared", absent).await;
        command("camera .Viewer clear");
        assert!(guest.recv_until(read_camera).await.unwrap().clear);
        guest.send(request(ID, true)).await.unwrap();
        guest.send(Text::chat(".Viewer", "released")).await.unwrap();
        until_text(&mut guest, "<.Viewer> released", absent).await;
        command(&select);
        guest.recv_until(read_preset).await.unwrap();
        guest.recv_until(read_camera).await.unwrap();
        guest.send(request(ID, true)).await.unwrap();
        assert_eq!(guest.recv_until(read_assist).await.unwrap(), refreshed);
        command("aimassist .Viewer clear");
        assert_eq!(guest.recv_until(read_assist).await.unwrap().action, AimAssistAction::Clear);
        assert!(guest.recv_until(read_camera).await.unwrap().clear);
        guest.send(request(ID, true)).await.unwrap();
        guest.send(Text::chat(".Viewer", "revoked")).await.unwrap();
        until_text(&mut guest, "<.Viewer> revoked", absent).await;
        until_text(&mut other, "<.Viewer> revoked", absent).await;
        // A genuine /spectate replaces the client's preset registry. Neither a late #321
        // nor a fresh selection while attached may restore the previous camera.
        command("aimassist .Viewer set 20 30 8 distance");
        assert_eq!(guest.recv_until(read_assist).await.unwrap(), direct);
        command(&select);
        assert_eq!(guest.recv_until(read_assist).await.unwrap().action, AimAssistAction::Clear);
        guest.recv_until(read_preset).await.unwrap();
        guest.recv_until(read_camera).await.unwrap();
        guest.send(request(ID, true)).await.unwrap();
        assert_eq!(guest.recv_until(read_assist).await.unwrap(), direct);
        command("gamemode spectator .Viewer");
        command("spectate .Other .Viewer");
        assert_eq!(guest.recv_until(read_assist).await.unwrap().action, AimAssistAction::Clear);
        let spectator = guest.recv_until(read_preset).await.unwrap();
        assert_eq!(spectator.presets[0].name, "mcs:spectate");
        assert!(spectator.presets[0].aim_assist.is_none());
        assert!(guest.recv_until(read_camera).await.unwrap().attach_to_entity.is_some());
        command(&select);
        guest.send(request(ID, true)).await.unwrap();
        guest.send(Text::chat(".Viewer", "watching")).await.unwrap();
        until_text(&mut guest, "<.Viewer> watching", absent).await;
        until_text(&mut other, "<.Viewer> watching", absent).await;
    }).await.expect("client camera assist handshake timed out");
});

for_versions!(camera_assist_is_operator_scoped_and_reversible, |server, protocol| {
    use composter_bedrock_protocol::packets::{AimAssistAction, AimAssistMode};
    tokio::time::timeout(Duration::from_secs(14), async {
        let (mut admin, _) = server.join(protocol, "Guide").await;
        let (mut visitor, _) = server.join(protocol, "Guest").await;
        let cmd = |line: &str| CommandRequest {
            command: line.to_owned(),
            ..CommandRequest::default()
        };
        let absent = |p: &Packet| assert!(!matches!(p, Packet::CameraAimAssist(_)));
        admin.send(cmd("/aimassist @s set 10 90 16 distance")).await.unwrap();
        until_text(&mut admin, "You do not have permission to use this command", absent).await;
        assert!(server.core.console_command("op .Guide".into()));
        assert!(server.core.console_command("say ready".into()));
        admin.recv_until(|p| text_of(p).filter(|s| s.contains("ready")).map(|_| ())).await.unwrap();
        for args in [
            "set NaN 10 1 angle", "set 10 91 5 angle", "set 9 10 5 distance",
            "set 10 90 0 angle", "set 10 90 17 distance", "set 10 90 5 bogus",
            "set 10 90 5 angle custom:unknown", "clear extra",
        ] {
            admin.send(cmd(&format!("/aimassist @s {args}"))).await.unwrap();
            until_text(&mut admin, "Incorrect argument for command", absent).await;
        }
        admin.send(cmd("/aimassist .Guest set 10 90 16 distance")).await.unwrap();
        until_text(&mut admin, "Applied aimassist to 1 target(s)", absent).await;
        let set = visitor.recv_until(|p| match p {
            Packet::CameraAimAssist(settings) => Some(settings.clone()),
            _ => None,
        }).await.unwrap();
        assert_eq!(set.action, AimAssistAction::Set);
        assert_eq!(set.mode, AimAssistMode::Distance);
        assert_eq!((set.view_angle.x, set.view_angle.y, set.distance), (10.0, 90.0, 16.0));
        assert!(set.preset.is_empty() && !set.debug_render);
        // A copy of the clientbound packet sent in reverse must not alter other players.
        visitor.send(set).await.unwrap();
        visitor.send(Text::chat(".Guest", "barrier")).await.unwrap();
        until_text(&mut admin, "<.Guest> barrier", absent).await;
        until_text(&mut visitor, "<.Guest> barrier", absent).await;
        assert!(server.core.console_command("aimassist @a set 22.5 45 1 angle".into()));
        assert!(server.core.console_command("aimassist @a clear".into()));
        for player in [&mut admin, &mut visitor] {
            for expected in [AimAssistAction::Set, AimAssistAction::Clear] {
                let update = player.recv_until(|p| match p {
                    Packet::CameraAimAssist(settings) => Some(settings.clone()),
                    _ => None,
                }).await.unwrap();
                assert_eq!(update.action, expected);
                if expected == AimAssistAction::Set {
                    assert_eq!(update.mode, AimAssistMode::Angle);
                    assert_eq!((update.view_angle.x, update.view_angle.y, update.distance), (22.5, 45.0, 1.0));
                }
            }
        }
    }).await.expect("camera assist command roundtrip timed out");
});

for_versions!(bedrock_presentation_commands_enforce_op_and_target_visibility, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(12), async {
        let (mut player, _) = server.join(protocol, "Viewer").await;
        let runtime_id = player.start_game.as_ref().unwrap().entity_runtime_id;
        let command = |line: &str| CommandRequest {
            command: line.to_owned(),
            ..CommandRequest::default()
        };
        player.send(command("/hud @s hide health")).await.unwrap();
        until_text(&mut player, "You do not have permission to use this command", |p| {
            assert!(!matches!(p, Packet::SetHud(_)));
        }).await;
        assert!(server.core.console_command("op .Viewer".into()));
        assert!(server.core.console_command("say ready".into()));
        player.recv_until(|p| text_of(p).filter(|line| line.contains("ready")).map(|_| ())).await.unwrap();
        for (input, visible, ids) in [
            ("/hud @s hide health", false, vec![6]),
            ("/hud @s reset", true, (0..13).collect::<Vec<i32>>()),
        ] {
            player.send(command(input)).await.unwrap();
            let hud = player.recv_until(|p| match p {
                Packet::SetHud(hud) => Some(hud.clone()),
                _ => None,
            }).await.unwrap();
            assert_eq!((hud.visible, hud.elements), (visible, ids));
        }
        for (input, expected) in [
            ("/camerashake add @s 0.75 3 rotational", (0.75, 3.0, 1, 0)),
            ("/camerashake stop", (0.0, 0.0, 0, 1)),
        ] {
            player.send(command(input)).await.unwrap();
            let packet = player.recv_until(|p| match p {
                Packet::CameraShake(s) => Some((s.intensity, s.seconds, s.shake_type, s.action)),
                _ => None,
            }).await.unwrap();
            assert_eq!(packet, expected);
        }
        for (name, state, mask) in [
            ("camera", "disabled", 2), ("move_right", "disabled", 4098),
            ("camera", "enabled", 4096), ("move_right", "enabled", 0),
        ] {
            assert!(server.core.console_command(format!("inputpermission set .Viewer {name} {state}")));
            let locks = player.recv_until(|p| match p {
                Packet::UpdateClientInputLocks(u) => Some(u.locks),
                _ => None,
            }).await.unwrap();
            assert_eq!(locks, mask);
        }
        player.send(command("/inputpermission query @s camera enabled")).await.unwrap();
        until_text(&mut player, "camera: 1 enabled, 0 disabled", |p| {
            assert!(!matches!(p, Packet::UpdateClientInputLocks(_)));
        }).await;
        let fog = "minecraft:fog_bamboo_jungle";
        for (input, expected) in [
            (r#"push "minecraft:fog_bamboo_jungle" "a forest""#, vec![fog]),
            (r#"push minecraft:fog_ice_plains "a forest""#, vec![fog, "minecraft:fog_ice_plains"]),
            (r#"pop "a forest""#, vec![fog]),
            (r#"remove "a forest""#, vec![]),
        ] {
            assert!(server.core.console_command(format!("fog .Viewer {input}")));
            let layers = player.recv_until(|p| match p {
                Packet::PlayerFog(f) => Some(f.stack.clone()),
                _ => None,
            }).await.unwrap();
            assert_eq!(layers, expected);
        }
        assert!(server.core.console_command(
            r#"playanimation @a animation.example.hello idle 0.4 "query.is_moving > 0" controller.example"#.into()
        ));
        let a = player.recv_until(|p| match p {
            Packet::AnimateEntity(a) => Some(a.clone()),
            _ => None,
        }).await.unwrap();
        assert_eq!(a.runtime_ids, vec![runtime_id]);
        assert_eq!(a.animation, "animation.example.hello");
        assert_eq!(a.stop_expression, "query.is_moving > 0");
        assert_eq!(a.next_state, "idle");
        assert_eq!(a.blend_out_time, 0.4);
        assert_eq!(a.controller, "controller.example");
    }).await.expect("presentation command timed out");
});

for_versions!(dolphin_boost_follows_the_players_input_tick_and_clears, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(10), async {
        let (mut client, _) = server.join(protocol, "Swimmer").await;
        let runtime_id = client.start_game.as_ref().unwrap().entity_runtime_id;
        client.send(PlayerAuthInput { tick: 543, position: SPAWN_EYE, ..PlayerAuthInput::default() }).await.unwrap();
        client.send(Text::chat(".Swimmer", "sync")).await.unwrap();
        until_text(&mut client, "<.Swimmer> sync", |_| {}).await;
        for (command, duration) in [("effect give .Swimmer dolphins_grace 10", 200), ("effect clear .Swimmer", 0)] {
            assert!(server.core.console_command(command.into()));
            let boost = client.recv_until(|p| match p {
                Packet::MovementEffect(effect) => Some(effect.clone()),
                _ => None,
            }).await.unwrap();
            assert_eq!((boost.runtime_id, boost.effect, boost.duration, boost.tick), (runtime_id, 1, duration, 543));
        }
    }).await.expect("dolphin boost timed out");
});

for_versions!(lodestone_compass_resolves_only_carried_targets, |server, protocol| {
    use composter_bedrock_protocol::packets::{PositionTrackingDBClientRequest, window_id};
    use composter_nbt::Tag;
    let (mut client, _) = server.join(protocol, "Finder").await;
    assert!(server.core.console_command("setblock 3 -60 0 lodestone".into()));
    assert_eq!(block_at(&mut client, ABOVE).await, item_state("minecraft:lodestone"));
    assert!(server.core.console_command("give .Finder compass".into()));
    let normal = inventory_slot(&mut client, window_id::INVENTORY, 0).await;
    place_via_transaction(&mut client, ABOVE, UP, 0).await;
    let bound = inventory_slot(&mut client, window_id::INVENTORY, 0).await;
    let network_id = data::item_registry().items.iter()
        .find(|item| item.name == "minecraft:lodestone_compass").unwrap().runtime_id;
    assert_ne!(normal.network_id, network_id);
    assert_eq!((bound.network_id, bound.count), (network_id, 1));
    let nbt = bound.extra.data().unwrap().nbt.unwrap();
    let Some(Tag::Int(handle)) = nbt.get("trackingHandle").cloned() else { panic!("{nbt:?}") };
    assert!(handle > 0);
    for (id, action, destroyed) in [(handle ^ 1, 2, false), (handle, 0, false), (handle, 2, true)] {
        if destroyed {
            assert!(server.core.console_command("setblock 3 -60 0 air".into()));
            let stale = inventory_slot(&mut client, window_id::INVENTORY, 0).await;
            assert_eq!(stale.network_id, network_id);
            assert_eq!(stale.extra.data().unwrap().nbt.unwrap().get("trackingHandle"), Some(&Tag::Int(0)));
        }
        client.send(PositionTrackingDBClientRequest { action: 0, tracking_id: id }).await.unwrap();
        let response = client.recv_until(|p| match p {
            Packet::PositionTrackingDBServerBroadcast(msg) => Some(msg.clone()),
            _ => None,
        }).await.unwrap();
        assert_eq!((response.tracking_id, response.action), (id, action));
        if action == 0 {
            assert_eq!(response.payload.get("pos"), Some(&Tag::List(vec![Tag::Int(3), Tag::Int(-60), Tag::Int(0)])));
            assert_eq!(response.payload.get("dim"), Some(&Tag::Int(0)));
            assert_eq!(response.payload.get("id"), Some(&Tag::String(format!("0x{handle:08X}"))));
        } else {
            assert!(response.payload.is_empty());
        }
    }
});

async fn crafting_result(
    client: &mut BedrockClient,
    request_id: i32,
    input: (u32, u32),
    output: (u32, u32),
) -> (StackResponse, ItemInstance, ItemInstance) {
    let mut result = None;
    let mut before = None;
    let mut after = None;
    client
        .recv_until(|p| {
            match p {
                Packet::ItemStackResponse(response) => {
                    if let Some(response) = response
                        .responses
                        .iter()
                        .find(|r| r.request_id == request_id)
                    {
                        result = Some(response.clone());
                    }
                }
                Packet::InventorySlot(update) if (update.window_id, update.slot) == input => {
                    before = Some(update.item.clone());
                }
                Packet::InventorySlot(update) if (update.window_id, update.slot) == output => {
                    after = Some(update.item.clone());
                }
                _ => {}
            }
            if result.is_some() && before.is_some() && after.is_some() {
                return Some((
                    result.take().unwrap(),
                    before.take().unwrap(),
                    after.take().unwrap(),
                ));
            }
            None
        })
        .await
        .unwrap()
}

for_versions!(weather_command_sends_level_events, |server, protocol| {
    use composter_bedrock_protocol::packets::level_event;

    let (mut client, _) = server.join(protocol, "Stormy").await;
    assert!(server.core.console_command("weather thunder".into()));
    let (rain, thunder) = client
        .recv_until({
            let mut rain = None;
            let mut thunder = None;
            move |p| {
                if let Packet::LevelEvent(event) = p {
                    match event.event_type {
                        level_event::START_RAINING => rain = Some(event.data),
                        level_event::START_THUNDERSTORM => thunder = Some(event.data),
                        _ => {}
                    }
                }
                (rain.is_some() && thunder.is_some()).then(|| (rain.unwrap(), thunder.unwrap()))
            }
        })
        .await
        .unwrap();
    assert!((1..=65535).contains(&rain) && (1..=65535).contains(&thunder));
    assert!(server.core.console_command("weather clear".into()));
    client
        .recv_until(|p| match p {
            Packet::LevelEvent(event) if event.event_type == level_event::STOP_RAINING => Some(()),
            _ => None,
        })
        .await
        .unwrap();
});

#[path = "e2e/auto_recipe.rs"]
mod auto_recipe;
#[path = "e2e/trade_identity.rs"]
mod trade_identity;

for_versions!(crafting_transactions, |server, protocol| {
    use composter_bedrock_protocol::packets::{ItemDescriptorCount, window_id};

    let (mut client, spawn) = server.join(protocol, "Crafter").await;
    let recipe = spawn
        .other
        .iter()
        .filter_map(|packet| match packet {
            Packet::CraftingData(data) => Some(data.shaped.iter()),
            _ => None,
        })
        .flatten()
        .find(|recipe| recipe.id == "minecraft:oak_planks")
        .expect("oak planks recipe advertised");
    let log_id = data::java_item_to_bedrock_item("minecraft:oak_log")
        .unwrap()
        .network_id;
    let plank_id = data::java_item_to_bedrock_item("minecraft:oak_planks")
        .unwrap()
        .network_id;
    assert!(
        server
            .core
            .console_command("give .Crafter oak_log 3".into())
    );
    let logs = inventory_slot(&mut client, window_id::INVENTORY, 0).await;
    assert_eq!((logs.network_id, logs.count), (log_id, 3));
    let logs_id = logs.stack_network_id.unwrap();
    let craft_slot = 28;
    send_requests(
        &mut client,
        vec![ItemStackRequestEntry {
            request_id: -1,
            actions: vec![StackAction::Place {
                count: 1,
                source: stack_slot(container_id::HOTBAR, 0, logs_id),
                destination: stack_slot(container_id::CRAFTING_INPUT, craft_slot, 0),
            }],
            ..ItemStackRequestEntry::default()
        }],
    )
    .await;
    let placed = response_to(&mut client, -1).await;
    assert_eq!(placed.status, stack_status::OK);
    let logs_id = slot_info(&placed, container_id::HOTBAR, 0).stack_network_id;
    let input_id = slot_info(&placed, container_id::CRAFTING_INPUT, craft_slot).stack_network_id;
    let log_in_grid = inventory_slot(&mut client, window_id::UI, u32::from(craft_slot)).await;
    assert_eq!((log_in_grid.network_id, log_in_grid.count), (log_id, 1));

    let mut planks_id = 0;
    for (request_id, output_count, expected) in
        [(-3, 5, stack_status::ERROR), (-5, 4, stack_status::OK)]
    {
        send_requests(
            &mut client,
            vec![ItemStackRequestEntry {
                request_id,
                actions: vec![
                    StackAction::CraftRecipe {
                        recipe_network_id: recipe.network_id,
                        number_of_crafts: 1,
                    },
                    StackAction::Consume {
                        count: 1,
                        source: stack_slot(container_id::CRAFTING_INPUT, craft_slot, input_id),
                    },
                    StackAction::Take {
                        count: output_count,
                        source: stack_slot(
                            container_id::CREATED_OUTPUT,
                            CREATED_OUTPUT_SLOT,
                            request_id,
                        ),
                        destination: stack_slot(container_id::HOTBAR, 1, 0),
                    },
                ],
                ..ItemStackRequestEntry::default()
            }],
        )
        .await;
        let (response, input, output) = crafting_result(
            &mut client,
            request_id,
            (window_id::UI, u32::from(craft_slot)),
            (window_id::INVENTORY, 1),
        )
        .await;
        assert_eq!(response.status, expected, "{response:?}");
        if expected == stack_status::OK {
            let slot = slot_info(&response, container_id::HOTBAR, 1);
            assert_eq!(slot.count, 4);
            assert_eq!((output.network_id, output.count), (plank_id, 4));
            assert_eq!(input, ItemInstance::AIR);
            planks_id = output.stack_network_id.unwrap();
        } else {
            assert_eq!(output, ItemInstance::AIR);
            assert_eq!(input, log_in_grid);
        }
    }

    for (request_id, crafts, expected) in [(-7, 3, stack_status::ERROR), (-9, 2, stack_status::OK)]
    {
        send_requests(
            &mut client,
            vec![ItemStackRequestEntry {
                request_id,
                actions: vec![
                    StackAction::CraftRecipeAuto {
                        recipe_network_id: recipe.network_id,
                        number_of_crafts: crafts,
                        ingredients: recipe
                            .ingredients
                            .iter()
                            .map(|ingredient| ItemDescriptorCount {
                                descriptor: ingredient.descriptor.clone(),
                                count: ingredient.count * u16::from(crafts),
                            })
                            .collect(),
                    },
                    StackAction::Consume {
                        count: crafts,
                        source: stack_slot(container_id::HOTBAR, 0, logs_id),
                    },
                    StackAction::Take {
                        count: 4 * crafts,
                        source: stack_slot(
                            container_id::CREATED_OUTPUT,
                            CREATED_OUTPUT_SLOT,
                            request_id,
                        ),
                        destination: stack_slot(container_id::HOTBAR, 1, planks_id),
                    },
                ],
                ..ItemStackRequestEntry::default()
            }],
        )
        .await;
        let (response, input, output) = crafting_result(
            &mut client,
            request_id,
            (window_id::INVENTORY, 0),
            (window_id::INVENTORY, 1),
        )
        .await;
        assert_eq!(response.status, expected, "{response:?}");
        if expected == stack_status::OK {
            assert_eq!(slot_info(&response, container_id::HOTBAR, 0).count, 0);
            assert_eq!(slot_info(&response, container_id::HOTBAR, 1).count, 12);
            assert_eq!(input, ItemInstance::AIR);
            assert_eq!((output.network_id, output.count), (plank_id, 12));
        } else {
            assert_eq!((input.network_id, input.count), (log_id, 2));
            assert_eq!(input.stack_network_id, Some(logs_id));
            assert_eq!((output.network_id, output.count), (plank_id, 4));
            assert_eq!(output.stack_network_id, Some(planks_id));
        }
    }
    select_slot(&mut client, 1).await;
    place_via_input(&mut client, FLOOR, UP, 1).await;
    assert_eq!(
        block_at(&mut client, ABOVE).await,
        item_state("minecraft:oak_planks"),
    );
    let remaining = inventory_slot(&mut client, window_id::INVENTORY, 1).await;
    assert_eq!((remaining.network_id, remaining.count), (plank_id, 11));
});

for_versions!(
    furnace_network_cooks_and_collects_smoker_output,
    |server, protocol| {
        use composter_bedrock_protocol::packets::{container_type, furnace_data, window_id};

        let (mut client, _) = server.join(protocol, "Cook").await;
        let mut hotbar = Vec::new();
        for (slot, name) in [(0, "smoker"), (1, "porkchop"), (2, "coal")] {
            assert!(server.core.console_command(format!("give .Cook {name} 1")));
            hotbar.push(inventory_slot(&mut client, window_id::INVENTORY, slot).await);
        }
        place_via_input(&mut client, FLOOR, UP, 0).await;
        block_at(&mut client, ABOVE).await;
        inventory_slot(&mut client, window_id::INVENTORY, 0).await;
        place_via_input(&mut client, ABOVE, UP, 0).await;
        let actor = client
            .recv_until(|packet| match packet {
                Packet::BlockActorData(actor) if actor.position == ABOVE => Some(actor.clone()),
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(
            actor.data.get("id"),
            Some(&composter_nbt::Tag::String("Smoker".into()))
        );
        let window = client
            .recv_until(|packet| match packet {
                Packet::ContainerOpen(open) if open.position == ABOVE => Some(open.clone()),
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(window.container_type, container_type::SMOKER);
        let id = u32::from(window.window_id);
        let content = client
            .recv_until(|packet| match packet {
                Packet::InventoryContent(content) if content.window_id == id => {
                    Some(content.clone())
                }
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(content.content, vec![ItemInstance::AIR; 3]);
        for (request_id, hotbar_slot, slot_kind, oven_slot, status) in [
            (-1, 1, container_id::FURNACE_RESULT, 2, stack_status::ERROR),
            (-3, 1, container_id::SMOKER_INGREDIENT, 0, stack_status::OK),
            (-5, 2, container_id::FURNACE_FUEL, 1, stack_status::OK),
        ] {
            send_requests(
                &mut client,
                vec![ItemStackRequestEntry {
                    request_id,
                    actions: vec![StackAction::Place {
                        count: 1,
                        source: stack_slot(
                            container_id::HOTBAR,
                            hotbar_slot,
                            hotbar[usize::from(hotbar_slot)].stack_network_id.unwrap(),
                        ),
                        destination: stack_slot(slot_kind, oven_slot, 0),
                    }],
                    ..ItemStackRequestEntry::default()
                }],
            )
            .await;
            let response = response_to(&mut client, request_id).await;
            assert_eq!(response.status, status, "{response:?}");
        }
        client
            .recv_until(|packet| match packet {
                Packet::ContainerSetData(data)
                    if data.window_id == window.window_id
                        && data.property == furnace_data::LIT_TIME
                        && data.value > 0 =>
                {
                    Some(())
                }
                _ => None,
            })
            .await
            .unwrap();
        let output = inventory_slot(&mut client, id, 2).await;
        let cooked = data::java_item_to_bedrock_item("minecraft:cooked_porkchop")
            .unwrap()
            .network_id;
        assert_eq!(output.network_id, cooked);
        send_requests(
            &mut client,
            vec![ItemStackRequestEntry {
                request_id: -7,
                actions: vec![StackAction::Take {
                    count: 1,
                    source: stack_slot(
                        container_id::FURNACE_RESULT,
                        2,
                        output.stack_network_id.unwrap(),
                    ),
                    destination: stack_slot(container_id::HOTBAR, 3, 0),
                }],
                ..ItemStackRequestEntry::default()
            }],
        )
        .await;
        assert_eq!(response_to(&mut client, -7).await.status, stack_status::OK);
        let collected = inventory_slot(&mut client, window_id::INVENTORY, 3).await;
        assert_eq!((collected.network_id, collected.count), (cooked, 1));
    }
);

for_versions!(
    shulker_container_network_uses_native_slots,
    |server, protocol| {
        use composter_bedrock_protocol::packets::{container_type, window_id};

        tokio::time::timeout(Duration::from_secs(20), async {
            let (mut client, _) = server.join(protocol, "Box").await;
            let mut given = Vec::new();
            for (slot, name) in [(0, "blue_shulker_box"), (1, "shulker_box"), (2, "diamond")] {
                assert!(server.core.console_command(format!("give .Box {name} 1")));
                given.push(inventory_slot(&mut client, window_id::INVENTORY, slot).await);
            }
            place_via_input(&mut client, FLOOR, UP, 0).await;
            block_at(&mut client, ABOVE).await;
            inventory_slot(&mut client, window_id::INVENTORY, 0).await;
            place_via_input(&mut client, ABOVE, UP, 0).await;
            let actor = client
                .recv_until(|packet| match packet {
                    Packet::BlockActorData(actor) if actor.position == ABOVE => Some(actor.clone()),
                    _ => None,
                })
                .await
                .unwrap();
            assert_eq!(actor.data.get_str("id"), Some("ShulkerBox"));
            assert_eq!(actor.data.get("facing"), Some(&composter_nbt::Tag::Byte(1)));
            let window = client
                .recv_until(|packet| match packet {
                    Packet::ContainerOpen(open) if open.position == ABOVE => Some(open.clone()),
                    _ => None,
                })
                .await
                .unwrap();
            assert_eq!(window.container_type, container_type::CONTAINER);
            let id = u32::from(window.window_id);
            let content = client
                .recv_until(|packet| match packet {
                    Packet::InventoryContent(content) if content.window_id == id => {
                        Some(content.clone())
                    }
                    _ => None,
                })
                .await
                .unwrap();
            assert_eq!(content.content, vec![ItemInstance::AIR; 27]);
            for (request_id, hotbar, status) in
                [(-1, 1, stack_status::ERROR), (-3, 2, stack_status::OK)]
            {
                send_requests(
                    &mut client,
                    vec![ItemStackRequestEntry {
                        request_id,
                        actions: vec![StackAction::Place {
                            count: 1,
                            source: stack_slot(
                                container_id::HOTBAR,
                                hotbar,
                                given[usize::from(hotbar)].stack_network_id.unwrap(),
                            ),
                            destination: stack_slot(container_id::SHULKER_BOX, 26, 0),
                        }],
                        ..ItemStackRequestEntry::default()
                    }],
                )
                .await;
                let response = response_to(&mut client, request_id).await;
                assert_eq!(response.status, status);
                if status == stack_status::OK {
                    assert_eq!(slot_info(&response, container_id::SHULKER_BOX, 26).count, 1);
                }
            }
            let diamond = inventory_slot(&mut client, id, 26).await;
            assert_eq!(
                diamond.network_id,
                data::java_item_to_bedrock_item("minecraft:diamond")
                    .unwrap()
                    .network_id
            );
        })
        .await
        .unwrap();
    }
);

for_versions!(furnace_crafting_requires_a_workbench, |server, protocol| {
    use composter_bedrock_protocol::packets::{ContainerClose, container_type, window_id};

    let (mut client, spawned) = server.join(protocol, "FurnaceCrafter").await;
    let recipe = spawned
        .other
        .iter()
        .filter_map(|packet| match packet {
            Packet::CraftingData(data) => Some(data.shaped.iter()),
            _ => None,
        })
        .flatten()
        .find(|recipe| recipe.id == "minecraft:furnace")
        .expect("furnace recipe advertised");
    assert_eq!(recipe.shape, Some((3, 3)));
    let furnace_item = data::java_item_to_bedrock_item("minecraft:furnace")
        .unwrap()
        .network_id;
    let cobblestone_item = data::java_item_to_bedrock_item("minecraft:cobblestone")
        .unwrap()
        .network_id;
    assert!(
        server
            .core
            .console_command("give .FurnaceCrafter cobblestone 8".into())
    );
    let cobblestone = inventory_slot(&mut client, window_id::INVENTORY, 0).await;
    assert_eq!(
        (cobblestone.network_id, cobblestone.count),
        (cobblestone_item, 8)
    );

    let take_furnace = |request_id| StackAction::Take {
        count: 1,
        source: stack_slot(
            container_id::CREATED_OUTPUT,
            CREATED_OUTPUT_SLOT,
            request_id,
        ),
        destination: stack_slot(container_id::HOTBAR, 2, 0),
    };
    send_requests(
        &mut client,
        vec![ItemStackRequestEntry {
            request_id: -1,
            actions: vec![
                StackAction::CraftRecipeAuto {
                    recipe_network_id: recipe.network_id,
                    number_of_crafts: 1,
                    ingredients: recipe.ingredients.clone(),
                },
                StackAction::Consume {
                    count: 8,
                    source: stack_slot(
                        container_id::HOTBAR,
                        0,
                        cobblestone.stack_network_id.unwrap(),
                    ),
                },
                take_furnace(-1),
            ],
            ..ItemStackRequestEntry::default()
        }],
    )
    .await;
    let (rejected, kept, unavailable) = crafting_result(
        &mut client,
        -1,
        (window_id::INVENTORY, 0),
        (window_id::INVENTORY, 2),
    )
    .await;
    assert_eq!(rejected.status, stack_status::ERROR);
    assert_eq!(kept, cobblestone);
    assert_eq!(unavailable, ItemInstance::AIR);

    assert!(
        server
            .core
            .console_command("give .FurnaceCrafter crafting_table 1".into())
    );
    inventory_slot(&mut client, window_id::INVENTORY, 1).await;
    select_slot(&mut client, 1).await;
    place_via_input(&mut client, FLOOR, UP, 1).await;
    assert_eq!(
        block_at(&mut client, ABOVE).await,
        item_state("minecraft:crafting_table")
    );
    assert_eq!(
        inventory_slot(&mut client, window_id::INVENTORY, 1).await,
        ItemInstance::AIR
    );
    place_via_input(&mut client, ABOVE, UP, 1).await;
    let opened = client
        .recv_until(|packet| match packet {
            Packet::ContainerOpen(opened) => Some(opened.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(opened.container_type, container_type::WORKBENCH);
    assert_eq!(opened.position, ABOVE);

    let mut hotbar_id = cobblestone.stack_network_id.unwrap();
    let mut ingredients = Vec::new();
    for (i, slot) in [32, 33, 34, 35, 37, 38, 39, 40].into_iter().enumerate() {
        let request_id = -3 - 2 * i as i32;
        send_requests(
            &mut client,
            vec![ItemStackRequestEntry {
                request_id,
                actions: vec![StackAction::Place {
                    count: 1,
                    source: stack_slot(container_id::HOTBAR, 0, hotbar_id),
                    destination: stack_slot(container_id::CRAFTING_INPUT, slot, 0),
                }],
                ..ItemStackRequestEntry::default()
            }],
        )
        .await;
        let placed = response_to(&mut client, request_id).await;
        assert_eq!(placed.status, stack_status::OK, "{placed:?}");
        hotbar_id = slot_info(&placed, container_id::HOTBAR, 0).stack_network_id;
        let grid_id = slot_info(&placed, container_id::CRAFTING_INPUT, slot).stack_network_id;
        ingredients.push(StackAction::Consume {
            count: 1,
            source: stack_slot(container_id::CRAFTING_INPUT, slot, grid_id),
        });
    }
    let request_id = -19;
    let mut actions = vec![StackAction::CraftRecipe {
        recipe_network_id: recipe.network_id,
        number_of_crafts: 1,
    }];
    actions.extend(ingredients);
    actions.push(take_furnace(request_id));
    send_requests(
        &mut client,
        vec![ItemStackRequestEntry {
            request_id,
            actions,
            ..ItemStackRequestEntry::default()
        }],
    )
    .await;
    let (crafted, consumed, furnace) = crafting_result(
        &mut client,
        request_id,
        (window_id::UI, 32),
        (window_id::INVENTORY, 2),
    )
    .await;
    assert_eq!(crafted.status, stack_status::OK, "{crafted:?}");
    assert_eq!(consumed, ItemInstance::AIR);
    assert_eq!((furnace.network_id, furnace.count), (furnace_item, 1));

    client
        .send(ContainerClose {
            window_id: opened.window_id,
            container_type: opened.container_type,
            server_side: false,
        })
        .await
        .unwrap();
    select_slot(&mut client, 2).await;
    let base = BlockPos {
        x: 2,
        z: 1,
        ..FLOOR
    };
    place_via_input(&mut client, base, UP, 2).await;
    let furnace_block = block_at(&mut client, BlockPos { y: ABOVE.y, ..base }).await;
    let unlit_furnace = ["north", "south", "west", "east"].map(|facing| {
        bedrock_state(
            composter_data::blocks::state_from_properties(
                "minecraft:furnace",
                &[("facing", facing), ("lit", "false")],
            )
            .unwrap(),
        )
    });
    assert!(unlit_furnace.contains(&furnace_block), "{furnace_block}");
    assert_eq!(
        inventory_slot(&mut client, window_id::INVENTORY, 2).await,
        ItemInstance::AIR
    );
});

fn use_item_data(pos: BlockPos, face: u8, hotbar_slot: i32) -> UseItemTransactionData {
    UseItemTransactionData {
        legacy_request_id: 0,
        legacy_set_item_slots: None,
        actions: Vec::new(),
        action_type: use_item_action::CLICK_BLOCK,
        trigger_type: 1,
        block_position: pos,
        block_face: face,
        hotbar_slot,
        hand: 0,
        held_item: ItemInstance::AIR,
        position: SPAWN_EYE,
        clicked_position: Vec3::new(0.5, 1.0, 0.5),
        block_runtime_id: 0,
        client_prediction: 0,
        client_cooldown_state: 0,
    }
}

/// Places by the legacy path: an `InventoryTransaction` packet.
async fn place_via_transaction(client: &mut BedrockClient, pos: BlockPos, face: u8, slot: i32) {
    client
        .send(InventoryTransaction {
            legacy_request_id: 0,
            legacy_set_item_slots: None,
            actions: Vec::new(),
            data: TransactionData::UseItem(use_item_data(pos, face, slot)),
        })
        .await
        .unwrap();
}

/// Places by the server-authoritative path: the item interaction of `PlayerAuthInput`.
async fn place_via_input(client: &mut BedrockClient, pos: BlockPos, face: u8, slot: i32) {
    client
        .send(PlayerAuthInput {
            position: SPAWN_EYE,
            item_interaction: Some(use_item_data(pos, face, slot)),
            ..PlayerAuthInput::default()
        })
        .await
        .unwrap();
}

async fn block_action(client: &mut BedrockClient, action: i32, pos: BlockPos, face: i32) {
    client
        .send(PlayerAuthInput {
            position: SPAWN_EYE,
            input_flags: composter_bedrock_protocol::packets::player::InputFlags::new().with(input_flag::VERTICAL_COLLISION),
            block_actions: Some(vec![PlayerBlockAction {
                action,
                position: pos,
                face,
            }]),
            ..PlayerAuthInput::default()
        })
        .await
        .unwrap();
}

async fn select_slot(client: &mut BedrockClient, slot: u8) {
    let runtime_id = client.start_game.as_ref().unwrap().entity_runtime_id;
    client
        .send(MobEquipment {
            entity_runtime_id: runtime_id,
            item: ItemInstance::AIR,
            inventory_slot: slot,
            hotbar_slot: slot,
            window_id: 0,
        })
        .await
        .unwrap();
}

/// The next `UpdateBlock` for `pos`.
async fn block_at(client: &mut BedrockClient, pos: BlockPos) -> u32 {
    // A rejected placement corrects both the clicked and the adjacent block. The two
    // layers for each may share one UpdateSubChunkBlocks rather than four UpdateBlocks.
    tokio::time::timeout(
        Duration::from_secs(20),
        client.recv_until(|p| match p {
            Packet::UpdateBlock(u) if u.position == pos && u.layer == 0 => Some(u.block_runtime_id),
            Packet::UpdateSubChunkBlocks(batch) => batch
                .standard
                .iter()
                .find(|change| change.position == pos)
                .map(|change| change.runtime_id),
            _ => None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("no block correction at {pos:?}"))
    .unwrap()
}

fn bedrock_state(state: BlockState) -> u32 {
    java_state_to_bedrock(state.0)
}

fn item_state(name: &str) -> u32 {
    let id = composter_data::items::id(name).unwrap();
    bedrock_state(composter_data::items::block_state(id).unwrap())
}

const FLOOR: BlockPos = BlockPos { x: 3, y: -61, z: 0 };
/// Above `FLOOR`: where a block placed on its top face appears.
const ABOVE: BlockPos = BlockPos { x: 3, y: -60, z: 0 };
const UP: u8 = 1;

#[path = "e2e/block_use.rs"]
mod block_use;
#[path = "e2e/parity_families.rs"]
mod parity_families;

for_versions_creative!(
    piston_arm_and_moving_block_reach_bedrock,
    |server, protocol| {
        use composter_nbt::Tag;
        let (mut builder, spawn) = server.join(protocol, "Pistons").await;
        for (slot, item) in [
            "minecraft:sticky_piston",
            "minecraft:stone",
            "minecraft:redstone_block",
        ]
        .into_iter()
        .enumerate()
        {
            let req = -(2 * slot as i32 + 1);
            send_requests(
                &mut builder,
                vec![pick(
                    req,
                    creative_id(&spawn, item),
                    8,
                    container_id::HOTBAR,
                    slot as u8,
                )],
            )
            .await;
            assert_eq!(
                response_to(&mut builder, req).await.status,
                stack_status::OK
            );
        }
        let src = BlockPos { z: -1, ..ABOVE };
        let dest = BlockPos { z: -2, ..ABOVE };
        select_slot(&mut builder, 0).await;
        place_via_input(&mut builder, FLOOR, UP, 0).await;
        let expected = composter_data::blocks::state_from_properties(
            "minecraft:sticky_piston",
            &[("facing", "north")],
        )
        .unwrap();
        assert_eq!(block_at(&mut builder, ABOVE).await, bedrock_state(expected));
        select_slot(&mut builder, 1).await;
        place_via_input(&mut builder, BlockPos { z: -1, ..FLOOR }, UP, 1).await;
        assert_eq!(
            block_at(&mut builder, src).await,
            item_state("minecraft:stone")
        );
        select_slot(&mut builder, 2).await;
        place_via_input(&mut builder, BlockPos { x: 4, ..FLOOR }, UP, 2).await;
        for extending in [true, false] {
            if !extending {
                block_action(
                    &mut builder,
                    player_action::CREATIVE_PLAYER_DESTROY_BLOCK,
                    BlockPos { x: 4, ..ABOVE },
                    i32::from(UP),
                )
                .await;
            }
            let at = if extending { dest } else { src };
            let from = if extending { src } else { dest };
            let placeholder =
                composter_bedrock_protocol::blocks::network_block_hash_simple("minecraft:moving_block");
            builder
                .recv_until(|packet| match packet {
                    Packet::UpdateBlock(u)
                        if u.layer == 0
                            && u.position == at
                            && u.block_runtime_id == placeholder =>
                    {
                        Some(())
                    }
                    _ => None,
                })
                .await
                .unwrap();
            let moving = builder
                .recv_until(|packet| match packet {
                    Packet::BlockActorData(a)
                        if a.position == at && a.data.get_str("id") == Some("MovingBlock") =>
                    {
                        Some(a.data.clone())
                    }
                    _ => None,
                })
                .await
                .unwrap();
            assert_eq!(
                moving.get("expanding"),
                Some(&Tag::Byte(i8::from(extending)))
            );
            assert_eq!(
                moving
                    .get("movingBlock")
                    .unwrap()
                    .as_compound()
                    .unwrap()
                    .get_str("name"),
                Some("minecraft:stone")
            );
            for (index, (prev, next)) in [(0., 0.), (0., 0.5), (0.5, 1.), (1., 1.)]
                .into_iter()
                .enumerate()
            {
                let frame = builder
                    .recv_until(|packet| match packet {
                        Packet::BlockActorData(a) if a.position == ABOVE => Some(a.data.clone()),
                        _ => None,
                    })
                    .await
                    .unwrap();
                let p = |f| if extending { f } else { 1. - f };
                let state = if extending {
                    [1, 1, 1, 2]
                } else {
                    [3, 3, 3, 0]
                };
                assert_eq!(frame.get("State"), Some(&Tag::Byte(state[index])));
                assert_eq!(frame.get("NewState"), frame.get("State"));
                assert_eq!(frame.get("LastProgress"), Some(&Tag::Float(p(prev))));
                assert_eq!(frame.get("Progress"), Some(&Tag::Float(p(next))));
                assert_eq!(frame.get("Sticky"), Some(&Tag::Byte(1)));
                if index < 3 {
                    assert_eq!(
                        frame.get("AttachedBlocks"),
                        Some(&Tag::IntArray(vec![from.x, from.y, from.z]))
                    );
                }
            }
            if extending {
                let (_late, snapshot) = server.join(protocol, "LatePiston").await;
                let chunk = snapshot
                    .chunks
                    .iter()
                    .find(|c| c.position.x == 0 && c.position.z == 0)
                    .unwrap();
                let decoded = decode_level_chunk(chunk).unwrap();
                assert!(
                    decoded
                        .block_entities
                        .iter()
                        .any(|a| a.get_str("id") == Some("PistonArm")
                            && a.get("State") == Some(&Tag::Byte(2))
                            && a.get_i32("x") == Some(ABOVE.x))
                );
            }
        }
    }
);

for_versions!(held_survival_mining_breaks_consecutive_targets, |server, protocol| {
    let (mut client, _) = server.join(protocol, "HoldMiner").await;
    let a = ABOVE;
    let b = BlockPos { x: a.x - 1, ..a };
    for pos in [a, b] {
        assert!(server.core.console_command(format!("setblock {} {} {} dirt", pos.x, pos.y, pos.z)));
        assert_eq!(block_at(&mut client, pos).await, item_state("minecraft:dirt"));
    }
    let air = bedrock_state(BlockState::AIR);
    client.send_input(SPAWN_EYE, 0.0, 0.0, &[input_flag::VERTICAL_COLLISION]).await.unwrap();
    block_action(&mut client, player_action::START_BREAK, a, 1).await;
    tokio::time::sleep(Duration::from_millis(1150)).await;
    block_action(&mut client, player_action::PREDICT_DESTROY_BLOCK, a, 1).await;
    assert_eq!(block_at(&mut client, a).await, air);

    // No second press: the held action continues onto the next target. Repeated
    // Continue packets must not reset the intervening server-side progress.
    for _ in 0..8 {
        block_action(&mut client, player_action::CONTINUE_DESTROY_BLOCK, b, 1).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    block_action(&mut client, player_action::PREDICT_DESTROY_BLOCK, b, -1).await;
    assert_eq!(block_at(&mut client, b).await, air);
});

for_versions!(held_survival_mining_handles_fast_leaf_targets, |server, protocol| {
    let (mut client, _) = server.join(protocol, "LeafMiner").await;
    let air = bedrock_state(BlockState::AIR);
    let a = ABOVE;
    let b = BlockPos { x: a.x - 1, ..a };
    for pos in [a, b] {
        assert!(server.core.console_command(format!(
            "setblock {} {} {} minecraft:oak_leaves[persistent=true]", pos.x, pos.y, pos.z
        )));
        assert_ne!(block_at(&mut client, pos).await, air);
    }
    assert!(server.core.console_command("give .LeafMiner minecraft:shears".into()));
    let shears = client.recv_until(|packet| match packet {
        Packet::InventorySlot(slot) if slot.window_id == 0 && slot.slot == 0 && slot.item != ItemInstance::AIR => Some(()),
        _ => None,
    }).await;
    assert!(shears.is_ok(), "the selected slot must hold the shears");
    client.send_input(SPAWN_EYE, 0.0, 0.0, &[input_flag::VERTICAL_COLLISION]).await.unwrap();
    for (pos, open) in [(a, player_action::START_BREAK), (b, player_action::CONTINUE_DESTROY_BLOCK)] {
        client.send(PlayerAuthInput {
            position: SPAWN_EYE,
            input_flags: composter_bedrock_protocol::packets::player::InputFlags::new().with(input_flag::VERTICAL_COLLISION),
            block_actions: Some(vec![
                PlayerBlockAction { action: open, position: pos, face: 1 },
                PlayerBlockAction { action: player_action::PREDICT_DESTROY_BLOCK, position: pos, face: -1 },
            ]),
            ..PlayerAuthInput::default()
        }).await.unwrap();
        assert_eq!(block_at(&mut client, pos).await, air, "leaf must break even at same-frame input");
    }
});

for_versions!(java_skin_refresh_follows_actor_spawn, |server, protocol| {
    use composter_core::session::{ALL_SKIN_PARTS, ClientAction, Edition, JoinRequest, PlayerProfile, Skin};
    let (mut viewer, _) = server.join(protocol, "SkinViewer").await;
    let uuid = uuid::Uuid::from_u128(0xa1c0);
    let pixels = vec![201; 64 * 64 * 4];
    let (reply, joined) = tokio::sync::oneshot::channel();
    server.core.join(JoinRequest {
        address: None,
        profile: PlayerProfile {
            uuid, name: "JavaSkin".into(), edition: Edition::Java, properties: Vec::new(),
            skin: Some(Arc::new(Skin { width: 64, height: 64, rgba: pixels.clone(), slim: true })),
            bedrock_skin: None, skin_parts: ALL_SKIN_PARTS,
        },
        view_distance: 2,
        reply,
    });
    let peer = joined.await.unwrap().unwrap();
    peer.actions.send(ClientAction::Loaded).await.unwrap();

    let mut added = false;
    let mut saw_actor = false;
    let refreshed = viewer.recv_until(|packet| match packet {
        Packet::AddPlayer(actor) if actor.uuid == uuid => {
            assert!(added, "profile must precede actor");
            saw_actor = true;
            None
        }
        Packet::PlayerList(list) => list.entries.iter().find_map(|entry| match entry {
            PlayerListEntry::Add(entry) if entry.uuid == uuid => {
                assert!(entry.skin.premium && entry.skin.override_appearance);
                assert_eq!(entry.skin.trusted, Some(true));
                assert_eq!(entry.skin.arm_size, 0);
                assert_eq!(entry.skin.image_data, pixels);
                added = true;
                saw_actor.then_some(())
            }
            _ => None,
        }),
        _ => None,
    }).await;
    assert!(refreshed.is_ok(), "same skin must be sent after the actor exists");
});

for_versions_creative!(creative_pick_select_place_and_break, |server, protocol| {
    let (mut a, a_spawn) = server.join(protocol, "Builder").await;
    let (mut b, _) = server.join(protocol, "Watcher").await;
    let stone = creative_id(&a_spawn, "minecraft:stone");

    // Pick stone from the creative menu straight into hotbar slot 2.
    send_requests(&mut a, vec![pick(-1, stone, 64, container_id::HOTBAR, 2)]).await;
    let resp = response_to(&mut a, -1).await;
    assert_eq!(resp.status, stack_status::OK, "{resp:?}");
    let placed = slot_info(&resp, container_id::HOTBAR, 2);
    assert_eq!(placed.count, 64);
    assert!(placed.stack_network_id > 0);
    let output = slot_info(&resp, container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT);
    assert_eq!((output.count, output.stack_network_id), (0, 0));

    // Select it, then place it on the floor: both players see the block.
    select_slot(&mut a, 2).await;
    place_via_transaction(&mut a, FLOOR, UP, 2).await;
    let stone_state = item_state("minecraft:stone");
    assert_eq!(block_at(&mut a, ABOVE).await, stone_state);
    assert_eq!(block_at(&mut b, ABOVE).await, stone_state);

    // Picking a placed block selects its existing hotbar stack on the client too.
    select_slot(&mut a, 0).await;
    a.send(composter_bedrock_protocol::packets::BlockPickRequest {
        position: ABOVE,
        include_data: false,
        hotbar_slot: 0,
    }).await.unwrap();
    let selection = a.recv_until(|packet| match packet {
        Packet::PlayerHotbar(p) if p.selected_slot == 2 => Some(p.clone()),
        _ => None,
    }).await.unwrap();
    assert!(selection.select);
    assert_eq!(selection.container_id, 0);
    let popup = a.recv_until(|packet| match packet {
        Packet::GuiDataPickItem(p) => Some(p.clone()),
        _ => None,
    }).await.unwrap();
    assert_eq!(popup.hotbar_slot, 2);
    assert_eq!(popup.item_name, "Stone");

    // Break it: creative breaks at once; both players see air again.
    block_action(
        &mut a,
        player_action::CREATIVE_PLAYER_DESTROY_BLOCK,
        ABOVE,
        i32::from(UP),
    )
    .await;
    assert_eq!(
        block_at(&mut a, ABOVE).await,
        bedrock_state(BlockState::AIR)
    );
    assert_eq!(
        block_at(&mut b, ABOVE).await,
        bedrock_state(BlockState::AIR)
    );

    // The same through the legacy PlayerAction packet.
    place_via_input(&mut a, FLOOR, UP, 2).await;
    assert_eq!(block_at(&mut a, ABOVE).await, stone_state);
    let runtime_id = a.start_game.as_ref().unwrap().entity_runtime_id;
    a.send(PlayerAction {
        entity_runtime_id: runtime_id,
        action: player_action::CREATIVE_PLAYER_DESTROY_BLOCK,
        block_position: ABOVE,
        result_position: ABOVE,
        face: i32::from(UP),
    })
    .await
    .unwrap();
    assert_eq!(
        block_at(&mut a, ABOVE).await,
        bedrock_state(BlockState::AIR)
    );
});

for_versions!(
    recipe_command_updates_the_bedrock_book,
    |server, protocol| {
        use composter_bedrock_protocol::packets::UnlockedRecipes;
        let (mut client, _) = server.join(protocol, "RecipeBook").await;
        assert!(
            server
                .core
                .console_command("recipe give .RecipeBook stick".to_owned())
        );
        let added = tokio::time::timeout(
            Duration::from_secs(8),
            client.recv_until(|packet| match packet {
                Packet::UnlockedRecipes(book) if book.action == UnlockedRecipes::ADD => {
                    Some(book.recipes.clone())
                }
                _ => None,
            }),
        )
        .await
        .expect("Bedrock recipe-add packet timed out")
        .unwrap();
        assert!(added.contains(&"minecraft:stick".to_owned()));
        assert!(
            server
                .core
                .console_command("recipe take .RecipeBook stick".to_owned())
        );
        let removed = tokio::time::timeout(
            Duration::from_secs(8),
            client.recv_until(|packet| match packet {
                Packet::UnlockedRecipes(book) if book.action == UnlockedRecipes::REMOVE => {
                    Some(book.recipes.clone())
                }
                _ => None,
            }),
        )
        .await
        .expect("Bedrock recipe-remove packet timed out")
        .unwrap();
        assert_eq!(added, removed);
        let cutter = composter_data::recipes::stonecutting().iter().find(|r| composter_data::recipe_book::known(r.name)).unwrap();
        let transform = composter_data::recipes::smithing().iter().find(|r| {
            matches!(r.kind, composter_data::recipes::SmithingKind::Transform { .. }) && composter_data::recipe_book::known(r.name)
        }).unwrap();
        for recipe in [cutter.name, transform.name] {
            for (verb, action) in [("give", UnlockedRecipes::ADD), ("take", UnlockedRecipes::REMOVE)] {
                assert!(server.core.console_command(format!("recipe {verb} .RecipeBook {recipe}")));
                let names = tokio::time::timeout(Duration::from_secs(5), client.recv_until(|packet| match packet {
                    Packet::UnlockedRecipes(book) if book.action == action => Some(book.recipes.clone()),
                    _ => None,
                })).await.expect("station recipe notification timed out").unwrap();
                assert!(names.iter().any(|s| s == recipe), "{recipe}: {names:?}");
            }
        }
    }
);

for_versions_creative!(throwable_projectile_packets, |server, protocol| {
    let (mut client, spawned) = server.join(protocol, "Thrower").await;
    let snowball = creative_id(&spawned, "minecraft:snowball");
    send_requests(
        &mut client,
        vec![pick(-1, snowball, 2, container_id::HOTBAR, 0)],
    )
    .await;
    assert_eq!(response_to(&mut client, -1).await.status, stack_status::OK);

    let mut air_click = use_item_data(FLOOR, UP, 0);
    air_click.action_type = use_item_action::CLICK_AIR;
    client
        .send(InventoryTransaction {
            legacy_request_id: 0,
            legacy_set_item_slots: None,
            actions: Vec::new(),
            data: TransactionData::UseItem(air_click),
        })
        .await
        .unwrap();

    let actor = client
        .recv_until(|packet| match packet {
            Packet::AddActor(actor) if actor.entity_type == "minecraft:snowball" => {
                Some(actor.clone())
            }
            _ => None,
        })
        .await
        .unwrap();
    assert!(actor.velocity.z > 1.45);
    let movement = client
        .recv_until(|packet| move_actor(packet, actor.entity_runtime_id).cloned())
        .await
        .unwrap();
    assert!(movement.position.z > actor.position.z && movement.position.y < actor.position.y);
    client
        .recv_until(|packet| match packet {
            Packet::RemoveActor(remove) if remove.entity_unique_id == actor.entity_unique_id => {
                Some(())
            }
            _ => None,
        })
        .await
        .unwrap();
});

for_versions_creative!(native_fox_spawn_and_movement_packets, |server, protocol| {
    let (mut client, spawned) = server.join(protocol, "FoxKeeper").await;
    let egg = creative_id(&spawned, "minecraft:fox_spawn_egg");
    send_requests(&mut client, vec![pick(-1, egg, 1, container_id::HOTBAR, 0)]).await;
    assert_eq!(response_to(&mut client, -1).await.status, stack_status::OK);
    place_via_transaction(&mut client, FLOOR, UP, 0).await;
    let fox = tokio::time::timeout(
        Duration::from_secs(4),
        client.recv_until(|packet| match packet {
            Packet::AddActor(actor) if actor.entity_type == "minecraft:fox" => Some(actor.clone()),
            _ => None,
        }),
    )
    .await
    .expect("fox spawn")
    .unwrap();
    assert!(
        fox.attributes
            .iter()
            .any(|a| a.name == "minecraft:health" && a.value == 10.0)
    );
    tokio::time::timeout(
        Duration::from_secs(6),
        client.recv_until(|packet| mob_moved(packet, fox.entity_runtime_id)),
    )
    .await
    .expect("fox movement")
    .unwrap();
});

for_versions_creative!(
    native_cow_interaction_and_death_packets,
    |server, protocol| {
        let (mut client, spawned) = server.join(protocol, "CattleKeeper").await;
        let egg = creative_id(&spawned, "minecraft:cow_spawn_egg");
        send_requests(&mut client, vec![pick(-1, egg, 1, container_id::HOTBAR, 0)]).await;
        assert_eq!(response_to(&mut client, -1).await.status, stack_status::OK);
        place_via_transaction(&mut client, FLOOR, UP, 0).await;
        let cow = tokio::time::timeout(
            Duration::from_secs(4),
            client.recv_until(|packet| match packet {
                Packet::AddActor(actor) if actor.entity_type == "minecraft:cow" => {
                    Some(actor.clone())
                }
                _ => None,
            }),
        )
        .await
        .expect("cow spawn")
        .unwrap();
        assert!(
            cow.attributes
                .iter()
                .any(|a| a.name == "minecraft:health" && a.value == 10.0)
        );
        tokio::time::timeout(
            Duration::from_secs(4),
            client.recv_until(|packet| mob_moved(packet, cow.entity_runtime_id)),
        )
        .await
        .expect("cow movement")
        .unwrap();
        let transaction = |action_type, hotbar_slot| InventoryTransaction {
            legacy_request_id: 0,
            legacy_set_item_slots: None,
            actions: Vec::new(),
            data: TransactionData::UseItemOnEntity(UseItemOnEntityData {
                target_runtime_id: cow.entity_runtime_id,
                action_type,
                hotbar_slot,
                hand: 0,
                held_item: ItemInstance::AIR,
                position: SPAWN_EYE,
                clicked_position: Vec3::new(0.0, 0.8, 0.0),
            }),
        };
        client.send(transaction(0, 0)).await.unwrap();
        let baby = tokio::time::timeout(
            Duration::from_secs(4),
            client.recv_until(|packet| match packet {
                Packet::AddActor(actor)
                    if actor.entity_type == "minecraft:cow"
                        && actor.entity_runtime_id != cow.entity_runtime_id =>
                {
                    Some(actor.clone())
                }
                _ => None,
            }),
        )
        .await
        .expect("calf spawn")
        .unwrap();
        assert!(
            matches!(baby.metadata.get(entity_data::FLAGS), Some(MetadataValue::Long(flags)) if flags & (1 << entity_flag::BABY) != 0)
        );
        let axe = creative_id(&spawned, "minecraft:netherite_axe");
        send_requests(&mut client, vec![pick(-2, axe, 1, container_id::HOTBAR, 1)]).await;
        assert_eq!(response_to(&mut client, -2).await.status, stack_status::OK);
        select_slot(&mut client, 1).await;
        tokio::time::sleep(Duration::from_millis(1300)).await;
        client.send(transaction(1, 1)).await.unwrap();
        tokio::time::timeout(
            Duration::from_secs(4),
            client.recv_until(|packet| match packet {
                Packet::ActorEvent(e)
                    if e.entity_runtime_id == cow.entity_runtime_id
                        && e.event_type == actor_event::DEATH =>
                {
                    Some(())
                }
                _ => None,
            }),
        )
        .await
        .expect("cow death event")
        .unwrap();
        tokio::time::timeout(
            Duration::from_secs(4),
            client.recv_until(|packet| match packet {
                Packet::RemoveActor(r) if r.entity_unique_id == cow.entity_unique_id => Some(()),
                _ => None,
            }),
        )
        .await
        .expect("cow removal")
        .unwrap();
    }
);

for_versions_creative!(rejected_placements_are_reverted, |server, protocol| {
    let (mut a, spawn) = server.join(protocol, "Reject").await;
    let stone = creative_id(&spawn, "minecraft:stone");
    send_requests(&mut a, vec![pick(-1, stone, 64, container_id::HOTBAR, 0)]).await;
    assert_eq!(response_to(&mut a, -1).await.status, stack_status::OK);

    // Too far away: the client predicted a block there, the server sends air back.
    let far = BlockPos {
        x: 30,
        y: -61,
        z: 0,
    };
    place_via_input(&mut a, far, UP, 0).await;
    let above_far = BlockPos { y: -60, ..far };
    assert_eq!(
        block_at(&mut a, above_far).await,
        bedrock_state(BlockState::AIR)
    );

    // Occupied: a second block on the same spot is refused and the stone stays.
    place_via_transaction(&mut a, FLOOR, UP, 0).await;
    assert_eq!(block_at(&mut a, ABOVE).await, item_state("minecraft:stone"));
    place_via_transaction(&mut a, FLOOR, UP, 0).await;
    assert_eq!(block_at(&mut a, ABOVE).await, item_state("minecraft:stone"));

    // A face value outside 0..6 is ignored, and so is a click on air.
    place_via_transaction(&mut a, FLOOR, 9, 0).await;
    let mut air_click = use_item_data(FLOOR, UP, 0);
    air_click.action_type = use_item_action::CLICK_AIR;
    a.send(InventoryTransaction {
        legacy_request_id: 0,
        legacy_set_item_slots: None,
        actions: Vec::new(),
        data: TransactionData::UseItem(air_click),
    })
    .await
    .unwrap();
    a.send(Text::chat(".Reject", "still here")).await.unwrap();
    until_text(&mut a, "<.Reject> still here", |_| {}).await;
});

for_versions_creative!(inventory_move_swap_delete_and_reject, |server, protocol| {
    let (mut a, spawn) = server.join(protocol, "Mover").await;
    let stone = creative_id(&spawn, "minecraft:stone");
    let dirt = creative_id(&spawn, "minecraft:dirt");

    send_requests(&mut a, vec![pick(-1, stone, 64, container_id::HOTBAR, 0)]).await;
    let r1 = response_to(&mut a, -1).await;
    assert_eq!(r1.status, stack_status::OK);
    let stone_id = slot_info(&r1, container_id::HOTBAR, 0).stack_network_id;
    send_requests(
        &mut a,
        vec![pick(-3, dirt, 64, container_id::INVENTORY, 20)],
    )
    .await;
    let r2 = response_to(&mut a, -3).await;
    assert_eq!(r2.status, stack_status::OK);
    let dirt_id = slot_info(&r2, container_id::INVENTORY, 20).stack_network_id;
    assert_ne!(stone_id, dirt_id);

    // Split: half of slot 0 goes over the cursor to slot 1 (the cursor id is the request's).
    send_requests(
        &mut a,
        vec![ItemStackRequestEntry {
            request_id: -5,
            actions: vec![
                StackAction::Take {
                    count: 32,
                    source: stack_slot(container_id::HOTBAR, 0, stone_id),
                    destination: stack_slot(container_id::CURSOR, 0, 0),
                },
                StackAction::Place {
                    count: 32,
                    source: stack_slot(container_id::CURSOR, 0, -5),
                    destination: stack_slot(container_id::HOTBAR, 1, 0),
                },
            ],
            ..ItemStackRequestEntry::default()
        }],
    )
    .await;
    let r3 = response_to(&mut a, -5).await;
    assert_eq!(r3.status, stack_status::OK, "{r3:?}");
    assert_eq!(slot_info(&r3, container_id::HOTBAR, 0).count, 32);
    let half = slot_info(&r3, container_id::HOTBAR, 1);
    assert_eq!(half.count, 32);
    assert_eq!(slot_info(&r3, container_id::CURSOR, 0).count, 0);
    let (slot0_id, slot1_id) = (
        slot_info(&r3, container_id::HOTBAR, 0).stack_network_id,
        half.stack_network_id,
    );

    // Swap slot 1 (32 stone) with slot 20 (64 dirt).
    send_requests(
        &mut a,
        vec![ItemStackRequestEntry {
            request_id: -7,
            actions: vec![StackAction::Swap {
                source: stack_slot(container_id::HOTBAR, 1, slot1_id),
                destination: stack_slot(container_id::INVENTORY, 20, dirt_id),
            }],
            ..ItemStackRequestEntry::default()
        }],
    )
    .await;
    let r4 = response_to(&mut a, -7).await;
    assert_eq!(r4.status, stack_status::OK, "{r4:?}");
    assert_eq!(slot_info(&r4, container_id::HOTBAR, 1).count, 64);
    assert_eq!(slot_info(&r4, container_id::INVENTORY, 20).count, 32);
    let moved_id = slot_info(&r4, container_id::INVENTORY, 20).stack_network_id;

    // Delete the 32 stone in slot 20.
    send_requests(
        &mut a,
        vec![ItemStackRequestEntry {
            request_id: -9,
            actions: vec![StackAction::Destroy {
                count: 32,
                source: stack_slot(container_id::INVENTORY, 20, moved_id),
            }],
            ..ItemStackRequestEntry::default()
        }],
    )
    .await;
    let r5 = response_to(&mut a, -9).await;
    assert_eq!(r5.status, stack_status::OK, "{r5:?}");
    let emptied = slot_info(&r5, container_id::INVENTORY, 20);
    assert_eq!((emptied.count, emptied.stack_network_id), (0, 0));

    // A stale stack id is refused and the client gets the real content of the slots back.
    send_requests(
        &mut a,
        vec![ItemStackRequestEntry {
            request_id: -11,
            actions: vec![StackAction::Take {
                count: 1,
                source: stack_slot(container_id::HOTBAR, 0, slot0_id + 500),
                destination: stack_slot(container_id::CURSOR, 0, 0),
            }],
            ..ItemStackRequestEntry::default()
        }],
    )
    .await;
    let r6 = response_to(&mut a, -11).await;
    assert_eq!(r6.status, stack_status::ERROR);
    let resent = a
        .recv_until(|p| match p {
            Packet::InventorySlot(s) if s.window_id == 0 && s.slot == 0 => Some(s.item.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(resent.count, 32);
    assert_eq!(resent.stack_network_id, Some(slot0_id));

    // A creative item that does not exist is refused.
    send_requests(
        &mut a,
        vec![ItemStackRequestEntry {
            request_id: -13,
            actions: vec![StackAction::CraftCreative {
                creative_item_network_id: 9_999_999,
                crafts: 1,
            }],
            ..ItemStackRequestEntry::default()
        }],
    )
    .await;
    assert_eq!(response_to(&mut a, -13).await.status, stack_status::ERROR);

    // The core has everything: select slot 1 (the dirt that came from the swap) and place it.
    select_slot(&mut a, 1).await;
    place_via_transaction(&mut a, FLOOR, UP, 1).await;
    assert_eq!(block_at(&mut a, ABOVE).await, item_state("minecraft:dirt"));
});

for_versions!(
    completion_changes_with_operator_permissions,
    |server, protocol| {
        let (mut client, spawned) = server.join(protocol, "Typist").await;
        let initial = spawned
            .other
            .iter()
            .find_map(|packet| match packet {
                Packet::AvailableCommands(list) if !list.commands.is_empty() => Some(list),
                _ => None,
            })
            .expect("non-empty completion list during spawn");
        assert!(initial.commands.iter().any(|c| c.name == "help"));
        let restricted = |name: &str| matches!(name, "give" | "aimassist" | "camera");
        assert!(initial.commands.iter().all(|c| !restricted(&c.name)));
        assert!(server.core.console_command("op .Typist".into()));
        let modes = client
            .recv_until(|packet| match packet {
                Packet::AvailableCommands(list) => {
                    let modes = list.soft_enums.iter().find(|e| e.name == "GameMode")?;
                    for (name, count) in [("camera", 3), ("aimassist", 7)] {
                        let cmd = list.commands.iter().find(|c| c.name == name).unwrap();
                        assert_eq!(cmd.overloads.len(), 2);
                        assert_eq!(cmd.overloads[0].parameters.len(), count);
                        if name == "aimassist" {
                            assert!(cmd.overloads[0].parameters[6].optional);
                            assert!(list.soft_enums.iter().any(|e| e.name == "McsAssistPreset"
                                && e.values == [composter_core::session::TRADING_ASSIST]));
                        }
                        assert_eq!(cmd.overloads[1].parameters.len(), 2);
                    }
                    assert!(list.soft_enums.iter().any(|e| e.name == "McsCameraPreset"
                        && e.values == [composter_core::session::ASSISTED_FIRST_PERSON]));
                    Some(modes.values.clone())
                }
                _ => None,
            })
            .await
            .unwrap();
        assert!(modes.iter().any(|mode| mode == "creative"));
        assert!(server.core.console_command("deop .Typist".into()));
        client
            .recv_until(|packet| match packet {
                Packet::AvailableCommands(list)
                    if !list.commands.is_empty()
                        && list.commands.iter().all(|cmd| !restricted(&cmd.name)) =>
                {
                    Some(())
                }
                _ => None,
            })
            .await
            .unwrap();
    }
);

for_versions_creative!(commands_and_request_floods, |server, protocol| {
    let (mut a, _) = server.join(protocol, "Typist").await;
    a.send(CommandRequest {
        command: "/abc".into(),
        ..CommandRequest::default()
    })
    .await
    .unwrap();
    let reply = a
        .recv_until(|p| text_of(p).map(str::to_string))
        .await
        .unwrap();
    assert!(reply.starts_with("Unknown command"), "{reply}");

    // A flood of item stack requests (each one refused) ends the session with a reason.
    let (mut flooder, _) = server.join(protocol, "Spammer").await;
    let junk = |id: i32| ItemStackRequestEntry {
        request_id: id,
        ..ItemStackRequestEntry::default()
    };
    for round in 0..40 {
        let requests = (0..32).map(|i| junk(-(round * 32 + i) * 2 - 1)).collect();
        if flooder.send(ItemStackRequest { requests }).await.is_err() {
            break;
        }
    }
    let message = flooder.wait_closed().await.unwrap();
    assert!(
        message.is_some_and(|m| m.contains("inventory requests")),
        "the flooder is told why"
    );

    // The well-behaved player is unaffected.
    a.send(Text::chat(".Typist", "fine")).await.unwrap();
    until_text(&mut a, "<.Typist> fine", |_| {}).await;
});

// ---------------------------------------------------------------------------------------------
// Online mode: Xbox Live login and encryption
// ---------------------------------------------------------------------------------------------

/// Runs `$body` once per protocol version on an online-mode server that trusts a fresh
/// `TestAuthority`.
macro_rules! for_versions_online {
    ($name:ident, |$server:ident, $authority:ident, $protocol:ident| $body:expr) => {
        mod $name {
            use super::*;

            async fn scenario($server: TestServer, $authority: TestAuthority, $protocol: u32) {
                $body
                $server.stop().await;
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn v2225() {
                let authority = TestAuthority::new();
                scenario(TestServer::start_online(&authority).await, authority, V2225).await;
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn v2259() {
                let authority = TestAuthority::new();
                scenario(TestServer::start_online(&authority).await, authority, V2259).await;
            }
        }
    };
}

const XUID_A: u64 = 2_535_428_691_234_567;
const XUID_B: u64 = 2_535_400_000_000_042;

async fn join_online(
    server: &TestServer,
    authority: &TestAuthority,
    protocol: u32,
    xuid: u64,
    gamertag: &str,
    defect: Defect,
) -> Result<(BedrockClient, Spawned), ClientError> {
    let config = ClientConfig::online(protocol, gamertag, authority.login(xuid, gamertag, defect));
    let mut client = BedrockClient::connect(server.addr, &config).await?;
    let spawned = client.spawn(i32::from(VIEW), CHUNKS).await?;
    Ok((client, spawned))
}

/// Opens a connection, negotiates and tries to log in; the refusal message of the server.
async fn refused_login(
    server: &TestServer,
    protocol: u32,
    config: &ClientConfig,
) -> Result<String, ClientError> {
    let rak = BedrockClient::connect_rak(server.addr).await?;
    let version = composter_bedrock_protocol::ProtocolVersion::from_number(protocol).unwrap();
    let mut c = BedrockClient::from_rak(rak, version, Duration::from_secs(20));
    c.negotiate(config).await?;
    match c.start_login(config, server.addr).await {
        Err(ClientError::Disconnected(message)) => Ok(message),
        Err(other) => Err(other),
        // An offline-style login gets no handshake: the refusal comes as a plain disconnect.
        Ok(()) => c
            .wait_closed()
            .await?
            .ok_or_else(|| ClientError::Unexpected("closed without a message".into())),
    }
}

for_versions_online!(
    online_login_plays_over_the_encrypted_stream,
    |server, authority, protocol| {
        let (mut a, a_spawn) =
            join_online(&server, &authority, protocol, XUID_A, "Ann", Defect::None)
                .await
                .unwrap();
        let (mut b, b_spawn) =
            join_online(&server, &authority, protocol, XUID_B, "Bob", Defect::None)
                .await
                .unwrap();

        // The identity the core saw: UUID from the XUID, name = prefix + gamertag.
        let ann_uuid = online_uuid(XUID_A);
        assert_eq!(ann_uuid, uuid::Uuid::from_u64_pair(0, XUID_A));
        assert_eq!(ann_uuid.to_string(), "00000000-0000-0000-0009-01f57e7e8f07");
        let own = a_spawn.other.iter().find_map(|p| match p {
            Packet::PlayerList(list) => list.entries.iter().find_map(|e| match e {
                PlayerListEntry::Add(add) if add.uuid == ann_uuid => Some(add.username.clone()),
                _ => None,
            }),
            _ => None,
        });
        assert_eq!(own.as_deref(), Some(".Ann"));
        let _ = b_spawn;

        // Walk and chat, all of it encrypted.
        let ann_rt = see_player(&mut b, &b_spawn, ann_uuid)
            .await
            .entity_runtime_id;
        let target = Vec3::new(3.5, -58.38, -2.25);
        a.send_input(target, 0.0, 90.0, &[input_flag::VERTICAL_COLLISION])
            .await
            .unwrap();
        let moved = b
            .recv_until(|p| move_actor(p, ann_rt).cloned())
            .await
            .unwrap();
        assert_eq!(moved.position, target);
        a.send(Text::chat(".Ann", "hello encrypted")).await.unwrap();
        until_text(&mut b, "<.Ann> hello encrypted", |_| {}).await;
        until_text(&mut a, "<.Ann> hello encrypted", |_| {}).await;
    }
);

for_versions_online!(
    online_login_accepts_token_only_chain_only_and_both,
    |server, authority, protocol| {
        let (_a, _) = join_online(&server, &authority, protocol, 1001, "Both", Defect::None)
            .await
            .unwrap();
        let (_b, _) = join_online(
            &server,
            &authority,
            protocol,
            1002,
            "TokenOnly",
            Defect::TokenOnly,
        )
        .await
        .unwrap();
        let (_c, c_spawn) = join_online(
            &server,
            &authority,
            protocol,
            1003,
            "ChainOnly",
            Defect::ChainOnly,
        )
        .await
        .unwrap();
        let listed = c_spawn.other.iter().any(|p| match p {
        Packet::PlayerList(l) => l.entries.iter().any(|e| {
            matches!(e, PlayerListEntry::Add(a) if a.uuid == online_uuid(1003) && a.username == ".ChainOnly")
        }),
        _ => false,
    });
        assert!(listed);
    }
);

for_versions_online!(
    online_names_are_made_valid_and_clashes_refused,
    |server, authority, protocol| {
        // Spaces, odd characters and long names are sanitised and disambiguated by XUID.
        let expected_a = composter_bedrock::online_player_name("Two Words#7", ".", 11).unwrap();
        let (_a, a_spawn) = join_online(
            &server,
            &authority,
            protocol,
            11,
            "Two Words#7",
            Defect::None,
        )
        .await
        .unwrap();
        assert!(a_spawn.other.iter().any(|p| match p {
            Packet::PlayerList(l) => l.entries.iter().any(|e| {
                matches!(e, PlayerListEntry::Add(a) if a.username == expected_a && a.uuid == online_uuid(11))
            }),
            _ => false,
        }));
        let expected_b =
            composter_bedrock::online_player_name("AVeryLongGamertagIndeed", ".", 12).unwrap();
        let (_b, b_spawn) = join_online(
            &server,
            &authority,
            protocol,
            12,
            "AVeryLongGamertagIndeed",
            Defect::None,
        )
        .await
        .unwrap();
        assert!(b_spawn.other.iter().any(|p| match p {
            Packet::PlayerList(l) => l.entries.iter().any(|e| {
                matches!(e, PlayerListEntry::Add(a) if a.username == expected_b && a.uuid == online_uuid(12))
            }),
            _ => false,
        }));

        // A different account whose gamertag sanitises to the same stem gets a distinct XUID tag
        // and does not collide with account 11.
        let expected_c = composter_bedrock::online_player_name("Two_Words#7", ".", 13).unwrap();
        assert_ne!(
            expected_a.to_ascii_lowercase(),
            expected_c.to_ascii_lowercase()
        );
        let (_c, c_spawn) = join_online(
            &server,
            &authority,
            protocol,
            13,
            "Two_Words#7",
            Defect::None,
        )
        .await
        .unwrap();
        assert!(c_spawn.other.iter().any(|p| match p {
            Packet::PlayerList(l) => l.entries.iter().any(|e| {
                matches!(e, PlayerListEntry::Add(a) if a.username == expected_c && a.uuid == online_uuid(13))
            }),
            _ => false,
        }));

        // Two distinct accounts with the exact same clean name (case-insensitively) still cannot
        // occupy the same name simultaneously.
        let (_d, _) = join_online(&server, &authority, protocol, 14, "CleanOne", Defect::None)
            .await
            .unwrap();
        let clash = join_online(&server, &authority, protocol, 15, "cleanone", Defect::None).await;
        match clash {
            Err(_) => {}
            Ok((mut e, _)) => {
                let message = e.wait_closed().await.unwrap();
                assert!(message.is_some_and(|m| m.contains("name is already online")));
            }
        }
        // The same account twice is the core's duplicate login.
        let again = join_online(
            &server,
            &authority,
            protocol,
            11,
            "Two Words#7",
            Defect::None,
        )
        .await;
        assert!(again.is_err(), "same account twice");
    }
);

for_versions_online!(
    online_mode_refuses_what_is_not_authenticated,
    |server, authority, protocol| {
        let defects = [
            Defect::SelfSignedToken,
            Defect::SelfSignedChain,
            Defect::ChainForeignRoot,
            Defect::ChainExpired,
            Defect::ExpiredToken,
            Defect::FutureToken,
            Defect::WrongIssuer,
            Defect::WrongAudience,
            Defect::TokenSignedByOtherKey,
            Defect::UnknownKeyId,
            Defect::TokenAlgNone,
            Defect::TokenAlgHs256,
            Defect::TokenWithoutXuid,
            Defect::ClientDataOtherKey,
        ];
        for defect in defects {
            let config =
                ClientConfig::online(protocol, "Mallory", authority.login(66, "Mallory", defect));
            let message = refused_login(&server, protocol, &config).await;
            let message = message.unwrap_or_else(|e| panic!("{defect:?}: {e}"));
            assert!(!message.is_empty(), "{defect:?} gets a reason");
            assert!(
                message.contains("Xbox Live") || message.contains("sign in again"),
                "{defect:?}: {message}"
            );
        }
        // An offline-style login (dummy signatures, the layout of the offline test client) too.
        let offline = ClientConfig::new(protocol, "Offline");
        let message = refused_login(&server, protocol, &offline).await.unwrap();
        assert!(message.contains("Xbox Live"), "{message}");

        // Nothing was admitted, and the server still works.
        let (_ok, _) = join_online(&server, &authority, protocol, 67, "Real", Defect::None)
            .await
            .unwrap();
        assert_eq!(server.core.player_count(), 1);
    }
);

/// The server kicked the client for a bad frame (and the kick, itself encrypted, was readable).
async fn assert_invalid_packet(client: &mut BedrockClient) {
    let message = client.wait_closed().await.expect("the server closes");
    assert_eq!(message.as_deref(), Some("Invalid packet"));
}

/// Waits until the server closed the connection, without decoding what it still sends (it is
/// encrypted, and this client did not switch encryption on).
async fn raw_closed(client: &BedrockClient) {
    let closed = tokio::time::timeout(Duration::from_secs(20), async {
        while client.rak().recv().await.is_some() {}
    })
    .await;
    assert!(closed.is_ok(), "the server must close the connection");
}

/// Counts how often keys are asked for, and can be told to fail.
struct SpySource {
    inner: Arc<dyn TokenKeySource>,
    calls: AtomicUsize,
    fail: bool,
}

impl TokenKeySource for SpySource {
    fn key<'a>(
        &'a self,
        key_id: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<composter_bedrock::online::TrustedTokenKey, KeyError>>
                + Send
                + 'a,
        >,
    > {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Box::pin(async { Err(KeyError::Unavailable("the service is down".into())) });
        }
        self.inner.key(key_id)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cheap_refusals_never_touch_the_key_source_and_outages_fail_closed() {
    let authority = TestAuthority::new();
    let spy = Arc::new(SpySource {
        inner: authority.trust().token_keys,
        calls: AtomicUsize::new(0),
        fail: false,
    });
    let mut trust = authority.trust();
    trust.token_keys = spy.clone();
    let server = TestServer::start_online_with(trust).await;
    // The warm-up of the source is not a login; none of the cheap refusals asks for a key.
    let before = spy.calls.load(Ordering::SeqCst);
    for defect in [
        Defect::SelfSignedToken,
        Defect::SelfSignedChain,
        Defect::TokenAlgNone,
        Defect::TokenAlgHs256,
        Defect::ChainForeignRoot,
    ] {
        let config = ClientConfig::online(V2259, "X", authority.login(5, "X", defect));
        refused_login(&server, V2259, &config).await.unwrap();
    }
    assert_eq!(spy.calls.load(Ordering::SeqCst), before);
    // A token that does get through the cheap checks asks for exactly one key.
    let config = ClientConfig::online(V2259, "X", authority.login(5, "X", Defect::WrongIssuer));
    refused_login(&server, V2259, &config).await.unwrap();
    assert_eq!(spy.calls.load(Ordering::SeqCst), before + 1);
    server.stop().await;

    // The key source cannot answer: nobody gets in, and they are told to try again later.
    let down = Arc::new(SpySource {
        inner: authority.trust().token_keys,
        calls: AtomicUsize::new(0),
        fail: true,
    });
    let mut trust = authority.trust();
    trust.token_keys = down;
    let server = TestServer::start_online_with(trust).await;
    let config = ClientConfig::online(V2259, "Y", authority.login(6, "Y", Defect::TokenOnly));
    let message = refused_login(&server, V2259, &config).await.unwrap();
    assert!(message.contains("not available"), "{message}");
    assert_eq!(server.core.player_count(), 0);
    server.stop().await;
}

for_versions_online!(
    online_session_rejects_tampered_replayed_and_plain_frames,
    |server, authority, protocol| {
        let join = |xuid: u64, name: &'static str| {
            let server = &server;
            let authority = &authority;
            async move {
                join_online(server, authority, protocol, xuid, name, Defect::None)
                    .await
                    .unwrap()
                    .0
            }
        };

        // A bit flipped in an encrypted frame.
        let mut c = join(21, "Flip").await;
        let mut frame = c.encode_frame(Text::chat(".Flip", "tampered")).unwrap();
        let at = frame.len() / 2;
        frame[at] ^= 0x04;
        c.send_raw(frame).unwrap();
        assert_invalid_packet(&mut c).await;

        // The same frame twice (replay).
        let mut c = join(22, "Replay").await;
        let frame = c.encode_frame(Text::chat(".Replay", "once")).unwrap();
        c.send_raw(frame.clone()).unwrap();
        until_text(&mut c, "<.Replay> once", |_| {}).await;
        c.send_raw(frame).unwrap();
        assert_invalid_packet(&mut c).await;

        // Frames out of order (the counter is wrong).
        let mut c = join(23, "Order").await;
        let first = c.encode_frame(Text::chat(".Order", "first")).unwrap();
        let second = c.encode_frame(Text::chat(".Order", "second")).unwrap();
        c.send_raw(second).unwrap();
        let _ = first;
        assert_invalid_packet(&mut c).await;

        // A frame skipped (dropped by an attacker).
        let mut c = join(24, "Skip").await;
        let _lost = c.encode_frame(Text::chat(".Skip", "lost")).unwrap();
        let next = c.encode_frame(Text::chat(".Skip", "next")).unwrap();
        c.send_raw(next).unwrap();
        assert_invalid_packet(&mut c).await;

        // A plaintext frame after encryption started.
        let mut c = join(25, "Plain").await;
        let plain = c.plain_frame(Text::chat(".Plain", "in the clear")).unwrap();
        c.send_raw(plain).unwrap();
        assert_invalid_packet(&mut c).await;

        // The encryption handshake answered in plaintext (a client trying to skip encryption).
        let config = ClientConfig::online(
            protocol,
            "Skipper",
            authority.login(26, "Skipper", Defect::None),
        );
        let rak = BedrockClient::connect_rak(server.addr).await.unwrap();
        let version = composter_bedrock_protocol::ProtocolVersion::from_number(protocol).unwrap();
        let mut c = BedrockClient::from_rak(rak, version, Duration::from_secs(20));
        c.negotiate(&config).await.unwrap();
        c.send_login(&config, server.addr).await.unwrap();
        assert!(matches!(
            c.recv().await,
            Ok(Packet::ServerToClientHandshake(_))
        ));
        let plain = c
            .plain_frame(composter_bedrock_protocol::packets::ClientToServerHandshake)
            .unwrap();
        c.send_raw(plain).unwrap();
        raw_closed(&c).await;
        // ... and a client that never answers is not let in either: nothing but the handshake works.
        let config =
            ClientConfig::online(protocol, "Mute", authority.login(27, "Mute", Defect::None));
        let rak = BedrockClient::connect_rak(server.addr).await.unwrap();
        let mut c = BedrockClient::from_rak(rak, version, Duration::from_secs(20));
        c.negotiate(&config).await.unwrap();
        c.send_login(&config, server.addr).await.unwrap();
        assert!(matches!(
            c.recv().await,
            Ok(Packet::ServerToClientHandshake(_))
        ));
        c.send(composter_bedrock_protocol::packets::ClientCacheStatus { enabled: false })
            .await
            .unwrap();
        raw_closed(&c).await;

        // None of that hurt anybody else.
        let mut ok = join(30, "Fine").await;
        ok.send(Text::chat(".Fine", "still works")).await.unwrap();
        until_text(&mut ok, "<.Fine> still works", |_| {}).await;
    }
);

for_versions_online!(
    unverified_handshake_cannot_squat_player_name,
    |server, authority, protocol| {
        // An attacker sends a valid Login for "Victim" and stalls BEFORE proving possession of
        // the private key (`ClientToServerHandshake`).
        let version = composter_bedrock_protocol::ProtocolVersion::from_number(protocol).unwrap();
        let squatter_cfg = ClientConfig::online(
            protocol,
            "Victim",
            authority.login(500, "Victim", Defect::None),
        );
        let rak = BedrockClient::connect_rak(server.addr).await.unwrap();
        let mut squatter = BedrockClient::from_rak(rak, version, Duration::from_secs(20));
        squatter.negotiate(&squatter_cfg).await.unwrap();
        squatter
            .send_login(&squatter_cfg, server.addr)
            .await
            .unwrap();
        assert!(matches!(
            squatter.recv().await,
            Ok(Packet::ServerToClientHandshake(_))
        ));

        // While the squatter is stalled before ClientToServerHandshake, the real "Victim"
        // completes the handshake and joins without being blocked by NameRegistry.
        let (mut real, _) = join_online(&server, &authority, protocol, 500, "Victim", Defect::None)
            .await
            .unwrap();
        real.send(Text::chat(".Victim", "i am in")).await.unwrap();
        until_text(&mut real, "<.Victim> i am in", |_| {}).await;
        drop(squatter);
    }
);

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_servers_do_not_encrypt_and_ignore_online_logins_as_before() {
    let server = TestServer::start().await;
    let (mut c, _) = server.join(V2259, "Plain").await;
    // A plaintext frame is fine on an offline server: the plain helper and the normal path agree.
    let frame = c.plain_frame(Text::chat(".Plain", "no cipher")).unwrap();
    c.send_raw(frame).unwrap();
    until_text(&mut c, "<.Plain> no cipher", |_| {}).await;
    server.stop().await;
}

#[tokio::test]
async fn online_mode_needs_no_key_source_to_start() {
    // Production trust is built without touching the network (keys load lazily).
    let core = Server::spawn(CoreConfig::default(), Arc::new(FlatGenerator));
    let config = BedrockConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        online_mode: true,
        ..BedrockConfig::default()
    };
    let frontend = BedrockFrontend::bind(config, core.clone()).await.unwrap();
    frontend.shutdown().await;
    core.shutdown();
    let core2 = core.clone();
    tokio::task::spawn_blocking(move || core2.wait())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn crafting_acknowledges_plugin_decision_before_the_next_request() {
    use composter_bedrock_protocol::packets::window_id;
    use composter_core::extension::{CoreApi, Event, Extension, InventoryOp};

    struct CraftDecisions(u8);
    impl Extension for CraftDecisions {
        fn on_event(&mut self, api: &mut dyn CoreApi, event: &mut Event) {
            match event {
                Event::InventoryAction {
                    player,
                    op: InventoryOp::Craft { .. },
                    cancelled,
                } => {
                    match self.0 {
                        0 => *cancelled = true,
                        2 => assert!(api.close_container(*player)),
                        3 => assert!(api.kick(*player, "craft disconnected")),
                        _ => {}
                    }
                    self.0 += 1;
                }
                Event::PlayerChat {
                    player,
                    message,
                    cancelled,
                } if message == "open crafting" => {
                    *cancelled = true;
                    assert!(api.open_crafting_table(*player));
                }
                _ => {}
            }
        }
    }

    let core = Server::builder(CoreConfig::default())
        .extension(Box::new(CraftDecisions(0)))
        .spawn();
    let config = BedrockConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        ..BedrockConfig::default()
    };
    let frontend = BedrockFrontend::bind(config, core.clone()).await.unwrap();
    let server = TestServer {
        core,
        addr: frontend.local_addr(),
        frontend: Some(frontend),
    };
    let (mut client, spawn) = server.join(V2259, "GatedCraft").await;
    let recipe_id = spawn
        .other
        .iter()
        .find_map(|packet| {
            let Packet::CraftingData(packet) = packet else {
                return None;
            };
            packet
                .shaped
                .iter()
                .find(|r| r.id == "minecraft:oak_planks")
                .map(|r| r.network_id)
        })
        .expect("oak planks recipe advertised");
    assert!(
        server
            .core
            .console_command("give .GatedCraft oak_log 2".into())
    );
    let log = inventory_slot(&mut client, window_id::INVENTORY, 0).await;
    let craft = |request_id| ItemStackRequestEntry {
        request_id,
        actions: vec![
            StackAction::CraftRecipeAuto {
                recipe_network_id: recipe_id,
                number_of_crafts: 1,
                ingredients: Vec::new(),
            },
            StackAction::Take {
                count: 4,
                source: stack_slot(
                    container_id::CREATED_OUTPUT,
                    CREATED_OUTPUT_SLOT,
                    request_id,
                ),
                destination: stack_slot(container_id::HOTBAR, 1, 0),
            },
        ],
        ..ItemStackRequestEntry::default()
    };
    send_requests(&mut client, vec![craft(-1)]).await;
    let (rejected, input, result) = crafting_result(
        &mut client,
        -1,
        (window_id::INVENTORY, 0),
        (window_id::INVENTORY, 1),
    )
    .await;
    assert_eq!(rejected.status, stack_status::ERROR);
    assert_eq!(input, log);
    assert_eq!(result, ItemInstance::AIR);

    let next = ItemStackRequestEntry {
        request_id: -5,
        actions: vec![StackAction::Take {
            count: 4,
            source: stack_slot(container_id::HOTBAR, 1, -3),
            destination: stack_slot(container_id::HOTBAR, 2, 0),
        }],
        ..ItemStackRequestEntry::default()
    };
    let last = ItemStackRequestEntry {
        request_id: -7,
        actions: vec![StackAction::Take {
            count: 4,
            source: stack_slot(container_id::HOTBAR, 2, -5),
            destination: stack_slot(container_id::HOTBAR, 3, 0),
        }],
        ..ItemStackRequestEntry::default()
    };
    send_requests(&mut client, vec![craft(-3), next, last]).await;
    let accepted = response_to(&mut client, -3).await;
    assert_eq!(accepted.status, stack_status::OK);
    assert_eq!(slot_info(&accepted, container_id::HOTBAR, 1).count, 4);
    let moved = response_to(&mut client, -5).await;
    assert_eq!(moved.status, stack_status::OK);
    assert_eq!(slot_info(&moved, container_id::HOTBAR, 2).count, 4);
    let last = response_to(&mut client, -7).await;
    assert_eq!(last.status, stack_status::OK);
    let planks = inventory_slot(&mut client, window_id::INVENTORY, 3).await;
    assert_eq!(
        Some(slot_info(&last, container_id::HOTBAR, 3).stack_network_id),
        planks.stack_network_id
    );
    let plank_id = data::java_item_to_bedrock_item("minecraft:oak_planks")
        .unwrap()
        .network_id;
    assert_eq!((planks.network_id, planks.count), (plank_id, 4));

    client
        .send(Text::chat(".GatedCraft", "open crafting"))
        .await
        .unwrap();
    let window = client
        .recv_until(|packet| match packet {
            Packet::ContainerOpen(open) => Some(open.window_id),
            _ => None,
        })
        .await
        .unwrap();
    send_requests(&mut client, vec![craft(-9)]).await;
    client
        .recv_until(|packet| match packet {
            Packet::ContainerClose(close) if close.window_id == window => Some(()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(
        response_to(&mut client, -9).await.status,
        stack_status::ERROR
    );

    send_requests(&mut client, vec![craft(-11)]).await;
    assert_eq!(
        client.wait_closed().await.unwrap().as_deref(),
        Some("craft disconnected")
    );
    server.stop().await;
}

#[path = "e2e/spawn_dimension.rs"]
mod spawn_dimension;

for_versions!(
    changing_dimension_holds_chunks_until_the_client_acknowledges,
    |server, protocol| {
        use composter_bedrock_protocol::packets::player_action;

        let (mut client, _) = server.join(protocol, "Voyager").await;
        let runtime_id = 1;
        assert!(
            server
                .core
                .console_command("execute in the_nether run tp .Voyager 12 40 12".into())
        );
        let change = client
            .recv_until(|p| match p {
                Packet::ChangeDimension(c) => Some(c.clone()),
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(change.dimension, 1, "the nether is dimension 1 on the wire");
        assert!(change.position.y > 39.0);
        // No chunk of the nether before the client says the change is done.
        client
            .send(PlayerAction {
                entity_runtime_id: runtime_id,
                action: player_action::DIMENSION_CHANGE_DONE,
                block_position: BlockPos { x: 0, y: 0, z: 0 },
                result_position: BlockPos { x: 0, y: 0, z: 0 },
                face: 0,
            })
            .await
            .unwrap();
        let chunk = client
            .recv_until(|p| match p {
                Packet::LevelChunk(c) if c.dimension == 1 => Some(c.clone()),
                _ => None,
            })
            .await
            .unwrap();
        // The nether is 128 blocks high on Bedrock: eight sub-chunks.
        assert_eq!(chunk.sub_chunk_count, 8);
        assert!(
            server
                .core
                .console_command("execute in overworld run tp .Voyager 1 -60 1".into())
        );
        let back = client
            .recv_until(|p| match p {
                Packet::ChangeDimension(c) => Some(c.clone()),
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(back.dimension, 0);
    }
);

for_versions!(
    a_created_overworld_type_world_passes_through_another_dimension,
    |server, protocol| {
        let (mut client, _) = server.join(protocol, "Hopper").await;
        // One world per protocol version run: the key is process-wide.
        let name = format!("bedrock_e2e_{protocol}");
        let dim = server
            .core
            .create_world(composter_core::worlds::WorldSpec::named(
                &name,
                composter_world::Dimension::Overworld,
                1,
            ))
            .expect("world created");
        assert_eq!(dim.bedrock_id(), 0);
        assert!(
            server
                .core
                .console_command(format!("execute in minecraft:{name} run tp .Hopper 3 -60 3"))
        );
        // Bedrock only knows dimension 0 for both levels: the client is moved through the
        // Nether so that it drops the old level (it ignores a change to its own dimension).
        let first = client
            .recv_until(|p| match p {
                Packet::ChangeDimension(c) => Some(c.clone()),
                _ => None,
            })
            .await
            .unwrap();
        let second = client
            .recv_until(|p| match p {
                Packet::ChangeDimension(c) => Some(c.clone()),
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!((first.dimension, second.dimension), (1, 0));
    }
);

// ---------------------------------------------------------------- stonecutter, smithing table

/// Places the station block the player holds in hotbar slot 0 at `ABOVE`, opens it and returns
/// the `ContainerOpen` of its window.
async fn open_station_block(
    client: &mut BedrockClient,
) -> composter_bedrock_protocol::packets::ContainerOpen {
    place_via_input(client, FLOOR, UP, 0).await;
    block_at(client, ABOVE).await;
    inventory_slot(
        client,
        composter_bedrock_protocol::packets::window_id::INVENTORY,
        0,
    )
    .await;
    place_via_input(client, ABOVE, UP, 0).await;
    client
        .recv_until(|packet| match packet {
            Packet::ContainerOpen(open) if open.position == ABOVE => Some(open.clone()),
            _ => None,
        })
        .await
        .unwrap()
}

/// What the server really holds in hotbar slot `slot`: a request that cannot be right is
/// refused, and a refusal makes the server send the true content of the slots it names.
async fn hotbar_truth(client: &mut BedrockClient, request_id: i32, slot: u8) -> ItemInstance {
    send_requests(
        client,
        vec![ItemStackRequestEntry {
            request_id,
            actions: vec![StackAction::Take {
                count: 1,
                source: stack_slot(container_id::HOTBAR, slot, 4_000_000),
                destination: stack_slot(container_id::HOTBAR, 8, 0),
            }],
            ..ItemStackRequestEntry::default()
        }],
    )
    .await;
    assert_eq!(
        response_to(client, request_id).await.status,
        stack_status::ERROR
    );
    inventory_slot(
        client,
        composter_bedrock_protocol::packets::window_id::INVENTORY,
        u32::from(slot),
    )
    .await
}

fn place_request(
    request_id: i32,
    count: u8,
    from: (u8, u8, i32),
    to: (u8, u8),
) -> ItemStackRequestEntry {
    ItemStackRequestEntry {
        request_id,
        actions: vec![StackAction::Place {
            count,
            source: stack_slot(from.0, from.1, from.2),
            destination: stack_slot(to.0, to.1, 0),
        }],
        ..ItemStackRequestEntry::default()
    }
}

fn bedrock_item_id(java: &str) -> i16 {
    data::java_item_to_bedrock_item(java).unwrap().network_id
}

for_versions!(cartography_locks_after_payment_and_refreshes_the_copy, |server, protocol| {
    use composter_bedrock_protocol::packets::{MapCreateLockedCopy, container_type, ui_slot, window_id};
    use composter_nbt::Tag;

    tokio::time::timeout(Duration::from_secs(20), async {
        let (mut client, _) = server.join(protocol, "Carto").await;
        let mut given = Vec::new();
        for (slot, name) in [(0, "cartography_table"), (1, "map"), (2, "glass_pane")] {
            assert!(server.core.console_command(format!("give .Carto {name}")));
            given.push(inventory_slot(&mut client, window_id::INVENTORY, slot).await);
        }
        select_slot(&mut client, 1).await;
        place_via_input(&mut client, FLOOR, UP, 1).await;
        let filled = inventory_slot(&mut client, window_id::INVENTORY, 1).await;
        let map_id = |stack: &ItemInstance| match stack.extra.data().unwrap().nbt.unwrap().get("map_uuid") {
            Some(Tag::Long(id)) => *id,
            _ => panic!("missing map ID: {stack:?}"),
        };
        let original = map_id(&filled);
        select_slot(&mut client, 0).await;
        let window = open_station_block(&mut client).await;
        assert_eq!(window.container_type, container_type::CARTOGRAPHY);
        for (id, slot, stack, place) in [
            (-1, 1, &filled, (container_id::CARTOGRAPHY_INPUT, ui_slot::CARTOGRAPHY_INPUT)),
            (-3, 2, &given[2], (container_id::CARTOGRAPHY_ADDITIONAL, ui_slot::CARTOGRAPHY_ADDITIONAL)),
        ] {
            let req = place_request(id, 1, (container_id::HOTBAR, slot, stack.stack_network_id.unwrap()), place);
            send_requests(&mut client, vec![req]).await;
            assert_eq!(response_to(&mut client, id).await.status, stack_status::OK);
        }
        send_requests(&mut client, vec![ItemStackRequestEntry {
            request_id: -5,
            actions: vec![
                StackAction::CraftRecipe { recipe_network_id: 0, number_of_crafts: 1 },
                StackAction::Take {
                    count: 1,
                    source: stack_slot(container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT, -5),
                    destination: stack_slot(container_id::HOTBAR, 4, 0),
                },
            ],
            ..ItemStackRequestEntry::default()
        }]).await;
        let crafted = response_to(&mut client, -5).await;
        assert_eq!(crafted.status, stack_status::OK, "{crafted:?}");
        let copy = map_id(&hotbar_truth(&mut client, -7, 4).await);
        assert_ne!(original, copy);
        client.send(MapCreateLockedCopy { original_map_id: original, new_map_id: copy }).await.unwrap();
        let update = client.recv_until(|p| match p {
            Packet::ClientBoundMapItemData(data) if data.map_id == copy && data.pixels.is_some() => Some(data.clone()),
            _ => None,
        }).await.unwrap();
        assert!(update.locked);
        assert_eq!(update.pixels.unwrap().len(), 128 * 128);
    }).await.expect("cartography transaction timed out");
});

for_versions!(
    stonecutter_cuts_the_picked_recipe_and_cancel_returns_the_input,
    |server, protocol| {
        use composter_bedrock_protocol::packets::{ContainerClose, container_type, ui_slot, window_id};

        tokio::time::timeout(Duration::from_secs(30), async {
            let (mut client, spawned) = server.join(protocol, "Mason").await;
            let mut given = Vec::new();
            for (slot, name, count) in [(0, "stonecutter", 1), (1, "stone", 3)] {
                assert!(
                    server
                        .core
                        .console_command(format!("give .Mason {name} {count}"))
                );
                given.push(inventory_slot(&mut client, window_id::INVENTORY, slot).await);
            }
            // The recipes are announced as stonecutter shapeless recipes.
            let recipe = spawned
                .other
                .iter()
                .filter_map(|p| match p {
                    Packet::CraftingData(data) => Some(data.shapeless.iter()),
                    _ => None,
                })
                .flatten()
                .filter(|r| r.tag == "stonecutter")
                .find(|r| {
                    matches!(
                        &r.ingredients[0].descriptor,
                        composter_bedrock_protocol::packets::ItemDescriptor::Item { name, .. }
                            if name == "minecraft:stone"
                    ) && r.outputs[0].network_id
                        == i32::from(bedrock_item_id("minecraft:stone_slab"))
                })
                .expect("stone to slab is announced");
            assert_eq!(recipe.outputs[0].count, 2);
            let window = open_station_block(&mut client).await;
            assert_eq!(window.container_type, container_type::STONECUTTER);
            let player = client.start_game.as_ref().unwrap().entity_unique_id;
            let preview = |packet: &Packet| match packet {
                Packet::ClientboundStonecutterSetRecipe(update) => {
                    assert_eq!(update.player_unique_id, player);
                    assert_eq!(update.container_id, window.window_id);
                    Some(update.recipe_index)
                }
                _ => None,
            };
            assert_eq!(client.recv_until(preview).await.unwrap(), -1);
            // A recipe that was never announced is refused.
            let input = given[1].stack_network_id.unwrap();
            send_requests(
                &mut client,
                vec![place_request(
                    -1,
                    3,
                    (container_id::HOTBAR, 1, input),
                    (container_id::STONECUTTER_INPUT, ui_slot::STONECUTTER_INPUT),
                )],
            )
            .await;
            let placed = response_to(&mut client, -1).await;
            assert_eq!(placed.status, stack_status::OK, "{placed:?}");
            assert_eq!(
                slot_info(
                    &placed,
                    container_id::STONECUTTER_INPUT,
                    ui_slot::STONECUTTER_INPUT
                )
                .count,
                3
            );
            // Selection is an index in the displayed subset, not a recipe network ID.
            use composter_bedrock_protocol::packets::ServerboundStonecutterSetRecipe;
            let choices: Vec<_> = spawned.other.iter().filter_map(|p| match p {
                Packet::CraftingData(data) => Some(data.shapeless.iter()),
                _ => None,
            }).flatten().filter(|r| {
                r.tag == "stonecutter" && matches!(
                    &r.ingredients[0].descriptor,
                    composter_bedrock_protocol::packets::ItemDescriptor::Item { name, .. }
                        if name == "minecraft:stone"
                )
            }).collect();
            let slab = choices.iter().position(|r| r.network_id == recipe.network_id).unwrap() as i32;
            let other = choices.iter().position(|r| r.network_id != recipe.network_id).unwrap() as i32;
            let select = |container_id, recipe_index| ServerboundStonecutterSetRecipe {
                container_id, recipe_index,
            };
            client.send(select(window.window_id + 1, other)).await.unwrap();
            client.send(select(window.window_id, choices.len() as i32)).await.unwrap();
            client.send(select(window.window_id, slab)).await.unwrap();
            assert_eq!(client.recv_until(preview).await.unwrap(), slab);
            // Duplicate selections are idempotent, clearing the preview spends nothing.
            client.send(select(window.window_id, slab)).await.unwrap();
            client.send(select(window.window_id, -1)).await.unwrap();
            assert_eq!(client.recv_until(preview).await.unwrap(), -1);
            client.send(select(window.window_id, other)).await.unwrap();
            assert_eq!(client.recv_until(preview).await.unwrap(), other);
            // The actual request below, not this preview, determines both result and cost.
            let cut = |request_id, recipe_network_id, crafts| ItemStackRequestEntry {
                request_id,
                actions: vec![
                    StackAction::CraftRecipe {
                        recipe_network_id,
                        number_of_crafts: crafts,
                    },
                    StackAction::Consume {
                        count: crafts,
                        source: stack_slot(
                            container_id::STONECUTTER_INPUT,
                            ui_slot::STONECUTTER_INPUT,
                            placed
                                .containers
                                .iter()
                                .flat_map(|c| &c.slots)
                                .next()
                                .unwrap()
                                .stack_network_id,
                        ),
                    },
                    StackAction::Take {
                        count: 2 * crafts,
                        source: stack_slot(
                            container_id::CREATED_OUTPUT,
                            CREATED_OUTPUT_SLOT,
                            request_id,
                        ),
                        destination: stack_slot(container_id::HOTBAR, 4, 0),
                    },
                ],
                ..ItemStackRequestEntry::default()
            };
            send_requests(&mut client, vec![cut(-3, 1, 1)]).await;
            let bad = response_to(&mut client, -3).await;
            assert_eq!(bad.status, stack_status::ERROR, "an unannounced recipe id");
            // Cutting twice in one request.
            send_requests(&mut client, vec![cut(-5, recipe.network_id, 2)]).await;
            let done = response_to(&mut client, -5).await;
            assert_eq!(done.status, stack_status::OK, "{done:?}");
            assert_eq!(slot_info(&done, container_id::HOTBAR, 4).count, 4);
            assert_eq!(
                slot_info(
                    &done,
                    container_id::STONECUTTER_INPUT,
                    ui_slot::STONECUTTER_INPUT
                )
                .count,
                1
            );
            let slabs = hotbar_truth(&mut client, -7, 4).await;
            assert_eq!(
                (slabs.network_id, slabs.count),
                (bedrock_item_id("minecraft:stone_slab"), 4)
            );
            // Closing without taking anything gives the input back.
            client
                .send(ContainerClose {
                    window_id: window.window_id,
                    container_type: window.container_type,
                    server_side: false,
                })
                .await
                .unwrap();
            let mut stone = 0;
            while stone < 1 {
                let back = client
                    .recv_until(|p| match p {
                        Packet::InventorySlot(u) if u.window_id == window_id::INVENTORY => {
                            Some(u.item.clone())
                        }
                        _ => None,
                    })
                    .await
                    .unwrap();
                if back.network_id == bedrock_item_id("minecraft:stone") {
                    stone += u32::from(back.count);
                }
            }
            assert_eq!(stone, 1);
        })
        .await
        .unwrap();
    }
);

for_versions!(
    smithing_table_upgrades_through_the_core,
    |server, protocol| {
        use composter_bedrock_protocol::packets::{
            ContainerClose, ItemDescriptor, container_type, ui_slot, window_id,
        };

        tokio::time::timeout(Duration::from_secs(30), async {
        let (mut client, spawned) = server.join(protocol, "Smith").await;
        let mut given = Vec::new();
        for (slot, name) in [
            (0, "smithing_table"),
            (1, "netherite_upgrade_smithing_template"),
            (2, "diamond_pickaxe"),
            (3, "netherite_ingot"),
        ] {
            assert!(server.core.console_command(format!("give .Smith {name} 1")));
            given.push(inventory_slot(&mut client, window_id::INVENTORY, slot).await);
        }
        let packets: Vec<_> = spawned
            .other
            .iter()
            .filter_map(|p| match p {
                Packet::CraftingData(data) => Some(data),
                _ => None,
            })
            .collect();
        let upgrade = packets
            .iter()
            .flat_map(|d| &d.smithing_transform)
            .find(|r| {
                matches!(&r.base.descriptor, ItemDescriptor::Item { name, .. } if name == "minecraft:diamond_pickaxe")
            })
            .expect("the pickaxe upgrade is announced");
        assert_eq!(upgrade.tag, "smithing_table");
        assert_eq!(
            upgrade.result.as_ref().unwrap().network_id,
            i32::from(bedrock_item_id("minecraft:netherite_pickaxe"))
        );
        let trim = packets
            .iter()
            .flat_map(|d| &d.smithing_trim)
            .next()
            .expect("the trim recipe is announced");
        assert_eq!(trim.base.descriptor, ItemDescriptor::Tag("minecraft:trimmable_armors".into()));
        let window = open_station_block(&mut client).await;
        assert_eq!(window.container_type, container_type::SMITHING_TABLE);
        let slots = [
            (1, container_id::SMITHING_TABLE_TEMPLATE, ui_slot::SMITHING_TEMPLATE),
            (2, container_id::SMITHING_TABLE_INPUT, ui_slot::SMITHING_INPUT),
            (3, container_id::SMITHING_TABLE_MATERIAL, ui_slot::SMITHING_MATERIAL),
        ];
        let mut stack_ids = Vec::new();
        for (n, (hotbar, container, ui)) in slots.into_iter().enumerate() {
            let request_id = -1 - 2 * n as i32;
            let id = given[usize::from(hotbar)].stack_network_id.unwrap();
            send_requests(
                &mut client,
                vec![place_request(request_id, 1, (container_id::HOTBAR, hotbar, id), (container, ui))],
            )
            .await;
            let response = response_to(&mut client, request_id).await;
            assert_eq!(response.status, stack_status::OK, "{response:?}");
            stack_ids.push(slot_info(&response, container, ui).stack_network_id);
        }
        let upgrade_request = |request_id, recipe_network_id| ItemStackRequestEntry {
            request_id,
            actions: [
                (container_id::SMITHING_TABLE_TEMPLATE, ui_slot::SMITHING_TEMPLATE, stack_ids[0]),
                (container_id::SMITHING_TABLE_INPUT, ui_slot::SMITHING_INPUT, stack_ids[1]),
                (container_id::SMITHING_TABLE_MATERIAL, ui_slot::SMITHING_MATERIAL, stack_ids[2]),
            ]
            .into_iter()
            .map(|(container, ui, id)| StackAction::Consume {
                count: 1,
                source: stack_slot(container, ui, id),
            })
            .chain([StackAction::Take {
                count: 1,
                source: stack_slot(container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT, request_id),
                destination: stack_slot(container_id::HOTBAR, 5, 0),
            }])
            .fold(
                vec![StackAction::CraftRecipe {
                    recipe_network_id,
                    number_of_crafts: 1,
                }],
                |mut all, a| {
                    all.push(a);
                    all
                },
            ),
            ..ItemStackRequestEntry::default()
        };
        send_requests(&mut client, vec![upgrade_request(-9, 7)]).await;
        assert_eq!(response_to(&mut client, -9).await.status, stack_status::ERROR);
        send_requests(&mut client, vec![upgrade_request(-11, upgrade.network_id)]).await;
        let done = response_to(&mut client, -11).await;
        assert_eq!(done.status, stack_status::OK, "{done:?}");
        assert_eq!(slot_info(&done, container_id::HOTBAR, 5).count, 1);
        let result = hotbar_truth(&mut client, -13, 5).await;
        assert_eq!(
            (result.network_id, result.count),
            (bedrock_item_id("minecraft:netherite_pickaxe"), 1)
        );
        // All three inputs were used up, so closing returns nothing: the window just ends.
        client
            .send(ContainerClose {
                window_id: window.window_id,
                container_type: window.container_type,
                server_side: false,
            })
            .await
            .unwrap();
        client
            .recv_until(|p| match p {
                Packet::ContainerClose(close) if close.window_id == window.window_id => Some(()),
                _ => None,
            })
            .await
            .unwrap();
    })
    .await
    .unwrap();
    }
);
for_versions!(
    skeleton_shows_its_bow_draws_it_and_shoots_a_survival_player,
    |server, protocol| {
        let (mut client, _) = server.join(protocol, "Archery").await;
        for command in [
            "difficulty hard",
            "time set midnight",
            "summon minecraft:skeleton 8.5 -60 0.5",
        ] {
            assert!(server.core.console_command(command.into()), "{command}");
        }
        let wait = Duration::from_secs(20);
        let skeleton = tokio::time::timeout(
            wait,
            client.recv_until(|packet| match packet {
                Packet::AddActor(actor) if actor.entity_type == "minecraft:skeleton" => {
                    Some(actor.entity_runtime_id)
                }
                _ => None,
            }),
        )
        .await
        .expect("skeleton spawn")
        .unwrap();
        // The bow in its hand.
        tokio::time::timeout(
            wait,
            client.recv_until(|packet| match packet {
                Packet::MobEquipment(e)
                    if e.entity_runtime_id == skeleton && e.item.network_id != 0 =>
                {
                    Some(())
                }
                _ => None,
            }),
        )
        .await
        .expect("the skeleton holds an item")
        .unwrap();
        // The drawn bow shows as an item in use.
        tokio::time::timeout(
        wait,
        client.recv_until(|packet| match packet {
            Packet::SetActorData(d)
                if d.entity_runtime_id == skeleton
                    && matches!(
                        d.metadata.get(entity_data::FLAGS),
                        Some(MetadataValue::Long(flags)) if flags & (1 << entity_flag::USING_ITEM) != 0
                    ) =>
            {
                Some(())
            }
            _ => None,
        }),
    )
    .await
    .expect("the bow is drawn")
    .unwrap();
        // The arrow flies and lands on the player.
        tokio::time::timeout(
            wait,
            client.recv_until(|packet| match packet {
                Packet::AddActor(actor) if actor.entity_type == "minecraft:arrow" => Some(()),
                _ => None,
            }),
        )
        .await
        .expect("an arrow was shot")
        .unwrap();
        tokio::time::timeout(
            wait,
            client.recv_until(|packet| match packet {
                Packet::UpdateAttributes(u)
                    if u.entity_runtime_id != skeleton
                        && u.attributes
                            .iter()
                            .any(|a| a.name == "minecraft:health" && a.value < 20.0) =>
                {
                    Some(())
                }
                _ => None,
            }),
        )
        .await
        .expect("the player is hurt")
        .unwrap();
        // The direct projectile is not the attacker. A skeleton's ActorType
        // carries SkeletonMonster category bits, not its runtime id.
        let attacker = tokio::time::timeout(wait, client.recv_until(|p| match p {
            Packet::SetLastHurtBy(hit) => Some(hit.actor_type),
            _ => None,
        })).await.expect("skeleton damage source").unwrap();
        assert_eq!(attacker, 1_116_962);
    }
);

for_versions_creative!(
    item_frame_is_hung_and_filled_on_bedrock,
    |server, protocol| {
        use composter_bedrock_protocol::blocks::{StateValue, network_block_hash};
        use composter_nbt::Tag;
        use std::collections::BTreeMap;
        let (mut client, spawn) = server.join(protocol, "Framer").await;
        for (slot, item) in ["minecraft:stone", "minecraft:item_frame"]
            .into_iter()
            .enumerate()
        {
            let req = -(2 * slot as i32 + 1);
            send_requests(
                &mut client,
                vec![pick(
                    req,
                    creative_id(&spawn, item),
                    8,
                    container_id::HOTBAR,
                    slot as u8,
                )],
            )
            .await;
            assert_eq!(response_to(&mut client, req).await.status, stack_status::OK);
        }
        // Stone on the floor, then the frame on its east face.
        select_slot(&mut client, 0).await;
        place_via_input(&mut client, FLOOR, UP, 0).await;
        assert_eq!(
            block_at(&mut client, ABOVE).await,
            item_state("minecraft:stone")
        );
        select_slot(&mut client, 1).await;
        place_via_input(&mut client, ABOVE, 5, 1).await;
        let cell = BlockPos { x: 4, ..ABOVE };
        let frame = network_block_hash(
            "minecraft:frame",
            &BTreeMap::from([
                ("facing_direction".to_owned(), StateValue::Int(5)),
                ("item_frame_map_bit".to_owned(), StateValue::Byte(0)),
                ("item_frame_photo_bit".to_owned(), StateValue::Byte(0)),
            ]),
        );
        assert_eq!(block_at(&mut client, cell).await, frame);
        let empty = client
            .recv_until(|p| match p {
                Packet::BlockActorData(d) if d.position == cell => Some(d.data.clone()),
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(empty.get("id"), Some(&Tag::String("ItemFrame".into())));
        assert!(empty.get("Item").is_none());

        // Click the frame with the stone: the block entity carries the item.
        select_slot(&mut client, 0).await;
        place_via_input(&mut client, cell, 5, 0).await;
        let filled = client
            .recv_until(|p| match p {
                Packet::BlockActorData(d) if d.position == cell && d.data.get("Item").is_some() => {
                    Some(d.data.clone())
                }
                _ => None,
            })
            .await
            .unwrap();
        let Some(Tag::Compound(item)) = filled.get("Item") else {
            panic!("an item compound");
        };
        assert_eq!(
            item.get("Name"),
            Some(&Tag::String("minecraft:stone".into()))
        );
    }
);

for_versions!(
    a_beacon_opens_its_screen_and_a_book_edit_signs_the_book,
    |server, protocol| {
        use composter_bedrock_protocol::packets::{
            BookEdit, BookEditAction, LecternUpdate, container_type, window_id,
        };

        tokio::time::timeout(Duration::from_secs(30), async {
            let (mut client, _spawned) = server.join(protocol, "Keeper").await;
            for (slot, name) in [(0, "beacon"), (1, "writable_book")] {
                assert!(
                    server
                        .core
                        .console_command(format!("give .Keeper {name} 1"))
                );
                inventory_slot(&mut client, window_id::INVENTORY, slot).await;
            }
            let window = open_station_block(&mut client).await;
            assert_eq!(window.container_type, container_type::BEACON);
            // The book is signed from the slot the client holds it in.
            client
                .send(BookEdit {
                    slot: 1,
                    action: BookEditAction::Sign {
                        title: "Title".into(),
                        author: "Keeper".into(),
                        xuid: String::new(),
                    },
                })
                .await
                .unwrap();
            let signed = inventory_slot(&mut client, window_id::INVENTORY, 1).await;
            assert_eq!(signed.network_id, bedrock_item_id("minecraft:written_book"));
            // A lectern update for a block that is no lectern is ignored.
            client
                .send(LecternUpdate {
                    page: 1,
                    total_pages: 2,
                    position: ABOVE,
                })
                .await
                .unwrap();
        })
        .await
        .unwrap();
    }
);

for_versions!(
    offhand_swap_follows_the_protocol_version,
    |server, protocol| {
        use composter_bedrock_protocol::packets::window_id;

        tokio::time::timeout(Duration::from_secs(20), async {
            let (mut a, _) = server.join(protocol, "Swap").await;
            let runtime_id = a.start_game.as_ref().unwrap().entity_runtime_id;
            assert!(server.core.console_command("give .Swap diamond 1".into()));
            inventory_slot(&mut a, window_id::INVENTORY, 0).await;

            let origin = BlockPos { x: 0, y: 0, z: 0 };
            a.send(PlayerAction {
                entity_runtime_id: runtime_id,
                action: player_action::SWAP_OFFHAND,
                block_position: origin,
                result_position: origin,
                face: 0,
            })
            .await
            .unwrap();
            if protocol == V2259 {
                // 2259 `SwapOffhand` (action 38): the diamond moves to the offhand.
                let off = a
                    .recv_until(|p| match p {
                        Packet::InventorySlot(u) if u.window_id == window_id::OFFHAND => {
                            Some(u.item.clone())
                        }
                        _ => None,
                    })
                    .await
                    .unwrap();
                assert_ne!(off, ItemInstance::AIR);
                // The input flag (65) swaps it back.
                tokio::time::sleep(Duration::from_millis(250)).await;
                a.send_input(SPAWN_EYE, 0.0, 0.0, &[input_flag::SWAP_OFFHAND])
                    .await
                    .unwrap();
                let back = inventory_slot(&mut a, window_id::INVENTORY, 0).await;
                assert_ne!(back, ItemInstance::AIR);
            } else {
                // In 2225 the same number is `InternalUpdate`: ignored.
                a.send(Text::chat(".Swap", "sync")).await.unwrap();
                until_text(&mut a, "<.Swap> sync", |p| {
                    assert!(
                        !matches!(p, Packet::InventorySlot(u) if u.window_id == window_id::OFFHAND),
                        "2225 has no offhand key"
                    );
                })
                .await;
            }
        })
        .await
        .unwrap();
    }
);

#[path = "e2e/swimming.rs"]
mod swimming;

for_versions!(
    gliding_with_an_elytra_shows_to_other_players,
    |server, protocol| {
        use composter_bedrock_protocol::packets::window_id;

        tokio::time::timeout(Duration::from_secs(20), async {
            let (mut b, b_spawn) = isolated_observer(&server, protocol, "Watch").await;
            let (mut a, _) = server.join(protocol, "Glider").await;
            let a_rt = a.start_game.as_ref().unwrap().entity_runtime_id;
            see_player(&mut b, &b_spawn, offline_uuid(".Glider")).await;
            assert!(server.core.console_command("give .Glider elytra 1".into()));
            inventory_slot(&mut a, window_id::INVENTORY, 0).await;
            // Using the elytra puts it on.
            a.send(InventoryTransaction {
                legacy_request_id: 0,
                legacy_set_item_slots: None,
                actions: Vec::new(),
                data: TransactionData::UseItem(UseItemTransactionData {
                    action_type: use_item_action::CLICK_AIR,
                    ..use_item_data(BlockPos { x: 0, y: 0, z: 0 }, 1, 0)
                }),
            })
            .await
            .unwrap();
            a.recv_until(|p| match p {
                Packet::InventorySlot(u)
                    if u.window_id == window_id::ARMOR && u.item != ItemInstance::AIR =>
                {
                    Some(())
                }
                _ => None,
            })
            .await
            .unwrap();
            // In the air, then the glide flag.
            let airborne = Vec3::new(0.5, -57.0, 0.5);
            a.send_input(airborne, 0.0, 0.0, &[]).await.unwrap();
            a.send_input(airborne, 0.0, 0.0, &[input_flag::START_GLIDING])
                .await
                .unwrap();
            b.recv_until(|p| match p {
            Packet::SetActorData(d)
                if d.entity_runtime_id == a_rt
                    && matches!(
                        d.metadata.get(entity_data::FLAGS),
                        Some(MetadataValue::Long(flags)) if flags & (1 << entity_flag::GLIDING) != 0
                    ) =>
            {
                Some(())
            }
            _ => None,
        })
        .await
        .unwrap();
        })
        .await
        .unwrap();
    }
);

/// Plugin that opens a form and a toast for every player who joins and reports the answers.
struct FormPlugin;

impl composter_core::extension::Extension for FormPlugin {
    fn on_event(
        &mut self,
        api: &mut dyn composter_core::extension::CoreApi,
        event: &mut composter_core::extension::Event,
    ) {
        match event {
            composter_core::extension::Event::PlayerJoin { player, .. } => {
                let id = api.send_form(*player, r#"{"type":"form","title":"t","content":"c","buttons":[]}"#);
                assert_eq!(id, Some(1), "first form id");
                assert!(api.send_toast(*player, "Hello", "Toast"));
            }
            composter_core::extension::Event::FormResponse {
                player,
                form_id,
                response,
            } => {
                api.send_message(*player, &format!("form {form_id} {response:?}"));
            }
            _ => {}
        }
    }
}

async fn start_with_form_plugin() -> TestServer {
    start_with_test_extension(Box::new(FormPlugin)).await
}

async fn start_with_test_extension(extension: Box<dyn composter_core::extension::Extension>) -> TestServer {
    let core = Server::builder(CoreConfig {
        max_players: 4,
        max_view_distance: VIEW,
        ..CoreConfig::default()
    })
    .generator(Arc::new(FlatGenerator))
    .extension(extension)
    .spawn();
    let frontend = BedrockFrontend::bind(
        BedrockConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            motd: "e2e test server".into(),
            advertisement_interval: Duration::from_millis(100),
            ..BedrockConfig::default()
        },
        core.clone(),
    )
    .await
    .expect("frontend starts");
    let addr = frontend.local_addr();
    TestServer {
        core,
        frontend: Some(frontend),
        addr,
    }
}

#[path = "e2e/actor_properties.rs"]
mod actor_properties;
#[path = "e2e/trading_assist.rs"]
mod trading_assist;

struct PluginGrid;

impl composter_core::extension::Extension for PluginGrid {
    fn on_event(&mut self, api: &mut dyn composter_core::extension::CoreApi, event: &mut composter_core::extension::Event) {
        use composter_core::extension::Event;
        use composter_core::session::ItemStack;
        match event {
            Event::PlayerChat { player, message, cancelled } => {
                *cancelled = true;
                match message.as_str() {
                    "grid" => {
                        let id = api.create_container(3, "収納").unwrap();
                        let stone = composter_data::items::id("minecraft:stone").unwrap();
                        assert!(api.set_container_slot(id, 2, Some(ItemStack::new(stone, 7))));
                        assert!(api.open_container(*player, id));
                    }
                    "close" => assert!(api.close_container(*player)),
                    "check" => {
                        let open = api.open_container_of(*player).is_some();
                        api.send_message(*player, if open { "grid open" } else { "grid closed" });
                    }
                    _ => {}
                }
            }
            Event::ContainerClose { player, container: Some(_) } => {
                api.send_message(*player, "grid close event");
            }
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugin_grid_keeps_legacy_screen_on_2225() {
    let server = start_with_test_extension(Box::new(PluginGrid)).await;
    let (mut a, _) = server.join(V2225, "Panels").await;
    a.send(Text::chat(".Panels", "grid")).await.unwrap();
    let id = a.recv_until(|p| match p {
        Packet::ContainerOpen(o) => Some(o.window_id),
        _ => None,
    }).await.unwrap();
    let items = a.recv_until(|p| match p {
        Packet::InventoryContent(o) if o.window_id == id as u32 => Some(o.content.clone()),
        _ => None,
    }).await.unwrap();
    assert_eq!(items.len(), 27);
    assert_eq!(items[2].count, 7);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugin_grid_virtual_session_replacement_and_close_on_2259() {
    use composter_bedrock_protocol::packets::{VirtualCloseCause, VirtualContainerClose as Close};
    let server = start_with_test_extension(Box::new(PluginGrid)).await;
    let (mut a, _) = server.join(V2259, "Panels").await;
    a.send(Text::chat(".Panels", "grid")).await.unwrap();
    let first = a.recv_until(|p| match p {
        Packet::ContainerOpen(_) => panic!("legacy block window for a virtual grid"),
        Packet::VirtualContainerOpen(o) => Some(o.clone()),
        _ => None,
    }).await.unwrap();
    assert_eq!(first.title, "収納");
    assert_eq!(first.slots.len(), 27);
    assert_eq!(first.slots[2].count, 7);
    assert!(first.slots[2].stack_network_id.is_some());
    assert_eq!(first.slots[0], ItemInstance::AIR);

    a.send(Text::chat(".Panels", "grid")).await.unwrap();
    let old = first.session_id;
    a.recv_until(|p| match p {
        Packet::VirtualContainerClose(Close::Request { session_id }) if *session_id == old => Some(()),
        _ => None,
    }).await.unwrap();
    let next = a.recv_until(|p| match p {
        Packet::VirtualContainerOpen(o) => Some(o.session_id),
        _ => None,
    }).await.unwrap();
    assert!(next > old);
    a.send(Close::Closed { session_id: old, cause: VirtualCloseCause::ServerRequested }).await.unwrap();
    a.recv_until(|p| match p {
        Packet::VirtualContainerClose(Close::Confirmed { session_id }) if *session_id == old => Some(()),
        _ => None,
    }).await.unwrap();
    // An already-confirmed close must not reach the replacement's CoreApi window.
    a.send(Close::Closed { session_id: old, cause: VirtualCloseCause::UserClosed }).await.unwrap();
    a.send(Text::chat(".Panels", "check")).await.unwrap();
    until_text(&mut a, "grid open", |_| {}).await;
    a.send(Close::Closed { session_id: next, cause: VirtualCloseCause::UserClosed }).await.unwrap();
    until_text(&mut a, "grid close event", |p| {
        assert!(!matches!(p, Packet::VirtualContainerClose(Close::Confirmed { .. })));
    }).await;
    a.recv_until(|p| match p {
        Packet::VirtualContainerClose(Close::Confirmed { session_id }) if *session_id == next => Some(()),
        _ => None,
    }).await.unwrap();
    a.send(Text::chat(".Panels", "check")).await.unwrap();
    until_text(&mut a, "grid closed", |_| {}).await;
    server.stop().await;
}

async fn forms_and_toasts(protocol: u32) {
    use composter_bedrock_protocol::packets::{ModalFormResponse, form_cancel};

    let server = start_with_form_plugin().await;
    let (mut a, spawned) = server.join(protocol, "Forms").await;
    let mut form = spawned.other.iter().find_map(|p| match p {
        Packet::ModalFormRequest(f) => Some(f.clone()),
        _ => None,
    });
    let mut toast = spawned.other.iter().find_map(|p| match p {
        Packet::ToastRequest(t) => Some(t.clone()),
        _ => None,
    });
    while form.is_none() || toast.is_none() {
        match a.recv().await.unwrap() {
            Packet::ModalFormRequest(f) => form = Some(f),
            Packet::ToastRequest(t) => toast = Some(t),
            _ => {}
        }
    }
    let (form, toast) = (form.unwrap(), toast.unwrap());
    assert_eq!(form.form_id, 1);
    assert!(form.json.contains("\"title\":\"t\""));
    assert_eq!((toast.title.as_str(), toast.content.as_str()), ("Hello", "Toast"));

    // An id the server never sent is ignored; the real one is delivered once.
    a.send(ModalFormResponse {
        form_id: 99,
        response: Some("[]".into()),
        cancel_reason: None,
    })
    .await
    .unwrap();
    a.send(ModalFormResponse {
        form_id: 1,
        response: Some("[0]".into()),
        cancel_reason: None,
    })
    .await
    .unwrap();
    a.send(ModalFormResponse {
        form_id: 1,
        response: None,
        cancel_reason: Some(form_cancel::USER_CLOSED),
    })
    .await
    .unwrap();
    until_text(&mut a, "form 1 Some(\"[0]\")", |p| {
        assert!(
            !matches!(p, Packet::Text(t) if t.message.starts_with("form 99")),
            "unknown form ids are dropped"
        );
    })
    .await;
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn forms_and_toasts_v2225() {
    forms_and_toasts(V2225).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn forms_and_toasts_v2259() {
    forms_and_toasts(V2259).await;
}

for_versions!(emotes_reach_other_players_only, |server, protocol| {
    use composter_bedrock_protocol::packets::Emote;

    let (mut a, _) = server.join(protocol, "Dancer").await;
    let (mut b, b_spawn) = server.join(protocol, "Fan").await;
    let a_rt = a.start_game.as_ref().unwrap().entity_runtime_id;
    see_player(&mut b, &b_spawn, offline_uuid(".Dancer")).await;
    let id = "4c8ae710-df2e-47cd-814d-cc7bf21a3d67";
    let emote = |rt: u64| Emote {
        entity_runtime_id: rt,
        emote_id: id.into(),
        length_ticks: 60,
        xuid: String::new(),
        platform_id: String::new(),
        flags: 0,
    };
    // An emote for somebody else's entity is dropped; the real one is relayed.
    a.send(emote(a_rt + 1000)).await.unwrap();
    a.send(emote(a_rt)).await.unwrap();
    let seen = b
        .recv_until(|p| match p {
            Packet::Emote(e) => Some(e.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(seen.entity_runtime_id, a_rt);
    assert_eq!(seen.emote_id, id);
    assert_eq!(seen.length_ticks, 60);
    a.send(Text::chat(".Dancer", "sync")).await.unwrap();
    until_text(&mut a, "<.Dancer> sync", |p| {
        assert!(!matches!(p, Packet::Emote(_)), "the emoter gets no echo");
    })
    .await;
});

// ---------------------------------------------------------------- Bedrock sync gaps

for_versions!(stopsound_and_particles_reach_bedrock_players, |server, protocol| {
    use composter_bedrock_protocol::packets::{SpawnParticleEffect, StopSound};

    tokio::time::timeout(Duration::from_secs(30), async {
        let (mut client, _) = server.join(protocol, "Quiet").await;
        assert!(server.core.console_command("stopsound @a".into()));
        let stop: StopSound = client
            .recv_until(|p| match p {
                Packet::StopSound(s) => Some(s.clone()),
                _ => None,
            })
            .await
            .unwrap();
        // Bedrock has no sound categories: no name means every sound.
        assert!(stop.stop_all, "{stop:?}");

        // `sonic_boom` has a vanilla Bedrock effect, so `/particle` reaches the client.
        assert!(
            server
                .core
                .console_command("particle sonic_boom 3 -60 0".into())
        );
        let particle: SpawnParticleEffect = client
            .recv_until(|p| match p {
                Packet::SpawnParticleEffect(s) => Some(s.clone()),
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(particle.particle_name, "minecraft:sonic_explosion");
        assert_eq!(particle.entity_unique_id, -1);
    })
    .await
    .expect("timed out");
});

for_versions!(crafter_opens_its_own_screen_and_toggles_slots, |server, protocol| {
    use composter_bedrock_protocol::packets::{ToggleCrafterSlotRequest, container_type, window_id};

    tokio::time::timeout(Duration::from_secs(30), async {
        let (mut client, _) = server.join(protocol, "Builder").await;
        assert!(server.core.console_command("give .Builder crafter 1".into()));
        inventory_slot(&mut client, window_id::INVENTORY, 0).await;
        let window = open_station_block(&mut client).await;
        assert_eq!(window.container_type, container_type::CRAFTER);

        let disabled_slots = |packet: &Packet| match packet {
            Packet::BlockActorData(actor)
                if actor.data.get_str("id") == Some("Crafter") =>
            {
                match actor.data.get("disabled_slots") {
                    Some(composter_nbt::Tag::Short(mask)) => Some(*mask),
                    _ => None,
                }
            }
            _ => None,
        };
        // Disabling slot 4 updates the block entity's mask.
        client
            .send(ToggleCrafterSlotRequest {
                x: ABOVE.x,
                y: ABOVE.y,
                z: ABOVE.z,
                slot: 4,
                disabled: true,
            })
            .await
            .unwrap();
        let mask = client.recv_until(|p| disabled_slots(p)).await.unwrap();
        assert_eq!(mask, 1 << 4);
        // And enabling it again clears the bit.
        client
            .send(ToggleCrafterSlotRequest {
                x: ABOVE.x,
                y: ABOVE.y,
                z: ABOVE.z,
                slot: 4,
                disabled: false,
            })
            .await
            .unwrap();
        let mask = client.recv_until(|p| disabled_slots(p)).await.unwrap();
        assert_eq!(mask, 0);
    })
    .await
    .expect("timed out");
});

for_versions!(cushions_are_cushion_actors, |server, protocol| {
    use composter_bedrock_protocol::packets::{entity_data, window_id};

    tokio::time::timeout(Duration::from_secs(30), async {
        let (mut client, _) = server.join(protocol, "Sitter").await;
        assert!(server.core.console_command("give .Sitter red_cushion 1".into()));
        inventory_slot(&mut client, window_id::INVENTORY, 0).await;
        place_via_input(&mut client, FLOOR, UP, 0).await;
        let cushion = client
            .recv_until(|p| match p {
                Packet::AddActor(actor) if actor.entity_type == "minecraft:cushion" => {
                    Some(actor.clone())
                }
                _ => None,
            })
            .await
            .unwrap();
        // `red` is dye 14; the behaviour pack's `minecraft:variant` is the colour.
        assert_eq!(
            cushion.metadata.get(entity_data::VARIANT),
            Some(&composter_bedrock_protocol::packets::MetadataValue::Int(14))
        );
    })
    .await
    .expect("timed out");
});

for_versions_creative!(transfer_command_sends_the_transfer_packet, |server, protocol| {
    let (mut a, _) = server.join(protocol, "Mover").await;
    assert!(server.core.console_command("op .Mover".into()));
    // The console line runs on the next tick; the command must not overtake it.
    tokio::time::sleep(Duration::from_millis(400)).await;
    a.send(CommandRequest {
        command: "/transfer example.org 25570".into(),
        ..CommandRequest::default()
    })
    .await
    .unwrap();
    let transfer = loop {
        let packet = tokio::time::timeout(Duration::from_secs(10), a.recv())
            .await
            .expect("a packet arrives")
            .unwrap();
        if let Packet::Transfer(t) = packet {
            break t;
        }
        if let Packet::Text(t) = &packet {
            assert!(!t.message.contains("ermission") && !t.message.contains("Unknown"), "{}", t.message);
        }
    };    assert_eq!(
        (transfer.address.as_str(), transfer.port, transfer.reload_world),
        ("example.org", 25570, false)
    );
});

for_versions_creative!(dialog_show_becomes_a_form_whose_answer_runs_the_action, |server, protocol| {
    use composter_bedrock_protocol::packets::ModalFormResponse;
    let (mut a, _) = server.join(protocol, "Dlg").await;
    assert!(server.core.console_command("op .Dlg".into()));
    tokio::time::sleep(Duration::from_millis(400)).await;
    a.send(CommandRequest {
        command: concat!(
            r#"/dialog show @s {type:"minecraft:multi_action",title:"Pick",actions:["#,
            r#"{label:"Say",action:{type:"minecraft:run_command",command:"say dialog-answer"}}]}"#
        )
        .into(),
        ..CommandRequest::default()
    })
    .await
    .unwrap();
    let form = a
        .recv_until(|p| match p {
            Packet::ModalFormRequest(f) => Some(f.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert!(form.form_id >= 0x4000_0000, "{}", form.form_id);
    assert!(form.json.contains("\"title\":\"Pick\"") && form.json.contains("\"text\":\"Say\""));
    a.send(ModalFormResponse {
        form_id: form.form_id,
        response: Some("0\n".into()),
        cancel_reason: None,
    })
    .await
    .unwrap();
    let said = a
        .recv_until(|p| text_of(p).filter(|t| t.contains("dialog-answer")).map(str::to_string))
        .await
        .unwrap();
    assert!(said.contains("dialog-answer"), "{said}");
    // `/dialog clear` closes the form on the client.
    a.send(CommandRequest {
        command: "/dialog clear @s".into(),
        ..CommandRequest::default()
    })
    .await
    .unwrap();
    a.recv_until(|p| matches!(p, Packet::ClientboundCloseForm(_)).then_some(()))
        .await
        .unwrap();
});

for_versions_creative!(spectate_attaches_and_releases_the_camera, |server, protocol| {
    let (mut a, _) = server.join(protocol, "Watcher").await;
    let (_b, _) = server.join(protocol, "Watched").await;
    assert!(server.core.console_command("op .Watcher".into()));
    tokio::time::sleep(Duration::from_millis(400)).await;
    for command in ["/gamemode spectator", "/spectate .Watched"] {
        a.send(CommandRequest {
            command: command.into(),
            ..CommandRequest::default()
        })
        .await
        .unwrap();
    }
    let attach = a
        .recv_until(|p| match p {
            Packet::CameraInstruction(c) if c.attach_to_entity.is_some() => Some(c.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(attach.set_preset, Some(0));
    // The camera starts at the eyes of the watched player.
    assert!(attach.position.is_some());
    a.send(CommandRequest {
        command: "/spectate".into(),
        ..CommandRequest::default()
    })
    .await
    .unwrap();
    let release = a
        .recv_until(|p| match p {
            Packet::CameraInstruction(c) if c.detach_from_entity => Some(c.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert!(release.clear);
});

// ---------------------------------------------------------------- session packets

for_versions!(join_sends_trim_data_adventure_settings_and_commands_flag, |server, protocol| {
    use composter_bedrock_protocol::packets::{SetCommandsEnabled, TrimData, UpdateAdventureSettings};

    let (_client, spawned) = server.join(protocol, "Trimmed").await;
    let trim: &TrimData = spawned
        .other
        .iter()
        .find_map(|p| match p {
            Packet::TrimData(t) => Some(t),
            _ => None,
        })
        .expect("TrimData on join");
    assert_eq!(trim.patterns.len(), 18);
    assert_eq!(trim.materials.len(), 11);
    assert!(trim.materials.iter().any(|m| m.material_id == "quartz" && m.color == "\u{a7}h"));
    let adventure: &UpdateAdventureSettings = spawned
        .other
        .iter()
        .find_map(|p| match p {
            Packet::UpdateAdventureSettings(a) => Some(a),
            _ => None,
        })
        .expect("UpdateAdventureSettings on join");
    // A survival player may change the world.
    assert!(!adventure.immutable_world && adventure.show_name_tags);
    assert!(spawned
        .other
        .iter()
        .any(|p| matches!(p, Packet::SetCommandsEnabled(SetCommandsEnabled { enabled: true }))));
});

#[path = "e2e/authoritative_items.rs"]
mod authoritative_items;

for_versions!(join_sends_dimension_data_health_and_answers_simple_event, |server, protocol| {
    use composter_bedrock_protocol::packets::{SetCommandsEnabled, SimpleEvent, simple_event};

    let (mut client, spawned) = server.join(protocol, "Simple").await;
    assert!(spawned
        .other
        .iter()
        .any(|p| matches!(p, Packet::DimensionData(d) if d.definitions.is_empty())));
    assert!(spawned.other.iter().any(|p| matches!(p, Packet::SetHealth(h) if h.health == 20)));
    client
        .send(SimpleEvent { event: simple_event::ENABLE_COMMANDS })
        .await
        .unwrap();
    let answer = client
        .recv_until(|p| match p {
            Packet::SetCommandsEnabled(c) => Some(c.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(answer, SetCommandsEnabled { enabled: true });
});

for_versions!(objective_names_reach_the_client_as_a_soft_enum, |server, protocol| {
    let (mut client, _) = server.join(protocol, "Boarder").await;
    assert!(server.core.console_command("scoreboard objectives add kills dummy".into()));
    let update = client
        .recv_until(|p| match p {
            Packet::UpdateSoftEnum(u) if u.name == "Objective" && !u.values.is_empty() => Some(u.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(update.values, vec!["kills".to_owned()]);
});

for_versions!(join_sends_the_world_clocks_and_the_server_settings_answer, |server, protocol| {
    use composter_bedrock_protocol::packets::{ServerSettingsRequest, WorldClocksPayload};

    let (mut client, spawned) = server.join(protocol, "Clocker").await;
    assert!(spawned.other.iter().any(|p| matches!(
        p,
        Packet::SyncWorldClocks(c)
            if matches!(&c.payload, WorldClocksPayload::InitializeRegistry(clocks)
                if clocks.iter().any(|k| k.name == "minecraft:overworld"))
    )));
    client.send(ServerSettingsRequest {}).await.unwrap();
    let response = client
        .recv_until(|p| match p {
            Packet::ServerSettingsResponse(r) => Some(r.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert!(response.form_data.contains("custom_form"));
});

for_versions!(commands_from_another_origin_answer_with_command_output, |server, protocol| {
    use composter_bedrock_protocol::packets::CommandOrigin;

    let (mut client, _) = server.join(protocol, "Remote").await;
    assert!(server.core.console_command("op .Remote".into()));
    tokio::time::sleep(Duration::from_millis(400)).await;
    let origin = CommandOrigin {
        origin: "automationplayer".into(),
        request_id: "r1".into(),
        ..CommandOrigin::default()
    };
    client
        .send(CommandRequest {
            command: "/time query daytime".into(),
            origin: origin.clone(),
            ..CommandRequest::default()
        })
        .await
        .unwrap();
    let output = client
        .recv_until(|p| match p {
            Packet::CommandOutput(o) => Some(o.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(output.origin, origin);
    assert_eq!(output.output_type, 3);
    assert!(!output.messages.is_empty());
});

for_versions!(score_of_a_player_binds_a_scoreboard_identity, |server, protocol| {
    use composter_bedrock_protocol::packets::scoreboard_identity_action;

    let (mut client, _) = server.join(protocol, "Scorer").await;
    let rt = client.start_game.as_ref().unwrap().entity_runtime_id as i64;
    for command in [
        "scoreboard objectives add kills dummy",
        "scoreboard objectives setdisplay sidebar kills",
        "scoreboard players set .Scorer kills 5",
    ] {
        assert!(server.core.console_command(command.into()));
    }
    let identity = client
        .recv_until(|p| match p {
            Packet::SetScoreboardIdentity(i) => Some(i.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(identity.action, scoreboard_identity_action::REGISTER);
    assert_eq!(identity.entries.len(), 1);
    assert_eq!(identity.entries[0].1, rt);
    let score = client
        .recv_until(|p| match p {
            Packet::SetScore(s) if s.entries.iter().any(|e| e.identity == Some(rt)) => Some(s.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(score.entries[0].score, 5);
});

for_versions!(game_mode_changes_update_player_game_type_and_adventure_settings, |server, protocol| {
    use composter_bedrock_protocol::packets::{UpdateAdventureSettings, UpdatePlayerGameType};

    let (mut a, _) = server.join(protocol, "Moder").await;
    let rt = a.start_game.as_ref().unwrap().entity_runtime_id as i64;
    assert!(server.core.console_command("op .Moder".into()));
    tokio::time::sleep(Duration::from_millis(400)).await;
    a.send(CommandRequest {
        command: "/gamemode adventure".into(),
        ..CommandRequest::default()
    })
    .await
    .unwrap();
    let changed: UpdatePlayerGameType = a
        .recv_until(|p| match p {
            Packet::UpdatePlayerGameType(u) => Some(u.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!((changed.game_type, changed.player_unique_id), (2, rt));
    let settings: UpdateAdventureSettings = a
        .recv_until(|p| match p {
            Packet::UpdateAdventureSettings(s) => Some(s.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert!(settings.immutable_world, "adventure players cannot change the world");
});

for_versions!(settings_commands_run_like_typed_commands, |server, protocol| {
    use composter_bedrock_protocol::packets::SettingsCommand;

    let (mut a, _) = server.join(protocol, "Settler").await;
    a.send(SettingsCommand {
        command: "/abc".into(),
        suppress_output: false,
    })
    .await
    .unwrap();
    let reply = a
        .recv_until(|p| text_of(p).map(str::to_string))
        .await
        .unwrap();
    assert!(reply.starts_with("Unknown command"), "{reply}");
    // The same permission rules as a typed command: a plain player cannot change the time.
    a.send(SettingsCommand {
        command: "/time set night".into(),
        suppress_output: true,
    })
    .await
    .unwrap();
    a.send(Text::chat(".Settler", "after")).await.unwrap();
    until_text(&mut a, "<.Settler> after", |p| {
        assert!(!matches!(p, Packet::SetTime(_)), "{p:?}");
    })
    .await;
});

#[path = "e2e/consumption.rs"]
mod consumption;

for_versions!(request_ability_follows_the_game_mode, |server, protocol| {
    use composter_bedrock_protocol::packets::{AbilityRequestValue, RequestAbility, ability, ability_index};

    let flying_after = |value: bool| RequestAbility {
        ability: ability_index::FLYING,
        value: AbilityRequestValue::Bool(value),
    };
    // A survival player cannot fly: the core refuses and later ability updates say so.
    let (mut a, _) = server.join(protocol, "Walker").await;
    a.send(flying_after(true)).await.unwrap();
    assert!(server.core.console_command("op .Walker".into()));
    let abilities = a
        .recv_until(|p| match p {
            Packet::UpdateAbilities(u) => Some(u.data.layers[0].values),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(abilities & ability::FLYING, 0);
    // A request for another ability or a float value is read and dropped.
    a.send(RequestAbility {
        ability: ability_index::FLYING,
        value: AbilityRequestValue::Float(1.0),
    })
    .await
    .unwrap();
    a.send(Text::chat(".Walker", "still here")).await.unwrap();
    until_text(&mut a, "<.Walker> still here", |_| {}).await;
});

for_versions_creative!(request_ability_starts_and_stops_flight, |server, protocol| {
    use composter_bedrock_protocol::packets::{AbilityRequestValue, RequestAbility, ability, ability_index};

    let (mut a, _) = server.join(protocol, "Flier").await;
    let request = |flying: bool| RequestAbility {
        ability: ability_index::FLYING,
        value: AbilityRequestValue::Bool(flying),
    };
    // Flight is visible in the next ability update (here caused by `op`).
    a.send(request(true)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(server.core.console_command("op .Flier".into()));
    let flying = a
        .recv_until(|p| match p {
            Packet::UpdateAbilities(u) => Some(u.data.layers[0].values),
            _ => None,
        })
        .await
        .unwrap();
    assert_ne!(flying & ability::FLYING, 0);
    a.send(request(false)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(server.core.console_command("deop .Flier".into()));
    let landed = a
        .recv_until(|p| match p {
            Packet::UpdateAbilities(u) => Some(u.data.layers[0].values),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(landed & ability::FLYING, 0);
});

#[path = "e2e/game_types.rs"]
mod game_types;

for_versions!(default_game_type_requests_change_the_default, |server, protocol| {
    use composter_bedrock_protocol::packets::{SetDefaultGameType, default_game_type};

    let (mut a, _) = server.join(protocol, "Admin").await;
    assert!(server.core.console_command("op .Admin".into()));
    tokio::time::sleep(Duration::from_millis(400)).await;
    a.send(SetDefaultGameType {
        game_type: default_game_type::CREATIVE,
    })
    .await
    .unwrap();
    // A garbage value changes nothing and does not disturb the session.
    a.send(SetDefaultGameType { game_type: 77 }).await.unwrap();
    a.send(Text::chat(".Admin", "sync")).await.unwrap();
    until_text(&mut a, "<.Admin> sync", |_| {}).await;
    let (b, _) = server.join(protocol, "Newcomer").await;
    assert_eq!(
        b.start_game.as_ref().unwrap().player_game_mode,
        game_mode::CREATIVE,
        "new players start in the new default mode"
    );
});

for_versions!(client_reports_are_read_and_ignored, |server, protocol| {
    use composter_bedrock_protocol::ProtocolVersion;
    use composter_bedrock_protocol::packets::{
        AnvilDamage, ClientCacheBlobStatus, ClientMovementPredictionSync, EmoteList, Interact,
        NetworkStackLatency, PacketViolationWarning, PlayerToggleArmorVisibilityRequest,
        RequestPermissions, ServerSettingsRequest, ServerboundCursorItemDrag,
        ServerboundDiagnostics, ServerboundLoadingScreen, ServerboundStonecutterSetRecipe,
        SetPlayerInventoryOptions, UpdateClientOptions, interact_action, loading_screen,
    };

    let (mut a, _) = server.join(protocol, "Reporter").await;
    let rt = a.start_game.as_ref().unwrap().entity_runtime_id;
    a.send(Interact {
        action: interact_action::OPEN_INVENTORY,
        target_runtime_id: rt,
    })
    .await
    .unwrap();
    a.send(Interact {
        action: interact_action::INTERACT_UPDATE,
        target_runtime_id: rt + 5,
    })
    .await
    .unwrap();
    // Leaving a vehicle while on foot is harmless.
    a.send(Interact {
        action: interact_action::STOP_RIDING,
        target_runtime_id: 0,
    })
    .await
    .unwrap();
    a.send(AnvilDamage {
        position: BlockPos { x: 0, y: -60, z: 0 },
    })
    .await
    .unwrap();
    a.send(ServerboundLoadingScreen {
        screen_type: loading_screen::START,
        screen_id: None,
    })
    .await
    .unwrap();
    a.send(ServerboundDiagnostics {
        avg_fps: 60.0,
        avg_server_sim_tick_ms: 1.0,
        avg_client_sim_tick_ms: 1.0,
        avg_begin_frame_ms: 0.1,
        avg_input_ms: 0.1,
        avg_render_ms: 5.0,
        avg_end_frame_ms: 0.1,
        avg_remainder_percent: 1.0,
        avg_unaccounted_percent: 1.0,
        tail: vec![0, 0, 0, 0, 0],
    })
    .await
    .unwrap();
    a.send(SetPlayerInventoryOptions {
        left_tab: 6,
        right_tab: 2,
        filtering: false,
        inventory_layout: 2,
        crafting_layout: 2,
    })
    .await
    .unwrap();
    a.send(UpdateClientOptions {
        graphics_mode: Some(1),
        filter_profanity: Some(false),
    })
    .await
    .unwrap();
    a.send(ClientMovementPredictionSync {
        flags: vec![0, 0],
        bounding_box: [0.6, 1.8, 0.6],
        movement_attributes: [0.1; 9],
        actor_unique_id: rt as i64,
        flying: false,
    })
    .await
    .unwrap();
    a.send(EmoteList {
        entity_runtime_id: rt,
        emote_ids: vec![uuid::Uuid::from_bytes([3; 16])],
    })
    .await
    .unwrap();
    a.send(ClientCacheBlobStatus {
        missing: vec![1],
        found: vec![2],
    })
    .await
    .unwrap();
    a.send(NetworkStackLatency {
        timestamp: 99,
        from_server: false,
    })
    .await
    .unwrap();
    a.send(ServerSettingsRequest).await.unwrap();
    a.send(ServerboundCursorItemDrag { state: 0 }).await.unwrap();
    a.send(ServerboundStonecutterSetRecipe {
        container_id: 3,
        recipe_index: 0,
    })
    .await
    .unwrap();
    a.send(RequestPermissions {
        target_unique_id: rt as i64,
        permission_level: 2,
        custom_flags: 0,
    })
    .await
    .unwrap();
    a.send(PacketViolationWarning {
        violation_type: 0,
        severity: 0,
        packet_id: 61,
        context: "test".into(),
    })
    .await
    .unwrap();
    if a.version().at_least(ProtocolVersion::V2259) {
        a.send(PlayerToggleArmorVisibilityRequest { hide_armor: true })
            .await
            .unwrap();
    }
    a.send(Text::chat(".Reporter", "alive")).await.unwrap();
    until_text(&mut a, "<.Reporter> alive", |p| {
        assert!(!matches!(p, Packet::Disconnect(_)), "{p:?}");
    })
    .await;
});

for_versions!(pet_variant_metadata_tracks_summon_and_live_changes, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(10), async {
        let (mut client, _) = server.join(protocol, "Keeper").await;
        for (species, first, initial, next, expected) in [
            ("cat", "all_black", 9, "jellie", 10),
            ("wolf", "pale", 0, "ashen", 1),
        ] {
            assert!(server.core.console_command(format!(
                "summon minecraft:{species} 2 -60 1 {{NoAI:1b,variant:\"minecraft:{first}\"}}"
            )));
            let actor = client.recv_until(|p| match p {
                Packet::AddActor(a) if a.entity_type == format!("minecraft:{species}") => Some(a.clone()),
                _ => None,
            }).await.unwrap();
            assert_eq!(actor.metadata.get(entity_data::VARIANT), Some(&MetadataValue::Int(initial)));
            assert!(server.core.console_command(format!(
                "data merge entity @e[type=minecraft:{species},limit=1] {{variant:\"minecraft:{next}\"}}"
            )));
            client.recv_until(|p| match p {
                Packet::SetActorData(a) if a.entity_runtime_id == actor.entity_runtime_id
                    && a.metadata.get(entity_data::VARIANT) == Some(&MetadataValue::Int(expected)) => Some(()),
                _ => None,
            }).await.unwrap();
        }
    }).await.expect("live pet appearance");
});

#[path = "e2e/oars.rs"]
mod oars;

#[path = "e2e/pack_animals.rs"]
mod pack_animals;

for_versions_creative!(mount_equipment_survives_reopening_the_ridden_inventory, |server, protocol| {
    use composter_bedrock_protocol::packets::{ContainerClose, Interact, container_type, interact_action};
    use composter_nbt::Tag;
    tokio::time::timeout(Duration::from_secs(12), async {
        let (mut player, spawn) = server.join(protocol, "Rider").await;
        let rider = player.start_game.as_ref().unwrap().entity_runtime_id;
        assert!(server.core.console_command("summon minecraft:horse 1 -60 1 {Tame:1b,NoAI:1b}".into()));
        player.recv_until(|p| matches!(p, Packet::AddActor(a) if a.entity_type == "minecraft:horse").then_some(())).await.unwrap();
        assert!(server.core.console_command("ride @p mount @e[type=minecraft:horse,limit=1]".into()));
        player.recv_until(|p| matches!(p, Packet::SetActorLink(_)).then_some(())).await.unwrap();
        assert!(server.core.console_command("say ready".into()));
        player.recv_until(|p| text_of(p).filter(|line| line.contains("ready")).map(|_| ())).await.unwrap();
        let saddle = creative_id(&spawn, "minecraft:saddle");
        let stone = creative_id(&spawn, "minecraft:stone");
        send_requests(&mut player, vec![pick(-1, stone, 1, container_id::HOTBAR, 0)]).await;
        let stone_id = slot_info(&response_to(&mut player, -1).await, container_id::HOTBAR, 0).stack_network_id;
        send_requests(&mut player, vec![pick(-3, saddle, 1, container_id::HOTBAR, 1)]).await;
        let saddle_id = slot_info(&response_to(&mut player, -3).await, container_id::HOTBAR, 1).stack_network_id;
        let equip_from = |request_id, slot, id| ItemStackRequestEntry {
            request_id,
            actions: vec![StackAction::Place {
                count: 1,
                source: stack_slot(container_id::HOTBAR, slot, id),
                destination: stack_slot(container_id::HORSE_EQUIP, 0, 0),
            }],
            ..ItemStackRequestEntry::default()
        };
        for reopen in [false, true] {
            player.send(Interact {
                action: interact_action::OPEN_INVENTORY, target_runtime_id: rider,
            }).await.unwrap();
            let opened = player.recv_until(|p| match p {
                Packet::ContainerOpen(o) if o.container_type == container_type::HORSE => Some(o.clone()),
                _ => None,
            }).await.unwrap();
            let equip = player.recv_until(|p| match p {
                Packet::UpdateEquip(e) => Some(e.clone()), _ => None,
            }).await.unwrap();
            assert_eq!(equip.window_id, opened.window_id);
            assert_eq!(equip.entity_unique_id, opened.entity_unique_id);
            assert_eq!(equip.size, 2);
            let Some(Tag::List(list)) = equip.data.get("slots") else { panic!("missing equipment slots") };
            assert_eq!(list.len(), 2);
            let item = list[0].as_compound().unwrap().get("item").unwrap().as_compound().unwrap();
            assert_eq!(item.get_str("Name"), Some("minecraft:saddle"));
            let content = player.recv_until(|p| match p {
                Packet::InventoryContent(c) if c.container.container_id == container_id::HORSE_EQUIP =>
                    Some(c.content.clone()),
                _ => None,
            }).await.unwrap();
            assert_eq!(content.len(), 2);
            if reopen {
                assert_eq!(content[0].count, 1);
                assert_eq!(content[0].network_id, data::java_item_to_bedrock_item("minecraft:saddle").unwrap().network_id);
                break;
            }
            assert_eq!(content[0].count, 0);
            send_requests(&mut player, vec![equip_from(-5, 0, stone_id)]).await;
            assert_ne!(response_to(&mut player, -5).await.status, stack_status::OK);
            send_requests(&mut player, vec![equip_from(-7, 1, saddle_id)]).await;
            assert_eq!(response_to(&mut player, -7).await.status, stack_status::OK);
            player.send(ContainerClose {
                window_id: opened.window_id, container_type: opened.container_type, server_side: false,
            }).await.unwrap();
            player.recv_until(|p| matches!(p, Packet::ContainerClose(_)).then_some(())).await.unwrap();
        }
    }).await.expect("ridden mount inventory");
});

#[path = "e2e/structure_actors.rs"]
mod structure_actors;

for_versions_creative!(structure_editor_saves_and_places_a_rotated_template, |server, protocol| {
    use composter_bedrock_protocol::packets::{StructureBlockUpdate, StructureSettings, StructureTemplateDataRequest};
    tokio::time::timeout(Duration::from_secs(15), async {
        let (mut player, _) = server.join(protocol, "Builder").await;
        assert!(server.core.console_command("setblock 3 -60 0 structure_block".into()));
        assert_ne!(block_at(&mut player, ABOVE).await, 0);
        assert!(server.core.console_command("setblock 2 -60 0 stone".into()));
        let source = BlockPos { x: 2, ..ABOVE };
        let stone = item_state("minecraft:stone");
        assert_eq!(block_at(&mut player, source).await, stone);
        let edit = StructureBlockUpdate {
            position: ABOVE, name: "test:row".into(), filtered_name: None, metadata: "marker".into(),
            include_players: false, show_bounds: true, mode: 1,
            settings: StructureSettings {
                palette: "default".into(),
                ignore_entities: true, ignore_blocks: false, allow_non_ticking: false,
                size: BlockPos { x: 2, y: 1, z: 1 },
                offset: BlockPos { x: -2, y: 0, z: 0 }, editor: -2, rotation: 0, mirror: 0,
                animation: 0, animation_duration: 0., integrity: 1., seed: 17,
                pivot: Vec3::new(0., 0., 0.),
            },
            redstone_save_mode: 0, trigger: true,
            waterlogged: false, keep_structure_void: false,
        };
        let request = |operation| StructureTemplateDataRequest {
            position: ABOVE, name: edit.name.clone(), settings: edit.settings.clone(), operation,
        };
        player.send(request(1)).await.unwrap();
        let denied = player.recv_until(|p| match p {
            Packet::StructureTemplateDataResponse(r) => Some(r.clone()),
            _ => None,
        }).await.unwrap();
        assert_eq!(denied.response_type, 1);
        assert!(denied.template.is_none());
        // Creative alone is insufficient. A spoofed editor ID does not grant OP.
        player.send(edit.clone()).await.unwrap();
        player.send(CommandRequest {
            command: "/hud @s hide health".into(), ..CommandRequest::default()
        }).await.unwrap();
        until_text(&mut player, "You do not have permission to use this command", |p| {
            assert!(!text_of(p).is_some_and(|line| line.contains("Structure saved")));
        }).await;
        assert!(server.core.console_command("op .Builder".into()));
        assert!(server.core.console_command("say ready".into()));
        player.recv_until(|p| text_of(p).filter(|line| line.contains("ready")).map(|_| ())).await.unwrap();

        let mut unsupported = edit.clone();
        unsupported.settings.size.x = 49;
        player.send(unsupported).await.unwrap();
        until_text(&mut player, "Unsupported structure editor settings", |_| {}).await;
        let mut load = edit.clone();
        load.mode = 2;
        // Neither denied save should have populated the shared template store.
        player.send(load.clone()).await.unwrap();
        until_text(&mut player, "Structure 'test:row' is not available", |_| {}).await;

        player.send(edit.clone()).await.unwrap();
        until_text(&mut player, "Structure saved as 'test:row'", |_| {}).await;
        let saved = player.recv_until(|p| match p {
            Packet::BlockActorData(a) if a.position == ABOVE && a.data.get_i32("data") == Some(1)
                && a.data.get_str("structureName") == Some("test:row") => Some(a.data.clone()),
            _ => None,
        }).await.unwrap();
        assert_eq!(saved.get_i32("xStructureOffset"), Some(-2));
        assert_eq!(saved.get_str("dataField"), Some("marker"));
        // The dimensions-only query and both export modes read the same
        // structure. The exported layers must reference real Bedrock states.
        for operation in [3u8, 1, 2] {
            use composter_nbt::Tag;
            player.send(request(operation)).await.unwrap();
            let reply = player.recv_until(|p| match p {
                Packet::StructureTemplateDataResponse(r) => Some(r.clone()),
                _ => None,
            }).await.unwrap();
            assert_eq!(reply.response_type, if operation == 3 { 2 } else { 1 });
            assert_eq!(reply.name, "test:row");
            let root = reply.template.expect("structure template");
            assert_eq!(root.get("size"), Some(&Tag::List(vec![2.into(), 1.into(), 1.into()])));
            if operation == 3 { continue; }
            let body = root.get("structure").unwrap().as_compound().unwrap();
            let Some(Tag::List(layers)) = body.get("block_indices") else { panic!("layers") };
            assert_eq!(root.get_i32("format_version"), Some(1));
            let Tag::List(primary) = &layers[0] else { panic!("primary") };
            assert_eq!(primary.len(), 2);
            assert_eq!(layers[1], Tag::List(vec![Tag::Int(-1); 2]));
            let palette = body.get("palette").unwrap().as_compound().unwrap()
                .get("default").unwrap().as_compound().unwrap();
            let Some(Tag::List(entries)) = palette.get("block_palette") else { panic!("palette") };
            for (index, expected) in primary.iter().zip(["minecraft:air", "minecraft:stone"]) {
                let Tag::Int(index) = *index else { panic!("literal index") };
                assert_eq!(entries[index as usize].as_compound().unwrap().get_str("name"), Some(expected));
            }
        }
        // The original row is [air, stone]. A half-turn puts stone at the
        // minimum corner of the Bedrock box, not one block outside it.
        load.settings.offset = BlockPos { x: -2, y: 0, z: 2 };
        load.settings.rotation = 2;
        player.send(load).await.unwrap();
        assert_eq!(block_at(&mut player, BlockPos { x: 1, y: -60, z: 2 }).await, stone);
    }).await.expect("structure editor exchange");
});

for_versions_creative!(jukebox_records_announce_their_sound_handle, |server, protocol| {
    use composter_bedrock_protocol::packets::{PlaySound, RecordStarted};

    let (mut a, spawned) = server.join(protocol, "DJ").await;
    let jukebox = creative_id(&spawned, "minecraft:jukebox");
    let disc = creative_id(&spawned, "minecraft:music_disc_13");
    send_requests(
        &mut a,
        vec![
            pick(-1, jukebox, 1, container_id::HOTBAR, 0),
            pick(-3, disc, 1, container_id::HOTBAR, 1),
        ],
    )
    .await;
    assert_eq!(response_to(&mut a, -1).await.status, stack_status::OK);
    assert_eq!(response_to(&mut a, -3).await.status, stack_status::OK);
    place_via_transaction(&mut a, FLOOR, UP, 0).await;
    assert_ne!(block_at(&mut a, ABOVE).await, 0);
    // The disc goes into the jukebox with a use on the block.
    select_slot(&mut a, 1).await;
    place_via_transaction(&mut a, ABOVE, UP, 1).await;
    let sound: PlaySound = a
        .recv_until(|p| match p {
            Packet::PlaySound(s) if s.sound_name == "record.13" => Some(s.clone()),
            _ => None,
        })
        .await
        .unwrap();
    let started: RecordStarted = a
        .recv_until(|p| match p {
            Packet::RecordStarted(r) => Some(r.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(started.position, ABOVE);
    assert_eq!(Some(started.handle), sound.handle);
});

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn restored_ticking_area_reports_wait_and_completion_before_join() {
    use composter_bedrock_protocol::packets::{PackResponse, ResourcePackClientResponse};
    use composter_world::{Chunk, ChunkPos, ChunkStorage, StorageError};

    struct Delayed(std::sync::mpsc::Receiver<()>);
    const TICKET: ChunkPos = ChunkPos { x: 61, z: -7 };
    impl ChunkStorage for Delayed {
        fn forced_chunks(&mut self) -> Result<Vec<ChunkPos>, StorageError> {
            Ok(vec![TICKET])
        }
        fn load(&mut self, pos: ChunkPos) -> Result<Option<Chunk>, StorageError> {
            if pos == TICKET {
                self.0.recv_timeout(Duration::from_secs(15)).expect("ticket released");
            }
            Ok(None)
        }
        fn save(&mut self, _: &Chunk) -> Result<(), StorageError> { Ok(()) }
        fn flush(&mut self) -> Result<(), StorageError> { Ok(()) }
    }

    for protocol in [V2225, V2259] {
        let (release, gate) = std::sync::mpsc::channel();
        let core = Server::spawn_with_storage(
            CoreConfig { max_view_distance: VIEW, ..CoreConfig::default() },
            Arc::new(FlatGenerator), Box::new(Delayed(gate)),
        );
        let frontend = BedrockFrontend::bind(
            BedrockConfig { bind: "127.0.0.1:0".parse().unwrap(), ..BedrockConfig::default() },
            core.clone(),
        ).await.unwrap();
        let mut c = pack_client(frontend.local_addr(), protocol).await;
        c.recv_until(|p| matches!(p, Packet::ResourcePacksInfo(_)).then_some(())).await.unwrap();
        c.send(ResourcePackClientResponse {
            response: PackResponse::AllPacksDownloaded, packs_to_download: vec![],
        }).await.unwrap();
        c.recv_until(|p| matches!(p, Packet::ResourcePackStack(_)).then_some(())).await.unwrap();
        c.send(ResourcePackClientResponse {
            response: PackResponse::Completed, packs_to_download: vec![],
        }).await.unwrap();
        let state = |p: &Packet| match p {
            Packet::TickingAreasLoadStatus(s) => Some(Some(s.waiting_for_preload)),
            Packet::StartGame(_) => Some(None),
            _ => None,
        };
        assert_eq!(c.recv_until(state).await.unwrap(), Some(true));
        assert_eq!(core.player_count(), 0);
        release.send(()).unwrap();
        assert_eq!(c.recv_until(state).await.unwrap(), Some(false));
        assert_eq!(c.recv_until(state).await.unwrap(), None);
        assert!(!core.ticking_areas_preloading().await);
        drop(c);
        frontend.shutdown().await;
        core.shutdown();
        tokio::task::spawn_blocking(move || core.wait()).await.unwrap();
    }
}

async fn pack_client(addr: SocketAddr, protocol: u32) -> BedrockClient {
    let version = composter_bedrock_protocol::ProtocolVersion::from_number(protocol).unwrap();
    let rak = BedrockClient::connect_rak(addr).await.unwrap();
    let mut c = BedrockClient::from_rak(rak, version, Duration::from_secs(10));
    let login = ClientConfig::new(protocol, "Packs");
    c.negotiate(&login).await.unwrap();
    c.start_login(&login, addr).await.unwrap();
    c
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pack_negotiation_transfers_exact_bytes_then_accepts_the_stack() {
    use composter_bedrock::BedrockResourcePack;
    use composter_bedrock_protocol::packets::{
        PackResponse, ResourcePackChunkRequest, ResourcePackClientResponse,
    };
    use sha2::{Digest, Sha256};
    let data: Vec<_> = (0..300_017).map(|i| (i % 251) as u8).collect();
    let id = uuid::Uuid::from_u128(42);
    let cached = uuid::Uuid::from_u128(43);
    let key = format!("{id}_1.0.2");
    for protocol in [V2225, V2259] {
        let server = TestServer::start_with(|cfg| {
            cfg.require_resource_packs = true;
            cfg.resource_packs = vec![
                BedrockResourcePack::new(cached, [1, 2, 0], vec![1; 50]).unwrap(),
                BedrockResourcePack::new(id, [1, 0, 2], data.clone()).unwrap(),
            ];
        }).await;
        let mut c = pack_client(server.addr, protocol).await;
        let offer = c.recv_until(|p| match p {
            Packet::ResourcePacksInfo(p) => Some(p.clone()),
            _ => None,
        }).await.unwrap();
        assert!(offer.texture_pack_required);
        assert_eq!(offer.texture_packs.len(), 2);
        assert_eq!(offer.texture_packs[1].uuid, id);
        assert_eq!(offer.texture_packs[1].size, data.len() as u64);
        c.send(ResourcePackClientResponse {
            response: PackResponse::SendPacks,
            packs_to_download: vec![key.clone()],
        }).await.unwrap();
        let Packet::ResourcePackDataInfo(info) = c.recv().await.unwrap() else { panic!("expected pack info") };
        assert_eq!(info.uuid, key);
        assert_eq!(info.pack_type, 6);
        assert_eq!(info.sha256, Sha256::digest(&data).to_vec());
        assert_eq!(info.size, data.len() as u64);
        assert_eq!(info.chunk_count, 3);
        let mut received = Vec::new();
        for i in 0..info.chunk_count {
            let uuid = if i == 0 { id.to_string() } else { key.clone() };
            c.send(ResourcePackChunkRequest { uuid: uuid.clone(), chunk_index: i as i32 }).await.unwrap();
            let Packet::ResourcePackChunkData(chunk) = c.recv().await.unwrap() else { panic!("expected chunk") };
            assert_eq!(chunk.uuid, uuid);
            assert_eq!(chunk.chunk_index, i);
            assert_eq!(chunk.data_offset, received.len() as u64);
            assert_eq!(chunk.data_offset, u64::from(i * info.chunk_size));
            received.extend(chunk.data);
        }
        assert_eq!(received, data);
        c.send(ResourcePackClientResponse {
            response: PackResponse::AllPacksDownloaded, packs_to_download: vec![],
        }).await.unwrap();
        let Packet::ResourcePackStack(stack) = c.recv().await.unwrap() else { panic!("expected stack") };
        assert!(stack.texture_pack_required);
        assert_eq!(stack.texture_packs.len(), 2);
        assert_eq!(stack.texture_packs[0].uuid, cached.to_string());
        assert_eq!(stack.texture_packs[1].uuid, id.to_string());
        assert_eq!(stack.texture_packs[1].version, "1.0.2");
        c.send(ResourcePackClientResponse {
            response: PackResponse::Completed, packs_to_download: vec![],
        }).await.unwrap();
        c.recv_until(|p| matches!(p, Packet::StartGame(_)).then_some(())).await.unwrap();
        drop(c);
        server.stop().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pack_negotiation_rejects_early_completion_unknown_packs_and_wrong_index() {
    use composter_bedrock::BedrockResourcePack;
    use composter_bedrock_protocol::packets::{
        PackResponse, ResourcePackChunkRequest, ResourcePackClientResponse,
    };
    let id = uuid::Uuid::from_u128(19);
    for (i, response) in [
        PackResponse::Completed, PackResponse::Refused,
        PackResponse::SendPacks, PackResponse::SendPacks, PackResponse::Refused,
    ].into_iter().enumerate() {
        let server = TestServer::start_with(|cfg| {
            cfg.require_resource_packs = i != 4;
            cfg.resource_packs = vec![BedrockResourcePack::new(id, [1, 0, 0], vec![3; 12]).unwrap()];
        }).await;
        let mut c = pack_client(server.addr, V2259).await;
        c.recv_until(|p| matches!(p, Packet::ResourcePacksInfo(_)).then_some(())).await.unwrap();
        c.send(ResourcePackClientResponse {
            response,
            packs_to_download: match i {
                2 => vec![format!("{id}_2.0.0")],
                3 => vec![id.to_string()],
                _ => vec![],
            },
        }).await.unwrap();
        if i == 3 {
            assert!(matches!(c.recv().await.unwrap(), Packet::ResourcePackDataInfo(_)));
            c.send(ResourcePackChunkRequest { uuid: id.to_string(), chunk_index: -1 }).await.unwrap();
        }
        if i == 4 {
            let Packet::ResourcePackStack(stack) = c.recv().await.unwrap() else { panic!("expected stack") };
            assert!(stack.texture_packs.is_empty());
            assert!(!stack.texture_pack_required);
        } else {
            c.wait_closed().await.unwrap();
        }
        drop(c);
        server.stop().await;
    }
}

#[path = "e2e/volumes.rs"]
mod volumes;
