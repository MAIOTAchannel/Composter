//! Bow, arrows, crossbow, trident and shield.

use super::*;
use crate::charged::{ChargedProjectile, charged_projectiles, is_charged, set_charged_projectiles};
use crate::extension::DamageCause;
use crate::game::arrows::{
    ARROW_BASE_DAMAGE, Pickup, ShotSpec, arrow_damage, bow_power, flight_step,
};
use crate::game::ranged::{crossbow_charge_ticks, shield_covers, shield_wear, shot_angles};
use crate::session::{Enchantment, ItemMeta, ProjectileKind, ProjectileStateData, Rotation};

fn enchanted(name: &str, enchants: &[(&str, u8)]) -> ItemStack {
    let mut s = stack(name, 1);
    s.meta = Some(Arc::new(ItemMeta {
        enchantments: enchants
            .iter()
            .map(|(n, level)| Enchantment {
                id: composter_data::enchantments::id(n).unwrap() as u16,
                level: *level,
            })
            .collect(),
        ..ItemMeta::default()
    }));
    s
}

fn stone() -> BlockState {
    composter_data::blocks::default_state("minecraft:stone").unwrap()
}

/// A two-block-high stone wall across the player's line of fire at `z`.
fn wall(g: &mut Game, z: i32) {
    for x in -1..=1 {
        for y in [-60, -59, -58] {
            assert!(g.set_block(BlockPos::new(x, y, z), stone()));
        }
    }
}

fn shots(g: &Game) -> Vec<(i32, &Projectile)> {
    g.projectiles
        .iter()
        .filter(|(_, p)| p.shot.is_some())
        .map(|(id, p)| (*id, p))
        .collect()
}

fn speed(p: &Projectile) -> f64 {
    (p.velocity.x.powi(2) + p.velocity.y.powi(2) + p.velocity.z.powi(2)).sqrt()
}

/// Presses use, holds for `ticks` ticks in total and releases.
fn draw_and_release(g: &mut Game, c: &Client, ticks: u32) {
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(g);
    for _ in 1..ticks {
        step(g);
    }
    c.send(ClientAction::ReleaseItem);
    step(g);
}

fn count_of(g: &Game, c: &Client, slot: u8) -> u8 {
    player(g, c).inventory[usize::from(slot)]
        .as_ref()
        .map_or(0, |s| s.count)
}

#[test]
fn bow_charge_time_gives_the_vanilla_power() {
    let table = [
        (0, 0.0),
        (2, 0.07),
        (3, 0.1075),
        (5, 0.1875),
        (10, 5.0 / 12.0),
        (15, 0.6875),
        (20, 1.0),
        (40, 1.0),
    ];
    for (ticks, expected) in table {
        assert!(
            (bow_power(ticks) - expected).abs() < 1e-6,
            "{ticks} ticks: {}",
            bow_power(ticks)
        );
    }
}

#[test]
fn arrow_flight_matches_the_vanilla_recurrence() {
    // x' = x + vx, then vx *= 0.99; vy *= 0.99 and falls by 0.05 each tick: closed forms.
    let drag = f64::from(0.99_f32);
    let (v0x, v0y) = (2.4, 1.1);
    let mut position = Position {
        x: 0.0,
        y: 64.0,
        z: 0.0,
    };
    let mut velocity = Velocity {
        x: v0x,
        y: v0y,
        z: 0.5,
    };
    for n in 1..=60_i32 {
        (position, velocity) = flight_step(position, velocity, false, ProjectileKind::Arrow);
        let dn = drag.powi(n);
        let travelled_x = v0x * (1.0 - dn) / (1.0 - drag);
        let y_floor = (v0y + 0.05 / (1.0 - drag)) * (1.0 - dn) / (1.0 - drag)
            - 0.05 / (1.0 - drag) * f64::from(n);
        assert!((position.x - travelled_x).abs() < 1e-9, "x at {n}");
        assert!((position.y - 64.0 - y_floor).abs() < 1e-9, "y at {n}");
        assert!(
            (velocity.y - ((v0y + 0.05 / (1.0 - drag)) * dn - 0.05 / (1.0 - drag))).abs() < 1e-9
        );
    }
    // In water the drag is 0.6 (0.99 for a trident).
    let (_, wet) = flight_step(position, Velocity { x: 1.0, y: 0.0, z: 0.0 }, true, ProjectileKind::Arrow);
    assert!((wet.x - f64::from(0.6_f32)).abs() < 1e-12);
    let (_, wet) = flight_step(position, Velocity { x: 1.0, y: 0.0, z: 0.0 }, true, ProjectileKind::Trident);
    assert!((wet.x - f64::from(0.99_f32)).abs() < 1e-12);
}

#[test]
fn arrow_damage_rounds_up_and_crits_add_a_roll() {
    assert_eq!(arrow_damage(3.0, ARROW_BASE_DAMAGE, false, |_| unreachable!()), 6);
    assert_eq!(arrow_damage(1.0, ARROW_BASE_DAMAGE, false, |_| unreachable!()), 2);
    assert_eq!(arrow_damage(1.01, ARROW_BASE_DAMAGE, false, |_| unreachable!()), 3);
    // A critical 6 damage arrow rolls below 6 / 2 + 2 = 5.
    let mut bound_seen = 0;
    assert_eq!(
        arrow_damage(3.0, ARROW_BASE_DAMAGE, true, |bound| {
            bound_seen = bound;
            bound - 1
        }),
        10
    );
    assert_eq!(bound_seen, 5);
}

