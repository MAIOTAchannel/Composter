use super::*;

fn definition(dimension: i32) -> composter_bedrock::BedrockVolume {
    // Unnamed network NBT root containing a byte component.
    composter_bedrock::BedrockVolume::from_network_nbt(
        "example:fog".into(),
        format!("test_{dimension}"),
        dimension,
        [-16, -64, -16],
        [16, 64, 16],
        "1.26.60".into(),
        &[10, 0, 1, 1, b'x', 7, 0],
    )
    .unwrap()
}

fn adds(spawn: &Spawned) -> Vec<u32> {
    spawn
        .other
        .iter()
        .filter_map(|p| match p {
            Packet::AddVolumeEntity(v) => {
                assert_eq!(v.json_identifier, "example:fog");
                assert_eq!(v.instance_name, "test_0");
                assert_eq!(v.dimension, 0);
                assert_eq!(v.min_bounds.x, -16);
                assert_eq!(v.max_bounds.z, 16);
                assert_eq!(v.components.get("x"), Some(&composter_nbt::Tag::Byte(7)));
                Some(v.entity_runtime_id)
            }
            Packet::Unknown { id: 166 | 167, .. } => panic!("removed volume ID on 2259"),
            Packet::RemoveVolumeEntity(_) => panic!("volume retired during spawn"),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn volume_subscriptions_follow_visible_chunks_and_dimension() {
    for protocol in [V2225, V2259] {
        let server =
            TestServer::start_with(|cfg| cfg.volumes = vec![definition(0), definition(1)]).await;
        let (mut client, spawn) = server.join(protocol, "Viewer").await;
        let ids = adds(&spawn);
        assert_eq!(ids.len(), usize::from(protocol == V2225));
        let (other, second) = server.join(protocol, "Second").await;
        assert_eq!(adds(&second), ids);
        assert!(server.core.console_command("kick .Second".into()));
        tokio::time::timeout(Duration::from_secs(8), async {
            while server.core.player_count() != 1 {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("second player left");
        drop(other);
        let (rejoined, third) = server.join(protocol, "Second").await;
        assert_eq!(adds(&third), ids);
        drop(rejoined);

        // A jump of 32 chunks completely replaces the 7x7 window. On return the
        // nine intersecting columns must still cause just one addition.
        for (x, away) in [(512, true), (0, false)] {
            assert!(server.core.console_command(format!("tp .Viewer {x} -60 0")));
            let mut chunks = HashSet::new();
            let mut changes = Vec::new();
            tokio::time::timeout(Duration::from_secs(15), async {
                while chunks.len() < CHUNKS {
                    match client.recv().await.unwrap() {
                        Packet::Unknown { id: 166 | 167, .. } => {
                            panic!("removed volume ID on 2259")
                        }
                        Packet::AddVolumeEntity(v) => {
                            assert!(!away);
                            changes.push(v.entity_runtime_id);
                        }
                        Packet::RemoveVolumeEntity(v) => {
                            assert!(away);
                            assert_eq!(v.dimension, 0);
                            changes.push(v.entity_runtime_id);
                        }
                        Packet::LevelChunk(c)
                            if (c.position.x - x / 16).abs() <= i32::from(VIEW) =>
                        {
                            chunks.insert((c.position.x, c.position.z));
                        }
                        _ => {}
                    }
                }
            })
            .await
            .expect("replacement chunks");
            assert_eq!(changes, ids);
        }
        assert!(
            server
                .core
                .console_command("execute in the_nether run tp .Viewer 12 40 12".into())
        );
        let mut removed = Vec::new();
        client
            .recv_until(|p| match p {
                Packet::RemoveVolumeEntity(v) => {
                    removed.push(v.entity_runtime_id);
                    None
                }
                Packet::AddVolumeEntity(_) => panic!("added before dimension acknowledgement"),
                Packet::ChangeDimension(c) => {
                    assert_eq!(c.dimension, 1);
                    Some(())
                }
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(removed, ids);
        let zero = BlockPos { x: 0, y: 0, z: 0 };
        client
            .send(PlayerAction {
                entity_runtime_id: client.start_game.as_ref().unwrap().entity_runtime_id,
                action: player_action::DIMENSION_CHANGE_DONE,
                block_position: zero,
                result_position: zero,
                face: 0,
            })
            .await
            .unwrap();
        let mut nether = Vec::new();
        let mut columns = 0;
        client
            .recv_until(|p| {
                match p {
                    Packet::AddVolumeEntity(v) => {
                        assert!(columns > 0);
                        assert_eq!(v.dimension, 1);
                        assert_eq!(v.instance_name, "test_1");
                        assert!(!ids.contains(&v.entity_runtime_id));
                        nether.push(v.entity_runtime_id);
                    }
                    Packet::Unknown { id: 166 | 167, .. } => panic!("removed volume ID on 2259"),
                    Packet::RemoveVolumeEntity(_) => panic!("unexpected remove in nether"),
                    Packet::LevelChunk(c) if c.dimension == 1 => columns += 1,
                    _ => {}
                }
                (columns == CHUNKS).then_some(())
            })
            .await
            .unwrap();
        assert_eq!(nether.len(), ids.len());
        drop(client);
        server.stop().await;
    }
}
