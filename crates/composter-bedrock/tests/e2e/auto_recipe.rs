use super::*;
use composter_bedrock_protocol::packets::{ItemDescriptor, ItemDescriptorCount, window_id};

fn material(name: &str, count: u16) -> ItemDescriptorCount {
    ItemDescriptorCount {
        descriptor: ItemDescriptor::Item {
            name: name.to_owned(),
            metadata: 0,
        },
        count,
    }
}

fn craft(
    request_id: i32,
    recipe_network_id: u32,
    number_of_crafts: u8,
    ingredients: Vec<ItemDescriptorCount>,
    consume: Option<(u8, u8, i32)>,
    output: (u8, i32),
) -> ItemStackRequestEntry {
    let mut actions = vec![StackAction::CraftRecipeAuto {
        recipe_network_id,
        number_of_crafts,
        ingredients,
    }];
    if let Some((slot, count, net)) = consume {
        actions.push(StackAction::Consume {
            count,
            source: stack_slot(container_id::HOTBAR, slot, net),
        });
    }
    actions.push(StackAction::Take {
        count: 4 * number_of_crafts,
        source: stack_slot(
            container_id::CREATED_OUTPUT,
            CREATED_OUTPUT_SLOT,
            request_id,
        ),
        destination: stack_slot(container_id::HOTBAR, output.0, output.1),
    });
    ItemStackRequestEntry {
        request_id,
        actions,
        ..Default::default()
    }
}

async fn execute(
    client: &mut BedrockClient,
    request: ItemStackRequestEntry,
    source: u32,
    destination: u32,
    expected: u8,
) -> (ItemInstance, ItemInstance) {
    let id = request.request_id;
    send_requests(client, vec![request]).await;
    let (response, input, output) = tokio::time::timeout(
        Duration::from_secs(6),
        crafting_result(
            client,
            id,
            (window_id::INVENTORY, source),
            (window_id::INVENTORY, destination),
        ),
    )
    .await
    .unwrap_or_else(|_| panic!("request {id}: missing slot sync"));
    assert_eq!(response.status, expected, "request {id}: {response:?}");
    if expected == stack_status::OK {
        for (i, item) in [(source, &input), (destination, &output)] {
            let delta = slot_info(&response, container_id::HOTBAR, i as u8);
            assert_eq!(u16::from(delta.count), item.count);
            assert_eq!(
                delta.stack_network_id,
                item.stack_network_id.unwrap_or_default()
            );
        }
    }
    (input, output)
}

