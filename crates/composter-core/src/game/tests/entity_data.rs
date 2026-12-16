//! `entity_data` / `set_entity_data`: the typed Bukkit entity state reaches the core entities, the clients and the
//! saved records (not only the bridge's memory).

use super::*;
use crate::extension::CoreApi;
use crate::game::hanging::Decor;
use crate::session::{HangingAppearance, ProjectileKind};
use composter_nbt::{Compound, Tag};

fn setup() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "datafan", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    (g, c)
}

fn at() -> Position {
    Position { x: 6.5, y: -60.0, z: 6.5 }
}

fn enc(tag: Tag) -> String {
    let mut bytes = Vec::new();
    composter_nbt::write_network(&Tag::Compound(Compound::new().with("v", tag)), &mut bytes).unwrap();
    crate::game::structures::hex(&bytes)
}

fn dec(h: &str) -> Option<Tag> {
    if h.is_empty() {
        return None;
    }
    let bytes = crate::game::structures::unhex(h).unwrap();
    let mut input = bytes.as_slice();
    let Tag::Compound(mut c) = composter_nbt::read_network(&mut input, composter_nbt::Limits::default()).unwrap() else {
        panic!("compound root")
    };
    c.0.remove("v")
}

fn set(g: &mut Game, id: i32, key: &str, value: Tag) -> bool {
    g.ext_op("set_entity_data", &[id.to_string(), key.into(), enc(value)]).is_some()
}

fn get(g: &mut Game, id: i32, key: &str) -> Option<Tag> {
    let r = g.ext_op("entity_data", &[id.to_string(), key.into()]).expect("known entity");
    dec(r.first().map(String::as_str).unwrap_or(""))
}

#[test]
fn transient_panda_controls_modify_ai_and_metadata_not_persisted_extras() {
    use crate::session::ExtraValue;
    let (mut g, _client) = setup();
    let id = CoreApi::spawn_mob(&mut g, "minecraft:panda", at()).unwrap();
    for key in ["mcs:panda_rolling", "mcs:panda_sneezing", "mcs:panda_on_back", "mcs:panda_eating"] {
        assert!(set(&mut g, id, key, Tag::Byte(1)));
        assert_eq!(get(&mut g, id, key), Some(Tag::Byte(1)));
    }
    assert!(!g.panda_can_act(id));
    let pose = g.mobs[&id].appearance().pose;
    let field = |name| pose.extra.iter().flatten().find(|e| e.field == name).map(|e| e.value);
    assert_eq!(field("DATA_ID_FLAGS"), Some(ExtraValue::Byte(2 + 4 + 16)));
    assert_eq!(field("EAT_COUNTER"), Some(ExtraValue::Int(1)));
    g.mobs.get_mut(&id).unwrap().beh.fauna.panda.sneeze_counter = 12;
    assert!(set(&mut g, id, "mcs:panda_sneezing", Tag::Byte(0)));
    assert_eq!(g.mobs[&id].beh.fauna.panda.sneeze_counter, 0);
    g.mobs.get_mut(&id).unwrap().beh.fauna.panda.unhappy_counter = 27;
    assert!(!set(&mut g, id, "mcs:panda_unhappy_ticks", Tag::Int(0)));
    assert_eq!(get(&mut g, id, "mcs:panda_unhappy_ticks"), Some(Tag::Int(27)));
    assert!(set(&mut g, id, "MainGene", Tag::String("worried".into())));
    assert_eq!(get(&mut g, id, "mcs:panda_scared"), Some(Tag::Byte(0)));
    g.world.weather = crate::game::weather::Weather::new(composter_world::persist::WeatherState {
        clear_weather_time: 0, rain_time: 100_000, thunder_time: 100_000,
        raining: true, thundering: true,
    }, 1);
    assert_eq!(get(&mut g, id, "mcs:panda_scared"), Some(Tag::Byte(1)));
    assert!(!set(&mut g, id, "mcs:panda_scared", Tag::Byte(0)));
    assert!(!g.mobs[&id].common.extra.0.keys().any(|k| k.starts_with("mcs:panda_")));
    let cow = CoreApi::spawn_mob(&mut g, "minecraft:cow", at()).unwrap();
    assert!(!set(&mut g, cow, "mcs:panda_rolling", Tag::Byte(1)));
    assert_eq!(get(&mut g, cow, "mcs:panda_rolling"), None);
}