#[test]
fn crossbow_timing_and_multishot_angles() {
    assert_eq!(crossbow_charge_ticks(0), 25);
    assert_eq!(crossbow_charge_ticks(1), 20);
    assert_eq!(crossbow_charge_ticks(2), 15);
    assert_eq!(crossbow_charge_ticks(3), 10);
    assert_eq!(shot_angles(1, 10.0), vec![0.0]);
    assert_eq!(shot_angles(3, 10.0), vec![0.0, -10.0, 10.0]);
}

#[test]
fn shield_geometry_and_wear() {
    let at = Position {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    let front = Position {
        x: 0.0,
        y: 0.0,
        z: 5.0,
    };
    let side = Position {
        x: 5.0,
        y: 0.0,
        z: 0.1,
    };
    let behind = Position {
        x: 0.0,
        y: 0.0,
        z: -5.0,
    };
    // Yaw 0 faces +z.
    assert!(shield_covers(0.0, at, Some(front)));
    assert!(shield_covers(0.0, at, Some(side)));
    assert!(!shield_covers(0.0, at, Some(behind)));
    assert!(!shield_covers(0.0, at, None));
    assert!(shield_covers(180.0, at, Some(behind)));
    assert_eq!(shield_wear(2.9), 0);
    assert_eq!(shield_wear(3.0), 4);
    assert_eq!(shield_wear(6.0), 7);
}

#[test]
fn drawing_a_bow_shows_the_use_state_to_others_and_a_full_draw_looses_a_critical_arrow() {
    let mut g = game(4, 4);
    let archer = loaded(&mut g, "archer", 2);
    let mut watcher = loaded(&mut g, "watcher", 2);
    give(&mut g, &archer, Slot::Inventory(0), Some(stack("minecraft:bow", 1)));
    give(&mut g, &archer, Slot::Inventory(9), Some(stack("minecraft:arrow", 5)));
    watcher.drain();
    let aid = player(&g, &archer).entity_id;

    archer.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    let seen = watcher.drain();
    assert!(seen.iter().any(|u| matches!(u,
        ViewUpdate::EntityUse { entity_id, using: Some(Hand::Main), blocking: false, .. } if *entity_id == aid)));
    for _ in 1..20 {
        step(&mut g);
    }
    archer.send(ClientAction::ReleaseItem);
    step(&mut g);

    let seen = watcher.drain();
    assert!(seen.iter().any(|u| matches!(u,
        ViewUpdate::EntityUse { entity_id, using: None, .. } if *entity_id == aid)));
    let (id, arrow) = shots(&g).pop().expect("an arrow in flight");
    assert_eq!(arrow.kind, ProjectileKind::Arrow);
    assert!((speed(arrow) - 3.0).abs() < 0.2, "power * 3, got {}", speed(arrow));
    let shot = arrow.shot.as_ref().unwrap();
    assert!(shot.crit, "full draw is critical");
    assert_eq!(shot.pickup, Pickup::Allowed);
    assert_eq!(arrow.owner, aid);
    // One arrow and one point of durability are used.
    assert_eq!(count_of(&g, &archer, 9), 4);
    assert_eq!(player(&g, &archer).inventory[0].as_ref().unwrap().damage, 1);
    // The arrow is announced as an arrow carrying its crit flag.
    let spawned = seen;
    assert!(spawned.iter().any(|u| matches!(u,
        ViewUpdate::EntitySpawn(s) if s.entity_id == id
            && matches!(s.kind, EntityKind::Projectile { kind: ProjectileKind::Arrow, .. }))));
    assert!(spawned.iter().any(|u| matches!(u,
        ViewUpdate::ProjectileState { entity_id, state } if *entity_id == id && state.crit)));
}

#[test]
fn a_spyglass_is_held_until_released_or_1200_ticks_and_others_hear_it() {
    let mut g = game(4, 4);
    let user = loaded(&mut g, "user", 2);
    let mut watcher = loaded(&mut g, "watcher", 2);
    give(&mut g, &user, Slot::Inventory(0), Some(stack("minecraft:spyglass", 1)));
    watcher.drain();
    let heard = |c: &mut Client| -> Vec<String> {
        c.drain()
            .into_iter()
            .filter_map(|u| match u {
                ViewUpdate::Sound { sound, .. } => Some(sound),
                _ => None,
            })
            .collect()
    };

    user.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    assert!(player(&g, &user).using.is_some());
    assert!(heard(&mut watcher).iter().any(|s| s.ends_with("item.spyglass.use")));
    user.send(ClientAction::ReleaseItem);
    step(&mut g);
    assert!(player(&g, &user).using.is_none());
    assert!(heard(&mut watcher).iter().any(|s| s.ends_with("item.spyglass.stop_using")));
    assert_eq!(count_of(&g, &user, 0), 1, "a spyglass is not used up");

    user.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..1199 {
        step(&mut g);
    }
    assert!(player(&g, &user).using.is_some());
    step(&mut g);
    assert!(player(&g, &user).using.is_none(), "the use duration ends at 1200 ticks");
}

#[test]
fn a_short_draw_does_nothing_and_a_partial_draw_is_slower_and_not_critical() {
    let mut g = game(4, 4);
    let archer = loaded(&mut g, "archer", 2);
    give(&mut g, &archer, Slot::Inventory(0), Some(stack("minecraft:bow", 1)));
    give(&mut g, &archer, Slot::Inventory(9), Some(stack("minecraft:arrow", 5)));
    draw_and_release(&mut g, &archer, 2);
    assert!(shots(&g).is_empty());
    assert_eq!(count_of(&g, &archer, 9), 5);
    draw_and_release(&mut g, &archer, 10);
    let (_, arrow) = shots(&g).pop().expect("arrow");
    assert!((speed(arrow) - 5.0 / 12.0 * 3.0).abs() < 0.1);
    assert!(!arrow.shot.as_ref().unwrap().crit);
    assert_eq!(count_of(&g, &archer, 9), 4);
}

#[test]
fn ammunition_is_taken_off_hand_first_then_hand_then_inventory_order() {
    let mut g = game(4, 4);
    let archer = loaded(&mut g, "archer", 2);
    let off = 40;
    give(&mut g, &archer, Slot::Inventory(0), Some(stack("minecraft:bow", 1)));
    give(&mut g, &archer, Slot::Inventory(9), Some(stack("minecraft:arrow", 3)));
    give(&mut g, &archer, Slot::Inventory(20), Some(stack("minecraft:spectral_arrow", 3)));
    give(&mut g, &archer, Slot::Inventory(off), Some(stack("minecraft:spectral_arrow", 2)));
    draw_and_release(&mut g, &archer, 20);
    let (_, shot) = shots(&g).pop().unwrap();
    assert_eq!(shot.kind, ProjectileKind::SpectralArrow, "the off hand comes first");
    assert_eq!(count_of(&g, &archer, off), 1);
    assert_eq!(count_of(&g, &archer, 9), 3);
    give(&mut g, &archer, Slot::Inventory(off), None);
    draw_and_release(&mut g, &archer, 20);
    // The lowest slot wins: the arrows at 9 before the spectral arrows at 20.
    assert_eq!(count_of(&g, &archer, 9), 2);
    assert_eq!(count_of(&g, &archer, 20), 3);
}

#[test]
fn creative_and_infinity_use_no_arrow_and_leave_an_unpickable_arrow() {
    let mut g = game(4, 4);
    let archer = loaded(&mut g, "archer", 2);
    // Creative: shoots without any arrow in the inventory.
    set_mode(&mut g, &archer, GameMode::Creative);
    give(&mut g, &archer, Slot::Inventory(0), Some(stack("minecraft:bow", 1)));
    draw_and_release(&mut g, &archer, 20);
    let (_, arrow) = shots(&g).pop().expect("creative needs no ammunition");
    assert_eq!(arrow.shot.as_ref().unwrap().pickup, Pickup::CreativeOnly);
    assert_eq!(player(&g, &archer).inventory[0].as_ref().unwrap().damage, 0);
    g.projectiles.clear();

    // Survival with Infinity: a plain arrow is kept, a spectral one is used up.
    set_mode(&mut g, &archer, GameMode::Survival);
    give(
        &mut g,
        &archer,
        Slot::Inventory(0),
        Some(enchanted("minecraft:bow", &[("minecraft:infinity", 1)])),
    );
    give(&mut g, &archer, Slot::Inventory(9), Some(stack("minecraft:arrow", 2)));
    draw_and_release(&mut g, &archer, 20);
    assert_eq!(count_of(&g, &archer, 9), 2);
    let (_, arrow) = shots(&g).pop().unwrap();
    assert_eq!(arrow.shot.as_ref().unwrap().pickup, Pickup::CreativeOnly);
    g.projectiles.clear();
    give(&mut g, &archer, Slot::Inventory(9), Some(stack("minecraft:spectral_arrow", 2)));
    draw_and_release(&mut g, &archer, 20);
    assert_eq!(count_of(&g, &archer, 9), 1);
    assert_eq!(
        shots(&g).pop().unwrap().1.shot.as_ref().unwrap().pickup,
        Pickup::Allowed
    );
}

#[test]
fn a_bow_without_arrows_cannot_be_drawn() {
    let mut g = game(4, 4);
    let archer = loaded(&mut g, "archer", 2);
    give(&mut g, &archer, Slot::Inventory(0), Some(stack("minecraft:bow", 1)));
    archer.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    assert!(player(&g, &archer).using.is_none());
}

#[test]
fn arrows_stick_in_blocks_shake_and_can_be_picked_up_once_the_shake_ends() {
    let mut g = game(4, 4);
    let archer = loaded(&mut g, "archer", 2);
    wall(&mut g, 2);
    give(&mut g, &archer, Slot::Inventory(0), Some(stack("minecraft:bow", 1)));
    give(&mut g, &archer, Slot::Inventory(9), Some(stack("minecraft:arrow", 1)));
    draw_and_release(&mut g, &archer, 20);
    assert_eq!(count_of(&g, &archer, 9), 0);
    step(&mut g);
    let (_, arrow) = shots(&g).pop().expect("arrow stuck in the wall");
    let shot = arrow.shot.as_ref().unwrap();
    assert!(shot.in_ground && !shot.crit);
    assert_eq!(arrow.velocity, Velocity::default());
    assert!(shot.shake > 0, "shaking right after the hit");
    assert!(arrow.position.z > 1.9 && arrow.position.z < 2.0, "{:?}", arrow.position);
    let rotation = arrow.rotation;
    // Another tick does not turn it back to face forward.
    step(&mut g);
    assert_eq!(shots(&g).pop().unwrap().1.rotation, rotation);
    player_mut(&mut g, &archer).position.z = 1.2;
    for _ in 0..10 {
        step(&mut g);
    }
    assert!(shots(&g).is_empty(), "picked up");
    let total: u32 = player(&g, &archer)
        .inventory
        .iter()
        .flatten()
        .filter(|s| s.item == item_id("minecraft:arrow"))
        .map(|s| u32::from(s.count))
        .sum();
    assert_eq!(total, 1);
}

#[test]
fn pickup_rules_allowed_creative_only_and_disallowed() {
    for (pickup, mode, expect_taken) in [
        (Pickup::Allowed, GameMode::Survival, true),
        (Pickup::CreativeOnly, GameMode::Survival, false),
        (Pickup::CreativeOnly, GameMode::Creative, true),
        (Pickup::Disallowed, GameMode::Survival, false),
        (Pickup::Disallowed, GameMode::Creative, false),
    ] {
        let mut g = game(4, 4);
        let c = loaded(&mut g, "walker", 2);
        set_mode(&mut g, &c, mode);
        let feet = player(&g, &c).position;
        let stone_at = BlockPos::new(
            (feet.x + 1.3).floor() as i32,
            (feet.y + 1.0).floor() as i32,
            feet.z.floor() as i32,
        );
        assert!(g.set_block(stone_at, stone()));
        let id = g.spawn_arrow(ShotSpec {
            kind: ProjectileKind::Arrow,
            stack: stack("minecraft:arrow", 1),
            owner: 0,
            owner_uuid: None,
            position: Position {
                x: feet.x + 1.3,
                y: feet.y + 1.0,
                z: feet.z,
            },
            direction: [0.0, -1.0, 0.0],
            power: 0.0,
            uncertainty: 0.0,
            inherit: Velocity::default(),
            crit: false,
            pickup,
            weapon: None,
        });
        {
            let p = g.projectiles.get_mut(&id).unwrap();
            let s = p.shot.as_mut().unwrap();
            s.in_ground = true;
            s.shake = 0;
        }
        step(&mut g);
        step(&mut g);
        assert_eq!(g.projectiles.is_empty(), expect_taken, "{pickup:?} {mode:?}");
        let held = player(&g, &c)
            .inventory
            .iter()
            .flatten()
            .any(|s| s.item == item_id("minecraft:arrow"));
        assert_eq!(held, expect_taken && pickup == Pickup::Allowed, "{pickup:?} {mode:?}");
    }
}

#[test]
fn a_stuck_arrow_despawns_after_1200_ticks_and_falls_when_its_block_goes() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "far", 2);
    let _ = c;
    let id = g.spawn_arrow(ShotSpec {
        kind: ProjectileKind::Arrow,
        stack: stack("minecraft:arrow", 1),
        owner: 0,
        owner_uuid: None,
        position: Position {
            x: 5.5,
            y: -57.5,
            z: 5.5,
        },
        direction: [0.0, 0.0, 1.0],
        power: 1.0,
        uncertainty: 0.0,
        inherit: Velocity::default(),
        crit: false,
        pickup: Pickup::Disallowed,
        weapon: None,
    });
    // A block 1 ahead, in front of the arrow.
    assert!(g.set_block(BlockPos::new(5, -58, 7), stone()));
    for _ in 0..4 {
        step(&mut g);
    }
    let p = &g.projectiles[&id];
    assert!(p.shot.as_ref().unwrap().in_ground);
    // Remove the block: the arrow comes loose and falls.
    assert!(g.set_block(BlockPos::new(5, -58, 7), BlockState::AIR));
    for _ in 0..8 {
        step(&mut g);
    }
    let p = &g.projectiles[&id];
    assert!(!p.shot.as_ref().unwrap().in_ground, "it fell off");
    assert!(p.position.y < -58.0);
    // Stuck for good in the floor, it despawns when its life runs out.
    g.projectiles.get_mut(&id).unwrap().shot.as_mut().unwrap().in_ground = true;
    g.projectiles.get_mut(&id).unwrap().velocity = Velocity::default();
    g.projectiles.get_mut(&id).unwrap().position.y = -60.99;
    for _ in 0..3 {
        step(&mut g);
    }
    let shot = g.projectiles.get_mut(&id).unwrap().shot.as_mut().unwrap();
    shot.in_ground = true;
    shot.life = 1198;
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(g.projectiles.is_empty());
}

