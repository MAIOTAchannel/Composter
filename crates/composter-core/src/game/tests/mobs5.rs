//! Piglin brute, shulker, breeze and the other species of `docs/parity/game/MOBS-5.md`.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use super::*;
use crate::session::Rotation;

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn spawn(g: &mut Game, name: &str, position: Position) -> i32 {
    g.spawn_mob(kind(name), position).unwrap()
}

fn place_player(g: &mut Game, c: &Client, position: Position) {
    let i = index_of(g, c);
    g.players[i].position = position;
    g.players[i].rotation = Rotation {
        yaw: 0.0,
        pitch: 0.0,
    };
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

// ---- piglin brute ----

#[test]
fn a_piglin_brute_attacks_even_a_player_in_gold_armor() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "shiny", 2);
    place_player(&mut g, &c, at(1.5, 0.5));
    give(
        &mut g,
        &c,
        Slot::Inventory(crate::session::HEAD_SLOT),
        some_stack("minecraft:golden_helmet", 1),
    );
    let brute = spawn(&mut g, "minecraft:piglin_brute", at(0.5, 0.5));
    g.mobs.get_mut(&brute).unwrap().beh.immune_zombification = true;
    assert!(g.mobs[&brute].holds("minecraft:golden_axe"));
    assert_eq!(g.mobs[&brute].attributes.health, 50.0);
    run(&mut g, 40);
    assert!(
        player(&g, &c).health < 20.0,
        "gold does not ward off a brute"
    );
}

#[test]
fn a_piglin_brute_ignores_players_beyond_twelve_blocks() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "far", 2);
    place_player(&mut g, &c, at(14.5, 0.5));
    let brute = spawn(&mut g, "minecraft:piglin_brute", at(0.5, 0.5));
    g.mobs.get_mut(&brute).unwrap().beh.immune_zombification = true;
    run(&mut g, 20);
    assert!(g.mobs[&brute].position.x < 5.0, "no pursuit");
}

#[test]
fn a_piglin_brute_zombifies_in_the_overworld() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "overworld", 2);
    let brute = spawn(&mut g, "minecraft:piglin_brute", at(8.5, 8.5));
    g.mobs.get_mut(&brute).unwrap().beh.time_in_overworld = 299;
    run(&mut g, 4);
    assert!(!g.mobs.contains_key(&brute));
    assert!(
        g.mobs
            .values()
            .any(|m| m.appearance().kind == kind("minecraft:zombified_piglin"))
    );
}

// ---- shulker ----

use crate::session::ProjectileKind;

fn bullets(g: &Game) -> usize {
    g.projectiles
        .values()
        .filter(|p| p.kind == ProjectileKind::ShulkerBullet)
        .count()
}

fn shulker_at(g: &mut Game, x: f64, z: f64) -> i32 {
    let id = spawn(g, "minecraft:shulker", at(x, z));
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    id
}

#[test]
fn a_shulker_sits_on_the_floor_in_the_middle_of_its_cell() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "far", 2);
    let id = spawn(&mut g, "minecraft:shulker", at(20.2, 20.9));
    let m = &g.mobs[&id];
    assert_eq!((m.position.x, m.position.y, m.position.z), (20.5, -60.0, 20.5));
    assert_eq!(m.shulker_face(), 0, "attached to the floor");
    assert!(m.shulker_closed());
    assert_eq!(m.attributes.health, 30.0);
}

#[test]
fn a_shulker_shoots_bullets_at_a_visible_player_with_an_open_shell() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "target", 2);
    place_player(&mut g, &c, at(28.5, 20.5));
    let id = shulker_at(&mut g, 20.5, 20.5);
    let mut shot = false;
    for _ in 0..200 {
        step(&mut g);
        shot |= bullets(&g) > 0;
    }
    assert!(shot, "a bullet was fired");
    assert_eq!(g.mobs[&id].shulker_peek(), 100, "open while it attacks");
    assert!(
        player(&g, &c).health < 20.0,
        "the bullet found the player ({})",
        player(&g, &c).health
    );
    assert!(
        player(&g, &c)
            .effects
            .iter()
            .any(|e| e.effect == crate::game::effects::ids::LEVITATION && e.duration > 0),
        "levitation"
    );
}