// Material/output facts checked against both offline BDS recipe packs. This
// uses the actual MCS loopback server, not a runtime BDS selection oracle.
for_versions!(automatic_recipe_materials, |server, protocol| {
    let (mut client, spawn) = server.join(protocol, "AutoWood").await;
    let book: Vec<_> = spawn
        .other
        .iter()
        .filter_map(|p| match p {
            Packet::CraftingData(c) => Some(c.shaped.iter().chain(&c.shapeless)),
            _ => None,
        })
        .flatten()
        .collect();
    let planks = data::java_item_to_bedrock_item("minecraft:oak_planks")
        .unwrap()
        .network_id;
    // All four choices belong to one Java recipe but different Bedrock IDs.
    let names = [
        "minecraft:oak_log",
        "minecraft:oak_wood",
        "minecraft:stripped_oak_log",
        "minecraft:stripped_oak_wood",
    ];
    let mut ids = Vec::new();
    let mut stock = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let matches: Vec<_> = book
            .iter()
            .filter(|r| {
                r.tag == "crafting_table"
                    && r.ingredients == [material(name, 1)]
                    && r.outputs.len() == 1
                    && r.outputs[0].network_id == i32::from(planks)
                    && r.outputs[0].count == 4
            })
            .collect();
        assert_eq!(matches.len(), 1, "announced recipe for {name}");
        assert_eq!(matches[0].shape, Some((1, 1)));
        assert_eq!(
            matches[0].id,
            [
                "minecraft:oak_planks",
                "minecraft:oak_planks_from_wood",
                "minecraft:oak_planks_from_stripped",
                "minecraft:oak_planks_from_stripped_wood",
            ][i]
        );
        let id = matches[0].network_id;
        assert!(!ids.contains(&id));
        ids.push(id);
        assert!(
            server
                .core
                .console_command(format!("give .AutoWood {name} 3"))
        );
        let item = inventory_slot(&mut client, window_id::INVENTORY, i as u32).await;
        assert_eq!(
            item.network_id,
            data::java_item_to_bedrock_item(name).unwrap().network_id
        );
        assert_eq!(item.count, 3);
        stock.push(item);
    }
    // A wrong explicit Consume, contradictory material, or excess demand
    // may not debit even a Java-compatible log, or create any planks.
    for (request_id, slot, ingredient) in [
        (-1, 0, material(names[3], 1)),
        (-3, 3, material(names[0], 1)),
        (-5, 3, material(names[3], 2)),
    ] {
        let before = &stock[slot];
        let req = craft(
            request_id,
            ids[3],
            1,
            vec![ingredient],
            Some((slot as u8, 1, before.stack_network_id.unwrap())),
            (4, 0),
        );
        let (kept, empty) = execute(&mut client, req, slot as u32, 4, stack_status::ERROR).await;
        assert_eq!(&kept, before);
        assert_eq!(empty, ItemInstance::AIR);
    }
    // No Consume: the exact variant itself must select the right stack,
    // including when a lower-id interchangeable log is still available.
    let mut result = ItemInstance::AIR;
    for (n, slot) in [3, 1, 2, 0].into_iter().enumerate() {
        let descriptors = if n == 0 {
            vec![]
        } else {
            vec![material(names[slot], 1)]
        };
        let req = craft(
            -7 - 2 * n as i32,
            ids[slot],
            1,
            descriptors,
            None,
            (4, result.stack_network_id.unwrap_or(0)),
        );
        let (remaining, output) = execute(&mut client, req, slot as u32, 4, stack_status::OK).await;
        assert_eq!(
            (remaining.network_id, remaining.count),
            (stock[slot].network_id, 2)
        );
        assert_eq!(
            (output.network_id, output.count),
            (planks, 4 * (n as u16 + 1))
        );
        result = output;
    }
    // For a real native tag, the chosen material narrows the set. The
    // earlier stack of oak planks stays untouched when birch was requested.
    let stick = book.iter().find(|r| r.id == "minecraft:stick").unwrap();
    assert_eq!(stick.shape, Some((1, 2)));
    assert_eq!(
        stick.ingredients,
        vec![
            ItemDescriptorCount {
                descriptor: ItemDescriptor::Tag("minecraft:planks".into()),
                count: 1
            };
            2
        ]
    );
    assert!(
        server
            .core
            .console_command("give .AutoWood birch_planks 6".into())
    );
    let birch = inventory_slot(&mut client, window_id::INVENTORY, 5).await;
    let choose_birch = vec![material("minecraft:birch_planks", 4)];
    let wrong = craft(
        -15,
        stick.network_id,
        2,
        choose_birch.clone(),
        Some((4, 4, result.stack_network_id.unwrap())),
        (6, 0),
    );
    let (kept, empty) = execute(&mut client, wrong, 4, 6, stack_status::ERROR).await;
    assert_eq!(kept, result);
    assert_eq!(empty, ItemInstance::AIR);
    let right = craft(-17, stick.network_id, 2, choose_birch, None, (6, 0));
    let (remaining, sticks) = execute(&mut client, right, 5, 6, stack_status::OK).await;
    assert_eq!(
        (remaining.network_id, remaining.count),
        (birch.network_id, 2)
    );
    let stick_item = data::java_item_to_bedrock_item("minecraft:stick")
        .unwrap()
        .network_id;
    assert_eq!((sticks.network_id, sticks.count), (stick_item, 8));
    // Explicitly spend the original oak stack, proving the previous craft
    // did not consume any of it or swap its stack network id.
    let oak = craft(
        -19,
        stick.network_id,
        2,
        stick.ingredients.clone(),
        Some((4, 4, result.stack_network_id.unwrap())),
        (6, sticks.stack_network_id.unwrap()),
    );
    let (remaining, sticks) = execute(&mut client, oak, 4, 6, stack_status::OK).await;
    assert_eq!((remaining.network_id, remaining.count), (planks, 12));
    assert_eq!((sticks.network_id, sticks.count), (stick_item, 16));
});

