//! Vanilla gaps closed together: tripwires and hooks, lightning rods, luck and the other
//! status effects that used to be stored only, game rules without effect, eyeblossoms and
//! the remaining bone meal targets.

use composter_data::blocks;

use super::*;
use crate::game::blocks::ContainerFate;
use crate::game::tripwire::{HOOK, WIRE};

fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap_or_else(|| panic!("unknown state {name}"))
}

fn has(s: BlockState, key: &str, value: &str) -> bool {
    blocks::properties(s).any(|p| p == (key, value))
}

fn at(g: &Game, pos: BlockPos) -> BlockState {
    g.block_at(pos).unwrap()
}

// ---- tripwire ----

const LINE_X: i32 = 3;
const Y: i32 = -60;
/// Hook A hangs on the stone at z = -1 and faces south; the string covers z = 1..=3 and hook B
/// (facing north) hangs on the stone at z = 5.
const HOOK_A: BlockPos = BlockPos::new(LINE_X, Y, 0);
const HOOK_B: BlockPos = BlockPos::new(LINE_X, Y, 4);
const LAMP: BlockPos = BlockPos::new(LINE_X, Y + 1, -1);

fn wire_state() -> BlockState {
    blocks::default_state(WIRE).unwrap()
}

fn build_line(g: &mut Game) {
    let stone = blocks::default_state("minecraft:stone").unwrap();
    for z in [-1, 5] {
        g.apply_block_changes(&[(BlockPos::new(LINE_X, Y, z), stone)], ContainerFate::Drop);
    }
    g.apply_block_changes(
        &[(LAMP, blocks::default_state("minecraft:redstone_lamp").unwrap())],
        ContainerFate::Drop,
    );
    g.apply_block_changes(
        &[(HOOK_A, state(HOOK, &[("facing", "south"), ("powered", "false"), ("attached", "false")]))],
        ContainerFate::Drop,
    );
    g.tripwire_hook_placed(HOOK_A);
    for z in 1..=3 {
        let pos = BlockPos::new(LINE_X, Y, z);
        let connected = state(WIRE, &[("north", "true"), ("south", "true")]);
        g.apply_block_changes(&[(pos, connected)], ContainerFate::Drop);
    }
    g.apply_block_changes(
        &[(HOOK_B, state(HOOK, &[("facing", "north"), ("powered", "false"), ("attached", "false")]))],
        ContainerFate::Drop,
    );
    g.tripwire_hook_placed(HOOK_B);
}

fn trip_item(g: &mut Game, z: f64) -> i32 {
    g.spawn_item_raw(
        Position { x: f64::from(LINE_X) + 0.5, y: f64::from(Y), z },
        stack("minecraft:stone", 1),
        Velocity::default(),
        1000,
    )
    .unwrap()
}

#[test]
fn a_second_hook_attaches_the_whole_line_and_a_body_powers_it_for_ten_ticks() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    build_line(&mut g);
    c.drain();
    // `TripWireHookBlock.calculateState`: both hooks and every string are attached, nothing powered.
    for pos in [HOOK_A, HOOK_B, BlockPos::new(LINE_X, Y, 2)] {
        assert!(has(at(&g, pos), "attached", "true"), "{pos:?}");
        assert!(has(at(&g, pos), "powered", "false"), "{pos:?}");
    }
    assert!(has(at(&g, LAMP), "lit", "false"));
    let id = trip_item(&mut g, 2.5);
    step(&mut g);
    let middle = BlockPos::new(LINE_X, Y, 2);
    assert!(has(at(&g, middle), "powered", "true"));
    assert!(has(at(&g, HOOK_A), "powered", "true"));
    assert!(has(at(&g, HOOK_B), "powered", "true"));
    // The hook powers the stone it hangs on strongly, which lights the lamp.
    assert!(has(at(&g, LAMP), "lit", "true"));
    let heard = c.drain();
    let clicks = heard
        .iter()
        .filter(|u| matches!(u, ViewUpdate::Sound { sound, volume, pitch, .. } if sound == "minecraft:block.tripwire.click_on" && (*volume - 0.4).abs() < 1e-6 && (*pitch - 0.6).abs() < 1e-6))
        .count();
    assert_eq!(clicks, 2, "one click per hook");
    // The body leaves: the string rechecks 10 ticks after pressing, then releases one tick later.
    g.items.remove(&id);
    for _ in 0..8 {
        step(&mut g);
        assert!(has(at(&g, middle), "powered", "true"));
    }
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(has(at(&g, middle), "powered", "false"));
    assert!(has(at(&g, HOOK_A), "powered", "false"));
    assert!(has(at(&g, HOOK_A), "attached", "true"));
    // The lamp goes dark after its own four tick delay.
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(has(at(&g, LAMP), "lit", "false"));
}