#[test]
fn a_shulker_closes_again_when_the_player_is_beyond_twenty_blocks() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "target", 2);
    place_player(&mut g, &c, at(30.5, 20.5));
    let id = shulker_at(&mut g, 20.5, 20.5);
    run(&mut g, 60);
    assert_eq!(g.mobs[&id].shulker_peek(), 100);
    // Out of the 20 block shooting range (the follow range search is 16).
    place_player(&mut g, &c, at(50.5, 20.5));
    run(&mut g, 40);
    assert!(g.mobs[&id].beh.shulker.target.is_none());
    assert_ne!(g.mobs[&id].shulker_peek(), 100);
}

#[test]
fn a_closed_shulker_has_twenty_armor_and_turns_arrows_away() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "far", 2);
    let closed = shulker_at(&mut g, 20.5, 20.5);
    let open = shulker_at(&mut g, 24.5, 20.5);
    g.mobs.get_mut(&open).unwrap().common.extra.insert("Peek", 30i8);
    g.hurt_mob(closed, at(20.5, 25.5), 10.0);
    g.hurt_mob(open, at(24.5, 25.5), 10.0);
    let lost_closed = 30.0 - g.mobs[&closed].health;
    let lost_open = 30.0 - g.mobs[&open].health;
    assert!(lost_closed < lost_open, "{lost_closed} < {lost_open}");
    assert!((lost_open - 10.0).abs() < 1.0e-4, "no armor open");
    // 20 armour: `10 * (1 - max(20 - 5, 4) / 25)`.
    assert!((lost_closed - 4.0).abs() < 1.0e-4, "{lost_closed}");
}

#[test]
fn a_shulker_without_a_wall_takes_another_face_or_teleports() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "far", 2);
    let id = shulker_at(&mut g, 20.5, 20.5);
    // Dig out the floor and put a wall to the east of the cell.
    let stone = composter_data::blocks::default_state("minecraft:stone").unwrap();
    g.set_block(BlockPos::new(20, -61, 20), BlockState::AIR);
    g.set_block(BlockPos::new(21, -60, 20), stone);
    run(&mut g, 2);
    assert_eq!(g.mobs[&id].shulker_face(), 5, "attached to the east wall");
    // Without any neighbour it has to teleport.
    g.set_block(BlockPos::new(21, -60, 20), BlockState::AIR);
    let before = g.mobs[&id].position;
    // Each tick it tries five cells; most of them are not attachable.
    run(&mut g, 200);
    assert_ne!(
        (g.mobs[&id].position.x, g.mobs[&id].position.z),
        (before.x, before.z),
        "teleported"
    );
}

#[test]
fn an_open_shulker_hit_by_a_bullet_teleports_and_leaves_a_copy() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "far", 2);
    let id = shulker_at(&mut g, 20.5, 20.5);
    g.mobs.get_mut(&id).unwrap().common.extra.insert("Color", 3i8);
    let mut copied = false;
    for _ in 0..300 {
        g.mobs.get_mut(&id).unwrap().common.extra.insert("Peek", 30i8);
        let at = g.mobs[&id].position;
        g.shulker_hit_by_bullet(id);
        if g.mobs.len() == 2 {
            let other = g.mobs.iter().find(|&(&k, _)| k != id).unwrap().1;
            assert_eq!(other.shulker_color(), 3, "the copy keeps the colour");
            assert_eq!((other.position.x, other.position.z), (at.x, at.z));
            copied = true;
            break;
        }
        if g.mobs[&id].position != at {
            // It moved but there was no copy only when the failure chance hit; with one
            // shulker around the chance is 0, so a move always leaves a copy.
            panic!("moved without a copy");
        }
    }
    assert!(copied);
}

#[test]
fn a_closed_shulker_is_not_moved_by_a_bullet() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "far", 2);
    let id = shulker_at(&mut g, 20.5, 20.5);
    let before = g.mobs[&id].position;
    for _ in 0..50 {
        g.shulker_hit_by_bullet(id);
    }
    assert_eq!(g.mobs[&id].position, before);
    assert_eq!(g.mobs.len(), 1);
}

