//! Enchantment effects in combat, protection, thorns, looting and vanishing.

use super::enchanting::{item, with};
use super::*;
use crate::extension::DamageCause;
use crate::game::enchant_effects;
use crate::session::{CHEST_SLOT, FEET_SLOT, HEAD_SLOT, LEGS_SLOT};

fn tpos(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn facing() -> Rotation {
    Rotation {
        yaw: 0.0,
        pitch: 0.0,
    }
}

#[test]
fn damage_bonuses_follow_the_data_pack() {
    let sharp = with("diamond_sword", &[("sharpness", 5)]);
    assert_eq!(enchant_effects::melee_damage_bonus(&sharp, None), 3.0);
    let one = with("diamond_sword", &[("sharpness", 1)]);
    assert_eq!(enchant_effects::melee_damage_bonus(&one, None), 1.0);
    let smite = with("diamond_sword", &[("smite", 3)]);
    assert_eq!(
        enchant_effects::melee_damage_bonus(&smite, Some("minecraft:zombie")),
        7.5
    );
    assert_eq!(
        enchant_effects::melee_damage_bonus(&smite, Some("minecraft:cow")),
        0.0
    );
    assert_eq!(enchant_effects::melee_damage_bonus(&smite, None), 0.0);
    let bane = with("diamond_sword", &[("bane_of_arthropods", 2)]);
    assert_eq!(
        enchant_effects::melee_damage_bonus(&bane, Some("minecraft:spider")),
        5.0
    );
    assert_eq!(
        enchant_effects::melee_damage_bonus(&bane, Some("minecraft:zombie")),
        0.0
    );
    let kb = with("diamond_sword", &[("knockback", 2)]);
    assert_eq!(enchant_effects::knockback_bonus(&kb), 1.0);
}

fn duel() -> (Game, Client, Client) {
    let mut g = game(4, 2);
    let attacker = loaded(&mut g, "attacker", 2);
    let mut victim = loaded(&mut g, "victim", 2);
    g.teleport(attacker.uuid, tpos(0.5, 0.5), facing());
    g.teleport(victim.uuid, tpos(2.5, 0.5), facing());
    step(&mut g);
    victim.drain();
    (g, attacker, victim)
}

#[test]
fn sharpness_adds_damage_to_a_player_hit() {
    let (mut g, attacker, victim) = duel();
    let sword = with("diamond_sword", &[("sharpness", 5)]);
    give(&mut g, &attacker, Slot::Inventory(0), Some(sword));
    let a = index_of(&g, &attacker);
    g.players[a].attack_ticks = 20;
    let id = player(&g, &victim).entity_id;
    attacker.send(ClientAction::Attack { target: id });
    step(&mut g);
    // 7 base + 3 from Sharpness V.
    assert_eq!(player(&g, &victim).health, 10.0);
}

#[test]
fn knockback_pushes_further() {
    let (mut g, attacker, mut victim) = duel();
    let sword = with("diamond_sword", &[("knockback", 2)]);
    give(&mut g, &attacker, Slot::Inventory(0), Some(sword));
    let a = index_of(&g, &attacker);
    g.players[a].attack_ticks = 20;
    let id = player(&g, &victim).entity_id;
    attacker.send(ClientAction::Attack { target: id });
    step(&mut g);
    let vel = victim
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Velocity(v) => Some(v),
            _ => None,
        })
        .expect("knockback");
    assert!((vel.x - 1.4).abs() < 1e-6, "{vel:?}");
}

#[test]
fn sharpness_and_looting_apply_to_mobs() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "hunter", 2);
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let id = g.spawn_mob(cow, tpos(2.5, 0.5)).unwrap();
    step(&mut g);
    let sword = with("wooden_sword", &[("sharpness", 5)]);
    give(&mut g, &c, Slot::Inventory(0), Some(sword));
    g.players[0].attack_ticks = 20;
    c.send(ClientAction::Attack { target: id });
    step(&mut g);
    // 10 health - (4 + 3) = 3.
    assert_eq!(g.mobs[&id].appearance().health, 3.0);

    let beef = composter_data::items::id("minecraft:beef").unwrap();
    let count = |g: &Game| -> u32 {
        g.items
            .values()
            .filter(|it| it.stack.item == beef)
            .map(|it| u32::from(it.stack.count))
            .sum()
    };
    let mut totals = [0u32; 2];
    for (n, looting) in [0u8, 3].into_iter().enumerate() {
        g.items.clear();
        for k in 0..30 {
            let id = g
                .spawn_mob(cow, tpos(3.5, 0.5 + f64::from(k) * 0.01))
                .unwrap();
            g.hurt_mob_enchanted(id, tpos(0.5, 0.5), 100.0, 0.0, looting);
        }
        totals[n] = count(&g);
    }
    assert!((30..=90).contains(&totals[0]), "{totals:?}");
    assert!(totals[1] > totals[0] + 20, "{totals:?}");
}

