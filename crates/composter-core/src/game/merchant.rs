//! The merchant window of a villager or wandering trader (`MerchantMenu`).
//!
//! Three slots as a station window: the payment slots 0 and 1 and the result 2. The offers live
//! on the merchant ([`super::mobs::villager::Npc`]); the window only keeps which merchant it is
//! with and which offer the player selected last.
//!
//! - Whatever the payment slots hold decides the result (`MerchantContainer.updateSellItem`):
//!   the offer picked by [`trading::recipe_for`] (the selected one first, also with the two
//!   payments swapped), unless it is out of stock.
//! - Taking the result pays (`MerchantResultSlot.onTake`), uses the offer up, gives the merchant
//!   the trade experience, a villager may level up, the player earns the experience orb and the
//!   gossip of a trade.
//! - `Select Trade` returns the payment slots to the inventory and fills them for the offer
//!   (`MerchantMenu.tryMoveItems`).

use composter_data::items;
use composter_world::EffectInstance;

use super::containers::{Window, WindowContainer};
use super::maps;
use super::mobs::villager::{self, Reputation};
use super::stations::{Station, StationKind, StationSlot};
use super::trading::{self, Offer};
use super::{Game, effects::Target};
use crate::extension::ContainerId;
use crate::session::{ContainerKind, ItemStack, MerchantInfo, Slot, TradeOffer, ViewUpdate};

/// Reach of the window (`Player.canInteractWithEntity(merchant, 4.0)` plus the hit box).
const RANGE: f64 = 8.0;

fn offer_view(offer: &Offer) -> TradeOffer {
    TradeOffer {
        cost_a: offer.cost_a_stack(),
        base_cost_a: offer.cost_a.stack(offer.cost_a.count),
        cost_b: offer.cost_b_stack(),
        result: offer.result.clone(),
        uses: offer.uses,
        max_uses: offer.max_uses,
        reward_exp: offer.reward_exp,
        special_price_diff: offer.special_price_diff,
        demand: offer.demand,
        price_multiplier: offer.price_multiplier,
        xp: offer.xp,
    }
}

/// The two cost predicates currently understood by ItemCost. Never silently
/// widen a component-bearing ingredient to a bare item.
fn npc_cost(stack: &ItemStack) -> Option<trading::Cost> {
    let mut cost = trading::Cost::new(stack.item, stack.count);
    if cost.stack(cost.count) != *stack {
        if items::name(stack.item)? != "minecraft:potion" {
            return None;
        }
        cost.water = true;
        if cost.stack(cost.count) != *stack {
            return None;
        }
    }
    Some(cost)
}

fn npc_offer(line: &str, trio: &[Option<ItemStack>]) -> Option<Offer> {
    let fields: Vec<_> = line.split(';').collect();
    let [max, used, xp, reward, mult, demand, special] = fields.as_slice() else {
        return None;
    };
    for stack in trio.iter().flatten() {
        if !(1..=99).contains(&stack.count) || items::name(stack.item)? == "minecraft:air" {
            return None;
        }
    }
    let price_multiplier: f32 = mult.parse().ok()?;
    if !price_multiplier.is_finite() {
        return None;
    }
    Some(Offer {
        cost_a: npc_cost(trio[0].as_ref()?)?,
        cost_b: match &trio[1] {
            Some(b) => Some(npc_cost(b)?),
            None => None,
        },
        result: trio[2].clone()?,
        max_uses: max.parse().ok()?,
        uses: used.parse().ok()?,
        xp: xp.parse().ok()?,
        reward_exp: match *reward { "1" => true, "0" => false, _ => return None },
        price_multiplier,
        demand: demand.parse().ok()?,
        special_price_diff: special.parse().ok()?,
    })
}

