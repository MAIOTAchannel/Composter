use super::*;

fn state(name: &str, properties: &[(&str, &str)]) -> u32 {
    bedrock_state(composter_data::blocks::state_from_properties(name, properties).unwrap())
}

for_versions!(trapdoor_manual_and_powered_edges, |server, protocol| {
    let (mut actor, _) = server.join(protocol, "Hinge").await;
    let (mut observer, _) = server.join(protocol, "Builder").await;
    let closed = state("minecraft:oak_trapdoor", &[]);
    let open = state("minecraft:oak_trapdoor", &[("open", "true")]);
    assert_ne!(closed, open);
    assert!(
        server
            .core
            .console_command("setblock 3 -60 0 oak_trapdoor".into())
    );
    assert_eq!(block_at(&mut observer, ABOVE).await, closed);
    place_via_transaction(&mut actor, ABOVE, UP, 0).await;
    assert_eq!(block_at(&mut observer, ABOVE).await, open);
    place_via_input(&mut actor, ABOVE, UP, 0).await;
    assert_eq!(block_at(&mut observer, ABOVE).await, closed);

    // Iron and wood do not share the manual action. Exercise external power separately.
    let shut = state("minecraft:iron_trapdoor", &[]);
    let powered = state(
        "minecraft:iron_trapdoor",
        &[("open", "true"), ("powered", "true")],
    );
    assert_ne!(powered, shut);
    assert!(
        server
            .core
            .console_command("setblock 3 -60 0 iron_trapdoor".into())
    );
    assert_eq!(block_at(&mut observer, ABOVE).await, shut);
    assert!(
        server
            .core
            .console_command("setblock 4 -60 0 redstone_block".into())
    );
    assert_eq!(block_at(&mut observer, ABOVE).await, powered);
    assert!(server.core.console_command("setblock 4 -60 0 air".into()));
    assert_eq!(block_at(&mut observer, ABOVE).await, shut);
});

for_versions!(
    fill_and_empty_cauldron_returns_the_container,
    |server, protocol| {
        let (mut actor, _) = server.join(protocol, "Water").await;
        let (mut observer, _) = server.join(protocol, "Glass").await;
        let empty = state("minecraft:cauldron", &[]);
        let full = state("minecraft:water_cauldron", &[("level", "3")]);
        assert_ne!(empty, full);
        assert!(
            server
                .core
                .console_command("setblock 3 -60 0 cauldron".into())
        );
        assert_eq!(block_at(&mut observer, ABOVE).await, empty);
        assert!(
            server
                .core
                .console_command("give .Water water_bucket".into())
        );
        let water = inventory_slot(&mut actor, 0, 0).await;
        assert_eq!(water.network_id, bedrock_item_id("minecraft:water_bucket"));
        place_via_transaction(&mut actor, ABOVE, UP, 0).await;
        assert_eq!(block_at(&mut observer, ABOVE).await, full);
        let bucket = inventory_slot(&mut actor, 0, 0).await;
        assert_eq!(
            (bucket.network_id, bucket.count),
            (bedrock_item_id("minecraft:bucket"), 1)
        );
        place_via_input(&mut actor, ABOVE, UP, 0).await;
        assert_eq!(block_at(&mut observer, ABOVE).await, empty);
        let returned = inventory_slot(&mut actor, 0, 0).await;
        assert_eq!((returned.network_id, returned.count), (water.network_id, 1));
    }
);

for_versions!(
    candle_on_a_fresh_cake_spends_one_item,
    |server, protocol| {
        let (mut actor, _) = server.join(protocol, "Birthday").await;
        let (mut observer, _) = server.join(protocol, "Party").await;
        let base = state("minecraft:cake", &[]);
        let decorated = state("minecraft:red_candle_cake", &[]);
        assert_ne!(base, decorated);
        assert!(server.core.console_command("setblock 3 -60 0 cake".into()));
        assert_eq!(block_at(&mut observer, ABOVE).await, base);
        assert!(
            server
                .core
                .console_command("give .Birthday red_candle 2".into())
        );
        let candles = inventory_slot(&mut actor, 0, 0).await;
        assert_eq!(
            (candles.network_id, candles.count),
            (bedrock_item_id("minecraft:red_candle"), 2)
        );
        place_via_transaction(&mut actor, ABOVE, UP, 0).await;
        assert_eq!(block_at(&mut observer, ABOVE).await, decorated);
        let left = inventory_slot(&mut actor, 0, 0).await;
        assert_eq!((left.network_id, left.count), (candles.network_id, 1));
        assert!(server.core.console_command(
            "item replace entity .Birthday weapon.mainhand with flint_and_steel".into()
        ));
        let lighter = inventory_slot(&mut actor, 0, 0).await;
        assert_eq!(
            lighter.network_id,
            bedrock_item_id("minecraft:flint_and_steel")
        );
        let lit = state("minecraft:red_candle_cake", &[("lit", "true")]);
        assert_ne!(lit, decorated);
        place_via_input(&mut actor, ABOVE, UP, 0).await;
        assert_eq!(block_at(&mut observer, ABOVE).await, lit);
    }
);

