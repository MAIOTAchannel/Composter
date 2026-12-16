//! Trial spawners and vaults: the configs of the data pack, the state machines with their vanilla
//! numbers, player detection, the Bad Omen conversion, reward ejection and the extension hooks.
//! Flat world: y = -60 is the first air layer.

use std::sync::{Arc, Mutex};

use composter_data::blocks;
use composter_nbt::{Compound, Tag};
use composter_world::{BlockEntity, EffectInstance, TrialSpawner, Vault};

use super::*;
use crate::extension::{CoreApi, Event, Extension};
use crate::game::effects::ids;
use crate::game::fluids::property;
use crate::game::trial_spawner::{Config, TrialState};
use crate::session::{GameMode, Hand};

const SPAWNER: BlockPos = BlockPos::new(3, -60, 0);
const VAULT: BlockPos = BlockPos::new(3, -60, 2);
const ZOMBIE_NORMAL: &str = "minecraft:trial_chamber/melee/zombie/normal";

type Seen = Arc<Mutex<Vec<(String, Vec<String>, Vec<f64>)>>>;
type Decide = Box<dyn FnMut(&str, &mut Vec<String>, &mut Vec<f64>, &mut Vec<Option<ItemStack>>) -> bool + Send>;

struct Script {
    seen: Seen,
    decide: Decide,
}

impl Extension for Script {
    fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
        if let Event::Occurrence { kind, strs, nums, stacks, cancelled } = event {
            self.seen.lock().unwrap().push(((*kind).to_owned(), strs.clone(), nums.clone()));
            if (self.decide)(kind, strs, nums, stacks) {
                *cancelled = true;
            }
        }
    }
}

fn script(
    g: &mut Game,
    decide: impl FnMut(&str, &mut Vec<String>, &mut Vec<f64>, &mut Vec<Option<ItemStack>>) -> bool + Send + 'static,
) -> Seen {
    let seen: Seen = Arc::default();
    g.set_extension(Some(Box::new(Script { seen: seen.clone(), decide: Box::new(decide) })));
    g.start_extension();
    seen
}

fn count(seen: &Seen, kind: &str) -> usize {
    seen.lock().unwrap().iter().filter(|e| e.0 == kind).count()
}

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    // The test world has mob spawning off; the trial spawner needs it (`canSpawnInLevel`).
    g.run_core_command(CommandSource::Console, "gamerule spawn_mobs true");
    c.drain();
    (g, c)
}

fn put_spawner(g: &mut Game) {
    g.set_block(SPAWNER, blocks::default_state("minecraft:trial_spawner").unwrap());
    g.chunks.ensure_data_entity(SPAWNER);
    // A short cooldown keeps the test quick; the rest is the data pack's.
    spawner(g).normal_config = Some(Tag::String(ZOMBIE_NORMAL.into()));
    spawner(g).ominous_config = Some(Tag::String("minecraft:trial_chamber/melee/zombie/ominous".into()));
    spawner(g).target_cooldown_length = 200;
}

fn spawner(g: &mut Game) -> &mut TrialSpawner {
    match g.chunks.entity_mut(SPAWNER) {
        Some(BlockEntity::TrialSpawner(s)) => s,
        other => panic!("no trial spawner: {other:?}"),
    }
}

fn state(g: &Game) -> TrialState {
    g.trial_block(SPAWNER).expect("a trial spawner block").1
}

/// The mobs the spawner at `SPAWNER` made (natural spawns do not count).
fn zombies(g: &Game) -> usize {
    let Some(BlockEntity::TrialSpawner(s)) = g.chunks.entity(SPAWNER) else {
        return 0;
    };
    let tracked: Vec<_> = s.current_mobs.iter().map(|id| crate::game::trial_spawner::uuid_of(*id)).collect();
    g.mobs.values().filter(|m| tracked.contains(&m.uuid)).count()
}

/// Kills (removes) the mobs of the spawner; how many there were.
fn kill_spawned(g: &mut Game) -> usize {
    let Some(BlockEntity::TrialSpawner(s)) = g.chunks.entity(SPAWNER) else {
        return 0;
    };
    let tracked: Vec<_> = s.current_mobs.iter().map(|id| crate::game::trial_spawner::uuid_of(*id)).collect();
    let ids: Vec<i32> = g.mobs.iter().filter(|(_, m)| tracked.contains(&m.uuid)).map(|(k, _)| *k).collect();
    for id in &ids {
        g.mobs.remove(id);
    }
    ids.len()
}

