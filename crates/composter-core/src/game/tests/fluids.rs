//! Water, lava, waterlogging, buckets, dispensers and the persistence of fluid ticks.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use composter_anvil::{AnvilStateStorage, AnvilStorage};
use composter_data::blocks::{self, FluidKind};

use super::*;
use crate::game::fluids::{Fl, fluid_of};

const Y: i32 = -60;

fn state(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn keep_loaded(g: &mut Game, pos: BlockPos) {
    g.chunks.acquire(pos.chunk());
    assert!(g.chunks.ensure(pos.chunk()));
}

/// A game with the chunks around (24, 24) loaded and kept.
fn world() -> Game {
    let mut g = game(1, 2);
    for (x, z) in [(0, 0), (16, 0), (0, 16), (16, 16), (32, 16), (16, 32), (32, 32)] {
        keep_loaded(&mut g, BlockPos::new(x, Y, z));
    }
    g
}

fn at(x: i32, y: i32, z: i32) -> BlockPos {
    BlockPos::new(x, y, z)
}

fn source(kind: FluidKind) -> BlockState {
    crate::game::fluids::liquid_block(Fl::source(kind))
}

fn put(g: &mut Game, pos: BlockPos, block: BlockState) {
    assert!(g.set_block(pos, block), "{pos:?} changes");
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn fl(g: &Game, pos: BlockPos) -> Option<Fl> {
    g.block_at(pos).and_then(fluid_of)
}

/// The `level` property of the liquid block at `pos`.
fn level(g: &Game, pos: BlockPos) -> Option<u8> {
    let s = g.block_at(pos)?;
    let name = blocks::name(s)?;
    if name != "minecraft:water" && name != "minecraft:lava" {
        return None;
    }
    blocks::properties(s).find_map(|(k, v)| (k == "level").then(|| v.parse().unwrap()))
}

fn name(g: &Game, pos: BlockPos) -> &'static str {
    blocks::name(g.block_at(pos).unwrap()).unwrap()
}

const CENTRE: BlockPos = BlockPos::new(24, Y, 24);

#[test]
fn a_water_source_on_flat_ground_spreads_in_a_diamond_of_seven_levels() {
    let mut g = world();
    put(&mut g, CENTRE, source(FluidKind::Water));
    // Nothing flows before the first tick delay (5) has passed.
    run(&mut g, 4);
    assert_eq!(level(&g, at(25, Y, 24)), None);
    run(&mut g, 60);
    for dx in -9..=9i32 {
        for dz in -9..=9i32 {
            let d = dx.abs() + dz.abs();
            let pos = at(24 + dx, Y, 24 + dz);
            let expected = if d == 0 {
                Some(0)
            } else if d <= 7 {
                Some(d as u8)
            } else {
                None
            };
            assert_eq!(level(&g, pos), expected, "offset {dx},{dz}");
        }
    }
    // Every cell took its level one flow step (5 ticks) after its upstream neighbour.
    assert!(fl(&g, CENTRE).unwrap().source);
}

#[test]
fn lava_spreads_three_levels_with_drop_off_two_and_waits_thirty_ticks() {
    let mut g = world();
    put(&mut g, CENTRE, source(FluidKind::Lava));
    run(&mut g, 29);
    assert_eq!(level(&g, at(25, Y, 24)), None);
    run(&mut g, 2);
    assert_eq!(level(&g, at(25, Y, 24)), Some(2));
    run(&mut g, 150);
    for dx in -5..=5i32 {
        for dz in -5..=5i32 {
            let d = dx.abs() + dz.abs();
            let expected = match d {
                0 => Some(0),
                1 => Some(2),
                2 => Some(4),
                3 => Some(6),
                _ => None,
            };
            assert_eq!(level(&g, at(24 + dx, Y, 24 + dz)), expected, "{dx},{dz}");
        }
    }
}

#[test]
fn water_falls_in_a_column_and_spreads_where_it_lands() {
    let mut g = world();
    let top = at(24, Y + 3, 24);
    put(&mut g, top, source(FluidKind::Water));
    run(&mut g, 90);
    for dy in 0..3 {
        let f = fl(&g, at(24, Y + dy, 24)).unwrap();
        assert!(f.falling && !f.source, "column cell {dy}");
        assert_eq!(level(&g, at(24, Y + dy, 24)), Some(8));
    }
    // The source spreads at the top (level 1) and that flow falls in turn.
    assert_eq!(level(&g, at(25, Y + 3, 24)), Some(1));
    assert_eq!(level(&g, at(25, Y + 2, 24)), Some(8));
}

#[test]
fn water_between_two_sources_over_solid_ground_becomes_a_source() {
    let mut g = world();
    put(&mut g, at(24, Y, 24), source(FluidKind::Water));
    put(&mut g, at(26, Y, 24), source(FluidKind::Water));
    run(&mut g, 30);
    assert!(fl(&g, at(25, Y, 24)).unwrap().source);
    // Without the second source the middle stays flowing (checked beside a lone source).
    put(&mut g, at(24, Y, 30), source(FluidKind::Water));
    run(&mut g, 30);
    assert!(!fl(&g, at(25, Y, 30)).unwrap().source);
}

#[test]
fn removing_the_source_drains_the_flow_level_by_level() {
    let mut g = world();
    put(&mut g, CENTRE, source(FluidKind::Water));
    run(&mut g, 60);
    assert_eq!(level(&g, at(27, Y, 24)), Some(3));
    put(&mut g, CENTRE, BlockState::AIR);
    run(&mut g, 120);
    for dx in -8..=8i32 {
        assert_eq!(level(&g, at(24 + dx, Y, 24)), None, "{dx}");
    }
}

#[test]
fn lava_source_next_to_water_becomes_obsidian_and_flowing_lava_cobblestone() {
    let mut g = world();
    put(&mut g, at(20, Y, 20), source(FluidKind::Water));
    put(&mut g, at(21, Y, 20), source(FluidKind::Lava));
    assert_eq!(name(&g, at(21, Y, 20)), "minecraft:obsidian");
    // A flowing lava block (level 3) touching water.
    let flowing = blocks::state_from_properties("minecraft:lava", &[("level", "3")]).unwrap();
    put(&mut g, at(20, Y, 22), source(FluidKind::Water));
    put(&mut g, at(20, Y, 21), flowing);
    assert_eq!(name(&g, at(20, Y, 21)), "minecraft:cobblestone");
}

#[test]
fn water_flowing_into_lava_makes_cobblestone_and_stone_forms_under_lava_over_water() {
    let mut g = world();
    // Lava flowing down onto water becomes stone.
    put(&mut g, at(20, Y, 28), source(FluidKind::Water));
    put(&mut g, at(20, Y + 1, 28), source(FluidKind::Lava));
    run(&mut g, 40);
    assert_eq!(name(&g, at(20, Y, 28)), "minecraft:stone");
    // A lava source with flowing water arriving from the side becomes obsidian.
    put(&mut g, at(28, Y, 28), source(FluidKind::Lava));
    put(&mut g, at(24, Y, 28), source(FluidKind::Water));
    run(&mut g, 60);
    assert_eq!(name(&g, at(28, Y, 28)), "minecraft:obsidian");
}

#[test]
fn lava_over_soul_soil_next_to_blue_ice_becomes_basalt() {
    let mut g = world();
    put(&mut g, at(20, Y - 1, 24), state("minecraft:soul_soil"));
    put(&mut g, at(21, Y, 24), state("minecraft:blue_ice"));
    put(&mut g, at(20, Y, 24), source(FluidKind::Lava));
    assert_eq!(name(&g, at(20, Y, 24)), "minecraft:basalt");
}

#[test]
fn flowing_water_destroys_replaceable_blocks_with_their_drops_but_lava_does_not() {
    let mut g = world();
    put(&mut g, at(25, Y, 20), state("minecraft:torch"));
    put(&mut g, at(24, Y, 20), source(FluidKind::Water));
    run(&mut g, 20);
    assert_eq!(level(&g, at(25, Y, 20)), Some(1));
    assert!(
        g.items.values().any(|i| i.stack.item == item_id("minecraft:torch")),
        "the torch drops"
    );
    let before = g.items.len();
    put(&mut g, at(19, Y, 30), state("minecraft:torch"));
    put(&mut g, at(18, Y, 30), source(FluidKind::Lava));
    run(&mut g, 70);
    assert_eq!(level(&g, at(19, Y, 30)), Some(2));
    assert_eq!(g.items.len(), before, "lava destroys without drops");
    // Solid blocks stop the flow.
    put(&mut g, at(25, Y, 36), state("minecraft:stone"));
    put(&mut g, at(24, Y, 36), source(FluidKind::Water));
    run(&mut g, 20);
    assert_eq!(name(&g, at(25, Y, 36)), "minecraft:stone");
}

#[test]
fn a_waterlogged_block_acts_as_a_water_source() {
    let mut g = world();
    let wet = blocks::state_from_properties(
        "minecraft:oak_slab",
        &[("type", "bottom"), ("waterlogged", "true")],
    )
    .unwrap();
    put(&mut g, CENTRE, wet);
    assert!(fl(&g, CENTRE).unwrap().source);
    run(&mut g, 20);
    assert_eq!(level(&g, at(25, Y, 24)), Some(1));
    assert_eq!(level(&g, at(26, Y, 24)), Some(2));
}

// ---- buckets ----

const FLOOR: BlockPos = BlockPos::new(24, Y, 24);

fn bucket_player(mode: GameMode, held: &str) -> (Game, Client) {
    let mut g = world();
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    {
        let p = player_mut(&mut g, &c);
        p.position = Position {
            x: 24.5,
            y: -60.0,
            z: 24.5,
        };
        p.rotation = crate::session::Rotation {
            yaw: 0.0,
            pitch: 90.0,
        };
    }
    give(&mut g, &c, Slot::Inventory(0), some_stack(held, 1));
    (g, c)
}

fn use_bucket(g: &mut Game, c: &Client) {
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(g);
}

fn held(g: &Game, c: &Client) -> Option<ItemStack> {
    let p = player(g, c);
    p.inventory[usize::from(p.held)].clone()
}

#[test]
fn spawn_egg_fluid_ray_respects_source_protection_and_game_mode() {
    const EGG: &str = "minecraft:cod_spawn_egg";
    let (mut g, mut c) = bucket_player(GameMode::Survival, EGG);
    put(&mut g, FLOOR, source(FluidKind::Water));
    g.config.spawn_protection = 32;
    g.change_op(uuid::Uuid::from_u128(42), "operator", true);
    c.drain();
    let act = |g: &mut Game, c: &Client| {
        let i = index_of(g, c);
        g.use_item(i, Hand::Main, None);
    };
    act(&mut g, &c);
    assert!(g.mobs.is_empty());
    assert!(held(&g, &c).is_some());
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::ActionBar(line) if line.contains("spawn protection"))));
    g.change_op(c.uuid, "alice", true);
    act(&mut g, &c);
    assert!(held(&g, &c).is_none());
    assert_eq!(g.mobs.len(), 1);
    let mob = g.mobs.values().next().unwrap();
    assert_eq!(mob.position, Position { x: 24.5, y: -60.0, z: 24.5 });
    assert_eq!(composter_data::entities::name(mob.appearance().kind), Some("minecraft:cod"));
    assert!(fl(&g, FLOOR).unwrap().source);
    let (mut g, c) = bucket_player(GameMode::Creative, EGG);
    put(&mut g, FLOOR, crate::game::fluids::liquid_block(Fl {
        kind: FluidKind::Water, amount: 5, falling: false, source: false,
    }));
    act(&mut g, &c);
    assert!(g.mobs.is_empty());
    put(&mut g, FLOOR, source(FluidKind::Water));
    act(&mut g, &c);
    assert_eq!(g.mobs.len(), 1);
    assert!(held(&g, &c).is_some());
    set_mode(&mut g, &c, GameMode::Adventure);
    act(&mut g, &c);
    assert_eq!(g.mobs.len(), 1);
}

