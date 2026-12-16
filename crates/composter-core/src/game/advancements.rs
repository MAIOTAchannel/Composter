//! What a Java client knows of the advancements: `PlayerAdvancements.flushDirty` (the
//! `update_advancements` packet with its visibility rules) and the selected tab
//! (`select_advancements_tab`).
//!
//! The progress itself lives in `Player::advancements` and changes through
//! [`Game::award_criterion`](super::Game) and `revoke_criterion`; they only mark what changed,
//! this module sends it once per tick. Bedrock has no advancement screen, so nothing is tracked
//! for its players.

use std::collections::BTreeSet;

use composter_data::{advancement_tree, datapack};

use super::Game;
use crate::session::{AdvancementNode, Edition, ViewUpdate};

/// The order the tabs are sent in. Vanilla sends the roots in the iteration order of a hash set,
/// so the client's tab order is arbitrary there; this is the order of the game's menus.
const TAB_ORDER: [&str; 5] = [
    "story/root",
    "nether/root",
    "end/root",
    "adventure/root",
    "husbandry/root",
];

/// `PlayerAdvancements`' bookkeeping for the packet.
pub(super) struct Sync {
    /// Nothing was sent yet: the next packet resets the client.
    first: bool,
    /// The advancements the client knows (`visible`).
    visible: BTreeSet<String>,
    /// Advancements whose progress changed since the last packet (`progressChanged`).
    changed: BTreeSet<String>,
    /// Roots whose tree must be re-evaluated for visibility (`rootsToUpdate`).
    roots: BTreeSet<String>,
    /// `lastSelectedTab`.
    selected: Option<String>,
    /// The inventory listener fires `inventory_changed` for the stacks a player logs in with.
    pub(super) login_scan: bool,
    /// `ServerPlayer.startingToFallPosition`.
    pub(super) fall_start: Option<crate::session::Position>,
    /// `ServerPlayer.levitationStartPos` and `levitationStartTime` (a game tick).
    pub(super) levitation: Option<(crate::session::Position, u64)>,
    /// `ServerPlayer.enteredLavaOnVehiclePosition`.
    pub(super) lava_ride: Option<crate::session::Position>,
    /// `ServerPlayer.enteredNetherPosition`.
    pub(super) nether_entry: Option<crate::session::Position>,
    /// `currentExplosionImpactPos` and `currentExplosionCause` (an entity type).
    /// A fall began this tick (`startingToFallPosition` was just set).
    pub(super) fall_started_now: bool,
    pub(super) explosion: Option<(crate::session::Position, Option<&'static str>)>,
}

impl Default for Sync {
    fn default() -> Self {
        Self {
            first: true,
            visible: BTreeSet::new(),
            changed: BTreeSet::new(),
            roots: BTreeSet::new(),
            selected: None,
            login_scan: true,
            fall_start: None,
            levitation: None,
            lava_ride: None,
            nether_entry: None,
            explosion: None,
            fall_started_now: false,
        }
    }
}

/// `yyyy-MM-dd HH:mm:ss Z` (the format of the advancement file) as epoch milliseconds.
pub(super) fn parse_timestamp(text: &str) -> Option<i64> {
    let (date, rest) = text.split_once(' ')?;
    let (time, zone) = rest.split_once(' ')?;
    let mut d = date.split('-');
    let (year, month, day): (i64, i64, i64) = (
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
    );
    let mut t = time.split(':');
    let (hour, minute, second): (i64, i64, i64) = (
        t.next()?.parse().ok()?,
        t.next()?.parse().ok()?,
        t.next()?.parse().ok()?,
    );
    let sign = match zone.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let offset: i64 = zone.get(1..3)?.parse::<i64>().ok()? * 3600 + zone.get(3..5)?.parse::<i64>().ok()? * 60;
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + hour * 3600 + minute * 60 + second - sign * offset) * 1000)
}

fn depth(id: &str) -> usize {
    let tree = advancement_tree::tree();
    let mut n = 0;
    let mut at = id;
    while let Some(parent) = tree.parent(at) {
        n += 1;
        at = parent;
    }
    n
}

impl Game {
    fn adv_java(&self, i: usize) -> bool {
        self.players[i].profile.edition == Edition::Java
    }

    /// Notes that the progress of `id` changed; `visibility` when it was completed or lost its
    /// completion, which can show or hide other advancements of the tree.
    pub(super) fn adv_mark(&mut self, i: usize, id: &str, visibility: bool) {
        if !self.adv_java(i) {
            return;
        }
        let sync = &mut self.players[i].adv_sync;
        sync.changed.insert(id.to_owned());
        if visibility {
            sync.roots
                .insert(advancement_tree::tree().root_of(id).to_owned());
        }
    }