#[test]
fn an_arrow_hurts_a_player_once_per_invulnerability_window_and_bounces_off_a_second_hit() {
    let mut g = game(4, 4);
    let shooter = loaded(&mut g, "shooter", 2);
    let victim = loaded(&mut g, "victim", 2);
    let base = player(&g, &shooter).position;
    player_mut(&mut g, &victim).position = Position {
        x: base.x,
        y: base.y,
        z: base.z + 4.0,
    };
    let spec = |g: &Game| ShotSpec {
        kind: ProjectileKind::Arrow,
        stack: stack("minecraft:arrow", 1),
        owner: player(g, &shooter).entity_id,
        owner_uuid: Some(player(g, &shooter).profile.uuid),
        position: Position {
            x: base.x,
            y: base.y + 0.9,
            z: base.z + 1.0,
        },
        direction: [0.0, 0.0, 1.0],
        power: 3.0,
        uncertainty: 0.0,
        inherit: Velocity::default(),
        crit: false,
        pickup: Pickup::Allowed,
        weapon: None,
    };
    let first = spec(&g);
    g.spawn_arrow(first);
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(player(&g, &victim).health, 14.0, "ceil(3.0 * 2) damage");
    assert!(g.projectiles.is_empty(), "the arrow is used up by the hit");

    let second = spec(&g);
    let id = g.spawn_arrow(second);
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(player(&g, &victim).health, 14.0, "inside the invulnerability window");
    let arrow = &g.projectiles[&id];
    assert!(speed(arrow) < 0.5, "bounced off at a fraction of its speed");
}

