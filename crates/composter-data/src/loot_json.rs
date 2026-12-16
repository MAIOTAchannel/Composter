//! Evaluation of the vanilla loot tables of `loot_tables.json` that the block-only
//! [`crate::loot`] blobs do not cover (entities, chests, fishing, gifts, ...), and of item
//! modifiers (`/item modify`, the `modifier` of every table, pool and entry).
//!
//! The evaluator follows `LootTable`, `LootPool`, the entry containers and
//! `LootItemFunction.decorate` of 26.3: conditions and functions consume the random source in the
//! same order as vanilla (so a table rolled with the `RandomSource` seeded by `LootTableSeed`
//! gives vanilla's items, see [`fill_container`]). Stacks carry their data components in the JSON
//! shape of the data pack (`"minecraft:enchantments": {"minecraft:sharpness": 3}`), see
//! [`LootStack`].
//!
//! Supported
//! * entries: `item`, `tag` (also `expand`), `loot_table` (id, inline table, list; also
//!   `expand`), `alternatives`, `group`, `sequence`, `empty`; weight and quality (luck); `dynamic`
//!   yields nothing.
//! * number providers: constants, `uniform`, `binomial`, `add`, `sub`, `mul`, `div`, `min`,
//!   `max`, `negate`, `abs`, `floor`, `ceil`, `round`, `truncate`, `avg`, `from_int`,
//!   `from_float`, `conditional`.
//! * conditions: `all_of`, `any_of`, `inverted`, `random_chance`,
//!   `random_chance_with_enchanted_bonus`, `table_bonus`, `killed_by_player`, `survives_explosion`,
//!   `match_tool`, `match_block`, `entity_properties`, `damage_source_properties`,
//!   `location_check`, `weather_check`, `time_check`, `int_value_check`, `float_value_check`, and
//!   references to the built-in predicates (`minecraft:tool/can_silk_touch`, ...).
//! * functions: `set_count`, `limit_count`, `enchanted_count_increase`, `apply_bonus`, `discard`,
//!   `explosion_decay`, `set_damage`, `set_name`, `set_lore`, `set_enchantments`,
//!   `enchant_randomly`, `enchant_with_levels`, `set_components`, `set_potion`, `set_stew_effect`,
//!   `set_instrument`, `set_ominous_bottle_amplifier`, `toggle_tooltips`, `furnace_smelt`,
//!   `copy_components` (from the block entity), `copy_state`, `set_item`, `set_custom_data`,
//!   `set_loot_table`, `filtered`, `sequence`, `exploration_map` (through [`LootWorld::explore`]).
//!
//! Not supported (the function or condition does nothing, a condition fails): `set_attributes`,
//! `set_contents`, `modify_contents`, `copy_name`, `copy_custom_data`, `fill_player_head`,
//! `set_banner_pattern`, `set_random_dyes`, `set_random_potion`, the firework and book
//! functions, `set_custom_model_data`, `entity_scores`, `enchantment_active_check`,
//! `environment_attribute_check`, scoreboard/storage number providers, entity predicates other
//! than type, flags, vehicle, equipment, cube size and raider, and `dynamic` entries.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::loot::LootRng;

/// A stack a loot table produced. `components` use the shape of the data pack JSON; the keys carry
/// the `minecraft:` prefix.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LootStack {
    pub name: String,
    pub count: i32,
    pub components: Map<String, Value>,
}

impl LootStack {
    pub fn new(name: impl Into<String>, count: i32) -> Self {
        Self {
            name: name.into(),
            count,
            components: Map::new(),
        }
    }

    /// Level of the enchantment `name` (`minecraft:...`) on this stack, 0 when absent.
    pub fn enchantment_level(&self, name: &str) -> i32 {
        ["minecraft:enchantments", "minecraft:stored_enchantments"]
            .iter()
            .filter_map(|k| self.components.get(*k))
            .filter_map(|v| v.get(name).or_else(|| v.get("levels").and_then(|l| l.get(name))))
            .filter_map(Value::as_i64)
            .max()
            .unwrap_or(0) as i32
    }
}

/// What an entity predicate can look at.
#[derive(Debug, Clone, Default)]
pub struct EntityInfo {
    /// `minecraft:zombie`.
    pub kind: String,
    /// The `minecraft:flags` that hold (`is_on_fire`, `is_baby`, ...).
    pub flags: Vec<String>,
    pub vehicle: Option<Box<EntityInfo>>,
    /// Held and worn items by slot name (`mainhand`, `head`, ...).
    pub equipment: Vec<(String, LootStack)>,
    /// Size of a slime or magma cube.
    pub cube_size: Option<i32>,
    /// Captain of a raid.
    pub raid_captain: bool,
    /// `FishingHook.isOpenWaterFishing` of a fishing bobber; `None` for any other entity.
    pub in_open_water: Option<bool>,
}

/// The damage that killed the entity (`damage_source_properties`).
#[derive(Debug, Clone, Default)]
pub struct DamageInfo {
    /// Damage type tags (`minecraft:is_fire`, ...).
    pub tags: Vec<String>,
    pub source_entity: Option<EntityInfo>,
    pub direct_entity: Option<EntityInfo>,
}

/// A block (`BLOCK_STATE` parameter, `match_block`, `copy_state`).
#[derive(Debug, Clone, Default)]
pub struct BlockInfo {
    pub name: String,
    pub properties: Vec<(String, String)>,
}

/// What the loot depends on (`LootParams`).
#[derive(Debug, Clone, Default)]
pub struct JsonContext {
    pub killed_by_player: bool,
    /// Level of looting on the killer's weapon.
    pub looting: u8,
    /// Level of fortune on the tool.
    pub fortune: u8,
    pub silk_touch: bool,
    pub shears: bool,
    pub luck: f32,
    /// The tool (`TOOL`); its enchantments answer `table_bonus`, `apply_bonus` and `match_tool`.
    pub tool: Option<LootStack>,
    /// Enchantment levels of the killer's equipment (`minecraft:looting` -> 2), besides
    /// [`JsonContext::looting`].
    pub killer_enchantments: Vec<(String, i32)>,
    pub this_entity: Option<EntityInfo>,
    /// `attacker` / `killer`.
    pub killer: Option<EntityInfo>,
    /// `direct_attacker`.
    pub direct_killer: Option<EntityInfo>,
    pub damage: Option<DamageInfo>,
    /// `ORIGIN`.
    pub origin: Option<[f64; 3]>,
    pub dimension: Option<String>,
    pub raining: bool,
    pub thundering: bool,
    /// Ticks of the world clock (`time_check`).
    pub clock_ticks: Option<i64>,
    /// `EXPLOSION_RADIUS`.
    pub explosion_radius: Option<f32>,
    pub block: Option<BlockInfo>,
    /// Components of the block entity (`copy_components` with source `block_entity`).
    pub block_entity_components: Map<String, Value>,
}

impl JsonContext {
    fn killer_level(&self, enchantment: &str) -> i32 {
        let base = match enchantment {
            "minecraft:looting" => i32::from(self.looting),
            _ => 0,
        };
        let listed = self
            .killer_enchantments
            .iter()
            .filter(|(n, _)| n == enchantment)
            .map(|(_, l)| *l)
            .max()
            .unwrap_or(0);
        base.max(listed)
    }

