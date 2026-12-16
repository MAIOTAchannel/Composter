//! Villagers and wandering traders (`Villager`, `WanderingTrader`).
//!
//! - **State** ([`Npc`]): profession, type and level (`VillagerData`), experience, offers, gossip,
//!   food, inventory and restock bookkeeping. Stored in the entity's NBT under the vanilla keys
//!   (`VillagerData`, `Offers`, `Xp`, `Gossips`, `FoodLevel`, `LastRestock`, `LastGossipDecay`,
//!   `RestocksToday`, `Inventory`; the trader's `DespawnDelay`), the rest of the record round-trips
//!   through `EntityCommon.extra` like every other species.
//! - **Points of interest**: an unemployed villager claims the nearest free job site block within
//!   48 blocks (straight line, no path finding) and takes its profession; a villager without a
//!   home claims a free bed; a bell is the meeting point. A villager that loses its job site
//!   loses the profession only while it is level 1 and has never traded (`xp == 0`).
//! - **Day**: idle until 2000, work (the job site) until 9000, meet at the bell until 11000, idle
//!   until 12000, then rest at home. Restock happens twice a day at the job site.
//! - **Other**: flees zombies, eats from its inventory, breeds with 12 food points and a free bed,
//!   shares gossip, calls an iron golem, turns into a witch under lightning and into a zombie
//!   villager (and back, [`Game::villager_from_zombie_villager`]).

use composter_data::{blocks, entities, items};
use composter_nbt::{Compound, Tag};
use composter_world::{BlockPos, Difficulty, EffectInstance, ItemStack};
use uuid::Uuid;

use super::species::Walk;
use super::village_life;
use super::{BABY_TICKS, BREED_COOLDOWN, Mob, distance_squared};
use crate::game::Game;
use crate::game::arrows::{stack_from_nbt, stack_to_nbt};
use crate::game::rng::Rng;
use crate::game::trading::{
    self, GossipType, Gossips, Offer, Profession, TradeContext, offers_from_nbt,
    offers_to_nbt,
};
use crate::session::{NpcState, Position};

/// `Villager.POI` search radius for jobs, beds and bells.
const POI_RADIUS: i32 = 48;
/// The ticks between two gossip exchanges (`GOSSIP_COOLDOWN`).
const GOSSIP_COOLDOWN: u64 = 1200;
/// Ticks between two gossip decays (a day).
const DAY: u64 = 24_000;
/// How long a trader stays (`WanderingTraderSpawner`).
pub(in crate::game) const TRADER_DESPAWN: i32 = 48_000;

/// The state of one villager or wandering trader.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::game) struct Npc {
    /// False for the wandering trader.
    pub villager: bool,
    pub profession: Profession,
    pub vtype: u8,
    pub level: i32,
    pub xp: i32,
    /// `None` until the offers were first asked for.
    pub offers: Option<Vec<Offer>>,
    pub gossips: Gossips,
    pub food: i32,
    /// Empty slots remain stable while the carrier is loaded. Like
    /// SimpleContainer, InventoryCarrier persists only the occupied stacks.
    pub inventory: [Option<ItemStack>; 8],
    pub last_restock: u64,
    pub last_restock_day: u64,
    pub restocks_today: i32,
    pub last_gossip_decay: u64,
    /// Bukkit's per-villager interval. Not the timestamp in LastGossipDecay.
    pub gossip_decay_time: u64,
    pub last_gossip: u64,
    /// `VillagerDataFinalized`.
    pub finalized: bool,
    pub job_site: Option<BlockPos>,
    pub home: Option<BlockPos>,
    pub meeting: Option<BlockPos>,
    /// The player in the merchant window.
    pub trading: Option<Uuid>,
    pub last_traded: Option<Uuid>,
    /// Game time of the last time the villager rested at its bed.
    pub last_slept: Option<u64>,
    /// Trader: ticks until it leaves (0: stays).
    pub despawn_delay: i32,
    pub wander_target: Option<BlockPos>,
    pub unhappy_until: u64,
    next_scan: u64,
    /// `HEARD_BELL_TIME` or a raid: the villager hides at its bed until this tick.
    pub hide_until: u64,
    /// The farmland spot a farmer walks to (`HarvestFarmland`).
    pub farm_target: Option<BlockPos>,
    /// `GOLEM_DETECTED_RECENTLY` until this tick.
    pub golem_detected_until: u64,
    /// `HURT_BY` / `HURT_BY_ENTITY`: the villager panics until this tick and runs from `hurt_from`.
    pub hurt_until: u64,
    pub hurt_from: Option<Position>,
    /// In bed (`isSleeping`): it cannot be traded with and does not breed.
    pub sleeping: bool,
}

impl Npc {
    pub fn new_villager(vtype: u8) -> Npc {
        Npc {
            villager: true,
            profession: Profession::None,
            vtype,
            level: 1,
            xp: 0,
            offers: None,
            gossips: Gossips::default(),
            food: 0,
            inventory: Default::default(),
            last_restock: 0,
            last_restock_day: 0,
            restocks_today: 0,
            last_gossip_decay: 0,
            gossip_decay_time: DAY,
            last_gossip: 0,
            finalized: false,
            job_site: None,
            home: None,
            meeting: None,
            trading: None,
            last_traded: None,
            last_slept: None,
            despawn_delay: 0,
            wander_target: None,
            unhappy_until: 0,
            next_scan: 0,
            hide_until: 0,
            farm_target: None,
            golem_detected_until: 0,
            hurt_until: 0,
            hurt_from: None,
            sleeping: false,
        }
    }

    pub fn new_trader() -> Npc {
        Npc {
            villager: false,
            ..Npc::new_villager(trading::TYPE_PLAINS)
        }
    }

    pub fn state(&self) -> NpcState {
        NpcState {
            villager: self.villager,
            profession: self.profession.id(),
            villager_type: self.vtype,
            level: self.level,
            xp: self.xp,
            unhappy: false,
        }
    }

    fn context(&self) -> TradeContext {
        TradeContext {
            villager_type: self.villager.then_some(self.vtype),
        }
    }

    /// `AbstractVillager.getOffers`: the offers, drawn on first use.
    #[cfg(test)]
    pub fn offers_mut(&mut self, rng: &mut Rng) -> &mut Vec<Offer> {
        self.offers_mut_with(rng, &mut |_| false)
    }

    /// [`Self::offers_mut`] with the world's answer for exploration map trades.
    pub fn offers_mut_with(&mut self, rng: &mut Rng, resolve: trading::MapResolver<'_>) -> &mut Vec<Offer> {
        if self.offers.is_none() {
            self.offers = Some(Vec::new());
            self.update_trades_with(rng, resolve);
        }
        self.offers.as_mut().expect("offers exist")
    }

