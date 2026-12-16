use super::*;
use composter_bedrock_protocol::packets::{ContainerClose, window_id};

fn id_of(item: &ItemInstance) -> u32 {
    item.extra
        .data()
        .unwrap()
        .nbt
        .unwrap()
        .get_i32("bundle_id")
        .unwrap() as u32
}

async fn give_bundle(
    client: &mut BedrockClient,
    server: &TestServer,
    name: &str,
    slot: u32,
) -> ItemInstance {
    assert!(server.core.console_command(format!("give .Holder {name}")));
    let mut published = None;
    loop {
        match client.recv().await.unwrap() {
            Packet::InventoryContent(c) if c.window_id == 125 => {
                assert!(published.is_none());
                assert_eq!(c.container.container_id, 63);
                assert_eq!(c.content, vec![ItemInstance::AIR; 64]);
                assert_eq!(c.container.dynamic_id, Some(id_of(&c.storage_item)));
                published = Some(c.storage_item);
            }
            Packet::InventorySlot(s) if s.window_id == window_id::INVENTORY && s.slot == slot => {
                assert_eq!(
                    published.as_ref(),
                    Some(&s.item),
                    "container must precede its owner"
                );
                return s.item;
            }
            Packet::ContainerRegistryCleanup(_) => panic!("unrelated removal"),
            _ => {}
        }
    }
}

async fn cleanup(client: &mut BedrockClient, id: u32) {
    let removed = client
        .recv_until(|p| match p {
            Packet::ContainerRegistryCleanup(c) => Some(c.removed_containers.clone()),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(
        removed,
        vec![FullContainerName {
            container_id: 63,
            dynamic_id: Some(id)
        }]
    );
}

for_versions!(
    dynamic_bundle_registry_follows_ownership,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(18), async {
            let (mut client, _) = server.join(protocol, "Holder").await;
            assert!(
                server
                    .core
                    .console_command("give .Holder shulker_box".into())
            );
            inventory_slot(&mut client, 0, 0).await;
            let packed = give_bundle(&mut client, &server, "blue_bundle", 1).await;
            let held = give_bundle(&mut client, &server, "bundle", 2).await;
            assert_ne!(id_of(&packed), id_of(&held));
            place_via_input(&mut client, FLOOR, UP, 0).await;
            block_at(&mut client, ABOVE).await;
            inventory_slot(&mut client, 0, 0).await;
            place_via_input(&mut client, ABOVE, UP, 0).await;
            let window = client
                .recv_until(|p| match p {
                    Packet::ContainerOpen(w) if w.position == ABOVE => Some(w.clone()),
                    _ => None,
                })
                .await
                .unwrap();
            let close = ContainerClose {
                window_id: window.window_id,
                container_type: window.container_type,
                server_side: false,
            };
            send_requests(
                &mut client,
                vec![ItemStackRequestEntry {
                    request_id: -1,
                    actions: vec![StackAction::Place {
                        count: 1,
                        source: stack_slot(
                            container_id::HOTBAR,
                            1,
                            packed.stack_network_id.unwrap(),
                        ),
                        destination: stack_slot(container_id::SHULKER_BOX, 2, 0),
                    }],
                    ..Default::default()
                }],
            )
            .await;
            let mut accepted = false;
            loop {
                match client.recv().await.unwrap() {
                    Packet::ItemStackResponse(r) => {
                        assert_eq!(r.responses[0].status, stack_status::OK);
                        accepted = true;
                    }
                    Packet::InventorySlot(s)
                        if s.window_id == u32::from(window.window_id) && s.slot == 2 =>
                    {
                        assert!(accepted);
                        assert_eq!(id_of(&s.item), id_of(&packed));
                        break;
                    }
                    Packet::ContainerRegistryCleanup(_) => panic!("movement retired a live bundle"),
                    Packet::InventoryContent(c) if c.window_id == 125 => {
                        panic!("duplicate publication")
                    }
                    _ => {}
                }
            }
            client
                .send(ContainerClose {
                    window_id: window.window_id + 1,
                    ..close.clone()
                })
                .await
                .unwrap();
            client.send(Text::chat(".Holder", "stale")).await.unwrap();
            until_text(&mut client, "<.Holder> stale", |p| {
                assert!(!matches!(
                    p,
                    Packet::ContainerRegistryCleanup(_) | Packet::ContainerClose(_)
                ));
            })
            .await;
            client.send(close.clone()).await.unwrap();
            cleanup(&mut client, id_of(&packed)).await;
            client
                .recv_until(|p| match p {
                    Packet::ContainerClose(c) if c.window_id == close.window_id => Some(()),
                    _ => None,
                })
                .await
                .unwrap();
            client.send(close).await.unwrap();
            client.send(Text::chat(".Holder", "double")).await.unwrap();
            until_text(&mut client, "<.Holder> double", |p| {
                assert!(!matches!(
                    p,
                    Packet::ContainerRegistryCleanup(_) | Packet::ContainerClose(_)
                ));
            })
            .await;
            assert!(server.core.console_command("clear .Holder bundle".into()));
            cleanup(&mut client, id_of(&held)).await;
        })
        .await
        .expect("bundle registry timed out");
    }
);

