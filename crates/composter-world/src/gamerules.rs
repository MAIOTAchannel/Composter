//! The Java 26.3 game rule registry (`GameRules`): names, categories, types, defaults, value
//! ranges and the Bedrock names. Values live in a [`GameRules`] set that the game core owns per
//! world and that `data/minecraft/game_rules.dat` persists.
//!
//! `max_minecart_speed` needs the experimental `minecart_improvements` feature flag and is not
//! available in a default world, so it is not part of the registry here.

/// `GameRuleCategory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Player,
    Mobs,
    Spawning,
    Drops,
    Updates,
    Chat,
    Misc,
}

impl Category {
    pub fn key(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Mobs => "mobs",
            Self::Spawning => "spawning",
            Self::Drops => "drops",
            Self::Updates => "updates",
            Self::Chat => "chat",
            Self::Misc => "misc",
        }
    }
}

/// The value of one rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleValue {
    Bool(bool),
    Int(i32),
}

impl RuleValue {
    /// `GameRule.serialize`.
    pub fn serialize(self) -> String {
        match self {
            Self::Bool(b) => b.to_string(),
            Self::Int(i) => i.to_string(),
        }
    }

    /// `GameRule.getCommandResult`.
    pub fn command_result(self) -> i32 {
        match self {
            Self::Bool(b) => i32::from(b),
            Self::Int(i) => i,
        }
    }
}

/// Static description of a rule.
#[derive(Debug, Clone, Copy)]
pub struct RuleDef {
    pub name: &'static str,
    pub category: Category,
    pub default: RuleValue,
    /// Inclusive bounds of an integer rule.
    pub min: i32,
    pub max: i32,
    /// The rule's Bedrock name, when Bedrock has an equivalent.
    pub bedrock: Option<&'static str>,
}

macro_rules! rules {
    (bools { $($variant:ident = $name:literal, $cat:ident, bool $default:literal, $bedrock:expr;)* }
     ints { $($ivariant:ident = $iname:literal, $icat:ident, $idefault:literal, $imin:literal, $imax:expr, $ibedrock:expr;)* }) => {
        /// A registered game rule.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Rule {
            $($variant,)*
            $($ivariant,)*
        }

        impl Rule {
            pub const ALL: &'static [Rule] = &[$(Rule::$variant,)* $(Rule::$ivariant,)*];

            pub fn def(self) -> &'static RuleDef {
                match self {
                    $(Rule::$variant => &RuleDef {
                        name: $name,
                        category: Category::$cat,
                        default: RuleValue::Bool($default),
                        min: 0,
                        max: 1,
                        bedrock: $bedrock,
                    },)*
                    $(Rule::$ivariant => &RuleDef {
                        name: $iname,
                        category: Category::$icat,
                        default: RuleValue::Int($idefault),
                        min: $imin,
                        max: $imax,
                        bedrock: $ibedrock,
                    },)*
                }
            }
        }
    };
}

