use super::*;

for_versions!(
    walk_correction_uses_the_rejected_input_tick,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(15), async {
            let (mut client, _) = server.join(protocol, "Walker").await;
            assert_eq!(client.start_game.as_ref().unwrap().rewind_history_size, 40);
            let wall = BlockPos { x: 1, y: -60, z: 0 };
            assert!(server.core.console_command("setblock 1 -60 0 stone".into()));
            assert_eq!(
                block_at(&mut client, wall).await,
                item_state("minecraft:stone")
            );

            let step = |x, tick| PlayerAuthInput {
                tick,
                position: Vec3::new(x, SPAWN_EYE.y, SPAWN_EYE.z),
                pitch: 17.0,
                yaw: 22.0,
                ..Default::default()
            };
            // A normal small step into the wall. An idle frame follows on the
            // same connection before we read the correction.
            let pair = client
                .encode_batch(vec![step(1.0, 920).into(), step(1.0, 921).into()])
                .unwrap();
            client.send_raw(pair).unwrap();
            let fix = client
                .recv_until(|p| match p {
                    Packet::CorrectPlayerMovePrediction(c) => Some(c.clone()),
                    Packet::MovePlayer(_) => panic!("unexpected collision teleport"),
                    _ => None,
                })
                .await
                .unwrap();
            assert_eq!(fix.tick, 920);
            assert_eq!(fix.position, SPAWN_EYE);
            assert_eq!(fix.prediction_type, 0);
            assert_eq!(fix.delta, Vec3::default());
            assert_eq!((fix.rotation.x, fix.rotation.y), (17.0, 22.0));
            assert_eq!(fix.vehicle_angular_velocity, None);

            // No teleport handshake: the subsequent legal step is immediately
            // accepted. An older packet must not steal the next correction.
            client.send(step(0.25, 922)).await.unwrap();
            client.send(step(1.0, 920)).await.unwrap();
            client.send(step(1.0, 923)).await.unwrap();
            let fix = client
                .recv_until(|p| match p {
                    Packet::CorrectPlayerMovePrediction(c) => Some(c.clone()),
                    Packet::MovePlayer(_) => panic!("unexpected second teleport"),
                    _ => None,
                })
                .await
                .unwrap();
            assert_eq!(fix.tick, 923);
            assert_eq!(fix.position, Vec3::new(0.25, SPAWN_EYE.y, SPAWN_EYE.z));
            // Explicit server moves keep the normal hard teleport path.
            assert!(server.core.console_command("tp .Walker 0.5 -60 2.5".into()));
            client
                .recv_until(|p| match p {
                    Packet::MovePlayer(m) if m.mode == move_mode::TELEPORT => Some(()),
                    Packet::CorrectPlayerMovePrediction(_) => panic!("spurious rewind"),
                    _ => None,
                })
                .await
                .unwrap();
        })
        .await
        .expect("walk correction timed out");
    }
);
