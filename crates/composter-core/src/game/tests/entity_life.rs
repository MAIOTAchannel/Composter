//! Occurrences about the life of entities: spawns, removals, drops, merges, splits, transformations,
//! sheep, potions, experience bottles and fireworks. Flat world: y = -60 is the first air layer.

use std::sync::{Arc, Mutex};

use composter_nbt::Tag;

use super::*;
use crate::extension::{CoreApi, Event, Extension};
use crate::session::{Hand, ProjectileKind};

type Seen = Arc<Mutex<Vec<(String, Vec<String>, Vec<f64>)>>>;
type Decide = Box<dyn FnMut(&str, &mut Vec<String>, &mut Vec<f64>) -> bool + Send>;

/// Records every occurrence and lets `decide` change the numbers or cancel (by returning true).
struct Script {
    seen: Seen,
    decide: Decide,
}

impl Extension for Script {
    fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
        if let Event::Occurrence { kind, strs, nums, cancelled, .. } = event {
            self.seen.lock().unwrap().push(((*kind).to_owned(), strs.clone(), nums.clone()));
            if (self.decide)(kind, strs, nums) {
                *cancelled = true;
            }
        }
    }
}

fn script(g: &mut Game, decide: impl FnMut(&str, &mut Vec<String>, &mut Vec<f64>) -> bool + Send + 'static) -> Seen {
    let seen: Seen = Arc::default();
    g.set_extension(Some(Box::new(Script { seen: seen.clone(), decide: Box::new(decide) })));
    g.start_extension();
    seen
}

fn cancelling(g: &mut Game, kind: &'static str) -> Seen {
    script(g, move |k, _, _| k == kind)
}

fn watching(g: &mut Game) -> Seen {
    script(g, |_, _, _| false)
}

fn count(seen: &Seen, kind: &str) -> usize {
    seen.lock().unwrap().iter().filter(|e| e.0 == kind).count()
}

fn first(seen: &Seen, kind: &str) -> (Vec<String>, Vec<f64>) {
    let seen = seen.lock().unwrap();
    let e = seen.iter().find(|e| e.0 == kind).unwrap_or_else(|| panic!("no {kind} occurrence"));
    (e.1.clone(), e.2.clone())
}

fn removal_causes(seen: &Seen) -> Vec<String> {
    seen.lock().unwrap().iter().filter(|e| e.0 == "entity_remove").map(|e| e.1[0].clone()).collect()
}

fn setup() -> (Game, Client, usize) {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "actor", 2);
    let i = index_of(&g, &c);
    g.players[i].position = Position { x: 20.5, y: -60.0, z: 20.5 };
    (g, c, i)
}

fn mob(g: &mut Game, name: &str, at: Position) -> i32 {
    let kind = composter_data::entities::id(name).unwrap();
    let id = g.spawn_mob(kind, at).expect("spawned");
    g.mobs.get_mut(&id).unwrap().baby_ticks = 0;
    id
}

fn drop_item_at(g: &mut Game, at: Position, name: &str) -> i32 {
    g.spawn_item_raw(at, stack(name, 1), Velocity::default(), 0).expect("item")
}

// ---- items ------------------------------------------------------------------------------

#[test]
fn a_cancelled_item_merge_keeps_both_items_and_a_merge_announces_the_removal() {
    let (mut g, _c, _i) = setup();
    let at = Position { x: 25.5, y: -60.0, z: 25.5 };
    drop_item_at(&mut g, at, "minecraft:cobblestone");
    drop_item_at(&mut g, Position { x: 25.6, ..at }, "minecraft:cobblestone");
    let seen = cancelling(&mut g, "item_merge");
    for _ in 0..50 {
        step(&mut g);
    }
    assert!(count(&seen, "item_merge") >= 1);
    assert_eq!(g.items.values().filter(|i| i.stack.count == 1).count(), 2, "nothing merged");
    assert!(removal_causes(&seen).is_empty());

    let seen = watching(&mut g);
    for _ in 0..50 {
        step(&mut g);
    }
    assert_eq!(g.items.len(), 1);
    assert_eq!(g.items.values().next().unwrap().stack.count, 2);
    assert_eq!(removal_causes(&seen), vec!["MERGE".to_owned()]);
}

#[test]
fn a_picked_up_item_announces_its_removal_with_the_pickup_cause() {
    let (mut g, _c, i) = setup();
    let at = g.players[i].position;
    drop_item_at(&mut g, at, "minecraft:cobblestone");
    let seen = watching(&mut g);
    step(&mut g);
    assert!(g.items.is_empty());
    assert_eq!(removal_causes(&seen), vec!["PICKUP".to_owned()]);
}

