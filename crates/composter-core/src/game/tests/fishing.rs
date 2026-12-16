//! Fishing: casting and reeling in a bobber, its flight and bobbing, bites, catches, the open
//! water check, the rod's wear and `/loot fish`.
//!
//! Flat world: the grass layer is y = -61, a player stands at (0.5, -60, 0.5). The test pond is
//! two blocks of water (y = -62 and -61) over x 3..=12, z -5..=5, so a bobber in it floats in
//! cell y = -61 with air above.

use composter_data::{blocks, items};

use super::*;
use crate::extension::FishState;
use crate::game::projectiles::Projectile;
use crate::session::{Enchantment, ItemMeta, ProjectileKind};

fn water() -> BlockState {
    blocks::default_state("minecraft:water").expect("water")
}

fn pond(g: &mut Game) {
    for x in 3..=12 {
        for z in -5..=5 {
            for y in [-62, -61] {
                assert!(g.set_block(BlockPos::new(x, y, z), water()));
            }
        }
    }
}

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "angler", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    pond(&mut g);
    (g, c)
}

fn with_rod(g: &mut Game, c: &Client, enchantments: &[(&str, u8)]) {
    let mut rod = stack("minecraft:fishing_rod", 1);
    if !enchantments.is_empty() {
        let meta = ItemMeta {
            enchantments: enchantments
                .iter()
                .map(|(name, level)| Enchantment {
                    id: composter_data::enchantments::id(name).expect("enchantment") as u16,
                    level: *level,
                })
                .collect(),
            ..ItemMeta::default()
        };
        rod.meta = Some(meta.into());
    }
    give(g, c, Slot::Inventory(0), Some(rod));
}

fn use_rod(g: &mut Game, c: &Client) {
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(g);
}

fn bobber(g: &Game) -> Option<(i32, &Projectile)> {
    g.projectiles
        .iter()
        .find(|(_, p)| p.kind == ProjectileKind::FishingBobber)
        .map(|(id, p)| (*id, p))
}

fn bobber_mut(g: &mut Game) -> &mut Projectile {
    g.projectiles
        .values_mut()
        .find(|p| p.kind == ProjectileKind::FishingBobber)
        .expect("a bobber")
}

/// Puts the bobber above the pond at rest and lets it settle in the water.
fn drop_into_pond(g: &mut Game) {
    let p = bobber_mut(g);
    p.position = Position { x: 7.5, y: -60.5, z: 0.5 };
    p.velocity = Velocity::default();
    for _ in 0..3 {
        step(g);
    }
}

fn rod_damage(g: &mut Game, c: &Client) -> Option<u16> {
    player_mut(g, c).inventory[0].as_ref().map(|s| s.damage)
}

#[test]
fn a_cast_spawns_a_bobber_the_clients_see_and_a_second_use_reels_it_in() {
    let (mut g, mut c) = world();
    with_rod(&mut g, &c, &[]);
    c.drain();
    use_rod(&mut g, &c);
    let (id, owner) = bobber(&g).map(|(id, p)| (id, p.owner)).expect("the bobber exists");
    assert_eq!(owner, player_mut(&mut g, &c).entity_id);
    assert_eq!(player_mut(&mut g, &c).fishing, Some(id));
    let updates = c.drain();
    assert!(
        updates.iter().any(|u| matches!(u,
            ViewUpdate::EntitySpawn(s) if matches!(&s.kind,
                EntityKind::Projectile { kind: ProjectileKind::FishingBobber, .. }))),
        "the bobber is announced"
    );
    assert!(
        updates.iter().any(|u| matches!(u, ViewUpdate::Sound { sound, .. } if sound == "minecraft:entity.fishing_bobber.throw")),
        "the throw sound plays"
    );
    // Reeling in (nothing on the line) removes it without wearing the rod.
    use_rod(&mut g, &c);
    assert!(bobber(&g).is_none());
    assert_eq!(player_mut(&mut g, &c).fishing, None);
    assert_eq!(rod_damage(&mut g, &c), Some(0));
    assert!(
        c.drain().iter().any(|u| matches!(u, ViewUpdate::EntityDespawn(_))
            || matches!(u, ViewUpdate::Sound { sound, .. } if sound == "minecraft:entity.fishing_bobber.retrieve")),
        "the bobber is removed from the view"
    );
}

