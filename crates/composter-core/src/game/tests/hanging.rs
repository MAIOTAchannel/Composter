//! Item frames, glow item frames, paintings and filled maps.
//!
//! Flat world: the grass layer is y = -61, a player stands at (0.5, -60, 0.5). The test wall is
//! the stone block `WALL`; a frame placed on its east face hangs in `CELL`.

use composter_data::{blocks, items};

use super::*;
use crate::game::hanging::Decor;
use crate::session::HangingAppearance;

const WALL: BlockPos = BlockPos::new(3, -60, 0);
const CELL: BlockPos = BlockPos::new(4, -60, 0);

fn stone() -> BlockState {
    blocks::default_state("minecraft:stone").expect("stone")
}

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    assert!(g.set_block(WALL, stone()));
    (g, c)
}

fn use_on(c: &Client, pos: BlockPos, face: Face) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos,
        face,
        cursor: [0.5, 0.5, 0.5],
    });
}

/// Puts a frame on the east face of `WALL` with the first slot holding `held`.
fn hang_frame(g: &mut Game, c: &mut Client, name: &str) -> i32 {
    give(g, c, Slot::Inventory(0), some_stack(name, 1));
    c.drain();
    use_on(c, WALL, Face::East);
    step(g);
    *g.hangings.keys().next().expect("a frame was hung")
}

#[test]
fn an_item_frame_is_hung_on_the_face_that_was_clicked() {
    let (mut g, mut c) = world();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:item_frame", 2),
    );
    c.drain();
    use_on(&c, WALL, Face::East);
    step(&mut g);
    assert_eq!(g.hangings.len(), 1);
    let h = g.hangings.values().next().unwrap();
    assert_eq!((h.pos, h.facing), (CELL, Face::East));
    assert!(matches!(
        h.decor,
        Decor::Frame {
            glow: false,
            item: None,
            rotation: 0,
            ..
        }
    ));
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().count, 1);
    let seen = c.drain();
    assert!(seen.iter().any(|u| matches!(
        u,
        ViewUpdate::EntitySpawn(s) if matches!(&s.kind, EntityKind::Hanging(h) if h.facing == Face::East)
    )));
}

#[test]
fn a_frame_cannot_be_hung_where_another_one_is() {
    let (mut g, mut c) = world();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:item_frame", 5),
    );
    use_on(&c, WALL, Face::East);
    step(&mut g);
    use_on(&c, WALL, Face::East);
    step(&mut g);
    assert_eq!(g.hangings.len(), 1);
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().count, 4);
    c.drain();
}

#[test]
fn a_frame_takes_an_item_and_turns_it_on_use() {
    let (mut g, mut c) = world();
    let id = hang_frame(&mut g, &mut c, "minecraft:glow_item_frame");
    give(
        &mut g,
        &c,
        Slot::Inventory(1),
        some_stack("minecraft:stick", 3),
    );
    c.send(ClientAction::SetHeldSlot(1));
    step(&mut g);
    c.drain();
    c.send(ClientAction::InteractMob {
        target: id,
        hand: Hand::Main,
    });
    step(&mut g);
    let Decor::Frame {
        item,
        rotation,
        glow,
        ..
    } = &g.hangings[&id].decor
    else {
        panic!("a frame");
    };
    assert!(*glow);
    assert_eq!(item.as_ref().map(|s| s.count), Some(1));
    assert_eq!(*rotation, 0);
    assert_eq!(player(&g, &c).inventory[1].as_ref().unwrap().count, 2);
    let told = c.drain();
    assert!(told.iter().any(|u| matches!(
        u,
        ViewUpdate::HangingUpdate { entity_id, hanging }
            if *entity_id == id && matches!(&hanging.kind, HangingAppearance::ItemFrame { item: Some(_), .. })
    )));
    for turn in 1..=9u8 {
        c.send(ClientAction::InteractMob {
            target: id,
            hand: Hand::Main,
        });
        step(&mut g);
        let Decor::Frame { rotation, .. } = &g.hangings[&id].decor else {
            panic!("a frame");
        };
        assert_eq!(*rotation, turn % 8);
    }
    assert_eq!(
        player(&g, &c).inventory[1].as_ref().unwrap().count,
        2,
        "turning takes nothing"
    );
}

