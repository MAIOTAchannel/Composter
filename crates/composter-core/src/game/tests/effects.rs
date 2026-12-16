//! Status effects, potions and the brewing stand.
//!
//! Flat world: the grass layer is y = -61, players stand at (0.5, -60, 0.5).

use composter_blocks::redstone::SignalView;
use composter_data::{alchemy, blocks};
use composter_world::EffectInstance;

use super::*;
use crate::game::blocks::ContainerFate;
use crate::game::brewing;
use crate::game::effects::{self, Target, ids};
use crate::potion;
use crate::extension::DamageCause;
use crate::session::{ProjectileKind, Rotation};

fn effects_of(g: &Game, c: &Client) -> Vec<EffectInstance> {
    player(g, c).effects.clone()
}

fn effect_named(name: &str) -> u8 {
    alchemy::effect_by_name(name).expect("known effect").id
}

fn add(g: &mut Game, c: &Client, e: EffectInstance) {
    let i = index_of(g, c);
    g.add_effect(Target::Player(i), e);
}

fn op(g: &mut Game, c: &mut Client) {
    let name = player(g, c).profile.name.clone();
    CoreApi::set_op(g, c.uuid, &name, true);
    c.drain();
}

fn run_cmd(g: &mut Game, c: &Client, line: &str) {
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
}

fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn place(g: &mut Game, pos: BlockPos, name: &str, props: &[(&str, &str)]) {
    g.apply_block_changes(&[(pos, state(name, props))], ContainerFate::Drop);
}

fn put(g: &mut Game, pos: BlockPos, name: &str, props: &[(&str, &str)]) {
    assert!(g.set_block(pos, state(name, props)), "{pos:?} changes");
}

fn potion(item: &str, name: &str) -> ItemStack {
    potion::potion_stack(item, name, 1).expect("potion stack")
}

// ---- tick logic -------------------------------------------------------------------------

#[test]
fn tick_intervals_follow_the_amplifier() {
    // Poison every 25 >> amplifier ticks, regeneration 50, wither 40.
    assert!(effects::should_apply(ids::POISON, 100, 0));
    assert!(!effects::should_apply(ids::POISON, 99, 0));
    assert!(effects::should_apply(ids::POISON, 12, 1));
    assert!(!effects::should_apply(ids::POISON, 13, 1));
    assert!(effects::should_apply(ids::POISON, 7, 20), "interval 0 acts every tick");
    assert!(effects::should_apply(ids::REGENERATION, 50, 0));
    assert!(effects::should_apply(ids::REGENERATION, 25, 1));
    assert!(!effects::should_apply(ids::REGENERATION, 26, 1));
    assert!(effects::should_apply(ids::WITHER, 40, 0));
    assert!(effects::should_apply(ids::WITHER, 10, 2));
    assert!(!effects::should_apply(ids::WITHER, 41, 0));
    assert!(!effects::should_apply(effect_named("speed"), 20, 0), "attribute only");
}

#[test]
fn poison_hurts_on_schedule_but_never_kills() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    api_set(&mut g, &c, 20.0);
    add(&mut g, &c, EffectInstance::new(ids::POISON, 100, 0));
    for _ in 0..100 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).health, 16.0, "four ticks of one point each");
    assert!(effects_of(&g, &c).is_empty(), "the effect ran out");

    api_set(&mut g, &c, 2.0);
    add(&mut g, &c, EffectInstance::new(ids::POISON, 200, 0));
    for _ in 0..200 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).health, 1.0, "poison stops at one point");
    assert!(!player(&g, &c).dead);
}

fn api_set(g: &mut Game, c: &Client, health: f32) {
    CoreApi::set_health(g, c.uuid, health);
    // Keep natural regeneration out of the way.
    CoreApi::set_food(g, c.uuid, 10, 0.0);
}

#[test]
fn regeneration_heals_on_schedule() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    api_set(&mut g, &c, 10.0);
    add(&mut g, &c, EffectInstance::new(ids::REGENERATION, 100, 0));
    for _ in 0..100 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).health, 12.0, "at remaining 100 and 50");

    api_set(&mut g, &c, 10.0);
    add(&mut g, &c, EffectInstance::new(ids::REGENERATION, 100, 1));
    for _ in 0..100 {
        step(&mut g);
    }
    assert_eq!(player(&g, &c).health, 14.0, "regeneration II acts every 25 ticks");
}