#[test]
fn a_water_bucket_places_a_source_and_a_survival_player_gets_an_empty_bucket() {
    let (mut g, c) = bucket_player(GameMode::Survival, "minecraft:water_bucket");
    use_bucket(&mut g, &c);
    assert!(fl(&g, FLOOR).unwrap().source);
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:bucket"));
    // And the empty bucket takes it back.
    use_bucket(&mut g, &c);
    assert_eq!(fl(&g, FLOOR), None);
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:water_bucket"));
}

#[test]
fn creative_players_keep_the_bucket() {
    let (mut g, c) = bucket_player(GameMode::Creative, "minecraft:lava_bucket");
    use_bucket(&mut g, &c);
    assert!(fl(&g, FLOOR).unwrap().source);
    assert_eq!(fl(&g, FLOOR).unwrap().kind, FluidKind::Lava);
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:lava_bucket"));
}

#[test]
fn a_bucket_fills_and_empties_a_waterloggable_block() {
    let (mut g, c) = bucket_player(GameMode::Survival, "minecraft:water_bucket");
    let slab = blocks::state_from_properties(
        "minecraft:oak_slab",
        &[("type", "bottom"), ("waterlogged", "false")],
    )
    .unwrap();
    put(&mut g, FLOOR, slab);
    use_bucket(&mut g, &c);
    assert_eq!(
        crate::game::fluids::property(g.block_at(FLOOR).unwrap(), "waterlogged"),
        Some("true")
    );
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:bucket"));
    use_bucket(&mut g, &c);
    assert_eq!(
        crate::game::fluids::property(g.block_at(FLOOR).unwrap(), "waterlogged"),
        Some("false")
    );
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:water_bucket"));
}

