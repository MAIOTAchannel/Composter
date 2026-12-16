//! The display, interaction, marker, evoker fangs, leash knot and ominous item spawner entities.

use super::*;
use crate::session::{EntityKind, Rotation, SpecialKind, SpecialValue};
use composter_nbt::{Compound, Tag};

fn here(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn run_cmd(g: &mut Game, c: &Client, line: &str) {
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
}

fn summon(g: &mut Game, kind: SpecialKind, at: Position, data: Compound) -> i32 {
    g.spawn_special(kind, at, Rotation::default(), data).unwrap()
}

type SpecialSpawnRow = (i32, SpecialKind, Vec<(u8, SpecialValue)>);

fn special_spawns(updates: &[ViewUpdate]) -> Vec<SpecialSpawnRow> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntitySpawn(s) => match &s.kind {
                EntityKind::Special(spawn) => Some((s.entity_id, spawn.kind, spawn.data.clone())),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn every_special_species_can_be_summoned_with_vanilla_nbt() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "maker", 2);
    let name = player(&g, &c).profile.name.clone();
    crate::extension::CoreApi::set_op(&mut g, c.uuid, &name, true);
    c.drain();
    set_mode(&mut g, &c, GameMode::Creative);
    for kind in SpecialKind::ALL {
        run_cmd(&mut g, &c, &format!("summon {} 6 -60 6", kind.name()));
    }
    for kind in SpecialKind::ALL {
        if kind == SpecialKind::OminousItemSpawner {
            continue; // an empty spawner is due at once and removes itself
        }
        assert!(g.specials.values().any(|s| s.kind == kind), "{}", kind.name());
    }
    run_cmd(
        &mut g,
        &c,
        "summon minecraft:block_display 6 -60 6 {block_state:{Name:\"minecraft:stone\"},billboard:\"center\",view_range:2.0f}",
    );
    let (id, special) = g
        .specials
        .iter()
        .find(|(_, s)| s.common.extra.get("billboard") == Some(&Tag::string("center")))
        .expect("the nbt was applied");
    assert_eq!(special.kind, SpecialKind::BlockDisplay);
    let nbt = g.entity_nbt(crate::game::commands::selector::Ent::Special(*id)).unwrap();
    assert_eq!(nbt.get_str("id"), Some("minecraft:block_display"));
    assert_eq!(nbt.get("view_range"), Some(&Tag::Float(2.0)));
}

#[test]
fn displays_are_sent_with_their_synched_data_and_updated_when_the_nbt_changes() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "viewer", 2);
    let text = summon(
        &mut g,
        SpecialKind::TextDisplay,
        here(6.5, 6.5),
        Compound::new().with("text", Tag::string("hello")).with("line_width", 77),
    );
    let marker = summon(&mut g, SpecialKind::Marker, here(6.5, 6.5), Compound::new());
    step(&mut g);
    let spawns = special_spawns(&c.drain());
    let seen: Vec<i32> = spawns.iter().map(|s| s.0).collect();
    assert!(seen.contains(&text));
    assert!(!seen.contains(&marker), "markers never reach a client");
    let data = &spawns.iter().find(|s| s.0 == text).unwrap().2;
    assert!(data.iter().any(|(i, v)| *i == 24 && *v == SpecialValue::Int(77)), "{data:?}");
    g.specials.get_mut(&text).unwrap().common.extra.insert("line_width", 99);
    step(&mut g);
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::SpecialData { entity_id, data }
        if *entity_id == text && data.data.iter().any(|(i, v)| *i == 24 && *v == SpecialValue::Int(99)))));
}

#[test]
fn block_and_item_displays_carry_their_content() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "viewer", 2);
    let block = summon(
        &mut g,
        SpecialKind::BlockDisplay,
        here(6.5, 6.5),
        Compound::new().with("block_state", Tag::Compound(Compound::new().with("Name", Tag::string("minecraft:stone")))),
    );
    let item = summon(
        &mut g,
        SpecialKind::ItemDisplay,
        here(7.5, 6.5),
        Compound::new().with(
            "item",
            Tag::Compound(Compound::new().with("id", Tag::string("minecraft:diamond")).with("count", 1)),
        ),
    );
    step(&mut g);
    let spawns = special_spawns(&c.drain());
    let b = &spawns.iter().find(|s| s.0 == block).unwrap().2;
    assert!(b.iter().any(|(i, v)| *i == 23 && matches!(v, SpecialValue::BlockState(s) if *s != 0)), "{b:?}");
    let it = &spawns.iter().find(|s| s.0 == item).unwrap().2;
    assert!(it.iter().any(|(i, v)| *i == 23 && matches!(v, SpecialValue::Item(Some(_)))), "{it:?}");
}