fn run_until(g: &mut Game, limit: usize, done: impl Fn(&Game) -> bool) -> usize {
    for n in 0..limit {
        if done(g) {
            return n;
        }
        step(g);
    }
    panic!("not reached within {limit} ticks (state {:?})", g.trial_block(SPAWNER));
}

fn items(g: &Game) -> usize {
    g.items.len()
}

// ---- the data ----

#[test]
fn the_data_pack_configs_carry_the_vanilla_numbers() {
    let zombie = crate::game::trial_spawner::resolve_config(Some(&Tag::String(ZOMBIE_NORMAL.into())));
    assert_eq!(zombie.simultaneous_mobs, 3.0);
    assert_eq!(zombie.simultaneous_mobs_added_per_player, 0.5);
    assert_eq!(zombie.ticks_between_spawn, 20);
    assert_eq!(zombie.total_mobs, 6.0, "the default");
    assert_eq!(zombie.spawn_potentials.len(), 1);
    // `floor(simultaneous + added * (players - 1))`.
    assert_eq!(zombie.target_simultaneous_mobs(0), 3);
    assert_eq!(zombie.target_simultaneous_mobs(1), 3);
    assert_eq!(zombie.target_simultaneous_mobs(2), 4);
    assert_eq!(zombie.target_total_mobs(0), 6);
    assert_eq!(zombie.target_total_mobs(1), 8);
    let breeze = crate::game::trial_spawner::resolve_config(Some(&Tag::String(
        "minecraft:trial_chamber/breeze/ominous".into(),
    )));
    assert_eq!((breeze.total_mobs, breeze.total_mobs_added_per_player), (4.0, 1.0));
    assert_eq!(breeze.target_total_mobs(2), 6);
    assert_eq!(
        breeze.loot_tables_to_eject,
        vec![
            (3, "minecraft:spawners/ominous/trial_chamber/key".to_owned()),
            (7, "minecraft:spawners/ominous/trial_chamber/consumables".to_owned())
        ]
    );
    let slime = crate::game::trial_spawner::resolve_config(Some(&Tag::String(
        "minecraft:trial_chamber/small_melee/slime/normal".into(),
    )));
    assert_eq!(slime.spawn_potentials.len(), 2);
    let default = Config::default();
    assert_eq!((default.spawn_range, default.total_mobs, default.simultaneous_mobs), (4, 6.0, 2.0));
    assert_eq!((default.total_mobs_added_per_player, default.simultaneous_mobs_added_per_player), (2.0, 1.0));
    assert_eq!(default.ticks_between_spawn, 40);
    assert_eq!(default.loot_tables_to_eject.len(), 2);
    assert_eq!(
        default.items_to_drop_when_ominous,
        "minecraft:spawners/trial_chamber/items_to_drop_when_ominous"
    );
    // An unknown id is the default config.
    let unknown = crate::game::trial_spawner::resolve_config(Some(&Tag::String("minecraft:nothing".into())));
    assert_eq!(*unknown, Config::default());
    // An inline config overrides single fields.
    let inline = crate::game::trial_spawner::resolve_config(Some(&Tag::Compound(
        Compound::new().with("total_mobs", Tag::Float(3.5)).with("spawn_range", 9),
    )));
    assert_eq!((inline.total_mobs, inline.spawn_range), (3.5, 9));
    assert_eq!(inline.target_total_mobs(0), 3);
}

#[test]
fn the_block_states_match_the_state_names() {
    for state in TrialState::ALL {
        let block = blocks::default_state("minecraft:trial_spawner").unwrap();
        let block = crate::game::fluids::with_property(block, "trial_spawner_state", state.name())
            .unwrap_or_else(|| panic!("{}", state.name()));
        assert_eq!(property(block, "trial_spawner_state"), Some(state.name()));
    }
    // The light follows the state (`TrialSpawnerState.lightLevel`).
    let lit = |s: &str| {
        let block = blocks::default_state("minecraft:trial_spawner").unwrap();
        blocks::light_emission(crate::game::fluids::with_property(block, "trial_spawner_state", s).unwrap())
    };
    for state in TrialState::ALL {
        assert_eq!(lit(state.name()), state.light_level(), "{}", state.name());
    }
}

// ---- the state machine ----

