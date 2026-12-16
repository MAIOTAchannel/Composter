//! Loopback TCP: the login level and the compass target are independent.
use super::*;

fn assert_compass(s: &play_out::SetDefaultSpawnPosition) {
    assert_eq!(s.dimension.as_str(), "minecraft:the_nether");
    assert_eq!((s.pos.x, s.pos.y, s.pos.z), (8, 32, -4));
    assert_eq!((s.yaw, s.pitch), (90.0, -20.0));
}

async fn compass(c: &mut Client) {
    c.wait_for(|e| match e {
        Ev::Spawn(s) => {
            assert_compass(s);
            Some(())
        }
        _ => None,
    })
    .await;
}

async fn die_and_respawn(server: &TestServer, c: &mut Client, name: &str) {
    assert!(server.core.console_command(format!("kill {name}")));
    c.wait_for(|e| matches!(e, Ev::Kill(_)).then_some(())).await;
    c.send(&play_in::ClientCommand {
        action: play::client_command::PERFORM_RESPAWN,
    })
    .await;
    c.wait_for(|e| match e {
        Ev::Respawn(r) => {
            assert_eq!(r.spawn.dimension.as_str(), "minecraft:the_nether");
            assert_eq!(r.data_to_keep, 0);
            Some(())
        }
        _ => None,
    })
    .await;
    let teleport = c
        .wait_for(|e| match e {
            Ev::Position(p) => {
                assert_eq!((p.x, p.y, p.z), (8.5, 32.0, -3.5));
                assert_eq!((p.yaw, p.pitch), (90.0, -20.0));
                Some(play_in::AcceptTeleportation {
                    teleport_id: p.teleport_id,
                    x: p.x,
                    y: p.y,
                    z: p.z,
                    yaw: p.yaw,
                    pitch: p.pitch,
                })
            }
            _ => None,
        })
        .await;
    c.send(&teleport).await;
    c.send(&play_in::PlayerLoaded).await;
    compass(c).await;
}

#[tokio::test]
async fn configured_spawn_dimension_on_join_travel_and_death() {
    timeout(Duration::from_secs(30), async {
        let server = TestServer::start().await;
        let (mut witness, _) = Client::enter(server.addr, "Witness").await;
        assert!(server.core.console_command(
            "execute in minecraft:the_nether run setworldspawn 8 32 -4 90 -20".into(),
        ));
        compass(&mut witness).await;
        let mut guest = Client::join(server.addr, "Fresh").await;
        let events = guest.read_chunks(CHUNKS).await;
        let login = events
            .iter()
            .find_map(|e| match e {
                Ev::Login(l) => Some(l),
                _ => None,
            })
            .unwrap();
        assert_eq!(login.spawn.dimension.as_str(), "minecraft:the_nether");
        let pos = events
            .iter()
            .find_map(|e| match e {
                Ev::Position(p) => Some(p),
                _ => None,
            })
            .unwrap();
        assert_eq!((pos.x, pos.y, pos.z), (8.5, 32.0, -3.5));
        assert_eq!((pos.yaw, pos.pitch), (90.0, -20.0));
        assert_compass(
            events
                .iter()
                .find_map(|e| match e {
                    Ev::Spawn(s) => Some(s),
                    _ => None,
                })
                .unwrap(),
        );
        guest
            .send(&play_in::AcceptTeleportation {
                teleport_id: pos.teleport_id,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                yaw: pos.yaw,
                pitch: pos.pitch,
            })
            .await;
        guest.send(&play_in::PlayerLoaded).await;
        die_and_respawn(&server, &mut guest, "Fresh").await;
        assert!(
            server
                .core
                .console_command("execute in overworld run tp Fresh 1 -60 1".into())
        );
        guest
            .wait_for(|e| match e {
                Ev::Respawn(r) => {
                    assert_eq!(r.spawn.dimension.as_str(), "minecraft:overworld");
                    Some(())
                }
                _ => None,
            })
            .await;
        compass(&mut guest).await;

        die_and_respawn(&server, &mut witness, "Witness").await;
        server.stop().await;
    })
    .await
    .expect("Java spawn dimension scenario");
}