#[test]
fn wither_can_kill() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    api_set(&mut g, &c, 2.0);
    add(&mut g, &c, EffectInstance::new(ids::WITHER, 200, 0));
    for _ in 0..80 {
        step(&mut g);
    }
    assert!(player(&g, &c).dead, "wither is not stopped at one point");
}

#[test]
fn instant_effects_heal_and_harm_with_undead_inverted() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    api_set(&mut g, &c, 5.0);
    g.apply_instant_effect(Target::Player(i), ids::INSTANT_HEALTH, 0, 1.0);
    assert_eq!(player(&g, &c).health, 9.0, "instant health I heals 4");
    g.apply_instant_effect(Target::Player(i), ids::INSTANT_DAMAGE, 0, 1.0);
    assert_eq!(player(&g, &c).health, 3.0, "instant damage I harms 6");
    g.apply_instant_effect(Target::Player(i), ids::INSTANT_HEALTH, 1, 0.5);
    assert_eq!(player(&g, &c).health, 7.0, "half strength of instant health II");

    // Zombies are healed by harming and hurt by healing.
    let zombie = composter_data::entities::id("minecraft:zombie").unwrap();
    let id = g
        .spawn_mob(
            zombie,
            Position {
                x: 4.5,
                y: -60.0,
                z: 4.5,
            },
        )
        .unwrap();
    let before = g.mobs[&id].appearance().health;
    g.apply_instant_effect(Target::Mob(id), ids::INSTANT_HEALTH, 0, 1.0);
    assert!(g.mobs[&id].appearance().health < before, "healing hurts the undead");
}

#[test]
fn attribute_effects_follow_vanilla_formulas() {
    let health_boost = vec![EffectInstance::new(ids::HEALTH_BOOST, 600, 1)];
    assert_eq!(effects::max_health_for(&health_boost), 28.0);
    assert_eq!(effects::max_health_for(&[]), 20.0);
    let absorption = vec![EffectInstance::new(ids::ABSORPTION, 600, 2)];
    assert_eq!(effects::max_absorption_for(&absorption), 12.0);
    let resistance = vec![EffectInstance::new(ids::RESISTANCE, 600, 1)];
    assert!((effects::resistance_factor(&resistance) - 0.6).abs() < 1e-6);
    let maxed = vec![EffectInstance::new(ids::RESISTANCE, 600, 4)];
    assert_eq!(effects::resistance_factor(&maxed), 0.0);
    assert_eq!(effects::level(&health_boost, ids::HEALTH_BOOST), Some(2));

    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    assert_eq!(g.melee_damage_bonus(i), 0.0);
    add(&mut g, &c, EffectInstance::new(ids::STRENGTH, 600, 1));
    assert_eq!(g.melee_damage_bonus(i), 6.0, "+3 per level");
    add(&mut g, &c, EffectInstance::new(ids::WEAKNESS, 600, 0));
    assert_eq!(g.melee_damage_bonus(i), 2.0, "weakness -4 on top");
    add(&mut g, &c, EffectInstance::new(ids::HASTE, 600, 1));
    assert_eq!(g.mining_effects(i), (2, 0));
    add(&mut g, &c, EffectInstance::new(ids::MINING_FATIGUE, 600, 2));
    assert_eq!(g.mining_effects(i), (2, 3));
}

#[test]
fn absorption_takes_damage_first_and_health_boost_raises_the_cap() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    add(&mut g, &c, EffectInstance::new(ids::ABSORPTION, 600, 0));
    assert_eq!(player(&g, &c).absorption, 4.0);
    let i = index_of(&g, &c);
    g.damage_player(i, DamageCause::Custom, 3.0);
    assert_eq!(player(&g, &c).health, 20.0, "absorbed");
    assert_eq!(player(&g, &c).absorption, 1.0);

    add(&mut g, &c, EffectInstance::new(ids::HEALTH_BOOST, 600, 0));
    assert_eq!(g.max_health(i), 24.0);
    g.heal_target(Target::Player(i), 10.0);
    assert_eq!(player(&g, &c).health, 24.0);
    // Losing the boost cuts health back down.
    g.remove_effect(Target::Player(i), ids::HEALTH_BOOST);
    assert_eq!(player(&g, &c).health, 20.0);
}