#[test]
fn power_and_punch_change_damage_and_knockback_and_mobs_are_hit() {
    let mut g = game(4, 4);
    let shooter = loaded(&mut g, "shooter", 2);
    let base = player(&g, &shooter).position;
    let zombie = composter_data::entities::id("minecraft:zombie").unwrap();
    let mob = g
        .spawn_mob(
            zombie,
            Position {
                x: base.x,
                y: -60.0,
                z: base.z + 6.0,
            },
        )
        .unwrap();
    let weapon = enchanted("minecraft:bow", &[("minecraft:power", 2), ("minecraft:punch", 1)]);
    g.spawn_arrow(ShotSpec {
        kind: ProjectileKind::Arrow,
        stack: stack("minecraft:arrow", 1),
        owner: player(&g, &shooter).entity_id,
        owner_uuid: None,
        position: Position {
            x: base.x,
            y: base.y + 1.2,
            z: base.z + 1.0,
        },
        direction: [0.0, 0.0, 1.0],
        power: 3.0,
        uncertainty: 0.0,
        inherit: Velocity::default(),
        crit: false,
        pickup: Pickup::Allowed,
        weapon: Some(weapon),
    });
    for _ in 0..3 {
        step(&mut g);
    }
    // Base 2.0 + power II (1.0 + 0.5) = 3.5; ceil(3 * 3.5) = 11 before the zombie's armor.
    let health = g.mobs[&mob].appearance().health;
    assert!((20.0 - health - 11.0 * (1.0 - 0.4 / 25.0)).abs() < 0.05, "health {health}");
    assert!(g.projectiles.is_empty());
    assert!(g.mobs[&mob].velocity.z > 0.5, "punch pushes it along the arrow");
}

