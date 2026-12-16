//! Armor stands and cushions.
//!
//! Flat world: the grass layer is y = -61, a player stands at (0.5, -60, 0.5). Things are placed
//! on the grass at `GROUND`, which puts them in the cell above it.

use composter_data::blocks;

use super::*;
use crate::game::armor_stand::{CHEST, HEAD, MAIN_HAND, Stand};
use crate::game::hanging::Decor;
use crate::session::{EntityStatus, HangingAppearance};

const GROUND: BlockPos = BlockPos::new(3, -61, 0);

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    (g, c)
}

fn use_on(c: &Client, pos: BlockPos, face: Face, cursor: [f32; 3]) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos,
        face,
        cursor,
    });
}

fn stand_of(g: &Game, id: i32) -> &Stand {
    g.hangings[&id].stand().expect("an armor stand")
}

fn stand_mut(g: &mut Game, id: i32) -> &mut Stand {
    match &mut g.hangings.get_mut(&id).expect("a hanging entity").decor {
        Decor::ArmorStand(stand) => stand,
        _ => panic!("an armor stand"),
    }
}

/// Places a stand on the grass and returns its id.
fn put_stand(g: &mut Game, c: &mut Client) -> i32 {
    give(g, c, Slot::Inventory(0), some_stack("minecraft:armor_stand", 2));
    c.drain();
    use_on(c, GROUND, Face::Up, [0.5, 1.0, 0.5]);
    step(g);
    *g.hangings.keys().next().expect("a stand was placed")
}

fn interact_at(g: &mut Game, c: &Client, id: i32, y: f64) {
    c.send(ClientAction::InteractMobAt {
        target: id,
        hand: Hand::Main,
        location: [0.0, y, 0.0],
    });
    step(g);
}

#[test]
fn bukkit_stand_equipment_is_atomic_and_visible_to_tracking_and_saving() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    c.drain();
    let mut args = [id.to_string(), g.hangings[&id].uuid.to_string(), "2".into(), "1".into()];
    let helmet = some_stack("minecraft:iron_helmet", 1);
    let boots = some_stack("minecraft:diamond_boots", 1);
    let armor = vec![boots.clone(), None, None, helmet.clone()];
    g.api_op_stacks("stand_set_equipment", &args, armor.clone()).unwrap();
    let mut invalid = vec![None; 4];
    invalid[3] = some_stack("minecraft:iron_helmet", 2);
    assert!(g.api_op_stacks("stand_set_equipment", &args, invalid).is_none());
    assert!(g.api_op_stacks("stand_set_equipment", &args, vec![None; 3]).is_none());
    let (_, slots) = g.api_op_stacks("stand_equipment", &args[..2], vec![]).unwrap();
    assert_eq!(slots[2..], armor);
    args[1] = uuid::Uuid::nil().to_string();
    assert!(g.api_op_stacks("stand_set_equipment", &args, vec![None; 4]).is_none());
    step(&mut g);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::HangingUpdate { hanging, .. }
            if matches!(&hanging.kind, HangingAppearance::ArmorStand(s) if s.equipment[HEAD] == helmet)
    )));
    let record = Game::stand_record(&g.hangings[&id], stand_of(&g, id));
    let loaded = composter_anvil::entity_from_nbt(&composter_anvil::entity_to_nbt(&record));
    let composter_world::EntityData::ArmorStand(data) = loaded.data else { panic!("wrong record") };
    assert_eq!(data.equipment[2], boots);
    assert_eq!(data.equipment[HEAD], helmet);
}

#[test]
fn an_armor_stand_is_placed_facing_the_player_snapped_to_45_degrees() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    let stand = stand_of(&g, id);
    assert_eq!((stand.at.x, stand.at.y, stand.at.z), (3.5, -60.0, 0.5));
    assert_eq!(stand.yaw, -180.0, "the player looks south, the stand faces it");
    assert_eq!(stand.health, 20.0);
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().count, 1);
    let seen = c.drain();
    assert!(seen.iter().any(|u| matches!(
        u,
        ViewUpdate::EntitySpawn(s) if matches!(&s.kind, EntityKind::Hanging(h) if matches!(h.kind, HangingAppearance::ArmorStand(_)))
    )));
}

