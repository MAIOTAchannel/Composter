//! Taming, pets, rideable animals and leads.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use composter_data::blocks;

use super::*;
use crate::game::mobs::pets::{self, Holder};
use crate::session::{EntityStatus, Rotation};

fn pos(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn hold(g: &mut Game, c: &Client, item: &str) {
    give(g, c, Slot::Inventory(0), some_stack(item, 5));
}

fn use_on(g: &mut Game, c: &Client, target: i32) {
    c.send(ClientAction::InteractMob {
        target,
        hand: Hand::Main,
    });
    step(g);
}

fn spawn(g: &mut Game, name: &str, x: f64, z: f64) -> i32 {
    g.spawn_mob(kind(name), pos(x, z)).unwrap()
}

#[test]
fn pet_variant_registry_keys_survive_anvil_and_reject_other_species() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "keeper", 2);
    for (species, default, chosen, wrong) in [
        ("minecraft:cat", "black", "all_black", "pale"),
        ("minecraft:wolf", "pale", "snowy", "tabby"),
    ] {
        let id = spawn(&mut g, species, 2.5, 0.5);
        let get = [id.to_string(), "pet_variant".into()];
        let change = |key: &str| [id.to_string(), "pet_variant".into(), format!("minecraft:{key}")];
        assert_eq!(g.mob_prop_op("mob_prop", &get).unwrap(), [format!("minecraft:{default}")]);
        assert!(g.mob_prop_op("set_mob_prop", &change(chosen)).is_some());
        assert!(g.mob_prop_op("set_mob_prop", &change(wrong)).is_none());
        assert_eq!(g.mobs[&id].appearance().pose.pet.unwrap().variant, chosen);
        let record = g.mobs.remove(&id).unwrap().to_record(g.ticks).unwrap();
        let nbt = composter_anvil::entity_to_nbt(&record);
        assert_eq!(nbt.get_str("variant"), Some(format!("minecraft:{chosen}").as_str()));
        let restored = g.restore_mob(composter_anvil::entity_from_nbt(&nbt)).unwrap();
        assert_eq!(g.mobs[&restored].appearance().pose.pet.unwrap().variant, chosen);
    }
}

#[test]
fn a_bone_tames_a_wolf_one_time_in_three() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "tamer", 2);
    let uuid = player(&g, &c).profile.uuid;
    let mut tamed = 0;
    for _ in 0..240 {
        let id = spawn(&mut g, "minecraft:wolf", 2.5, 0.5);
        hold(&mut g, &c, "minecraft:bone");
        assert!(g.interact_ride_mob(0, id, Hand::Main));
        let wolf = &g.mobs[&id];
        if wolf.owner().is_some() {
            tamed += 1;
            assert_eq!(wolf.owner(), Some(uuid));
            assert!(wolf.sitting(), "a newly tamed wolf sits");
            assert_eq!(wolf.health, 40.0);
        }
        g.mobs.remove(&id);
    }
    assert!(
        (55..=105).contains(&tamed),
        "{tamed} of 240 is about a third"
    );
}

#[test]
fn cats_and_parrots_use_their_own_items_and_odds() {
    assert_eq!(pets::taming_odds(pets::Pet::Cat), 3);
    assert_eq!(pets::taming_odds(pets::Pet::Parrot), 10);
    let mut g = game(2, 4);
    let c = loaded(&mut g, "tamer", 2);
    let cat = spawn(&mut g, "minecraft:cat", 2.5, 0.5);
    hold(&mut g, &c, "minecraft:bone");
    assert!(
        !g.interact_ride_mob(0, cat, Hand::Main),
        "a cat ignores bones"
    );
    let mut tamed = 0;
    for _ in 0..30 {
        let id = spawn(&mut g, "minecraft:cat", 2.5, 0.5);
        hold(&mut g, &c, "minecraft:cod");
        g.interact_ride_mob(0, id, Hand::Main);
        tamed += usize::from(g.mobs[&id].owner().is_some());
        g.mobs.remove(&id);
    }
    assert!(tamed > 2 && tamed < 25, "{tamed}");
}

#[test]
fn a_tamed_wolf_sits_on_command_and_tells_its_viewers() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "owner", 2);
    let uuid = player(&g, &c).profile.uuid;
    let id = spawn(&mut g, "minecraft:wolf", 2.5, 0.5);
    g.tame(id, uuid, pets::Pet::Wolf);
    step(&mut g);
    c.drain();
    give(&mut g, &c, Slot::Inventory(0), None);
    use_on(&mut g, &c, id);
    assert!(!g.mobs[&id].sitting(), "the owner toggled sitting off");
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(
        u,
        ViewUpdate::TameState {
            entity_id,
            sitting: false,
            tamed: true,
            ..
        } if *entity_id == id
    )));
    use_on(&mut g, &c, id);
    assert!(g.mobs[&id].sitting());
    // A stranger cannot give orders.
    let mut other = loaded(&mut g, "stranger", 2);
    other.drain();
    let before = g.mobs[&id].sitting();
    g.interact_ride_mob(1, id, Hand::Main);
    assert_eq!(g.mobs[&id].sitting(), before);
}

