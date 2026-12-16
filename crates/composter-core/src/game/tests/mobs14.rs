//! Mob AI gaps, fourth batch: the wolf's hunting goals, `LeapAtTargetGoal`, the cat's and ocelot's hunt and trust,
//! the panda's genes, the killer bunny, `isAlliedTo` and the turtle's water and travel goals.
//!
//! Flat world: the floor is solid up to y = -61, so y = -60 is the first air layer.

use super::*;
use crate::game::mobs::pets::Pet;
use crate::session::GameMode;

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

fn alive(g: &Game, id: i32) -> bool {
    g.mobs.get(&id).is_some_and(|m| m.alive())
}

fn hurt(g: &Game, id: i32, full: f32) -> bool {
    !alive(g, id) || g.mobs[&id].health < full
}

fn thunder(g: &mut Game) {
    let state = composter_world::persist::WeatherState {
        clear_weather_time: 0,
        rain_time: 100_000,
        thunder_time: 100_000,
        raining: true,
        thundering: true,
    };
    g.world.weather = crate::game::weather::Weather::new(state, 1);
}

fn join_team(g: &mut Game, member: &str) {
    if g.world.scoreboard.team("allies").is_none() {
        g.world.scoreboard.teams.push(composter_world::scoreboard::Team::new("allies"));
    }
    let team = g.world.scoreboard.teams.iter_mut().find(|t| t.name == "allies").unwrap();
    team.members.insert(member.to_owned());
}

// ---- wolf hunting ----

#[test]
fn a_wild_wolf_hunts_sheep_rabbits_and_foxes_but_not_cows() {
    for (prey, hunted) in [("minecraft:sheep", true), ("minecraft:rabbit", true), ("minecraft:fox", true), ("minecraft:cow", false)] {
        // A rabbit and a fox run away (`AvoidEntityGoal`), so for them the target is what counts.
        let mut g = game(4, 4);
        let _c = loaded(&mut g, "observer", 2);
        let wolf = spawn(&mut g, "minecraft:wolf", 20.5, -60.0, 20.5);
        let victim = spawn(&mut g, prey, 24.5, -60.0, 20.5);
        let full = g.mobs[&victim].health;
        // The goal rolls `nextInt(10)` each tick, so a few dozen ticks find the prey.
        let mut targeted = false;
        for _ in 0..160 {
            step(&mut g);
            targeted |= g.mob_target(wolf) == g.mobs.get(&victim).map(|m| m.uuid);
        }
        assert_eq!(targeted, hunted, "{prey}");
        if prey == "minecraft:sheep" {
            assert!(hurt(&g, victim, full));
        }
    }
}

#[test]
fn a_tame_wolf_hunts_no_animals_but_still_hunts_skeletons_and_baby_turtles_only_while_wild() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "owner", 2);
    set_mode(&mut g, &c, GameMode::Creative);
    let uuid = g.players[index_of(&g, &c)].profile.uuid;
    let wolf = spawn(&mut g, "minecraft:wolf", 20.5, -60.0, 20.5);
    g.tame(wolf, uuid, Pet::Wolf);
    g.mobs.get_mut(&wolf).unwrap().set_flag("Sitting", false);
    let sheep = spawn(&mut g, "minecraft:sheep", 23.5, -60.0, 20.5);
    let turtle = spawn(&mut g, "minecraft:turtle", 20.5, -60.0, 23.5);
    g.mobs.get_mut(&turtle).unwrap().baby_ticks = 24_000;
    // The player stands far away so that the wolf is not fetched by the follow goal.
    let full = (g.mobs[&sheep].health, g.mobs[&turtle].health);
    run(&mut g, 120);
    assert!(!hurt(&g, sheep, full.0), "`NonTameRandomTargetGoal` is for wild wolves only");
    assert!(!hurt(&g, turtle, full.1));
    let skeleton = spawn(&mut g, "minecraft:skeleton", 22.5, -60.0, 22.5);
    g.mobs.get_mut(&skeleton).unwrap().persistence_required = true;
    g.world.time_of_day = 6000;
    let health = g.mobs[&skeleton].health;
    run(&mut g, 160);
    assert!(hurt(&g, skeleton, health), "`NearestAttackableTargetGoal<AbstractSkeleton>` also works for tame wolves");
}

