//! Exploration maps: the `exploration_map` loot function, the cartographer's trades and the
//! target marker a map item carries (`ExplorationMapFunction`, `MapItemSavedData`).

use composter_world::{Chunk, ChunkGenerator, ChunkPos, FlatGenerator};

use super::*;
use crate::game::maps::fill_trade_map;
use crate::maps::{map_decorations, map_id};
use crate::session::MapIconKind;

/// A flat world that knows two structures: a village at `(320, 480)` and one further away at
/// `(-640, 96)`; everything west of x = 400 is ocean.
struct Explorable;

const STRUCTURES: [(&str, i32, i32); 2] = [("village_plains", 320, 480), ("village_plains", -640, 96)];

impl ChunkGenerator for Explorable {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        FlatGenerator.generate(pos)
    }

    fn sea_level(&self) -> i32 {
        -63
    }

    fn is_flat(&self) -> bool {
        true
    }

    fn structure_starts(&self, cx: i32, cz: i32) -> Vec<composter_world::StructureStartInfo> {
        if (cx, cz) != (0, 0) {
            return vec![];
        }
        vec![composter_world::StructureStartInfo {
            id: "minecraft:igloo".into(),
            bounds: [0, -63, 0, 8, -57, 8],
            pieces: vec![[2, -61, 2, 5, -58, 5]],
        }]
    }

    fn locate_map_structure(
        &self,
        _destination: &str,
        _x: i32,
        _z: i32,
        _radius: i32,
        accept: &mut dyn FnMut(&str, i32, i32) -> bool,
    ) -> Option<(String, i32, i32)> {
        STRUCTURES
            .iter()
            .find(|(s, x, z)| accept(s, *x, *z))
            .map(|(s, x, z)| ((*s).to_owned(), *x, *z))
    }

    fn biome_name_at(&self, x: i32, _y: i32, _z: i32) -> Option<String> {
        Some(if x < 400 { "minecraft:ocean" } else { "minecraft:plains" }.to_owned())
    }
}

fn explorable() -> Game {
    game_with(config(4, 4), Arc::new(Explorable), Box::new(NullStorage), Box::new(NullStateStorage))
}

#[test]
fn bedrock_structure_feature_tracks_pieces_and_clears_on_exit() {
    let mut g = explorable();
    let mut c = loaded(&mut g, "Traveller", 2);
    let i = index_of(&g, &c);
    g.players[i].profile.edition = crate::session::Edition::Bedrock;
    c.drain();
    for (x, expected) in [(1.0, Some("")), (2.0, Some("minecraft:igloo")), (5.9, None), (6.0, Some("")),
                          (3.0, Some("minecraft:igloo")), (-0.1, Some(""))] {
        g.players[i].position = crate::session::Position { x, y: -60.0, z: 3.0 };
        g.tick_structure_feature(i);
        let result = c.drain().into_iter().find_map(|ev| match ev {
            ViewUpdate::CurrentStructureFeature(name) => Some(name),
            _ => None,
        });
        assert_eq!(result.as_deref(), expected, "x={x}");
    }
}

fn op_client(g: &mut Game, name: &str) -> Client {
    let mut c = loaded(g, name, 2);
    CoreApi::set_op(g, c.uuid, name, true);
    c.drain();
    c
}

fn said(g: &mut Game, c: &mut Client, line: &str) -> Vec<String> {
    c.drain();
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
    messages(&c.drain())
}

fn first_map(g: &Game, c: &Client) -> Option<ItemStack> {
    let i = g.player_index(c.uuid)?;
    g.players[i]
        .inventory
        .iter()
        .flatten()
        .find(|s| composter_data::items::name(s.item) == Some("minecraft:buried_treasure_map"))
        .cloned()
}

#[test]
fn treasure_map_loot_finds_a_structure_and_marks_it() {
    let mut g = explorable();
    let mut a = op_client(&mut g, "admin");
    said(&mut g, &mut a, "loot give @s loot minecraft:chests/shipwreck_map");
    let map = first_map(&g, &a).expect("the table gives a treasure map");
    let id = map_id(&map).expect("the map has data");
    let data = &g.maps.data[&id];
    // `zoom: 1`, tracking with unlimited range, centred on the structure.
    assert_eq!(data.scale, 1);
    assert!(data.tracking_position && data.unlimited_tracking);
    assert_eq!((data.center_x, data.center_z), area_center(320, 480, 1));
    let marks = map_decorations(&map);
    assert_eq!(marks.len(), 1);
    assert_eq!(
        marks[0],
        ("+".to_owned(), "minecraft:red_x".to_owned(), 320.0, 480.0, 180.0)
    );
}

/// `MapItemSavedData.createFresh`: the map covers the grid area around the structure.
fn area_center(x: i32, z: i32, scale: u8) -> (i32, i32) {
    let size = 128 * (1 << scale);
    let area = |v: i32| (f64::from(v + 64) / f64::from(size)).floor() as i32 * size + size / 2 - 64;
    (area(x), area(z))
}