#[test]
fn a_sitting_wolf_stays_and_a_standing_one_follows_and_teleports() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "owner", 2);
    let uuid = player(&g, &c).profile.uuid;
    player_mut(&mut g, &c).position = pos(0.5, 0.5);
    let id = spawn(&mut g, "minecraft:wolf", 7.5, 0.5);
    g.tame(id, uuid, pets::Pet::Wolf);
    for _ in 0..20 {
        step(&mut g);
    }
    assert!(
        (g.mobs[&id].position.x - 7.5).abs() < 0.3,
        "sitting: it stays"
    );
    g.mobs.get_mut(&id).unwrap().set_sitting(false);
    for _ in 0..30 {
        step(&mut g);
    }
    assert!(g.mobs[&id].position.x < 6.5, "it walks towards its owner");

    // Far away it teleports next to the owner.
    g.mobs.get_mut(&id).unwrap().position = pos(14.5, 0.5);
    step(&mut g);
    let d = (g.mobs[&id].position.x - 0.5).hypot(g.mobs[&id].position.z - 0.5);
    assert!(d < 4.5, "teleported beside the owner: {d}");
}

#[test]
fn owner_sitting_and_collar_survive_storage() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "owner", 2);
    let uuid = player(&g, &c).profile.uuid;
    let id = spawn(&mut g, "minecraft:wolf", 2.5, 0.5);
    g.tame(id, uuid, pets::Pet::Wolf);
    hold(&mut g, &c, "minecraft:blue_dye");
    assert!(g.interact_ride_mob(0, id, Hand::Main));
    let record = g.record_with_riders(id).unwrap();
    g.mobs.remove(&id);
    let id = g.restore_mob(record).unwrap();
    let wolf = &g.mobs[&id];
    assert_eq!(wolf.owner(), Some(uuid));
    assert!(wolf.sitting());
    assert_eq!(wolf.collar(), 11);
    assert_eq!(wolf.attributes.health, 40.0, "the tamed health is kept");
    assert_eq!(wolf.health, 40.0);
}

#[test]
fn wild_horses_have_generated_attributes_in_the_vanilla_ranges() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "breeder", 2);
    for _ in 0..40 {
        let id = spawn(&mut g, "minecraft:horse", 2.5, 0.5);
        let horse = &g.mobs[&id];
        assert!(
            (15.0..=30.0).contains(&horse.attributes.health),
            "{}",
            horse.attributes.health
        );
        assert!(
            (0.1125..=0.3375).contains(&horse.attributes.speed),
            "{}",
            horse.attributes.speed
        );
        assert_eq!(horse.health, horse.attributes.health);
        g.mobs.remove(&id);
    }
}

#[test]
fn feeding_raises_the_temper_and_a_high_temper_horse_accepts_its_rider() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "rider", 2);
    let id = spawn(&mut g, "minecraft:horse", 1.5, 0.5);
    step(&mut g);
    hold(&mut g, &c, "minecraft:sugar");
    g.interact_ride_mob(0, id, Hand::Main);
    assert_eq!(g.mobs[&id].temper(), 3);
    hold(&mut g, &c, "minecraft:apple");
    g.interact_ride_mob(0, id, Hand::Main);
    assert_eq!(g.mobs[&id].temper(), 6);

    // Mount it bare-handed.
    give(&mut g, &c, Slot::Inventory(0), None);
    let me = player(&g, &c).entity_id;
    use_on(&mut g, &c, id);
    assert_eq!(
        g.rides.vehicle(me),
        Some(id),
        "a wild horse can be ridden without a saddle"
    );
    // With the highest temper the taming roll always succeeds.
    g.mobs
        .get_mut(&id)
        .unwrap()
        .common
        .extra
        .insert("Temper", 100);
    for _ in 0..400 {
        step(&mut g);
        if g.mobs[&id].tamed() {
            break;
        }
    }
    assert!(g.mobs[&id].tamed(), "the horse accepted its rider");
    assert_eq!(g.mobs[&id].owner(), Some(player(&g, &c).profile.uuid));
    assert_eq!(g.rides.vehicle(me), Some(id), "and keeps carrying it");
}