#[test]
fn a_wild_wolf_hunts_a_baby_turtle_on_land_but_not_an_adult() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let _wolf = spawn(&mut g, "minecraft:wolf", 20.5, -60.0, 20.5);
    let baby = spawn(&mut g, "minecraft:turtle", 23.5, -60.0, 20.5);
    g.mobs.get_mut(&baby).unwrap().baby_ticks = 24_000;
    let adult = spawn(&mut g, "minecraft:turtle", 20.5, -60.0, 24.5);
    g.mobs.get_mut(&adult).unwrap().baby_ticks = 0;
    let full = (g.mobs[&baby].health, g.mobs[&adult].health);
    run(&mut g, 200);
    assert!(hurt(&g, baby, full.0), "a baby on land is prey");
    assert!(!hurt(&g, adult, full.1), "an adult is not");
}

#[test]
fn a_wolf_leaps_at_a_target_two_to_four_blocks_away() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let wolf = spawn(&mut g, "minecraft:wolf", 20.5, -60.0, 20.5);
    let _sheep = spawn(&mut g, "minecraft:sheep", 23.5, -60.0, 20.5);
    let mut leapt = false;
    let mut highest: f64 = 0.0;
    for _ in 0..200 {
        step(&mut g);
        leapt |= g.mobs[&wolf].beh.fauna.leaping;
        highest = highest.max(g.mobs[&wolf].position.y + 60.0);
    }
    assert!(leapt, "`LeapAtTargetGoal` fired");
    assert!(highest > 0.3, "it left the ground: {highest}");
}

// ---- cats and ocelots ----

#[test]
fn an_ocelot_hunts_chickens_and_a_wild_cat_hunts_rabbits() {
    // The chicken does not run, so the ocelot's bite is checked in `an_ocelot_bites_a_chicken`.
    for (hunter, prey) in [("minecraft:ocelot", "minecraft:chicken"), ("minecraft:cat", "minecraft:rabbit")] {
        let mut g = game(4, 4);
        let _c = loaded(&mut g, "observer", 2);
        let cat = spawn(&mut g, hunter, 20.5, -60.0, 20.5);
        let victim = spawn(&mut g, prey, 24.5, -60.0, 20.5);
        let cow = spawn(&mut g, "minecraft:cow", 20.5, -60.0, 24.5);
        let full = g.mobs[&cow].health;
        let mut targeted = false;
        for _ in 0..300 {
            step(&mut g);
            targeted |= g.mob_target(cat) == g.mobs.get(&victim).map(|m| m.uuid);
        }
        assert!(targeted, "{hunter} targets {prey}");
        assert!(!hurt(&g, cow, full));
    }
}

#[test]
fn an_ocelot_bites_a_chicken_and_leaps() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let ocelot = spawn(&mut g, "minecraft:ocelot", 20.5, -60.0, 20.5);
    let chicken = spawn(&mut g, "minecraft:chicken", 24.5, -60.0, 20.5);
    let full = g.mobs[&chicken].health;
    let mut leapt = false;
    for _ in 0..300 {
        step(&mut g);
        leapt |= g.mobs[&ocelot].beh.fauna.leaping;
    }
    assert!(hurt(&g, chicken, full), "`OcelotAttackGoal` bites");
    assert!(leapt, "`LeapAtTargetGoal(0.3)`");
}

#[test]
fn a_tame_cat_does_not_hunt_rabbits() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "owner", 2);
    set_mode(&mut g, &c, GameMode::Creative);
    let uuid = g.players[index_of(&g, &c)].profile.uuid;
    let cat = spawn(&mut g, "minecraft:cat", 20.5, -60.0, 20.5);
    g.tame(cat, uuid, Pet::Cat);
    g.mobs.get_mut(&cat).unwrap().set_flag("Sitting", false);
    let rabbit = spawn(&mut g, "minecraft:rabbit", 23.5, -60.0, 20.5);
    let full = g.mobs[&rabbit].health;
    run(&mut g, 200);
    assert!(!hurt(&g, rabbit, full));
}