fn bundle_slot(id: u32, stack: &ItemInstance) -> StackSlot {
    StackSlot {
        container: FullContainerName {
            container_id: container_id::DYNAMIC,
            dynamic_id: Some(id),
        },
        slot: 0,
        stack_network_id: stack.stack_network_id.unwrap_or_default(),
    }
}

/// Read a transaction through the ordinary network path. Acknowledgement,
/// the dynamic contents and the outer inventory must agree on every count.
async fn transfer(
    client: &mut BedrockClient,
    id: u32,
    request_id: i32,
    action: StackAction,
    accepted: bool,
    inside: u16,
    peer_count: u16,
) -> (ItemInstance, ItemInstance) {
    let slot = match &action {
        StackAction::Place { source, .. } => source,
        StackAction::Take { destination, .. } => destination,
        _ => unreachable!(),
    };
    let peer = slot.container.container_id;
    let (window, number) = if peer == container_id::CURSOR {
        (window_id::UI, 0)
    } else {
        (window_id::INVENTORY, 1)
    };
    send_requests(
        client,
        vec![ItemStackRequestEntry {
            request_id,
            actions: vec![action],
            ..Default::default()
        }],
    )
    .await;
    let response = response_to(client, request_id).await;
    assert_eq!(
        response.status,
        if accepted {
            stack_status::OK
        } else {
            stack_status::ERROR
        },
        "request {request_id}"
    );
    let content = client
        .recv_until(|packet| match packet {
            Packet::InventoryContent(c) if c.window_id == window_id::DYNAMIC => Some(c.clone()),
            Packet::ContainerRegistryCleanup(_) => panic!("live owner retired during edit"),
            Packet::InventorySlot(_) => panic!("resend preceded dynamic content"),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(content.container.dynamic_id, Some(id));
    assert_eq!(content.content[0].count, inside);
    assert!(content.content[1..].iter().all(|s| s == &ItemInstance::AIR));
    let owner = inventory_slot(client, window_id::INVENTORY, 0).await;
    assert_eq!(id_of(&owner), id);
    assert_eq!(content.storage_item, owner);
    let peer_stack = inventory_slot(client, window, number).await;
    assert_eq!(peer_stack.count, peer_count);
    if accepted {
        let dynamic = response
            .containers
            .iter()
            .find(|c| c.container == content.container)
            .unwrap();
        assert_eq!(dynamic.slots.len(), 1);
        assert_eq!(dynamic.slots[0].count as u16, inside);
        assert_eq!(
            dynamic.slots[0].stack_network_id,
            content.content[0].stack_network_id.unwrap_or_default()
        );
        assert_eq!(
            slot_info(&response, peer, number as u8).count as u16,
            peer_count
        );
    }
    (content.content[0].clone(), peer_stack)
}

for_versions!(carried_bundle_edits_conserve_items, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(20), async {
        let (mut client, _) = server.join(protocol, "Holder").await;
        let bundle = give_bundle(&mut client, &server, "red_bundle", 0).await;
        let id = id_of(&bundle);
        assert!(server.core.console_command("give .Holder diamond 8".into()));
        let original = inventory_slot(&mut client, 0, 1).await;
        let hotbar =
            |s: &ItemInstance| stack_slot(container_id::HOTBAR, 1, s.stack_network_id.unwrap());
        let (packed, remaining) = transfer(
            &mut client,
            id,
            -1,
            StackAction::Place {
                count: 5,
                source: hotbar(&original),
                destination: bundle_slot(id, &ItemInstance::AIR),
            },
            true,
            5,
            3,
        )
        .await;
        assert_eq!(packed.network_id, original.network_id);
        let mut produced = bundle_slot(id, &packed);
        produced.stack_network_id = -1;
        let (partial, cursor) = transfer(
            &mut client,
            id,
            -3,
            StackAction::Take {
                count: 2,
                source: produced,
                destination: stack_slot(container_id::CURSOR, 0, 0),
            },
            true,
            3,
            2,
        )
        .await;
        assert_eq!(
            partial.count + cursor.count + remaining.count,
            original.count
        );
        // A delayed request names the old stack id. Correct both views,
        // retain the cursor and leave the currently registered id intact.
        let (same, still) = transfer(
            &mut client,
            id,
            -5,
            StackAction::Take {
                count: 1,
                source: bundle_slot(id, &packed),
                destination: hotbar(&remaining),
            },
            false,
            3,
            3,
        )
        .await;
        assert_eq!(same, partial);
        assert_eq!(still, remaining);
        let (merged, empty) = transfer(
            &mut client,
            id,
            -7,
            StackAction::Place {
                count: 2,
                source: stack_slot(container_id::CURSOR, 0, cursor.stack_network_id.unwrap()),
                destination: bundle_slot(id, &partial),
            },
            true,
            5,
            0,
        )
        .await;
        assert_eq!(empty, ItemInstance::AIR);
        let (empty, restored) = transfer(
            &mut client,
            id,
            -9,
            StackAction::Take {
                count: 5,
                source: bundle_slot(id, &merged),
                destination: hotbar(&remaining),
            },
            true,
            0,
            8,
        )
        .await;
        assert_eq!(empty, ItemInstance::AIR);
        assert_eq!(
            (restored.network_id, restored.count),
            (original.network_id, original.count)
        );
        assert!(
            server
                .core
                .console_command("clear .Holder red_bundle".into())
        );
        cleanup(&mut client, id).await;
    })
    .await
    .expect("bundle inventory edit timed out");
});