impl Game {
    /// Bukkit Merchant on a live AbstractVillager. Validate both identifiers
    /// before lazily generating offers, and all incoming rows before committing.
    pub(super) fn npc_offers_op(
        &mut self,
        mob: i32,
        uuid: uuid::Uuid,
        op: &str,
        rows: &[String],
        stacks: Vec<Option<ItemStack>>,
    ) -> Option<(Vec<String>, Vec<Option<ItemStack>>)> {
        let m = self.mobs.get_mut(&mob).filter(|m| m.alive() && m.uuid == uuid)?;
        let npc = m.npc.as_deref_mut()?;
        let origin = [m.position.x, m.position.y, m.position.z];
        if op == "trader" && rows.is_empty() && stacks.is_empty() {
            return Some((npc.trading.iter().map(ToString::to_string).collect(), Vec::new()));
        }
        let (rng, maps, generator, dim) = (&mut self.rng, &mut self.maps, &*self.generator, self.dim);
        let mut resolve = |s: &mut ItemStack| maps::fill_trade_map(maps, generator, dim, origin, s);
        if matches!(op, "read" | "count") && rows.is_empty() && stacks.is_empty() {
            let offers = npc.offers_mut_with(rng, &mut resolve);
            if op == "count" {
                return Some((vec![offers.len().to_string()], Vec::new()));
            }
            let mut lines = Vec::with_capacity(offers.len());
            let mut items = Vec::with_capacity(offers.len() * 3);
            for o in offers {
                lines.push(format!("{};{};{};{};{};{};{}", o.max_uses, o.uses, o.xp,
                    u8::from(o.reward_exp), o.price_multiplier, o.demand, o.special_price_diff));
                items.extend([Some(o.cost_a.stack(o.cost_a.count)), o.cost_b_stack(), Some(o.result.clone())]);
            }
            return Some((lines, items));
        }
        if rows.len() > trading::OFFER_LIMIT || stacks.len() != rows.len() * 3 {
            return None;
        }
        let Some(mut recipes) = rows.iter().zip(stacks.as_chunks::<3>().0.iter().map(|c| c.as_slice()))
            .map(|(line, trio)| npc_offer(line, trio)).collect::<Option<Vec<_>>>() else {
            return Some((vec!["invalid".into()], Vec::new()));
        };
        if op == "set" {
            npc.offers = Some(recipes);
        } else if recipes.len() == 1 {
            let index: usize = op.strip_prefix("replace:")?.parse().ok()?;
            *npc.offers_mut_with(rng, &mut resolve).get_mut(index)? = recipes.pop()?;
        } else {
            return None;
        }
        // Retain the selected index and both payment slots; never leave a stale result.
        if let Some(i) = npc.trading.and_then(|u| self.player_index(u))
            && let Some((id, source, _)) = self.open_merchant_of(i)
            && source == mob
        {
            self.merchant_changed(i, id);
            self.send_merchant_info(i, mob);
        }
        Some((Vec::new(), Vec::new()))
    }

    /// The trader state behind merchant `mob`: a villager or trader mob, or (a negative id) a merchant a
    /// plugin created (`Bukkit.createMerchant`).
    pub(super) fn npc_of(&self, mob: i32) -> Option<&villager::Npc> {
        if mob < 0 {
            self.virtual_merchants.get(&mob)
        } else {
            self.mobs.get(&mob)?.npc.as_deref()
        }
    }

    pub(super) fn npc_of_mut(&mut self, mob: i32) -> Option<&mut villager::Npc> {
        if mob < 0 {
            self.virtual_merchants.get_mut(&mob)
        } else {
            self.mobs.get_mut(&mob)?.npc.as_deref_mut()
        }
    }

    /// The merchant of the open merchant window of player `i`.
    pub(super) fn open_merchant_of(&self, i: usize) -> Option<(ContainerId, i32, usize)> {
        let (id, kind) = self.open_station_id(i)?;
        if kind != StationKind::Merchant {
            return None;
        }
        let station = self.containers.stations.get(&id)?;
        Some((id, station.mob, station.selected))
    }

    /// What the merchant window of `mob` shows.
    pub(super) fn merchant_info(&self, mob: i32) -> Option<MerchantInfo> {
        let npc = self.npc_of(mob)?;
        Some(MerchantInfo {
            mob,
            offers: npc.offers.iter().flatten().map(offer_view).collect(),
            level: npc.level,
            xp: npc.xp,
            show_progress: npc.villager,
            can_restock: npc.villager,
        })
    }

    pub(super) fn send_merchant_info_to(&mut self, i: usize, mob: i32) {
        self.send_merchant_info(i, mob);
    }