for_versions!(
    adventure_support_and_server_held_tool,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(24), async {
            let (mut actor, _) = server.join(protocol, "Quest").await;
            let (mut observer, _) = server.join(protocol, "Witness").await;
            assert!(
                server
                    .core
                    .console_command("gamemode adventure .Quest".into())
            );
            assert!(server.core.console_command("setblock 3 -61 0 stone".into()));
            assert_eq!(
                block_at(&mut observer, FLOOR).await,
                item_state("minecraft:stone")
            );
            assert!(
                server
                    .core
                    .console_command("give .Quest sculk[can_place_on={blocks:[stone,sand]}] 2".into())
            );
            let supplied = inventory_slot(&mut actor, 0, 0).await;
            let extra = supplied.extra.data().unwrap();
            assert_eq!(extra.can_place_on, ["minecraft:stone", "minecraft:sand"]);
            assert!(extra.can_break.is_empty());
            assert_eq!(supplied.count, 2);
            // The normal authoritative path sends no hand item in this harness.
            place_via_input(&mut actor, FLOOR, UP, 0).await;
            let remaining = inventory_slot(&mut actor, 0, 0).await;
            assert_eq!(
                block_at(&mut observer, ABOVE).await,
                item_state("minecraft:sculk")
            );
            assert_eq!(
                (remaining.network_id, remaining.count),
                (supplied.network_id, 1)
            );
            assert_eq!(
                remaining.extra.data().unwrap().can_place_on,
                extra.can_place_on
            );

            // A second support not named by the issued item is refused. The two
            // placement paths both consult the core, not a client-supplied list.
            let second = BlockPos { x: 4, ..FLOOR };
            let target = BlockPos { x: 4, ..ABOVE };
            place_via_transaction(&mut actor, second, UP, 0).await;
            assert_eq!(
                block_at(&mut actor, target).await,
                bedrock_state(BlockState::AIR)
            );
            let restored = inventory_slot(&mut actor, 0, 0).await;
            assert_eq!(
                (restored.network_id, restored.count),
                (supplied.network_id, 1)
            );

            let replace = "item replace entity .Quest weapon.mainhand with diamond_hoe[can_break={blocks:sculk}]";
            assert!(server.core.console_command(replace.into()));
            let tool = inventory_slot(&mut actor, 0, 0).await;
            assert_eq!(tool.network_id, bedrock_item_id("minecraft:diamond_hoe"));
            let data = tool.extra.data().unwrap();
            assert_eq!(data.can_break, ["minecraft:sculk"]);
            assert!(data.can_place_on.is_empty());
            block_action(&mut actor, player_action::START_BREAK, FLOOR, i32::from(UP)).await;
            assert_eq!(
                block_at(&mut actor, FLOOR).await,
                item_state("minecraft:stone")
            );
            let untouched = inventory_slot(&mut actor, 0, 0).await;
            assert_eq!(untouched.extra.data().unwrap(), data);
            block_action(&mut actor, player_action::START_BREAK, ABOVE, i32::from(UP)).await;
            tokio::time::sleep(Duration::from_millis(400)).await;
            block_action(&mut actor, player_action::PREDICT_DESTROY_BLOCK, ABOVE, i32::from(UP)).await;
            assert_eq!(
                block_at(&mut observer, ABOVE).await,
                bedrock_state(BlockState::AIR)
            );
            let worn = inventory_slot(&mut actor, 0, 0).await.extra.data().unwrap();
            assert_eq!(worn.can_break, data.can_break);
            assert_eq!(worn.nbt.unwrap().get_i32("Damage"), Some(1));
        }).await.expect("Adventure permission exchange");
    }
);

/// Observe both stores on the observer, including a batched neighbour update.
/// A primary-layer-only comparison cannot see water entering/leaving stairs.
async fn layers(client: &mut BedrockClient, at: BlockPos) -> (u32, u32) {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut liquid = None;
        loop {
            match client.recv().await.unwrap() {
                Packet::UpdateBlock(u) if u.position == at => {
                    if u.layer == 1 {
                        liquid = Some(u.block_runtime_id);
                    } else if u.layer == 0 {
                        return (u.block_runtime_id, liquid.expect("layer 1 before layer 0"));
                    }
                }
                Packet::UpdateSubChunkBlocks(batch) => {
                    if let Some(s) = batch.standard.iter().find(|s| s.position == at) {
                        let water = batch.extra.iter().find(|b| b.position == at).unwrap();
                        return (s.runtime_id, water.runtime_id);
                    }
                }
                _ => {}
            }
        }
    })
    .await
    .expect("both block layers")
}