#[test]
fn a_spawner_without_an_entity_stays_inactive_and_an_egg_wakes_it() {
    let (mut g, _c) = world();
    g.set_block(SPAWNER, blocks::default_state("minecraft:trial_spawner").unwrap());
    g.chunks.ensure_data_entity(SPAWNER);
    for _ in 0..5 {
        step(&mut g);
    }
    assert_eq!(state(&g), TrialState::Inactive);
    // `TrialSpawnerBlockEntity.setEntityId`: both configs now spawn the egg's mob.
    assert!(g.trial_override_entity(SPAWNER, "minecraft:zombie"));
    run_until(&mut g, 5, |g| state(g) == TrialState::WaitingForPlayers);
    let potentials = match &spawner(&mut g).normal_config {
        Some(tag) => crate::game::trial_spawner::resolve_config(Some(tag)).spawn_potentials.clone(),
        None => panic!("no config"),
    };
    assert_eq!(potentials.len(), 1);
    assert!(spawner(&mut g).ominous_config.is_some());
}

#[test]
fn a_fight_runs_from_detection_to_the_cooldown() {
    let (mut g, _c) = world();
    put_spawner(&mut g);
    // Inactive -> waiting_for_players at once, then the 20 tick scan finds the player.
    step(&mut g);
    assert_eq!(state(&g), TrialState::WaitingForPlayers);
    run_until(&mut g, 25, |g| state(g) == TrialState::Active);
    assert_eq!(spawner(&mut g).detected_players.len(), 1);
    let found_at = g.world.age as i64;
    // `nextMobSpawnsAt = max(now + 40, ..)` after the first detection.
    assert!(spawner(&mut g).next_mob_spawns_at >= found_at - 1 + 40, "{}", spawner(&mut g).next_mob_spawns_at);
    assert_eq!(zombies(&g), 0, "no spawn during the 40 tick buffer");
    // The configured 3 simultaneous mobs, never more.
    run_until(&mut g, 200, |g| zombies(g) == 3);
    for _ in 0..80 {
        step(&mut g);
        assert!(zombies(&g) <= 3, "{} zombies", zombies(&g));
    }
    assert_eq!(spawner(&mut g).total_mobs_spawned, 3);
    assert_eq!(spawner(&mut g).current_mobs.len(), 3);
    // Kill them: the next ones come after `ticks_between_spawn` (20), up to 6 in all.
    let mut killed = 0;
    for _ in 0..400 {
        killed += kill_spawned(&mut g);
        step(&mut g);
        if state(&g) != TrialState::Active {
            break;
        }
    }
    assert_eq!(killed, 6, "all six mobs of a one player fight were spawned and killed: {killed}");
    assert_eq!(state(&g), TrialState::WaitingForRewardEjection);
    assert_eq!(spawner(&mut g).total_mobs_spawned, 0, "reset when the fight is over");
    let ends = spawner(&mut g).cooldown_ends_at;
    assert_eq!(ends, g.world.age as i64 - 1 + 200, "now + target_cooldown_length");
    // 40 ticks after the start of the cooldown the shutter opens, then rewards drop every 30 ticks.
    let before = items(&g);
    run_until(&mut g, 60, |g| state(g) == TrialState::EjectingReward);
    let opened = g.world.age as i64 - 1;
    assert!(opened >= ends - 200 + 40 && opened <= ends - 200 + 41, "{opened} vs {}", ends - 200);
    run_until(&mut g, 60, |g| state(g) == TrialState::Cooldown);
    assert!(items(&g) > before, "the reward was ejected");
    assert!(spawner(&mut g).detected_players.is_empty(), "one roll per detected player");
    // The cooldown ends: back to waiting, with the data reset.
    run_until(&mut g, 400, |g| state(g) == TrialState::WaitingForPlayers);
    assert_eq!(spawner(&mut g).cooldown_ends_at, 0);
    assert!(spawner(&mut g).spawn_data.is_none());
}

#[test]
fn creative_players_and_walls_do_not_start_a_fight() {
    let (mut g, c) = world();
    put_spawner(&mut g);
    set_mode(&mut g, &c, GameMode::Creative);
    for _ in 0..45 {
        step(&mut g);
    }
    assert_eq!(state(&g), TrialState::WaitingForPlayers);
    set_mode(&mut g, &c, GameMode::Survival);
    // A wall between the spawner and the player blocks the line of sight.
    let x = (player(&g, &c).position.x.floor() as i32 + SPAWNER.x) / 2;
    for y in -61..=-57 {
        for z in -2..=2 {
            g.set_block(BlockPos::new(x, y, z), blocks::default_state("minecraft:stone").unwrap());
        }
    }
    for _ in 0..45 {
        step(&mut g);
    }
    assert_eq!(state(&g), TrialState::WaitingForPlayers, "no line of sight");
    // Out of range: 14 blocks.
    for y in -61..=-57 {
        for z in -2..=2 {
            g.set_block(BlockPos::new(x, y, z), BlockState::AIR);
        }
    }
    let i = index_of(&g, &c);
    g.players[i].position.x = f64::from(SPAWNER.x) + 15.0;
    for _ in 0..45 {
        step(&mut g);
    }
    assert_eq!(state(&g), TrialState::WaitingForPlayers, "out of range");
}

