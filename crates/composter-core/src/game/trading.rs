//! Merchant offers (`MerchantOffer`, `MerchantOffers`), the vanilla trade tables, how a villager
//! or wandering trader draws its offers, their prices and the villager's gossip.
//!
//! Everything here is plain data and functions of an explicit random source, so the tests can
//! pin every rule; the entities that use it are in [`super::mobs::villager`] and the window in
//! [`super::merchant`].
//!
//! Follows Java Edition 26.3: the trade sets are data (`VillagerTrades`, `TradeSets`; see
//! `composter_data::trades`). A set draws a fixed number of trades (two, or five for the wandering
//! trader's common set and three for the master librarian) without duplicates; trades whose
//! item function discards them (a map needs a structure to find, a wrong villager type) are
//! skipped and the draw goes on.

use std::collections::BTreeMap;
use std::sync::Arc;

use composter_data::enchantments;
use composter_data::items;
use composter_data::trades::{self, Modifier, TradeDef};
use composter_nbt::{Compound, Tag};
use composter_world::{ItemDiskComponents, ItemStack};
use uuid::Uuid;

use super::arrows::{stack_from_nbt, stack_to_nbt};
use super::rng::Rng;
use crate::potion;

/// `VillagerData.NEXT_LEVEL_XP_THRESHOLDS`: the experience needed to leave level `n` (1-based).
const NEXT_LEVEL_XP: [i32; 5] = [0, 10, 70, 150, 250];

/// `VillagerData.canLevelUp`.
pub(super) fn can_level_up(level: i32) -> bool {
    (1..5).contains(&level)
}

/// `VillagerData.getMaxXpPerLevel`: the experience at which the villager leaves `level`.
pub(super) fn max_xp_for_level(level: i32) -> i32 {
    if can_level_up(level) {
        NEXT_LEVEL_XP[level as usize]
    } else {
        0
    }
}

// ---- professions and villager types ----

/// `minecraft:villager_profession`, by protocol id.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
pub(super) enum Profession {
    None = 0,
    Armorer,
    Butcher,
    Cartographer,
    Cleric,
    Farmer,
    Fisherman,
    Fletcher,
    Leatherworker,
    Librarian,
    Mason,
    Nitwit,
    Shepherd,
    Toolsmith,
    Weaponsmith,
}

pub(super) const PROFESSIONS: [Profession; 15] = [
    Profession::None,
    Profession::Armorer,
    Profession::Butcher,
    Profession::Cartographer,
    Profession::Cleric,
    Profession::Farmer,
    Profession::Fisherman,
    Profession::Fletcher,
    Profession::Leatherworker,
    Profession::Librarian,
    Profession::Mason,
    Profession::Nitwit,
    Profession::Shepherd,
    Profession::Toolsmith,
    Profession::Weaponsmith,
];

impl Profession {
    pub fn id(self) -> u8 {
        self as u8
    }

    /// Path of the registry key (`armorer`).
    pub fn name(self) -> &'static str {
        match self {
            Profession::None => "none",
            Profession::Armorer => "armorer",
            Profession::Butcher => "butcher",
            Profession::Cartographer => "cartographer",
            Profession::Cleric => "cleric",
            Profession::Farmer => "farmer",
            Profession::Fisherman => "fisherman",
            Profession::Fletcher => "fletcher",
            Profession::Leatherworker => "leatherworker",
            Profession::Librarian => "librarian",
            Profession::Mason => "mason",
            Profession::Nitwit => "nitwit",
            Profession::Shepherd => "shepherd",
            Profession::Toolsmith => "toolsmith",
            Profession::Weaponsmith => "weaponsmith",
        }
    }

    pub fn from_name(name: &str) -> Option<Profession> {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        PROFESSIONS.iter().copied().find(|p| p.name() == name)
    }

    /// The `acquirable job site` block kinds of the profession (`PoiTypes`); empty for none
    /// and nitwit.
    pub fn job_site_blocks(self) -> &'static [&'static str] {
        match self {
            Profession::Armorer => &["minecraft:blast_furnace"],
            Profession::Butcher => &["minecraft:smoker"],
            Profession::Cartographer => &["minecraft:cartography_table"],
            Profession::Cleric => &["minecraft:brewing_stand"],
            Profession::Farmer => &["minecraft:composter"],
            Profession::Fisherman => &["minecraft:barrel"],
            Profession::Fletcher => &["minecraft:fletching_table"],
            Profession::Leatherworker => &[
                "minecraft:cauldron",
                "minecraft:lava_cauldron",
                "minecraft:water_cauldron",
                "minecraft:powder_snow_cauldron",
            ],
            Profession::Librarian => &["minecraft:lectern"],
            Profession::Mason => &["minecraft:stonecutter"],
            Profession::Shepherd => &["minecraft:loom"],
            Profession::Toolsmith => &["minecraft:smithing_table"],
            Profession::Weaponsmith => &["minecraft:grindstone"],
            Profession::None | Profession::Nitwit => &[],
        }
    }

    /// The profession a job site block gives (`VillagerProfession.acquirableJobSite`).
    pub fn for_job_site(block: &str) -> Option<Profession> {
        PROFESSIONS
            .iter()
            .copied()
            .find(|p| p.job_site_blocks().contains(&block))
    }

    /// The trade set of `level` (`VillagerProfession.getTrades`); `None` without trades.
    pub fn trade_set(self, level: i32) -> Option<String> {
        if matches!(self, Profession::None | Profession::Nitwit) || !(1..=5).contains(&level) {
            return None;
        }
        Some(format!("{}/level_{level}", self.name()))
    }
}