#[test]
fn an_armor_stand_is_not_placed_on_the_underside_or_inside_something() {
    let (mut g, mut c) = world();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:armor_stand", 3));
    use_on(&c, GROUND, Face::Down, [0.5, 0.0, 0.5]);
    step(&mut g);
    assert!(g.hangings.is_empty());
    let stone = blocks::default_state("minecraft:stone").unwrap();
    assert!(g.set_block(BlockPos::new(3, -60, 0), stone));
    use_on(&c, GROUND, Face::Up, [0.5, 1.0, 0.5]);
    step(&mut g);
    assert!(g.hangings.is_empty(), "a solid block is in the way");
    c.drain();
}

#[test]
fn an_armor_stand_takes_armor_by_hand_and_gives_it_back_by_the_height_clicked() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:iron_helmet", 1));
    c.send(ClientAction::SetHeldSlot(1));
    step(&mut g);
    interact_at(&mut g, &c, id, 1.8);
    assert!(stand_of(&g, id).equipment[HEAD].is_some());
    assert!(player(&g, &c).inventory[1].is_none());
    let seen = c.drain();
    assert!(seen.iter().any(|u| matches!(
        u,
        ViewUpdate::HangingUpdate { hanging, .. }
            if matches!(&hanging.kind, HangingAppearance::ArmorStand(s) if s.equipment[HEAD].is_some())
    )));
    // An empty hand takes the piece at the height of the click: the head is above 1.6.
    interact_at(&mut g, &c, id, 1.8);
    assert!(stand_of(&g, id).equipment[HEAD].is_none());
    assert!(player(&g, &c).inventory[1].is_some());
}

#[test]
fn hands_need_arms_and_disabled_slots_refuse_changes() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:stick", 1));
    c.send(ClientAction::SetHeldSlot(1));
    step(&mut g);
    interact_at(&mut g, &c, id, 1.0);
    assert!(stand_of(&g, id).equipment[MAIN_HAND].is_none(), "no arms");
    stand_mut(&mut g, id).show_arms = true;
    interact_at(&mut g, &c, id, 1.0);
    assert!(stand_of(&g, id).equipment[MAIN_HAND].is_some());
    // Bit 16 + slot bit forbids putting into the chest slot; bit 8 + slot bit forbids taking.
    give(&mut g, &c, Slot::Inventory(2), some_stack("minecraft:iron_chestplate", 1));
    c.send(ClientAction::SetHeldSlot(2));
    step(&mut g);
    stand_mut(&mut g, id).disabled_slots = 1 << (3 + 16);
    interact_at(&mut g, &c, id, 1.2);
    assert!(stand_of(&g, id).equipment[CHEST].is_none());
    stand_mut(&mut g, id).disabled_slots = 0;
    interact_at(&mut g, &c, id, 1.2);
    assert!(stand_of(&g, id).equipment[CHEST].is_some());
    c.send(ClientAction::SetHeldSlot(3));
    step(&mut g);
    stand_mut(&mut g, id).disabled_slots = 1 << (3 + 8);
    interact_at(&mut g, &c, id, 1.2);
    assert!(stand_of(&g, id).equipment[CHEST].is_some(), "taking is forbidden");
    c.drain();
}

#[test]
fn a_marker_stand_cannot_be_used() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    stand_mut(&mut g, id).marker = true;
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:iron_helmet", 1));
    c.send(ClientAction::SetHeldSlot(1));
    step(&mut g);
    interact_at(&mut g, &c, id, 1.8);
    assert!(stand_of(&g, id).equipment[HEAD].is_none());
    c.drain();
}