    /// `updateTrades`: adds the offers of the villager's level (all three sets for a trader).
    pub fn update_trades_with(&mut self, rng: &mut Rng, resolve: trading::MapResolver<'_>) {
        let ctx = self.context();
        let sets: Vec<String> = if self.villager {
            self.profession
                .trade_set(self.level)
                .into_iter()
                .collect()
        } else {
            ["buying", "uncommon", "common"]
                .iter()
                .map(|s| format!("wandering_trader/{s}"))
                .collect()
        };
        let list = self.offers.get_or_insert_with(Vec::new);
        for set in sets {
            let remaining = trading::OFFER_LIMIT.saturating_sub(list.len());
            if remaining == 0 {
                break;
            }
            list.extend(trading::offers_from_set_with(&set, ctx, rng, &mut *resolve).into_iter().take(remaining));
        }
    }

    /// `Villager.updateSpecialPrices`: the reputation and hero of the village discounts for one
    /// player.
    pub fn update_special_prices(&mut self, player: Uuid, hero: Option<u8>) {
        let reputation = self.gossips.reputation(player);
        let Some(offers) = self.offers.as_mut() else {
            return;
        };
        for offer in offers.iter_mut() {
            offer.special_price_diff = 0;
        }
        if reputation != 0 {
            for offer in offers.iter_mut() {
                offer.special_price_diff = offer.special_price_diff.wrapping_sub(
                    (reputation as f32 * offer.price_multiplier).floor() as i32,
                );
            }
        }
        if let Some(amplifier) = hero {
            let modifier = 0.3 + 0.0625 * f32::from(amplifier);
            for offer in offers.iter_mut() {
                let price = (modifier * f32::from(offer.cost_a.count)).floor() as i32;
                offer.special_price_diff = offer.special_price_diff.wrapping_sub(price.max(1));
            }
        }
    }

    /// `resetSpecialPriceDiff` for every offer (nobody is trading any more).
    pub fn clear_special_prices(&mut self) {
        for offer in self.offers.iter_mut().flatten() {
            offer.special_price_diff = 0;
        }
    }

    fn needs_restock(&self) -> bool {
        self.offers.iter().flatten().any(Offer::needs_restock)
    }

    fn allowed_to_restock(&self, now: u64) -> bool {
        self.restocks_today == 0 || (self.restocks_today < 2 && now > self.last_restock + 2400)
    }

    /// `Villager.restock`.
    pub fn restock(&mut self, now: u64) {
        for offer in self.offers.iter_mut().flatten() {
            offer.update_demand();
        }
        for offer in self.offers.iter_mut().flatten() {
            offer.uses = 0;
        }
        self.last_restock = now;
        self.restocks_today += 1;
    }

    /// `Villager.catchUpDemand`: the restocks a day missed still count for the demand.
    fn catch_up_demand(&mut self) {
        let missed = 2 - self.restocks_today;
        if missed > 0 {
            for offer in self.offers.iter_mut().flatten() {
                offer.uses = 0;
            }
        }
        for _ in 0..missed.max(0) {
            for offer in self.offers.iter_mut().flatten() {
                offer.update_demand();
            }
        }
    }

    /// `Villager.shouldRestock`: refreshes the daily counter and says whether to restock now.
    pub fn should_restock(&mut self, now: u64, day: u64) -> bool {
        let mut new_day = now > self.last_restock + 12_000;
        new_day |= self.last_restock_day > 0 && day > self.last_restock_day;
        self.last_restock_day = day;
        if new_day {
            self.last_restock = now;
            self.catch_up_demand();
            self.restocks_today = 0;
        }
        self.allowed_to_restock(now) && self.needs_restock()
    }

    /// `Villager.shouldIncreaseLevel`.
    fn should_level_up(&self) -> bool {
        trading::can_level_up(self.level) && self.xp >= trading::max_xp_for_level(self.level)
    }

    /// `rewardTradeXp` without the orb: adds the offer's experience and levels up when due.
    /// Returns whether the villager levelled up.
    #[cfg(test)]
    pub fn reward_trade_xp(&mut self, xp: i32, rng: &mut Rng) -> bool {
        self.reward_trade_xp_with(xp, rng, &mut |_| false)
    }

    pub fn reward_trade_xp_with(&mut self, xp: i32, rng: &mut Rng, resolve: trading::MapResolver<'_>) -> bool {
        if !self.villager {
            return false;
        }
        self.xp = self.xp.wrapping_add(xp);
        if self.should_level_up() {
            self.level += 1;
            self.update_trades_with(rng, resolve);
            return true;
        }
        false
    }

    // ---- NBT ----

    /// Writes the entity data under the vanilla keys.
    pub fn store(&self, extra: &mut Compound) {
        if self.villager {
            let data = Compound::new()
                .with("type", format!("minecraft:{}", trading::villager_type_name(self.vtype)))
                .with("profession", format!("minecraft:{}", self.profession.name()))
                .with("level", self.level);
            extra.insert("VillagerData", Tag::Compound(data));
            extra.insert("VillagerDataFinalized", self.finalized);
            extra.insert("Xp", self.xp);
            extra.insert("FoodLevel", self.food.clamp(0, 127) as i8);
            extra.insert("Gossips", self.gossips.to_nbt());
            extra.insert("LastRestock", self.last_restock as i64);
            extra.insert("LastGossipDecay", self.last_gossip_decay as i64);
            if self.gossip_decay_time != DAY {
                extra.insert("mcs_gossip_decay_time", self.gossip_decay_time as i64);
            } else {
                extra.0.remove("mcs_gossip_decay_time");
            }
            extra.insert("RestocksToday", self.restocks_today);
        } else {
            extra.insert("DespawnDelay", self.despawn_delay);
            if let Some(t) = self.wander_target {
                extra.insert("wander_target", vec![t.x, t.y, t.z]);
            }
        }
        if let Some(offers) = &self.offers {
            extra.insert("Offers", Tag::Compound(offers_to_nbt(offers)));
        }
        let stacks: Vec<Tag> = self
            .inventory
            .iter()
            .flatten()
            .filter_map(stack_to_nbt)
            .map(Tag::Compound)
            .collect();
        if !stacks.is_empty() {
            extra.insert("Inventory", Tag::List(stacks));
        } else {
            extra.0.remove("Inventory");
        }
        for (key, pos) in [
            ("mcs_job_site", self.job_site),
            ("mcs_home", self.home),
            ("mcs_meeting", self.meeting),
        ] {
            match pos {
                Some(p) => {
                    extra.insert(key, vec![p.x, p.y, p.z]);
                }
                None => {
                    extra.0.remove(key);
                }
            }
        }
    }

