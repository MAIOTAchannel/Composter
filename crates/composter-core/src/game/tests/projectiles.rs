use super::*;
use crate::session::{ChickenVariant, ProjectileKind};

#[test]
fn throwable_items_consume_one_from_the_selected_hand_and_move_until_impact() {
    for (item, kind, hand) in [
        ("minecraft:snowball", ProjectileKind::Snowball, Hand::Main),
        ("minecraft:blue_egg", ProjectileKind::Egg, Hand::Off),
    ] {
        let mut g = game(4, 4);
        let mut client = loaded(&mut g, "thrower", 2);
        let slot = Slot::Inventory(g.hand_slot(0, hand) as u8);
        give(&mut g, &client, slot, Some(stack(item, 2)));
        client.drain();
        let owner = player(&g, &client).entity_id;
        client.send(ClientAction::UseItem { hand });
        step(&mut g);
        let (id, launch) = client
            .drain()
            .into_iter()
            .find_map(|update| match update {
                ViewUpdate::EntitySpawn(spawn) => match spawn.kind {
                    EntityKind::Projectile {
                        kind: actual,
                        owner: actual_owner,
                        stack: visual,
                    } => {
                        assert_eq!(
                            (actual, actual_owner, visual),
                            (kind, owner, stack(item, 1))
                        );
                        assert!((1.45..1.55).contains(&spawn.velocity.z));
                        Some((spawn.entity_id, spawn.position))
                    }
                    _ => None,
                },
                _ => None,
            })
            .expect("spawn for thrower");
        let Slot::Inventory(index) = slot else {
            unreachable!()
        };
        assert_eq!(
            player(&g, &client).inventory[usize::from(index)],
            Some(stack(item, 1))
        );
        step(&mut g);
        let moved = client
            .drain()
            .into_iter()
            .find_map(|update| match update {
                ViewUpdate::EntityMove {
                    entity_id,
                    position,
                    ..
                } if entity_id == id => Some(position),
                _ => None,
            })
            .expect("flight update");
        assert!(moved.z > launch.z && moved.y < launch.y);
        // The projectile must hit this wall before completing its next step.
        for y in [-59, -58] {
            assert!(g.set_block(
                BlockPos::new(0, y, 3),
                composter_data::blocks::default_state("minecraft:stone").unwrap()
            ));
        }
        step(&mut g);
        assert!(g.projectiles.is_empty());
        assert!(client.drain().into_iter().any(|update| matches!(update,
            ViewUpdate::EntityDespawn(ids) if ids == vec![id])));
    }
}

#[test]
fn pearl_teleports_its_owner_and_deals_five_damage_with_a_shared_hand_cooldown() {
    let mut g = game(4, 4);
    let mut client = loaded(&mut g, "pearler", 2);
    let pearl = "minecraft:ender_pearl";
    give(&mut g, &client, Slot::Inventory(0), Some(stack(pearl, 2)));
    let off = g.hand_slot(0, Hand::Off);
    give(
        &mut g,
        &client,
        Slot::Inventory(off as u8),
        Some(stack(pearl, 2)),
    );
    let start = player(&g, &client).position;
    for y in [-59, -58] {
        assert!(g.set_block(
            BlockPos::new(0, y, 4),
            composter_data::blocks::default_state("minecraft:stone").unwrap()
        ));
    }
    client.drain();
    client.send(ClientAction::UseItem { hand: Hand::Main });
    client.send(ClientAction::UseItem { hand: Hand::Off });
    step(&mut g);
    assert_eq!(g.projectiles.len(), 1);
    assert_eq!(player(&g, &client).inventory[0], Some(stack(pearl, 1)));
    assert_eq!(player(&g, &client).inventory[off], Some(stack(pearl, 2)));
    for _ in 0..4 {
        step(&mut g);
    }
    let landed = player(&g, &client).position;
    assert!(landed.z > start.z + 1.0 && landed.z < 4.0);
    assert_eq!(player(&g, &client).health, 15.0);
    assert!(g.projectiles.is_empty());
    assert_eq!(teleports(&client.drain()), vec![landed]);
}

#[test]
fn thrown_egg_can_hatch_zero_one_or_four_chicks_once() {
    // These SplitMix64 seeds select each branch at the point of impact.
    for (seed, expected, item, variant) in [
        (0, 0, "minecraft:egg", ChickenVariant::Temperate),
        (8, 1, "minecraft:egg", ChickenVariant::Temperate),
        (8, 1, "minecraft:blue_egg", ChickenVariant::Cold),
        (298, 4, "minecraft:brown_egg", ChickenVariant::Warm),
    ] {
        let mut g = game(4, 4);
        let c = loaded(&mut g, "eggthrower", 2);
        let stone = composter_data::blocks::default_state("minecraft:stone").unwrap();
        assert!(g.set_block(BlockPos::new(0, -59, 1), stone));
        give(&mut g, &c, Slot::Inventory(0), Some(stack(item, 1)));
        step(&mut g);
        // Thrown between ticks: the egg first moves (and lands) in the next projectile tick.
        let i = index_of(&g, &c);
        g.use_item(i, Hand::Main, None);
        assert_eq!(g.projectiles.len(), 1);
        assert!(g.mobs.is_empty());
        g.rng = Rng::new(seed);
        g.tick_projectiles();
        assert!(g.projectiles.is_empty());
        assert_eq!(g.mobs.len(), expected, "seed {seed}");
        let chicken = composter_data::entities::id("minecraft:chicken").unwrap();
        assert!(g.mobs.values().all(|mob| {
            let state = mob.appearance();
            state.kind == chicken && state.baby && state.chicken_variant == Some(variant)
        }));
        step(&mut g);
        step(&mut g);
        assert_eq!(g.mobs.len(), expected, "egg hatched twice for seed {seed}");
    }
}

#[test]
fn a_thrown_bottle_o_enchanting_breaks_into_three_to_eleven_points() {
    let mut seen = std::collections::BTreeSet::new();
    let mut g = game(4, 4);
    let client = loaded(&mut g, "thrower", 2);
    let i = index_of(&g, &client);
    for n in 0..40u8 {
        g.orbs.clear();
        let slot = Slot::Inventory(g.hand_slot(i, Hand::Main) as u8);
        give(&mut g, &client, slot, Some(stack("minecraft:experience_bottle", 2)));
        // Aim at the ground a few blocks ahead.
        client.send(ClientAction::UseItemWithRotation {
            hand: Hand::Main,
            rotation: Rotation {
                yaw: f32::from(n) * 9.0,
                pitch: 60.0,
            },
        });
        step(&mut g);
        assert_eq!(g.projectiles.len(), 1);
        let bottle = g.projectiles.values().next().unwrap();
        assert_eq!(bottle.kind, ProjectileKind::ExperienceBottle);
        let speed = (bottle.velocity.x.powi(2) + bottle.velocity.z.powi(2)).sqrt();
        assert!(speed < 0.8, "thrown at 0.7: {speed}");
        for _ in 0..60 {
            step(&mut g);
            if g.projectiles.is_empty() {
                break;
            }
        }
        assert!(g.projectiles.is_empty(), "the bottle broke");
        assert_eq!(
            player(&g, &client).inventory[usize::from(player(&g, &client).held)]
                .as_ref()
                .map(|s| s.count),
            Some(1)
        );
        let points: i32 = g.orbs.values().map(|o| o.value * o.count as i32).sum();
        assert!((3..=11).contains(&points), "{points}");
        seen.insert(points);
    }
    assert!(seen.len() > 3, "the amount varies: {seen:?}");
}