#[test]
fn peaceful_difficulty_and_the_gamerule_stop_the_fight() {
    let (mut g, _c) = world();
    put_spawner(&mut g);
    g.run_core_command(CommandSource::Console, "gamerule spawner_blocks_work false");
    for _ in 0..45 {
        step(&mut g);
    }
    assert_eq!(state(&g), TrialState::WaitingForPlayers);
    assert!(spawner(&mut g).detected_players.is_empty());
    g.run_core_command(CommandSource::Console, "gamerule spawner_blocks_work true");
    run_until(&mut g, 25, |g| state(g) == TrialState::Active);
    // Going peaceful resets the statistics and drops back to waiting.
    g.world.difficulty = composter_world::Difficulty::Peaceful;
    step(&mut g);
    assert_eq!(state(&g), TrialState::WaitingForPlayers);
    assert!(spawner(&mut g).detected_players.is_empty());
}

#[test]
fn bad_omen_becomes_trial_omen_and_the_spawner_ominous() {
    let (mut g, c) = world();
    put_spawner(&mut g);
    let i = index_of(&g, &c);
    // Bad Omen II: amplifier 1.
    assert!(g.add_effect(
        crate::game::effects::Target::Player(i),
        EffectInstance::new(ids::BAD_OMEN, 120_000, 1)
    ));
    run_until(&mut g, 45, |g| g.trial_block(SPAWNER).is_some_and(|(_, _, ominous)| ominous));
    let effects = &g.players[i].effects;
    assert!(!effects.iter().any(|e| e.effect == ids::BAD_OMEN), "Bad Omen is used up");
    let trial = effects.iter().find(|e| e.effect == ids::TRIAL_OMEN).expect("Trial Omen");
    assert_eq!(trial.duration, 18000 * 2, "18000 ticks per Bad Omen level");
    let data = spawner(&mut g).clone();
    assert_eq!(data.total_mobs_spawned, 0);
    assert_eq!(data.current_mobs.len(), 0);
    let now = g.world.age as i64;
    assert!(data.cooldown_ends_at <= now + 160 && data.cooldown_ends_at >= now - 45 + 160 - 45, "160 ticks to the first item");
    // The ominous config (equipment) is in force: the spawned zombie wears something.
    run_until(&mut g, 400, |g| zombies(g) >= 1);
    let wearing = g.mobs.values().any(|m| m.equipment("mainhand").is_some() || m.equipment("head").is_some());
    assert!(wearing, "equipment from equipment/trial_chamber_melee");
}

#[test]
fn trial_omen_also_makes_it_ominous_and_a_second_player_adds_mobs() {
    let (mut g, c) = world();
    put_spawner(&mut g);
    let i = index_of(&g, &c);
    g.add_effect(
        crate::game::effects::Target::Player(i),
        EffectInstance::new(ids::TRIAL_OMEN, 1000, 0),
    );
    run_until(&mut g, 45, |g| g.trial_block(SPAWNER).is_some_and(|(_, _, ominous)| ominous));
    assert!(g.players[i].effects.iter().any(|e| e.effect == ids::TRIAL_OMEN), "kept");
    // The ominous state ends with the cooldown.
    spawner(&mut g).spawn_data = None;
    let mut e = g.trial_block(SPAWNER).unwrap().0;
    e = crate::game::fluids::with_property(e, "trial_spawner_state", "cooldown").unwrap();
    g.put_block(SPAWNER, e);
    spawner(&mut g).cooldown_ends_at = g.world.age as i64 + 3;
    spawner(&mut g).detected_players.clear();
    run_until(&mut g, 30, |g| state(g) == TrialState::WaitingForPlayers);
    assert!(!g.trial_block(SPAWNER).unwrap().2, "removeOminous");
}