/// `minecraft:villager_type` ids: desert, jungle, plains, savanna, snow, swamp, taiga.
pub(super) const TYPE_PLAINS: u8 = 2;

pub(super) fn villager_type_name(kind: u8) -> &'static str {
    trades::VILLAGER_TYPES
        .get(usize::from(kind))
        .copied()
        .unwrap_or("plains")
}

pub(super) fn villager_type_from_name(name: &str) -> Option<u8> {
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    trades::VILLAGER_TYPES
        .iter()
        .position(|t| *t == name)
        .map(|p| p as u8)
}

/// `VillagerType.byBiome`: the type of the villagers of a biome (plains for the rest).
pub(super) fn villager_type_for_biome(biome: &str) -> u8 {
    let name = biome.strip_prefix("minecraft:").unwrap_or(biome);
    let kind = match name {
        "badlands" | "desert" | "eroded_badlands" | "wooded_badlands" => "desert",
        "bamboo_jungle" | "jungle" | "sparse_jungle" => "jungle",
        "savanna_plateau" | "savanna" | "windswept_savanna" => "savanna",
        "deep_frozen_ocean" | "frozen_ocean" | "frozen_river" | "ice_spikes" | "snowy_beach"
        | "snowy_taiga" | "snowy_plains" | "grove" | "snowy_slopes" | "frozen_peaks"
        | "jagged_peaks" => "snow",
        "swamp" | "mangrove_swamp" => "swamp",
        "old_growth_spruce_taiga" | "old_growth_pine_taiga" | "windswept_gravelly_hills"
        | "windswept_hills" | "taiga" | "windswept_forest" => "taiga",
        _ => "plains",
    };
    villager_type_from_name(kind).unwrap_or(TYPE_PLAINS)
}

// ---- offers ----

/// What a trade asks for: an item, and for the water bottle trade also its potion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Cost {
    pub item: u32,
    pub count: u8,
    /// `potion_contents` must be plain water.
    pub water: bool,
}

impl Cost {
    pub fn new(item: u32, count: u8) -> Self {
        Self {
            item,
            count,
            water: false,
        }
    }

    /// `ItemCost.test`: the item and, where required, its components.
    pub fn test(&self, stack: &ItemStack) -> bool {
        stack.item == self.item
            && (!self.water || potion::contents_of(stack).is_some_and(|c| c.is("water")))
    }

    /// The stack this cost stands for (what the client shows).
    pub fn stack(&self, count: u8) -> ItemStack {
        let mut stack = ItemStack::new(self.item, count.max(1));
        if self.water {
            potion::set_contents(&mut stack, Some(&potion::PotionContents::of_potion("water")));
        }
        stack
    }
}

/// This server’s current Java MerchantOffers encoder allows at most 64 entries.
pub(super) const OFFER_LIMIT: usize = 64;

/// `MerchantOffer`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Offer {
    pub cost_a: Cost,
    pub cost_b: Option<Cost>,
    pub result: ItemStack,
    pub uses: i32,
    pub max_uses: i32,
    pub reward_exp: bool,
    pub special_price_diff: i32,
    pub demand: i32,
    pub price_multiplier: f32,
    pub xp: i32,
}

impl Offer {
    pub fn new(
        cost_a: Cost,
        cost_b: Option<Cost>,
        result: ItemStack,
        max_uses: i32,
        xp: i32,
        price_multiplier: f32,
    ) -> Self {
        Self {
            cost_a,
            cost_b,
            result,
            uses: 0,
            max_uses,
            reward_exp: true,
            special_price_diff: 0,
            demand: 0,
            price_multiplier,
            xp,
        }
    }