#[test]
fn protection_feather_falling_and_the_twenty_point_cap() {
    let (mut g, _attacker, victim) = duel();
    let i = index_of(&g, &victim);
    let boots = with(
        "diamond_boots",
        &[("feather_falling", 4), ("protection", 4)],
    );
    g.players[i].put_slot(Slot::Inventory(FEET_SLOT), Some(boots));
    g.players[i].health = 20.0;
    // Fall damage ignores armor: 16 of 25 points -> 10 * 0.36.
    assert!(g.damage_player(i, DamageCause::Fall, 10.0));
    assert!(
        (g.players[i].health - 16.4).abs() < 1e-4,
        "{}",
        g.players[i].health
    );
    // Other damage only gets Protection (4 points), not Feather Falling.
    g.players[i].invuln_ticks = 0;
    g.players[i].health = 20.0;
    assert!(g.damage_player(i, DamageCause::Drowning, 10.0));
    assert!(
        (g.players[i].health - 11.6).abs() < 1e-4,
        "{}",
        g.players[i].health
    );
    // Four pieces at Protection IV reach the cap of 20 points.
    for (slot, piece) in [
        (HEAD_SLOT, "diamond_helmet"),
        (CHEST_SLOT, "diamond_chestplate"),
        (LEGS_SLOT, "diamond_leggings"),
    ] {
        g.players[i].put_slot(
            Slot::Inventory(slot),
            Some(with(piece, &[("protection", 4)])),
        );
    }
    g.players[i].invuln_ticks = 0;
    g.players[i].health = 20.0;
    assert!(g.damage_player(i, DamageCause::Fall, 10.0));
    assert!(
        (g.players[i].health - 18.0).abs() < 1e-4,
        "{}",
        g.players[i].health
    );
}

#[test]
fn thorns_hurts_the_attacker() {
    let (mut g, attacker, victim) = duel();
    let (a, v) = (index_of(&g, &attacker), index_of(&g, &victim));
    g.apply_thorns(v, a);
    assert_eq!(g.players[a].health, 20.0, "no thorns, no damage");
    let chest = with("iron_chestplate", &[("thorns", 3)]);
    g.players[v].put_slot(Slot::Inventory(CHEST_SLOT), Some(chest));
    for _ in 0..30 {
        g.apply_thorns(v, a);
    }
    assert!(g.players[a].health < 20.0);
}

#[test]
fn vanishing_items_are_destroyed_on_death() {
    let (mut g, _attacker, victim) = duel();
    let i = index_of(&g, &victim);
    let cursed = with("diamond_sword", &[("vanishing_curse", 1)]);
    give(&mut g, &victim, Slot::Inventory(0), Some(cursed));
    give(&mut g, &victim, Slot::Inventory(1), Some(item("stick")));
    assert!(g.kill_player(i));
    let kinds: Vec<u32> = g.items.values().map(|it| it.stack.item).collect();
    assert!(kinds.contains(&item_id("minecraft:stick")));
    assert!(!kinds.contains(&item_id("minecraft:diamond_sword")));
}

#[test]
fn fire_aspect_ignites_the_victim_for_four_seconds_per_level() {
    let (mut g, attacker, victim) = duel();
    let sword = with("wooden_sword", &[("fire_aspect", 2)]);
    give(&mut g, &attacker, Slot::Inventory(0), Some(sword));
    let a = index_of(&g, &attacker);
    g.players[a].attack_ticks = 20;
    let id = player(&g, &victim).entity_id;
    attacker.send(ClientAction::Attack { target: id });
    step(&mut g);
    let fire = player(&g, &victim).fire_ticks;
    assert!(fire > 150 && fire <= 160, "{fire}");
}

