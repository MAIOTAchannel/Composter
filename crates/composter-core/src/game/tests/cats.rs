//! Cats and ocelots against creepers and phantoms.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use super::*;

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn spawn(g: &mut Game, name: &str, position: Position) -> i32 {
    g.spawn_mob(kind(name), position).unwrap()
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn place_player(g: &mut Game, c: &Client, position: Position, _yaw: f32) {
    let i = index_of(g, c);
    g.players[i].position = position;
}

fn gap(g: &Game, a: i32, b: i32) -> f64 {
    let (a, b) = (g.mobs[&a].position, g.mobs[&b].position);
    (a.x - b.x).hypot(a.z - b.z)
}

#[test]
fn a_creeper_walks_away_from_a_cat_and_an_ocelot() {
    for animal in ["minecraft:cat", "minecraft:ocelot"] {
        let mut g = game(2, 4);
        let _c = loaded(&mut g, "far", 2);
        let creeper = spawn(&mut g, "minecraft:creeper", at(20.5, 20.5));
        g.mobs.get_mut(&creeper).unwrap().persistence_required = true;
        let cat = spawn(&mut g, animal, at(22.5, 20.5));
        g.mobs.get_mut(&cat).unwrap().persistence_required = true;
        let before = gap(&g, creeper, cat);
        run(&mut g, 10);
        // The cat wanders a little itself; the creeper still ends up farther away.
        assert!(
            gap(&g, creeper, cat) > before + 0.2,
            "{animal}: {before} -> {}",
            gap(&g, creeper, cat)
        );
        assert!(g.mobs[&creeper].position.x < 20.5, "it moved away from the cat");
    }
}

#[test]
fn a_creeper_ignores_a_cat_out_of_range_and_other_animals() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "far", 2);
    let creeper = spawn(&mut g, "minecraft:creeper", at(20.5, 20.5));
    g.mobs.get_mut(&creeper).unwrap().persistence_required = true;
    // 10 blocks away: out of the 6 block box; a cow does not scare it either.
    spawn(&mut g, "minecraft:cat", at(30.5, 20.5));
    spawn(&mut g, "minecraft:cow", at(22.5, 20.5));
    assert!(!g.creeper_avoids_cats(creeper));
}

#[test]
fn a_swooping_phantom_is_scared_off_by_a_cat_and_the_cat_hisses() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "bitten", 2);
    place_player(&mut g, &c, at(8.5, 8.5), 0.0);
    let phantom = spawn(
        &mut g,
        "minecraft:phantom",
        Position {
            x: 8.5,
            y: -45.0,
            z: 8.5,
        },
    );
    g.mobs.get_mut(&phantom).unwrap().persistence_required = true;
    let cat = spawn(&mut g, "minecraft:cat", at(10.5, 8.5));
    g.mobs.get_mut(&cat).unwrap().persistence_required = true;
    // A wild cat would run from the player (`CatAvoidEntityGoal`); a sitting tame one stays near.
    g.tame(cat, Uuid::from_u128(5), crate::game::mobs::pets::Pet::Cat);
    g.mobs.get_mut(&cat).unwrap().set_flag("Sitting", true);
    g.world.time_of_day = 18_000;
    c.drain();
    let mut hissed = false;
    let mut swooped = false;
    for _ in 0..400 {
        step(&mut g);
        let i = index_of(&g, &c);
        g.players[i].position = at(8.5, 8.5);
        swooped |= g.mobs[&phantom].beh.swoop != 0;
        hissed |= c.drain().iter().any(
            |u| matches!(u, ViewUpdate::Sound { sound, .. } if sound == "minecraft:entity.cat.hiss"),
        );
        assert!(
            g.players[i].health >= 20.0,
            "the phantom never gets to bite while a cat is near"
        );
    }
    assert!(hissed, "the cat hisses at the phantom");
    assert!(swooped || hissed);
}

#[test]
fn the_hiss_sound_repeats_only_after_forty_ticks() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "near", 2);
    place_player(&mut g, &c, at(8.5, 8.5), 0.0);
    let phantom = spawn(
        &mut g,
        "minecraft:phantom",
        Position {
            x: 8.5,
            y: -50.0,
            z: 8.5,
        },
    );
    let cat = spawn(&mut g, "minecraft:cat", at(10.5, 8.5));
    c.drain();
    assert!(g.phantom_scared_by_cats(phantom));
    let first = c.drain().len();
    assert!(first >= 1);
    // Within the 20 tick search delay nothing happens, and after it the cat is still hissing.
    assert!(!g.phantom_scared_by_cats(phantom));
    g.ticks += 25;
    assert!(g.phantom_scared_by_cats(phantom));
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Sound { sound, .. } if sound == "minecraft:entity.cat.hiss")),
        "still hissing for 40 ticks"
    );
    let _ = cat;
}