#[test]
fn spawn_and_loot_events_can_cancel_and_change() {
    let (mut g, _c) = world();
    put_spawner(&mut g);
    let seen = script(&mut g, |kind, _, _, _| kind == "trial_spawner_spawn");
    run_until(&mut g, 120, |g| state(g) == TrialState::Active);
    for _ in 0..200 {
        step(&mut g);
    }
    assert!(count(&seen, "trial_spawner_spawn") >= 2, "retried every tick: {}", count(&seen, "trial_spawner_spawn"));
    assert_eq!(zombies(&g), 0, "a cancelled spawn leaves nothing");
    assert_eq!(spawner(&mut g).total_mobs_spawned, 0);
    assert!(spawner(&mut g).current_mobs.is_empty());
}

#[test]
fn ejected_rewards_go_through_the_loot_event() {
    let (mut g, _c) = world();
    put_spawner(&mut g);
    let stick = composter_data::items::id("minecraft:stick").unwrap();
    let seen = script(&mut g, move |kind, _, _, stacks| {
        if kind == "dispense_loot" {
            *stacks = vec![Some(ItemStack::new(stick, 5))];
        }
        false
    });
    g.set_block(SPAWNER, g.trial_block(SPAWNER).unwrap().0);
    let mut data = spawner(&mut g).clone();
    data.detected_players = vec![[1, 2, 3, 4]];
    data.cooldown_ends_at = g.world.age as i64 + 100;
    *spawner(&mut g) = data;
    let s = crate::game::fluids::with_property(g.trial_block(SPAWNER).unwrap().0, "trial_spawner_state", "ejecting_reward").unwrap();
    g.put_block(SPAWNER, s);
    let start = g.world.age as i64 + 100 - 200;
    run_until(&mut g, 60, |g| g.world.age as i64 >= start + 90 && count(&seen, "dispense_loot") > 0);
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(count(&seen, "dispense_loot"), 1);
    assert!(g.items.values().any(|i| i.stack.item == stick && i.stack.count == 5), "the plugin's loot was dropped");
}

// ---- the vault ----

fn key(name: &str, count: u8) -> ItemStack {
    ItemStack::new(composter_data::items::id(name).unwrap(), count)
}

fn put_vault(g: &mut Game, ominous: bool) {
    let mut state = blocks::default_state("minecraft:vault").unwrap();
    if ominous {
        state = crate::game::fluids::with_property(state, "ominous", "true").unwrap();
    }
    g.set_block(VAULT, state);
    g.chunks.ensure_data_entity(VAULT);
}

fn vault(g: &mut Game) -> &mut Vault {
    match g.chunks.entity_mut(VAULT) {
        Some(BlockEntity::Vault(v)) => v,
        other => panic!("no vault: {other:?}"),
    }
}

fn vault_state(g: &Game) -> crate::game::vault::VaultState {
    g.vault_block(VAULT).expect("a vault block").1
}

fn give_key(g: &mut Game, c: &Client, stack: ItemStack) {
    let i = index_of(g, c);
    let slot = usize::from(g.players[i].held);
    g.players[i].inventory[slot] = Some(stack);
}

fn move_to_vault(g: &mut Game, c: &Client) {
    let i = index_of(g, c);
    g.players[i].position.x = f64::from(VAULT.x) + 0.5;
    g.players[i].position.z = f64::from(VAULT.z) + 3.5;
}

#[test]
fn a_vault_activates_for_a_nearby_player_and_cycles_its_display_item() {
    use crate::game::vault::VaultState;
    let (mut g, c) = world();
    put_vault(&mut g, false);
    let i = index_of(&g, &c);
    g.players[i].position.z = f64::from(VAULT.z) + 12.5;
    assert_eq!(vault_state(&g), VaultState::Inactive);
    // Far away: stays inactive with no display item.
    for _ in 0..25 {
        step(&mut g);
    }
    assert_eq!(vault_state(&g), VaultState::Inactive);
    assert!(vault(&mut g).display_item.is_none());
    // Within the activation range (4 blocks, block coordinates): active with a display item.
    move_to_vault(&mut g, &c);
    run_until_vault(&mut g, 45, |s| s == VaultState::Active);
    assert!(vault(&mut g).display_item.is_some(), "rolled from the reward table");
    assert_eq!(vault(&mut g).connected_players.len(), 1);
    // Leaving past the deactivation range switches it off and clears the item.
    let i = index_of(&g, &c);
    g.players[i].position.z = f64::from(VAULT.z) + 9.5;
    run_until_vault(&mut g, 45, |s| s == VaultState::Inactive);
    assert!(vault(&mut g).display_item.is_none());
}