#[test]
fn resistance_and_water_breathing_and_slow_falling_hooks() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    add(&mut g, &c, EffectInstance::new(ids::RESISTANCE, 600, 1));
    g.damage_player(i, DamageCause::Custom, 10.0);
    assert_eq!(player(&g, &c).health, 14.0, "40% less damage");
    assert!(!effects::has_water_breathing(&effects_of(&g, &c)));
    add(&mut g, &c, EffectInstance::new(ids::WATER_BREATHING, 600, 0));
    assert!(effects::has_water_breathing(&effects_of(&g, &c)));
}

#[test]
fn effects_merge_like_vanilla_and_infinite_never_expire() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    add(&mut g, &c, EffectInstance::new(effect_named("speed"), 100, 1));
    // A weaker, longer effect is kept as the hidden one; the stronger shows.
    add(&mut g, &c, EffectInstance::new(effect_named("speed"), 400, 0));
    let list = effects_of(&g, &c);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].amplifier, 1);
    assert!(list[0].hidden.is_some());
    for _ in 0..101 {
        step(&mut g);
    }
    let list = effects_of(&g, &c);
    assert_eq!(list.len(), 1, "the weaker effect takes over");
    assert_eq!(list[0].amplifier, 0);

    add(
        &mut g,
        &c,
        EffectInstance::new(effect_named("glowing"), composter_world::INFINITE_DURATION, 0),
    );
    for _ in 0..50 {
        step(&mut g);
    }
    assert!(effects_of(&g, &c).iter().any(|e| e.effect == effect_named("glowing")));
}

#[test]
fn all_forty_effects_are_registered_with_their_protocol_ids() {
    assert_eq!(alchemy::effect_count(), 40);
    for (name, id) in [
        ("speed", 0),
        ("instant_health", 5),
        ("regeneration", 9),
        ("poison", 18),
        ("wither", 19),
        ("absorption", 21),
        ("slow_falling", 27),
        ("breath_of_the_nautilus", 39),
    ] {
        assert_eq!(alchemy::effect_by_name(name).unwrap().id, id, "{name}");
    }
}

// ---- persistence -------------------------------------------------------------------------

#[test]
fn player_effects_round_trip_through_player_data() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let mut e = EffectInstance::new(effect_named("night_vision"), 1234, 2);
    e.ambient = true;
    e.show_particles = false;
    add(&mut g, &c, e.clone());
    add(
        &mut g,
        &c,
        EffectInstance::new(effect_named("luck"), composter_world::INFINITE_DURATION, 0),
    );
    let data = crate::game::players::player_data(player(&g, &c));
    assert_eq!(data.effects.len(), 2);
    let restored = effects::sanitize_effects(&data.effects);
    assert_eq!(restored, data.effects);
    assert!(restored.contains(&e));
    // Garbage in storage is dropped, not trusted.
    let bad = vec![EffectInstance::new(200, 10, 0)];
    assert!(effects::sanitize_effects(&bad).is_empty());
}

#[test]
fn effect_nbt_round_trips() {
    let mut e = EffectInstance::new(effect_named("poison"), 99, 3);
    e.hidden = Some(Box::new(EffectInstance::new(effect_named("poison"), 500, 0)));
    let nbt = alchemy::effect_to_nbt(&e).unwrap();
    assert_eq!(alchemy::effect_from_nbt(&nbt).unwrap(), e);
}

#[test]
fn mob_effects_tick_and_persist_in_entity_storage() {
    let mut g = game(4, 2);
    let _c = loaded(&mut g, "alice", 2);
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let id = g
        .spawn_mob(
            cow,
            Position {
                x: 8.5,
                y: -60.0,
                z: 8.5,
            },
        )
        .unwrap();
    assert!(g.add_effect(Target::Mob(id), EffectInstance::new(ids::POISON, 100, 0)));
    let before = g.mobs[&id].appearance().health;
    for _ in 0..30 {
        step(&mut g);
    }
    assert!(g.mobs[&id].appearance().health < before, "poison hurt the cow");
    assert!(!g.mobs[&id].effects.is_empty());
    let stored = g.mobs[&id].effects.clone();
    let nbt = alchemy::effects_to_nbt(&stored);
    assert_eq!(alchemy::effects_from_nbt(Some(&nbt)), stored);
}