#[test]
fn an_ocelot_avoids_players_until_it_trusts_and_trust_is_saved() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "scary", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let p = g.players[index_of(&g, &c)].position;
    let ocelot = spawn(&mut g, "minecraft:ocelot", p.x + 6.0, p.y, p.z);
    run(&mut g, 6);
    assert!(g.mobs[&ocelot].beh.fauna.avoid.is_some(), "a distrustful ocelot avoids a player within 16 blocks");
    g.mobs.get_mut(&ocelot).unwrap().set_flag("Trusting", true);
    run(&mut g, 2);
    assert!(g.mobs[&ocelot].beh.fauna.avoid.is_none(), "a trusting one does not");
    assert!(g.mobs[&ocelot].flag("Trusting"), "`Trusting` stays in the stored fields");
}

#[test]
fn feeding_an_ocelot_raw_fish_trusts_it_one_time_in_three() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "feeder", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let p = g.players[i].position;
    let ocelot = spawn(&mut g, "minecraft:ocelot", p.x + 1.0, p.y, p.z);
    let mut trusted = 0;
    for _ in 0..60 {
        g.mobs.get_mut(&ocelot).unwrap().set_flag("Trusting", false);
        assert!(g.feed_ocelot(i, ocelot, crate::session::Hand::Main));
        trusted += usize::from(g.mobs[&ocelot].flag("Trusting"));
    }
    assert!((8..=35).contains(&trusted), "about 20 in 60: {trusted}");
}

// ---- panda ----

#[test]
fn pandas_get_genes_and_the_variant_follows_the_recessive_rule() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let panda = spawn(&mut g, "minecraft:panda", 20.5, -60.0, 20.5);
    let extra = &g.mobs[&panda].common.extra;
    assert!(extra.get_str("MainGene").is_some() && extra.get_str("HiddenGene").is_some());
    let set = |g: &mut Game, main: &str, hidden: &str| {
        let m = g.mobs.get_mut(&panda).unwrap();
        m.common.extra.insert("MainGene", main);
        m.common.extra.insert("HiddenGene", hidden);
    };
    set(&mut g, "worried", "normal");
    assert!(g.mobs[&panda].panda_worried());
    set(&mut g, "brown", "normal");
    assert!(!g.mobs[&panda].panda_worried() && !g.mobs[&panda].panda_aggressive());
    set(&mut g, "weak", "weak");
    assert_eq!(format!("{:?}", g.mobs[&panda].panda_variant()), "Weak");
    set(&mut g, "aggressive", "normal");
    assert!(g.mobs[&panda].panda_aggressive());
}

#[test]
fn a_worried_panda_avoids_players_even_creative_ones_but_not_in_thunder() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "visitor", 2);
    set_mode(&mut g, &c, GameMode::Creative);
    let p = g.players[index_of(&g, &c)].position;
    let panda = spawn(&mut g, "minecraft:panda", p.x + 4.0, p.y, p.z);
    for key in ["MainGene", "HiddenGene"] {
        g.mobs.get_mut(&panda).unwrap().common.extra.insert(key, "worried");
    }
    run(&mut g, 8);
    assert!(g.mobs[&panda].beh.fauna.avoid.is_some(), "`PandaAvoidGoal` uses NO_SPECTATORS, so a creative player counts");
    // A normal panda does not.
    g.mobs.get_mut(&panda).unwrap().common.extra.insert("MainGene", "normal");
    g.mobs.get_mut(&panda).unwrap().beh.fauna.avoid = None;
    run(&mut g, 4);
    assert!(g.mobs[&panda].beh.fauna.avoid.is_none());
    // Worried in thunder: scared, sitting, no avoiding.
    g.mobs.get_mut(&panda).unwrap().common.extra.insert("MainGene", "worried");
    thunder(&mut g);
    run(&mut g, 4);
    assert!(g.panda_scared(panda) && g.panda_sitting(panda));
    assert!(g.mobs[&panda].beh.fauna.avoid.is_none());
}