#[test]
fn an_expiring_item_announces_the_despawn_cause_after_the_item_despawn_event() {
    let (mut g, _c, _i) = setup();
    let id = drop_item_at(&mut g, Position { x: 30.5, y: -60.0, z: 30.5 }, "minecraft:cobblestone");
    g.items.get_mut(&id).unwrap().age = 5999;
    let seen = watching(&mut g);
    step(&mut g);
    step(&mut g);
    assert!(!g.items.contains_key(&id));
    assert_eq!(removal_causes(&seen), vec!["DESPAWN".to_owned()]);
}

#[test]
fn a_chicken_egg_is_an_entity_drop_that_a_plugin_can_cancel() {
    let (mut g, _c, _i) = setup();
    let chicken = mob(&mut g, "minecraft:chicken", Position { x: 24.5, y: -60.0, z: 24.5 });
    let set_timer = |g: &mut Game| {
        g.mobs.get_mut(&chicken).unwrap().common.extra.insert("EggLayTime", Tag::Int(2));
    };
    set_timer(&mut g);
    let seen = cancelling(&mut g, "entity_drop_item");
    step(&mut g);
    step(&mut g);
    assert_eq!(count(&seen, "entity_drop_item"), 1);
    let (_, nums) = first(&seen, "entity_drop_item");
    assert_eq!(nums[0], f64::from(chicken));
    assert!(g.items.is_empty(), "the cancelled egg is gone");
    set_timer(&mut g);
    let seen = watching(&mut g);
    step(&mut g);
    step(&mut g);
    assert_eq!(count(&seen, "entity_drop_item"), 1);
    assert_eq!(g.items.len(), 1);
}

// ---- spawns -----------------------------------------------------------------------------

#[test]
fn entity_spawn_covers_primed_tnt_and_a_cancel_removes_it() {
    let (mut g, _c, _i) = setup();
    let seen = cancelling(&mut g, "entity_spawn");
    assert!(g.prime_tnt(BlockPos::new(26, -60, 26), crate::game::tnt::Prime::Redstone));
    assert_eq!(count(&seen, "entity_spawn"), 1);
    assert!(g.tnts.is_empty());
    let seen = watching(&mut g);
    assert!(g.prime_tnt(BlockPos::new(27, -60, 27), crate::game::tnt::Prime::Redstone));
    assert_eq!(count(&seen, "entity_spawn"), 1);
    assert_eq!(g.tnts.len(), 1);
    let id = *g.tnts.keys().next().unwrap();
    assert_eq!(first(&seen, "entity_spawn").1, vec![f64::from(id)]);
}

#[test]
fn a_primed_tnt_announces_the_explode_cause_with_its_own_description() {
    let (mut g, _c, _i) = setup();
    let id = g.spawn_primed_tnt(Position { x: 30.5, y: -60.0, z: 30.5 }, 2);
    let seen = watching(&mut g);
    for _ in 0..3 {
        step(&mut g);
    }
    assert!(!g.tnts.contains_key(&id));
    let seen = seen.lock().unwrap();
    let removal = seen.iter().find(|e| e.0 == "entity_remove").expect("announced");
    assert_eq!(removal.1[0], "EXPLODE");
    assert_eq!(removal.1[1], "minecraft:tnt");
    assert_eq!(removal.2[0], f64::from(id));
}

// ---- mobs -------------------------------------------------------------------------------

#[test]
fn slime_children_follow_the_plugin_count_and_a_cancel_leaves_none() {
    let (mut g, _c, _i) = setup();
    let kill = |g: &mut Game| {
        let id = mob(g, "minecraft:slime", Position { x: 24.5, y: -60.0, z: 24.5 });
        let m = g.mobs.get_mut(&id).unwrap();
        m.set_slime_size(4);
        m.health = 0.0;
        m.remove_at = Some(0);
        id
    };
    let slimes = |g: &Game| g.mobs.values().filter(|m| m.name == "minecraft:slime").count();
    let id = kill(&mut g);
    let seen = script(&mut g, |k, _, nums| {
        if k == "cube_split" {
            nums[1] = 3.0;
        }
        false
    });
    step(&mut g);
    assert_eq!(count(&seen, "cube_split"), 1);
    assert_eq!(first(&seen, "cube_split").1[0], f64::from(id));
    assert_eq!(slimes(&g), 3, "three children replace the parent");

    g.mobs.clear();
    kill(&mut g);
    let _ = cancelling(&mut g, "cube_split");
    step(&mut g);
    assert_eq!(slimes(&g), 0, "a cancelled split leaves no children");
}