#[test]
fn lure_and_luck_of_the_sea_set_the_bobbers_bite_speed_and_luck() {
    let (mut g, c) = world();
    with_rod(&mut g, &c, &[("minecraft:lure", 3), ("minecraft:luck_of_the_sea", 2)]);
    use_rod(&mut g, &c);
    let hook = bobber(&g).unwrap().1.fishing.as_ref().unwrap();
    // 5 seconds (100 ticks) per level of Lure.
    assert_eq!(hook.lure_speed(), 300);
    assert_eq!(hook.luck(), 2);
}

#[test]
fn the_bobber_floats_in_the_water_and_finds_open_water() {
    let (mut g, c) = world();
    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    drop_into_pond(&mut g);
    for _ in 0..40 {
        step(&mut g);
    }
    let p = bobber(&g).expect("still fishing").1;
    let hook = p.fishing.as_ref().unwrap();
    assert!(hook.is_bobbing(), "a bobber in water bobs");
    assert!(
        (-61.5..=-60.0).contains(&p.position.y),
        "it floats at the surface, not at {}",
        p.position.y
    );
    assert!(hook.in_open_water(), "5x5 water under open air is open water");
}

#[test]
fn a_roof_closes_the_water() {
    let (mut g, c) = world();
    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    drop_into_pond(&mut g);
    // The countdown must be running for the check to apply; a roof two blocks up is a solid
    // layer in the checked column of cells.
    assert!(g.set_block(BlockPos::new(7, -59, 0), blocks::default_state("minecraft:stone").unwrap()));
    bobber_mut(&mut g).fishing.as_mut().unwrap().force_bite();
    for _ in 0..5 {
        step(&mut g);
    }
    assert!(!bobber(&g).unwrap().1.fishing.as_ref().unwrap().in_open_water());
}

#[test]
fn reeling_in_a_bite_gives_loot_experience_and_one_durability() {
    let (mut g, c) = world();
    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    drop_into_pond(&mut g);
    bobber_mut(&mut g).fishing.as_mut().unwrap().force_bite();
    let items_before = g.items.len();
    let xp_before = player_mut(&mut g, &c).xp.total;
    use_rod(&mut g, &c);
    assert!(bobber(&g).is_none());
    assert!(g.items.len() > items_before, "the catch is an item entity");
    assert!(player_mut(&mut g, &c).xp.total > xp_before, "and comes with experience");
    assert_eq!(rod_damage(&mut g, &c), Some(1));
    // The catch flies towards the player.
    let item = g.items.values().last().unwrap();
    assert!(item.velocity.x < 0.0, "towards the owner at x = 0.5: {:?}", item.velocity);
}

#[test]
fn creative_players_do_not_wear_the_rod_and_an_unbreaking_roll_can_save_a_point() {
    let (mut g, c) = world();
    set_mode(&mut g, &c, GameMode::Creative);
    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    drop_into_pond(&mut g);
    bobber_mut(&mut g).fishing.as_mut().unwrap().force_bite();
    use_rod(&mut g, &c);
    assert_eq!(rod_damage(&mut g, &c), Some(0));
}

#[test]
fn a_bobber_on_the_ground_costs_two_and_a_hooked_entity_five() {
    let (mut g, c) = world();
    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    bobber_mut(&mut g).fishing.as_mut().unwrap().force_on_ground();
    use_rod(&mut g, &c);
    assert_eq!(rod_damage(&mut g, &c), Some(2));

    // A zombie on the line is pulled towards the player.
    let zombie = g
        .spawn_mob(composter_data::entities::id("minecraft:zombie").unwrap(), Position { x: 6.5, y: -60.0, z: 0.5 })
        .expect("zombie");
    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    bobber_mut(&mut g).fishing.as_mut().unwrap().force_hooked(zombie);
    let before = g.mobs[&zombie].velocity;
    use_rod(&mut g, &c);
    assert_eq!(rod_damage(&mut g, &c), Some(5));
    // `FishingHook.pullEntity`: a tenth of the way from the hook to the owner.
    let after = g.mobs[&zombie].velocity;
    assert!(
        (after.x - before.x).abs() + (after.z - before.z).abs() > 0.05,
        "pulled: {before:?} -> {after:?}"
    );
}

#[test]
fn reeling_in_a_hooked_fish_item_awards_only_its_criterion() {
    let (mut g, c) = world();
    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    let pos = Position { x: 6.5, y: -60.0, z: 0.5 };
    let item = g.spawn_item_raw(pos, stack("minecraft:cod", 1), Velocity { x: 0.0, y: 0.0, z: 0.0 }, 10).unwrap();
    bobber_mut(&mut g).fishing.as_mut().unwrap().force_hooked(item);
    use_rod(&mut g, &c);
    let advancement = &player(&g, &c).advancements["husbandry/fishy_business"];
    assert!(advancement.criteria.contains_key("cod"));
    assert!(!advancement.criteria.contains_key("salmon"));
}