for_versions!(
    bucket_sets_and_clears_only_the_liquid_layer,
    |server, protocol| {
        use composter_bedrock_protocol::blocks::{air_block, water_layer_block};
        async fn slot(actor: &mut BedrockClient, step: &str) -> ItemInstance {
            tokio::time::timeout(Duration::from_secs(5), inventory_slot(actor, 0, 0)).await.expect(step)
        }
        let (mut actor, _) = server.join(protocol, "Sailor").await;
        let (mut observer, _) = server.join(protocol, "Captain").await;
        assert!(
            server
                .core
                .console_command("setblock 3 -60 0 oak_stairs".into())
        );
        let stair = state("minecraft:oak_stairs", &[]);
        assert_eq!(layers(&mut observer, ABOVE).await, (stair, air_block()));
        assert!(
            server
                .core
                .console_command("give .Sailor water_bucket".into())
        );
        let water = slot(&mut actor, "water supplied").await;
        assert_eq!(water.network_id, bedrock_item_id("minecraft:water_bucket"));
        place_via_transaction(&mut actor, ABOVE, UP, 0).await;
        let empty = slot(&mut actor, "filled the stair").await;
        assert_eq!(
            (empty.network_id, empty.count),
            (bedrock_item_id("minecraft:bucket"), 1)
        );
        assert_eq!(
            layers(&mut observer, ABOVE).await,
            (stair, water_layer_block())
        );
        // Two distinct bucket actions: the core deliberately coalesces
        // legacy + input clicks arriving during the very same tick.
        tokio::time::sleep(Duration::from_millis(150)).await;
        place_via_input(&mut actor, ABOVE, UP, 0).await;
        let back = slot(&mut actor, "emptied the stair").await;
        assert_eq!((back.network_id, back.count), (water.network_id, 1));
        assert_eq!(layers(&mut observer, ABOVE).await, (stair, air_block()));
    }
);

for_versions_creative!(hive_honey_drop_pickup_and_survival_replant, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(18), async {
        let (mut actor, _) = server.join(protocol, "Keeper").await;
        let (mut observer, _) = server.join(protocol, "Orchard").await;
        let cmd = |s: &str| assert!(server.core.console_command(s.into()));
        let full = state("minecraft:beehive", &[("honey_level", "5"), ("facing", "north")]);
        let dry = state("minecraft:beehive", &[("honey_level", "0"), ("facing", "north")]);
        assert_ne!(full, dry);
        cmd("setblock 3 -60 0 beehive[honey_level=5,facing=north]");
        assert_eq!(block_at(&mut observer, ABOVE).await, full);
        block_action(&mut actor, player_action::CREATIVE_PLAYER_DESTROY_BLOCK, ABOVE, i32::from(UP)).await;
        let id = bedrock_item_id("minecraft:beehive");
        let drop = observer.recv_until(|p| match p {
            Packet::AddItemActor(a) if a.item.network_id == id => Some(a.clone()),
            _ => None,
        }).await.unwrap();
        assert_eq!(drop.item.count, 1);
        cmd("gamemode survival .Keeper");
        cmd("tp .Keeper 3 -60 0");
        let collector = actor.start_game.as_ref().unwrap().entity_runtime_id;
        let mut picked = false;
        loop {
            match observer.recv().await.unwrap() {
                Packet::TakeItemActor(t) if t.item_entity_runtime_id == drop.entity_runtime_id => {
                    assert!(!picked);
                    assert_eq!(t.taker_entity_runtime_id, collector);
                    picked = true;
                }
                Packet::RemoveActor(r) if r.entity_unique_id == drop.entity_unique_id => break,
                Packet::AddItemActor(a) if a.item.network_id == id => panic!("duplicate hive drop"),
                _ => {}
            }
        }
        assert!(picked);
        let held = inventory_slot(&mut actor, 0, 0).await;
        assert_eq!((held.network_id, held.count), (id, 1));
        let other = BlockPos { x: 1, z: 2, ..FLOOR };
        place_via_transaction(&mut actor, other, UP, 0).await;
        let placed = block_at(&mut observer, BlockPos { y: -60, ..other }).await;
        assert!(["north", "south", "west", "east"].into_iter().any(|face| {
            state("minecraft:beehive", &[("honey_level", "5"), ("facing", face)]) == placed
        }), "replanted full hive: {placed}");
        assert_eq!(inventory_slot(&mut actor, 0, 0).await.count, 0);
        cmd("give .Keeper glass_bottle");
        assert_eq!(inventory_slot(&mut actor, 0, 0).await.network_id, bedrock_item_id("minecraft:glass_bottle"));
        place_via_transaction(&mut actor, BlockPos { y: -60, ..other }, UP, 0).await;
        let bottle = inventory_slot(&mut actor, 0, 0).await;
        assert_eq!((bottle.network_id, bottle.count), (bedrock_item_id("minecraft:honey_bottle"), 1));
        let harvested = block_at(&mut observer, BlockPos { y: -60, ..other }).await;
        assert!(["north", "south", "west", "east"].into_iter().any(|face| {
            state("minecraft:beehive", &[("honey_level", "0"), ("facing", face)]) == harvested
        }));
    }).await.expect("hive drop, pickup and replant");
});