#[test]
fn a_second_blow_within_five_ticks_breaks_the_stand_and_drops_everything() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    stand_mut(&mut g, id).equipment[HEAD] = some_stack("minecraft:iron_helmet", 1);
    c.drain();
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    assert_eq!(g.hangings.len(), 1, "the first blow only wobbles it");
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::EntityStatus { status: EntityStatus::ArmorStandHit, .. }
    )));
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    assert!(g.hangings.is_empty());
    assert_eq!(g.items.len(), 2, "the stand and the helmet");
    assert!(despawned(&c.drain()).contains(&id));
}

#[test]
fn blows_more_than_five_ticks_apart_only_wobble() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    for _ in 0..8 {
        step(&mut g);
    }
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    assert_eq!(g.hangings.len(), 1);
    c.drain();
}

#[test]
fn a_creative_player_breaks_a_stand_at_once_and_nothing_drops() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    stand_mut(&mut g, id).equipment[HEAD] = some_stack("minecraft:iron_helmet", 1);
    set_mode(&mut g, &c, GameMode::Creative);
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    assert!(g.hangings.is_empty());
    assert!(g.items.is_empty());
    c.drain();
}

#[test]
fn an_explosion_breaks_a_stand_and_drops_only_what_it_holds() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    stand_mut(&mut g, id).equipment[HEAD] = some_stack("minecraft:iron_helmet", 1);
    assert!(g.hurt_hanging(id, crate::game::hanging::HangingHit::Explosion));
    assert!(g.hangings.is_empty());
    assert_eq!(g.items.len(), 1, "the helmet, not the stand");
    c.drain();
}

#[test]
fn an_invisible_stand_ignores_blows() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    stand_mut(&mut g, id).invisible = true;
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    assert_eq!(g.hangings.len(), 1);
    c.drain();
}

#[test]
fn a_stand_burns_in_fire_and_breaks_when_its_health_is_used_up() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    let fire = blocks::default_state("minecraft:fire").unwrap();
    assert!(g.set_block(BlockPos::new(3, -60, 0), fire));
    step(&mut g);
    assert!(stand_of(&g, id).fire > 0, "standing in fire sets it alight");
    for _ in 0..(20 * 6) {
        step(&mut g);
    }
    assert!(g.hangings.is_empty(), "20 health at 4 a second");
    c.drain();
}

#[test]
fn a_stand_falls_when_the_block_under_it_goes() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    assert!(g.set_block(GROUND, BlockState::AIR));
    for _ in 0..40 {
        step(&mut g);
    }
    let stand = stand_of(&g, id);
    assert!(stand.at.y < -60.5, "it dropped into the hole: {}", stand.at.y);
    c.drain();
}

#[test]
fn an_armor_stand_survives_being_stored_and_restored() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    {
        let stand = stand_mut(&mut g, id);
        stand.small = true;
        stand.show_arms = true;
        stand.no_base_plate = true;
        stand.disabled_slots = 0x0f0f;
        stand.pose[0] = [10.0, 20.0, 30.0];
        stand.equipment[HEAD] = some_stack("minecraft:iron_helmet", 1);
    }
    let record = g.hangings[&id].to_record();
    assert_eq!(record.id, "minecraft:armor_stand");
    let before = stand_of(&g, id).clone();
    g.hangings.clear();
    let restored = g.restore_hanging(record).expect("restored");
    let after = stand_of(&g, restored);
    assert_eq!(after.pose, before.pose);
    assert_eq!(after.disabled_slots, before.disabled_slots);
    assert_eq!(
        (after.small, after.show_arms, after.no_base_plate),
        (true, true, true)
    );
    assert!(after.equipment[HEAD].is_some());
    assert_eq!(after.at, before.at);
    c.drain();
}

// ---- cushions ----

