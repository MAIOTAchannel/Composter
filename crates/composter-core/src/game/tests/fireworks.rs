//! Firework rockets: flight, the burst, damage, use on a block and the crossbow.

use std::sync::Arc;

use composter_nbt::{Compound, Tag};
use composter_world::ItemDiskComponents;

use super::*;
use crate::charged::{ChargedProjectile, charged_projectiles, set_charged_projectiles};
use crate::session::{EntityStatus, ItemMeta, ProjectileKind};

/// A rocket with `flight` seconds and `explosions` star effects.
fn rocket(flight: i8, explosions: usize) -> ItemStack {
    let mut s = stack("minecraft:firework_rocket", 3);
    let star = Compound::new().with("shape", "small_ball");
    let fireworks = Compound::new()
        .with("flight_duration", flight)
        .with("explosions", vec![Tag::Compound(star); explosions]);
    let components = Compound::new().with("minecraft:fireworks", fireworks);
    s.meta = Some(Arc::new(ItemMeta {
        disk_components: Some(ItemDiskComponents::from_nbt(components).unwrap()),
        ..ItemMeta::default()
    }));
    s
}

fn rockets(g: &Game) -> Vec<i32> {
    g.projectiles
        .iter()
        .filter(|(_, p)| p.kind == ProjectileKind::Firework)
        .map(|(id, _)| *id)
        .collect()
}

#[test]
fn a_rocket_rises_and_bursts_after_its_lifetime_with_an_event() {
    let mut g = game(4, 4);
    let mut watcher = loaded(&mut g, "watcher", 2);
    let at = player(&g, &watcher).position;
    let id = g.spawn_firework(
        0,
        rocket(1, 1),
        Position {
            x: at.x + 3.0,
            y: at.y + 1.0,
            z: at.z,
        },
        None,
        false,
    );
    let lifetime = g.projectiles[&id].firework.unwrap().lifetime;
    assert!((20..=31).contains(&lifetime), "{lifetime}");
    step(&mut g);
    step(&mut g);
    let rising = g.projectiles[&id].position.y;
    step(&mut g);
    assert!(g.projectiles[&id].position.y > rising, "it climbs");
    assert!(g.projectiles[&id].velocity.y > 0.05);
    watcher.drain();
    for _ in 0..40 {
        step(&mut g);
    }
    assert!(!g.projectiles.contains_key(&id), "burst");
    let burst = watcher.drain().into_iter().any(|u| {
        matches!(u, ViewUpdate::EntityStatus { entity_id, status: EntityStatus::FireworkExplode } if entity_id == id)
    });
    assert!(burst, "observers get the burst event");
}

#[test]
fn a_burst_hurts_what_is_near_in_proportion_to_the_distance() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "bystander", 2);
    let at = player(&g, &c).position;
    let id = g.spawn_firework(0, rocket(0, 2), at, None, true);
    g.projectiles.get_mut(&id).unwrap().velocity = Velocity {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    g.projectiles
        .get_mut(&id)
        .unwrap()
        .firework
        .as_mut()
        .unwrap()
        .lifetime = 1;
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(!g.projectiles.contains_key(&id));
    // 5 + 2 * 2 = 9 at distance 0, with the armor-less explosion damage.
    assert!(
        player(&g, &c).health < 20.0 - 4.0,
        "{}",
        player(&g, &c).health
    );
}

#[test]
fn a_rocket_without_effects_does_not_hurt() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "bystander", 2);
    let at = player(&g, &c).position;
    let id = g.spawn_firework(0, rocket(0, 0), at, None, true);
    g.projectiles
        .get_mut(&id)
        .unwrap()
        .firework
        .as_mut()
        .unwrap()
        .lifetime = 1;
    for _ in 0..4 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).health, 20.0);
}

#[test]
fn using_a_rocket_on_a_block_launches_it_from_the_face() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "pyro", 2);
    give(&mut g, &c, Slot::Inventory(0), Some(rocket(0, 1)));
    let floor = BlockPos::new(2, -61, 2);
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: floor,
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    step(&mut g);
    let ids = rockets(&g);
    assert_eq!(ids.len(), 1);
    let p = &g.projectiles[&ids[0]];
    // Used between ticks, the rocket has already flown its first tick (a tiny random sideways drift).
    assert!((p.position.x - 2.5).abs() < 0.01 && (p.position.z - 2.5).abs() < 0.01);
    assert!((p.position.y - (-60.0 + 0.15)).abs() < 0.2);
    assert_eq!(
        player(&g, &c).inventory[0].as_ref().unwrap().count,
        2,
        "one rocket is used"
    );
}

#[test]
fn a_crossbow_shoots_a_rocket_at_an_angle_without_acceleration() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "gunner", 2);
    let mut crossbow = stack("minecraft:crossbow", 1);
    set_charged_projectiles(
        &mut crossbow,
        &[ChargedProjectile {
            stack: {
                let mut r = rocket(1, 1);
                r.count = 1;
                r
            },
            intangible: false,
        }],
    );
    assert_eq!(charged_projectiles(&crossbow).len(), 1);
    give(&mut g, &c, Slot::Inventory(0), Some(crossbow));
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    let ids = rockets(&g);
    assert_eq!(ids.len(), 1, "fired");
    let fw = g.projectiles[&ids[0]].firework.unwrap();
    assert!(fw.at_angle);
    let v = g.projectiles[&ids[0]].velocity;
    assert!(((v.x * v.x + v.y * v.y + v.z * v.z).sqrt() - 1.6).abs() < 0.1);
    // Three points of wear.
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().damage, 3);
}

#[test]
fn the_flight_state_survives_a_record() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "keeper", 2);
    let id = g.spawn_firework(
        0,
        rocket(2, 1),
        Position {
            x: 1.0,
            y: -50.0,
            z: 1.0,
        },
        None,
        true,
    );
    let record = g.projectiles[&id].to_record(None);
    let lifetime = g.projectiles[&id].firework.unwrap().lifetime;
    let back = g.restore_projectile(record).expect("restored");
    let fw = g.projectiles[&back].firework.unwrap();
    assert_eq!(fw.lifetime, lifetime);
    assert!(fw.at_angle);
}