#[test]
fn crossbow_loads_after_the_charge_time_and_fires_when_used_again() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "crossbowman", 2);
    give(&mut g, &c, Slot::Inventory(0), Some(enchanted("minecraft:crossbow", &[("minecraft:quick_charge", 3)])));
    give(&mut g, &c, Slot::Inventory(9), Some(stack("minecraft:arrow", 4)));
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..9 {
        step(&mut g);
    }
    assert!(!is_charged(player(&g, &c).inventory[0].as_ref().unwrap()));
    step(&mut g);
    let loaded_crossbow = player(&g, &c).inventory[0].clone().unwrap();
    assert!(is_charged(&loaded_crossbow), "loaded after 10 ticks of Quick Charge III");
    let held = charged_projectiles(&loaded_crossbow);
    assert_eq!(held.len(), 1);
    assert!(!held[0].intangible);
    assert_eq!(count_of(&g, &c, 9), 3);
    c.send(ClientAction::ReleaseItem);
    step(&mut g);
    assert!(is_charged(player(&g, &c).inventory[0].as_ref().unwrap()), "release keeps it loaded");

    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    let fired = player(&g, &c).inventory[0].clone().unwrap();
    assert!(!is_charged(&fired));
    assert_eq!(fired.damage, 1);
    let (_, arrow) = shots(&g).pop().unwrap();
    assert!((speed(arrow) - 3.15).abs() < 0.1, "got {}", speed(arrow));
    assert!(arrow.shot.as_ref().unwrap().crit);
    assert!(player(&g, &c).using.is_none(), "firing is not a use state");
}

#[test]
fn multishot_fires_three_arrows_spread_ten_degrees_and_costs_one_arrow_and_three_durability() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "multi", 2);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(enchanted(
            "minecraft:crossbow",
            &[("minecraft:multishot", 1), ("minecraft:piercing", 2), ("minecraft:quick_charge", 3)],
        )),
    );
    give(&mut g, &c, Slot::Inventory(9), Some(stack("minecraft:arrow", 4)));
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..10 {
        step(&mut g);
    }
    let crossbow = player(&g, &c).inventory[0].clone().unwrap();
    let held = charged_projectiles(&crossbow);
    assert_eq!(held.len(), 3);
    assert_eq!(held.iter().filter(|p| p.intangible).count(), 2);
    assert_eq!(count_of(&g, &c, 9), 3, "one arrow is consumed");
    c.send(ClientAction::ReleaseItem);
    step(&mut g);
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    let mut yaws: Vec<f64> = shots(&g)
        .iter()
        .map(|(_, p)| p.velocity.x.atan2(p.velocity.z).to_degrees())
        .collect();
    assert_eq!(yaws.len(), 3);
    yaws.sort_by(f64::total_cmp);
    for (got, want) in yaws.iter().zip([-10.0, 0.0, 10.0]) {
        assert!((got - want).abs() < 1.5, "{yaws:?}");
    }
    assert!(shots(&g).iter().all(|(_, p)| p.shot.as_ref().unwrap().pierce == 2));
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().damage, 3);
    let pickups: Vec<Pickup> = shots(&g).iter().map(|(_, p)| p.shot.as_ref().unwrap().pickup).collect();
    assert_eq!(pickups.iter().filter(|p| **p == Pickup::Allowed).count(), 1);
    assert_eq!(pickups.iter().filter(|p| **p == Pickup::CreativeOnly).count(), 2);
}

#[test]
fn charged_projectiles_keep_potion_contents() {
    let mut tipped = stack("minecraft:tipped_arrow", 1);
    tipped.meta = Some(Arc::new(ItemMeta {
        disk_components: Some(
            composter_world::ItemDiskComponents::from_nbt(
                composter_nbt::Compound::new().with(
                    "minecraft:potion_contents",
                    composter_nbt::Tag::Compound(
                        composter_nbt::Compound::new().with("potion", composter_nbt::Tag::string("minecraft:poison")),
                    ),
                ),
            )
            .unwrap(),
        ),
        ..ItemMeta::default()
    }));
    let mut crossbow = stack("minecraft:crossbow", 1);
    let loaded = [
        ChargedProjectile {
            stack: tipped.clone(),
            intangible: false,
        },
        ChargedProjectile {
            stack: stack("minecraft:arrow", 1),
            intangible: true,
        },
    ];
    set_charged_projectiles(&mut crossbow, &loaded);
    assert_eq!(charged_projectiles(&crossbow), loaded.to_vec());
    set_charged_projectiles(&mut crossbow, &[]);
    assert_eq!(crossbow, stack("minecraft:crossbow", 1));
}

