//! Evaluation of the vanilla predicates the advancement criteria carry as JSON: item predicates,
//! entity predicates, location predicates and the loot conditions that wrap them
//! (`entity_properties`, `location_check`, `match_tool`, `match_block`, `all_of`, `any_of`,
//! `inverted`).
//!
//! A predicate key this module does not know makes the predicate fail, so an advancement
//! never completes on a condition the server cannot judge. Known gaps: item sub-predicates that
//! need data the stacks do not carry (potion contents, trims, `custom_data`, ...), the entity
//! predicates `slots`, `team`, `targeted_entity`, `periodic_tick`, `movement`,
//! `movement_affected_by` and `entity_tags`, `type_specific/player` `stats`, `recipes` and
//! `input`, and structure tags (`#minecraft:...`) of the location `structures`.

use composter_world::{BlockState, ItemStack};
use serde_json::{Value, json};

use crate::session::Position;

/// What the predicates ask about an entity.
#[derive(Debug, Clone)]
pub(super) struct EntityFacts {
    /// `minecraft:cow`.
    pub kind: String,
    pub position: Position,
    pub dimension: &'static str,
    pub biome: Option<String>,
    pub baby: bool,
    pub on_fire: bool,
    pub sneaking: bool,
    pub sprinting: bool,
    pub on_ground: bool,
    pub vehicle: Option<Box<EntityFacts>>,
    pub passenger: Option<Box<EntityFacts>>,
    pub mainhand: Option<ItemStack>,
    pub offhand: Option<ItemStack>,
    pub head: Option<ItemStack>,
    pub chest: Option<ItemStack>,
    pub legs: Option<ItemStack>,
    pub feet: Option<ItemStack>,
    /// The `body` armor slot of a wolf, horse or llama.
    pub body: Option<ItemStack>,
    pub stepping_on: Option<BlockState>,
    /// The saved fields of the entity (`minecraft:nbt`); only mobs carry them.
    pub nbt: Option<composter_nbt::Tag>,
    /// The data components the entity has (`minecraft:cat/variant`, ...) in their JSON form.
    pub components: Vec<(String, Value)>,
    /// `(effect id, amplifier, duration)` of the active effects.
    pub effects: Vec<(String, i32, i32)>,
    pub player: Option<Box<PlayerFacts>>,
    pub lightning: Option<LightningFacts>,
    /// Size of a slime or magma cube.
    pub cube_size: Option<i32>,
    pub raider: Option<RaiderFacts>,
    pub sheep_sheared: Option<bool>,
    pub hook_open_water: Option<bool>,
    /// `SlotsPredicate`: `(slot name, stack)` of the non-empty slots (`weapon.mainhand`,
    /// `armor.head`, `hotbar.0`, `inventory.0`, ...).
    pub slots: Vec<(String, ItemStack)>,
    /// The scoreboard team name.
    pub team: Option<String>,
    /// `getKnownMovement` in blocks per tick and the fall distance.
    pub velocity: Option<[f64; 3]>,
    pub fall_distance: f64,
    /// `tickCount`, for `periodic_tick`.
    pub age: Option<u64>,
    /// `Mob.getTarget`.
    pub targeted: Option<Box<EntityFacts>>,
}

/// What `type_specific/player` asks about a player.
#[derive(Debug, Clone)]
pub(super) struct PlayerFacts {
    /// `survival`, `creative`, `adventure` or `spectator`.
    pub gamemode: &'static str,
    pub level: i32,
    pub food: i32,
    pub saturation: f32,
    /// `(advancement id, done, obtained criteria)`.
    pub advancements: Vec<(String, bool, Vec<String>)>,
    /// The entity the player looks at (`looking_at`).
    pub looking_at: Option<Box<EntityFacts>>,
    /// Ids of the recipes the player has unlocked.
    pub recipes: Vec<String>,
    /// `(statistic type, statistic, value)` of the stats the player has counted; the others read 0.
    pub stats: Vec<(String, String, i32)>,
    /// The input flags that are known to be held (`sneak`, `sprint`).
    pub input: Vec<&'static str>,
}

/// What `type_specific/lightning` asks about a bolt.
#[derive(Debug, Clone, Default)]
pub(super) struct LightningFacts {
    pub blocks_set_on_fire: i32,
    pub entity_struck: Option<Box<EntityFacts>>,
}

