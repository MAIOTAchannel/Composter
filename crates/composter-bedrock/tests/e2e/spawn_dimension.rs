//! Loopback RakNet/UDP: StartGame, SetSpawnPosition and the respawn transition.
use super::*;

fn compass(packet: &Packet) -> Option<()> {
    let Packet::SetSpawnPosition(s) = packet else {
        return None;
    };
    assert_eq!((s.kind, s.dimension), (1, 1));
    assert_eq!(s.position, BlockPos { x: 8, y: 32, z: -4 });
    assert_eq!(s.spawn, s.position);
    Some(())
}

fn nether_eye(pos: Vec3) {
    assert_eq!((pos.x, pos.z), (8.5, -3.5));
    assert!((pos.y - 33.62).abs() < 0.001);
}

async fn die_and_request_respawn(server: &TestServer, c: &mut BedrockClient, name: &str) {
    let id = c.start_game.as_ref().unwrap().entity_runtime_id;
    assert!(server.core.console_command(format!("kill .{name}")));
    c.recv_until(|p| matches!(p, Packet::DeathInfo(_)).then_some(()))
        .await
        .unwrap();
    // Death notification, not yet the server response to our request.
    c.recv_until(|p| matches!(p, Packet::Respawn(_)).then_some(()))
        .await
        .unwrap();
    c.send(PlayerAction {
        entity_runtime_id: id,
        action: player_action::RESPAWN,
        block_position: BlockPos { x: 0, y: 0, z: 0 },
        result_position: BlockPos { x: 0, y: 0, z: 0 },
        face: 0,
    })
    .await
    .unwrap();
}

for_versions!(
    configured_spawn_dimension_on_join_travel_and_death,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(30), async {
            let (mut witness, _) = server.join(protocol, "Witness").await;
            let id = witness.start_game.as_ref().unwrap().entity_runtime_id;
            assert!(server.core.console_command(
                "execute in minecraft:the_nether run setworldspawn 8 32 -4 90 -20".into(),
            ));
            witness.recv_until(compass).await.unwrap();
            let (mut guest, joined) = server.join(protocol, "Fresh").await;
            let start = guest.start_game.as_ref().unwrap();
            assert_eq!(start.dimension, 1);
            nether_eye(start.player_position);
            assert_eq!((start.yaw, start.pitch), (90.0, -20.0));
            assert_eq!(start.world_spawn, BlockPos { x: 8, y: 32, z: -4 });
            assert!(joined.other.iter().find_map(compass).is_some());
            assert!(joined.chunks.iter().all(|c| c.dimension == 1));
            die_and_request_respawn(&server, &mut guest, "Fresh").await;
            guest
                .recv_until(|p| match p {
                    Packet::ChangeDimension(_) => {
                        panic!("same-level death must not request a dimension ACK")
                    }
                    Packet::Respawn(r) => {
                        nether_eye(r.position);
                        Some(())
                    }
                    _ => None,
                })
                .await
                .unwrap();
            guest.recv_until(compass).await.unwrap();

            assert!(
                server
                    .core
                    .console_command("execute in overworld run tp .Fresh 1 -60 1".into())
            );
            guest
                .recv_until(|p| match p {
                    Packet::ChangeDimension(c) => {
                        assert_eq!(c.dimension, 0);
                        assert!(!c.respawn);
                        Some(())
                    }
                    _ => None,
                })
                .await
                .unwrap();
            guest.recv_until(compass).await.unwrap();

            die_and_request_respawn(&server, &mut witness, "Witness").await;
            witness
                .recv_until(|p| match p {
                    Packet::ChangeDimension(c) => {
                        assert_eq!(c.dimension, 1);
                        assert!(c.respawn);
                        nether_eye(c.position);
                        Some(())
                    }
                    _ => None,
                })
                .await
                .unwrap();
            witness
                .recv_until(|p| match p {
                    Packet::Respawn(r) => {
                        nether_eye(r.position);
                        assert_eq!(r.entity_runtime_id, id);
                        Some(())
                    }
                    _ => None,
                })
                .await
                .unwrap();
            witness.recv_until(compass).await.unwrap();
            witness
                .send(PlayerAction {
                    entity_runtime_id: id,
                    action: player_action::DIMENSION_CHANGE_DONE,
                    block_position: BlockPos { x: 0, y: 0, z: 0 },
                    result_position: BlockPos { x: 0, y: 0, z: 0 },
                    face: 0,
                })
                .await
                .unwrap();
            witness
                .recv_until(|p| match p {
                    Packet::LevelChunk(c) if c.dimension == 1 => Some(()),
                    _ => None,
                })
                .await
                .unwrap();
        })
        .await
        .expect("Bedrock spawn dimension scenario");
    }
);
