//! The dolphin of `mobs/dolphin.rs`: Dolphin's Grace for swimming players, the treasure hunt and
//! drying out.

use composter_world::EffectInstance;

use super::*;
use crate::game::effects::ids;
use crate::game::mobs::dolphin;
use crate::session::{EntityStatus, ExtraValue};
use composter_world::{Chunk, ChunkGenerator, ChunkPos, FlatGenerator};

fn block(name: &str) -> BlockState {
    composter_data::blocks::default_state(name).unwrap()
}

fn pool(g: &mut Game) {
    for x in -12..=20 {
        for y in -62..=-58 {
            for z in -12..=20 {
                g.set_block(BlockPos::new(x, y, z), block("minecraft:water"));
            }
        }
    }
}

fn dolphin_at(g: &mut Game, x: f64, y: f64, z: f64) -> i32 {
    g.spawn_mob(
        composter_data::entities::id("minecraft:dolphin").unwrap(),
        Position { x, y, z },
    )
    .unwrap()
}

fn graces(updates: &[ViewUpdate]) -> Vec<EffectInstance> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EffectUpdate(e) if e.effect == ids::DOLPHINS_GRACE => Some(e.clone()),
            _ => None,
        })
        .collect()
}

fn start_swimming(g: &mut Game, c: &Client, x: f64, y: f64, z: f64) {
    let p = player_mut(g, c);
    p.position = Position { x, y, z };
    p.sprinting = true;
    step(g);
    assert!(player(g, c).swimming, "a sprinting player in water swims");
}

#[test]
fn a_swimming_player_near_a_dolphin_gets_dolphins_grace() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "swimmer", 2);
    pool(&mut g);
    let id = dolphin_at(&mut g, 5.5, -61.0, 5.5);
    start_swimming(&mut g, &c, 8.5, -61.0, 5.5);
    c.drain();
    step(&mut g);
    let got = graces(&c.drain());
    assert_eq!(got.len(), 1, "the goal starts with the effect");
    assert_eq!(
        (got[0].amplifier, got[0].duration),
        (0, dolphin::GRACE_TICKS)
    );
    assert_eq!(g.mobs[&id].beh.fauna.dolphin.player, Some(c.uuid));
    // Another tick of swimming: the 1 in 6 refresh keeps it topped up to 100 ticks at some point.
    let mut refreshed = 0;
    for _ in 0..60 {
        step(&mut g);
        refreshed += graces(&c.drain()).len();
    }
    assert!(
        refreshed >= 1,
        "the effect is given again while the player keeps swimming"
    );
    // The dolphin swims up to the player (within 2.5 blocks it stops).
    let d = dolphin::SWIM_WITH_PLAYER_SPEED;
    assert_eq!(d, 4.0);
    let dist = {
        let (m, p) = (g.mobs[&id].position, player(&g, &c).position);
        (m.x - p.x).hypot(m.z - p.z)
    };
    assert!(dist < 6.0, "the dolphin came along: {dist}");
}

#[test]
fn a_player_that_does_not_swim_or_is_too_far_gets_nothing() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "walker", 2);
    pool(&mut g);
    let id = dolphin_at(&mut g, 5.5, -61.0, 5.5);
    // In the water but not sprinting.
    player_mut(&mut g, &c).position = Position {
        x: 7.5,
        y: -61.0,
        z: 5.5,
    };
    for _ in 0..5 {
        step(&mut g);
    }
    assert!(graces(&c.drain()).is_empty());
    assert!(g.mobs[&id].beh.fauna.dolphin.player.is_none());
    // Swimming 12 blocks away: beyond the 10 block targeting range.
    start_swimming(&mut g, &c, 17.5, -61.0, 5.5);
    c.drain();
    step(&mut g);
    assert!(graces(&c.drain()).is_empty());
    // A sneaking swimmer is only visible within 8 blocks (visibility 0.8): at 9 blocks, no.
    let p = player_mut(&mut g, &c);
    p.position = Position {
        x: 14.5,
        y: -61.0,
        z: 5.5,
    };
    p.sneaking = true;
    step(&mut g);
    step(&mut g);
    assert!(graces(&c.drain()).is_empty());
    // Closer than 8 blocks it counts.
    player_mut(&mut g, &c).position = Position {
        x: 12.5,
        y: -61.0,
        z: 5.5,
    };
    step(&mut g);
    step(&mut g);
    assert_eq!(graces(&c.drain()).len(), 1);
}

