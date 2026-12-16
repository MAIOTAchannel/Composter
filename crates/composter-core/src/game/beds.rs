//! Sleeping in beds (`AbstractBedBlock.useWithoutItem`, `ServerPlayer.startSleepInBed`,
//! `SleepStatus`, `ServerLevel.tick`).
//!
//! Using a bed in the overworld: the player must be within 3 blocks horizontally and 2
//! vertically of one half, the two blocks above the bed must be free, the bed sets the respawn
//! point (a straw bed does not), and the player may only lie down when it is dark outside (night
//! or thunderstorm) and no monster is within 8 blocks horizontally and 5 vertically (creative
//! players ignore monsters). A sleeping player is moved onto the bed, both halves become
//! `occupied`, observers get the sleeping pose, and the insomnia counter (`time_since_rest`)
//! restarts. Once enough players (`players_sleeping_percentage`) have been in bed for 100 ticks
//! the night ends: the time moves to the next morning, everybody wakes up and rain and thunder
//! stop. Beds do not work in the Nether and the End: they blow up (see `place`).

use composter_data::blocks;
use composter_world::persist::RespawnData;
use composter_world::{BlockPos, BlockState};

use super::blocks::ContainerFate;
use super::respawn::{PosExt, Step, step_of, wrap_degrees};
use super::{Game, GameMode};
use crate::extension::{BedEnterResult, Event, SpawnChangeCause};
use crate::session::{Position, Rotation, ViewUpdate};

/// Ticks in bed after which a player counts for skipping the night.
pub(super) const DEEP_SLEEP_TICKS: u32 = 100;
/// Length of a day; the night ends at the next multiple (the `wake_up_from_sleep` marker is 0).
const DAY_LENGTH: u64 = 24_000;

/// A player in bed.
#[derive(Debug, Clone, Copy)]
pub(super) struct Sleeping {
    /// The head half of the bed.
    pub bed: BlockPos,
    /// Ticks in bed (capped at [`DEEP_SLEEP_TICKS`]).
    pub timer: u32,
}

fn prop(state: BlockState, key: &str) -> Option<&'static str> {
    blocks::properties(state).find(|p| p.0 == key).map(|p| p.1)
}

fn with_occupied(state: BlockState, occupied: bool) -> Option<BlockState> {
    let name = blocks::name(state)?;
    let props: Vec<(&str, &str)> = blocks::properties(state)
        .map(|(k, v)| {
            if k == "occupied" {
                (k, if occupied { "true" } else { "false" })
            } else {
                (k, v)
            }
        })
        .collect();
    blocks::state_from_properties(name, &props)
}

pub(super) fn is_bed(state: BlockState) -> bool {
    blocks::name(state).is_some_and(|n| n.ends_with("_bed"))
}

fn at(pos: BlockPos, (dx, dz): Step) -> BlockPos {
    BlockPos::new(pos.x + dx, pos.y, pos.z + dz)
}

impl Game {
    /// `BedBlock.isDarkOutside`: `Level.isDarkOutside`.
    pub(super) fn is_dark_outside(&self) -> bool {
        self.dim.has_weather() && self.sky_darkness() >= 4
    }

    /// Whether the night can be skipped at all (`ServerLevel.canSleepThroughNights`).
    fn can_skip_night(&self) -> bool {
        self.rule_int(composter_world::gamerules::Rule::PlayersSleepingPercentage) <= 100
    }

    fn overlay(&mut self, i: usize, text: &str) {
        self.players[i].send(ViewUpdate::ActionBar(text.to_string()));
    }

    /// `AbstractBedBlock.useWithoutItem` in a dimension where beds work. `pos` is the clicked
    /// half.
    pub(super) fn use_bed(&mut self, i: usize, pos: BlockPos, state: BlockState) {
        let (Some(part), Some(facing)) = (prop(state, "part"), prop(state, "facing").and_then(step_of))
        else {
            return;
        };
        let other = if part == "foot" {
            at(pos, facing)
        } else {
            at(pos, (-facing.0, -facing.1))
        };
        let Some(other_state) = self.block_at(other) else {
            return;
        };
        if blocks::name(other_state) != blocks::name(state) || prop(other_state, "part") == Some(part)
        {
            return; // Half a bed: the click is consumed.
        }
        let head = if part == "foot" { other } else { pos };
        let Some(head_state) = self.block_at(head) else {
            return;
        };
        if prop(head_state, "occupied") == Some("true") {
            self.overlay(i, "This bed is occupied");
            return;
        }
        self.start_sleeping(i, head, head_state, facing, false);
    }

