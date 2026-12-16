//! Entities created while a structure is generated (`addFreshEntityWithPassengers`), kept as
//! the vanilla entity NBT (`Entity.save`): the chunk store turns them into the chunk's stored
//! entities.

use composter_nbt::{Compound, Tag};

use crate::vanilla::feature::Region;
use crate::vanilla::generator::VanillaGenerator;
use crate::vanilla::random::{AnyRandom, RandomSource};

/// A deterministic stand-in for the random `UUID` a new entity gets: the structure random
/// streams must not be consumed, and a chunk is a pure function of the seed.
fn uuid_for(seed: i64, id: &str, x: f64, y: f64, z: f64, n: usize) -> Tag {
    fn mix(mut v: u64) -> u64 {
        v = (v ^ (v >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        v = (v ^ (v >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        v ^ (v >> 31)
    }
    let mut h = mix(seed as u64 ^ 0x9e37_79b9_7f4a_7c15);
    for b in id.bytes() {
        h = mix(h ^ u64::from(b));
    }
    for v in [x.to_bits(), y.to_bits(), z.to_bits(), n as u64] {
        h = mix(h ^ v);
    }
    let lo = mix(h ^ 0x5851_f42d_4c95_7f2d);
    // Version 4 / variant bits, like `UUID.randomUUID`.
    let hi = (h & !0xf000) | 0x4000;
    let lo = (lo & 0x3fff_ffff_ffff_ffff) | 0x8000_0000_0000_0000;
    Tag::IntArray(vec![(hi >> 32) as i32, hi as i32, (lo >> 32) as i32, lo as i32])
}

/// Gives `entity` a new `UUID` (`Entity.setUUID(UUID.randomUUID())` of a freshly created entity).
pub fn assign_uuid(region: &Region, entity: &mut Compound) {
    let id = entity.get_str("id").unwrap_or("").to_string();
    let (x, y, z) = match entity.get("Pos") {
        Some(Tag::List(p)) => {
            let d = |i: usize| if let Some(Tag::Double(v)) = p.get(i) { *v } else { 0.0 };
            (d(0), d(1), d(2))
        }
        _ => (0.0, 0.0, 0.0),
    };
    entity.insert("UUID", uuid_for(region.seed, &id, x, y, z, region.entities.len()));
}

/// The fields every entity saves (`Entity.saveWithoutId`) for a new entity at `pos`.
pub fn base(region: &Region, id: &str, pos: (f64, f64, f64), yaw: f32, pitch: f32) -> Compound {
    let (seed, n) = (region.seed, region.entities.len());
    Compound::new()
        .with("id", Tag::string(id))
        .with("Pos", Tag::List(vec![Tag::Double(pos.0), Tag::Double(pos.1), Tag::Double(pos.2)]))
        .with("Motion", Tag::List(vec![Tag::Double(0.0); 3]))
        .with("Rotation", Tag::List(vec![Tag::Float(yaw), Tag::Float(pitch)]))
        .with("fall_distance", Tag::Double(0.0))
        .with("Fire", Tag::Short(-1))
        .with("Air", Tag::Short(300))
        .with("OnGround", Tag::bool(false))
        .with("Invulnerable", Tag::bool(false))
        .with("PortalCooldown", 0i32)
        .with("UUID", uuid_for(seed, id, pos.0, pos.1, pos.2, n))
}

/// A mob with `Health` and `PersistenceRequired` (`Mob.setPersistenceRequired`).
pub fn mob(region: &Region, id: &str, pos: (f64, f64, f64), yaw: f32, health: f32, persistent: bool) -> Compound {
    base(region, id, pos, yaw, 0.0)
        .with("Health", Tag::Float(health))
        .with("PersistenceRequired", Tag::bool(persistent))
        .with("CanPickUpLoot", Tag::bool(false))
}

/// `ServerLevelAccessor.addFreshEntityWithPassengers`: records the entity (with its passengers
/// nested in `Passengers`) for the chunk its position lies in.
pub fn add_fresh(region: &mut Region, entity: Compound) {
    region.entities.push(entity);
}

/// `WorldGenRegion.getRandom()`: one `worldgen_region_random` stream per chunk decoration.
pub fn level_random<'r>(region: &'r mut Region, g: &VanillaGenerator) -> &'r mut AnyRandom {
    let (cx, cz) = (region.cx, region.cz);
    region.level_random.get_or_insert_with(|| {
        g.compiled.state.random_factory("minecraft:worldgen_region_random").at(cx * 16, 0, cz * 16)
    })
}

/// Mob.finalizeSpawn consumes two doubles for the triangular follow-range bonus
/// before selecting a dominant hand. It uses the region stream, not the piece RNG.
fn spawn_hand(random: &mut AnyRandom) -> bool {
    let _ = (random.next_double(), random.next_double());
    random.next_float() < 0.05
}

/// Ocean ruin marker spawn in a fresh chunk (zero special local difficulty).
/// Keep the passenger nested, as the Java entity region stores only the mount.
pub fn spawn_drowned(region: &mut Region, g: &VanillaGenerator, block: (i32, i32, i32)) {
    let (x, y, z) = block;
    let pos = (f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5);
    let biome = crate::vanilla::biome::biome_name(region.biomes.biome_at(x, y, z));
    let random = level_random(region, g);
    let left = spawn_hand(random);
    let _ = random.next_float(); // pickup chance
    let baby = random.next_float() < 0.05;
    let chicken = baby && random.next_float() >= 0.05 && random.next_float() < 0.05;
    if chicken {
        let _ = random.next_int_bound(1); // variant
        let _ = random.next_int_bound(2); // sound variant
        let _ = spawn_hand(random);
    }
    let _ = random.next_float(); // door-breaking chance
    let mut equipment = Compound::new();
    let item = |id: &str| Compound::new().with("id", Tag::string(id)).with("count", 1i32);
    let mut trident = false;
    if f64::from(random.next_float()) > 0.9 {
        trident = random.next_int_bound(16) < 10;
        equipment.insert("mainhand", item(if trident { "minecraft:trident" } else { "minecraft:fishing_rod" }));
        let _ = random.next_float(); // enchant chance
    }
    let shell = random.next_float() < 0.03;
    if shell {
        equipment.insert("offhand", item("minecraft:nautilus_shell"));
    }
    let mounted = trident && random.next_float() < 0.5 && !baby && !matches!(biome, "minecraft:river" | "minecraft:frozen_river");
    let mut drowned = mob(region, "minecraft:drowned", pos, 0.0, 20.0, true)
        .with("IsBaby", Tag::bool(baby))
        .with("LeftHanded", Tag::bool(left));
    if !equipment.is_empty() {
        drowned.insert("equipment", equipment);
    }
    if shell {
        drowned.insert("drop_chances", Compound::new().with("offhand", Tag::Float(2.0)));
    }
    let entity = if mounted {
        let random = level_random(region, g);
        let _ = random.next_int_bound(1); // one highest-priority variant
        let _ = random.next_int_bound(1201); // initial attack cooldown, 2400..=3600
        let left = spawn_hand(random);
        let variant = if biome == "minecraft:warm_ocean" { "minecraft:warm" } else { "minecraft:temperate" };
        mob(region, "minecraft:zombie_nautilus", pos, 0.0, 15.0, true)
            .with("variant", Tag::string(variant))
            .with("LeftHanded", Tag::bool(left))
            .with("Passengers", Tag::List(vec![Tag::Compound(drowned)]))
    } else if chicken {
        mob(region, "minecraft:chicken", pos, 0.0, 4.0, false)
            .with("IsChickenJockey", Tag::bool(true))
            .with("Passengers", Tag::List(vec![Tag::Compound(drowned)]))
    } else {
        drowned
    };
    add_fresh(region, entity);
}

/// The chunk `(cx, cz)` an entity compound is in.
pub fn chunk_of(entity: &Compound) -> Option<(i32, i32)> {
    let Some(Tag::List(pos)) = entity.get("Pos") else { return None };
    let (Some(Tag::Double(x)), Some(Tag::Double(z))) = (pos.first(), pos.get(2)) else { return None };
    Some(((x.floor() as i32) >> 4, (z.floor() as i32) >> 4))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vanilla::chunk::ProtoChunk;
    use crate::vanilla::surface::BiomeLookup;

    struct NoBiomes;
    impl BiomeLookup for NoBiomes {
        fn biome_at(&self, _: i32, _: i32, _: i32) -> u16 {
            0
        }
        fn id_of(&self, _: &str) -> Option<u16> {
            None
        }
        fn noise_biome(&self, _: i32, _: i32, _: i32) -> u16 {
            0
        }
    }

    #[test]
    fn spawned_entities_are_stored_entities_with_distinct_uuids() {
        let protos: Vec<ProtoChunk> = (-1..=1).flat_map(|dz| (-1..=1).map(move |dx| ProtoChunk::new(dx, dz, -64, 384, 0))).collect();
        let refs: Vec<&ProtoChunk> = protos.iter().collect();
        let mut region = Region::new(refs, 0, 0, &NoBiomes);
        let at = (8.5, 70.0, 8.5);
        for (id, health) in [
            ("minecraft:elder_guardian", 80.0),
            ("minecraft:shulker", 30.0),
            ("minecraft:witch", 26.0),
            ("minecraft:cat", 10.0),
            ("minecraft:evoker", 24.0),
            ("minecraft:vindicator", 24.0),
            ("minecraft:allay", 20.0),
        ] {
            let e = mob(&region, id, at, 0.0, health, true);
            add_fresh(&mut region, e);
        }
        let cart = base(&region, "minecraft:chest_minecart", at, 0.0, 0.0).with("LootTable", Tag::string("minecraft:chests/abandoned_mineshaft"));
        add_fresh(&mut region, cart);
        let mut uuids = std::collections::HashSet::new();
        for e in &region.entities {
            let record = composter_anvil::entity_from_nbt(e);
            assert!(!record.is_unknown(), "{} must be a modelled entity", record.id);
            assert_eq!(record.position, [8.5, 70.0, 8.5]);
            assert!(uuids.insert(record.uuid));
            assert_eq!(chunk_of(e), Some((0, 0)));
        }
        assert_eq!(region.entities.len(), 8);
    }
}
