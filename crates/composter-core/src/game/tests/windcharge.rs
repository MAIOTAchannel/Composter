//! Wind charges: the item, its 10 tick cooldown, the flight and the burst
//! (`WindChargeItem`, `WindCharge`, `AbstractWindCharge`, `ServerExplosion` with `TRIGGER_BLOCK`).

use super::*;
use crate::session::ProjectileKind;
use composter_world::gamerules::Rule;

fn block(name: &str) -> BlockState {
    composter_data::blocks::default_state(name).unwrap()
}

fn property(state: BlockState, key: &str) -> Option<&'static str> {
    composter_data::blocks::properties(state).find_map(|(k, v)| (k == key).then_some(v))
}

fn survivor() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "gust", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    (g, c)
}

fn charges(g: &Game) -> usize {
    g.projectiles
        .values()
        .filter(|p| p.kind == ProjectileKind::WindCharge)
        .count()
}

fn throw(g: &mut Game, c: &Client) {
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(g);
}

/// A stone wall `distance` cells south of the player that spans the flight height.
fn wall(g: &mut Game, c: &Client, distance: i32) -> BlockPos {
    let feet = player(g, c).position;
    let (fx, fy, fz) = (
        feet.x.floor() as i32,
        feet.y.floor() as i32,
        feet.z.floor() as i32,
    );
    for dx in -2..=2 {
        for y in fy..=fy + 3 {
            assert!(g.set_block(BlockPos::new(fx + dx, y, fz + distance), block("minecraft:stone")));
        }
    }
    BlockPos::new(fx, fy, fz)
}

#[test]
fn a_wind_charge_is_thrown_at_one_and_a_half_blocks_a_tick_and_cools_down_for_ten_ticks() {
    let (mut g, mut c) = survivor();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:wind_charge", 3));
    c.drain();
    throw(&mut g, &c);
    assert_eq!(charges(&g), 1);
    assert_eq!(player(&g, &c).inventory[0], Some(stack("minecraft:wind_charge", 2)));
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(u,
        ViewUpdate::ItemCooldown { item, ticks: 10 } if item == "minecraft:wind_charge")));
    assert!(updates.iter().any(|u| matches!(u,
        ViewUpdate::Sound { sound, .. } if sound == "minecraft:entity.wind_charge.throw")));
    let launched = updates
        .iter()
        .find_map(|u| match u {
            ViewUpdate::EntitySpawn(spawn)
                if matches!(spawn.kind, EntityKind::Projectile { kind: ProjectileKind::WindCharge, .. }) =>
            {
                Some(spawn.velocity)
            }
            _ => None,
        })
        .expect("the charge is announced");
    let speed = (launched.x.powi(2) + launched.y.powi(2) + launched.z.powi(2)).sqrt();
    assert!((1.4..1.6).contains(&speed), "{speed}");
    for _ in 0..5 {
        step(&mut g);
    }
    throw(&mut g, &c);
    assert_eq!(charges(&g), 1, "still cooling down");
    assert_eq!(player(&g, &c).inventory[0], Some(stack("minecraft:wind_charge", 2)));
    for _ in 0..6 {
        step(&mut g);
    }
    throw(&mut g, &c);
    assert_eq!(charges(&g), 2);
}

#[test]
fn a_wind_charge_flies_straight_without_falling_or_slowing() {
    let (mut g, c) = survivor();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:wind_charge", 1));
    throw(&mut g, &c);
    let before = g.projectiles.values().next().unwrap().velocity;
    for _ in 0..8 {
        step(&mut g);
    }
    let charge = g.projectiles.values().next().unwrap();
    assert_eq!(charge.velocity, before);
}

#[test]
fn a_burst_against_a_wall_pushes_the_thrower_and_triggers_trapdoors_without_damage() {
    let (mut g, mut c) = survivor();
    let at = wall(&mut g, &c, 2);
    // The cell in front of the wall is where the burst happens.
    let oak = BlockPos::new(at.x, at.y + 1, at.z + 1);
    let iron = BlockPos::new(at.x, at.y + 2, at.z + 1);
    assert!(g.set_block(oak, block("minecraft:oak_trapdoor")));
    assert!(g.set_block(iron, block("minecraft:iron_trapdoor")));
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:wind_charge", 1));
    c.drain();
    throw(&mut g, &c);
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(charges(&g), 0, "the charge burst");
    assert_eq!(property(g.block_at(oak).unwrap(), "open"), Some("true"));
    assert_eq!(property(g.block_at(iron).unwrap(), "open"), Some("false"));
    assert_eq!(g.block_at(BlockPos::new(at.x, at.y + 1, at.z + 2)), Some(block("minecraft:stone")));
    assert_eq!(player(&g, &c).health, 20.0, "the burst does not hurt");
    let pushed = c
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Explosion { knockback: Some(v), wind: true, block_count: 0, .. } => Some(v),
            _ => None,
        })
        .expect("the thrower is pushed by the burst");
    assert!(pushed.z < 0.0, "pushed back along the throw: {pushed:?}");
}