#[test]
fn a_fed_dolphin_leads_to_the_nearest_ruin_or_wreck_and_forgets_the_fish() {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "feeder", 2);
    pool(&mut g);
    let id = dolphin_at(&mut g, 5.5, -61.0, 5.5);
    // Feeding a fish sets `GotFish` and consumes it.
    let cod = item_id("minecraft:cod");
    player_mut(&mut g, &c).inventory[0] = Some(ItemStack::new(cod, 2));
    player_mut(&mut g, &c).held = 0;
    player_mut(&mut g, &c).position = Position {
        x: 5.5,
        y: -60.0,
        z: 4.0,
    };
    // The generator of the test world locates nothing: the dolphin gives up at once.
    g.mobs.get_mut(&id).unwrap().set_dolphin_got_fish(true);
    step(&mut g);
    assert!(
        !g.mobs[&id].dolphin_got_fish() || g.mobs[&id].beh.fauna.dolphin.stuck,
        "no structure within 50 spacings: stuck"
    );
    step(&mut g);
    step(&mut g);
    let s = &g.mobs[&id].beh.fauna.dolphin;
    assert!(!g.mobs[&id].dolphin_got_fish() && !s.treasure_active, "{s:?}");
}

#[test]
fn a_dolphin_out_of_water_dries_out_after_2400_ticks() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "dry", 2);
    let id = dolphin_at(&mut g, 5.5, -60.0, 5.5);
    let before = g.mobs[&id].health;
    for _ in 0..(dolphin::TOTAL_MOISTNESS - 5) {
        step(&mut g);
    }
    let s = dolphin::TOTAL_MOISTNESS - g.mobs[&id].dolphin_moistness();
    assert!(
        s >= dolphin::TOTAL_MOISTNESS - 10,
        "moistness is down by {s}"
    );
    assert_eq!(
        g.mobs[&id].health, before,
        "no damage while some moistness is left"
    );
    for _ in 0..40 {
        step(&mut g);
    }
    assert!(
        g.mobs[&id].health < before,
        "dry out damage after moistness reaches 0"
    );
}

/// A flat world whose only structure for `#minecraft:dolphin_located` is a shipwreck at (16, 5).
struct Wreck;

impl ChunkGenerator for Wreck {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        FlatGenerator.generate(pos)
    }

    fn sea_level(&self) -> i32 {
        -63
    }

    fn is_flat(&self) -> bool {
        true
    }

    fn locate_map_structure(
        &self,
        destination: &str,
        _x: i32,
        _z: i32,
        radius: i32,
        _accept: &mut dyn FnMut(&str, i32, i32) -> bool,
    ) -> Option<(String, i32, i32)> {
        assert_eq!(destination, "#minecraft:dolphin_located");
        assert_eq!(radius, dolphin::TREASURE_SEARCH_RADIUS);
        Some(("shipwreck".to_owned(), 16, 5))
    }
}