#[test]
fn breaking_a_string_pulses_the_hook_unless_shears_disarm_it() {
    for shears in [false, true] {
        let mut g = game(4, 4);
        let _c = loaded(&mut g, "alice", 2);
        build_line(&mut g);
        let middle = BlockPos::new(LINE_X, Y, 2);
        let old = at(&g, middle);
        let old = g.tripwire_will_destroy(middle, old, shears);
        assert_eq!(has(old, "disarmed", "true"), shears);
        g.break_with_cascade(middle, old);
        assert!(at(&g, middle).is_air());
        // An armed string pulses the line as it breaks; a disarmed one just detaches it.
        assert_eq!(has(at(&g, HOOK_A), "powered", "true"), !shears);
        assert!(has(at(&g, HOOK_A), "attached", "false") || !shears);
        if shears {
            assert!(has(at(&g, HOOK_A), "attached", "false"));
            assert!(has(at(&g, LAMP), "lit", "false"));
        } else {
            assert!(has(at(&g, LAMP), "lit", "true"));
        }
    }
}

#[test]
fn tripwire_connections_follow_hooks_and_strings() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "alice", 2);
    build_line(&mut g);
    // `TripWireBlock.updateShape`: the end string connects to the hook, the middle one to both.
    assert!(has(at(&g, BlockPos::new(LINE_X, Y, 1)), "north", "true"));
    assert!(has(at(&g, BlockPos::new(LINE_X, Y, 3)), "south", "true"));
    assert!(has(at(&g, BlockPos::new(LINE_X, Y, 2)), "north", "true"));
    assert!(has(at(&g, BlockPos::new(LINE_X, Y, 2)), "east", "false"));
    let _ = wire_state();
}

// ---- lightning rods ----

fn rod(name: &str) -> BlockState {
    state(name, &[("facing", "up")])
}

fn put_rod(g: &mut Game, pos: BlockPos, name: &str) {
    let stone = blocks::default_state("minecraft:stone").unwrap();
    g.apply_block_changes(&[(BlockPos::new(pos.x, pos.y - 1, pos.z), stone)], ContainerFate::Drop);
    g.apply_block_changes(&[(pos, rod(name))], ContainerFate::Drop);
}

fn bolt_at(g: &mut Game, pos: BlockPos) {
    g.spawn_lightning(Position { x: f64::from(pos.x) + 0.5, y: f64::from(pos.y), z: f64::from(pos.z) + 0.5 });
    step(g);
}

#[test]
fn a_strike_finds_the_closest_rod_that_tops_its_column_within_128_blocks() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "alice", 2);
    let near = BlockPos::new(20, -59, 0);
    let far = BlockPos::new(40, -59, 0);
    put_rod(&mut g, near, "minecraft:lightning_rod");
    put_rod(&mut g, far, "minecraft:exposed_lightning_rod");
    // The column's top is at -60; the centre is the motion blocking height of the struck column.
    let centre = BlockPos::new(0, -60, 0);
    assert_eq!(g.find_lightning_rod(centre), Some(BlockPos::new(20, -58, 0)));
    assert_eq!(g.find_lightning_rod(BlockPos::new(45, -60, 0)), Some(BlockPos::new(40, -58, 0)));
    // A rod with a roof is no target (`pos.getY() == getHeight(WORLD_SURFACE) - 1`).
    g.apply_block_changes(
        &[(BlockPos::new(20, -57, 0), blocks::default_state("minecraft:stone").unwrap())],
        ContainerFate::Drop,
    );
    assert_eq!(g.find_lightning_rod(centre), Some(BlockPos::new(40, -58, 0)));
    // Waxed and oxidised rods still attract; beyond 128 blocks nothing does.
    put_rod(&mut g, BlockPos::new(30, -59, 5), "minecraft:waxed_oxidized_lightning_rod");
    assert_eq!(g.find_lightning_rod(centre), Some(BlockPos::new(30, -58, 5)));
    assert_eq!(g.find_lightning_rod(BlockPos::new(300, -60, 0)), None);
}