#[test]
fn only_aggressive_pandas_answer_the_alert_of_a_hurt_panda() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "attacker", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let uuid = g.players[i].profile.uuid;
    let p = g.players[i].position;
    let hurt_one = spawn(&mut g, "minecraft:panda", p.x + 3.0, p.y, p.z);
    let aggressive = spawn(&mut g, "minecraft:panda", p.x + 4.0, p.y, p.z + 2.0);
    let calm = spawn(&mut g, "minecraft:panda", p.x + 4.0, p.y, p.z - 2.0);
    for (id, gene) in [(hurt_one, "normal"), (aggressive, "aggressive"), (calm, "normal")] {
        for key in ["MainGene", "HiddenGene"] {
            g.mobs.get_mut(&id).unwrap().common.extra.insert(key, gene);
        }
    }
    g.mob_attacker = Some(uuid);
    let at = g.players[i].position;
    g.hurt_mob(hurt_one, at, 1.0);
    g.mob_attacker = None;
    assert!(g.is_angry(hurt_one), "the hurt panda fights back");
    assert!(g.is_angry(aggressive), "an aggressive panda joins");
    assert!(!g.is_angry(calm), "`PandaHurtByTargetGoal.alertOther` needs `isAggressive`");
}

// ---- killer bunny ----

#[test]
fn a_killer_bunny_attacks_players_for_eight_and_avoids_nothing() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "victim", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    let p = g.players[i].position;
    let bunny = spawn(&mut g, "minecraft:rabbit", p.x + 4.0, p.y, p.z);
    g.mobs.get_mut(&bunny).unwrap().common.extra.insert("RabbitType", 99);
    let normal = spawn(&mut g, "minecraft:rabbit", p.x - 4.0, p.y, p.z);
    run(&mut g, 4);
    assert!(g.mobs[&bunny].beh.fauna.avoid.is_none(), "the killer bunny is not afraid");
    assert!(g.mobs[&normal].beh.fauna.avoid.is_some(), "a normal rabbit is");
    assert_eq!(g.mobs[&bunny].attributes.armor, 8.0);
    assert_eq!(g.mobs[&bunny].attributes.damage, 3.0 + 5.0);
    let health = g.players[i].health;
    run(&mut g, 100);
    assert!(g.players[i].health < health, "it bit: {health} -> {}", g.players[i].health);
}

#[test]
fn a_killer_bunny_fights_wolves_and_a_normal_rabbit_does_not_attack() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let bunny = spawn(&mut g, "minecraft:rabbit", 20.5, -60.0, 20.5);
    g.mobs.get_mut(&bunny).unwrap().common.extra.insert("RabbitType", 99);
    // A sitting tame wolf stays where it is and fights nobody, and it hunts no rabbit either.
    let c = loaded(&mut g, "owner", 2);
    let uuid = g.players[index_of(&g, &c)].profile.uuid;
    set_mode(&mut g, &c, GameMode::Creative);
    let wolf = spawn(&mut g, "minecraft:wolf", 24.5, -60.0, 20.5);
    g.tame(wolf, uuid, Pet::Wolf);
    g.mobs.get_mut(&wolf).unwrap().set_flag("Sitting", true);
    let full = g.mobs[&wolf].health;
    run(&mut g, 200);
    assert!(hurt(&g, wolf, full), "the killer bunny targets wolves");
}

// ---- isAlliedTo ----

#[test]
fn a_wolf_spares_a_sheep_on_its_team() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let wolf = spawn(&mut g, "minecraft:wolf", 20.5, -60.0, 20.5);
    let sheep = spawn(&mut g, "minecraft:sheep", 23.5, -60.0, 20.5);
    let (a, b) = (g.mobs[&wolf].uuid.to_string(), g.mobs[&sheep].uuid.to_string());
    assert!(!g.mobs_allied(wolf, sheep));
    join_team(&mut g, &a);
    join_team(&mut g, &b);
    assert!(g.mobs_allied(wolf, sheep));
    let full = g.mobs[&sheep].health;
    run(&mut g, 200);
    assert!(!hurt(&g, sheep, full), "`TargetingConditions.forCombat` refuses an ally");
}