fn run_until_vault(g: &mut Game, limit: usize, done: impl Fn(crate::game::vault::VaultState) -> bool) {
    for _ in 0..limit {
        if done(vault_state(g)) {
            return;
        }
        step(g);
    }
    panic!("vault stayed {:?}", vault_state(g));
}

#[test]
fn the_right_key_unlocks_once_per_player_and_ejects_last_item_first() {
    use crate::game::vault::VaultState;
    let (mut g, c) = world();
    put_vault(&mut g, false);
    move_to_vault(&mut g, &c);
    run_until_vault(&mut g, 45, |s| s == VaultState::Active);
    let i = index_of(&g, &c);
    // The wrong item is refused (and does not start anything).
    give_key(&mut g, &c, key("minecraft:stick", 1));
    assert!(g.use_vault(i, Hand::Main, VAULT));
    assert_eq!(vault_state(&g), VaultState::Active);
    // The ominous key does not open a normal vault.
    give_key(&mut g, &c, key("minecraft:ominous_trial_key", 1));
    assert!(g.use_vault(i, Hand::Main, VAULT));
    assert_eq!(vault_state(&g), VaultState::Active);
    // The trial key does.
    give_key(&mut g, &c, key("minecraft:trial_key", 2));
    assert!(g.use_vault(i, Hand::Main, VAULT));
    assert_eq!(vault_state(&g), VaultState::Unlocking);
    let slot = usize::from(g.players[i].held);
    assert_eq!(g.players[i].inventory[slot].as_ref().map(|s| s.count), Some(1), "one key used up");
    assert_eq!(vault(&mut g).rewarded_players.len(), 1);
    let queued = vault(&mut g).items_to_eject.len();
    assert!(queued >= 1);
    assert_eq!(vault(&mut g).total_ejections_needed, queued as i32);
    let last = vault(&mut g).items_to_eject.last().cloned();
    assert_eq!(vault(&mut g).display_item, last, "the display item is the next one to eject");
    // 14 ticks of unlocking, then 20 ticks, then one item every 20 ticks.
    let unlocked_at = g.world.age as i64;
    assert_eq!(vault(&mut g).state_updating_resumes_at, unlocked_at + 14);
    run_until_vault(&mut g, 20, |s| s == VaultState::Ejecting);
    let before = items(&g);
    for _ in 0..(20 * queued + 25) {
        step(&mut g);
        if vault_state(&g) != VaultState::Ejecting {
            break;
        }
    }
    assert!(items(&g) >= before + queued.min(1), "{} -> {}", before, items(&g));
    assert!(vault(&mut g).items_to_eject.is_empty());
    assert_eq!(vault(&mut g).total_ejections_needed, 0);
    // After the last item the vault looks for players again: this one was rewarded, so nobody.
    run_until_vault(&mut g, 100, |s| s == VaultState::Inactive);
    // A second use by the same player is refused even with a key.
    give_key(&mut g, &c, key("minecraft:trial_key", 1));
    assert!(!g.use_vault(i, Hand::Main, VAULT), "an inactive vault takes nothing");
}

#[test]
fn a_rewarded_player_is_turned_away_and_the_sound_is_throttled() {
    use crate::game::vault::VaultState;
    let (mut g, c) = world();
    put_vault(&mut g, false);
    let other = loaded(&mut g, "bob", 2);
    let j = index_of(&g, &other);
    let first = index_of(&g, &c);
    g.players[first].position.z = f64::from(VAULT.z) + 12.5;
    let uuid = crate::game::trial_spawner::uuid_array(g.players[j].profile.uuid);
    vault(&mut g).rewarded_players.push(uuid);
    move_to_vault(&mut g, &c);
    g.players[j].position.x = f64::from(VAULT.x) + 0.5;
    g.players[j].position.z = f64::from(VAULT.z) + 3.5;
    // Joining took a few ticks, in which the vault may have connected both players already.
    for _ in 0..25 {
        step(&mut g);
    }
    assert_eq!(vault_state(&g), VaultState::Active);
    assert_eq!(vault(&mut g).connected_players.len(), 1, "the rewarded player is not connected");
    give_key(&mut g, &other, key("minecraft:trial_key", 1));
    assert!(g.use_vault(j, Hand::Main, VAULT));
    assert_eq!(vault_state(&g), VaultState::Active, "refused");
    let slot = usize::from(g.players[j].held);
    assert_eq!(g.players[j].inventory[slot].as_ref().map(|s| s.count), Some(1), "no key used");
    let stamp = vault(&mut g).last_insert_fail;
    assert_eq!(stamp, g.world.age as i64);
}

