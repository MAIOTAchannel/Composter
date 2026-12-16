//! Recheck the three local structures-ref fixtures. Only temporary copies are edited.
//! Run with cargo run -p composter-anvil --example check_forced_tickets.
use composter_anvil::AnvilStorage;
use composter_world::{ChunkPos, ChunkStorage};
use std::io::Read;
fn decode(path: &std::path::Path) -> Vec<u8> {
    let mut decoded = Vec::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_end(&mut decoded)
        .unwrap();
    decoded
}
// Used by docs/parity/world/check_forced_restart.py inside a fresh, isolated server folder.
fn restart_fixture(mode: &str, world: &std::path::Path) {
    for (i, key) in ["overworld", "the_nether", "the_end"].iter().enumerate() {
        let mut db = AnvilStorage::open_dimension(world, &format!("minecraft:{key}")).unwrap();
        let first = ChunkPos {
            x: -8 - i as i32,
            z: 6,
        };
        let second = ChunkPos {
            x: 7 + i as i32,
            z: -5,
        };
        let rows = db.forced_chunks().unwrap();
        match mode {
            "seed" => {
                assert!(rows.is_empty(), "expected an empty fixture in {key}");
                db.save_forced_chunks(&[first]).unwrap();
            }
            "upgrade" => {
                assert!(
                    world.join(".forced-oracle").is_file(),
                    "expected a fresh VanillaForcedVersions fixture"
                );
                assert_eq!(rows, [first], "old forced ticket in {key}");
                db.save_forced_chunks(&[first, second]).unwrap();
                drop(db);
                let mut db =
                    AnvilStorage::open_dimension(world, &format!("minecraft:{key}")).unwrap();
                assert_eq!(db.forced_chunks().unwrap(), [first, second]);
            }
            "verify" => assert_eq!(rows, [second], "official rewrite of {key}"),
            _ => panic!("unknown fixture mode"),
        }
        println!("{key}: {mode} OK");
    }
}

fn main() {
    if let Some(mode) = std::env::args().nth(1) {
        let world = std::env::args_os().nth(2).expect("fixture world path");
        return restart_fixture(&mode, std::path::Path::new(&world));
    }
    let reference =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/structures-ref/world");
    let temp = std::env::temp_dir().join(format!("composter-check-force-{}", std::process::id()));
    std::fs::create_dir(&temp).unwrap();
    for (dim, expected) in [("overworld", 1371), ("the_nether", 943), ("the_end", 338)] {
        let rel = format!("dimensions/minecraft/{dim}/data/minecraft/chunk_tickets.dat");
        let copy = temp.join(&rel);
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::copy(reference.join(&rel), &copy).unwrap();
        let before = decode(&copy);
        let mut db = AnvilStorage::open_dimension(&temp, &format!("minecraft:{dim}")).unwrap();
        let mut rows = db.forced_chunks().unwrap();
        assert_eq!(rows.len(), expected);
        let extra = ChunkPos {
            x: -1000123,
            z: 1000123,
        };
        assert!(!rows.contains(&extra));
        rows.push(extra);
        db.save_forced_chunks(&rows).unwrap();
        assert_eq!(db.forced_chunks().unwrap(), rows);
        rows.pop();
        db.save_forced_chunks(&rows).unwrap();
        assert_eq!(db.forced_chunks().unwrap(), rows);
        let after = decode(&copy);
        let mut a = &before[..];
        let mut b = &after[..];
        assert_eq!(
            composter_nbt::read_named(&mut a, Default::default()).unwrap(),
            composter_nbt::read_named(&mut b, Default::default()).unwrap()
        );
        println!("{dim}: {expected} roundtripped");
    }
    std::fs::remove_dir_all(temp).unwrap();
}
