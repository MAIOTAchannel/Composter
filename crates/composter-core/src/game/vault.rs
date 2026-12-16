//! Vaults (`VaultBlock`, `VaultBlockEntity`, `VaultState`, `VaultServerData`, `VaultSharedData`,
//! `VaultConfig`), normal and ominous.
//!
//! The block carries `vault_state` (`inactive`, `active`, `unlocking`, `ejecting`), `facing` and
//! `ominous`; the block entity the key item, the loot tables, the ranges and who was rewarded.
//!
//! * Every 20 ticks (the state update is paused for 20 ticks after each check) an inactive or active
//!   vault looks for the players within `activation_range` (4) or `deactivation_range` (4.5) that
//!   it has not rewarded yet; creative players count, spectators do not. One or more make it
//!   `active`, none `inactive`.
//! * An active vault cycles its display item every 20 game ticks: one stack of a roll of the
//!   `override_loot_table_to_display` (or `loot_table`), picked at random. An inactive one shows
//!   nothing.
//! * Using the key item on an active vault: a wrong item, or a player that was rewarded, plays the
//!   fail sound (at most every 15 ticks); otherwise the loot table is rolled with the player's luck,
//!   the key item (`key_item`'s count) is used up (also in creative mode: it is not), the player is
//!   remembered, and the vault goes `unlocking` for 14 ticks, then `ejecting`: after 20 ticks one
//!   item every 20 ticks, last item first, until the queue is empty.
//!
//! Level events 3015 to 3017 and the sounds make the client draw the particles. Not modelled: the
//! client side display item spin and the connection particles beyond what the level events draw.

use composter_world::{BlockEntity, BlockPos, BlockState, Vault, VAULT_MAX_REWARDED_PLAYERS};

use super::fluids::{property, with_property};
use super::trial_spawner::{uuid_array, uuid_of};
use super::Game;
use crate::session::{GameMode, Hand, ItemStack};

pub(super) const VAULT: &str = "minecraft:vault";

/// `VaultState`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum VaultState {
    Inactive,
    Active,
    Unlocking,
    Ejecting,
}

impl VaultState {
    pub(super) fn name(self) -> &'static str {
        match self {
            VaultState::Inactive => "inactive",
            VaultState::Active => "active",
            VaultState::Unlocking => "unlocking",
            VaultState::Ejecting => "ejecting",
        }
    }

    pub(super) fn from_name(name: &str) -> Option<VaultState> {
        [VaultState::Inactive, VaultState::Active, VaultState::Unlocking, VaultState::Ejecting]
            .into_iter()
            .find(|s| s.name() == name)
    }
}

/// `VaultServerData.ejectionProgress`.
fn ejection_progress(vault: &Vault) -> f32 {
    if vault.total_ejections_needed == 1 {
        return 1.0;
    }
    // `1 - Mth.inverseLerp(size, 1, total)`.
    1.0 - (vault.items_to_eject.len() as f32 - 1.0) / (vault.total_ejections_needed as f32 - 1.0)
}

/// `ItemStack.isSameItemSameComponents` and at least `key.count` of them.
fn is_valid_key(vault: &Vault, stack: &ItemStack) -> bool {
    vault
        .key_item
        .as_ref()
        .is_some_and(|key| stack.stacks_with(key) && stack.count >= key.count)
}

impl Game {
    pub(super) fn vault_at(&self, pos: BlockPos) -> Option<&Vault> {
        match self.chunks.entity(pos)? {
            BlockEntity::Vault(vault) => Some(vault),
            _ => None,
        }
    }

    pub(super) fn vault_mut(&mut self, pos: BlockPos) -> Option<&mut Vault> {
        match self.chunks.entity_mut(pos)? {
            BlockEntity::Vault(vault) => Some(vault),
            _ => None,
        }
    }

    /// `vault_state` and `ominous` of the block at `pos`.
    pub(super) fn vault_block(&self, pos: BlockPos) -> Option<(BlockState, VaultState, bool)> {
        let state = self.block_at(pos).filter(|s| composter_data::blocks::name(*s) == Some(VAULT))?;
        let kind = property(state, "vault_state")
            .and_then(VaultState::from_name)
            .unwrap_or(VaultState::Inactive);
        Some((state, kind, property(state, "ominous") == Some("true")))
    }

