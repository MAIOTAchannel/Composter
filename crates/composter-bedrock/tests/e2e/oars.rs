use super::*;

async fn steer(server: &TestServer, protocol: u32) {
    let (mut pilot, _) = server.join(protocol, "Pilot").await;
    let (mut observer, _) = server.join(protocol, "Observer").await;
    assert!(
        server
            .core
            .console_command("summon minecraft:oak_boat 1 -60 1".into())
    );
    let (id, original) = pilot
        .recv_until(|p| match p {
            Packet::AddActor(a) if a.entity_type == "minecraft:boat" => {
                Some((a.entity_runtime_id, a.position))
            }
            _ => None,
        })
        .await
        .unwrap();
    pilot
        .send(InventoryTransaction {
            legacy_request_id: 0,
            legacy_set_item_slots: None,
            actions: Vec::new(),
            data: TransactionData::UseItemOnEntity(UseItemOnEntityData {
                target_runtime_id: id,
                action_type: 0,
                hotbar_slot: 0,
                hand: 0,
                held_item: ItemInstance::AIR,
                position: SPAWN_EYE,
                clicked_position: Vec3::new(0., 0.3, 0.),
            }),
        })
        .await
        .unwrap();
    pilot
        .recv_until(|p| {
            matches!(p, Packet::SetActorLink(link) if link.ridden_entity_unique_id == id as i64)
                .then_some(())
        })
        .await
        .unwrap();
    // No direction key: only the two strokes propel the boat.
    pilot
        .send_input(
            SPAWN_EYE,
            0.,
            0.,
            &[input_flag::PADDLING_LEFT, input_flag::PADDLING_RIGHT],
        )
        .await
        .unwrap();
    let forward = observer
        .recv_until(|p| {
            move_actor(p, id)
                .filter(|m| m.position.z > original.z + 0.05)
                .cloned()
        })
        .await
        .unwrap();
    assert_eq!(forward.yaw, 0.);
    // The single left oar turns the hull to the right.
    pilot
        .send_input(SPAWN_EYE, 0., 0., &[input_flag::PADDLING_LEFT])
        .await
        .unwrap();
    observer
        .recv_until(|p| {
            move_actor(p, id)
                .filter(|m| m.yaw > 0. && m.yaw < 90.)
                .cloned()
        })
        .await
        .unwrap();
    // A diagonal touch input is a single flag, not a pair of cardinal keys.
    pilot
        .send_input(SPAWN_EYE, 0., 0., &[input_flag::UP_LEFT])
        .await
        .unwrap();
    observer
        .recv_until(|p| {
            move_actor(p, id)
                .filter(|m| m.yaw > 270. || m.yaw < 0.)
                .cloned()
        })
        .await
        .unwrap();
    pilot.send_input(SPAWN_EYE, 0., 0., &[]).await.unwrap();
}

for_versions!(
    touch_boat_strokes_and_diagonal_keys_steer_the_mount,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(12), steer(&server, protocol))
            .await
            .expect("boat controls");
    }
);
