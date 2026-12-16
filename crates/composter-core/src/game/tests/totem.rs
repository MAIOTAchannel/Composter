//! Totem of undying (`checkTotemDeathProtection`): hands, effects, the event, the trigger and
//! the mob case.

use super::*;
use crate::extension::DamageCause;
use crate::game::effects::{Target, ids};
use crate::session::{EntityStatus, OFFHAND_SLOT};

fn totem() -> Option<ItemStack> {
    Some(ItemStack::new(composter_data::items::id("minecraft:totem_of_undying").unwrap(), 1))
}

fn survival() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    (g, c)
}

#[test]
fn a_held_totem_saves_a_fatal_hit_and_applies_its_effects() {
    let (mut g, mut c) = survival();
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    g.players[i].inventory[held] = totem();
    g.add_effect(Target::Player(i), composter_world::EffectInstance::new(ids::POISON, 200, 0));
    c.drain();
    assert!(g.damage_player(i, DamageCause::Fall, 1000.0));
    let p = &g.players[i];
    assert!(!p.dead);
    assert_eq!(p.health, 1.0);
    assert!(p.inventory[held].is_none(), "the totem is used up");
    let has = |id| p.effects.iter().find(|e| e.effect == id);
    assert!(has(ids::POISON).is_none(), "all effects are cleared first");
    assert_eq!(has(ids::REGENERATION).map(|e| (e.duration, e.amplifier)), Some((900, 1)));
    assert_eq!(has(ids::ABSORPTION).map(|e| (e.duration, e.amplifier)), Some((100, 1)));
    assert_eq!(has(ids::FIRE_RESISTANCE).map(|e| (e.duration, e.amplifier)), Some((800, 0)));
    let ups = c.drain();
    assert!(ups.iter().any(|u| matches!(
        u,
        ViewUpdate::EntityStatus { status: EntityStatus::TotemUse, .. }
    )));
}

#[test]
fn the_off_hand_totem_works_and_the_void_bypasses_it() {
    let (mut g, c) = survival();
    let i = index_of(&g, &c);
    g.players[i].inventory[usize::from(OFFHAND_SLOT)] = totem();
    g.damage_player(i, DamageCause::Void, 1000.0);
    assert!(g.players[i].dead, "the void bypasses invulnerability and the totem");

    let (mut g, c) = survival();
    let i = index_of(&g, &c);
    g.players[i].inventory[usize::from(OFFHAND_SLOT)] = totem();
    g.damage_player(i, DamageCause::Explosion, 1000.0);
    assert!(!g.players[i].dead);
    assert!(g.players[i].inventory[usize::from(OFFHAND_SLOT)].is_none());
    let _ = c;
}

#[test]
fn a_totem_prefers_the_main_hand() {
    let (mut g, c) = survival();
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    g.players[i].inventory[held] = totem();
    g.players[i].inventory[usize::from(OFFHAND_SLOT)] = totem();
    g.damage_player(i, DamageCause::Fall, 1000.0);
    assert!(g.players[i].inventory[held].is_none());
    assert!(g.players[i].inventory[usize::from(OFFHAND_SLOT)].is_some());
    let _ = c;
}

#[test]
fn a_cancelled_resurrect_event_lets_the_player_die() {
    let (mut g, log) = scripted(|_, e| {
        if let Event::EntityResurrect { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].inventory[usize::from(OFFHAND_SLOT)] = totem();
    g.damage_player(i, DamageCause::Fall, 1000.0);
    assert!(g.players[i].dead);
    assert_eq!(count(&log, "resurrect"), 1);
}

#[test]
fn the_used_totem_trigger_awards_the_advancement() {
    let (mut g, c) = survival();
    let i = index_of(&g, &c);
    let held = usize::from(g.players[i].held);
    g.players[i].inventory[held] = totem();
    g.damage_player(i, DamageCause::Fall, 1000.0);
    assert!(
        player(&g, &c)
            .advancements
            .get("adventure/totem_of_undying")
            .is_some_and(|a| a.done)
    );
}

#[test]
fn a_vindicator_holding_a_totem_survives_once() {
    let (mut g, _c) = survival();
    let id = g
        .spawn_mob(
            composter_data::entities::id("minecraft:vindicator").unwrap(),
            Position { x: 2.5, y: -60.0, z: 2.5 },
        )
        .unwrap();
    g.mobs.get_mut(&id).unwrap().common.extra.insert(
        "equipment",
        composter_nbt::Compound::new().with(
            "offhand",
            composter_nbt::Compound::new().with("id", "minecraft:totem_of_undying").with("count", 1),
        ),
    );
    let from = Position { x: 0.5, y: -60.0, z: 0.5 };
    assert!(g.hurt_mob(id, from, 1000.0));
    let mob = &g.mobs[&id];
    assert_eq!(mob.health, 1.0);
    assert!(mob.remove_at.is_none());
    assert!(mob.equipment("offhand").is_none(), "the totem is gone");
    assert!(mob.has_effect(ids::REGENERATION));
    // Without a totem the next lethal hit kills it.
    g.ticks += 40;
    g.hurt_mob(id, from, 1000.0);
    assert!(g.mobs[&id].remove_at.is_some());
}

#[test]
fn a_custom_death_protection_component_applies_its_own_effects() {
    let (mut g, c) = survival();
    let i = index_of(&g, &c);
    let mut stack = ItemStack::new(composter_data::items::id("minecraft:stick").unwrap(), 1);
    let effect = composter_nbt::Compound::new()
        .with("id", "minecraft:speed")
        .with("duration", 60)
        .with("amplifier", 2_i8);
    let entry = composter_nbt::Compound::new()
        .with("type", "minecraft:apply_effects")
        .with("effects", composter_nbt::Tag::List(vec![composter_nbt::Tag::Compound(effect)]));
    let component = composter_nbt::Compound::new()
        .with("death_effects", composter_nbt::Tag::List(vec![composter_nbt::Tag::Compound(entry)]));
    crate::components::set(
        &mut stack,
        "minecraft:death_protection",
        Some(composter_nbt::Tag::Compound(component)),
    );
    g.players[i].inventory[usize::from(OFFHAND_SLOT)] = Some(stack);
    g.damage_player(i, DamageCause::Fall, 1000.0);
    assert!(!g.players[i].dead);
    assert!(g.players[i].effects.iter().any(|e| e.effect == ids::SPEED && e.amplifier == 2));
    let _ = c;
}