    /// `getModifiedCostCount`: the base price plus the demand surcharge plus the special price
    /// (reputation, hero of the village), at least 1 and at most one stack.
    pub fn cost_a_count(&self) -> u8 {
        let base = i32::from(self.cost_a.count);
        let demand_diff =
            (base.wrapping_mul(self.demand) as f32 * self.price_multiplier).floor().max(0.0) as i32;
        let max = i32::from(items::max_stack_size(self.cost_a.item).max(1));
        base.wrapping_add(demand_diff).wrapping_add(self.special_price_diff).clamp(1, max) as u8
    }

    /// The first payment as the client shows it.
    pub fn cost_a_stack(&self) -> ItemStack {
        self.cost_a.stack(self.cost_a_count())
    }

    /// `getCostB`: the second payment is never repriced.
    pub fn cost_b_stack(&self) -> Option<ItemStack> {
        self.cost_b.as_ref().map(|c| c.stack(c.count))
    }

    pub fn is_out_of_stock(&self) -> bool {
        self.uses >= self.max_uses
    }

    pub fn needs_restock(&self) -> bool {
        self.uses > 0
    }

    /// `updateDemand`: more uses than half the stock raise the demand, fewer lower it.
    pub fn update_demand(&mut self) {
        self.demand = self.demand.wrapping_add(self.uses).wrapping_sub(self.max_uses.wrapping_sub(self.uses));
    }

    /// `satisfiedBy`.
    pub fn satisfied_by(&self, a: Option<&ItemStack>, b: Option<&ItemStack>) -> bool {
        let Some(a) = a else { return false };
        if !self.cost_a.test(a) || a.count < self.cost_a_count() {
            return false;
        }
        match &self.cost_b {
            None => b.is_none(),
            Some(cost) => b.is_some_and(|b| cost.test(b) && b.count >= cost.count),
        }
    }

    /// `take`: uses up the payment from the two stacks; false (and nothing taken) if they do not
    /// satisfy the offer. Emptied stacks become `None`.
    pub fn take(&self, a: &mut Option<ItemStack>, b: &mut Option<ItemStack>) -> bool {
        if !self.satisfied_by(a.as_ref(), b.as_ref()) {
            return false;
        }
        shrink(a, self.cost_a_count());
        if let Some(cost) = &self.cost_b {
            shrink(b, cost.count);
        }
        true
    }
}

fn shrink(slot: &mut Option<ItemStack>, by: u8) {
    if let Some(stack) = slot {
        if stack.count <= by {
            *slot = None;
        } else {
            stack.count -= by;
        }
    }
}

/// `MerchantOffers.getRecipeFor`: the offer the two payment stacks buy (a hint `> 0` names the
/// offer to check first and only).
pub(super) fn recipe_for(
    offers: &[Offer],
    a: Option<&ItemStack>,
    b: Option<&ItemStack>,
    hint: usize,
) -> Option<usize> {
    if hint > 0 && hint < offers.len() {
        return offers[hint].satisfied_by(a, b).then_some(hint);
    }
    offers.iter().position(|o| o.satisfied_by(a, b))
}

// ---- drawing offers ----

/// What a draw depends on besides the random source.
#[derive(Clone, Copy, Default)]
pub(super) struct TradeContext {
    /// The villager's type (`merchant_predicate` of boats and banners); `None` for a trader.
    pub villager_type: Option<u8>,
}

/// How many trades a set draws (`TradeSet.amount`).
pub(super) fn trades_per_set(set: &str) -> usize {
    match set {
        "wandering_trader/common" => 5,
        "librarian/level_5" => 3,
        _ => 2,
    }
}

/// `AbstractVillager.addOffersFromTradeSet` (no duplicates): draws `amount` offers of `set`.
#[cfg(test)]
pub(super) fn offers_from_set(set: &str, ctx: TradeContext, rng: &mut Rng) -> Vec<Offer> {
    offers_from_set_with(set, ctx, rng, &mut |_| false)
}

/// Fills the result of an exploration map offer (`ExplorationMapFunction`): `false` when no
/// structure is near, which discards the offer.
pub(super) type MapResolver<'a> = &'a mut dyn FnMut(&mut ItemStack) -> bool;