#[test]
fn breaking_a_waterlogged_block_leaves_water() {
    let mut g = world();
    let wet = blocks::state_from_properties(
        "minecraft:oak_slab",
        &[("type", "bottom"), ("waterlogged", "true")],
    )
    .unwrap();
    put(&mut g, CENTRE, wet);
    g.break_with_cascade(CENTRE, wet);
    assert!(fl(&g, CENTRE).unwrap().source);
}

#[test]
fn an_empty_bucket_ignores_flowing_water_and_adventure_players_cannot_use_buckets() {
    let (mut g, c) = bucket_player(GameMode::Survival, "minecraft:bucket");
    let flowing = blocks::state_from_properties("minecraft:water", &[("level", "2")]).unwrap();
    put(&mut g, FLOOR, flowing);
    use_bucket(&mut g, &c);
    // The ray passes the flowing water and the floor below is not water: nothing to take.
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:bucket"));
    set_mode(&mut g, &c, GameMode::Adventure);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:water_bucket", 1));
    player_mut(&mut g, &c).position.y = -59.0;
    use_bucket(&mut g, &c);
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:water_bucket"));
}

#[test]
fn a_bedrock_click_with_a_bucket_uses_the_clicked_block() {
    let (mut g, c) = bucket_player(GameMode::Survival, "minecraft:water_bucket");
    player_mut(&mut g, &c).profile.edition = Edition::Bedrock;
    let click = |g: &mut Game| {
        c.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: at(24, Y - 1, 24),
            face: Face::Up,
            cursor: [0.5, 1.0, 0.5],
        });
        step(g);
    };
    click(&mut g);
    assert!(fl(&g, FLOOR).unwrap().source);
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:bucket"));
    // The empty bucket clicks the water itself.
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: FLOOR,
        face: Face::Up,
        cursor: [0.5, 0.8, 0.5],
    });
    step(&mut g);
    assert_eq!(fl(&g, FLOOR), None);
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:water_bucket"));
}

