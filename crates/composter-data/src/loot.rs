//! Block drops from the vanilla block loot tables (`data/loot.bin`, magic `MCSL`).
//!
//! Layout after the version 2 header: alias count `u32` and (`block id u16`,
//! `target block id u16`) pairs, then table count `u32`; per table `block id u16` and `offset u32`
//! into the data section; a final end offset `u32`; then the table bodies. A body is
//! `functions`, `pool count u16`, pools. Notation: `conds` = `count u8` + conditions
//! (all must pass); `functions` = `count u16` + (`conds`, tag `u8`, payload); `number` =
//! tag `u8` (0 const `f32`, 1 uniform `min max`, 2 binomial `n p`).
//!
//! - pool: `conds`, `functions`, rolls `number`, entry count `u16`, entries
//! - entry: kind `u8` (0 item, 1 alternatives, 2 group, 3 sequence, 4 empty), `conds`,
//!   `functions`, weight `u16`, then item id `u16` (kind 0) or `count u16` + child entries
//! - condition: tag `u8` (0 true, 1 false, 2 all_of, 3 any_of, 4 inverted, 5 match_block,
//!   6 random_chance, 7 table_bonus, 8 match_tool, 9 broken by an entity,
//!   10 location block, 11 survives explosion) + payload. A location block contains three `i32` offsets and
//!   the same block-set and property matcher as `match_block`.
//! - function tag: 0 set_count, 1 apply_bonus, 2 limit_count, 3 no-op, 4 explosion_decay
//!
//! Evaluation follows `LootPool`/`LootPoolEntryContainer`: each roll expands the pool's
//! entries (alternatives: first child that passes; group: all; sequence: until one fails),
//! picks one singleton by weight, and applies entry, pool and table functions in that
//! order. Stacks are split at the item's maximum stack size and empty stacks dropped.
//!
//! Known approximations (see `cargo xtask gen-data` output): item components
//! (`copy_components`, `copy_state`) are not carried, the `dynamic` entry of decorated
//! pots yields nothing, and
//! `entity_properties { entity: this, predicate: {} }` is true when
//! [`LootContext::by_entity`] is set. `survives_explosion` and `explosion_decay` act only when
//! [`LootContext::explosion_radius`] is set (an explosion destroyed the block): each then keeps
//! with probability `1 / radius`.
//! Blocks without a table drop nothing.

use std::sync::{Arc, OnceLock};

use composter_world::{BlockPos, BlockState};

use crate::Reader;

static BLOB: &[u8] = include_bytes!("../data/loot.bin");

/// Source of randomness (vanilla `RandomSource`).
pub trait LootRng {
    /// Uniform integer in `0..bound` (`bound > 0`).
    fn next_int(&mut self, bound: u32) -> u32;
    /// Uniform float in `[0, 1)`.
    fn next_float(&mut self) -> f32;
}

/// Small deterministic generator (SplitMix64) for tests and simple callers.
#[derive(Debug, Clone)]
pub struct SplitMix64(pub u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

impl LootRng for SplitMix64 {
    fn next_int(&mut self, bound: u32) -> u32 {
        if bound <= 1 {
            return 0;
        }
        (((self.next() >> 32) * u64::from(bound)) >> 32) as u32
    }

    fn next_float(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u32 << 24) as f32
    }
}

/// What the player broke the block with.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LootContext {
    /// Held item id (`None`: empty hand).
    pub held_item: Option<u32>,
    /// The held item has silk touch.
    pub silk_touch: bool,
    /// Fortune level of the held item.
    pub fortune: u8,
    /// An entity (the player) caused the break; needed by `entity_properties` conditions.
    pub by_entity: bool,
    /// The block was destroyed by an explosion of this radius (`LootContextParams.EXPLOSION_RADIUS`).
    pub explosion_radius: Option<f32>,
}

impl LootContext {
    /// A player breaking the block with `held_item`.
    pub fn player(held_item: Option<u32>, silk_touch: bool, fortune: u8) -> LootContext {
        LootContext {
            held_item,
            silk_touch,
            fortune,
            by_entity: true,
            explosion_radius: None,
        }
    }
}