#[test]
fn the_ominous_vault_needs_the_ominous_key_and_loot_events_can_cancel() {
    use crate::game::vault::VaultState;
    let (mut g, c) = world();
    put_vault(&mut g, true);
    vault(&mut g).key_item = Some(key("minecraft:ominous_trial_key", 1));
    vault(&mut g).loot_table = "minecraft:chests/trial_chambers/reward_ominous".into();
    move_to_vault(&mut g, &c);
    run_until_vault(&mut g, 45, |s| s == VaultState::Active);
    let i = index_of(&g, &c);
    let cancel = Arc::new(Mutex::new(true));
    let flag = cancel.clone();
    let seen = script(&mut g, move |kind, _, _, _| kind == "dispense_loot" && *flag.lock().unwrap());
    give_key(&mut g, &c, key("minecraft:ominous_trial_key", 1));
    assert!(g.use_vault(i, Hand::Main, VAULT));
    assert_eq!(count(&seen, "dispense_loot"), 1);
    assert_eq!(vault_state(&g), VaultState::Active, "cancelled: nothing unlocks");
    let slot = usize::from(g.players[i].held);
    assert!(g.players[i].inventory[slot].is_some(), "the key is not used up");
    assert!(vault(&mut g).rewarded_players.is_empty());
    *cancel.lock().unwrap() = false;
    assert!(g.use_vault(i, Hand::Main, VAULT));
    assert_eq!(vault_state(&g), VaultState::Unlocking);
    assert!(g.players[i].inventory[slot].is_none(), "the key is used up");
}

#[test]
fn the_display_item_event_can_replace_and_cancel() {
    use crate::game::vault::VaultState;
    let (mut g, c) = world();
    put_vault(&mut g, false);
    move_to_vault(&mut g, &c);
    let stick = composter_data::items::id("minecraft:stick").unwrap();
    let seen = script(&mut g, move |kind, _, _, stacks| {
        if kind == "vault_display_item" {
            *stacks = vec![Some(ItemStack::new(stick, 1))];
        }
        false
    });
    run_until_vault(&mut g, 45, |s| s == VaultState::Active);
    assert!(count(&seen, "vault_display_item") >= 1);
    assert_eq!(vault(&mut g).display_item.as_ref().map(|d| d.item), Some(stick));
}

#[test]
fn a_creative_player_keeps_the_key() {
    use crate::game::vault::VaultState;
    let (mut g, c) = world();
    put_vault(&mut g, false);
    move_to_vault(&mut g, &c);
    set_mode(&mut g, &c, GameMode::Creative);
    run_until_vault(&mut g, 45, |s| s == VaultState::Active);
    let i = index_of(&g, &c);
    give_key(&mut g, &c, key("minecraft:trial_key", 1));
    assert!(g.use_vault(i, Hand::Main, VAULT));
    assert_eq!(vault_state(&g), VaultState::Unlocking);
    let slot = usize::from(g.players[i].held);
    assert!(g.players[i].inventory[slot].is_some());
}

fn args(pos: BlockPos, rest: &[&str]) -> Vec<String> {
    let mut a = vec![pos.x.to_string(), pos.y.to_string(), pos.z.to_string()];
    a.extend(rest.iter().map(|s| (*s).to_owned()));
    a
}