    fn adv_is_done(&self, i: usize, id: &str) -> bool {
        self.players[i].advancements.get(id).is_some_and(|e| e.done)
    }

    /// `PlayerAdvancements.flushDirty`: sends what changed since the last call.
    pub(super) fn flush_advancements(&mut self, i: usize) {
        if !self.adv_java(i) {
            return;
        }
        let tree = advancement_tree::tree();
        if self.players[i].adv_sync.first {
            // `applyFrom`: everything loaded from the player's file counts as changed.
            let loaded: Vec<String> = self.players[i]
                .advancements
                .keys()
                .filter(|id| datapack::advancement(id).is_some())
                .cloned()
                .collect();
            for id in loaded {
                let done = datapack::advancement(&id)
                    .is_some_and(|a| self.adv_done(i, &id, a));
                if let Some(entry) = self.players[i].advancements.get_mut(&id) {
                    entry.done = done;
                }
                self.adv_mark(i, &id, true);
            }
        }
        let sync = &mut self.players[i].adv_sync;
        if !sync.first && sync.roots.is_empty() && sync.changed.is_empty() {
            return;
        }
        let first = std::mem::replace(&mut sync.first, false);
        let roots = std::mem::take(&mut sync.roots);
        let mut verdicts: Vec<(String, bool)> = Vec::new();
        for root in &roots {
            if !tree.is_shown(root) {
                continue;
            }
            advancement_tree::evaluate_visibility(
                root,
                &|id| self.adv_is_done(i, id),
                &mut |id, visible| verdicts.push((id.to_owned(), visible)),
            );
        }
        let sync = &mut self.players[i].adv_sync;
        let mut added = Vec::new();
        let mut removed = Vec::new();
        for (id, visible) in verdicts {
            if visible {
                if sync.visible.insert(id.clone()) {
                    // Every advancement has a progress entry once its tree was evaluated.
                    sync.changed.insert(id.clone());
                    added.push(id);
                }
            } else if sync.visible.remove(&id) {
                removed.push(id);
            }
        }
        let changed = std::mem::take(&mut sync.changed);
        let progress: Vec<_> = changed
            .into_iter()
            .filter(|id| self.players[i].adv_sync.visible.contains(id))
            .map(|id| {
                let criteria = self.criteria_progress(i, &id);
                (id, criteria)
            })
            .collect();
        if progress.is_empty() && added.is_empty() && removed.is_empty() {
            return;
        }
        let tab = |id: &String| {
            TAB_ORDER
                .iter()
                .position(|t| t == id)
                .unwrap_or(TAB_ORDER.len())
        };
        added.sort_by_key(|id| (depth(id), tab(id), id.clone()));
        let added = added
            .into_iter()
            .map(|id| {
                let (x, y) = tree.position(&id);
                AdvancementNode { id, x, y }
            })
            .collect();
        self.players[i].send(ViewUpdate::Advancements {
            reset: first,
            added,
            removed,
            progress,
        });
    }

    /// `AdvancementProgress` as the packet carries it: every criterion with its obtain time.
    fn criteria_progress(&self, i: usize, id: &str) -> Vec<(String, Option<i64>)> {
        let Some(advancement) = datapack::advancement(id) else {
            return Vec::new();
        };
        let entry = self.players[i].advancements.get(id);
        advancement["criteria"]
            .as_object()
            .map(|criteria| {
                criteria
                    .keys()
                    .map(|name| {
                        let obtained = entry
                            .and_then(|e| e.criteria.get(name))
                            .and_then(|time| parse_timestamp(time))
                            .or_else(|| entry.is_some_and(|e| e.criteria.contains_key(name)).then_some(0));
                        (name.clone(), obtained)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `PlayerAdvancements.setSelectedTab`, for `seen_advancements`.
    pub(super) fn select_advancement_tab(&mut self, i: usize, tab: &str) {
        let id = tab.strip_prefix("minecraft:").unwrap_or(tab);
        let is_tab = !id.contains(':')
            && datapack::advancement(id)
                .is_some_and(|a| a["parent"].is_null() && !a["display"].is_null());
        let new = is_tab.then(|| id.to_owned());
        let sync = &mut self.players[i].adv_sync;
        if sync.selected != new {
            sync.selected.clone_from(&new);
            self.players[i].send(ViewUpdate::SelectAdvancementTab(new));
        }
    }
}