#[derive(Debug)]
enum Num {
    Const(f32),
    Uniform(f32, f32),
    Binomial(f32, f32),
}

impl Num {
    fn int(&self, rng: &mut dyn LootRng) -> i32 {
        match *self {
            Num::Const(v) => v.round() as i32,
            Num::Uniform(min, max) => {
                let (min, max) = (min as i32, max as i32);
                if max <= min {
                    min
                } else {
                    min + rng.next_int((max - min + 1) as u32) as i32
                }
            }
            Num::Binomial(n, p) => (0..n as i32).filter(|_| rng.next_float() < p).count() as i32,
        }
    }
}

#[derive(Debug)]
enum Cond {
    True,
    False,
    All(Vec<Cond>),
    Any(Vec<Cond>),
    Not(Box<Cond>),
    MatchBlock(BlockMatcher),
    Chance(f32),
    TableBonus(Vec<f32>),
    MatchTool { items: Option<u32>, silk: bool },
    ByEntity,
    LocationBlock([i32; 3], BlockMatcher),
    SurvivesExplosion,
}

#[derive(Debug)]
struct BlockMatcher {
    set: u32,
    props: Vec<(&'static str, &'static str)>,
}

impl BlockMatcher {
    fn matches(&self, state: BlockState) -> bool {
        let Some(block) = crate::blocks::block_id(state) else {
            return false;
        };
        crate::tags::block_set(self.set)
            .binary_search(&block)
            .is_ok()
            && self.props.iter().all(|(key, value)| {
                crate::blocks::properties(state).any(|(k, v)| k == *key && v == *value)
            })
    }
}

#[derive(Debug)]
enum Bonus {
    OreDrops,
    Uniform(f32),
    Binomial(u32, f32),
}

#[derive(Debug)]
enum Func {
    SetCount { add: bool, count: Num },
    ApplyBonus(Bonus),
    Limit { min: Option<f32>, max: Option<f32> },
    Nop,
    ExplosionDecay,
}

#[derive(Debug)]
struct Modifier {
    conds: Vec<Cond>,
    func: Func,
}

#[derive(Debug)]
enum Kind {
    Item(u32),
    Alternatives(Vec<Entry>),
    Group(Vec<Entry>),
    Sequence(Vec<Entry>),
    Empty,
}

#[derive(Debug)]
struct Entry {
    conds: Vec<Cond>,
    funcs: Vec<Modifier>,
    weight: u32,
    kind: Kind,
}

#[derive(Debug)]
struct Pool {
    conds: Vec<Cond>,
    funcs: Vec<Modifier>,
    rolls: Num,
    entries: Vec<Entry>,
}

#[derive(Debug)]
struct Table {
    funcs: Vec<Modifier>,
    pools: Vec<Pool>,
}

struct Tables {
    /// Indexed by block id.
    by_block: Vec<Option<Arc<Table>>>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        parse().unwrap_or(Tables {
            by_block: Vec::new(),
        })
    })
}

fn parse() -> Option<Tables> {
    let mut r = Reader { data: BLOB, at: 0 };
    if r.take(4)? != b"MCSL" || r.u32()? != 2 {
        return None;
    }
    let alias_count = r.u32()?;
    let aliases = (0..alias_count)
        .map(|_| Some((r.u16()?, r.u16()?)))
        .collect::<Option<Vec<_>>>()?;
    let n = r.u32()? as usize;
    let mut index = Vec::with_capacity(n + 1);
    for _ in 0..n {
        index.push((r.u16()?, r.u32()? as usize));
    }
    let end = r.u32()? as usize;
    let base = r.at;
    let mut by_block = vec![None; crate::blocks::BLOCK_COUNT as usize];
    for (i, (block, offset)) in index.iter().enumerate() {
        let stop = index.get(i + 1).map_or(end, |x| x.1);
        let mut tr = Reader {
            data: BLOB.get(..base + stop)?,
            at: base + offset,
        };
        let table = read_table(&mut tr)?;
        *by_block.get_mut(usize::from(*block))? = Some(Arc::new(table));
    }
    for (block, target) in aliases {
        let table = by_block.get(usize::from(target))?.as_ref()?.clone();
        let slot = by_block.get_mut(usize::from(block))?;
        if slot.replace(table).is_some() {
            return None;
        }
    }
    Some(Tables { by_block })
}