    fn tool_level(&self, enchantment: &str) -> i32 {
        let base = match enchantment {
            "minecraft:fortune" => i32::from(self.fortune),
            "minecraft:silk_touch" => i32::from(self.silk_touch),
            _ => 0,
        };
        base.max(self.tool.as_ref().map_or(0, |t| t.enchantment_level(enchantment)))
    }
}

/// What the evaluator asks the world.
pub trait LootWorld {
    /// The block and its properties at the position (`location_check`).
    fn block_at(&mut self, _x: i32, _y: i32, _z: i32) -> Option<BlockInfo> {
        None
    }

    fn biome_at(&mut self, _x: i32, _y: i32, _z: i32) -> Option<String> {
        None
    }

    /// `exploration_map`: the components the stack gets (`map_id`, `map_decorations`; the item
    /// stays as it is), `None` when no structure of `destination` (id or `#tag`) is near the
    /// origin.
    fn explore(&mut self, _request: &ExploreRequest) -> Option<Map<String, Value>> {
        None
    }
}

/// A world that knows nothing.
pub struct NoWorld;

impl LootWorld for NoWorld {}

/// The arguments of `exploration_map`.
#[derive(Debug, Clone)]
pub struct ExploreRequest {
    pub origin: [f64; 3],
    pub destination: String,
    pub decoration: String,
    pub zoom: i32,
    pub search_radius: i32,
    pub skip_existing_chunks: bool,
}

fn support() -> &'static Value {
    static S: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    S.get_or_init(|| serde_json::from_str(include_str!("../data/loot_support.json")).unwrap_or(Value::Null))
}

/// A boolean field: JSON `true` or, from SNBT, a byte.
trait AsFlag {
    fn as_flag(&self) -> Option<bool>;
}

impl AsFlag for Value {
    fn as_flag(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            Value::Number(n) => n.as_i64().map(|i| i != 0),
            _ => None,
        }
    }
}

fn strip(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// The `minecraft:`-prefixed form of an id.
pub fn namespaced(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

/// The members of a `#tag` of the enchantment, instrument, entity type or damage type tags.
fn registry_tag(kind: &str, tag: &str) -> Vec<String> {
    support()[kind][strip(tag.trim_start_matches('#'))]
        .as_array()
        .map(|l| l.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// True if the entity type `kind` is in the entity type tag `tag` (`minecraft:` optional).
pub fn entity_type_has_tag(kind: &str, tag: &str) -> bool {
    let kind = namespaced(kind);
    registry_tag("entity_type_tags", tag).contains(&kind)
}

/// A holder set: an id, a `#tag`, a list; `registry` names the tag table of `loot_support.json`.
fn holder_set(v: &Value, registry: &str) -> Vec<String> {
    match v {
        Value::String(s) if s.starts_with('#') => registry_tag(registry, s),
        Value::String(s) => vec![namespaced(s)],
        Value::Array(list) => list.iter().flat_map(|e| holder_set(e, registry)).collect(),
        _ => Vec::new(),
    }
}

fn items(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(list) => list.iter().collect(),
        Value::Null => Vec::new(),
        other => vec![other],
    }
}

fn mth_floor(x: f32) -> i32 {
    x.floor() as i32
}

/// `Math.round(float)`.
fn java_round(x: f32) -> i32 {
    (x + 0.5).floor() as i32
}

/// `Mth.nextInt`.
fn next_int_in(rng: &mut dyn LootRng, min: i32, max: i32) -> i32 {
    if min >= max {
        min
    } else {
        rng.next_int((max - min + 1) as u32) as i32 + min
    }
}

fn with_prefix(key: &str) -> String {
    namespaced(key)
}

/// `LevelBasedValue.calculate`.
fn level_based(v: &Value, level: i32) -> f32 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0) as f32,
        Value::Object(_) => {
            let sub = |k: &str| level_based(&v[k], level);
            match strip(v["type"].as_str().unwrap_or("")) {
                "linear" => sub("base") + sub("per_level_above_first") * (level - 1) as f32,
                "clamped" => sub("value").clamp(
                    v["min"].as_f64().unwrap_or(f64::MIN) as f32,
                    v["max"].as_f64().unwrap_or(f64::MAX) as f32,
                ),
                "fraction" => {
                    let d = sub("denominator");
                    if d == 0.0 { 0.0 } else { sub("numerator") / d }
                }
                "levels_squared" => (level * level) as f32 + sub("added"),
                "exponent" => sub("base").powf(sub("power")),
                "lookup" => {
                    let values = v["values"].as_array();
                    match values {
                        Some(list) if level >= 1 && (level as usize) <= list.len() => {
                            list[level as usize - 1].as_f64().unwrap_or(0.0) as f32
                        }
                        _ => sub("fallback"),
                    }
                }
                "constant" => sub("value"),
                _ => 0.0,
            }
        }
        _ => 0.0,
    }
}

/// One roll of a table (`LootContext` with its random source).
struct Eval<'a> {
    ctx: &'a JsonContext,
    world: &'a mut dyn LootWorld,
    rng: &'a mut dyn LootRng,
}

/// One entry of a pool that can be drawn.
struct Choice<'v> {
    weight: i32,
    kind: ChoiceKind<'v>,
    /// Modifiers of the entries around it, innermost first.
    mods: Vec<&'v Value>,
}