fn put_stand(g: &mut Game) -> i32 {
    let stand = crate::game::armor_stand::Stand::new(at(), 0.0);
    g.put_hanging(BlockPos::new(6, -60, 6), Face::Up, Decor::ArmorStand(Box::new(stand)))
}

#[test]
fn armor_stand_flags_change_the_simulated_stand_the_clients_and_the_saved_record() {
    let (mut g, mut c) = setup();
    let id = put_stand(&mut g);
    step(&mut g);
    c.drain();
    for key in ["Small", "ShowArms", "NoBasePlate", "Marker", "Invisible"] {
        assert_eq!(get(&mut g, id, key), Some(Tag::Byte(0)), "{key} default");
        assert!(set(&mut g, id, key, Tag::Byte(1)), "{key}");
        assert_eq!(get(&mut g, id, key), Some(Tag::Byte(1)), "{key} read back");
    }
    assert!(set(&mut g, id, "DisabledSlots", Tag::Int(0x0101)));
    let pose = Compound::new().with("Head", Tag::List(vec![Tag::Float(10.0), Tag::Float(20.0), Tag::Float(30.0)]));
    assert!(set(&mut g, id, "Pose", Tag::Compound(pose)));
    let stand = g.hangings[&id].stand().unwrap();
    assert!(stand.small && stand.show_arms && stand.no_base_plate && stand.marker && stand.invisible);
    assert_eq!(stand.disabled_slots, 0x0101);
    assert_eq!(stand.pose[0], [10.0, 20.0, 30.0]);
    // Observers get the new look.
    step(&mut g);
    let seen = c.drain();
    assert!(
        seen.iter().any(|u| matches!(u, ViewUpdate::HangingUpdate { hanging, .. } if matches!(&hanging.kind, HangingAppearance::ArmorStand(s) if s.small && s.marker && s.pose[0] == [10.0, 20.0, 30.0]))),
        "{seen:?}"
    );
    // The saved record carries it.
    let record = g.hangings[&id].to_record();
    let composter_world::EntityData::ArmorStand(data) = &record.data else { panic!("a stand record") };
    assert!(data.small && data.marker && data.show_arms && data.no_base_plate && data.invisible);
    assert_eq!(data.disabled_slots, 0x0101);
    assert_eq!(data.pose[0], [10.0, 20.0, 30.0]);
    // A bad value is refused and changes nothing.
    assert!(!set(&mut g, id, "Small", Tag::String("x".into())));
}

#[test]
fn untyped_keys_are_saved_with_the_entity_record() {
    let (mut g, _c) = setup();
    let id = CoreApi::spawn_mob(&mut g, "minecraft:fox", at()).expect("a fox");
    assert!(set(&mut g, id, "Type", Tag::String("snow".into())));
    assert!(set(&mut g, id, "Crouching", Tag::Byte(1)));
    assert!(set(&mut g, id, "Wave", Tag::Int(3)));
    assert_eq!(get(&mut g, id, "Type"), Some(Tag::String("snow".into())));
    let mut keys = g.ext_op("entity_data_keys", &[id.to_string()]).unwrap();
    keys.sort();
    assert!(keys.contains(&"Type".to_owned()) && keys.contains(&"Wave".to_owned()), "{keys:?}");
    let record = g.record_with_riders(id).expect("a record");
    assert_eq!(record.common.extra.get("Type"), Some(&Tag::String("snow".into())));
    assert_eq!(record.common.extra.get("Crouching"), Some(&Tag::Byte(1)));
    // An empty value removes the key again.
    assert!(g.ext_op("set_entity_data", &[id.to_string(), "Wave".into(), String::new()]).is_some());
    assert_eq!(get(&mut g, id, "Wave"), None);
    // Unknown entities are refused.
    assert!(g.ext_op("entity_data", &["999999".into(), "Wave".into()]).is_none());
}