#[test]
fn lightning_charges_a_creeper_unless_the_plugin_cancels() {
    let (mut g, _c, _i) = setup();
    let at = Position { x: 24.5, y: -60.0, z: 24.5 };
    let creeper = mob(&mut g, "minecraft:creeper", at);
    let seen = cancelling(&mut g, "creeper_power");
    g.spawn_lightning(at);
    step(&mut g);
    assert_eq!(count(&seen, "creeper_power"), 1);
    let (strs, nums) = first(&seen, "creeper_power");
    assert_eq!(strs, vec!["LIGHTNING".to_owned()]);
    assert_eq!(nums[0], f64::from(creeper));
    assert!(nums[1] >= 0.0, "the bolt is named");
    assert!(!g.mobs[&creeper].appearance().creeper.unwrap().powered);

    let seen = watching(&mut g);
    g.mobs.get_mut(&creeper).unwrap().health = 20.0;
    g.spawn_lightning(at);
    step(&mut g);
    assert!(count(&seen, "creeper_power") >= 1);
    assert!(g.mobs.get(&creeper).is_none_or(|m| m.appearance().creeper.unwrap().powered));
}

#[test]
fn a_zapped_pig_becomes_a_zombified_piglin_and_each_event_can_veto() {
    let (mut g, _c, _i) = setup();
    g.world.difficulty = composter_world::Difficulty::Normal;
    let at = Position { x: 24.5, y: -60.0, z: 24.5 };
    let pig = mob(&mut g, "minecraft:pig", at);
    let seen = cancelling(&mut g, "pig_zap");
    g.spawn_lightning(at);
    step(&mut g);
    assert_eq!(count(&seen, "pig_zap"), 1);
    assert_eq!(count(&seen, "entity_transform"), 0, "the zap came first and was vetoed");
    assert!(g.mobs.contains_key(&pig), "still a pig");

    let seen = cancelling(&mut g, "entity_transform");
    g.lightning.clear();
    g.spawn_lightning(at);
    step(&mut g);
    let (strs, nums) = first(&seen, "entity_transform");
    assert_eq!(strs, vec!["LIGHTNING".to_owned(), "minecraft:zombified_piglin".to_owned()]);
    assert_eq!(nums[0], f64::from(pig));
    assert!(g.mobs.contains_key(&pig), "a cancelled transformation keeps the pig");

    let seen = watching(&mut g);
    g.lightning.clear();
    g.spawn_lightning(at);
    step(&mut g);
    assert!(!g.mobs.contains_key(&pig));
    assert!(g.mobs.values().any(|m| m.name == "minecraft:zombified_piglin"));
    assert!(removal_causes(&seen).contains(&"TRANSFORMATION".to_owned()));
}

#[test]
fn a_peaceful_world_leaves_pigs_alone() {
    let (mut g, _c, _i) = setup();
    g.world.difficulty = composter_world::Difficulty::Peaceful;
    let at = Position { x: 24.5, y: -60.0, z: 24.5 };
    let pig = mob(&mut g, "minecraft:pig", at);
    let seen = watching(&mut g);
    g.spawn_lightning(at);
    step(&mut g);
    assert_eq!(count(&seen, "pig_zap"), 0);
    assert!(g.mobs.contains_key(&pig) || g.mobs.values().all(|m| m.name != "minecraft:zombified_piglin"));
}

// ---- sheep ------------------------------------------------------------------------------

#[test]
fn dyeing_a_sheep_can_change_the_colour_or_be_cancelled() {
    let (mut g, c, i) = setup();
    let sheep = mob(&mut g, "minecraft:sheep", Position { x: 21.5, y: -60.0, z: 20.5 });
    step(&mut g);
    let held = usize::from(g.players[i].held);
    give(&mut g, &c, Slot::Inventory(held as u8), some_stack("minecraft:red_dye", 2));
    let seen = cancelling(&mut g, "sheep_dye");
    g.interact_mob(i, sheep, Hand::Main, None);
    assert_eq!(g.mobs[&sheep].sheep_color(), 0, "a cancelled dyeing keeps the colour");
    assert_eq!(first(&seen, "sheep_dye").1, vec![f64::from(sheep), 14.0]);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(held as u8)).unwrap().count, 2, "the dye is kept");

    let _ = script(&mut g, |k, _, nums| {
        if k == "sheep_dye" {
            nums[1] = 11.0;
        }
        false
    });
    g.interact_mob(i, sheep, Hand::Main, None);
    assert_eq!(g.mobs[&sheep].sheep_color(), 11, "the plugin picked blue");
    assert_eq!(slot_of(&g, &c, Slot::Inventory(held as u8)).unwrap().count, 1);
}