/// [`offers_from_set`] with the world's answer for exploration map trades.
pub(super) fn offers_from_set_with(
    set: &str,
    ctx: TradeContext,
    rng: &mut Rng,
    resolve: MapResolver<'_>,
) -> Vec<Offer> {
    let mut left: Vec<&'static TradeDef> = trades::set(set).iter().collect();
    let wanted = trades_per_set(set);
    let mut offers = Vec::new();
    while offers.len() < wanted && !left.is_empty() {
        let def = left.remove(rng.below(left.len() as u32) as usize);
        if let Some(offer) = make_offer(def, ctx, rng, &mut *resolve) {
            offers.push(offer);
        }
    }
    offers
}

/// The enchantments an item trade may roll (`on_traded_equipment` = everything but treasure).
fn non_treasure() -> Vec<u32> {
    (0..enchantments::COUNT)
        .filter(|&id| enchantments::rules(id).is_some_and(|r| !r.treasure))
        .collect()
}

/// The enchantments a book trade may roll (`tradeable`: non-treasure plus binding and vanishing
/// curse, frost walker and mending).
fn tradeable() -> Vec<u32> {
    let extra = [
        "minecraft:binding_curse",
        "minecraft:vanishing_curse",
        "minecraft:frost_walker",
        "minecraft:mending",
    ];
    (0..enchantments::COUNT)
        .filter(|&id| {
            enchantments::rules(id).is_some_and(|r| !r.treasure)
                || enchantments::name(id).is_some_and(|n| extra.contains(&n))
        })
        .collect()
}

/// `WeightedRandom.getRandomItem`.
fn weighted_pick(rng: &mut Rng, list: &[(u16, u8)]) -> Option<(u16, u8)> {
    let weight = |id: u16| {
        enchantments::rules(u32::from(id)).map_or(0, |r| i32::from(r.weight))
    };
    let total: i32 = list.iter().map(|(id, _)| weight(*id)).sum();
    if total <= 0 {
        return None;
    }
    let mut pick = rng.below(total as u32) as i32;
    for &(id, level) in list {
        pick -= weight(id);
        if pick < 0 {
            return Some((id, level));
        }
    }
    None
}

/// `EnchantmentHelper.selectEnchantment` over the candidate enchantments `source`.
pub(super) fn select_enchantments(
    rng: &mut Rng,
    stack: &ItemStack,
    cost: i32,
    source: &[u32],
) -> Vec<(u16, u8)> {
    let enchantability = i32::from(enchantments::enchantability(stack.item));
    if enchantability == 0 {
        return Vec::new();
    }
    let mut cost = cost
        + 1
        + rng.below((enchantability / 4 + 1) as u32) as i32
        + rng.below((enchantability / 4 + 1) as u32) as i32;
    let span = (rng.next_f32() + rng.next_f32() - 1.0) * 0.15;
    cost = ((cost as f32 + cost as f32 * span).round() as i32).max(1);
    let mut pool: Vec<(u16, u8)> = Vec::new();
    for &id in source {
        let (Some(rules), Some(max)) = (enchantments::rules(id), enchantments::max_level(id))
        else {
            continue;
        };
        if !rules.is_primary(stack.item) {
            continue;
        }
        for level in (1..=i32::from(max)).rev() {
            if cost >= rules.min_cost_at(level) && cost <= rules.max_cost_at(level) {
                pool.push((id as u16, level as u8));
                break;
            }
        }
    }
    let mut results = Vec::new();
    if pool.is_empty() {
        return results;
    }
    results.extend(weighted_pick(rng, &pool));
    while rng.below(50) as i32 <= cost {
        if let Some(&(last, _)) = results.last() {
            pool.retain(|&(id, _)| enchantments::compatible(u32::from(last), u32::from(id)));
        }
        if pool.is_empty() {
            break;
        }
        results.extend(weighted_pick(rng, &pool));
        cost /= 2;
    }
    results
}

fn set_component(stack: &mut ItemStack, key: &str, value: Tag) {
    let mut components = potion::components_of(stack);
    components.insert(key, value);
    let mut meta = stack.meta.as_deref().cloned().unwrap_or_default();
    meta.disk_components = ItemDiskComponents::from_nbt(components).ok();
    stack.meta = Some(Arc::new(meta));
}

/// `DyeColor.getTextureDiffuseColor` of the 16 colours in wool order.
const DYE_RGB: [i32; 16] = [
    16383998, 16351261, 13061821, 3847130, 16701501, 8439583, 15961002, 4673362, 10329495,
    1481884, 8991416, 3949738, 8606770, 6192150, 11546150, 1908001,
];