#[test]
fn a_punch_destroys_a_shulker_bullet() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "target", 2);
    place_player(&mut g, &c, at(28.5, 20.5));
    let _id = shulker_at(&mut g, 20.5, 20.5);
    for _ in 0..80 {
        step(&mut g);
        if bullets(&g) > 0 {
            break;
        }
    }
    let bullet = *g
        .projectiles
        .iter()
        .find(|(_, p)| p.kind == ProjectileKind::ShulkerBullet)
        .map(|(id, _)| id)
        .expect("a bullet");
    assert!(g.punch_shulker_bullet(bullet));
    assert_eq!(bullets(&g), 0);
    assert!(!g.punch_shulker_bullet(bullet));
}

#[test]
fn shulker_state_round_trips_through_a_record() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "far", 2);
    let id = shulker_at(&mut g, 20.5, 20.5);
    {
        let e = &mut g.mobs.get_mut(&id).unwrap().common.extra;
        e.insert("Color", 11i8);
        e.insert("AttachFace", 0i8);
    }
    let record = g.mobs[&id].to_record(g.ticks).expect("record");
    let uuid = g.mobs[&id].uuid;
    g.mobs.remove(&id);
    let restored = g.restore_mob(record).expect("restored");
    let m = &g.mobs[&restored];
    assert_eq!(m.uuid, uuid);
    assert_eq!(m.shulker_color(), 11);
    assert_eq!(m.shulker_face(), 0);
}

// ---- breeze ----

#[test]
fn a_breeze_jumps_slides_and_shoots_wind_charges_at_a_player() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "target", 2);
    place_player(&mut g, &c, at(30.5, 20.5));
    let id = spawn(&mut g, "minecraft:breeze", at(20.5, 20.5));
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    let mut poses = std::collections::BTreeSet::new();
    let mut charges = 0;
    for _ in 0..400 {
        step(&mut g);
        poses.insert(g.mobs[&id].beh.breeze.pose());
        charges = charges.max(
            g.projectiles
                .values()
                .filter(|p| p.kind == ProjectileKind::BreezeWindCharge)
                .count(),
        );
    }
    assert!(poses.contains(&17), "inhaled before a jump: {poses:?}");
    assert!(poses.contains(&6), "long jumped: {poses:?}");
    assert!(poses.contains(&16), "shot: {poses:?}");
    assert!(charges > 0, "a wind charge flew");
    assert!(g.mobs[&id].beh.breeze.target.is_some());
}

#[test]
fn a_breeze_charges_for_fifteen_ticks_before_it_fires() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "target", 2);
    place_player(&mut g, &c, at(26.5, 20.5));
    let id = spawn(&mut g, "minecraft:breeze", at(20.5, 20.5));
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    {
        // Ready to shoot: the shoot memory is set.
        let ticks = g.ticks;
        g.mobs.get_mut(&id).unwrap().beh.breeze.shoot_until = ticks + 100;
    }
    let mut start = None;
    let mut fired = None;
    for t in 0..60 {
        step(&mut g);
        if start.is_none() && g.mobs[&id].beh.breeze.pose() == 16 {
            start = Some(t);
        }
        if fired.is_none()
            && g.projectiles
                .values()
                .any(|p| p.kind == ProjectileKind::BreezeWindCharge)
        {
            fired = Some(t);
        }
    }
    let (start, fired) = (start.expect("shooting pose"), fired.expect("a charge"));
    assert!((15..=17).contains(&(fired - start)), "{start} {fired}");
}

#[test]
fn a_breeze_ignores_a_player_beyond_its_follow_range() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "far", 2);
    place_player(&mut g, &c, at(50.5, 20.5));
    let id = spawn(&mut g, "minecraft:breeze", at(20.5, 20.5));
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    run(&mut g, 100);
    assert!(g.mobs[&id].beh.breeze.target.is_none());
    assert_eq!(g.mobs[&id].beh.breeze.pose(), 0);
    assert_eq!(
        g.projectiles
            .values()
            .filter(|p| p.kind == ProjectileKind::BreezeWindCharge)
            .count(),
        0
    );
}

