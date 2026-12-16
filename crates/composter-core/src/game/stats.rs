//! Player statistics (`ServerStatsCounter`, `Stats`): the counters of every stat type, the
//! `players/stats/<uuid>.json` data, the scoreboard criteria that follow them and the `award_stats`
//! answer to the client's statistics request.

use std::collections::{BTreeMap, BTreeSet};

use composter_data::{blocks, entities, items};
use uuid::Uuid;

use super::Game;
use crate::session::ViewUpdate;

/// `BuiltInRegistries.STAT_TYPE`, in registration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::game) enum StatType {
    Mined,
    Crafted,
    Used,
    Broken,
    PickedUp,
    Dropped,
    Killed,
    KilledBy,
    Custom,
}

impl StatType {
    pub(in crate::game) const ALL: [StatType; 9] = [
        Self::Mined,
        Self::Crafted,
        Self::Used,
        Self::Broken,
        Self::PickedUp,
        Self::Dropped,
        Self::Killed,
        Self::KilledBy,
        Self::Custom,
    ];

    /// The id of the type in the `minecraft:stat_type` registry.
    pub(in crate::game) fn registry_id(self) -> i32 {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as i32
    }

    pub(in crate::game) fn name(self) -> &'static str {
        match self {
            Self::Mined => "minecraft:mined",
            Self::Crafted => "minecraft:crafted",
            Self::Used => "minecraft:used",
            Self::Broken => "minecraft:broken",
            Self::PickedUp => "minecraft:picked_up",
            Self::Dropped => "minecraft:dropped",
            Self::Killed => "minecraft:killed",
            Self::KilledBy => "minecraft:killed_by",
            Self::Custom => "minecraft:custom",
        }
    }

    pub(in crate::game) fn from_name(name: &str) -> Option<Self> {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        Self::ALL
            .into_iter()
            .find(|t| &t.name()["minecraft:".len()..] == name)
    }

    /// The id of `key` in the registry the type counts (blocks, items, entity types or the custom
    /// stats); `None` when the registry has no such entry.
    pub(in crate::game) fn value_id(self, key: &str) -> Option<i32> {
        match self {
            Self::Mined => blocks::block_id_by_name(key).map(i32::from),
            Self::Crafted | Self::Used | Self::Broken | Self::PickedUp | Self::Dropped => {
                items::id(key).map(|id| id as i32)
            }
            Self::Killed | Self::KilledBy => entities::id(key).map(|id| id as i32),
            Self::Custom => custom_id(key),
        }
    }
}

/// `BuiltInRegistries.CUSTOM_STAT` in registration order (the order of `Stats`).
pub(in crate::game) const CUSTOM_STATS: &[&str] = &[
    "leave_game",
    "play_time",
    "total_world_time",
    "time_since_death",
    "time_since_rest",
    "sneak_time",
    "walk_one_cm",
    "crouch_one_cm",
    "sprint_one_cm",
    "walk_on_water_one_cm",
    "fall_one_cm",
    "climb_one_cm",
    "fly_one_cm",
    "walk_under_water_one_cm",
    "minecart_one_cm",
    "boat_one_cm",
    "pig_one_cm",
    "happy_ghast_one_cm",
    "horse_one_cm",
    "aviate_one_cm",
    "swim_one_cm",
    "strider_one_cm",
    "nautilus_one_cm",
    "jump",
    "drop",
    "damage_dealt",
    "damage_dealt_absorbed",
    "damage_dealt_resisted",
    "damage_taken",
    "damage_blocked_by_shield",
    "damage_absorbed",
    "damage_resisted",
    "deaths",
    "mob_kills",
    "animals_bred",
    "player_kills",
    "fish_caught",
    "talked_to_villager",
    "traded_with_villager",
    "eat_cake_slice",
    "fill_cauldron",
    "use_cauldron",
    "clean_armor",
    "clean_banner",
    "clean_shulker_box",
    "interact_with_brewingstand",
    "interact_with_beacon",
    "inspect_dropper",
    "inspect_hopper",
    "inspect_dispenser",
    "play_noteblock",
    "tune_noteblock",
    "pot_flower",
    "trigger_trapped_chest",
    "open_enderchest",
    "enchant_item",
    "play_record",
    "interact_with_furnace",
    "interact_with_crafting_table",
    "open_chest",
    "sleep_in_bed",
    "sleep_in_straw_bed",
    "open_shulker_box",
    "open_barrel",
    "interact_with_blast_furnace",
    "interact_with_smoker",
    "interact_with_lectern",
    "interact_with_campfire",
    "interact_with_cartography_table",
    "interact_with_loom",
    "interact_with_stonecutter",
    "bell_ring",
    "raid_trigger",
    "raid_win",
    "interact_with_anvil",
    "interact_with_grindstone",
    "target_hit",
    "interact_with_smithing_table",
];

