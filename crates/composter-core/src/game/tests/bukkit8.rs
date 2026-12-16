//! The string-protocol operations of the eighth API round: plugin merchants, player borders, sleeping and
//! spawner potentials.

use super::*;
use crate::extension::CoreApi;
use crate::session::BorderUpdate;

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

fn offer_items(g: &Game) -> Vec<Option<ItemStack>> {
    let _ = g;
    vec![
        Some(ItemStack::new(item_id("minecraft:emerald"), 2)),
        None,
        Some(ItemStack::new(item_id("minecraft:diamond"), 1)),
    ]
}

#[test]
fn a_plugin_merchant_trades_through_the_window() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "buyer", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let id = g.ext_op("merchant_create", &[]).expect("a merchant")[0].clone();
    assert!(id.parse::<i32>().unwrap() < 0);
    let set = g.ext_op_items(
        "merchant_set_offers",
        &args(&[&id, "3;0;5;1;0.05;0;0"]),
        offer_items(&g),
    );
    assert!(set.is_some());
    // A malformed offer list is refused and keeps the old offers.
    assert!(g.ext_op_items("merchant_set_offers", &args(&[&id, "x"]), Vec::new()).is_none());
    let uuid = player(&g, &c).profile.uuid.to_string();
    assert!(g.ext_op("open_merchant", &args(&[&uuid, &id, "Shop"])).is_some());
    // The merchant is busy while the window is open.
    assert!(g.ext_op("open_merchant", &args(&[&uuid, &id, "Shop"])).is_none());
    assert_eq!(g.ext_op("merchant_trader", &args(&[&id])), Some(vec![uuid.clone()]));
    let i = index_of(&g, &c);
    let window = g.open_merchant_of(i).expect("the merchant window");
    // Pay two emeralds and take the diamond.
    let emerald = ItemStack::new(item_id("minecraft:emerald"), 2);
    g.set_container_item(window.0, 0, Some(emerald));
    g.merchant_changed(i, window.0);
    let slots = g.container_slots(window.0).unwrap();
    assert_eq!(slots[2].as_ref().map(|s| s.item), Some(item_id("minecraft:diamond")));
    g.merchant_taken(i, window.0);
    assert_eq!(g.ext_op("merchant_uses", &args(&[&id])), Some(vec!["1".to_owned()]));
    assert!(g.container_slots(window.0).unwrap()[0].is_none());
    assert!(g.ext_op("merchant_drop", &args(&[&id])).is_some());
}

#[test]
fn a_player_border_is_sent_only_to_that_player_and_cleared() {
    let mut g = game(2, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    let uuid = player(&g, &a).profile.uuid.to_string();
    a.drain();
    b.drain();
    let set = g.ext_op(
        "player_border",
        &args(&[&uuid, "10", "20", "100", "100", "0", "5", "300"]),
    );
    assert!(set.is_some());
    let borders = |updates: Vec<ViewUpdate>| -> Vec<BorderUpdate> {
        updates
            .into_iter()
            .filter_map(|u| if let ViewUpdate::Border(b) = u { Some(b) } else { None })
            .collect()
    };
    let got = borders(a.drain());
    assert!(matches!(got.as_slice(), [BorderUpdate::Initialize { center_x, new_size, .. }] if *center_x == 10.0 && *new_size == 100.0));
    assert!(borders(b.drain()).is_empty());
    // The dimension's border does not reach a player who has a border of their own.
    g.set_border_size(Dimension::Overworld, 500.0, 0);
    assert!(borders(a.drain()).is_empty());
    assert_eq!(borders(b.drain()).len(), 1);
    assert!(g.ext_op("player_border", &args(&[&uuid, "clear"])).is_some());
    assert!(matches!(borders(a.drain()).as_slice(), [BorderUpdate::Initialize { new_size, .. }] if *new_size == 500.0));
}

#[test]
fn a_player_lies_down_in_a_bed_and_wakes() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "sleeper", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let uuid = player(&g, &c).profile.uuid.to_string();
    // No bed: nothing happens.
    assert!(g.ext_op("sleep", &args(&[&uuid, "3", "-60", "3", "1"])).is_none());
    let head = BlockPos::new(3, -60, 3);
    let foot = BlockPos::new(3, -60, 4);
    let bed = |part: &str| {
        composter_data::blocks::state_from_properties(
            "minecraft:red_bed",
            &[("facing", "north"), ("occupied", "false"), ("part", part)],
        )
        .expect("bed")
    };
    g.set_block(head, bed("head"));
    g.set_block(foot, bed("foot"));
    // Forced, in daylight and far from the bed.
    assert!(g.ext_op("sleep", &args(&[&uuid, "3", "-60", "4", "1"])).is_some());
    assert!(player(&g, &c).sleeping.is_some());
    assert!(g.ext_op("wakeup", &args(&[&uuid, "0"])).is_some());
    assert!(player(&g, &c).sleeping.is_none());
    assert!(g.ext_op("wakeup", &args(&[&uuid, "0"])).is_none(), "not sleeping any more");
}