    /// Reads what [`store`](Self::store) wrote (and what a vanilla world has).
    pub fn load(villager: bool, extra: &Compound) -> Npc {
        let mut npc = if villager {
            Npc::new_villager(trading::TYPE_PLAINS)
        } else {
            Npc::new_trader()
        };
        let long = |key: &str| match extra.get(key) {
            Some(Tag::Long(v)) => (*v).max(0) as u64,
            Some(Tag::Int(v)) => (*v).max(0) as u64,
            _ => 0,
        };
        let pos = |key: &str| match extra.get(key) {
            Some(Tag::IntArray(v)) if v.len() == 3 => Some(BlockPos::new(v[0], v[1], v[2])),
            _ => None,
        };
        if villager && let Some(Tag::Compound(d)) = extra.get("VillagerData") {
            npc.vtype = d
                .get_str("type")
                .and_then(trading::villager_type_from_name)
                .unwrap_or(trading::TYPE_PLAINS);
            npc.profession = d
                .get_str("profession")
                .and_then(Profession::from_name)
                .unwrap_or(Profession::None);
            npc.level = d.get_i32("level").unwrap_or(1).clamp(1, 5);
        }
        npc.finalized = matches!(extra.get("VillagerDataFinalized"), Some(Tag::Byte(1)));
        npc.xp = extra.get_i32("Xp").unwrap_or(0).max(0);
        npc.food = match extra.get("FoodLevel") {
            Some(Tag::Byte(v)) => i32::from(*v).max(0),
            _ => 0,
        };
        npc.gossips = Gossips::from_nbt(extra.get("Gossips"));
        npc.last_restock = long("LastRestock");
        npc.last_gossip_decay = long("LastGossipDecay");
        if let Some(Tag::Long(ticks)) = extra.get("mcs_gossip_decay_time")
            && let Ok(interval) = u64::try_from(*ticks)
        {
            npc.gossip_decay_time = interval;
        }
        npc.restocks_today = extra.get_i32("RestocksToday").unwrap_or(0).max(0);
        npc.despawn_delay = extra.get_i32("DespawnDelay").unwrap_or(0);
        npc.wander_target = pos("wander_target");
        if let Some(Tag::Compound(o)) = extra.get("Offers") {
            npc.offers = Some(offers_from_nbt(o));
        }
        if let Some(Tag::List(list)) = extra.get("Inventory") {
            for stack in list.iter().filter_map(Tag::as_compound).filter_map(stack_from_nbt) {
                village_life::add_to_inventory(&mut npc, stack);
            }
        }
        npc.job_site = pos("mcs_job_site");
        npc.home = pos("mcs_home");
        npc.meeting = pos("mcs_meeting");
        npc
    }

    /// The keys [`store`](Self::store) writes: what a conversion carries over.
    pub const KEYS: [&'static str; 12] = [
        "VillagerData",
        "VillagerDataFinalized",
        "Xp",
        "FoodLevel",
        "Gossips",
        "LastRestock",
        "LastGossipDecay",
        "mcs_gossip_decay_time",
        "RestocksToday",
        "Offers",
        "Inventory",
        "DespawnDelay",
    ];

    /// `FoodLevel` plus the food in the inventory, in food points.
    pub fn food_points(&self) -> i32 {
        self.food
            + self
                .inventory
                .iter()
                .flatten()
                .map(|s| food_value(s.item) * i32::from(s.count))
                .sum::<i32>()
    }
}

/// `VILLAGER_FOOD`: what villagers eat and breed on.
fn food_value(item: u32) -> i32 {
    match items::name(item) {
        Some("minecraft:bread") => 4,
        Some("minecraft:potato" | "minecraft:carrot" | "minecraft:beetroot") => 1,
        _ => 0,
    }
}

/// `Zombie.killedEntity`: whether a zombie's kill of a villager turns it into a zombie villager.
/// Normal difficulty converts half of them, Hard all, Easy and Peaceful none.
pub(in crate::game) fn zombie_infects(difficulty: Difficulty, rng: &mut Rng) -> bool {
    match difficulty {
        Difficulty::Hard => true,
        Difficulty::Normal => rng.below(2) == 0,
        _ => false,
    }
}

fn block_pos_of(p: Position) -> BlockPos {
    BlockPos::new(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32)
}

fn centre(p: BlockPos) -> Position {
    Position {
        x: f64::from(p.x) + 0.5,
        y: f64::from(p.y),
        z: f64::from(p.z) + 0.5,
    }
}

fn is_bed_head(state: composter_world::BlockState) -> bool {
    blocks::name(state).is_some_and(|n| n.ends_with("_bed"))
        && blocks::properties(state).any(|(k, v)| k == "part" && v == "head")
}

impl Game {
    /// The data of a new villager or trader at `position`, `None` for other species.
    pub(in crate::game) fn new_npc(&mut self, name: &str, position: Position) -> Option<Box<Npc>> {
        match name {
            "minecraft:villager" => {
                let biome = self.biome_at(block_pos_of(position));
                let vtype = biome
                    .as_deref()
                    .map_or(trading::TYPE_PLAINS, trading::villager_type_for_biome);
                Some(Box::new(Npc::new_villager(vtype)))
            }
            "minecraft:wandering_trader" => Some(Box::new(Npc::new_trader())),
            _ => None,
        }
    }

    /// Other villagers' job sites, homes (to keep claims unique).
    fn claimed(&self, skip: i32, pick: impl Fn(&Npc) -> Option<BlockPos>) -> Vec<BlockPos> {
        self.mobs
            .iter()
            .filter(|(other, _)| **other != skip)
            .filter_map(|(_, m)| m.npc.as_deref().and_then(&pick))
            .collect()
    }