#[test]
fn a_comparator_reads_the_rotation_of_the_framed_item() {
    let (mut g, mut c) = world();
    let id = hang_frame(&mut g, &mut c, "minecraft:item_frame");
    assert_eq!(g.frame_signal(CELL, Face::East), Some(0), "an empty frame");
    if let Some(h) = g.hangings.get_mut(&id)
        && let Decor::Frame { item, rotation, .. } = &mut h.decor
    {
        *item = some_stack("minecraft:stick", 1);
        *rotation = 4;
    }
    assert_eq!(g.frame_signal(CELL, Face::East), Some(5));
    assert_eq!(g.frame_signal(CELL, Face::West), None, "another facing");
}

#[test]
fn hitting_a_frame_takes_the_item_first_then_the_frame() {
    let (mut g, mut c) = world();
    let id = hang_frame(&mut g, &mut c, "minecraft:item_frame");
    if let Some(h) = g.hangings.get_mut(&id)
        && let Decor::Frame {
            item, drop_chance, ..
        } = &mut h.decor
    {
        *item = some_stack("minecraft:stick", 1);
        *drop_chance = 1.0;
    }
    c.drain();
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    assert_eq!(g.hangings.len(), 1, "the frame stays");
    let Decor::Frame { item, .. } = &g.hangings[&id].decor else {
        panic!("a frame");
    };
    assert!(item.is_none());
    assert_eq!(g.items.len(), 1, "the stick dropped");
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    assert!(g.hangings.is_empty());
    assert!(despawned(&c.drain()).contains(&id));
    assert_eq!(g.items.len(), 2, "the frame dropped too");
}

#[test]
fn a_creative_player_breaks_a_frame_without_a_drop() {
    let (mut g, mut c) = world();
    let id = hang_frame(&mut g, &mut c, "minecraft:item_frame");
    set_mode(&mut g, &c, GameMode::Creative);
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    assert!(g.hangings.is_empty());
    assert!(g.items.is_empty());
}

#[test]
fn a_frame_pops_off_when_its_support_is_gone() {
    let (mut g, mut c) = world();
    hang_frame(&mut g, &mut c, "minecraft:item_frame");
    assert!(g.set_block(WALL, BlockState::AIR));
    for _ in 0..101 {
        step(&mut g);
    }
    assert!(g.hangings.is_empty(), "the check runs every 100 ticks");
    assert_eq!(g.items.len(), 1);
    c.drain();
}

#[test]
fn a_painting_takes_the_largest_variant_that_fits() {
    let (mut g, mut c) = world();
    // A wall of 3 x 2 blocks and nothing larger: the biggest placeable painting is 3 x 2 or
    // smaller, never wider than the wall.
    for z in 0..3 {
        for y in -60..-58 {
            g.set_block(BlockPos::new(3, y, z), stone());
        }
    }
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:painting", 1),
    );
    use_on(&c, BlockPos::new(3, -60, 1), Face::East);
    step(&mut g);
    assert_eq!(g.hangings.len(), 1);
    let Decor::Painting { variant } = g.hangings.values().next().unwrap().decor else {
        panic!("a painting");
    };
    let v = composter_data::paintings::VARIANTS[usize::from(variant)];
    assert!(v.placeable);
    assert!(v.width <= 3 && v.height <= 2, "{v:?}");
    let best = composter_data::paintings::VARIANTS
        .iter()
        .filter(|p| p.placeable && p.width <= 3 && p.height <= 2)
        .map(|p| u32::from(p.width) * u32::from(p.height))
        .max()
        .unwrap();
    assert_eq!(u32::from(v.width) * u32::from(v.height), best);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::EntitySpawn(s) if matches!(&s.kind, EntityKind::Hanging(h)
            if matches!(h.kind, HangingAppearance::Painting { .. }))
    )));
}

#[test]
fn a_painting_needs_a_horizontal_face() {
    let (mut g, mut c) = world();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:painting", 1),
    );
    use_on(&c, BlockPos::new(3, -61, 0), Face::Up);
    step(&mut g);
    assert!(g.hangings.is_empty());
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().count, 1);
    c.drain();
}

