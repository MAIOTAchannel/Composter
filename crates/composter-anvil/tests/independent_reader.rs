//! A second, deliberately separate decoder written from the reference's *read* path
//! (`RegionFile.getChunkDataInputStream`, `NbtIo`/`ListTag`/`CompoundTag` loading,
//! `SerializableChunkData.parse`, `PalettedContainer.unpack`, `SimpleBitStorage`).
//! It shares no code with `composter-anvil` or `composter-nbt`, so a misunderstanding common to
//! writer and reader of the crate would show up as a mismatch here.

mod common;

use std::collections::BTreeMap;
use std::io::Read;

use common::*;
use flate2::read::ZlibDecoder;
use composter_anvil::{AnvilStorage, LightMode};
use composter_data::blocks;
use composter_world::{Chunk, ChunkStorage, HeightmapKind};

#[derive(Debug, Clone)]
enum V {
    Byte(i8),
    Int(i32),
    Long(i64),
    Str(String),
    Bytes(Vec<u8>),
    Longs(Vec<i64>),
    List(Vec<V>),
    Map(BTreeMap<String, V>),
    Other,
}

struct Cur<'a>(&'a [u8]);

impl<'a> Cur<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        a
    }
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    fn i32(&mut self) -> i32 {
        i32::from_be_bytes(self.take(4).try_into().unwrap())
    }
    fn u16(&mut self) -> usize {
        u16::from_be_bytes(self.take(2).try_into().unwrap()) as usize
    }
    fn string(&mut self) -> String {
        let n = self.u16();
        String::from_utf8_lossy(self.take(n)).into_owned()
    }

    fn payload(&mut self, ty: u8) -> V {
        match ty {
            1 => V::Byte(self.u8() as i8),
            2 => {
                self.take(2);
                V::Other
            }
            3 => V::Int(self.i32()),
            4 => V::Long(i64::from_be_bytes(self.take(8).try_into().unwrap())),
            5 => {
                self.take(4);
                V::Other
            }
            6 => {
                self.take(8);
                V::Other
            }
            7 => {
                let n = self.i32() as usize;
                V::Bytes(self.take(n).to_vec())
            }
            8 => V::Str(self.string()),
            9 => {
                let elem = self.u8();
                let n = self.i32() as usize;
                let mut items = Vec::new();
                for _ in 0..n {
                    let v = self.payload(elem);
                    // ListTag.addAndUnwrap: a compound holding only "" is its value.
                    items.push(match v {
                        V::Map(m) if m.len() == 1 && m.contains_key("") => m[""].clone(),
                        other => other,
                    });
                }
                V::List(items)
            }
            10 => {
                let mut m = BTreeMap::new();
                loop {
                    let t = self.u8();
                    if t == 0 {
                        break;
                    }
                    let k = self.string();
                    let v = self.payload(t);
                    m.insert(k, v);
                }
                V::Map(m)
            }
            11 => {
                let n = self.i32() as usize;
                self.take(n * 4);
                V::Other
            }
            12 => {
                let n = self.i32() as usize;
                let longs = (0..n)
                    .map(|_| i64::from_be_bytes(self.take(8).try_into().unwrap()))
                    .collect();
                V::Longs(longs)
            }
            t => panic!("unknown tag {t}"),
        }
    }
}

