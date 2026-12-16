//! Bedrock presentation commands. The core owns permission checks, selectors, the
//! persistent fog stack and visibility; only the Bedrock frontend produces packets.

use super::{CommandSource, Edition, Game, ViewUpdate, selector::Ent};
use crate::session::BedrockFeedback as Feedback;

// In HudElement order, common to 2225 and 2259.
const HUD: [&str; 13] = [
    "paperdoll",
    "armor",
    "tooltips",
    "touch_controls",
    "crosshair",
    "hotbar",
    "health",
    "progress_bar",
    "hunger",
    "air_bubbles",
    "horse_health",
    "status_effects",
    "item_text",
];

const INVALID: &str = "Incorrect argument for command";

// Accept quoted keys and stop expressions, without losing spaces or allowing
// an unterminated quote to turn a malformed pop into a valid one.
fn arguments(mut line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    while !line.is_empty() {
        // Longest form: target, set, x, y, distance, mode and preset.
        if words.len() >= 7 {
            return Err(INVALID.into());
        }
        let (word, rest) = if line.starts_with('"') {
            let mut parser = serde_json::Deserializer::from_str(line).into_iter::<String>();
            let word = parser.next().ok_or(INVALID)?.map_err(|_| INVALID)?;
            let tail = &line[parser.byte_offset()..];
            if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
                return Err(INVALID.into());
            }
            (word, tail.trim_start())
        } else {
            let (word, tail) = super::split_first_token(line).ok_or(INVALID)?;
            (word.to_owned(), tail)
        };
        if word.len() > 512 || word.chars().any(char::is_control) {
            return Err(INVALID.into());
        }
        words.push(word);
        line = rest;
    }
    Ok(words)
}

fn value(word: Option<&&str>, default: f32, low: f32, high: f32) -> Result<f32, String> {
    let Some(word) = word else { return Ok(default) };
    let n = word.parse::<f32>().map_err(|_| INVALID)?;
    if (low..=high).contains(&n) {
        Ok(n)
    } else {
        Err(INVALID.into())
    }
}

fn hud(args: &[&str]) -> Result<Feedback, String> {
    let reset = match args.first() {
        Some(&"hide") => false,
        Some(&"reset") => true,
        _ => return Err(INVALID.into()),
    };
    let elements = match &args[1..] {
        [] | ["all"] => (0..HUD.len() as i32).collect(),
        [name] => vec![HUD.iter().position(|n| n == name).ok_or(INVALID)? as i32],
        _ => return Err(INVALID.into()),
    };
    Ok(Feedback::Hud { elements, reset })
}

// Explicit settings only. The wire schema requires all three numbers and the
// mode; do not invent defaults or accept references to an unregistered preset.
fn aim_assist(args: &[&str]) -> Result<Feedback, String> {
    match args {
        ["clear"] => Ok(Feedback::ClearAimAssist),
        ["set", x, y, distance, mode, preset @ ..] => Ok(Feedback::AimAssist {
            trading: match preset {
                [] => false,
                [crate::session::TRADING_ASSIST] => true,
                _ => return Err(INVALID.into()),
            },
            x: value(Some(x), 0.0, 10.0, 90.0)?,
            y: value(Some(y), 0.0, 10.0, 90.0)?,
            distance: value(Some(distance), 0.0, 1.0, 16.0)?,
            by_distance: match *mode {
                "angle" => false,
                "distance" => true,
                _ => return Err(INVALID.into()),
            },
        }),
        _ => Err(INVALID.into()),
    }
}

fn shake(mode: &str, args: &[&str]) -> Result<Feedback, String> {
    match mode {
        "stop" if args.is_empty() => Ok(Feedback::Shake {
            intensity: 0.0,
            seconds: 0.0,
            rotational: false,
            stop: true,
        }),
        "add" if args.len() <= 3 => Ok(Feedback::Shake {
            intensity: value(args.first(), 0.5, 0.0, 4.0)?,
            seconds: value(args.get(1), 1.0, 0.01, f32::MAX)?,
            rotational: match args.get(2) {
                None | Some(&"positional") => false,
                Some(&"rotational") => true,
                _ => return Err(INVALID.into()),
            },
            stop: false,
        }),
        _ => Err(INVALID.into()),
    }
}

