//! World-level state: block access, world data (seed, spawn, time), operators and the
//! per-tick fan-out of light changes.

use composter_world::gamerules::{GameRules, Rule};
use composter_world::persist::{AccessList, ClockSettings, OpEntry, WorldData};
use composter_world::{BlockPos, BlockState, ChunkPos};
use uuid::Uuid;

use super::pipeline::Done;
use super::{Game, TIME_INTERVAL};
use crate::config::CoreConfig;
use crate::session::{Position, ViewUpdate};

/// World-wide data; what [`WorldData`] stores.
pub(super) struct WorldState {
    pub seed: i64,
    pub spawn: Position,
    pub spawn_dimension: String,
    pub age: u64,
    pub time_of_day: u64,
    pub clock: ClockSettings,
    pub spawn_rotation: composter_world::Rotation,
    pub difficulty: composter_world::Difficulty,
    /// The difficulty lock button (`difficulty_settings.locked`).
    pub difficulty_locked: bool,
    pub weather: super::weather::Weather,
    /// The game rules (`data/minecraft/game_rules.dat`).
    pub rules: GameRules,
    /// Objectives, scores and teams (`data/minecraft/scoreboard.dat`).
    pub scoreboard: composter_world::scoreboard::Scoreboard,
    /// The stored world data could not be read: nothing is written back this session.
    pub persist: bool,
}

impl WorldState {
    pub fn from_config(config: &CoreConfig) -> Self {
        // The configuration only provides the defaults of a world without stored rules.
        let mut rules = GameRules::default();
        rules.set_flag(Rule::TntExplodes, config.tnt_explodes);
        rules.set_flag(Rule::MobGriefing, config.mob_griefing);
        rules.set_flag(Rule::SpawnMobs, config.mob_spawning);
        rules.set_int(
            Rule::PlayersSleepingPercentage,
            config.players_sleeping_percentage as i32,
        );
        rules.set_int(Rule::RespawnRadius, config.spawn_radius as i32);
        Self {
            rules,
            scoreboard: Default::default(),
            seed: config.seed,
            spawn: config.spawn,
            spawn_dimension: composter_world::Dimension::Overworld.key().to_owned(),
            age: 0,
            time_of_day: 0,
            clock: ClockSettings::default(),
            spawn_rotation: Default::default(),
            difficulty: Default::default(),
            difficulty_locked: false,
            weather: super::weather::Weather::new(Default::default(), config.seed),
            persist: true,
        }
    }
}

impl Game {
    /// Whether `pos` is inside the height range (`min_y` / `height`) of this dimension.
    pub(super) fn in_world_height(&self, pos: BlockPos) -> bool {
        (self.chunks.y_range.0..self.chunks.y_range.1).contains(&pos.y)
    }
}