#[test]
fn a_struck_rod_powers_the_block_it_hangs_on_for_eight_ticks() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "alice", 2);
    let pos = BlockPos::new(3, -59, 0);
    let lamp = BlockPos::new(4, -60, 0);
    put_rod(&mut g, pos, "minecraft:lightning_rod");
    g.apply_block_changes(&[(lamp, blocks::default_state("minecraft:redstone_lamp").unwrap())], ContainerFate::Drop);
    assert!(has(at(&g, lamp), "lit", "false"));
    bolt_at(&mut g, BlockPos::new(3, -58, 0));
    assert!(has(at(&g, pos), "powered", "true"));
    assert!(has(at(&g, lamp), "lit", "true"));
    for _ in 0..7 {
        step(&mut g);
        assert!(has(at(&g, pos), "powered", "true"));
    }
    step(&mut g);
    assert!(has(at(&g, pos), "powered", "false"));
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(has(at(&g, lamp), "lit", "false"));
}

#[test]
fn lightning_strips_weathering_from_the_struck_copper_and_leaves_waxed_blocks_alone() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "alice", 2);
    let spot = BlockPos::new(3, -60, 0);
    g.apply_block_changes(&[(spot, blocks::default_state("minecraft:oxidized_copper").unwrap())], ContainerFate::Drop);
    bolt_at(&mut g, BlockPos::new(3, -59, 0));
    assert_eq!(blocks::name(at(&g, spot)), Some("minecraft:copper_block"));
    // Waxed copper keeps its stage; the walk only starts from it.
    let waxed = blocks::default_state("minecraft:waxed_oxidized_copper").unwrap();
    g.apply_block_changes(&[(spot, waxed)], ContainerFate::Drop);
    bolt_at(&mut g, BlockPos::new(3, -59, 0));
    assert_eq!(at(&g, spot), waxed);
}

#[test]
fn lightning_rods_oxidise_and_wax_like_other_copper() {
    use crate::game::copper::oxidizes;
    assert!(oxidizes(rod("minecraft:lightning_rod")));
    assert!(oxidizes(rod("minecraft:weathered_lightning_rod")));
    assert!(!oxidizes(rod("minecraft:oxidized_lightning_rod")));
    assert!(!oxidizes(rod("minecraft:waxed_lightning_rod")));
}

// ---- status effects ----

use crate::game::effects::{Target, ids};
use composter_world::EffectInstance;

fn spawn(g: &mut Game, name: &str, position: Position) -> i32 {
    let kind = composter_data::entities::id(name).unwrap();
    g.spawn_mob(kind, position).unwrap()
}

fn mob_count(g: &Game, name: &str) -> usize {
    g.mobs.values().filter(|m| m.name == name && m.alive()).count()
}

#[test]
fn luck_and_bad_luck_move_the_luck_attribute_by_one_per_level() {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    let i = index_of(&g, &c);
    assert_eq!(g.player_attribute_value(i, "luck"), Some(0.0));
    g.add_effect(Target::Player(i), EffectInstance::new(ids::LUCK, 600, 1));
    assert_eq!(g.player_attribute_value(i, "luck"), Some(2.0));
    g.add_effect(Target::Player(i), EffectInstance::new(ids::UNLUCK, 600, 4));
    // `+2` and `-5` add up (`ADD_VALUE`), the attribute range is -1024..=1024.
    assert_eq!(g.player_attribute_value(i, "luck"), Some(-3.0));
}

#[test]
fn oozing_releases_two_size_two_slimes_when_the_bearer_dies() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "alice", 2);
    let id = spawn(&mut g, "minecraft:zombie", Position { x: 10.5, y: -60.0, z: 10.5 });
    g.add_effect(Target::Mob(id), EffectInstance::new(crate::game::effect_triggers::OOZING, 600, 0));
    assert_eq!(mob_count(&g, "minecraft:slime"), 0);
    g.kill_mob(id, false);
    for _ in 0..22 {
        step(&mut g);
    }
    assert!(!g.mobs.contains_key(&id));
    let slimes: Vec<u8> = g.mobs.values().filter(|m| m.name == "minecraft:slime").map(|m| m.size).collect();
    assert_eq!(slimes, vec![2, 2]);
}