#[test]
fn buckets_fill_and_empty_cauldrons() {
    let (mut g, c) = bucket_player(GameMode::Survival, "minecraft:water_bucket");
    put(&mut g, FLOOR, state("minecraft:cauldron"));
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: FLOOR,
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    step(&mut g);
    let full = blocks::state_from_properties("minecraft:water_cauldron", &[("level", "3")]);
    assert_eq!(g.block_at(FLOOR), full);
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:bucket"));
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: FLOOR,
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    step(&mut g);
    assert_eq!(name(&g, FLOOR), "minecraft:cauldron");
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:water_bucket"));
}

// ---- dispensers ----

fn dispenser_facing_up_at(g: &mut Game, pos: BlockPos, item: &str) {
    let d = blocks::state_from_properties(
        "minecraft:dispenser",
        &[("facing", "east"), ("triggered", "false")],
    )
    .unwrap();
    put(g, pos, d);
    assert!(g.chunks.ensure_container(pos));
    g.set_block_slot(pos, 0, some_stack(item, 1));
}

#[test]
fn a_dispenser_places_and_collects_fluid_with_buckets() {
    let mut g = world();
    let pos = at(20, Y, 24);
    dispenser_facing_up_at(&mut g, pos, "minecraft:water_bucket");
    let d = g.block_at(pos).unwrap();
    g.dispense_from(pos, d);
    assert!(fl(&g, at(21, Y, 24)).unwrap().source);
    let slot = g.chunks.container(pos).unwrap().0[0].clone().unwrap();
    assert_eq!(slot.item, item_id("minecraft:bucket"));
    g.dispense_from(pos, d);
    assert_eq!(fl(&g, at(21, Y, 24)), None);
    let slot = g.chunks.container(pos).unwrap().0[0].clone().unwrap();
    assert_eq!(slot.item, item_id("minecraft:water_bucket"));
}

