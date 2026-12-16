//! Raids (`Raids`, `Raid`, `Raider`): a bad omen carried into a village becomes a raid omen,
//! whose last tick starts or extends a raid at the village.
//!
//! - **Start**: Bad Omen ticks every tick; on a player in a village (and a raid there with
//!   fewer than 5 omen levels) it turns into Raid Omen for 600 ticks and remembers the spot. The
//!   tick before Raid Omen ends [`Game::create_or_extend_raid`] runs: the raid centre is the mean
//!   of the claimed villager points of interest within 64 blocks (else the spot) and the raid
//!   omen level grows by `amplifier + 1` up to 5.
//! - **Waves**: 3, 5 or 7 groups on easy, normal, hard (`Raid.RaiderType` tables, bonus raiders
//!   by difficulty, an extra wave with raid omen level 2 or more). 300 ticks before each wave
//!   the spawn point is searched on a circle around the centre that shrinks as the countdown
//!   runs out; wave mobs get a leader with an ominous banner stand-in, ravagers carry pillagers
//!   (wave 5), evokers and vindicators (wave 7 and later).
//! - **Boss bar** (`ServerBossEvent`): red, 10 notches, progress is the living raiders' health
//!   over the health the wave started with; shown to players within 96 blocks of the centre.
//! - **End**: victory 40 ticks after the last wave died gives every player who killed a raider
//!   Hero of the Village for 48000 ticks (amplifier `omen level - 1`); a village that
//!   vanished after the first wave is a loss. 48000 ticks of raid time stops it.
//! - **Persistence**: `data/minecraft/raids.dat`; a raider stores `Wave`, `CanJoinRaid` and
//!   `RaidId`.

use std::collections::{BTreeMap, HashMap};

use composter_data::{blocks, entities};
use composter_world::persist::{RaidRecord, RaidsData};
use composter_world::{BlockPos, Difficulty, EffectInstance};
use uuid::Uuid;

use super::species::{Walk, dist2};
use crate::extension::{Event, RaidInfo, RaidKind, RaidStopReason};
use crate::game::Game;
use crate::game::effects::{Target, ids};
use crate::game::trading::Profession;
use crate::session::{BossBarColor, BossBarOverlay, BossBarUpdate, GameMode, Position, ViewUpdate};

const RAID_TIMEOUT_TICKS: i64 = 48_000;
const PRE_RAID_TICKS: i32 = 300;
const POST_RAID_TICK_LIMIT: i32 = 40;
const MAX_CELEBRATION_TICKS: i32 = 600;
const HERO_TICKS: i32 = 48_000;
/// `Raid.VALID_RAID_RADIUS_SQR`: players and raiders closer than this count for the raid.
const VALID_RAID_RADIUS_SQR: f64 = 9216.0;
/// `Raid.RAID_REMOVAL_THRESHOLD_SQR`.
const RAID_REMOVAL_THRESHOLD_SQR: f64 = 12_544.0;
pub(in crate::game) const MAX_OMEN_LEVEL: i32 = 5;
const RAID_NAME: &str = "Raid";

/// `Raid.RaidStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::game) enum RaidStatus {
    Ongoing,
    Victory,
    Loss,
    Stopped,
}

impl RaidStatus {
    fn name(self) -> &'static str {
        match self {
            RaidStatus::Ongoing => "ongoing",
            RaidStatus::Victory => "victory",
            RaidStatus::Loss => "loss",
            RaidStatus::Stopped => "stopped",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "ongoing" => RaidStatus::Ongoing,
            "victory" => RaidStatus::Victory,
            "loss" => RaidStatus::Loss,
            "stopped" => RaidStatus::Stopped,
            _ => return None,
        })
    }
}

/// `Raid.RaiderType` in spawn order with `spawnsPerWaveBeforeBonus` indexed by wave.
const RAIDER_TYPES: [(&str, [i32; 8]); 5] = [
    ("minecraft:vindicator", [0, 0, 2, 0, 1, 4, 2, 5]),
    ("minecraft:evoker", [0, 0, 0, 0, 0, 1, 1, 2]),
    ("minecraft:pillager", [0, 4, 3, 3, 4, 4, 4, 2]),
    ("minecraft:witch", [0, 0, 0, 0, 3, 0, 0, 1]),
    ("minecraft:ravager", [0, 0, 0, 1, 0, 1, 0, 2]),
];

/// `Raid.getNumGroups`.
pub(in crate::game) fn groups_for(difficulty: Difficulty) -> i32 {
    match difficulty {
        Difficulty::Peaceful => 0,
        Difficulty::Easy => 3,
        Difficulty::Normal => 5,
        Difficulty::Hard => 7,
    }
}

/// Whether the species is a `Raider` (illagers and witches).
pub(in crate::game) fn is_raider_kind(name: &str) -> bool {
    matches!(
        name,
        "minecraft:pillager"
            | "minecraft:vindicator"
            | "minecraft:evoker"
            | "minecraft:ravager"
            | "minecraft:witch"
            | "minecraft:illusioner"
    )
}

/// One raid.
pub(in crate::game) struct Raid {
    pub id: i32,
    pub started: bool,
    pub active: bool,
    pub ticks_active: i64,
    pub raid_omen_level: i32,
    pub groups_spawned: i32,
    pub cooldown: i32,
    pub post_raid_ticks: i32,
    pub total_health: f32,
    pub num_groups: i32,
    pub status: RaidStatus,
    pub center: BlockPos,
    pub heroes: Vec<Uuid>,
    stop_reason: Option<RaidStopReason>,
    celebration_ticks: i32,
    wave_spawn_pos: Option<BlockPos>,
    /// Whether the centre is in a village (refreshed every 20 ticks).
    village_ok: bool,
    village_checked: Option<u64>,
    // The boss bar.
    bar: Uuid,
    bar_visible: bool,
    bar_players: Vec<Uuid>,
    shown: Vec<Uuid>,
    name: String,
    sent_name: String,
    progress: f32,
    sent_progress: f32,
}