fn put_cushion(g: &mut Game, c: &mut Client, name: &str) -> Option<i32> {
    give(g, c, Slot::Inventory(0), some_stack(name, 2));
    c.drain();
    use_on(c, GROUND, Face::Up, [0.5, 1.0, 0.5]);
    step(g);
    g.hangings.keys().next().copied()
}

#[test]
fn a_cushion_is_placed_on_the_top_face_in_its_colour() {
    let (mut g, mut c) = world();
    let id = put_cushion(&mut g, &mut c, "minecraft:blue_cushion").expect("placed");
    let pad = g.hangings[&id].pad().expect("a cushion");
    assert_eq!(pad.color, 11);
    assert_eq!((pad.at.x, pad.at.y, pad.at.z), (3.5, -60.0, 0.5));
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().count, 1);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::EntitySpawn(s)
            if matches!(&s.kind, EntityKind::Hanging(h) if h.kind == HangingAppearance::Cushion { color: 11 })
    )));
}

#[test]
fn a_cushion_is_refused_on_the_sides_and_where_another_one_lies() {
    let (mut g, mut c) = world();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:red_cushion", 5));
    use_on(&c, GROUND, Face::East, [1.0, 0.5, 0.5]);
    step(&mut g);
    assert!(g.hangings.is_empty());
    use_on(&c, GROUND, Face::Up, [0.5, 1.0, 0.5]);
    step(&mut g);
    use_on(&c, GROUND, Face::Up, [0.5, 1.0, 0.5]);
    step(&mut g);
    assert_eq!(g.hangings.len(), 1);
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().count, 4);
    c.drain();
}

#[test]
fn using_a_cushion_seats_the_player() {
    let (mut g, mut c) = world();
    let id = put_cushion(&mut g, &mut c, "minecraft:white_cushion").expect("placed");
    let rider = player(&g, &c).entity_id;
    c.send(ClientAction::InteractMob {
        target: id,
        hand: Hand::Main,
    });
    step(&mut g);
    assert_eq!(g.rides.vehicle(rider), Some(id));
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::SetPassengers { vehicle, .. } if *vehicle == id
    )));
    assert!(
        (player(&g, &c).position.y - (-60.0 - 0.35)).abs() < 1.0e-6,
        "the seat sits 0.35 under the cushion's underside"
    );
}

#[test]
fn breaking_a_cushion_drops_its_colour_and_frees_the_rider() {
    let (mut g, mut c) = world();
    let id = put_cushion(&mut g, &mut c, "minecraft:lime_cushion").expect("placed");
    let rider = player(&g, &c).entity_id;
    c.send(ClientAction::InteractMob {
        target: id,
        hand: Hand::Main,
    });
    step(&mut g);
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    assert!(g.hangings.is_empty());
    assert_eq!(g.rides.vehicle(rider), None);
    let dropped: Vec<_> = g.items.values().map(|i| i.stack.item).collect();
    assert_eq!(
        dropped,
        vec![composter_data::items::id("minecraft:lime_cushion").unwrap()]
    );
    c.drain();
}

#[test]
fn a_cushion_pops_off_when_the_block_under_it_goes() {
    let (mut g, mut c) = world();
    put_cushion(&mut g, &mut c, "minecraft:gray_cushion").expect("placed");
    assert!(g.set_block(GROUND, BlockState::AIR));
    for _ in 0..101 {
        step(&mut g);
    }
    assert!(g.hangings.is_empty(), "the check runs every 100 ticks");
    assert_eq!(g.items.len(), 1);
    c.drain();
}

#[test]
fn a_cushion_survives_being_stored_and_restored() {
    let (mut g, mut c) = world();
    let id = put_cushion(&mut g, &mut c, "minecraft:purple_cushion").expect("placed");
    let record = g.hangings[&id].to_record();
    assert_eq!(record.id, "minecraft:cushion");
    g.hangings.clear();
    let restored = g.restore_hanging(record).expect("restored");
    assert_eq!(g.hangings[&restored].pad().map(|p| p.color), Some(10));
    c.drain();
}