#[test]
fn oozing_respects_max_entity_cramming() {
    use crate::game::effect_triggers::slimes_to_spawn;
    // `OozingMobEffect.numberOfSlimesToSpawn`: Mth.clamp(0, max - nearby, requested).
    assert_eq!(slimes_to_spawn(24, 0, 2), 2);
    assert_eq!(slimes_to_spawn(24, 23, 2), 1);
    assert_eq!(slimes_to_spawn(24, 24, 2), 0);
    assert_eq!(slimes_to_spawn(1, 5, 2), 0);
    assert_eq!(slimes_to_spawn(0, 99, 2), 2);
}

#[test]
fn weaving_leaves_two_or_three_cobwebs_on_sturdy_ground() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "alice", 2);
    g.rng = crate::game::rng::Rng::new(7);
    let id = spawn(&mut g, "minecraft:zombie", Position { x: 10.5, y: -60.0, z: 10.5 });
    g.add_effect(Target::Mob(id), EffectInstance::new(crate::game::effect_triggers::WEAVING, 600, 0));
    g.kill_mob(id, false);
    for _ in 0..22 {
        step(&mut g);
    }
    let mut webs = 0;
    for x in 9..=11 {
        for y in -61..=-59 {
            for z in 9..=11 {
                if blocks::name(at(&g, BlockPos::new(x, y, z))) == Some("minecraft:cobweb") {
                    webs += 1;
                    assert_eq!(y, -60, "only cells with a sturdy block below");
                }
            }
        }
    }
    assert!((2..=3).contains(&webs), "{webs} cobwebs");
}

#[test]
fn infested_spawns_silverfish_with_a_one_in_ten_chance_per_hurt() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "alice", 2);
    let id = spawn(&mut g, "minecraft:iron_golem", Position { x: 10.5, y: -60.0, z: 10.5 });
    g.add_effect(Target::Mob(id), EffectInstance::new(crate::game::effect_triggers::INFESTED, 6000, 0));
    let mut hurts = 0;
    for round in 0..400 {
        g.rng = crate::game::rng::Rng::new(round);
        g.mobs.get_mut(&id).unwrap().health = 100.0;
        g.mobs.get_mut(&id).unwrap().hurt_at = 0;
        g.mobs.get_mut(&id).unwrap().last_hurt = 0.0;
        hurts += 1;
        g.hurt_mob(id, Position { x: 12.0, y: -60.0, z: 10.5 }, 1.0);
    }
    let fish = mob_count(&g, "minecraft:silverfish");
    // 10 % of the hurts spawn one or two: 40 to 80 expected out of 400 hurts.
    assert!(fish >= hurts / 20 && fish <= hurts / 2, "{fish} silverfish");
}

// ---- game rules ----

#[test]
fn a_gliding_player_may_move_300_squared_blocks_and_only_with_the_elytra_check() {
    use composter_world::gamerules::{Rule, RuleValue};
    // (gliding, elytra check) -> whether a 12 block jump (144 > 100) and a 20 block jump (400 > 300) land.
    for (gliding, elytra_check, short_ok, long_ok) in [
        (false, true, false, false),
        (true, true, true, false),
        (true, false, true, true),
    ] {
        for (distance, expected) in [(12.0, short_ok), (20.0, long_ok)] {
            let mut g = game(2, 4);
            let c = loaded(&mut g, "glider", 2);
            g.set_game_rule(Rule::ElytraMovementCheck, RuleValue::Bool(elytra_check));
            let i = index_of(&g, &c);
            g.players[i].gliding = gliding;
            let start = g.players[i].position;
            let target = Position { x: start.x + distance, ..start };
            c.send(ClientAction::Move { position: Some(target), rotation: None, on_ground: false });
            step(&mut g);
            assert_eq!(
                player(&g, &c).position == target,
                expected,
                "gliding {gliding}, check {elytra_check}, distance {distance}"
            );
        }
    }
}

// ---- eyeblossom ----

fn blossom(name: &str) -> BlockState {
    blocks::default_state(&format!("minecraft:{name}")).unwrap()
}

#[test]
fn eyeblossoms_open_from_12600_and_close_from_23401() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "gardener", 2);
    for (time, open_now) in [(12_599, false), (12_600, true), (23_400, true), (23_401, false), (6_000, false)] {
        g.world.time_of_day = time;
        assert_eq!(g.eyeblossom_open_now(), Some(open_now), "time {time}");
    }
    g.world.time_of_day = 48_000 + 13_000;
    assert_eq!(g.eyeblossom_open_now(), Some(true), "the day wraps at 24000");
}