#[test]
fn the_breeze_jump_vector_reaches_the_landing_cell_within_its_limit() {
    use crate::game::mobs::breeze::jump_vector;
    let from = at(0.5, 0.5);
    let to = at(8.5, 0.5);
    let v = jump_vector(from, to, 60.0).expect("reachable");
    let speed = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    assert!(speed <= 1.4, "{speed}");
    // Fly it with gravity 0.08 until it is back at the start height.
    let (mut x, mut y, mut z) = (from.x, from.y, from.z);
    let (vx, mut vy, vz) = (v[0], v[1], v[2]);
    for _ in 0..200 {
        x += vx;
        y += vy;
        z += vz;
        // `discardFriction`: no drag, only gravity.
        vy -= 0.08;
        if y <= from.y && vy < 0.0 {
            break;
        }
    }
    assert!((x - to.x).abs() < 1.5 && (z - to.z).abs() < 1.0, "{x} {z}");
    // Too far for any angle.
    assert!(jump_vector(from, at(60.5, 0.5), 60.0).is_none());
}

#[test]
fn breezes_do_not_hurt_each_other_with_wind_charges() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "far", 2);
    let a = spawn(&mut g, "minecraft:breeze", at(20.5, 20.5));
    let b = spawn(&mut g, "minecraft:breeze", at(24.5, 20.5));
    for id in [a, b] {
        g.mobs.get_mut(&id).unwrap().persistence_required = true;
    }
    let uuid = g.rng.uuid();
    let mut p = crate::game::projectiles::Projectile {
        uuid,
        owner: a,
        kind: ProjectileKind::BreezeWindCharge,
        stack: crate::session::ItemStack::new(1, 1),
        position: Position {
            x: 21.5,
            y: -59.5,
            z: 20.5,
        },
        velocity: Velocity {
            x: 0.7,
            y: 0.0,
            z: 0.0,
        },
        synced: crate::game::EntityState {
            position: at(0.0, 0.0),
            rotation: Rotation::default(),
            on_ground: false,
        },
        rotation: Rotation::default(),
        shot: None,
        created: 0,
        left_owner: true,
        common: Default::default(),
        firework: None,
        eye: None,
        fishing: None,
    };
    p.synced = p.state();
    let id = g.alloc_entity_id();
    g.projectiles.insert(id, p);
    run(&mut g, 12);
    assert_eq!(g.mobs[&b].health, g.mobs[&b].attributes.health);
}

// ---- breeding of the wild animals ----

fn persistent(g: &mut Game, name: &str, x: f64, z: f64) -> i32 {
    let id = spawn(g, name, at(x, z));
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    id
}

#[test]
fn two_llamas_in_love_have_a_baby_and_a_cooldown() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "farmer", 2);
    let a = persistent(&mut g, "minecraft:llama", 20.5, 20.5);
    let b = persistent(&mut g, "minecraft:trader_llama", 22.5, 20.5);
    for id in [a, b] {
        g.mobs.get_mut(&id).unwrap().love_ticks = 600;
    }
    let before = g.mobs.len();
    run(&mut g, 200);
    assert_eq!(g.mobs.len(), before + 1, "a baby was born");
    let baby = g.mobs.values().filter(|m| m.baby_ticks > 0).count();
    assert_eq!(baby, 1);
    assert_eq!(g.mobs[&a].love_ticks, 0);
    assert!(g.mobs[&a].breed_cooldown > 5000 && g.mobs[&b].breed_cooldown > 5000);
}

#[test]
fn feeding_a_fox_sweet_berries_puts_it_in_love() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "feeder", 2);
    place_player(&mut g, &c, at(20.5, 20.5));
    let fox = persistent(&mut g, "minecraft:fox", 21.5, 20.5);
    g.mobs.get_mut(&fox).unwrap().baby_ticks = 0;
    run(&mut g, 3);
    g.mobs.get_mut(&fox).unwrap().baby_ticks = 0;
    let i = index_of(&g, &c);
    let held = g.players[i].held;
    give(
        &mut g,
        &c,
        Slot::Inventory(held),
        some_stack("minecraft:sweet_berries", 2),
    );
    g.interact_mob(i, fox, crate::session::Hand::Main, None);
    assert!(g.mobs[&fox].love_ticks > 0);
    assert_eq!(player(&g, &c).inventory[usize::from(held)].as_ref().unwrap().count, 1);
}

// ---- armadillo ----