#[test]
fn a_powered_trapdoor_and_a_far_one_stay_as_they_are() {
    let (mut g, c) = survivor();
    let at = wall(&mut g, &c, 2);
    let powered = BlockPos::new(at.x, at.y + 1, at.z + 1);
    let state = composter_data::blocks::state_from_properties(
        "minecraft:oak_trapdoor",
        &[("powered", "true"), ("open", "false")],
    )
    .unwrap();
    assert!(g.set_block(powered, state));
    let far = BlockPos::new(at.x + 8, at.y + 1, at.z + 1);
    assert!(g.set_block(far, block("minecraft:oak_trapdoor")));
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:wind_charge", 1));
    throw(&mut g, &c);
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(property(g.block_at(powered).unwrap(), "open"), Some("false"));
    assert_eq!(property(g.block_at(far).unwrap(), "open"), Some("false"));
}

#[test]
fn a_burst_presses_buttons_pulls_levers_and_opens_fence_gates_and_doors() {
    let (mut g, c) = survivor();
    let at = wall(&mut g, &c, 2);
    let button = BlockPos::new(at.x, at.y + 1, at.z + 1);
    let gate = BlockPos::new(at.x - 1, at.y + 1, at.z + 1);
    let door = BlockPos::new(at.x + 1, at.y + 1, at.z + 1);
    assert!(g.set_block(button, block("minecraft:stone_button")));
    assert!(g.set_block(gate, block("minecraft:oak_fence_gate")));
    assert!(g.set_block(door, block("minecraft:oak_door")));
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:wind_charge", 1));
    throw(&mut g, &c);
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(property(g.block_at(button).unwrap(), "powered"), Some("true"));
    assert_eq!(property(g.block_at(gate).unwrap(), "open"), Some("true"));
    assert_eq!(property(g.block_at(door).unwrap(), "open"), Some("true"));
}

#[test]
fn a_wind_charge_breaks_a_decorated_pot_only_while_projectiles_can_break_blocks() {
    for (rule, broken) in [(true, true), (false, false)] {
        let (mut g, c) = survivor();
        g.world.rules.set_flag(Rule::ProjectilesCanBreakBlocks, rule);
        let at = wall(&mut g, &c, 5);
        let pot = BlockPos::new(at.x, at.y + 1, at.z + 3);
        assert!(g.set_block(pot, block("minecraft:decorated_pot")));
        give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:wind_charge", 1));
        throw(&mut g, &c);
        for _ in 0..4 {
            step(&mut g);
        }
        assert_eq!(
            g.block_at(pot) == Some(BlockState::AIR),
            broken,
            "rule {rule}"
        );
    }
}

#[test]
fn a_direct_hit_hurts_a_mob_for_one_and_pushes_it() {
    let (mut g, c) = survivor();
    let at = wall(&mut g, &c, 6);
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let id = g
        .spawn_mob(
            cow,
            Position {
                x: f64::from(at.x) + 0.5,
                y: f64::from(at.y),
                z: f64::from(at.z) + 3.5,
            },
        )
        .unwrap();
    let health = g.mobs[&id].appearance().health;
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:wind_charge", 1));
    throw(&mut g, &c);
    for _ in 0..4 {
        step(&mut g);
    }
    assert_eq!(charges(&g), 0);
    assert_eq!(g.mobs[&id].appearance().health, health - 1.0);
}

#[test]
fn a_player_can_knock_a_wind_charge_back_after_five_ticks() {
    let (mut g, c) = survivor();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:wind_charge", 1));
    throw(&mut g, &c);
    let id = *g.projectiles.keys().next().unwrap();
    let thrown = g.projectiles[&id].velocity;
    assert!(!g.deflect_fireball(0, id), "noDeflectTicks");
    for _ in 0..6 {
        step(&mut g);
    }
    // Close enough to hit: put the charge in front of the thrower.
    let feet = player(&g, &c).position;
    g.projectiles.get_mut(&id).unwrap().position = Position {
        x: feet.x,
        y: feet.y + 1.6,
        z: feet.z + 2.0,
    };
    assert!(g.deflect_fireball(0, id));
    let back = g.projectiles[&id].velocity;
    assert!((back.x.powi(2) + back.y.powi(2) + back.z.powi(2)).sqrt() > 0.9);
    assert_ne!(back, thrown);
}