#[test]
fn held_treasure_map_shows_its_target_and_the_water_outline() {
    let mut g = explorable();
    let mut a = op_client(&mut g, "admin");
    said(&mut g, &mut a, "loot give @s loot minecraft:chests/shipwreck_map");
    let map = first_map(&g, &a).unwrap();
    let id = map_id(&map).unwrap();
    // The biome preview drew the shore of the ocean west of x = 400 (orange water, brown land).
    let colours = &g.maps.data[&id].colors;
    assert!(colours.iter().any(|c| c >> 2 == 15), "water outline");
    assert!(colours.iter().any(|c| c >> 2 == 26), "shore");
    // A client asking for the map gets the marker with it.
    let i = g.player_index(a.uuid).unwrap();
    a.drain();
    step(&mut g);
    g.map_info_request(i, id);
    let mut kinds = Vec::new();
    for u in a.drain() {
        if let ViewUpdate::MapData(update) = u
            && update.map_id == id
            && let Some(icons) = update.icons
        {
            kinds.extend(icons.iter().map(|icon| icon.kind));
        }
    }
    assert!(kinds.contains(&MapIconKind::Registry(26)), "red_x is decoration type 26: {kinds:?}");
}

#[test]
fn trade_maps_skip_claimed_structures() {
    let mut g = explorable();
    let item = |name: &str| ItemStack::new(composter_data::items::id(name).unwrap(), 1);
    let (maps, generator, dim) = (&mut g.maps, &*g.generator, g.dim);
    let origin = [0.0, 0.0, 0.0];
    let mut first = item("minecraft:plains_village_map");
    assert!(fill_trade_map(maps, generator, dim, origin, &mut first));
    let mut second = item("minecraft:plains_village_map");
    assert!(fill_trade_map(maps, generator, dim, origin, &mut second));
    // `skip_existing_chunks`: the second map leads to the other village.
    let a = &map_decorations(&first)[0];
    let b = &map_decorations(&second)[0];
    assert_eq!((a.2, a.3), (320.0, 480.0));
    assert_eq!((b.2, b.3), (-640.0, 96.0));
    assert_eq!(a.1, "minecraft:village_plains");
    // Nothing left to find: the offer is discarded.
    let mut third = item("minecraft:plains_village_map");
    assert!(!fill_trade_map(maps, generator, dim, origin, &mut third));
    assert!(map_id(&third).is_none());
    // Only the map items of the trades are explorer maps.
    assert!(!fill_trade_map(maps, generator, dim, origin, &mut item("minecraft:compass")));
}

#[test]
fn explorer_map_trades_are_offered_with_a_map() {
    use crate::game::trading::{TradeContext, offers_from_set_with};
    let mut g = explorable();
    let mut rng = crate::game::rng::Rng::new(7);
    let ctx = TradeContext { villager_type: Some(6) };
    let (maps, generator, dim) = (&mut g.maps, &*g.generator, g.dim);
    let mut maps_offered = 0;
    for _ in 0..40 {
        let offers = offers_from_set_with("cartographer/level_2", ctx, &mut rng, &mut |s| {
            fill_trade_map(maps, generator, dim, [0.0; 3], s)
        });
        for o in offers {
            if composter_data::items::name(o.result.item).is_some_and(|n| n.ends_with("_map") && n != "minecraft:map") {
                assert!(map_id(&o.result).is_some(), "an offered explorer map has its data");
                assert_eq!(map_decorations(&o.result).len(), 1);
                maps_offered += 1;
            }
        }
    }
    // Only two structures exist: after both are claimed the trades are discarded.
    assert_eq!(maps_offered, 2);
}

#[test]
fn loaded_structure_view_feeds_predicates_bukkit_and_bedrock_without_seed_reconstruction() {
    use composter_nbt::{Compound, Tag};
    let id = "minecraft:village_plains";
    let child = Compound::new().with("BB", Tag::IntArray(vec![1, -60, 1, 3, -58, 3]));
    let start = Compound::new().with("id", id).with("ChunkX", 0i32).with("ChunkZ", 0i32)
        .with("Children", Tag::List(vec![Tag::Compound(child)]));
    let storage = MemStorage::default();
    let mut chunk = FlatGenerator.generate(ChunkPos { x: 0, z: 0 });
    chunk.structures = Some(Compound::new()
        .with("starts", Compound::new().with(id, start))
        .with("References", Compound::new().with(id, Tag::LongArray(vec![0]))));
    storage.inner.lock().unwrap().chunks.insert((0, 0), chunk);
    let mut g = game_with(config(4, 4), Arc::new(Explorable), Box::new(storage), Box::new(NullStateStorage));
    let mut c = loaded(&mut g, "Archaeologist", 2);
    let i = index_of(&g, &c);
    assert_eq!(g.structures_at_loaded(1, -60, 1), [id]);
    assert!(g.structures_at_loaded(5, -60, 3).is_empty());
    let args = ["minecraft:overworld", "0", "0"].map(str::to_string);
    let listed = g.api_op12("structures", &args).unwrap();
    assert_eq!(listed, ["minecraft:village_plains|1;-60;1;3;-58;3|1;-60;1;3;-58;3"]);
    g.players[i].profile.edition = crate::session::Edition::Bedrock;
    g.players[i].position = crate::session::Position { x: 1.0, y: -60.0, z: 1.0 };
    c.drain();
    g.tick_structure_feature(i);
    assert!(c.drain().iter().any(|event| matches!(event,
        ViewUpdate::CurrentStructureFeature(name) if name == id)));
}