/// What `type_specific/raider` asks about an illager.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RaiderFacts {
    pub has_raid: bool,
    pub is_captain: bool,
}

impl EntityFacts {
    pub(super) fn at(kind: &str, position: Position, dimension: &'static str) -> Self {
        Self {
            kind: kind.to_owned(),
            position,
            dimension,
            biome: None,
            baby: false,
            on_fire: false,
            sneaking: false,
            sprinting: false,
            on_ground: false,
            vehicle: None,
            passenger: None,
            mainhand: None,
            offhand: None,
            head: None,
            chest: None,
            legs: None,
            feet: None,
            body: None,
            stepping_on: None,
            nbt: None,
            components: Vec::new(),
            effects: Vec::new(),
            player: None,
            lightning: None,
            cube_size: None,
            raider: None,
            sheep_sheared: None,
            hook_open_water: None,
            slots: Vec::new(),
            team: None,
            velocity: None,
            fall_distance: 0.0,
            age: None,
            targeted: None,
        }
    }
}

/// The loot context of one predicate evaluation.
pub(super) struct Env<'a> {
    /// `this`: the entity a `minecraft:entity_properties` condition looks at.
    pub this: Option<&'a EntityFacts>,
    /// `ORIGIN`: the position `location_check` and the distance predicates start from.
    pub origin: [f64; 3],
    pub dimension: &'static str,
    /// `TOOL`, for `match_tool`.
    pub tool: Option<&'a ItemStack>,
    /// `BLOCK_STATE`, for `match_block`.
    pub block: Option<BlockState>,
    pub block_at: &'a dyn Fn(i32, i32, i32) -> Option<BlockState>,
    pub biome_at: &'a dyn Fn(i32, i32, i32) -> Option<String>,
    /// The ids of the structures that have a piece at a block.
    pub structures_at: &'a dyn Fn(i32, i32, i32) -> Vec<String>,
    /// The raw brightness (the larger of block and sky light) of a block.
    pub light_at: &'a dyn Fn(i32, i32, i32) -> u8,
}

