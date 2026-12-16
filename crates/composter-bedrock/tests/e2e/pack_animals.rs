use super::*;
use composter_bedrock_protocol::packets::{
    ContainerClose, EntityMetadata, Interact, container_type, interact_action,
};

fn equipped(metadata: &EntityMetadata, flag: u32) -> bool {
    matches!(metadata.get(entity_data::FLAGS), Some(MetadataValue::Long(v)) if v & (1 << flag) != 0)
}

async fn exercise(server: &TestServer, protocol: u32, species: &str) {
    let (mut player, _) = server.join(protocol, "Carrier").await;
    let rider = player.start_game.as_ref().unwrap().entity_runtime_id;
    let name = format!("minecraft:{species}");
    assert!(
        server
            .core
            .console_command(format!("summon {name} 1 -60 1 {{Tame:1b,NoAI:1b}}"))
    );
    let mount = player
        .recv_until(|p| match p {
            Packet::AddActor(actor) if actor.entity_type == name => Some(actor.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert!(equipped(&mount.metadata, entity_flag::TAMED));
    assert!(!equipped(&mount.metadata, entity_flag::CHESTED));
    let columns = if species == "llama" {
        let Some(MetadataValue::Int(strength)) = mount.metadata.get(entity_data::STRENGTH) else {
            panic!("missing llama strength")
        };
        assert!((1..=5).contains(strength));
        assert_eq!(
            mount.metadata.get(entity_data::STRENGTH_MAX),
            Some(&MetadataValue::Int(5))
        );
        *strength as u8
    } else {
        assert!(mount.metadata.get(entity_data::STRENGTH).is_none());
        5
    };

    // Attach a real chest via the normal interact request and wait for both
    // its consumption and the changed actor metadata in either order.
    assert!(server.core.console_command("give .Carrier chest".into()));
    let chest = inventory_slot(&mut player, 0, 0).await;
    assert_eq!(chest.network_id, bedrock_item_id("minecraft:chest"));
    player
        .send(InventoryTransaction {
            legacy_request_id: 0,
            legacy_set_item_slots: None,
            actions: Vec::new(),
            data: TransactionData::UseItemOnEntity(UseItemOnEntityData {
                target_runtime_id: mount.entity_runtime_id,
                action_type: 0,
                hotbar_slot: 0,
                hand: 0,
                held_item: chest,
                position: SPAWN_EYE,
                clicked_position: Vec3::new(0.0, 0.8, 0.0),
            }),
        })
        .await
        .unwrap();
    let (mut spent, mut attached) = (false, false);
    player
        .recv_until(|p| {
            match p {
                Packet::InventorySlot(s)
                    if s.window_id == 0 && s.slot == 0 && s.item == ItemInstance::AIR =>
                {
                    spent = true
                }
                Packet::SetActorData(update)
                    if update.entity_runtime_id == mount.entity_runtime_id
                        && equipped(&update.metadata, entity_flag::CHESTED) =>
                {
                    assert!(equipped(&update.metadata, entity_flag::TAMED));
                    assert_eq!(
                        update.metadata.get(entity_data::STRENGTH),
                        mount.metadata.get(entity_data::STRENGTH)
                    );
                    attached = true;
                }
                _ => {}
            }
            (spent && attached).then_some(())
        })
        .await
        .unwrap();

    assert!(server.core.console_command("give .Carrier stone 4".into()));
    let stones = inventory_slot(&mut player, 0, 0).await;
    assert_eq!(
        (stones.network_id, stones.count),
        (bedrock_item_id("minecraft:stone"), 4)
    );
    assert!(
        server
            .core
            .console_command(format!("ride .Carrier mount @e[type={name},limit=1]"))
    );
    player
        .recv_until(|p| matches!(p, Packet::SetActorLink(_)).then_some(()))
        .await
        .unwrap();
    let last = columns * 3 - 1;
    for reopened in [false, true] {
        player
            .send(Interact {
                action: interact_action::OPEN_INVENTORY,
                target_runtime_id: rider,
            })
            .await
            .unwrap();
        let open = player
            .recv_until(|p| match p {
                Packet::ContainerOpen(o) if o.container_type == container_type::HORSE => {
                    Some(o.clone())
                }
                _ => None,
            })
            .await
            .unwrap();
        let equip = player
            .recv_until(|p| match p {
                Packet::UpdateEquip(e) => Some(e.clone()),
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(equip.entity_unique_id, mount.entity_unique_id);
        assert_eq!(equip.window_id, open.window_id);
        assert_eq!(equip.size, i32::from(last) + 2); // one active equipment slot
        let cargo = player
            .recv_until(|p| match p {
                Packet::InventoryContent(c)
                    if c.window_id == u32::from(open.window_id)
                        && c.container.container_id == container_id::LEVEL_ENTITY =>
                {
                    Some(c.content.clone())
                }
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(cargo.len(), usize::from(last) + 1);
        if reopened {
            let saved = &cargo[usize::from(last)];
            assert_eq!((saved.network_id, saved.count), (stones.network_id, 3));
            assert!(cargo[..usize::from(last)].iter().all(|s| s.count == 0));
            send_requests(
                &mut player,
                vec![place_request(
                    -5,
                    3,
                    (
                        container_id::LEVEL_ENTITY,
                        last,
                        saved.stack_network_id.unwrap(),
                    ),
                    (container_id::HOTBAR, 1),
                )],
            )
            .await;
            let back = response_to(&mut player, -5).await;
            assert_eq!(back.status, stack_status::OK);
            assert_eq!(slot_info(&back, container_id::HOTBAR, 1).count, 3);
            assert_eq!(slot_info(&back, container_id::LEVEL_ENTITY, last).count, 0);
            return;
        }
        assert!(cargo.iter().all(|s| s.count == 0));
        let place = |req, slot| {
            place_request(
                req,
                3,
                (container_id::HOTBAR, 0, stones.stack_network_id.unwrap()),
                (container_id::LEVEL_ENTITY, slot),
            )
        };
        send_requests(&mut player, vec![place(-1, last + 1)]).await;
        assert_eq!(
            response_to(&mut player, -1).await.status,
            stack_status::ERROR
        );
        send_requests(&mut player, vec![place(-3, last)]).await;
        let receipt = response_to(&mut player, -3).await;
        assert_eq!(receipt.status, stack_status::OK);
        assert_eq!(slot_info(&receipt, container_id::HOTBAR, 0).count, 1);
        assert_eq!(
            slot_info(&receipt, container_id::LEVEL_ENTITY, last).count,
            3
        );
        player
            .send(ContainerClose {
                window_id: open.window_id,
                container_type: open.container_type,
                server_side: false,
            })
            .await
            .unwrap();
        player
            .recv_until(|p| matches!(p, Packet::ContainerClose(_)).then_some(()))
            .await
            .unwrap();
    }
}

for_versions!(donkey_chest, |server, protocol| {
    tokio::time::timeout(
        Duration::from_secs(24),
        exercise(&server, protocol, "donkey"),
    )
    .await
    .unwrap();
});
for_versions!(mule_chest, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(24), exercise(&server, protocol, "mule"))
        .await
        .unwrap();
});
for_versions!(llama_chest, |server, protocol| {
    tokio::time::timeout(
        Duration::from_secs(24),
        exercise(&server, protocol, "llama"),
    )
    .await
    .unwrap();
});
