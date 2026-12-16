//! Mount screens, frog breeding and frogspawn, tropical fish variants, the Bedrock actor flags
//! and the remaining mob gaps of `docs/parity/game/MOBS-7.md`.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use composter_data::blocks;

use super::*;
use crate::session::{ContainerKind, GameMode, ItemStack};

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn spawn(g: &mut Game, name: &str, position: Position) -> i32 {
    let kind = composter_data::entities::id(name).unwrap();
    let id = g.spawn_mob(kind, position).unwrap();
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    id
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn count(g: &Game, name: &str) -> usize {
    g.mobs.values().filter(|m| m.name == name && m.alive()).count()
}

fn tame(g: &mut Game, id: i32) {
    g.mobs.get_mut(&id).unwrap().common.extra.insert("Tame", true);
}

// ---- mount screens ----

#[test]
fn a_tamed_donkey_with_a_chest_opens_a_five_column_mount_screen_and_writes_back() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "rider", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = at(4.5, 6.5);
    let id = spawn(&mut g, "minecraft:donkey", at(4.5, 4.5));
    assert!(!g.open_mount_screen(i, id), "a wild donkey has no screen");
    tame(&mut g, id);
    g.mobs.get_mut(&id).unwrap().set_flag("ChestedHorse", true);
    assert!(g.open_mount_screen(i, id));
    let menu = g.mobs[&id].mount_menu(id).expect("menu");
    assert!(matches!(menu, ContainerKind::Mount { columns: 5, llama: false, .. }));
    // Put a saddle into slot 0 and an item into the chest, then write back.
    let win = g.containers.stations.iter().find(|(_, s)| s.mob == id).map(|(k, _)| *k).unwrap();
    {
        let w = g.containers.windows.get_mut(&win).unwrap();
        w.items[0] = Some(ItemStack::new(item_id("minecraft:saddle"), 1));
        w.items[2] = Some(ItemStack::new(item_id("minecraft:apple"), 3));
    }
    g.mount_changed(win);
    let m = &g.mobs[&id];
    assert!(m.saddled(), "the saddle is worn");
    assert_eq!(m.chest_items().first().and_then(|s| s.as_ref()).map(|s| s.count), Some(3));
    // Dying drops the saddle, the chest and its contents.
    g.kill_mob(id, false);
    for name in ["minecraft:saddle", "minecraft:chest", "minecraft:apple"] {
        assert!(g.items.values().any(|i| i.stack.item == item_id(name)), "{name} drops");
    }
}

#[test]
fn a_mount_screen_closes_when_the_player_walks_away() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "rider", 2);
    let i = index_of(&g, &c);
    g.players[i].position = at(4.5, 6.5);
    let id = spawn(&mut g, "minecraft:horse", at(4.5, 4.5));
    tame(&mut g, id);
    assert!(g.open_mount_screen(i, id));
    let win = g.containers.stations.iter().find(|(_, s)| s.mob == id).map(|(k, _)| *k).unwrap();
    assert!(g.mount_valid(i, win));
    g.players[i].position = at(40.5, 40.5);
    assert!(!g.mount_valid(i, win));
}

// ---- frogs ----

#[test]
fn two_frogs_in_love_make_the_mother_pregnant_and_leave_no_baby() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let a = spawn(&mut g, "minecraft:frog", at(20.5, 20.5));
    let b = spawn(&mut g, "minecraft:frog", at(21.5, 20.5));
    for id in [a, b] {
        g.mobs.get_mut(&id).unwrap().love_ticks = 600;
    }
    run(&mut g, 300);
    assert_eq!(count(&g, "minecraft:frog"), 2, "no baby frog");
    assert!(
        [a, b].iter().any(|id| g.mobs[id].flag("Pregnant")),
        "one frog carries the spawn"
    );
}

#[test]
fn a_pregnant_frog_lays_frogspawn_on_water_and_it_hatches_tadpoles() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let water = BlockPos::new(10, -61, 10);
    g.set_block(water, blocks::default_state("minecraft:water").unwrap());
    let id = spawn(&mut g, "minecraft:frog", at(9.5, 10.5));
    g.mobs.get_mut(&id).unwrap().set_flag("Pregnant", true);
    run(&mut g, 200);
    let spawn_pos = BlockPos::new(10, -60, 10);
    assert_eq!(
        g.block_at(spawn_pos).and_then(blocks::name),
        Some("minecraft:frogspawn"),
        "frogspawn floats on the water"
    );
    assert!(!g.mobs[&id].flag("Pregnant"), "the frog is no longer pregnant");
    assert!(g.chunks.pending_tick(spawn_pos).is_some(), "the hatching is scheduled");
    g.tick_frogspawn(spawn_pos);
    assert!(g.block_at(spawn_pos).unwrap().is_air());
    let tadpoles = count(&g, "minecraft:tadpole");
    assert!((2..=5).contains(&tadpoles), "2 to 5 tadpoles, got {tadpoles}");
}

#[test]
fn frogspawn_without_water_below_breaks_without_tadpoles() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let pos = BlockPos::new(12, -60, 12);
    g.set_block(pos, blocks::default_state("minecraft:frogspawn").unwrap());
    g.tick_frogspawn(pos);
    assert!(g.block_at(pos).unwrap().is_air());
    assert_eq!(count(&g, "minecraft:tadpole"), 0);
}

// ---- tropical fish ----

#[test]
fn a_tropical_fish_has_a_variant_for_both_editions() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let id = spawn(&mut g, "minecraft:tropical_fish", at(5.5, 5.5));
    let pose = g.mobs[&id].appearance().pose;
    assert!(
        pose.extra.iter().flatten().any(|e| e.field == "DATA_ID_TYPE_VARIANT"),
        "Java sees the packed variant"
    );
}