#[test]
fn spawner_potentials_are_read_and_replaced() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "builder", 2);
    let pos = BlockPos::new(3, -60, 3);
    g.set_block(pos, composter_data::blocks::default_state("minecraft:spawner").unwrap());
    g.chunks.ensure_data_entity(pos);
    let at = args(&["3", "-60", "3"]);
    let with = |lines: &[&str]| {
        let mut a = at.clone();
        a.extend(lines.iter().map(|s| (*s).to_owned()));
        a
    };
    let got = g.ext_op("spawner_potentials", &at).expect("a spawner");
    assert_eq!(got.len(), 1);
    assert!(got[0].starts_with("1;minecraft:pig;"));
    let set = g.ext_op(
        "set_spawner_potentials",
        &with(&["3;minecraft:zombie;-1;-1;-1;-1", "1;minecraft:skeleton;0;7;2;15"]),
    );
    assert!(set.is_some());
    let got = g.ext_op("spawner_potentials", &at).unwrap();
    assert_eq!(got, vec!["3;minecraft:zombie;-1;-1;-1;-1", "1;minecraft:skeleton;0;7;2;15"]);
    // The first one is the spawner's current entity.
    assert_eq!(g.ext_op("spawner_get", &at).unwrap()[7], "minecraft:zombie");
    // Bad entries leave the list as it was.
    assert!(g.ext_op("set_spawner_potentials", &with(&["0;minecraft:zombie;-1;-1;-1;-1"])).is_none());
    assert!(g.ext_op("set_spawner_potentials", &with(&["1;minecraft:nothing;-1;-1;-1;-1"])).is_none());
    assert_eq!(g.ext_op("spawner_potentials", &at).unwrap().len(), 2);
}

#[test]
fn cookies_are_sent_and_the_answer_is_announced() {
    use crate::session::{ClientAction, ViewUpdate};
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "cookie", 2);
    let uuid = player(&g, &c).profile.uuid.to_string();
    c.drain();
    assert!(g.ext_op("store_cookie", &args(&[&uuid, "mcs:token", "01ab"])).is_some());
    assert!(g.ext_op("store_cookie", &args(&[&uuid, "mcs:token", "zz"])).is_none());
    assert!(g.ext_op("retrieve_cookie", &args(&[&uuid, "mcs:token"])).is_some());
    let sent = c.drain();
    assert!(sent.iter().any(|u| matches!(u, ViewUpdate::StoreCookie { key, data } if key == "mcs:token" && data == &[1, 0xab])));
    assert!(sent.iter().any(|u| matches!(u, ViewUpdate::RequestCookie { key } if key == "mcs:token")));
    c.send(ClientAction::CookieResponse { key: "mcs:token".into(), data: Some(vec![1, 0xab]) });
    step(&mut g);
}

#[test]
fn player_state_flags_and_max_players_are_settable() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "flags", 2);
    let uuid = player(&g, &c).profile.uuid.to_string();
    let state = g.ext_op("player_state", &args(&[&uuid])).expect("state");
    assert_eq!(state[..3], ["0", "0", "0"]);
    for flag in ["gliding", "swimming", "riptiding"] {
        assert!(g.ext_op("set_player_flag", &args(&[&uuid, flag, "1"])).is_some());
    }
    assert!(g.ext_op("set_player_flag", &args(&[&uuid, "bogus", "1"])).is_none());
    let state = g.ext_op("player_state", &args(&[&uuid])).expect("state");
    assert_eq!(state[..3], ["1", "1", "1"]);
    assert!(g.ext_op("set_max_players", &args(&["9"])).is_some());
    assert_eq!(CoreApi::max_players(&g), 9);
}
