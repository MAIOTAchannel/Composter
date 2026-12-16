use super::*;

fn page() -> Compound {
    let mut colors = vec![0; 16384];
    colors[0] = 7;
    colors[16383] = 23;
    Compound::new()
        .with("xCenter", 192)
        .with("zCenter", -320)
        .with("scale", 2i8)
        .with("dimension", "minecraft:overworld")
        .with("colors", Tag::ByteArray(colors))
        .with("example:extra", "unchanged")
}

fn file(data: Compound, version: i32) -> Vec<u8> {
    encode_gz(
        &Compound::new()
            .with("DataVersion", version)
            .with("data", data)
            .with("example:note", "retain"),
    )
    .unwrap()
}

#[test]
fn same_schema_pages_and_ids_migrate_only_on_save() {
    let dirs = Dirs::new("map-versions");
    let mut state = dirs.storage();
    state.save_world(&sample_world()).unwrap();
    let root = state.maps_dir();
    fs::create_dir_all(&root).unwrap();
    let map = root.join("17.dat");
    let index = root.join("last_id.dat");
    for version in 5016..=5023 {
        let before = file(page(), version);
        let ids = file(Compound::new().with("map", 17).with("extra", 5), version);
        fs::write(&map, &before).unwrap();
        fs::write(&index, &ids).unwrap();
        let mut world = state.load_world().unwrap().unwrap();
        assert_eq!(world.map_last_id, Some(17));
        assert_eq!(world.maps[0].0, 17);
        assert_eq!(world.maps[0].1.colors[0], 7);
        assert_eq!(fs::read(&map).unwrap(), before);
        assert_eq!(fs::read(&index).unwrap(), ids);
        world.maps[0].1.colors[0] = 19;
        world.map_last_id = Some(23);
        state.save_world(&world).unwrap();
        let after = dirs.storage().load_world().unwrap().unwrap();
        assert_eq!(after.maps, world.maps);
        assert_eq!(after.map_last_id, Some(23));
        for path in [&map, &index] {
            let root = read_root(path);
            assert_eq!(root.get_i32("DataVersion"), Some(DATA_VERSION));
            assert_eq!(root.get_str("example:note"), Some("retain"));
        }
        let data = read_root(&map);
        assert_eq!(
            data.get("data")
                .unwrap()
                .as_compound()
                .unwrap()
                .get_str("example:extra"),
            Some("unchanged")
        );
        assert_eq!(
            read_root(&index)
                .get("data")
                .unwrap()
                .as_compound()
                .unwrap()
                .get_i32("extra"),
            Some(5)
        );
    }
}

#[test]
fn save_rechecks_unknown_map_versions_and_malformed_data_before_replacement() {
    let dirs = Dirs::new("map-guard");
    let mut state = dirs.storage();
    state.save_world(&sample_world()).unwrap();
    let root = state.maps_dir();
    fs::create_dir_all(&root).unwrap();
    let map = root.join("17.dat");
    let index = root.join("last_id.dat");
    let mut world = sample_world();
    world
        .maps
        .push((17, crate::map_nbt::decode_map(&page()).unwrap()));
    let mut bad_colors = page();
    bad_colors.insert("colors", Tag::ByteArray(vec![5; 5]));
    for bad in [
        file(page(), 5024),
        file(page(), 5015),
        file(bad_colors, 5023),
        file(page().with("scale", 8i8), 5016),
        file(page().with("frames", Tag::List(vec![Tag::Int(42)])), 5016),
        file(Compound::new(), 5019),
        encode_gz(&Compound::new().with("data", page())).unwrap(),
        vec![1, 2, 3],
    ] {
        fs::write(&map, &bad).unwrap();
        assert!(state.save_world(&world).is_err());
        assert_eq!(fs::read(&map).unwrap(), bad);
    }
    let original = file(page(), DATA_VERSION);
    fs::write(&map, &original).unwrap();
    world.maps[0].1.colors[0] = 19;
    world.map_last_id = Some(18);
    for bad in [
        file(Compound::new().with("map", 17), 5024),
        file(Compound::new().with("map", 17), 5015),
        file(Compound::new().with("map", "bad"), 5016),
        file(Compound::new().with("map", -2), 5023),
    ] {
        fs::write(&index, &bad).unwrap();
        assert!(state.save_world(&world).is_err());
        assert_eq!(fs::read(&index).unwrap(), bad);
        assert_eq!(fs::read(&map).unwrap(), original);
    }
    // MapIndex.CODEC uses -1 when the optional field is missing.
    fs::write(&index, file(Compound::new(), 5022)).unwrap();
    state.save_world(&world).unwrap();
    assert_eq!(state.load_world().unwrap().unwrap().map_last_id, Some(18));
}

#[test]
fn an_unreadable_page_still_reserves_its_id_when_the_index_is_missing() {
    let dirs = Dirs::new("map-id-reserved");
    let mut state = dirs.storage();
    state.save_world(&sample_world()).unwrap();
    fs::create_dir_all(state.maps_dir()).unwrap();
    let bad = file(Compound::new().with("unexpected", 17), DATA_VERSION);
    let path = state.maps_dir().join("0.dat");
    fs::write(&path, &bad).unwrap();
    let data = state.load_world().unwrap().unwrap();
    assert!(data.maps.is_empty());
    assert_eq!(data.map_last_id, Some(0));
    assert_eq!(fs::read(path).unwrap(), bad);
}

#[test]
fn an_older_decorated_page_is_reserved_without_rewriting_its_attachment() {
    let dirs = Dirs::new("map-legacy-decoration");
    let mut state = dirs.storage();
    let mut world = sample_world();
    world.map_last_id = Some(1);
    state.save_world(&world).unwrap();
    let page = page().with(
        "banners",
        Tag::List(vec![Tag::Compound(
            Compound::new().with("example:opaque", 42),
        )]),
    );
    let original = file(page, 5016);
    let path = state.maps_dir().join("9.dat");
    fs::write(&path, &original).unwrap();
    let data = state.load_world().unwrap().unwrap();
    assert!(data.maps.is_empty());
    assert_eq!(data.map_last_id, Some(9));
    state.save_world(&data).unwrap();
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(state.load_world().unwrap().unwrap().map_last_id, Some(9));
}