/// `RegionFile.getChunkDataInputStream` for an internal (non-.mcc) zlib chunk.
fn read_chunk_nbt(region: &[u8], x: i32, z: i32) -> V {
    let slot = (x & 31) as usize + (z & 31) as usize * 32;
    let entry = u32::from_be_bytes(region[slot * 4..slot * 4 + 4].try_into().unwrap());
    let (sector, count) = ((entry >> 8) as usize, (entry & 0xFF) as usize);
    assert!(sector >= 2 && count >= 1);
    let at = sector * 4096;
    let length = u32::from_be_bytes(region[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!(region[at + 4], 2, "zlib is the vanilla default");
    assert!(length >= 1 && length - 1 <= count * 4096 - 5);
    let mut raw = Vec::new();
    ZlibDecoder::new(&region[at + 5..at + 4 + length])
        .read_to_end(&mut raw)
        .unwrap();
    let mut c = Cur(&raw);
    assert_eq!(c.u8(), 10, "root is a compound");
    assert_eq!(c.string(), "", "file roots carry an empty name");
    c.payload(10)
}

fn map(v: &V) -> &BTreeMap<String, V> {
    match v {
        V::Map(m) => m,
        other => panic!("not a compound: {other:?}"),
    }
}

fn list(v: &V) -> &[V] {
    match v {
        V::List(l) => l,
        other => panic!("not a list: {other:?}"),
    }
}

fn int(v: &V) -> i32 {
    match v {
        V::Int(i) => *i,
        other => panic!("not an int: {other:?}"),
    }
}

/// `SimpleBitStorage.get`.
fn bit_get(data: &[i64], bits: usize, i: usize) -> usize {
    let per_long = 64 / bits;
    let cell = i / per_long;
    let shift = (i - cell * per_long) * bits;
    ((data[cell] as u64 >> shift) & ((1u64 << bits) - 1)) as usize
}

/// Bits per entry stored for `n` palette entries (`Strategy.getConfigurationForBitCount`).
fn stored_bits(n: usize, blocks: bool) -> usize {
    let ceil_log2 = (0..32).find(|b| (1usize << b) >= n).unwrap();
    match (blocks, ceil_log2) {
        (_, 0) => 0,
        (true, 1..=4) => 4,
        (_, b) => b,
    }
}

fn container(c: &V, count: usize, blocks: bool) -> (Vec<&V>, Vec<usize>) {
    let c = map(c);
    let palette: Vec<&V> = list(&c["palette"]).iter().collect();
    let bits = stored_bits(palette.len(), blocks);
    if bits == 0 {
        assert!(!c.contains_key("data") || list_is_empty_long(&c["data"]));
        return (palette, vec![0; count]);
    }
    let V::Longs(data) = &c["data"] else {
        panic!("data is not a long array")
    };
    assert_eq!(
        data.len(),
        count.div_ceil(64 / bits),
        "SimpleBitStorage length"
    );
    let ids = (0..count).map(|i| bit_get(data, bits, i)).collect();
    (palette, ids)
}

fn list_is_empty_long(v: &V) -> bool {
    matches!(v, V::Longs(l) if l.is_empty())
}

/// Resolves a palette entry (`BlockState.CODEC`) to (name, sorted properties).
fn state_of(entry: &V) -> (String, Vec<(String, String)>) {
    match entry {
        V::Str(name) => {
            let default = blocks::default_state(name).unwrap();
            // A bare name stands for the default state, which has its default properties.
            (
                name.clone(),
                blocks::properties(default)
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            )
        }
        V::Map(m) => {
            let V::Str(id) = &m["id"] else { panic!("id") };
            let props = match m.get("properties") {
                Some(V::Map(p)) => p
                    .iter()
                    .map(|(k, v)| match v {
                        V::Str(s) => (k.clone(), s.clone()),
                        other => panic!("{other:?}"),
                    })
                    .collect(),
                _ => Vec::new(),
            };
            (id.clone(), props)
        }
        other => panic!("{other:?}"),
    }
}

fn check(world: &TempWorld, chunk: &Chunk, persisted_light: bool) {
    let pos = chunk.pos;
    let bytes = std::fs::read(world.region_file(pos.x >> 5, pos.z >> 5)).unwrap();
    let root = read_chunk_nbt(&bytes, pos.x, pos.z);
    let root = map(&root);

    assert_eq!(int(&root["DataVersion"]), 5023);
    assert_eq!((int(&root["xPos"]), int(&root["zPos"])), (pos.x, pos.z));
    assert_eq!(int(&root["yPos"]), -4);
    assert!(matches!(root["LastUpdate"], V::Long(_)));
    assert!(matches!(root["InhabitedTime"], V::Long(0)));
    let V::Str(status) = &root["Status"] else {
        panic!()
    };
    assert_eq!(status, "minecraft:full");
    assert_eq!(root.contains_key("isLightOn"), persisted_light);
    for key in ["block_entities", "block_ticks", "fluid_ticks"] {
        assert!(list(&root[key]).is_empty(), "{key}");
    }
    assert_eq!(list(&root["PostProcessing"]).len(), 24);
    let structures = map(&root["structures"]);
    assert!(map(&structures["starts"]).is_empty());
    assert!(map(&structures["References"]).is_empty());

    // Heightmap: 256 entries of ceillog2(385) = 9 bits, 7 per long -> 37 longs.
    let V::Longs(wsurf) = &map(&root["Heightmaps"])["WORLD_SURFACE"] else {
        panic!("WORLD_SURFACE")
    };
    assert_eq!(wsurf.len(), 37);
    for i in 0..256 {
        let (x, z) = (i % 16, i / 16);
        assert_eq!(
            bit_get(wsurf, 9, i) as u16,
            chunk.height(HeightmapKind::WorldSurface, x, z)
        );
    }

    let sections = list(&root["sections"]);
    let mut seen_y = Vec::new();
    for sec in sections {
        let s = map(sec);
        let V::Byte(y) = s["Y"] else { panic!("Y") };
        seen_y.push(y);
        if y == 20 {
            // Light-only layer above the world.
            assert!(persisted_light && !s.contains_key("block_states"));
            let V::Bytes(sky) = &s["SkyLight"] else {
                panic!()
            };
            assert!(sky.iter().all(|&b| b == 0xFF));
            continue;
        }
        let section = &chunk.sections[(y + 4) as usize];

        let (palette, ids) = container(&s["block_states"], 4096, true);
        for (i, id) in ids.iter().enumerate() {
            let (name, props) = state_of(palette[*id]);
            let state = *section.blocks.get(i);
            assert_eq!(
                Some(name.as_str()),
                blocks::name(state),
                "section {y} block {i}"
            );
            let want: Vec<(String, String)> = blocks::properties(state)
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let mut got = props.clone();
            got.sort();
            assert_eq!(got, want, "section {y} block {i} of {name}");
        }
        // The stored palette holds each distinct state exactly once.
        let mut distinct: Vec<_> = palette
            .iter()
            .map(|p| format!("{:?}", state_of(p)))
            .collect();
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct.len(), palette.len());

        let (bpal, bids) = container(&s["biomes"], 64, false);
        for (i, id) in bids.iter().enumerate() {
            let V::Str(name) = bpal[*id] else { panic!() };
            assert_eq!(name, section.biomes.get(i), "section {y} biome {i}");
        }

        match (s.get("SkyLight"), &section.sky_light) {
            (Some(V::Bytes(b)), Some(l)) if persisted_light => {
                assert_eq!(b.len(), 2048);
                assert_eq!(&b[..], &l[..]);
            }
            (None, _) if !persisted_light => {}
            (None, None) => {}
            other => panic!("sky light mismatch in section {y}: {:?}", other.0.is_some()),
        }
        let has_block_light = section
            .block_light
            .as_deref()
            .is_some_and(|l| l.iter().any(|&b| b != 0));
        match s.get("BlockLight") {
            Some(V::Bytes(b)) => {
                assert!(persisted_light && has_block_light);
                assert_eq!(&b[..], &section.block_light.as_deref().unwrap()[..]);
            }
            None => assert!(!persisted_light || !has_block_light),
            other => panic!("{other:?}"),
        }
    }
    let mut expected: Vec<i8> = (-4..20).collect();
    if persisted_light {
        expected.push(20);
    }
    seen_y.sort();
    assert_eq!(seen_y, expected);
}

#[test]
fn saved_chunks_decode_with_the_reference_read_path() {
    for (mode, persisted) in [(LightMode::Recompute, false), (LightMode::Persist, true)] {
        let world = TempWorld::new("indep");
        let mut s = AnvilStorage::open(&world.0).unwrap();
        s.set_light_mode(mode);
        s.set_game_time(123_456);
        let chunks = [
            rich_chunk(at(0, 0)),
            rich_chunk(at(-3, 40)),
            simple_chunk(at(31, -1), 5),
        ];
        for c in &chunks {
            s.save(c).unwrap();
        }
        s.flush().unwrap();
        for c in &chunks {
            check(&world, c, persisted);
        }
        let bytes = std::fs::read(world.region_file(0, 0)).unwrap();
        let root = read_chunk_nbt(&bytes, 0, 0);
        assert!(matches!(map(&root)["LastUpdate"], V::Long(123_456)));
    }
}

#[test]
fn mixed_default_and_non_default_palette_entries_use_wrapped_compounds() {
    // ListTag.write: a list mixing strings and compounds is stored as compounds, with the
    // strings wrapped in a one-key compound named "".
    let world = TempWorld::new("wrap");
    let mut s = AnvilStorage::open(&world.0).unwrap();
    let mut c = Chunk::new(at(0, 0), "minecraft:plains");
    c.set_block(0, 0, 0, blocks::default_state("minecraft:stone").unwrap());
    c.set_block(
        1,
        0,
        0,
        blocks::state_from_properties("minecraft:oak_stairs", &[("facing", "east")]).unwrap(),
    );
    s.save(&c).unwrap();
    let bytes = std::fs::read(world.region_file(0, 0)).unwrap();
    let at_ = 2 * 4096;
    let mut raw = Vec::new();
    ZlibDecoder::new(&bytes[at_ + 5..])
        .read_to_end(&mut raw)
        .ok();
    // The raw stream must contain the wrapper: type 8 (string) with the empty key.
    let needle = [8u8, 0, 0, 0, 15];
    assert!(
        raw.windows(needle.len()).any(|w| w == needle),
        "wrapped string entry (`{{\"\": \"minecraft:...\"}}`) not found"
    );
    check(&world, &c, false);
}