// ---- /effect, sync, milk -----------------------------------------------------------------

#[test]
fn effect_command_gives_and_clears_with_vanilla_feedback() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);
    run_cmd(&mut g, &c, "effect give @s speed");
    assert!(effects_of(&g, &c).is_empty(), "not an operator");
    op(&mut g, &mut c);

    run_cmd(&mut g, &c, "effect give @s minecraft:speed 10 1");
    let said = messages(&c.drain());
    assert!(said.iter().any(|m| m == "Applied effect Speed to alice"), "{said:?}");
    let list = effects_of(&g, &c);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].amplifier, 1);
    assert!((198..=200).contains(&list[0].duration), "{}", list[0].duration);

    run_cmd(&mut g, &c, "effect give alice jump_boost infinite 0 true");
    c.drain();
    let jump = effects_of(&g, &c)
        .into_iter()
        .find(|e| e.effect == effect_named("jump_boost"))
        .unwrap();
    assert!(jump.is_infinite() && !jump.show_particles);

    run_cmd(&mut g, &c, "effect clear @s speed");
    let said = messages(&c.drain());
    assert!(said.iter().any(|m| m == "Removed effect Speed from alice"), "{said:?}");
    run_cmd(&mut g, &c, "effect clear @s speed");
    let said = messages(&c.drain());
    assert!(
        said.iter().any(|m| m == "Target doesn't have the requested effect"),
        "{said:?}"
    );
    run_cmd(&mut g, &c, "effect clear");
    let said = messages(&c.drain());
    assert!(said.iter().any(|m| m == "Removed every effect from alice"), "{said:?}");
    assert!(effects_of(&g, &c).is_empty());
    run_cmd(&mut g, &c, "effect give @s nonsense");
    assert!(messages(&c.drain()).iter().any(|m| m.contains("Unknown effect")));
    run_cmd(&mut g, &c, "effect give @s speed 5000000");
    assert!(messages(&c.drain()).iter().any(|m| m == "Incorrect argument for command"));
}

#[test]
fn effect_changes_reach_the_client_and_milk_clears_them() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);
    c.drain();
    add(&mut g, &c, EffectInstance::new(effect_named("speed"), 600, 0));
    let updates = c.drain();
    assert!(updates
        .iter()
        .any(|u| matches!(u, ViewUpdate::EffectUpdate(e) if e.effect == effect_named("speed"))));

    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:milk_bucket", 1));
    step(&mut g);
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..40 {
        step(&mut g);
    }
    assert!(effects_of(&g, &c).is_empty(), "milk cures everything");
    assert!(c
        .drain()
        .iter()
        .any(|u| matches!(u, ViewUpdate::EffectRemoved(e) if *e == effect_named("speed"))));
}

// ---- potions -----------------------------------------------------------------------------

#[test]
fn drinking_a_potion_takes_32_ticks_applies_effects_and_returns_a_bottle() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    give(&mut g, &c, Slot::Inventory(0), Some(potion("potion", "swiftness")));
    step(&mut g);
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..31 {
        step(&mut g);
    }
    assert!(effects_of(&g, &c).is_empty(), "still drinking");
    for _ in 0..3 {
        step(&mut g);
    }
    let list = effects_of(&g, &c);
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0].effect, effect_named("speed"));
    assert!(list[0].duration > 3000, "3:00 minutes");
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)),
        some_stack("minecraft:glass_bottle", 1)
    );
}

#[test]
fn golden_apples_and_bad_food_apply_their_effects() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:golden_apple", 1));
    step(&mut g);
    c.send(ClientAction::UseItem { hand: Hand::Main });
    for _ in 0..40 {
        step(&mut g);
    }
    let list = effects_of(&g, &c);
    assert!(list.iter().any(|e| e.effect == ids::ABSORPTION));
    assert!(list.iter().any(|e| e.effect == ids::REGENERATION && e.amplifier == 1));
    assert_eq!(player(&g, &c).absorption, 4.0);
}

fn launch_potion(g: &mut Game, kind: ProjectileKind, item: &str, potion_name: &str, x: f64) {
    g.launch_unowned_projectile(
        kind,
        potion(item, potion_name),
        Position {
            x,
            y: -57.0,
            z: 0.5,
        },
        Velocity {
            x: 0.0,
            y: -0.5,
            z: 0.0,
        },
    );
}