#[test]
fn fire_and_blast_protection_count_against_their_damage() {
    let (mut g, _attacker, victim) = duel();
    let i = index_of(&g, &victim);
    let boots = with(
        "diamond_boots",
        &[("fire_protection", 4), ("blast_protection", 2)],
    );
    g.players[i].put_slot(Slot::Inventory(FEET_SLOT), Some(boots));
    // Fire: 8 points of 25 (armor does not apply to fire damage here, so compare the factor).
    assert_eq!(
        enchant_effects::protection_points(&g.players[i], DamageCause::OnFire),
        8.0
    );
    assert_eq!(
        enchant_effects::protection_points(&g.players[i], DamageCause::Explosion),
        4.0
    );
    assert_eq!(
        enchant_effects::protection_points(&g.players[i], DamageCause::Magic),
        0.0
    );
}

#[test]
fn armor_wears_when_the_wearer_is_hurt() {
    let (mut g, _attacker, victim) = duel();
    let i = index_of(&g, &victim);
    for (slot, piece) in [
        (HEAD_SLOT, "iron_helmet"),
        (CHEST_SLOT, "iron_chestplate"),
        (FEET_SLOT, "netherite_boots"),
    ] {
        g.players[i].put_slot(Slot::Inventory(slot), Some(item(piece)));
    }
    // 8 damage -> max(1, 8 / 4) = 2 points on every piece.
    assert!(g.damage_player(i, DamageCause::Explosion, 8.0));
    let dmg = |g: &Game, slot: u8| {
        g.players[i].inventory[usize::from(slot)]
            .as_ref()
            .unwrap()
            .damage
    };
    assert_eq!(dmg(&g, HEAD_SLOT), 2);
    assert_eq!(dmg(&g, CHEST_SLOT), 2);
    // Netherite resists fire damage.
    g.players[i].invuln_ticks = 0;
    assert!(g.damage_player(i, DamageCause::Fire, 1.0));
    assert_eq!(dmg(&g, FEET_SLOT), 2);
    assert_eq!(dmg(&g, HEAD_SLOT), 3);
    // Damage that bypasses armor does not wear it.
    g.players[i].invuln_ticks = 0;
    assert!(g.damage_player(i, DamageCause::Drowning, 8.0));
    assert_eq!(dmg(&g, HEAD_SLOT), 3);
}

#[test]
fn armor_breaks_and_unbreaking_spares_points() {
    let (mut g, _attacker, victim) = duel();
    let i = index_of(&g, &victim);
    let mut helmet = item("leather_helmet");
    helmet.damage = composter_data::items::max_damage(helmet.item) - 1;
    g.players[i].put_slot(Slot::Inventory(HEAD_SLOT), Some(helmet));
    assert!(g.damage_player(i, DamageCause::Explosion, 4.0));
    assert!(
        g.players[i].inventory[usize::from(HEAD_SLOT)].is_none(),
        "broke"
    );
    // Unbreaking removes `2L / (5L + 5)` of the points on armor, `L / (L + 1)` elsewhere.
    assert!((enchant_effects::unbreaking_removal(3, true) - 0.3).abs() < 1e-6);
    assert!((enchant_effects::unbreaking_removal(1, true) - 0.2).abs() < 1e-6);
    assert!((enchant_effects::unbreaking_removal(2, false) - 2.0 / 3.0).abs() < 1e-6);
    let mut worn = 0u32;
    for _ in 0..200 {
        g.players[i].put_slot(
            Slot::Inventory(CHEST_SLOT),
            Some(with("diamond_chestplate", &[("unbreaking", 3)])),
        );
        g.players[i].invuln_ticks = 0;
        g.players[i].health = 20.0;
        g.damage_player(i, DamageCause::Explosion, 4.0);
        worn += u32::from(
            g.players[i].inventory[usize::from(CHEST_SLOT)]
                .as_ref()
                .unwrap()
                .damage,
        );
    }
    assert!((100..=180).contains(&worn), "{worn}");
}

