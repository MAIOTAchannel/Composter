//! Real core and UDP subjects, not captures of an official client or BDS.
//! Neither legacy effect may be added on top of the stateful path.
use super::*;
use composter_bedrock_protocol::packets::{armor_slot, window_id};

fn durability(item: &ItemInstance) -> i32 {
    item.extra
        .data()
        .unwrap()
        .nbt
        .and_then(|nbt| nbt.get_i32("Damage"))
        .unwrap_or(0)
}

async fn armor_wear(server: &TestServer, protocol: u32) {
    let (mut client, _) = server.join(protocol, "Walker").await;
    assert!(
        server
            .core
            .console_command("item replace entity .Walker armor.head with iron_helmet".into())
    );
    let helmet = inventory_slot(&mut client, window_id::ARMOR, 0).await;
    assert_eq!(helmet.network_id, bedrock_item_id("minecraft:iron_helmet"));
    assert_eq!(durability(&helmet), 0);
    assert!(
        server
            .core
            .console_command("damage .Walker 4 hot_floor".into())
    );
    let mut lost = Vec::new();
    let mut updates = 0;
    let mut health = 20.;
    loop {
        match client.recv().await.unwrap() {
            Packet::HurtArmor(_) => panic!("legacy wear duplicates authoritative inventory"),
            Packet::PlayerArmorDamage(d) => lost.extend(d.damage),
            Packet::InventorySlot(s) if s.window_id == window_id::ARMOR && s.slot == 0 => {
                assert_eq!(s.item.network_id, helmet.network_id);
                assert_eq!(s.item.count, 1);
                assert_eq!(durability(&s.item), 1);
                updates += 1;
            }
            Packet::UpdateAttributes(a) => {
                if let Some(h) = a.attributes.iter().find(|x| x.name == "minecraft:health") {
                    health = h.value;
                }
            }
            _ => {}
        }
        if updates > 0 && health < 20. {
            break;
        }
    }
    assert!((16.0..20.0).contains(&health));
    assert_eq!(lost, [(armor_slot::HEAD, 1)]);
    assert_eq!(updates, 1);
    // A round trip bounds the no-duplicate assertion to this interaction.
    client.send(Text::chat(".Walker", "done")).await.unwrap();
    until_text(&mut client, "<.Walker> done", |p| {
        assert!(!matches!(
            p,
            Packet::PlayerArmorDamage(_) | Packet::HurtArmor(_)
        ));
        assert!(
            !matches!(p, Packet::InventorySlot(s) if s.window_id == window_id::ARMOR && s.slot == 0)
        );
    })
    .await;
}

async fn sculk(server: &TestServer, protocol: u32) {
    let (mut client, _) = server.join(protocol, "Miner").await;
    assert!(
        server
            .core
            .console_command("give .Miner diamond_hoe".into())
    );
    let tool = inventory_slot(&mut client, 0, 0).await;
    assert_eq!(tool.network_id, bedrock_item_id("minecraft:diamond_hoe"));
    assert!(server.core.console_command("setblock 3 -60 0 sculk".into()));
    assert_eq!(
        block_at(&mut client, ABOVE).await,
        item_state("minecraft:sculk")
    );
    block_action(
        &mut client,
        player_action::START_BREAK,
        ABOVE,
        i32::from(UP),
    )
    .await;
    let mut actor = None;
    let mut removed = false;
    let mut played = 0;
    let mut gained = 0;
    let mut wear = 0;
    loop {
        match client.recv().await.unwrap() {
            Packet::SpawnExperienceOrb(_) => panic!("second untracked XP representation"),
            Packet::AddActor(a) if a.entity_type == "minecraft:xp_orb" => {
                assert!(actor.replace(a.entity_unique_id).is_none());
                assert_eq!(
                    a.metadata.get(entity_data::VALUE),
                    Some(&MetadataValue::Int(1))
                );
            }
            Packet::RemoveActor(a) if Some(a.entity_unique_id) == actor => {
                assert!(!removed);
                removed = true;
            }
            Packet::PlaySound(s) if s.sound_name == "random.orb" => {
                assert!(actor.is_some());
                played += 1;
            }
            Packet::InventorySlot(s) if s.window_id == 0 && s.slot == 0 => {
                assert_eq!(s.item.network_id, tool.network_id);
                wear = durability(&s.item);
            }
            Packet::UpdateAttributes(a) => {
                if let Some(xp) = a
                    .attributes
                    .iter()
                    .find(|x| x.name == "minecraft:player.experience" && x.value > 0.)
                {
                    assert!(
                        (xp.value - 1.0 / 7.0).abs() < 0.0001,
                        "one point at level zero"
                    );
                    gained += 1;
                }
            }
            _ => {}
        }
        if removed && gained > 0 && played > 0 && wear > 0 {
            break;
        }
    }
    assert_eq!((played, gained, wear), (1, 1, 1));
    client.send(Text::chat(".Miner", "done")).await.unwrap();
    until_text(&mut client, "<.Miner> done", |p| {
        assert!(!matches!(p, Packet::SpawnExperienceOrb(_)));
        assert!(!matches!(p, Packet::AddActor(a) if a.entity_type == "minecraft:xp_orb"));
        assert!(!matches!(p, Packet::PlaySound(s) if s.sound_name == "random.orb"));
    })
    .await;
}