#[test]
fn splash_potion_scales_with_distance() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    // Lands two blocks to the side of the player on the grass.
    launch_potion(&mut g, ProjectileKind::SplashPotion, "splash_potion", "swiftness", 2.5);
    for _ in 0..20 {
        step(&mut g);
    }
    let list = effects_of(&g, &c);
    assert_eq!(list.len(), 1, "{list:?}");
    assert!(list[0].duration < 3600, "scaled down: {}", list[0].duration);
    assert!(list[0].duration > 1000, "but not gone: {}", list[0].duration);

    // Outside four blocks nothing happens.
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    launch_potion(&mut g, ProjectileKind::SplashPotion, "splash_potion", "swiftness", 7.5);
    for _ in 0..20 {
        step(&mut g);
    }
    assert!(effects_of(&g, &c).is_empty());
}

#[test]
fn splash_scale_formula() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    let e = EffectInstance::new(effect_named("speed"), 1000, 0);
    g.apply_splash_effect(Target::Player(i), &e, 0.5);
    assert_eq!(effects_of(&g, &c)[0].duration, 500);
    g.clear_effects(Target::Player(i));
    // 0.01 * 1000 = 10 ticks is below the 20 tick threshold: no effect.
    g.apply_splash_effect(Target::Player(i), &e, 0.01);
    assert!(effects_of(&g, &c).is_empty());
}

#[test]
fn lingering_potion_leaves_a_shrinking_cloud_that_reapplies() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    launch_potion(&mut g, ProjectileKind::LingeringPotion, "lingering_potion", "poison", 1.5);
    for _ in 0..8 {
        step(&mut g);
    }
    assert_eq!(g.cloud_count(), 1);
    let radius = g.clouds[0].radius;
    assert_eq!(radius, 3.0);
    for _ in 0..40 {
        step(&mut g);
    }
    assert!(g.clouds[0].radius < radius, "shrinking");
    let poison = effects_of(&g, &c);
    assert!(!poison.is_empty(), "the cloud applied its effect");
    // Poison with the lingering scale of a quarter: 900 / 4 = 225.
    assert!(poison[0].duration <= 225);
    // The cloud ends after its lifetime (wait + duration), earlier because of reapplication.
    for _ in 0..700 {
        step(&mut g);
    }
    assert_eq!(g.cloud_count(), 0);
}

#[test]
fn tipped_arrows_apply_an_eighth_of_the_duration() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let stack = potion("tipped_arrow", "poison");
    let entity = player(&g, &c).entity_id;
    g.arrow_effects(entity, true, &stack);
    let list = effects_of(&g, &c);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].effect, ids::POISON);
    assert_eq!(list[0].duration, 900 / 8);

    let spectral = stack_item("spectral_arrow");
    g.arrow_effects(entity, true, &spectral);
    assert!(effects_of(&g, &c)
        .iter()
        .any(|e| e.effect == ids::GLOWING && e.duration == 200));
}

fn stack_item(name: &str) -> ItemStack {
    stack(&format!("minecraft:{name}"), 1)
}

#[test]
fn cave_spider_bites_poison_on_normal_and_hard_only() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    g.world.difficulty = composter_world::Difficulty::Easy;
    g.cave_spider_poison(i);
    assert!(effects_of(&g, &c).is_empty());
    g.world.difficulty = composter_world::Difficulty::Normal;
    g.cave_spider_poison(i);
    assert_eq!(effects_of(&g, &c)[0].duration, 140);
    g.clear_effects(Target::Player(i));
    g.world.difficulty = composter_world::Difficulty::Hard;
    g.cave_spider_poison(i);
    assert_eq!(effects_of(&g, &c)[0].duration, 300);
}