#[test]
fn thorns_wears_the_thorning_piece_by_two() {
    let (mut g, attacker, victim) = duel();
    let (a, v) = (index_of(&g, &attacker), index_of(&g, &victim));
    g.players[v].put_slot(
        Slot::Inventory(CHEST_SLOT),
        Some(with("iron_chestplate", &[("thorns", 3)])),
    );
    for _ in 0..40 {
        g.players[a].invuln_ticks = 0;
        g.apply_thorns(v, a);
    }
    let worn = g.players[v].inventory[usize::from(CHEST_SLOT)]
        .as_ref()
        .unwrap()
        .damage;
    assert!(worn >= 2 && worn % 2 == 0, "{worn}");
}

#[test]
fn falling_critical_multiplies_base_damage_but_not_sharpness() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "hunter", 2);
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let target = g.spawn_mob(cow, tpos(2.5, 0.5)).unwrap();
    step(&mut g);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(with("wooden_sword", &[("sharpness", 1)])),
    );
    let i = index_of(&g, &c);
    g.players[i].attack_ticks = 20;
    g.players[i].on_ground = false;
    g.players[i].fall_distance = 0.5;
    c.drain();
    g.attack(i, target);
    let updates = c.drain();
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::AttackEffect { target: id, critical: true, magic: true } if *id == target)));
    assert!(updates.iter().any(|u| matches!(u, ViewUpdate::Sound { sound, .. } if sound == "minecraft:entity.player.attack.crit")));
    // Wooden sword base 4, critical 6, plus Sharpness I 1.0.
    assert_eq!(g.mobs[&target].appearance().health, 3.0);
}

#[test]
fn creative_player_can_critical_after_a_real_fall() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "hunter", 2);
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let target = g.spawn_mob(cow, tpos(2.5, 0.5)).unwrap();
    step(&mut g);
    let i = index_of(&g, &c);
    g.players[i].game_mode = GameMode::Creative;
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        Some(with("wooden_sword", &[])),
    );
    g.teleport_player(
        i,
        Position {
            x: 0.5,
            y: -58.0,
            z: 0.5,
        },
        facing(),
    );
    g.handle_move(
        i,
        Some(Position {
            x: 0.5,
            y: -59.0,
            z: 0.5,
        }),
        None,
        false,
    );
    g.players[i].attack_ticks = 20;
    g.attack(i, target);
    assert_eq!(g.mobs[&target].appearance().health, 4.0);
}

#[test]
fn sprinting_or_incomplete_charge_prevents_a_falling_critical() {
    for (sprinting, ticks, expected) in [(true, 20, 6.0), (false, 1, 9.15392)] {
        let mut g = game(4, 4);
        let c = loaded(&mut g, "hunter", 2);
        let cow = composter_data::entities::id("minecraft:cow").unwrap();
        let target = g.spawn_mob(cow, tpos(2.5, 0.5)).unwrap();
        step(&mut g);
        give(
            &mut g,
            &c,
            Slot::Inventory(0),
            Some(with("wooden_sword", &[])),
        );
        let i = index_of(&g, &c);
        g.players[i].attack_ticks = ticks;
        g.players[i].on_ground = false;
        g.players[i].fall_distance = 0.5;
        g.players[i].sprinting = sprinting;
        g.attack(i, target);
        let health = g.mobs[&target].appearance().health;
        assert!((health - expected).abs() < 0.001, "{health}");
    }
}

#[test]
fn blindness_water_and_climbable_prevent_a_falling_critical() {
    for condition in ["blindness", "water", "ladder"] {
        let mut g = game(4, 4);
        let c = loaded(&mut g, "hunter", 2);
        let cow = composter_data::entities::id("minecraft:cow").unwrap();
        let target = g.spawn_mob(cow, tpos(2.5, 0.5)).unwrap();
        step(&mut g);
        give(
            &mut g,
            &c,
            Slot::Inventory(0),
            Some(with("wooden_sword", &[])),
        );
        let i = index_of(&g, &c);
        g.players[i].attack_ticks = 20;
        g.players[i].on_ground = false;
        g.players[i].fall_distance = 0.5;
        match condition {
            "blindness" => g.players[i].effects.push(composter_world::EffectInstance::new(
                crate::game::effects::ids::BLINDNESS,
                100,
                0,
            )),
            "water" => set(&mut g, BlockPos::new(0, -60, 0), "minecraft:water"),
            "ladder" => set(&mut g, BlockPos::new(0, -60, 0), "minecraft:vine"),
            _ => unreachable!(),
        }
        g.attack(i, target);
        assert_eq!(g.mobs[&target].appearance().health, 6.0, "{condition}");
    }
}