impl Raid {
    pub(in crate::game) fn new(id: i32, center: BlockPos, difficulty: Difficulty, bar: Uuid) -> Raid {
        Raid {
            id,
            started: false,
            active: true,
            ticks_active: 0,
            raid_omen_level: 0,
            groups_spawned: 0,
            cooldown: PRE_RAID_TICKS,
            post_raid_ticks: 0,
            total_health: 0.0,
            num_groups: groups_for(difficulty),
            status: RaidStatus::Ongoing,
            center,
            heroes: Vec::new(),
            stop_reason: None,
            celebration_ticks: 0,
            wave_spawn_pos: None,
            village_ok: true,
            village_checked: None,
            bar,
            bar_visible: true,
            bar_players: Vec::new(),
            shown: Vec::new(),
            name: RAID_NAME.to_string(),
            sent_name: String::new(),
            progress: 0.0,
            sent_progress: 0.0,
        }
    }

    fn from_record(id: i32, r: &RaidRecord, bar: Uuid) -> Option<Raid> {
        let status = RaidStatus::from_name(&r.status)?;
        let mut raid = Raid::new(id, BlockPos::new(r.center[0], r.center[1], r.center[2]), Difficulty::Normal, bar);
        raid.started = r.started;
        raid.active = r.active;
        raid.ticks_active = r.ticks_active;
        raid.raid_omen_level = r.raid_omen_level;
        raid.groups_spawned = r.groups_spawned;
        raid.cooldown = r.cooldown_ticks;
        raid.post_raid_ticks = r.post_raid_ticks;
        raid.total_health = r.total_health;
        raid.num_groups = r.group_count;
        raid.status = status;
        raid.heroes = r.heroes.clone();
        Some(raid)
    }

    fn record(&self) -> RaidRecord {
        RaidRecord {
            started: self.started,
            active: self.active,
            ticks_active: self.ticks_active,
            raid_omen_level: self.raid_omen_level,
            groups_spawned: self.groups_spawned,
            cooldown_ticks: self.cooldown,
            post_raid_ticks: self.post_raid_ticks,
            total_health: self.total_health,
            group_count: self.num_groups,
            status: self.status.name().to_string(),
            center: [self.center.x, self.center.y, self.center.z],
            heroes: self.heroes.clone(),
        }
    }

    pub fn is_over(&self) -> bool {
        matches!(self.status, RaidStatus::Victory | RaidStatus::Loss)
    }

    pub fn is_stopped(&self) -> bool {
        self.status == RaidStatus::Stopped
    }

    fn is_final_wave(&self) -> bool {
        self.groups_spawned == self.num_groups
    }

    fn has_bonus_wave(&self) -> bool {
        self.raid_omen_level > 1
    }

    fn has_spawned_bonus_wave(&self) -> bool {
        self.groups_spawned > self.num_groups
    }

    fn has_more_waves(&self) -> bool {
        if self.has_bonus_wave() {
            !self.has_spawned_bonus_wave()
        } else {
            !self.is_final_wave()
        }
    }

    fn should_spawn_bonus_group(&self, alive: usize) -> bool {
        self.is_final_wave() && alive == 0 && self.has_bonus_wave()
    }

    fn should_spawn_group(&self, alive: usize) -> bool {
        self.cooldown == 0
            && (self.groups_spawned < self.num_groups || self.should_spawn_bonus_group(alive))
            && alive == 0
    }

    /// `Raid.absorbRaidOmen`: the omen level grows by `amplifier + 1`.
    pub fn absorb_omen(&mut self, amplifier: u8) {
        self.raid_omen_level =
            (self.raid_omen_level + i32::from(amplifier) + 1).clamp(0, MAX_OMEN_LEVEL);
    }

    fn stop(&mut self, reason: RaidStopReason) {
        self.stop_reason.get_or_insert(reason);
        self.active = false;
        self.bar_players.clear();
        self.status = RaidStatus::Stopped;
    }

    fn distance_to_centre_sq(&self, p: Position) -> f64 {
        let dx = p.x - (f64::from(self.center.x) + 0.5);
        let dy = p.y - (f64::from(self.center.y) + 0.5);
        let dz = p.z - (f64::from(self.center.z) + 0.5);
        dx * dx + dy * dy + dz * dz
    }
}

/// `Raids`: all raids of the overworld.
pub(in crate::game) struct Raids {
    pub map: BTreeMap<i32, Raid>,
    next_id: i32,
    tick: i32,
    /// `ServerPlayer.raidOmenPosition`.
    pub omen_pos: HashMap<Uuid, BlockPos>,
    /// Village check of a player in a bad omen (refreshed every 20 ticks).
    village_checks: HashMap<Uuid, (u64, bool)>,
}

impl Default for Raids {
    fn default() -> Self {
        Raids {
            map: BTreeMap::new(),
            next_id: 1,
            tick: 0,
            omen_pos: HashMap::new(),
            village_checks: HashMap::new(),
        }
    }
}

impl Raids {
    pub fn from_data(data: &RaidsData, rng: &mut crate::game::rng::Rng) -> Raids {
        let mut raids = Raids {
            next_id: data.next_id,
            tick: data.tick,
            ..Raids::default()
        };
        for (id, record) in &data.raids {
            if let Some(raid) = Raid::from_record(*id, record, rng.uuid()) {
                raids.map.insert(*id, raid);
            }
        }
        raids
    }