    /// Every block within `POI_RADIUS` (and `dy` up and down) of `origin` whose state `want`
    /// accepts, nearest first.
    fn scan_pois(
        &self,
        origin: BlockPos,
        dy: i32,
        want: impl Fn(composter_world::BlockState) -> bool,
    ) -> Vec<BlockPos> {
        let mut found = Vec::new();
        let limit = f64::from(POI_RADIUS * POI_RADIUS);
        for x in origin.x - POI_RADIUS..=origin.x + POI_RADIUS {
            for z in origin.z - POI_RADIUS..=origin.z + POI_RADIUS {
                let dx = f64::from(x - origin.x);
                let dz = f64::from(z - origin.z);
                if dx * dx + dz * dz > limit {
                    continue;
                }
                if !self
                    .chunks
                    .is_loaded(BlockPos::new(x, origin.y, z).chunk())
                {
                    continue;
                }
                for y in origin.y - dy..=origin.y + dy {
                    let pos = BlockPos::new(x, y, z);
                    if self.chunks.block_at(pos).is_some_and(&want) {
                        found.push(pos);
                    }
                }
            }
        }
        let at = centre(origin);
        found.sort_by(|a, b| {
            distance_squared(centre(*a), at).total_cmp(&distance_squared(centre(*b), at))
        });
        found
    }

    /// The nearest free job site block for `profession` (any profession when `None`).
    pub(in crate::game) fn find_job_site(
        &self,
        id: i32,
        profession: Option<Profession>,
    ) -> Option<(BlockPos, Profession)> {
        let origin = block_pos_of(self.mobs.get(&id)?.position);
        let taken = self.claimed(id, |n| n.job_site);
        let kind = |state| {
            blocks::name(state)
                .and_then(Profession::for_job_site)
                .filter(|p| profession.is_none_or(|want| want == *p))
        };
        let sites = self.scan_pois(origin, 8, |s| kind(s).is_some());
        sites
            .into_iter()
            .find(|p| !taken.contains(p))
            .and_then(|p| Some((p, kind(self.chunks.block_at(p)?)?)))
    }

    /// An unemployed villager takes the profession of the nearest free job site
    /// (`AcquirePoi` + `AssignProfessionFromJobSite`). True when it got one.
    pub(in crate::game) fn claim_job_site(&mut self, id: i32) -> bool {
        let Some(m) = self.mobs.get(&id) else {
            return false;
        };
        let Some(npc) = m.npc.as_deref() else {
            return false;
        };
        if !npc.villager || m.baby_ticks > 0 || npc.profession != Profession::None {
            return false;
        }
        let Some((site, profession)) = self.find_job_site(id, None) else {
            return false;
        };
        // `VillagerCareerChangeEvent` (EMPLOYED): a plugin may pick another profession or veto the job.
        let Some(picked) = self.villager_career_change(id, profession.name(), "EMPLOYED") else {
            return false;
        };
        let profession = super::super::trading::PROFESSIONS
            .iter()
            .copied()
            .find(|p| p.name() == picked)
            .unwrap_or(profession);
        let npc = self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap();
        npc.profession = profession;
        npc.job_site = Some(site);
        npc.offers = None;
        npc.level = 1;
        true
    }

    /// A villager that has a profession again looks for its own kind of job site.
    fn reclaim_job_site(&mut self, id: i32) {
        let profession = self.mobs[&id].npc.as_deref().map(|n| n.profession);
        if let Some(p) = profession
            && !matches!(p, Profession::None | Profession::Nitwit)
            && let Some((site, _)) = self.find_job_site(id, Some(p))
        {
            self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().job_site = Some(site);
        }
    }

    /// `ResetProfession`: after the job site vanished a villager with no experience becomes
    /// unemployed again.
    fn job_site_lost(&mut self, id: i32) {
        let npc = self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap();
        npc.job_site = None;
        if npc.level <= 1 && npc.xp == 0 && npc.profession != Profession::Nitwit {
            // `VillagerCareerChangeEvent` (LOSING_JOB): a plugin may keep the job (or pick another one).
            let Some(picked) = self.villager_career_change(id, Profession::None.name(), "LOSING_JOB") else {
                return;
            };
            let profession = super::super::trading::PROFESSIONS
                .iter()
                .copied()
                .find(|p| p.name() == picked)
                .unwrap_or(Profession::None);
            let npc = self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap();
            npc.profession = profession;
            npc.offers = None;
        }
    }

    fn claim_home(&mut self, id: i32) {
        let Some(origin) = self.mobs.get(&id).map(|m| block_pos_of(m.position)) else {
            return;
        };
        let taken = self.claimed(id, |n| n.home);
        let beds = self.scan_pois(origin, 8, is_bed_head);
        if let Some(bed) = beds.into_iter().find(|b| !taken.contains(b)) {
            self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().home = Some(bed);
        }
    }

    fn claim_meeting(&mut self, id: i32) {
        let Some(origin) = self.mobs.get(&id).map(|m| block_pos_of(m.position)) else {
            return;
        };
        let bells =
            self.scan_pois(origin, 8, |s| blocks::name(s) == Some("minecraft:bell"));
        if let Some(bell) = bells.first().copied() {
            self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().meeting = Some(bell);
        }
    }

    /// Beds within reach that no villager has claimed.
    fn free_beds(&self, id: i32) -> usize {
        let Some(origin) = self.mobs.get(&id).map(|m| block_pos_of(m.position)) else {
            return 0;
        };
        let taken = self.claimed(id, |n| n.home);
        self.scan_pois(origin, 8, is_bed_head)
            .into_iter()
            .filter(|b| !taken.contains(b))
            .count()
    }

    fn day_time(&self) -> u64 {
        self.world.time_of_day % DAY
    }

    /// Where the villager wants to be now (the schedule of `Schedule.VILLAGER_DEFAULT`).
    fn npc_goal(&self, npc: &Npc, time: u64) -> Option<Position> {
        let target = match time {
            2000..9000 => npc.job_site,
            9000..11000 => npc.meeting,
            12000.. => npc.home,
            _ => None,
        };
        target.map(centre)
    }