fn custom_id(key: &str) -> Option<i32> {
    let name = key.strip_prefix("minecraft:").unwrap_or(key);
    CUSTOM_STATS
        .iter()
        .position(|c| *c == name)
        .map(|i| i as i32)
}

/// A name without namespace gets `minecraft:`.
fn full_key(key: &str) -> String {
    if key.contains(':') {
        key.to_owned()
    } else {
        format!("minecraft:{key}")
    }
}

/// `Stat.getName`: `minecraft.mined:minecraft.stone`, the criterion of a scoreboard objective.
pub(in crate::game) fn criteria_name(kind: StatType, key: &str) -> String {
    format!(
        "{}:{}",
        kind.name().replace(':', "."),
        key.replace(':', ".")
    )
}

/// Parses a scoreboard criterion name into the stat it follows; `None` when it is none or when
/// the registry of the stat type has no such entry.
pub(in crate::game) fn parse_criteria(name: &str) -> Option<(StatType, String)> {
    let (kind, key) = name.split_once(':')?;
    let unlocate = |part: &str| {
        part.split_once('.')
            .map(|(namespace, path)| format!("{namespace}:{path}"))
    };
    let (kind, key) = (StatType::from_name(&unlocate(kind)?)?, unlocate(key)?);
    kind.value_id(&key)?;
    Some((kind, key))
}

/// What a player has counted. `time_since_rest` lives in the insomnia state of the mob layer and
/// is mirrored in here before it is shown or saved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::game) struct StatsCounter {
    values: BTreeMap<(StatType, String), i32>,
    dirty: BTreeSet<(StatType, String)>,
}

impl StatsCounter {
    pub(in crate::game) fn get(&self, kind: StatType, key: &str) -> i32 {
        self.values
            .get(&(kind, full_key(key)))
            .copied()
            .unwrap_or(0)
    }

    /// `StatsCounter.setValue`: marks the stat to be sent.
    pub(in crate::game) fn set(&mut self, kind: StatType, key: &str, value: i32) {
        let entry = (kind, full_key(key));
        self.dirty.insert(entry.clone());
        self.values.insert(entry, value);
    }

    /// `StatsCounter.increment`: saturates at `i32::MAX`.
    pub(in crate::game) fn add(&mut self, kind: StatType, key: &str, count: i32) {
        let value = self.get(kind, key).saturating_add(count);
        self.set(kind, key, value);
    }

    /// `markAllDirty`.
    pub(in crate::game) fn mark_all_dirty(&mut self) {
        self.dirty.extend(self.values.keys().cloned());
    }

    /// `getDirty` of `sendStats`: the changed stats with their value as `(type id, value id,
    /// value)`; stats the registries do not know are not sent.
    pub(in crate::game) fn take_dirty(&mut self) -> Vec<(i32, i32, i32)> {
        let dirty = std::mem::take(&mut self.dirty);
        dirty
            .into_iter()
            .filter_map(|(kind, key)| {
                let value = self.values.get(&(kind, key.clone())).copied().unwrap_or(0);
                Some((kind.registry_id(), kind.value_id(&key)?, value))
            })
            .collect()
    }