#[test]
fn a_frame_keeps_its_data_through_a_record() {
    let (mut g, mut c) = world();
    let id = hang_frame(&mut g, &mut c, "minecraft:glow_item_frame");
    if let Some(h) = g.hangings.get_mut(&id)
        && let Decor::Frame {
            item,
            rotation,
            invisible,
            ..
        } = &mut h.decor
    {
        *item = some_stack("minecraft:stick", 1);
        *rotation = 6;
        *invisible = true;
    }
    let record = g.hangings[&id].to_record();
    let before = g.hangings[&id].decor.clone();
    g.hangings.clear();
    let restored = g.restore_hanging(record).expect("restored");
    let h = &g.hangings[&restored];
    assert_eq!((h.pos, h.facing), (CELL, Face::East));
    assert_eq!(h.decor, before);
    c.drain();
}

#[test]
fn a_painting_keeps_its_variant_through_a_record() {
    let (mut g, mut c) = world();
    let id = g.put_hanging(CELL, Face::East, Decor::Painting { variant: 5 });
    let record = g.hangings[&id].to_record();
    g.hangings.clear();
    let restored = g.restore_hanging(record).expect("restored");
    assert_eq!(g.hangings[&restored].decor, Decor::Painting { variant: 5 });
    c.drain();
}

// ---- maps ----

fn filled_map_in(g: &Game, c: &Client) -> Option<ItemStack> {
    player(g, c)
        .inventory
        .iter()
        .flatten()
        .find(|s| items::name(s.item) == Some("minecraft:filled_map"))
        .cloned()
}

#[test]
fn non_locator_map_does_not_start_tracking_players_on_first_use_or_reload() {
    let (mut g, c) = world();
    give(&mut g, &c, Slot::Inventory(0), crate::maps::non_locator_map(1));
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    let id = crate::maps::map_id(&filled_map_in(&g, &c).unwrap()).unwrap();
    assert!(!g.maps.data[&id].tracking_position);
    let (changes, counter) = g.maps.take_dirty();
    let mut fresh = game(4, 4);
    fresh.maps.load(&changes, counter, 0);
    assert!(!fresh.maps.data[&id].tracking_position);
}

#[test]
fn an_empty_map_becomes_a_map_of_the_players_surroundings() {
    let (mut g, mut c) = world();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:map", 1),
    );
    c.drain();
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    let map = filled_map_in(&g, &c).expect("a filled map");
    let id = crate::maps::map_id(&map).expect("a map id");
    let data = &g.maps.data[&id];
    assert_eq!(data.scale, 0);
    assert_eq!((data.center_x, data.center_z), (0, 0));
    assert!(data.tracking_position);
    let mut pixels = None;
    for _ in 0..3 {
        for u in c.drain() {
            if let ViewUpdate::MapData(update) = u
                && update.map_id == id
                && let Some(patch) = update.patch
            {
                pixels = Some(patch);
            }
        }
        step(&mut g);
    }
    let patch = pixels.expect("the map was sent");
    assert_eq!((patch.width, patch.height), (128, 128));
    assert_eq!(patch.colors.len(), 128 * 128);
    assert!(
        patch.colors.iter().any(|c| *c != 0),
        "the grass under the player is coloured"
    );
}

#[test]
fn map_ids_count_up_and_survive_a_reload() {
    let (mut g, c) = world();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:map", 2),
    );
    for _ in 0..2 {
        c.send(ClientAction::UseItem { hand: Hand::Main });
        step(&mut g);
    }
    let (changed, counter) = g.maps.take_dirty();
    assert_eq!(changed.len(), 2);
    assert_eq!(counter, Some(1));
    let mut fresh = game(4, 4);
    fresh.maps.load(&changed, counter, 0);
    assert_eq!(fresh.maps.data.len(), 2);
    assert_eq!(
        fresh.maps.data[&0].colors, g.maps.data[&0].colors,
        "pixels are kept"
    );
}

#[test]
fn a_map_in_a_frame_is_drawn_by_the_frame() {
    let (mut g, mut c) = world();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:map", 1),
    );
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    let map = filled_map_in(&g, &c).expect("a filled map");
    let id = hang_frame(&mut g, &mut c, "minecraft:item_frame");
    give(&mut g, &c, Slot::Inventory(1), Some(map.clone()));
    c.send(ClientAction::SetHeldSlot(1));
    step(&mut g);
    c.drain();
    c.send(ClientAction::InteractMob {
        target: id,
        hand: Hand::Main,
    });
    step(&mut g);
    let Decor::Frame { item, .. } = &g.hangings[&id].decor else {
        panic!("a frame");
    };
    assert_eq!(
        item.as_ref().and_then(crate::maps::map_id),
        crate::maps::map_id(&map)
    );
}