#[test]
fn arrow_firework_and_cloud_state_lives_in_the_simulation() {
    let (mut g, _c) = setup();
    let arrow = CoreApi::spawn_arrow(&mut g, at(), [0.0, 1.0, 0.0], 1.0, 0.0, false).expect("an arrow");
    assert_eq!(get(&mut g, arrow, "damage"), Some(Tag::Double(2.0)));
    assert!(set(&mut g, arrow, "damage", Tag::Double(7.5)));
    assert!(set(&mut g, arrow, "pickup", Tag::Byte(2)));
    assert!(set(&mut g, arrow, "crit", Tag::Byte(1)));
    assert!(set(&mut g, arrow, "PierceLevel", Tag::Byte(3)));
    assert!(!set(&mut g, arrow, "pickup", Tag::Byte(9)));
    let shot = g.projectiles[&arrow].shot.as_ref().unwrap();
    assert_eq!(shot.base_damage, 7.5);
    assert!(shot.crit);
    assert_eq!(shot.pierce, 3);
    assert_eq!(get(&mut g, arrow, "pickup"), Some(Tag::Byte(2)));

    let rocket = g.spawn_firework(0, stack("minecraft:firework_rocket", 1), at(), None, true);
    assert!(set(&mut g, rocket, "LifeTime", Tag::Int(77)));
    assert!(set(&mut g, rocket, "Life", Tag::Int(5)));
    let fw = g.projectiles[&rocket].firework.as_ref().unwrap();
    assert_eq!((fw.life, fw.lifetime), (5, 77));
    assert_eq!(g.projectiles[&rocket].kind, ProjectileKind::Firework);

    let cloud = g.spawn_effect_cloud(at(), 3.0, 600, -0.005, Vec::new());
    assert!(set(&mut g, cloud, "Radius", Tag::Float(5.0)));
    assert!(set(&mut g, cloud, "Duration", Tag::Int(200)));
    assert!(set(&mut g, cloud, "WaitTime", Tag::Int(4)));
    assert!(set(&mut g, cloud, "Color", Tag::Int(0x00FF00)));
    let c = g.clouds.iter().find(|c| c.id == cloud).unwrap();
    assert_eq!((c.radius, c.duration, c.wait, c.color), (5.0, 200, 4, 0x00FF00));
    assert_eq!(get(&mut g, cloud, "Radius"), Some(Tag::Float(5.0)));
}

#[test]
fn cloud_reapplication_duration_and_radius_use_the_live_fields() {
    let (mut g, player) = setup();
    let index = index_of(&g, &player);
    let at = g.players[index].position;
    let id = g.spawn_empty_cloud(at).unwrap();
    assert_eq!(get(&mut g, id, "Duration"), Some(Tag::Int(-1)));
    assert_eq!(get(&mut g, id, "WaitTime"), Some(Tag::Int(20)));
    assert!(set(&mut g, id, "WaitTime", Tag::Int(0)));
    assert!(set(&mut g, id, "Duration", Tag::Int(100)));
    assert!(set(&mut g, id, "DurationOnUse", Tag::Int(-4)));
    assert!(set(&mut g, id, "RadiusOnUse", Tag::Float(-0.25)));
    assert!(set(&mut g, id, "ReapplicationDelay", Tag::Int(10)));
    assert!(set(&mut g, id, "potion_contents", Tag::Compound(Compound::new().with("potion", "minecraft:swiftness"))));
    assert!(!set(&mut g, id, "RadiusOnUse", Tag::Float(f32::NAN)));
    for _ in 0..5 { g.tick_clouds(); }
    assert_eq!(get(&mut g, id, "Radius"), Some(Tag::Float(2.75)));
    assert_eq!(get(&mut g, id, "Duration"), Some(Tag::Int(96)));
    assert!(!g.players[index].effects.is_empty());
    // Changing the delay doesn't retroactively change a target's current deadline.
    assert!(set(&mut g, id, "ReapplicationDelay", Tag::Int(5)));
    for _ in 0..5 { g.tick_clouds(); }
    assert_eq!(get(&mut g, id, "Duration"), Some(Tag::Int(96)));
    for _ in 0..10 { g.tick_clouds(); }
    assert_eq!(get(&mut g, id, "Duration"), Some(Tag::Int(88)));
    assert!(set(&mut g, id, "Duration", Tag::Int(-1)));
    for _ in 0..5 { g.tick_clouds(); }
    assert_eq!(get(&mut g, id, "Duration"), Some(Tag::Int(-1)));
    assert!(set(&mut g, id, "RadiusOnUse", Tag::Float(-4.0)));
    for _ in 0..5 { g.tick_clouds(); }
    assert!(g.clouds.is_empty());
}