/// `DyedItemColor.applyDyes` on an undyed item.
pub(super) fn dye_mix(dyes: &[usize]) -> i32 {
    let (mut r, mut g, mut b, mut intensity) = (0i32, 0i32, 0i32, 0i32);
    for &d in dyes {
        let c = DYE_RGB[d % 16];
        let (cr, cg, cb) = (c >> 16 & 0xFF, c >> 8 & 0xFF, c & 0xFF);
        intensity += cr.max(cg).max(cb);
        r += cr;
        g += cg;
        b += cb;
    }
    let n = dyes.len().max(1) as i32;
    let (r, g, b) = (r / n, g / n, b / n);
    let average = intensity as f32 / n as f32;
    let result = r.max(g).max(b) as f32;
    let scale = |v: i32| (v as f32 * average / result) as i32;
    scale(r) << 16 | scale(g) << 8 | scale(b)
}

/// The suspicious stew effects of the farmer's trade: (effect, seconds or ticks).
const STEW_EFFECTS: [(&str, i32); 6] = [
    ("minecraft:night_vision", 5),
    ("minecraft:jump_boost", 8),
    ("minecraft:weakness", 7),
    ("minecraft:blindness", 6),
    ("minecraft:poison", 14),
    ("minecraft:saturation", 7),
];

/// Potions a tipped arrow trade may roll (`PotionTags.TRADEABLE`).
const TRADEABLE_POTIONS: [&str; 41] = [
    "wind_charged",
    "oozing",
    "infested",
    "weaving",
    "night_vision",
    "long_night_vision",
    "invisibility",
    "long_invisibility",
    "fire_resistance",
    "long_fire_resistance",
    "leaping",
    "long_leaping",
    "strong_leaping",
    "slowness",
    "long_slowness",
    "strong_slowness",
    "turtle_master",
    "long_turtle_master",
    "strong_turtle_master",
    "swiftness",
    "long_swiftness",
    "strong_swiftness",
    "water_breathing",
    "long_water_breathing",
    "healing",
    "strong_healing",
    "harming",
    "strong_harming",
    "poison",
    "long_poison",
    "strong_poison",
    "regeneration",
    "long_regeneration",
    "strong_regeneration",
    "strength",
    "long_strength",
    "strong_strength",
    "weakness",
    "long_weakness",
    "slow_falling",
    "long_slow_falling",
];

/// `VillagerTrade.getOffer`: the offer of `def`, or `None` when its predicate fails or its item
/// function discards it.
pub(super) fn make_offer(
    def: &TradeDef,
    ctx: TradeContext,
    rng: &mut Rng,
    resolve: MapResolver<'_>,
) -> Option<Offer> {
    if !def.villager_types.is_empty()
        && !ctx.villager_type.is_some_and(|t| def.villager_types.contains(&t))
    {
        return None;
    }
    let mut result = ItemStack::new(def.gives, def.gives_count);
    let mut additional = 0i32;
    match def.modifier {
        Modifier::None => {}
        Modifier::ExplorerMap => {
            if !resolve(&mut result) {
                return None;
            }
        }
        Modifier::EnchantItem => {
            let levels = 5 + rng.below(15) as i32;
            let chosen = select_enchantments(rng, &result, levels, &non_treasure());
            if chosen.is_empty() {
                return None;
            }
            result = super::enchanting::enchanted(&result, &chosen);
            additional += levels;
        }
        Modifier::EnchantBook => {
            let options = tradeable();
            let id = *options.get(rng.below(options.len() as u32) as usize)?;
            let max = enchantments::max_level(id)?;
            let level = 1 + rng.below(u32::from(max)) as i32;
            let book = ItemStack::new(items::id("minecraft:book")?, 1);
            result = super::enchanting::enchanted(&book, &[(id as u16, level as u8)]);
            additional += 2 + rng.below((5 + level * 10) as u32) as i32 + 3 * level;
            if def.double_price && enchantments::rules(id).is_some_and(|r| r.treasure) {
                additional *= 2;
            }
        }
        Modifier::Dyed => {
            let dyes = 1 + 1 + (0..2).filter(|_| rng.next_f32() < 0.75).count() - 1;
            let picked: Vec<usize> = (0..dyes).map(|_| rng.below(16) as usize).collect();
            set_component(&mut result, "minecraft:dyed_color", Tag::Int(dye_mix(&picked)));
        }
        Modifier::Stew => {
            let (effect, duration) = STEW_EFFECTS[rng.below(STEW_EFFECTS.len() as u32) as usize];
            let ticks = if effect == "minecraft:saturation" {
                duration
            } else {
                duration * 20
            };
            let entry = Compound::new()
                .with("id", effect)
                .with("duration", ticks);
            set_component(
                &mut result,
                "minecraft:suspicious_stew_effects",
                Tag::List(vec![Tag::Compound(entry)]),
            );
        }
        Modifier::TippedArrow => {
            let name = TRADEABLE_POTIONS[rng.below(TRADEABLE_POTIONS.len() as u32) as usize];
            potion::set_contents(&mut result, Some(&potion::PotionContents::of_potion(name)));
        }
        Modifier::LongInvisibility => {
            potion::set_contents(
                &mut result,
                Some(&potion::PotionContents::of_potion("long_invisibility")),
            );
        }
    }
    let max = i32::from(items::max_stack_size(def.wants).max(1));
    let count = (i32::from(def.wants_count) + additional).clamp(0, max);
    if count < 1 {
        return None;
    }
    let mut cost_a = Cost::new(def.wants, count as u8);
    cost_a.water = def.wants_water_bottle;
    let cost_b = match def.wants2 {
        Some((item, n)) if n >= 1 => Some(Cost::new(item, n)),
        Some(_) => return None,
        None => None,
    };
    Some(Offer::new(
        cost_a,
        cost_b,
        result,
        def.max_uses.max(1),
        def.xp.max(0),
        def.price_multiplier.max(0.0),
    ))
}