    fn send_merchant_info(&mut self, i: usize, mob: i32) {
        if let Some(info) = self.merchant_info(mob) {
            self.players[i].send(ViewUpdate::MerchantOffers(info));
        }
    }

    /// Opens the merchant window of mob `mob` for player `i` (`Villager.startTrading`).
    pub(super) fn open_merchant(&mut self, i: usize, mob: i32) {
        let Some(m) = self.mobs.get(&mob) else { return };
        let block = composter_world::BlockPos::new(
            m.position.x.floor() as i32,
            m.position.y.floor() as i32,
            m.position.z.floor() as i32,
        );
        if !self.container_open_event(i, ContainerKind::Merchant, block) {
            return;
        }
        // `Villager.mobInteract` / `WanderingTrader.mobInteract`.
        self.award_custom(i, "talked_to_villager", 1);
        let Some(m) = self.mobs.get(&mob) else { return };
        let title = match m.npc.as_deref() {
            Some(n) if n.villager && n.profession != trading::Profession::None => {
                let name = n.profession.name();
                let mut chars = name.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                    .unwrap_or_default()
            }
            Some(n) if n.villager => "Villager".to_string(),
            _ => "Wandering Trader".to_string(),
        };
        self.prepare_open(i);
        let id = self.containers.alloc();
        self.containers.windows.insert(
            id,
            WindowContainer {
                title: title.clone(),
                items: vec![None; 3],
            },
        );
        self.containers.stations.insert(
            id,
            Station {
                mob,
                ..Station::new(StationKind::Merchant, block, 0)
            },
        );
        // Prices for this player.
        let uuid = self.players[i].profile.uuid;
        let hero = villager::hero_amplifier(&self.players[i].effects);
        {
            let rng = &mut self.rng;
            let m = self.mobs.get_mut(&mob).unwrap();
            let origin = [m.position.x, m.position.y, m.position.z];
            let (maps, generator, dim) = (&mut self.maps, &*self.generator, self.dim);
            let npc = m.npc.as_deref_mut().unwrap();
            npc.offers_mut_with(rng, &mut |s| maps::fill_trade_map(maps, generator, dim, origin, s));
            npc.trading = Some(uuid);
            npc.update_special_prices(uuid, hero);
        }
        let p = &mut self.players[i];
        p.window = Some(Window::Generic {
            id,
            range_check: false,
        });
        p.container_dirty = 0;
        p.send(ViewUpdate::OpenContainer {
            kind: ContainerKind::Merchant,
            title,
            pos: Some(block),
            items: vec![None; 3],
        });
        self.send_merchant_info(i, mob);
    }

    /// Opens the window of a plugin's merchant `mob` (a negative id) for player `i`
    /// (`Player.openMerchant`).
    pub(super) fn open_virtual_merchant(&mut self, i: usize, mob: i32, title: &str) -> bool {
        let Some(npc) = self.virtual_merchants.get(&mob) else {
            return false;
        };
        if npc.trading.is_some() {
            return false;
        }
        let p = &self.players[i];
        let block = composter_world::BlockPos::new(
            p.position.x.floor() as i32,
            p.position.y.floor() as i32,
            p.position.z.floor() as i32,
        );
        if !self.container_open_event(i, ContainerKind::Merchant, block) {
            return false;
        }
        self.prepare_open(i);
        let id = self.containers.alloc();
        self.containers.windows.insert(
            id,
            WindowContainer {
                title: title.to_owned(),
                items: vec![None; 3],
            },
        );
        self.containers.stations.insert(
            id,
            Station {
                mob,
                ..Station::new(StationKind::Merchant, block, 0)
            },
        );
        let uuid = self.players[i].profile.uuid;
        if let Some(npc) = self.virtual_merchants.get_mut(&mob) {
            npc.trading = Some(uuid);
        }
        let p = &mut self.players[i];
        p.window = Some(Window::Generic {
            id,
            range_check: false,
        });
        p.container_dirty = 0;
        p.send(ViewUpdate::OpenContainer {
            kind: ContainerKind::Merchant,
            title: title.to_owned(),
            pos: Some(block),
            items: vec![None; 3],
        });
        self.send_merchant_info(i, mob);
        true
    }

