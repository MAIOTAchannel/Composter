//! The hook must run before placement, terrain adaptation and neighbour references, even
//! for candidates found in a spawn probe before plugin startup.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use composter_world::{ChunkGenerator, Dimension, StructureHooks, StructureSite};
use composter_worldgen::vanilla::generator::VanillaGenerator;
use composter_worldgen::vanilla::structure::template;

struct Veto {
    id: String,
    origin: (i32, i32),
    calls: AtomicUsize,
}

impl StructureHooks for Veto {
    fn allow_spawn(&self, site: StructureSite<'_>) -> bool {
        assert_eq!(site.dimension, Dimension::Overworld);
        if site.id != self.id || site.chunk != self.origin {
            return true;
        }
        assert!((0..3).all(|i| site.bounds[i] <= site.bounds[i + 3]));
        self.calls.fetch_add(1, Ordering::Relaxed);
        false
    }
}

#[test]
fn one_veto_removes_the_start_from_every_referencing_chunk() {
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    let g = VanillaGenerator::new("overworld", 1234567890123);
    let before = g.starts_in_window(-16, -16, 16, 16);
    let target = before
        .iter()
        .find(|s| {
            s.bounding_box()
                .is_some_and(|bb| (bb.min_x >> 4, bb.min_z >> 4) != (bb.max_x >> 4, bb.max_z >> 4))
        })
        .expect("a multi-chunk structure");
    let bb = target.bounding_box().unwrap();
    let corners = [
        (bb.min_x >> 4, bb.min_z >> 4),
        (bb.max_x >> 4, bb.max_z >> 4),
    ];
    let present = |x, z| {
        g.starts_in_chunk(x, z)
            .iter()
            .any(|s| s.id == target.id && s.chunk == target.chunk)
    };
    for (x, z) in corners {
        assert!(present(x, z));
    }
    let veto = Arc::new(Veto {
        id: target.id.clone(),
        origin: target.chunk,
        calls: AtomicUsize::new(0),
    });
    g.install_structure_hooks(Dimension::Overworld, veto.clone());
    std::thread::scope(|scope| {
        for (x, z) in corners {
            scope.spawn(move || assert!(!present(x, z)));
        }
    });
    let after = g.starts_in_window(-16, -16, 16, 16);
    assert_eq!(after.len() + 1, before.len());
    assert!(
        after
            .iter()
            .all(|s| s.id != target.id || s.chunk != target.chunk)
    );
    assert_eq!(veto.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn nether_structure_biomes_above_the_noise_ceiling_are_independent() {
    use composter_worldgen::vanilla::biome::biome_id;
    struct Marker;

    impl StructureHooks for Marker {
        fn allow_spawn(&self, _: StructureSite<'_>) -> bool { true }
        fn observes_generation(&self) -> bool { true }
        fn transform(
            &self, site: StructureSite<'_>, command: bool, _: &mut [composter_world::StructureWrite],
            _: &mut [composter_nbt::Compound], region: composter_world::StructureRegion<'_>,
        ) -> Vec<usize> {
            if site.id == "minecraft:fortress" {
                assert!(!command);
                assert_eq!(region.min_y, 0);
                assert_eq!(region.biomes.len(), 64 * 16);
                region.biomes[31 * 16] = biome_id("plains").unwrap();
                region.biomes[63 * 16] = biome_id("desert").unwrap();
            }
            Vec::new()
        }
    }
    // The generator captures template availability at construction. Do not rely on
    // another test winning the process-wide initialization race.
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    let g = VanillaGenerator::new("the_nether", 1234567890123);
    g.install_structure_hooks(Dimension::Nether, Arc::new(Marker));
    let (x, z) = g.locate_structure("minecraft:fortress", 0, 0, 100)
        .expect("a fortress in the fixed Nether reference world");
    let chunk = g.generate(composter_world::ChunkPos { x: x >> 4, z: z >> 4 });
    assert_eq!(chunk.biome_at(0, 127, 0), Some("minecraft:plains"));
    assert_eq!(chunk.biome_at(0, 128, 0), chunk.biome_at(0, 251, 0));
    assert_ne!(chunk.biome_at(0, 128, 0), Some("minecraft:plains"));
    assert_eq!(chunk.biome_at(0, 255, 0), Some("minecraft:desert"));
}

struct Gold {
    natural: AtomicUsize,
    commands: AtomicUsize,
}

impl StructureHooks for Gold {
    fn allow_spawn(&self, _site: StructureSite<'_>) -> bool {
        true
    }
    fn observes_generation(&self) -> bool {
        true
    }
    fn transform(
        &self,
        site: StructureSite<'_>,
        command: bool,
        blocks: &mut [composter_world::StructureWrite],
        entities: &mut [composter_nbt::Compound],
        region: composter_world::StructureRegion<'_>,
    ) -> Vec<usize> {
        if !site.id.ends_with("village_plains") {
            return Vec::new();
        }
        if command {
            &self.commands
        } else {
            &self.natural
        }
        .fetch_add(1, Ordering::Relaxed);
        let gold = composter_worldgen::vanilla::settings::named_state("minecraft:gold_block");
        for block in blocks {
            let (x, y, z) = block.pos;
            if (x >> 4, z >> 4) == site.chunk {
                let i = (((y - region.min_y) * 16 + (z & 15)) * 16 + (x & 15)) as usize;
                assert_eq!(region.states[i], block.previous);
            }
            block.state = gold;
        }
        // A second edit beyond the structure's own footprint, at the top edge of the chunk.
        let marker = region.states.len() - 17;
        let top = region.biomes.len() - 1;
        assert_eq!(region.biomes.len(), region.states.len() / 64);
        if command {
            // The command reads a live modified chunk, never the climate prediction.
            assert_eq!(region.biome_names[region.biomes[top] as usize], "minecraft:the_void");
        }
        region.biomes[top] = composter_worldgen::vanilla::biome::biome_id("badlands").unwrap();
        region.biomes[top - 1] = u16::MAX; // An invalid callback result must never escape.
        region.states[marker] = composter_worldgen::vanilla::settings::named_state("minecraft:emerald_block");
        // Marker 2 is a real container with plugin metadata. A stale template
        // coordinate, a mismatched material and an invalid offset must not escape.
        let barrel = composter_worldgen::vanilla::settings::named_state("minecraft:barrel");
        region.states[marker - 1] = barrel;
        let tile = composter_nbt::Compound::new().with("id", "minecraft:barrel")
            .with("x", i32::MIN).with("CustomName", "Books");
        region.tiles.insert(marker - 1, tile.clone());
        region.tiles.insert(marker, tile.clone());
        region.tiles.insert(region.states.len(), tile);
        let target = composter_world::ChunkPos { x: site.chunk.0, z: site.chunk.1 };
        let animal = composter_nbt::Compound::new().with("id", "minecraft:chicken")
            .with("variant", "minecraft:cold").with("CustomName", "Garden")
            .with("Pos", composter_nbt::Tag::List(vec![
                composter_nbt::Tag::Double(f64::from(target.x * 16) + 2.5),
                composter_nbt::Tag::Double(70.0),
                composter_nbt::Tag::Double(f64::from(target.z * 16) + 2.5),
            ]));
        for _ in 0..2 {
            region.additions.push(composter_world::TemplateMob::new(animal.clone(), target, -64, 384).unwrap());
        }
        (0..entities.len()).collect()
    }
}

#[test]
fn a_transformer_changes_natural_chunks_and_each_place_command() {
    use composter_world::{PlaceRequest, PlaceWorld};
    use composter_worldgen::vanilla::settings::named_state;
    if !template::configure_dev_default() {
        eprintln!("skipped: no vanilla jar for the structure templates");
        return;
    }
    struct Ground;
    impl PlaceWorld for Ground {
        fn is_loaded(&self, _x: i32, _z: i32) -> bool {
            true
        }
        fn biome(&self, x: i32, y: i32, z: i32) -> Option<&str> {
            assert_eq!((x | y | z) & 3, 0);
            Some("minecraft:the_void")
        }
        fn block(&self, _x: i32, y: i32, _z: i32) -> Option<u32> {
            Some(if y < 64 {
                named_state("minecraft:dirt").into()
            } else {
                0
            })
        }
    }
    let g = VanillaGenerator::new("overworld", 1234567890123);
    let plugin = Arc::new(Gold {
        natural: AtomicUsize::new(0),
        commands: AtomicUsize::new(0),
    });
    g.install_structure_hooks(Dimension::Overworld, plugin.clone());
    let id = "minecraft:village_plains";
    let (x, z) = g.locate_structure(id, 0, 0, 100).unwrap();
    let gold = named_state("minecraft:gold_block");
    let (chunk, grid, tiles, fresh) = g.generate_decorated_full(x >> 4, z >> 4);
    let garden: Vec<_> = fresh.iter().filter(|e| e.get_str("CustomName") == Some("Garden")).collect();
    assert_eq!(garden.len(), 2);
    assert_ne!(garden[0].get("UUID"), garden[1].get("UUID"));
    assert_eq!(garden[0].get_str("variant"), Some("minecraft:cold"));
    assert!(!composter_anvil::entity_from_nbt(garden[0]).is_unknown());
    assert_eq!(grid.last().copied(), composter_worldgen::vanilla::biome::biome_id("badlands"));
    assert!(!grid.contains(&u16::MAX));
    let count = plugin.natural.load(Ordering::Relaxed);
    let stored = g.generate(composter_world::ChunkPos { x: x >> 4, z: z >> 4 });
    assert_eq!(stored.generated_entities, fresh, "cache replay changes neither count nor UUID");
    assert_eq!(stored.biome_at(12, 316, 12), Some("minecraft:badlands"));
    assert_eq!(stored.biome_at(15, 319, 15), Some("minecraft:badlands"));
    assert_eq!(plugin.natural.load(Ordering::Relaxed), count);
    let barrel = named_state("minecraft:barrel");
    let at = ((x & !15) + 14, 319, (z & !15) + 14);
    assert_eq!(chunk.get(14, 319, 14), barrel);
    assert_eq!(tiles[&at].get_str("CustomName"), Some("Books"));
    assert_eq!(tiles[&at].get_i32("x"), Some(at.0));
    assert!(!tiles.contains_key(&(at.0 + 1, at.1, at.2)));
    assert!(plugin.natural.load(Ordering::Relaxed) > 0);
    let marker = named_state("minecraft:emerald_block");
    assert_eq!(chunk.get(15, 319, 14), marker);
    assert!((-64..320).any(|y| (0..16).any(|x| (0..16).any(|z| chunk.get(x, y, z) == gold))));
    let request = PlaceRequest::Structure { id: id.to_owned() };
    for _ in 0..2 {
        let count = plugin.commands.load(Ordering::Relaxed);
        let out = g.place(&request, (x, 64, z), 11, &Ground).unwrap();
        assert!(plugin.commands.load(Ordering::Relaxed) > count);
        assert!(out.blocks.len() > 500);
        assert_eq!(out.template_mobs.len(), 2 * (plugin.commands.load(Ordering::Relaxed) - count));
        assert!(out.template_mobs.iter().all(|mob| mob.data().get("UUID").is_none()));
        assert!(out.biomes.contains(&(((x & !15) + 12, 316, (z & !15) + 12), "minecraft:badlands".into())));
        assert!(out.biomes.iter().all(|((x, y, z), name)| {
            (x & 15, *y, z & 15) == (12, 316, 12) && name == "minecraft:badlands"
        }));
        assert!(out.blocks.iter().any(|(_, state)| *state == u32::from(gold)));
        assert!(out.blocks.contains(&(((x & !15) + 15, 319, (z & !15) + 14), u32::from(marker))));
        assert!(out.blocks.iter().all(|&((x, y, z), state)| {
            state == u32::from(gold)
                || ((x & 15, y, z & 15) == (15, 319, 14) && state == u32::from(marker))
                || ((x & 15, y, z & 15) == (14, 319, 14) && state == u32::from(barrel))
        }));
        assert!(out.block_entities.iter().any(|(pos, _)| *pos == at));
        assert!(out.block_entities.iter().all(|((x, y, z), nbt)| {
            (x & 15, *y, z & 15) == (14, 319, 14)
                && nbt.get_str("id") == Some("minecraft:barrel")
                && nbt.get_str("CustomName") == Some("Books")
                && nbt.get_i32("x") == Some(*x)
                && nbt.get_i32("z") == Some(*z)
        }));
    }
}