// ---- gossip ----

/// `GossipType`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum GossipType {
    MajorNegative,
    MinorNegative,
    MinorPositive,
    MajorPositive,
    Trading,
}

const GOSSIP_TYPES: [GossipType; 5] = [
    GossipType::MajorNegative,
    GossipType::MinorNegative,
    GossipType::MinorPositive,
    GossipType::MajorPositive,
    GossipType::Trading,
];

impl GossipType {
    pub fn id(self) -> &'static str {
        match self {
            GossipType::MajorNegative => "major_negative",
            GossipType::MinorNegative => "minor_negative",
            GossipType::MinorPositive => "minor_positive",
            GossipType::MajorPositive => "major_positive",
            GossipType::Trading => "trading",
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    pub fn event_name(self) -> &'static str {
        match self {
            GossipType::MajorNegative => "MAJOR_NEGATIVE",
            GossipType::MinorNegative => "MINOR_NEGATIVE",
            GossipType::MinorPositive => "MINOR_POSITIVE",
            GossipType::MajorPositive => "MAJOR_POSITIVE",
            GossipType::Trading => "TRADING",
        }
    }

    pub fn from_id(id: &str) -> Option<GossipType> {
        GOSSIP_TYPES.iter().copied().find(|t| t.id() == id)
    }

    pub fn weight(self) -> i32 {
        match self {
            GossipType::MajorNegative => -5,
            GossipType::MinorNegative => -1,
            GossipType::MinorPositive => 1,
            GossipType::MajorPositive => 5,
            GossipType::Trading => 1,
        }
    }

    pub fn max(self) -> i32 {
        match self {
            GossipType::MajorNegative => 100,
            GossipType::MinorNegative => 200,
            GossipType::MinorPositive => 25,
            GossipType::MajorPositive => 20,
            GossipType::Trading => 25,
        }
    }

    fn decay_per_day(self) -> i32 {
        match self {
            GossipType::MajorNegative => 10,
            GossipType::MinorNegative => 20,
            GossipType::MinorPositive => 1,
            GossipType::MajorPositive => 0,
            GossipType::Trading => 2,
        }
    }

    fn decay_per_transfer(self) -> i32 {
        match self {
            GossipType::MajorNegative => 10,
            GossipType::MinorNegative => 20,
            GossipType::MinorPositive => 5,
            GossipType::MajorPositive => 20,
            GossipType::Trading => 20,
        }
    }
}

/// `GossipContainer`: what one villager thinks of each entity, by gossip type.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Gossips {
    entries: BTreeMap<Uuid, [i32; 5]>,
}

/// Values below this are forgotten (`GossipContainer.DISCARD_THRESHOLD`).
const DISCARD_THRESHOLD: i32 = 2;

impl Gossips {
    /// `getReputation`: the weighted sum over the gossip about `target`.
    pub fn reputation(&self, target: Uuid) -> i32 {
        self.entries.get(&target).map_or(0, |values| {
            GOSSIP_TYPES
                .iter()
                .map(|t| values[t.index()] * t.weight())
                .sum()
        })
    }

    pub fn get(&self, target: Uuid, kind: GossipType) -> i32 {
        self.entries.get(&target).map_or(0, |v| v[kind.index()])
    }

