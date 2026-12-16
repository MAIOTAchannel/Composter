use super::*;
use std::collections::HashMap;
use composter_bedrock_protocol::packets::{
    BossEventKind, CommandBlockTarget, CommandBlockUpdate, ItemDescriptor, ItemDescriptorCount,
    window_id,
};

fn state(name: &str, properties: &[(&str, &str)]) -> u32 {
    bedrock_state(composter_data::blocks::state_from_properties(name, properties).unwrap())
}

async fn wait_block(client: &mut BedrockClient, pos: BlockPos, expected: u32, label: &str) {
    tokio::time::timeout(
        Duration::from_secs(6),
        client.recv_until(|p| match p {
            Packet::UpdateBlock(u)
                if u.layer == 0 && u.position == pos && u.block_runtime_id == expected =>
            {
                Some(())
            }
            Packet::UpdateSubChunkBlocks(batch)
                if batch
                    .standard
                    .iter()
                    .any(|c| c.position == pos && c.runtime_id == expected) =>
            {
                Some(())
            }
            _ => None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("timeout waiting for {label}"))
    .unwrap();
}

async fn timed_slot(client: &mut BedrockClient, window: u32, slot: u32, label: &str) -> ItemInstance {
    tokio::time::timeout(Duration::from_secs(4), inventory_slot(client, window, slot))
        .await
        .unwrap_or_else(|_| panic!("timeout waiting for inventory slot {slot} ({label})"))
}

for_versions!(peaceful_despawns_hostile_mob, |server, protocol| {
    let (mut client, _) = server.join(protocol, "Spotter").await;
    assert!(server.core.console_command("difficulty normal".into()));
    assert!(server.core.console_command("summon zombie 3 -60 0".into()));
    let zombie = tokio::time::timeout(
        Duration::from_secs(4),
        client.recv_until(|p| match p {
            Packet::AddActor(a) if a.entity_type == "minecraft:zombie" => Some(a.entity_unique_id),
            _ => None,
        }),
    )
    .await
    .expect("zombie spawn")
    .unwrap();
    assert!(server.core.console_command("difficulty peaceful".into()));
    tokio::time::timeout(
        Duration::from_secs(4),
        client.recv_until(|p| match p {
            Packet::RemoveActor(r) if r.entity_unique_id == zombie => Some(()),
            _ => None,
        }),
    )
    .await
    .expect("zombie despawn in peaceful")
    .unwrap();
});

for_versions!(bossbar_command_notifies_bedrock_players, |server, protocol| {
    let (mut client, _) = server.join(protocol, "Hero").await;
    assert!(
        server
            .core
            .console_command("bossbar add mcs:trial \"Trial Boss\"".into())
    );
    assert!(
        server
            .core
            .console_command("bossbar set mcs:trial players .Hero".into())
    );
    let boss_id = tokio::time::timeout(
        Duration::from_secs(4),
        client.recv_until(|p| match p {
            Packet::BossEvent(b) => match &b.kind {
                BossEventKind::Show { name, .. } if name == "Trial Boss" => Some(b.boss_unique_id),
                _ => None,
            },
            _ => None,
        }),
    )
    .await
    .expect("bossbar show")
    .unwrap();

    assert!(
        server
            .core
            .console_command("bossbar set mcs:trial max 100".into())
    );
    assert!(
        server
            .core
            .console_command("bossbar set mcs:trial value 50".into())
    );
    tokio::time::timeout(
        Duration::from_secs(4),
        client.recv_until(|p| match p {
            Packet::BossEvent(b) if b.boss_unique_id == boss_id => match b.kind {
                BossEventKind::Percent(pct) if (pct - 0.5).abs() < 0.01 => Some(()),
                _ => None,
            },
            _ => None,
        }),
    )
    .await
    .expect("bossbar percent")
    .unwrap();

    assert!(server.core.console_command("bossbar remove mcs:trial".into()));
    tokio::time::timeout(
        Duration::from_secs(4),
        client.recv_until(|p| match p {
            Packet::BossEvent(b)
                if b.boss_unique_id == boss_id && matches!(b.kind, BossEventKind::Hide) =>
            {
                Some(())
            }
            _ => None,
        }),
    )
    .await
    .expect("bossbar hide")
    .unwrap();
});

for_versions!(world_item_drop_and_pickup, |server, protocol| {
    let (mut dropper, _) = server.join(protocol, "Dropper").await;
    let (mut picker, _) = server.join(protocol, "Picker").await;
    let picker_id = picker.start_game.as_ref().unwrap().entity_runtime_id;

    let apple_id = bedrock_item_id("minecraft:apple");
    assert!(server.core.console_command("give .Dropper apple 1".into()));
    let apple = timed_slot(&mut dropper, window_id::INVENTORY, 0, "give apple").await;
    assert_eq!((apple.network_id, apple.count), (apple_id, 1));
    let net_id = apple.stack_network_id.unwrap();

    send_requests(
        &mut dropper,
        vec![ItemStackRequestEntry {
            request_id: -1,
            actions: vec![StackAction::Drop {
                count: 1,
                source: stack_slot(container_id::HOTBAR, 0, net_id),
                randomly: false,
            }],
            ..Default::default()
        }],
    )
    .await;
    let resp = tokio::time::timeout(Duration::from_secs(4), response_to(&mut dropper, -1))
        .await
        .expect("drop response");
    assert_eq!(resp.status, stack_status::OK);

    let (item_runtime, _) = tokio::time::timeout(
        Duration::from_secs(4),
        picker.recv_until(|p| match p {
            Packet::AddItemActor(item) if item.item.network_id == apple_id => {
                Some((item.entity_runtime_id, item.position))
            }
            _ => None,
        }),
    )
    .await
    .expect("AddItemActor")
    .unwrap();

    // Wait for pickup_delay (40 ticks = 2s) and move Picker onto the item if it rolled forward.
    // Dropper steps back so Picker is the one collecting it.
    assert!(server.core.console_command("tp .Dropper 0.5 -60 -3.5".into()));
    tokio::time::sleep(Duration::from_millis(2200)).await;
    for z in [1.0_f32, 1.5, 2.0, 2.5, 3.0] {
        picker
            .send_input(Vec3::new(0.5, -58.38, z), 0.0, 0.0, &[])
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    tokio::time::timeout(
        Duration::from_secs(5),
        dropper.recv_until(|p| match p {
            Packet::TakeItemActor(take)
                if take.item_entity_runtime_id == item_runtime
                    && take.taker_entity_runtime_id == picker_id =>
            {
                Some(())
            }
            _ => None,
        }),
    )
    .await
    .expect("TakeItemActor")
    .unwrap();

    let picked = timed_slot(&mut picker, window_id::INVENTORY, 0, "picked apple").await;
    assert_eq!((picked.network_id, picked.count), (apple_id, 1));
});

for_versions!(adventure_blocks_mining_and_allows_door_use, |server, protocol| {
    let (mut adventurer, _) = server.join(protocol, "Adventurer").await;
    let (mut observer, _) = server.join(protocol, "Watcher").await;
    assert!(
        server
            .core
            .console_command("gamemode adventure .Adventurer".into())
    );

    let stone = item_state("minecraft:stone");
    let door_pos = BlockPos { x: 3, y: -60, z: 2 };
    let door_closed = state("minecraft:oak_door", &[("half", "lower"), ("open", "false")]);
    let door_open = state("minecraft:oak_door", &[("half", "lower"), ("open", "true")]);
    assert_ne!(door_closed, door_open);

    assert!(server.core.console_command("setblock 3 -60 0 stone".into()));
    wait_block(&mut observer, ABOVE, stone, "adventure stone placed").await;
    assert!(server.core.console_command("setblock 3 -60 2 oak_door".into()));
    wait_block(&mut observer, door_pos, door_closed, "adventure door placed").await;

    // Mining stone in adventure mode must be refused and keep stone intact.
    block_action(&mut adventurer, player_action::START_BREAK, ABOVE, UP as i32).await;
    block_action(&mut adventurer, player_action::STOP_BREAK, ABOVE, UP as i32).await;
    wait_block(&mut adventurer, ABOVE, stone, "adventure stone resynced").await;

    // Interactive door remains usable in adventure mode.
    place_via_transaction(&mut adventurer, door_pos, UP, 0).await;
    wait_block(&mut observer, door_pos, door_open, "adventure door open").await;
});

for_versions!(underwater_air_depletes_drowns_and_recovers, |server, protocol| {
    let (mut diver, _) = server.join(protocol, "Diver").await;
    let runtime_id = diver.start_game.as_ref().unwrap().entity_runtime_id;
    assert!(server.core.console_command("setblock 0 -60 0 water".into()));
    assert!(server.core.console_command("setblock 0 -59 0 water".into()));

    tokio::time::timeout(Duration::from_secs(24), async {
        let mut saw_air_drop = false;
        let mut saw_drown_damage = false;
        while !(saw_air_drop && saw_drown_damage) {
            let p = diver.recv().await.unwrap();
            if let Packet::SetActorData(d) = &p
                && d.entity_runtime_id == runtime_id
                && let Some(MetadataValue::Short(air)) = d.metadata.get(entity_data::AIR_SUPPLY)
                && *air < 300
            {
                saw_air_drop = true;
            }
            if let Packet::SetHealth(h) = &p
                && h.health < 20
            {
                saw_drown_damage = true;
            }
        }
        assert!(server.core.console_command("setblock 0 -59 0 air".into()));
        assert!(server.core.console_command("setblock 0 -60 0 air".into()));
        diver
            .recv_until(|p| match p {
                Packet::SetActorData(d) if d.entity_runtime_id == runtime_id => {
                    match d.metadata.get(entity_data::AIR_SUPPLY) {
                        Some(MetadataValue::Short(air)) if *air > 0 => Some(()),
                        _ => None,
                    }
                }
                _ => None,
            })
            .await
            .unwrap();
    })
    .await
    .expect("drowning and air recovery");
});

for_versions!(melee_pvp_armor_reduces_damage, |server, protocol| {
    let (mut attacker, _) = server.join(protocol, "Striker").await;
    let (mut defender, spawned) = server.join(protocol, "Tank").await;
    let defender_id = defender.start_game.as_ref().unwrap().entity_runtime_id;
    see_player(&mut attacker, &spawned, offline_uuid(".Tank")).await;

    assert!(server.core.console_command("give .Striker iron_sword 1".into()));
    let sword = timed_slot(&mut attacker, window_id::INVENTORY, 0, "iron sword").await;
    assert_eq!(sword.network_id, bedrock_item_id("minecraft:iron_sword"));
    select_slot(&mut attacker, 0).await;

    assert!(
        server
            .core
            .console_command("item replace entity .Tank armor.chest with diamond_chestplate".into())
    );
    tokio::time::timeout(
        Duration::from_secs(4),
        defender.recv_until(|p| match p {
            Packet::InventorySlot(s)
                if s.window_id == window_id::ARMOR
                    && s.slot == 1
                    && s.item.network_id == bedrock_item_id("minecraft:diamond_chestplate") =>
            {
                Some(())
            }
            _ => None,
        }),
    )
    .await
    .expect("diamond chestplate equipped")
    .unwrap();

    attacker
        .send(InventoryTransaction {
            legacy_request_id: 0,
            legacy_set_item_slots: None,
            actions: Vec::new(),
            data: TransactionData::UseItemOnEntity(UseItemOnEntityData {
                target_runtime_id: defender_id,
                action_type: 1,
                hotbar_slot: 0,
                hand: 0,
                held_item: sword,
                position: SPAWN_EYE,
                clicked_position: Vec3::new(0.0, 0.8, 0.0),
            }),
        })
        .await
        .unwrap();

    let hp = tokio::time::timeout(
        Duration::from_secs(4),
        defender.recv_until(|p| match p {
            Packet::SetHealth(h) if h.health < 20 => Some(h.health),
            _ => None,
        }),
    )
    .await
    .expect("defender hurt")
    .unwrap();
    assert!(hp > 14 && hp < 20, "expected armored damage, got health {hp}");
});

for_versions!(fluid_flow_and_lava_water_cobblestone, |server, protocol| {
    let (mut observer, _) = server.join(protocol, "Plumber").await;
    let flow_pos = BlockPos { x: 4, y: -60, z: 0 };
    let cobble = item_state("minecraft:cobblestone");
    let air = state("minecraft:air", &[]);

    // Lava at (5,-60,0) flows to (4,-60,0) in ~30 ticks; then water at (3,-60,0) meets it at (4,-60,0).
    assert!(server.core.console_command("setblock 5 -60 0 lava".into()));
    tokio::time::timeout(
        Duration::from_secs(6),
        observer.recv_until(|p| match p {
            Packet::UpdateBlock(u)
                if u.layer == 0 && u.position == flow_pos && u.block_runtime_id != air =>
            {
                Some(())
            }
            Packet::UpdateSubChunkBlocks(batch)
                if batch
                    .standard
                    .iter()
                    .any(|c| c.position == flow_pos && c.runtime_id != air) =>
            {
                Some(())
            }
            _ => None,
        }),
    )
    .await
    .expect("lava flowed to neighbor")
    .unwrap();

    assert!(server.core.console_command("setblock 3 -60 0 water".into()));
    wait_block(&mut observer, flow_pos, cobble, "water+lava cobblestone").await;
});

for_versions!(random_tick_grows_crops, |server, protocol| {
    let (mut observer, _) = server.join(protocol, "Farmer").await;
    let wheat_0 = state("minecraft:wheat", &[("age", "0")]);
    assert!(
        server
            .core
            .console_command("gamerule random_tick_speed 2000".into())
    );
    assert!(
        server
            .core
            .console_command("setblock 3 -61 0 farmland[moisture=7]".into())
    );
    assert!(
        server
            .core
            .console_command("setblock 3 -60 0 wheat[age=0]".into())
    );
    wait_block(&mut observer, ABOVE, wheat_0, "wheat planted").await;

    tokio::time::timeout(
        Duration::from_secs(8),
        observer.recv_until(|p| match p {
            Packet::UpdateBlock(u)
                if u.layer == 0 && u.position == ABOVE && u.block_runtime_id != wheat_0 =>
            {
                Some(())
            }
            Packet::UpdateSubChunkBlocks(batch)
                if batch
                    .standard
                    .iter()
                    .any(|c| c.position == ABOVE && c.runtime_id != wheat_0) =>
            {
                Some(())
            }
            _ => None,
        }),
    )
    .await
    .expect("wheat growth from random tick")
    .unwrap();
});

for_versions!(container_returning_craft_yields_bottles, |server, protocol| {
    let (mut client, spawn) = server.join(protocol, "Beekeeper").await;
    let recipe = spawn
        .other
        .iter()
        .filter_map(|p| match p {
            Packet::CraftingData(data) => Some(data.shaped.iter()),
            _ => None,
        })
        .flatten()
        .find(|r| r.id == "minecraft:honey_block")
        .expect("honey_block recipe advertised");

    let honey_bottle_id = bedrock_item_id("minecraft:honey_bottle");
    let honey_block_id = bedrock_item_id("minecraft:honey_block");
    let glass_bottle_id = bedrock_item_id("minecraft:glass_bottle");

    assert!(
        server
            .core
            .console_command("give .Beekeeper honey_bottle 4".into())
    );
    let bottles = timed_slot(&mut client, window_id::INVENTORY, 0, "honey bottles").await;
    assert_eq!((bottles.network_id, bottles.count), (honey_bottle_id, 4));
    let net_id = bottles.stack_network_id.unwrap();

    send_requests(
        &mut client,
        vec![ItemStackRequestEntry {
            request_id: -1,
            actions: vec![
                StackAction::CraftRecipeAuto {
                    recipe_network_id: recipe.network_id,
                    number_of_crafts: 1,
                    ingredients: vec![ItemDescriptorCount {
                        descriptor: ItemDescriptor::Item {
                            name: "minecraft:honey_bottle".to_owned(),
                            metadata: 0,
                        },
                        count: 4,
                    }],
                },
                StackAction::Consume {
                    count: 4,
                    source: stack_slot(container_id::HOTBAR, 0, net_id),
                },
                StackAction::Take {
                    count: 1,
                    source: stack_slot(container_id::CREATED_OUTPUT, CREATED_OUTPUT_SLOT, -1),
                    destination: stack_slot(container_id::HOTBAR, 1, 0),
                },
            ],
            ..Default::default()
        }],
    )
    .await;

    let mut slots: HashMap<u32, ItemInstance> = HashMap::new();
    let resp = tokio::time::timeout(
        Duration::from_secs(4),
        client.recv_until(|p| match p {
            Packet::InventorySlot(s) if s.window_id == window_id::INVENTORY => {
                slots.insert(s.slot, s.item.clone());
                None
            }
            Packet::ItemStackResponse(r) => {
                r.responses.iter().find(|e| e.request_id == -1).cloned()
            }
            _ => None,
        }),
    )
    .await
    .expect("craft response")
    .unwrap();
    assert_eq!(resp.status, stack_status::OK);

    // Collect any slot updates that arrived right after ItemStackResponse.
    while !slots.contains_key(&0) || !slots.contains_key(&1) {
        let p = tokio::time::timeout(Duration::from_secs(2), client.recv())
            .await
            .expect("slot update after craft")
            .unwrap();
        if let Packet::InventorySlot(s) = p
            && s.window_id == window_id::INVENTORY
        {
            slots.insert(s.slot, s.item);
        }
    }

    let block = &slots[&1];
    assert_eq!((block.network_id, block.count), (honey_block_id, 1));
    let returned = &slots[&0];
    assert_eq!((returned.network_id, returned.count), (glass_bottle_id, 4));
});

for_versions!(repeater_delay_and_comparator_chest, |server, protocol| {
    let (mut observer, _) = server.join(protocol, "Engineer").await;
    let lamp_off = state("minecraft:redstone_lamp", &[("lit", "false")]);
    let lamp_on = state("minecraft:redstone_lamp", &[("lit", "true")]);

    let lamp_pos = BlockPos { x: 5, y: -60, z: 0 };
    assert!(server.core.console_command("setblock 3 -60 0 lever[face=floor]".into()));
    assert!(
        server
            .core
            .console_command("setblock 4 -60 0 repeater[facing=west,delay=1]".into())
    );
    assert!(server.core.console_command("setblock 5 -60 0 redstone_lamp".into()));
    wait_block(&mut observer, lamp_pos, lamp_off, "repeater lamp initial").await;

    place_via_transaction(&mut observer, ABOVE, UP, 0).await;
    wait_block(&mut observer, lamp_pos, lamp_on, "repeater lamp on").await;
    place_via_transaction(&mut observer, ABOVE, UP, 0).await;
    wait_block(&mut observer, lamp_pos, lamp_off, "repeater lamp off").await;

    let comp_lamp = BlockPos { x: 5, y: -60, z: 4 };
    assert!(server.core.console_command("setblock 3 -60 4 chest".into()));
    assert!(
        server
            .core
            .console_command("setblock 4 -60 4 comparator[facing=west]".into())
    );
    assert!(server.core.console_command("setblock 5 -60 4 redstone_lamp".into()));
    wait_block(&mut observer, comp_lamp, lamp_off, "comparator lamp initial").await;
    assert!(
        server
            .core
            .console_command("item replace block 3 -60 4 container.0 with stone 1".into())
    );
    wait_block(&mut observer, comp_lamp, lamp_on, "comparator chest lamp on").await;
});

for_versions!(torch_inverter_and_observer_pulse, |server, protocol| {
    let (mut observer, _) = server.join(protocol, "Logic").await;
    let lamp_off = state("minecraft:redstone_lamp", &[("lit", "false")]);
    let lamp_on = state("minecraft:redstone_lamp", &[("lit", "true")]);

    // Place lamp before torch so torch placement updates the lamp above it.
    let inv_lamp = BlockPos { x: 3, y: -58, z: 0 };
    assert!(server.core.console_command("setblock 3 -60 0 stone".into()));
    assert!(server.core.console_command("setblock 3 -58 0 redstone_lamp".into()));
    wait_block(&mut observer, inv_lamp, lamp_off, "torch inverter lamp placed").await;
    assert!(server.core.console_command("setblock 3 -59 0 redstone_torch".into()));
    wait_block(&mut observer, inv_lamp, lamp_on, "torch inverter initially on").await;
    // Strongly power stone (3,-60,0) via a repeater so the torch turns off.
    assert!(
        server
            .core
            .console_command("setblock 4 -60 0 repeater[facing=east,delay=1]".into())
    );
    assert!(server.core.console_command("setblock 5 -60 0 redstone_block".into()));
    wait_block(&mut observer, inv_lamp, lamp_off, "torch inverter turned off").await;

    let obs_lamp = BlockPos { x: 11, y: -60, z: 0 };
    assert!(
        server
            .core
            .console_command("setblock 10 -60 0 observer[facing=west]".into())
    );
    assert!(server.core.console_command("setblock 11 -60 0 redstone_lamp".into()));
    wait_block(&mut observer, obs_lamp, lamp_off, "observer lamp initial").await;
    assert!(server.core.console_command("setblock 9 -60 0 stone".into()));
    wait_block(&mut observer, obs_lamp, lamp_on, "observer pulse on").await;
    wait_block(&mut observer, obs_lamp, lamp_off, "observer pulse off").await;
});

for_versions!(pressure_plate_and_daylight_detector, |server, protocol| {
    let (mut walker, _) = server.join(protocol, "Walker").await;
    let lamp_off = state("minecraft:redstone_lamp", &[("lit", "false")]);
    let lamp_on = state("minecraft:redstone_lamp", &[("lit", "true")]);
    let plate_lamp = BlockPos { x: 4, y: -60, z: 0 };

    assert!(server.core.console_command("setblock 3 -60 0 stone_pressure_plate".into()));
    assert!(server.core.console_command("setblock 4 -60 0 redstone_lamp".into()));
    wait_block(&mut walker, plate_lamp, lamp_off, "pressure plate lamp initial").await;

    // Step smoothly onto the pressure plate at (3.5, -60, 0.5).
    for x in [1.0_f32, 1.5, 2.0, 2.5, 3.0, 3.5] {
        walker
            .send_input(Vec3::new(x, -58.38, 0.5), 0.0, 0.0, &[])
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    wait_block(&mut walker, plate_lamp, lamp_on, "pressure plate lamp on").await;

    for x in [3.0_f32, 2.5, 2.0, 1.5, 1.0, 0.5] {
        walker
            .send_input(Vec3::new(x, -58.38, 0.5), 0.0, 0.0, &[])
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    wait_block(&mut walker, plate_lamp, lamp_off, "pressure plate lamp off").await;

    let day_lamp = BlockPos { x: 9, y: -60, z: 0 };
    assert!(server.core.console_command("setblock 8 -60 0 daylight_detector".into()));
    assert!(server.core.console_command("setblock 9 -60 0 redstone_lamp".into()));
    assert!(server.core.console_command("time set noon".into()));
    wait_block(&mut walker, day_lamp, lamp_on, "daylight noon lamp on").await;
    assert!(server.core.console_command("time set midnight".into()));
    wait_block(&mut walker, day_lamp, lamp_off, "daylight midnight lamp off").await;
});

for_versions!(command_block_updates_and_executes_on_redstone, |server, protocol| {
    let (mut op, _) = server.join(protocol, "Commander").await;
    assert!(server.core.console_command("op .Commander".into()));
    assert!(server.core.console_command("gamemode creative .Commander".into()));
    assert!(server.core.console_command("setblock 3 -60 0 command_block".into()));
    wait_block(
        &mut op,
        ABOVE,
        item_state("minecraft:command_block"),
        "command block placed",
    )
    .await;

    op.send(CommandBlockUpdate {
        block: Some(CommandBlockTarget {
            position: ABOVE,
            mode: 0,
            redstone: true,
            conditional: false,
        }),
        minecart: 0,
        command: "setblock 5 -60 0 diamond_block".to_owned(),
        last_output: String::new(),
        name: String::new(),
        filtered_name: String::new(),
        track_output: true,
        tick_delay: 0,
        execute_on_first_tick: false,
    })
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(server.core.console_command("setblock 4 -60 0 redstone_block".into()));
    wait_block(
        &mut op,
        BlockPos { x: 5, y: -60, z: 0 },
        item_state("minecraft:diamond_block"),
        "command block placed diamond_block",
    )
    .await;
});

for_versions!(beehive_shears_and_bottle_harvest, |server, protocol| {
    let (mut keeper, _) = server.join(protocol, "Apiarist").await;
    let (mut observer, _) = server.join(protocol, "Witness").await;
    let hive_full = state("minecraft:beehive", &[("honey_level", "5")]);
    let hive_empty = state("minecraft:beehive", &[("honey_level", "0")]);

    assert!(server.core.console_command("setblock 3 -61 0 campfire[lit=true]".into()));
    assert!(
        server
            .core
            .console_command("setblock 3 -60 0 beehive[honey_level=5]".into())
    );
    wait_block(&mut observer, ABOVE, hive_full, "beehive placed").await;

    assert!(server.core.console_command("give .Apiarist shears 1".into()));
    let shears = timed_slot(&mut keeper, window_id::INVENTORY, 0, "shears").await;
    assert_eq!(shears.network_id, bedrock_item_id("minecraft:shears"));
    place_via_transaction(&mut keeper, ABOVE, UP, 0).await;
    wait_block(&mut observer, ABOVE, hive_empty, "sheared beehive reset").await;
    tokio::time::timeout(
        Duration::from_secs(4),
        observer.recv_until(|p| match p {
            Packet::AddItemActor(item)
                if item.item.network_id == bedrock_item_id("minecraft:honeycomb") =>
            {
                Some(())
            }
            _ => None,
        }),
    )
    .await
    .expect("honeycomb dropped")
    .unwrap();

    assert!(
        server
            .core
            .console_command("setblock 3 -60 0 beehive[honey_level=5]".into())
    );
    wait_block(&mut observer, ABOVE, hive_full, "beehive refilled").await;
    assert!(
        server
            .core
            .console_command("give .Apiarist glass_bottle 1".into())
    );
    let bottle = timed_slot(&mut keeper, window_id::INVENTORY, 1, "glass_bottle").await;
    assert_eq!(bottle.network_id, bedrock_item_id("minecraft:glass_bottle"));
    select_slot(&mut keeper, 1).await;
    place_via_input(&mut keeper, ABOVE, UP, 1).await;
    wait_block(&mut observer, ABOVE, hive_empty, "bottled beehive reset").await;
    let honey = timed_slot(&mut keeper, window_id::INVENTORY, 1, "honey_bottle").await;
    assert_eq!(
        (honey.network_id, honey.count),
        (bedrock_item_id("minecraft:honey_bottle"), 1)
    );
});