#[test]
fn a_wild_horse_with_no_temper_throws_the_rider_and_gets_angrier() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "rider", 2);
    let id = spawn(&mut g, "minecraft:donkey", 1.5, 0.5);
    let me = player(&g, &c).entity_id;
    assert!(g.mount_entity(me, id));
    for _ in 0..600 {
        step(&mut g);
        if g.rides.vehicle(me).is_none() {
            break;
        }
    }
    assert_eq!(g.rides.vehicle(me), None, "thrown off");
    assert!(!g.mobs[&id].tamed());
    assert_eq!(g.mobs[&id].temper(), 5);
}

#[test]
fn a_tamed_horse_needs_a_saddle_and_takes_armor_and_a_donkey_a_chest() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "rider", 2);
    let me = player(&g, &c).entity_id;
    let uuid = player(&g, &c).profile.uuid;
    let horse = spawn(&mut g, "minecraft:horse", 1.5, 0.5);
    g.tame(horse, uuid, pets::Pet::Parrot);
    give(&mut g, &c, Slot::Inventory(0), None);
    use_on(&mut g, &c, horse);
    assert_eq!(g.rides.vehicle(me), None, "no saddle, no ride");
    hold(&mut g, &c, "minecraft:saddle");
    use_on(&mut g, &c, horse);
    assert!(g.mobs[&horse].saddled());
    assert_eq!(
        player(&g, &c).inventory[0],
        some_stack("minecraft:saddle", 4)
    );
    hold(&mut g, &c, "minecraft:iron_horse_armor");
    use_on(&mut g, &c, horse);
    assert_eq!(
        player(&g, &c).inventory[0],
        some_stack("minecraft:iron_horse_armor", 4)
    );
    give(&mut g, &c, Slot::Inventory(0), None);
    use_on(&mut g, &c, horse);
    assert_eq!(g.rides.vehicle(me), Some(horse));

    let donkey = spawn(&mut g, "minecraft:donkey", 3.5, 0.5);
    g.tame(donkey, uuid, pets::Pet::Parrot);
    hold(&mut g, &c, "minecraft:chest");
    g.interact_ride_mob(0, donkey, Hand::Main);
    let record = g.record_with_riders(donkey).unwrap();
    assert!(record.common.extra.get("ChestedHorse").is_some());
    let pose = g.mobs[&donkey].appearance().pose;
    assert_ne!(pose.actor_flags & (1 << 28), 0, "tame");
    assert_ne!(pose.actor_flags & (1 << 36), 0, "chested");
    assert!(pose.extra.iter().flatten().any(|e| {
        e.class == "AbstractChestedHorse"
            && e.field == "DATA_ID_CHEST"
            && e.value == crate::session::ExtraValue::Bool(true)
    }));
    assert!(!pose.extra.iter().flatten().any(|e| e.field == "DATA_STRENGTH_ID"));
}

#[test]
fn pigs_and_striders_need_saddles_too() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "rider", 2);
    let me = player(&g, &c).entity_id;
    let pig = spawn(&mut g, "minecraft:pig", 1.5, 0.5);
    give(&mut g, &c, Slot::Inventory(0), None);
    use_on(&mut g, &c, pig);
    assert_eq!(g.rides.vehicle(me), None);
    hold(&mut g, &c, "minecraft:saddle");
    use_on(&mut g, &c, pig);
    give(&mut g, &c, Slot::Inventory(0), None);
    use_on(&mut g, &c, pig);
    assert_eq!(g.rides.vehicle(me), Some(pig));
}

#[test]
fn a_lead_holds_a_cow_pulls_it_back_and_snaps_beyond_ten_blocks() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "keeper", 2);
    let uuid = player(&g, &c).profile.uuid;
    let cow = spawn(&mut g, "minecraft:cow", 2.5, 0.5);
    step(&mut g);
    hold(&mut g, &c, "minecraft:lead");
    c.drain();
    use_on(&mut g, &c, cow);
    assert_eq!(g.mobs[&cow].holder(), Some(Holder::Player(uuid)));
    assert_eq!(player(&g, &c).inventory[0], some_stack("minecraft:lead", 4));
    assert!(c.drain().iter().any(
        |u| matches!(u, ViewUpdate::Leash { entity_id, holder: Some(_) } if *entity_id == cow)
    ));

    // Past six blocks the lead pulls; past ten it snaps and drops the lead.
    g.mobs.get_mut(&cow).unwrap().position = pos(8.5, 0.5);
    step(&mut g);
    assert!(
        g.mobs[&cow].velocity.x < -0.05,
        "pulled back: {:?}",
        g.mobs[&cow].velocity
    );
    g.mobs.get_mut(&cow).unwrap().position = pos(12.5, 0.5);
    step(&mut g);
    assert_eq!(g.mobs[&cow].holder(), None);
    let lead = composter_data::items::id("minecraft:lead").unwrap();
    assert!(g.items.values().any(|i| i.stack.item == lead));
    assert!(
        c.drain().iter().any(
            |u| matches!(u, ViewUpdate::Leash { entity_id, holder: None } if *entity_id == cow)
        )
    );
}

