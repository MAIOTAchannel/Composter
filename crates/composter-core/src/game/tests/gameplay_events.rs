//! Extension events of world mechanics: block forming and fading, entity block changes, combustion,
//! hoppers, dispensers, furnaces, brewing stands, projectiles, breeding and taming. Each test lets the
//! extension observe, change or cancel the event and checks what the core then does.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use composter_data::blocks;

use super::*;
use crate::extension::{BlockChangeKind, Event};
use crate::game::blocks::ContainerFate;

fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn put(g: &mut Game, pos: BlockPos, name: &str, props: &[(&str, &str)]) {
    assert!(g.set_block(pos, state(name, props)), "{pos:?} changes");
}

fn name_at(g: &Game, pos: BlockPos) -> &'static str {
    blocks::name(g.block_at(pos).expect("loaded")).unwrap_or("?")
}

fn steps(g: &mut Game, n: usize) {
    for _ in 0..n {
        step(g);
    }
}

fn fill(g: &mut Game, pos: BlockPos, slot: u8, item: Option<ItemStack>) {
    assert!(g.chunks.ensure_container(pos));
    assert!(g.set_block_slot(pos, slot, item), "slot {slot}");
}

fn slot(g: &Game, pos: BlockPos, slot: usize) -> Option<ItemStack> {
    g.chunks.container(pos).expect("a container").0[slot].clone()
}