for_versions!(diode_modes_and_powered_lamp, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(18), async {
        let (mut actor, _) = server.join(protocol, "Switch").await;
        let (mut viewer, _) = server.join(protocol, "Monitor").await;
        let cmd = |s: &str| assert!(server.core.console_command(s.into()));
        let compare = state("minecraft:comparator", &[("facing", "north"), ("mode", "compare")]);
        let subtract = state("minecraft:comparator", &[("facing", "north"), ("mode", "subtract")]);
        assert_ne!(compare, subtract);
        cmd("setblock 3 -60 0 comparator[facing=north]");
        assert_eq!(block_at(&mut viewer, ABOVE).await, compare);
        place_via_transaction(&mut actor, ABOVE, UP, 0).await;
        assert_eq!(block_at(&mut viewer, ABOVE).await, subtract);
        place_via_input(&mut actor, ABOVE, UP, 0).await;
        assert_eq!(block_at(&mut viewer, ABOVE).await, compare);

        let delay = |d| state("minecraft:repeater", &[("facing", "north"), ("delay", d)]);
        cmd("setblock 3 -60 0 repeater[facing=north]");
        assert_eq!(block_at(&mut viewer, ABOVE).await, delay("1"));
        let delays = ["2", "3", "4", "1"].map(delay);
        assert_eq!(delays.iter().collect::<std::collections::HashSet<_>>().len(), 4);
        for expected in delays {
            place_via_transaction(&mut actor, ABOVE, UP, 0).await;
            assert_eq!(block_at(&mut viewer, ABOVE).await, expected);
        }

        let lever = BlockPos { x: 3, y: -60, z: -1 };
        let lamp = BlockPos { x: 3, y: -60, z: 1 };
        let dark = state("minecraft:redstone_lamp", &[("lit", "false")]);
        let lit = state("minecraft:redstone_lamp", &[("lit", "true")]);
        assert_ne!(dark, lit);
        cmd("setblock 3 -60 1 redstone_lamp");
        assert_eq!(block_at(&mut viewer, lamp).await, dark);
        cmd("setblock 3 -60 -1 lever[face=floor,facing=north]");
        assert_eq!(
            block_at(&mut viewer, lever).await,
            state("minecraft:lever", &[("face", "floor"), ("facing", "north")])
        );
        place_via_input(&mut actor, lever, UP, 0).await;
        assert_eq!(block_at(&mut viewer, lamp).await, lit);
        place_via_transaction(&mut actor, lever, UP, 0).await;
        assert_eq!(block_at(&mut viewer, lamp).await, dark);
    })
    .await
    .expect("diode input and lamp edges");
});

for_versions!(daylight_inversion_reaches_sculk_lamp, |server, protocol| {
    tokio::time::timeout(Duration::from_secs(16), async {
        let (mut actor, _) = server.join(protocol, "Skylight").await;
        let (mut viewer, _) = server.join(protocol, "Listeners").await;
        let cmd = |s: &str| assert!(server.core.console_command(s.into()));
        let lamp = BlockPos { x: 8, y: -60, z: 0 };
        let normal = state("minecraft:daylight_detector", &[("power", "15")]);
        let inverted = state(
            "minecraft:daylight_detector",
            &[("power", "0"), ("inverted", "true")],
        );
        assert_ne!(normal, inverted);
        cmd("time set noon");
        cmd("time pause");
        cmd("setblock 3 -60 0 daylight_detector[power=15]");
        assert_eq!(block_at(&mut viewer, ABOVE).await, normal);
        cmd("setblock 7 -60 0 sculk_sensor");
        cmd("setblock 8 -60 0 redstone_lamp");
        let dark = state("minecraft:redstone_lamp", &[("lit", "false")]);
        let lit = state("minecraft:redstone_lamp", &[("lit", "true")]);
        assert_ne!(dark, lit);
        assert_eq!(block_at(&mut viewer, lamp).await, dark);
        // Only a vibration can cross the four-block gap to this sensor.
        place_via_input(&mut actor, ABOVE, UP, 0).await;
        assert_eq!(block_at(&mut viewer, ABOVE).await, inverted);
        assert_eq!(block_at(&mut viewer, lamp).await, lit);
        assert_eq!(block_at(&mut viewer, lamp).await, dark);
    })
    .await
    .expect("daylight inversion, sculk vibration and lamp pulse");
});
