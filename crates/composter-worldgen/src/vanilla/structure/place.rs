//! Placing templates into a decoration [`Region`]: structure processors and
//! `StructureTemplate.placeInWorld`.

use std::collections::HashSet;
use std::sync::Arc;

use composter_data::blocks as bd;
use composter_nbt::{Compound, Tag};
use composter_world::BlockState;
use serde_json::Value;

use super::bbox::BoundingBox;
use super::template::{self, Mirror, Pos, Rotation, TBlock, Template};
use crate::vanilla::data::WorldgenData;
use crate::vanilla::feature::{bu, Hm, Region, Tags};
use crate::vanilla::random::{LegacyRandom, RandomSource, mth_get_seed};
use crate::vanilla::settings::named_state;

fn block_of(state: u16) -> Option<u16> {
    bd::block_id(BlockState(u32::from(state)))
}

fn name_of(state: u16) -> &'static str {
    bd::name(BlockState(u32::from(state))).unwrap_or("")
}

fn block_named(name: &str) -> Option<u16> {
    bd::block_id_by_name(name)
}

/// One test of a processor rule.
#[derive(Debug, Clone)]
pub enum RuleTest {
    Always,
    Block(u16),
    State(u16),
    RandomBlock(u16, f32),
    RandomState(u16, f32),
    Tag(Arc<HashSet<u16>>),
}

impl RuleTest {
    fn test(&self, state: u16, r: &mut dyn RandomSource) -> bool {
        match self {
            RuleTest::Always => true,
            RuleTest::Block(b) => block_of(state) == Some(*b),
            RuleTest::State(s) => state == *s,
            RuleTest::RandomBlock(b, p) => block_of(state) == Some(*b) && r.next_float() < *p,
            RuleTest::RandomState(s, p) => state == *s && r.next_float() < *p,
            RuleTest::Tag(t) => block_of(state).is_some_and(|b| t.contains(&b)),
        }
    }
}

#[derive(Debug, Clone)]
pub enum PosTest {
    Always,
    Linear {
        min_chance: f32,
        max_chance: f32,
        min_dist: i32,
        max_dist: i32,
    },
    Axis {
        min_chance: f32,
        max_chance: f32,
        min_dist: i32,
        max_dist: i32,
        axis: u8,
    },
}

fn clamped_lerp(t: f32, a: f32, b: f32) -> f32 {
    if t < 0.0 {
        a
    } else if t > 1.0 {
        b
    } else {
        a + t * (b - a)
    }
}