#[test]
fn a_fed_dolphin_swims_to_the_structure_and_then_forgets_the_fish() {
    let mut g = game_with(
        config(2, 2),
        Arc::new(Wreck),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let mut c = loaded(&mut g, "feeder", 2);
    pool(&mut g);
    let id = dolphin_at(&mut g, -6.5, -61.0, 5.5);
    player_mut(&mut g, &c).position = Position {
        x: -6.5,
        y: -60.0,
        z: 3.5,
    };
    // Let the player see the dolphin first (entity events only reach viewers).
    step(&mut g);
    step(&mut g);
    let cod = item_id("minecraft:cod");
    player_mut(&mut g, &c).inventory[0] = Some(ItemStack::new(cod, 2));
    player_mut(&mut g, &c).held = 0;
    player_mut(&mut g, &c).position = Position {
        x: -6.5,
        y: -60.0,
        z: 3.5,
    };
    let i = index_of(&g, &c);
    assert!(
        g.feed_dolphin(i, id, Hand::Main),
        "a fish feeds the dolphin"
    );
    assert!(g.mobs[&id].dolphin_got_fish());
    assert_eq!(
        player(&g, &c).inventory[0].as_ref().map(|s| s.count),
        Some(1)
    );
    c.drain();
    step(&mut g);
    let s = g.mobs[&id].beh.fauna.dolphin.clone();
    assert_eq!(
        s.treasure,
        Some([16, 0, 5]),
        "the locate position keeps y 0"
    );
    assert!(s.treasure_active && !s.stuck);
    assert!(
        c.drain().iter().any(|u| matches!(
            u,
            ViewUpdate::EntityStatus {
                status: EntityStatus::Event(38),
                ..
            }
        )),
        "happy villager particles when the structure is found"
    );
    // Within 4 blocks of the structure the goal ends and the fish is gone.
    let mut arrived = false;
    for _ in 0..900 {
        step(&mut g);
        if !g.mobs[&id].dolphin_got_fish() {
            arrived = true;
            break;
        }
    }
    assert!(
        arrived,
        "the dolphin reached the structure: {:?}",
        g.mobs[&id].position
    );
    let at = g.mobs[&id].position;
    assert!((at.x - 16.5).hypot(at.z - 5.5) < 5.0, "{at:?}");
    assert!(!g.mobs[&id].beh.fauna.dolphin.treasure_active);
}

fn spawn_named(g: &mut Game, name: &str, x: f64, y: f64, z: f64) -> i32 {
    g.spawn_mob(
        composter_data::entities::id(name).unwrap(),
        Position { x, y, z },
    )
    .unwrap()
}

#[test]
fn got_fish_and_moistness_are_saved_and_synchronised() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "saver", 2);
    pool(&mut g);
    let id = dolphin_at(&mut g, 5.5, -61.0, 5.5);
    // `Dolphin.addAdditionalSaveData` writes both fields; a new dolphin starts at the defaults.
    {
        let m = &g.mobs[&id];
        assert!(!m.dolphin_got_fish());
        assert_eq!(m.dolphin_moistness(), dolphin::TOTAL_MOISTNESS);
        assert!(m.common.extra.get("GotFish").is_some() && m.common.extra.get("Moistness").is_some());
        assert!(m.can_pick_up_loot, "the dolphin constructor sets canPickUpLoot");
    }
    {
        let m = g.mobs.get_mut(&id).unwrap();
        m.set_dolphin_got_fish(true);
        m.set_dolphin_moistness(1234);
    }
    // The synchronised entity data carries both values.
    let pose = g.mobs[&id].appearance().pose;
    let found = |field: &str| {
        pose.extra
            .iter()
            .flatten()
            .find(|e| e.class == "Dolphin" && e.field == field)
            .map(|e| e.value)
    };
    assert_eq!(found("GOT_FISH"), Some(ExtraValue::Bool(true)));
    assert_eq!(found("MOISTNESS_LEVEL"), Some(ExtraValue::Int(1234)));
    // Saved and loaded again (the record is the entity NBT of the chunk).
    let record = g.mobs[&id].to_record(g.ticks).expect("a live mob has a record");
    assert_eq!(record.common.extra.get_i32("Moistness"), Some(1234));
    g.mobs.remove(&id);
    let back = g.restore_mob(record).expect("the dolphin comes back");
    let m = &g.mobs[&back];
    assert!(m.dolphin_got_fish());
    assert_eq!(m.dolphin_moistness(), 1234);
    assert!(m.can_pick_up_loot);
}

fn drop_item_at(g: &mut Game, x: f64, y: f64, z: f64, delay: u32, count: u8) -> i32 {
    let stack = ItemStack::new(composter_data::items::id("minecraft:stick").unwrap(), count);
    g.spawn_item_raw(
        Position { x, y, z },
        stack,
        crate::session::Velocity { x: 0.0, y: 0.0, z: 0.0 },
        delay,
    )
    .unwrap()
}