fn update_fog(layers: &mut Vec<(String, String)>, args: &[&str]) -> Result<bool, String> {
    if args.iter().any(|arg| arg.is_empty() || arg.len() > 256) {
        return Err(INVALID.into());
    }
    match args {
        ["push", id, key] => {
            let (namespace, path) = id.split_once(':').ok_or(INVALID)?;
            let valid = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.-".contains(&c);
            if namespace.is_empty()
                || path.is_empty()
                || !namespace.bytes().all(valid)
                || !path.bytes().all(|c| valid(c) || c == b'/')
            {
                return Err(INVALID.into());
            }
            if layers.len() >= 16 {
                return Ok(false);
            }
            layers.push((id.to_string(), key.to_string()));
            Ok(true)
        }
        ["pop", key] => {
            let Some(i) = layers.iter().rposition(|(_, k)| k == key) else {
                return Ok(false);
            };
            layers.remove(i);
            Ok(true)
        }
        ["remove", key] => {
            let n = layers.len();
            layers.retain(|(_, k)| k != key);
            Ok(layers.len() != n)
        }
        _ => Err(INVALID.into()),
    }
}

// Full lock mask, not an XOR delta. Bits 0 and 3 are reserved.
fn input_bit(name: &str) -> Option<u32> {
    Some(
        1 << match name {
            "camera" => 1,
            "movement" => 2,
            "lateral_movement" => 4,
            "sneak" => 5,
            "jump" => 6,
            "mount" => 7,
            "dismount" => 8,
            "move_forward" => 9,
            "move_backward" => 10,
            "move_left" => 11,
            "move_right" => 12,
            _ => return None,
        },
    )
}

impl Game {
    // Input permissions are client UI settings, not a replacement for authoritative movement checks.
    fn input_permission(
        &mut self,
        source: CommandSource,
        rest: &str,
    ) -> Result<(String, i32), String> {
        let words = arguments(rest)?;
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let [action, target, name, state @ ..] = words.as_slice() else {
            return Err(INVALID.into());
        };
        let bit = input_bit(name).ok_or(INVALID)?;
        let wanted = match state {
            [] if *action == "query" => None,
            ["enabled"] => Some(false),
            ["disabled"] => Some(true),
            _ => return Err(INVALID.into()),
        };
        let setting = match *action {
            "set" => true,
            "query" => false,
            _ => return Err(INVALID.into()),
        };
        let mut count = 0;
        let mut disabled = 0;
        for e in self.select(source, target, true)? {
            let Ent::Player(uuid) = e else { continue };
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            let p = &mut self.players[i];
            if p.closing || p.profile.edition != Edition::Bedrock {
                continue;
            }
            if setting {
                if wanted == Some(true) {
                    p.bedrock_input_locks |= bit;
                } else {
                    p.bedrock_input_locks &= !bit;
                }
                p.send(ViewUpdate::BedrockFeedback(Feedback::InputLocks(
                    p.bedrock_input_locks,
                )));
            }
            let locked = p.bedrock_input_locks & bit != 0;
            if wanted.is_none_or(|v| v == locked) {
                count += 1;
                disabled += i32::from(locked);
            }
        }
        if count == 0 {
            return Err("No matching Bedrock target".into());
        }
        Ok((
            format!("{name}: {} enabled, {disabled} disabled", count - disabled),
            count,
        ))
    }

    pub(in crate::game) fn send_fog_stack(&mut self, i: usize) {
        let stack = self.players[i]
            .bedrock_fog
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        self.players[i].send(ViewUpdate::BedrockFeedback(Feedback::Fog(stack)));
    }

    pub(super) fn bedrock_presentation_command(
        &mut self,
        source: CommandSource,
        name: &str,
        rest: &str,
    ) {
        if name == "inputpermission" {
            match self.input_permission(source, rest) {
                Ok((line, n)) => {
                    self.finish(n, true);
                    self.reply_success(source, line, rest.starts_with("set "));
                }
                Err(error) => self.fail(source, error),
            }
            return;
        }
        match self.presentation(source, name, rest) {
            Ok(0) => self.fail(source, "No matching Bedrock target or presentation layer"),
            Ok(n) => {
                self.finish(n as i32, true);
                self.reply_success(source, format!("Applied {name} to {n} target(s)"), true);
            }
            Err(error) => self.fail(source, error),
        }
    }