    /// The merchant window ends: the merchant is free again.
    pub(super) fn merchant_closed(&mut self, mob: i32) {
        if let Some(npc) = self.npc_of_mut(mob) {
            npc.trading = None;
            npc.clear_special_prices();
        }
    }

    /// Whether the merchant window of player `i` is still valid.
    pub(super) fn merchant_valid(&self, i: usize, mob: i32) -> bool {
        if mob < 0 {
            let uuid = self.players[i].profile.uuid;
            return self.virtual_merchants.get(&mob).is_some_and(|n| n.trading == Some(uuid));
        }
        let Some(m) = self.mobs.get(&mob) else {
            return false;
        };
        let p = &self.players[i];
        m.alive()
            && m.npc
                .as_deref()
                .is_some_and(|n| n.trading == Some(p.profile.uuid))
            && super::mobs::distance_squared(p.position, m.position) <= RANGE * RANGE
    }

    /// The offer the payment slots buy, and whether it needs the two swapped.
    fn merchant_recipe(
        offers: &[Offer],
        a: Option<&ItemStack>,
        b: Option<&ItemStack>,
        hint: usize,
    ) -> Option<(usize, bool)> {
        trading::recipe_for(offers, a, b, hint)
            .map(|n| (n, false))
            .or_else(|| trading::recipe_for(offers, b, a, hint).map(|n| (n, true)))
    }

    /// `updateSellItem`: recomputes the result slot after a payment slot changed.
    pub(super) fn merchant_changed(&mut self, i: usize, id: ContainerId) {
        let Some((_, mob, selected)) = self.open_merchant_of(i) else {
            return;
        };
        let Some(slots) = self.container_slots(id) else {
            return;
        };
        let (a, b) = (slots[0].clone(), slots[1].clone());
        let result = self
            .npc_of(mob)
            .and_then(|n| n.offers.as_deref())
            .and_then(|offers| {
                let (n, _) = Self::merchant_recipe(offers, a.as_ref(), b.as_ref(), selected)?;
                (!offers[n].is_out_of_stock()).then(|| offers[n].result.clone())
            });
        self.set_container_item(id, StationSlot::RESULT, result);
    }

    /// The result was taken (`MerchantResultSlot.onTake`).
    pub(super) fn merchant_taken(&mut self, i: usize, id: ContainerId) {
        let Some((_, mob, selected)) = self.open_merchant_of(i) else {
            return;
        };
        let Some(slots) = self.container_slots(id) else {
            return;
        };
        let (mut a, mut b) = (slots[0].clone(), slots[1].clone());
        let Some(offers) = self.npc_of(mob).and_then(|n| n.offers.clone()) else {
            return;
        };
        let Some((n, swapped)) = Self::merchant_recipe(&offers, a.as_ref(), b.as_ref(), selected)
        else {
            return;
        };
        let paid = if swapped {
            offers[n].take(&mut b, &mut a)
        } else {
            offers[n].take(&mut a, &mut b)
        };
        if !paid {
            return;
        }
        self.set_container_item(id, 0, a);
        self.set_container_item(id, 1, b);
        self.merchant_notify_trade(i, mob, n);
        self.award_custom(i, "traded_with_villager", 1);
        self.send_merchant_info(i, mob);
    }