impl Game {
    /// Reads the world data and the operator list. Runs once in [`Game::new`], before any
    /// player exists, so waiting for the I/O thread is fine.
    pub(super) fn load_startup_state(&mut self) {
        self.chunks.io.load_world();
        self.chunks.io.load_ops();
        self.chunks.io.load_borders();
        self.chunks.expect_result();
        self.chunks.expect_result();
        self.chunks.expect_result();
        for list in [
            AccessList::Banned,
            AccessList::BannedIps,
            AccessList::Allowed,
        ] {
            self.chunks.io.load_access(list);
            self.chunks.expect_result();
        }
        self.chunks.wait_idle();
        let mut borders = None;
        for done in self.chunks.poll() {
            match done {
                Done::Borders(stored) => borders = Some(stored),
                Done::World(Ok(Some(data))) => {
                    self.world.seed = data.seed;
                    if data.spawn.x.is_finite()
                        && data.spawn.y.is_finite()
                        && data.spawn.z.is_finite()
                    {
                        self.world.spawn = data.spawn;
                        self.world.spawn_dimension = data.spawn_dimension;
                        self.world.spawn_rotation = data.spawn_rotation;
                    }
                    self.world.age = data.world_age;
                    self.chunks.next_tick_order = data.next_tick_order;
                    self.world.time_of_day = data.time_of_day;
                    self.world.clock = data.clock;
                    self.world.difficulty = data.difficulty;
                    self.world.difficulty_locked = data.difficulty_locked;
                    if let Some(hardcore) = data.hardcore {
                        self.hardcore = hardcore;
                    }
                    self.world.weather = super::weather::Weather::new(data.weather, data.seed);
                    self.rng = super::rng::Rng::new(data.seed);
                    self.end_fight = super::end_fight::EndFight::from_data(data.end_fight);
                    if let Some(rules) = data.game_rules {
                        self.world.rules = rules;
                    }
                    if let Some(board) = data.scoreboard {
                        self.world.scoreboard = board;
                    }
                    if let Some(bars) = data.bossbars {
                        self.cmd.bossbars = bars;
                    }
                    self.maps.load(&data.maps, data.map_last_id, data.world_age);
                    if let Some((delay, chance)) = data.wandering_trader {
                        self.mob_world.trader.spawn_delay = delay;
                        self.mob_world.trader.spawn_chance = chance;
                    }
                    if let Some(packs) = &data.datapacks {
                        self.restore_datapacks(packs);
                    } else {
                        self.restore_initial_datapacks();
                    }
                    if let Some(events) = &data.scheduled_events {
                        self.restore_scheduled_events(events);
                    }
                    if let Some(raids) = &data.raids {
                        self.mob_world.raids =
                            super::mobs::raids::Raids::from_data(raids, &mut self.rng);
                    }
                }
                Done::World(Ok(None)) => self.restore_initial_datapacks(),
                Done::World(Err(error)) => {
                    tracing::error!(%error,
                        "cannot read the world data; using the configuration and not saving it this session");
                    self.world.persist = false;
                }
                Done::Access(list, Ok(entries)) => match list {
                    AccessList::Banned => self.cmd.banned = entries,
                    AccessList::BannedIps => self.cmd.banned_ips = entries,
                    AccessList::Allowed => self.cmd.allowed = entries,
                },
                Done::Access(_, Err(error)) => {
                    tracing::error!(%error, "cannot read a ban or whitelist file");
                }
                Done::Ops(Ok(ops)) => self.ops = ops,
                Done::Ops(Err(error)) => {
                    tracing::error!(%error,
                        "cannot read the operator list; nobody is an operator and changes are not saved this session");
                    self.ops_persist = false;
                }
                _ => {}
            }
        }
        if let Some(stored) = borders {
            self.apply_loaded_borders(stored);
        }
    }

    pub(super) fn save_world_data(&mut self) {
        // In a created world (a command run `in` it, a plugin call) `self.world` holds that
        // world's level: the main level is written from its place, then the world's own.
        if self.dim.is_custom() {
            let here = self.dim;
            self.enter(composter_world::Dimension::Overworld);
            self.save_world_data();
            self.enter(here);
            self.save_custom_levels();
            return;
        }
        self.save_borders();
        if !self.world.persist {
            return;
        }
        let next_tick_order = self.overworld_cache().next_tick_order;
        let (maps, map_last_id) = self.maps.take_dirty();
        let data = WorldData {
            seed: self.world.seed,
            spawn: self.world.spawn,
            spawn_dimension: self.world.spawn_dimension.clone(),
            world_age: self.world.age,
            next_tick_order,
            spawn_rotation: self.world.spawn_rotation,
            difficulty: self.world.difficulty,
            difficulty_locked: self.world.difficulty_locked,
            hardcore: Some(self.hardcore),
            time_of_day: self.world.time_of_day,
            // The saved clock keeps its own pause state; `advance_time` is a separate game rule.
            clock: self.world.clock,
            weather: self.world.weather.state,
            end_fight: Some(self.end_fight.to_data()),
            game_rules: Some(self.world.rules.clone()),
            scoreboard: Some(self.world.scoreboard.clone()),
            bossbars: Some(self.cmd.bossbars.clone()),
            maps,
            map_last_id,
            wandering_trader: Some((
                self.mob_world.trader.spawn_delay,
                self.mob_world.trader.spawn_chance,
            )),
            raids: Some(self.mob_world.raids.to_data()),
            scheduled_events: Some(self.packed_scheduled_events()),
            datapacks: Some(self.packed_datapacks()),
        };
        let mode = self.config.default_game_mode;
        self.overworld_cache().io.save_world(data, mode);
    }