    /// Every counted stat as `(stat type, stat, count)`, for the advancement `player.stats` predicate.
    pub(in crate::game) fn entries(&self) -> impl Iterator<Item = (String, String, i32)> + '_ {
        self.values
            .iter()
            .map(|((kind, key), value)| (kind.name().to_owned(), key.clone(), *value))
    }

    /// The nested form of `players/stats/<uuid>.json`: stat type, then stat, then count.
    pub(in crate::game) fn to_data(&self) -> BTreeMap<String, BTreeMap<String, i32>> {
        let mut out: BTreeMap<String, BTreeMap<String, i32>> = BTreeMap::new();
        for ((kind, key), value) in &self.values {
            out.entry(kind.name().to_owned())
                .or_default()
                .insert(key.clone(), *value);
        }
        out
    }

    pub(in crate::game) fn from_data(data: &BTreeMap<String, BTreeMap<String, i32>>) -> Self {
        let mut values = BTreeMap::new();
        for (kind, stats) in data {
            let Some(kind) = StatType::from_name(kind) else {
                continue;
            };
            for (key, value) in stats {
                let key = full_key(key);
                // Entries the registry does not know are dropped.
                if kind.value_id(&key).is_some() {
                    values.insert((kind, key), *value);
                }
            }
        }
        Self {
            values,
            dirty: BTreeSet::new(),
        }
    }
}

/// `Math.round(float * 10)`: damage in tenths of a heart as the damage stats count it.
pub(in crate::game) fn tenths(amount: f32) -> i32 {
    (amount * 10.0).round() as i32
}

impl Game {
    /// `ServerPlayer.awardStat`: counts the stat and adds to the scoreboard objectives that
    /// follow it.
    pub(in crate::game) fn award_stat(&mut self, i: usize, kind: StatType, key: &str, count: i32) {
        if count == 0 {
            return;
        }
        if self.listening() && !self.stat_increment_allowed(i, kind, key, count) {
            return;
        }
        self.players[i].stats.add(kind, key, count);
        if self.world.scoreboard.objectives.is_empty() {
            return;
        }
        let criteria = criteria_name(kind, &full_key(key));
        let holder = self.players[i].profile.name.clone();
        let mut changed = false;
        for objective in self.stat_objectives(&criteria) {
            let now = self
                .world
                .scoreboard
                .score(&holder, &objective)
                .map_or(0, |s| s.value);
            self.world
                .scoreboard
                .set_score(&holder, &objective, now.saturating_add(count));
            changed = true;
        }
        if changed {
            self.board_changed();
        }
    }

    /// `PlayerStatisticIncrementEvent`: false when the extension cancelled the increment. The timers
    /// that tick every game tick are not announced, as in CraftBukkit.
    fn stat_increment_allowed(&mut self, i: usize, kind: StatType, key: &str, count: i32) -> bool {
        const QUIET: [&str; 6] = [
            "play_time",
            "total_world_time",
            "time_since_death",
            "time_since_rest",
            "sneak_time",
            "leave_game",
        ];
        let bare = key.strip_prefix("minecraft:").unwrap_or(key);
        if kind == StatType::Custom && QUIET.contains(&bare) {
            return true;
        }
        let previous = self.players[i].stats.get(kind, key);
        let mut nums = vec![f64::from(previous), f64::from(previous.saturating_add(count))];
        let strs = vec![
            self.players[i].profile.uuid.to_string(),
            kind.name().to_owned(),
            full_key(key),
        ];
        !self.occur("stat_increment", strs, &mut nums)
    }

    /// The count of a stat of an online player; `None` for an unknown player or a stat the registry of
    /// `kind` (`custom`, `mined`, `killed`, ...) does not have.
    pub(in crate::game) fn api_statistic(&self, uuid: Uuid, kind: &str, key: &str) -> Option<i32> {
        let i = self.player_index(uuid)?;
        let kind = StatType::from_name(&full_key(kind))?;
        kind.value_id(&full_key(key))?;
        Some(self.players[i].stats.get(kind, key))
    }