    pub fn to_data(&self) -> RaidsData {
        RaidsData {
            next_id: self.next_id,
            tick: self.tick,
            raids: self.map.iter().map(|(id, r)| (*id, r.record())).collect(),
        }
    }

    /// `Raids.getNearbyRaid`: the closest active raid within `max_dist_sqr` (3D, block corner).
    pub fn nearby(&self, pos: BlockPos, max_dist_sqr: f64) -> Option<i32> {
        let mut best = None;
        let mut best_d = max_dist_sqr;
        for (id, raid) in &self.map {
            let d = f64::from(raid.center.x - pos.x).powi(2)
                + f64::from(raid.center.y - pos.y).powi(2)
                + f64::from(raid.center.z - pos.z).powi(2);
            if raid.active && d < best_d {
                best = Some(*id);
                best_d = d;
            }
        }
        best
    }
}

fn block_of(p: Position) -> BlockPos {
    BlockPos::new(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32)
}

impl Game {
    /// A plugin's change of a raid (`Raid.setBadOmenLevel`, `setTotalWaves`, `stop`).
    pub(in crate::game) fn api_raid_op(&mut self, id: i32, key: &str, value: f64) -> bool {
        let Some(raid) = self.mob_world.raids.map.get_mut(&id) else {
            return false;
        };
        let v = value as i32;
        match key {
            "omen" => raid.raid_omen_level = v.clamp(0, MAX_OMEN_LEVEL),
            "waves" => raid.num_groups = v.max(0),
            "stop" => raid.stop(RaidStopReason::Finished),
            _ => return false,
        }
        true
    }
}
impl Game {
    // ---- villages ----