#[test]
fn a_sheep_without_a_listener_still_takes_the_dye() {
    let (mut g, c, i) = setup();
    let sheep = mob(&mut g, "minecraft:sheep", Position { x: 21.5, y: -60.0, z: 20.5 });
    step(&mut g);
    let held = usize::from(g.players[i].held);
    give(&mut g, &c, Slot::Inventory(held as u8), some_stack("minecraft:lime_dye", 1));
    g.interact_mob(i, sheep, Hand::Main, None);
    assert_eq!(g.mobs[&sheep].sheep_color(), 5);
    assert!(slot_of(&g, &c, Slot::Inventory(held as u8)).is_none());
}

#[test]
fn a_cancelled_regrowth_keeps_the_sheep_sheared() {
    let (mut g, _c, _i) = setup();
    let at = Position { x: 24.5, y: -60.0, z: 24.5 };
    let sheep = mob(&mut g, "minecraft:sheep", at);
    g.mobs.get_mut(&sheep).unwrap().common.extra.insert("Sheared", Tag::Byte(1));
    g.set_block(BlockPos::new(24, -61, 24), composter_data::blocks::default_state("minecraft:grass_block").unwrap());
    let seen = cancelling(&mut g, "sheep_regrow");
    g.sheep_ate(sheep);
    assert_eq!(count(&seen, "sheep_regrow"), 1);
    assert!(g.mobs[&sheep].is_sheared());
    // The meal only counts while there is grass to eat.
    g.set_block(BlockPos::new(24, -61, 24), composter_data::blocks::default_state("minecraft:grass_block").unwrap());
    let _ = watching(&mut g);
    g.sheep_ate(sheep);
    assert!(!g.mobs[&sheep].is_sheared());
}

// ---- projectiles ------------------------------------------------------------------------

fn throw_potion(g: &mut Game, kind: ProjectileKind, item: &str, name: &str, x: f64) {
    let potion = crate::potion::potion_stack(item, name, 1).expect("potion stack");
    g.launch_unowned_projectile(
        kind,
        potion,
        Position { x, y: -57.0, z: 0.5 },
        Velocity { x: 0.0, y: -0.5, z: 0.0 },
    );
}

fn player_effects(g: &Game, c: &Client) -> Vec<composter_world::EffectInstance> {
    player(g, c).effects.clone()
}

#[test]
fn a_potion_splash_event_can_cancel_or_scale_the_effect() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let seen = cancelling(&mut g, "potion_splash");
    throw_potion(&mut g, ProjectileKind::SplashPotion, "splash_potion", "swiftness", 2.5);
    for _ in 0..20 {
        step(&mut g);
    }
    assert_eq!(count(&seen, "potion_splash"), 1);
    assert!(player_effects(&g, &c).is_empty(), "a cancelled splash applies nothing");
    {
        let (strs, nums) = first(&seen, "potion_splash");
        assert_eq!(strs[1], c.uuid.to_string(), "the player is among the affected");
        assert_eq!(nums[7], 1.0, "one affected entity");
        assert!(nums[9] > 0.0 && nums[9] < 1.0, "intensity {}", nums[9]);
    }
    let _ = script(&mut g, |k, _, nums| {
        if k == "potion_splash" {
            nums[9] = 0.5;
        }
        false
    });
    throw_potion(&mut g, ProjectileKind::SplashPotion, "splash_potion", "swiftness", 2.5);
    for _ in 0..20 {
        step(&mut g);
    }
    let list = player_effects(&g, &c);
    assert_eq!(list.len(), 1);
    // Half of the 3:00 minutes, minus the ticks that passed since the splash.
    assert!((1700..=1800).contains(&list[0].duration), "{}", list[0].duration);
}

#[test]
fn a_dropped_entry_of_the_splash_event_is_not_affected() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let _ = script(&mut g, |k, _, nums| {
        if k == "potion_splash" {
            nums[9] = -1.0;
        }
        false
    });
    throw_potion(&mut g, ProjectileKind::SplashPotion, "splash_potion", "swiftness", 2.5);
    for _ in 0..20 {
        step(&mut g);
    }
    assert!(player_effects(&g, &c).is_empty());
}