rules! {
    bools {
    AdvanceTime = "advance_time", Updates, bool true, Some("dodaylightcycle");
    AdvanceWeather = "advance_weather", Updates, bool true, Some("doweathercycle");
    AllowEnteringNetherUsingPortals = "allow_entering_nether_using_portals", Misc, bool true, None;
    BlockDrops = "block_drops", Drops, bool true, Some("dotiledrops");
    BlockExplosionDropDecay = "block_explosion_drop_decay", Drops, bool true, None;
    CommandBlocksWork = "command_blocks_work", Misc, bool true, Some("commandblocksenabled");
    CommandBlockOutput = "command_block_output", Chat, bool true, Some("commandblockoutput");
    DrowningDamage = "drowning_damage", Player, bool true, Some("drowningdamage");
    ElytraMovementCheck = "elytra_movement_check", Player, bool true, None;
    EnderPearlsVanishOnDeath = "ender_pearls_vanish_on_death", Player, bool true, None;
    EntityDrops = "entity_drops", Drops, bool true, Some("doentitydrops");
    FallDamage = "fall_damage", Player, bool true, Some("falldamage");
    FireDamage = "fire_damage", Player, bool true, Some("firedamage");
    ForgiveDeadPlayers = "forgive_dead_players", Mobs, bool true, None;
    FreezeDamage = "freeze_damage", Player, bool true, Some("freezedamage");
    GlobalSoundEvents = "global_sound_events", Misc, bool true, None;
    ImmediateRespawn = "immediate_respawn", Player, bool false, Some("doimmediaterespawn");
    KeepInventory = "keep_inventory", Player, bool false, Some("keepinventory");
    LavaSourceConversion = "lava_source_conversion", Updates, bool false, None;
    LimitedCrafting = "limited_crafting", Player, bool false, Some("dolimitedcrafting");
    // Bedrock has `locatorbar`, but the server sends no waypoints there.
    LocatorBar = "locator_bar", Player, bool true, None;
    LogAdminCommands = "log_admin_commands", Chat, bool true, None;
    MobDrops = "mob_drops", Drops, bool true, Some("domobloot");
    MobExplosionDropDecay = "mob_explosion_drop_decay", Drops, bool true, None;
    MobGriefing = "mob_griefing", Mobs, bool true, Some("mobgriefing");
    NaturalHealthRegeneration = "natural_health_regeneration", Player, bool true, Some("naturalregeneration");
    PlayerMovementCheck = "player_movement_check", Player, bool true, None;
    ProjectilesCanBreakBlocks = "projectiles_can_break_blocks", Drops, bool true, Some("projectilescanbreakblocks");
    Pvp = "pvp", Player, bool true, Some("pvp");
    Raids = "raids", Mobs, bool true, None;
    ReducedDebugInfo = "reduced_debug_info", Misc, bool false, None;
    SendCommandFeedback = "send_command_feedback", Chat, bool true, Some("sendcommandfeedback");
    ShowAdvancementMessages = "show_advancement_messages", Chat, bool true, None;
    ShowDeathMessages = "show_death_messages", Chat, bool true, Some("showdeathmessages");
    SpawnerBlocksWork = "spawner_blocks_work", Misc, bool true, None;
    SpawnMobs = "spawn_mobs", Spawning, bool true, Some("domobspawning");
    SpawnMonsters = "spawn_monsters", Spawning, bool true, None;
    SpawnPatrols = "spawn_patrols", Spawning, bool true, None;
    SpawnPhantoms = "spawn_phantoms", Spawning, bool true, Some("doinsomnia");
    SpawnWanderingTraders = "spawn_wandering_traders", Spawning, bool true, None;
    SpawnWardens = "spawn_wardens", Spawning, bool true, None;
    SpectatorsGenerateChunks = "spectators_generate_chunks", Player, bool true, None;
    SpreadVines = "spread_vines", Updates, bool true, None;
    TntExplodes = "tnt_explodes", Misc, bool true, Some("tntexplodes");
    TntExplosionDropDecay = "tnt_explosion_drop_decay", Drops, bool false, Some("tntexplosiondropdecay");
    UniversalAnger = "universal_anger", Mobs, bool false, None;
    WaterSourceConversion = "water_source_conversion", Updates, bool true, None;
    }
    ints {
        FireSpreadRadiusAroundPlayer = "fire_spread_radius_around_player", Updates, 128, -1, i32::MAX, None;
        MaxBlockModifications = "max_block_modifications", Misc, 32768, 1, i32::MAX, None;
        MaxCommandForks = "max_command_forks", Misc, 65536, 0, i32::MAX, None;
        MaxCommandSequenceLength = "max_command_sequence_length", Misc, 65536, 0, i32::MAX, Some("maxcommandchainlength");
        MaxEntityCramming = "max_entity_cramming", Mobs, 24, 0, i32::MAX, None;
        MaxSnowAccumulationHeight = "max_snow_accumulation_height", Updates, 1, 0, 8, None;
        PlayersNetherPortalCreativeDelay = "players_nether_portal_creative_delay", Player, 0, 0, i32::MAX, None;
        PlayersNetherPortalDefaultDelay = "players_nether_portal_default_delay", Player, 80, 0, i32::MAX, None;
        PlayersSleepingPercentage = "players_sleeping_percentage", Player, 100, 0, i32::MAX, Some("playerssleepingpercentage");
        RandomTickSpeed = "random_tick_speed", Updates, 3, 0, i32::MAX, Some("randomtickspeed");
        RespawnRadius = "respawn_radius", Player, 10, 0, i32::MAX, Some("spawnradius");
    }
}

impl Rule {
    pub fn name(self) -> &'static str {
        self.def().name
    }

    pub fn is_bool(self) -> bool {
        matches!(self.def().default, RuleValue::Bool(_))
    }

    /// Looks a rule up by its short name or its `minecraft:` qualified name.
    pub fn from_name(name: &str) -> Option<Rule> {
        let short = name.strip_prefix("minecraft:").unwrap_or(name);
        Self::ALL.iter().copied().find(|r| r.name() == short)
    }

    /// Looks a rule up by its Bedrock name (case-insensitive).
    pub fn from_bedrock(name: &str) -> Option<Rule> {
        Self::ALL
            .iter()
            .copied()
            .find(|r| r.def().bedrock.is_some_and(|b| b.eq_ignore_ascii_case(name)))
    }

    /// Parses `text` the way the rule's Brigadier argument does (`BoolArgumentType` accepts
    /// `true`/`false` only, `IntegerArgumentType` a range-checked integer).
    pub fn parse(self, text: &str) -> Result<RuleValue, ParseError> {
        let def = self.def();
        match def.default {
            RuleValue::Bool(_) => match text {
                "true" => Ok(RuleValue::Bool(true)),
                "false" => Ok(RuleValue::Bool(false)),
                _ => Err(ParseError::ExpectedBool(text.to_owned())),
            },
            RuleValue::Int(_) => {
                let value: i32 = text
                    .parse()
                    .map_err(|_| ParseError::ExpectedInt(text.to_owned()))?;
                if value < def.min {
                    Err(ParseError::TooLow(value, def.min))
                } else if value > def.max {
                    Err(ParseError::TooHigh(value, def.max))
                } else {
                    Ok(RuleValue::Int(value))
                }
            }
        }
    }
}