fn read_table(r: &mut Reader) -> Option<Table> {
    let funcs = read_funcs(r)?;
    let pools = r.u16()?;
    let mut list = Vec::with_capacity(usize::from(pools));
    for _ in 0..pools {
        let conds = read_conds(r)?;
        let funcs = read_funcs(r)?;
        let rolls = read_num(r)?;
        let count = r.u16()?;
        let entries = (0..count)
            .map(|_| read_entry(r))
            .collect::<Option<Vec<_>>>()?;
        list.push(Pool {
            conds,
            funcs,
            rolls,
            entries,
        });
    }
    Some(Table { funcs, pools: list })
}

fn read_entry(r: &mut Reader) -> Option<Entry> {
    let kind = r.u8()?;
    let conds = read_conds(r)?;
    let funcs = read_funcs(r)?;
    let weight = u32::from(r.u16()?);
    let kind = match kind {
        0 => Kind::Item(u32::from(r.u16()?)),
        1..=3 => {
            let n = r.u16()?;
            let children = (0..n).map(|_| read_entry(r)).collect::<Option<Vec<_>>>()?;
            match kind {
                1 => Kind::Alternatives(children),
                2 => Kind::Group(children),
                _ => Kind::Sequence(children),
            }
        }
        4 => Kind::Empty,
        _ => return None,
    };
    Some(Entry {
        conds,
        funcs,
        weight,
        kind,
    })
}

fn read_num(r: &mut Reader) -> Option<Num> {
    Some(match r.u8()? {
        0 => Num::Const(r.f32()?),
        1 => Num::Uniform(r.f32()?, r.f32()?),
        2 => Num::Binomial(r.f32()?, r.f32()?),
        _ => return None,
    })
}

fn read_conds(r: &mut Reader) -> Option<Vec<Cond>> {
    let n = r.u8()?;
    (0..n).map(|_| read_cond(r)).collect()
}

fn read_cond(r: &mut Reader) -> Option<Cond> {
    Some(match r.u8()? {
        0 => Cond::True,
        1 => Cond::False,
        t @ (2 | 3) => {
            let n = r.u8()?;
            let terms = (0..n).map(|_| read_cond(r)).collect::<Option<Vec<_>>>()?;
            if t == 2 {
                Cond::All(terms)
            } else {
                Cond::Any(terms)
            }
        }
        4 => Cond::Not(Box::new(read_cond(r)?)),
        5 => Cond::MatchBlock(read_block_matcher(r)?),
        6 => Cond::Chance(r.f32()?),
        7 => {
            let n = r.u8()?;
            Cond::TableBonus((0..n).map(|_| r.f32()).collect::<Option<Vec<_>>>()?)
        }
        8 => {
            let set = r.u32()?;
            let silk = r.u8()? != 0;
            Cond::MatchTool {
                items: (set != u32::MAX).then_some(set),
                silk,
            }
        }
        9 => Cond::ByEntity,
        10 => Cond::LocationBlock(
            [r.u32()? as i32, r.u32()? as i32, r.u32()? as i32],
            read_block_matcher(r)?,
        ),
        11 => Cond::SurvivesExplosion,
        _ => return None,
    })
}

fn read_block_matcher(r: &mut Reader) -> Option<BlockMatcher> {
    let set = r.u32()?;
    let count = r.u8()?;
    let props = (0..count)
        .map(|_| Some((r.str()?, r.str()?)))
        .collect::<Option<Vec<_>>>()?;
    Some(BlockMatcher { set, props })
}

