//! Mob AI gaps, fifth batch: attacker attribution of projectiles and explosions (`hurt_mob_from`), `isAlliedTo` for the
//! player target selection of hostile mobs, the panda's state flags, idle goals, feeding and breeding, the ocelot's
//! trust sync and `removeWhenFarAway`, and the killer bunny's custom name.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use super::*;
use crate::session::{ExtraValue, GameMode};

fn block(name: &str) -> BlockState {
    composter_data::blocks::default_state(name).unwrap()
}

fn spawn(g: &mut Game, name: &str, x: f64, y: f64, z: f64) -> i32 {
    let id = g.spawn_mob(composter_data::entities::id(name).unwrap(), Position { x, y, z }).unwrap();
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    id
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn join_team(g: &mut Game, member: &str) {
    if g.world.scoreboard.team("allies").is_none() {
        g.world.scoreboard.teams.push(composter_world::scoreboard::Team::new("allies"));
    }
    let team = g.world.scoreboard.teams.iter_mut().find(|t| t.name == "allies").unwrap();
    team.members.insert(member.to_owned());
}

fn set_genes(g: &mut Game, id: i32, main: &str, hidden: &str) {
    let m = g.mobs.get_mut(&id).unwrap();
    m.common.extra.insert("MainGene", main);
    m.common.extra.insert("HiddenGene", hidden);
}

fn extra(g: &Game, id: i32, field: &str) -> Option<ExtraValue> {
    g.mobs[&id].appearance().pose.extra.iter().flatten().find(|e| e.field == field).map(|e| e.value)
}

// ---- attacker attribution ----

#[test]
fn damage_from_a_mobs_projectile_is_attributed_to_the_mob() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let skeleton = spawn(&mut g, "minecraft:skeleton", 20.5, -60.0, 20.5);
    let wolf = spawn(&mut g, "minecraft:wolf", 24.5, -60.0, 20.5);
    run(&mut g, 2);
    let at = g.mobs[&wolf].position;
    assert!(g.hurt_mob_from(skeleton, wolf, at, 3.0));
    assert_eq!(g.revenge_mob(wolf), Some(skeleton), "`DamageSource.getEntity` is the shooter");
    // A projectile of a player (or nobody) is no mob attacker.
    let bystander = spawn(&mut g, "minecraft:wolf", 26.5, -60.0, 20.5);
    run(&mut g, 2);
    assert!(g.hurt_mob_from(0, bystander, at, 3.0));
    assert_eq!(g.revenge_mob(bystander), None);
}

#[test]
fn a_creepers_explosion_marks_the_mobs_it_hurts_with_the_creeper() {
    use crate::game::explosion::{Interaction, Source, Spec};
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let creeper = spawn(&mut g, "minecraft:creeper", 20.5, -60.0, 20.5);
    let wolf = spawn(&mut g, "minecraft:iron_golem", 21.5, -60.0, 22.5);
    run(&mut g, 2);
    let at = g.mobs[&creeper].position;
    g.explode(Spec {
        center: [at.x, at.y + 0.5, at.z],
        radius: 3.0,
        fire: false,
        interaction: Interaction::Keep,
        source: Source { mob: Some(creeper), entity: true },
    });
    assert!(g.mobs[&wolf].health < g.mobs[&wolf].attributes.health, "the golem was hurt");
    assert!(g.mobs[&wolf].beh.fauna.revenge.is_some_and(|(u, _)| u == g.mobs[&creeper].uuid));
    // An explosion of nobody leaves no attacker.
    let pig = spawn(&mut g, "minecraft:pig", 20.5, -60.0, 24.5);
    run(&mut g, 2);
    g.explode(Spec {
        center: [20.5, -59.5, 24.5],
        radius: 3.0,
        fire: false,
        interaction: Interaction::Keep,
        source: Source { mob: None, entity: true },
    });
    assert!(g.mobs[&pig].beh.fauna.revenge.is_none());
}

// ---- isAlliedTo for player targets ----