#[test]
fn an_armadillo_rolls_up_when_a_player_sprints_by_and_unrolls_after() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "runner", 2);
    place_player(&mut g, &c, at(20.5, 24.5));
    let i = index_of(&g, &c);
    g.players[i].sprinting = true;
    let id = persistent(&mut g, "minecraft:armadillo", 20.5, 20.5);
    g.mobs.get_mut(&id).unwrap().common.extra.insert("scute_time", 100_000);
    run(&mut g, 100);
    assert!(g.mobs[&id].armadillo_scared(), "rolled up");
    let still = g.mobs[&id].position;
    run(&mut g, 10);
    assert_eq!(g.mobs[&id].position.x, still.x, "a ball does not walk");
    g.players[i].sprinting = false;
    g.players[i].position = at(60.5, 60.5);
    run(&mut g, 300);
    assert!(!g.mobs[&id].armadillo_scared(), "idle again");
}

#[test]
fn a_rolled_up_armadillo_takes_reduced_damage() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "hitter", 2);
    let id = persistent(&mut g, "minecraft:armadillo", 20.5, 20.5);
    g.mobs.get_mut(&id).unwrap().common.extra.insert("state", "scared");
    let before = g.mobs[&id].health;
    g.hurt_mob(id, at(18.5, 20.5), 5.0);
    let lost = before - g.mobs[&id].health;
    assert!((lost - 2.0).abs() < 1.0e-3, "(5 - 1) / 2 = 2, got {lost}");
}

#[test]
fn an_armadillo_drops_a_scute_when_its_timer_runs_out() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "collector", 2);
    let id = persistent(&mut g, "minecraft:armadillo", 20.5, 20.5);
    g.mobs.get_mut(&id).unwrap().common.extra.insert("scute_time", 2);
    run(&mut g, 5);
    let scute = composter_data::items::id("minecraft:armadillo_scute").unwrap();
    assert!(g.items.values().any(|it| it.stack.item == scute));
    let next = g.mobs[&id].common.extra.get_i32("scute_time").unwrap();
    assert!((5900..=12000).contains(&next));
}

// ---- fox ----

use composter_world::BlockPos;

fn block_state(name: &str) -> composter_world::BlockState {
    composter_data::blocks::default_state(name).unwrap()
}

fn fox_alone(g: &mut Game, x: f64, z: f64) -> i32 {
    let fox = persistent(g, "minecraft:fox", x, z);
    let m = g.mobs.get_mut(&fox).unwrap();
    m.baby_ticks = 0;
    m.clear_equipment("mainhand");
    fox
}

#[test]
fn a_fox_sleeps_by_day_under_a_roof_and_wakes_when_a_player_comes_close() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "far", 2);
    place_player(&mut g, &c, at(60.5, 60.5));
    g.world.time_of_day = 6000;
    for x in 8..=34 {
        for z in 8..=34 {
            g.set_block(BlockPos::new(x, -58, z), block_state("minecraft:stone"));
        }
    }
    let fox = fox_alone(&mut g, 20.5, 20.5);
    run(&mut g, 400);
    assert!(g.mobs[&fox].fox_flags() & 32 != 0, "asleep");
    assert_eq!(
        g.mobs[&fox].appearance().pose.species,
        crate::session::SpeciesPose::Flags(g.mobs[&fox].fox_flags())
    );
    place_player(&mut g, &c, at(24.5, 20.5));
    run(&mut g, 4);
    assert!(g.mobs[&fox].fox_flags() & 32 == 0, "a player within 12 blocks wakes it");
}

#[test]
fn a_fox_in_the_open_does_not_sleep_and_one_at_night_does_not_either() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "far", 2);
    place_player(&mut g, &c, at(60.5, 60.5));
    g.world.time_of_day = 6000;
    let open = fox_alone(&mut g, 20.5, 20.5);
    g.set_block(BlockPos::new(30, -58, 30), block_state("minecraft:stone"));
    run(&mut g, 400);
    assert!(g.mobs[&open].fox_flags() & 32 == 0);
    g.mobs.clear();
    g.world.time_of_day = 18000;
    let night = fox_alone(&mut g, 30.5, 30.5);
    run(&mut g, 400);
    assert!(g.mobs[&night].fox_flags() & 32 == 0, "foxes are up at night");
}