enum ChoiceKind<'v> {
    Empty,
    Item(&'v str),
    /// One item of an expanded tag.
    TagItem(String),
    /// All items of an unexpanded tag.
    TagAll(Vec<String>),
    /// A nested table (an id or an inline table).
    Table(&'v Value),
    /// All tables of an unexpanded `loot_table` list.
    Tables(Vec<&'v Value>),
}

const MAX_DEPTH: u8 = 8;

impl<'a> Eval<'a> {
    // ---- number providers ----

    fn float(&mut self, v: &Value) -> f32 {
        match v {
            Value::Number(n) => n.as_f64().unwrap_or(0.0) as f32,
            Value::Object(_) => self.provider(v, false),
            _ => 0.0,
        }
    }

    fn int(&mut self, v: &Value) -> i32 {
        match v {
            Value::Number(n) => match n.as_i64() {
                Some(i) => i as i32,
                None => java_round(n.as_f64().unwrap_or(0.0) as f32),
            },
            Value::Object(_) => self.provider(v, true) as i32,
            _ => 0,
        }
    }

    /// A number provider object; integer providers return their value as `f32` exactly up to
    /// 2^24, which covers every table.
    fn provider(&mut self, v: &Value, int: bool) -> f32 {
        let ty = strip(v["type"].as_str().unwrap_or(""));
        let num = |this: &mut Self, k: &str| -> f32 {
            if int { this.int(&v[k]) as f32 } else { this.float(&v[k]) }
        };
        let r = match ty {
            "constant" => num(self, "value"),
            "uniform" => {
                if int {
                    let (min, max) = (self.int(&v["min"]), self.int(&v["max"]));
                    next_int_in(self.rng, min, max) as f32
                } else {
                    let (min, max) = (self.float(&v["min"]), self.float(&v["max"]));
                    if min >= max { min } else { self.rng.next_float() * (max - min) + min }
                }
            }
            "binomial" => {
                let n = self.int(&v["n"]);
                let p = self.float(&v["p"]);
                (0..n).filter(|_| self.rng.next_float() < p).count() as f32
            }
            "add" | "mul" => {
                let sum = ty == "add";
                let mut acc = if sum { 0.0 } else { 1.0 };
                for input in v["inputs"].as_array().into_iter().flatten() {
                    let x = if int { self.int(input) as f32 } else { self.float(input) };
                    if sum { acc += x } else { acc *= x }
                }
                acc
            }
            "sub" => num(self, "left") - num(self, "right"),
            "div" => {
                let (l, r) = (num(self, "left"), num(self, "right"));
                if int {
                    if r == 0.0 { 0.0 } else { (l as i32).wrapping_div(r as i32) as f32 }
                } else {
                    l / r
                }
            }
            "mod" => {
                let (l, r) = (num(self, "left"), num(self, "right"));
                if r == 0.0 { 0.0 } else { l % r }
            }
            "min" => num(self, "left").min(num(self, "right")),
            "max" => num(self, "left").max(num(self, "right")),
            "negate" => -num(self, "input"),
            "abs" => num(self, "input").abs(),
            "floor" => self.float(&v["input"]).floor(),
            "ceil" => self.float(&v["input"]).ceil(),
            "round" => java_round(self.float(&v["input"])) as f32,
            "truncate" => self.float(&v["input"]).trunc(),
            "avg" => (num(self, "left") + num(self, "right")) / 2.0,
            "from_int" => self.int(&v["input"]) as f32,
            "from_float" => self.float(&v["input"]).floor(),
            "conditional" => {
                let branch = if self.check(&v["condition"]) { "on_true" } else { "on_false" };
                num(self, branch)
            }
            _ => 0.0,
        };
        if int { r.trunc() } else { r }
    }

    fn range_test(&mut self, range: &Value, value: f32) -> bool {
        match range {
            Value::Object(o) if o.contains_key("min") || o.contains_key("max") => {
                let min = o.get("min").map(|m| self.float(m));
                let max = o.get("max").map(|m| self.float(m));
                min.is_none_or(|m| value >= m) && max.is_none_or(|m| value <= m)
            }
            Value::Object(_) if range.get("type").is_some() => value == self.float(range),
            Value::Object(_) => true,
            Value::Number(n) => value == n.as_f64().unwrap_or(0.0) as f32,
            _ => false,
        }
    }

    // ---- conditions ----

    fn passes(&mut self, v: &Value) -> bool {
        items(v).into_iter().all(|c| self.check(c))
    }

    fn check(&mut self, c: &Value) -> bool {
        if let Some(name) = c.as_str() {
            return self.reference(name);
        }
        if let Value::Array(list) = c {
            return list.iter().all(|t| self.check(t));
        }
        let ctx = self.ctx;
        match strip(c["type"].as_str().unwrap_or("")) {
            "survives_explosion" => match ctx.explosion_radius {
                None => true,
                Some(radius) => self.rng.next_float() <= 1.0 / radius,
            },
            "killed_by_player" => ctx.killed_by_player,
            "inverted" => !self.check(&c["term"]),
            "all_of" => {
                for t in items(&c["terms"]) {
                    if !self.check(t) {
                        return false;
                    }
                }
                true
            }
            "any_of" => {
                for t in items(&c["terms"]) {
                    if self.check(t) {
                        return true;
                    }
                }
                false
            }
            "random_chance" => {
                let p = self.float(&c["chance"]);
                self.rng.next_float() < p
            }
            "random_chance_with_enchanted_bonus" => {
                let level = ctx.killer_level(&namespaced(c["enchantment"].as_str().unwrap_or("")));
                let p = if level > 0 {
                    level_based(&c["enchanted_chance"], level)
                } else {
                    c["unenchanted_chance"].as_f64().unwrap_or(0.0) as f32
                };
                self.rng.next_float() < p
            }
            "table_bonus" => {
                let Some(chances) = c["chances"].as_array().filter(|l| !l.is_empty()) else {
                    return false;
                };
                let level = ctx.tool_level(&namespaced(c["enchantment"].as_str().unwrap_or("")));
                let p = chances[(level.max(0) as usize).min(chances.len() - 1)].as_f64().unwrap_or(0.0) as f32;
                self.rng.next_float() < p
            }
            "match_tool" => match &ctx.tool {
                None => false,
                Some(tool) => c.get("predicate").is_none_or(|p| item_matches(p, tool)),
            },
            "match_block" => ctx.block.as_ref().is_some_and(|b| block_matches(c, b)),
            "entity_properties" => {
                let target = c["entity"].as_str().unwrap_or("this");
                match self.entity(target) {
                    Some(e) => entity_matches(&c["predicate"], e),
                    // Without an entity an empty predicate still holds (the caller gave no entity).
                    None => c["predicate"].as_object().is_some_and(|p| p.is_empty()),
                }
            }
            "damage_source_properties" => match &ctx.damage {
                Some(d) => damage_matches(&c["predicate"], d),
                None => false,
            },
            "location_check" => self.location_check(c),
            "weather_check" => {
                c["raining"].as_flag().is_none_or(|r| r == ctx.raining)
                    && c["thundering"].as_flag().is_none_or(|t| t == ctx.thundering)
            }
            "time_check" => {
                let Some(mut time) = ctx.clock_ticks else {
                    return false;
                };
                if let Some(period) = c["period"].as_i64().filter(|p| *p != 0) {
                    time %= period;
                }
                self.range_test(&c["value"], time as f32)
            }
            "int_value_check" => {
                let value = self.int(&c["value"]);
                let range = if c.get("test").is_some() { &c["test"] } else { &c["range"] };
                self.range_test(range, value as f32)
            }
            "float_value_check" => {
                let value = self.float(&c["value"]);
                let range = if c.get("test").is_some() { &c["test"] } else { &c["range"] };
                self.range_test(range, value)
            }
            _ => false,
        }
    }

    /// A condition given by name: a built-in predicate.
    fn reference(&mut self, name: &str) -> bool {
        match strip(name) {
            "tool/can_silk_touch" => self.ctx.tool_level("minecraft:silk_touch") > 0,
            "tool/can_shear" => {
                self.ctx.shears || self.ctx.tool.as_ref().is_some_and(|t| t.name == "minecraft:shears")
            }
            other => match support()["predicates"].get(other) {
                Some(p) => {
                    let p = p.clone();
                    self.check(&p)
                }
                None => false,
            },
        }
    }

    fn entity(&self, target: &str) -> Option<&'a EntityInfo> {
        let ctx = self.ctx;
        match target {
            "this" => ctx.this_entity.as_ref(),
            "attacker" | "killer" | "attacking_entity" => ctx.killer.as_ref(),
            "direct_attacker" | "direct_killer" | "direct_attacking_entity" => ctx.direct_killer.as_ref(),
            "attacking_player" | "last_damage_player" => ctx
                .killer
                .as_ref()
                .filter(|k| k.kind == "minecraft:player" && ctx.killed_by_player),
            _ => None,
        }
    }

    fn location_check(&mut self, c: &Value) -> bool {
        let Some(origin) = self.ctx.origin else {
            return false;
        };
        let Some(predicate) = c.get("predicate").filter(|p| p.is_object()) else {
            return true;
        };
        let offset = |k: &str| c[k].as_i64().unwrap_or(0);
        let (x, y, z) = (
            (origin[0] + offset("offsetX") as f64).floor() as i32,
            (origin[1] + offset("offsetY") as f64).floor() as i32,
            (origin[2] + offset("offsetZ") as f64).floor() as i32,
        );
        for (key, value) in predicate.as_object().into_iter().flatten() {
            let ok = match key.as_str() {
                "biomes" => self
                    .world
                    .biome_at(x, y, z)
                    .is_some_and(|b| holder_set(value, "biome_tags").contains(&b)),
                "dimension" => self
                    .ctx
                    .dimension
                    .as_deref()
                    .is_some_and(|d| namespaced(d) == namespaced(value.as_str().unwrap_or(""))),
                "block" => self.world.block_at(x, y, z).is_some_and(|b| block_matches(value, &b)),
                _ => value.as_object().is_some_and(Map::is_empty),
            };
            if !ok {
                return false;
            }
        }
        true
    }

    // ---- tables ----

    fn run_table<'v>(
        &mut self,
        table: &'v Value,
        layers: &mut Vec<&'v Value>,
        out: &mut Vec<LootStack>,
        depth: u8,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        let Some(pools) = table["pools"].as_array() else {
            return;
        };
        let mark = layers.len();
        layers.push(&table["modifier"]);
        for pool in pools {
            self.run_pool(pool, layers, out, depth);
        }
        layers.truncate(mark);
    }

    fn run_pool<'v>(&mut self, pool: &'v Value, layers: &mut Vec<&'v Value>, out: &mut Vec<LootStack>, depth: u8) {
        if !self.passes(&pool["condition"]) {
            return;
        }
        let mark = layers.len();
        layers.push(&pool["modifier"]);
        let luck = self.ctx.luck;
        let rolls = self.int(&pool["rolls"]) + mth_floor(self.float(&pool["bonus_rolls"]) * luck);
        for _ in 0..rolls.max(0) {
            let mut choices: Vec<Choice<'v>> = Vec::new();
            for entry in pool["entries"].as_array().into_iter().flatten() {
                self.expand(entry, &mut choices);
            }
            let total: i32 = choices.iter().map(|c| c.weight).sum();
            if choices.is_empty() || total == 0 {
                continue;
            }
            let pick = if choices.len() == 1 {
                0
            } else {
                let mut index = self.rng.next_int(total as u32) as i32;
                let mut found = choices.len() - 1;
                for (i, c) in choices.iter().enumerate() {
                    index -= c.weight;
                    if index < 0 {
                        found = i;
                        break;
                    }
                }
                found
            };
            let choice = choices.swap_remove(pick);
            self.create(choice, layers, out, depth);
        }
        layers.truncate(mark);
    }

    /// `LootPoolEntryContainer.expand`: the weighted choices of `entry`; false when the entry did
    /// not apply (its condition failed, or an `alternatives` found nothing).
    fn expand<'v>(&mut self, entry: &'v Value, out: &mut Vec<Choice<'v>>) -> bool {
        if !self.passes(&entry["condition"]) {
            return false;
        }
        let start = out.len();
        let luck = self.ctx.luck;
        let weight = |entry: &Value| -> i32 {
            let w = entry["weight"].as_i64().unwrap_or(1) as f32;
            let q = entry["quality"].as_i64().unwrap_or(0) as f32;
            mth_floor(w + q * luck).max(0)
        };
        let leaf = |out: &mut Vec<Choice<'v>>, kind: ChoiceKind<'v>| {
            let w = weight(entry);
            if w > 0 {
                out.push(Choice {
                    weight: w,
                    kind,
                    mods: Vec::new(),
                });
            }
        };
        let applied = match strip(entry["type"].as_str().unwrap_or("")) {
            "alternatives" => {
                let mut ok = false;
                for child in entry["children"].as_array().into_iter().flatten() {
                    if self.expand(child, out) {
                        ok = true;
                        break;
                    }
                }
                ok
            }
            "group" => {
                for child in entry["children"].as_array().into_iter().flatten() {
                    self.expand(child, out);
                }
                true
            }
            "sequence" => {
                let mut ok = true;
                for child in entry["children"].as_array().into_iter().flatten() {
                    if !self.expand(child, out) {
                        ok = false;
                        break;
                    }
                }
                ok
            }
            "empty" => {
                leaf(out, ChoiceKind::Empty);
                true
            }
            "item" => {
                match entry["name"].as_str() {
                    Some(name) => leaf(out, ChoiceKind::Item(name)),
                    None => return false,
                }
                true
            }
            "tag" => {
                let members = tag_items(&entry["items"]);
                if entry["expand"].as_flag() == Some(true) {
                    for m in members {
                        leaf(out, ChoiceKind::TagItem(m));
                    }
                } else {
                    leaf(out, ChoiceKind::TagAll(members));
                }
                true
            }
            "loot_table" => {
                let tables: Vec<&'v Value> = table_refs(&entry["value"]);
                if entry["expand"].as_flag() == Some(true) {
                    for t in tables {
                        leaf(out, ChoiceKind::Table(t));
                    }
                } else if tables.len() == 1 {
                    leaf(out, ChoiceKind::Table(tables[0]));
                } else {
                    leaf(out, ChoiceKind::Tables(tables));
                }
                true
            }
            "dynamic" => {
                leaf(out, ChoiceKind::Empty);
                true
            }
            _ => false,
        };
        if !entry["modifier"].is_null() {
            for c in out.iter_mut().skip(start) {
                c.mods.push(&entry["modifier"]);
            }
        }
        applied
    }

    /// `LootPoolEntry.createItemStack` with the modifiers around the entry applied.
    fn create<'v>(&mut self, choice: Choice<'v>, layers: &mut Vec<&'v Value>, out: &mut Vec<LootStack>, depth: u8) {
        let mark = layers.len();
        layers.extend(choice.mods.iter().rev().copied());
        match choice.kind {
            ChoiceKind::Empty => {}
            ChoiceKind::Item(name) => self.emit(LootStack::new(name, 1), layers, out),
            ChoiceKind::TagItem(name) => self.emit(LootStack::new(name, 1), layers, out),
            ChoiceKind::TagAll(names) => {
                for name in names {
                    self.emit(LootStack::new(name, 1), layers, out);
                }
            }
            ChoiceKind::Table(table) => self.nested(table, layers, out, depth),
            ChoiceKind::Tables(tables) => {
                for table in tables {
                    self.nested(table, layers, out, depth);
                }
            }
        }
        layers.truncate(mark);
    }

    fn nested<'v>(&mut self, table: &'v Value, layers: &mut Vec<&'v Value>, out: &mut Vec<LootStack>, depth: u8) {
        match table {
            Value::String(id) => {
                if let Some(t) = crate::datapack::loot_table(id) {
                    self.run_table(t, layers, out, depth + 1);
                }
            }
            Value::Object(_) => self.run_table(table, layers, out, depth + 1),
            _ => {}
        }
    }

    /// `LootItemFunction.decorate`: the stack passes the modifiers, innermost first.
    fn emit(&mut self, mut stack: LootStack, layers: &[&Value], out: &mut Vec<LootStack>) {
        for modifier in layers.iter().rev() {
            self.apply(modifier, &mut stack);
        }
        out.push(stack);
    }

    // ---- functions ----

    /// Applies the functions of `modifier` (an object or a list) to one stack.
    fn apply(&mut self, modifier: &Value, stack: &mut LootStack) {
        for function in items(modifier) {
            if stack.count <= 0 && stack.name.is_empty() {
                return;
            }
            self.function(function, stack);
        }
    }

    fn function(&mut self, f: &Value, stack: &mut LootStack) {
        if !self.passes(&f["condition"]) {
            return;
        }
        let ctx = self.ctx;
        match strip(f["type"].as_str().unwrap_or("")) {
            "set_count" => {
                let n = self.int(&f["count"]);
                stack.count = if f["add"].as_flag() == Some(true) { stack.count + n } else { n };
            }
            "limit_count" => {
                let limit = &f["limit"];
                let (min, max) = match limit {
                    Value::Number(_) => {
                        let n = self.int(limit);
                        (Some(n), Some(n))
                    }
                    _ => (
                        limit.get("min").map(|m| self.int(m)),
                        limit.get("max").map(|m| self.int(m)),
                    ),
                };
                if let Some(min) = min {
                    stack.count = stack.count.max(min);
                }
                if let Some(max) = max {
                    stack.count = stack.count.min(max);
                }
            }
            "enchanted_count_increase" => {
                let level = ctx.killer_level(&namespaced(f["enchantment"].as_str().unwrap_or("")));
                if level > 0 {
                    let add = level as f32 * self.float(&f["count"]);
                    stack.count += java_round(add);
                    if let Some(limit) = f["limit"].as_i64().filter(|l| *l > 0) {
                        stack.count = stack.count.min(limit as i32);
                    }
                }
            }
            "apply_bonus" => {
                // Without a `TOOL` parameter the function does nothing.
                if ctx.tool.is_none() && ctx.fortune == 0 && !ctx.silk_touch {
                    return;
                }
                let level = ctx.tool_level(&namespaced(f["enchantment"].as_str().unwrap_or("")));
                let params = &f["parameters"];
                match strip(f["formula"].as_str().unwrap_or("")) {
                    "ore_drops" => {
                        if level > 0 {
                            let bonus = (self.rng.next_int((level + 2) as u32) as i32 - 1).max(0);
                            stack.count *= bonus + 1;
                        }
                    }
                    "uniform_bonus_count" => {
                        let per = params["bonusMultiplier"].as_i64().unwrap_or(1) as i32;
                        stack.count += self.rng.next_int((level * per + 1) as u32) as i32;
                    }
                    "binomial_with_bonus_count" => {
                        let extra = params["extra"].as_i64().unwrap_or(0) as i32;
                        let p = params["probability"].as_f64().unwrap_or(0.5) as f32;
                        for _ in 0..level + extra {
                            if self.rng.next_float() < p {
                                stack.count += 1;
                            }
                        }
                    }
                    _ => {}
                }
            }
            "discard" => {
                stack.count = 0;
                stack.name.clear();
                stack.components.clear();
            }
            "explosion_decay" => {
                if let Some(radius) = ctx.explosion_radius {
                    let p = 1.0 / radius;
                    let mut kept = 0;
                    for _ in 0..stack.count {
                        if self.rng.next_float() <= p {
                            kept += 1;
                        }
                    }
                    stack.count = kept;
                }
            }
            "set_damage" => {
                let max = i32::from(crate::item_data::max_damage(item_id(&stack.name)));
                let unbreakable = stack.components.contains_key("minecraft:unbreakable");
                if max > 0 && !unbreakable {
                    let current = stack.components.get("minecraft:damage").and_then(Value::as_i64).unwrap_or(0) as f32;
                    let base = if f["add"].as_flag() == Some(true) { 1.0 - current / max as f32 } else { 0.0 };
                    let pct = 1.0 - (self.float(&f["damage"]) + base).clamp(0.0, 1.0);
                    let damage = mth_floor(pct * max as f32).clamp(0, max);
                    stack.components.insert("minecraft:damage".into(), json!(damage));
                }
            }
            "set_name" => {
                if let Some(name) = f.get("name") {
                    let key = if f["target"].as_str() == Some("item_name") { "minecraft:item_name" } else { "minecraft:custom_name" };
                    stack.components.insert(key.into(), name.clone());
                }
            }
            "set_lore" => {
                let lines: Vec<Value> = f["lore"].as_array().cloned().unwrap_or_default();
                let old: Vec<Value> = stack
                    .components
                    .get("minecraft:lore")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if let Some(new) = list_operation(f, old, lines, 256) {
                    stack.components.insert("minecraft:lore".into(), Value::Array(new));
                }
            }
            "set_enchantments" => {
                if stack.name == "minecraft:book" {
                    stack.name = "minecraft:enchanted_book".into();
                }
                let add = f["add"].as_flag() == Some(true);
                for (name, provider) in f["enchantments"].as_object().into_iter().flatten() {
                    let name = namespaced(name);
                    let level = self.int(provider);
                    let current = stack.enchantment_level_of_kind(&name);
                    let level = if add { current + level } else { level };
                    stack.set_enchantment(&name, level.clamp(0, 255));
                }
            }
            "enchant_randomly" => {
                let book = stack.name == "minecraft:book";
                let only_compatible = f["only_compatible"].as_flag().unwrap_or(true);
                let options = options_of(f.get("options"));
                let item = item_id(&stack.name);
                let candidates: Vec<(String, u32)> = options
                    .into_iter()
                    .filter_map(|n| crate::enchantments::id(&n).map(|id| (n, id)))
                    .filter(|(_, id)| {
                        book || !only_compatible
                            || crate::enchantments::rules(*id).is_some_and(|r| r.supports(item))
                    })
                    .collect();
                if candidates.is_empty() {
                    return;
                }
                let (name, id) = candidates[self.rng.next_int(candidates.len() as u32) as usize].clone();
                let max = i32::from(crate::enchantments::max_level(id).unwrap_or(1));
                let level = next_int_in(self.rng, 1, max);
                if book {
                    stack.name = "minecraft:enchanted_book".into();
                }
                stack.set_enchantment(&name, level);
            }
            "enchant_with_levels" => {
                let cost = self.int(&f["levels"]);
                let options = options_of(f.get("options"));
                let book = stack.name == "minecraft:book";
                let chosen = select_enchantments(self.rng, item_id(&stack.name), book, cost, &options);
                if book {
                    stack.name = "minecraft:enchanted_book".into();
                }
                for (name, level) in chosen {
                    stack.set_enchantment(&name, level);
                }
            }
            "set_components" => {
                for (key, value) in f["components"].as_object().into_iter().flatten() {
                    match key.strip_prefix('!') {
                        Some(removed) => {
                            stack.components.remove(&with_prefix(removed));
                        }
                        None => {
                            stack.components.insert(with_prefix(key), value.clone());
                        }
                    }
                }
            }
            "set_potion" => {
                if let Some(id) = f["id"].as_str() {
                    let entry = stack
                        .components
                        .entry("minecraft:potion_contents".to_owned())
                        .or_insert_with(|| json!({}));
                    if !entry.is_object() {
                        *entry = json!({});
                    }
                    entry["potion"] = json!(namespaced(id));
                }
            }
            "set_stew_effect" => {
                let effects = f["effects"].as_array();
                if stack.name == "minecraft:suspicious_stew"
                    && let Some(effects) = effects.filter(|e| !e.is_empty())
                {
                    let entry = &effects[self.rng.next_int(effects.len() as u32) as usize];
                    let id = namespaced(entry["type"].as_str().unwrap_or(""));
                    let mut duration = self.int(&entry["duration"]);
                    if !matches!(strip(&id), "instant_health" | "instant_damage" | "saturation") {
                        duration = duration.saturating_mul(20);
                    }
                    let list = stack
                        .components
                        .entry("minecraft:suspicious_stew_effects".to_owned())
                        .or_insert_with(|| json!([]));
                    if let Some(list) = list.as_array_mut() {
                        list.push(json!({"id": id, "duration": duration}));
                    }
                }
            }
            "set_instrument" => {
                let options = holder_set(&f["options"], "instrument_tags");
                if !options.is_empty() {
                    let pick = options[self.rng.next_int(options.len() as u32) as usize].clone();
                    stack.components.insert("minecraft:instrument".into(), json!(pick));
                }
            }
            "set_ominous_bottle_amplifier" => {
                let amplifier = self.int(&f["amplifier"]).clamp(0, 4);
                stack
                    .components
                    .insert("minecraft:ominous_bottle_amplifier".into(), json!(amplifier));
            }
            "toggle_tooltips" => {
                let display = stack
                    .components
                    .entry("minecraft:tooltip_display".to_owned())
                    .or_insert_with(|| json!({}));
                let mut hidden: Vec<Value> = display
                    .get("hidden_components")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for (key, shown) in f["toggles"].as_object().into_iter().flatten() {
                    let key = json!(namespaced(key));
                    hidden.retain(|h| *h != key);
                    if shown.as_flag() != Some(true) {
                        hidden.push(key);
                    }
                }
                if !display.is_object() {
                    *display = json!({});
                }
                display["hidden_components"] = Value::Array(hidden);
            }
            "furnace_smelt" => {
                let item = item_id(&stack.name);
                if let Some(recipe) = crate::recipes::find_cooking(crate::recipes::CookingKind::Smelting, item)
                    && stack.count > 0
                    && let Some(name) = crate::items::name(recipe.result_item)
                {
                    let per = if f["use_input_count"].as_flag().unwrap_or(true) { stack.count } else { 1 };
                    let count = per * i32::from(recipe.result_count);
                    let max = i32::from(crate::items::max_stack_size(recipe.result_item).max(1));
                    *stack = LootStack::new(name, count.min(max));
                }
            }
            "copy_components" => {
                if f["source"].as_str() == Some("block_entity") {
                    let include = f["include"].as_array().map(|l| l.iter().filter_map(Value::as_str).map(namespaced).collect::<Vec<_>>());
                    let exclude: Vec<String> = f["exclude"]
                        .as_array()
                        .map(|l| l.iter().filter_map(Value::as_str).map(namespaced).collect())
                        .unwrap_or_default();
                    for (key, value) in &ctx.block_entity_components {
                        if include.as_ref().is_none_or(|i| i.contains(key)) && !exclude.contains(key) {
                            stack.components.insert(key.clone(), value.clone());
                        }
                    }
                }
            }
            "copy_state" => {
                if let Some(block) = &ctx.block {
                    let wanted: Vec<&str> = f["properties"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                    let entry = stack
                        .components
                        .entry("minecraft:block_state".to_owned())
                        .or_insert_with(|| json!({}));
                    for (name, value) in &block.properties {
                        if wanted.contains(&name.as_str()) {
                            entry[name] = json!(value);
                        }
                    }
                }
            }
            "set_item" => {
                if let Some(item) = f["item"].as_str() {
                    stack.name = namespaced(item);
                }
            }
            "set_custom_data" => {
                if let Some(tag) = f.get("tag") {
                    let entry = stack
                        .components
                        .entry("minecraft:custom_data".to_owned())
                        .or_insert_with(|| json!({}));
                    merge(entry, tag);
                }
            }
            "set_loot_table" => {
                if let Some(name) = f["name"].as_str() {
                    let seed = f["seed"].as_i64().unwrap_or(0);
                    stack
                        .components
                        .insert("minecraft:container_loot".into(), json!({"loot_table": namespaced(name), "seed": seed}));
                }
            }
            "filtered" => {
                let branch = if item_matches(&f["item_filter"], stack) { "on_pass" } else { "on_fail" };
                if let Some(modifier) = f.get(branch) {
                    let modifier = modifier.clone();
                    self.apply(&modifier, stack);
                }
            }
            "sequence" => {
                let functions = f["functions"].clone();
                self.apply(&functions, stack);
            }
            "exploration_map" => {
                let Some(origin) = ctx.origin else {
                    return;
                };
                let request = ExploreRequest {
                    origin,
                    destination: f["destination"].as_str().unwrap_or("minecraft:on_treasure_maps").to_owned(),
                    decoration: f["decoration"].as_str().unwrap_or("minecraft:mansion").to_owned(),
                    zoom: f["zoom"].as_i64().unwrap_or(2) as i32,
                    search_radius: f["search_radius"].as_i64().unwrap_or(50) as i32,
                    skip_existing_chunks: f["skip_existing_chunks"].as_flag().unwrap_or(true),
                };
                if let Some(components) = self.world.explore(&request) {
                    stack.components.extend(components);
                }
            }
            _ => {}
        }
    }
}