impl PosTest {
    fn test(&self, world: Pos, reference: Pos, r: &mut dyn RandomSource) -> bool {
        match self {
            PosTest::Always => true,
            PosTest::Linear {
                min_chance,
                max_chance,
                min_dist,
                max_dist,
            } => {
                let dist = (world.0 - reference.0).abs()
                    + (world.1 - reference.1).abs()
                    + (world.2 - reference.2).abs();
                let rnd = r.next_float();
                let t = (dist - min_dist) as f32 / (max_dist - min_dist) as f32;
                rnd <= clamped_lerp(t, *min_chance, *max_chance)
            }
            PosTest::Axis {
                min_chance,
                max_chance,
                min_dist,
                max_dist,
                axis,
            } => {
                let d = match axis {
                    0 => (world.0 - reference.0).abs(),
                    1 => (world.1 - reference.1).abs(),
                    _ => (world.2 - reference.2).abs(),
                };
                let rnd = r.next_float();
                let t = (d - min_dist) as f32 / (max_dist - min_dist) as f32;
                rnd <= clamped_lerp(t, *min_chance, *max_chance)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum BeModifier {
    Passthrough,
    Clear,
    AppendStatic(Compound),
    AppendLoot(String),
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub input: RuleTest,
    pub loc: RuleTest,
    pub pos: PosTest,
    pub output: u16,
    pub be: BeModifier,
}

#[derive(Debug, Clone)]
pub enum Proc {
    BlockIgnore(Vec<u16>),
    BlockRot {
        integrity: f32,
        rottable: Option<Arc<HashSet<u16>>>,
    },
    Rules(Vec<Rule>),
    BlockAge(f32),
    Protected(Arc<HashSet<u16>>),
    LavaSubmerged,
    Blackstone,
    Gravity {
        ocean_floor: bool,
        wg: bool,
        offset: i32,
    },
    Capped {
        limit: i32,
        delegate: Box<Proc>,
    },
    JigsawReplace,
    Nop,
}

/// A block while it goes through the processors.
#[derive(Debug, Clone, PartialEq)]
pub struct PBlock {
    pub pos: Pos,
    pub state: u16,
    pub nbt: Option<Compound>,
}

pub struct ProcCtx<'r, 'a, 'x> {
    pub region: &'r Region<'a>,
    pub reference: Pos,
    pub tags: &'r Tags,
    pub world_seed: i64,
    /// `StructurePlaceSettings.setRandom`: processors that take `settings.getRandom(pos)` use this
    /// shared random instead of one seeded by the position.
    pub shared: Option<&'r std::cell::RefCell<&'x mut dyn RandomSource>>,
}

fn rand_at(pos: Pos) -> LegacyRandom {
    LegacyRandom::new(mth_get_seed(pos.0, pos.1, pos.2))
}

fn with_props_of(target: &str, from: u16) -> u16 {
    let props: Vec<(&str, &str)> = bd::properties(BlockState(u32::from(from))).collect();
    bd::state_from_properties(target, &props).map_or_else(|| named_state(target), |s| s.0 as u16)
}

impl Proc {
    pub fn evaluates_entire_piece(&self) -> bool {
        matches!(self, Proc::Capped { .. })
    }

    /// `processBlock`; `None` removes the block.
    pub fn process(&self, ctx: &ProcCtx, local: Pos, b: PBlock) -> Option<PBlock> {
        match self {
            Proc::Nop => Some(b),
            Proc::BlockIgnore(ids) => {
                if block_of(b.state).is_some_and(|id| ids.contains(&id)) {
                    None
                } else {
                    Some(b)
                }
            }
            Proc::BlockRot {
                integrity,
                rottable,
            } => {
                let applies = rottable
                    .as_ref()
                    .is_none_or(|t| block_of(b.state).is_some_and(|id| t.contains(&id)));
                if applies {
                    let roll = match ctx.shared {
                        Some(shared) => shared.borrow_mut().next_float(),
                        None => rand_at(b.pos).next_float(),
                    };
                    if !(roll <= *integrity) {
                        return None;
                    }
                }
                Some(b)
            }
            Proc::Rules(rules) => {
                let mut r = rand_at(b.pos);
                for rule in rules {
                    let world_state = ctx.region.get(b.pos.0, b.pos.1, b.pos.2);
                    if rule.input.test(b.state, &mut r)
                        && rule.loc.test(world_state, &mut r)
                        && rule.pos.test(b.pos, ctx.reference, &mut r)
                    {
                        let nbt = match &rule.be {
                            BeModifier::Passthrough => b.nbt.clone(),
                            BeModifier::Clear => None,
                            BeModifier::AppendStatic(c) => Some(c.clone()),
                            BeModifier::AppendLoot(table) => {
                                let mut c = b.nbt.clone().unwrap_or_default();
                                c.insert("LootTable", Tag::string(table.clone()));
                                c.insert("LootTableSeed", r.next_long());
                                Some(c)
                            }
                        };
                        return Some(PBlock {
                            pos: b.pos,
                            state: rule.output,
                            nbt,
                        });
                    }
                }
                Some(b)
            }
            Proc::BlockAge(mossiness) => {
                let mut r = rand_at(b.pos);
                let n = name_of(b.state);
                let is = |s: &str| n == s;
                let new_state: Option<u16> = if is("minecraft:stone_bricks")
                    || is("minecraft:stone")
                    || is("minecraft:chiseled_stone_bricks")
                {
                    if r.next_float() >= 0.5 {
                        None
                    } else {
                        let stairs = |r: &mut LegacyRandom, name: &str| -> u16 {
                            let facing =
                                ["north", "east", "south", "west"][r.next_int_bound(4) as usize];
                            let half = ["top", "bottom"][r.next_int_bound(2) as usize];
                            bd::state_from_properties(name, &[("facing", facing), ("half", half)])
                                .map_or(0, |s| s.0 as u16)
                        };
                        let non_mossy = [
                            named_state("minecraft:cracked_stone_bricks"),
                            stairs(&mut r, "minecraft:stone_brick_stairs"),
                        ];
                        let mossy = [
                            named_state("minecraft:mossy_stone_bricks"),
                            stairs(&mut r, "minecraft:mossy_stone_brick_stairs"),
                        ];
                        let pick = if r.next_float() < *mossiness {
                            mossy[r.next_int_bound(2) as usize]
                        } else {
                            non_mossy[r.next_int_bound(2) as usize]
                        };
                        Some(pick)
                    }
                } else if n.ends_with("_stairs") {
                    if r.next_float() >= 0.5 {
                        None
                    } else {
                        let non_mossy = [
                            named_state("minecraft:stone_slab"),
                            named_state("minecraft:stone_brick_slab"),
                        ];
                        let mossy = [
                            with_props_of("minecraft:mossy_stone_brick_stairs", b.state),
                            named_state("minecraft:mossy_stone_brick_slab"),
                        ];
                        let pick = if r.next_float() < *mossiness {
                            mossy[r.next_int_bound(2) as usize]
                        } else {
                            non_mossy[r.next_int_bound(2) as usize]
                        };
                        Some(pick)
                    }
                } else if n.ends_with("_slab") {
                    (r.next_float() < *mossiness)
                        .then(|| with_props_of("minecraft:mossy_stone_brick_slab", b.state))
                } else if n.ends_with("_wall") {
                    (r.next_float() < *mossiness)
                        .then(|| with_props_of("minecraft:mossy_stone_brick_wall", b.state))
                } else if is("minecraft:obsidian") {
                    (r.next_float() < 0.15).then(|| named_state("minecraft:crying_obsidian"))
                } else {
                    None
                };
                Some(match new_state {
                    Some(s) => PBlock {
                        pos: b.pos,
                        state: s,
                        nbt: b.nbt,
                    },
                    None => b,
                })
            }
            Proc::Protected(set) => {
                let w = ctx.region.get(b.pos.0, b.pos.1, b.pos.2);
                if block_of(w).is_some_and(|id| set.contains(&id)) {
                    None
                } else {
                    Some(b)
                }
            }
            Proc::LavaSubmerged => {
                let w = ctx.region.get(b.pos.0, b.pos.1, b.pos.2);
                let lava = block_named("minecraft:lava");
                if block_of(w) == lava && !bd::is_solid_full_cube(BlockState(u32::from(b.state))) {
                    Some(PBlock {
                        pos: b.pos,
                        state: named_state("minecraft:lava"),
                        nbt: b.nbt,
                    })
                } else {
                    Some(b)
                }
            }
            Proc::Blackstone => {
                let n = name_of(b.state);
                let target = match n {
                    "minecraft:cobblestone" | "minecraft:mossy_cobblestone" => {
                        "minecraft:blackstone"
                    }
                    "minecraft:stone" => "minecraft:polished_blackstone",
                    "minecraft:stone_bricks" | "minecraft:mossy_stone_bricks" => {
                        "minecraft:polished_blackstone_bricks"
                    }
                    "minecraft:cobblestone_stairs" | "minecraft:mossy_cobblestone_stairs" => {
                        "minecraft:blackstone_stairs"
                    }
                    "minecraft:stone_stairs" => "minecraft:polished_blackstone_stairs",
                    "minecraft:stone_brick_stairs" | "minecraft:mossy_stone_brick_stairs" => {
                        "minecraft:polished_blackstone_brick_stairs"
                    }
                    "minecraft:cobblestone_slab" | "minecraft:mossy_cobblestone_slab" => {
                        "minecraft:blackstone_slab"
                    }
                    "minecraft:smooth_stone_slab" | "minecraft:stone_slab" => {
                        "minecraft:polished_blackstone_slab"
                    }
                    "minecraft:stone_brick_slab" | "minecraft:mossy_stone_brick_slab" => {
                        "minecraft:polished_blackstone_brick_slab"
                    }
                    "minecraft:stone_brick_wall" | "minecraft:mossy_stone_brick_wall" => {
                        "minecraft:polished_blackstone_brick_wall"
                    }
                    "minecraft:cobblestone_wall" | "minecraft:mossy_cobblestone_wall" => {
                        "minecraft:blackstone_wall"
                    }
                    "minecraft:chiseled_stone_bricks" => "minecraft:chiseled_polished_blackstone",
                    "minecraft:cracked_stone_bricks" => {
                        "minecraft:cracked_polished_blackstone_bricks"
                    }
                    "minecraft:iron_bars" => "minecraft:iron_chain",
                    _ => return Some(b),
                };
                let mut st = named_state(target);
                // stairs: facing + half; slabs: type are carried over.
                let old: Vec<(&str, &str)> =
                    bd::properties(BlockState(u32::from(b.state))).collect();
                let keep: Vec<(&str, &str)> = old
                    .into_iter()
                    .filter(|(k, _)| matches!(*k, "facing" | "half" | "type"))
                    .collect();
                let default: Vec<(&str, &str)> =
                    bd::properties(BlockState(u32::from(st))).collect();
                let mut props: Vec<(&str, &str)> = default
                    .iter()
                    .filter(|(k, _)| !keep.iter().any(|(k2, _)| k2 == k))
                    .copied()
                    .collect();
                props.extend(
                    keep.iter()
                        .filter(|(k, _)| default.iter().any(|(k2, _)| k2 == k))
                        .copied(),
                );
                if let Some(s) = bd::state_from_properties(target, &props) {
                    st = s.0 as u16;
                }
                Some(PBlock {
                    pos: b.pos,
                    state: st,
                    nbt: b.nbt,
                })
            }
            Proc::Gravity {
                ocean_floor,
                wg,
                offset,
            } => {
                let kind = match (*ocean_floor, *wg) {
                    (true, true) => Hm::OceanFloorWg,
                    (true, false) => Hm::OceanFloor,
                    (false, true) => Hm::WorldSurfaceWg,
                    (false, false) => Hm::WorldSurface,
                };
                let h = ctx.region.height(kind, b.pos.0, b.pos.2) + offset;
                Some(PBlock {
                    pos: (b.pos.0, h + local.1, b.pos.2),
                    state: b.state,
                    nbt: b.nbt,
                })
            }
            Proc::Capped { delegate, .. } => {
                Some(delegate.process(ctx, local, b.clone()).unwrap_or(b))
            }
            Proc::JigsawReplace => {
                if name_of(b.state) != "minecraft:jigsaw" {
                    return Some(b);
                }
                let Some(nbt) = &b.nbt else { return Some(b) };
                let s = nbt.get_str("final_state").unwrap_or("minecraft:air");
                let state = parse_block_state(s);
                if name_of(state) == "minecraft:structure_void" {
                    None
                } else {
                    Some(PBlock {
                        pos: b.pos,
                        state,
                        nbt: None,
                    })
                }
            }
        }
    }
}

/// `BlockStateParser.parseForBlock`: `name[prop=value,...]`.
pub fn parse_block_state(s: &str) -> u16 {
    let (name, props) = match s.split_once('[') {
        Some((n, rest)) => (n, rest.trim_end_matches(']')),
        None => (s, ""),
    };
    let props: Vec<(&str, &str)> = props.split(',').filter_map(|p| p.split_once('=')).collect();
    if props.is_empty() {
        named_state(name)
    } else {
        bd::state_from_properties(name, &props).map_or_else(|| named_state(name), |s| s.0 as u16)
    }
}

// ------------------------------------------------------------------ parsing from JSON

fn parse_state_json(v: &Value) -> u16 {
    crate::vanilla::settings::block_state(v)
}

fn parse_rule_test(v: &Value, tags: &Tags) -> Option<RuleTest> {
    let ty = v["predicate_type"].as_str()?.strip_prefix("minecraft:")?;
    Some(match ty {
        "always_true" => RuleTest::Always,
        "block_match" => RuleTest::Block(block_named(v["block"].as_str()?)?),
        "blockstate_match" => RuleTest::State(parse_state_json(&v["block_state"])),
        "random_block_match" => RuleTest::RandomBlock(
            block_named(v["block"].as_str()?)?,
            v["probability"].as_f64()? as f32,
        ),
        "random_blockstate_match" => RuleTest::RandomState(
            parse_state_json(&v["block_state"]),
            v["probability"].as_f64()? as f32,
        ),
        "tag_match" => RuleTest::Tag(tags.tag(v["tag"].as_str()?)),
        _ => return None,
    })
}

fn parse_pos_test(v: &Value) -> PosTest {
    let ty = v["predicate_type"]
        .as_str()
        .unwrap_or("")
        .strip_prefix("minecraft:")
        .unwrap_or("");
    let f = |k: &str| v[k].as_f64().unwrap_or(0.0) as f32;
    let i = |k: &str| v[k].as_i64().unwrap_or(0) as i32;
    match ty {
        "linear_pos" => PosTest::Linear {
            min_chance: f("min_chance"),
            max_chance: f("max_chance"),
            min_dist: i("min_dist"),
            max_dist: i("max_dist"),
        },
        "axis_aligned_linear_pos" => PosTest::Axis {
            min_chance: f("min_chance"),
            max_chance: f("max_chance"),
            min_dist: i("min_dist"),
            max_dist: i("max_dist"),
            axis: match v["axis"].as_str() {
                Some("x") => 0,
                Some("y") => 1,
                _ => 2,
            },
        },
        _ => PosTest::Always,
    }
}

pub fn parse_processor(v: &Value, tags: &Tags) -> Option<Proc> {
    let ty = v["processor_type"].as_str()?.strip_prefix("minecraft:")?;
    Some(match ty {
        "nop" => Proc::Nop,
        "block_ignore" => Proc::BlockIgnore(
            v["blocks"]
                .as_array()?
                .iter()
                .filter_map(|b| block_named(b["Name"].as_str().or_else(|| b.as_str())?))
                .collect(),
        ),
        "block_rot" => Proc::BlockRot {
            integrity: v["integrity"].as_f64()? as f32,
            rottable: v.get("rottable_blocks").and_then(|t| tags.holder_set(t)),
        },
        "rule" => {
            let mut rules = Vec::new();
            for r in v["rules"].as_array()? {
                let be = match r
                    .get("block_entity_modifier")
                    .and_then(|m| m["type"].as_str())
                {
                    Some("minecraft:clear") => BeModifier::Clear,
                    Some("minecraft:append_loot") => BeModifier::AppendLoot(
                        r["block_entity_modifier"]["loot_table"]
                            .as_str()?
                            .to_string(),
                    ),
                    Some("minecraft:append_static") => BeModifier::AppendStatic(Compound::new()),
                    _ => BeModifier::Passthrough,
                };
                rules.push(Rule {
                    input: parse_rule_test(&r["input_predicate"], tags)?,
                    loc: parse_rule_test(&r["location_predicate"], tags)
                        .unwrap_or(RuleTest::Always),
                    pos: r
                        .get("position_predicate")
                        .map_or(PosTest::Always, parse_pos_test),
                    output: parse_state_json(&r["output_state"]),
                    be,
                });
            }
            Proc::Rules(rules)
        }
        "protected_blocks" => Proc::Protected(tags.tag(v["value"].as_str()?)),
        "gravity" => Proc::Gravity {
            ocean_floor: v["heightmap"]
                .as_str()
                .is_some_and(|h| h.starts_with("OCEAN_FLOOR")),
            wg: v["heightmap"].as_str().is_some_and(|h| h.ends_with("_WG")),
            offset: v["offset"].as_i64().unwrap_or(0) as i32,
        },
        "capped" => {
            let limit = match &v["limit"] {
                Value::Number(n) => n.as_i64().unwrap_or(0) as i32,
                o => o["value"]
                    .as_i64()
                    .or_else(|| o["max_inclusive"].as_i64())
                    .unwrap_or(0) as i32,
            };
            Proc::Capped {
                limit,
                delegate: Box::new(parse_processor(&v["delegate"], tags)?),
            }
        }
        "block_age" => Proc::BlockAge(v["mossiness"].as_f64()? as f32),
        "lava_submerged_block" => Proc::LavaSubmerged,
        "blackstone_replace" => Proc::Blackstone,
        "jigsaw_replacement" => Proc::JigsawReplace,
        _ => return None,
    })
}

/// A named `processor_list` (`minecraft:village/plains/...`).
pub fn processor_list(name: &str) -> Vec<Proc> {
    let data = WorldgenData::embedded();
    let tags = Tags::new(data);
    let key = name.strip_prefix("minecraft:").unwrap_or(name);
    let Some(v) = data.get("processor_list", key) else {
        return Vec::new();
    };
    let list = v.get("processors").unwrap_or(v);
    list.as_array()
        .map(|a| a.iter().filter_map(|p| parse_processor(p, &tags)).collect())
        .unwrap_or_default()
}

// ------------------------------------------------------------------ placement

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liquid {
    ApplyWaterlogging,
    IgnoreWaterlogging,
}

pub struct PlaceSettings<'s> {
    pub rotation: Rotation,
    pub mirror: Mirror,
    pub pivot: Pos,
    pub processors: &'s [Proc],
    pub clip: BoundingBox,
    pub liquid: Liquid,
    /// `setKnownShape(true)`: the template's shapes are final, no neighbour shape updates.
    pub known_shape: bool,
}

/// The two liquid passes in Java 26.3 StructureTemplate.placeInWorld.
/// This state belongs to a single template placement, not the whole start:
/// cold ocean ruins overlay brick, cracked and mossy palettes at one position.
#[derive(Default)]
struct TemplateLiquids {
    authored_sources: HashSet<Pos>,
    pending: Vec<Pos>,
}

impl TemplateLiquids {
    fn source(state: u16) -> Option<bd::FluidKind> {
        bd::fluid(BlockState(u32::from(state)))
            .filter(|f| f.is_source)
            .map(|f| f.kind)
    }

    fn accepts_water(state: u16) -> bool {
        bu::prop(state, "waterlogged") == Some("false")
            && !(bu::prop(state, "type") == Some("double")
                && bd::block_is_a(bu::block(state), "SlabBlock"))
    }

    fn fill(state: u16) -> u16 {
        let wet = bu::with_bool(state, "waterlogged", true);
        if bu::prop(wet, "lit") == Some("true") {
            bu::with_bool(wet, "lit", false)
        } else {
            wet
        }
    }

    fn prepare(&mut self, region: &Region, pos: Pos, state: u16) -> u16 {
        if Self::source(state).is_some() {
            // A source supplied by the palette itself must not flood its neighbours.
            self.authored_sources.insert(pos);
        } else if Self::accepts_water(state) {
            // Read the displaced fluid, not the block ID. A waterlogged stair
            // in the preceding template layer still contains a water source.
            match Self::source(region.get(pos.0, pos.1, pos.2)) {
                Some(bd::FluidKind::Water) => return Self::fill(state),
                Some(bd::FluidKind::Lava) => {}
                None => self.pending.push(pos),
            }
        }
        state
    }

    fn finish(mut self, region: &mut Region) {
        use bu::Dir::{East, North, South, Up, West};
        // Check in placement order. A later fill can supply an earlier cell
        // on the next pass. Sources below the block are never considered.
        while !self.pending.is_empty() {
            let before = self.pending.len();
            self.pending.retain(|&p| {
                let state = region.get(p.0, p.1, p.2);
                if !Self::accepts_water(state) {
                    return false;
                }
                let source = [Up, North, East, South, West].into_iter().find_map(|dir| {
                    let q = bu::offset(p, dir);
                    let kind = Self::source(region.get(q.0, q.1, q.2))?;
                    (!self.authored_sources.contains(&q)).then_some(kind)
                });
                if source == Some(bd::FluidKind::Water) {
                    region.set(p.0, p.1, p.2, Self::fill(state));
                }
                source.is_none()
            });
            if self.pending.len() == before {
                break;
            }
        }
    }
}

/// The block entities that implement `RandomizableContainer` (`StructureTemplate.placeInWorld` draws a
/// `LootTableSeed` for each of them, whether or not it names a loot table).
fn is_randomizable_container(state: u16) -> bool {
    let n = name_of(state);
    matches!(
        n,
        "minecraft:chest"
            | "minecraft:trapped_chest"
            | "minecraft:barrel"
            | "minecraft:hopper"
            | "minecraft:dropper"
            | "minecraft:dispenser"
            | "minecraft:crafter"
            | "minecraft:decorated_pot"
    ) || n.ends_with("shulker_box")
}

fn shuffle_indices(n: usize, r: &mut dyn RandomSource) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    let mut i = n;
    while i > 1 {
        let j = r.next_int_bound(i as i32) as usize;
        v.swap(i - 1, j);
        i -= 1;
    }
    v
}

/// `StructureTemplate.placeInWorld`: returns false when nothing could be placed.
#[allow(clippy::too_many_arguments)]
pub fn place_template(
    region: &mut Region,
    tags: &Tags,
    world_seed: i64,
    tpl: &Template,
    position: Pos,
    reference: Pos,
    s: &PlaceSettings,
    random: &mut dyn RandomSource,
) -> bool {
    place_template_with(
        region, tags, world_seed, tpl, position, reference, s, random, false,
    )
}

/// `placeInWorld` for a `StructurePlaceSettings` that has `setRandom(random)` (template and fossil
/// features): the palette choice and `block_rot` draw from `random` itself.
#[allow(clippy::too_many_arguments)]
pub fn place_template_with(
    region: &mut Region,
    tags: &Tags,
    world_seed: i64,
    tpl: &Template,
    position: Pos,
    reference: Pos,
    s: &PlaceSettings,
    random: &mut dyn RandomSource,
    shared_random: bool,
) -> bool {
    if tpl.palettes.is_empty() {
        return false;
    }
    let blocks: &[TBlock] = if shared_random {
        let i = random.next_int_bound(tpl.palettes.len() as i32) as usize;
        &tpl.palettes[i]
    } else {
        tpl.palette_for(position)
    };
    if blocks.is_empty() || tpl.size.0 < 1 || tpl.size.1 < 1 || tpl.size.2 < 1 {
        return false;
    }
    let only_in_chunk = !s.processors.iter().any(Proc::evaluates_entire_piece);
    let mut originals: Vec<&TBlock> = Vec::new();
    let mut processed: Vec<PBlock> = Vec::new();
    {
        let shared_rb: &mut dyn RandomSource = &mut *random;
        let shared_cell = std::cell::RefCell::new(shared_rb);
        let ctx = ProcCtx {
            region,
            reference,
            tags,
            world_seed,
            shared: shared_random.then_some(&shared_cell),
        };
        for b in blocks {
            let t = template::transform(b.pos, s.mirror, s.rotation, s.pivot);
            let wp = (t.0 + position.0, t.1 + position.1, t.2 + position.2);
            if only_in_chunk && !s.clip.contains(wp.0, wp.1, wp.2) {
                continue;
            }
            let mut cur = Some(PBlock {
                pos: wp,
                state: b.state,
                nbt: b.nbt.clone(),
            });
            for p in s.processors {
                let Some(c) = cur else { break };
                cur = if matches!(p, Proc::Capped { .. }) {
                    Some(c)
                } else {
                    p.process(&ctx, b.pos, c)
                };
            }
            if let Some(c) = cur {
                processed.push(c);
                originals.push(b);
            }
        }
        // finalizeProcessing
        for p in s.processors {
            if let Proc::Capped { limit, delegate } = p
                && *limit != 0
                && !processed.is_empty()
            {
                // `RandomSource.createThreadLocalInstance(seed)` is a `SingleThreadedRandomSource` (the legacy LCG).
                let mut rnd = LegacyRandom::new(world_seed)
                    .fork_positional()
                    .at(position.0, position.1, position.2);
                let max = (*limit).min(processed.len() as i32);
                if max < 1 {
                    continue;
                }
                let order = shuffle_indices(processed.len(), &mut rnd);
                let mut replaced = 0;
                for idx in order {
                    if replaced >= max {
                        break;
                    }
                    let orig = originals[idx];
                    let cur = processed[idx].clone();
                    if let Some(alt) = delegate.process(&ctx, orig.pos, cur.clone())
                        && alt != cur
                    {
                        replaced += 1;
                        processed[idx] = alt;
                    }
                }
            }
        }
    }
    let mut liquids = TemplateLiquids::default();
    let mut placed_positions: Vec<Pos> = Vec::new();
    for pb in processed {
        let (x, y, z) = pb.pos;
        if !s.clip.contains(x, y, z) {
            continue;
        }
        let mut state =
            template::rotate_state(template::mirror_state(pb.state, s.mirror), s.rotation);
        if s.liquid == Liquid::ApplyWaterlogging {
            state = liquids.prepare(region, pb.pos, state);
        }
        if !region.set(x, y, z, state) {
            continue;
        }
        placed_positions.push((x, y, z));
        if let Some(mut nbt) = pb.nbt {
            if is_randomizable_container(state) {
                nbt.insert("LootTableSeed", random.next_long());
            }
            nbt.insert("x", x);
            nbt.insert("y", y);
            nbt.insert("z", z);
            if nbt.get_str("id").is_none() {
                // Templates saved without an id (suspicious sand and gravel of ocean ruins): the block decides.
                let ty = bd::block_entity_type(BlockState(u32::from(state))).unwrap_or("minecraft:chest");
                nbt.insert("id", Tag::string(ty));
            }
            region.block_entities.insert((x, y, z), nbt);
        }
    }
    liquids.finish(region);
    if !s.known_shape {
        update_shape_at_edge(region, &placed_positions);
        update_shapes(region, &placed_positions);
    }
    place_entities(region, tpl, position, s);
    true
}

/// `Mth.wrapDegrees`.
fn wrap_degrees(v: f32) -> f32 {
    let mut f = v % 360.0;
    if f >= 180.0 {
        f -= 360.0;
    }
    if f < -180.0 {
        f += 360.0;
    }
    f
}

/// `StructureTemplate.placeEntities`: the template's entities whose (transformed) block is inside the
/// clip box, with a new position and facing and a new `UUID`. Entities keep their own yaw plus the
/// rotation / mirror (`Entity.rotate` / `Entity.mirror`); mobs are not finalized (no
/// `finalizeSpawn`) because placement settings do not ask for it. Hanging entities (item frames,
/// paintings) would also turn their facing; no structure template implemented here has one.
fn place_entities(region: &mut Region, tpl: &Template, position: Pos, s: &PlaceSettings) {
    for e in &tpl.entities {
        let bp = template::transform(e.block_pos, s.mirror, s.rotation, s.pivot);
        let bp = (bp.0 + position.0, bp.1 + position.1, bp.2 + position.2);
        if !s.clip.contains(bp.0, bp.1, bp.2) {
            continue;
        }
        let mut nbt = e.nbt.clone();
        let p = template::transform_vec(e.pos, s.mirror, s.rotation, s.pivot);
        let p = (
            p.0 + f64::from(position.0),
            p.1 + f64::from(position.1),
            p.2 + f64::from(position.2),
        );
        nbt.insert(
            "Pos",
            Tag::List(vec![Tag::Double(p.0), Tag::Double(p.1), Tag::Double(p.2)]),
        );
        nbt.0.remove("UUID");
        if nbt.get("block_pos").is_some() {
            nbt.insert("block_pos", Tag::IntArray(vec![bp.0, bp.1, bp.2]));
        }
        let (yaw, pitch) = match nbt.get("Rotation") {
            Some(Tag::List(r)) if r.len() == 2 => {
                let f = |t: &Tag| match t {
                    Tag::Float(v) => *v,
                    Tag::Double(v) => *v as f32,
                    _ => 0.0,
                };
                (f(&r[0]), f(&r[1]))
            }
            _ => (0.0, 0.0),
        };
        let wrapped = wrap_degrees(yaw);
        let rotated = match s.rotation {
            Rotation::Cw180 => wrapped + 180.0,
            Rotation::Ccw90 => wrapped + 270.0,
            Rotation::Cw90 => wrapped + 90.0,
            Rotation::None => wrapped,
        };
        let mirrored = match s.mirror {
            Mirror::FrontBack => -wrapped,
            Mirror::LeftRight => 180.0 - wrapped,
            Mirror::None => wrapped,
        };
        let yaw = rotated + (mirrored - yaw);
        nbt.insert(
            "Rotation",
            Tag::List(vec![Tag::Float(yaw), Tag::Float(pitch)]),
        );
        super::entities::assign_uuid(region, &mut nbt);
        super::entities::add_fresh(region, nbt);
    }
}

/// `StructureTemplate.updateShapeAtEdge`: every face of the placed blocks' voxel shape updates
/// the block inside against the one outside and back (`DiscreteVoxelShape.forAllFaces` order:
/// z faces by x, y; then y faces by z, x; then x faces by y, z).
pub fn update_shape_at_edge(region: &mut Region, placed: &[Pos]) {
    use composter_world::{BlockPos, Face};
    let Some(&first) = placed.first() else { return };
    let (mut lo, mut hi) = (first, first);
    for &(x, y, z) in placed {
        lo = (lo.0.min(x), lo.1.min(y), lo.2.min(z));
        hi = (hi.0.max(x), hi.1.max(y), hi.2.max(z));
    }
    let set: std::collections::HashSet<Pos> = placed.iter().copied().collect();
    let face = |region: &mut Region, p: Pos, dir: Face, back: Face| {
        let bp = BlockPos::new(p.0, p.1, p.2);
        let nb = dir.offset(bp);
        crate::vanilla::feature::tree::note_leaf_shape_update(region, p, (nb.x, nb.y, nb.z));
        crate::vanilla::feature::tree::note_leaf_shape_update(region, (nb.x, nb.y, nb.z), p);
        note_fall_tick(region, p);
        note_fall_tick(region, (nb.x, nb.y, nb.z));
        match composter_blocks::neighbor_changed(&RegionView(region), bp, dir) {
            composter_blocks::NeighborUpdate::Unchanged => {}
            composter_blocks::NeighborUpdate::Changed(s) => {
                region.set(p.0, p.1, p.2, s.0 as u16);
            }
            composter_blocks::NeighborUpdate::Break => {
                region.set(p.0, p.1, p.2, 0);
            }
        }
        let n = dir.offset(bp);
        match composter_blocks::neighbor_changed(&RegionView(region), n, back) {
            composter_blocks::NeighborUpdate::Unchanged => {}
            composter_blocks::NeighborUpdate::Changed(s) => {
                region.set(n.x, n.y, n.z, s.0 as u16);
            }
            composter_blocks::NeighborUpdate::Break => {
                region.set(n.x, n.y, n.z, 0);
            }
        }
    };
    // One line along the c axis: the faces where it enters and leaves the shape.
    let line =
        |region: &mut Region, at: &dyn Fn(i32) -> Pos, c0: i32, c1: i32, neg: Face, pos: Face| {
            let mut last = false;
            for c in c0..=c1 + 1 {
                let full = c <= c1 && set.contains(&at(c));
                if !last && full {
                    face(region, at(c), neg, pos);
                }
                if last && !full {
                    face(region, at(c - 1), pos, neg);
                }
                last = full;
            }
        };
    for x in lo.0..=hi.0 {
        for y in lo.1..=hi.1 {
            line(region, &|c| (x, y, c), lo.2, hi.2, Face::North, Face::South);
        }
    }
    for z in lo.2..=hi.2 {
        for x in lo.0..=hi.0 {
            line(region, &|c| (x, c, z), lo.1, hi.1, Face::Down, Face::Up);
        }
    }
    for y in lo.1..=hi.1 {
        for z in lo.2..=hi.2 {
            line(region, &|c| (c, y, z), lo.0, hi.0, Face::West, Face::East);
        }
    }
}

struct RegionView<'a, 'b>(&'a Region<'b>);

impl composter_blocks::BlockView for RegionView<'_, '_> {
    fn block(&self, pos: composter_world::BlockPos) -> Option<BlockState> {
        if !self.0.in_world(pos.y) {
            return None;
        }
        Some(BlockState(u32::from(self.0.get(pos.x, pos.y, pos.z))))
    }
}
/// `Block.updateFromNeighbourShapes` for every placed block (in placement order), as at the end of
/// `StructureTemplate.placeInWorld`: stairs, fences, walls, panes ... take their final shape and
/// unsupported blocks vanish.
pub fn update_shapes(region: &mut Region, placed: &[Pos]) {
    use composter_world::{BlockPos, Face};
    const ORDER: [Face; 6] = [
        Face::West,
        Face::East,
        Face::North,
        Face::South,
        Face::Down,
        Face::Up,
    ];
    for &(x, y, z) in placed {
        let bp = BlockPos::new(x, y, z);
        note_fall_tick(region, (x, y, z));
        for face in ORDER {
            // The region holds the state being updated, so each direction sees the previous result.
            let update = composter_blocks::neighbor_changed(&RegionView(region), bp, face);
            match update {
                composter_blocks::NeighborUpdate::Unchanged => {}
                composter_blocks::NeighborUpdate::Changed(s) => {
                    region.set(x, y, z, s.0 as u16);
                }
                composter_blocks::NeighborUpdate::Break => {
                    region.set(x, y, z, 0);
                    break;
                }
            }
        }
    }
}

/// Blocks whose `updateShape` schedules a block tick that makes them fall when the block below is
/// free: `FallingBlock` (sand, red sand, gravel, concrete powder, anvils, the dragon egg) and
/// `BrushableBlock` (suspicious sand and gravel).
pub(crate) fn is_fallable(s: u16) -> bool {
    let Some(n) = bd::name(BlockState(u32::from(s))) else { return false };
    matches!(
        n,
        "minecraft:sand"
            | "minecraft:red_sand"
            | "minecraft:gravel"
            | "minecraft:suspicious_sand"
            | "minecraft:suspicious_gravel"
            | "minecraft:anvil"
            | "minecraft:chipped_anvil"
            | "minecraft:damaged_anvil"
            | "minecraft:dragon_egg"
    ) || n.ends_with("_concrete_powder")
}

/// `FallingBlock.updateShape` / `BrushableBlock.updateShape` schedule a tick whatever the neighbour
/// is (`ticks.scheduleTick(pos, this, delay)`); the tick lands in the chunk's tick container.
fn note_fall_tick(region: &mut Region, p: Pos) {
    if region.loaded(p.0, p.1, p.2) && is_fallable(region.get(p.0, p.1, p.2)) {
        region.fall_ticks.push(p);
    }
}

/// `filterBlocks(position, settings, structure_block)` data markers: `(world pos, metadata)`.
pub fn data_markers(tpl: &Template, position: Pos, s: &PlaceSettings) -> Vec<(Pos, String)> {
    let sb = block_named("minecraft:structure_block");
    let mut out = Vec::new();
    for b in tpl.palette_for(position) {
        if block_of(b.state) != sb {
            continue;
        }
        let t = template::transform(b.pos, s.mirror, s.rotation, s.pivot);
        let wp = (t.0 + position.0, t.1 + position.1, t.2 + position.2);
        if !s.clip.contains(wp.0, wp.1, wp.2) {
            continue;
        }
        if let Some(nbt) = &b.nbt
            && nbt.get_str("mode") == Some("DATA")
        {
            out.push((wp, nbt.get_str("metadata").unwrap_or("").to_string()));
        }
    }
    out
}

/// Final jigsaw block replacement (`final_state`) after a template placed.
pub fn jigsaw_blocks(tpl: &Template, position: Pos, s: &PlaceSettings) -> Vec<(Pos, u16)> {
    let jb = block_named("minecraft:jigsaw");
    let mut out = Vec::new();
    for b in tpl.palette_for(position) {
        if block_of(b.state) != jb {
            continue;
        }
        let t = template::transform(b.pos, s.mirror, s.rotation, s.pivot);
        let wp = (t.0 + position.0, t.1 + position.1, t.2 + position.2);
        if !s.clip.contains(wp.0, wp.1, wp.2) {
            continue;
        }
        if let Some(nbt) = &b.nbt {
            out.push((
                wp,
                parse_block_state(nbt.get_str("final_state").unwrap_or("minecraft:air")),
            ));
        }
    }
    out
}