#[test]
fn hostile_mobs_do_not_pick_a_player_on_their_team_as_a_target() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "teammate", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let p = g.players[i].position;
    let zombie = spawn(&mut g, "minecraft:zombie", p.x + 4.0, p.y, p.z);
    let spider = spawn(&mut g, "minecraft:spider", p.x, p.y, p.z + 4.0);
    assert!(g.nearest_player_for(zombie, p, 40.0, |_, _| true).is_some());
    assert_eq!(g.prey_for(spider).len(), 1);
    let (z, s, name) = (g.mobs[&zombie].uuid.to_string(), g.mobs[&spider].uuid.to_string(), g.players[i].profile.name.clone());
    join_team(&mut g, &name);
    join_team(&mut g, &z);
    assert!(g.nearest_player_for(zombie, p, 40.0, |_, _| true).is_none(), "an ally is no target");
    assert!(g.nearest_player(p, 40.0, |_, _| true).is_some(), "the plain search still sees the player");
    assert_eq!(g.prey_for(spider).len(), 1, "the spider is on no team");
    join_team(&mut g, &s);
    assert!(g.prey_for(spider).is_empty());
    // The zombie does not chase its teammate.
    let health = g.players[i].health;
    run(&mut g, 120);
    assert_eq!(g.players[i].health, health);
}

// ---- panda ----

#[test]
fn a_panda_baby_inherits_one_gene_from_each_parent() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let a = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    let b = spawn(&mut g, "minecraft:panda", 22.5, -60.0, 20.5);
    set_genes(&mut g, a, "lazy", "lazy");
    set_genes(&mut g, b, "playful", "playful");
    let kind = g.mobs[&a].kind;
    let (mut main_lazy, mut hidden_lazy, mut main_playful, mut hidden_playful, mut total) = (0, 0, 0, 0, 0);
    for _ in 0..80 {
        let baby = g.spawn_baby_mob(kind, Position { x: 21.5, y: -60.0, z: 22.5 }).unwrap();
        g.panda_birth(baby, a, b);
        let (main, hidden) = g.mobs[&baby].panda_genes();
        let name = |gene| format!("{gene:?}");
        main_lazy += usize::from(name(main) == "Lazy");
        main_playful += usize::from(name(main) == "Playful");
        hidden_lazy += usize::from(name(hidden) == "Lazy");
        hidden_playful += usize::from(name(hidden) == "Playful");
        total += 1;
    }
    // Each baby gets one of each, in random order, and a gene mutates 1 time in 32 (to anything).
    assert!(main_lazy + main_playful >= total - 12, "{main_lazy} {main_playful}");
    assert!(hidden_lazy + hidden_playful >= total - 12);
    assert!(main_lazy > 15 && main_playful > 15 && hidden_lazy > 15 && hidden_playful > 15);
}

#[test]
fn a_weak_baby_panda_has_ten_health_and_a_lazy_one_is_slow() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let a = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    let b = spawn(&mut g, "minecraft:panda", 22.5, -60.0, 20.5);
    set_genes(&mut g, a, "weak", "weak");
    set_genes(&mut g, b, "weak", "weak");
    let kind = g.mobs[&a].kind;
    let mut weak = 0;
    for _ in 0..30 {
        let baby = g.spawn_baby_mob(kind, Position { x: 21.5, y: -60.0, z: 22.5 }).unwrap();
        g.panda_birth(baby, a, b);
        let m = &g.mobs[&baby];
        if format!("{:?}", m.panda_variant()) == "Weak" {
            weak += 1;
            assert_eq!(m.attributes.health, 10.0);
            assert!(m.health <= 10.0);
        } else {
            assert!(m.attributes.health == 20.0 || format!("{:?}", m.panda_variant()) == "Lazy");
        }
    }
    assert!(weak >= 20, "{weak}");
}

