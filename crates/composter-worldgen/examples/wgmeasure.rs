//! `wgmeasure <world_dir> <seed> <dimension> <x0,z0,x1,z1>...`: whole-area block parity against a
//! world made by the official server. Chunk windows are inclusive chunk coordinates. Reports the
//! match rate over all blocks and over blocks where either side is not air, the share of mismatches
//! per class (structure / structure vicinity / feature / terrain-surface-carver) and the top
//! `ref -> ours` block pairs per class. Flowing fluids (non-zero `level`) in the reference are
//! tick artefacts and are excluded. Env: `TOP=n` rows per class, `CHUNKS=1` per-chunk mismatches
//! sorted descending, `NOSTRUCT=1` skips template loading. `REF2=<world_dir>` names a second world
//! made by the official server from the same seed and `forceload`s: positions where the two
//! official worlds differ (scheduler-dependent decoration order, see WORLDGEN.md) are
//! official-nondeterministic. They are left out of the "deterministic" match rate, and the
//! per-class breakdown and `CHUNKS` then count only the deterministic positions.
use std::collections::HashMap;
use std::sync::Mutex;

use composter_anvil::AnvilStorage;
use composter_world::{BlockState, ChunkGenerator, ChunkPos, ChunkStorage};
use composter_worldgen::vanilla::generator::VanillaGenerator;

const CLASSES: [&str; 4] = [
    "structure",
    "structure-vicinity",
    "feature",
    "terrain/surface/carver",
];

#[derive(Default)]
struct Stats {
    chunks: u64,
    blocks: u64,
    ok: u64,
    union: u64,
    union_ok: u64,
    fluid_ignored: u64,
    /// Positions where the two official worlds disagree (only with `REF2`).
    nondet: u64,
    det_blocks: u64,
    det_ok: u64,
    det_union: u64,
    det_union_ok: u64,
    /// Chunks where the two official worlds are identical (only with `REF2`).
    stable_chunks: u64,
    stable_blocks: u64,
    stable_ok: u64,
    stable_pairs: HashMap<(String, String), u64>,
    stable_per_chunk: Vec<((i32, i32), u64)>,
    class: [u64; 4],
    pairs: [HashMap<(String, String), u64>; 4],
    per_chunk: Vec<((i32, i32), u64)>,
    gen_secs: f64,
}

fn name(s: BlockState) -> &'static str {
    composter_data::blocks::name(s).unwrap_or("?")
}

fn is_air(n: &str) -> bool {
    matches!(
        n,
        "minecraft:air" | "minecraft:cave_air" | "minecraft:void_air"
    )
}