#[test]
fn a_dolphin_picks_up_a_floating_stack_and_throws_it_again_with_a_delay() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "toys", 2);
    pool(&mut g);
    let id = dolphin_at(&mut g, 5.5, -61.0, 5.5);
    let item = drop_item_at(&mut g, 5.5, -61.0, 5.5, 0, 7);
    g.dolphin_pick_up(id);
    assert!(!g.items.contains_key(&item), "the item entity is taken");
    let held = g.mobs[&id].equipment_stack("mainhand").expect("it holds the stack");
    assert_eq!(held.count, 7, "the whole stack, not one item");
    // `PlayWithItemsGoal`: the next tick it is thrown again, with the pickup delay of 40.
    assert!(g.dolphin_drop_item(id));
    assert!(g.mobs[&id].equipment_stack("mainhand").is_none());
    let thrown = g.items.values().next().expect("the thrown item");
    assert_eq!((thrown.stack.count, thrown.pickup_delay), (7, dolphin::THROWN_PICKUP_DELAY));
    assert_eq!(thrown.thrower, Some(g.mobs[&id].uuid));
    // An item that is still delayed is not picked up.
    let held_back = drop_item_at(&mut g, 5.5, -61.0, 5.5, 20, 1);
    g.dolphin_pick_up(id);
    assert!(g.items.contains_key(&held_back));
    // Nor with `mob_griefing` off.
    g.items.clear();
    drop_item_at(&mut g, 5.5, -61.0, 5.5, 0, 1);
    g.world.rules.set_flag(composter_world::gamerules::Rule::MobGriefing, false);
    g.dolphin_pick_up(id);
    assert!(g.mobs[&id].equipment_stack("mainhand").is_none());
}

#[test]
fn a_dolphin_swims_to_a_floating_item_and_plays_with_it() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "toys", 2);
    pool(&mut g);
    let id = dolphin_at(&mut g, 5.5, -61.0, 5.5);
    let item = drop_item_at(&mut g, 11.5, -61.0, 5.5, 0, 1);
    g.items.get_mut(&item).unwrap().no_gravity = true;
    let near = g.dolphin_items_near(id, [8.0; 3]);
    assert_eq!(near.first().map(|n| n.0), Some(item), "within the 8 block box");
    let far = drop_item_at(&mut g, 5.5 + 20.0, -61.0, 5.5, 0, 1);
    assert!(!g.dolphin_items_near(id, [8.0; 3]).iter().any(|n| n.0 == far));
    // It heads for the item (the goal wins the tick as soon as the wander is idle).
    let start = (g.mobs[&id].position.x - 11.5).abs();
    let mut touched = false;
    for _ in 0..400 {
        step(&mut g);
        let d = (g.mobs[&id].position.x - 11.5).abs();
        if d < start - 2.0 || !g.items.contains_key(&item) {
            touched = true;
            break;
        }
    }
    assert!(touched, "the dolphin moves to the item");
}

#[test]
fn the_jump_needs_water_ahead_and_air_above() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "jumper", 2);
    pool(&mut g);
    // The surface is y = -58 (water up to it); the dolphin faces east (yaw -90).
    let id = dolphin_at(&mut g, 3.5, -58.0, 5.5);
    g.mobs.get_mut(&id).unwrap().rotation.yaw = -90.0;
    let mut can = false;
    for _ in 0..300 {
        if g.dolphin_jump_can_use(id) {
            can = true;
            break;
        }
    }
    assert!(can, "a 1 in 10 chance each tick when the 8 blocks ahead are clear");
    // A block in the path (step 4) stops it every time.
    g.set_block(BlockPos::new(7, -58, 5), block("minecraft:stone"));
    assert!((0..300).all(|_| !g.dolphin_jump_can_use(id)));
    // A ceiling above step 5 as well.
    g.set_block(BlockPos::new(7, -58, 5), block("minecraft:water"));
    g.set_block(BlockPos::new(8, -57, 5), block("minecraft:stone"));
    assert!((0..300).all(|_| !g.dolphin_jump_can_use(id)));
}