#[test]
fn a_fox_stalks_crouches_and_pounces_on_a_chicken() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "far", 2);
    place_player(&mut g, &c, at(60.5, 60.5));
    g.world.time_of_day = 18000;
    let chicken = persistent(&mut g, "minecraft:chicken", 20.5, 20.5);
    g.mobs.get_mut(&chicken).unwrap().baby_ticks = 0;
    let fox = fox_alone(&mut g, 28.5, 20.5);
    let (mut crouched, mut pounced) = (false, false);
    for _ in 0..200 {
        step(&mut g);
        let flags = g.mobs[&fox].fox_flags();
        crouched |= flags & 4 != 0 && flags & 8 != 0;
        pounced |= flags & 16 != 0;
    }
    assert!(crouched, "it crouched before the pounce");
    assert!(pounced, "it pounced");
}

#[test]
fn foxes_run_from_players_unless_they_trust_them() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "walker", 2);
    g.world.time_of_day = 18000;
    place_player(&mut g, &c, at(20.5, 20.5));
    let uuid = player(&g, &c).profile.uuid;
    let shy = fox_alone(&mut g, 24.5, 20.5);
    let friend = fox_alone(&mut g, 20.5, 24.5);
    g.mobs.get_mut(&friend).unwrap().fox_trust(uuid);
    run(&mut g, 30);
    let from = |g: &Game, id: i32| {
        let (m, p) = (&g.mobs[&id], at(20.5, 20.5));
        (m.position.x - p.x).hypot(m.position.z - p.z)
    };
    assert!(from(&g, shy) > 8.0, "the shy fox ran: {}", from(&g, shy));
    assert!(from(&g, friend) < 8.0, "the trusted one stayed around");
}

#[test]
fn a_bred_fox_trusts_the_players_who_fed_its_parents() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "breeder", 2);
    place_player(&mut g, &c, at(60.5, 60.5));
    g.world.time_of_day = 18000;
    let uuid = player(&g, &c).profile.uuid;
    let a = fox_alone(&mut g, 20.5, 20.5);
    let b = fox_alone(&mut g, 21.5, 20.5);
    for id in [a, b] {
        g.mobs.get_mut(&id).unwrap().love_ticks = 600;
    }
    g.mobs.get_mut(&a).unwrap().love_cause = Some(uuid);
    run(&mut g, 150);
    let baby = g.mobs.values().find(|m| m.baby_ticks > 0 && m.name == "minecraft:fox");
    let baby = baby.expect("a kit was born");
    assert!(baby.fox_trusts(uuid));
    assert!(baby.common.extra.get_str("Type").is_some());
}

#[test]
fn a_fox_picks_up_an_item_and_eats_food_in_its_mouth() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "far", 2);
    place_player(&mut g, &c, at(60.5, 60.5));
    g.world.time_of_day = 18000;
    let fox = fox_alone(&mut g, 20.5, 20.5);
    let feather = some_stack("minecraft:feather", 3).unwrap();
    g.spawn_item_raw(at(23.5, 20.5), feather, Velocity { x: 0.0, y: 0.0, z: 0.0 }, 0);
    run(&mut g, 120);
    assert!(g.mobs[&fox].holds("minecraft:feather"), "one feather in the mouth");
    assert_eq!(
        g.items
            .values()
            .map(|i| u32::from(i.stack.count))
            .sum::<u32>(),
        2,
        "the rest of the stack is dropped"
    );
    // Food is eaten after 600 ticks.
    let m = g.mobs.get_mut(&fox).unwrap();
    m.set_equipment("mainhand", "minecraft:bread");
    m.beh.fauna.fox.eaten = 0;
    run(&mut g, 620);
    assert!(!g.mobs[&fox].holds("minecraft:bread"), "eaten");
}

#[test]
fn a_fox_picks_ripe_sweet_berries_and_leaves_the_bush_at_age_one() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "far", 2);
    place_player(&mut g, &c, at(60.5, 60.5));
    g.world.time_of_day = 18000;
    let bush = composter_data::blocks::state_from_properties("minecraft:sweet_berry_bush", &[("age", "3")]).unwrap();
    g.set_block(BlockPos::new(24, -60, 20), bush);
    let fox = fox_alone(&mut g, 20.5, 20.5);
    run(&mut g, 200);
    let after = g.block_at(BlockPos::new(24, -60, 20)).unwrap();
    let age = composter_data::blocks::properties(after).find(|(k, _)| *k == "age").unwrap().1;
    assert_eq!(age, "1");
    assert!(g.mobs[&fox].holds("minecraft:sweet_berries"));
}