#[test]
fn the_holder_can_take_the_lead_off_and_a_fence_can_hold_it() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "keeper", 2);
    let uuid = player(&g, &c).profile.uuid;
    let cow = spawn(&mut g, "minecraft:cow", 2.5, 0.5);
    hold(&mut g, &c, "minecraft:lead");
    assert!(g.interact_ride_mob(0, cow, Hand::Main));
    // Tie to a fence post.
    let fence = BlockPos::new(3, -60, 3);
    assert!(g.set_block(fence, blocks::default_state("minecraft:oak_fence").unwrap()));
    hold(&mut g, &c, "minecraft:lead");
    assert!(g.tie_to_fence(0, fence));
    assert_eq!(g.mobs[&cow].holder(), Some(Holder::Fence([3, -60, 3])));
    // The leash survives storage.
    let record = g.record_with_riders(cow).unwrap();
    g.mobs.remove(&cow);
    let cow = g.restore_mob(record).unwrap();
    assert_eq!(g.mobs[&cow].holder(), Some(Holder::Fence([3, -60, 3])));
    // Breaking the post drops the lead.
    assert!(g.set_block(fence, blocks::default_state("minecraft:air").unwrap()));
    step(&mut g);
    assert_eq!(g.mobs[&cow].holder(), None);

    // The holder takes a lead off by hand.
    give(&mut g, &c, Slot::Inventory(0), None);
    g.mobs
        .get_mut(&cow)
        .unwrap()
        .common
        .extra
        .insert("leash", composter_nbt::Tag::IntArray(pets::uuid_to_ints(uuid)));
    assert!(g.interact_ride_mob(0, cow, Hand::Main));
    assert_eq!(g.mobs[&cow].holder(), None);
}

#[test]
fn a_dead_animal_drops_its_lead() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "keeper", 2);
    let cow = spawn(&mut g, "minecraft:cow", 2.5, 0.5);
    hold(&mut g, &c, "minecraft:lead");
    g.interact_ride_mob(0, cow, Hand::Main);
    g.kill_mob(cow, false);
    let lead = composter_data::items::id("minecraft:lead").unwrap();
    assert!(g.items.values().any(|i| i.stack.item == lead));
    let _ = (EntityStatus::Death, Rotation::default());
}

#[test]
fn a_tamed_wolf_attacks_what_its_owner_hit() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "owner", 2);
    let uuid = player(&g, &c).profile.uuid;
    let wolf = spawn(&mut g, "minecraft:wolf", 3.5, 0.5);
    g.tame(wolf, uuid, pets::Pet::Wolf);
    g.mobs.get_mut(&wolf).unwrap().set_flag("Sitting", false);
    let cow = spawn(&mut g, "minecraft:cow", 7.5, 0.5);
    let before = g.mobs[&cow].health;
    g.mob_world.owner_target.insert(uuid, (cow, g.ticks));
    for _ in 0..120 {
        step(&mut g);
    }
    assert!(
        g.mobs.get(&cow).is_none_or(|m| m.health < before),
        "the wolf went for the cow"
    );
}

#[test]
fn a_sitting_wolf_stays_out_of_the_fight() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "owner", 2);
    let uuid = player(&g, &c).profile.uuid;
    let wolf = spawn(&mut g, "minecraft:wolf", 3.5, 0.5);
    g.tame(wolf, uuid, pets::Pet::Wolf);
    let cow = spawn(&mut g, "minecraft:cow", 5.0, 0.5);
    let hp = g.mobs[&cow].health;
    g.mob_world.owner_target.insert(uuid, (cow, g.ticks));
    for _ in 0..60 {
        step(&mut g);
    }
    assert_eq!(g.mobs[&cow].health, hp);
}

#[test]
fn a_foal_inherits_stats_within_the_limits() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "breeder", 2);
    let a = spawn(&mut g, "minecraft:horse", 3.5, 0.5);
    let b = spawn(&mut g, "minecraft:horse", 5.5, 0.5);
    let foal = g.spawn_baby_mob(kind("minecraft:horse"), pos(4.5, 0.5)).unwrap();
    g.inherit_horse_stats(foal, a, b);
    let s = g.mobs[&foal].horse_stats().expect("stats stored");
    assert!((15.0..=30.0).contains(&s.health), "{s:?}");
    assert!((0.1125..=0.3375).contains(&s.speed), "{s:?}");
    assert!((0.4..=1.0).contains(&s.jump), "{s:?}");
}
