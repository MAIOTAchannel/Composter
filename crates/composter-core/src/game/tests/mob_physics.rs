//! Mob falling, fall damage and `NoAI`, as measured by the entity oracle
//! (`docs/parity/game/entity-scenarios.tsv`: `cow_fall_damage`, `cow_sword_hit`).

use super::*;

const FLOOR: i32 = -40;

fn world() -> (Game, Client) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "watcher", 4);
    g.console_command("gamerule spawn_mobs false");
    g.console_command(&format!("fill -2 {FLOOR} -2 6 {FLOOR} 6 minecraft:stone"));
    (g, c)
}

fn drop_mob(g: &mut Game, name: &str, height: f64) -> i32 {
    let kind = composter_data::entities::id(name).unwrap();
    let at = Position {
        x: 2.5,
        y: f64::from(FLOOR) + 1.0 + height,
        z: 2.5,
    };
    g.spawn_mob(kind, at).unwrap()
}

#[test]
fn a_falling_mob_moves_with_last_ticks_velocity_then_gains_gravity() {
    let (mut g, _c) = world();
    let cow = drop_mob(&mut g, "minecraft:cow", 11.0);
    let start = g.mobs[&cow].position.y;
    step(&mut g);
    // `LivingEntity.travel`: the move uses the old velocity (0), gravity applies afterwards.
    assert_eq!(g.mobs[&cow].position.y, start);
    assert!((g.mobs[&cow].velocity.y + 0.0784).abs() < 1e-9);
    step(&mut g);
    assert!((g.mobs[&cow].position.y - (start - 0.0784)).abs() < 1e-9);
}

#[test]
fn a_cow_dropped_eleven_blocks_takes_eight_damage_and_does_not_panic() {
    let (mut g, _c) = world();
    let cow = drop_mob(&mut g, "minecraft:cow", 11.0);
    for _ in 0..19 {
        step(&mut g);
    }
    let mob = &g.mobs[&cow];
    assert!(mob.on_ground);
    assert_eq!(mob.health, 2.0, "floor(11 - 3) = 8 damage");
    // On the ground the velocity keeps the one tick of gravity, as vanilla reports it.
    assert!((mob.velocity.y + 0.0784).abs() < 1e-9);
    assert_eq!(mob.beh.fauna.panic_hit, 0, "a fall does not make it flee");
}

#[test]
fn fall_damage_immune_species_and_hay_bales() {
    let (mut g, _c) = world();
    let chicken = drop_mob(&mut g, "minecraft:chicken", 11.0);
    for _ in 0..60 {
        step(&mut g);
    }
    assert_eq!(g.mobs[&chicken].health, 4.0, "#fall_damage_immune");

    let (mut g, _c) = world();
    g.console_command(&format!("setblock 2 {FLOOR} 2 minecraft:hay_block"));
    let cow = drop_mob(&mut g, "minecraft:cow", 11.0);
    for _ in 0..25 {
        step(&mut g);
    }
    // HayBlock.fallOn: floor(8 * 0.2) = 1.
    assert_eq!(g.mobs[&cow].health, 9.0);
}

#[test]
fn a_no_ai_mob_neither_falls_nor_walks_but_takes_damage() {
    let (mut g, _c) = world();
    g.console_command(&format!(
        "summon minecraft:cow 2.5 {} 2.5 {{NoAI:1b,Motion:[0.0d,0.5d,0.0d]}}",
        FLOOR + 6
    ));
    let (&cow, _) = g.mobs.iter().next().unwrap();
    assert!(g.mobs[&cow].no_ai());
    assert_eq!(g.mobs[&cow].velocity.y, 0.5, "Motion is applied");
    let at = g.mobs[&cow].position;
    for _ in 0..20 {
        step(&mut g);
    }
    assert_eq!(g.mobs[&cow].position, at);
    g.console_command("damage @e[type=cow,limit=1] 3");
    assert_eq!(g.mobs[&cow].health, 7.0);
    g.console_command("data merge entity @e[type=cow,limit=1] {NoAI:0b}");
    assert!(!g.mobs[&cow].no_ai());
}
