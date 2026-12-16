//! The scoreboard (`Scoreboard`, `Objective`, `PlayerTeam`) as `data/minecraft/scoreboard.dat`
//! stores it. Texts (display names, team prefixes) are kept as legacy `§` strings, which both
//! protocols render.

use std::collections::{BTreeMap, BTreeSet};

/// `DisplaySlot` serialized names, in id order.
pub const DISPLAY_SLOTS: &[&str] = &[
    "list",
    "sidebar",
    "below_name",
    "sidebar.team.black",
    "sidebar.team.dark_blue",
    "sidebar.team.dark_green",
    "sidebar.team.dark_aqua",
    "sidebar.team.dark_red",
    "sidebar.team.dark_purple",
    "sidebar.team.gold",
    "sidebar.team.gray",
    "sidebar.team.dark_gray",
    "sidebar.team.blue",
    "sidebar.team.green",
    "sidebar.team.aqua",
    "sidebar.team.red",
    "sidebar.team.light_purple",
    "sidebar.team.yellow",
    "sidebar.team.white",
];

/// The 16 chat colors and `reset`.
pub const COLORS: &[(&str, char)] = &[
    ("black", '0'),
    ("dark_blue", '1'),
    ("dark_green", '2'),
    ("dark_aqua", '3'),
    ("dark_red", '4'),
    ("dark_purple", '5'),
    ("gold", '6'),
    ("gray", '7'),
    ("dark_gray", '8'),
    ("blue", '9'),
    ("green", 'a'),
    ("aqua", 'b'),
    ("red", 'c'),
    ("light_purple", 'd'),
    ("yellow", 'e'),
    ("white", 'f'),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenderType {
    #[default]
    Integer,
    Hearts,
}

impl RenderType {
    pub fn name(self) -> &'static str {
        match self {
            Self::Integer => "integer",
            Self::Hearts => "hearts",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "integer" => Some(Self::Integer),
            "hearts" => Some(Self::Hearts),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Objective {
    pub name: String,
    pub display_name: String,
    pub criteria: String,
    pub render: RenderType,
    pub auto_update: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Score {
    pub value: i32,
    /// A trigger objective's score is locked until `/scoreboard players enable`.
    pub locked: bool,
}

/// `Team.Visibility` and `Team.CollisionRule` share one shape: four named values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Visibility {
    #[default]
    Always,
    Never,
    HideForOtherTeams,
    HideForOwnTeam,
}

impl Visibility {
    pub fn name(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::Never => "never",
            Self::HideForOtherTeams => "hideForOtherTeams",
            Self::HideForOwnTeam => "hideForOwnTeam",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "always" => Self::Always,
            "never" => Self::Never,
            "hideForOtherTeams" => Self::HideForOtherTeams,
            "hideForOwnTeam" => Self::HideForOwnTeam,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Collision {
    #[default]
    Always,
    Never,
    PushOtherTeams,
    PushOwnTeam,
}

impl Collision {
    pub fn name(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::Never => "never",
            Self::PushOtherTeams => "pushOtherTeams",
            Self::PushOwnTeam => "pushOwnTeam",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "always" => Self::Always,
            "never" => Self::Never,
            "pushOtherTeams" => Self::PushOtherTeams,
            "pushOwnTeam" => Self::PushOwnTeam,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Team {
    pub name: String,
    pub display_name: String,
    /// One of [`COLORS`]; `None` is `reset`.
    pub color: Option<&'static str>,
    pub friendly_fire: bool,
    pub see_friendly_invisibles: bool,
    pub prefix: String,
    pub suffix: String,
    pub name_tag_visibility: Visibility,
    pub death_message_visibility: Visibility,
    pub collision: Collision,
    pub members: BTreeSet<String>,
}

impl Team {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            display_name: name.to_owned(),
            color: None,
            friendly_fire: true,
            see_friendly_invisibles: true,
            prefix: String::new(),
            suffix: String::new(),
            name_tag_visibility: Visibility::Always,
            death_message_visibility: Visibility::Always,
            collision: Collision::Always,
            members: BTreeSet::new(),
        }
    }

    /// `PlayerTeam.formatDisplayName` / `getFormattedName` as a legacy string.
    pub fn decorate(&self, name: &str) -> String {
        let color = self
            .color
            .and_then(|c| COLORS.iter().find(|(n, _)| *n == c))
            .map_or(String::new(), |(_, code)| format!("§{code}"));
        let reset = if color.is_empty() { "" } else { "§r" };
        format!("{}{color}{name}{reset}{}", self.prefix, self.suffix)
    }
}

/// A boss bar made by `/bossbar add` (`CustomBossEvent`).
#[derive(Debug, Clone, PartialEq)]
pub struct CustomBar {
    pub id: String,
    pub name: String,
    pub players: Vec<uuid::Uuid>,
    pub color: String,
    pub overlay: String,
    pub value: i32,
    pub max: i32,
    pub visible: bool,
    pub darken_screen: bool,
    pub play_music: bool,
    pub create_fog: bool,
}

impl CustomBar {
    pub fn new(id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            players: Vec::new(),
            color: "white".into(),
            overlay: "progress".into(),
            value: 0,
            max: 100,
            visible: true,
            darken_screen: false,
            play_music: false,
            create_fog: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Scoreboard {
    /// In creation order.
    pub objectives: Vec<Objective>,
    /// holder name -> objective name -> score.
    pub scores: BTreeMap<String, BTreeMap<String, Score>>,
    /// display slot name -> objective name.
    pub display: BTreeMap<String, String>,
    pub teams: Vec<Team>,
}

impl Scoreboard {
    pub fn is_empty(&self) -> bool {
        self.objectives.is_empty() && self.scores.is_empty() && self.teams.is_empty()
    }

    pub fn objective(&self, name: &str) -> Option<&Objective> {
        self.objectives.iter().find(|o| o.name == name)
    }

    pub fn team(&self, name: &str) -> Option<&Team> {
        self.teams.iter().find(|t| t.name == name)
    }

    pub fn team_mut(&mut self, name: &str) -> Option<&mut Team> {
        self.teams.iter_mut().find(|t| t.name == name)
    }

    /// The team a score holder belongs to.
    pub fn team_of(&self, holder: &str) -> Option<&Team> {
        self.teams.iter().find(|t| t.members.contains(holder))
    }

    /// `Scoreboard.removeObjective`: the objective, its scores and the slots showing it.
    pub fn remove_objective(&mut self, name: &str) -> bool {
        let before = self.objectives.len();
        self.objectives.retain(|o| o.name != name);
        if self.objectives.len() == before {
            return false;
        }
        for scores in self.scores.values_mut() {
            scores.remove(name);
        }
        self.scores.retain(|_, s| !s.is_empty());
        self.display.retain(|_, o| o != name);
        true
    }

    pub fn score(&self, holder: &str, objective: &str) -> Option<Score> {
        self.scores.get(holder)?.get(objective).copied()
    }

    pub fn set_score(&mut self, holder: &str, objective: &str, value: i32) {
        let entry = self
            .scores
            .entry(holder.to_owned())
            .or_default()
            .entry(objective.to_owned())
            .or_insert(Score { value: 0, locked: true });
        entry.value = value;
    }

    /// Removes one score (`true` when it existed) or, without an objective, every score.
    pub fn reset_score(&mut self, holder: &str, objective: Option<&str>) -> bool {
        match objective {
            Some(objective) => {
                let removed = self
                    .scores
                    .get_mut(holder)
                    .is_some_and(|s| s.remove(objective).is_some());
                if self.scores.get(holder).is_some_and(BTreeMap::is_empty) {
                    self.scores.remove(holder);
                }
                removed
            }
            None => self.scores.remove(holder).is_some(),
        }
    }

    /// The scores of `objective`, highest first, ties in reverse alphabetical order
    /// (`Scoreboard.listPlayerScores` as the sidebar sorts them).
    pub fn ranked(&self, objective: &str) -> Vec<(String, i32)> {
        let mut rows: Vec<_> = self
            .scores
            .iter()
            .filter_map(|(holder, s)| s.get(objective).map(|s| (holder.clone(), s.value)))
            .filter(|(holder, _)| !holder.starts_with('#'))
            .collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.to_lowercase().cmp(&a.0.to_lowercase())));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_an_objective_clears_scores_and_slots() {
        let mut board = Scoreboard::default();
        board.objectives.push(Objective {
            name: "kills".into(),
            display_name: "kills".into(),
            criteria: "dummy".into(),
            render: RenderType::Integer,
            auto_update: false,
        });
        board.set_score("Alex", "kills", 3);
        board.display.insert("sidebar".into(), "kills".into());
        assert!(board.remove_objective("kills"));
        assert!(board.scores.is_empty() && board.display.is_empty());
        assert!(!board.remove_objective("kills"));
    }

    #[test]
    fn ranking_sorts_by_score_then_name_descending() {
        let mut board = Scoreboard::default();
        board.set_score("a", "o", 5);
        board.set_score("b", "o", 5);
        board.set_score("c", "o", 9);
        board.set_score("#hidden", "o", 100);
        assert_eq!(
            board.ranked("o"),
            [("c".to_owned(), 9), ("b".to_owned(), 5), ("a".to_owned(), 5)]
        );
    }
}
