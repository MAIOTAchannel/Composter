//! `projectiles_can_break_blocks`: arrows and tridents snap chorus flowers, decorated pots and
//! (fast tridents) pointed dripstone.

use super::*;
use crate::game::arrows::{Pickup, ShotSpec};
use crate::session::ProjectileKind;
use composter_world::gamerules::Rule;

fn block(name: &str) -> BlockState {
    composter_data::blocks::default_state(name).unwrap()
}

/// Fires `kind` at power `power` along +x at a block three cells east of the player and runs
/// the world until the shot has landed.
fn shoot_at(g: &mut Game, c: &Client, target: &str, kind: ProjectileKind, power: f32) -> BlockPos {
    let feet = player(g, c).position;
    let owner = player(g, c).entity_id;
    let pos = BlockPos::new(
        feet.x.floor() as i32 + 3,
        (feet.y + 1.0).floor() as i32,
        feet.z.floor() as i32,
    );
    assert!(g.set_block(pos, block(target)));
    g.spawn_arrow(ShotSpec {
        kind,
        stack: stack(
            if kind == ProjectileKind::Trident {
                "minecraft:trident"
            } else {
                "minecraft:arrow"
            },
            1,
        ),
        owner,
        owner_uuid: None,
        position: Position {
            x: feet.x,
            y: feet.y + 1.5,
            z: feet.z,
        },
        direction: [1.0, 0.0, 0.0],
        power,
        uncertainty: 0.0,
        inherit: Velocity::default(),
        crit: false,
        pickup: Pickup::Disallowed,
        weapon: None,
    });
    for _ in 0..6 {
        step(g);
    }
    pos
}

#[test]
fn arrows_break_chorus_flowers_and_decorated_pots() {
    for target in ["minecraft:chorus_flower", "minecraft:decorated_pot"] {
        let mut g = game(4, 4);
        let c = loaded(&mut g, "archer", 2);
        let pos = shoot_at(&mut g, &c, target, ProjectileKind::Arrow, 1.5);
        assert_eq!(g.block_at(pos), Some(BlockState::AIR), "{target}");
    }
}

#[test]
fn the_gamerule_and_adventure_mode_stop_projectiles_breaking_blocks() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "archer", 2);
    g.world
        .rules
        .set_flag(Rule::ProjectilesCanBreakBlocks, false);
    let pos = shoot_at(
        &mut g,
        &c,
        "minecraft:chorus_flower",
        ProjectileKind::Arrow,
        1.5,
    );
    assert_eq!(g.block_at(pos), Some(block("minecraft:chorus_flower")));

    let mut g = game(4, 4);
    let c = loaded(&mut g, "archer", 2);
    set_mode(&mut g, &c, GameMode::Adventure);
    let pos = shoot_at(
        &mut g,
        &c,
        "minecraft:decorated_pot",
        ProjectileKind::Arrow,
        1.5,
    );
    assert_eq!(g.block_at(pos), Some(block("minecraft:decorated_pot")));
}

#[test]
fn only_a_fast_trident_breaks_pointed_dripstone() {
    for (kind, power, broken) in [
        (ProjectileKind::Trident, 2.5, true),
        (ProjectileKind::Trident, 0.5, false),
        (ProjectileKind::Arrow, 2.5, false),
    ] {
        let mut g = game(4, 4);
        let c = loaded(&mut g, "archer", 2);
        let pos = shoot_at(&mut g, &c, "minecraft:pointed_dripstone", kind, power);
        assert_eq!(
            g.block_at(pos) == Some(BlockState::AIR),
            broken,
            "{kind:?} power {power}"
        );
    }
}