    pub(in crate::game) fn tick_npc(&mut self, id: i32) {
        self.tick_burning(id);
        let ticks = self.ticks;
        let Some(m) = self.mobs.get_mut(&id) else {
            return;
        };
        if m.health <= 0.0 {
            return;
        }
        if !m.flag("AgeLocked") {
            m.baby_ticks = m.baby_ticks.saturating_sub(1);
            m.breed_cooldown = m.breed_cooldown.saturating_sub(1);
        }
        let npc = m.npc.as_deref_mut().expect("npc ticked");
        if npc.despawn_delay > 0 && npc.trading.is_none() {
            npc.despawn_delay -= 1;
            if npc.despawn_delay == 0 {
                self.mobs.remove(&id);
                return;
            }
        }
        let trading = npc.trading.is_some();
        if npc.villager && ticks >= npc.last_gossip_decay.saturating_add(npc.gossip_decay_time) {
            npc.last_gossip_decay = ticks;
            let mut next = npc.gossips.clone();
            next.decay();
            if !self.apply_gossip_changes(id, "DECAY", next) {
                return;
            }
        }
        if (ticks + id as u64).is_multiple_of(20) {
            self.npc_slow_tick(id);
        }
        if !self.mobs.contains_key(&id) || self.zombie_attacks(id) || !self.mobs.contains_key(&id) {
            return;
        }
        let Some(m) = self.mobs.get(&id) else {
            return;
        };
        if trading {
            self.walk(id, Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false });
            return;
        }
        let position = m.position;
        let speed = f64::from(m.attributes.speed);
        let panicking_hurt = ticks < m.npc.as_deref().map_or(0, |n| n.hurt_until);
        // `WakeUp`: the schedule leaves REST at dawn, and a hurt villager gets out of bed.
        if self.mobs[&id].npc.as_deref().is_some_and(|n| n.sleeping) {
            if self.day_time() < 12_000 || panicking_hurt {
                self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().sleeping = false;
            } else {
                self.walk(id, Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false });
                return;
            }
        }
        // Flee from zombies and illagers inside their `VillagerHostilesSensor` range.
        let threat = self
            .mobs
            .values()
            .filter(|o| o.alive())
            .filter_map(|o| {
                let range = village_life::hostile_range(o.name)?;
                let d = distance_squared(position, o.position);
                (d < range * range).then_some((d, o.position))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let threat = threat.map(|(_, from)| from).or_else(|| {
            let n = self.mobs[&id].npc.as_deref()?;
            (ticks < n.hurt_until).then_some(n.hurt_from).flatten()
        });
        if let Some(from) = threat {
            // `getPanicPackage`: running away at 1.5 times the walking speed modifier (0.5); every
            // 100 ticks `VillagerPanicTrigger` asks for a golem with only 3 villagers agreeing.
            if self.mobs[&id].npc.as_deref().is_some_and(|n| n.villager) && (ticks + id as u64).is_multiple_of(100) {
                self.spawn_golem_if_needed(id, 3);
            }
            let heading = self.flee_heading(id, from, 16.0, 0.9);
            self.walk(id, Walk { heading: Some(heading), speed: speed * 0.75, swim_to: None, climber: false, hop: false });
            return;
        }
        if self.mobs[&id].npc.as_deref().is_some_and(|n| n.villager) {
            // Contact pickup already ran before the goals, including panic.
            // A bell or a raid sends the villager to its bed.
            if let Some(bed) = self.npc_hide_goal(id) {
                match bed {
                    Some(bed) => self.npc_walk_to(id, bed, speed * 0.75, 1.5),
                    None => self.npc_walk_to(id, position, 0.0, 1.0e9),
                }
                return;
            }
            if let Some(item) = self.npc_wanted_item(id) {
                self.npc_walk_to(id, item, speed * 0.3, 0.5);
                return;
            }
            if let Some(crop) = self.npc_work_goal(id) {
                self.npc_walk_to(id, crop, speed * 0.3, 0.8);
                return;
            }
        }
        let npc = self.mobs[&id].npc.as_deref().unwrap();
        let goal = self.npc_goal(npc, self.day_time());
        if let Some(goal) = goal {
            let (dx, dz) = (goal.x - position.x, goal.z - position.z);
            if dx.hypot(dz) > 1.5 {
                let heading = self.steer_heading(id, goal, 0.6, false).0;
                self.walk(id, Walk { heading: Some(heading), speed: speed * 0.5, swim_to: None, climber: false, hop: false });
            } else {
                self.walk(id, Walk { heading: None, speed: 0.0, swim_to: None, climber: false, hop: false });
            }
            return;
        }
        let heading = self.wander_heading(id);
        self.walk(id, Walk { heading, speed: speed * 0.3, swim_to: None, climber: false, hop: false });
    }

    /// A zombie next to the villager hits it once a second; a blow that would kill it turns
    /// the villager into a zombie villager on the difficulty's odds (`Zombie.killedEntity`).
    /// True when the villager is gone.
    fn zombie_attacks(&mut self, id: i32) -> bool {
        if !self.mobs[&id].npc.as_deref().is_some_and(|n| n.villager) {
            return false;
        }
        let now = self.ticks;
        let me = &self.mobs[&id];
        let (position, health) = (me.position, me.health);
        let Some((zombie, from, damage)) = self
            .mobs
            .iter()
            .filter(|(_, o)| {
                o.alive()
                    && is_zombie(o.name)
                    && now >= o.next_attack_at
                    && distance_squared(position, o.position) < 4.0
            })
            .map(|(&zid, o)| (zid, o.position, o.attributes.damage))
            .next()
        else {
            return false;
        };
        self.mobs.get_mut(&zombie).unwrap().next_attack_at = now + 20;
        if health <= damage && self.zombie_killed_villager(id).is_some() {
            return true;
        }
        self.hurt_mob(id, from, damage);
        false
    }

    /// Everything a villager does once a second: bookkeeping, points of interest, food, restock,
    /// gossip, breeding.
    fn npc_slow_tick(&mut self, id: i32) {
        let now = self.ticks;
        let time = self.day_time();
        let day = self.world.time_of_day / DAY + 1;
        if !self.mobs[&id].npc.as_deref().unwrap().villager {
            return;
        }
        // Points of interest, throttled.
        let due = {
            let npc = self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap();
            let due = now >= npc.next_scan;
            if due {
                npc.next_scan = now + 200;
            }
            due
        };
        let adult = self.mobs[&id].baby_ticks == 0;
        if due && adult {
            let (profession, site) = {
                let n = self.mobs[&id].npc.as_deref().unwrap();
                (n.profession, n.job_site)
            };
            if let Some(site) = site
                && !self
                    .chunks
                    .block_at(site)
                    .and_then(blocks::name)
                    .and_then(Profession::for_job_site)
                    .is_some_and(|p| p == profession)
            {
                self.job_site_lost(id);
            }
            let profession = self.mobs[&id].npc.as_deref().unwrap().profession;
            if profession == Profession::None {
                self.claim_job_site(id);
            } else if self.mobs[&id].npc.as_deref().unwrap().job_site.is_none() {
                self.reclaim_job_site(id);
            }
            if self.mobs[&id].npc.as_deref().unwrap().home.is_none() {
                self.claim_home(id);
            }
            if self.mobs[&id].npc.as_deref().unwrap().meeting.is_none() {
                self.claim_meeting(id);
            }
        }
        let position = self.mobs[&id].position;
        let mut restock_due = false;
        let npc = self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap();
        // Eat until full (12 points) from the inventory.
        while npc.food < 12 {
            let Some(slot) = npc.inventory.iter_mut().find(|s| s.as_ref().is_some_and(|s| food_value(s.item) > 0)) else {
                break;
            };
            let stack = slot.as_mut().expect("food slot");
            npc.food += food_value(stack.item);
            stack.count -= 1;
            if stack.count == 0 {
                *slot = None;
            }
        }
        // Rest at the bed at night.
        if let Some(home) = npc.home
            && time >= 12_000
            && distance_squared(position, centre(home)) < 4.0
        {
            npc.last_slept = Some(now);
            npc.sleeping = distance_squared(position, centre(home)) < 2.25 && npc.trading.is_none();
        }
        // Restock at the job site while working.
        if let Some(site) = npc.job_site
            && (2000..9000).contains(&time)
            && distance_squared(position, centre(site)) < 9.0
            && npc.trading.is_none()
            && npc.should_restock(now, day)
        {
            restock_due = true;
        } else if npc.trading.is_none() {
            // The day counter still runs away from the job site.
            npc.should_restock(now, day);
        }
        if restock_due {
            self.restock_villager(id, now);
        }
        self.npc_gossip(id);
        if !self.mobs.contains_key(&id) {
            return;
        }
        self.npc_breed(id);
        self.npc_share(id);
        self.npc_farm(id);
    }

    /// `Villager.gossip`: with a villager within 5 blocks, once per 1200 ticks.
    fn npc_gossip(&mut self, id: i32) {
        let now = self.ticks;
        let position = self.mobs[&id].position;
        let me = self.mobs[&id].npc.as_deref().unwrap();
        if now < me.last_gossip + GOSSIP_COOLDOWN && me.last_gossip != 0 {
            return;
        }
        let partner = self
            .mobs
            .iter()
            .filter(|(other, o)| {
                let other = **other;
                other != id
                    && o.alive()
                    && o.npc.as_deref().is_some_and(|n| {
                        n.villager && (n.last_gossip == 0 || now >= n.last_gossip + GOSSIP_COOLDOWN)
                    })
                    && distance_squared(position, o.position) < 25.0
            })
            .map(|(&other, _)| other)
            .min();
        let Some(other) = partner else { return };
        let source = self.mobs[&other].npc.as_deref().unwrap().gossips.clone();
        let me = self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap();
        let mut next = me.gossips.clone();
        next.transfer_from(&source, &mut self.rng, 10);
        me.last_gossip = now;
        self.mobs.get_mut(&other).unwrap().npc.as_deref_mut().unwrap().last_gossip = now;
        if self.apply_gossip_changes(id, "GOSSIP", next) {
            self.spawn_golem_if_needed(id, 5);
        }
    }

    /// `Villager.spawnGolemIfNeeded` (run after a gossip): a villager that slept in the last day
    /// and has no `GOLEM_DETECTED_RECENTLY` memory asks the villagers in a 10 block box; when
    /// five of them (up to five are asked) also want a golem, one is spawned within 8 blocks
    /// (10 tries, `LEGACY_IRON_GOLEM`: on a solid block, in air or liquid) and every villager
    /// of the box remembers a golem for 600 ticks. A golem within 16 blocks sets that memory
    /// as well (`GolemSensor`).
    pub(in crate::game) fn spawn_golem_if_needed(&mut self, id: i32, needed: usize) {
        let now = self.ticks;
        let position = self.mobs[&id].position;
        let wants = |m: &Mob| {
            m.alive()
                && m.npc.as_deref().is_some_and(|n| {
                    n.villager
                        && n.last_slept.is_some_and(|t| now < t + DAY)
                        && now >= n.golem_detected_until
                })
        };
        if !wants(&self.mobs[&id]) {
            return;
        }
        if self
            .mobs
            .values()
            .any(|m| m.alive() && m.name == "minecraft:iron_golem" && distance_squared(position, m.position) < 256.0)
        {
            // The sensor notices the golem: nobody calls another one for 600 ticks.
            self.mobs.get_mut(&id).unwrap().npc.as_deref_mut().unwrap().golem_detected_until =
                now + 600;
            return;
        }
        let in_box = |m: &Mob| {
            (m.position.x - position.x).abs() <= 10.0
                && (m.position.y - position.y).abs() <= 10.0
                && (m.position.z - position.z).abs() <= 10.0
        };
        let villagers: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.npc.as_deref().is_some_and(|n| n.villager) && in_box(m))
            .map(|(&i, _)| i)
            .collect();
        let agreeing = villagers.iter().filter(|i| wants(&self.mobs[i])).take(5).count();
        if agreeing < needed {
            return;
        }
        let Some(kind) = entities::id("minecraft:iron_golem") else {
            return;
        };
        let origin = block_pos_of(position);
        for _ in 0..10 {
            let x = origin.x + self.rng.below(17) as i32 - 8;
            let z = origin.z + self.rng.below(17) as i32 - 8;
            let Some(y) = (origin.y - 6..=origin.y + 6).rev().find(|&y| {
                let solid_below = self
                    .chunks
                    .block_at(BlockPos::new(x, y - 1, z))
                    .is_some_and(blocks::is_solid_full_cube);
                let passable = |dy: i32| {
                    self.chunks
                        .block_at(BlockPos::new(x, y + dy, z))
                        .is_some_and(|s| !blocks::is_solid(s))
                };
                solid_below && passable(0) && passable(1)
            }) else {
                continue;
            };
            let at = Position {
                x: f64::from(x) + 0.5,
                y: f64::from(y),
                z: f64::from(z) + 0.5,
            };
            if !self.spawn_unobstructed(kind, at) {
                continue;
            }
            if self.spawn_mob(kind, at).is_some() {
                for v in villagers {
                    if let Some(npc) = self.mobs.get_mut(&v).and_then(|m| m.npc.as_deref_mut()) {
                        npc.golem_detected_until = now + 600;
                    }
                }
                return;
            }
        }
    }

    /// `VillagerMakeLove`: two willing adults close together and a free bed make a baby.
    fn npc_breed(&mut self, id: i32) {
        let me = &self.mobs[&id];
        let position = me.position;
        let willing = |m: &Mob| {
            m.alive()
                && m.baby_ticks == 0
                && m.breed_cooldown == 0
                && m.npc
                    .as_deref()
                    .is_some_and(|n| n.villager && !n.sleeping && n.food_points() >= 12)
        };
        if !willing(me) {
            return;
        }
        let partner = self
            .mobs
            .iter()
            .filter(|(other, o)| **other > id && willing(o) && distance_squared(position, o.position) < 9.0)
            .map(|(&other, _)| other)
            .min();
        let Some(other) = partner else { return };
        if self.free_beds(id) == 0 {
            return;
        }
        for who in [id, other] {
            let m = self.mobs.get_mut(&who).unwrap();
            m.breed_cooldown = BREED_COOLDOWN;
            let npc = m.npc.as_deref_mut().unwrap();
            // Giving birth uses up half of the food (`VillagerMakeLove.takeFood`, simplified).
            npc.food = (npc.food - 12).max(0);
        }
        let Some(baby) = self.spawn_baby_mob(self.mobs[&id].kind, position) else {
            return;
        };
        // The child's type: 50 % the biome's, else one of the parents' (`Villager.getBreedOffspring`).
        let (a, b) = (
            self.mobs[&id].npc.as_deref().unwrap().vtype,
            self.mobs[&other].npc.as_deref().unwrap().vtype,
        );
        let roll = self.rng.below(4);
        if let Some(npc) = self.mobs.get_mut(&baby).and_then(|m| m.npc.as_deref_mut())
            && roll != 0
        {
            npc.vtype = if roll == 1 { a } else { b };
        }
        self.breeding_experience(position);
    }

    // ---- interaction ----

    /// A player used a villager or trader (`Villager.mobInteract`): opens the merchant window when
    /// it has trades. True when handled.
    pub(in crate::game) fn interact_npc(&mut self, i: usize, target: i32) -> bool {
        let Some(m) = self.mobs.get(&target) else {
            return false;
        };
        let Some(npc) = m.npc.as_deref() else {
            return false;
        };
        if !m.alive() || npc.trading.is_some() {
            return true;
        }
        // `Villager.mobInteract`: a sleeping villager is not talked to.
        if npc.sleeping {
            return false;
        }
        let villager = npc.villager;
        if m.baby_ticks > 0 {
            self.npc_shake_head(target);
            return true;
        }
        let rng = &mut self.rng;
        let m = self.mobs.get_mut(&target).unwrap();
        let origin = [m.position.x, m.position.y, m.position.z];
        let (maps, generator, dim) = (&mut self.maps, &*self.generator, self.dim);
        let npc = m.npc.as_deref_mut().unwrap();
        let empty = npc
            .offers_mut_with(rng, &mut |s| crate::game::maps::fill_trade_map(maps, generator, dim, origin, s))
            .is_empty();
        if villager && (empty || matches!(npc.profession, Profession::None | Profession::Nitwit)) {
            self.npc_shake_head(target);
            return true;
        }
        self.open_merchant(i, target);
        true
    }

    fn npc_shake_head(&mut self, id: i32) {
        let until = self.ticks + 40;
        if let Some(npc) = self.mobs.get_mut(&id).and_then(|m| m.npc.as_deref_mut()) {
            npc.unhappy_until = until;
        }
    }

    // ---- gossip events ----

    /// Apply only the changed fields after hooks. A callback can remove the villager
    /// or update other gossip; never write a stale copy of the whole table back.
    fn apply_gossip_changes(&mut self, id: i32, reason: &'static str, next: Gossips) -> bool {
        let listening = self.listening();
        let Some(mob) = self.mobs.get_mut(&id) else { return false };
        let uuid = mob.uuid;
        let Some(npc) = mob.npc.as_deref_mut() else { return false };
        if !listening {
            npc.gossips = next;
            return true;
        }
        for (target, kind, old, new) in npc.gossips.changes_to(&next) {
            let result = self.villager_reputation_change(id, target, reason, kind.event_name(), old, new, kind.max());
            let Some(current) = self.mobs.get_mut(&id).filter(|m| m.uuid == uuid && m.alive())
                .and_then(|m| m.npc.as_deref_mut()) else { return false };
            if let Some(value) = result
                && current.gossips.get(target, kind) == old
            {
                current.gossips.set(target, kind, value);
            }
        }
        true
    }

    /// Commands from a live Bukkit Villager. The Java caller fires the cancellable
    /// event before commit because this operation already runs inside an extension.
    pub(in crate::game) fn villager_gossip_op(&mut self, a: &[String]) -> Option<Vec<String>> {
        let [id, who, method, args @ ..] = a else { return None };
        let m = self.mobs.get_mut(&id.parse::<i32>().ok()?)?;
        if m.uuid != Uuid::parse_str(who).ok()? || !m.alive() || m.name != "minecraft:villager" {
            return None;
        }
        let npc = m.npc.as_deref_mut().filter(|n| n.villager)?;
        match (method.as_str(), args) {
            ("interval", []) => Some(vec![npc.gossip_decay_time.to_string()]),
            ("interval", [ticks]) => {
                npc.gossip_decay_time = u64::try_from(ticks.parse::<i64>().ok()?).ok()?;
                Some(Vec::new())
            }
            ("sum", [target]) => Some(vec![npc.gossips.reputation(Uuid::parse_str(target).ok()?).to_string()]),
            ("get", [target, key]) => {
                let kind = GossipType::from_id(key)?;
                let raw = npc.gossips.get(Uuid::parse_str(target).ok()?, kind);
                Some(vec![raw.to_string(), kind.weight().to_string(), kind.max().to_string()])
            }
            ("commit", [target, key, expected, value]) => {
                let target = Uuid::parse_str(target).ok()?;
                let kind = GossipType::from_id(key)?;
                if npc.gossips.get(target, kind) != expected.parse::<i32>().ok()? {
                    return None;
                }
                npc.gossips.set(target, kind, value.parse().ok()?);
                Some(Vec::new())
            }
            _ => None,
        }
    }

    /// `ServerLevel.onReputationEvent` for the villager `id` and `player`.
    pub(in crate::game) fn reputation_event(&mut self, id: i32, player: Uuid, event: Reputation) {
        let Some(npc) = self.mobs.get_mut(&id).and_then(|m| m.npc.as_deref_mut()) else {
            return;
        };
        if !npc.villager {
            return;
        }
        let (name, adds): (&'static str, &[(GossipType, i32)]) = match event {
            Reputation::Trade => ("TRADE", &[(GossipType::Trading, 2)]),
            Reputation::Hurt => ("VILLAGER_HURT", &[(GossipType::MinorNegative, 25)]),
            Reputation::Killed => ("VILLAGER_KILLED", &[(GossipType::MajorNegative, 25)]),
            Reputation::Cured => (
                "ZOMBIE_VILLAGER_CURED",
                &[(GossipType::MajorPositive, 20), (GossipType::MinorPositive, 25)],
            ),
        };
        for &(kind, amount) in adds {
            // `VillagerReputationChangeEvent`: computed first, a plugin may veto or replace the new value.
            let listening = self.listening();
            let Some(npc) = self.mobs.get_mut(&id).and_then(|m| m.npc.as_deref_mut()) else {
                return;
            };
            if !listening {
                npc.gossips.add(player, kind, amount);
                continue;
            }
            let old = npc.gossips.get(player, kind);
            let mut probe = npc.gossips.clone();
            probe.add(player, kind, amount);
            let new = probe.get(player, kind);
            let reputation_type = kind.event_name();
            let Some(value) = self.villager_reputation_change(id, player, name, reputation_type, old, new, kind.max()) else {
                continue;
            };
            let Some(npc) = self.mobs.get_mut(&id).and_then(|m| m.npc.as_deref_mut()) else {
                return;
            };
            if value == new {
                npc.gossips.add(player, kind, amount);
            } else {
                npc.gossips.set(player, kind, value);
            }
        }
    }

    /// A player hurt (and maybe killed) a mob: when it is a villager it and, for a kill, its
    /// neighbours within 16 blocks remember it.
    pub(in crate::game) fn player_hurt_villager(&mut self, id: i32, player: Uuid) {
        let Some(m) = self.mobs.get(&id) else { return };
        if !m.npc.as_deref().is_some_and(|n| n.villager) {
            return;
        }
        let (dead, position) = (m.health <= 0.0 || m.remove_at.is_some(), m.position);
        self.reputation_event(id, player, Reputation::Hurt);
        if dead {
            let witnesses: Vec<i32> = self
                .mobs
                .iter()
                .filter(|(_, o)| {
                    o.alive()
                        && o.npc.as_deref().is_some_and(|n| n.villager)
                        && distance_squared(position, o.position) < 256.0
                })
                .map(|(&other, _)| other)
                .collect();
            for other in witnesses {
                self.reputation_event(other, player, Reputation::Killed);
            }
        }
    }

    // ---- conversions ----

    /// Lightning on a villager (`Villager.thunderHit`): a witch, unless the world is peaceful.
    /// True when the villager was replaced.
    pub(in crate::game) fn thunder_hit_npc(&mut self, id: i32) -> bool {
        if self.world.difficulty == Difficulty::Peaceful
            || !self.mobs.get(&id).is_some_and(|m| m.alive() && m.name == "minecraft:villager")
        {
            return false;
        }
        self.convert_mob_because(id, "minecraft:witch", "LIGHTNING").is_some()
    }

    /// `Zombie.killedEntity`: the zombie killed villager `id`; on the odds of the difficulty it
    /// becomes a zombie villager that keeps the villager's data. Returns the new mob.
    pub(in crate::game) fn zombie_killed_villager(&mut self, id: i32) -> Option<i32> {
        if !self.mobs.get(&id).is_some_and(|m| m.name == "minecraft:villager") {
            return None;
        }
        if !zombie_infects(self.world.difficulty, &mut self.rng) {
            return None;
        }
        self.convert_mob_because(id, "minecraft:zombie_villager", "INFECTION")
    }

    /// The cure of zombie villager `zombie` (`ZombieVillager.finishConversion`): a villager with
    /// the profession, offers, gossip and experience the zombie kept, and the curing player's
    /// gratitude. Returns the villager.
    pub(in crate::game) fn villager_from_zombie_villager(&mut self, zombie: i32) -> Option<i32> {
        self.convert_mob_because(zombie, "minecraft:villager", "CURED")
    }

    /// Called by `convert_mob` after the new mob exists: carries the villager data across a
    /// villager / zombie villager conversion. `data` is what [`take_conversion_data`] read.
    pub(in crate::game) fn apply_conversion_data(&mut self, new: i32, data: Option<Compound>) {
        let Some(data) = data else { return };
        let curer = match data.get("mcs_curer") {
            Some(Tag::IntArray(v)) => trading::uuid_from_ints(v),
            _ => None,
        };
        let Some(m) = self.mobs.get_mut(&new) else {
            return;
        };
        match m.name {
            "minecraft:villager" => {
                let mut npc = Npc::load(true, &data);
                npc.finalized = true;
                if npc.offers.is_none() {
                    npc.offers = None;
                }
                m.npc = Some(Box::new(npc));
                m.persistence_required = true;
                m.synced_appearance = m.appearance();
                if let Some(player) = curer {
                    self.reputation_event(new, player, Reputation::Cured);
                    if let (Some(i), Some(villager)) =
                        (self.player_index(player), self.mob_facts(new))
                    {
                        let zombie = crate::game::predicates::EntityFacts::at(
                            "minecraft:zombie_villager",
                            villager.position,
                            self.dim.key(),
                        );
                        self.fire_trigger(
                            i,
                            "cured_zombie_villager",
                            &crate::game::triggers::Ctx {
                                entities: vec![("zombie", zombie), ("villager", villager)],
                                ..Default::default()
                            },
                        );
                    }
                }
            }
            "minecraft:zombie_villager" => {
                for key in Npc::KEYS {
                    if let Some(v) = data.get(key) {
                        m.common.extra.insert(key, v.clone());
                    }
                }
                m.persistence_required = true;
            }
            _ => {}
        }
    }
}