#[test]
fn a_horse_and_a_donkey_in_love_breed_a_mule() {
    let (mut g, mut c) = world();
    let spawn = |g: &mut Game, name: &str, z: f64| {
        g.spawn_mob(
            composter_data::entities::id(name).unwrap(),
            Position {
                x: 4.5,
                y: -60.0,
                z,
            },
        )
        .unwrap()
    };
    let horse = spawn(&mut g, "minecraft:horse", 0.5);
    let donkey = spawn(&mut g, "minecraft:donkey", 1.5);
    for id in [horse, donkey] {
        g.mobs.get_mut(&id).unwrap().love_ticks = 600;
    }
    for _ in 0..200 {
        step(&mut g);
        if g.mobs.len() > 2 {
            break;
        }
    }
    let foal = g
        .mobs
        .values()
        .find(|m| m.baby_ticks != 0)
        .expect("a foal was born");
    assert_eq!(foal.name, "minecraft:mule");
    c.drain();
}

#[test]
fn a_name_tag_names_an_armor_stand_and_the_name_is_synced() {
    use composter_nbt::Tag;
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    let mut stack = some_stack("minecraft:name_tag", 1);
    stack.as_mut().unwrap().meta = Some(std::sync::Arc::new(composter_world::ItemMeta {
        custom_name: Some("Dinnerbone".into()),
        ..Default::default()
    }));
    give(&mut g, &c, Slot::Inventory(1), stack);
    c.send(ClientAction::SetHeldSlot(1));
    step(&mut g);
    c.drain();
    interact_at(&mut g, &c, id, 1.0);
    assert_eq!(g.hangings[&id].common.custom_name(), Some(Tag::String("Dinnerbone".into())));
    assert!(player(&g, &c).inventory[1].is_none(), "the tag is used up");
    step(&mut g);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::HangingUpdate { hanging, .. }
            if matches!(&hanging.kind, HangingAppearance::ArmorStand(s) if s.custom_name == Some(Tag::String("Dinnerbone".into())))
    )));
}

// ---- spawn protection (`Entity.mayInteract`) ----

fn make_other_op(g: &mut Game) {
    g.change_op(uuid::Uuid::from_u128(0x123456789), "operator", true);
}

#[test]
fn spawn_protection_stops_non_ops_from_using_and_hitting_a_stand() {
    let (mut g, mut c) = world();
    let id = put_stand(&mut g, &mut c);
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:iron_helmet", 1));
    c.send(ClientAction::SetHeldSlot(1));
    step(&mut g);
    make_other_op(&mut g);
    interact_at(&mut g, &c, id, 1.8);
    assert!(stand_of(&g, id).equipment[HEAD].is_none(), "the helmet stays in the hand");
    assert!(!g.hurt_hanging(id, crate::game::hanging::HangingHit::Player(0)));
    assert!(g.hangings.contains_key(&id));
    // An operator is not affected.
    let uuid = player(&g, &c).profile.uuid;
    g.change_op(uuid, "alice", true);
    interact_at(&mut g, &c, id, 1.8);
    assert!(stand_of(&g, id).equipment[HEAD].is_some());
}

#[test]
fn spawn_protection_stops_a_players_arrow_but_not_a_mobs() {
    let (mut g, c) = world();
    make_other_op(&mut g);
    let owner = player(&g, &c).entity_id;
    let inside = BlockPos::new(3, -60, 0);
    let outside = BlockPos::new(100, -60, 0);
    assert!(g.entity_under_spawn_protection(owner, inside));
    assert!(!g.entity_under_spawn_protection(owner, outside));
    assert!(!g.projectile_may_interact(owner, inside));
    assert!(g.projectile_may_interact(owner, outside));
    assert!(g.projectile_may_interact(0, inside), "an ownerless projectile may");
}