#[test]
fn evoker_fangs_bite_once_after_the_warmup_and_vanish() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "victim", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = here(6.5, 6.5);
    let fangs = summon(
        &mut g,
        SpecialKind::EvokerFangs,
        here(6.5, 6.5),
        Compound::new().with("Warmup", 3),
    );
    step(&mut g);
    c.drain();
    let before = player(&g, &c).health;
    let mut bitten = false;
    for _ in 0..40 {
        step(&mut g);
        let updates = c.drain();
        bitten |= updates.iter().any(|u| {
            matches!(u, ViewUpdate::EntityStatus { entity_id, status }
                if *entity_id == fangs && *status == crate::session::EntityStatus::Event(4))
        });
        let i = index_of(&g, &c);
        if g.players[i].health < before && g.specials.contains_key(&fangs) {
            g.players[i].health = before;
        }
    }
    assert!(bitten, "the bite event reached the client");
    assert!(!g.specials.contains_key(&fangs), "the fangs expired");
}

#[test]
fn an_interaction_records_the_last_attack_and_right_click() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "clicker", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.players[i].position = here(6.5, 4.5);
    let id = summon(
        &mut g,
        SpecialKind::Interaction,
        here(6.5, 6.5),
        Compound::new().with("width", Tag::Float(1.0)).with("height", Tag::Float(1.0)),
    );
    step(&mut g);
    c.send(ClientAction::InteractMob { target: id, hand: Hand::Main });
    step(&mut g);
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    let extra = &g.specials[&id].common.extra;
    let uuid = player(&g, &c).profile.uuid;
    for key in ["interaction", "attack"] {
        let Some(Tag::Compound(record)) = extra.get(key) else {
            panic!("{key} record missing");
        };
        assert_eq!(
            record.get("player"),
            Some(&Tag::IntArray(crate::game::mobs::pets::uuid_to_ints(uuid))),
            "{key}"
        );
    }
}

#[test]
fn the_ominous_item_spawner_drops_its_item_after_its_delay() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "watcher", 2);
    let stack = composter_anvil::item_stack_to_nbt(&stack("minecraft:arrow", 1)).unwrap();
    let id = summon(
        &mut g,
        SpecialKind::OminousItemSpawner,
        here(6.5, 6.5),
        Compound::new()
            .with("item", Tag::Compound(stack))
            .with("spawn_item_after_ticks", Tag::Long(10)),
    );
    run(&mut g, 5);
    assert!(g.specials.contains_key(&id) && g.items.is_empty());
    run(&mut g, 10);
    assert!(!g.specials.contains_key(&id), "the spawner is gone");
    assert_eq!(g.items.len(), 1, "and the item is out");
}

#[test]
fn a_lead_on_a_fence_gets_a_leash_knot_that_goes_with_the_fence_lead() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "knotter", 2);
    let pos = BlockPos::new(6, -60, 6);
    let fence = composter_data::blocks::default_state("minecraft:oak_fence").unwrap();
    g.set_block(pos, fence);
    let id = g.get_or_create_knot(pos).expect("knot");
    assert_eq!(g.specials[&id].kind, SpecialKind::LeashKnot);
    assert_eq!(g.get_or_create_knot(pos), Some(id), "one knot per fence");
    assert_eq!(g.specials[&id].knot_block(), Some(pos));
    g.set_block(pos, composter_data::blocks::default_state("minecraft:air").unwrap());
    run(&mut g, 101);
    assert!(!g.specials.contains_key(&id), "no fence, no knot");
}

#[test]
fn plugins_spawn_and_edit_displays_through_the_entity_data() {
    use crate::extension::CoreApi;
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "plugin", 2);
    let id = CoreApi::spawn_mob(&mut g, "minecraft:text_display", here(6.5, 6.5)).expect("spawned");
    assert!(CoreApi::world_entities(&g).iter().any(|e| e.entity_id == id && e.type_name == "minecraft:text_display"));
    step(&mut g);
    c.drain();
    let value = {
        let mut bytes = Vec::new();
        composter_nbt::write_network(&Tag::Compound(Compound::new().with("v", 55)), &mut bytes).unwrap();
        crate::game::structures::hex(&bytes)
    };
    assert!(g.ext_op("set_entity_data", &[id.to_string(), "line_width".into(), value]).is_some());
    step(&mut g);
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::SpecialData { entity_id, data }
        if *entity_id == id && data.data.iter().any(|(i, v)| *i == 24 && *v == SpecialValue::Int(55)))));
}
