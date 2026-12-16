//! Game rules on the Bedrock wire: `StartGame` lists them and `GameRulesChanged` updates them,
//! under Bedrock's own lowercase names.

use composter_bedrock_protocol::packets::{GameRule, GameRuleValue};
use composter_world::gamerules::{GameRules, Rule, RuleValue};

/// The Bedrock rule a Java rule maps to, with its value. `fire_spread_radius_around_player`
/// becomes `dofiretick` (off when the radius is 0, so no fire ticks anywhere).
pub(crate) fn bedrock_rule(rule: Rule, value: RuleValue) -> Option<GameRule> {
    if rule == Rule::FireSpreadRadiusAroundPlayer {
        return Some(GameRule::bool("dofiretick", value != RuleValue::Int(0)));
    }
    let name = rule.def().bedrock?;
    Some(match value {
        RuleValue::Bool(b) => GameRule::bool(name, b),
        RuleValue::Int(i) => GameRule {
            name: name.to_owned(),
            editable: true,
            value: GameRuleValue::Int(i),
        },
    })
}

/// Every mapped rule of `rules`, for `StartGame`.
pub(crate) fn bedrock_rules(rules: &GameRules) -> Vec<GameRule> {
    rules
        .iter()
        .filter_map(|(rule, value)| bedrock_rule(rule, value))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_use_bedrock_names() {
        let mut rules = GameRules::default();
        rules.set_flag(Rule::KeepInventory, true);
        rules.set_int(Rule::FireSpreadRadiusAroundPlayer, 0);
        let all = bedrock_rules(&rules);
        let find = |name: &str| all.iter().find(|r| r.name == name).map(|r| r.value);
        assert_eq!(find("keepinventory"), Some(GameRuleValue::Bool(true)));
        assert_eq!(find("dofiretick"), Some(GameRuleValue::Bool(false)));
        assert_eq!(find("randomtickspeed"), Some(GameRuleValue::Int(3)));
        assert_eq!(find("doweathercycle"), Some(GameRuleValue::Bool(true)));
        assert!(find("advance_time").is_none());
    }
}