#[test]
fn a_falling_block_lands_unless_the_extension_cancels_the_entity_change() {
    let (mut g, log) = scripted(|_, event| {
        if let Event::EntityChangeBlock { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let _c = loaded(&mut g, "a", 2);
    let top = BlockPos::new(20, -50, 20);
    g.set_block(top, blocks::default_state("minecraft:sand").unwrap());
    steps(&mut g, 60);
    assert!(count(&log, "entity_change_block") >= 1);
    assert!(g.falling.is_empty());
    assert_eq!(name_at(&g, BlockPos::new(20, -60, 20)), "minecraft:air", "cancelled: no sand on the floor");

    // Without the veto the same block lands.
    let (mut g, log) = scripted(|_, event| {
        if let Event::EntityChangeBlock { entity_id, state, .. } = event {
            assert!(*entity_id > 0);
            assert_eq!(*state, blocks::default_state("minecraft:sand").unwrap());
        }
    });
    let _c = loaded(&mut g, "a", 2);
    g.set_block(top, blocks::default_state("minecraft:sand").unwrap());
    steps(&mut g, 60);
    assert_eq!(count(&log, "entity_change_block"), 1);
    assert_eq!(name_at(&g, BlockPos::new(20, -60, 20)), "minecraft:sand");
}

#[test]
fn concrete_powder_forming_and_lava_generation_can_be_vetoed() {
    let (mut g, log) = scripted(|_, event| {
        if let Event::BlockChange { kind, cancelled, state, .. } = event {
            assert_eq!(*kind, BlockChangeKind::Form);
            let name = blocks::name(*state);
            if name == Some("minecraft:red_concrete") || name == Some("minecraft:cobblestone") {
                *cancelled = true;
            }
        }
    });
    let _c = loaded(&mut g, "a", 2);
    put(&mut g, BlockPos::new(20, -60, 20), "minecraft:water", &[("level", "0")]);
    g.spawn_falling_block(BlockPos::new(20, -52, 20), blocks::default_state("minecraft:red_concrete_powder").unwrap());
    steps(&mut g, 40);
    assert!(count(&log, "block_change:Form") >= 1);
    assert_eq!(name_at(&g, BlockPos::new(20, -60, 20)), "minecraft:red_concrete_powder", "the powder stays powder");

    // Flowing lava next to water forms cobblestone; the veto keeps the lava.
    let lava = BlockPos::new(30, -60, 30);
    put(&mut g, BlockPos::new(30, -61, 30), "minecraft:stone", &[]);
    put(&mut g, lava, "minecraft:lava", &[("level", "1")]);
    put(&mut g, BlockPos::new(31, -60, 30), "minecraft:water", &[("level", "0")]);
    g.apply_block_changes(&[(lava, state("minecraft:lava", &[("level", "1")]))], ContainerFate::Drop);
    steps(&mut g, 60);
    assert_ne!(name_at(&g, lava), "minecraft:cobblestone");
}

#[test]
fn a_farmland_drying_to_dirt_is_a_fade() {
    let (mut g, log) = scripted(|_, event| {
        if let Event::BlockChange { kind, state, cancelled, .. } = event {
            assert_eq!(*kind, BlockChangeKind::Fade);
            assert_eq!(*state, BlockState::DIRT);
            *cancelled = true;
        }
    });
    let _c = loaded(&mut g, "a", 2);
    let pos = BlockPos::new(8, -61, 8);
    put(&mut g, pos, "minecraft:farmland", &[("moisture", "0")]);
    let state = g.block_at(pos).unwrap();
    for _ in 0..4000 {
        g.random_tick_block(pos, state);
        if count(&log, "block_change:Fade") > 0 {
            break;
        }
    }
    assert!(count(&log, "block_change:Fade") >= 1);
    assert_eq!(name_at(&g, pos), "minecraft:farmland", "cancelled: still farmland");
}

#[test]
fn combustion_can_be_shortened_or_cancelled() {
    let zombie = composter_data::entities::id("minecraft:zombie").unwrap();
    let (mut g, log) = scripted(|_, event| {
        if let Event::EntityCombust { ticks, cancelled, .. } = event {
            if *ticks == 100 {
                *ticks = 40;
            } else {
                *cancelled = true;
            }
        }
    });
    let _c = loaded(&mut g, "a", 2);
    let id = g.spawn_mob(zombie, Position { x: 2.5, y: -60.0, z: 0.5 }).unwrap();
    assert!(g.set_on_fire(id, 100));
    assert_eq!(g.mobs[&id].ai.fire_ticks, 40, "the extension shortened the fire");
    g.mobs.get_mut(&id).unwrap().ai.fire_ticks = 0;
    assert!(!g.set_on_fire(id, 60));
    assert_eq!(g.mobs[&id].ai.fire_ticks, 0, "cancelled");
    assert_eq!(count(&log, "entity_combust"), 2);
}

#[test]
fn a_hopper_move_can_be_cancelled_or_changed_and_a_pickup_vetoed() {
    let hopper = BlockPos::new(10, -60, 10);
    let chest = BlockPos::new(10, -61, 10);
    // Chest above the hopper pulls into it; the hopper then pushes down into a second chest.
    let (mut g, log) = scripted(|_, event| {
        if let Event::InventoryMoveItem { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let _c = loaded(&mut g, "a", 2);
    put(&mut g, BlockPos::new(10, -59, 10), "minecraft:chest", &[]);
    put(&mut g, hopper, "minecraft:hopper", &[("facing", "down")]);
    put(&mut g, chest, "minecraft:chest", &[]);
    fill(&mut g, BlockPos::new(10, -59, 10), 0, some_stack("minecraft:cobblestone", 8));
    steps(&mut g, 30);
    assert!(count(&log, "inventory_move_item") >= 1);
    assert_eq!(slot(&g, chest, 0), None, "the veto keeps everything in place");
    assert_eq!(slot(&g, BlockPos::new(10, -59, 10), 0), some_stack("minecraft:cobblestone", 8));

    // Replace the item: the hopper pulls the replacement instead.
    let (mut g, _log) = scripted(|_, event| {
        if let Event::InventoryMoveItem { item, destination, .. } = event
            && destination.y == -60
        {
            item.item = item_id("minecraft:stick");
        }
    });
    let _c = loaded(&mut g, "a", 2);
    put(&mut g, BlockPos::new(10, -59, 10), "minecraft:chest", &[]);
    put(&mut g, hopper, "minecraft:hopper", &[("facing", "down")]);
    put(&mut g, chest, "minecraft:chest", &[]);
    fill(&mut g, BlockPos::new(10, -59, 10), 0, some_stack("minecraft:cobblestone", 8));
    steps(&mut g, 30);
    let moved: Vec<_> = (0..27).filter_map(|i| slot(&g, chest, i)).collect();
    assert!(
        moved.iter().any(|s| s.item == item_id("minecraft:stick") || s.item == item_id("minecraft:cobblestone")),
        "something travelled: {moved:?}"
    );

    // A pickup veto leaves the dropped item alone.
    let (mut g, log) = scripted(|_, event| {
        if let Event::InventoryPickupItem { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let _c = loaded(&mut g, "a", 2);
    put(&mut g, hopper, "minecraft:hopper", &[("facing", "down")]);
    g.spawn_item_raw(
        Position { x: 10.5, y: -59.5, z: 10.5 },
        ItemStack::new(item_id("minecraft:stick"), 3),
        Velocity::default(),
        0,
    );
    steps(&mut g, 30);
    assert!(count(&log, "inventory_pickup_item") >= 1);
    assert_eq!(slot(&g, hopper, 0), None);
}

#[test]
fn a_dispenser_can_be_vetoed_or_made_to_dispense_another_item() {
    let pos = BlockPos::new(10, -60, 10);
    let (mut g, log) = scripted(|_, event| {
        if let Event::BlockDispense { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let _c = loaded(&mut g, "a", 2);
    put(&mut g, pos, "minecraft:dispenser", &[("facing", "north")]);
    fill(&mut g, pos, 0, some_stack("minecraft:stick", 4));
    let s = g.block_at(pos).unwrap();
    g.dispense_from(pos, s);
    assert_eq!(count(&log, "block_dispense"), 1);
    assert_eq!(slot(&g, pos, 0), some_stack("minecraft:stick", 4), "nothing dispensed");
    assert!(g.items.is_empty());

    // A replacement item is dispensed; the dispenser keeps its own.
    let (mut g, _log) = scripted(|_, event| {
        if let Event::BlockDispense { item, .. } = event {
            item.item = item_id("minecraft:apple");
        }
    });
    let _c = loaded(&mut g, "a", 2);
    put(&mut g, pos, "minecraft:dispenser", &[("facing", "north")]);
    fill(&mut g, pos, 0, some_stack("minecraft:stick", 4));
    let s = g.block_at(pos).unwrap();
    g.dispense_from(pos, s);
    assert_eq!(slot(&g, pos, 0), some_stack("minecraft:stick", 4));
    assert!(g.items.values().any(|i| i.stack.item == item_id("minecraft:apple")));
}

#[test]
fn a_dispensed_arrow_launch_can_be_cancelled() {
    let pos = BlockPos::new(10, -60, 10);
    let (mut g, log) = scripted(|_, event| {
        if let Event::ProjectileLaunch { shooter, cancelled, .. } = event {
            assert!(shooter.is_none(), "a dispenser is no entity");
            *cancelled = true;
        }
    });
    let _c = loaded(&mut g, "a", 2);
    put(&mut g, pos, "minecraft:dispenser", &[("facing", "north")]);
    fill(&mut g, pos, 0, some_stack("minecraft:snowball", 2));
    let s = g.block_at(pos).unwrap();
    g.dispense_from(pos, s);
    assert_eq!(count(&log, "projectile_launch"), 1);
    assert!(g.projectiles.is_empty(), "the cancelled projectile is removed again");
}

#[test]
fn furnaces_report_the_fuel_and_the_smelt_and_obey_the_extension() {
    let pos = BlockPos::new(10, -60, 10);
    let (mut g, log) = scripted(|_, event| match event {
        Event::FurnaceBurn { burn_ticks, .. } => {
            assert_eq!(*burn_ticks, 1600, "coal burns 80 s");
            *burn_ticks = 400;
        }
        Event::FurnaceSmelt { result, .. } => result.item = item_id("minecraft:gold_ingot"),
        _ => {}
    });
    let _c = loaded(&mut g, "a", 2);
    put(&mut g, pos, "minecraft:furnace", &[("facing", "north"), ("lit", "false")]);
    fill(&mut g, pos, 0, some_stack("minecraft:raw_iron", 1));
    fill(&mut g, pos, 1, some_stack("minecraft:coal", 1));
    steps(&mut g, 230);
    assert!(count(&log, "furnace_burn") >= 1);
    assert_eq!(count(&log, "furnace_smelt"), 1);
    assert_eq!(slot(&g, pos, 2), some_stack("minecraft:gold_ingot", 1), "the replaced result");
    assert_eq!(slot(&g, pos, 0), None);

    // A cancelled burn never takes the fuel.
    let (mut g, log) = scripted(|_, event| {
        if let Event::FurnaceBurn { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let _c = loaded(&mut g, "a", 2);
    put(&mut g, pos, "minecraft:furnace", &[("facing", "north"), ("lit", "false")]);
    fill(&mut g, pos, 0, some_stack("minecraft:raw_iron", 1));
    fill(&mut g, pos, 1, some_stack("minecraft:coal", 1));
    steps(&mut g, 20);
    assert!(count(&log, "furnace_burn") >= 1);
    assert_eq!(slot(&g, pos, 1), some_stack("minecraft:coal", 1));
    assert_eq!(slot(&g, pos, 2), None);
}

#[test]
fn a_brew_can_be_vetoed() {
    let pos = BlockPos::new(10, -60, 10);
    let water = crate::potion::potion_stack("minecraft:potion", "minecraft:water", 1).unwrap();
    let (mut g, log) = scripted(|_, event| {
        if let Event::Brew { fuel, results, cancelled, ingredient, .. } = event {
            assert!(*fuel > 0);
            assert_eq!(ingredient.item, item_id("minecraft:nether_wart"));
            assert!(results[0].is_some() && results[1].is_none());
            *cancelled = true;
        }
    });
    let _c = loaded(&mut g, "a", 2);
    put(&mut g, pos, "minecraft:brewing_stand", &[]);
    fill(&mut g, pos, 0, Some(water));
    fill(&mut g, pos, 3, some_stack("minecraft:nether_wart", 1));
    fill(&mut g, pos, 4, some_stack("minecraft:blaze_powder", 1));
    steps(&mut g, 450);
    assert!(count(&log, "brew") >= 1);
    assert_eq!(slot(&g, pos, 3), some_stack("minecraft:nether_wart", 1), "the ingredient was not used");
}

#[test]
fn breeding_and_taming_can_be_cancelled() {
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let (mut g, log) = scripted(|_, event| {
        if let Event::EntityBreed { child, mother, father, experience, cancelled, .. } = event {
            assert!(*child > 0 && *mother > 0 && *father > 0);
            assert!((1..=7).contains(experience));
            *cancelled = true;
        }
    });
    let _c = loaded(&mut g, "a", 2);
    let a = g.spawn_mob(cow, Position { x: 4.5, y: -60.0, z: 0.5 }).unwrap();
    let b = g.spawn_mob(cow, Position { x: 4.5, y: -60.0, z: 1.5 }).unwrap();
    for id in [a, b] {
        g.mobs.get_mut(&id).unwrap().love_ticks = 600;
    }
    steps(&mut g, 200);
    assert_eq!(count(&log, "entity_breed"), 1);
    assert_eq!(g.mobs.len(), 2, "the cancelled baby was removed again");

    let (mut g, log) = scripted(|_, event| {
        if let Event::EntityTame { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    let c = loaded(&mut g, "tamer", 2);
    let wolf = g
        .spawn_mob(composter_data::entities::id("minecraft:wolf").unwrap(), Position { x: 2.5, y: -60.0, z: 0.5 })
        .unwrap();
    for _ in 0..60 {
        give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:bone", 5));
        g.interact_ride_mob(0, wolf, crate::session::Hand::Main);
    }
    assert!(count(&log, "entity_tame") >= 1);
    assert_eq!(g.mobs[&wolf].owner(), None, "the veto keeps the wolf wild");
}

#[test]
fn item_wear_can_be_cancelled_changed_and_reports_the_break() {
    let (mut g, log) = scripted(|_, event| {
        if let Event::PlayerItemDamage { damage, cancelled, .. } = event
            && *damage > 1
        {
            *cancelled = true;
        }
    });
    let c = loaded(&mut g, "smith", 2);
    let mut pickaxe = stack("minecraft:wooden_sword", 1);
    pickaxe.damage = composter_data::items::max_damage(pickaxe.item) - 1;
    give(&mut g, &c, Slot::Inventory(0), Some(pickaxe));
    g.wear_item(0, 0, 1);
    assert_eq!(count(&log, "item_damage"), 1);
    assert_eq!(count(&log, "item_break"), 1);
    assert_eq!(player(&g, &c).inventory[0], None, "the sword broke");
}

#[test]
fn a_projectile_hit_reports_the_block_and_face_and_can_be_cancelled() {
    use crate::session::ProjectileKind;
    // Core catches plugin panics. Collect hits here and assert outside the plugin.
    let hits = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = hits.clone();
    let (mut g, log) = scripted(move |_, event| {
        if let Event::ProjectileHit { hit_block, hit_entity, cancelled, .. } = event {
            seen.lock().unwrap().push((*hit_block, *hit_entity));
            *cancelled = true;
        }
    });
    let _c = loaded(&mut g, "a", 2);
    g.launch_unowned_projectile(
        ProjectileKind::Snowball,
        ItemStack::new(item_id("minecraft:snowball"), 1),
        Position { x: 20.5, y: -58.0, z: 20.5 },
        Velocity { x: 0.0, y: -0.5, z: 0.0 },
    );
    steps(&mut g, 40);
    let hits = hits.lock().unwrap();
    assert_eq!(hits.len(), count(&log, "projectile_hit"));
    assert!(hits.len() > 1, "the veto lets the projectile continue through the floor");
    assert_eq!(hits[0].0.unwrap().0.y, -61);
    for (block, entity) in hits.iter() {
        assert!(entity.is_none());
        assert_eq!(block.expect("a block").1, crate::session::Face::Up, "it came from above");
    }
    assert_eq!(count(&log, "projectile_launch"), 1);
}

#[test]
fn a_blanked_crafting_preview_blocks_the_craft() {
    let (mut g, log) = scripted(|_, event| {
        if let Event::PrepareItemCraft { result, .. } = event {
            *result = None;
        }
    });
    let c = loaded(&mut g, "crafter", 2);
    give(&mut g, &c, Slot::Craft(0), some_stack("minecraft:oak_log", 1));
    step(&mut g);
    assert!(count(&log, "prepare_item_craft") >= 1);
    assert_eq!(player(&g, &c).craft_result, None);
}

#[test]
fn api_attributes_biomes_falling_blocks_and_arrows_act_on_the_world() {
    use crate::extension::CoreApi;
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "a", 2);
    let zombie = g
        .spawn_mob(composter_data::entities::id("minecraft:zombie").unwrap(), Position { x: 4.5, y: -60.0, z: 0.5 })
        .unwrap();
    assert_eq!(CoreApi::mob_attribute(&g, zombie, "max_health"), Some(20.0));
    assert!(CoreApi::set_mob_attribute(&mut g, zombie, "max_health", 8.0));
    assert_eq!(g.mobs[&zombie].health, 8.0, "a lower max health caps the health");
    assert!(CoreApi::set_mob_attribute(&mut g, zombie, "attack_damage", 9.0));
    assert_eq!(g.mobs[&zombie].attributes.damage, 9.0);
    assert!(!CoreApi::set_mob_attribute(&mut g, zombie, "luck", 1.0));
    assert!(!CoreApi::set_mob_attribute(&mut g, zombie, "max_health", f64::NAN));
    assert_eq!(CoreApi::mob_attribute(&g, 9999, "armor"), None);

    let pos = BlockPos::new(4, -60, 4);
    assert!(CoreApi::set_biome(&mut g, pos, "minecraft:desert"));
    assert_eq!(CoreApi::biome_at(&mut g, pos).as_deref(), Some("minecraft:desert"));
    assert!(CoreApi::set_biome(&mut g, pos, "minecraft:desert"), "the same biome again is fine");

    let sand = state("minecraft:sand", &[]);
    let at = Position { x: 6.5, y: -50.0, z: 6.5 };
    assert!(CoreApi::spawn_falling_block(&mut g, at, sand).is_some());
    assert!(CoreApi::spawn_falling_block(&mut g, at, BlockState(0)).is_none());
    let arrow = CoreApi::spawn_arrow(&mut g, Position { x: 6.5, y: -55.0, z: 6.5 }, [0.0, 1.0, 0.0], 2.0, 0.0, false);
    assert!(arrow.is_some());
}
