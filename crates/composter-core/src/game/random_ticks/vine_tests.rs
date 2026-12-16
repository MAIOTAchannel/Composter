use super::super::tests::*;
use super::vines::Vine;
use super::*;

fn stone() -> BlockState {
    blocks::default_state("minecraft:stone").unwrap()
}

fn vine_on(faces: &[Face]) -> BlockState {
    faces
        .iter()
        .fold(Vine::default(), |v, &f| v.with(f, true))
        .state()
}

/// A vine at `pos` hanging on a stone wall to its north; air around.
fn vine_wall(g: &mut Game, pos: BlockPos) {
    for dy in -3..=3 {
        for dx in -6..=6 {
            for dz in -6..=6 {
                g.set_block(offset(pos, dx, dy, dz), BlockState::AIR);
            }
        }
    }
    for dy in -2..=2 {
        for dx in -2..=2 {
            g.set_block(offset(pos, dx, dy, -1), stone());
        }
    }
    g.set_block(pos, vine_on(&[Face::North]));
}

fn tick_with_seed(g: &mut Game, pos: BlockPos, seed: i64) {
    g.random_ticks.chance_rng = Rng::new(seed);
    let state = g.block_at(pos).unwrap();
    g.random_tick_block(pos, state);
}

#[test]
fn vines_always_random_tick() {
    assert!(randomly_ticks(vine_on(&[Face::North])));
    assert!(randomly_ticks(vine_on(&[])));
}

#[test]
fn vines_grow_down_and_up_only_with_the_rule() {
    let mut g = game(2, 2);
    let _client = loaded(&mut g, "gardener", 2);
    let pos = BlockPos::new(8, -60, 8);
    let below = Face::Down.offset(pos);
    let above = Face::Up.offset(pos);
    let (mut grew_down, mut grew_up) = (false, false);
    for seed in 0..300 {
        vine_wall(&mut g, pos);
        tick_with_seed(&mut g, pos, seed);
        if let Some(v) = Vine::of(g.block_at(below).unwrap()) {
            assert_eq!(v, Vine::default().with(Face::North, true));
            grew_down = true;
        }
        if let Some(v) = Vine::of(g.block_at(above).unwrap()) {
            assert_eq!(v, Vine::default().with(Face::North, true));
            grew_up = true;
        }
    }
    assert!(grew_down && grew_up);
    g.world
        .rules
        .set_flag(composter_world::gamerules::Rule::SpreadVines, false);
    for seed in 0..300 {
        vine_wall(&mut g, pos);
        tick_with_seed(&mut g, pos, seed);
        assert_eq!(g.block_at(below), Some(BlockState::AIR));
        assert_eq!(g.block_at(above), Some(BlockState::AIR));
        assert_eq!(g.block_at(pos), Some(vine_on(&[Face::North])));
    }
}

#[test]
fn vines_stop_growing_upwards_when_crowded() {
    let mut g = game(2, 2);
    let _client = loaded(&mut g, "gardener", 2);
    let pos = BlockPos::new(8, -60, 8);
    let above = Face::Up.offset(pos);
    for crowd in [3, 4] {
        let mut grew = false;
        for seed in 0..300 {
            vine_wall(&mut g, pos);
            // `crowd` further vines inside the 9x3x9 box; the ticking vine counts too.
            for i in 0..crowd {
                g.set_block(offset(pos, 3, 0, -3 + i), vine_on(&[Face::Up]));
            }
            tick_with_seed(&mut g, pos, seed);
            grew |= g.block_at(above) != Some(BlockState::AIR);
        }
        assert_eq!(grew, crowd == 3, "crowd {crowd}");
    }
}

#[test]
fn vines_spread_sideways_onto_walls_and_along_them() {
    let mut g = game(2, 2);
    let _client = loaded(&mut g, "gardener", 2);
    let pos = BlockPos::new(8, -60, 8);
    let east = Face::East.offset(pos);
    let mut onto_wall = false;
    for seed in 0..400 {
        vine_wall(&mut g, pos);
        g.set_block(east, stone());
        tick_with_seed(&mut g, pos, seed);
        onto_wall |= g.block_at(pos) == Some(vine_on(&[Face::North, Face::East]));
    }
    assert!(onto_wall);
    let mut along = false;
    for seed in 0..400 {
        vine_wall(&mut g, pos);
        tick_with_seed(&mut g, pos, seed);
        along |= g.block_at(east) == Some(vine_on(&[Face::North]));
        assert_eq!(g.block_at(pos), Some(vine_on(&[Face::North])));
    }
    assert!(along);
}