fn read_funcs(r: &mut Reader) -> Option<Vec<Modifier>> {
    let n = r.u16()?;
    let mut out = Vec::with_capacity(usize::from(n));
    for _ in 0..n {
        let conds = read_conds(r)?;
        let func = match r.u8()? {
            0 => Func::SetCount {
                add: r.u8()? != 0,
                count: read_num(r)?,
            },
            1 => Func::ApplyBonus(match r.u8()? {
                0 => Bonus::OreDrops,
                1 => Bonus::Uniform(r.f32()?),
                2 => Bonus::Binomial(r.u32()?, r.f32()?),
                _ => return None,
            }),
            2 => {
                let flags = r.u8()?;
                let (min, max) = (r.f32()?, r.f32()?);
                Func::Limit {
                    min: (flags & 1 != 0).then_some(min),
                    max: (flags & 2 != 0).then_some(max),
                }
            }
            3 => Func::Nop,
            4 => Func::ExplosionDecay,
            _ => return None,
        };
        out.push(Modifier { conds, func });
    }
    Some(out)
}

// ------------------------------------------------------------------ evaluation

struct Eval<'a> {
    state: BlockState,
    ctx: &'a LootContext,
    rng: &'a mut dyn LootRng,
    origin: BlockPos,
    block_at: &'a dyn Fn(BlockPos) -> Option<BlockState>,
}