    // ---- game rules ----

    /// `ClockInstance.packNetworkState`: the clock a client sees stands still while the
    /// `advance_time` rule is off.
    pub(super) fn network_clock(&self) -> ClockSettings {
        let mut clock = self.world.clock;
        clock.paused |= !self.rule(Rule::AdvanceTime);
        clock
    }

    /// The value of a boolean game rule.
    pub(super) fn rule(&self, rule: Rule) -> bool {
        self.world.rules.flag(rule)
    }

    /// The value of an integer game rule.
    pub(super) fn rule_int(&self, rule: Rule) -> i32 {
        self.world.rules.int(rule)
    }

    // ---- operators ----

    pub(super) fn is_op_uuid(&self, uuid: Uuid) -> bool {
        self.ops.iter().any(|o| o.uuid == uuid)
    }

    pub(super) fn change_op(&mut self, uuid: Uuid, name: &str, op: bool) {
        let listed = self.is_op_uuid(uuid);
        if op && !listed {
            self.ops.push(OpEntry {
                uuid,
                name: name.to_string(),
            });
        } else if !op && listed {
            self.ops.retain(|o| o.uuid != uuid);
        } else {
            return;
        }
        if self.ops_persist {
            let ops = self.ops.clone();
            self.overworld_cache().io.save_ops(ops);
        }
        if let Some(i) = self.player_index(uuid) {
            self.players[i].op = op;
            self.players[i].permitted_extension_commands.clear();
            self.players[i].send(ViewUpdate::Op(op));
            let level = self.permission_level(i);
            self.players[i].send(ViewUpdate::PermissionLevel(level));
            self.send_command_tree(i);
        }
    }

    // ---- time ----

    /// `TimeSkipEvent`: announces that the time of day of the overworld jumps by `amount` ticks (reason 0
    /// COMMAND, 1 CUSTOM, 2 NIGHT_SKIP). Returns the amount the extension left, or None when it cancelled.
    pub(super) fn time_skip(&mut self, reason: f64, amount: i64) -> Option<i64> {
        if !self.listening() {
            return Some(amount);
        }
        let mut nums = vec![reason, amount as f64];
        if self.occur("time_skip", Vec::new(), &mut nums) {
            return None;
        }
        Some(nums.get(1).map_or(amount, |v| *v as i64))
    }

    pub(super) fn advance_time(&mut self) {
        self.world.age = self.world.age.saturating_add(1);
        self.advance_level_clock();
    }

    /// The time of day of the active level (`ServerLevel.tickTime` without the game time, which
    /// is the server's).
    pub(super) fn advance_level_clock(&mut self) {
        if !self.world.clock.paused && self.rule(composter_world::gamerules::Rule::AdvanceTime) {
            self.world.clock.partial_tick += self.world.clock.rate;
            let ticks = self.world.clock.partial_tick.floor();
            self.world.clock.partial_tick -= ticks;
            self.world.time_of_day = self.world.time_of_day.saturating_add(ticks as u64);
        }
        if self.world.age.is_multiple_of(TIME_INTERVAL) {
            self.send_time();
        } else if !self.network_clock().paused && self.world.clock.rate != 1.0 {
            // Bedrock cannot extrapolate a custom clock rate. Java receives the rate itself.
            let clock = self.network_clock();
            let here: Vec<bool> = self
                .players
                .iter()
                .map(|p| self.in_active_level(p.dim))
                .collect();
            for (player, here) in self.players.iter_mut().zip(here) {
                if here && player.profile.edition == crate::session::Edition::Bedrock {
                    player.send(ViewUpdate::Time {
                        world_age: self.world.age,
                        time_of_day: self.world.time_of_day,
                        clock,
                    });
                }
            }
        }
    }

