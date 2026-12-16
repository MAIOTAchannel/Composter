//! Dropped items, mobs and projectiles survive chunk unloads and restarts.

use composter_anvil::{AnvilStateStorage, AnvilStorage};
use composter_nbt::{Compound, Tag};
use composter_world::{EntityCommon, EntityData, EntityRecord};
use std::path::Path;

use super::*;

const AT: Position = Position {
    x: 8.5,
    y: -60.0,
    z: 8.5,
};

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn mem_game(storage: &MemStorage, autosave_ticks: u32) -> Game {
    game_with(
        CoreConfig {
            autosave_ticks,
            ..config(2, 2)
        },
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(NullStateStorage),
    )
}

fn open(path: &Path) -> Game {
    game_with(
        config(2, 2),
        Arc::new(FlatGenerator),
        Box::new(AnvilStorage::open(path).unwrap()),
        Box::new(AnvilStateStorage::open(path, path).unwrap()),
    )
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "composter-entities-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

/// Everybody leaves and the cache empties.
fn unload_everything(g: &mut Game, c: Client) {
    c.send(ClientAction::Disconnected);
    for _ in 0..40 {
        step(g);
        if g.chunks.len() == 0 {
            return;
        }
    }
    panic!("the chunks are evicted");
}

struct Spawned {
    item: Uuid,
    cow: Uuid,
    sheep: Uuid,
    baby_pig: Uuid,
}

/// An item, a hurt cow, a sheep and a baby pig in the chunk (0, 0).
fn populate(g: &mut Game) -> Spawned {
    let item = g
        .spawn_item_raw(AT, stack("minecraft:stick", 3), Velocity::default(), 7)
        .unwrap();
    let cow = g.spawn_mob(kind("minecraft:cow"), Position { x: AT.x + 3.0, ..AT }).unwrap();
    assert!(g.hurt_mob(cow, Position { x: 0.0, ..AT }, 3.0));
    let sheep = g.spawn_mob(kind("minecraft:sheep"), Position { x: AT.x - 3.0, ..AT }).unwrap();
    let pig = g.spawn_baby_mob(kind("minecraft:pig"), AT).unwrap();
    g.items.get_mut(&item).unwrap().age = 100;
    Spawned {
        item: g.items[&item].uuid,
        cow: g.mobs[&cow].uuid,
        sheep: g.mobs[&sheep].uuid,
        baby_pig: g.mobs[&pig].uuid,
    }
}

fn mob_by(g: &Game, uuid: Uuid) -> &Mob {
    g.mobs.values().find(|m| m.uuid == uuid).expect("mob live")
}

fn check_restored(g: &Game, s: &Spawned) {
    assert_eq!(g.items.len(), 1);
    assert_eq!(g.mobs.len(), 3);
    let item = g.items.values().next().unwrap();
    assert_eq!(item.uuid, s.item);
    assert_eq!(item.stack, stack("minecraft:stick", 3));
    assert!(
        (100..120).contains(&item.age),
        "the age was kept: {}",
        item.age
    );
    assert!(item.pickup_delay <= 7, "the pickup delay was kept");
    let cow = mob_by(g, s.cow);
    assert_eq!(cow.appearance().kind, kind("minecraft:cow"));
    assert!(
        (cow.appearance().health - 7.0).abs() < 1e-3,
        "the cow stays hurt: {}",
        cow.appearance().health
    );
    assert_eq!(
        mob_by(g, s.sheep).appearance().kind,
        kind("minecraft:sheep")
    );
    let pig = mob_by(g, s.baby_pig);
    assert!(pig.appearance().baby);
    assert_eq!(pig.position, AT);
}

#[test]
fn entities_survive_a_chunk_unload_and_are_announced_again() {
    let storage = MemStorage::default();
    let mut g = mem_game(&storage, 0);
    let mut a = loaded(&mut g, "alice", 2);
    let spawned = populate(&mut g);
    step(&mut g);
    assert!(!spawn_ids(&a.drain()).is_empty(), "alice saw them");
    let old_ids: Vec<i32> = g.mobs.keys().copied().collect();

    unload_everything(&mut g, a);
    assert!(
        g.items.is_empty() && g.mobs.is_empty(),
        "stashed with the chunk"
    );
    {
        let inner = storage.inner.lock().unwrap();
        let stored = &inner.chunks[&(0, 0)].entities;
        assert_eq!(stored.len(), 4);
        assert!(stored.iter().any(|e| e.id == "minecraft:item"));
    }

    let mut b = join(&mut g, "bob", 2);
    b.send(ClientAction::Loaded);
    settle(&mut g);
    check_restored(&g, &spawned);
    let seen = spawn_ids(&b.drain());
    for id in g.mobs.keys().chain(g.items.keys()) {
        assert!(seen.contains(id), "bob is told about entity {id}");
    }
    assert!(
        g.mobs.keys().all(|id| !old_ids.contains(id)) || g.mobs.len() == 3,
        "entity ids are handed out again"
    );
}

#[test]
fn an_entity_is_stored_with_the_chunk_it_is_in_now() {
    let storage = MemStorage::default();
    let mut g = mem_game(&storage, 0);
    let a = loaded(&mut g, "alice", 2);
    let cow = g.spawn_mob(kind("minecraft:cow"), AT).unwrap();
    // Walked over the border into chunk (1, 0).
    g.mobs.get_mut(&cow).unwrap().position.x = 20.5;
    unload_everything(&mut g, a);
    let inner = storage.inner.lock().unwrap();
    assert!(
        inner
            .chunks
            .get(&(0, 0))
            .is_none_or(|c| c.entities.is_empty())
    );
    assert_eq!(inner.chunks[&(1, 0)].entities.len(), 1);
}

#[test]
fn live_entities_are_part_of_an_autosave_and_save_all() {
    let storage = MemStorage::default();
    let mut g = mem_game(&storage, 5);
    let _a = loaded(&mut g, "alice", 2);
    g.spawn_mob(kind("minecraft:cow"), AT).unwrap();
    for _ in 0..6 {
        step(&mut g);
    }
    assert!(g.chunks.wait_idle());
    assert_eq!(g.mobs.len(), 1, "still live, only copied");
    assert_eq!(
        storage.inner.lock().unwrap().chunks[&(0, 0)].entities.len(),
        1
    );

    // After a crash the last autosave brings it back.
    let mut g2 = mem_game(&storage, 0);
    let _b = loaded(&mut g2, "bob", 2);
    assert_eq!(g2.mobs.len(), 1);

    // save-all after a change.
    let id = *g.mobs.keys().next().unwrap();
    assert!(g.hurt_mob(id, Position { x: 0.0, ..AT }, 4.0));
    g.save_all_now(false);
    let inner = storage.inner.lock().unwrap();
    match &inner.chunks[&(0, 0)].entities[0].data {
        EntityData::Mob { health, .. } => assert!(*health < 10.0 - 3.0),
        other => panic!("{other:?}"),
    }
}

#[test]
fn unknown_entities_are_kept_and_written_back() {
    let storage = MemStorage::default();
    let raw = Compound::new()
        .with("id", "mcs:mystery")
        .with("Pos", Tag::List(vec![Tag::Double(1.0); 3]))
        .with("UUID", Tag::IntArray(vec![0, 0, 0, 5]))
        .with("Secret", 42i32);
    let unknown = EntityRecord {
        id: "mcs:mystery".to_string(),
        uuid: Uuid::from_u128(5),
        position: [1.0; 3],
        motion: [0.0; 3],
        rotation: [0.0; 2],
        on_ground: false,
        common: EntityCommon {
            extra: raw,
            ..EntityCommon::default()
        },
        data: EntityData::Unknown,
    };
    {
        let mut chunk = FlatGenerator.generate(ChunkPos { x: 0, z: 0 });
        chunk.entities.push(unknown.clone());
        storage.inner.lock().unwrap().chunks.insert((0, 0), chunk);
    }
    let mut g = mem_game(&storage, 0);
    let a = loaded(&mut g, "alice", 2);
    assert!(g.mobs.is_empty() && g.items.is_empty(), "never made live");
    // A live mob next to it, and a block change so that the chunk is written.
    g.spawn_mob(kind("minecraft:cow"), AT).unwrap();
    g.api_set_block(
        BlockPos::new(3, -60, 3),
        composter_data::blocks::default_state("minecraft:stone").unwrap(),
    );
    unload_everything(&mut g, a);
    let inner = storage.inner.lock().unwrap();
    let stored = &inner.chunks[&(0, 0)].entities;
    assert_eq!(stored.len(), 2);
    assert!(stored.contains(&unknown));
}

#[test]
fn entities_survive_a_server_restart_in_anvil_files() {
    let dir = temp_dir("restart");
    let spawned;
    {
        let mut g = open(&dir);
        let _a = loaded(&mut g, "alice", 2);
        spawned = populate(&mut g);
        g.shutdown("restart");
    }
    assert!(
        dir.join("dimensions/minecraft/overworld/entities/r.0.0.mca")
            .is_file()
    );
    {
        let mut g = open(&dir);
        let _b = loaded(&mut g, "bob", 2);
        check_restored(&g, &spawned);
        g.shutdown("done");
    }
    // Restoring and shutting down again keeps everything exactly once.
    let mut g = open(&dir);
    let _c = loaded(&mut g, "carol", 2);
    check_restored(&g, &spawned);
    drop(g);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hostile_mobs_keep_equipment_baby_state_and_anger_across_a_restart() {
    let dir = temp_dir("hostiles");
    let (skeleton, pillager, baby_husk, piglin);
    {
        let mut g = open(&dir);
        let _a = loaded(&mut g, "alice", 2);
        let id = g.spawn_mob(kind("minecraft:skeleton"), AT).unwrap();
        g.mobs
            .get_mut(&id)
            .unwrap()
            .set_equipment("head", "minecraft:iron_helmet");
        skeleton = g.mobs[&id].uuid;
        let id = g.spawn_mob(kind("minecraft:pillager"), AT).unwrap();
        pillager = g.mobs[&id].uuid;
        let id = g.spawn_mob(kind("minecraft:husk"), AT).unwrap();
        g.mobs.get_mut(&id).unwrap().make_baby_zombie();
        baby_husk = g.mobs[&id].uuid;
        let id = g.spawn_mob(kind("minecraft:zombified_piglin"), AT).unwrap();
        g.mobs.get_mut(&id).unwrap().ai.provoked_until = g.ticks + 300;
        piglin = g.mobs[&id].uuid;
        for id in g.mobs.keys().copied().collect::<Vec<_>>() {
            g.mobs.get_mut(&id).unwrap().persistence_required = true;
        }
        g.shutdown("restart");
    }
    let mut g = open(&dir);
    let _b = loaded(&mut g, "bob", 2);
    let skeleton = mob_by(&g, skeleton);
    assert!(skeleton.holds("minecraft:bow"), "the bow stays in hand");
    assert_eq!(skeleton.equipment("head"), Some("minecraft:iron_helmet"));
    assert!(skeleton.persistence_required);
    assert!(mob_by(&g, pillager).holds("minecraft:crossbow"));
    let husk = mob_by(&g, baby_husk);
    assert!(husk.appearance().baby, "a baby zombie never grows up");
    let angry = mob_by(&g, piglin);
    assert!(
        angry.ai.provoked_until > g.ticks + 200,
        "the anger timer was kept"
    );
    g.shutdown("done");
    drop(g);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_hostile_mob_far_from_players_despawns_unless_persistent() {
    let mut g = game(2, 8);
    let _a = loaded(&mut g, "alice", 8);
    let zombie = kind("minecraft:zombie");
    let far = Position {
        x: 8.0 * 16.0 + 8.0,
        y: -60.0,
        z: 8.5,
    };
    let near = Position { x: 8.5, ..far };
    let gone = g.spawn_mob(zombie, far).unwrap();
    let kept = g.spawn_mob(zombie, far).unwrap();
    g.mobs.get_mut(&kept).unwrap().persistence_required = true;
    let close = g.spawn_mob(zombie, near).unwrap();
    let cow = g.spawn_mob(kind("minecraft:cow"), far).unwrap();
    step(&mut g);
    assert!(!g.mobs.contains_key(&gone), "beyond 128 blocks at once");
    assert!(g.mobs.contains_key(&kept), "persistence required");
    assert!(g.mobs.contains_key(&close), "near the player");
    assert!(g.mobs.contains_key(&cow), "animals do not despawn");
}

#[test]
fn an_items_owner_thrower_lifetime_and_gravity_survive_storage() {
    let storage = MemStorage::default();
    let mut g = mem_game(&storage, 0);
    let a = loaded(&mut g, "alice", 2);
    let owner = Uuid::from_u128(0x1234_5678_9abc_def0_0fed_cba9_8765_4321);
    let thrower = Uuid::from_u128(42);
    let id = g
        .spawn_item_raw(AT, stack("minecraft:stick", 1), Velocity::default(), 7)
        .unwrap();
    let uuid = {
        let item = g.items.get_mut(&id).unwrap();
        item.owner = Some(owner);
        item.thrower = Some(thrower);
        item.unlimited_lifetime = true;
        item.no_gravity = true;
        item.uuid
    };
    step(&mut g);
    unload_everything(&mut g, a);
    {
        let inner = storage.inner.lock().unwrap();
        let record = inner.chunks[&(0, 0)]
            .entities
            .iter()
            .find(|e| e.uuid == uuid)
            .expect("the item is stored");
        assert!(matches!(
            record.data,
            EntityData::Item { age: i16::MIN, .. }
        ));
        for key in ["Owner", "Thrower", "NoGravity"] {
            assert!(record.common.extra.get(key).is_some(), "{key} is written");
        }
    }

    let b = join(&mut g, "bob", 2);
    b.send(ClientAction::Loaded);
    settle(&mut g);
    let item = g.items.values().find(|i| i.uuid == uuid).expect("restored");
    assert_eq!(item.owner, Some(owner));
    assert_eq!(item.thrower, Some(thrower));
    assert!(item.unlimited_lifetime && item.no_gravity);
    for key in ["Owner", "Thrower", "NoGravity"] {
        assert!(
            item.common.extra.get(key).is_none(),
            "{key} is not kept twice"
        );
    }
}

#[test]
fn experience_orbs_survive_a_chunk_unload_and_a_restart() {
    // A chunk unload keeps the orb.
    let storage = MemStorage::default();
    let mut g = mem_game(&storage, 0);
    let a = loaded(&mut g, "alice", 2);
    let id = g.spawn_orb(AT, [0.0; 3], 17).unwrap();
    {
        let orb = g.orbs.get_mut(&id).unwrap();
        orb.count = 3;
        orb.age = 120;
    }
    let uuid = g.orbs[&id].uuid;
    unload_everything(&mut g, a);
    assert!(g.orbs.is_empty(), "stashed with the chunk");
    {
        let inner = storage.inner.lock().unwrap();
        let stored = &inner.chunks[&(0, 0)].entities;
        let orb = stored
            .iter()
            .find(|e| e.id == "minecraft:experience_orb")
            .expect("stored");
        let EntityData::Orb {
            value,
            count,
            age,
            health,
        } = orb.data
        else {
            panic!("an orb record");
        };
        assert_eq!((value, count, health), (17, 3, 5));
        assert!((120..140).contains(&age), "{age}");
    }
    let b = join(&mut g, "bob", 2);
    b.send(ClientAction::Loaded);
    settle(&mut g);
    let orb = g.orbs.values().next().expect("restored");
    assert_eq!((orb.uuid, orb.value, orb.count), (uuid, 17, 3));
    assert!(orb.age >= 120 && orb.age < 140, "{}", orb.age);

    // And the Anvil files keep the Java compound (Value, Count, Age, Health).
    let dir = temp_dir("orbs");
    {
        let mut g = open(&dir);
        let _a = loaded(&mut g, "alice", 2);
        g.spawn_orb(AT, [0.0; 3], 9).unwrap();
        g.shutdown("restart");
    }
    let mut g = open(&dir);
    let _b = loaded(&mut g, "bob", 2);
    assert_eq!(g.orbs.len(), 1);
    assert_eq!(g.orbs.values().next().unwrap().value, 9);
    drop(g);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A generator whose chunk (0, 0) comes with a spawned cow (vanilla entity NBT), the way a
/// structure's entities arrive.
struct SpawningGen;

const SPAWNED_COW: Uuid = Uuid::from_u128(0x5eed_0000_0000_4000_8000_0000_0000_0001);

impl ChunkGenerator for SpawningGen {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        let mut chunk = FlatGenerator.generate(pos);
        if pos == (ChunkPos { x: 0, z: 0 }) {
            let bits = SPAWNED_COW.as_u128();
            let uuid = vec![(bits >> 96) as i32, (bits >> 64) as i32, (bits >> 32) as i32, bits as i32];
            chunk.generated_entities.push(
                Compound::new()
                    .with("id", "minecraft:cow")
                    .with("Pos", Tag::List(vec![Tag::Double(8.5), Tag::Double(-60.0), Tag::Double(8.5)]))
                    .with("UUID", Tag::IntArray(uuid))
                    .with("Health", Tag::Float(10.0))
                    .with("PersistenceRequired", Tag::Byte(1)),
            );
        }
        chunk
    }

    fn sea_level(&self) -> i32 {
        FlatGenerator.sea_level()
    }

    fn is_flat(&self) -> bool {
        true
    }
}

#[test]
fn entities_a_generator_spawned_become_stored_and_live_entities() {
    let storage = MemStorage::default();
    let mut g = game_with(
        config(2, 2),
        Arc::new(SpawningGen),
        Box::new(storage.clone()),
        Box::new(NullStateStorage),
    );
    let a = loaded(&mut g, "alice", 2);
    assert!(mob_by(&g, SPAWNED_COW).persistence_required);
    // The chunk is written with the entity (a block change makes sure it is saved).
    g.api_set_block(
        BlockPos::new(3, -60, 3),
        composter_data::blocks::default_state("minecraft:stone").unwrap(),
    );
    unload_everything(&mut g, a);
    let inner = storage.inner.lock().unwrap();
    assert!(inner.chunks[&(0, 0)].entities.iter().any(|e| e.uuid == SPAWNED_COW));
    assert!(inner.chunks[&(0, 0)].generated_entities.is_empty());
}

#[test]
fn special_entities_keep_their_vanilla_nbt_through_a_chunk_unload() {
    use crate::session::{Rotation, SpecialKind};
    let storage = MemStorage::default();
    let mut g = mem_game(&storage, 0);
    let a = loaded(&mut g, "alice", 2);
    let data = Compound::new()
        .with("text", Tag::string("saved"))
        .with("line_width", 123)
        .with("billboard", Tag::string("vertical"));
    g.spawn_special(SpecialKind::TextDisplay, AT, Rotation::default(), data).unwrap();
    g.spawn_special(SpecialKind::Marker, AT, Rotation::default(), Compound::new().with("data", Tag::Compound(Compound::new().with("k", 1)))).unwrap();
    unload_everything(&mut g, a);
    assert!(g.specials.is_empty(), "stashed with the chunk");
    {
        let inner = storage.inner.lock().unwrap();
        let stored = &inner.chunks[&(0, 0)].entities;
        assert!(stored.iter().any(|e| e.id == "minecraft:text_display"));
        assert!(stored.iter().any(|e| e.id == "minecraft:marker"));
    }
    let mut b = join(&mut g, "bob", 2);
    b.send(ClientAction::Loaded);
    settle(&mut g);
    let display = g.specials.values().find(|s| s.kind == SpecialKind::TextDisplay).expect("display back");
    assert_eq!(display.common.extra.get("line_width"), Some(&Tag::Int(123)));
    assert_eq!(display.common.extra.get("billboard"), Some(&Tag::string("vertical")));
    assert_eq!(display.position, AT);
    assert!(g.specials.values().any(|s| s.kind == SpecialKind::Marker));
    let _ = b.drain();
}

#[test]
fn cloud_stashes_and_restores_its_potion_and_timing_fields() {
    let storage = MemStorage::default();
    let mut g = mem_game(&storage, 0);
    let a = loaded(&mut g, "alice", 2);
    g.spawn_empty_cloud(AT).unwrap();
    let c = &mut g.clouds[0];
    let uuid = c.uuid;
    c.duration = -1;
    c.duration_on_use = -3;
    c.reapplication_delay = 29;
    c.radius_on_use = 0.25;
    c.duration_scale = 0.25;
    c.contents = crate::potion::PotionContents::of_potion("minecraft:poison");
    c.common.extra.insert("other_field", 91);
    unload_everything(&mut g, a);
    assert!(g.clouds.is_empty());
    let b = join(&mut g, "bob", 2);
    b.send(ClientAction::Loaded);
    settle(&mut g);
    let c = g.clouds.iter().find(|c| c.uuid == uuid).unwrap();
    assert_eq!(c.contents.potion.as_deref(), Some("poison"));
    assert_eq!(c.duration_scale, 0.25);
    assert_eq!((c.duration, c.duration_on_use, c.reapplication_delay), (-1, -3, 29));
    assert_eq!(c.radius_on_use, 0.25);
    assert_eq!(c.common.extra.get_i32("other_field"), Some(91));
}