#[test]
fn trident_needs_ten_ticks_then_flies_at_2_5_and_loyalty_brings_it_back() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "thrower", 2);
    wall(&mut g, 3);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(enchanted("minecraft:trident", &[("minecraft:loyalty", 3)])),
    );
    // Too short: nothing is thrown.
    draw_and_release(&mut g, &c, 5);
    assert!(shots(&g).is_empty());
    assert!(player(&g, &c).inventory[0].is_some());

    draw_and_release(&mut g, &c, 12);
    let (id, trident) = shots(&g).pop().expect("a thrown trident");
    assert_eq!(trident.kind, ProjectileKind::Trident);
    assert!((speed(trident) - 2.5).abs() < 0.1);
    assert!(player(&g, &c).inventory[0].is_none(), "the trident left the hand");
    assert_eq!(trident.stack.damage, 1, "one durability is used");
    assert_eq!(trident.shot.as_ref().unwrap().pickup, Pickup::Allowed);
    // It sticks in the wall, then Loyalty flies it back into the inventory.
    let mut returned = false;
    for _ in 0..200 {
        step(&mut g);
        if player(&g, &c).inventory[0].is_some() {
            returned = true;
            break;
        }
    }
    assert!(returned, "loyalty returned the trident");
    assert!(!g.projectiles.contains_key(&id));
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().damage, 1);
}

#[test]
fn trident_without_loyalty_stays_and_deals_eight() {
    let mut g = game(4, 4);
    let thrower = loaded(&mut g, "thrower", 2);
    let victim = loaded(&mut g, "victim", 2);
    let base = player(&g, &thrower).position;
    player_mut(&mut g, &victim).position = Position {
        x: base.x,
        y: base.y,
        z: base.z + 5.0,
    };
    give(&mut g, &thrower, Slot::Inventory(0), Some(stack("minecraft:trident", 1)));
    draw_and_release(&mut g, &thrower, 12);
    for _ in 0..8 {
        step(&mut g);
    }
    assert_eq!(player(&g, &victim).health, 12.0);
    let (_, trident) = shots(&g).pop().expect("it stays in the world");
    assert!(trident.shot.as_ref().unwrap().dealt_damage);
}

#[test]
fn channeling_calls_lightning_only_in_a_thunderstorm() {
    for storm in [false, true] {
        let mut g = game(4, 4);
        let thrower = loaded(&mut g, "thrower", 2);
        let victim = loaded(&mut g, "victim", 2);
        let base = player(&g, &thrower).position;
        player_mut(&mut g, &victim).position = Position {
            x: base.x,
            y: base.y,
            z: base.z + 5.0,
        };
        if storm {
            g.set_weather(0, 100_000, true, true);
            g.world.weather = crate::game::weather::Weather::new(g.world.weather.state, 1);
            g.world.weather.rain_level = 1.0;
            g.world.weather.thunder_level = 1.0;
        }
        give(
            &mut g,
            &thrower,
            Slot::Inventory(0),
            Some(enchanted("minecraft:trident", &[("minecraft:channeling", 1)])),
        );
        draw_and_release(&mut g, &thrower, 12);
        let mut bolts = 0;
        for _ in 0..8 {
            step(&mut g);
            bolts = bolts.max(g.lightning.len());
        }
        assert!(player(&g, &victim).health <= 12.0, "the trident still hits");
        assert_eq!(bolts, usize::from(storm), "storm: {storm}");
    }
}

#[test]
fn riptide_needs_water_then_flings_the_player_and_spins() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "diver", 2);
    let victim = loaded(&mut g, "victim", 2);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(enchanted("minecraft:trident", &[("minecraft:riptide", 2)])),
    );
    // Dry: the trident does nothing.
    let home = player(&g, &c).position;
    player_mut(&mut g, &victim).position = Position {
        x: home.x,
        y: home.y,
        z: home.z + 10.0,
    };
    c.drain();
    draw_and_release(&mut g, &c, 12);
    assert!(shots(&g).is_empty());
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().damage, 0);
    assert!(
        c.drain()
            .iter()
            .all(|u| !matches!(u, ViewUpdate::Velocity(_)))
    );
    // In water it flings along the view vector (1.5 + 0.75) and keeps the trident.
    let at = player(&g, &c).position;
    let water = composter_data::blocks::default_state("minecraft:water").unwrap();
    assert!(g.set_block(
        BlockPos::new(
            at.x.floor() as i32,
            at.y.floor() as i32,
            at.z.floor() as i32
        ),
        water
    ));
    draw_and_release(&mut g, &c, 12);
    assert!(shots(&g).is_empty(), "a riptide trident is not thrown");
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().damage, 1);
    step(&mut g);
    let updates = c.drain();
    let v = updates
        .iter()
        .find_map(|u| match u {
            ViewUpdate::Velocity(v) => Some(*v),
            _ => None,
        })
        .expect("velocity");
    let len = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
    assert!((len - 2.25).abs() < 1e-4, "{len}");
    assert!(player(&g, &c).spin_ticks > 0);
    // The spinning player's own Bedrock client gets the `DAMAGENEARBYMOBS` flag.
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, ViewUpdate::SpinAttack { active: true }))
    );
    // The spin hurts the first living thing it touches (8) and ends.
    player_mut(&mut g, &victim).position = Position {
        x: at.x,
        y: at.y,
        z: at.z + 0.5,
    };
    step(&mut g);
    assert_eq!(player(&g, &victim).health, 12.0);
    assert_eq!(player(&g, &c).spin_ticks, 0);
}

