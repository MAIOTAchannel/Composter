//! Natural spawn tables of the Java 26.3 biomes (`data/biome_spawns.tsv`, produced by
//! `docs/parity/game/gen_biome_spawns.py` from the biome definitions) and the mob categories.

use std::collections::HashMap;
use std::sync::OnceLock;

/// `MobCategory` (the spawning ones; `misc` never spawns naturally).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Monster,
    Creature,
    Ambient,
    Axolotls,
    UndergroundWaterCreature,
    WaterCreature,
    WaterAmbient,
}

impl Category {
    pub const ALL: [Category; 7] = [
        Category::Monster,
        Category::Creature,
        Category::Ambient,
        Category::Axolotls,
        Category::UndergroundWaterCreature,
        Category::WaterCreature,
        Category::WaterAmbient,
    ];

    pub fn from_name(name: &str) -> Option<Category> {
        Some(match name {
            "monster" => Category::Monster,
            "creature" => Category::Creature,
            "ambient" => Category::Ambient,
            "axolotls" => Category::Axolotls,
            "underground_water_creature" => Category::UndergroundWaterCreature,
            "water_creature" => Category::WaterCreature,
            "water_ambient" => Category::WaterAmbient,
            _ => return None,
        })
    }

    /// `MobCategory.getMaxInstancesPerChunk`.
    pub const fn max_per_chunk(self) -> u32 {
        match self {
            Category::Monster => 70,
            Category::Creature => 10,
            Category::Ambient => 15,
            Category::Axolotls | Category::UndergroundWaterCreature | Category::WaterCreature => 5,
            Category::WaterAmbient => 20,
        }
    }

    /// `MobCategory.isFriendly`: everything but monsters still spawns on peaceful.
    pub const fn friendly(self) -> bool {
        !matches!(self, Category::Monster)
    }

    /// `MobCategory.isPersistent`: only spawned every 400 ticks (the animals).
    pub const fn persistent(self) -> bool {
        matches!(self, Category::Creature)
    }

    /// `MobCategory.getDespawnDistance`.
    pub const fn despawn_distance(self) -> f64 {
        match self {
            Category::WaterAmbient => 64.0,
            _ => 128.0,
        }
    }
}

/// One `SpawnerData` of a biome.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpawnEntry {
    pub name: &'static str,
    pub weight: u32,
    pub min: u32,
    pub max: u32,
}

#[derive(Default)]
struct Table {
    entries: HashMap<&'static str, HashMap<Category, Vec<SpawnEntry>>>,
    chance: HashMap<&'static str, f32>,
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Table::default();
        for row in include_str!("../data/biome_spawns.tsv").lines() {
            let c: Vec<_> = row.split('\t').collect();
            let [biome, category, name, weight, min, max] = c.as_slice() else {
                panic!("invalid generated spawn row {row}");
            };
            let category = Category::from_name(category).expect("unknown mob category");
            let num = |v: &str| v.parse::<u32>().expect("invalid generated spawn number");
            t.entries
                .entry(biome)
                .or_default()
                .entry(category)
                .or_default()
                .push(SpawnEntry {
                    name,
                    weight: num(weight),
                    min: num(min),
                    max: num(max),
                });
        }
        for row in include_str!("../data/biome_creature_chance.tsv").lines() {
            if let Some((biome, chance)) = row.split_once('\t') {
                t.chance
                    .insert(biome, chance.parse().expect("invalid chance"));
            }
        }
        t
    })
}

/// The spawner list of `biome` for `category`, empty for unknown biomes.
pub fn spawns(biome: &str, category: Category) -> &'static [SpawnEntry] {
    table()
        .entries
        .get(biome)
        .and_then(|by_category| by_category.get(&category))
        .map_or(&[], Vec::as_slice)
}

/// `creature_world_gen_spawn_probability` of `biome` (0.1 unless the biome overrides it).
pub fn creature_generation_chance(biome: &str) -> f32 {
    table().chance.get(biome).copied().unwrap_or(0.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plains_lists_the_vanilla_animals_and_monsters() {
        let creature = spawns("minecraft:plains", Category::Creature);
        assert!(
            creature
                .iter()
                .any(|e| e.name == "minecraft:sheep" && e.weight == 12)
        );
        let horse = creature
            .iter()
            .find(|e| e.name == "minecraft:horse")
            .unwrap();
        assert_eq!((horse.min, horse.max), (2, 6));
        assert!(
            spawns("minecraft:plains", Category::Monster)
                .iter()
                .any(|e| e.name == "minecraft:zombie" && e.weight == 90)
        );
        assert!(spawns("minecraft:nowhere", Category::Monster).is_empty());
        assert_eq!(creature_generation_chance("minecraft:snowy_plains"), 0.07);
        assert_eq!(creature_generation_chance("minecraft:plains"), 0.1);
    }

    #[test]
    fn every_listed_species_is_a_known_entity() {
        for row in include_str!("../data/biome_spawns.tsv").lines() {
            let name = row.split('\t').nth(2).unwrap();
            assert!(crate::entities::id(name).is_some(), "{name}");
        }
    }
}