impl Eval<'_> {
    fn test_all(&mut self, conds: &[Cond]) -> bool {
        conds.iter().all(|c| self.test(c))
    }

    fn test(&mut self, c: &Cond) -> bool {
        match c {
            Cond::True => true,
            Cond::False => false,
            Cond::All(t) => t.iter().all(|c| self.test(c)),
            Cond::Any(t) => t.iter().any(|c| self.test(c)),
            Cond::Not(t) => !self.test(t),
            Cond::MatchBlock(matcher) => matcher.matches(self.state),
            Cond::Chance(p) => self.rng.next_float() < *p,
            Cond::TableBonus(chances) => {
                let level = usize::from(self.ctx.fortune);
                let chance = chances
                    .get(level.min(chances.len().saturating_sub(1)))
                    .copied()
                    .unwrap_or(0.0);
                self.rng.next_float() < chance
            }
            Cond::MatchTool { items, silk } => {
                let items_ok = items.is_none_or(|set| {
                    self.ctx.held_item.is_some_and(|item| {
                        u16::try_from(item)
                            .is_ok_and(|id| crate::tags::item_set(set).binary_search(&id).is_ok())
                    })
                });
                items_ok && (!silk || self.ctx.silk_touch)
            }
            Cond::ByEntity => self.ctx.by_entity,
            Cond::SurvivesExplosion => match self.ctx.explosion_radius {
                None => true,
                Some(radius) => self.rng.next_float() <= 1.0 / radius,
            },
            Cond::LocationBlock([dx, dy, dz], matcher) => {
                let (Some(x), Some(y), Some(z)) = (
                    self.origin.x.checked_add(*dx),
                    self.origin.y.checked_add(*dy),
                    self.origin.z.checked_add(*dz),
                ) else {
                    return false;
                };
                (self.block_at)(BlockPos::new(x, y, z)).is_some_and(|state| matcher.matches(state))
            }
        }
    }

    fn apply(&mut self, funcs: &[Modifier], count: &mut i32) {
        for m in funcs {
            if !self.test_all(&m.conds) {
                continue;
            }
            match &m.func {
                Func::SetCount { add, count: n } => {
                    let v = n.int(self.rng);
                    *count = if *add { *count + v } else { v };
                }
                Func::ApplyBonus(bonus) => {
                    let level = i32::from(self.ctx.fortune);
                    *count = match bonus {
                        Bonus::OreDrops => {
                            if level > 0 {
                                let b = (self.rng.next_int(level as u32 + 2) as i32 - 1).max(0);
                                *count * (b + 1)
                            } else {
                                *count
                            }
                        }
                        Bonus::Uniform(mult) => {
                            *count + self.rng.next_int((*mult as i32 * level + 1) as u32) as i32
                        }
                        Bonus::Binomial(extra, p) => {
                            let rounds = level + *extra as i32;
                            let mut c = *count;
                            for _ in 0..rounds {
                                if self.rng.next_float() < *p {
                                    c += 1;
                                }
                            }
                            c
                        }
                    };
                }
                Func::Limit { min, max } => {
                    if let Some(min) = min {
                        *count = (*count).max(*min as i32);
                    }
                    if let Some(max) = max {
                        *count = (*count).min(*max as i32);
                    }
                }
                Func::Nop => {}
                Func::ExplosionDecay => {
                    if let Some(radius) = self.ctx.explosion_radius {
                        let kept = (0..(*count).max(0))
                            .filter(|_| self.rng.next_float() <= 1.0 / radius)
                            .count();
                        *count = kept as i32;
                    }
                }
            }
        }
    }

    /// Collects the singleton entries `e` expands to; returns whether it succeeded.
    fn expand<'t>(&mut self, e: &'t Entry, out: &mut Vec<&'t Entry>) -> bool {
        if !self.test_all(&e.conds) {
            return false;
        }
        match &e.kind {
            Kind::Item(_) | Kind::Empty => out.push(e),
            Kind::Alternatives(children) => {
                for c in children {
                    if self.expand(c, out) {
                        return true;
                    }
                }
                return false;
            }
            Kind::Group(children) => {
                for c in children {
                    self.expand(c, out);
                }
            }
            Kind::Sequence(children) => {
                for c in children {
                    if !self.expand(c, out) {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn run(&mut self, table: &Table) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = Vec::new();
        for pool in &table.pools {
            if !self.test_all(&pool.conds) {
                continue;
            }
            let rolls = pool.rolls.int(self.rng);
            for _ in 0..rolls {
                let mut singles = Vec::new();
                for e in &pool.entries {
                    self.expand(e, &mut singles);
                }
                let total: u32 = singles.iter().map(|e| e.weight).sum();
                let chosen = match singles.len() {
                    0 => continue,
                    1 => singles[0],
                    _ if total == 0 => continue,
                    _ => {
                        let mut pick = self.rng.next_int(total);
                        let mut found = singles[0];
                        for e in &singles {
                            if pick < e.weight {
                                found = e;
                                break;
                            }
                            pick -= e.weight;
                        }
                        found
                    }
                };
                let Kind::Item(item) = chosen.kind else {
                    continue;
                };
                let mut count = 1;
                self.apply(&chosen.funcs, &mut count);
                self.apply(&pool.funcs, &mut count);
                self.apply(&table.funcs, &mut count);
                let max = i32::from(crate::items::max_stack_size(item)).max(1);
                while count > 0 {
                    let part = count.min(max);
                    out.push((item, part as u32));
                    count -= part;
                }
            }
        }
        out
    }
}

/// Items dropped when `state` is broken. Returns `(item id, count)` stacks (never above the
/// item's maximum stack size); empty for blocks without a loot table. Location-dependent
/// conditions cannot pass without a world view.
pub fn block_drops(state: BlockState, ctx: &LootContext, rng: &mut dyn LootRng) -> Vec<(u32, u32)> {
    block_drops_at(state, ctx, BlockPos::new(0, 0, 0), &|_| None, rng)
}

/// Evaluates loot at `origin`, using `block_at` for block predicates offset from that position.
pub fn block_drops_at(
    state: BlockState,
    ctx: &LootContext,
    origin: BlockPos,
    block_at: &dyn Fn(BlockPos) -> Option<BlockState>,
    rng: &mut dyn LootRng,
) -> Vec<(u32, u32)> {
    let table = crate::blocks::block_id(state)
        .and_then(|id| tables().by_block.get(usize::from(id)))
        .and_then(Option::as_ref);
    match table {
        Some(table) => Eval {
            state,
            ctx,
            rng,
            origin,
            block_at,
        }
        .run(table),
        None => Vec::new(),
    }
}

/// True if the block has a loot table.
pub fn has_table(state: BlockState) -> bool {
    crate::blocks::block_id(state)
        .and_then(|id| tables().by_block.get(usize::from(id)))
        .is_some_and(Option::is_some)
}