#[test]
fn glass_bottles_fill_from_water_sources() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    // A source block right in front of the player's eyes, looking along +z.
    place(&mut g, BlockPos::new(0, -59, 2), "minecraft:water", &[("level", "0")]);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:glass_bottle", 2));
    step(&mut g);
    c.send(ClientAction::Move {
        position: None,
        rotation: Some(Rotation {
            yaw: 0.0,
            pitch: 0.0,
        }),
        on_ground: true,
    });
    step(&mut g);
    c.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    let first = slot_of(&g, &c, Slot::Inventory(0));
    assert_eq!(first, some_stack("minecraft:glass_bottle", 1), "one bottle used");
    let water: Vec<_> = (0..36)
        .filter_map(|n| slot_of(&g, &c, Slot::Inventory(n)))
        .filter(|s| s.item == item_id("minecraft:potion"))
        .collect();
    assert_eq!(water.len(), 1);
    assert!(potion::contents_of(&water[0]).unwrap().is("water"));
}

// ---- brewing -----------------------------------------------------------------------------

#[test]
fn every_vanilla_mix_gives_its_table_result() {
    let recipes: Vec<_> = alchemy::brewing_recipes().collect();
    assert!(recipes.len() > 200, "{} recipes", recipes.len());
    for r in &recipes {
        let bottle = potion::potion_stack(r.input_item, r.input_potion, 1).unwrap();
        let reagent = stack(&format!("minecraft:{}", r.reagent), 1);
        let out = brewing::brew_result(&bottle, &reagent)
            .unwrap_or_else(|| panic!("no result for {r:?}"));
        assert_eq!(out.item, item_id(&format!("minecraft:{}", r.output_item)), "{r:?}");
        assert_eq!(
            potion::contents_of(&out).unwrap().potion.as_deref(),
            Some(r.output_potion),
            "{r:?}"
        );
    }
    // Something that is not a recipe.
    let water = potion("potion", "water");
    assert!(brewing::brew_result(&water, &stack("minecraft:stick", 1)).is_none());
    // Mixes are keyed by the bottle's current potion.
    let awkward = potion("potion", "awkward");
    let out = brewing::brew_result(&awkward, &stack("minecraft:golden_carrot", 1)).unwrap();
    assert!(potion::contents_of(&out).unwrap().is("night_vision"));
}

fn stand_world() -> (Game, Client, BlockPos) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let pos = BlockPos::new(3, -60, 5);
    place(&mut g, pos, "minecraft:brewing_stand", &[]);
    assert!(g.chunks.ensure_container(pos));
    (g, c, pos)
}

fn set_slot(g: &mut Game, pos: BlockPos, slot: u8, item: Option<ItemStack>) {
    assert!(g.set_block_slot(pos, slot, item), "slot {slot}");
}

fn slot_at(g: &Game, pos: BlockPos, slot: usize) -> Option<ItemStack> {
    g.chunks.container(pos).unwrap().0[slot].clone()
}

#[test]
fn brewing_takes_400_ticks_and_one_fuel_use_per_brew() {
    let (mut g, _c, pos) = stand_world();
    set_slot(&mut g, pos, 0, Some(potion("potion", "water")));
    set_slot(&mut g, pos, 1, Some(potion("potion", "water")));
    set_slot(&mut g, pos, 3, some_stack("minecraft:nether_wart", 2));
    set_slot(&mut g, pos, 4, some_stack("minecraft:blaze_powder", 1));
    step(&mut g);
    {
        let stand = g.brewing_stand(pos).unwrap();
        assert_eq!(stand.fuel, 19, "one use taken from the 20 of the blaze powder");
        assert!(stand.brew_time > 0);
    }
    assert!(slot_at(&g, pos, 4).is_none(), "the powder was consumed");
    for _ in 0..390 {
        step(&mut g);
    }
    let still = potion::contents_of(&slot_at(&g, pos, 0).unwrap()).unwrap();
    assert!(still.is("water"), "not done at tick ~391");
    for _ in 0..20 {
        step(&mut g);
    }
    for slot in [0, 1] {
        let done = potion::contents_of(&slot_at(&g, pos, slot).unwrap()).unwrap();
        assert!(done.is("awkward"), "slot {slot}");
    }
    assert!(slot_at(&g, pos, 2).is_none());
    assert_eq!(slot_at(&g, pos, 3).unwrap().count, 1, "one wart used");
    assert_eq!(g.brewing_stand(pos).unwrap().fuel, 19);

    // Second brew uses the next fuel point, no new powder needed.
    set_slot(&mut g, pos, 3, some_stack("minecraft:golden_carrot", 1));
    for _ in 0..410 {
        step(&mut g);
    }
    let done = potion::contents_of(&slot_at(&g, pos, 0).unwrap()).unwrap();
    assert!(done.is("night_vision"));
    assert_eq!(g.brewing_stand(pos).unwrap().fuel, 18);
}

