mod common;

use std::io::Write;

use common::*;
use flate2::Compression;
use flate2::write::{GzEncoder, ZlibEncoder};
use composter_anvil::AnvilStorage;
use composter_nbt::{Compound, Tag, write_named};
use composter_world::{ChunkStorage, StorageError};

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut e = ZlibEncoder::new(Vec::new(), Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// A region file with exactly one chunk (slot of `pos`) holding the given raw record.
fn craft(world: &TempWorld, pos: composter_world::ChunkPos, length: u32, version: u8, stream: &[u8]) {
    let mut bytes = vec![0u8; 8192];
    let slot = (pos.x & 31) as usize + (pos.z & 31) as usize * 32;
    bytes[slot * 4..slot * 4 + 4].copy_from_slice(&((2u32 << 8) | 1).to_be_bytes());
    let mut record = Vec::new();
    record.extend_from_slice(&length.to_be_bytes());
    record.push(version);
    record.extend_from_slice(stream);
    let sectors = record.len().div_ceil(4096).max(1);
    record.resize(sectors * 4096, 0);
    // Declare the real sector count, capped at the 8-bit field.
    let entry = (2u32 << 8) | sectors.min(255) as u32;
    bytes[slot * 4..slot * 4 + 4].copy_from_slice(&entry.to_be_bytes());
    bytes.extend_from_slice(&record);
    std::fs::create_dir_all(world.region_dir()).unwrap();
    std::fs::write(world.region_file(pos.x >> 5, pos.z >> 5), bytes).unwrap();
}

fn craft_stream(world: &TempWorld, pos: composter_world::ChunkPos, version: u8, stream: &[u8]) {
    craft(world, pos, stream.len() as u32 + 1, version, stream);
}

fn expect_corrupt(s: &mut AnvilStorage, pos: composter_world::ChunkPos) -> String {
    match s.load(pos) {
        Err(StorageError::Corrupt { detail, .. }) => detail,
        other => panic!("expected Corrupt, got {other:?}"),
    }
}

fn nbt(root: Compound) -> Vec<u8> {
    let mut out = Vec::new();
    write_named("", &Tag::Compound(root), &mut out).unwrap();
    out
}

#[test]
fn garbage_nbt_and_bad_compression_bytes() {
    let p = at(0, 0);
    let world = TempWorld::new("garbage");
    craft_stream(&world, p, 2, &zlib(b"this is not nbt at all"));
    let mut s = AnvilStorage::open(&world.0).unwrap();
    expect_corrupt(&mut s, p);

    // Not even a zlib stream.
    craft_stream(&world, p, 2, b"\x00\x01\x02garbage");
    let mut s = AnvilStorage::open(&world.0).unwrap();
    expect_corrupt(&mut s, p);

    // Unknown compression byte, custom, and LZ4 (known but unsupported).
    for version in [0u8, 5, 99, 126, 0x7F & 0x40] {
        craft_stream(&world, p, version, &zlib(&nbt(Compound::new())));
        let mut s = AnvilStorage::open(&world.0).unwrap();
        expect_corrupt(&mut s, p);
    }
    for version in [4u8, 127] {
        craft_stream(&world, p, version, &[1, 2, 3]);
        let mut s = AnvilStorage::open(&world.0).unwrap();
        assert!(
            matches!(s.load(p), Err(StorageError::Unsupported { .. })),
            "{version}"
        );
    }

    // Gzip and uncompressed streams are valid compression types.
    let valid = nbt(Compound::new()
        .with("DataVersion", 5023)
        .with("Status", "minecraft:empty"));
    let mut g = GzEncoder::new(Vec::new(), Compression::fast());
    g.write_all(&valid).unwrap();
    craft_stream(&world, p, 1, &g.finish().unwrap());
    let mut s = AnvilStorage::open(&world.0).unwrap();
    assert!(
        s.load(p).unwrap().is_none(),
        "unfinished chunks count as not generated"
    );
    craft_stream(&world, p, 3, &valid);
    let mut s = AnvilStorage::open(&world.0).unwrap();
    assert!(s.load(p).unwrap().is_none());
}

#[test]
fn bad_declared_lengths() {
    let p = at(1, 1);
    let world = TempWorld::new("lengths");
    let stream = zlib(&nbt(Compound::new()));
    for length in [0u32, u32::MAX, 1 << 30, stream.len() as u32 + 5000] {
        craft(&world, p, length, 2, &stream);
        let mut s = AnvilStorage::open(&world.0).unwrap();
        expect_corrupt(&mut s, p);
    }
}

#[test]
fn decompression_bomb_is_bounded() {
    let p = at(2, 2);
    let world = TempWorld::new("bomb");
    // 200 MiB of zeros compress to well under 1 MiB.
    let mut e = ZlibEncoder::new(Vec::new(), Compression::best());
    let zeros = vec![0u8; 1 << 20];
    for _ in 0..200 {
        e.write_all(&zeros).unwrap();
    }
    let bomb = e.finish().unwrap();
    assert!(bomb.len() < 255 * 4096);
    craft_stream(&world, p, 2, &bomb);
    let mut s = AnvilStorage::open(&world.0).unwrap();
    let detail = expect_corrupt(&mut s, p);
    assert!(detail.contains("exceeds"), "{detail}");
}

#[test]
fn valid_nbt_with_wrong_content() {
    let p = at(3, 3);
    let world = TempWorld::new("content");
    let cases: Vec<(&str, Compound)> = vec![
        ("no status", Compound::new().with("DataVersion", 5023)),
        (
            "wrong position",
            Compound::new()
                .with("DataVersion", 5023)
                .with("Status", "minecraft:full")
                .with("xPos", 9)
                .with("zPos", 3),
        ),
        (
            "section palette index out of range",
            bad_section(|c| {
                c.insert("data", Tag::LongArray(vec![-1; 256]));
            }),
        ),
        (
            "section data of the wrong length",
            bad_section(|c| {
                c.insert("data", Tag::LongArray(vec![0; 3]));
            }),
        ),
        (
            "missing data",
            bad_section(|c| {
                c.0.remove("data");
            }),
        ),
        (
            "empty palette",
            bad_section(|c| {
                c.insert("palette", Tag::List(Vec::new()));
            }),
        ),
    ];
    for (name, root) in cases {
        craft_stream(&world, p, 2, &zlib(&nbt(root)));
        let mut s = AnvilStorage::open(&world.0).unwrap();
        let _ = expect_corrupt(&mut s, p);
        let _ = name;
    }
    // Newer data version and missing data version are unsupported, not corrupt.
    for root in [
        Compound::new()
            .with("DataVersion", 99999)
            .with("Status", "minecraft:full"),
        Compound::new().with("Status", "minecraft:full"),
    ] {
        craft_stream(&world, p, 2, &zlib(&nbt(root)));
        let mut s = AnvilStorage::open(&world.0).unwrap();
        assert!(matches!(s.load(p), Err(StorageError::Unsupported { .. })));
    }
}

/// A full-status chunk at (3, 3) whose first section's block container is built by `edit`
/// from a valid two-entry palette (4 bits per entry, 256 longs).
fn bad_section(edit: impl FnOnce(&mut Compound)) -> Compound {
    let mut states = Compound::new()
        .with(
            "palette",
            Tag::List(vec![
                Tag::string("minecraft:air"),
                Tag::string("minecraft:stone"),
            ]),
        )
        .with("data", Tag::LongArray(vec![0; 256]));
    edit(&mut states);
    let section = Compound::new().with("Y", -4i8).with("block_states", states);
    Compound::new()
        .with("DataVersion", 5023)
        .with("Status", "minecraft:full")
        .with("xPos", 3)
        .with("zPos", 3)
        .with("sections", Tag::List(vec![Tag::Compound(section)]))
}

#[test]
fn damage_to_one_chunk_does_not_affect_others() {
    let world = TempWorld::new("isolation");
    let chunks: Vec<_> = (0..8).map(|x| simple_chunk(at(x, 0), x)).collect();
    {
        let mut s = AnvilStorage::open(&world.0).unwrap();
        for c in &chunks {
            s.save(c).unwrap();
        }
        s.flush().unwrap();
    }
    let path = world.region_file(0, 0);
    let clean = std::fs::read(&path).unwrap();
    let sector_of = |x: usize| {
        let e = u32::from_be_bytes(clean[x * 4..x * 4 + 4].try_into().unwrap());
        (e >> 8) as usize * 4096
    };

    // Wrong compression byte of chunk 2.
    let mut bytes = clean.clone();
    bytes[sector_of(2) + 4] = 9;
    std::fs::write(&path, &bytes).unwrap();
    let mut s = AnvilStorage::open(&world.0).unwrap();
    expect_corrupt(&mut s, at(2, 0));
    for x in [0, 1, 3, 4, 5, 6, 7] {
        assert!(s.load(at(x, 0)).unwrap().is_some(), "chunk {x}");
    }
    // Saving it again repairs the slot.
    s.save(&chunks[2]).unwrap();
    assert!(s.load(at(2, 0)).unwrap().is_some());
    drop(s);

    // File truncated in the middle of the last chunk: only that chunk is lost.
    let cut = sector_of(7) + 20;
    std::fs::write(&path, &clean[..cut]).unwrap();
    let mut s = AnvilStorage::open(&world.0).unwrap();
    let last = (0..8).max_by_key(|x| sector_of(*x)).unwrap();
    for x in 0..8 {
        let r = s.load(at(x as i32, 0));
        if x == last {
            assert!(r.is_err(), "chunk {x}");
        } else {
            assert!(r.unwrap().is_some(), "chunk {x}");
        }
    }

    // File cut off inside the header.
    std::fs::write(&path, &clean[..100]).unwrap();
    let mut s = AnvilStorage::open(&world.0).unwrap();
    for x in 0..8 {
        let _ = s.load(at(x, 0));
    }
}

#[test]
fn random_damage_never_panics() {
    let world = TempWorld::new("fuzz");
    {
        let mut s = AnvilStorage::open(&world.0).unwrap();
        for x in 0..4 {
            s.save(&rich_chunk(at(x, x))).unwrap();
        }
        s.save(&simple_chunk(at(31, 31), 3)).unwrap();
        s.flush().unwrap();
    }
    let path = world.region_file(0, 0);
    let clean = std::fs::read(&path).unwrap();
    let mut seed = 0x1234_5678_9abc_def1u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..60 {
        let mut bytes = clean.clone();
        for _ in 0..(1 + round % 12) {
            // Hit the header region and the data region in equal measure.
            let at = if next() % 2 == 0 {
                (next() % 8192) as usize
            } else {
                (next() % bytes.len() as u64) as usize
            };
            bytes[at] = next() as u8;
        }
        if round % 7 == 0 {
            bytes.truncate((next() % bytes.len() as u64) as usize);
        }
        std::fs::write(&path, &bytes).unwrap();
        let mut s = AnvilStorage::open(&world.0).unwrap();
        for z in 0..32 {
            for x in 0..32 {
                // Any outcome except a panic is acceptable.
                let _ = s.load(at(x, z));
            }
        }
        // And the storage remains writable.
        s.save(&simple_chunk(at(9, 9), 1)).unwrap();
    }
    // Pure noise instead of a region file.
    let noise: Vec<u8> = (0..20_000).map(|_| next() as u8).collect();
    std::fs::write(&path, noise).unwrap();
    let mut s = AnvilStorage::open(&world.0).unwrap();
    for z in 0..32 {
        for x in 0..32 {
            let _ = s.load(at(x, z));
        }
    }
}