    /// Player.sleep(location, force): the player lies down in the bed at pos; orce skips the checks
    /// (distance, obstruction, daylight, monsters). False when there is no free bed or the player cannot sleep.
    pub(super) fn sleep_at(&mut self, i: usize, pos: BlockPos, force: bool) -> bool {
        let Some(state) = self.block_at(pos).filter(|s| is_bed(*s)) else {
            return false;
        };
        let (Some(part), Some(facing)) = (prop(state, "part"), prop(state, "facing").and_then(step_of)) else {
            return false;
        };
        let head = if part == "head" { pos } else { at(pos, facing) };
        let Some(head_state) = self.block_at(head).filter(|s| is_bed(*s)) else {
            return false;
        };
        if self.players[i].sleeping.is_some() || prop(head_state, "occupied") == Some("true") {
            return false;
        }
        self.start_sleeping(i, head, head_state, facing, force);
        self.players[i].sleeping.is_some()
    }

    /// Player.wakeup(setSpawnLocation).
    pub(super) fn wake_up(&mut self, i: usize, set_spawn: bool) -> bool {
        let Some(sleeping) = self.players[i].sleeping else {
            return false;
        };
        if set_spawn {
            let p = &self.players[i];
            let point = RespawnData { dimension: p.dim, pos: sleeping.bed, yaw: p.rotation.yaw, pitch: p.rotation.pitch, forced: false };
            self.change_respawn_point(i, Some(point), SpawnChangeCause::Plugin);
        }
        self.stop_sleeping(i, true);
        true
    }

    fn bed_in_range(&self, i: usize, head: BlockPos, facing: Step) -> bool {
        let p = &self.players[i].position;
        let near = |bed: BlockPos| {
            (p.x - (f64::from(bed.x) + 0.5)).abs() <= 3.0
                && (p.y - f64::from(bed.y)).abs() <= 2.0
                && (p.z - (f64::from(bed.z) + 0.5)).abs() <= 3.0
        };
        near(head) || near(at(head, (-facing.0, -facing.1)))
    }

    fn suffocating(&self, pos: BlockPos) -> bool {
        self.block_at(pos).is_some_and(blocks::is_solid_full_cube)
    }

    /// `ServerPlayer.startSleepInBed`.
    fn start_sleeping(&mut self, i: usize, head: BlockPos, head_state: BlockState, facing: Step, force: bool) {
        let p = &self.players[i];
        if p.sleeping.is_some() || p.dead {
            return;
        }
        let straw = blocks::name(head_state) == Some("minecraft:straw_bed");
        let above = head.offset_y(1);
        let (mut result, mut message) = (BedEnterResult::Ok, "");
        if force {
            // Player.sleep(.., true): no check applies.
        } else if !self.bed_in_range(i, head, facing) {
            result = BedEnterResult::TooFarAway;
            message = "You may not rest now; the bed is too far away";
        } else if self.suffocating(above) || self.suffocating(at(above, (-facing.0, -facing.1))) {
            result = BedEnterResult::OtherProblem;
            message = "This bed is obstructed";
        } else {
            if !straw {
                let p = &self.players[i];
                let point = RespawnData {
                    dimension: p.dim,
                    pos: head,
                    yaw: p.rotation.yaw,
                    pitch: p.rotation.pitch,
                    forced: false,
                };
                self.change_respawn_point(i, Some(point), SpawnChangeCause::Bed);
            }
            if !self.is_dark_outside() {
                result = BedEnterResult::NotPossibleNow;
                message = "You can sleep only at night or during thunderstorms";
            } else if self.players[i].game_mode != GameMode::Creative && self.monsters_near_bed(head) {
                result = BedEnterResult::NotSafe;
                message = "You may not rest now; there are monsters nearby";
            }
        }
        let uuid = self.players[i].profile.uuid;
        let mut event = Event::PlayerBedEnter {
            player: uuid,
            bed: head,
            result,
            allow: None,
            cancelled: false,
        };
        self.fire(&mut event);
        let Event::PlayerBedEnter { allow, cancelled, .. } = event else {
            return;
        };
        if cancelled {
            return;
        }
        let proceed = allow.unwrap_or(result == BedEnterResult::Ok);
        if !proceed {
            if result != BedEnterResult::Ok
                && let Some(i) = self.player_index(uuid)
            {
                self.overlay(i, message);
            }
            return;
        }
        let Some(i) = self.player_index(uuid) else {
            return;
        };
        if self.players[i].sleeping.is_some() || self.players[i].dead {
            return;
        }
        // The bed may have changed while the extension ran.
        let Some(head_state) = self.block_at(head).filter(|s| is_bed(*s)) else {
            return;
        };

        // `LivingEntity.startSleeping`.
        let height = self.sleep_height(head, head_state, facing);
        let position = Position {
            x: f64::from(head.x) + 0.5,
            y: f64::from(head.y) + height + 0.125,
            z: f64::from(head.z) + 0.5,
        };
        self.set_bed_occupied(head, facing, true);
        {
            let p = &mut self.players[i];
            p.sleeping = Some(Sleeping {
                bed: head,
                timer: 0,
            });
            p.sneaking = false;
            p.using = None;
            p.eating = None;
        }
        self.reset_time_since_rest(uuid);
        self.fire_trigger(i, "slept_in_bed", &super::triggers::Ctx::default());
        let rotation = self.players[i].rotation;
        self.teleport_player(i, position, rotation);
        let entity_id = self.players[i].entity_id;
        self.fan_out_sleeping(i, entity_id, Some(head));
        if !self.can_skip_night() {
            self.overlay(i, "No amount of resting can pass this night");
        }
        self.update_sleeping_list();
    }

