//! Behaviour the entity oracle (`docs/parity/game/entity-scenarios.tsv`) found different from the
//! official server, each pinned to the vanilla rule it follows now.

use super::*;

const FLOOR: i32 = -40;

fn world() -> (Game, Client) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "subject", 4);
    g.console_command("gamerule spawn_mobs false");
    g.console_command("gamerule spawn_monsters false");
    g.console_command(&format!("fill -4 {FLOOR} -4 20 {FLOOR} 6 minecraft:stone"));
    stand(&mut g, &c, 0.5, 0.5);
    (g, c)
}

fn stand(g: &mut Game, c: &Client, x: f64, z: f64) {
    let p = player_mut(g, c);
    p.position = Position { x, y: f64::from(FLOOR) + 1.0, z };
    p.move_origin = p.position;
}

fn block(name: &str) -> BlockState {
    composter_data::blocks::default_state(name).unwrap()
}

fn mob(g: &mut Game, name: &str, x: f64, z: f64) -> i32 {
    let at = Position { x, y: f64::from(FLOOR) + 1.0, z };
    g.spawn_mob(composter_data::entities::id(name).unwrap(), at).unwrap()
}

#[test]
fn generic_damage_ignores_armour_but_not_the_hurt_cooldown() {
    let (mut g, c) = world();
    set_mode(&mut g, &c, GameMode::Survival);
    g.console_command("item replace entity subject armor.chest with minecraft:diamond_chestplate");
    step(&mut g);
    g.console_command("damage subject 4 minecraft:generic");
    assert_eq!(player(&g, &c).health, 16.0, "#bypasses_armor");
    assert_eq!(player(&g, &c).exhaustion, 0.0, "generic costs no exhaustion");
    g.console_command("damage subject 4 minecraft:generic");
    assert_eq!(player(&g, &c).health, 16.0, "still invulnerable");
}

#[test]
fn rain_counts_once_the_level_passes_two_tenths_as_a_double() {
    let (mut g, _c) = world();
    g.console_command("weather rain");
    for _ in 0..40 {
        step(&mut g);
        let w = &g.world.weather;
        // `Level.isRaining`: the float level against the double 0.2.
        assert_eq!(w.is_raining(), f64::from(w.rain()) > 0.2);
    }
    assert!(g.world.weather.is_raining());
}

#[test]
fn lava_sets_a_player_alight_for_fifteen_seconds_and_burns_four() {
    let (mut g, c) = world();
    set_mode(&mut g, &c, GameMode::Survival);
    let feet = BlockPos::new(0, FLOOR + 1, 0);
    assert!(g.set_block(feet, block("minecraft:lava")));
    step(&mut g);
    let p = player(&g, &c);
    assert_eq!(p.health, 16.0, "lavaHurt deals 4");
    assert!(p.fire_ticks >= 290, "ignited for 300 ticks: {}", p.fire_ticks);
}

#[test]
fn a_dragon_egg_falls_three_ticks_later_than_sand() {
    let (mut g, _c) = world();
    let ticks_to_fall = |g: &mut Game, name: &str, x: i32| {
        assert!(g.set_block(BlockPos::new(x, FLOOR + 4, 0), block(name)));
        let before = g.falling.len();
        (1..=10)
            .find(|_| {
                step(g);
                g.falling.len() > before
            })
            .expect("it falls")
    };
    let sand = ticks_to_fall(&mut g, "minecraft:sand", 2);
    let egg = ticks_to_fall(&mut g, "minecraft:dragon_egg", 6);
    assert_eq!(egg, sand + 3, "getDelayAfterPlace: 5 against 2");
}

#[test]
fn a_falling_block_starts_at_the_bottom_of_its_cell() {
    let (mut g, _c) = world();
    let at = BlockPos::new(3, FLOOR + 6, 3);
    let id = g.spawn_falling_block(at, block("minecraft:sand")).unwrap();
    assert_eq!(g.falling[&id].position.y, f64::from(at.y));
}

#[test]
fn data_merge_sets_the_command_of_a_command_block() {
    let (mut g, _c) = world();
    let at = BlockPos::new(2, FLOOR + 1, 2);
    g.console_command(&format!("setblock {} {} {} minecraft:command_block", at.x, at.y, at.z));
    g.console_command(&format!(
        "data merge block {} {} {} {{Command:\"setblock ~ ~2 ~ minecraft:gold_block\"}}",
        at.x, at.y, at.z
    ));
    g.console_command(&format!("setblock 1 {} 2 minecraft:redstone_block", FLOOR + 1));
    for _ in 0..4 {
        step(&mut g);
    }
    assert_eq!(g.block_at(BlockPos::new(2, FLOOR + 3, 2)), Some(block("minecraft:gold_block")));
}