    /// `Villager.restock`: each offer is announced first (`VillagerReplenishTradeEvent`); an offer the
    /// extension cancels keeps its uses.
    pub(super) fn restock_villager(&mut self, mob: i32, now: u64) {
        let mut kept = Vec::new();
        if self.listening() {
            let Some(before) = self.npc_of(mob).and_then(|n| n.offers.clone()) else {
                return;
            };
            for (index, offer) in before.iter().enumerate() {
                let mut stacks = vec![
                    Some(offer.result.clone()),
                    Some(offer.cost_a_stack()),
                    offer.cost_b_stack(),
                ];
                let mut nums = vec![
                    f64::from(offer.uses),
                    f64::from(offer.max_uses),
                    if offer.reward_exp { 1.0 } else { 0.0 },
                    f64::from(offer.xp),
                    f64::from(offer.price_multiplier),
                    f64::from(offer.demand),
                    f64::from(mob),
                    // The bonus uses the event adds back (`getBonus`); the core restocks to zero.
                    0.0,
                ];
                let uses = offer.uses;
                if self.occur_stacks("villager_replenish_trade", Vec::new(), &mut nums, &mut stacks) {
                    kept.push((index, uses));
                }
                // A plugin can replace recipes while handling this event. Never
                // apply the old cancellation or reset stock on replacement rows.
                if self.npc_of(mob).and_then(|n| n.offers.as_ref()) != Some(&before) {
                    return;
                }
            }
        }
        let Some(npc) = self.mobs.get_mut(&mob).and_then(|m| m.npc.as_deref_mut()) else {
            return;
        };
        npc.restock(now);
        if let Some(offers) = npc.offers.as_mut() {
            for (index, uses) in kept {
                if let Some(offer) = offers.get_mut(index) {
                    offer.uses = uses;
                }
            }
        }
    }

    /// `VillagerAcquireTradeEvent` for each offer added since `before`; a cancelled one is dropped.
    fn announce_acquired_trades(&mut self, mob: i32, before: usize) {
        if !self.listening() {
            return;
        }
        let mut index = before;
        loop {
            let Some(offer) = self
                .mobs
                .get(&mob)
                .and_then(|m| m.npc.as_deref())
                .and_then(|n| n.offers.as_ref())
                .and_then(|offers| offers.get(index))
            else {
                return;
            };
            let mut stacks = vec![
                Some(offer.result.clone()),
                Some(offer.cost_a_stack()),
                offer.cost_b_stack(),
            ];
            let mut nums = vec![
                f64::from(offer.max_uses),
                if offer.reward_exp { 1.0 } else { 0.0 },
                f64::from(offer.xp),
                f64::from(offer.price_multiplier),
                f64::from(offer.demand),
                f64::from(mob),
            ];
            let announced = offer.clone();
            let vetoed = self.occur_stacks("villager_acquire_trade", Vec::new(), &mut nums, &mut stacks);
            let Some(offers) = self.npc_of_mut(mob).and_then(|n| n.offers.as_mut()) else {
                return;
            };
            if offers.get(index) != Some(&announced) {
                return; // a callback removed or replaced this offer
            }
            if vetoed {
                offers.remove(index);
            } else {
                index += 1;
            }
        }
    }

    /// `AbstractVillager.notifyTrade` + `Villager.rewardTradeXp`.
    fn merchant_notify_trade(&mut self, i: usize, mob: i32, index: usize) {
        let uuid = self.players[i].profile.uuid;
        if mob < 0 {
            // A plugin's merchant: the offer is used up and pays its experience at the player's feet.
            let Some(offer) = self.virtual_merchants.get_mut(&mob).and_then(|n| n.offers.as_mut()?.get_mut(index)) else {
                return;
            };
            offer.uses += 1;
            let (reward, xp) = (offer.reward_exp, offer.xp);
            if let Some(n) = self.virtual_merchants.get_mut(&mob) {
                n.xp += xp;
            }
            if reward {
                let at = self.players[i].position;
                let orb = 3 + self.rng.below(4) as i32;
                self.award_experience(at, [0.0; 3], orb);
            }
            return;
        }
        let hero = villager::hero_amplifier(&self.players[i].effects);
        let (position, reward, xp, leveled, offers_before) = {
            let rng = &mut self.rng;
            let m = self.mobs.get_mut(&mob).unwrap();
            let position = m.position;
            let origin = [position.x, position.y, position.z];
            let (maps, generator, dim) = (&mut self.maps, &*self.generator, self.dim);
            let npc = m.npc.as_deref_mut().unwrap();
            let offers_before = npc.offers.as_ref().map_or(0, Vec::len);
            let offer = &mut npc.offers.as_mut().unwrap()[index];
            offer.uses += 1;
            let (reward, xp) = (offer.reward_exp, offer.xp);
            let leveled = npc.reward_trade_xp_with(xp, rng, &mut |s| {
                maps::fill_trade_map(maps, generator, dim, origin, s)
            });
            if leveled {
                npc.update_special_prices(uuid, hero);
            }
            (position, reward, xp, leveled, offers_before)
        };
        let _ = xp;
        if leveled {
            self.announce_acquired_trades(mob, offers_before);
        }
        let mut orb = 3 + self.rng.below(4) as i32;
        if leveled {
            let regeneration = EffectInstance::new(super::effects::ids::REGENERATION, 200, 0);
            self.add_effect(Target::Mob(mob), regeneration);
            orb += 5;
        }
        if reward {
            let at = crate::session::Position {
                y: position.y + 0.5,
                ..position
            };
            self.award_experience(at, [0.0; 3], orb);
        }
        self.reputation_event(mob, uuid, Reputation::Trade);
        if let Some(facts) = self.mob_facts(mob) {
            self.fire_trigger(
                i,
                "villager_trade",
                &super::triggers::Ctx {
                    entities: vec![("villager", facts)],
                    ..Default::default()
                },
            );
        }
    }