impl LootStack {
    fn component_key(&self) -> &'static str {
        if self.name == "minecraft:enchanted_book" {
            "minecraft:stored_enchantments"
        } else {
            "minecraft:enchantments"
        }
    }

    fn enchantment_level_of_kind(&self, name: &str) -> i32 {
        self.components
            .get(self.component_key())
            .and_then(|v| v.get(name))
            .and_then(Value::as_i64)
            .unwrap_or(0) as i32
    }

    /// `ItemEnchantments.Mutable.set`: level 0 removes.
    fn set_enchantment(&mut self, name: &str, level: i32) {
        let key = self.component_key();
        let entry = self.components.entry(key.to_owned()).or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        if level <= 0 {
            entry.as_object_mut().map(|o| o.remove(name));
        } else {
            entry[name] = json!(level);
        }
    }
}

fn item_id(name: &str) -> u32 {
    crate::items::id(name).unwrap_or(0)
}

fn merge(target: &mut Value, patch: &Value) {
    match (target.as_object_mut(), patch.as_object()) {
        (Some(t), Some(p)) => {
            for (k, v) in p {
                match t.get_mut(k) {
                    Some(existing) if existing.is_object() && v.is_object() => merge(existing, v),
                    _ => {
                        t.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        _ => *target = patch.clone(),
    }
}

fn tag_items(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) if s.starts_with('#') => crate::tags::item_tag(s)
            .map(|ids| ids.iter().filter_map(|i| crate::items::name(u32::from(*i))).map(str::to_owned).collect())
            .unwrap_or_default(),
        Value::String(s) => vec![namespaced(s)],
        Value::Array(list) => list.iter().flat_map(tag_items).collect(),
        _ => Vec::new(),
    }
}

fn table_refs(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(list) => list.iter().collect(),
        Value::Null => Vec::new(),
        other => vec![other],
    }
}

/// `options` of the enchanting functions: the listed enchantments in tag order, or every
/// enchantment of the registry.
fn options_of(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(v) => holder_set(v, "enchantment_tags"),
        None => (0..crate::enchantments::COUNT)
            .filter_map(crate::enchantments::name)
            .map(str::to_owned)
            .collect(),
    }
}