    /// The height of the bed's top where the player lies (`getSleepHeight`): the foot's
    /// collision shape.
    fn sleep_height(&self, head: BlockPos, head_state: BlockState, facing: Step) -> f64 {
        let foot = self
            .block_at(at(head, (-facing.0, -facing.1)))
            .unwrap_or(head_state);
        blocks::collision_boxes(foot)
            .iter()
            .map(|b| b.max_y)
            .reduce(f64::max)
            .unwrap_or(0.5625)
    }

    /// Monsters that stop a player from resting: within 8 blocks horizontally and 5 vertically
    /// of the bed's bottom centre.
    fn monsters_near_bed(&self, bed: BlockPos) -> bool {
        let (cx, cy, cz) = (
            f64::from(bed.x) + 0.5,
            f64::from(bed.y),
            f64::from(bed.z) + 0.5,
        );
        self.mobs.values().any(|m| {
            m.alive()
                && m.is_monster()
                && (m.position.x - cx).abs() <= 8.0
                && (m.position.y - cy).abs() <= 5.0
                && (m.position.z - cz).abs() <= 8.0
        })
    }

    /// Both halves of the bed get the `occupied` state.
    fn set_bed_occupied(&mut self, head: BlockPos, facing: Step, occupied: bool) {
        let foot = at(head, (-facing.0, -facing.1));
        let mut changes = Vec::new();
        for pos in [head, foot] {
            if let Some(state) = self.block_at(pos).filter(|s| is_bed(*s))
                && let Some(next) = with_occupied(state, occupied)
                && next != state
            {
                changes.push((pos, next));
            }
        }
        if !changes.is_empty() {
            self.apply_block_changes(&changes, ContainerFate::Discard);
        }
    }

    fn fan_out_sleeping(&mut self, i: usize, entity_id: i32, bed: Option<BlockPos>) {
        self.players[i].send(ViewUpdate::EntitySleeping { entity_id, bed });
        for (n, observer) in self.players.iter_mut().enumerate() {
            if n != i && observer.visible.contains(&entity_id) {
                observer.send(ViewUpdate::EntitySleeping { entity_id, bed });
            }
        }
    }

    /// `ServerPlayer.stopSleepInBed`: the player gets up beside the bed. `forceful` is a wake-up
    /// by the player (or an interruption) as opposed to the morning; `update_list` refreshes the
    /// sleeping count.
    pub(super) fn stop_sleeping(&mut self, i: usize, update_list: bool) {
        let Some(sleeping) = self.players[i].sleeping.take() else {
            return;
        };
        self.cats_wake_gift(i, sleeping.timer);
        let head = sleeping.bed;
        let uuid = self.players[i].profile.uuid;
        let entity_id = self.players[i].entity_id;
        let state = self.block_at(head).filter(|s| is_bed(*s));
        let mut stand = Position {
            x: f64::from(head.x) + 0.5,
            y: f64::from(head.y) + 1.1,
            z: f64::from(head.z) + 0.5,
        };
        let mut rotation = self.players[i].rotation;
        if let Some(state) = state {
            let facing = prop(state, "facing").and_then(step_of).unwrap_or((0, 1));
            self.set_bed_occupied(head, facing, false);
            if blocks::name(state) == Some("minecraft:straw_bed") {
                // `StrawBedBlock.destroyOnLeave`: the bed breaks when its sleeper leaves.
                self.apply_block_changes(&[(head, BlockState::AIR)], ContainerFate::Discard);
            }
            if let Some(found) = self.bed_stand_up(head, facing, rotation.yaw) {
                stand = found;
            }
            let (dx, dz) = (
                f64::from(head.x) + 0.5 - stand.x,
                f64::from(head.z) + 0.5 - stand.z,
            );
            rotation = Rotation {
                yaw: wrap_degrees((dz.atan2(dx).to_degrees() - 90.0) as f32),
                pitch: 0.0,
            };
        }
        self.teleport_player(i, stand, rotation);
        self.players[i].move_origin = stand;
        self.fan_out_sleeping(i, entity_id, None);
        let mut event = Event::PlayerBedLeave {
            player: uuid,
            bed: head,
        };
        self.fire(&mut event);
        if update_list {
            self.update_sleeping_list();
        }
    }

