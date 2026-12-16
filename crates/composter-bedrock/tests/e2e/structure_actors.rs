use super::*;
use composter_bedrock_protocol::packets::{
    BlockActorData, StructureBlockUpdate, StructureSettings, StructureTemplateDataRequest,
};
use composter_nbt::{Compound, Tag};

fn child<'a>(c: &'a Compound, key: &str) -> &'a Compound {
    c.get(key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .as_compound()
        .unwrap()
}

for_versions_creative!(
    structure_export_retains_signs_and_bells,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(24), async {
            let (mut player, _) = server.join(protocol, "Builder").await;
            let cmd = |s: &str| assert!(server.core.console_command(s.into()));
            cmd("op .Builder");
            cmd("setblock 3 -60 0 structure_block");
            assert_ne!(block_at(&mut player, ABOVE).await, 0);
            cmd("give .Builder oak_sign");
            let sign = inventory_slot(&mut player, 0, 0).await;
            assert_eq!(sign.network_id, bedrock_item_id("minecraft:oak_sign"));
            let at = BlockPos { x: 2, ..ABOVE };
            place_via_transaction(&mut player, BlockPos { x: 2, ..FLOOR }, UP, 0).await;
            player
                .recv_until(|p| match p {
                    Packet::OpenSign(s) if s.position == at && s.front => Some(()),
                    _ => None,
                })
                .await
                .unwrap();
            player
                .send(BlockActorData {
                    position: at,
                    data: Compound::new()
                        .with("id", "Sign")
                        .with("FrontText", Compound::new().with("Text", "Dock\nGate 2"))
                        .with(
                            "BackText",
                            Compound::new().with("Text", "not editing this side"),
                        ),
                })
                .await
                .unwrap();
            player
                .recv_until(|p| match p {
                    Packet::BlockActorData(a)
                        if a.position == at
                            && child(&a.data, "FrontText").get_str("Text")
                                == Some("Dock\nGate 2\n\n") =>
                    {
                        Some(())
                    }
                    _ => None,
                })
                .await
                .unwrap();
            cmd("setblock 1 -60 0 bell");
            assert_ne!(block_at(&mut player, BlockPos { x: 1, ..ABOVE }).await, 0);
            cmd("setblock 1 -60 1 jigsaw");
            assert_ne!(block_at(&mut player, BlockPos { x: 1, z: 1, ..ABOVE }).await, 0);
            cmd("setblock 2 -60 1 jigsaw[orientation=up_north]");
            assert_ne!(block_at(&mut player, BlockPos { x: 2, z: 1, ..ABOVE }).await, 0);
            let save = StructureBlockUpdate {
                position: ABOVE,
                name: "test:entrance".into(),
                filtered_name: None,
                metadata: "".into(),
                include_players: false,
                show_bounds: true,
                mode: 1,
                settings: StructureSettings {
                    palette: "default".into(),
                    ignore_entities: true,
                    ignore_blocks: false,
                    allow_non_ticking: false,
                    size: BlockPos { x: 2, y: 1, z: 2 },
                    offset: BlockPos { x: -2, y: 0, z: 0 },
                    editor: -2,
                    rotation: 0,
                    mirror: 0,
                    animation: 0,
                    animation_duration: 0.,
                    integrity: 1.,
                    seed: 17,
                    pivot: Vec3::new(0., 0., 0.),
                },
                redstone_save_mode: 0,
                trigger: true,
                waterlogged: false,
                keep_structure_void: false,
            };
            let request = |operation| StructureTemplateDataRequest {
                position: ABOVE,
                name: save.name.clone(),
                settings: save.settings.clone(),
                operation,
            };
            player.send(save.clone()).await.unwrap();
            until_text(&mut player, "Structure saved as 'test:entrance'", |_| {}).await;
            for (step, op) in [1, 2, 3, 1].into_iter().enumerate() {
                if op == 2 {
                    // Mutating the live selection must not affect saved or
                    // dimensions-only reads. Exporting inventory NBT is refused.
                    cmd("setblock 2 -60 0 chest");
                    assert_ne!(block_at(&mut player, at).await, 0);
                }
                player.send(request(op)).await.unwrap();
                let reply = player
                    .recv_until(|p| match p {
                        Packet::StructureTemplateDataResponse(r) => Some(r.clone()),
                        _ => None,
                    })
                    .await
                    .unwrap();
                if step == 3 {
                    assert!(reply.template.is_none());
                    continue;
                }
                let data = reply.template.expect("readable template");
                let palette = child(child(&data, "structure"), "palette");
                if op == 3 {
                    assert!(palette.0.is_empty());
                    continue;
                }
                let positions = child(child(palette, "default"), "block_position_data");
                assert_eq!(positions.0.len(), 4);
                let connector = child(child(positions, "1"), "block_entity_data");
                assert_eq!(connector.get_str("id"), Some("JigsawBlock"));
                assert_eq!(connector.get_str("name"), Some("minecraft:empty"));
                assert_eq!(connector.get_str("target"), Some("minecraft:empty"));
                assert_eq!(connector.get_str("target_pool"), Some("minecraft:empty"));
                // A horizontal front defaults to aligned; a vertical one to rollable.
                assert_eq!(connector.get_str("joint"), Some("aligned"));
                let vertical = child(child(positions, "3"), "block_entity_data");
                assert_eq!(vertical.get_str("id"), Some("JigsawBlock"));
                assert_eq!(vertical.get_str("joint"), Some("rollable"));
                assert_eq!(connector.get_str("final_state"), Some("minecraft:air"));
                assert!(connector.get("pool").is_none());
                let bell = child(child(positions, "0"), "block_entity_data");
                let sign = child(child(positions, "2"), "block_entity_data");
                assert_eq!(bell.get_str("id"), Some("Bell"));
                assert_eq!(sign.get_str("id"), Some("Sign"));
                let [x, y, z] = if op == 1 { [1, -60, 0] } else { [0, 0, 0] };
                assert_eq!(
                    data.get("structure_world_origin"),
                    Some(&Tag::List(vec![x.into(), y.into(), z.into()]))
                );
                assert_eq!(bell.get_i32("x"), Some(x));
                assert_eq!(connector.get_i32("x"), Some(x));
                assert_eq!(connector.get_i32("y"), Some(y));
                assert_eq!(connector.get_i32("z"), Some(z + 1));
                assert_eq!(sign.get_i32("x"), Some(x + 1));
                assert_eq!(sign.get_i32("y"), Some(y));
                assert_eq!(sign.get_i32("z"), Some(z));
                assert_eq!(
                    child(sign, "FrontText").get_str("Text"),
                    Some("Dock\nGate 2\n\n")
                );
                assert_eq!(child(sign, "BackText").get_str("Text"), Some("\n\n\n"));
                assert!(sign.get("front_text").is_none());
            }
        })
        .await
        .unwrap();
    }
);