/// `EnchantmentHelper.selectEnchantment` over `options` for an item.
fn select_enchantments(
    rng: &mut dyn LootRng,
    item: u32,
    book: bool,
    cost: i32,
    options: &[String],
) -> Vec<(String, i32)> {
    let enchantability = i32::from(crate::enchantments::enchantability(item));
    if enchantability == 0 {
        return Vec::new();
    }
    let mut cost = cost
        + 1
        + rng.next_int((enchantability / 4 + 1) as u32) as i32
        + rng.next_int((enchantability / 4 + 1) as u32) as i32;
    let span = (rng.next_float() + rng.next_float() - 1.0) * 0.15;
    cost = java_round(cost as f32 + cost as f32 * span).max(1);
    let mut available: Vec<(u32, i32)> = Vec::new();
    for name in options {
        let Some(id) = crate::enchantments::id(name) else { continue };
        let Some(rules) = crate::enchantments::rules(id) else { continue };
        if !(rules.is_primary(item) || book) {
            continue;
        }
        let max = i32::from(crate::enchantments::max_level(id).unwrap_or(1));
        for level in (1..=max).rev() {
            if cost >= rules.min_cost_at(level) && cost <= rules.max_cost_at(level) {
                available.push((id, level));
                break;
            }
        }
    }
    let pick = |rng: &mut dyn LootRng, list: &[(u32, i32)]| -> Option<(u32, i32)> {
        let weight = |id: u32| crate::enchantments::rules(id).map_or(0, |r| i32::from(r.weight));
        let total: i32 = list.iter().map(|(id, _)| weight(*id)).sum();
        if total <= 0 {
            return None;
        }
        let mut selection = rng.next_int(total as u32) as i32;
        for &(id, level) in list {
            selection -= weight(id);
            if selection < 0 {
                return Some((id, level));
            }
        }
        None
    };
    let mut results: Vec<(u32, i32)> = Vec::new();
    if !available.is_empty() {
        results.extend(pick(rng, &available));
        while rng.next_int(50) as i32 <= cost {
            if let Some(&(last, _)) = results.last() {
                available.retain(|&(id, _)| crate::enchantments::compatible(last, id));
            }
            if available.is_empty() {
                break;
            }
            results.extend(pick(rng, &available));
            cost /= 2;
        }
    }
    results
        .into_iter()
        .filter_map(|(id, level)| Some((crate::enchantments::name(id)?.to_owned(), level)))
        .collect()
}