    /// A village point of interest (bed, bell or job site block) within `horizontal` and
    /// `vertical` blocks of `pos` (`ServerLevel.isVillage` in section units, restated in
    /// blocks).
    pub(in crate::game) fn village_near(&self, pos: BlockPos, horizontal: i32, vertical: i32) -> bool {
        let near = |p: BlockPos| {
            (p.x - pos.x).abs() <= horizontal
                && (p.z - pos.z).abs() <= horizontal
                && (p.y - pos.y).abs() <= vertical
        };
        if self.mobs.values().any(|m| {
            m.npc.as_deref().is_some_and(|n| {
                [n.job_site, n.home, n.meeting]
                    .into_iter()
                    .flatten()
                    .any(near)
            })
        }) {
            return true;
        }
        for x in pos.x - horizontal..=pos.x + horizontal {
            for z in pos.z - horizontal..=pos.z + horizontal {
                if !self.chunks.is_loaded(BlockPos::new(x, pos.y, z).chunk()) {
                    continue;
                }
                for y in pos.y - vertical..=pos.y + vertical {
                    let at = BlockPos::new(x, y, z);
                    if self
                        .chunks
                        .block_at(at)
                        .is_some_and(is_village_poi)
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// `ServerLevel.isVillage(pos)`.
    pub(in crate::game) fn is_village(&self, pos: BlockPos) -> bool {
        self.village_near(pos, 24, 16)
    }

    /// The nearest village point of interest within 32 blocks of `pos`
    /// (`moveRaidCenterToNearbyVillageSection`).
    fn nearest_village_poi(&self, pos: BlockPos) -> Option<BlockPos> {
        let dist = |p: BlockPos| {
            i64::from(p.x - pos.x).pow(2)
                + i64::from(p.y - pos.y).pow(2)
                + i64::from(p.z - pos.z).pow(2)
        };
        let mut found: Vec<BlockPos> = Vec::new();
        for m in self.mobs.values() {
            if let Some(n) = m.npc.as_deref() {
                for p in [n.job_site, n.home, n.meeting].into_iter().flatten() {
                    if (p.x - pos.x).abs() <= 32 && (p.z - pos.z).abs() <= 32 {
                        found.push(p);
                    }
                }
            }
        }
        if !found.is_empty() {
            return found.into_iter().min_by_key(|p| dist(*p));
        }
        for x in pos.x - 32..=pos.x + 32 {
            for z in pos.z - 32..=pos.z + 32 {
                if !self.chunks.is_loaded(BlockPos::new(x, pos.y, z).chunk()) {
                    continue;
                }
                for y in pos.y - 16..=pos.y + 16 {
                    let at = BlockPos::new(x, y, z);
                    if self.chunks.block_at(at).is_some_and(is_village_poi) {
                        found.push(at);
                    }
                }
            }
        }
        found.into_iter().min_by_key(|p| dist(*p))
    }

    /// `Level.getRaidAt`: the closest active raid within 96 blocks.
    pub(in crate::game) fn raid_at(&self, pos: BlockPos) -> Option<i32> {
        self.mob_world.raids.nearby(pos, VALID_RAID_RADIUS_SQR)
    }

    // ---- starting a raid ----

    /// `BadOmenMobEffect.applyEffectTick`: false ends the effect (it became Raid Omen).
    pub(in crate::game) fn bad_omen_tick(&mut self, i: usize, amplifier: u8) -> bool {
        let p = &self.players[i];
        if p.game_mode == GameMode::Spectator
            || self.world.difficulty == Difficulty::Peaceful
            || self.dim != composter_world::Dimension::Overworld
        {
            return true;
        }
        let (uuid, pos) = (p.profile.uuid, block_of(p.position));
        let cached = self.mob_world.raids.village_checks.get(&uuid).copied();
        let village = match cached {
            Some((at, v)) if self.ticks.saturating_sub(at) < 20 => v,
            _ => {
                let v = self.is_village(pos);
                self.mob_world.raids.village_checks.insert(uuid, (self.ticks, v));
                v
            }
        };
        if !village {
            return true;
        }
        let raid = self.raid_at(pos).and_then(|id| self.mob_world.raids.map.get(&id));
        if raid.is_none_or(|r| r.raid_omen_level < MAX_OMEN_LEVEL) {
            self.add_effect(
                Target::Player(i),
                EffectInstance::new(ids::RAID_OMEN, 600, amplifier),
            );
            self.mob_world.raids.omen_pos.insert(uuid, pos);
            return false;
        }
        true
    }

    /// `RaidOmenMobEffect.applyEffectTick` (on the last tick): starts or extends the raid.
    pub(in crate::game) fn raid_omen_tick(&mut self, i: usize, amplifier: u8) -> bool {
        if self.players[i].game_mode == GameMode::Spectator {
            return true;
        }
        let uuid = self.players[i].profile.uuid;
        if let Some(pos) = self.mob_world.raids.omen_pos.remove(&uuid) {
            self.create_or_extend_raid(i, pos, amplifier);
            return false;
        }
        true
    }

    /// `Raids.createOrExtendRaid`.
    pub(in crate::game) fn create_or_extend_raid(
        &mut self,
        i: usize,
        position: BlockPos,
        amplifier: u8,
    ) -> Option<i32> {
        if self.players[i].game_mode == GameMode::Spectator
            || !self.rule(composter_world::gamerules::Rule::Raids)
            || self.dim != composter_world::Dimension::Overworld
        {
            return None;
        }
        // The claimed points of interest of the villagers (`PoiManager.getInRange` occupied).
        let mut sum = [0i64; 3];
        let mut count = 0i64;
        for m in self.mobs.values() {
            if let Some(n) = m.npc.as_deref() {
                for p in [n.job_site, n.home, n.meeting].into_iter().flatten() {
                    let d = f64::from(p.x - position.x).powi(2)
                        + f64::from(p.y - position.y).powi(2)
                        + f64::from(p.z - position.z).powi(2);
                    if d <= 64.0 * 64.0 {
                        sum[0] += i64::from(p.x);
                        sum[1] += i64::from(p.y);
                        sum[2] += i64::from(p.z);
                        count += 1;
                    }
                }
            }
        }
        let centre = if count > 0 {
            let mean = |s: i64| (s as f64 / count as f64).floor() as i32;
            BlockPos::new(mean(sum[0]), mean(sum[1]), mean(sum[2]))
        } else {
            position
        };
        let id = match self.raid_at(centre) {
            Some(id) => id,
            None => {
                let uuid = self.players[i].profile.uuid;
                let preview = RaidInfo {
                    id: self.mob_world.raids.next_id + 1,
                    center: centre,
                    omen_level: 0,
                    status: 0,
                    spawned_groups: 0,
                    total_groups: groups_for(self.world.difficulty),
                    ticks_active: 0,
                    started: false,
                    total_health: 0.0,
                    heroes: Vec::new(),
                    raiders: Vec::new(),
                };
                let mut event = Event::Raid {
                    kind: RaidKind::Trigger,
                    raid: preview,
                    players: vec![uuid],
                    wave: Vec::new(),
                    leader: None,
                    reason: None,
                    cancelled: false,
                };
                self.fire(&mut event);
                if matches!(event, Event::Raid { cancelled: true, .. }) {
                    return None;
                }
                self.mob_world.raids.next_id += 1;
                let id = self.mob_world.raids.next_id;
                let bar = self.rng.uuid();
                let raid = Raid::new(id, centre, self.world.difficulty, bar);
                self.mob_world.raids.map.insert(id, raid);
                id
            }
        };
        let raid = self.mob_world.raids.map.get_mut(&id)?;
        let first_wave_spawned = raid.groups_spawned > 0;
        if !raid.started || raid.raid_omen_level < MAX_OMEN_LEVEL {
            raid.absorb_omen(amplifier);
        }
        // `Raid.absorbRaidOmen`: the player who brought the omen triggered the raid.
        if !first_wave_spawned {
            self.award_custom(i, "raid_trigger", 1);
            self.fire_trigger(i, "voluntary_exile", &super::super::triggers::Ctx::default());
        }
        Some(id)
    }

    // ---- ticking ----

    /// `Raids.tick`: every raid of the overworld.
    pub(in crate::game) fn tick_raids(&mut self) {
        self.mob_world.raids.tick = self.mob_world.raids.tick.wrapping_add(1);
        let ids: Vec<i32> = self.mob_world.raids.map.keys().copied().collect();
        for id in ids {
            let Some(mut raid) = self.mob_world.raids.map.remove(&id) else {
                continue;
            };
            if !self.rule(composter_world::gamerules::Rule::Raids) {
                raid.stop(RaidStopReason::RuleDisabled);
            }
            if !raid.is_stopped() {
                self.raid_tick(&mut raid);
            }
            self.raid_flush_bar(&mut raid);
            if raid.is_stopped() {
                let info = self.raid_info(&raid);
                self.fire(&mut Event::Raid {
                    kind: RaidKind::Stop,
                    raid: info,
                    players: Vec::new(),
                    wave: Vec::new(),
                    leader: None,
                    reason: raid.stop_reason,
                    cancelled: false,
                });
                self.release_raiders(id);
            } else {
                self.mob_world.raids.map.insert(id, raid);
            }
        }
    }

    /// The entity ids of the raiders that belong to raid `id`, sorted.
    fn raiders_of(&self, id: i32) -> Vec<i32> {
        let mut out: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.beh.raid_id == Some(id))
            .map(|(&mid, _)| mid)
            .collect();
        out.sort_unstable();
        out
    }

    fn raid_info(&self, raid: &Raid) -> RaidInfo {
        RaidInfo {
            id: raid.id,
            center: raid.center,
            omen_level: raid.raid_omen_level,
            status: match raid.status {
                RaidStatus::Ongoing => 0,
                RaidStatus::Victory => 1,
                RaidStatus::Loss => 2,
                RaidStatus::Stopped => 3,
            },
            spawned_groups: raid.groups_spawned,
            total_groups: raid.num_groups,
            ticks_active: raid.ticks_active,
            started: raid.started,
            total_health: raid.total_health,
            heroes: raid.heroes.clone(),
            raiders: self.raiders_of(raid.id),
        }
    }

    fn fire_raid_finish(&mut self, raid: &Raid) {
        let info = self.raid_info(raid);
        self.fire(&mut Event::Raid {
            kind: RaidKind::Finish,
            raid: info,
            players: raid.heroes.clone(),
            wave: Vec::new(),
            leader: None,
            reason: None,
            cancelled: false,
        });
    }

    /// The raiders of a raid that no longer exists forget it.
    fn release_raiders(&mut self, id: i32) {
        for m in self.mobs.values_mut() {
            if m.beh.raid_id == Some(id) {
                m.beh.raid_id = None;
            }
        }
    }

    /// Living raiders of a raid and their health (`getTotalRaidersAlive`, `getHealthOfLivingRaiders`).
    fn raid_census(&self, id: i32) -> (usize, f32) {
        let mut alive = 0;
        let mut health = 0.0;
        for m in self.mobs.values() {
            if m.beh.raid_id == Some(id) && m.alive() {
                alive += 1;
                health += m.health;
            }
        }
        (alive, health)
    }

    fn raid_update_progress(&self, raid: &mut Raid) {
        let (_, health) = self.raid_census(raid.id);
        raid.progress = if raid.total_health > 0.0 {
            (health / raid.total_health).clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    fn raid_valid_players(&self, raid: &Raid) -> Vec<Uuid> {
        self.players
            .iter()
            .filter(|p| p.here && p.loaded && !p.dead && !p.closing && raid.active)
            .filter(|p| raid.distance_to_centre_sq(p.position) < VALID_RAID_RADIUS_SQR)
            .map(|p| p.profile.uuid)
            .collect()
    }

    /// `Raid.tick`.
    fn raid_tick(&mut self, raid: &mut Raid) {
        if raid.status == RaidStatus::Ongoing {
            let old_active = raid.active;
            raid.active = self.chunks.is_loaded(raid.center.chunk());
            if self.world.difficulty == Difficulty::Peaceful {
                raid.stop(RaidStopReason::Peace);
                return;
            }
            if old_active != raid.active {
                raid.bar_visible = raid.active;
            }
            if !raid.active {
                return;
            }
            if raid.village_checked.is_none_or(|at| self.ticks.saturating_sub(at) >= 20) {
                raid.village_checked = Some(self.ticks);
                raid.village_ok = self.is_village(raid.center);
                if !raid.village_ok
                    && let Some(poi) = self.nearest_village_poi(raid.center)
                {
                    raid.center = poi;
                    raid.village_ok = true;
                }
            }
            if !raid.village_ok {
                if raid.groups_spawned > 0 {
                    raid.status = RaidStatus::Loss;
                    self.fire_raid_finish(raid);
                } else {
                    raid.stop(RaidStopReason::NotInVillage);
                    return;
                }
            }
            raid.ticks_active += 1;
            if raid.ticks_active >= RAID_TIMEOUT_TICKS {
                raid.stop(RaidStopReason::Timeout);
                return;
            }
            if raid.status != RaidStatus::Ongoing {
                return;
            }
            let (alive, _) = self.raid_census(raid.id);
            if alive == 0 && raid.has_more_waves() {
                if raid.cooldown <= 0 {
                    if raid.cooldown == 0 && raid.groups_spawned > 0 {
                        raid.cooldown = PRE_RAID_TICKS;
                        raid.name = RAID_NAME.to_string();
                        return;
                    }
                } else {
                    let cached = raid.wave_spawn_pos;
                    let mut find = cached.is_none() && raid.cooldown % 5 == 0;
                    if let Some(p) = cached
                        && !self.chunks.is_loaded(p.chunk())
                    {
                        find = true;
                    }
                    if find {
                        raid.wave_spawn_pos = self.raid_spawn_pos(raid, 8);
                    }
                    if raid.cooldown == PRE_RAID_TICKS || raid.cooldown % 20 == 0 {
                        raid.bar_players = self.raid_valid_players(raid);
                    }
                    raid.cooldown -= 1;
                    raid.progress =
                        ((PRE_RAID_TICKS - raid.cooldown) as f32 / PRE_RAID_TICKS as f32).clamp(0.0, 1.0);
                }
            }
            if raid.ticks_active % 20 == 0 {
                raid.bar_players = self.raid_valid_players(raid);
                self.update_raiders(raid);
                raid.name = if alive > 0 && alive <= 2 {
                    format!("{RAID_NAME} - Raiders Remaining: {alive}")
                } else {
                    RAID_NAME.to_string()
                };
            }
            let mut alive_now = alive;
            let mut sound_played = false;
            let mut attempt = 0;
            while raid.should_spawn_group(alive_now) {
                let pos = match raid.wave_spawn_pos {
                    Some(p) => Some(p),
                    None => self.raid_spawn_pos(raid, 20),
                };
                if let Some(pos) = pos {
                    raid.started = true;
                    let before: std::collections::HashSet<i32> = self.raiders_of(raid.id).into_iter().collect();
                    self.spawn_raid_group(raid, pos);
                    let wave: Vec<i32> = self
                        .raiders_of(raid.id)
                        .into_iter()
                        .filter(|id| !before.contains(id))
                        .collect();
                    let leader = wave
                        .iter()
                        .copied()
                        .find(|id| self.mobs.get(id).is_some_and(|m| m.beh.patrol_leader));
                    let info = self.raid_info(raid);
                    self.fire(&mut Event::Raid {
                        kind: RaidKind::SpawnWave,
                        raid: info,
                        players: Vec::new(),
                        wave,
                        leader,
                        reason: None,
                        cancelled: false,
                    });
                    alive_now = self.raid_census(raid.id).0;
                    if !sound_played {
                        self.emit_sound(
                            "minecraft:event.raid.horn",
                            Position {
                                x: f64::from(pos.x) + 0.5,
                                y: f64::from(pos.y),
                                z: f64::from(pos.z) + 0.5,
                            },
                            64.0,
                            1.0,
                        );
                        sound_played = true;
                    }
                } else {
                    attempt += 1;
                }
                if attempt > 5 {
                    raid.stop(RaidStopReason::Unspawnable);
                    break;
                }
            }
            if raid.is_stopped() {
                return;
            }
            if raid.started && !raid.has_more_waves() && alive == 0 {
                if raid.post_raid_ticks < POST_RAID_TICK_LIMIT {
                    raid.post_raid_ticks += 1;
                } else {
                    raid.status = RaidStatus::Victory;
                    self.fire_raid_finish(raid);
                    for uuid in raid.heroes.clone() {
                        if let Some(i) = self.player_index(uuid)
                            && self.players[i].game_mode != GameMode::Spectator
                        {
                            self.add_effect(
                                Target::Player(i),
                                EffectInstance::new(
                                    ids::HERO_OF_THE_VILLAGE,
                                    HERO_TICKS,
                                    (raid.raid_omen_level - 1).max(0) as u8,
                                ),
                            );
                            self.award_custom(i, "raid_win", 1);
                            self.trigger_hero_of_the_village(i);
                        }
                    }
                }
            }
            self.raid_update_progress(raid);
        } else if raid.is_over() {
            raid.celebration_ticks += 1;
            if raid.celebration_ticks >= MAX_CELEBRATION_TICKS {
                raid.stop(RaidStopReason::Finished);
                return;
            }
            if raid.celebration_ticks % 20 == 0 {
                raid.bar_players = self.raid_valid_players(raid);
                raid.bar_visible = true;
                if raid.status == RaidStatus::Victory {
                    raid.progress = 0.0;
                    raid.name = format!("{RAID_NAME} - Victory");
                } else {
                    raid.name = format!("{RAID_NAME} - Defeat");
                }
            }
        }
    }

    /// `Raid.updateRaiders`: far or lingering raiders leave the raid.
    fn update_raiders(&mut self, raid: &mut Raid) {
        let mut leaving = Vec::new();
        for (&mid, m) in self.mobs.iter() {
            if m.beh.raid_id != Some(raid.id) {
                continue;
            }
            if raid.distance_to_centre_sq(m.position) >= RAID_REMOVAL_THRESHOLD_SQR {
                leaving.push(mid);
            }
        }
        let aged: Vec<(i32, Position, bool)> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.beh.raid_id == Some(raid.id) && m.beh.age > 600)
            .map(|(&mid, m)| (mid, m.position, m.no_action_time > 2400))
            .collect();
        for (mid, pos, idle) in aged {
            if idle && !self.is_village(block_of(pos)) {
                self.mobs.get_mut(&mid).unwrap().beh.ticks_outside_raid += 1;
            }
            if self.mobs[&mid].beh.ticks_outside_raid >= 30 && !leaving.contains(&mid) {
                leaving.push(mid);
            }
        }
        for mid in leaving {
            if let Some(m) = self.mobs.get_mut(&mid) {
                raid.total_health -= m.health;
                m.beh.raid_id = None;
            }
        }
    }

    /// `Raid.findRandomSpawnPos`.
    fn raid_spawn_pos(&mut self, raid: &Raid, tries: i32) -> Option<BlockPos> {
        let seconds = raid.cooldown / 20;
        let how_far = 0.22 * seconds as f32 - 0.24;
        let start = self.rng.next_f32() * std::f32::consts::TAU;
        for i in 0..tries {
            let angle = start + std::f32::consts::PI * i as f32 / 8.0;
            let x = raid.center.x
                + (angle.cos() * 32.0 * how_far).floor() as i32
                + self.rng.below(3) as i32 * how_far.floor() as i32;
            let z = raid.center.z
                + (angle.sin() * 32.0 * how_far).floor() as i32
                + self.rng.below(3) as i32 * how_far.floor() as i32;
            let Some(y) = self.surface_y(x, z) else {
                continue;
            };
            if (y - raid.center.y).abs() > 96 {
                continue;
            }
            let pos = BlockPos::new(x, y, z);
            if !self.chunks.is_loaded(pos.chunk()) {
                continue;
            }
            let ground = self
                .state_at(BlockPos::new(x, y - 1, z))
                .is_some_and(|s| blocks::is_solid(s) && blocks::fluid(s).is_none());
            let free = self
                .state_at(pos)
                .is_some_and(|s| !blocks::is_solid(s) && blocks::fluid(s).is_none());
            if !(ground && free) {
                continue;
            }
            if self.is_village(pos) && seconds > 7 {
                continue;
            }
            return Some(pos);
        }
        None
    }

    /// `Raid.spawnGroup`.
    fn spawn_raid_group(&mut self, raid: &mut Raid, pos: BlockPos) {
        let group = raid.groups_spawned + 1;
        raid.total_health = 0.0;
        let bonus_group = raid.should_spawn_bonus_group(0);
        let mut leader_set = false;
        for (name, table) in RAIDER_TYPES {
            let base = if bonus_group {
                table[raid.num_groups as usize]
            } else {
                table[(group as usize).min(7)]
            };
            let count = base + self.raid_bonus_spawns(name, group, bonus_group);
            let mut ravagers = 0;
            for _ in 0..count {
                let Some(id) = self.spawn_raider(raid, name, group, pos) else {
                    break;
                };
                if !leader_set && name != "minecraft:ravager" && name != "minecraft:witch" {
                    let m = self.mobs.get_mut(&id).unwrap();
                    m.beh.patrol_leader = true;
                    m.beh.patrolling = true;
                    m.set_equipment("head", "minecraft:white_banner");
                    leader_set = true;
                }
                if name == "minecraft:ravager" {
                    let rider = if group == groups_for(Difficulty::Normal) {
                        Some("minecraft:pillager")
                    } else if group >= groups_for(Difficulty::Hard) {
                        Some(if ravagers == 0 {
                            "minecraft:evoker"
                        } else {
                            "minecraft:vindicator"
                        })
                    } else {
                        None
                    };
                    ravagers += 1;
                    if let Some(rider) = rider
                        && let Some(r) = self.spawn_raider(raid, rider, group, pos)
                    {
                        self.mount_entity(r, id);
                    }
                }
            }
        }
        raid.wave_spawn_pos = None;
        raid.groups_spawned += 1;
        self.raid_update_progress(raid);
    }

    /// `Raid.getPotentialBonusSpawns`.
    fn raid_bonus_spawns(&mut self, name: &str, wave: i32, bonus_group: bool) -> i32 {
        let easy = self.world.difficulty == Difficulty::Easy;
        let normal = self.world.difficulty == Difficulty::Normal;
        let bonus = match name {
            "minecraft:vindicator" | "minecraft:pillager" => {
                if easy {
                    self.rng.below(2) as i32
                } else if normal {
                    1
                } else {
                    2
                }
            }
            "minecraft:witch" => {
                if easy || wave <= 2 || wave == 4 {
                    return 0;
                }
                1
            }
            "minecraft:ravager" => i32::from(!easy && bonus_group),
            _ => return 0,
        };
        if bonus > 0 {
            self.rng.below(bonus as u32 + 1) as i32
        } else {
            0
        }
    }

    /// Creates a raider at `pos` and enrols it (`Raid.joinRaid` with a position).
    fn spawn_raider(&mut self, raid: &mut Raid, name: &str, wave: i32, pos: BlockPos) -> Option<i32> {
        let kind = entities::id(name)?;
        let at = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + 1.0,
            z: f64::from(pos.z) + 0.5,
        };
        let id = self.spawn_mob(kind, at)?;
        let m = self.mobs.get_mut(&id)?;
        m.beh.raid_id = Some(raid.id);
        m.beh.wave = wave;
        m.beh.can_join_raid = true;
        m.beh.ticks_outside_raid = 0;
        m.on_ground = true;
        raid.total_health += m.health;
        Some(id)
    }

    // ---- the boss bar ----

    /// Sends the changes of the bar to the players (`ServerBossEvent`).
    fn raid_flush_bar(&mut self, raid: &mut Raid) {
        let desired: Vec<Uuid> = if raid.bar_visible && !raid.is_stopped() {
            raid.bar_players.clone()
        } else {
            Vec::new()
        };
        let entity_id = -raid.id;
        let id = raid.bar;
        let left: Vec<Uuid> = raid.shown.iter().copied().filter(|u| !desired.contains(u)).collect();
        for u in left {
            if let Some(i) = self.player_index(u) {
                self.players[i].send(ViewUpdate::BossBar {
                    id,
                    entity_id,
                    update: BossBarUpdate::Remove,
                });
            }
            raid.shown.retain(|s| *s != u);
        }
        for u in raid.shown.clone() {
            let Some(i) = self.player_index(u) else {
                raid.shown.retain(|s| *s != u);
                continue;
            };
            if raid.name != raid.sent_name {
                self.players[i].send(ViewUpdate::BossBar {
                    id,
                    entity_id,
                    update: BossBarUpdate::Name(raid.name.clone()),
                });
            }
            if (raid.progress - raid.sent_progress).abs() > f32::EPSILON {
                self.players[i].send(ViewUpdate::BossBar {
                    id,
                    entity_id,
                    update: BossBarUpdate::Progress(raid.progress),
                });
            }
        }
        for u in desired {
            if raid.shown.contains(&u) {
                continue;
            }
            if let Some(i) = self.player_index(u) {
                self.players[i].send(ViewUpdate::BossBar {
                    id,
                    entity_id,
                    update: BossBarUpdate::Add {
                        name: raid.name.clone(),
                        progress: raid.progress,
                        color: BossBarColor::Red,
                        overlay: BossBarOverlay::Notched10,
                        darken_screen: false,
                        play_music: false,
                        create_fog: false,
                    },
                });
                raid.shown.push(u);
            }
        }
        raid.sent_name.clone_from(&raid.name);
        raid.sent_progress = raid.progress;
    }

    // ---- raiders ----

    /// A raider died (`Raider.die`): it leaves its raid; a player's kill makes the player a hero
    /// of the village. A captain leaves its ominous banner.
    pub(in crate::game) fn raider_died(&mut self, id: i32, by_player: bool) {
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        if !is_raider_kind(m.name) {
            return;
        }
        let (raid_id, position, captain) = (
            m.beh.raid_id,
            m.position,
            m.beh.patrol_leader && m.equipment("head") == Some("minecraft:white_banner"),
        );
        let killer = by_player.then(|| self.killer_of_raider(position)).flatten();
        if let Some(rid) = raid_id {
            if let (Some(uuid), Some(raid)) = (killer, self.mob_world.raids.map.get_mut(&rid))
                && !raid.heroes.contains(&uuid)
            {
                raid.heroes.push(uuid);
            }
            self.mobs.get_mut(&id).unwrap().beh.raid_id = None;
        }
        // The captain's banner always drops (`PatrollingMonster`: head drop chance 2.0); the
        // ominous bottle comes from the `entities/pillager` table (`is_captain`).
        if captain
            && self.rule(composter_world::gamerules::Rule::MobDrops)
            && let Some(banner) = crate::game::triggers::ominous_banner()
        {
            self.spawn_item_raw(position, banner, crate::session::Velocity::default(), 10);
        }
    }

    /// The player behind a raider's death: the attacker of the blow, else the nearest player.
    fn killer_of_raider(&self, at: Position) -> Option<Uuid> {
        if let Some(uuid) = self.mob_attacker {
            return Some(uuid);
        }
        self.prey()
            .into_iter()
            .map(|p| (dist2(at, p.position), self.players[p.index].profile.uuid))
            .filter(|(d, _)| *d < 64.0 * 64.0)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, u)| u)
    }

    /// Per-tick raid bookkeeping of a raider (`Raider.aiStep`) and its raid movement
    /// (`PathfindToRaidGoal`, celebration). True when the raider acted and its usual goals
    /// are skipped this tick.
    pub(in crate::game) fn tick_raider(&mut self, id: i32) -> bool {
        let (position, raid_id, can_join, idle) = {
            let m = &self.mobs[&id];
            (m.position, m.beh.raid_id, m.beh.can_join_raid, m.no_action_time)
        };
        let mut raid_id = raid_id;
        if let Some(rid) = raid_id
            && !self.mob_world.raids.map.contains_key(&rid)
        {
            self.mobs.get_mut(&id).unwrap().beh.raid_id = None;
            raid_id = None;
        }
        if can_join && raid_id.is_none() && self.ticks.is_multiple_of(20) && idle <= 2400
            && let Some(rid) = self.raid_at(block_of(position))
        {
            let raid = self.mob_world.raids.map.get_mut(&rid).unwrap();
            let wave = raid.groups_spawned;
            let health = self.mobs[&id].health;
            raid.total_health += health;
            let m = self.mobs.get_mut(&id).unwrap();
            m.beh.raid_id = Some(rid);
            m.beh.wave = wave;
            m.beh.ticks_outside_raid = 0;
            raid_id = Some(rid);
        }
        let Some(rid) = raid_id else {
            return false;
        };
        let range = if matches!(self.mobs[&id].name, "minecraft:pillager" | "minecraft:ravager") {
            32.0
        } else {
            16.0
        };
        // A raider that fights a player keeps its raid awake (`noActionTime = 0`).
        if self.nearest_player(position, range, |_, _| true).is_some() {
            self.mobs.get_mut(&id).unwrap().no_action_time = 0;
            return false;
        }
        let Some(raid) = self.mob_world.raids.map.get(&rid) else {
            return false;
        };
        let (status, centre) = (raid.status, raid.center);
        if status == RaidStatus::Loss {
            // `RaiderCelebration`: the raiders cheer where they stand.
            self.walk(
                id,
                Walk {
                    heading: None,
                    speed: 0.0,
                    swim_to: None,
                    climber: false,
                    hop: false,
                },
            );
            return true;
        }
        let goal = Position {
            x: f64::from(centre.x) + 0.5,
            y: f64::from(centre.y),
            z: f64::from(centre.z) + 0.5,
        };
        let d2 = dist2(position, goal);
        let heading = if d2 > 100.0 {
            // `MoveTowardsRaid`: `moveTo` the raid centre along a path.
            Some(self.steer_heading(id, goal, 1.05, false).0)
        } else {
            self.wander_heading(id)
        };
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.55 * 1.05;
        self.walk(
            id,
            Walk {
                heading,
                speed,
                swim_to: None,
                climber: false,
                hop: false,
            },
        );
        true
    }

    /// Test and command access: starts a raid of `omen_level` at `centre`.
    #[cfg(test)]
    pub(in crate::game) fn start_raid_for_test(&mut self, centre: BlockPos, omen_level: i32) -> i32 {
        self.mob_world.raids.next_id += 1;
        let id = self.mob_world.raids.next_id;
        let bar = self.rng.uuid();
        let mut raid = Raid::new(id, centre, self.world.difficulty, bar);
        raid.raid_omen_level = omen_level;
        self.mob_world.raids.map.insert(id, raid);
        id
    }
}

/// Bed head, bell or a job site block: the points of interest of the `village` tag.
fn is_village_poi(state: composter_world::BlockState) -> bool {
    let Some(name) = blocks::name(state) else {
        return false;
    };
    if name == "minecraft:bell" {
        return true;
    }
    if name.ends_with("_bed") {
        return blocks::properties(state).any(|(k, v)| k == "part" && v == "head");
    }
    Profession::for_job_site(name).is_some()
}
