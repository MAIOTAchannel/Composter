use super::*;
use crate::session::{ChickenVariant, EntityStatus, MobState};

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

#[test]
fn survival_egg_creates_its_own_species_and_mob_death_removes_it() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "mobtester", 2);
    let floor = BlockPos::new(2, -61, 0);
    let egg = stack("minecraft:chicken_spawn_egg", 2);
    give(&mut g, &c, Slot::Inventory(0), Some(egg));
    c.drain();
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: floor,
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    step(&mut g);
    assert_eq!(
        player(&g, &c).inventory[0],
        Some(stack("minecraft:chicken_spawn_egg", 1))
    );
    let spawn = c
        .drain()
        .into_iter()
        .find_map(|update| match update {
            ViewUpdate::EntitySpawn(s) if matches!(s.kind, EntityKind::Mob(_)) => Some(s),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        spawn.kind,
        EntityKind::Mob(MobState {
            kind: kind("minecraft:chicken"),
            health: 4.0,
            max_health: 4.0,
            baby: false,
            chicken_variant: Some(ChickenVariant::Temperate),
            size: 0,
            climbing: false,
            burning: false,
            ticks_frozen: 0,
            invisible: false,
            glowing: false,
            creeper: None,
            dragon_phase: None,
            npc: None,
            pose: crate::session::MobPose::default().with_extra(
                "Chicken",
                "DATA_SOUND_VARIANT_ID",
                crate::session::ExtraValue::Registry(0),
            ),
            custom_name: None,
            name_visible: false,
        })
    );
    assert_eq!(spawn.position.y, -60.0);
    let id = spawn.entity_id;

    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(stack("minecraft:wooden_sword", 1)),
    );
    g.players[0].attack_ticks = 20;
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    assert_eq!(g.mobs[&id].appearance().health, 0.0);
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().damage, 1);
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::EntityStatus { entity_id, status: EntityStatus::Death } if *entity_id == id)));
    for _ in 0..20 {
        step(&mut g);
    }
    assert!(!g.mobs.contains_key(&id));
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::EntityDespawn(ids) if ids.contains(&id)))
    );
    assert!(
        g.items
            .values()
            .any(|it| it.stack.item == composter_data::items::id("minecraft:chicken").unwrap())
    );
}

#[test]
fn cattle_follow_food_and_a_fed_pair_produce_one_calf() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "keeper", 2);
    let cow = kind("minecraft:cow");
    let a = g.spawn_mob(cow, at(4.5, 0.5)).unwrap();
    let b = g.spawn_mob(cow, at(4.5, 2.5)).unwrap();
    let wheat = stack("minecraft:wheat", 3);
    give(&mut g, &c, Slot::Inventory(0), Some(wheat));
    step(&mut g);
    let start = g.mobs[&a].position.x;
    for _ in 0..14 {
        step(&mut g);
    }
    assert!(g.mobs[&a].position.x + 0.5 < start);
    c.drain();
    for target in [a, b, a] {
        c.send(ClientAction::InteractMob {
            target,
            hand: Hand::Main,
        });
    }
    step(&mut g);
    assert_eq!(
        player(&g, &c).inventory[0],
        Some(stack("minecraft:wheat", 1))
    );
    for _ in 0..64 {
        step(&mut g);
    }
    assert_eq!(g.mobs.len(), 3);
    let babies = g.mobs.values().filter(|mob| mob.appearance().baby).count();
    assert_eq!(babies, 1);
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::EntitySpawn(s) if matches!(s.kind, EntityKind::Mob(ref m) if m.kind == cow && m.baby))));
}

#[test]
fn zombie_attacks_nearby_survival_player() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "target", 2);
    let zombie = kind("minecraft:zombie");
    g.spawn_mob(zombie, at(1.5, 0.5)).unwrap();
    // The zombie first has to pick the player as its target and start `MeleeAttackGoal`.
    for _ in 0..60 {
        step(&mut g);
        if player(&g, &c).health < 20.0 {
            break;
        }
    }
    assert_eq!(player(&g, &c).health, 17.0);
}

#[test]
fn zombie_cannot_attack_through_a_solid_wall() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "behind_wall", 2);
    let stone = composter_data::blocks::default_state("minecraft:stone").unwrap();
    for y in [-60, -59] {
        assert!(g.set_block(BlockPos::new(1, y, 0), stone));
    }
    g.spawn_mob(kind("minecraft:zombie"), at(2.35, 0.5))
        .unwrap();
    step(&mut g);
    assert_eq!(player(&g, &c).health, 20.0);
}