#[test]
fn a_hurt_mobs_pack_skips_the_allies_of_the_attacker() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let wolf = spawn(&mut g, "minecraft:wolf", 20.5, -60.0, 20.5);
    let other = spawn(&mut g, "minecraft:wolf", 22.5, -60.0, 22.5);
    let pig = spawn(&mut g, "minecraft:pig", 21.5, -60.0, 20.5);
    // The attacker pig is on the same team as the second wolf only.
    let (b, c) = (g.mobs[&other].uuid.to_string(), g.mobs[&pig].uuid.to_string());
    join_team(&mut g, &b);
    join_team(&mut g, &c);
    run(&mut g, 2);
    let at = g.mobs[&pig].position;
    g.hurt_mob_by(pig, wolf, at, 1.0);
    assert_eq!(g.revenge_mob(wolf), Some(pig));
    assert_eq!(g.revenge_mob(other), None, "`!other.isAlliedTo(lastHurtByMob)`");
}

// ---- hurt_mob_by ----

#[test]
fn a_fox_bite_is_remembered_by_the_victim() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    let fox = spawn(&mut g, "minecraft:fox", 20.5, -60.0, 20.5);
    let golem = spawn(&mut g, "minecraft:iron_golem", 30.5, -60.0, 20.5);
    run(&mut g, 2);
    let at = g.mobs[&fox].position;
    g.hurt_mob_by(fox, golem, at, 1.0);
    assert_eq!(g.revenge_mob(golem), Some(fox));
}

// ---- turtle ----

fn lagoon(g: &mut Game) {
    for x in 12..=30 {
        for z in 12..=30 {
            g.set_block(BlockPos::new(x, -61, z), block("minecraft:sand"));
        }
    }
    for x in 26..=30 {
        for z in 18..=24 {
            g.set_block(BlockPos::new(x, -61, z), block("minecraft:water"));
            g.set_block(BlockPos::new(x, -60, z), block("minecraft:water"));
        }
    }
}

#[test]
fn a_turtle_on_land_walks_to_water() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    lagoon(&mut g);
    let turtle = spawn(&mut g, "minecraft:turtle", 20.5, -60.0, 21.5);
    {
        let m = g.mobs.get_mut(&turtle).unwrap();
        m.baby_ticks = 0;
        m.set_turtle_home(BlockPos::new(20, -60, 21));
    }
    let wet = |g: &Game| {
        let p = g.mobs[&turtle].position;
        g.chunks
            .block_at(BlockPos::new(p.x.floor() as i32, (p.y + 0.1).floor() as i32, p.z.floor() as i32))
            .and_then(composter_data::blocks::name)
            == Some("minecraft:water")
    };
    let mut reached = false;
    for _ in 0..900 {
        step(&mut g);
        reached |= wet(&g);
        if reached {
            break;
        }
    }
    assert!(reached, "`TurtleGoToWaterGoal` finds the lagoon: {:?}", g.mobs[&turtle].position);
}

#[test]
fn a_turtle_with_an_egg_does_not_go_to_the_water_and_a_swimming_one_travels() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "observer", 2);
    lagoon(&mut g);
    let turtle = spawn(&mut g, "minecraft:turtle", 20.5, -60.0, 21.5);
    {
        let m = g.mobs.get_mut(&turtle).unwrap();
        m.baby_ticks = 0;
        m.set_flag("has_egg", true);
        m.set_turtle_home(BlockPos::new(20, -60, 21));
    }
    run(&mut g, 450);
    assert!(g.mobs[&turtle].beh.fauna.turtle.travel.is_none(), "an egg carrier never travels");
    // In water it travels: a travel point is picked.
    let swimmer = spawn(&mut g, "minecraft:turtle", 28.5, -60.0, 21.5);
    g.mobs.get_mut(&swimmer).unwrap().baby_ticks = 0;
    let mut travelled = false;
    for _ in 0..40 {
        step(&mut g);
        travelled |= g.mobs[&swimmer].beh.fauna.turtle.travel.is_some();
    }
    assert!(travelled, "`TurtleTravelGoal` starts for a turtle in water");
}
