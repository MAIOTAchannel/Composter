//! First right-click parity fixes found by `docs/parity/interactions`.

use super::*;

fn survivor() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    (g, c)
}

fn hold(g: &mut Game, c: &Client, name: &str) {
    give(g, c, Slot::Inventory(0), some_stack(name, 1));
}

fn use_item(g: &mut Game, c: &Client) {
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(g);
}

fn using(g: &Game, c: &Client) -> bool {
    player(g, c).using.is_some()
}

fn knowledge_book(recipes: &[&str]) -> ItemStack {
    crate::maps::with_recipes(stack("minecraft:knowledge_book", 1), recipes)
}

fn stone() -> BlockState {
    composter_data::blocks::default_state("minecraft:stone").unwrap()
}

fn has_filled_map(g: &Game, c: &Client) -> bool {
    (0..36).any(|n| {
        slot_of(g, c, Slot::Inventory(n))
            .is_some_and(|s| s.item == item_id("minecraft:filled_map"))
    })
}

#[test]
fn a_knowledge_book_is_used_up_and_teaches_its_recipes() {
    let (mut g, c) = survivor();
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(knowledge_book(&["minecraft:oak_planks"])),
    );
    assert!(!player(&g, &c).recipe_book.known.contains("minecraft:oak_planks"));
    use_item(&mut g, &c);
    assert!(player(&g, &c).recipe_book.known.contains("minecraft:oak_planks"));
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), None);
}

#[test]
fn a_knowledge_book_without_recipes_or_with_an_unknown_one_is_used_up_for_nothing() {
    for recipes in [&[][..], &["minecraft:oak_planks", "someplugin:thing"][..]] {
        let (mut g, c) = survivor();
        let known = player(&g, &c).recipe_book.known.len();
        give(&mut g, &c, Slot::Inventory(0), Some(knowledge_book(recipes)));
        use_item(&mut g, &c);
        assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), None, "{recipes:?}");
        assert_eq!(player(&g, &c).recipe_book.known.len(), known, "{recipes:?}");
    }
}

#[test]
fn a_creative_knowledge_book_is_kept() {
    let (mut g, c) = survivor();
    set_mode(&mut g, &c, GameMode::Creative);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(knowledge_book(&["minecraft:oak_planks"])),
    );
    use_item(&mut g, &c);
    assert!(player(&g, &c).recipe_book.known.contains("minecraft:oak_planks"));
    assert!(slot_of(&g, &c, Slot::Inventory(0)).is_some());
}

fn click_east(g: &mut Game, c: &Client, wall: BlockPos) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: wall,
        face: Face::East,
        cursor: [0.5, 0.5, 0.5],
    });
    step(g);
}

#[test]
fn an_empty_map_clicked_on_a_block_is_left_to_the_use_packet_on_java() {
    let (mut g, c) = survivor();
    let wall = BlockPos::new(3, -60, 0);
    assert!(g.set_block(wall, stone()));
    hold(&mut g, &c, "minecraft:map");
    click_east(&mut g, &c, wall);
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)).map(|s| s.item),
        Some(item_id("minecraft:map")),
        "`EmptyMapItem` has no `useOn`"
    );
    use_item(&mut g, &c);
    assert!(has_filled_map(&g, &c), "the following use packet makes the map");
}

#[test]
fn a_bedrock_click_on_a_block_uses_the_empty_map() {
    let (mut g, c) = survivor();
    player_mut(&mut g, &c).profile.edition = Edition::Bedrock;
    let wall = BlockPos::new(3, -60, 0);
    assert!(g.set_block(wall, stone()));
    hold(&mut g, &c, "minecraft:map");
    click_east(&mut g, &c, wall);
    assert!(has_filled_map(&g, &c));
}