    /// Sets a stat (no event, like `Player.setStatistic`); the scoreboard objectives that follow the stat
    /// and the client's statistics screen follow.
    pub(in crate::game) fn api_set_statistic(
        &mut self,
        uuid: Uuid,
        kind: &str,
        key: &str,
        value: i32,
    ) -> bool {
        let Some(i) = self.player_index(uuid) else {
            return false;
        };
        let Some(kind) = StatType::from_name(&full_key(kind)) else {
            return false;
        };
        if value < 0 || kind.value_id(&full_key(key)).is_none() {
            return false;
        }
        let before = self.players[i].stats.get(kind, key);
        if value == 0 {
            self.reset_stat(i, kind, key);
            return true;
        }
        self.players[i].stats.set(kind, key, value);
        let delta = value.wrapping_sub(before);
        let criteria = criteria_name(kind, &full_key(key));
        let holder = self.players[i].profile.name.clone();
        let mut changed = false;
        for objective in self.stat_objectives(&criteria) {
            let now = self
                .world
                .scoreboard
                .score(&holder, &objective)
                .map_or(0, |s| s.value);
            self.world
                .scoreboard
                .set_score(&holder, &objective, now.saturating_add(delta));
            changed = true;
        }
        if changed {
            self.board_changed();
        }
        true
    }

    fn stat_objectives(&self, criteria: &str) -> Vec<String> {
        self.world
            .scoreboard
            .objectives
            .iter()
            .filter(|o| o.criteria == criteria)
            .map(|o| o.name.clone())
            .collect()
    }

    pub(in crate::game) fn award_custom(&mut self, i: usize, name: &str, count: i32) {
        self.award_stat(i, StatType::Custom, name, count);
    }

    /// An item stat (`used`, `crafted`, `broken`, `picked_up`, `dropped`) of the item `item`.
    pub(in crate::game) fn award_item_stat(
        &mut self,
        i: usize,
        kind: StatType,
        item: u32,
        count: i32,
    ) {
        if let Some(name) = items::name(item) {
            self.award_stat(i, kind, name, count);
        }
    }

    /// `ServerPlayer.resetStat`: the count and the objectives' scores of the player go back to 0.
    pub(in crate::game) fn reset_stat(&mut self, i: usize, kind: StatType, key: &str) {
        self.players[i].stats.set(kind, key, 0);
        if self.world.scoreboard.objectives.is_empty() {
            return;
        }
        let criteria = criteria_name(kind, &full_key(key));
        let holder = self.players[i].profile.name.clone();
        let mut changed = false;
        for objective in self.stat_objectives(&criteria) {
            changed |= self.world.scoreboard.reset_score(&holder, Some(&objective));
        }
        if changed {
            self.board_changed();
        }
    }

    /// The player with `uuid` earned a stat (the killer of a mob, the owner of an arrow, ...).
    pub(in crate::game) fn award_stat_to(
        &mut self,
        uuid: Uuid,
        kind: StatType,
        key: &str,
        count: i32,
    ) {
        if let Some(i) = self.player_index(uuid) {
            self.award_stat(i, kind, key, count);
        }
    }

    /// The per-tick statistics of `ServerPlayer.doTick`.
    pub(in crate::game) fn tick_stats(&mut self, i: usize) {
        let p = &self.players[i];
        if p.closing || !p.loaded {
            return;
        }
        let (alive, sneaking) = (!p.dead, p.sneaking);
        self.award_custom(i, "play_time", 1);
        self.award_custom(i, "total_world_time", 1);
        if alive {
            self.award_custom(i, "time_since_death", 1);
        }
        if sneaking {
            self.award_custom(i, "sneak_time", 1);
        }
        self.sync_rest_stat(i);
        self.riding_stats(i);
    }

    /// Writes the insomnia counter into the stat of that name (`Stats.TIME_SINCE_REST`).
    pub(in crate::game) fn sync_rest_stat(&mut self, i: usize) {
        let uuid = self.players[i].profile.uuid;
        let Some(rest) = self.mob_world.time_since_rest.get(&uuid).copied() else {
            return;
        };
        let rest = i32::try_from(rest).unwrap_or(i32::MAX);
        if self.players[i]
            .stats
            .get(StatType::Custom, "time_since_rest")
            != rest
        {
            self.players[i]
                .stats
                .set(StatType::Custom, "time_since_rest", rest);
        }
    }

    /// `ServerStatsCounter.sendStats`: the changed stats to the Java client that asked.
    pub(in crate::game) fn send_stats(&mut self, i: usize) {
        self.sync_rest_stat(i);
        let stats = self.players[i].stats.take_dirty();
        self.players[i].send(ViewUpdate::Stats(stats));
    }
}
