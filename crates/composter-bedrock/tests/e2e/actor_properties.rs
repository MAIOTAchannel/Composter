use super::*;
use composter_bedrock_protocol::packets::{
    ChangeMobProperty, OverrideUpdate, PlayerUpdateEntityOverrides,
};
use composter_core::extension::{CoreApi, Extension};
use composter_core::session::{ChickenVariant, MobDisplayOverride as Display};
use std::sync::mpsc::{Receiver, Sender, channel};

// Commands to the test extension come from the host, not from either player.
struct Visuals(Receiver<(i32, Display)>);

impl Extension for Visuals {
    fn on_tick(&mut self, api: &mut dyn CoreApi) {
        if let Ok((id, change)) = self.0.try_recv() {
            let keeper = offline_uuid(".Keeper");
            let accepted = api.override_mob_display(keeper, id, change);
            api.send_message(keeper, if accepted { "accepted" } else { "rejected" });
        }
    }
}

async fn actor(client: &mut BedrockClient, name: &str) -> (i64, Vec<(u32, i32)>) {
    tokio::time::timeout(
        Duration::from_secs(3),
        client.recv_until(|p| match p {
            Packet::AddActor(a) if a.entity_type == name => {
                Some((a.entity_unique_id, a.properties.ints.clone()))
            }
            _ => None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("no spawn for {name}"))
    .unwrap()
}

async fn property(client: &mut BedrockClient, id: i64) -> ChangeMobProperty {
    tokio::time::timeout(
        Duration::from_secs(3),
        client.recv_until(|p| match p {
            Packet::ChangeMobProperty(change) if change.entity_unique_id == id => {
                Some(change.clone())
            }
            Packet::PlayerUpdateEntityOverrides(p) => panic!("unexpected private change: {p:?}"),
            _ => None,
        }),
    )
    .await
    .unwrap_or_else(|_| panic!("no property update for {id}"))
    .unwrap()
}

async fn barrier(client: &mut BedrockClient, marker: &str) {
    until_text(client, marker, |p| {
        assert!(
            !matches!(
                p,
                Packet::ChangeMobProperty(_) | Packet::PlayerUpdateEntityOverrides(_)
            ),
            "unexpected property: {p:?}"
        );
    })
    .await;
}

async fn overlay(
    client: &mut BedrockClient,
    tx: &Sender<(i32, Display)>,
    id: i64,
    change: Display,
    op: OverrideUpdate,
) {
    tx.send((id as i32, change)).unwrap();
    let result = client
        .recv_until(|p| match p {
            Packet::PlayerUpdateEntityOverrides(p) => Some(p.clone()),
            Packet::ChangeMobProperty(p) => panic!("unexpected live property: {p:?}"),
            _ if text_of(p) == Some("rejected") => panic!("overlay rejected"),
            _ => None,
        })
        .await
        .unwrap();
    assert_eq!(
        result,
        PlayerUpdateEntityOverrides {
            entity_unique_id: id,
            property_index: 0,
            update: op
        }
    );
}

fn declarations(client: &BedrockClient, version: u32) {
    use composter_nbt::{Compound, Tag};
    use std::collections::BTreeMap;

    let mut schemas = BTreeMap::new();
    for definition in &client.actor_definitions {
        let name = definition.get_str("type").expect("actor name");
        let Some(Tag::List(entries)) = definition.get("properties") else {
            panic!("no properties for {name}");
        };
        let fields: Vec<&Compound> = entries
            .iter()
            .map(|field| {
                let Tag::Compound(data) = field else {
                    panic!("non-compound field")
                };
                assert!(data.get_str("name").unwrap().starts_with("minecraft:"));
                match data.get_i32("type") {
                    Some(0) => assert_eq!(
                        (data.get_i32("min"), data.get_i32("max")),
                        (Some(0), Some(6))
                    ),
                    Some(2) => assert_eq!(data.len(), 2),
                    Some(3) => assert!(matches!(data.get("enum"), Some(Tag::List(choices)) if
                    !choices.is_empty() && choices.iter().all(|v| matches!(v, Tag::String(_))))),
                    other => panic!("unknown synced type {other:?}"),
                }
                data
            })
            .collect();
        assert!(
            schemas.insert(name, fields).is_none(),
            "duplicate definition"
        );
    }
    let newer = version == V2259;
    assert_eq!(schemas.len(), if newer { 14 } else { 13 });
    assert_eq!(schemas.contains_key("minecraft:frostbite"), newer);
    assert_eq!(schemas["minecraft:bee"][0].get_i32("type"), Some(2));
    assert_eq!(
        schemas["minecraft:chicken"][0].get_str("name"),
        Some("minecraft:climate_variant")
    );
    assert_eq!(
        schemas["minecraft:creaking"][1].get_str("name"),
        Some("minecraft:creaking_state")
    );
    assert_eq!(
        schemas["minecraft:copper_golem"]
            .iter()
            .map(|f| f.get_str("name").unwrap())
            .collect::<Vec<_>>(),
        [
            "minecraft:oxidation_level",
            "minecraft:chest_interaction",
            "minecraft:has_flower"
        ]
    );
    let Some(Tag::List(variants)) = schemas["minecraft:sulfur_cube"][0].get("enum") else {
        unreachable!()
    };
    assert_eq!(variants.len(), if newer { 14 } else { 13 });
    assert_eq!(
        variants.last().unwrap().as_str(),
        Some(if newer { "cold" } else { "hot" })
    );
}

async fn exercise(protocol: u32) {
    let (tx, rx) = channel();
    let server = start_with_test_extension(Box::new(Visuals(rx))).await;
    let (mut a, _) = server.join(protocol, "Keeper").await;
    let (mut b, _) = server.join(protocol, "Witness").await;
    declarations(&a, protocol);
    assert_eq!(a.actor_definitions, b.actor_definitions);
    let mask = Display::BeeNectar(Some(false));
    let cold = Display::ChickenClimate(Some(ChickenVariant::Cold));
    tx.send((-1, mask)).unwrap();
    barrier(&mut a, "rejected").await;
    let run = |line: &str| {
        server
            .core
            .rcon_command(line.to_owned())
            .expect("core command")
    };
    assert!(run("summon minecraft:bee 2 -60 1 {NoAI:1b,HasNectar:0b}").contains("Summoned"));
    let (id, props) = actor(&mut a, "minecraft:bee").await;
    assert_eq!(props, vec![(0, 0)]);
    assert_eq!(actor(&mut b, "minecraft:bee").await, (id, props));
    tx.send((id as i32, cold)).unwrap();
    barrier(&mut a, "rejected").await;
    // Sending either clientbound packet in reverse must not modify or relay a property.
    a.send(ChangeMobProperty {
        entity_unique_id: id,
        property: "minecraft:has_nectar".into(),
        bool_value: true,
        ..Default::default()
    })
    .await
    .unwrap();
    a.send(PlayerUpdateEntityOverrides {
        entity_unique_id: id,
        property_index: 0,
        update: OverrideUpdate::Int(1),
    })
    .await
    .unwrap();
    a.send(Text::chat(".Keeper", "ping")).await.unwrap();
    barrier(&mut a, "<.Keeper> ping").await;
    barrier(&mut b, "<.Keeper> ping").await;
    assert!(run("data get entity @e[type=minecraft:bee,limit=1] HasNectar").ends_with("0b"));
    assert!(
        run("data merge entity @e[type=minecraft:bee,limit=1] {HasNectar:2b}")
            .contains("cannot be modified")
    );
    assert!(run("summon minecraft:cow 2 -60 1 {HasNectar:1b}").contains("cannot be set"));
    overlay(&mut a, &tx, id, mask, OverrideUpdate::Int(0)).await;
    barrier(&mut a, "accepted").await;
    tx.send((id as i32, mask)).unwrap();
    barrier(&mut a, "accepted").await; // no duplicate
    run("data merge entity @e[type=minecraft:bee,limit=1] {HasNectar:1b}");
    let nectar = property(&mut b, id).await;
    assert_eq!(nectar.property, "minecraft:has_nectar");
    assert!(nectar.bool_value);
    // The base changed while hidden. Only the other client saw that update.
    overlay(
        &mut a,
        &tx,
        id,
        Display::BeeNectar(None),
        OverrideUpdate::Remove,
    )
    .await;
    assert_eq!(property(&mut a, id).await, nectar);
    barrier(&mut a, "accepted").await;
    overlay(&mut a, &tx, id, mask, OverrideUpdate::Int(0)).await;
    barrier(&mut a, "accepted").await;
    overlay(&mut a, &tx, id, Display::Clear, OverrideUpdate::Clear).await;
    assert_eq!(property(&mut a, id).await, nectar);
    barrier(&mut a, "accepted").await;
    b.send(Text::chat(".Witness", "sync")).await.unwrap();
    barrier(&mut b, "<.Witness> sync").await;
    overlay(&mut a, &tx, id, mask, OverrideUpdate::Int(0)).await;
    barrier(&mut a, "accepted").await;
    run("kill @e[type=minecraft:bee]");
    let mut cleared = false;
    a.recv_until(|p| match p {
        Packet::PlayerUpdateEntityOverrides(change) if change.entity_unique_id == id => {
            assert_eq!(change.update, OverrideUpdate::Clear);
            cleared = true;
            None
        }
        Packet::RemoveActor(removal) if removal.entity_unique_id == id => {
            assert!(cleared, "overlay must retire before actor removal");
            Some(())
        }
        _ => None,
    })
    .await
    .unwrap();
    tx.send((id as i32, mask)).unwrap();
    barrier(&mut a, "rejected").await;

    assert!(
        run("summon minecraft:chicken 2 -60 1 {NoAI:1b,variant:\"minecraft:warm\"}")
            .contains("Summoned")
    );
    let (chicken, climate) = actor(&mut a, "minecraft:chicken").await;
    assert_eq!(climate, vec![(0, 1), (1, 0)]);
    overlay(&mut a, &tx, chicken, cold, OverrideUpdate::Int(2)).await;
    barrier(&mut a, "accepted").await;
    run("data merge entity @e[type=minecraft:chicken,limit=1] {sound_variant:\"minecraft:picky\"}");
    let sound = property(&mut a, chicken).await;
    assert_eq!(sound.property, "minecraft:sound_variant");
    assert_eq!(sound.string_value, "picky");
    overlay(&mut a, &tx, chicken, Display::Clear, OverrideUpdate::Clear).await;
    let restored = property(&mut a, chicken).await;
    assert_eq!(restored.property, "minecraft:climate_variant");
    assert_eq!(restored.string_value, "warm");
    barrier(&mut a, "accepted").await;
    run("data merge entity @e[type=minecraft:chicken,limit=1] {variant:\"minecraft:cold\"}");
    assert_eq!(property(&mut a, chicken).await.string_value, "cold");

    assert!(
        run("summon minecraft:copper_golem 3 -60 2 {NoAI:1b,weather_state:\"weathered\"}")
            .contains("Summoned")
    );
    let (golem, values) = actor(&mut a, "minecraft:copper_golem").await;
    assert_eq!(values, vec![(0, 2), (1, 0)]);
    run("data merge entity @e[type=minecraft:copper_golem,limit=1] {weather_state:\"oxidized\"}");
    assert_eq!(property(&mut a, golem).await.string_value, "oxidized");
    tx.send((golem as i32, mask)).unwrap();
    barrier(&mut a, "rejected").await;

    assert!(
        run("summon minecraft:armadillo 2 -60 2 {NoAI:1b,state:\"scared\"}").contains("Summoned")
    );
    let (armadillo, rolled) = actor(&mut a, "minecraft:armadillo").await;
    assert_eq!(rolled, vec![(0, 1)]);
    run("data merge entity @e[type=minecraft:armadillo,limit=1] {state:\"unrolling\"}");
    let state = property(&mut a, armadillo).await;
    assert_eq!(state.property, "minecraft:armadillo_state");
    assert_eq!(state.string_value, "rolled_up_unrolling");
    assert!(run("summon minecraft:creaking 1 -60 2 {NoAI:1b}").contains("Summoned"));
    let (_, values) = actor(&mut a, "minecraft:creaking").await;
    assert_eq!(values, vec![(1, 0)]);
    assert!(run("summon minecraft:zombie_nautilus 3 -60 4 {NoAI:1b}").contains("Summoned"));
    let (_, variant) = actor(&mut a, "minecraft:zombie_nautilus").await;
    assert_eq!(variant, vec![(0, 0)]);
    for (species, first, index, next, expected) in [
        ("cat", "royal", 1, "classic", "default"),
        ("wolf", "angry", 4, "cute", "cute"),
        ("cow", "moody", 1, "classic", "default"),
        ("pig", "mini", 2, "big", "big"),
    ] {
        let farm = matches!(species, "cow" | "pig");
        let variant = if farm {
            ",variant:\"minecraft:cold\""
        } else {
            ""
        };
        assert!(run(&format!(
            "summon minecraft:{species} 2 -60 1 {{NoAI:1b,sound_variant:\"minecraft:{first}\"{variant}}}"
        )).contains("Summoned"));
        let (id, fields) = actor(&mut a, &format!("minecraft:{species}")).await;
        if farm {
            assert_eq!(fields, vec![(0, 2), (1, index)]);
            run(&format!(
                "data merge entity @e[type=minecraft:{species},limit=1] {{variant:\"minecraft:warm\"}}"
            ));
            assert_eq!(property(&mut a, id).await.string_value, "warm");
        } else {
            assert_eq!(fields, vec![(0, index)]);
        }
        run(&format!(
            "data merge entity @e[type=minecraft:{species},limit=1] {{sound_variant:\"minecraft:{next}\"}}"
        ));
        let sound = property(&mut a, id).await;
        assert_eq!(sound.property, "minecraft:sound_variant");
        assert_eq!(sound.string_value, expected);
    }
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actor_properties_2225() {
    tokio::time::timeout(Duration::from_secs(16), exercise(V2225))
        .await
        .expect("2225 property lifecycle");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actor_properties_2259() {
    tokio::time::timeout(Duration::from_secs(16), exercise(V2259))
        .await
        .expect("2259 property lifecycle");
}
