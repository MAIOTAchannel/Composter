//! `/bossbar`: custom boss bars, persisted in `custom_boss_events.dat`.

use composter_world::scoreboard::CustomBar;
use uuid::Uuid;

use super::selector::Ent;
use super::{CommandSource, Game, split_first_token};
use crate::session::{BossBarColor, BossBarOverlay, BossBarUpdate, ViewUpdate};

const COLORS: &[(&str, BossBarColor)] = &[
    ("pink", BossBarColor::Pink),
    ("blue", BossBarColor::Blue),
    ("red", BossBarColor::Red),
    ("green", BossBarColor::Green),
    ("yellow", BossBarColor::Yellow),
    ("purple", BossBarColor::Purple),
    ("white", BossBarColor::White),
];

const STYLES: &[(&str, BossBarOverlay)] = &[
    ("progress", BossBarOverlay::Progress),
    ("notched_6", BossBarOverlay::Notched6),
    ("notched_10", BossBarOverlay::Notched10),
    ("notched_12", BossBarOverlay::Notched12),
    ("notched_20", BossBarOverlay::Notched20),
];

fn bar_uuid(id: &str) -> Uuid {
    let mut h: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    for b in id.bytes() {
        h ^= u128::from(b);
        h = h.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
    }
    Uuid::from_u128(h)
}

fn progress(bar: &CustomBar) -> f32 {
    (bar.value as f32 / bar.max.max(1) as f32).clamp(0.0, 1.0)
}

/// `minecraft:` is the default namespace of an id argument.
fn normalize(id: &str) -> Result<String, String> {
    let full = if id.contains(':') { id.to_owned() } else { format!("minecraft:{id}") };
    let valid = full
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-.:/".contains(c));
    if valid { Ok(full) } else { Err(format!("Invalid ID: {id}")) }
}

impl Game {
    fn bar_index(&self, id: &str) -> Result<usize, String> {
        self.cmd
            .bossbars
            .iter()
            .position(|b| b.id == id)
            .ok_or_else(|| format!("No bossbar exists with the ID '{id}'"))
    }

    fn bar_label(&self, i: usize) -> String {
        format!("[{}]", self.cmd.bossbars[i].name)
    }

    /// Sends the whole bar to its viewers (after a change that has no partial update).
    pub(in crate::game) fn bar_resend(&mut self, i: usize) {
        let bar = self.cmd.bossbars[i].clone();
        let id = bar_uuid(&bar.id);
        let color = COLORS.iter().find(|(n, _)| *n == bar.color).map_or(BossBarColor::White, |c| c.1);
        let overlay = STYLES.iter().find(|(n, _)| *n == bar.overlay).map_or(BossBarOverlay::Progress, |c| c.1);
        for p in &mut self.players {
            if p.closing {
                continue;
            }
            p.send(ViewUpdate::BossBar { id, entity_id: 0, update: BossBarUpdate::Remove });
            if bar.visible && bar.players.contains(&p.profile.uuid) {
                p.send(ViewUpdate::BossBar {
                    id,
                    entity_id: 0,
                    update: BossBarUpdate::Add {
                        name: bar.name.clone(),
                        progress: progress(&bar),
                        color,
                        overlay,
                        darken_screen: bar.darken_screen,
                        play_music: bar.play_music,
                        create_fog: bar.create_fog,
                    },
                });
            }
        }
    }

    /// The custom bars a (re)joining player is on.
    pub(in crate::game) fn bars_for_join(&mut self) {
        for i in 0..self.cmd.bossbars.len() {
            self.bar_resend(i);
        }
    }

    fn bar_removed(&mut self, bar: &CustomBar) {
        let id = bar_uuid(&bar.id);
        for p in &mut self.players {
            if bar.players.contains(&p.profile.uuid) {
                p.send(ViewUpdate::BossBar { id, entity_id: 0, update: BossBarUpdate::Remove });
            }
        }
    }

    pub(in crate::game) fn cmd_bossbar(&mut self, source: CommandSource, rest: &str) {
        if let Err(e) = self.bossbar_command(source, rest) {
            self.fail(source, e);
        }
    }