    /// Every loaded vault (`VaultBlockEntity.Server.tick`).
    pub(super) fn tick_vaults(&mut self) {
        let vaults: Vec<BlockPos> = self
            .chunks
            .tickers
            .iter()
            .copied()
            .filter(|pos| self.vault_at(*pos).is_some())
            .collect();
        for pos in vaults {
            if self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            if self.vault_block(pos).is_none() {
                self.chunks.tickers.remove(&pos);
                continue;
            }
            self.vault_tick(pos);
        }
    }

    fn vault_tick(&mut self, pos: BlockPos) {
        let Some((_, current, _)) = self.vault_block(pos) else {
            return;
        };
        let now = self.world.age as i64;
        let mut changed = false;
        if now % 20 == 0 && current == VaultState::Active {
            changed |= self.vault_cycle_display(pos, current);
        }
        let resumes = self.vault_at(pos).map_or(i64::MAX, |v| v.state_updating_resumes_at);
        if now >= resumes {
            let next = self.vault_state_tick(pos, current, &mut changed);
            if next != current {
                self.vault_set_state(pos, current, next);
                changed = true;
            }
        }
        if changed {
            self.send_block_entity(pos);
        }
    }

    /// `VaultBlockEntity.Server.setVaultState`.
    fn vault_set_state(&mut self, pos: BlockPos, from: VaultState, to: VaultState) {
        let Some((state, _, ominous)) = self.vault_block(pos) else {
            return;
        };
        if let Some(next) = with_property(state, "vault_state", to.name()) {
            self.put_block(pos, next);
        }
        self.vault_transition(pos, from, to, ominous);
    }

    /// `VaultState.onTransition`: `onExit` of the old state, `onEnter` of the new one.
    fn vault_transition(&mut self, pos: BlockPos, from: VaultState, to: VaultState, ominous: bool) {
        if from == VaultState::Ejecting {
            self.block_sound(pos, "block.vault.close_shutter", 1.0, 1.0, None);
        }
        match to {
            VaultState::Inactive => {
                if let Some(vault) = self.vault_mut(pos) {
                    vault.display_item = None;
                }
                self.send_level_event(3016, pos, i32::from(ominous));
            }
            VaultState::Active => {
                if self.vault_at(pos).is_some_and(|v| v.display_item.is_none()) {
                    self.vault_cycle_display(pos, VaultState::Active);
                }
                self.send_level_event(3015, pos, i32::from(ominous));
            }
            VaultState::Unlocking => self.block_sound(pos, "block.vault.insert_item", 1.0, 1.0, None),
            VaultState::Ejecting => self.block_sound(pos, "block.vault.open_shutter", 1.0, 1.0, None),
        }
    }

    /// `VaultState.tickAndGetNext`.
    fn vault_state_tick(&mut self, pos: BlockPos, state: VaultState, changed: &mut bool) -> VaultState {
        let now = self.world.age as i64;
        let Some(vault) = self.vault_at(pos) else {
            return state;
        };
        let (activation, deactivation) = (vault.activation_range, vault.deactivation_range);
        match state {
            VaultState::Inactive => self.vault_update_connected(pos, activation, changed),
            VaultState::Active => self.vault_update_connected(pos, deactivation, changed),
            VaultState::Unlocking => {
                if let Some(vault) = self.vault_mut(pos) {
                    vault.state_updating_resumes_at = now + 20;
                }
                *changed = true;
                VaultState::Ejecting
            }
            VaultState::Ejecting => {
                if vault.items_to_eject.is_empty() {
                    if let Some(vault) = self.vault_mut(pos) {
                        vault.total_ejections_needed = 0;
                    }
                    return self.vault_update_connected(pos, deactivation, changed);
                }
                let progress = ejection_progress(vault);
                let Some(vault) = self.vault_mut(pos) else {
                    return state;
                };
                let item = vault.items_to_eject.pop();
                vault.display_item = vault.items_to_eject.last().cloned();
                vault.state_updating_resumes_at = now + 20;
                *changed = true;
                if let Some(item) = item {
                    self.spawn_reward_item(pos, item);
                    self.send_level_event(3017, pos, 0);
                    self.block_sound(pos, "block.vault.eject_item", 1.0, 0.8 + 0.4 * progress, None);
                }
                VaultState::Ejecting
            }
        }
    }