// The oak case above exercises both rejection and substitution. Visit all
// other native variants in reverse order with every family member available
// simultaneously; using any sibling instead leaves the selected slot full.
for_versions!(automatic_plank_families, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(90), async {
        let (mut client, spawn) = server.join(protocol, "PlankBook").await;
        let mut families = std::collections::BTreeMap::<_, Vec<_>>::new();
        for packet in &spawn.other {
            let Packet::CraftingData(c) = packet else {
                continue;
            };
            for wire in c.shaped.iter().chain(&c.shapeless) {
                if wire.tag != "crafting_table" || wire.outputs.len() != 1 {
                    continue;
                }
                let out = &wire.outputs[0];
                let Some(name) = data::bedrock_item_to_java(out.network_id as i16, out.metadata)
                else {
                    continue;
                };
                if name.ends_with("_planks") && name != "minecraft:oak_planks" {
                    assert_eq!(wire.shape, Some((1, 1)));
                    families.entry(name).or_default().push(wire);
                }
            }
        }
        assert_eq!(families.len(), 12);
        let mut request_id = -1;
        let mut count = 0;
        for (name, recipes) in families {
            let yield_count = if name == "minecraft:bamboo_planks" {
                2
            } else {
                4
            };
            assert_eq!(recipes.len(), usize::from(yield_count));
            for (slot, recipe) in recipes.iter().enumerate() {
                let [
                    ItemDescriptorCount {
                        descriptor:
                            ItemDescriptor::Item {
                                name: input,
                                metadata: 0,
                            },
                        count: 1,
                    },
                ] = recipe.ingredients.as_slice()
                else {
                    panic!("unexpected input of {}", recipe.id);
                };
                assert!(
                    server
                        .core
                        .console_command(format!("give .PlankBook {input} 1"))
                );
                let grant = inventory_slot(&mut client, window_id::INVENTORY, slot as u32).await;
                assert_eq!(
                    grant.network_id,
                    data::java_item_to_bedrock_item(input).unwrap().network_id
                );
                assert_eq!(grant.count, 1);
            }
            let mut output = ItemInstance::AIR;
            for (slot, recipe) in recipes.iter().enumerate().rev() {
                assert_eq!(recipe.outputs[0].count, u16::from(yield_count));
                let req = ItemStackRequestEntry {
                    request_id,
                    actions: vec![
                        StackAction::CraftRecipeAuto {
                            recipe_network_id: recipe.network_id,
                            number_of_crafts: 1,
                            ingredients: vec![],
                        },
                        StackAction::Take {
                            count: yield_count,
                            source: stack_slot(
                                container_id::CREATED_OUTPUT,
                                CREATED_OUTPUT_SLOT,
                                request_id,
                            ),
                            destination: stack_slot(
                                container_id::HOTBAR,
                                4,
                                output.stack_network_id.unwrap_or(0),
                            ),
                        },
                    ],
                    ..Default::default()
                };
                let (consumed, made) =
                    execute(&mut client, req, slot as u32, 4, stack_status::OK).await;
                assert_eq!(consumed, ItemInstance::AIR);
                assert_eq!(i32::from(made.network_id), recipe.outputs[0].network_id);
                assert_eq!(made.count, output.count + u16::from(yield_count));
                output = made;
                count += 1;
                request_id -= 2;
            }
            assert!(
                server
                    .core
                    .console_command(format!("clear .PlankBook {name}"))
            );
            let cleared = inventory_slot(&mut client, window_id::INVENTORY, 4).await;
            assert_eq!(cleared, ItemInstance::AIR);
        }
        assert_eq!(count, 46);
    })
    .await
    .expect("native plank variants did not synchronize");
});