    /// `ClientAction::SelectTrade`: `MerchantMenu.setSelectionHint` and `tryMoveItems`.
    pub(super) fn merchant_select(&mut self, i: usize, index: usize) {
        let Some((id, mob, selected)) = self.open_merchant_of(i) else {
            return;
        };
        if self.listening() {
            // TradeSelectEvent (`ServerGamePacketListenerImpl.handleSelectTrade`): before anything is checked or
            // moved; a veto resends the window (`updateInventory`).
            let strs = vec![self.players[i].profile.uuid.to_string()];
            let mut nums = vec![index as f64, f64::from(mob), id.0 as f64, selected as f64];
            if self.occur("trade_select", strs, &mut nums) {
                let slots = [Slot::Container(0), Slot::Container(1), Slot::Container(2), Slot::Cursor];
                self.reject_slots(i, &slots);
                return;
            }
        }
        let Some(offers) = self.npc_of(mob).and_then(|n| n.offers.clone()) else {
            return;
        };
        if index >= offers.len() {
            return;
        }
        if let Some(station) = self.containers.stations.get_mut(&id) {
            station.selected = index;
        }
        // The old payment goes back to the inventory (all of it, or nothing happens).
        for slot in 0..2u8 {
            let Some(Some(stack)) = self
                .container_slots(id)
                .map(|s| s[usize::from(slot)].clone())
            else {
                continue;
            };
            let left = super::inventory::add_to_main(&mut self.players[i], stack.clone());
            if left > 0 {
                let mut rest = stack;
                rest.count = left;
                self.set_container_item(id, slot, Some(rest));
                self.merchant_changed(i, id);
                return;
            }
            self.set_container_item(id, slot, None);
        }
        let offer = &offers[index];
        self.merchant_fill(i, id, 0, &offer.cost_a);
        if let Some(cost) = &offer.cost_b {
            self.merchant_fill(i, id, 1, cost);
        }
        self.merchant_changed(i, id);
    }

    /// `moveFromInventoryToPaymentSlot`: fills the payment slot from the main inventory, then the
    /// hotbar, up to a full stack.
    fn merchant_fill(&mut self, i: usize, id: ContainerId, slot: u8, cost: &trading::Cost) {
        let order: Vec<u8> = (9..36).chain(0..9).collect();
        for k in order {
            let Some(stack) = self.players[i].inventory[usize::from(k)].clone() else {
                continue;
            };
            if !cost.test(&stack) {
                continue;
            }
            let current = self
                .container_slots(id)
                .and_then(|s| s[usize::from(slot)].clone());
            if current.as_ref().is_some_and(|c| !c.stacks_with(&stack)) {
                continue;
            }
            let max = items::max_stack_size(stack.item).max(1);
            let held = current.as_ref().map_or(0, |c| c.count);
            let moved = (max - held).min(stack.count);
            let mut merged = stack.clone();
            merged.count = held + moved;
            let mut rest = stack;
            rest.count -= moved;
            self.slot_put(i, Slot::Inventory(k), (rest.count > 0).then_some(rest));
            self.set_container_item(id, slot, Some(merged.clone()));
            if merged.count >= max {
                break;
            }
        }
    }
}