#[test]
fn a_panda_in_love_without_bamboo_nearby_is_unhappy_and_with_bamboo_it_breeds() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let a = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    assert!(!g.panda_breed_ok(a), "no bamboo within 7 blocks");
    assert_eq!(g.mobs[&a].beh.fauna.panda.unhappy_counter, 32);
    let first = g.mobs[&a].beh.fauna.panda.unhappy_cooldown;
    assert_eq!(first, g.ticks + 600);
    // Unhappy pandas count the counter down and do not breed meanwhile.
    run(&mut g, 3);
    assert!(g.mobs[&a].beh.fauna.panda.unhappy_counter < 32);
    assert!(!g.panda_breed_ok(a));
    run(&mut g, 40);
    assert_eq!(g.mobs[&a].beh.fauna.panda.unhappy_counter, 0);
    // Bamboo at the same height, 7 blocks away: found.
    let pos = g.mobs[&a].position;
    let here = BlockPos::new(pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32);
    g.set_block(BlockPos::new(here.x + 7, here.y, here.z), block("minecraft:bamboo"));
    assert!(g.panda_breed_ok(a));
    // Bamboo 8 blocks away is out of reach.
    let b = spawn(&mut g, "minecraft:panda", 40.5, -60.0, 20.5);
    let pos = g.mobs[&b].position;
    let there = BlockPos::new(pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32);
    g.set_block(BlockPos::new(there.x + 8, there.y, there.z), block("minecraft:bamboo"));
    assert!(!g.panda_breed_ok(b));
}

#[test]
fn feeding_bamboo_to_two_adult_pandas_with_bamboo_nearby_makes_a_baby() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "breeder", 2);
    set_mode(&mut g, &c, GameMode::Creative);
    let i = index_of(&g, &c);
    g.set_block(BlockPos::new(23, -60, 22), block("minecraft:bamboo"));
    let a = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    let b = spawn(&mut g, "minecraft:panda", 22.5, -60.0, 20.5);
    for id in [a, b] {
        g.mobs.get_mut(&id).unwrap().persistence_required = false;
        g.mobs.get_mut(&id).unwrap().love_ticks = 0;
    }
    let stack = stack("minecraft:bamboo", 5);
    let slot = g.hand_slot(i, crate::session::Hand::Main);
    g.players[i].inventory[slot] = Some(stack);
    for id in [a, b] {
        assert!(g.panda_feed(i, id, crate::session::Hand::Main), "bamboo starts love mode");
        assert!(g.mobs[&id].love_ticks > 0);
    }
    let before = g.mobs.len();
    run(&mut g, 300);
    assert!(g.mobs.len() > before, "a baby panda was born");
    assert!(g.mobs.values().any(|m| m.name == "minecraft:panda" && m.baby_ticks > 0));
}

#[test]
fn a_sneezing_baby_panda_counts_twenty_ticks_and_makes_adults_jump() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let kind = composter_data::entities::id("minecraft:panda").unwrap();
    let baby = g.spawn_baby_mob(kind, Position { x: 20.5, y: -60.0, z: 20.5 }).unwrap();
    g.mobs.get_mut(&baby).unwrap().persistence_required = true;
    let adult = spawn(&mut g, "minecraft:panda", 24.5, -60.0, 20.5);
    run(&mut g, 3);
    g.mobs.get_mut(&baby).unwrap().beh.fauna.panda.sneezing = true;
    run(&mut g, 2);
    assert_eq!(extra(&g, baby, "DATA_ID_FLAGS"), Some(ExtraValue::Byte(2)) , "the sneezing flag");
    assert!(g.mobs[&baby].beh.fauna.panda.sneeze_counter >= 1);
    let mut jumped = false;
    for _ in 0..30 {
        step(&mut g);
        jumped |= g.mobs[&adult].velocity.y > 0.2 && !g.mobs[&adult].on_ground;
    }
    assert!(!g.mobs[&baby].beh.fauna.panda.sneezing, "the sneeze ends after 20 ticks");
    assert_eq!(g.mobs[&baby].beh.fauna.panda.sneeze_counter, 0);
    assert!(jumped, "`afterSneeze` makes adults within 10 blocks jump");
}

#[test]
fn a_rolling_panda_moves_for_thirty_two_ticks_and_cannot_act() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let panda = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    set_genes(&mut g, panda, "playful", "playful");
    run(&mut g, 3);
    let start = g.mobs[&panda].position;
    g.mobs.get_mut(&panda).unwrap().beh.fauna.panda.rolling = true;
    run(&mut g, 2);
    assert!(!g.panda_can_act(panda));
    assert_eq!(extra(&g, panda, "DATA_ID_FLAGS"), Some(ExtraValue::Byte(4)));
    run(&mut g, 40);
    assert!(!g.mobs[&panda].beh.fauna.panda.rolling);
    let end = g.mobs[&panda].position;
    assert!((end.x - start.x).hypot(end.z - start.z) > 0.5, "it rolled forward: {start:?} -> {end:?}");
}