    /// Per tick and player (`Player.tick`): the sleep timer, and getting up when it turned day
    /// or the bed is gone.
    pub(super) fn tick_sleeping(&mut self, i: usize) {
        let Some(sleeping) = self.players[i].sleeping else {
            return;
        };
        let timer = (sleeping.timer + 1).min(DEEP_SLEEP_TICKS);
        self.players[i].sleeping = Some(Sleeping {
            timer,
            ..sleeping
        });
        let bed_gone = self.block_at(sleeping.bed).is_none_or(|s| !is_bed(s));
        if bed_gone || !self.is_dark_outside() {
            self.stop_sleeping(i, true);
        }
    }

    /// `ServerLevel.updateSleepingPlayerList`: counts the sleepers and tells the overworld when
    /// the count changed.
    pub(super) fn update_sleeping_list(&mut self) {
        let (mut active, mut sleeping) = (0u32, 0u32);
        for p in &self.players {
            if p.dim == composter_world::Dimension::Overworld && p.game_mode != GameMode::Spectator {
                active += 1;
                if p.sleeping.is_some() {
                    sleeping += 1;
                }
            }
        }
        let (old_active, old_sleeping) = self.sleep_counts;
        self.sleep_counts = (active, sleeping);
        let changed = (old_sleeping > 0 || sleeping > 0)
            && (old_active != active || old_sleeping != sleeping);
        if !changed || !self.can_skip_night() {
            return;
        }
        let needed = self.sleepers_needed(active);
        let text = if sleeping >= needed {
            "Sleeping through this night".to_string()
        } else {
            format!("{sleeping}/{needed} players sleeping")
        };
        for p in &mut self.players {
            if p.dim == composter_world::Dimension::Overworld {
                p.send(ViewUpdate::ActionBar(text.clone()));
            }
        }
    }

    /// `SleepStatus.sleepersNeeded`.
    fn sleepers_needed(&self, active: u32) -> u32 {
        let percentage = self.rule_int(composter_world::gamerules::Rule::PlayersSleepingPercentage);
        // `Mth.ceil((float)active * percentage / 100.0F)` in single precision.
        (((active as f32 * percentage as f32) / 100.0).ceil() as u32).max(1)
    }

    /// The overworld part of `ServerLevel.tick`: when enough players have slept long enough the
    /// night ends, everybody wakes up and the weather clears.
    pub(super) fn tick_sleep_skip(&mut self) {
        let overworld = |p: &super::Player| {
            p.dim == composter_world::Dimension::Overworld && p.game_mode != GameMode::Spectator
        };
        let active = self.players.iter().filter(|p| overworld(p)).count() as u32;
        let sleepers = self
            .players
            .iter()
            .filter(|p| overworld(p) && p.sleeping.is_some())
            .count() as u32;
        if sleepers == 0 {
            return;
        }
        let deep = self
            .players
            .iter()
            .filter(|p| p.sleeping.is_some_and(|s| s.timer >= DEEP_SLEEP_TICKS))
            .count() as u32;
        let needed = self.sleepers_needed(active);
        if sleepers < needed || deep < needed {
            return;
        }
        // `moveToTimeMarker(wake_up_from_sleep)`: the next morning.
        // CraftBukkit announces the skip as a TimeSkipEvent (NIGHT_SKIP); a cancelled one keeps the time, the sleepers wake up anyway.
        let now = self.world.time_of_day;
        let morning = (now / DAY_LENGTH + 1) * DAY_LENGTH;
        if let Some(skip) = self.time_skip(2.0, morning as i64 - now as i64) {
            self.world.time_of_day = u64::try_from(now as i64 + skip).unwrap_or(0);
            self.world.clock.partial_tick = 0.0;
            self.send_time();
        }
        let sleeping: Vec<usize> = (0..self.players.len())
            .filter(|&i| self.players[i].sleeping.is_some())
            .collect();
        for i in sleeping {
            self.stop_sleeping(i, false);
        }
        self.update_sleeping_list();
        if self.world.weather.is_raining() || self.world.weather.state.raining {
            // `ServerLevel.resetWeatherCycle`.
            self.set_weather(self.world.weather.state.clear_weather_time, 0, false, false);
        }
    }
}
