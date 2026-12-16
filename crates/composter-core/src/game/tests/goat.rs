//! The goat: ramming, the ram cooldown, and horns.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use composter_data::{blocks, items};
use composter_world::BlockPos;

use super::*;
use crate::game::mobs::goat::Ram;

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn spawn(g: &mut Game, name: &str, x: f64, z: f64) -> i32 {
    g.spawn_mob(kind(name), at(x, z)).unwrap()
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn horns_on_the_ground(g: &Game) -> usize {
    g.items
        .values()
        .filter(|it| items::name(it.stack.item) == Some("minecraft:goat_horn"))
        .count()
}

/// A goat and a cow 9 blocks apart, far from the player, and a goat ready to ram.
fn field() -> (Game, Client, i32, i32) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "far", 2);
    let goat = spawn(&mut g, "minecraft:goat", 20.5, 20.5);
    let cow = spawn(&mut g, "minecraft:cow", 29.5, 20.5);
    // Not a baby, both horns, a calm goat that is ready to ram.
    let m = g.mobs.get_mut(&goat).unwrap();
    m.baby_ticks = 0;
    m.common.extra.insert("HasLeftHorn", true);
    m.common.extra.insert("HasRightHorn", true);
    m.beh.goat.cooldown = Some(0);
    (g, c, goat, cow)
}

#[test]
fn bukkit_goat_flags_are_the_live_horns_and_screaming_state() {
    use crate::extension::CoreApi;
    let (mut g, _c, goat, cow) = field();
    let m = g.mobs.get_mut(&goat).unwrap();
    let uuid = m.uuid.to_string();
    for key in ["HasLeftHorn", "HasRightHorn", "IsScreamingGoat"] {
        m.common.extra.0.remove(key);
    }
    let read = |g: &mut Game, key: &str| {
        g.ext_op("mob_flag", &[goat.to_string(), key.into(), uuid.clone()]).unwrap()
    };
    let set = |g: &mut Game, key: &str, value: &str| {
        g.ext_op("set_mob_flag", &[goat.to_string(), key.into(), value.into(), uuid.clone()])
    };
    assert_eq!(read(&mut g, "HasLeftHorn"), ["1"]);
    assert_eq!(read(&mut g, "HasRightHorn"), ["1"]);
    assert_eq!(read(&mut g, "IsScreamingGoat"), ["0"]);
    let cow_uuid = g.mobs[&cow].uuid.to_string();
    for (id, who) in [(goat, cow_uuid.clone()), (cow, cow_uuid)] {
        let args = [id.to_string(), "HasLeftHorn".into(), "0".into(), who.clone()];
        assert!(g.ext_op("set_mob_flag", &args).is_none());
        assert!(g.ext_op("mob_flag", &[id.to_string(), "HasLeftHorn".into(), who]).is_none());
    }
    assert!(set(&mut g, "HasLeftHorn", "2").is_none());
    assert!(set(&mut g, "HasRightHorn", "bad").is_none());
    assert!(set(&mut g, "Other", "1").is_none());
    assert_eq!(g.mobs[&goat].goat_horns(), (true, true));
    set(&mut g, "HasLeftHorn", "0").unwrap();
    set(&mut g, "IsScreamingGoat", "1").unwrap();
    assert_eq!(g.mobs[&goat].appearance().pose.goat, Some((true, false, true)));
    // A gameplay change must be seen by the next plugin read, not masked by a cached setter.
    assert!(g.goat_drop_horn(goat));
    assert_eq!(read(&mut g, "HasRightHorn"), ["0"]);
    assert!(!g.goat_drop_horn(goat));
    set(&mut g, "HasRightHorn", "1").unwrap();
    assert!(g.goat_drop_horn(goat));
    assert_eq!(horns_on_the_ground(&g), 2);
}

#[test]
fn a_goat_prepares_for_twenty_ticks_then_rams_the_nearest_mob() {
    let (mut g, _c, goat, cow) = field();
    let cow_health = g.mobs[&cow].health;
    let mut prepared = false;
    let mut charged = false;
    let mut hit_at = None;
    for tick in 0..400 {
        step(&mut g);
        let state = &g.mobs[&goat].beh.goat.ram;
        prepared |= matches!(state, Ram::Prepare { .. });
        charged |= matches!(state, Ram::Charge { .. });
        if hit_at.is_none() && g.mobs.get(&cow).is_none_or(|c| c.health < cow_health) {
            hit_at = Some(tick);
        }
    }
    assert!(prepared, "it walked to a starting cell");
    assert!(charged, "it waited 20 ticks and charged");
    assert!(hit_at.is_some(), "the cow was hit");
    // After the ram the cooldown starts again (600 to 6000 ticks).
    let cooldown = g.mobs[&goat].beh.goat.cooldown.unwrap();
    assert!(cooldown > 0, "cooldown restarted ({cooldown})");
    assert!(matches!(g.mobs[&goat].beh.goat.ram, Ram::Idle));
}