#[test]
fn a_lazy_panda_lies_on_its_back_and_any_click_gets_it_up() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let panda = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    set_genes(&mut g, panda, "lazy", "lazy");
    let mut lay = false;
    for _ in 0..4000 {
        step(&mut g);
        if g.mobs[&panda].beh.fauna.panda.on_back {
            lay = true;
            break;
        }
    }
    assert!(lay, "`PandaLieOnBackGoal` is 1 in 400 per tick");
    assert!(!g.panda_can_act(panda));
    assert_eq!(extra(&g, panda, "DATA_ID_FLAGS"), Some(ExtraValue::Byte(16)));
    assert_eq!(g.panda_interact_early(panda), Some(true));
    assert!(!g.mobs[&panda].beh.fauna.panda.on_back);
    assert_eq!(g.panda_interact_early(panda), None);
}

#[test]
fn a_panda_picks_up_bamboo_from_the_ground_sits_and_eats_it() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let panda = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    set_genes(&mut g, panda, "normal", "normal");
    let item = g.spawn_item_raw(Position { x: 24.5, y: -60.0, z: 20.5 }, stack("minecraft:bamboo", 1), Velocity::default(), 0).unwrap();
    let mut sat = false;
    let mut held = false;
    for _ in 0..400 {
        step(&mut g);
        sat |= g.mobs[&panda].beh.fauna.panda.sitting;
        held |= g.mobs[&panda].equipment("mainhand") == Some("minecraft:bamboo");
        if held && sat {
            break;
        }
    }
    assert!(held, "it walked to the bamboo and picked it up");
    assert!(sat, "it sat down");
    assert!(!g.items.contains_key(&item));
    // Sitting with food in the mouth it starts eating (1 in 80 per tick), then the item is gone.
    let mut ate = false;
    let mut finished = false;
    for _ in 0..3000 {
        step(&mut g);
        ate |= g.mobs[&panda].beh.fauna.panda.eat_counter > 0;
        if ate && g.mobs[&panda].equipment("mainhand").is_none() {
            finished = true;
            break;
        }
        if !g.mobs.contains_key(&panda) || g.mobs[&panda].equipment("mainhand").is_none() {
            // The goal ended by chance and the held item was dropped.
            break;
        }
    }
    assert!(ate, "`EAT_COUNTER` counts");
    assert!(finished || g.mobs[&panda].equipment("mainhand").is_none());
}

#[test]
fn feeding_an_adult_panda_that_cannot_breed_makes_it_sit_and_eat() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "feeder", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let panda = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    set_genes(&mut g, panda, "normal", "normal");
    g.mobs.get_mut(&panda).unwrap().breed_cooldown = 6000;
    let slot = g.hand_slot(i, crate::session::Hand::Main);
    g.players[i].inventory[slot] = Some(stack("minecraft:bamboo", 3));
    assert!(g.panda_feed(i, panda, crate::session::Hand::Main));
    assert_eq!(g.mobs[&panda].equipment("mainhand"), Some("minecraft:bamboo"));
    assert!(g.mobs[&panda].beh.fauna.panda.sitting);
    assert_eq!(g.mobs[&panda].beh.fauna.panda.eat_counter, 1);
    assert_eq!(g.players[i].inventory[slot].as_ref().map(|s| s.count), Some(2));
    // A sitting panda refuses another one.
    assert!(!g.panda_feed(i, panda, crate::session::Hand::Main));
    assert_eq!(g.players[i].inventory[slot].as_ref().map(|s| s.count), Some(2));
}

#[test]
fn bamboo_makes_an_angry_panda_forget_its_target() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "feeder", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let panda = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    set_genes(&mut g, panda, "normal", "normal");
    g.mobs.get_mut(&panda).unwrap().ai.provoked_until = g.ticks + 600;
    let slot = g.hand_slot(i, crate::session::Hand::Main);
    g.players[i].inventory[slot] = Some(stack("minecraft:bamboo", 3));
    assert!(g.panda_feed(i, panda, crate::session::Hand::Main));
    assert!(g.mobs[&panda].beh.fauna.panda.got_bamboo, "`gotBamboo`");
    assert_eq!(g.mobs[&panda].ai.provoked_until, 0, "`PandaHurtByTargetGoal` drops the target");
}