fn strip(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// `MinMaxBounds`: a number (exact) or `{min, max}`.
pub(super) fn in_range(value: f64, range: &Value) -> bool {
    match range {
        Value::Number(n) => n.as_f64() == Some(value),
        Value::Object(o) => {
            o.get("min").and_then(Value::as_f64).is_none_or(|m| value >= m)
                && o.get("max").and_then(Value::as_f64).is_none_or(|m| value <= m)
        }
        _ => false,
    }
}

/// A `HolderSet` value: an id, a `#tag` or a list of ids; `matches` judges one id.
fn holder_set(spec: &Value, matches: &dyn Fn(&str) -> bool) -> bool {
    match spec {
        Value::String(s) => matches(s),
        Value::Array(list) => list.iter().any(|v| holder_set(v, matches)),
        _ => false,
    }
}

/// The components of a stack in the JSON form the data pack uses, plus the defaults a stack
/// always has (`damage`, `item_name`).
fn stack_components(stack: &ItemStack) -> serde_json::Map<String, Value> {
    let mut components = super::loot_items::to_loot(stack).components;
    components
        .entry("minecraft:damage".to_owned())
        .or_insert_with(|| json!(0));
    if !components.contains_key("minecraft:item_name")
        && let Some(name) = composter_data::items::name(stack.item)
    {
        let key = if composter_data::items::block_item(stack.item).is_some() {
            "block"
        } else {
            "item"
        };
        components.insert(
            "minecraft:item_name".to_owned(),
            json!({ "translate": format!("{key}.minecraft.{}", strip(name)) }),
        );
    }
    components
}

/// `ItemPredicate`.
pub(super) fn item_matches(pred: &Value, stack: &ItemStack) -> bool {
    let Some(map) = pred.as_object() else {
        return false;
    };
    map.iter().all(|(key, value)| match key.as_str() {
        "items" => holder_set(value, &|id| match id.strip_prefix('#') {
            Some(tag) => composter_data::tags::item_has_tag(stack.item, tag),
            None => composter_data::items::name(stack.item).is_some_and(|n| strip(n) == strip(id)),
        }),
        "count" => in_range(f64::from(stack.count), value),
        "components" => value.as_object().is_some_and(|wanted| {
            let have = stack_components(stack);
            wanted.iter().all(|(name, expected)| {
                have.get(&format!("minecraft:{}", strip(name)))
                    .is_some_and(|actual| json_equal(actual, expected))
            })
        }),
        "predicates" => value.as_object().is_some_and(|p| {
            p.iter().all(|(name, expected)| match strip(name) {
                "enchantments" => enchantments_match(expected, stack, false),
                "stored_enchantments" => enchantments_match(expected, stack, true),
                "damage" => {
                    let max = composter_data::items::max_damage(stack.item);
                    expected["damage"].is_null()
                        || in_range(f64::from(stack.damage), &expected["damage"])
                            && (expected["durability"].is_null()
                                || in_range(
                                    f64::from(max.saturating_sub(stack.damage)),
                                    &expected["durability"],
                                ))
                }
                "jukebox_playable" => composter_data::items::name(stack.item)
                    .and_then(|n| strip(n).strip_prefix("music_disc_"))
                    .is_some_and(|song| {
                        super::jukebox_songs::SONGS.iter().any(|(id, ..)| *id == song)
                    }),
                "custom_data" => stack_components(stack)
                    .get("minecraft:custom_data")
                    .is_some_and(|actual| json_subset(actual, &snbt_json(expected))),
                "potion_contents" => stack_components(stack)
                    .get("minecraft:potion_contents")
                    .and_then(|c| match c {
                        Value::Object(o) => o.get("potion").and_then(Value::as_str).map(str::to_owned),
                        Value::String(s) => Some(s.clone()),
                        _ => None,
                    })
                    .is_some_and(|potion| holder_set(expected, &|id| strip(id) == strip(&potion))),
                "trim" => stack_components(stack)
                    .get("minecraft:trim")
                    .is_some_and(|trim| {
                        expected.as_object().is_none_or(|m| {
                            m.iter().all(|(k, want)| {
                                trim.get(k).and_then(Value::as_str).is_some_and(|have| {
                                    holder_set(want, &|id| strip(id) == strip(have))
                                })
                            })
                        })
                    }),
                other => stack_components(stack).contains_key(&format!("minecraft:{other}")),
            })
        }),
        _ => false,
    })
}

/// The JSON form of an SNBT string (`custom_data` predicates are written as SNBT); an object
/// is taken as it is.
fn snbt_json(spec: &Value) -> Value {
    match spec {
        Value::String(text) => super::commands::nbt::parse_compound(text)
            .map(|c| super::loot_items::tag_to_json(&composter_nbt::Tag::Compound(c)))
            .unwrap_or(Value::Null),
        other => other.clone(),
    }
}

/// Whether `expected` is contained in `actual` (objects by key, lists by element, scalars by
/// value with numbers compared as numbers).
fn json_subset(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Object(a), Value::Object(e)) => {
            e.iter().all(|(k, v)| a.get(k).is_some_and(|x| json_subset(x, v)))
        }
        (Value::Array(a), Value::Array(e)) => e.iter().all(|v| a.iter().any(|x| json_subset(x, v))),
        _ => json_equal(actual, expected),
    }
}

/// Structural equality of two JSON values; ids compare without the `minecraft:` namespace and
/// numbers by value.
fn json_equal(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::String(a), Value::String(b)) => strip(a) == strip(b),
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| json_equal(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, v)| b.get(k).is_some_and(|other| json_equal(v, other)))
        }
        (a, b) => a == b,
    }
}

/// The `minecraft:enchantments` item sub-predicate: every listed entry is found on the stack.
fn enchantments_match(list: &Value, stack: &ItemStack, stored: bool) -> bool {
    let Some(entries) = list.as_array() else {
        return false;
    };
    let on_item: Vec<(&str, u8)> = stack
        .meta
        .as_ref()
        .map(|m| {
            let source = if stored { &m.stored_enchantments } else { &m.enchantments };
            source
                .iter()
                .filter_map(|e| {
                    composter_data::enchantments::name(u32::from(e.id)).map(|n| (strip(n), e.level))
                })
                .collect()
        })
        .unwrap_or_default();
    entries.iter().all(|entry| {
        let wanted = &entry["enchantments"];
        on_item.iter().any(|(name, level)| {
            let named = wanted.is_null() || holder_set(wanted, &|id| strip(id) == *name);
            named && (entry["levels"].is_null() || in_range(f64::from(*level), &entry["levels"]))
        })
    })
}