async fn screen_animation_and_ignored_xp(server: &TestServer, protocol: u32) {
    let (mut client, _) = server.join(protocol, "Omen").await;
    // Client-sent SpawnExperienceOrb must be ignored without disconnecting or awarding XP.
    client
        .send(composter_bedrock_protocol::packets::SpawnExperienceOrb {
            position: Vec3::new(0.0, -60.0, 0.0),
            xp_value: 50,
        })
        .await
        .unwrap();
    client.send(Text::chat(".Omen", "alive")).await.unwrap();
    until_text(&mut client, "<.Omen> alive", |p| {
        assert!(!matches!(p, Packet::SpawnExperienceOrb(_)));
        assert!(!matches!(p, Packet::AddActor(a) if a.entity_type == "minecraft:xp_orb"));
    })
    .await;

    // Newly applied bad_omen (Bedrock id 28) emits OnScreenTextureAnimation once.
    assert!(
        server
            .core
            .rcon_command("effect give .Omen bad_omen 30 0".into())
            .is_some()
    );
    let mut anims = Vec::new();
    client.send(Text::chat(".Omen", "first")).await.unwrap();
    until_text(&mut client, "<.Omen> first", |p| {
        if let Packet::OnScreenTextureAnimation(a) = p {
            anims.push(a.effect_id);
        }
    })
    .await;
    assert_eq!(anims, [28]);

    // Refreshing the same active effect does not replay the full-screen animation.
    assert!(
        server
            .core
            .rcon_command("effect give .Omen bad_omen 60 1".into())
            .is_some()
    );
    client.send(Text::chat(".Omen", "refresh")).await.unwrap();
    until_text(&mut client, "<.Omen> refresh", |p| {
        assert!(!matches!(p, Packet::OnScreenTextureAnimation(_)));
    })
    .await;

    // Clearing and re-applying hero_of_the_village (Bedrock id 29) emits its animation once.
    assert!(
        server
            .core
            .rcon_command("effect clear .Omen".into())
            .is_some()
    );
    assert!(
        server
            .core
            .rcon_command("effect give .Omen hero_of_the_village 30 0".into())
            .is_some()
    );
    anims.clear();
    client.send(Text::chat(".Omen", "hero")).await.unwrap();
    until_text(&mut client, "<.Omen> hero", |p| {
        if let Packet::OnScreenTextureAnimation(a) = p {
            anims.push(a.effect_id);
        }
    })
    .await;
    assert_eq!(anims, [29]);
}

for_versions!(
    armor_wear_is_a_single_authoritative_slot_change,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(15), armor_wear(&server, protocol))
            .await
            .expect("helmet damage");
    }
);
for_versions!(
    mined_sculk_has_one_tracked_xp_orb_and_one_pickup,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(15), sculk(&server, protocol))
            .await
            .expect("sculk harvest");
    }
);
for_versions!(
    on_screen_animation_and_ignored_client_xp_orb,
    |server, protocol| {
        tokio::time::timeout(
            Duration::from_secs(15),
            screen_animation_and_ignored_xp(&server, protocol),
        )
        .await
        .expect("screen animation and ignored xp");
    }
);
