//! The game events that count statistics: distances, kills, deaths and their scoreboard
//! criteria (`ServerPlayer.checkMovementStatistics`, `awardKillScore`, `die`).

use uuid::Uuid;

use super::Game;
use super::stats::StatType;

/// `Math.round(float)` of a distance in blocks, in centimetres.
fn centimetres(blocks: f64) -> i32 {
    (((blocks as f32) * 100.0) + 0.5).floor() as i32
}

/// The custom stat a block's screen counts when a player opens it.
fn open_stat(block: &str) -> Option<&'static str> {
    let name = block.strip_prefix("minecraft:").unwrap_or(block);
    Some(match name {
        "trapped_chest" => "trigger_trapped_chest",
        "ender_chest" => "open_enderchest",
        "barrel" => "open_barrel",
        "furnace" => "interact_with_furnace",
        "blast_furnace" => "interact_with_blast_furnace",
        "smoker" => "interact_with_smoker",
        "dispenser" => "inspect_dispenser",
        "dropper" => "inspect_dropper",
        "hopper" => "inspect_hopper",
        "brewing_stand" => "interact_with_brewingstand",
        "crafting_table" => "interact_with_crafting_table",
        "beacon" => "interact_with_beacon",
        "grindstone" => "interact_with_grindstone",
        "loom" => "interact_with_loom",
        "stonecutter" => "interact_with_stonecutter",
        "smithing_table" => "interact_with_smithing_table",
        "cartography_table" => "interact_with_cartography_table",
        "lectern" => "interact_with_lectern",
        n if n.ends_with("anvil") => "interact_with_anvil",
        n if n.ends_with("shulker_box") => "open_shulker_box",
        n if n.ends_with("_chest") || n == "chest" => "open_chest",
        _ => return None,
    })
}

impl Game {
    /// The counted stats of player `i` as the advancement `player.stats` predicate reads them; the
    /// insomnia counter comes from the mob layer.
    pub(in crate::game) fn player_stat_facts(&self, i: usize) -> Vec<(String, String, i32)> {
        let p = &self.players[i];
        let mut stats: Vec<_> = p
            .stats
            .entries()
            .filter(|(_, key, _)| key != "minecraft:time_since_rest")
            .collect();
        if let Some(rest) = self.mob_world.time_since_rest.get(&p.profile.uuid) {
            stats.push((
                StatType::Custom.name().to_owned(),
                "minecraft:time_since_rest".to_owned(),
                i32::try_from(*rest).unwrap_or(i32::MAX),
            ));
        }
        stats
    }

    /// What a click on the block at `pos` counted: a screen that opened, a bed that was slept in,
    /// a note block that was tuned. `before` is the block and whether a window was open and the
    /// player slept before the click.
    pub(in crate::game) fn stats_for_block_use(
        &mut self,
        i: usize,
        pos: composter_world::BlockPos,
        before: (Option<composter_world::BlockState>, bool, bool),
    ) {
        let (Some(clicked), was_window, was_sleeping) = before else {
            return;
        };
        let name = composter_data::blocks::name(clicked).unwrap_or("");
        if !was_window
            && self.players[i].window.is_some()
            && let Some(stat) = open_stat(name)
        {
            self.award_custom(i, stat, 1);
        }
        if !was_sleeping && self.players[i].sleeping.is_some() {
            let stat = if name == "minecraft:straw_bed" {
                "sleep_in_straw_bed"
            } else {
                "sleep_in_bed"
            };
            self.award_custom(i, stat, 1);
        }
        if name == "minecraft:note_block" && self.block_at(pos) != Some(clicked) {
            self.award_custom(i, "tune_noteblock", 1);
        }
    }

    /// `ServerPlayer.checkMovementStatistics`: the distance stats of a move of `(dx, dy, dz)`.
    ///
    /// Swimming is taken as sprinting in water (the pose is not tracked).
    pub(in crate::game) fn movement_stats(&mut self, i: usize, dx: f64, dy: f64, dz: f64) {
        if self.rides.vehicle(self.players[i].entity_id).is_some()
            || (dx == 0.0 && dy == 0.0 && dz == 0.0)
        {
            return;
        }
        let total = centimetres((dx * dx + dy * dy + dz * dz).sqrt());
        let horizontal = centimetres((dx * dx + dz * dz).sqrt());
        let p = &self.players[i];
        let (sprinting, sneaking, on_ground, gliding) =
            (p.sprinting, p.sneaking, p.on_ground, p.gliding);
        let in_water = self.player_in_water(i);
        if sprinting && in_water {
            if total > 0 {
                self.award_custom(i, "swim_one_cm", total);
            }
        } else if self.eyes_in_drowning_water(&self.players[i]) {
            if total > 0 {
                self.award_custom(i, "walk_under_water_one_cm", total);
            }
        } else if in_water {
            if horizontal > 0 {
                self.award_custom(i, "walk_on_water_one_cm", horizontal);
            }
        } else if self.player_on_climbable(i) {
            if dy > 0.0 {
                self.award_custom(i, "climb_one_cm", (dy * 100.0).round() as i32);
            }
        } else if on_ground {
            if horizontal > 0 {
                let name = if sprinting {
                    "sprint_one_cm"
                } else if sneaking {
                    "crouch_one_cm"
                } else {
                    "walk_one_cm"
                };
                self.award_custom(i, name, horizontal);
            }
        } else if gliding {
            self.award_custom(i, "aviate_one_cm", total);
        } else if horizontal > 25 {
            self.award_custom(i, "fly_one_cm", horizontal);
        }
    }