#[test]
fn sweep_requires_movement_below_the_speed_threshold() {
    for (movement, should_sweep) in [(0.1, true), (0.3, false)] {
        let mut g = game(4, 4);
        let c = loaded(&mut g, "hunter", 2);
        let cow = composter_data::entities::id("minecraft:cow").unwrap();
        let primary = g.spawn_mob(cow, tpos(2.5, 0.5)).unwrap();
        let adjacent = g.spawn_mob(cow, tpos(2.5, 1.9)).unwrap();
        step(&mut g);
        give(
            &mut g,
            &c,
            Slot::Inventory(0),
            Some(with("wooden_sword", &[])),
        );
        let i = index_of(&g, &c);
        let mut pos = g.players[i].position;
        pos.x += movement;
        g.handle_move(i, Some(pos), None, true);
        g.players[i].attack_ticks = 20;
        g.attack(i, primary);
        assert_eq!(
            g.mobs[&adjacent].appearance().health < 10.0,
            should_sweep,
            "{movement}"
        );
    }
}

#[test]
fn client_tick_end_clears_known_movement_after_an_empty_tick() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "hunter", 2);
    step(&mut g);
    let i = index_of(&g, &c);
    let mut pos = g.players[i].position;
    pos.x += 0.3;
    g.handle_move(i, Some(pos), None, true);
    c.send(ClientAction::ClientTickEnd);
    step(&mut g);
    assert!((g.players[i].known_movement[0] - 0.3).abs() < 1e-6);
    c.send(ClientAction::ClientTickEnd);
    step(&mut g);
    assert_eq!(g.players[i].known_movement, [0.0; 3]);
}

#[test]
fn sweeping_edge_hits_neighbours_of_the_target() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "hunter", 2);
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let main = g.spawn_mob(cow, tpos(2.5, 0.5)).unwrap();
    let beside = g.spawn_mob(cow, tpos(2.5, 1.9)).unwrap();
    let far = g.spawn_mob(cow, tpos(2.5, 6.0)).unwrap();
    step(&mut g);
    let sword = with("wooden_sword", &[("sweeping_edge", 2)]);
    give(&mut g, &c, Slot::Inventory(0), Some(sword));
    g.players[0].attack_ticks = 20;
    c.drain();
    c.send(ClientAction::Attack { target: main });
    step(&mut g);
    assert_eq!(g.mobs[&main].appearance().health, 6.0);
    // 1 + 2/3 of the 4 points of the sword = 3.667 on the cow beside it.
    let hurt = 10.0 - g.mobs[&beside].appearance().health;
    assert!((hurt - (1.0 + 2.0 / 3.0 * 4.0)).abs() < 1e-3, "{hurt}");
    assert_eq!(g.mobs[&far].appearance().health, 10.0);
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::SweepAttack { .. }))
    );

    // Without a sword nothing sweeps.
    let axe = with("wooden_axe", &[]);
    give(&mut g, &c, Slot::Inventory(0), Some(axe));
    g.players[0].attack_ticks = 20;
    let before = g.mobs[&beside].appearance().health;
    c.send(ClientAction::Attack { target: main });
    step(&mut g);
    assert_eq!(g.mobs[&beside].appearance().health, before);
}

fn boots_world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "walker", 2);
    step(&mut g);
    (g, c)
}

fn block_name(g: &Game, pos: BlockPos) -> &'static str {
    composter_data::blocks::name(g.block_at(pos).unwrap()).unwrap()
}

fn set(g: &mut Game, pos: BlockPos, name: &str) {
    let state = composter_data::blocks::default_state(name).unwrap();
    g.apply_block_changes(&[(pos, state)], crate::game::blocks::ContainerFate::Discard);
}