fn flowing_fluid(s: BlockState) -> bool {
    let n = name(s);
    (n == "minecraft:water" || n == "minecraft:lava")
        && composter_data::blocks::properties(s).any(|(k, v)| k == "level" && v != "0")
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let world = a[0].clone();
    let seed: i64 = a[1].parse().unwrap();
    let dim = a[2].clone();
    let areas: Vec<[i32; 4]> = a[3..]
        .iter()
        .map(|s| {
            let v: Vec<i32> = s.split(',').map(|x| x.parse().unwrap()).collect();
            [v[0], v[1], v[2], v[3]]
        })
        .collect();
    if std::env::var("NOSTRUCT").is_err() {
        composter_worldgen::vanilla::structure::template::configure_dev_default();
    }
    let generator = VanillaGenerator::new(&dim, seed);
    let (y0, y1) = if dim == "overworld" {
        (-64, 320)
    } else {
        (0, 256)
    };
    let mut tasks: Vec<(usize, i32, i32)> = Vec::new();
    for (i, ar) in areas.iter().enumerate() {
        for cz in ar[1]..=ar[3] {
            for cx in ar[0]..=ar[2] {
                tasks.push((i, cx, cz));
            }
        }
    }
    let per_area: Vec<Mutex<Stats>> = areas.iter().map(|_| Mutex::new(Stats::default())).collect();
    // Structure boxes (piece boxes and whole-start boxes) per area window.
    let starts: Vec<Vec<std::sync::Arc<composter_worldgen::vanilla::structure::start::StructureStart>>> =
        areas
            .iter()
            .map(|ar| generator.starts_in_window(ar[0] - 12, ar[1] - 12, ar[2] + 12, ar[3] + 12))
            .collect();
    // `KINDS=a,b,c`: per block-name-suffix totals (reference / ours / identical) over all areas.
    let kinds: Vec<String> = std::env::var("KINDS")
        .map(|v| v.split(',').map(str::to_string).collect())
        .unwrap_or_default();
    let kind_totals: Mutex<Vec<(u64, u64, u64)>> = Mutex::new(vec![(0, 0, 0); kinds.len()]);
    let ref2 = std::env::var("REF2").ok();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads: usize = std::env::var("THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(12);
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| {
                let open = |w: &str| {
                    if dim == "overworld" {
                        AnvilStorage::open(w).unwrap()
                    } else {
                        AnvilStorage::open_dimension(w, &format!("minecraft:{dim}")).unwrap()
                    }
                };
                let mut storage = open(&world);
                let mut storage2 = ref2.as_deref().map(open);
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if i >= tasks.len() {
                        break;
                    }
                    let (ai, cx, cz) = tasks[i];
                    let pos = ChunkPos { x: cx, z: cz };
                    let Ok(Some(theirs)) = storage.load(pos) else {
                        continue;
                    };
                    let theirs2 = match storage2.as_mut() {
                        Some(s) => match s.load(pos) {
                            Ok(Some(c)) => Some(c),
                            _ => continue,
                        },
                        None => None,
                    };
                    let t0 = std::time::Instant::now();
                    let ours = generator.generate(pos);
                    let secs = t0.elapsed().as_secs_f64();
                    let (base, _) = generator.generate_proto(cx, cz);
                    let boxes: Vec<_> = starts[ai]
                        .iter()
                        .map(|s| {
                            (
                                s.pieces.iter().map(|p| p.bb).collect::<Vec<_>>(),
                                s.bounding_box(),
                            )
                        })
                        .filter(|(_, b)| {
                            b.is_some_and(|b| {
                                b.inflated(12).intersects_xz(
                                    cx * 16,
                                    cz * 16,
                                    cx * 16 + 15,
                                    cz * 16 + 15,
                                )
                            })
                        })
                        .collect();
                    let mut st = Stats {
                        chunks: 1,
                        gen_secs: secs,
                        ..Default::default()
                    };
                    let mut kind_counts = vec![(0u64, 0u64, 0u64); kinds.len()];
                    let mut chunk_bad = 0u64;
                    let kind = std::env::var("KIND").ok();
                    let (mut k_ref, mut k_ours, mut k_same) = (0u32, 0u32, 0u32);
                    for y in y0..y1 {
                        for z in 0..16usize {
                            for x in 0..16usize {
                                let (o, t) = (ours.get_block(x, y, z), theirs.get_block(x, y, z));
                                let (on, tn) = (name(o), name(t));
                                let both_air = is_air(on) && is_air(tn);
                                // Official-nondeterministic: the second official world differs here
                                // (fluid tick artefacts in either world are not counted as such).
                                let det = match &theirs2 {
                                    Some(c) => {
                                        let t2 = c.get_block(x, y, z);
                                        t2 == t
                                            || flowing_fluid(t2)
                                            || flowing_fluid(t)
                                            || (is_air(tn) && is_air(name(t2)))
                                    }
                                    None => true,
                                };
                                if !det {
                                    st.nondet += 1;
                                }
                                for (ki, k) in kinds.iter().enumerate() {
                                    let (a, b) =
                                        (tn.ends_with(k.as_str()), on.ends_with(k.as_str()));
                                    kind_counts[ki].0 += u64::from(a);
                                    kind_counts[ki].1 += u64::from(b);
                                    kind_counts[ki].2 += u64::from(a && o == t);
                                }
                                if let (Some(k), Ok(cp)) = (&kind, std::env::var("CHUNKPOS"))
                                    && cp == format!("{cx},{cz}")
                                    && (tn.ends_with(k.as_str()) != on.ends_with(k.as_str())
                                        || (o != t && tn.ends_with(k.as_str())))
                                {
                                    println!(
                                        "POS {} {} {} ref {} ours {}",
                                        cx * 16 + x as i32,
                                        y,
                                        cz * 16 + z as i32,
                                        tn,
                                        on
                                    );
                                }
                                if let Some(k) = &kind {
                                    let (a, b) =
                                        (tn.ends_with(k.as_str()), on.ends_with(k.as_str()));
                                    k_ref += u32::from(a);
                                    k_ours += u32::from(b);
                                    k_same += u32::from(a && o == t);
                                }
                                if o == t || both_air {
                                    st.blocks += 1;
                                    st.ok += 1;
                                    if det {
                                        st.det_blocks += 1;
                                        st.det_ok += 1;
                                    }
                                    if !both_air {
                                        st.union += 1;
                                        st.union_ok += 1;
                                        if det {
                                            st.det_union += 1;
                                            st.det_union_ok += 1;
                                        }
                                    }
                                    continue;
                                }
                                if flowing_fluid(t) {
                                    st.fluid_ignored += 1;
                                    continue;
                                }
                                st.blocks += 1;
                                st.union += 1;
                                if det {
                                    st.det_blocks += 1;
                                    st.det_union += 1;
                                } else if ref2.is_some() {
                                    continue;
                                }
                                chunk_bad += 1;
                                let (wx, wz) = (cx * 16 + x as i32, cz * 16 + z as i32);
                                let mut class = 3;
                                if boxes.iter().any(|(ps, _)| {
                                    ps.iter().any(|b| b.inflated(1).contains(wx, y, wz))
                                }) {
                                    class = 0;
                                } else if boxes.iter().any(|(_, b)| {
                                    b.is_some_and(|b| b.inflated(12).contains(wx, y, wz))
                                }) {
                                    class = 1;
                                } else if base.get(x, y, z) != o.0 as u16
                                    || feature_block(tn)
                                    || feature_block(on)
                                {
                                    class = 2;
                                }
                                st.class[class] += 1;
                                let (tk, ok) = if tn == on {
                                    let pr = |s: BlockState| {
                                        composter_data::blocks::properties(s).collect::<Vec<_>>()
                                    };
                                    let (pt, po) = (pr(t), pr(o));
                                    let d: Vec<String> = pt
                                        .iter()
                                        .zip(po.iter())
                                        .filter(|(a, b)| a.1 != b.1)
                                        .map(|(a, b)| format!("{}:{}->{}", a.0, a.1, b.1))
                                        .collect();
                                    (format!("{tn} [props]"), format!("{on} {}", d.join(",")))
                                } else {
                                    (tn.to_string(), on.to_string())
                                };
                                *st.pairs[class].entry((tk, ok)).or_default() += 1;
                            }
                        }
                    }
                    if kind.is_some() && (k_ref + k_ours) > 0 {
                        println!("KIND chunk {cx} {cz}: ref {k_ref} ours {k_ours} same {k_same}");
                    }
                    if !kinds.is_empty() {
                        let mut g = kind_totals.lock().unwrap();
                        for (t, c) in g.iter_mut().zip(&kind_counts) {
                            t.0 += c.0;
                            t.1 += c.1;
                            t.2 += c.2;
                        }
                    }
                    st.per_chunk.push(((cx, cz), chunk_bad));
                    if theirs2.is_some() && st.nondet == 0 {
                        // Both official worlds are identical in this chunk: every mismatch here is
                        // a deterministic difference of ours.
                        st.stable_chunks = 1;
                        st.stable_blocks = st.blocks;
                        st.stable_ok = st.ok;
                        st.stable_per_chunk.push(((cx, cz), chunk_bad));
                        for p in &st.pairs {
                            for (k, v) in p {
                                *st.stable_pairs.entry(k.clone()).or_default() += v;
                            }
                        }
                    }
                    let mut g = per_area[ai].lock().unwrap();
                    merge(&mut g, st);
                }
            });
        }
    });
    for (k, t) in kinds.iter().zip(kind_totals.into_inner().unwrap()) {
        println!("KINDSUM {k}: ref {} ours {} same {}", t.0, t.1, t.2);
    }
    let top: usize = std::env::var("TOP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8);
    let mut all = Stats::default();
    for (ar, m) in areas.iter().zip(per_area) {
        let s = m.into_inner().unwrap();
        println!(
            "area {},{}..{},{}: chunks {} all {:.4}% nonair-union {:.4}% (mismatch {}, fluid ignored {})",
            ar[0],
            ar[1],
            ar[2],
            ar[3],
            s.chunks,
            100.0 * s.ok as f64 / s.blocks.max(1) as f64,
            100.0 * s.union_ok as f64 / s.union.max(1) as f64,
            s.blocks - s.ok,
            s.fluid_ignored
        );
        if ref2.is_some() {
            println!(
                "  deterministic {:.4}% nonair-union {:.4}% (mismatch {}, official-nondeterministic {})",
                100.0 * s.det_ok as f64 / s.det_blocks.max(1) as f64,
                100.0 * s.det_union_ok as f64 / s.det_union.max(1) as f64,
                s.det_blocks - s.det_ok,
                s.nondet
            );
        }
        merge(&mut all, s);
    }
    println!(
        "TOTAL {dim} seed {seed}: chunks {} blocks {} match {} = {:.4}%; nonair-union {}/{} = {:.4}%; fluid artefacts ignored {}; {:.1} ms/chunk",
        all.chunks,
        all.blocks,
        all.ok,
        100.0 * all.ok as f64 / all.blocks.max(1) as f64,
        all.union_ok,
        all.union,
        100.0 * all.union_ok as f64 / all.union.max(1) as f64,
        all.fluid_ignored,
        1000.0 * all.gen_secs / all.chunks.max(1) as f64
    );
    if ref2.is_some() {
        println!(
            "DETERMINISTIC {dim} seed {seed}: blocks {} match {} = {:.4}%; nonair-union {}/{} = {:.4}%; official-nondeterministic positions {} (classes below count deterministic positions only)",
            all.det_blocks,
            all.det_ok,
            100.0 * all.det_ok as f64 / all.det_blocks.max(1) as f64,
            all.det_union_ok,
            all.det_union,
            100.0 * all.det_union_ok as f64 / all.det_union.max(1) as f64,
            all.nondet
        );
        println!(
            "STABLE {dim} seed {seed}: chunks {} (official worlds identical) blocks {} match {} = {:.4}%",
            all.stable_chunks,
            all.stable_blocks,
            all.stable_ok,
            100.0 * all.stable_ok as f64 / all.stable_blocks.max(1) as f64
        );
        let mut v: Vec<_> = all.stable_pairs.iter().collect();
        v.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
        for ((t, o), n) in v.iter().take(top) {
            println!("  stable {n:>9}  ref {t:<34} ours {o}");
        }
        all.stable_per_chunk.sort_by_key(|c| std::cmp::Reverse(c.1));
        for ((cx, cz), n) in all.stable_per_chunk.iter().take(top).filter(|c| c.1 > 0) {
            println!("  stable chunk {cx} {cz}: {n}");
        }
    }
    for (ci, cn) in CLASSES.iter().enumerate() {
        println!("class {cn}: {} mismatches", all.class[ci]);
        let mut v: Vec<_> = all.pairs[ci].iter().collect();
        v.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
        for ((t, o), n) in v.iter().take(top) {
            println!("  {n:>9}  ref {t:<34} ours {o}");
        }
    }
    if std::env::var("CHUNKS").is_ok() {
        all.per_chunk.sort_by_key(|c| std::cmp::Reverse(c.1));
        for ((cx, cz), n) in all.per_chunk.iter().take(30) {
            println!("chunk {cx} {cz}: {n}");
        }
    }
}