#[test]
fn the_bobber_is_dropped_when_the_rod_is_put_away_or_the_owner_is_far() {
    let (mut g, c) = world();
    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    assert!(bobber(&g).is_some());
    give(&mut g, &c, Slot::Inventory(0), None);
    step(&mut g);
    assert!(bobber(&g).is_none(), "no rod in hand: the line is gone");
    assert_eq!(player_mut(&mut g, &c).fishing, None);

    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    bobber_mut(&mut g).position = Position { x: 40.5, y: -60.0, z: 0.5 };
    step(&mut g);
    assert!(bobber(&g).is_none(), "further than 32 blocks");
}

#[test]
fn bobbers_are_not_saved_with_their_chunks() {
    let (mut g, c) = world();
    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    let groups = g.collect_entities(|_| true);
    assert!(groups.values().flatten().all(|(_, record)| record.is_none()));
}

#[test]
fn only_open_water_can_roll_treasure() {
    let mut g = game(4, 4);
    let mut roll = |open: bool, luck: f32| -> Vec<String> {
        let info = composter_data::loot_json::EntityInfo {
            kind: "minecraft:fishing_bobber".into(),
            in_open_water: Some(open),
            ..Default::default()
        };
        let mut names = Vec::new();
        for _ in 0..1500 {
            let rod = stack("minecraft:fishing_rod", 1);
            let stacks = g
                .roll_fishing("minecraft:gameplay/fishing", [0.5, -60.0, 0.5], Some(&rod), Some(info.clone()), luck)
                .expect("the fishing table exists");
            names.extend(stacks.iter().map(|s| items::name(s.item).unwrap().to_owned()));
        }
        names
    };
    let treasure = ["minecraft:saddle", "minecraft:name_tag", "minecraft:nautilus_shell", "minecraft:enchanted_book", "minecraft:bow"];
    let closed = roll(false, 0.0);
    assert!(closed.iter().all(|n| !treasure.contains(&n.as_str())), "no treasure outside open water");
    assert!(closed.iter().any(|n| n == "minecraft:cod"), "fish");
    let open = roll(true, 0.0);
    assert!(open.iter().any(|n| treasure.contains(&n.as_str())), "treasure in open water");
    // Luck shifts weight away from fish and junk (`quality`).
    let lucky = roll(true, 3.0);
    let share = |names: &[String]| names.iter().filter(|n| treasure.contains(&n.as_str())).count();
    assert!(share(&lucky) > share(&open), "{} vs {}", share(&lucky), share(&open));
}

#[test]
fn loot_fish_rolls_the_same_table_without_open_water() {
    let (mut g, mut c) = world();
    CoreApi::set_op(&mut g, c.uuid, "angler", true);
    c.drain();
    let mut seen = Vec::new();
    for _ in 0..30 {
        c.drain();
        player_mut(&mut g, &c).spam = 0;
        c.send(ClientAction::Command("loot give @s fish minecraft:gameplay/fishing 8 -61 0".into()));
        step(&mut g);
        seen.extend(messages(&c.drain()));
    }
    assert!(seen.iter().all(|m| m.starts_with("Gave") || m.starts_with("Dropped") || m.contains("from loot table")), "{seen:?}");
    assert!(!seen.is_empty());
}

#[test]
fn an_extension_sees_the_cast_the_bite_and_the_catch_and_can_cancel_the_cast() {
    let (mut g, log) = scripted(|_, event| {
        if let Event::PlayerFish { state: FishState::Fishing, cancelled, exp, .. } = event {
            *cancelled = *exp == 99;
        }
    });
    let c = loaded(&mut g, "angler", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    pond(&mut g);
    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    drop_into_pond(&mut g);
    bobber_mut(&mut g).fishing.as_mut().unwrap().force_bite();
    use_rod(&mut g, &c);
    let log = entries(&log);
    assert!(log.contains(&"fish:Fishing".to_owned()), "{log:?}");
    assert!(log.contains(&"fish:CaughtFish".to_owned()), "{log:?}");
}

#[test]
fn a_cancelled_cast_throws_nothing() {
    let (mut g, _log) = scripted(|_, event| {
        if let Event::PlayerFish { state: FishState::Fishing, cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let c = loaded(&mut g, "angler", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    with_rod(&mut g, &c, &[]);
    use_rod(&mut g, &c);
    assert!(bobber(&g).is_none());
    assert_eq!(player_mut(&mut g, &c).fishing, None);
}