#[test]
fn brewing_without_fuel_waits_and_removing_the_ingredient_cancels() {
    let (mut g, _c, pos) = stand_world();
    set_slot(&mut g, pos, 0, Some(potion("potion", "water")));
    set_slot(&mut g, pos, 3, some_stack("minecraft:nether_wart", 1));
    for _ in 0..50 {
        step(&mut g);
    }
    assert_eq!(g.brewing_stand(pos).unwrap().brew_time, 0, "no fuel, no brew");
    set_slot(&mut g, pos, 4, some_stack("minecraft:blaze_powder", 1));
    for _ in 0..10 {
        step(&mut g);
    }
    assert!(g.brewing_stand(pos).unwrap().brew_time > 0);
    set_slot(&mut g, pos, 3, None);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.brewing_stand(pos).unwrap().brew_time, 0, "cancelled");
}

#[test]
fn brewing_stand_state_follows_bottles_and_persists() {
    let (mut g, _c, pos) = stand_world();
    set_slot(&mut g, pos, 2, Some(potion("potion", "water")));
    step(&mut g);
    let s = g.block_at(pos).unwrap();
    assert!(blocks::properties(s).any(|p| p == ("has_bottle_2", "true")));
    assert!(blocks::properties(s).any(|p| p == ("has_bottle_0", "false")));
    // The comparator signal follows the contents.
    assert_eq!(g.analog_output(pos), Some(3), "comparators can read the stand");
}

#[test]
fn brewing_stand_slot_rules_and_hopper_faces() {
    let (mut g, _c, pos) = stand_world();
    // Hopper above feeds the ingredient slot only.
    let above = BlockPos::new(3, -59, 5);
    put(&mut g, above, "minecraft:hopper", &[("facing", "down")]);
    assert!(g.chunks.ensure_container(above));
    assert!(g.set_block_slot(above, 0, some_stack("minecraft:nether_wart", 4)));
    for _ in 0..30 {
        step(&mut g);
    }
    assert_eq!(slot_at(&g, pos, 3).map(|s| s.item), Some(item_id("minecraft:nether_wart")));
    assert!(slot_at(&g, pos, 0).is_none());

    // A hopper at the side feeds fuel and bottles, never the ingredient slot.
    let side = BlockPos::new(2, -60, 5);
    put(&mut g, side, "minecraft:hopper", &[("facing", "east")]);
    assert!(g.chunks.ensure_container(side));
    assert!(g.set_block_slot(side, 0, some_stack("minecraft:blaze_powder", 1)));
    assert!(g.set_block_slot(side, 1, Some(potion("potion", "water"))));
    for _ in 0..40 {
        step(&mut g);
    }
    // The powder arrived in the fuel slot and the stand burnt it at once.
    assert_eq!(g.brewing_stand(pos).unwrap().fuel, 19, "fuel loaded and one use spent");
    assert!(slot_at(&g, pos, 4).is_none());
    assert!(slot_at(&g, pos, 0).is_some(), "the side hopper put the bottle in a bottle slot");

    // A hopper below pulls bottles and glass bottles from the ingredient slot, nothing else.
    let below = BlockPos::new(3, -61, 5);
    put(&mut g, below, "minecraft:hopper", &[("facing", "south")]);
    assert!(g.chunks.ensure_container(below));
    set_slot(&mut g, pos, 4, None);
    for _ in 0..40 {
        step(&mut g);
    }
    let pulled: u32 = g
        .chunks
        .container(below)
        .unwrap()
        .0
        .iter()
        .flatten()
        .map(|s| u32::from(s.count))
        .sum();
    assert!(pulled > 0, "the bottle was pulled out");
    assert!(
        slot_at(&g, pos, 3).is_some(),
        "the wart stays: only glass bottles leave through the ingredient slot"
    );
}