#[test]
fn a_raised_shield_blocks_the_front_not_the_back_and_wears_down() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "defender", 2);
    let watcher = loaded(&mut g, "watcher", 2);
    give(&mut g, &c, Slot::Inventory(0), Some(stack("minecraft:shield", 1)));
    let me = index_of(&g, &c);
    let here = player(&g, &c).position;
    let front = Position {
        x: here.x,
        y: here.y,
        z: here.z + 3.0,
    };
    let behind = Position {
        x: here.x,
        y: here.y,
        z: here.z - 3.0,
    };
    let hit = DamageCause::Attack {
        attacker: fresh_uuid(),
    };

    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..4 {
        step(&mut g);
    }
    // Not raised yet after 4 ticks.
    assert!(g.damage_player_from(me, hit, 2.0, Some(front), false));
    g.players[me].health = 20.0;
    g.players[me].invuln_ticks = 0;
    step(&mut g);
    step(&mut g);
    let mut watcher = watcher;
    assert!(watcher.drain().iter().any(|u| matches!(u,
        ViewUpdate::EntityUse { using: Some(Hand::Main), blocking: true, .. })));
    g.players[me].health = 20.0;
    g.players[me].invuln_ticks = 0;

    assert!(!g.damage_player_from(me, hit, 6.0, Some(front), false), "blocked");
    assert_eq!(player(&g, &c).health, 20.0);
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().damage, 7, "floor(1 + 6)");
    assert!(g.damage_player_from(me, hit, 4.0, Some(behind), false), "from behind");
    assert_eq!(player(&g, &c).health, 16.0);
    // A piercing arrow gets through.
    g.players[me].invuln_ticks = 0;
    assert!(g.damage_player_from(me, DamageCause::Projectile { shooter: None }, 3.0, Some(front), true));
    // Fall damage ignores shields.
    g.players[me].invuln_ticks = 0;
    assert!(g.damage_player_from(me, DamageCause::Fall, 1.0, None, false));
}

#[test]
fn a_shield_stops_an_arrow_which_bounces_off() {
    let mut g = game(4, 4);
    let shooter = loaded(&mut g, "shooter", 2);
    let defender = loaded(&mut g, "defender", 2);
    let base = player(&g, &shooter).position;
    player_mut(&mut g, &defender).position = Position {
        x: base.x,
        y: base.y,
        z: base.z + 4.0,
    };
    // The defender faces the shooter (yaw 180 looks towards -z).
    player_mut(&mut g, &defender).rotation = Rotation {
        yaw: 180.0,
        pitch: 0.0,
    };
    give(&mut g, &defender, Slot::Inventory(0), Some(stack("minecraft:shield", 1)));
    defender.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..6 {
        step(&mut g);
    }
    let id = g.spawn_arrow(ShotSpec {
        kind: ProjectileKind::Arrow,
        stack: stack("minecraft:arrow", 1),
        owner: player(&g, &shooter).entity_id,
        owner_uuid: None,
        position: Position {
            x: base.x,
            y: base.y + 0.9,
            z: base.z + 1.0,
        },
        direction: [0.0, 0.0, 1.0],
        power: 3.0,
        uncertainty: 0.0,
        inherit: Velocity::default(),
        crit: false,
        pickup: Pickup::Allowed,
        weapon: None,
    });
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(player(&g, &defender).health, 20.0);
    assert!(g.projectiles.contains_key(&id), "it bounced instead of disappearing");
}

#[test]
fn an_axe_disables_the_shield_for_100_ticks() {
    let mut g = game(4, 4);
    let attacker = loaded(&mut g, "attacker", 2);
    let defender = loaded(&mut g, "defender", 2);
    let base = player(&g, &attacker).position;
    player_mut(&mut g, &defender).position = Position {
        x: base.x,
        y: base.y,
        z: base.z + 1.5,
    };
    player_mut(&mut g, &defender).rotation = Rotation {
        yaw: 180.0,
        pitch: 0.0,
    };
    give(&mut g, &defender, Slot::Inventory(0), Some(stack("minecraft:shield", 1)));
    give(&mut g, &attacker, Slot::Inventory(0), Some(stack("minecraft:iron_axe", 1)));
    settle(&mut g);
    defender.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..6 {
        step(&mut g);
    }
    assert!(player(&g, &defender).use_state().is_some_and(|(_, up)| up));
    let target = player(&g, &defender).entity_id;
    player_mut(&mut g, &attacker).attack_ticks = 20;
    let mut defender = defender;
    defender.drain();
    attacker.send(ClientAction::Attack { target });
    step(&mut g);
    assert_eq!(player(&g, &defender).health, 20.0, "the blow was blocked");
    assert!(player(&g, &defender).using.is_none(), "the shield went down");
    assert!(defender.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::ItemCooldown { item, ticks: 100 } if item == "minecraft:shield"
    )));
    defender.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    assert!(player(&g, &defender).using.is_none(), "cannot raise it again yet");
    for _ in 0..100 {
        step(&mut g);
    }
    defender.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    assert!(player(&g, &defender).using.is_some());
}