    /// Sets one value outright (a plugin changed what `VillagerReputationChangeEvent` computed), with the
    /// cap and the forgetting threshold of [`Gossips::add`].
    pub fn set(&mut self, target: Uuid, kind: GossipType, value: i32) {
        let values = self.entries.entry(target).or_default();
        values[kind.index()] = value.clamp(0, kind.max());
        if values[kind.index()] < DISCARD_THRESHOLD {
            values[kind.index()] = 0;
        }
        if values.iter().all(|&v| v == 0) {
            self.entries.remove(&target);
        }
    }

    /// `add`: sums into an existing value (a sum above the maximum keeps the larger of the maximum
    /// and the old value), then caps at the maximum and forgets what is below 2.
    pub fn add(&mut self, target: Uuid, kind: GossipType, amount: i32) {
        let values = self.entries.entry(target).or_default();
        let old = values[kind.index()];
        let merged = if old == 0 {
            amount
        } else {
            let sum = old + amount;
            if sum > kind.max() { kind.max().max(old) } else { sum }
        };
        values[kind.index()] = merged.min(kind.max());
        if values[kind.index()] < DISCARD_THRESHOLD {
            values[kind.index()] = 0;
        }
        if values.iter().all(|&v| v == 0) {
            self.entries.remove(&target);
        }
    }

    /// `decay` (once a day): every value loses its daily decay and is forgotten below 2.
    pub fn decay(&mut self) {
        self.entries.retain(|_, values| {
            for kind in GOSSIP_TYPES {
                let v = &mut values[kind.index()];
                if *v == 0 {
                    continue;
                }
                *v -= kind.decay_per_day();
                if *v < DISCARD_THRESHOLD {
                    *v = 0;
                }
            }
            values.iter().any(|&v| v != 0)
        });
    }

    /// Entries whose values would change in a simulated decay or gossip exchange.
    /// Return owned data so callbacks run without any borrow of an NPC or its map.
    pub fn changes_to(&self, next: &Self) -> Vec<(Uuid, GossipType, i32, i32)> {
        let mut changes = Vec::new();
        let added = next.entries.keys().filter(|id| !self.entries.contains_key(id));
        for &id in self.entries.keys().chain(added) {
            for kind in GOSSIP_TYPES {
                let before = self.get(id, kind);
                let after = next.get(id, kind);
                if before != after {
                    changes.push((id, kind, before, after));
                }
            }
        }
        changes
    }

    fn unpack(&self) -> Vec<(Uuid, GossipType, i32)> {
        let mut out = Vec::new();
        for (target, values) in &self.entries {
            for kind in GOSSIP_TYPES {
                if values[kind.index()] != 0 {
                    out.push((*target, kind, values[kind.index()]));
                }
            }
        }
        out
    }

    /// `transferFrom`: learns up to `max` weighted random entries of `source` (each loses its
    /// per-transfer decay; what stays below 2 is not learned). Returns how many different
    /// entries were picked.
    pub fn transfer_from(&mut self, source: &Gossips, rng: &mut Rng, max: usize) -> usize {
        let entries = source.unpack();
        if entries.is_empty() {
            return 0;
        }
        let weights: Vec<i32> = entries
            .iter()
            .map(|(_, kind, value)| (value * kind.weight()).abs())
            .collect();
        let total: i32 = weights.iter().sum();
        if total <= 0 {
            return 0;
        }
        let mut chosen = Vec::new();
        for _ in 0..max {
            let mut roll = rng.below(total as u32) as i32;
            let mut index = 0;
            for (i, w) in weights.iter().enumerate() {
                if roll < *w {
                    index = i;
                    break;
                }
                roll -= w;
            }
            if !chosen.contains(&index) {
                chosen.push(index);
            }
        }
        for &i in &chosen {
            let (target, kind, value) = entries[i];
            let decayed = value - kind.decay_per_transfer();
            if decayed >= DISCARD_THRESHOLD {
                let slot = &mut self.entries.entry(target).or_default()[kind.index()];
                *slot = (*slot).max(decayed);
            }
        }
        chosen.len()
    }

    /// The `Gossips` NBT list (`{Target: [I; 4], Type, Value}`).
    pub fn to_nbt(&self) -> Tag {
        Tag::List(
            self.unpack()
                .into_iter()
                .map(|(target, kind, value)| {
                    Tag::Compound(
                        Compound::new()
                            .with("Target", uuid_to_ints(target))
                            .with("Type", kind.id())
                            .with("Value", value),
                    )
                })
                .collect(),
        )
    }

