//! A real lingering potion thrown over loopback. Check the cloud independently
//! of the projectile and of the effect applied to an entity standing inside.
use super::*;

for_versions!(lingering_cloud_metadata, |server, protocol| {
    use composter_bedrock_protocol::packets::window_id;
    let (mut client, _) = server.join(protocol, "CloudTest").await;
    assert!(server.core.console_command(
        r#"give .CloudTest minecraft:lingering_potion[potion_contents={potion:"minecraft:poison"}]"#.into()
    ));
    let bottle = tokio::time::timeout(
        Duration::from_secs(5), inventory_slot(&mut client, window_id::INVENTORY, 0),
    ).await.expect("lingering potion in the hotbar");
    assert_eq!(bottle.count, 1);
    let mut use_item = use_item_data(FLOOR, UP, 0);
    use_item.action_type = use_item_action::CLICK_AIR;
    client.send(InventoryTransaction {
        legacy_request_id: 0,
        legacy_set_item_slots: None,
        actions: Vec::new(),
        data: TransactionData::UseItem(use_item),
    }).await.unwrap();
    let actor = tokio::time::timeout(Duration::from_secs(7), client.recv_until(|packet| match packet {
        Packet::AddActor(actor) if actor.entity_type == "minecraft:area_effect_cloud" => Some(actor.clone()),
        _ => None,
    })).await.expect("lingering potion must spawn a visible cloud").unwrap();
    assert_eq!(actor.metadata.get(61), Some(&MetadataValue::Float(3.0)));
    assert_eq!(actor.metadata.get(62), Some(&MetadataValue::Int(1)));
    assert_eq!(actor.metadata.get(63), Some(&MetadataValue::Int(32)));
    assert_eq!(actor.metadata.get(8), Some(&MetadataValue::Int((0xff00_0000_u32 | 8_889_187) as i32)));
    let active = tokio::time::timeout(Duration::from_secs(4), client.recv_until(|packet| match packet {
        Packet::SetActorData(update) if update.entity_runtime_id == actor.entity_runtime_id
            && update.metadata.get(62) == Some(&MetadataValue::Int(0)) => Some(update.metadata.clone()),
        _ => None,
    })).await.expect("waiting cloud should become active").unwrap();
    let Some(MetadataValue::Float(radius)) = active.get(61) else { panic!("no active radius") };
    assert!(*radius < 3.0 && *radius > 0.5);
    let next = tokio::time::timeout(Duration::from_secs(4), client.recv_until(|packet| match packet {
        Packet::SetActorData(update) if update.entity_runtime_id == actor.entity_runtime_id => {
            match update.metadata.get(61) {
                Some(MetadataValue::Float(next)) if next < radius => Some(*next),
                _ => None,
            }
        }
        _ => None,
    })).await.expect("observed radius should continue shrinking").unwrap();
    assert!(next > 0.0);
});
