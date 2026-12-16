//! The merchant profile is opt-in. Test on two ordinary UDP connections and
//! independently observe registry, assignment, live priority changes and removal.
use super::*;
use composter_bedrock_protocol::packets::{
    AimAssistAction, AssistActorPriority, AssistOperation, ClientAimAssistAction,
    ClientCameraAimAssist,
};
use composter_core::session::{ASSISTED_FIRST_PERSON, TRADING_ASSIST};

fn no_assist(p: &Packet) {
    match p {
        Packet::CameraAimAssistPresets(_)
        | Packet::CameraAimAssistActorPriority(_)
        | Packet::CameraAimAssist(_)
        | Packet::CameraPresets(_)
        | Packet::CameraInstruction(_) => panic!("unexpected camera update {p:?}"),
        Packet::SetActorData(s) => assert!(s.metadata.get(entity_data::ASSIST_ACTOR_ID).is_none()),
        Packet::AddActor(s) => assert!(s.metadata.get(entity_data::ASSIST_ACTOR_ID).is_none()),
        _ => {}
    }
}

async fn next<T>(client: &mut BedrockClient, mut pick: impl FnMut(&Packet) -> Option<T>) -> T {
    tokio::time::timeout(
        Duration::from_secs(4),
        client.recv_until(|p| {
            if let Some(value) = pick(p) {
                return Some(value);
            }
            no_assist(p);
            None
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("no expected {} packet", std::any::type_name::<T>()))
    .unwrap()
}

async fn merchant(c: &mut BedrockClient, name: &str) -> u64 {
    next(c, |p| match p {
        Packet::AddActor(a) if a.entity_type == name => Some(a.entity_runtime_id),
        _ => None,
    })
    .await
}

async fn setting(c: &mut BedrockClient, expected: AimAssistAction) {
    let effect = next(c, |p| match p {
        Packet::CameraAimAssist(a) => Some(a.clone()),
        _ => None,
    })
    .await;
    assert_eq!(effect.action, expected);
    assert_eq!(
        effect.preset,
        if expected == AimAssistAction::Clear {
            ""
        } else {
            TRADING_ASSIST
        }
    );
}

async fn row(c: &mut BedrockClient, weight: i32) -> AssistActorPriority {
    let packet = next(c, |p| match p {
        Packet::CameraAimAssistActorPriority(update) => Some(update.clone()),
        _ => None,
    })
    .await;
    assert_eq!(packet.entries.len(), 1);
    let data = packet.entries[0];
    assert_eq!((data.preset, data.category, data.priority), (0, 0, weight));
    assert!(data.actor > 0);
    data
}

async fn binding(c: &mut BedrockClient, id: u64, row: AssistActorPriority) {
    let metadata = next(c, |p| match p {
        Packet::SetActorData(a)
            if a.entity_runtime_id == id
                && a.metadata.get(entity_data::ASSIST_ACTOR_ID).is_some() =>
        {
            Some(a.metadata.clone())
        }
        _ => None,
    })
    .await;
    for (key, value) in [(136, row.preset), (137, row.category), (138, row.actor)] {
        assert_eq!(metadata.get(key), Some(&MetadataValue::Int(value)));
    }
}

async fn exercise(server: &TestServer, version: u32) {
    let (mut viewer, _) = server.join(version, "Buyer").await;
    let (mut witness, _) = server.join(version, "Observer").await;
    let run = |cmd: &str| server.core.rcon_command(cmd.into()).expect("local console");
    let grant = "aimassist .Buyer set 20 30 8 distance mcs:trading";
    let summon = r#"summon minecraft:villager 2 -60 1 {NoAI:1b,VillagerData:{profession:"minecraft:librarian",level:2,type:"minecraft:plains"}}"#;
    assert!(run(summon).contains("Summoned"));
    let id = merchant(&mut viewer, "minecraft:villager_v2").await;
    assert_eq!(merchant(&mut witness, "minecraft:villager_v2").await, id);
    viewer
        .send(CommandRequest {
            command: format!("/{grant}"),
            ..Default::default()
        })
        .await
        .unwrap();
    until_text(
        &mut viewer,
        "You do not have permission to use this command",
        no_assist,
    )
    .await;
    assert!(run(grant).contains("Applied aimassist to 1 target"));
    let registry = next(&mut viewer, |p| match p {
        Packet::CameraAimAssistPresets(a) => Some(a.clone()),
        _ => None,
    })
    .await;
    assert_eq!(registry.operation, AssistOperation::Set);
    assert_eq!((registry.categories.len(), registry.presets.len()), (1, 1));
    let category = &registry.categories[0];
    assert_eq!(category.entities[0], ("minecraft:villager_v2".into(), 50));
    assert_eq!(category.entity_default, Some(0));
    let preset = &registry.presets[0];
    assert_eq!(preset.identifier, TRADING_ASSIST);
    assert_eq!(preset.default_category.as_ref(), Some(&category.name));
    assert_eq!(preset.hand_category.as_ref(), Some(&category.name));
    assert_eq!(preset.exclude_entities, ["minecraft:player"]);
    setting(&mut viewer, AimAssistAction::Set).await;
    let first = row(&mut viewer, 70).await;
    binding(&mut viewer, id, first).await;
    // A change to this villager affects only its own tuple. Do not re-register
    // the whole profile or resend unchanged actor metadata IDs.
    run("data merge entity @e[type=minecraft:villager,limit=1] {VillagerData:{level:5}}");
    assert_eq!(row(&mut viewer, 100).await.actor, first.actor);
    run("camera .Buyer set mcs:assisted_first_person");
    setting(&mut viewer, AimAssistAction::Clear).await;
    let camera = next(&mut viewer, |p| match p {
        Packet::CameraPresets(s) => Some(s.clone()),
        _ => None,
    })
    .await;
    assert_eq!(
        camera.presets[0]
            .aim_assist
            .as_ref()
            .unwrap()
            .preset_id
            .as_deref(),
        Some(TRADING_ASSIST)
    );
    next(&mut viewer, |p| match p {
        Packet::CameraInstruction(s) if s.set_preset == Some(0) => Some(()),
        _ => None,
    })
    .await;
    let activate = |allow| ClientCameraAimAssist {
        camera_preset_id: ASSISTED_FIRST_PERSON.into(),
        action: ClientAimAssistAction::SetFromCameraPreset,
        allow_aim_assist: allow,
    };
    viewer.send(activate(false)).await.unwrap();
    run("data merge entity @e[type=minecraft:villager,limit=1] {VillagerData:{level:3}}");
    next(&mut viewer, |p| match p {
        Packet::SetActorData(d)
            if d.entity_runtime_id == id
                && d.metadata.get(entity_data::TRADE_TIER) == Some(&MetadataValue::Int(2)) =>
        {
            Some(())
        }
        _ => None,
    })
    .await;
    viewer.send(activate(true)).await.unwrap();
    setting(&mut viewer, AimAssistAction::Set).await;
    assert_eq!(row(&mut viewer, 80).await.actor, first.actor);
    viewer.send(activate(true)).await.unwrap();
    assert!(run("summon minecraft:wandering_trader 3 -60 1 {NoAI:1b}").contains("Summoned"));
    let other = merchant(&mut viewer, "minecraft:wandering_trader").await;
    let second = row(&mut viewer, 80).await;
    assert_ne!(second.actor, first.actor);
    binding(&mut viewer, other, second).await;
    run("kill @e[type=minecraft:villager]");
    next(&mut viewer, |p| match p {
        Packet::RemoveActor(a) if a.entity_unique_id == id as i64 => Some(()),
        _ => None,
    })
    .await;
    assert!(run(summon).contains("Summoned"));
    let new_id = merchant(&mut viewer, "minecraft:villager_v2").await;
    assert_ne!(new_id, id);
    let new_row = row(&mut viewer, 70).await;
    assert_eq!(new_row.actor, first.actor);
    binding(&mut viewer, new_id, new_row).await;
    run("aimassist .Buyer clear");
    setting(&mut viewer, AimAssistAction::Clear).await;
    next(&mut viewer, |p| match p {
        Packet::CameraInstruction(s) if s.clear => Some(()),
        _ => None,
    })
    .await;
    viewer.send(activate(true)).await.unwrap();
    run("data merge entity @e[type=minecraft:villager,limit=1] {VillagerData:{level:4}}");
    next(&mut viewer, |p| match p {
        Packet::SetActorData(d)
            if d.entity_runtime_id == new_id
                && d.metadata.get(entity_data::TRADE_TIER) == Some(&MetadataValue::Int(3)) =>
        {
            Some(())
        }
        _ => None,
    })
    .await;
    viewer.send(Text::chat(".Buyer", "done")).await.unwrap();
    until_text(&mut viewer, "<.Buyer> done", no_assist).await;
    until_text(&mut witness, "<.Buyer> done", no_assist).await;
}

for_versions!(
    trading_assist_follows_merchant_lifetime,
    |server, protocol| {
        tokio::time::timeout(Duration::from_secs(24), exercise(&server, protocol))
            .await
            .unwrap();
    }
);