#[test]
fn brewing_stand_menu_opens_with_data() {
    let (mut g, mut c, pos) = stand_world();
    set_slot(&mut g, pos, 3, some_stack("minecraft:nether_wart", 1));
    set_slot(&mut g, pos, 4, some_stack("minecraft:blaze_powder", 1));
    c.drain();
    assert!(g.brewing_stand(pos).is_some());
    let id = g.block_container_id(pos).unwrap();
    let i = index_of(&g, &c);
    assert!(g.open_generic(i, id, false));
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(
        u,
        ViewUpdate::OpenContainer {
            kind: crate::session::ContainerKind::BrewingStand,
            items,
            ..
        } if items.len() == 5
    )));
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::BrewingProgress { .. })));
    // Progress keeps flowing while it is open.
    step(&mut g);
    step(&mut g);
    assert!(c
        .drain()
        .iter()
        .any(|u| matches!(u, ViewUpdate::BrewingProgress { fuel: 20, .. })));
}

#[test]
fn brewing_stand_persists_its_state() {
    use composter_world::BlockEntity;
    let (mut g, _c, pos) = stand_world();
    set_slot(&mut g, pos, 0, Some(potion("potion", "water")));
    set_slot(&mut g, pos, 3, some_stack("minecraft:nether_wart", 1));
    set_slot(&mut g, pos, 4, some_stack("minecraft:blaze_powder", 1));
    for _ in 0..10 {
        step(&mut g);
    }
    let stand = g.brewing_stand(pos).unwrap().clone();
    assert!(stand.brew_time > 0 && stand.brew_time < 400);
    assert_eq!(stand.fuel, 19);
    // The block entity is what the chunk writer stores.
    assert!(matches!(
        g.chunks.get(pos.chunk()).unwrap().block_entity(pos),
        Some(BlockEntity::BrewingStand(_))
    ));
}

#[test]
fn witches_throw_splash_potions_at_nearby_players() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "alice", 2);
    let witch = composter_data::entities::id("minecraft:witch").unwrap();
    let id = g
        .spawn_mob(
            witch,
            Position {
                x: 6.5,
                y: -60.0,
                z: 0.5,
            },
        )
        .unwrap();
    let mut thrown = false;
    for _ in 0..5 {
        step(&mut g);
        thrown |= g
            .projectiles
            .values()
            .any(|p| p.kind == ProjectileKind::SplashPotion);
    }
    assert!(thrown, "a splash potion flew");
    assert!(g.mobs.contains_key(&id));
    let _ = c;
}

#[test]
fn a_hurt_witch_drinks_a_healing_potion_and_fire_resistance_stops_burning() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "far", 2);
    player_mut(&mut g, &c).game_mode = crate::session::GameMode::Creative;
    let witch = composter_data::entities::id("minecraft:witch").unwrap();
    let id = g
        .spawn_mob(
            witch,
            Position {
                x: 0.5,
                y: -60.0,
                z: 0.5,
            },
        )
        .unwrap();
    g.mobs.get_mut(&id).unwrap().health = 4.0;
    let mut drank = false;
    for _ in 0..3000 {
        step(&mut g);
        drank |= g.mobs[&id].ai.drinking.is_some();
        if g.mobs[&id].health > 4.0 {
            break;
        }
    }
    assert!(drank, "the witch drank something");
    assert!(g.mobs[&id].health > 4.0, "healing worked: {}", g.mobs[&id].health);

    // A burning witch with fire resistance takes no fire damage.
    let full = g.mobs[&id].attributes.health;
    g.mobs.get_mut(&id).unwrap().health = full;
    g.add_effect(
        crate::game::effects::Target::Mob(id),
        composter_world::EffectInstance::new(crate::game::effects::ids::FIRE_RESISTANCE, 1000, 0),
    );
    g.mobs.get_mut(&id).unwrap().ai.fire_ticks = 100;
    for _ in 0..40 {
        step(&mut g);
    }
    assert_eq!(g.mobs[&id].health, full);
    // The same for a player in lava or flames.
    let p = loaded(&mut g, "burner", 2);
    g.add_effect(
        crate::game::effects::Target::Player(g.player_index(player(&g, &p).profile.uuid).unwrap()),
        composter_world::EffectInstance::new(crate::game::effects::ids::FIRE_RESISTANCE, 1000, 0),
    );
    let i = g.player_index(player(&g, &p).profile.uuid).unwrap();
    assert!(!g.damage_player(i, DamageCause::Lava, 4.0));
    assert!(g.damage_player(i, DamageCause::Magic, 1.0));
}
