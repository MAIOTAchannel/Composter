//! Two distinct trading partners must not see another player's merchant UI.
use super::*;
use composter_bedrock_protocol::packets::ContainerClose;

async fn trade(client: &mut BedrockClient, merchant_id: u64) {
    let player_id = client.start_game.as_ref().unwrap().entity_unique_id;
    assert_ne!(player_id, merchant_id as i64);
    client
        .send(InventoryTransaction {
            legacy_request_id: 0,
            legacy_set_item_slots: None,
            actions: Vec::new(),
            data: TransactionData::UseItemOnEntity(UseItemOnEntityData {
                target_runtime_id: merchant_id,
                action_type: 0,
                hotbar_slot: 0,
                hand: 0,
                held_item: ItemInstance::AIR,
                position: SPAWN_EYE,
                clicked_position: Vec3::new(0.0, 0.8, 0.0),
            }),
        })
        .await
        .unwrap();
    let trade = client
        .recv_until(|p| match p {
            Packet::UpdateTrade(t) => Some(t.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(trade.villager_unique_id, merchant_id as i64);
    assert_eq!(trade.entity_unique_id, player_id, "Last Trading Player");
    assert_eq!(trade.display_name, "Librarian");
    assert_eq!(trade.trade_tier, 1);
    assert!(
        matches!(trade.offers.get("Recipes"), Some(composter_nbt::Tag::List(offers)) if offers.len()==1)
    );
    client
        .send(ContainerClose {
            window_id: trade.window_id,
            container_type: trade.window_type,
            server_side: false,
        })
        .await
        .unwrap();
    client
        .recv_until(|p| match p {
            Packet::ContainerClose(c) if c.window_id == trade.window_id => Some(()),
            _ => None,
        })
        .await
        .unwrap();
}

async fn exercise(server: &TestServer, protocol: u32) {
    let (mut first, _) = server.join(protocol, "First").await;
    let (mut second, _) = server.join(protocol, "Second").await;
    let line = r#"summon minecraft:villager 2 -60 1 {NoAI:1b,VillagerData:{profession:"minecraft:librarian",level:2,type:"minecraft:plains"},Offers:{Recipes:[{buy:{id:"minecraft:emerald",count:1},sell:{id:"minecraft:bread",count:6},maxUses:12,xp:1,priceMultiplier:0.05f}]}}"#;
    assert!(
        server
            .core
            .rcon_command(line.into())
            .unwrap()
            .contains("Summoned")
    );
    let actor = |p: &Packet| match p {
        Packet::AddActor(a) if a.entity_type == "minecraft:villager_v2" => {
            Some(a.entity_runtime_id)
        }
        _ => None,
    };
    let id = first.recv_until(actor).await.unwrap();
    assert_eq!(second.recv_until(actor).await.unwrap(), id);
    let private = |p: &Packet| assert!(!matches!(p, Packet::UpdateTrade(_)));
    trade(&mut first, id).await;
    first.send(Text::chat(".First", "closed")).await.unwrap();
    until_text(&mut second, "<.First> closed", private).await;
    trade(&mut second, id).await;
    second.send(Text::chat(".Second", "closed")).await.unwrap();
    until_text(&mut first, "<.Second> closed", private).await;
}

for_versions!(merchant_identifies_current_customer, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(12), exercise(&server, protocol))
        .await
        .unwrap();
});