// ---- entities ----

#[test]
fn flowing_water_pushes_dropped_items_away_from_the_source() {
    let mut g = world();
    put(&mut g, CENTRE, source(FluidKind::Water));
    run(&mut g, 30);
    let start = Position {
        x: 26.5,
        y: f64::from(Y) + 0.1,
        z: 24.5,
    };
    let id = g
        .spawn_item_raw(start, stack("minecraft:stick", 1), Velocity { x: 0.0, y: 0.0, z: 0.0 }, 0)
        .expect("item");
    run(&mut g, 10);
    let item = &g.items[&id];
    assert!(item.position.x > start.x + 0.05, "drifted to {}", item.position.x);
    assert!((item.position.z - start.z).abs() < 0.05);
}

#[test]
fn flowing_water_pushes_boats() {
    let mut g = world();
    put(&mut g, CENTRE, source(FluidKind::Water));
    run(&mut g, 30);
    let boat = g
        .spawn_vehicle(
            "minecraft:oak_boat",
            Position {
                x: 26.5,
                y: f64::from(Y) + 0.1,
                z: 24.5,
            },
            0.0,
        )
        .expect("a boat");
    run(&mut g, 20);
    assert!(
        g.vehicles[&boat].position.x > 26.5 + 0.05,
        "the boat drifted to {}",
        g.vehicles[&boat].position.x
    );
    assert!((g.vehicles[&boat].position.z - 24.5).abs() < 0.2);
}

#[test]
fn standing_in_lava_hurts_every_ten_ticks() {
    let mut g = world();
    let c = loaded(&mut g, "alice", 2);
    put(&mut g, at(24, Y, 24), source(FluidKind::Lava));
    player_mut(&mut g, &c).position = Position {
        x: 24.5,
        y: f64::from(Y) + 0.1,
        z: 24.5,
    };
    let before = player(&g, &c).health;
    step(&mut g);
    assert!(before - player(&g, &c).health >= 3.5);
    run(&mut g, 5);
    assert!(before - player(&g, &c).health < 5.0);
    run(&mut g, 10);
    assert!(before - player(&g, &c).health >= 7.0);
}

// ---- bubble columns ----

fn column_world() -> Game {
    let mut g = world();
    for dy in 1..=4 {
        put(&mut g, at(24, Y + dy, 24), source(FluidKind::Water));
    }
    g
}

fn drag_of(g: &Game, pos: BlockPos) -> Option<bool> {
    let s = g.block_at(pos)?;
    (blocks::name(s) == Some("minecraft:bubble_column"))
        .then(|| crate::game::fluids::property(s, "drag") == Some("true"))
}

#[test]
fn soul_sand_and_magma_grow_bubble_columns_in_the_water_above() {
    let mut g = column_world();
    put(&mut g, at(24, Y, 24), state("minecraft:soul_sand"));
    for dy in 1..=4 {
        assert_eq!(
            drag_of(&g, at(24, Y + dy, 24)),
            Some(false),
            "up column at +{dy}"
        );
    }
    // Magma turns it into a drag-down column.
    put(&mut g, at(24, Y, 24), state("minecraft:magma_block"));
    assert_eq!(drag_of(&g, at(24, Y + 2, 24)), Some(true));
    // Without the enabler the column turns back into water.
    put(&mut g, at(24, Y, 24), state("minecraft:stone"));
    for dy in 1..=4 {
        assert_eq!(drag_of(&g, at(24, Y + dy, 24)), None);
        assert!(fl(&g, at(24, Y + dy, 24)).is_some_and(|f| f.source));
    }
    // Water placed afterwards over soul sand fills in as well.
    put(&mut g, at(24, Y, 24), state("minecraft:soul_sand"));
    assert_eq!(drag_of(&g, at(24, Y + 1, 24)), Some(false));
    put(&mut g, at(24, Y + 5, 24), source(FluidKind::Water));
    assert_eq!(drag_of(&g, at(24, Y + 5, 24)), Some(false));
}