fn merge(a: &mut Stats, b: Stats) {
    a.chunks += b.chunks;
    a.blocks += b.blocks;
    a.ok += b.ok;
    a.union += b.union;
    a.union_ok += b.union_ok;
    a.fluid_ignored += b.fluid_ignored;
    a.nondet += b.nondet;
    a.det_blocks += b.det_blocks;
    a.det_ok += b.det_ok;
    a.det_union += b.det_union;
    a.det_union_ok += b.det_union_ok;
    a.stable_chunks += b.stable_chunks;
    a.stable_blocks += b.stable_blocks;
    a.stable_ok += b.stable_ok;
    for (k, v) in b.stable_pairs {
        *a.stable_pairs.entry(k).or_default() += v;
    }
    a.stable_per_chunk.extend(b.stable_per_chunk);
    a.gen_secs += b.gen_secs;
    for i in 0..4 {
        a.class[i] += b.class[i];
        for (k, v) in b.pairs[i].iter() {
            *a.pairs[i].entry(k.clone()).or_default() += v;
        }
    }
    a.per_chunk.extend(b.per_chunk);
}

/// Blocks only feature placement (ores, vegetation, trees, blobs, ...) puts in the world.
fn feature_block(n: &str) -> bool {
    n.ends_with("_ore")
        || n.ends_with("_leaves")
        || n.ends_with("_log")
        || n.ends_with("_roots")
        || n.ends_with("_sapling")
        || n.ends_with("_bush")
        || n.ends_with("_fungus")
        || n.ends_with("_mushroom")
        || n.ends_with("_vines")
        || n.ends_with("_coral")
        || n.ends_with("_coral_fan")
        || n.ends_with("_coral_block")
        || n.ends_with("_coral_wall_fan")
        || n.ends_with("flower")
        || matches!(
            n,
            "minecraft:tuff"
                | "minecraft:granite"
                | "minecraft:diorite"
                | "minecraft:andesite"
                | "minecraft:gravel"
                | "minecraft:clay"
                | "minecraft:calcite"
                | "minecraft:smooth_basalt"
                | "minecraft:amethyst_block"
                | "minecraft:budding_amethyst"
                | "minecraft:short_grass"
                | "minecraft:tall_grass"
                | "minecraft:fern"
                | "minecraft:large_fern"
                | "minecraft:snow"
                | "minecraft:ice"
                | "minecraft:packed_ice"
                | "minecraft:blue_ice"
                | "minecraft:seagrass"
                | "minecraft:tall_seagrass"
                | "minecraft:kelp"
                | "minecraft:kelp_plant"
                | "minecraft:moss_block"
                | "minecraft:moss_carpet"
                | "minecraft:glow_lichen"
                | "minecraft:pointed_dripstone"
                | "minecraft:dripstone_block"
                | "minecraft:cave_vines"
                | "minecraft:cave_vines_plant"
                | "minecraft:azalea"
                | "minecraft:flowering_azalea"
                | "minecraft:big_dripleaf"
                | "minecraft:big_dripleaf_stem"
                | "minecraft:small_dripleaf"
                | "minecraft:rooted_dirt"
                | "minecraft:hanging_roots"
                | "minecraft:spore_blossom"
                | "minecraft:cobweb"
                | "minecraft:vine"
                | "minecraft:pumpkin"
                | "minecraft:melon"
                | "minecraft:sugar_cane"
                | "minecraft:cactus"
                | "minecraft:bamboo"
                | "minecraft:dead_bush"
                | "minecraft:lily_pad"
                | "minecraft:sea_pickle"
                | "minecraft:glowstone"
                | "minecraft:magma_block"
                | "minecraft:basalt"
                | "minecraft:blackstone"
                | "minecraft:nether_quartz_ore"
                | "minecraft:nether_sprouts"
                | "minecraft:warped_wart_block"
                | "minecraft:nether_wart_block"
                | "minecraft:shroomlight"
                | "minecraft:weeping_vines"
                | "minecraft:weeping_vines_plant"
                | "minecraft:twisting_vines"
                | "minecraft:twisting_vines_plant"
                | "minecraft:fire"
                | "minecraft:soul_fire"
                | "minecraft:mossy_cobblestone"
                | "minecraft:sculk"
                | "minecraft:sculk_vein"
                | "minecraft:sculk_catalyst"
                | "minecraft:sculk_shrieker"
                | "minecraft:sculk_sensor"
                | "minecraft:chorus_plant"
                | "minecraft:chorus_flower"
                | "minecraft:obsidian"
                | "minecraft:iron_bars"
                | "minecraft:lava"
                | "minecraft:water"
        )
}
