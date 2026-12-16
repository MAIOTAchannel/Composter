use super::*;

fn swim_flags(p: &Packet, id: u64, sprint: bool, swim: bool) -> Option<()> {
    let Packet::SetActorData(d) = p else {
        return None;
    };
    if d.entity_runtime_id != id {
        return None;
    }
    let MetadataValue::Long(bits) = d.metadata.get(entity_data::FLAGS)? else {
        return None;
    };
    ((bits & (1 << entity_flag::SWIMMING) != 0) == swim
        && (bits & (1 << entity_flag::SPRINTING) != 0) == sprint)
        .then_some(())
}

for_versions!(
    swim_pose_tracks_water_and_late_observers,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(24), async {
            let (mut a, _) = server.join(protocol, "Minnow").await;
            let runtime_id = a.start_game.as_ref().unwrap().entity_runtime_id;
            let (mut b, spawned) = server.join(protocol, "Riverbank").await;
            see_player(&mut b, &spawned, offline_uuid(".Minnow")).await;
            // A swim hint on land cannot grant the pose.
            a.send_input(
                SPAWN_EYE,
                0.0,
                0.0,
                &[input_flag::START_SPRINTING, input_flag::START_SWIMMING],
            )
            .await
            .unwrap();
            b.recv_until(|p| swim_flags(p, runtime_id, true, false))
                .await
                .unwrap();

            // Water at the feet is not sufficient. Submersion starts a server-side swim
            // without another input and the next air metadata must preserve the pose.
            assert!(server.core.console_command("setblock 0 -60 0 water".into()));
            assert!(server.core.console_command("setblock 0 -59 0 water".into()));
            b.recv_until(|p| swim_flags(p, runtime_id, true, true))
                .await
                .unwrap();
            a.recv_until(|p| {
                let Packet::SetActorData(d) = p else {
                    return None;
                };
                d.metadata.get(entity_data::AIR_SUPPLY)?;
                swim_flags(p, runtime_id, true, true)
            })
            .await
            .unwrap();

            let (mut c, spawned) = server.join(protocol, "Visitor").await;
            see_player(&mut c, &spawned, offline_uuid(".Minnow")).await;
            if !spawned
                .other
                .iter()
                .any(|p| swim_flags(p, runtime_id, true, true).is_some())
            {
                c.recv_until(|p| swim_flags(p, runtime_id, true, true))
                    .await
                    .unwrap();
            }
            a.send_input(SPAWN_EYE, 0.0, 0.0, &[input_flag::STOP_SPRINTING])
                .await
                .unwrap();
            for client in [&mut b, &mut c, &mut a] {
                client
                    .recv_until(|p| swim_flags(p, runtime_id, false, false))
                    .await
                    .unwrap();
            }
        })
        .await
        .expect("swim transition, air or late observer");
    }
);

fn swim_air(p: &Packet, id: u64, active: bool) -> Option<i16> {
    swim_flags(p, id, active, active)?;
    let Packet::SetActorData(d) = p else {
        return None;
    };
    let MetadataValue::Short(ticks) = d.metadata.get(entity_data::AIR_SUPPLY)? else {
        return None;
    };
    Some(*ticks)
}

for_versions!(shallow_swim_air_follows_the_eyes, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(20), async {
        let (mut a, _) = server.join(protocol, "Diver").await;
        let id = a.start_game.as_ref().unwrap().entity_runtime_id;
        let upper = BlockPos { x: 0, y: -59, z: 0 };
        a.send_input(SPAWN_EYE, 0.0, 0.0, &[input_flag::START_SPRINTING])
            .await
            .unwrap();
        // A stop/start sprint input is predicted by the actor. Its echo need not
        // be sent until an authoritative change to the swim pose.
        assert!(server.core.console_command("setblock 0 -60 0 water".into()));
        assert!(server.core.console_command("setblock 0 -59 0 water".into()));
        assert_eq!(
            block_at(&mut a, upper).await,
            bedrock_state(composter_data::blocks::default_state("minecraft:water").unwrap())
        );
        a.recv_until(|p| swim_air(p, id, true)).await.unwrap();
        assert!(server.core.console_command("setblock 0 -59 0 air".into()));
        assert_eq!(
            block_at(&mut a, upper).await,
            bedrock_state(composter_data::blocks::default_state("minecraft:air").unwrap())
        );
        // While swimming, a single layer still covers the eyes.
        let mut ticks = a.recv_until(|p| swim_air(p, id, true)).await.unwrap();
        for _ in 0..10 {
            let next = a.recv_until(|p| swim_air(p, id, true)).await.unwrap();
            assert_eq!(next, ticks - 1);
            ticks = next;
        }
        a.send_input(SPAWN_EYE, 0.0, 0.0, &[input_flag::STOP_SPRINTING])
            .await
            .unwrap();
        let recovering = a.recv_until(|p| swim_air(p, id, false)).await.unwrap();
        assert_eq!(
            a.recv_until(|p| swim_air(p, id, false)).await.unwrap(),
            recovering + 4
        );
        a.recv_until(|p| swim_air(p, id, false).filter(|&air| air == 300))
            .await
            .unwrap();
    })
    .await
    .expect("shallow swimming and air recovery");
});