    pub fn from_nbt(tag: Option<&Tag>) -> Gossips {
        let mut out = Gossips::default();
        let Some(Tag::List(list)) = tag else {
            return out;
        };
        for entry in list.iter().filter_map(Tag::as_compound) {
            let (Some(Tag::IntArray(target)), Some(kind), Some(value)) = (
                entry.get("Target"),
                entry.get_str("Type").and_then(GossipType::from_id),
                entry.get_i32("Value"),
            ) else {
                continue;
            };
            if let Some(target) = uuid_from_ints(target)
                && value > 0
            {
                out.entries.entry(target).or_default()[kind.index()] = value;
            }
        }
        out
    }
}

pub(super) fn uuid_to_ints(id: Uuid) -> Vec<i32> {
    let v = id.as_u128();
    vec![
        (v >> 96) as i32,
        (v >> 64) as i32,
        (v >> 32) as i32,
        v as i32,
    ]
}

pub(super) fn uuid_from_ints(ints: &[i32]) -> Option<Uuid> {
    let [a, b, c, d] = <[i32; 4]>::try_from(ints).ok()?;
    Some(Uuid::from_u128(
        (u128::from(a as u32) << 96)
            | (u128::from(b as u32) << 64)
            | (u128::from(c as u32) << 32)
            | u128::from(d as u32),
    ))
}

// ---- offers in NBT ----

fn cost_to_nbt(cost: &Cost, count: u8) -> Option<Compound> {
    let mut out = Compound::new()
        .with("id", items::name(cost.item)?)
        .with("count", i32::from(count));
    if cost.water {
        let components = Compound::new().with("minecraft:potion_contents", "minecraft:water");
        out.insert("components", Tag::Compound(components));
    }
    Some(out)
}

fn cost_from_nbt(tag: &Compound) -> Option<Cost> {
    let item = items::id(tag.get_str("id")?)?;
    let count = u8::try_from(tag.get_i32("count").unwrap_or(1).clamp(1, 99)).ok()?;
    let water = match tag.get("components") {
        Some(Tag::Compound(c)) => c.get("minecraft:potion_contents").is_some(),
        _ => false,
    };
    Some(Cost { item, count, water })
}

/// `MerchantOffers.CODEC`: `{Recipes: [...]}`.
pub(super) fn offers_to_nbt(offers: &[Offer]) -> Compound {
    let recipes = offers
        .iter()
        .filter_map(|o| {
            let mut entry = Compound::new()
                .with("buy", Tag::Compound(cost_to_nbt(&o.cost_a, o.cost_a.count)?))
                .with("sell", Tag::Compound(stack_to_nbt(&o.result)?))
                .with("uses", o.uses)
                .with("maxUses", o.max_uses)
                .with("rewardExp", o.reward_exp)
                .with("specialPrice", o.special_price_diff)
                .with("demand", o.demand)
                .with("priceMultiplier", o.price_multiplier)
                .with("xp", o.xp);
            if let Some(b) = &o.cost_b {
                entry.insert("buyB", Tag::Compound(cost_to_nbt(b, b.count)?));
            }
            Some(Tag::Compound(entry))
        })
        .collect();
    Compound::new().with("Recipes", Tag::List(recipes))
}

pub(super) fn offers_from_nbt(tag: &Compound) -> Vec<Offer> {
    let Some(Tag::List(list)) = tag.get("Recipes") else {
        return Vec::new();
    };
    let int = |c: &Compound, key: &str, default: i32| match c.get(key) {
        Some(Tag::Int(v)) => *v,
        Some(Tag::Short(v)) => i32::from(*v),
        Some(Tag::Byte(v)) => i32::from(*v),
        _ => default,
    };
    list.iter()
        .filter_map(Tag::as_compound)
        .filter_map(|c| {
            let cost_a = cost_from_nbt(c.get("buy")?.as_compound()?)?;
            let result = stack_from_nbt(c.get("sell")?.as_compound()?)?;
            let cost_b = c.get("buyB").and_then(Tag::as_compound).and_then(cost_from_nbt);
            Some(Offer {
                cost_a,
                cost_b,
                result,
                uses: int(c, "uses", 0),
                max_uses: int(c, "maxUses", 4).max(1),
                reward_exp: !matches!(c.get("rewardExp"), Some(Tag::Byte(0))),
                special_price_diff: int(c, "specialPrice", 0),
                demand: int(c, "demand", 0),
                price_multiplier: match c.get("priceMultiplier") {
                    Some(Tag::Float(v)) => *v,
                    Some(Tag::Double(v)) => *v as f32,
                    _ => 0.0,
                },
                xp: int(c, "xp", 1),
            })
        })
        .collect()
}