#[test]
fn panda_data_carries_the_genes_and_flags() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let panda = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    set_genes(&mut g, panda, "aggressive", "brown");
    g.mobs.get_mut(&panda).unwrap().beh.fauna.panda.sitting = true;
    assert_eq!(extra(&g, panda, "MAIN_GENE_ID"), Some(ExtraValue::Byte(6)));
    assert_eq!(extra(&g, panda, "HIDDEN_GENE_ID"), Some(ExtraValue::Byte(4)));
    assert_eq!(extra(&g, panda, "DATA_ID_FLAGS"), Some(ExtraValue::Byte(8)));
}

// ---- ocelot ----

#[test]
fn an_ocelots_trust_is_sent_to_clients() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let ocelot = spawn(&mut g, "minecraft:ocelot", 20.5, -60.0, 20.5);
    assert_eq!(extra(&g, ocelot, "DATA_TRUSTING"), Some(ExtraValue::Bool(false)));
    g.mobs.get_mut(&ocelot).unwrap().set_flag("Trusting", true);
    assert_eq!(extra(&g, ocelot, "DATA_TRUSTING"), Some(ExtraValue::Bool(true)));
}

#[test]
fn an_ocelot_despawns_far_away_only_when_it_does_not_trust_and_is_old() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let ocelot = spawn(&mut g, "minecraft:ocelot", 20.5, -60.0, 20.5);
    g.mobs.get_mut(&ocelot).unwrap().persistence_required = false;
    assert!(!g.mobs[&ocelot].removable_when_far(), "`tickCount > 2400` is not reached yet");
    g.mobs.get_mut(&ocelot).unwrap().beh.age = 2401;
    assert!(g.mobs[&ocelot].removable_when_far());
    g.mobs.get_mut(&ocelot).unwrap().set_flag("Trusting", true);
    assert!(!g.mobs[&ocelot].removable_when_far(), "a trusting ocelot stays");
    g.mobs.get_mut(&ocelot).unwrap().set_flag("Trusting", false);
    g.mobs.get_mut(&ocelot).unwrap().persistence_required = true;
    assert!(!g.mobs[&ocelot].removable_when_far());
    // The age counts the ticks of an ocelot.
    let cat = spawn(&mut g, "minecraft:ocelot", 24.5, -60.0, 20.5);
    run(&mut g, 5);
    assert!(g.mobs[&cat].beh.age >= 4);
    // A cow never despawns.
    let cow = spawn(&mut g, "minecraft:cow", 28.5, -60.0, 20.5);
    g.mobs.get_mut(&cow).unwrap().persistence_required = false;
    assert!(!g.mobs[&cow].removable_when_far());
}

// ---- killer bunny ----

#[test]
fn a_killer_bunny_is_named_killer_bunny_unless_it_has_a_name() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let bunny = spawn(&mut g, "minecraft:rabbit", 20.5, -60.0, 20.5);
    g.mobs.get_mut(&bunny).unwrap().common.extra.insert("RabbitType", 99);
    run(&mut g, 3);
    let name = g.mobs[&bunny].common.extra.get("CustomName").cloned();
    match name {
        Some(composter_nbt::Tag::Compound(c)) => assert_eq!(c.get_str("translate"), Some("entity.minecraft.killer_bunny")),
        other => panic!("expected a translatable name, got {other:?}"),
    }
    let named = spawn(&mut g, "minecraft:rabbit", 24.5, -60.0, 20.5);
    {
        let m = g.mobs.get_mut(&named).unwrap();
        m.common.extra.insert("RabbitType", 99);
        m.common.extra.insert("CustomName", "Bugs");
    }
    run(&mut g, 3);
    assert_eq!(g.mobs[&named].common.extra.get_str("CustomName"), Some("Bugs"), "`!hasCustomName()`");
    let plain = spawn(&mut g, "minecraft:rabbit", 28.5, -60.0, 20.5);
    run(&mut g, 3);
    assert!(g.mobs[&plain].common.extra.get("CustomName").is_none());
}