#[test]
fn bundles_spears_horns_and_eyes_of_ender_start_a_use() {
    for name in [
        "minecraft:bundle",
        "minecraft:red_bundle",
        "minecraft:wooden_spear",
        "minecraft:netherite_spear",
        "minecraft:goat_horn",
        "minecraft:ender_eye",
    ] {
        let (mut g, c) = survivor();
        hold(&mut g, &c, name);
        use_item(&mut g, &c);
        assert!(using(&g, &c), "{name}");
        assert!(slot_of(&g, &c, Slot::Inventory(0)).is_some(), "{name} is kept");
        c.send(ClientAction::ReleaseItem);
        step(&mut g);
        assert!(!using(&g, &c), "{name} released");
    }
}

#[test]
fn each_goat_horn_plays_the_instrument_on_the_stack() {
    for variant in 0..8 {
        let (mut g, mut c) = survivor();
        let mut horn = stack("minecraft:goat_horn", 1);
        assert!(crate::item_wire::set_goat_horn(&mut horn, variant));
        give(&mut g, &c, Slot::Inventory(0), Some(horn));
        c.drain();
        use_item(&mut g, &c);
        let expected = format!("minecraft:item.goat_horn.sound.{variant}");
        assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::Sound { sound, .. } if sound == &expected)));
    }
}

#[test]
fn a_goat_horn_is_used_for_seven_seconds_and_heard() {
    let (mut g, mut c) = survivor();
    hold(&mut g, &c, "minecraft:goat_horn");
    c.drain();
    use_item(&mut g, &c);
    assert!(c.drain().iter().any(
        |u| matches!(u, ViewUpdate::Sound { sound, .. } if sound == "minecraft:item.goat_horn.sound.0")
    ));
    for _ in 0..138 {
        step(&mut g);
    }
    assert!(using(&g, &c));
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(!using(&g, &c), "`getUseDuration` is 140 ticks");
}

#[test]
fn a_goat_horn_starts_a_140_tick_item_cooldown_that_blocks_another_use() {
    let (mut g, mut c) = survivor();
    hold(&mut g, &c, "minecraft:goat_horn");
    c.drain();
    use_item(&mut g, &c);
    assert!(c.drain().iter().any(|u| matches!(u,
        ViewUpdate::ItemCooldown { item, ticks: 140 } if item == "minecraft:goat_horn")));
    c.send(ClientAction::ReleaseItem);
    step(&mut g);
    assert!(!using(&g, &c));
    use_item(&mut g, &c);
    assert!(!using(&g, &c), "the horn cannot be raised while it cools down");
    assert!(
        !c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::Sound { sound, .. } if sound.contains("goat_horn")))
    );
    for _ in 0..140 {
        step(&mut g);
    }
    use_item(&mut g, &c);
    assert!(using(&g, &c), "usable again once 140 ticks passed");
}

fn egg_at(g: &Game, pos: BlockPos) -> bool {
    g.block_at(pos) == composter_data::blocks::default_state("minecraft:dragon_egg")
}

fn click_up(g: &mut Game, c: &Client, pos: BlockPos) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos,
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    step(g);
}

#[test]
fn a_dragon_egg_with_no_ground_near_stays_where_it_is() {
    let (mut g, c) = survivor();
    let pos = BlockPos::new(2, -30, 2);
    assert!(g.set_block(
        pos,
        composter_data::blocks::default_state("minecraft:dragon_egg").unwrap()
    ));
    click_up(&mut g, &c, pos);
    assert!(egg_at(&g, pos), "every cell around it has air below");
}

#[test]
fn a_dragon_egg_only_lands_on_something() {
    let (mut g, c) = survivor();
    let pos = BlockPos::new(2, -58, 2);
    assert!(g.set_block(
        pos,
        composter_data::blocks::default_state("minecraft:dragon_egg").unwrap()
    ));
    click_up(&mut g, &c, pos);
    let eggs: Vec<BlockPos> = (-14..=18)
        .flat_map(|x| {
            (-62..=-50).flat_map(move |y| (-14..=18).map(move |z| BlockPos::new(x, y, z)))
        })
        .filter(|p| egg_at(&g, *p))
        .collect();
    assert_eq!(eggs.len(), 1, "{eggs:?}");
    let below = BlockPos::new(eggs[0].x, eggs[0].y - 1, eggs[0].z);
    assert!(g.block_at(below).is_some_and(|b| !b.is_air()), "{eggs:?}");
}