#[test]
fn cloud_callbacks_keep_edits_even_on_cancel_and_never_resurrect_removed_clouds() {
    let (mut g, player) = setup();
    let at = g.players[index_of(&g, &player)].position;
    let cloud = g.spawn_empty_cloud(at).unwrap();
    assert!(set(&mut g, cloud, "WaitTime", Tag::Int(0)));
    assert!(set(&mut g, cloud, "potion_contents", Tag::string("minecraft:swiftness")));
    let mut first = true;
    let (ext, _log) = script(move |api, e| {
        if let Event::Occurrence { kind: "area_effect_cloud_apply", cancelled, .. } = e {
            if first {
                first = false;
                *cancelled = true;
                api.ext_op("set_entity_data", &[cloud.to_string(), "Radius".into(), enc(Tag::Float(4.25))]).unwrap();
            } else {
                assert!(api.remove_entity(cloud));
            }
        }
    });
    g.set_extension(Some(Box::new(ext)));
    g.start_extension();
    for _ in 0..5 { g.tick_clouds(); }
    assert_eq!(get(&mut g, cloud, "Radius"), Some(Tag::Float(4.25)));
    for _ in 0..5 { g.tick_clouds(); }
    assert!(g.clouds.is_empty());
    assert!(g.players[index_of(&g, &player)].effects.is_empty());
}

#[test]
fn cloud_particle_metadata_tracks_colour_waiting_and_restored_options() {
    let (mut g, _c) = setup();
    let id = g.spawn_empty_cloud(at()).unwrap();
    let uuid = g.clouds[0].uuid.to_string();
    assert!(set(&mut g, id, "Color", Tag::Int(0x102030)));
    let initial = g.clouds[0].visual();
    assert_eq!(initial.particle_options, [0xff, 0x10, 0x20, 0x30]);
    assert!(initial.waiting);
    for _ in 0..20 { g.tick_clouds(); }
    assert!(!g.clouds[0].visual().waiting);
    let change = |g: &mut Game, uuid: &str, particle: &str, options: &str| {
        g.ext_op("cloud_particle", &[id.to_string(), uuid.into(), particle.into(), options.into()])
    };
    assert!(change(&mut g, &Uuid::nil().to_string(), "flame", "").is_none());
    assert!(change(&mut g, &uuid, "dust", "{color:42,scale:0f}").is_none());
    assert_eq!(g.clouds[0].visual().particle_options, initial.particle_options);
    change(&mut g, &uuid, "dust", "{color:42,scale:1.5f}").unwrap();
    let dust = g.clouds[0].visual();
    assert_eq!(dust.particle_id, composter_data::particles::find("dust").unwrap().id);
    // DustParticleOptions writes the supplied RGB int verbatim (unlike [r,g,b] floats).
    assert_eq!(dust.particle_options, [0, 0, 0, 42, 0x3f, 0xc0, 0, 0]);
    let record = g.clouds.pop().unwrap().to_record();
    g.restore_cloud(record).unwrap();
    assert_eq!(g.clouds[0].visual(), dust);
}