fn entity_type_matches(spec: &Value, kind: &str) -> bool {
    holder_set(spec, &|id| match id.strip_prefix('#') {
        Some(tag) => match strip(tag) {
            "boat" => {
                kind.ends_with("_boat") || kind.ends_with("_raft") || kind.ends_with("_chest_raft")
            }
            _ => composter_data::loot_json::entity_type_has_tag(kind, tag),
        },
        None => strip(id) == strip(kind),
    })
}

fn distance_matches(spec: &Value, origin: [f64; 3], at: Position) -> bool {
    let Some(map) = spec.as_object() else {
        return false;
    };
    let (dx, dy, dz) = (at.x - origin[0], at.y - origin[1], at.z - origin[2]);
    map.iter().all(|(key, range)| match key.as_str() {
        "x" => in_range(dx.abs(), range),
        "y" => in_range(dy.abs(), range),
        "z" => in_range(dz.abs(), range),
        "horizontal" => in_range(dx.hypot(dz), range),
        "absolute" => in_range((dx * dx + dy * dy + dz * dz).sqrt(), range),
        _ => false,
    })
}

/// `BlockPredicate`: `blocks`, `state` (property values as strings).
pub(super) fn block_matches(pred: &Value, state: BlockState) -> bool {
    let Some(map) = pred.as_object() else {
        return false;
    };
    map.iter().all(|(key, value)| match key.as_str() {
        // `match_block` is a block predicate with a condition type next to it.
        "type" | "condition" => true,
        "blocks" => holder_set(value, &|id| match id.strip_prefix('#') {
            Some(tag) => composter_data::tags::block_has_tag(state, tag),
            None => composter_data::blocks::name(state).is_some_and(|n| strip(n) == strip(id)),
        }),
        "state" => value.as_object().is_some_and(|wanted| {
            wanted.iter().all(|(name, expected)| {
                let expected = match expected {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                composter_data::blocks::properties(state).any(|(k, v)| k == name && v == expected)
            })
        }),
        _ => false,
    })
}

/// `CampfireBlock.isSmokeyPos`: a lit campfire up to five blocks below, with at most one
/// solid block between.
fn smokey(env: &Env, block: [i32; 3]) -> bool {
    let lit_campfire = |y: i32| {
        (env.block_at)(block[0], y, block[2]).is_some_and(|s| {
            composter_data::blocks::name(s).is_some_and(|n| n.ends_with("campfire"))
                && composter_data::blocks::properties(s).any(|(k, v)| k == "lit" && v == "true")
        })
    };
    for i in 1..=5 {
        let y = block[1] - i;
        if lit_campfire(y) {
            return true;
        }
        if (env.block_at)(block[0], y, block[2]).is_some_and(|s| !s.is_air()) {
            return lit_campfire(y - 1);
        }
    }
    false
}

/// `LocationPredicate` at the block `at` (the biome and block come from the world).
fn location_matches(pred: &Value, env: &Env, at: [f64; 3], dimension: &str) -> bool {
    let Some(map) = pred.as_object() else {
        return false;
    };
    let block = [at[0].floor() as i32, at[1].floor() as i32, at[2].floor() as i32];
    map.iter().all(|(key, value)| match key.as_str() {
        "position" => value.as_object().is_some_and(|p| {
            p.iter().all(|(axis, range)| match axis.as_str() {
                "x" => in_range(at[0], range),
                "y" => in_range(at[1], range),
                "z" => in_range(at[2], range),
                _ => false,
            })
        }),
        "dimension" => value.as_str().is_some_and(|d| strip(d) == strip(dimension)),
        "biomes" => {
            let biome = (env.biome_at)(block[0], block[1], block[2]);
            biome.is_some_and(|b| holder_set(value, &|id| strip(id) == strip(&b)))
        }
        "structures" => {
            let here = (env.structures_at)(block[0], block[1], block[2]);
            holder_set(value, &|id| {
                !id.starts_with('#') && here.iter().any(|s| strip(s) == strip(id))
            })
        }
        "block" => (env.block_at)(block[0], block[1], block[2])
            .is_some_and(|state| block_matches(value, state)),
        "smokey" => value.as_bool() == Some(smokey(env, block)),
        "light" => value.as_object().is_some_and(|m| {
            m.iter().all(|(k, range)| match k.as_str() {
                "light" => in_range(f64::from((env.light_at)(block[0], block[1], block[2])), range),
                _ => false,
            })
        }),
        "fluid" => (env.block_at)(block[0], block[1], block[2]).is_some_and(|state| {
            let id = composter_data::blocks::fluid_type_name(state).unwrap_or("minecraft:empty");
            value.as_object().is_some_and(|m| {
                m.iter().all(|(k, v)| match k.as_str() {
                    "fluids" => holder_set(v, &|want| match want.strip_prefix('#') {
                        Some("water") => id.ends_with("water"),
                        Some("lava") => id.ends_with("lava"),
                        Some(_) => false,
                        None => strip(want) == strip(id),
                    }),
                    "properties" => v.as_object().is_none_or(|p| p.is_empty()),
                    _ => false,
                })
            })
        }),
        "can_see_sky" => value.as_bool().is_some_and(|wanted| {
            let open = (block[1]..block[1] + 320)
                .all(|y| (env.block_at)(block[0], y, block[2]).is_none_or(|s| s.is_air()));
            open == wanted
        }),
        _ => false,
    })
}

/// A `LocationPredicate` at an exact position (the start of a movement).
pub(super) fn location_at(pred: &Value, env: &Env, at: [f64; 3]) -> bool {
    location_matches(pred, env, at, env.dimension)
}

/// `DistancePredicate.matches(from, to)`.
pub(super) fn distance_between(spec: &Value, from: [f64; 3], to: [f64; 3]) -> bool {
    distance_matches(
        spec,
        from,
        Position {
            x: to[0],
            y: to[1],
            z: to[2],
        },
    )
}

/// `NbtPredicate`: the SNBT compound is a subset of the entity's saved fields.
fn nbt_matches(spec: &Value, e: &EntityFacts) -> bool {
    let (Some(text), Some(tag)) = (spec.as_str(), e.nbt.as_ref()) else {
        return false;
    };
    super::commands::nbt::parse_compound(text)
        .is_ok_and(|pattern| super::commands::nbt::matches(&composter_nbt::Tag::Compound(pattern), tag))
}

/// `PlayerPredicate` (`minecraft:type_specific/player`).
fn player_matches(spec: &Value, env: &Env, e: &EntityFacts) -> bool {
    let (Some(map), Some(player)) = (spec.as_object(), e.player.as_deref()) else {
        return false;
    };
    map.iter().all(|(key, value)| match key.as_str() {
        "gamemode" => holder_set(value, &|mode| mode == player.gamemode),
        "level" => in_range(f64::from(player.level), value),
        "food" => value.as_object().is_some_and(|food| {
            food.iter().all(|(k, range)| match k.as_str() {
                "level" => in_range(f64::from(player.food), range),
                "saturation" => in_range(f64::from(player.saturation), range),
                _ => false,
            })
        }),
        "advancements" => value.as_object().is_some_and(|wanted| {
            wanted.iter().all(|(id, expected)| {
                let progress = player
                    .advancements
                    .iter()
                    .find(|(have, ..)| strip(have) == strip(id));
                match expected {
                    Value::Bool(done) => progress.is_some_and(|(_, d, _)| d == done),
                    Value::Object(criteria) => criteria.iter().all(|(name, flag)| {
                        let has = progress.is_some_and(|(_, _, c)| c.iter().any(|c| c == name));
                        flag.as_bool() == Some(has)
                    }),
                    _ => false,
                }
            })
        }),
        "recipes" => value.as_object().is_some_and(|wanted| {
            wanted.iter().all(|(id, flag)| {
                flag.as_bool() == Some(player.recipes.iter().any(|r| strip(r) == strip(id)))
            })
        }),
        "stats" => value.as_array().is_some_and(|entries| {
            entries.iter().all(|entry| {
                let (ty, stat) = (
                    entry["type"].as_str().map(strip),
                    entry["stat"].as_str().map(strip),
                );
                let have = player
                    .stats
                    .iter()
                    .find(|(t, s, _)| Some(strip(t)) == ty && Some(strip(s)) == stat)
                    .map_or(0, |(_, _, v)| *v);
                in_range(f64::from(have), &entry["value"])
            })
        }),
        "input" => value.as_object().is_some_and(|m| {
            m.iter().all(|(k, v)| {
                let held = match k.as_str() {
                    "sneak" => player.input.contains(&"sneak"),
                    "sprint" => player.input.contains(&"sprint"),
                    "forward" | "backward" | "left" | "right" | "jump" => false,
                    _ => return false,
                };
                v.as_bool() == Some(held)
            })
        }),
        "looking_at" => player
            .looking_at
            .as_deref()
            .is_some_and(|target| entity_matches(value, env, target)),
        _ => false,
    })
}

/// `EntityPredicate` (the `predicate` of `entity_properties`).
pub(super) fn entity_matches(pred: &Value, env: &Env, e: &EntityFacts) -> bool {
    let Some(map) = pred.as_object() else {
        return false;
    };
    map.iter().all(|(key, value)| match strip(key) {
        "entity_type" | "type" => entity_type_matches(value, &e.kind),
        "distance" => distance_matches(value, env.origin, e.position),
        "location" => location_matches(
            value,
            env,
            [e.position.x, e.position.y, e.position.z],
            e.dimension,
        ),
        "stepping_on" => value.as_object().is_some_and(|m| {
            m.iter().all(|(k, v)| match k.as_str() {
                "block" => e.stepping_on.is_some_and(|s| block_matches(v, s)),
                _ => false,
            })
        }),
        "equipment" => value.as_object().is_some_and(|slots| {
            slots.iter().all(|(slot, item)| {
                let stack = match slot.as_str() {
                    "mainhand" => &e.mainhand,
                    "offhand" => &e.offhand,
                    "head" => &e.head,
                    "chest" => &e.chest,
                    "legs" => &e.legs,
                    "feet" => &e.feet,
                    "body" => &e.body,
                    _ => return false,
                };
                stack.as_ref().is_some_and(|s| item_matches(item, s))
            })
        }),
        "flags" => value.as_object().is_some_and(|flags| {
            flags.iter().all(|(flag, wanted)| {
                let actual = match flag.as_str() {
                    "is_baby" => e.baby,
                    "is_on_fire" => e.on_fire,
                    "is_sneaking" => e.sneaking,
                    "is_sprinting" => e.sprinting,
                    "is_on_ground" => e.on_ground,
                    _ => return false,
                };
                wanted.as_bool() == Some(actual)
            })
        }),
        "vehicle" => e
            .vehicle
            .as_deref()
            .is_some_and(|v| entity_matches(value, env, v)),
        "passenger" => e
            .passenger
            .as_deref()
            .is_some_and(|p| entity_matches(value, env, p)),
        "components" => value.as_object().is_some_and(|wanted| {
            wanted.iter().all(|(name, expected)| {
                let name = format!("minecraft:{}", strip(name));
                e.components
                    .iter()
                    .any(|(have, actual)| *have == name && json_equal(actual, expected))
            })
        }),
        "nbt" => nbt_matches(value, e),
        "effects" => value.as_object().is_some_and(|wanted| {
            wanted.iter().all(|(name, spec)| {
                e.effects.iter().any(|(effect, amplifier, duration)| {
                    strip(effect) == strip(name)
                        && (spec["amplifier"].is_null() || in_range(f64::from(*amplifier), &spec["amplifier"]))
                        && (spec["duration"].is_null() || in_range(f64::from(*duration), &spec["duration"]))
                })
            })
        }),
        "slots" => value.as_object().is_some_and(|slots| {
            slots.iter().all(|(slot, item)| {
                e.slots
                    .iter()
                    .find(|(name, _)| name == slot)
                    .is_some_and(|(_, stack)| item_matches(item, stack))
            })
        }),
        "team" => value
            .as_str()
            .is_some_and(|want| e.team.as_deref() == Some(want)),
        "targeted_entity" => e
            .targeted
            .as_deref()
            .is_some_and(|t| entity_matches(value, env, t)),
        "periodic_tick" => value
            .as_i64()
            .filter(|n| *n > 0)
            .is_some_and(|n| e.age.is_some_and(|age| age % n as u64 == 0)),
        "movement" => e.velocity.is_some_and(|v| {
            value.as_object().is_some_and(|m| {
                m.iter().all(|(k, range)| match k.as_str() {
                    "x" => in_range(v[0], range),
                    "y" => in_range(v[1], range),
                    "z" => in_range(v[2], range),
                    "speed" => in_range((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt(), range),
                    "horizontal_speed" => in_range(v[0].hypot(v[2]), range),
                    "vertical_speed" => in_range(v[1].abs(), range),
                    "fall_distance" => in_range(e.fall_distance, range),
                    _ => false,
                })
            })
        }),
        "movement_affected_by" => location_matches(
            value,
            env,
            [e.position.x, e.position.y - 0.500001, e.position.z],
            e.dimension,
        ),
        "type_specific/player" => player_matches(value, env, e),
        "type_specific/lightning" => e.lightning.as_ref().is_some_and(|bolt| {
            value.as_object().is_some_and(|m| {
                m.iter().all(|(k, v)| match k.as_str() {
                    "blocks_set_on_fire" => in_range(f64::from(bolt.blocks_set_on_fire), v),
                    "entity_struck" => bolt
                        .entity_struck
                        .as_deref()
                        .is_some_and(|struck| entity_matches(v, env, struck)),
                    _ => false,
                })
            })
        }),
        "type_specific/fishing_hook" => e.hook_open_water.is_some_and(|open| {
            value.as_object().is_some_and(|m| {
                m.iter().all(|(k, v)| match k.as_str() {
                    "in_open_water" => v.as_bool() == Some(open),
                    _ => false,
                })
            })
        }),
        "type_specific/cube_mob" => e.cube_size.is_some_and(|size| {
            value.as_object().is_some_and(|m| {
                m.iter().all(|(k, v)| match k.as_str() {
                    "size" => in_range(f64::from(size), v),
                    _ => false,
                })
            })
        }),
        "type_specific/raider" => e.raider.is_some_and(|raider| {
            value.as_object().is_some_and(|m| {
                m.iter().all(|(k, v)| match k.as_str() {
                    "has_raid" => v.as_bool() == Some(raider.has_raid),
                    "is_captain" => v.as_bool() == Some(raider.is_captain),
                    _ => false,
                })
            })
        }),
        "type_specific/sheep" => e.sheep_sheared.is_some_and(|sheared| {
            value.as_object().is_some_and(|m| {
                m.iter().all(|(k, v)| match k.as_str() {
                    "sheared" => v.as_bool() == Some(sheared),
                    _ => false,
                })
            })
        }),
        _ => false,
    })
}

/// Judges a loot condition (or a list of them, which must all hold).
pub(super) fn condition_matches(cond: &Value, env: &Env) -> bool {
    match cond {
        Value::Array(list) => list.iter().all(|c| condition_matches(c, env)),
        Value::Object(map) => {
            let kind = map
                .get("type")
                .or_else(|| map.get("condition"))
                .and_then(Value::as_str)
                .map(strip)
                .unwrap_or_default();
            match kind {
                "all_of" => map["terms"]
                    .as_array()
                    .is_some_and(|t| t.iter().all(|c| condition_matches(c, env))),
                "any_of" => map["terms"]
                    .as_array()
                    .is_some_and(|t| t.iter().any(|c| condition_matches(c, env))),
                "inverted" => !condition_matches(&map["term"], env),
                "entity_properties" => {
                    map["entity"].as_str() == Some("this")
                        && env
                            .this
                            .is_some_and(|e| entity_matches(&map["predicate"], env, e))
                }
                "location_check" => {
                    let offset = |name: &str| map.get(name).and_then(Value::as_i64).unwrap_or(0) as f64;
                    let at = [
                        env.origin[0] + offset("offsetX"),
                        env.origin[1] + offset("offsetY"),
                        env.origin[2] + offset("offsetZ"),
                    ];
                    location_matches(&map["predicate"], env, at, env.dimension)
                }
                "match_tool" => env
                    .tool
                    .is_some_and(|tool| item_matches(&map["predicate"], tool)),
                "match_block" => env.block.is_some_and(|state| block_matches(cond, state)),
                _ => false,
            }
        }
        _ => false,
    }
}
