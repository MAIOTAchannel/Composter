//! Player attributes: the vanilla formula, the values gameplay reads and the client sync.

use composter_world::EffectInstance;

use super::*;
use crate::extension::{CoreApi, DamageCause};
use crate::session::ViewUpdate;

fn updates(c: &mut Client) -> Vec<ViewUpdate> {
    c.drain()
}

#[test]
fn base_values_and_modifiers_follow_the_vanilla_formula() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);
    let uuid = c.uuid;
    assert_eq!(g.player_attribute(uuid, "movement_speed"), Some(0.1));
    assert_eq!(g.player_attribute(uuid, "minecraft:scale"), Some(1.0));
    // Players have no follow range.
    assert_eq!(g.player_attribute(uuid, "follow_range"), None);
    assert!(g.set_player_attribute_base(uuid, "attack_damage", 4.0));
    assert!(g.add_player_attribute_modifier(uuid, "attack_damage", "test:flat", 2.0, 0));
    assert!(g.add_player_attribute_modifier(uuid, "attack_damage", "test:base", 0.5, 1));
    assert!(g.add_player_attribute_modifier(uuid, "attack_damage", "test:total", 1.0, 2));
    // (4 + 2) * (1 + 0.5) * (1 + 1)
    assert_eq!(g.player_attribute(uuid, "attack_damage"), Some(18.0));
    assert_eq!(g.player_attribute_base(uuid, "attack_damage"), Some(4.0));
    assert!(!g.add_player_attribute_modifier(uuid, "attack_damage", "test:flat", 1.0, 0));
    assert_eq!(g.player_attribute_modifiers(uuid, "attack_damage").len(), 3);
    assert!(g.remove_player_attribute_modifier(uuid, "attack_damage", "test:base"));
    assert!(!g.remove_player_attribute_modifier(uuid, "attack_damage", "test:base"));
    assert_eq!(g.player_attribute(uuid, "attack_damage"), Some(12.0));
    // Values are clamped to the vanilla range.
    assert!(g.set_player_attribute_base(uuid, "scale", 100.0));
    assert_eq!(g.player_attribute(uuid, "scale"), Some(16.0));
    // Strength adds three per level on top.
    let i = index_of(&g, &c);
    let strength = EffectInstance {
        effect: crate::game::effects::ids::STRENGTH,
        amplifier: 1,
        duration: 600,
        ambient: false,
        show_particles: true,
        show_icon: true,
        hidden: None,
    };
    g.add_effect(crate::game::effects::Target::Player(i), strength);
    assert_eq!(g.player_attribute(uuid, "attack_damage"), Some(24.0));
    c.drain();
}

#[test]
fn changes_reach_the_client_as_attribute_modifiers() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);
    let uuid = c.uuid;
    c.drain();
    assert!(g.set_player_attribute_base(uuid, "luck", 3.0));
    assert!(g.add_player_attribute_modifier(uuid, "luck", "test:more", 1.0, 0));
    let sent: Vec<_> = updates(&mut c)
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::AttributeModifiers { attributes } => Some(attributes),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(sent.len(), 2);
    let last = sent.last().unwrap();
    assert_eq!(last.attribute, 21);
    assert_eq!(last.base, 3.0);
    assert_eq!(last.modifiers, vec![("test:more".to_owned(), 1.0, 0)]);
    assert_eq!(last.value(), 4.0);
    assert_eq!(last.bedrock_name(), Some("minecraft:luck"));
}

#[test]
fn max_health_attribute_caps_health_and_travels_with_the_extras() {
    let mut g = game(4, 2);
    let mut c = loaded(&mut g, "alice", 2);
    let uuid = c.uuid;
    c.drain();
    assert!(g.set_player_attribute_base(uuid, "max_health", 40.0));
    let i = index_of(&g, &c);
    assert_eq!(g.max_health(i), 40.0);
    assert!(g.set_health(uuid, 35.0));
    assert_eq!(player(&g, &c).health, 35.0);
    assert!(g.set_player_attribute_base(uuid, "max_health", 10.0));
    assert_eq!(player(&g, &c).health, 10.0);
    let max: Vec<f32> = updates(&mut c)
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::HealthExtras { max_health, .. } => Some(max_health),
            _ => None,
        })
        .collect();
    assert_eq!(max.last(), Some(&10.0));
}

#[test]
fn armor_attribute_reduces_damage_and_fall_rules_apply() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let uuid = c.uuid;
    let i = index_of(&g, &c);
    let plain = player(&g, &c).health;
    assert!(g.damage_player(i, DamageCause::Lightning, 10.0));
    let unarmored_loss = plain - player(&g, &c).health;
    g.set_health(uuid, 20.0);
    g.players[i].invuln_ticks = 0;
    assert!(g.set_player_attribute_base(uuid, "armor", 20.0));
    assert!(g.damage_player(i, DamageCause::Lightning, 10.0));
    let armored_loss = 20.0 - player(&g, &c).health;
    assert!(armored_loss < unarmored_loss, "{armored_loss} < {unarmored_loss}");
    let (armor, _, _) = crate::game::health::armor_totals(&g.players[i]);
    assert_eq!(armor, 20.0);
}

#[test]
fn hunger_rates_and_statistics_belong_to_the_player() {
    let mut g = game(4, 2);
    let c = loaded(&mut g, "alice", 2);
    let uuid = c.uuid;
    assert_eq!(g.player_hunger_rates(uuid), Some([10, 80, 80]));
    assert!(g.set_player_hunger_rate(uuid, 0, 1));
    assert!(!g.set_player_hunger_rate(uuid, 0, 0));
    assert!(!g.set_player_hunger_rate(uuid, 3, 5));
    assert_eq!(g.player_hunger_rates(uuid), Some([1, 80, 80]));
    // The saturated regeneration now heals every tick.
    g.set_health(uuid, 10.0);
    CoreApi::set_food(&mut g, uuid, 20, 5.0);
    step(&mut g);
    step(&mut g);
    assert!(player(&g, &c).health > 10.0);

    assert_eq!(g.player_statistic(uuid, "custom", "jump"), Some(0));
    assert!(g.set_player_statistic(uuid, "custom", "jump", 7));
    assert_eq!(g.player_statistic(uuid, "minecraft:custom", "minecraft:jump"), Some(7));
    assert!(g.set_player_statistic(uuid, "mined", "minecraft:stone", 3));
    assert_eq!(g.player_statistic(uuid, "mined", "stone"), Some(3));
    // Unknown stats and negative values are refused.
    assert_eq!(g.player_statistic(uuid, "custom", "no_such_stat"), None);
    assert!(!g.set_player_statistic(uuid, "custom", "jump", -1));
    assert!(!g.set_player_statistic(uuid, "nothing", "jump", 1));
    assert!(g.set_player_statistic(uuid, "custom", "jump", 0));
    assert_eq!(g.player_statistic(uuid, "custom", "jump"), Some(0));
}