#[test]
fn a_fox_defends_a_trusted_player_against_the_mob_that_hurt_them() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "friend", 2);
    g.world.time_of_day = 18000;
    place_player(&mut g, &c, at(20.5, 20.5));
    let uuid = player(&g, &c).profile.uuid;
    let fox = fox_alone(&mut g, 23.5, 20.5);
    g.mobs.get_mut(&fox).unwrap().fox_trust(uuid);
    let zombie = persistent(&mut g, "minecraft:cow", 26.5, 20.5);
    let before = g.mobs[&zombie].health;
    let attacker = g.mobs[&zombie].uuid;
    g.mob_world.owner_attacker.insert(uuid, (attacker, g.ticks));
    run(&mut g, 100);
    assert!(g.mobs[&zombie].health < before, "the fox attacked it");
}

// ---- axolotl ----

#[test]
fn a_hurt_axolotl_in_water_sometimes_plays_dead_and_regenerates() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "diver", 2);
    let water = block_state("minecraft:water");
    for x in 18..=24 {
        for z in 18..=24 {
            for y in -62..=-60 {
                g.set_block(BlockPos::new(x, y, z), water);
            }
        }
    }
    let axolotl = spawn(&mut g, "minecraft:axolotl", Position { x: 21.5, y: -61.0, z: 21.5 });
    g.mobs.get_mut(&axolotl).unwrap().persistence_required = true;
    g.mobs.get_mut(&axolotl).unwrap().health = 14.0;
    g.mob_attacker = Some(uuid::Uuid::from_u128(7));
    let mut dead = false;
    for _ in 0..60 {
        g.mobs.get_mut(&axolotl).unwrap().health = 14.0;
        g.mobs.get_mut(&axolotl).unwrap().last_hurt = 0.0;
        g.hurt_mob(axolotl, at(30.5, 30.5), 1.0);
        dead |= g.mobs[&axolotl].appearance().pose.species == crate::session::SpeciesPose::PlayingDead(true);
        if dead {
            break;
        }
    }
    assert!(dead, "playing dead after a few hits");
    assert!(g.mobs[&axolotl].effects.iter().any(|e| e.effect == crate::game::effects::ids::REGENERATION));
    run(&mut g, 30);
    let spot = g.mobs[&axolotl].position;
    run(&mut g, 20);
    assert!((g.mobs[&axolotl].position.x - spot.x).abs() < 0.05, "lies still");
    run(&mut g, 200);
    assert_eq!(
        g.mobs[&axolotl].appearance().pose.species,
        crate::session::SpeciesPose::PlayingDead(false)
    );
}

#[test]
fn a_baby_zombie_never_grows_and_an_age_lock_freezes_the_age() {
    fn prop(g: &mut Game, id: i32, key: &str) -> i64 {
        g.ext_op("mob_prop", &[id.to_string(), key.to_owned()]).unwrap()[0].parse().unwrap()
    }
    fn set(g: &mut Game, id: i32, key: &str, v: &str) {
        assert!(g.ext_op("set_mob_prop", &[id.to_string(), key.to_owned(), v.to_owned()]).is_some());
    }
    let mut g = game(2, 4);
    g.world.difficulty = composter_world::Difficulty::Normal;
    let _c = loaded(&mut g, "farmer", 2);
    let zombie = persistent(&mut g, "minecraft:husk", 20.5, 20.5);
    let locked = persistent(&mut g, "minecraft:cow", 22.5, 20.5);
    let free = persistent(&mut g, "minecraft:cow", 24.5, 20.5);
    let speed = g.mobs[&zombie].attributes.speed;
    set(&mut g, zombie, "baby", "1");
    assert!(prop(&mut g, zombie, "age") < 0);
    for id in [locked, free] {
        set(&mut g, id, "age", "-24000");
    }
    set(&mut g, locked, "age_lock", "1");
    run(&mut g, 200);
    assert!(g.mobs[&zombie].baby_ticks > 0, "a baby zombie stays a baby");
    assert!(g.mobs[&zombie].attributes.speed > speed);
    assert_eq!(prop(&mut g, locked, "age"), -24000, "a locked calf keeps its age");
    assert!(prop(&mut g, free, "age") > -24000, "an unlocked calf grows");
    set(&mut g, zombie, "baby", "0");
    assert_eq!(g.mobs[&zombie].attributes.speed, speed);
}