    fn bossbar_command(&mut self, source: CommandSource, rest: &str) -> Result<(), String> {
        let (action, rest) = split_first_token(rest).ok_or("Unknown or incomplete command, see below for error")?;
        match action {
            "list" => {
                let n = self.cmd.bossbars.len();
                if n == 0 {
                    self.reply_success(source, "There are no custom bossbars active".into(), false);
                } else {
                    let labels: Vec<String> = (0..n).map(|i| self.bar_label(i)).collect();
                    self.reply_success(
                        source,
                        format!("There are {n} custom bossbar(s) active: {}", labels.join(", ")),
                        false,
                    );
                }
                self.finish(n as i32, true);
            }
            "add" => {
                let (id, name) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let id = normalize(id)?;
                if name.is_empty() {
                    return Err("Incorrect argument for command".into());
                }
                if self.bar_index(&id).is_ok() {
                    return Err(format!("A bossbar already exists with the ID '{id}'"));
                }
                let name = self.parse_component(source, name)?;
                self.cmd.bossbars.push(CustomBar::new(&id, &name));
                self.save_world_data();
                let i = self.cmd.bossbars.len() - 1;
                let label = self.bar_label(i);
                self.reply_success(source, format!("Created custom bossbar {label}"), true);
                self.finish(self.cmd.bossbars.len() as i32, true);
            }
            "remove" => {
                let (id, _) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let i = self.bar_index(&normalize(id)?)?;
                let label = self.bar_label(i);
                let bar = self.cmd.bossbars.remove(i);
                self.bar_removed(&bar);
                self.save_world_data();
                self.reply_success(source, format!("Removed custom bossbar {label}"), true);
                self.finish(self.cmd.bossbars.len() as i32, true);
            }
            "get" => {
                let (id, what) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let i = self.bar_index(&normalize(id)?)?;
                let label = self.bar_label(i);
                let bar = self.cmd.bossbars[i].clone();
                let (text, result) = match what.trim() {
                    "max" => (format!("Custom bossbar {label} has a maximum of {}", bar.max), bar.max),
                    "value" => (format!("Custom bossbar {label} has a value of {}", bar.value), bar.value),
                    "visible" => (
                        format!("Custom bossbar {label} is currently {}", if bar.visible { "shown" } else { "hidden" }),
                        i32::from(bar.visible),
                    ),
                    "players" => {
                        let names: Vec<String> = bar
                            .players
                            .iter()
                            .filter_map(|u| self.player_index(*u).map(|j| self.players[j].profile.name.clone()))
                            .collect();
                        if names.is_empty() {
                            (format!("Custom bossbar {label} has no players currently online"), 0)
                        } else {
                            (
                                format!(
                                    "Custom bossbar {label} has {} player(s) currently online: {}",
                                    names.len(),
                                    names.join(", ")
                                ),
                                names.len() as i32,
                            )
                        }
                    }
                    _ => return Err("Incorrect argument for command".into()),
                };
                self.reply_success(source, text, false);
                self.finish(result, true);
            }
            "set" => {
                let (id, rest) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let i = self.bar_index(&normalize(id)?)?;
                let (what, value) = split_first_token(rest).ok_or("Incorrect argument for command")?;
                let value = value.trim();
                let label = self.bar_label(i);
                let nothing = |what: &str| format!("Nothing changed. That's already {what} of this bossbar");
                let mut resend = true;
                let text = match what {
                    "color" => {
                        if !COLORS.iter().any(|(n, _)| *n == value) {
                            return Err(format!("Unknown color '{value}'"));
                        }
                        if self.cmd.bossbars[i].color == value {
                            return Err(nothing("the color"));
                        }
                        self.cmd.bossbars[i].color = value.to_owned();
                        format!("Custom bossbar {label} has changed color")
                    }
                    "style" => {
                        if !STYLES.iter().any(|(n, _)| *n == value) {
                            return Err(format!("Unknown style '{value}'"));
                        }
                        if self.cmd.bossbars[i].overlay == value {
                            return Err(nothing("the style"));
                        }
                        self.cmd.bossbars[i].overlay = value.to_owned();
                        format!("Custom bossbar {label} has changed style")
                    }
                    "name" => {
                        let name = self.parse_component(source, value)?;
                        self.cmd.bossbars[i].name = name;
                        let label = self.bar_label(i);
                        format!("Custom bossbar {label} has been renamed")
                    }
                    "max" => {
                        let max: i32 = value.parse().map_err(|_| format!("Invalid integer '{value}'"))?;
                        if max < 1 {
                            return Err(format!("Integer must not be less than 1, found {max}"));
                        }
                        if self.cmd.bossbars[i].max == max {
                            return Err(nothing("the maximum"));
                        }
                        self.cmd.bossbars[i].max = max;
                        self.cmd.bossbars[i].value = self.cmd.bossbars[i].value.min(max);
                        format!("Custom bossbar {label} has changed maximum to {max}")
                    }
                    "value" => {
                        let v: i32 = value.parse().map_err(|_| format!("Invalid integer '{value}'"))?;
                        if v < 0 {
                            return Err(format!("Integer must not be less than 0, found {v}"));
                        }
                        let v = v.min(self.cmd.bossbars[i].max);
                        if self.cmd.bossbars[i].value == v {
                            return Err(nothing("the value"));
                        }
                        self.cmd.bossbars[i].value = v;
                        resend = false;
                        let bar = self.cmd.bossbars[i].clone();
                        let id = bar_uuid(&bar.id);
                        for p in &mut self.players {
                            if bar.visible && bar.players.contains(&p.profile.uuid) {
                                p.send(ViewUpdate::BossBar {
                                    id,
                                    entity_id: 0,
                                    update: BossBarUpdate::Progress(progress(&bar)),
                                });
                            }
                        }
                        format!("Custom bossbar {label} has changed value to {v}")
                    }
                    "visible" => {
                        let on = match value {
                            "true" => true,
                            "false" => false,
                            other => return Err(format!("Invalid boolean, expected 'true' or 'false' but found '{other}'")),
                        };
                        if self.cmd.bossbars[i].visible == on {
                            return Err(if on {
                                "Nothing changed. The bossbar is already visible".into()
                            } else {
                                "Nothing changed. The bossbar is already hidden".into()
                            });
                        }
                        self.cmd.bossbars[i].visible = on;
                        format!("Custom bossbar {label} is now {}", if on { "visible" } else { "hidden" })
                    }
                    "players" => {
                        let players: Vec<Uuid> = if value.is_empty() {
                            Vec::new()
                        } else {
                            self.select(source, value, true)?
                                .into_iter()
                                .filter_map(|e| if let Ent::Player(u) = e { Some(u) } else { None })
                                .collect()
                        };
                        if self.cmd.bossbars[i].players == players {
                            return Err("Nothing changed. Those players are already on the bossbar with nobody to add or remove".into());
                        }
                        let old = self.cmd.bossbars[i].clone();
                        self.bar_removed(&old);
                        self.cmd.bossbars[i].players = players.clone();
                        if players.is_empty() {
                            format!("Custom bossbar {label} no longer has any players")
                        } else {
                            let names: Vec<String> = players
                                .iter()
                                .filter_map(|u| self.player_index(*u).map(|j| self.players[j].profile.name.clone()))
                                .collect();
                            format!("Custom bossbar {label} now has {} player(s): {}", players.len(), names.join(", "))
                        }
                    }
                    _ => return Err("Incorrect argument for command".into()),
                };
                if resend {
                    self.bar_resend(i);
                }
                self.save_world_data();
                let result = match what {
                    "value" => self.cmd.bossbars[i].value,
                    "max" => self.cmd.bossbars[i].max,
                    "players" => self.cmd.bossbars[i].players.len() as i32,
                    _ => 0,
                };
                self.reply_success(source, text, true);
                self.finish(result, true);
            }
            _ => return Err("Unknown or incomplete command, see below for error".into()),
        }
        Ok(())
    }
}