/// `ListOperation.apply` for the `mode` fields of `f`.
fn list_operation(f: &Value, original: Vec<Value>, replacement: Vec<Value>, max: usize) -> Option<Vec<Value>> {
    let offset = f["offset"].as_u64().unwrap_or(0) as usize;
    let result = match strip(f["mode"].as_str().unwrap_or("append")) {
        "replace_all" => replacement,
        "insert" => {
            if offset > original.len() {
                return None;
            }
            let mut v = original[..offset].to_vec();
            v.extend(replacement);
            v.extend_from_slice(&original[offset..]);
            v
        }
        "replace_section" => {
            if offset > original.len() {
                return None;
            }
            let size = f["size"].as_u64().map_or(replacement.len(), |s| s as usize);
            let mut v = original[..offset].to_vec();
            let resume = (offset + size).min(original.len());
            v.extend(replacement);
            v.extend_from_slice(&original[resume..]);
            v
        }
        _ => {
            let mut v = original;
            v.extend(replacement);
            v
        }
    };
    (result.len() <= max).then_some(result)
}

// ---- predicates ----

fn count_in(range: &Value, n: i32) -> bool {
    match range {
        Value::Number(x) => x.as_i64() == Some(i64::from(n)),
        Value::Object(o) => {
            o.get("min").and_then(Value::as_f64).is_none_or(|m| f64::from(n) >= m)
                && o.get("max").and_then(Value::as_f64).is_none_or(|m| f64::from(n) <= m)
        }
        _ => true,
    }
}