/// The reputation events of villagers (`ReputationEventType`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum Reputation {
    Trade,
    Hurt,
    Killed,
    Cured,
}

/// What a conversion out of `m` carries (villager: its stored state; zombie villager: the villager
/// keys it kept, plus who cured it).
pub(in crate::game) fn take_conversion_data(m: &Mob) -> Option<Compound> {
    if let Some(npc) = m.npc.as_deref() {
        let mut out = Compound::new();
        npc.store(&mut out);
        return Some(out);
    }
    if m.name == "minecraft:zombie_villager" {
        let mut out = Compound::new();
        for key in Npc::KEYS.iter().chain(["mcs_curer"].iter()) {
            if let Some(v) = m.common.extra.get(key) {
                out.insert(*key, v.clone());
            }
        }
        return Some(out);
    }
    None
}

fn is_zombie(name: &str) -> bool {
    matches!(
        name,
        "minecraft:zombie" | "minecraft:husk" | "minecraft:drowned" | "minecraft:zombie_villager"
    )
}

/// Who `hero` effect applies to: the amplifier of Hero of the Village on a player.
pub(in crate::game) fn hero_amplifier(effects: &[EffectInstance]) -> Option<u8> {
    let id = composter_data::alchemy::effect_by_name("hero_of_the_village")?.id;
    effects.iter().find(|e| e.effect == id).map(|e| e.amplifier)
}

/// A baby stays a baby for this long (re-exported for the tests).
#[allow(dead_code)]
pub(in crate::game) const BABY: u32 = BABY_TICKS;