    pub(super) fn send_time(&mut self) {
        let update = ViewUpdate::Time {
            world_age: self.world.age,
            time_of_day: self.world.time_of_day,
            clock: self.network_clock(),
        };
        // The players of the active level (all of them unless worlds were created).
        self.send_level_time(update);
    }

    // ---- blocks ----

    /// The block at `pos` if its chunk is in the cache and `pos` is inside the world's height.
    /// Never loads a chunk.
    pub(super) fn block_at(&self, pos: BlockPos) -> Option<BlockState> {
        self.physics_block_at(pos)
    }

    /// Sends the true state of `pos` to one player, if it is known.
    pub(super) fn resync_block(&mut self, i: usize, pos: BlockPos) {
        if let Some(state) = self.block_at(pos) {
            self.players[i].send(ViewUpdate::BlockChange { pos, state });
        }
    }

    /// One `LightUpdate` per changed chunk and viewer, after the tick's `BlockChange`s.
    pub(super) fn flush_light_updates(&mut self) {
        if self.chunks.light_dirty.is_empty() {
            return;
        }
        let mut dirty: Vec<ChunkPos> = self.chunks.light_dirty.drain().collect();
        dirty.sort_unstable_by_key(|p| (p.x, p.z));
        for pos in dirty {
            let Some(snapshot) = self.chunks.get(pos).cloned() else {
                continue;
            };
            for p in &mut self.players {
                if p.sent_chunks.contains(&pos) {
                    p.send(ViewUpdate::LightUpdate(snapshot.clone()));
                }
            }
        }
    }

    /// Synchronous plugin calls consume their own load notices. Deliver the rest before
    /// stashing entities so unload listeners can still inspect the live column.
    pub(super) fn announce_chunk_changes(&mut self) {
        if !self.listening() {
            self.chunks.pending_loads.clear();
            return;
        }
        let dim = self.dim.index() as f64;
        let mut positions: Vec<_> = self.chunks.pending_loads.keys().copied().collect();
        positions.sort_unstable_by_key(|p| (p.x, p.z));
        for pos in positions {
            if let Some(fresh) = self.chunks.pending_loads.remove(&pos) {
                let mut nums = vec![dim, f64::from(pos.x), f64::from(pos.z), f64::from(fresh)];
                self.occur("chunk_load", Vec::new(), &mut nums);
            }
        }
        let mut candidates = self.chunks.unviewed_loaded();
        candidates.sort_unstable_by_key(|p| (p.x, p.z));
        for pos in candidates {
            if self.chunks.pending_loads.contains_key(&pos)
                || self.chunks.unload_save.contains_key(&pos)
                || !self.chunks.can_unload(pos)
            {
                continue;
            }
            let mut nums = vec![dim, f64::from(pos.x), f64::from(pos.z), 1.0];
            self.occur("chunk_unload", Vec::new(), &mut nums);
            if self.chunks.can_unload(pos) && !self.chunks.pending_loads.contains_key(&pos) {
                self.chunks
                    .unload_save
                    .insert(pos, nums.get(3) != Some(&0.0));
            }
        }
    }

    /// Evicts chunks nobody views and removes the dropped items that lay in them. The block
    /// containers of an evicted chunk lose their ids and their windows close.
    pub(super) fn sweep_chunks(&mut self) {
        let evicted = self.chunks.sweep(self.listening());
        self.after_eviction(evicted);
    }

    pub(super) fn after_eviction(&mut self, evicted: Vec<ChunkPos>) {
        if !evicted.is_empty() {
            self.remove_items_in(&evicted);
            self.remove_orbs_in(&evicted);
            self.forget_containers_in(&evicted);
        }
    }
}