for_versions_creative!(
    structure_live_and_saved_layers_retain_distinct_water,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(20), async {
            let (mut player, _) = server.join(protocol, "Bridge").await;
            let cmd = |s: &str| assert!(server.core.console_command(s.into()));
            cmd("op .Bridge");
            cmd("setblock 3 -60 0 structure_block");
            assert_ne!(block_at(&mut player, ABOVE).await, 0);
            let at = BlockPos { x: 2, ..ABOVE };
            cmd("setblock 2 -60 0 oak_stairs[waterlogged=true]");
            let stair = block_at(&mut player, at).await;
            let save = StructureBlockUpdate {
                position: ABOVE,
                name: "test:bridge".into(),
                filtered_name: None,
                metadata: "".into(),
                include_players: false,
                show_bounds: true,
                mode: 1,
                settings: StructureSettings {
                    palette: "default".into(),
                    ignore_entities: true,
                    ignore_blocks: false,
                    allow_non_ticking: false,
                    size: BlockPos { x: 1, y: 1, z: 1 },
                    offset: BlockPos { x: -1, y: 0, z: 0 },
                    editor: -2,
                    rotation: 0,
                    mirror: 0,
                    animation: 0,
                    animation_duration: 0.,
                    integrity: 1.,
                    seed: 17,
                    pivot: Vec3::new(0., 0., 0.),
                },
                redstone_save_mode: 0,
                trigger: true,
                waterlogged: false,
                keep_structure_void: false,
            };
            player.send(save.clone()).await.unwrap();
            until_text(&mut player, "Structure saved as 'test:bridge'", |_| {}).await;
            cmd("setblock 2 -60 0 oak_stairs[waterlogged=false]");
            assert_eq!(block_at(&mut player, at).await, stair);
            // Identical primary runtime id; the saved cell alone must retain a source.
            for operation in [1, 2] {
                player
                    .send(StructureTemplateDataRequest {
                        name: save.name.clone(),
                        settings: save.settings.clone(),
                        position: ABOVE,
                        operation,
                    })
                    .await
                    .unwrap();
                let root = player
                    .recv_until(|p| match p {
                        Packet::StructureTemplateDataResponse(r) => {
                            Some(r.template.clone().unwrap())
                        }
                        _ => None,
                    })
                    .await
                    .unwrap();
                assert_eq!(root.get_i32("format_version"), Some(1));
                let body = child(&root, "structure");
                assert_eq!(
                    body.get("block_indices"),
                    Some(&Tag::List(vec![
                        Tag::List(vec![Tag::Int(0)]),
                        Tag::List(vec![Tag::Int(if operation == 2 { 1 } else { -1 })]),
                    ]))
                );
                let palette = child(child(body, "palette"), "default");
                let Some(Tag::List(states)) = palette.get("block_palette") else {
                    panic!("missing states")
                };
                assert_eq!(states.len(), operation as usize);
                assert_eq!(
                    states[0].as_compound().unwrap().get_str("name"),
                    Some("minecraft:oak_stairs")
                );
                if operation == 2 {
                    let water = states[1].as_compound().unwrap();
                    assert_eq!(water.get_str("name"), Some("minecraft:water"));
                    assert_eq!(child(water, "states").get_i32("liquid_depth"), Some(0));
                }
            }
        })
        .await
        .expect("structure layer exchange")
    }
);