    fn presentation(
        &mut self,
        source: CommandSource,
        name: &str,
        rest: &str,
    ) -> Result<usize, String> {
        let words = arguments(rest)?;
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let (target, args, mode) = match (name, words.as_slice()) {
            ("camerashake", ["stop"]) => ("@s", &[][..], "stop"),
            ("camerashake", [mode, target, args @ ..]) => (*target, args, *mode),
            (_, [target, args @ ..]) => (*target, args, ""),
            _ => return Err(INVALID.into()),
        };
        let found = self.select(source, target, name != "playanimation")?;
        if name == "playanimation" {
            let [animation, optional @ ..] = args else {
                return Err(INVALID.into());
            };
            if animation.is_empty() || optional.len() > 4 {
                return Err(INVALID.into());
            }
            let blend_out_time = value(optional.get(1), 0.0, 0.0, f32::MAX)?;
            let ids: Vec<_> = found
                .into_iter()
                .filter_map(|e| self.ent_network_id(e))
                .collect();
            let mut shown = std::collections::HashSet::new();
            for p in &mut self.players {
                if p.closing || p.profile.edition != Edition::Bedrock {
                    continue;
                }
                let entities: Vec<_> = ids
                    .iter()
                    .copied()
                    .filter(|id| *id == p.entity_id || p.visible.contains(id))
                    .collect();
                if entities.is_empty() {
                    continue;
                }
                shown.extend(entities.iter().copied());
                p.send(ViewUpdate::BedrockFeedback(Feedback::Animation {
                    entities,
                    animation: animation.to_string(),
                    next_state: optional.first().copied().unwrap_or_default().into(),
                    blend_out_time,
                    stop_expression: optional.get(2).copied().unwrap_or_default().into(),
                    controller: optional.get(3).copied().unwrap_or_default().into(),
                }));
            }
            return Ok(shown.len());
        }
        let effect = match name {
            "hud" => Some(hud(args)?),
            "camerashake" => Some(shake(mode, args)?),
            "aimassist" => Some(aim_assist(args)?),
            // Only the server-defined preset can be selected. It has no default grant.
            "camera" => Some(match args {
                ["set", crate::session::ASSISTED_FIRST_PERSON] => Feedback::AssistCamera(true),
                ["clear"] => Feedback::AssistCamera(false),
                _ => return Err(INVALID.into()),
            }),
            "fog" => None,
            _ => return Err(INVALID.into()),
        };
        let mut count = 0;
        for e in found {
            let Ent::Player(uuid) = e else { continue };
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            let p = &mut self.players[i];
            if p.closing || p.profile.edition != Edition::Bedrock {
                continue;
            }
            if let Some(effect) = &effect {
                match effect {
                    Feedback::AimAssist { .. } => p.bedrock_assist_granted = true,
                    Feedback::ClearAimAssist => p.bedrock_assist_granted = false,
                    // Never replace an attached spectator camera or re-use a revoked grant.
                    Feedback::AssistCamera(_) if !p.bedrock_assist_granted || p.camera.is_some() => {
                        continue;
                    }
                    _ => {}
                }
                p.send(ViewUpdate::BedrockFeedback(effect.clone()));
            } else if update_fog(&mut p.bedrock_fog, args)? {
                self.send_fog_stack(i);
            } else {
                continue;
            }
            count += 1;
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_pops_top_match_removes_all_and_never_overflows() {
        let mut layers = vec![];
        for i in 0..16 {
            let key = if i % 2 == 0 { "a" } else { "b" };
            assert!(update_fog(&mut layers, &["push", &format!("custom:fog_{i}"), key]).unwrap());
        }
        assert!(!update_fog(&mut layers, &["push", "custom:not_applied", "c"]).unwrap());
        assert!(update_fog(&mut layers, &["pop", "a"]).unwrap());
        assert_eq!(layers[14].0, "custom:fog_15");
        assert!(update_fog(&mut layers, &["remove", "b"]).unwrap());
        assert_eq!(layers.len(), 7);
        assert!(!update_fog(&mut layers, &["remove", "b"]).unwrap());
        assert!(update_fog(&mut layers, &["push", "minecraft:", "a"]).is_err());
    }

    #[test]
    fn only_the_registered_trading_preset_is_accepted_as_optional_argument() {
        assert_eq!(arguments(".Buyer set 20 30 8 distance mcs:trading").unwrap().len(), 7);
        assert!(arguments(".Buyer set 20 30 8 distance mcs:trading extra").is_err());
        let mut args = vec!["set", "20", "30", "8", "distance"];
        assert!(matches!(aim_assist(&args), Ok(Feedback::AimAssist { trading: false, .. })));
        for invalid in ["", "minecraft:player", "mcs:unknown", "mcs:assisted_first_person"] {
            args.push(invalid);
            assert!(aim_assist(&args).is_err());
            args.pop();
        }
        args.push(crate::session::TRADING_ASSIST);
        assert!(matches!(aim_assist(&args), Ok(Feedback::AimAssist { trading: true, .. })));
        args.push("extra");
        assert!(aim_assist(&args).is_err());
    }

    #[test]
    fn invalid_presentation_does_not_turn_into_reset_or_shake() {
        for intensity in ["NaN", "inf", "-1", "4.1"] {
            assert!(shake("add", &[intensity]).is_err());
        }
        assert!(shake("stop", &["1"]).is_err());
        assert!(shake("add", &["1", "0"]).is_err());
        assert!(hud(&["remove"]).is_err());
        assert!(hud(&["reset", "bogus"]).is_err());
        assert!(arguments("pop \"a b").is_err());
        assert!(arguments("pop \"a\"b").is_err());
    }
}