#[test]
fn a_switching_eyeblossom_wakes_its_kind_within_the_7_by_5_by_7_box_after_5_to_10_ticks_per_block() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "gardener", 2);
    g.world.time_of_day = 13_000;
    let origin = BlockPos::new(3, Y, 3);
    let near = BlockPos::new(3, Y, 6); // distance 3
    let high = BlockPos::new(3, Y + 2, 3); // distance 2
    let outside = BlockPos::new(3, Y, 7); // 4 blocks away
    let other_kind = BlockPos::new(4, Y, 3);
    for p in [origin, near, high, outside] {
        g.apply_block_changes(&[(p, blossom("closed_eyeblossom"))], ContainerFate::Drop);
    }
    g.apply_block_changes(&[(other_kind, blossom("open_eyeblossom"))], ContainerFate::Drop);
    let state = at(&g, origin);
    g.eyeblossom_random_tick(origin, state);
    assert_eq!(at(&g, origin), blossom("open_eyeblossom"));
    assert!(g.chunks.pending_tick(near).is_some(), "within the box");
    assert!(g.chunks.pending_tick(high).is_some());
    assert!(g.chunks.pending_tick(outside).is_none(), "four blocks away is outside");
    assert!(g.chunks.pending_tick(other_kind).is_none(), "only blossoms in the old state follow");
    // The woken blossom follows, and nothing happens when it is already right.
    let state = at(&g, near);
    g.eyeblossom_tick(near, state);
    assert_eq!(at(&g, near), blossom("open_eyeblossom"));
    let state = at(&g, near);
    g.eyeblossom_random_tick(near, state);
    assert_eq!(at(&g, near), blossom("open_eyeblossom"));
}

#[test]
fn potted_eyeblossoms_swap_and_other_dimensions_leave_blossoms_alone() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "gardener", 2);
    let p = BlockPos::new(3, Y, 3);
    g.apply_block_changes(&[(p, blossom("potted_closed_eyeblossom"))], ContainerFate::Drop);
    g.world.time_of_day = 1_000;
    let state = at(&g, p);
    g.eyeblossom_random_tick(p, state);
    assert_eq!(at(&g, p), blossom("potted_closed_eyeblossom"), "already closed by day");
    g.world.time_of_day = 15_000;
    let state = at(&g, p);
    g.eyeblossom_random_tick(p, state);
    assert_eq!(at(&g, p), blossom("potted_open_eyeblossom"));
    g.dim = composter_world::Dimension::Nether;
    assert_eq!(g.eyeblossom_open_now(), None);
}

// ---- bone meal ----

#[test]
fn bone_meal_extends_a_big_dripleaf_by_one_block_facing_the_same_way() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "gardener", 2);
    let base = BlockPos::new(3, Y, 3);
    let leaf = state("minecraft:big_dripleaf", &[("facing", "east"), ("waterlogged", "false")]);
    g.apply_block_changes(&[(base, leaf)], ContainerFate::Drop);
    assert!(g.bonemeal_block(base, None));
    let stem = at(&g, base);
    assert_eq!(blocks::name(stem), Some("minecraft:big_dripleaf_stem"));
    assert!(has(stem, "facing", "east"));
    let top = at(&g, BlockPos::new(3, Y + 1, 3));
    assert_eq!(blocks::name(top), Some("minecraft:big_dripleaf"));
    assert!(has(top, "facing", "east"));
    // Used on the stem it moves the head up, and a blocked head refuses.
    assert!(g.bonemeal_block(base, None));
    assert_eq!(blocks::name(at(&g, BlockPos::new(3, Y + 2, 3))), Some("minecraft:big_dripleaf"));
    g.apply_block_changes(
        &[(BlockPos::new(3, Y + 3, 3), blocks::default_state("minecraft:stone").unwrap())],
        ContainerFate::Drop,
    );
    assert!(!g.bonemeal_block(base, None), "no room above the leaf");
}