#[test]
fn the_ram_damage_is_two_and_the_victim_is_thrown_along_the_run() {
    let (mut g, _c, goat, cow) = field();
    let cow_health = g.mobs[&cow].health;
    let mut thrown = false;
    for _ in 0..400 {
        step(&mut g);
        if let Some(c) = g.mobs.get(&cow)
            && c.health < cow_health
        {
            assert!((cow_health - c.health - 2.0).abs() < 0.01, "2 damage");
            thrown |= c.velocity.x.hypot(c.velocity.z) > 0.2;
            break;
        }
    }
    assert!(thrown, "knocked away");
    let _ = goat;
}

#[test]
fn the_goat_is_not_ready_during_the_cooldown_and_ignores_goats() {
    let (mut g, _c, goat, cow) = field();
    g.mobs.get_mut(&goat).unwrap().beh.goat.cooldown = Some(1000);
    run(&mut g, 100);
    assert!(matches!(g.mobs[&goat].beh.goat.ram, Ram::Idle));
    assert_eq!(g.mobs[&cow].health, g.mobs[&cow].attributes.health);
    // Another goat is no target.
    g.mobs.remove(&cow);
    spawn(&mut g, "minecraft:goat", 25.5, 20.5);
    g.mobs.get_mut(&goat).unwrap().beh.goat.cooldown = Some(0);
    run(&mut g, 30);
    assert!(matches!(g.mobs[&goat].beh.goat.ram, Ram::Idle));
}

#[test]
fn without_a_ram_start_the_failure_cooldown_starts() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "far", 2);
    let goat = spawn(&mut g, "minecraft:goat", 20.5, 20.5);
    let cow = spawn(&mut g, "minecraft:cow", 22.5, 20.5);
    g.mobs.get_mut(&goat).unwrap().beh.goat.cooldown = Some(0);
    // A roof right over the cow's cell makes it non-walkable, so there is no start cell.
    let stone = blocks::default_state("minecraft:stone").unwrap();
    g.set_block(BlockPos::new(22, -60, 20), stone);
    g.set_block(BlockPos::new(22, -59, 20), stone);
    let _ = cow;
    run(&mut g, 3);
    assert_eq!(g.mobs[&goat].beh.goat.cooldown, Some(600 - 2));
    assert!(matches!(g.mobs[&goat].beh.goat.ram, Ram::Idle));
}

#[test]
fn a_ram_into_a_horn_snapping_block_drops_one_horn() {
    let (mut g, _c, goat, cow) = field();
    g.mobs.remove(&cow);
    // A charge towards +x with a stone wall three blocks ahead.
    for y in [-60, -59] {
        g.set_block(
            BlockPos::new(24, y, 20),
            blocks::default_state("minecraft:stone").unwrap(),
        );
    }
    g.mobs.get_mut(&goat).unwrap().beh.goat.cooldown = Some(5000);
    g.mobs.get_mut(&goat).unwrap().beh.goat.ram = Ram::Charge {
        goal: [27.5, 20.5],
        direction: [-1.0, 0.0],
        since: g.ticks,
    };
    run(&mut g, 60);
    assert_eq!(horns_on_the_ground(&g), 1, "one horn dropped");
    let (left, right) = g.mobs[&goat].goat_horns();
    assert!(left != right, "exactly one horn is left");
    assert!(matches!(g.mobs[&goat].beh.goat.ram, Ram::Idle));
}

#[test]
fn a_baby_and_a_hornless_goat_drop_nothing() {
    let (mut g, _c, goat, _) = field();
    g.mobs.get_mut(&goat).unwrap().baby_ticks = 1000;
    assert!(!g.goat_drop_horn(goat));
    let m = g.mobs.get_mut(&goat).unwrap();
    m.baby_ticks = 0;
    m.common.extra.insert("HasLeftHorn", false);
    m.common.extra.insert("HasRightHorn", false);
    assert!(!g.goat_drop_horn(goat));
    assert_eq!(horns_on_the_ground(&g), 0);
    // With only the right horn the right one goes.
    g.mobs
        .get_mut(&goat)
        .unwrap()
        .common
        .extra
        .insert("HasRightHorn", true);
    assert!(g.goat_drop_horn(goat));
    assert_eq!(g.mobs[&goat].goat_horns(), (false, false));
}

#[test]
fn spawning_rolls_screaming_and_missing_horns_and_syncs_them() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "far", 2);
    let mut screaming = 0;
    let mut hornless = 0;
    for _ in 0..400 {
        let id = spawn(&mut g, "minecraft:goat", 20.5, 20.5);
        let m = &g.mobs[&id];
        screaming += usize::from(m.screaming_goat());
        let (l, r) = m.goat_horns();
        hornless += usize::from(!l || !r);
        let look = m.appearance().pose.goat.expect("goat look");
        assert_eq!(look, (m.screaming_goat(), l, r));
        g.mobs.remove(&id);
    }
    assert!((1..=25).contains(&screaming), "about 2 %: {screaming}");
    assert!((15..=70).contains(&hornless), "about 10 %: {hornless}");
}