/// Brigadier-style failures of [`Rule::parse`], with the vanilla English texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    ExpectedBool(String),
    ExpectedInt(String),
    TooLow(i32, i32),
    TooHigh(i32, i32),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ExpectedBool(_) => f.write_str("Expected bool"),
            Self::ExpectedInt(_) => f.write_str("Expected integer"),
            Self::TooLow(found, min) => {
                write!(f, "Integer must not be less than {min}, found {found}")
            }
            Self::TooHigh(found, max) => {
                write!(f, "Integer must not be more than {max}, found {found}")
            }
        }
    }
}

/// The values of every registered rule of one world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameRules {
    values: Vec<RuleValue>,
}

impl Default for GameRules {
    fn default() -> Self {
        Self {
            values: Rule::ALL.iter().map(|r| r.def().default).collect(),
        }
    }
}

impl GameRules {
    pub fn get(&self, rule: Rule) -> RuleValue {
        self.values[rule as usize]
    }

    /// The value of a boolean rule.
    pub fn flag(&self, rule: Rule) -> bool {
        matches!(self.get(rule), RuleValue::Bool(true))
    }

    /// The value of an integer rule.
    pub fn int(&self, rule: Rule) -> i32 {
        match self.get(rule) {
            RuleValue::Int(i) => i,
            RuleValue::Bool(b) => i32::from(b),
        }
    }

    /// Stores `value`; a value of the wrong type or outside the range is ignored. Returns whether
    /// anything changed.
    pub fn set(&mut self, rule: Rule, value: RuleValue) -> bool {
        let def = rule.def();
        let ok = match (def.default, value) {
            (RuleValue::Bool(_), RuleValue::Bool(_)) => true,
            (RuleValue::Int(_), RuleValue::Int(v)) => (def.min..=def.max).contains(&v),
            _ => false,
        };
        if !ok || self.values[rule as usize] == value {
            return false;
        }
        self.values[rule as usize] = value;
        true
    }

    pub fn set_flag(&mut self, rule: Rule, value: bool) -> bool {
        self.set(rule, RuleValue::Bool(value))
    }

    pub fn set_int(&mut self, rule: Rule, value: i32) -> bool {
        self.set(rule, RuleValue::Int(value))
    }

    /// Every rule with its value, in registry order.
    pub fn iter(&self) -> impl Iterator<Item = (Rule, RuleValue)> + '_ {
        Rule::ALL.iter().map(|r| (*r, self.get(*r)))
    }

    /// `fire_spread_radius_around_player` as a "may fire spread at this distance from the
    /// nearest player" rule: `-1` is unlimited, `0` disables fire ticks.
    pub fn fire_radius(&self) -> i32 {
        self.int(Rule::FireSpreadRadiusAroundPlayer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_is_complete_and_consistent() {
        assert_eq!(Rule::ALL.len(), 58);
        for (i, rule) in Rule::ALL.iter().enumerate() {
            assert_eq!(*rule as usize, i);
            assert_eq!(Rule::from_name(rule.name()), Some(*rule));
            if let Some(b) = rule.def().bedrock {
                assert_eq!(Rule::from_bedrock(b), Some(*rule));
            }
        }
    }

    #[test]
    fn parsing_follows_brigadier() {
        assert_eq!(
            Rule::RandomTickSpeed.parse("-1").unwrap_err().to_string(),
            "Integer must not be less than 0, found -1"
        );
        assert_eq!(
            Rule::MaxSnowAccumulationHeight.parse("9").unwrap_err().to_string(),
            "Integer must not be more than 8, found 9"
        );
        assert_eq!(Rule::Pvp.parse("TRUE"), Err(ParseError::ExpectedBool("TRUE".into())));
        assert_eq!(Rule::FireSpreadRadiusAroundPlayer.parse("-1"), Ok(RuleValue::Int(-1)));
    }

    #[test]
    fn set_rejects_bad_values() {
        let mut rules = GameRules::default();
        assert!(!rules.set_int(Rule::RandomTickSpeed, -5));
        assert!(!rules.set_flag(Rule::RandomTickSpeed, true));
        assert!(rules.set_int(Rule::RandomTickSpeed, 0));
        assert!(!rules.set_int(Rule::RandomTickSpeed, 0));
    }
}