#[test]
fn a_jumping_dolphin_leaps_arcs_and_levels_its_pitch() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "jumper", 2);
    pool(&mut g);
    let id = dolphin_at(&mut g, 3.5, -58.5, 5.5);
    g.mobs.get_mut(&id).unwrap().rotation.yaw = -90.0;
    g.mobs.get_mut(&id).unwrap().velocity = crate::session::Velocity { x: 0.0, y: 0.0, z: 0.0 };
    g.dolphin_jump_start(id);
    let v = g.mobs[&id].velocity;
    assert_eq!((v.x, v.y, v.z), (0.6, 0.7, 0.0), "0.6 of the facing and 0.7 up");
    assert_eq!(g.mobs[&id].beh.fauna.dolphin.jump, Some(false));
    let start_y = g.mobs[&id].position.y;
    let (mut peak, mut pitched, mut ended) = (start_y, false, false);
    for _ in 0..200 {
        if !g.dolphin_jump_tick(id) {
            ended = true;
            break;
        }
        peak = peak.max(g.mobs[&id].position.y);
        pitched |= g.mobs[&id].rotation.pitch != 0.0;
    }
    assert!(ended, "the goal ends once the dolphin is back in the water");
    assert!(peak > start_y + 0.5, "it leaves the water: {peak} > {start_y}");
    assert!(pitched, "the pitch follows the flight");
    assert_eq!(g.mobs[&id].rotation.pitch, 0.0, "stop resets the pitch");
    assert_eq!(g.mobs[&id].beh.fauna.dolphin.jump, None);
}

#[test]
fn a_dolphin_follows_a_boat_with_a_moving_player() {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "sailor", 2);
    pool(&mut g);
    let id = dolphin_at(&mut g, 5.5, -60.0, 5.5);
    // A boat with the player in it, 5 blocks from the dolphin, facing south.
    let boat = g
        .spawn_vehicle("minecraft:oak_boat", Position { x: 5.5, y: -59.0, z: 10.5 }, 0.0)
        .unwrap();
    let pid = player(&g, &c).entity_id;
    let p = player_mut(&mut g, &c);
    p.position = Position { x: 5.5, y: -59.0, z: 10.5 };
    p.rotation.yaw = 0.0;
    assert!(g.rides.link(pid, boat));
    // A boat at rest does not start the goal.
    assert!(!g.dolphin_follow_ridden(id));
    g.vehicles.get_mut(&boat).unwrap().velocity.z = 0.2;
    assert!(g.dolphin_follow_ridden(id));
    let f = g.mobs[&id].beh.fauna.dolphin.follow.expect("following the player");
    assert!(!f.ahead, "GO_TO_ENTITY first");
    // Behind the player (the opposite of the facing), one block lower.
    let goal = f.goal.unwrap();
    assert_eq!((goal.x, goal.y, goal.z), (5.0, -60.0, 9.0));
    // Once the dolphin is within 4 blocks of the player it changes to heading 10 blocks ahead.
    g.mobs.get_mut(&id).unwrap().position = Position { x: 5.5, y: -59.0, z: 8.0 };
    for _ in 0..12 {
        g.dolphin_follow_ridden(id);
    }
    let f = g.mobs[&id].beh.fauna.dolphin.follow.unwrap();
    assert!(f.ahead, "within 4 blocks it swims ahead");
    let goal = f.goal.unwrap();
    assert_eq!((goal.x, goal.z), (5.0, 20.0), "ten blocks ahead of the player");
    // Out of the boat: the goal ends.
    g.rides.unlink(pid);
    assert!(!g.dolphin_follow_ridden(id));
    assert!(g.mobs[&id].beh.fauna.dolphin.follow.is_none());
}

#[test]
fn a_dolphin_swims_away_from_a_guardian_within_8_blocks() {
    let mut g = game(2, 2);
    let _c = loaded(&mut g, "reef", 2);
    pool(&mut g);
    let id = dolphin_at(&mut g, 5.5, -60.0, 5.5);
    assert!(!g.dolphin_avoid_guardian(id), "no guardian, nothing to avoid");
    let guardian = spawn_named(&mut g, "minecraft:guardian", 9.5, -60.0, 5.5);
    assert!(g.dolphin_avoid_guardian(id));
    let goal = g.mobs[&id].beh.fauna.dolphin.avoid.expect("a flight point");
    assert!((goal.x - (5.5 - 16.0)).abs() < 1e-6 && (goal.z - 5.5).abs() < 1e-6, "{goal:?}");
    g.mobs.get_mut(&guardian).unwrap().position.x = 20.5;
    g.mobs.get_mut(&id).unwrap().beh.fauna.dolphin.avoid = None;
    assert!(!g.dolphin_avoid_guardian(id), "beyond 8 blocks the guardian is ignored");
}