/// `ItemPredicate.test`.
pub fn item_matches(pred: &Value, stack: &LootStack) -> bool {
    let Some(map) = pred.as_object() else {
        return true;
    };
    for (key, value) in map {
        let ok = match key.as_str() {
            "items" => holder_items(value).contains(&stack.name),
            "count" => count_in(value, stack.count),
            "components" => value
                .as_object()
                .into_iter()
                .flatten()
                .all(|(k, v)| stack.components.get(&namespaced(k)) == Some(v)),
            "predicates" => value.as_object().into_iter().flatten().all(|(k, v)| component_predicate(k, v, stack)),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn holder_items(v: &Value) -> Vec<String> {
    tag_items(v)
}

fn component_predicate(key: &str, v: &Value, stack: &LootStack) -> bool {
    let key = namespaced(key);
    match key.as_str() {
        "minecraft:enchantments" | "minecraft:stored_enchantments" => {
            let have = stack.components.get(&key);
            items(v).into_iter().all(|want| {
                let names = holder_set(&want["enchantments"], "enchantment_tags");
                names.iter().any(|n| {
                    let level = have
                        .and_then(|h| h.get(n))
                        .and_then(Value::as_i64)
                        .unwrap_or(0) as i32;
                    level > 0 && want.get("levels").is_none_or(|l| count_in(l, level))
                })
            })
        }
        "minecraft:damage" => {
            let damage = stack.components.get("minecraft:damage").and_then(Value::as_i64).unwrap_or(0) as i32;
            let max = i32::from(crate::item_data::max_damage(item_id(&stack.name)));
            v.get("damage").is_none_or(|r| count_in(r, damage)) && v.get("durability").is_none_or(|r| count_in(r, max - damage))
        }
        _ => stack.components.contains_key(&key),
    }
}

fn block_matches(c: &Value, block: &BlockInfo) -> bool {
    if let Some(blocks) = c.get("blocks") {
        let names: Vec<String> = match blocks {
            Value::String(s) if s.starts_with('#') => crate::tags::block_tag(s)
                .map(|ids| ids.iter().filter_map(|i| crate::blocks::block_name(*i)).map(str::to_owned).collect())
                .unwrap_or_default(),
            other => holder_set(other, ""),
        };
        if !names.contains(&block.name) {
            return false;
        }
    }
    for (prop, want) in c["state"].as_object().into_iter().flatten() {
        let Some((_, have)) = block.properties.iter().find(|(n, _)| n == prop) else {
            return false;
        };
        let ok = match want {
            Value::String(s) => s == have,
            Value::Bool(b) => have == &b.to_string(),
            Value::Number(n) => have.parse::<f64>().ok() == n.as_f64(),
            Value::Object(o) => {
                let n = have.parse::<f64>().ok();
                let bound = |k: &str| o.get(k).and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse().ok())));
                match n {
                    Some(n) => bound("min").is_none_or(|m| n >= m) && bound("max").is_none_or(|m| n <= m),
                    None => o.get("min").and_then(Value::as_str) <= Some(have.as_str()) && o.get("max").and_then(Value::as_str) >= Some(have.as_str()),
                }
            }
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn entity_matches(pred: &Value, e: &EntityInfo) -> bool {
    let Some(map) = pred.as_object() else {
        return true;
    };
    for (key, value) in map {
        let ok = match key.as_str() {
            "minecraft:entity_type" => holder_set(value, "entity_type_tags").contains(&e.kind),
            "minecraft:flags" => value
                .as_object()
                .into_iter()
                .flatten()
                .all(|(flag, want)| e.flags.iter().any(|f| f == flag) == want.as_flag().unwrap_or(true)),
            "minecraft:vehicle" => e.vehicle.as_ref().is_some_and(|v| entity_matches(value, v)),
            "minecraft:equipment" => value.as_object().into_iter().flatten().all(|(slot, want)| {
                e.equipment
                    .iter()
                    .find(|(s, _)| s == slot)
                    .is_some_and(|(_, stack)| item_matches(want, stack))
            }),
            "minecraft:type_specific/cube_mob" => {
                e.cube_size.is_some_and(|s| value.get("size").is_none_or(|r| count_in(r, s)))
            }
            "minecraft:type_specific/fishing_hook" => match (e.in_open_water, value["in_open_water"].as_flag()) {
                (Some(open), Some(want)) => open == want,
                (Some(_), None) => true,
                (None, _) => false,
            },
            "minecraft:type_specific/raider" => {
                value["is_captain"].as_flag().is_none_or(|c| c == e.raid_captain)
            }
            _ => value.as_object().is_some_and(Map::is_empty),
        };
        if !ok {
            return false;
        }
    }
    true
}

fn damage_matches(pred: &Value, d: &DamageInfo) -> bool {
    let Some(map) = pred.as_object() else {
        return true;
    };
    for (key, value) in map {
        let ok = match key.as_str() {
            "tags" => items(value).into_iter().all(|t| {
                let id = namespaced(t["id"].as_str().unwrap_or("").trim_start_matches('#'));
                d.tags.contains(&id) == t["expected"].as_flag().unwrap_or(true)
            }),
            "source_entity" => d.source_entity.as_ref().is_some_and(|e| entity_matches(value, e)),
            "direct_entity" => d.direct_entity.as_ref().is_some_and(|e| entity_matches(value, e)),
            _ => value.as_object().is_some_and(Map::is_empty),
        };
        if !ok {
            return false;
        }
    }
    true
}

// ---- entry points ----

/// Splits stacks over the stack size and drops empty ones (`LootTable.createStackSplitter`).
fn finish(raw: Vec<LootStack>) -> Vec<LootStack> {
    let mut out = Vec::new();
    for stack in raw {
        if stack.count <= 0 || stack.name.is_empty() {
            continue;
        }
        let max = i32::from(crate::items::max_stack_size(item_id(&stack.name)).max(1));
        if stack.count <= max {
            out.push(stack);
            continue;
        }
        let mut left = stack.count;
        while left > 0 {
            let n = left.min(max);
            left -= n;
            out.push(LootStack {
                count: n,
                ..stack.clone()
            });
        }
    }
    out
}

/// Rolls a table (`LootTable.getRandomItems`): the stacks, split at the stack size. `None` for
/// an unknown table.
pub fn roll_table(
    id: &str,
    ctx: &JsonContext,
    world: &mut dyn LootWorld,
    rng: &mut dyn LootRng,
) -> Option<Vec<LootStack>> {
    let table = crate::datapack::loot_table(id)?;
    Some(roll_value(table, ctx, world, rng))
}

/// Rolls an inline table.
pub fn roll_value(
    table: &Value,
    ctx: &JsonContext,
    world: &mut dyn LootWorld,
    rng: &mut dyn LootRng,
) -> Vec<LootStack> {
    let mut eval = Eval { ctx, world, rng };
    let mut raw = Vec::new();
    eval.run_table(table, &mut Vec::new(), &mut raw, 0);
    finish(raw)
}

/// Rolls a table to `(item name, count)` pairs, without components, in a context without a
/// world.
pub fn roll(id: &str, ctx: &JsonContext, rng: &mut dyn LootRng) -> Option<Vec<(String, i32)>> {
    Some(
        roll_table(id, ctx, &mut NoWorld, rng)?
            .into_iter()
            .map(|s| (s.name, s.count))
            .collect(),
    )
}

/// Applies an item modifier (an object, a list, ...) to a stack (`/item modify`, a trade's
/// `given_item_modifier`). The result has count 0 when the modifier discarded it.
pub fn apply_modifier(
    modifier: &Value,
    ctx: &JsonContext,
    world: &mut dyn LootWorld,
    rng: &mut dyn LootRng,
    mut stack: LootStack,
) -> LootStack {
    let mut eval = Eval { ctx, world, rng };
    eval.apply(modifier, &mut stack);
    stack
}

/// `LootTable.fill`: rolls `table` and assigns the stacks to the `free` slots. `rng` is the
/// random source of the context (seeded with `LootTableSeed` by the caller); it is also used for
/// the slot shuffle, in vanilla's order.
pub fn fill_container(
    table: &Value,
    ctx: &JsonContext,
    world: &mut dyn LootWorld,
    rng: &mut dyn LootRng,
    free: &[usize],
) -> Vec<(usize, LootStack)> {
    let mut stacks = roll_value(table, ctx, world, rng);
    let mut slots: Vec<usize> = free.to_vec();
    shuffle(&mut slots, rng);
    shuffle_and_split(&mut stacks, slots.len(), rng);
    let mut out = Vec::new();
    for stack in stacks {
        let Some(slot) = slots.pop() else {
            break;
        };
        out.push((slot, stack));
    }
    out
}

fn shuffle<T>(list: &mut [T], rng: &mut dyn LootRng) {
    for i in (2..=list.len()).rev() {
        let swap_to = rng.next_int(i as u32) as usize;
        list.swap(i - 1, swap_to);
    }
}

/// `LootTable.shuffleAndSplitItems`.
fn shuffle_and_split(result: &mut Vec<LootStack>, available: usize, rng: &mut dyn LootRng) {
    let mut splittable: Vec<LootStack> = Vec::new();
    let mut kept = Vec::new();
    for stack in result.drain(..) {
        if stack.count > 1 {
            splittable.push(stack);
        } else if stack.count == 1 {
            kept.push(stack);
        }
    }
    *result = kept;
    while available as i64 - result.len() as i64 - splittable.len() as i64 > 0 && !splittable.is_empty() {
        let at = next_int_in(rng, 0, splittable.len() as i32 - 1) as usize;
        let mut stack = splittable.remove(at);
        let remove = next_int_in(rng, 1, stack.count / 2);
        let copy = LootStack {
            count: remove,
            ..stack.clone()
        };
        stack.count -= remove;
        if stack.count > 1 && rng.next_int(2) == 1 {
            splittable.push(stack);
        } else {
            result.push(stack);
        }
        if copy.count > 1 && rng.next_int(2) == 1 {
            splittable.push(copy);
        } else {
            result.push(copy);
        }
    }
    result.extend(splittable);
    shuffle(result, rng);
}

/// Components of a stack as the ordered list the evaluator keeps (for callers that need a stable
/// listing).
pub fn sorted_components(stack: &LootStack) -> BTreeMap<&str, &Value> {
    stack.components.iter().map(|(k, v)| (k.as_str(), v)).collect()
}

#[cfg(test)]
mod functions;
#[cfg(test)]
mod tests;