    /// `VaultState.updateStateForConnectedPlayers` with
    /// `VaultSharedData.updateConnectedPlayersWithinRange`.
    fn vault_update_connected(&mut self, pos: BlockPos, range: f64, changed: &mut bool) -> VaultState {
        let now = self.world.age as i64;
        self.vault_connect_players(pos, range, changed);
        if let Some(vault) = self.vault_mut(pos) {
            vault.state_updating_resumes_at = now + 20;
        }
        *changed = true;
        if self.vault_at(pos).is_some_and(|v| !v.connected_players.is_empty()) {
            VaultState::Active
        } else {
            VaultState::Inactive
        }
    }

    /// `VaultSharedData.updateConnectedPlayersWithinRange`: `PlayerDetector.INCLUDING_CREATIVE_PLAYERS`
    /// without line of sight, minus the rewarded players.
    fn vault_connect_players(&mut self, pos: BlockPos, range: f64, changed: &mut bool) {
        let limit = range * range;
        let rewarded = self.vault_at(pos).map(|v| v.rewarded_players.clone()).unwrap_or_default();
        let mut found: Vec<[i32; 4]> = Vec::new();
        for p in self.players.iter().filter(|p| p.here && !p.closing && p.game_mode != GameMode::Spectator) {
            let at = BlockPos::new(
                p.position.x.floor() as i32,
                p.position.y.floor() as i32,
                p.position.z.floor() as i32,
            );
            let (dx, dy, dz) = (
                f64::from(at.x) - f64::from(pos.x),
                f64::from(at.y) - f64::from(pos.y),
                f64::from(at.z) - f64::from(pos.z),
            );
            let id = uuid_array(p.profile.uuid);
            if dx * dx + dy * dy + dz * dz < limit && !rewarded.contains(&id) && !found.contains(&id) {
                found.push(id);
            }
        }
        let Some(vault) = self.vault_mut(pos) else {
            return;
        };
        let same = vault.connected_players.len() == found.len()
            && vault.connected_players.iter().all(|id| found.contains(id));
        if !same {
            vault.connected_players = found;
            *changed = true;
        }
    }

    /// `VaultBlockEntity.Server.cycleDisplayItemFromLootTable` (with `VaultDisplayItemEvent`).
    /// True when the shared data changed.
    fn vault_cycle_display(&mut self, pos: BlockPos, state: VaultState) -> bool {
        let Some(vault) = self.vault_at(pos) else {
            return false;
        };
        let can_eject = vault.key_item.is_some() && state != VaultState::Inactive;
        let table = vault.display_loot_table.clone().unwrap_or_else(|| vault.loot_table.clone());
        let before = vault.display_item.clone();
        let display = if can_eject {
            let rolled = self.roll_vault_loot(pos, &table, None, None);
            if rolled.is_empty() {
                None
            } else {
                // `Util.getRandom`: one `nextInt(size)`.
                let pick = self.rng.below(rolled.len() as u32) as usize;
                Some(rolled[pick].clone())
            }
        } else {
            None
        };
        let display = if can_eject {
            // `VaultDisplayItemEvent`: a plugin may replace the item or keep the old one.
            let mut stacks = vec![display];
            let mut nums = self.block_nums(pos);
            if self.occur_stacks("vault_display_item", Vec::new(), &mut nums, &mut stacks) {
                return false;
            }
            stacks.into_iter().next().flatten()
        } else {
            None
        };
        if before == display {
            return false;
        }
        if let Some(vault) = self.vault_mut(pos) {
            vault.display_item = display;
        }
        true
    }

    /// `VaultBlockEntity.Server.resolveItemsToEject` and the display roll: `LootContextParamSets.VAULT`
    /// (origin; with a player also luck, `this_entity` and the key as the tool).
    fn roll_vault_loot(
        &mut self,
        pos: BlockPos,
        table: &str,
        player: Option<usize>,
        tool: Option<&ItemStack>,
    ) -> Vec<ItemStack> {
        let id = table.strip_prefix("minecraft:").unwrap_or(table);
        let mut ctx = composter_data::loot_json::JsonContext {
            origin: Some([f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5]),
            ..Default::default()
        };
        if let Some(i) = player {
            ctx.luck = self.player_luck(i);
            ctx.this_entity = Some(super::loot_items::player_info(
                self.players[i].inventory[usize::from(self.players[i].held)].as_ref(),
            ));
            ctx.tool = tool.map(super::loot_items::to_loot);
        }
        let mut world = super::loot_items::ChunkWorld::new(&self.chunks, &mut self.maps, &*self.generator, self.dim);
        composter_data::loot_json::roll_table(id, &ctx, &mut world, &mut self.rng)
            .unwrap_or_default()
            .iter()
            .filter_map(super::loot_items::new_item)
            .collect()
    }

