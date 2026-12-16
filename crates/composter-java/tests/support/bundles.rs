//! Ordinary player menu clicks against an independent 26.3 InventoryMenu capture.
use super::*;

#[tokio::test]
#[ignore = "requires a separately supplied local reference fixture"]
async fn selected_bundle_entry_and_carried_clicks_match_inventory_menu() {
    let server = TestServer::start_world(GameMode::Creative, None, |_| {}).await;
    let (mut client, _) = Client::enter(server.addr, "Bundler").await;
    for (slot, name, count) in [(36, "bundle", 1), (37, "stone", 60), (38, "ender_pearl", 3)] {
        let id = composter_data::items::id(&format!("minecraft:{name}")).unwrap() as i32;
        client.creative_pick(slot, id, count).await;
        client
            .wait_for(|event| match event {
                Ev::Slot(n, Some(s))
                    if *n == i32::from(slot - 36) && s.item == id && s.count == count =>
                {
                    Some(())
                }
                Ev::Disconnect(reason) => panic!("setup: {reason}"),
                _ => None,
            })
            .await;
    }

    // Emitted by docs/parity/network/BundleClickProbe.java. These are the
    // exact Optional ItemStack bytes of player menu slots 36-39 and cursor,
    // not a string or loosely parsed count comparison.
    let fixture = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/bundle-click.tsv")).expect("supply the local reference fixture");
    let mut expected = fixture.lines();
    let mut state_id = 1;
    for (index, (slot, button)) in [
        (37, 0),
        (36, 0),
        (38, 0),
        (36, 0),
        (38, 0),
        (36, 2),
        (36, 1),
        (37, 0),
        (37, 0),
        (36, 0),
        (36, 2),
        (36, 2),
        (36, 1),
        (37, 0),
        (36, 0),
        (39, 1),
        (39, 0),
        (36, 0),
        (36, 3),
        (36, 1),
    ]
    .into_iter()
    .enumerate()
    {
        if button >= 2 {
            client
                .send(&play_in::BundleItemSelected {
                    slot_id: i32::from(slot),
                    selected_item_index: if button == 2 { 1 } else { 99 },
                })
                .await;
            continue;
        }
        client
            .send(&play_in::ContainerClick {
                container_id: 0,
                state_id,
                slot_num: slot,
                button_num: button,
                mode: play::container_input::PICKUP,
                changed_slots: vec![],
                carried_item: None,
            })
            .await;
        let content = client
            .wait_for(|event| match event {
                Ev::ContainerContent(c) if c.container_id == 0 => Some(c.clone()),
                Ev::Disconnect(reason) => panic!("click {index}: {reason}"),
                _ => None,
            })
            .await;
        state_id = content.state_id;
        let mut bytes = Vec::new();
        for item in content.items[36..40].iter().chain([&content.carried_item]) {
            play::ItemStack::encode_optional(item.as_ref(), &mut bytes).unwrap();
        }
        let hex: String = bytes.iter().map(|x| format!("{x:02x}")).collect();
        assert_eq!(
            expected.next().unwrap(),
            format!("{index}\t{hex}"),
            "click {index}"
        );
    }
    assert!(expected.next().is_none());
    server.stop().await;
}