    /// `ServerPlayer.checkRidingStatistics`: the distance a passenger was carried this tick.
    pub(in crate::game) fn riding_stats(&mut self, i: usize) {
        let p = &self.players[i];
        let here = p.position;
        let Some(vehicle) = self.rides.vehicle(p.entity_id) else {
            self.players[i].ride_prev = None;
            return;
        };
        let Some(prev) = self.players[i].ride_prev.replace(here) else {
            return;
        };
        let (dx, dy, dz) = (here.x - prev.x, here.y - prev.y, here.z - prev.z);
        if dx == 0.0 && dy == 0.0 && dz == 0.0 {
            return;
        }
        let distance = centimetres((dx * dx + dy * dy + dz * dz).sqrt());
        let stat = if let Some(v) = self.vehicles.get(&vehicle) {
            Some(match v.kind {
                super::vehicles::Kind::Cart(_) => "minecart_one_cm",
                super::vehicles::Kind::Boat { .. } => "boat_one_cm",
            })
        } else {
            self.mobs.get(&vehicle).and_then(|m| match m.name {
                "minecraft:pig" => Some("pig_one_cm"),
                name if super::riding::is_horse_family(name) => Some("horse_one_cm"),
                "minecraft:strider" => Some("strider_one_cm"),
                "minecraft:happy_ghast" => Some("happy_ghast_one_cm"),
                name if name.ends_with("nautilus") => Some("nautilus_one_cm"),
                _ => None,
            })
        };
        if let Some(stat) = stat {
            self.award_custom(i, stat, distance);
        }
    }

    /// `ServerPlayer.handleTeamKill`: the `teamkill.<colour>` score of the killer when the victim is
    /// in a team of that colour, the `killedByTeam.<colour>` score of the victim when the killer is.
    pub(in crate::game) fn team_kill_scores(&mut self, killer: &str, victim: &str) {
        if self.world.scoreboard.objectives.is_empty() {
            return;
        }
        let victim_colour = self.world.scoreboard.team_of(victim).and_then(|t| t.color);
        let killer_colour = self.world.scoreboard.team_of(killer).and_then(|t| t.color);
        if let Some(colour) = victim_colour {
            self.score_event(killer, &format!("teamkill.{colour}"));
        }
        if let Some(colour) = killer_colour {
            self.score_event(victim, &format!("killedByTeam.{colour}"));
        }
    }

    /// `ServerPlayer.awardKillScore` and `Player.killedEntity` for a kill by player `killer`.
    pub(in crate::game) fn award_kill(
        &mut self,
        killer: Uuid,
        victim_type: &str,
        victim_holder: &str,
        victim_is_player: bool,
    ) {
        let Some(k) = self.player_index(killer) else {
            return;
        };
        let name = self.players[k].profile.name.clone();
        self.award_stat(k, StatType::Killed, victim_type, 1);
        self.score_event(&name, "totalKillCount");
        if victim_is_player {
            self.award_custom(k, "player_kills", 1);
            self.score_event(&name, "playerKillCount");
        } else {
            self.award_custom(k, "mob_kills", 1);
        }
        self.team_kill_scores(&name, victim_holder);
    }

    /// A player's mob kill (`kill_mob` with `by_player`): the killer is the player whose attack is
    /// being applied.
    pub(in crate::game) fn stats_for_mob_kill(&mut self, target: i32) {
        let Some(killer) = self
            .adv_attacker
            .as_ref()
            .map(|a| a.player)
            .or(self.mob_attacker)
        else {
            return;
        };
        let Some(mob) = self.mobs.get(&target) else {
            return;
        };
        let (name, uuid) = (mob.name, mob.uuid);
        self.award_kill(killer, name, &uuid.to_string(), false);
    }

    /// The statistics and scores of the death of player `i` (`ServerPlayer.die`): the killer's
    /// kill, `killed_by`, `deaths`, and the counters that restart.
    pub(in crate::game) fn stats_for_player_death(
        &mut self,
        i: usize,
        cause: crate::extension::DamageCause,
    ) {
        use crate::extension::DamageCause;
        let victim = self.players[i].profile.name.clone();
        let victim_uuid = self.players[i].profile.uuid;
        let killer = match cause {
            DamageCause::Attack { attacker } => Some(attacker),
            DamageCause::Projectile { shooter } => shooter,
            _ => None,
        };
        if let Some(killer) = killer {
            if self.player_index(killer).is_some() {
                self.award_stat(i, StatType::KilledBy, "minecraft:player", 1);
                self.award_kill(killer, "minecraft:player", &victim, true);
            } else if let Some(mob) = self.mobs.values().find(|m| m.uuid == killer) {
                let name = mob.name;
                self.award_stat(i, StatType::KilledBy, name, 1);
                self.team_kill_scores(&killer.to_string(), &victim);
            }
        }
        self.award_custom(i, "deaths", 1);
        self.reset_stat(i, StatType::Custom, "time_since_death");
        self.reset_stat(i, StatType::Custom, "time_since_rest");
        self.reset_time_since_rest(victim_uuid);
    }
}