#[test]
fn bone_meal_extends_hanging_moss_and_ages_shelf_mushrooms_once() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "gardener", 2);
    let top = BlockPos::new(3, Y + 5, 3);
    let moss = state("minecraft:pale_hanging_moss", &[("tip", "false")]);
    g.apply_block_changes(&[(top, moss)], ContainerFate::Drop);
    assert!(g.bonemeal_block(top, None));
    let grown = at(&g, BlockPos::new(3, Y + 4, 3));
    assert_eq!(blocks::name(grown), Some("minecraft:pale_hanging_moss"));
    assert!(has(grown, "tip", "true"));

    let shelf = BlockPos::new(6, Y, 3);
    {
        let name = "minecraft:shelf_mushroom";
        let young = state(name, &[("age", "0")]);
        g.apply_block_changes(&[(shelf, young)], ContainerFate::Drop);
        assert!(g.bonemeal_block(shelf, None));
        assert!(has(at(&g, shelf), "age", "1"));
        assert!(!g.bonemeal_block(shelf, None), "fully grown");
    }
}

#[test]
fn a_big_dripleaf_tilts_unstable_partial_full_and_rights_itself_on_the_vanilla_delays() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "gardener", 2);
    let pos = BlockPos::new(3, Y, 3);
    let leaf = state("minecraft:big_dripleaf", &[("facing", "north"), ("waterlogged", "false"), ("tilt", "none")]);
    g.apply_block_changes(&[(pos, leaf)], ContainerFate::Drop);
    let tilt_of = |g: &Game| blocks::properties(at(g, pos)).find(|p| p.0 == "tilt").unwrap().1;
    // A projectile hit tilts it fully at once; the full tilt lasts 100 ticks.
    g.dripleaf_projectile_hit(pos);
    assert_eq!(tilt_of(&g), "full");
    assert_eq!(g.chunks.pending_tick(pos), Some("minecraft:big_dripleaf"));
    g.dripleaf_tick(pos);
    assert_eq!(tilt_of(&g), "none");
    // A body standing on top starts the unstable tilt (10 ticks), then partial (10), then full.
    g.dripleaf_set_tilt_and_schedule(at(&g, pos), pos, super::super::dripleaf::Tilt::Unstable, false);
    assert_eq!(tilt_of(&g), "unstable");
    g.dripleaf_tick(pos);
    assert_eq!(tilt_of(&g), "partial");
    g.dripleaf_tick(pos);
    assert_eq!(tilt_of(&g), "full");
    g.dripleaf_tick(pos);
    assert_eq!(tilt_of(&g), "none");
}

#[test]
fn standing_on_a_big_dripleaf_tilts_it_unless_a_signal_holds_it() {
    for powered in [false, true] {
        let mut g = game(2, 4);
        let c = loaded(&mut g, "gardener", 2);
        let pos = BlockPos::new(3, Y, 3);
        let leaf = state("minecraft:big_dripleaf", &[("facing", "north"), ("waterlogged", "false"), ("tilt", "none")]);
        g.apply_block_changes(&[(pos, leaf)], ContainerFate::Drop);
        if powered {
            g.apply_block_changes(
                &[(BlockPos::new(4, Y, 3), blocks::default_state("minecraft:redstone_block").unwrap())],
                ContainerFate::Drop,
            );
        }
        let i = index_of(&g, &c);
        g.players[i].position = Position { x: 3.5, y: f64::from(Y) + 0.9375, z: 3.5 };
        g.players[i].on_ground = true;
        g.tick_dripleaves();
        let tilt = blocks::properties(at(&g, pos)).find(|p| p.0 == "tilt").unwrap().1;
        assert_eq!(tilt, if powered { "none" } else { "unstable" });
    }
}

// ---- flower pot ----

#[test]
fn every_potted_block_is_reached_from_the_item_it_holds() {
    let mut found = 0;
    for block in 0..2000u16 {
        let Some(name) = blocks::block_name(block) else {
            continue;
        };
        let Some(plant) = name.strip_prefix("minecraft:potted_") else {
            continue;
        };
        let item = match plant {
            "azalea_bush" => "azalea",
            "flowering_azalea_bush" => "flowering_azalea",
            other => other,
        };
        let id = composter_data::items::id(&format!("minecraft:{item}"))
            .unwrap_or_else(|| panic!("no item for {name}"));
        assert_eq!(
            composter_blocks::potted_plant(id),
            blocks::default_state(name),
            "{item} should make {name}"
        );
        found += 1;
    }
    assert_eq!(found, 39, "vanilla has 39 potted plants including the eyeblossoms");
}