fn dynamic_slot(id: u32, index: u8, net: i32) -> StackSlot {
    let mut slot = bundle_slot(id, &ItemInstance::AIR);
    slot.slot = index;
    slot.stack_network_id = net;
    slot
}

/// One request, one response, one published final view. The two ordinary
/// slots and the dynamic slots must agree on both the counts and network ids.
async fn edit_batch(
    client: &mut BedrockClient,
    id: u32,
    request_id: i32,
    actions: Vec<StackAction>,
    accepted: bool,
    inside: [u16; 2],
) -> [ItemInstance; 4] {
    send_requests(
        client,
        vec![ItemStackRequestEntry {
            request_id,
            actions,
            ..Default::default()
        }],
    )
    .await;
    let response = client
        .recv_until(|p| match p {
            Packet::ItemStackResponse(r) => {
                assert_eq!(r.responses.len(), 1);
                Some(r.responses[0].clone())
            }
            Packet::InventoryContent(c) if c.window_id == window_id::DYNAMIC => {
                panic!("published before response")
            }
            Packet::InventorySlot(_) | Packet::ContainerRegistryCleanup(_) => {
                panic!("intermediate slot or cleanup")
            }
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(response.request_id, request_id);
    assert_eq!(
        response.status,
        if accepted {
            stack_status::OK
        } else {
            stack_status::ERROR
        }
    );
    let root = client
        .recv_until(|p| match p {
            Packet::InventoryContent(c) if c.window_id == window_id::DYNAMIC => Some(c.clone()),
            Packet::InventorySlot(_) | Packet::ContainerRegistryCleanup(_) => {
                panic!("unexpected slot or cleanup")
            }
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(root.container.dynamic_id, Some(id));
    assert_eq!(root.content.len(), 64);
    assert!(root.content[2..].iter().all(|s| s == &ItemInstance::AIR));
    let owner = inventory_slot(client, window_id::INVENTORY, 0).await;
    assert_eq!(root.storage_item, owner);
    assert_eq!(id_of(&owner), id);
    let one = inventory_slot(client, window_id::INVENTORY, 1).await;
    let two = inventory_slot(client, window_id::INVENTORY, 2).await;
    for (i, peer) in [&one, &two].into_iter().enumerate() {
        let child = &root.content[i];
        assert_eq!(child.count, inside[i]);
        assert_eq!(peer.count + child.count, [8, 4][i]);
        if child.count != 0 {
            assert_eq!(child.network_id, peer.network_id);
        } else {
            assert_eq!(child, &ItemInstance::AIR);
        }
        if accepted {
            let hotbar = slot_info(&response, container_id::HOTBAR, i as u8 + 1);
            assert_eq!(u16::from(hotbar.count), peer.count);
            assert_eq!(hotbar.stack_network_id, peer.stack_network_id.unwrap_or(0));
            let dynamic = slot_info(&response, container_id::DYNAMIC, i as u8);
            assert_eq!(u16::from(dynamic.count), child.count);
            assert_eq!(
                dynamic.stack_network_id,
                child.stack_network_id.unwrap_or(0)
            );
        }
    }
    if accepted {
        let dynamic = response
            .containers
            .iter()
            .find(|c| c.container == root.container)
            .unwrap();
        assert_eq!(dynamic.slots.len(), 2);
    }
    [one, two, root.content[0].clone(), root.content[1].clone()]
}

for_versions!(carried_bundle_batch_is_atomic, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(30), async {
        let (mut client, _) = server.join(protocol, "Holder").await;
        let id = id_of(&give_bundle(&mut client, &server, "blue_bundle", 0).await);
        assert!(server.core.console_command("give .Holder diamond 8".into()));
        let diamonds = inventory_slot(&mut client, 0, 1).await;
        assert!(
            server
                .core
                .console_command("give .Holder gold_ingot 4".into())
        );
        let gold = inventory_slot(&mut client, 0, 2).await;
        let net = |item: &ItemInstance| item.stack_network_id.unwrap_or_default();
        let put = |count, source, from, index| StackAction::Place {
            count,
            source: stack_slot(container_id::HOTBAR, source, from),
            destination: dynamic_slot(id, index, 0),
        };
        let take = |count, index, from, destination, to| StackAction::Take {
            count,
            source: dynamic_slot(id, index, from),
            destination: stack_slot(container_id::HOTBAR, destination, to),
        };
        let packed = edit_batch(
            &mut client,
            id,
            -11,
            vec![put(5, 1, net(&diamonds), 0), put(2, 2, net(&gold), 1)],
            true,
            [5, 2],
        )
        .await;
        // The second withdrawal exceeds its stack. Even the first diamond
        // must stay inside, with every previously issued network id intact.
        let rejected = edit_batch(
            &mut client,
            id,
            -13,
            vec![
                take(1, 0, net(&packed[2]), 1, net(&packed[0])),
                take(3, 1, net(&packed[3]), 2, net(&packed[1])),
            ],
            false,
            [5, 2],
        )
        .await;
        assert_eq!(rejected, packed);
        // Reuse of an id from before an edit in the same request is stale.
        let stale = edit_batch(
            &mut client,
            id,
            -15,
            vec![
                take(1, 0, net(&packed[2]), 1, net(&packed[0])),
                take(1, 0, net(&packed[2]), 1, -15),
                take(1, 1, net(&packed[3]), 2, net(&packed[1])),
            ],
            false,
            [5, 2],
        )
        .await;
        assert_eq!(stale, packed);
        // Same-request and previous-request references may coexist.
        let partial = edit_batch(
            &mut client,
            id,
            -17,
            vec![
                take(2, 0, net(&packed[2]), 1, net(&packed[0])),
                take(1, 0, -17, 1, -17),
                take(2, 1, -11, 2, -11),
            ],
            true,
            [2, 0],
        )
        .await;
        // Removing the first child moves the newly added gold to index 0.
        let restored = edit_batch(
            &mut client,
            id,
            -19,
            vec![
                put(2, 2, net(&partial[1]), 1),
                take(2, 0, -17, 1, net(&partial[0])),
                take(2, 0, -19, 2, -19),
            ],
            true,
            [0, 0],
        )
        .await;
        assert_eq!(restored[0].network_id, diamonds.network_id);
        assert_eq!(restored[1].network_id, gold.network_id);
        assert!(
            server
                .core
                .console_command("clear .Holder blue_bundle".into())
        );
        cleanup(&mut client, id).await;
    })
    .await
    .expect("batch bundle edit timed out");
});

async fn open_chest(client: &mut BedrockClient) -> (ContainerClose, ItemInstance) {
    place_via_input(client, ABOVE, UP, 0).await;
    let close = client
        .recv_until(|p| match p {
            Packet::ContainerOpen(w) if w.position == ABOVE => Some(ContainerClose {
                window_id: w.window_id,
                container_type: w.container_type,
                server_side: false,
            }),
            _ => None,
        })
        .await
        .unwrap();
    let last = client
        .recv_until(|p| match p {
            Packet::InventoryContent(c) if c.window_id == u32::from(close.window_id) => {
                assert_eq!(c.content.len(), 27);
                Some(c.content[26].clone())
            }
            _ => None,
        })
        .await
        .unwrap();
    (close, last)
}

async fn close_chest(client: &mut BedrockClient, close: &ContainerClose) {
    client.send(close.clone()).await.unwrap();
    client
        .recv_until(|p| match p {
            Packet::ContainerClose(w) if w.window_id == close.window_id => Some(()),
            Packet::ContainerRegistryCleanup(_) => panic!("closed a carried bundle with the chest"),
            _ => None,
        })
        .await
        .unwrap();
}

async fn chest_edit(
    client: &mut BedrockClient,
    id: u32,
    window: &ContainerClose,
    request_id: i32,
    action: StackAction,
    status: u8,
) -> (ItemInstance, ItemInstance) {
    send_requests(
        client,
        vec![ItemStackRequestEntry {
            request_id,
            actions: vec![action],
            ..Default::default()
        }],
    )
    .await;
    let response = response_to(client, request_id).await;
    assert_eq!(response.status, status, "request {request_id}");
    let content = client
        .recv_until(|p| match p {
            Packet::InventoryContent(c) if c.window_id == window_id::DYNAMIC => Some(c.clone()),
            Packet::InventorySlot(_) | Packet::ContainerRegistryCleanup(_) => {
                panic!("missing bundle sync")
            }
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(content.container.dynamic_id, Some(id));
    assert!(content.content[1..].iter().all(|s| s == &ItemInstance::AIR));
    let child = &content.content[0];
    let owner = inventory_slot(client, window_id::INVENTORY, 1).await;
    assert_eq!(id_of(&owner), id);
    assert_eq!(content.storage_item, owner);
    let chest = inventory_slot(client, u32::from(window.window_id), 26).await;
    assert_eq!(child.count + chest.count, 8);
    if status == stack_status::OK {
        for (container, index, item) in [
            (container_id::LEVEL_ENTITY, 26, &chest),
            (container_id::DYNAMIC, 0, child),
        ] {
            let slot = slot_info(&response, container, index);
            assert_eq!(u16::from(slot.count), item.count);
            assert_eq!(
                slot.stack_network_id,
                item.stack_network_id.unwrap_or_default()
            );
        }
    }
    (child.clone(), chest)
}

for_versions!(
    bundle_chest_edits_preserve_shared_storage,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(25), async {
            let (mut client, _) = server.join(protocol, "Holder").await;
            assert!(server.core.console_command("give .Holder chest".into()));
            inventory_slot(&mut client, 0, 0).await;
            let id = id_of(&give_bundle(&mut client, &server, "blue_bundle", 1).await);
            assert!(server.core.console_command("give .Holder diamond 8".into()));
            let diamonds = inventory_slot(&mut client, 0, 2).await;
            place_via_input(&mut client, FLOOR, UP, 0).await;
            block_at(&mut client, ABOVE).await;
            inventory_slot(&mut client, 0, 0).await;
            let (first, empty) = open_chest(&mut client).await;
            assert_eq!(empty, ItemInstance::AIR);
            let chest_slot = |item: &ItemInstance| {
                stack_slot(
                    container_id::LEVEL_ENTITY,
                    26,
                    item.stack_network_id.unwrap_or_default(),
                )
            };
            send_requests(
                &mut client,
                vec![ItemStackRequestEntry {
                    request_id: -1,
                    actions: vec![StackAction::Place {
                        count: 8,
                        source: stack_slot(
                            container_id::HOTBAR,
                            2,
                            diamonds.stack_network_id.unwrap(),
                        ),
                        destination: chest_slot(&empty),
                    }],
                    ..Default::default()
                }],
            )
            .await;
            let response = response_to(&mut client, -1).await;
            assert_eq!(response.status, stack_status::OK);
            let chest_id = slot_info(&response, container_id::LEVEL_ENTITY, 26).stack_network_id;
            let (mut other, _) = server.join(protocol, "Watcher").await;
            let (watched, original) = open_chest(&mut other).await;
            assert_eq!(
                (original.network_id, original.count),
                (diamonds.network_id, 8)
            );
            let put = StackAction::Place {
                count: 5,
                source: stack_slot(container_id::LEVEL_ENTITY, 26, chest_id),
                destination: bundle_slot(id, &ItemInstance::AIR),
            };
            let (inside, remaining) =
                chest_edit(&mut client, id, &first, -3, put, stack_status::OK).await;
            assert_eq!((inside.network_id, inside.count), (diamonds.network_id, 5));
            let seen = inventory_slot(&mut other, u32::from(watched.window_id), 26).await;
            assert_eq!((seen.network_id, seen.count), (diamonds.network_id, 3));
            let take = |to: &ItemInstance| StackAction::Take {
                count: 5,
                source: bundle_slot(id, &inside),
                destination: chest_slot(to),
            };
            close_chest(&mut client, &first).await;
            // After close the old LEVEL_ENTITY slot has no valid destination.
            send_requests(
                &mut client,
                vec![ItemStackRequestEntry {
                    request_id: -5,
                    actions: vec![take(&remaining)],
                    ..Default::default()
                }],
            )
            .await;
            assert_eq!(
                response_to(&mut client, -5).await.status,
                stack_status::ERROR
            );
            assert_eq!(id_of(&inventory_slot(&mut client, 0, 1).await), id);
            let (second, current) = open_chest(&mut client).await;
            assert_ne!(second.window_id, first.window_id);
            assert_ne!(current.stack_network_id, remaining.stack_network_id);
            assert_eq!(current.count, 3);
            let stale = chest_edit(
                &mut client,
                id,
                &second,
                -7,
                take(&remaining),
                stack_status::ERROR,
            )
            .await;
            assert_eq!(stale, (inside.clone(), current.clone()));
            let restored = chest_edit(
                &mut client,
                id,
                &second,
                -9,
                take(&current),
                stack_status::OK,
            )
            .await;
            assert_eq!(restored.0, ItemInstance::AIR);
            assert_eq!(
                (restored.1.network_id, restored.1.count),
                (diamonds.network_id, 8)
            );
            let seen = inventory_slot(&mut other, u32::from(watched.window_id), 26).await;
            assert_eq!((seen.network_id, seen.count), (diamonds.network_id, 8));
            close_chest(&mut other, &watched).await;
            close_chest(&mut client, &second).await;
            assert!(
                server
                    .core
                    .console_command("clear .Holder blue_bundle".into())
            );
            cleanup(&mut client, id).await;
        })
        .await
        .expect("chest/bundle synchronization timed out");
    }
);

async fn two_roots(
    client: &mut BedrockClient,
    ids: [u32; 2],
    request_id: i32,
    actions: Vec<StackAction>,
    accepted: bool,
    counts: [u16; 2],
) -> [ItemInstance; 3] {
    send_requests(
        client,
        vec![ItemStackRequestEntry {
            request_id,
            actions,
            ..Default::default()
        }],
    )
    .await;
    let response = client
        .recv_until(|p| match p {
            Packet::ItemStackResponse(r) => {
                assert_eq!(r.responses.len(), 1);
                Some(r.responses[0].clone())
            }
            Packet::InventoryContent(c) if c.window_id == window_id::DYNAMIC => {
                panic!("early content")
            }
            Packet::InventorySlot(_) | Packet::ContainerRegistryCleanup(_) => {
                panic!("intermediate update")
            }
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(response.request_id, request_id);
    assert_eq!(
        response.status,
        if accepted {
            stack_status::OK
        } else {
            stack_status::ERROR
        }
    );
    let mut roots = std::collections::BTreeMap::new();
    for _ in 0..2 {
        let root = client
            .recv_until(|p| match p {
                Packet::InventoryContent(c) if c.window_id == window_id::DYNAMIC => Some(c.clone()),
                Packet::InventorySlot(_) | Packet::ContainerRegistryCleanup(_) => {
                    panic!("missing root")
                }
                _ => None,
            })
            .await
            .unwrap();
        assert_eq!(root.content.len(), 64);
        assert!(root.content[1..].iter().all(|s| s == &ItemInstance::AIR));
        assert!(
            roots
                .insert(root.container.dynamic_id.unwrap(), root)
                .is_none()
        );
    }
    let mut items = [const { ItemInstance::AIR }; 3];
    for (i, id) in ids.into_iter().enumerate() {
        let root = &roots[&id];
        let owner = inventory_slot(client, window_id::INVENTORY, i as u32).await;
        assert_eq!(root.storage_item, owner);
        assert_eq!(id_of(&owner), id);
        let child = &root.content[0];
        assert_eq!(child.count, counts[i]);
        if accepted {
            let updates = response
                .containers
                .iter()
                .find(|c| c.container == root.container)
                .unwrap();
            assert_eq!(updates.slots.len(), 1);
            assert_eq!(updates.slots[0].slot, 0);
            assert_eq!(u16::from(updates.slots[0].count), child.count);
            assert_eq!(
                updates.slots[0].stack_network_id,
                child.stack_network_id.unwrap_or(0)
            );
        }
        items[i] = child.clone();
    }
    items[2] = inventory_slot(client, window_id::INVENTORY, 2).await;
    assert_eq!(items.iter().map(|i| i.count).sum::<u16>(), 8);
    for child in &items[..2] {
        if child.count > 0 {
            assert_eq!(child.network_id, items[2].network_id);
        } else {
            assert_eq!(child, &ItemInstance::AIR);
        }
    }
    items
}

for_versions!(
    two_carried_bundles_share_one_atomic_peer,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(30), async {
            let (mut client, _) = server.join(protocol, "Holder").await;
            let blue = id_of(&give_bundle(&mut client, &server, "blue_bundle", 0).await);
            let red = id_of(&give_bundle(&mut client, &server, "red_bundle", 1).await);
            assert_ne!(blue, red);
            let ids = [blue, red];
            assert!(server.core.console_command("give .Holder diamond 8".into()));
            let diamonds = inventory_slot(&mut client, 0, 2).await;
            let net = |item: &ItemInstance| item.stack_network_id.unwrap_or_default();
            let put = |count, from, id, to| StackAction::Place {
                count,
                source: stack_slot(container_id::HOTBAR, 2, from),
                destination: dynamic_slot(id, 0, to),
            };
            let take = |count, id, from, to| StackAction::Take {
                count,
                source: dynamic_slot(id, 0, from),
                destination: stack_slot(container_id::HOTBAR, 2, to),
            };
            let packed = two_roots(
                &mut client,
                ids,
                -31,
                vec![put(5, net(&diamonds), blue, 0), put(2, -31, red, 0)],
                true,
                [5, 2],
            )
            .await;
            let refused = two_roots(
                &mut client,
                ids,
                -33,
                vec![
                    take(1, blue, net(&packed[0]), net(&packed[2])),
                    take(3, red, net(&packed[1]), -33),
                ],
                false,
                [5, 2],
            )
            .await;
            assert_eq!(refused, packed);
            let moved = two_roots(
                &mut client,
                ids,
                -35,
                vec![
                    take(2, blue, net(&packed[0]), net(&packed[2])),
                    put(2, -35, red, net(&packed[1])),
                ],
                true,
                [3, 4],
            )
            .await;
            two_roots(
                &mut client,
                ids,
                -37,
                vec![
                    take(3, blue, net(&moved[0]), net(&moved[2])),
                    take(4, red, net(&moved[1]), -37),
                ],
                true,
                [0, 0],
            )
            .await;
        })
        .await
        .unwrap();
    }
);
