use super::*;
use composter_bedrock_protocol::packets::{ReleaseItemData, use_item_method, window_id};

fn use_or_stop(hand: u8, stop: Option<(i32, i32)>) -> InventoryTransaction {
    InventoryTransaction {
        legacy_request_id: 0,
        legacy_set_item_slots: None,
        actions: Vec::new(),
        data: match stop {
            None => TransactionData::UseItem(UseItemTransactionData {
                action_type: use_item_action::CLICK_AIR,
                hand,
                ..use_item_data(FLOOR, UP, 0)
            }),
            Some((action_type, slot)) => TransactionData::ReleaseItem(ReleaseItemData {
                action_type,
                hand,
                hotbar_slot: slot,
                held_item: ItemInstance::AIR,
                head_position: SPAWN_EYE,
            }),
        },
    }
}

async fn finished(
    client: &mut BedrockClient,
    window: u32,
    replacement: ItemInstance,
    consumed: &str,
    method: i32,
) {
    let mut slot = false;
    let mut done = false;
    loop {
        match client.recv().await.unwrap() {
            Packet::InventorySlot(s) if s.window_id == window && s.slot == 0 => {
                assert_eq!(s.item.network_id, replacement.network_id);
                assert_eq!(s.item.count, replacement.count);
                slot = true;
            }
            Packet::ActorEvent(e) if e.event_type == actor_event::USE_ITEM => {
                assert!(slot && !done, "event after the final slot, once only");
                done = true;
            }
            Packet::CompletedUsingItem(u) => {
                assert!(slot && done);
                assert_eq!(u.used_item_id, bedrock_item_id(consumed));
                assert_eq!(u.use_method, method);
                break;
            }
            _ => {}
        }
    }
}

async fn consume(server: &TestServer, protocol: u32) {
    let (mut client, _) = server.join(protocol, "Diner").await;
    assert!(
        server
            .core
            .console_command("give .Diner golden_apple".into())
    );
    let apple = inventory_slot(&mut client, 0, 0).await;
    assert_eq!(apple.network_id, bedrock_item_id("minecraft:golden_apple"));
    client.send(use_or_stop(0, None)).await.unwrap();
    // Wrong hand, stale slot and a charge-complete tag cannot cancel a meal.
    for packet in [
        use_or_stop(1, Some((0, 0))),
        use_or_stop(0, Some((0, 1))),
        use_or_stop(0, Some((1, 0))),
    ] {
        client.send(packet).await.unwrap();
    }
    finished(
        &mut client,
        0,
        ItemInstance::AIR,
        "minecraft:golden_apple",
        use_item_method::EAT,
    )
    .await;
    assert!(server.core.console_command("give .Diner stone".into()));
    let other = inventory_slot(&mut client, 0, 0).await;
    assert_eq!(other.network_id, bedrock_item_id("minecraft:stone"));
    assert!(
        server
            .core
            .console_command("item replace entity .Diner weapon.offhand with milk_bucket".into())
    );
    let milk = inventory_slot(&mut client, window_id::OFFHAND, 0).await;
    assert_eq!(milk.network_id, bedrock_item_id("minecraft:milk_bucket"));
    client.send(use_or_stop(1, None)).await.unwrap();
    let mut bucket = ItemInstance::AIR;
    bucket.network_id = bedrock_item_id("minecraft:bucket");
    bucket.count = 1;
    finished(
        &mut client,
        window_id::OFFHAND,
        bucket,
        "minecraft:milk_bucket",
        use_item_method::CONSUME,
    )
    .await;
    client.send(Text::chat(".Diner", "done")).await.unwrap();
    until_text(&mut client, "<.Diner> done", |p| {
        assert!(!matches!(p, Packet::CompletedUsingItem(_)));
        assert!(!matches!(p, Packet::InventorySlot(s) if s.window_id == 0 && s.slot == 0));
    })
    .await;
}

for_versions!(
    completed_use_names_the_consumed_item_not_its_remainder,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(16), consume(&server, protocol))
            .await
            .expect("eating and drinking");
    }
);

async fn observe_use(observer: &mut BedrockClient, id: u64, using: bool) {
    observer
        .recv_until(|p| {
            let Packet::SetActorData(update) = p else {
                return None;
            };
            if update.entity_runtime_id != id {
                return None;
            }
            let MetadataValue::Long(bits) = update.metadata.get(entity_data::FLAGS)? else {
                return None;
            };
            ((bits & (1 << entity_flag::USING_ITEM) != 0) == using).then_some(())
        })
        .await
        .unwrap();
}

for_versions!(
    meal_and_spyglass_are_visible_until_release,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(18), async {
            let (mut client, _) = server.join(protocol, "Picnic").await;
            let id = client.start_game.as_ref().unwrap().entity_runtime_id;
            let (mut observer, spawned) = server.join(protocol, "Nearby").await;
            see_player(&mut observer, &spawned, offline_uuid(".Picnic")).await;
            assert!(server.core.console_command("give .Picnic spyglass".into()));
            let scope = inventory_slot(&mut client, 0, 0).await;
            assert_eq!(scope.network_id, bedrock_item_id("minecraft:spyglass"));
            assert!(server.core.console_command(
                "item replace entity .Picnic weapon.offhand with milk_bucket".into()
            ));
            let milk = inventory_slot(&mut client, window_id::OFFHAND, 0).await;
            assert_eq!(milk.network_id, bedrock_item_id("minecraft:milk_bucket"));

            // Release the off-hand drink while it is still active, then use the
            // spyglass in the other hand. Neither action consumes the drink.
            client.send(use_or_stop(1, None)).await.unwrap();
            observe_use(&mut observer, id, true).await;
            client.send(use_or_stop(1, Some((0, 0)))).await.unwrap();
            observe_use(&mut observer, id, false).await;
            client.send(use_or_stop(0, None)).await.unwrap();
            observe_use(&mut observer, id, true).await;
            client.send(use_or_stop(0, Some((0, 0)))).await.unwrap();
            observe_use(&mut observer, id, false).await;
            // Finish the same bucket and check there was just one consumption.
            client.send(use_or_stop(1, None)).await.unwrap();
            observe_use(&mut observer, id, true).await;
            let mut bucket = ItemInstance::AIR;
            bucket.network_id = bedrock_item_id("minecraft:bucket");
            bucket.count = 1;
            finished(
                &mut client,
                window_id::OFFHAND,
                bucket,
                "minecraft:milk_bucket",
                use_item_method::CONSUME,
            )
            .await;
            observe_use(&mut observer, id, false).await;
            client.send(Text::chat(".Picnic", "done")).await.unwrap();
            until_text(&mut client, "<.Picnic> done", |p| {
                assert!(!matches!(p, Packet::CompletedUsingItem(_)));
            })
            .await;
        })
        .await
        .expect("observer use transitions");
    }
);
