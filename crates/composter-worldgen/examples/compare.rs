//! `compare <world_dir> <seed> <min_cx> <min_cz> <max_cx> <max_cz> [dimension]`: generates chunks
//! with the vanilla generator and compares blocks and biomes with the region files of a world
//! made by the official server.
use std::collections::HashMap;
use std::time::Instant;

use composter_anvil::AnvilStorage;
use composter_world::{BlockState, ChunkGenerator, ChunkPos, ChunkStorage};
use composter_worldgen::vanilla::generator::VanillaGenerator;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let world = &a[0];
    let seed: i64 = a[1].parse().unwrap();
    let (x0, z0, x1, z1): (i32, i32, i32, i32) = (
        a[2].parse().unwrap(),
        a[3].parse().unwrap(),
        a[4].parse().unwrap(),
        a[5].parse().unwrap(),
    );
    let dim = a.get(6).map(String::as_str).unwrap_or("overworld");
    let mut storage = if dim == "overworld" {
        AnvilStorage::open(world).unwrap()
    } else {
        AnvilStorage::open_dimension(world, &format!("minecraft:{dim}")).unwrap()
    };
    if std::env::var("NOSTRUCT").is_err() {
        composter_worldgen::vanilla::structure::template::configure_dev_default();
    }
    let generator = VanillaGenerator::new(dim, seed);
    if std::env::var("UNPARSED").is_ok() {
        let mut by: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for (id, ty) in generator.unparsed_features() {
            by.entry(ty).or_default().push(id);
        }
        for (ty, ids) in by {
            println!("{ty}: {}", ids.join(" "));
        }
    }
    let (mut chunks, mut blocks, mut ok_blocks, mut bio, mut ok_bio) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut exact_chunks = 0u64;
    let mut hist: HashMap<(u32, u32), u64> = HashMap::new();
    let mut gen_time = 0.0;
    // ENTS=1: structure entities (ref stored / ours generated / same).
    let (mut ent_ref, mut ent_ours, mut ent_same, mut ent_close) = (0u64, 0u64, 0u64, 0u64);
    // BOX=x0,z0,x1,z1 KINDS=a,b,..: the blocks inside the column box whose name (either side) contains
    // one of the KINDS, e.g. the blocks one structure places; counts how many match.
    let (mut box_total, mut box_ok) = (0u64, 0u64);
    let box_cols: Option<Vec<i32>> = std::env::var("BOX")
        .ok()
        .map(|v| v.split(',').map(|x| x.parse().unwrap()).collect());
    let box_kinds: Vec<String> = std::env::var("KINDS")
        .map(|v| v.split(',').map(str::to_string).collect())
        .unwrap_or_default();
    for cz in z0..=z1 {
        for cx in x0..=x1 {
            let pos = ChunkPos { x: cx, z: cz };
            let Ok(Some(theirs)) = storage.load(pos) else {
                continue;
            };
            let t = Instant::now();
            let ours = generator.generate(pos);
            gen_time += t.elapsed().as_secs_f64();
            chunks += 1;
            let mut chunk_ok = true;
            if let Ok(d) = std::env::var("MAP") {
                let v: Vec<i32> = d.split(',').map(|x| x.parse().unwrap()).collect();
                if v[0] == cx && v[1] == cz {
                    for y in v[2]..=v[3] {
                        println!("y={y}");
                        for z in 0..16usize {
                            let mut line = String::new();
                            for x in 0..16usize {
                                let nm = |s: BlockState| {
                                    composter_data::blocks::block_id(s)
                                        .and_then(composter_data::blocks::block_name)
                                        .unwrap_or("?")
                                };
                                let (o, t) =
                                    (nm(ours.get_block(x, y, z)), nm(theirs.get_block(x, y, z)));
                                let c = |n: &str| {
                                    if n.ends_with("mangrove_leaves") {
                                        1
                                    } else if n.ends_with("mangrove_log") {
                                        2
                                    } else if n.ends_with("mangrove_roots") {
                                        3
                                    } else {
                                        0
                                    }
                                };
                                line.push(match (c(t), c(o)) {
                                    (0, 0) => '.',
                                    (1, 1) => 'L',
                                    (1, 0) => 'l',
                                    (0, 1) => 'o',
                                    (2, 2) => 'T',
                                    (2, _) => 't',
                                    (_, 2) => 'x',
                                    (3, 3) => 'R',
                                    (3, _) => 'r',
                                    (_, 3) => 'q',
                                    _ => '?',
                                });
                            }
                            println!("{line}");
                        }
                    }
                }
            }
            if std::env::var("STRIPS").is_ok() {
                // Mismatches per border region of the chunk: W E N S NW NE SW SE (strips 7 blocks wide).
                let mut counts = [0u32; 8];
                let reg = |c: usize| -> (i32, i32) {
                    if c < 7 {
                        (-1, 0)
                    } else if c > 8 {
                        (1, 0)
                    } else {
                        (0, 0)
                    }
                };
                let _ = reg;
                let zone = |v: usize| -> i32 {
                    if v < 7 {
                        -1
                    } else if v > 8 {
                        1
                    } else {
                        0
                    }
                };
                for y in 0..128 {
                    for z in 0..16usize {
                        for x in 0..16usize {
                            let (o, t) = (ours.get_block(x, y, z), theirs.get_block(x, y, z));
                            if o == t || (o.is_air() && t.is_air()) {
                                continue;
                            }
                            let (zx, zz) = (zone(x), zone(z));
                            let idx = match (zx, zz) {
                                (-1, 0) => 0,
                                (1, 0) => 1,
                                (0, -1) => 2,
                                (0, 1) => 3,
                                (-1, -1) => 4,
                                (1, -1) => 5,
                                (-1, 1) => 6,
                                (1, 1) => 7,
                                _ => continue,
                            };
                            counts[idx] += 1;
                        }
                    }
                }
                println!(
                    "STRIP {cx} {cz} {}",
                    counts
                        .iter()
                        .map(|c| c.to_string())
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
            if let Ok(d) = std::env::var("SLICE") {
                // SLICE=cx,cz,local_z,y0,y1: ref | ours, d = dripstone block, p = pointed, . = same other, # differs
                let v: Vec<i32> = d.split(',').map(|x| x.parse().unwrap()).collect();
                if v[0] == cx && v[1] == cz {
                    for y in (v[3]..=v[4]).rev() {
                        let (mut a, mut b) = (String::new(), String::new());
                        for x in 0..16usize {
                            let ch = |s: BlockState| {
                                let n = composter_data::blocks::block_id(s)
                                    .and_then(composter_data::blocks::block_name)
                                    .unwrap_or("?");
                                if n.ends_with("dripstone_block") {
                                    'd'
                                } else if n.ends_with("pointed_dripstone") {
                                    'p'
                                } else if n == "minecraft:sulfur" {
                                    's'
                                } else if n == "minecraft:cinnabar" {
                                    'c'
                                } else if n == "minecraft:sulfur_spike" {
                                    'k'
                                } else if n == "minecraft:potent_sulfur" {
                                    'P'
                                } else if n == "minecraft:tuff" {
                                    't'
                                } else if n == "minecraft:water" {
                                    'w'
                                } else if s.is_air() {
                                    ' '
                                } else {
                                    '.'
                                }
                            };
                            a.push(ch(theirs.get_block(x, y, v[2] as usize)));
                            b.push(ch(ours.get_block(x, y, v[2] as usize)));
                        }
                        println!("{y:4} {a} | {b}");
                    }
                }
            }
            if let Ok(d) = std::env::var("DIFFLIST") {
                let v: Vec<i32> = d.split(",").map(|x| x.parse().unwrap()).collect();
                if v[0] == cx && v[1] == cz {
                    for y in v[2]..=v[3] {
                        for z in 0..16 {
                            for x in 0..16 {
                                let (o, t) = (ours.get_block(x, y, z), theirs.get_block(x, y, z));
                                if o != t {
                                    let desc = |s: BlockState| {
                                        let n = composter_data::blocks::name(s).unwrap_or("?");
                                        let p: Vec<String> = composter_data::blocks::properties(s)
                                            .map(|(k, v)| format!("{k}={v}"))
                                            .collect();
                                        format!("{n}[{}]", p.join(","))
                                    };
                                    println!(
                                        "{} {} {}: ref {} ours {}",
                                        cx * 16 + x as i32,
                                        y,
                                        cz * 16 + z as i32,
                                        desc(t),
                                        desc(o)
                                    );
                                }
                            }
                        }
                    }
                }
            }
            if let Ok(d) = std::env::var("GREPDIFF") {
                let pats: Vec<&str> = d.split(',').collect();
                for y in -64..320 {
                    for z in 0..16 {
                        for x in 0..16 {
                            let (o, t) = (ours.get_block(x, y, z), theirs.get_block(x, y, z));
                            if o != t {
                                let desc = |s: BlockState| {
                                    let n = composter_data::blocks::name(s).unwrap_or("?");
                                    let p: Vec<String> = composter_data::blocks::properties(s)
                                        .map(|(k, v)| format!("{k}={v}"))
                                        .collect();
                                    format!("{n}[{}]", p.join(","))
                                };
                                let (ds, dt) = (desc(o), desc(t));
                                if pats.iter().any(|p| ds.contains(p) || dt.contains(p)) {
                                    println!(
                                        "{} {} {}: ref {} ours {}",
                                        cx * 16 + x as i32,
                                        y,
                                        cz * 16 + z as i32,
                                        dt,
                                        ds
                                    );
                                }
                            }
                        }
                    }
                }
            }
            if let Ok(d) = std::env::var("LIST") {
                let v: Vec<i32> = d.split(',').map(|x| x.parse().unwrap()).collect();
                if v[0] == cx && v[1] == cz {
                    for y in -64..320 {
                        for z in 0..16 {
                            for x in 0..16 {
                                let nm = |s: BlockState| {
                                    composter_data::blocks::block_id(s)
                                        .and_then(composter_data::blocks::block_name)
                                        .unwrap_or("?")
                                };
                                let (o, t) = (ours.get_block(x, y, z), theirs.get_block(x, y, z));
                                let (on, tn) = (nm(o), nm(t));
                                if (on.contains("mangrove") || tn.contains("mangrove"))
                                    && !on.ends_with("_leaves")
                                {
                                    println!(
                                        "{} {} {}: ref {} ours {}{}",
                                        cx * 16 + x as i32,
                                        y,
                                        cz * 16 + z as i32,
                                        tn,
                                        on,
                                        if o == t { "" } else { " <<" }
                                    );
                                }
                            }
                        }
                    }
                }
            }
            if std::env::var("LOGS").is_ok() {
                let (mut a, mut b, mut both) = (0, 0, 0);
                let (mut la, mut lb) = (0, 0);
                for y in -64..320 {
                    for z in 0..16 {
                        for x in 0..16 {
                            let nm = |s: BlockState| {
                                composter_data::blocks::block_id(s)
                                    .and_then(composter_data::blocks::block_name)
                                    .unwrap_or("?")
                            };
                            let (o, t) =
                                (nm(ours.get_block(x, y, z)), nm(theirs.get_block(x, y, z)));
                            if t == "minecraft:mangrove_log" {
                                a += 1;
                            }
                            if o == "minecraft:mangrove_log" {
                                b += 1;
                            }
                            if t == "minecraft:mangrove_log" && o == t {
                                both += 1;
                            }
                            if t == "minecraft:mangrove_leaves" {
                                la += 1;
                            }
                            if o == "minecraft:mangrove_leaves" {
                                lb += 1;
                            }
                        }
                    }
                }
                println!(
                    "chunk {cx} {cz}: logs ref {a} ours {b} same {both}; leaves ref {la} ours {lb}"
                );
            }
            if let Ok(d) = std::env::var("DUMP") {
                let v: Vec<i32> = d.split(',').map(|x| x.parse().unwrap()).collect();
                if v[0].div_euclid(16) == cx && v[1].div_euclid(16) == cz {
                    let (lx, lz) = (v[0].rem_euclid(16), v[1].rem_euclid(16));
                    for y in v[2]..=v[3] {
                        let (o, t) = (
                            ours.get_block(lx as usize, y, lz as usize),
                            theirs.get_block(lx as usize, y, lz as usize),
                        );
                        let nm = |s: BlockState| {
                            composter_data::blocks::block_id(s)
                                .and_then(composter_data::blocks::block_name)
                                .unwrap_or("?")
                        };
                        let pr = |s: BlockState| {
                            composter_data::blocks::properties(s)
                                .map(|(k, v)| format!("{k}={v}"))
                                .collect::<Vec<_>>()
                                .join(",")
                        };
                        println!(
                            "y{y} ref {} [{}] ours {} [{}]{}",
                            nm(t),
                            pr(t),
                            nm(o),
                            pr(o),
                            if o == t { "" } else { "  <<" }
                        );
                    }
                }
            }
            for y in -64..320 {
                for z in 0..16 {
                    for x in 0..16 {
                        let (o, t) = (ours.get_block(x, y, z), theirs.get_block(x, y, z));
                        blocks += 1;
                        if o == t || (o.is_air() && t.is_air()) {
                            ok_blocks += 1;
                        } else {
                            chunk_ok = false;
                            *hist.entry((t.0, o.0)).or_default() += 1;
                        }
                    }
                }
                if y % 4 == 0 && (dim == "overworld" || (0..256).contains(&y)) {
                    for qz in 0..4 {
                        for qx in 0..4 {
                            bio += 1;
                            if ours.biome_at(qx * 4, y, qz * 4)
                                == theirs.biome_at(qx * 4, y, qz * 4)
                            {
                                ok_bio += 1;
                            }
                        }
                    }
                }
            }
            if let Some(b) = &box_cols {
                for y in -64..320 {
                    for z in 0..16usize {
                        for x in 0..16usize {
                            let (wx, wz) = (cx * 16 + x as i32, cz * 16 + z as i32);
                            if wx < b[0] || wz < b[1] || wx > b[2] || wz > b[3] {
                                continue;
                            }
                            let (o, t) = (ours.get_block(x, y, z), theirs.get_block(x, y, z));
                            let (on, tn) = (
                                composter_data::blocks::name(o).unwrap_or("?"),
                                composter_data::blocks::name(t).unwrap_or("?"),
                            );
                            if box_kinds
                                .iter()
                                .any(|k| on.contains(k.as_str()) || tn.contains(k.as_str()))
                            {
                                box_total += 1;
                                if o == t {
                                    box_ok += 1;
                                } else if std::env::var("BOXDIFF").is_ok() {
                                    println!("BOX {wx} {y} {wz}: ref {tn} ours {on}");
                                }
                            }
                        }
                    }
                }
            }
            if std::env::var("ENTS").is_ok() {
                // The entities structures spawn, in the official chunk (stored) and ours (generated).
                const KINDS: [&str; 14] = [
                    "minecraft:zombie_nautilus",
                    "minecraft:drowned",
                    "minecraft:elder_guardian",
                    "minecraft:shulker",
                    "minecraft:item_frame",
                    "minecraft:witch",
                    "minecraft:cat",
                    "minecraft:chest_minecart",
                    "minecraft:evoker",
                    "minecraft:vindicator",
                    "minecraft:allay",
                    "minecraft:villager",
                    "minecraft:zombie_villager",
                    "minecraft:iron_golem",
                ];
                let key = |e: &composter_world::EntityRecord| {
                    (
                        format!(
                            "{}{}",
                            e.id,
                            e.common
                                .extra
                                .get_str("variant")
                                .map(|v| format!(" ({v})"))
                                .unwrap_or_default()
                        ),
                        e.position,
                        match e.common.extra.get("LootTableSeed") {
                            Some(composter_nbt::Tag::Long(v)) => *v,
                            _ => 0,
                        },
                    )
                };
                let mut r: Vec<(String, [f64; 3], i64)> = theirs
                    .entities
                    .iter()
                    .filter(|e| KINDS.contains(&e.id.as_str()))
                    .map(key)
                    .collect();
                let mut o: Vec<(String, [f64; 3], i64)> = ours
                    .generated_entities
                    .iter()
                    .map(composter_anvil::entity_from_nbt)
                    .filter(|e| KINDS.contains(&e.id.as_str()))
                    .map(|e| key(&e))
                    .collect();
                r.sort_by(|a, b| a.partial_cmp(b).unwrap());
                o.sort_by(|a, b| a.partial_cmp(b).unwrap());
                // Official entities were ticked after generation (mobs wander), so also count a
                // greedy match of the same kind within NEAR blocks (default 12).
                let near: f64 = std::env::var("NEAR")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(12.0);
                let dist = |a: &[f64; 3], b: &[f64; 3]| {
                    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
                };
                let mut used = vec![false; o.len()];
                let (mut same, mut close) = (0usize, 0usize);
                for (id, p, _) in &r {
                    let best = (0..o.len())
                        .filter(|&i| !used[i] && o[i].0 == *id)
                        .map(|i| (i, dist(p, &o[i].1)))
                        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
                    if let Some((i, d)) = best
                        && d <= near
                    {
                        used[i] = true;
                        close += 1;
                        if d < 1e-6 {
                            same += 1;
                        }
                    }
                }
                ent_ref += r.len() as u64;
                ent_ours += o.len() as u64;
                ent_same += same as u64;
                ent_close += close as u64;
                if std::env::var("ENTS").as_deref() == Ok("2")
                    || r.len() != o.len()
                    || close != r.len()
                {
                    println!(
                        "ENT chunk {cx} {cz}: ref {} ours {} same {same} within {near}: {close}",
                        r.len(),
                        o.len()
                    );
                    for (id, p, seed) in &r {
                        println!(
                            "  ref:  {id} {:.2} {:.2} {:.2} loot seed {seed}",
                            p[0], p[1], p[2]
                        );
                    }
                    for (id, p, seed) in &o {
                        println!(
                            "  ours: {id} {:.2} {:.2} {:.2} loot seed {seed}",
                            p[0], p[1], p[2]
                        );
                    }
                }
            }
            if chunk_ok {
                exact_chunks += 1;
            }
            if std::env::var("PERCHUNK").is_ok() {
                let mut n = 0;
                for y in -64..320 {
                    for z in 0..16 {
                        for x in 0..16 {
                            let (o, t) = (ours.get_block(x, y, z), theirs.get_block(x, y, z));
                            if o != t && !(o.is_air() && t.is_air()) {
                                n += 1;
                            }
                        }
                    }
                }
                println!("chunk {cx} {cz}: {n} mismatches");
            }
        }
    }
    if box_cols.is_some() {
        println!(
            "box blocks of {box_kinds:?}: {box_ok}/{box_total} = {:.4}%",
            100.0 * box_ok as f64 / box_total.max(1) as f64
        );
    }
    if std::env::var("ENTS").is_ok() {
        println!(
            "structure entities: ref {ent_ref} ours {ent_ours} identical position {ent_same} matched within NEAR {ent_close}"
        );
    }
    println!(
        "chunks {chunks} exact {exact_chunks}; blocks {ok_blocks}/{blocks} = {:.4}%; biomes {ok_bio}/{bio} = {:.4}%; {:.1} ms/chunk",
        100.0 * ok_blocks as f64 / blocks.max(1) as f64,
        100.0 * ok_bio as f64 / bio.max(1) as f64,
        1000.0 * gen_time / chunks.max(1) as f64,
    );
    let name = |s: u32| {
        composter_data::blocks::block_id(BlockState(s))
            .and_then(composter_data::blocks::block_name)
            .unwrap_or("?")
    };
    // Blocks that only feature placement (ores, blobs, disks, geodes, vegetation, trees, ...) puts there.
    let feature = |n: &str| {
        n.ends_with("_ore")
            || n.ends_with("_leaves")
            || n.ends_with("_log")
            || matches!(
                n,
                "minecraft:tuff"
                    | "minecraft:granite"
                    | "minecraft:diorite"
                    | "minecraft:andesite"
                    | "minecraft:gravel"
                    | "minecraft:clay"
                    | "minecraft:sand"
                    | "minecraft:dirt"
                    | "minecraft:calcite"
                    | "minecraft:smooth_basalt"
                    | "minecraft:amethyst_block"
                    | "minecraft:budding_amethyst"
                    | "minecraft:short_grass"
                    | "minecraft:tall_grass"
                    | "minecraft:fern"
                    | "minecraft:snow"
                    | "minecraft:ice"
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
                    | "minecraft:small_dripleaf"
                    | "minecraft:rooted_dirt"
                    | "minecraft:hanging_roots"
                    | "minecraft:spore_blossom"
                    | "minecraft:cobweb"
                    | "minecraft:vine"
                    | "minecraft:pumpkin"
                    | "minecraft:sugar_cane"
                    | "minecraft:dandelion"
                    | "minecraft:poppy"
                    | "minecraft:azure_bluet"
                    | "minecraft:cornflower"
                    | "minecraft:oxeye_daisy"
                    | "minecraft:lily_of_the_valley"
                    | "minecraft:sweet_berry_bush"
                    | "minecraft:red_mushroom"
                    | "minecraft:brown_mushroom"
                    | "minecraft:lava"
                    | "minecraft:water"
                    | "minecraft:mossy_cobblestone"
            )
    };
    let mut total_explained = 0u64;
    let mut total_unexplained = 0u64;
    let mut v: Vec<_> = hist.into_iter().collect();
    v.sort_by_key(|b| std::cmp::Reverse(b.1));
    let mut unexplained = Vec::new();
    for ((t, o), n) in &v {
        if feature(name(*t)) || feature(name(*o)) {
            total_explained += n;
        } else {
            total_unexplained += n;
            unexplained.push(((*t, *o), *n));
        }
    }
    println!(
        "mismatches: {total_explained} involve feature-placed blocks, {total_unexplained} do not"
    );
    let top: usize = std::env::var("TOP")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(12);
    println!("-- top mismatches by block (state detail dropped)");
    let mut agg: HashMap<(&str, &str), u64> = HashMap::new();
    for ((t, o), n) in &v {
        *agg.entry((name(*t), name(*o))).or_default() += n;
    }
    let mut agg: Vec<_> = agg.into_iter().collect();
    agg.sort_by_key(|b| std::cmp::Reverse(b.1));
    for ((t, o), n) in agg.iter().take(top) {
        println!("{n:>9}  ref {t:<32} ours {o}");
    }
    println!("-- top mismatches not explained by features");
    for ((t, o), n) in unexplained.iter().take(25) {
        println!("{n:>9}  ref {:<28} ours {}", name(*t), name(*o));
    }
}