#[test]
fn a_cancelled_lingering_splash_leaves_no_cloud() {
    let mut g = game(4, 2);
    let _c = loaded(&mut g, "alice", 2);
    let seen = cancelling(&mut g, "lingering_potion_splash");
    throw_potion(&mut g, ProjectileKind::LingeringPotion, "lingering_potion", "poison", 1.5);
    for _ in 0..10 {
        step(&mut g);
    }
    assert_eq!(count(&seen, "lingering_potion_splash"), 1);
    assert_eq!(g.cloud_count(), 0);
    assert_eq!(count(&seen, "entity_spawn"), 0, "a cancelled cloud was never spawned");
    let seen = watching(&mut g);
    throw_potion(&mut g, ProjectileKind::LingeringPotion, "lingering_potion", "poison", 1.5);
    for _ in 0..10 {
        step(&mut g);
    }
    assert_eq!(g.cloud_count(), 1);
    assert_eq!(count(&seen, "entity_spawn"), 1);
}

#[test]
fn a_cloud_apply_event_can_cancel_and_leaves_the_victim_for_later() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    throw_potion(&mut g, ProjectileKind::LingeringPotion, "lingering_potion", "poison", 1.5);
    for _ in 0..8 {
        step(&mut g);
    }
    assert_eq!(g.cloud_count(), 1);
    let seen = cancelling(&mut g, "area_effect_cloud_apply");
    for _ in 0..40 {
        step(&mut g);
    }
    assert!(count(&seen, "area_effect_cloud_apply") >= 2, "asked again every five ticks");
    assert!(player_effects(&g, &c).is_empty());
    let (strs, nums) = first(&seen, "area_effect_cloud_apply");
    assert_eq!(strs, vec![c.uuid.to_string()]);
    assert_eq!(nums[1], 1.0);
    let _ = watching(&mut g);
    for _ in 0..10 {
        step(&mut g);
    }
    assert!(!player_effects(&g, &c).is_empty());
}

#[test]
fn an_exp_bottle_event_sets_the_experience_that_is_awarded() {
    let mut g = game(4, 4);
    let client = loaded(&mut g, "thrower", 2);
    let i = index_of(&g, &client);
    let seen = script(&mut g, |k, _, nums| {
        if k == "exp_bottle" {
            *nums.last_mut().unwrap() = 7.0;
        }
        false
    });
    let slot = Slot::Inventory(g.hand_slot(i, Hand::Main) as u8);
    give(&mut g, &client, slot, Some(stack("minecraft:experience_bottle", 2)));
    client.send(ClientAction::UseItemWithRotation {
        hand: Hand::Main,
        rotation: Rotation { yaw: 0.0, pitch: 60.0 },
    });
    for _ in 0..60 {
        step(&mut g);
        if g.projectiles.is_empty() {
            break;
        }
    }
    assert_eq!(count(&seen, "exp_bottle"), 1);
    let points: i32 = g.orbs.values().map(|o| o.value * o.count as i32).sum();
    assert_eq!(points, 7);
    assert!(removal_causes(&seen).contains(&"HIT".to_owned()));
}

#[test]
fn a_cancelled_firework_explosion_does_no_damage_but_the_rocket_is_gone() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "bystander", 2);
    let at = player(&g, &c).position;
    let star = composter_nbt::Compound::new().with("shape", "small_ball");
    let fireworks = composter_nbt::Compound::new()
        .with("flight_duration", 0_i8)
        .with("explosions", vec![Tag::Compound(star); 2]);
    let mut rocket = stack("minecraft:firework_rocket", 1);
    rocket.meta = Some(Arc::new(crate::session::ItemMeta {
        disk_components: Some(
            composter_world::ItemDiskComponents::from_nbt(composter_nbt::Compound::new().with("minecraft:fireworks", fireworks)).unwrap(),
        ),
        ..crate::session::ItemMeta::default()
    }));
    let seen = cancelling(&mut g, "firework_explode");
    let id = g.spawn_firework(0, rocket, at, None, true);
    g.projectiles.get_mut(&id).unwrap().velocity = Velocity { x: 0.0, y: 0.0, z: 0.0 };
    g.projectiles.get_mut(&id).unwrap().firework.as_mut().unwrap().lifetime = 1;
    for _ in 0..4 {
        step(&mut g);
    }
    assert_eq!(count(&seen, "firework_explode"), 1);
    assert!(!g.projectiles.contains_key(&id));
    assert_eq!(player(&g, &c).health, 20.0);
    assert!(removal_causes(&seen).contains(&"EXPLODE".to_owned()));
}