fn attribute_updates(c: &mut Client) -> Vec<crate::session::AttributeSnapshot> {
    c.drain()
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::AttributeModifiers { attributes } => Some(attributes),
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn frost_walker_freezes_still_water_and_the_ice_melts_back() {
    let (mut g, c) = boots_world();
    let base = player(&g, &c).position;
    let (bx, bz) = (base.x.floor() as i32, base.z.floor() as i32);
    // A pond one block below the feet.
    for x in bx - 6..=bx + 6 {
        for z in bz - 6..=bz + 6 {
            set(&mut g, BlockPos::new(x, -61, z), "minecraft:water");
        }
    }
    give(
        &mut g,
        &c,
        Slot::Inventory(crate::session::FEET_SLOT),
        Some(with("diamond_boots", &[("frost_walker", 2)])),
    );
    step(&mut g);
    let under = BlockPos::new(bx, -61, bz);
    assert_eq!(block_name(&g, under), "minecraft:frosted_ice");
    // Radius 4: a block 3 away freezes, one 5 away does not.
    assert_eq!(
        block_name(&g, BlockPos::new(bx + 3, -61, bz)),
        "minecraft:frosted_ice"
    );
    assert_eq!(
        block_name(&g, BlockPos::new(bx + 5, -61, bz)),
        "minecraft:water"
    );
    // Without the boots it melts: age 0 -> 3 and then water again.
    give(&mut g, &c, Slot::Inventory(crate::session::FEET_SLOT), None);
    for _ in 0..6000 {
        step(&mut g);
        if block_name(&g, under) == "minecraft:water" {
            return;
        }
    }
    panic!("the frosted ice never melted: {}", block_name(&g, under));
}

#[test]
fn frost_walker_leaves_water_occupied_by_a_mob_unfrozen() {
    let (mut g, c) = boots_world();
    let base = player(&g, &c).position;
    let (x, z) = (base.x.floor() as i32 + 2, base.z.floor() as i32);
    let occupied = BlockPos::new(x, -61, z);
    let clear = BlockPos::new(x + 1, -61, z);
    set(&mut g, occupied, "minecraft:water");
    set(&mut g, clear, "minecraft:water");
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    g.spawn_mob(
        cow,
        Position {
            x: f64::from(x) + 0.5,
            y: -61.0,
            z: f64::from(z) + 0.5,
        },
    )
    .unwrap();
    give(
        &mut g,
        &c,
        Slot::Inventory(FEET_SLOT),
        Some(with("diamond_boots", &[("frost_walker", 2)])),
    );
    step(&mut g);
    assert_eq!(block_name(&g, occupied), "minecraft:water");
    assert_eq!(block_name(&g, clear), "minecraft:frosted_ice");
}

#[test]
fn removing_frosted_ice_melts_isolated_neighbours_in_a_chain() {
    let (mut g, c) = boots_world();
    let base = player(&g, &c).position;
    let x = base.x.floor() as i32;
    let z = base.z.floor() as i32 + 3;
    for dx in 0..4 {
        set(
            &mut g,
            BlockPos::new(x + dx, -60, z),
            "minecraft:frosted_ice",
        );
    }
    set(&mut g, BlockPos::new(x, -60, z), "minecraft:air");
    for dx in 1..4 {
        assert_eq!(
            block_name(&g, BlockPos::new(x + dx, -60, z)),
            "minecraft:water"
        );
    }
}

#[test]
fn frost_neighbour_update_keeps_ice_with_two_neighbours() {
    let (mut g, c) = boots_world();
    let base = player(&g, &c).position;
    let x = base.x.floor() as i32;
    let z = base.z.floor() as i32 + 3;
    for dx in 0..3 {
        for dz in 0..3 {
            set(
                &mut g,
                BlockPos::new(x + dx, -60, z + dz),
                "minecraft:frosted_ice",
            );
        }
    }
    set(&mut g, BlockPos::new(x, -60, z), "minecraft:air");
    for dx in 0..3 {
        for dz in 0..3 {
            if dx != 0 || dz != 0 {
                assert_eq!(
                    block_name(&g, BlockPos::new(x + dx, -60, z + dz)),
                    "minecraft:frosted_ice"
                );
            }
        }
    }
}

#[test]
fn removing_unrelated_block_does_not_melt_frosted_ice() {
    let (mut g, c) = boots_world();
    let base = player(&g, &c).position;
    let ice = BlockPos::new(base.x.floor() as i32 + 3, -60, base.z.floor() as i32);
    let stone = BlockPos::new(ice.x + 1, ice.y, ice.z);
    set(&mut g, ice, "minecraft:frosted_ice");
    set(&mut g, stone, "minecraft:stone");
    set(&mut g, stone, "minecraft:air");
    assert_eq!(block_name(&g, ice), "minecraft:frosted_ice");
}

#[test]
fn frosted_ice_placed_directly_schedules_its_own_tick() {
    let (mut g, c) = boots_world();
    let base = player(&g, &c).position;
    let pos = BlockPos::new(base.x.floor() as i32 + 3, -60, base.z.floor() as i32);
    set(&mut g, pos, "minecraft:frosted_ice");
    assert_eq!(g.chunks.pending_tick(pos), Some("minecraft:frosted_ice"));
    set(&mut g, pos, "minecraft:air");
    assert_ne!(g.chunks.pending_tick(pos), Some("minecraft:frosted_ice"));
}

#[test]
fn frosted_ice_in_the_end_ignores_sky_light_but_uses_block_light() {
    let (mut g, c) = boots_world();
    let base = player(&g, &c).position;
    let pos = BlockPos::new(base.x.floor() as i32 + 3, -60, base.z.floor() as i32);
    set(&mut g, pos, "minecraft:frosted_ice");
    let ice = g.block_at(pos).unwrap();
    let chunk = g.chunks.get(pos.chunk()).unwrap();
    assert_eq!(
        chunk.block_light((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize),
        0
    );
    assert!(chunk.sky_light((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize) > 11);
    g.dim = composter_world::Dimension::End;
    g.tick_frosted_ice(pos, ice);
    assert_eq!(
        g.block_at(pos),
        Some(ice),
        "sky light alone must not age End ice"
    );
    set(
        &mut g,
        BlockPos::new(pos.x + 1, pos.y, pos.z),
        "minecraft:glowstone",
    );
    g.tick_frosted_ice(pos, ice);
    assert_ne!(g.block_at(pos), Some(ice), "block light ages End ice");
}

#[test]
fn soul_speed_and_depth_strider_send_attribute_modifiers() {
    let (mut g, mut c) = boots_world();
    let base = player(&g, &c).position;
    let (bx, bz) = (base.x.floor() as i32, base.z.floor() as i32);
    set(&mut g, BlockPos::new(bx, -61, bz), "minecraft:soul_sand");
    c.drain();
    give(
        &mut g,
        &c,
        Slot::Inventory(crate::session::FEET_SLOT),
        Some(with("diamond_boots", &[("soul_speed", 3)])),
    );
    step(&mut g);
    let sent = attribute_updates(&mut c);
    let speed = sent
        .iter()
        .find(|a| a.attribute == 26)
        .expect("a movement speed update");
    let soul = speed
        .modifiers
        .iter()
        .find(|m| m.0.contains("soul_speed"))
        .expect("the soul speed modifier");
    assert!((soul.1 - (0.0405 + 0.0105 * 2.0)).abs() < 1e-9, "{soul:?}");
    assert_eq!(speed.base, 0.1);
    let efficiency = sent.iter().find(|a| a.attribute == 25).unwrap();
    assert_eq!(efficiency.modifiers[0].1, 1.0);
    // Stepping onto ordinary ground on the ground removes both.
    player_mut(&mut g, &c).position.x += 1.0;
    step(&mut g);
    let cleared = attribute_updates(&mut c);
    assert!(
        cleared
            .iter()
            .filter(|a| a.attribute == 25)
            .all(|a| a.modifiers.is_empty())
    );
    assert!(cleared.iter().any(|a| a.attribute == 25));

    // Depth Strider: a third of a block of water efficiency per level.
    give(
        &mut g,
        &c,
        Slot::Inventory(crate::session::FEET_SLOT),
        Some(with("diamond_boots", &[("depth_strider", 3)])),
    );
    step(&mut g);
    let depth = attribute_updates(&mut c)
        .into_iter()
        .find(|a| a.attribute == 37)
        .expect("a water movement efficiency update");
    assert!((depth.modifiers[0].1 - 1.0).abs() < 1e-6, "{depth:?}");
}