    /// `VaultBlock.useItemOn`: a click with an item on an active vault. True when it is consumed.
    pub(super) fn use_vault(&mut self, i: usize, hand: Hand, pos: BlockPos) -> bool {
        let Some((_, state, _)) = self.vault_block(pos) else {
            return false;
        };
        if state != VaultState::Active || self.players[i].inventory[self.hand_slot(i, hand)].is_none() {
            return false;
        }
        if !self.chunks.ensure_data_entity(pos) || self.vault_at(pos).is_none() {
            return false;
        }
        self.vault_try_insert_key(i, hand, pos, state);
        true
    }

    /// `VaultBlockEntity.Server.tryInsertKey`.
    fn vault_try_insert_key(&mut self, i: usize, hand: Hand, pos: BlockPos, state: VaultState) {
        let now = self.world.age as i64;
        let Some(vault) = self.vault_at(pos) else {
            return;
        };
        if vault.key_item.is_none() || state == VaultState::Inactive {
            return;
        }
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].clone() else {
            return;
        };
        let player_id = uuid_array(self.players[i].profile.uuid);
        let table = vault.loot_table.clone();
        let key_count = vault.key_item.as_ref().map_or(1, |k| k.count);
        let fail_sound = if !is_valid_key(vault, &stack) {
            Some("block.vault.insert_item_fail")
        } else if vault.rewarded_players.contains(&player_id) {
            Some("block.vault.reject_rewarded_player")
        } else {
            None
        };
        if let Some(sound) = fail_sound {
            if now >= vault.last_insert_fail + 15 {
                self.block_sound(pos, sound, 1.0, 1.0, None);
                if let Some(vault) = self.vault_mut(pos) {
                    vault.last_insert_fail = now;
                }
            }
            return;
        }
        let mut items = self.roll_vault_loot(pos, &table, Some(i), Some(&stack));
        if items.is_empty() {
            return;
        }
        // `BlockDispenseLootEvent`: a plugin may change the loot or cancel the unlocking.
        let mut stacks: Vec<Option<ItemStack>> = items.into_iter().map(Some).collect();
        let mut nums = self.block_nums(pos);
        if self.occur_stacks("dispense_loot", vec![self.player_text(Some(i))], &mut nums, &mut stacks) {
            return;
        }
        items = stacks.into_iter().flatten().collect();
        if items.is_empty() {
            return;
        }
        self.award_item_stat(i, super::stats::StatType::Used, stack.item, 1);
        // `ItemStack.consume(count, player)`: creative players keep the key.
        if self.players[i].game_mode != GameMode::Creative {
            let mut rest = stack;
            rest.count = rest.count.saturating_sub(key_count);
            self.players[i].put_slot(
                crate::session::Slot::Inventory(slot as u8),
                (rest.count > 0).then_some(rest),
            );
        }
        self.vault_unlock(pos, state, items);
        if let Some(vault) = self.vault_mut(pos) {
            vault.add_rewarded(player_id);
            debug_assert!(vault.rewarded_players.len() <= VAULT_MAX_REWARDED_PLAYERS);
        }
        let range = self.vault_at(pos).map_or(0.0, |v| v.deactivation_range);
        let mut changed = false;
        self.vault_connect_players(pos, range, &mut changed);
        self.send_block_entity(pos);
    }

    /// `VaultBlockEntity.Server.unlock`.
    fn vault_unlock(&mut self, pos: BlockPos, from: VaultState, items: Vec<ItemStack>) {
        let now = self.world.age as i64;
        if let Some(vault) = self.vault_mut(pos) {
            vault.total_ejections_needed = items.len() as i32;
            vault.items_to_eject = items;
            vault.display_item = vault.items_to_eject.last().cloned();
            vault.state_updating_resumes_at = now + 14;
        }
        self.vault_set_state(pos, from, VaultState::Unlocking);
    }

    /// The uuid of a rewarded player of the vault, as the Bukkit API lists them.
    pub(super) fn vault_rewarded(&self, pos: BlockPos) -> Vec<uuid::Uuid> {
        self.vault_at(pos)
            .map(|v| v.rewarded_players.iter().map(|id| uuid_of(*id)).collect())
            .unwrap_or_default()
    }
}