#[test]
fn potion_contents_is_read_from_an_item_argument() {
    let (mut g, c) = world();
    g.console_command("give subject minecraft:potion[potion_contents={potion:\"minecraft:water\"}]");
    let held = slot_of(&g, &c, Slot::Inventory(0)).expect("given");
    let contents = crate::potion::contents_of(&held).expect("potion contents");
    assert_eq!(contents.potion.as_deref(), Some("water"));
}

#[test]
fn mob_drops_are_thrown_in_a_random_sideways_direction() {
    let (mut g, _c) = world();
    let cow = mob(&mut g, "minecraft:cow", 4.5, 4.5);
    g.console_command("kill @e[type=minecraft:cow]");
    assert!(g.mobs.get(&cow).is_none_or(|m| m.health <= 0.0));
    let pushes: Vec<_> = g.items.values().map(|i| (i.velocity.x, i.velocity.y, i.velocity.z)).collect();
    assert!(!pushes.is_empty());
    for (x, y, z) in &pushes {
        assert!(x.abs() <= 0.1 && z.abs() <= 0.1 && *y == 0.2, "spawnAtLocation: {pushes:?}");
    }
    assert!(pushes.iter().any(|(x, _, z)| *x != 0.0 || *z != 0.0), "{pushes:?}");
}

#[test]
fn a_snowball_thrown_by_a_player_flies_in_the_same_tick() {
    let (mut g, c) = world();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:snowball", 4));
    player_mut(&mut g, &c).rotation = Rotation { yaw: -90.0, pitch: 0.0 };
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    let ball = g.projectiles.values().next().expect("a snowball");
    // Thrown at 1.5 blocks a tick towards +x: one move already happened, as in vanilla where
    // the packet is handled between ticks.
    assert!(ball.position.x > 1.8, "{:?}", ball.position);
}

#[test]
fn a_chasing_zombie_walks_at_its_attribute_speed() {
    let (mut g, c) = world();
    set_mode(&mut g, &c, GameMode::Survival);
    g.world.time_of_day = 18_000;
    let zombie = mob(&mut g, "minecraft:zombie", 16.5, 0.5);
    for _ in 0..80 {
        step(&mut g);
    }
    // `travelInAir` on stone: `v = (v + 0.23^2) * 0.546` settles at 0.0636.
    let v = g.mobs[&zombie].velocity.x;
    assert!((v + 0.0636).abs() < 0.002, "{v}");
}

#[test]
fn a_burning_zombie_takes_one_point_through_its_armour_on_the_next_tick() {
    let (mut g, _c) = world();
    g.world.time_of_day = 18_000;
    let zombie = mob(&mut g, "minecraft:zombie", 4.5, 4.5);
    g.mobs.get_mut(&zombie).unwrap().ai.fire_ticks = 160;
    step(&mut g);
    assert_eq!(g.mobs[&zombie].health, 19.0, "on_fire is in #bypasses_armor");
    assert_eq!(g.mobs[&zombie].ai.fire_ticks, 159);
}

#[test]
fn an_armor_stand_moves_with_last_ticks_fall_speed() {
    let (mut g, c) = world();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:armor_stand", 1));
    let i = index_of(&g, &c);
    assert!(g.use_armor_stand_item(i, Hand::Main, BlockPos::new(4, FLOOR, 2), Face::Up));
    let id = *g.hangings.iter().find(|(_, h)| h.stand().is_some()).unwrap().0;
    step(&mut g);
    let s = g.hangings[&id].stand().unwrap();
    assert!(!s.on_ground, "nothing moved on the first tick");
    assert!((s.fall_speed + 0.0784).abs() < 1e-9);
    step(&mut g);
    let s = g.hangings[&id].stand().unwrap();
    assert!(s.on_ground);
    assert!((s.fall_speed + 0.0784).abs() < 1e-9, "gravity again after landing");
}

#[test]
fn an_item_at_the_surface_of_a_source_still_falls() {
    let (mut g, _c) = world();
    let water = BlockPos::new(4, FLOOR + 1, 4);
    assert!(g.set_block(water, block("minecraft:water")));
    let shallow = Position { x: 4.5, y: f64::from(water.y) + 0.85, z: 4.5 };
    let deep = Position { x: 4.5, y: f64::from(water.y) + 0.1, z: 4.5 };
    let a = g.spawn_item_raw(shallow, stack("minecraft:stone", 1), Velocity::default(), 40).unwrap();
    step(&mut g);
    // Less than 0.1 under the 8/9 surface: gravity.
    assert!((g.items[&a].velocity.y + 0.04 * 0.98).abs() < 1e-9, "{:?}", g.items[&a].velocity);
    g.items.remove(&a);
    let b = g.spawn_item_raw(deep, stack("minecraft:stone", 1), Velocity::default(), 40).unwrap();
    step(&mut g);
    assert!((g.items[&b].velocity.y - 5.0e-4 * 0.98).abs() < 1e-9, "{:?}", g.items[&b].velocity);
}