#[test]
fn arrows_survive_an_nbt_round_trip_with_their_java_fields() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "owner", 2);
    let owner_uuid = player(&g, &c).profile.uuid;
    let mut tipped = stack("minecraft:tipped_arrow", 1);
    tipped.meta = Some(Arc::new(ItemMeta {
        disk_components: Some(
            composter_world::ItemDiskComponents::from_nbt(composter_nbt::Compound::new().with(
                "minecraft:potion_contents",
                composter_nbt::Tag::Compound(
                    composter_nbt::Compound::new().with("potion", composter_nbt::Tag::string("minecraft:swiftness")),
                ),
            ))
            .unwrap(),
        ),
        ..ItemMeta::default()
    }));
    let weapon = enchanted("minecraft:bow", &[("minecraft:power", 3), ("minecraft:flame", 1)]);
    let id = g.spawn_arrow(ShotSpec {
        kind: ProjectileKind::Arrow,
        stack: tipped.clone(),
        owner: player(&g, &c).entity_id,
        owner_uuid: Some(owner_uuid),
        position: Position {
            x: 10.5,
            y: -50.25,
            z: -3.125,
        },
        direction: [0.2, 0.3, 1.0],
        power: 2.0,
        uncertainty: 0.0,
        inherit: Velocity::default(),
        crit: true,
        pickup: Pickup::CreativeOnly,
        weapon: Some(weapon),
    });
    {
        let s = g.projectiles.get_mut(&id).unwrap().shot.as_mut().unwrap();
        s.life = 77;
        s.shake = 3;
        s.in_ground = true;
        s.base_damage = 2.5;
    }
    let original = &g.projectiles[&id];
    let nbt = original.to_nbt().expect("serialisable");
    // The Java field names.
    for key in [
        "id", "Pos", "Motion", "Rotation", "UUID", "Owner", "life", "shake", "inGround", "pickup",
        "damage", "crit", "PierceLevel", "item", "weapon", "Fire",
    ] {
        assert!(nbt.get(key).is_some(), "missing {key}");
    }
    let mut bytes = Vec::new();
    composter_nbt::write_network(&composter_nbt::Tag::Compound(nbt), &mut bytes).unwrap();
    let composter_nbt::Tag::Compound(read) = composter_nbt::read_network(
        &mut bytes.as_slice(),
        composter_nbt::Limits {
            max_depth: 64,
            max_bytes: 1 << 20,
        },
    )
    .unwrap() else {
        panic!("compound")
    };
    let stored = Projectile::from_nbt(&read).expect("readable");
    assert_eq!(stored.uuid, original.uuid);
    assert_eq!(stored.position, original.position);
    assert_eq!(stored.velocity, original.velocity);
    assert_eq!(stored.rotation, original.rotation);
    assert_eq!(stored.stack, tipped, "the potion contents are kept");
    let (a, b) = (&stored.shot, original.shot.as_ref().unwrap());
    assert_eq!(
        (a.life, a.shake, a.in_ground, a.crit, a.pierce, a.pickup, a.owner_uuid, a.fire_ticks),
        (b.life, b.shake, b.in_ground, b.crit, b.pierce, b.pickup, b.owner_uuid, b.fire_ticks)
    );
    assert_eq!(a.base_damage, 2.5);
    let ids = |w: &Option<ItemStack>| {
        let mut v: Vec<(u16, u8)> = w
            .as_ref()
            .and_then(|w| w.meta.as_ref())
            .map(|m| m.enchantments.iter().map(|e| (e.id, e.level)).collect())
            .unwrap_or_default();
        v.sort_unstable();
        v
    };
    assert_eq!(ids(&a.weapon), ids(&b.weapon));
    assert!(a.fire_ticks > 0, "flame keeps the arrow burning");
    // Restoring puts it back in the world with the owner resolved to its entity id.
    g.projectiles.clear();
    let id = g.restore_shot(stored);
    assert_eq!(g.projectiles[&id].owner, player(&g, &c).entity_id);
    assert_eq!(
        g.projectiles[&id].shot.as_ref().unwrap().display(ProjectileKind::Arrow, &tipped),
        ProjectileStateData {
            crit: true,
            in_ground: true,
            pierce_level: 0,
            on_fire: true,
            loyalty: 0,
            foil: false
        }
    );
}

#[test]
fn arrows_go_through_the_entity_storage_record() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "owner", 2);
    let owner_uuid = player(&g, &c).profile.uuid;
    let id = g.spawn_arrow(ShotSpec {
        kind: ProjectileKind::Arrow,
        stack: stack("minecraft:arrow", 1),
        owner: player(&g, &c).entity_id,
        owner_uuid: Some(owner_uuid),
        position: Position {
            x: 3.5,
            y: -50.0,
            z: 3.5,
        },
        direction: [0.0, 0.0, 1.0],
        power: 2.0,
        uncertainty: 0.0,
        inherit: Velocity::default(),
        crit: true,
        pickup: Pickup::CreativeOnly,
        weapon: None,
    });
    let record = g.projectiles[&id].to_record(Some(owner_uuid));
    let (position, velocity) = (g.projectiles[&id].position, g.projectiles[&id].velocity);
    g.projectiles.clear();
    let id = g.restore_projectile(record).expect("restored");
    let arrow = &g.projectiles[&id];
    assert_eq!((arrow.position, arrow.velocity), (position, velocity));
    let shot = arrow.shot.as_ref().unwrap();
    assert!(shot.crit);
    assert_eq!(shot.pickup, Pickup::CreativeOnly);
    assert_eq!(arrow.owner, player(&g, &c).entity_id);
}