#[test]
fn bubble_columns_lift_items_and_mobs_and_drag_them_down() {
    let mut g = column_world();
    put(&mut g, at(24, Y, 24), state("minecraft:soul_sand"));
    let inside = Position {
        x: 24.5,
        y: f64::from(Y) + 2.0,
        z: 24.5,
    };
    let id = g
        .spawn_item_raw(
            inside,
            stack("minecraft:stick", 1),
            Velocity {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            0,
        )
        .expect("item");
    step(&mut g);
    // Inside a column with water above: +0.06, then buoyancy of the water.
    assert!(
        g.items[&id].velocity.y > 0.05,
        "{}",
        g.items[&id].velocity.y
    );
    // Drag-down column.
    put(&mut g, at(24, Y, 24), state("minecraft:magma_block"));
    let id = g
        .spawn_item_raw(
            inside,
            stack("minecraft:stick", 1),
            Velocity {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            0,
        )
        .expect("item");
    step(&mut g);
    assert!(g.items[&id].velocity.y < 0.0, "{}", g.items[&id].velocity.y);
    // A mob in the column.
    let cow = g
        .spawn_mob(composter_data::entities::id("minecraft:cow").unwrap(), inside)
        .unwrap();
    g.mobs.get_mut(&cow).unwrap().velocity.y = 0.0;
    g.mob_fluid_effects(cow);
    // Two cells of the column touch the cow, each drags by 0.03.
    assert!((g.mobs[&cow].velocity.y + 0.06).abs() < 1e-9);
}

// ---- sponges ----

#[test]
fn a_sponge_absorbs_water_and_becomes_wet() {
    let mut g = world();
    put(&mut g, CENTRE, source(FluidKind::Water));
    run(&mut g, 20);
    put(&mut g, at(24, Y + 1, 24), state("minecraft:sponge"));
    assert_eq!(name(&g, at(24, Y + 1, 24)), "minecraft:wet_sponge");
    assert_eq!(fl(&g, CENTRE), None);
}

// ---- persistence ----

fn open(path: &std::path::Path) -> Game {
    game_with(
        config(1, 2),
        Arc::new(FlatGenerator),
        Box::new(AnvilStorage::open(path).unwrap()),
        Box::new(AnvilStateStorage::open(path, path).unwrap()),
    )
}

#[test]
fn fluid_ticks_survive_a_restart_in_fluid_ticks() {
    let dir = std::env::temp_dir().join(format!(
        "composter-fluid-restart-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let pos = at(8, Y, 8);
    {
        let mut g = open(&dir);
        keep_loaded(&mut g, pos);
        put(&mut g, pos, source(FluidKind::Water));
        step(&mut g);
        step(&mut g);
        g.chunks.save_all_blocking();
        g.shutdown("restart");
    }
    {
        let mut g = open(&dir);
        keep_loaded(&mut g, pos);
        assert_eq!(g.chunks.queued_ticks().collect::<Vec<_>>(), [pos]);
        assert_eq!(g.chunks.pending_tick(pos), Some("minecraft:water"));
        // Three ticks remained (5 - 2).
        run(&mut g, 2);
        assert_eq!(level(&g, at(9, Y, 8)), None);
        run(&mut g, 2);
        assert_eq!(level(&g, at(9, Y, 8)), Some(1));
        g.shutdown("done");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bucket_events_can_cancel_and_replace_the_result() {
    use crate::extension::Event;
    let (mut g, c) = bucket_player(GameMode::Survival, "minecraft:water_bucket");
    let (ext, log) = script(|_, event| {
        if let Event::PlayerBucket { fill: false, result, .. } = event {
            result.item = item_id("minecraft:lava_bucket");
        }
    });
    g.set_extension(Some(Box::new(ext)));
    g.start_extension();
    use_bucket(&mut g, &c);
    assert_eq!(count(&log, "player_bucket"), 1);
    assert!(fl(&g, FLOOR).unwrap().source);
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:lava_bucket"));

    // Filling reports what the bucket becomes; cancelling leaves the water.
    let (mut g, c) = bucket_player(GameMode::Survival, "minecraft:water_bucket");
    use_bucket(&mut g, &c);
    let (ext, log) = script(|_, event| {
        if let Event::PlayerBucket { fill: true, result, cancelled, .. } = event {
            assert_eq!(result.item, item_id("minecraft:water_bucket"));
            *cancelled = true;
        }
    });
    g.set_extension(Some(Box::new(ext)));
    g.start_extension();
    use_bucket(&mut g, &c);
    assert_eq!(count(&log, "player_bucket"), 1);
    assert!(fl(&g, FLOOR).unwrap().source);
    assert_eq!(held(&g, &c).unwrap().item, item_id("minecraft:bucket"));
}