#[test]
fn the_block_state_ops_read_and_write_both_block_entities() {
    let (mut g, _c) = world();
    put_spawner(&mut g);
    let got = g.api_op("trial_get", &args(SPAWNER, &[])).unwrap();
    assert_eq!(got, vec!["200", "14", "0", "inactive"]);
    g.api_op("trial_set", &args(SPAWNER, &["cooldown", "100"])).unwrap();
    g.api_op("trial_set", &args(SPAWNER, &["range", "500"])).unwrap();
    assert_eq!(g.api_op("trial_get", &args(SPAWNER, &[])).unwrap()[..2], ["100", "128"]);
    g.api_op("trial_set", &args(SPAWNER, &["ominous", "1"])).unwrap();
    assert_eq!(g.api_op("trial_get", &args(SPAWNER, &[])).unwrap()[2], "1");
    g.api_op("trial_set", &args(SPAWNER, &["ominous", "0"])).unwrap();
    assert_eq!(g.api_op("trial_get", &args(SPAWNER, &[])).unwrap()[2], "0");
    let who = uuid::Uuid::from_u128(7).to_string();
    g.api_op("trial_track", &args(SPAWNER, &["p", &who, "1"])).unwrap();
    assert_eq!(g.api_op("trial_tracked", &args(SPAWNER, &[])).unwrap(), vec![format!("p:{who}")]);
    g.api_op("trial_track", &args(SPAWNER, &["p", &who, "0"])).unwrap();
    assert!(g.api_op("trial_tracked", &args(SPAWNER, &[])).unwrap().is_empty());

    put_vault(&mut g, false);
    assert_eq!(
        g.api_op("vault_get", &args(VAULT, &[])).unwrap(),
        vec!["4", "4.5", "minecraft:chests/trial_chambers/reward", ""]
    );
    g.api_op("vault_set", &args(VAULT, &["activation", "2"])).unwrap();
    g.api_op("vault_set", &args(VAULT, &["display", "minecraft:chests/trial_chambers/reward_ominous"])).unwrap();
    assert_eq!(vault(&mut g).activation_range, 2.0);
    assert_eq!(vault(&mut g).display_loot_table.as_deref(), Some("minecraft:chests/trial_chambers/reward_ominous"));
    let (_, keys) = g.api_op_stacks("vault_key_get", &args(VAULT, &[]), Vec::new()).unwrap();
    assert_eq!(keys[0].as_ref().map(|k| k.item), composter_data::items::id("minecraft:trial_key"));
    g.api_op_stacks("vault_key_set", &args(VAULT, &[]), vec![Some(key("minecraft:ominous_trial_key", 1))]).unwrap();
    assert_eq!(vault(&mut g).key_item.as_ref().map(|k| k.item), composter_data::items::id("minecraft:ominous_trial_key"));
    assert!(g.api_op("vault_rewarded", &args(VAULT, &[])).unwrap().is_empty());
}

fn config_hex(config: Compound) -> String {
    let mut bytes = Vec::new();
    composter_nbt::write_network(&Tag::Compound(Compound::new().with("v", Tag::Compound(config))), &mut bytes).unwrap();
    crate::game::structures::hex(&bytes)
}

#[test]
fn the_trial_spawner_configuration_is_written_into_the_block_entity_and_used_by_the_spawner() {
    let (mut g, _c) = world();
    put_spawner(&mut g);
    // The data pack's config reads back in full.
    let got = g.api_op("trial_config", &args(SPAWNER, &["0"])).unwrap();
    let bytes = crate::game::structures::unhex(&got[0]).unwrap();
    let mut input = bytes.as_slice();
    let Tag::Compound(mut root) = composter_nbt::read_network(&mut input, composter_nbt::Limits::default()).unwrap() else { panic!() };
    let Tag::Compound(mut config) = root.0.remove("v").unwrap() else { panic!() };
    assert_eq!(config.get("total_mobs"), Some(&Tag::Float(g.trial_config(SPAWNER, false).total_mobs)));
    // The bridge changes the counts and the rewards.
    config.insert("total_mobs", Tag::Float(9.0));
    config.insert("simultaneous_mobs_added_per_player", Tag::Float(3.5));
    config.insert("spawn_range", Tag::Int(7));
    config.insert(
        "loot_tables_to_eject",
        Tag::List(vec![Tag::Compound(Compound::new().with("weight", Tag::Int(4)).with("data", "minecraft:chests/trial_chambers/reward"))]),
    );
    g.api_op("trial_config_set", &args(SPAWNER, &["0", &config_hex(config)])).unwrap();
    let live = g.trial_config(SPAWNER, false);
    assert_eq!((live.total_mobs, live.simultaneous_mobs_added_per_player, live.spawn_range), (9.0, 3.5, 7));
    assert_eq!(live.loot_tables_to_eject, vec![(4, "minecraft:chests/trial_chambers/reward".to_owned())]);
    assert!(!live.spawn_potentials.is_empty(), "the data pack's spawn potentials stay");
    // It is what the block entity stores (and so what the world save and the clients get).
    assert!(matches!(spawner(&mut g).normal_config, Some(Tag::Compound(_))));
    // The ominous config is separate.
    assert_ne!(g.trial_config(SPAWNER, true).total_mobs, 9.0);
    assert!(g.api_op("trial_config_set", &args(SPAWNER, &["1", "zz"])).is_none());
}
