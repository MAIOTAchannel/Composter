//! Breaking blocks: the dig protocol, what a block drops, tool wear, and the pose flags that
//! travel with it.
//!
//! Survival or Adventure with a matching can_break component: `DigStart` records the dig (position and tick) and breaks at once only blocks that
//! break instantly. `DigFinish` is accepted only for the dig in progress, at the position it
//! started, and only after enough time (the vanilla server rule of
//! `ServerPlayerGameMode.handleBlockBreakAction`: `progress per tick * (ticks since start + 1)`
//! must reach 0.7). Anything else is rejected with the true block state.
//!
//! Deviation: vanilla also remembers a rejected, too-early finish and breaks the block by
//! itself later (`delayedDestroy`); here an early finish just ends the dig.

use composter_data::blocks;
use composter_data::items::{self, max_damage};
use composter_data::loot::LootContext;
use composter_data::mining::{self, MiningContext};
use composter_world::{BlockPos, BlockState};

use super::inventory::enchant_level;
use super::{Dig, Game, MAX_BLOCK_ACTIONS_PER_TICK};
use crate::extension::{Event, InteractAction};
use crate::session::{Face, GameMode, Hand, ItemStack, Position, Slot, Velocity, ViewUpdate};
use uuid::Uuid;

/// Eye height of a standing / sneaking player (`Avatar` dimensions).
const EYE_STANDING: f64 = 1.62;
const EYE_SNEAKING: f64 = 1.27;
/// `block_interaction_range` (4.5) plus the 1.0 buffer vanilla adds on the server
/// (`ServerGamePacketListenerImpl.handleUseItemOn`, `ServerPlayerGameMode.handleBlockBreakAction`).
const REACH: f64 = 5.5;
/// Accumulated progress at which the server accepts a finish.
const FINISH_PROGRESS: f32 = 0.7;

pub(super) fn eye_height(sneaking: bool) -> f64 {
    if sneaking { EYE_SNEAKING } else { EYE_STANDING }
}

/// Whether the block is within the player's reach (block interaction range plus the server's
/// buffer).
pub(super) fn within_reach(position: Position, sneaking: bool, pos: BlockPos) -> bool {
    within_range(position, sneaking, pos, REACH)
}

fn spawn_protected(same_dimension: bool, has_ops: bool, is_op: bool, radius: i32, spawn: (i32, i32), pos: (i32, i32)) -> bool {
    same_dimension && has_ops && !is_op && radius > 0
        && (i64::from(pos.0) - i64::from(spawn.0)).abs() <= i64::from(radius)
        && (i64::from(pos.1) - i64::from(spawn.1)).abs() <= i64::from(radius)
}


impl Game {
    pub(super) fn protection_center(&self, dim: composter_world::Dimension) -> (i32, i32) {
        let spawn = self.world.spawn;
        // DedicatedServer.isUnderSpawnProtection uses getRespawnData(), not
        // the current level or a fixed Overworld. Level adjusts an out-of-border
        // spawn to the heightmap at the border centre; protection needs only X/Z.
        let border = self.border_of(dim);
        let (x, z) = (spawn.x.floor(), spawn.z.floor());
        if border.contains(x, z) {
            (x as i32, z as i32)
        } else {
            (border.center_x.floor() as i32, border.center_z.floor() as i32)
        }
    }

    pub(super) fn protected_spawn(&self, i: usize, pos: BlockPos) -> bool {
        self.protected_spawn_in(i, self.players[i].dim, pos)
    }

    fn protected_spawn_in(&self, i: usize, dim: composter_world::Dimension, pos: BlockPos) -> bool {
        let player = &self.players[i];
        spawn_protected(
            self.world.spawn_dimension == dim.key(),
            !self.ops.is_empty(),
            player.op,
            self.config.spawn_protection,
            self.protection_center(dim),
            (pos.x, pos.z),
        )
    }
    /// `Entity.mayInteract` for an entity id: a player entity is stopped by spawn protection, anything
    /// else is not (the mob rule is `mob_griefing`, handled by the callers).
    pub(super) fn entity_under_spawn_protection(&self, entity: i32, pos: BlockPos) -> bool {
        self.players
            .iter()
            .position(|p| p.entity_id == entity && !p.closing)
            // Projectile.mayInteract passes the hit level to the owner. The owner
            // may already have moved to a different level while it was in flight.
            .is_some_and(|i| self.protected_spawn_in(i, self.dim, pos))
    }

    /// `ServerPlayer.sendSpawnProtectionMessage`: the red overlay line (`build.spawn_protection`).
    pub(super) fn spawn_protection_message(&mut self, i: usize, pos: BlockPos) {
        let text = format!("\u{a7}c{}, {}, {} is under spawn protection", pos.x, pos.y, pos.z);
        self.players[i].send(ViewUpdate::ActionBar(text));
    }

    /// Block reach of player `i` with the server buffer: the `block_interaction_range` attribute (4.5 by
    /// default) plus one block.
    pub(super) fn block_reach(&self, i: usize) -> f64 {
        self.player_attribute_value(i, "block_interaction_range")
            .map_or(REACH, |range| range + (REACH - 4.5))
    }

    /// `within_reach` with the player's own range.
    pub(super) fn player_within_reach(&self, i: usize, pos: BlockPos) -> bool {
        let p = &self.players[i];
        within_range(p.position, p.sneaking, pos, self.block_reach(i))
    }
}
/// Distance from the eye to the block's unit cube below `range`, like
/// `AABB(pos).distanceToSqr(eye) < range * range`.
pub(super) fn within_range(position: Position, sneaking: bool, pos: BlockPos, range: f64) -> bool {
    let axis = |eye: f64, block: i32| {
        let lo = f64::from(block);
        if eye < lo {
            lo - eye
        } else if eye > lo + 1.0 {
            eye - lo - 1.0
        } else {
            0.0
        }
    };
    let dx = axis(position.x, pos.x);
    let dy = axis(position.y + eye_height(sneaking), pos.y);
    let dz = axis(position.z, pos.z);
    dx * dx + dy * dy + dz * dz < range * range
}

impl Game {
    /// Common gate of the block actions: only for loaded clients, and bounded per tick. An
    /// action over the bound is dropped and the client resynchronised. False: skip the action.
    pub(super) fn begin_block_action(&mut self, i: usize, involved: &[BlockPos]) -> bool {
        let p = &mut self.players[i];
        if !p.loaded || p.closing {
            return false;
        }
        p.block_actions += 1;
        if p.block_actions > MAX_BLOCK_ACTIONS_PER_TICK {
            if p.block_actions == MAX_BLOCK_ACTIONS_PER_TICK + 1 {
                tracing::warn!(name = %p.profile.name, "too many block actions in one tick");
            }
            self.reject_blocks(i, involved);
            return false;
        }
        // `Level.mayInteract` / `isInWorldBounds`: nothing happens beyond the world border.
        let border = self.border_of(self.players[i].dim);
        if involved
            .iter()
            .any(|b| !border.contains(f64::from(b.x) + 0.5, f64::from(b.z) + 0.5))
        {
            self.reject_blocks(i, involved);
            return false;
        }
        true
    }

    /// Sends the true state of the blocks and of the held slot (the client predicted both).
    pub(super) fn reject_blocks(&mut self, i: usize, involved: &[BlockPos]) {
        self.use_rejected = true;
        for pos in involved {
            self.resync_block(i, *pos);
        }
        self.resync_hands(i);
    }

    fn resync_hands(&mut self, i: usize) {
        let p = &mut self.players[i];
        for slot in [p.held, crate::session::OFFHAND_SLOT] {
            let item = p.inventory[usize::from(slot)].clone();
            p.send(ViewUpdate::SetSlot {
                slot: Slot::Inventory(slot),
                item,
            });
        }
    }

    pub(super) fn held_item(&self, i: usize) -> Option<&ItemStack> {
        let p = &self.players[i];
        p.inventory[usize::from(p.held)].as_ref()
    }

    fn eyes_in_water(&self, i: usize) -> bool {
        let p = &self.players[i];
        let eye = BlockPos::new(
            p.position.x.floor() as i32,
            (p.position.y + eye_height(p.sneaking)).floor() as i32,
            p.position.z.floor() as i32,
        );
        self.block_at(eye)
            .and_then(blocks::fluid)
            .is_some_and(|f| f.kind == blocks::FluidKind::Water)
    }

    pub(super) fn mining_context(&self, i: usize) -> MiningContext {
        let p = &self.players[i];
        let aqua = p.inventory[usize::from(crate::session::HEAD_SLOT)]
            .as_ref()
            .is_some_and(|h| enchant_level(h, "minecraft:aqua_affinity") > 0);
        let (haste, mining_fatigue) = self.mining_effects(i);
        MiningContext {
            on_ground: p.on_ground,
            in_water: self.eyes_in_water(i),
            efficiency: self
                .held_item(i)
                .map_or(0, |s| enchant_level(s, "minecraft:efficiency")),
            haste,
            mining_fatigue,
            aqua_affinity: aqua,
        }
    }

    /// Progress per tick of mining `state` with what player `i` holds.
    fn dig_rate(&self, i: usize, state: BlockState) -> f32 {
        let ctx = self.mining_context(i);
        mining::break_progress_per_tick(state, self.held_item(i).map(|s| s.item), &ctx)
    }

    /// Whether the held item lets a creative player break blocks (swords do not).
    fn creative_may_break(&self, i: usize) -> bool {
        self.held_item(i)
            .and_then(|s| items::tool(s.item))
            .is_none_or(|t| t.can_destroy_blocks_in_creative)
    }

    // ---- crack overlay ----

    /// Tells everyone who sees `pos` (except player `i`) the crack stage.
    fn show_progress(&mut self, i: usize, pos: BlockPos, stage: Option<u8>) {
        let breaker = self.players[i].entity_id;
        let chunk = pos.chunk();
        for (n, p) in self.players.iter_mut().enumerate() {
            if n != i && p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::BlockBreakProgress {
                    breaker,
                    pos,
                    stage,
                });
            }
        }
    }

    /// Ends player `i`'s dig, clearing the overlay observers may be showing.
    pub(super) fn clear_dig_overlay(&mut self, i: usize) {
        if let Some(dig) = self.players[i].dig.take()
            && dig.stage.is_some()
        {
            self.show_progress(i, dig.pos, None);
        }
    }

    // Player.blockActionRestricted: re-read the main hand and the current
    // dimension's block. Permission cannot be carried from an earlier click.
    fn adventure_may_mine(&self, i: usize, pos: BlockPos) -> bool {
        self.players[i].dim == self.dim
            && self.player_within_reach(i, pos)
            && self.in_world_height(pos)
            && !self.protected_spawn(i, pos)
            && self.border_of(self.players[i].dim)
                .contains(f64::from(pos.x) + 0.5, f64::from(pos.z) + 0.5)
            && self.held_item(i).is_some_and(|held| {
                self.block_at(pos).is_some_and(|state| {
                    crate::adventure::permits(held, crate::adventure::CAN_BREAK, state)
                })
            })
    }

    /// Advances the crack stage of a dig in progress.
    pub(super) fn tick_dig(&mut self, i: usize) {
        let Some(dig) = self.players[i].dig else {
            return;
        };
        let Some(state) = self.block_at(dig.pos).filter(|s| !s.is_air()) else {
            self.clear_dig_overlay(i);
            return;
        };
        if self.players[i].game_mode == GameMode::Adventure && !self.adventure_may_mine(i, dig.pos) {
            self.clear_dig_overlay(i);
            self.resync_block(i, dig.pos);
            return;
        }
        let elapsed = self.ticks.saturating_sub(dig.start_tick);
        // ServerPlayerGameMode.tick emits one direction-aware particle event
        // each tick, with sound on every fourth tick. Starting a dig may call
        // this helper twice on the same tick, before that first real tick.
        if elapsed > 0 {
            self.send_dig_effect(dig, elapsed);
        }
        let progress = self.dig_rate(i, state) * (elapsed + 1) as f32;
        let stage = ((progress * 10.0) as i32).clamp(0, 9) as u8;
        if dig.stage != Some(stage) {
            self.show_progress(i, dig.pos, Some(stage));
            if let Some(d) = &mut self.players[i].dig {
                d.stage = Some(stage);
            }
        }
    }

    fn send_dig_effect(&mut self, dig: Dig, elapsed: u64) {
        let kind = if elapsed.is_multiple_of(4) { 2020 } else { 2019 };
        let data = match dig.face {
            Face::Down => 0,
            Face::Up => 1,
            Face::North => 2,
            Face::South => 3,
            Face::West => 4,
            Face::East => 5,
        };
        // ServerLevel.levelEvent(null, ...) includes the player doing the
        // work, unlike the crack overlay. The sound radius is 64 blocks.
        let pos = dig.pos;
        for p in &mut self.players {
            if !p.here || p.profile.edition != crate::session::Edition::Java {
                continue;
            }
            let dx = p.position.x - f64::from(pos.x);
            let dy = p.position.y - f64::from(pos.y);
            let dz = p.position.z - f64::from(pos.z);
            if dx * dx + dy * dy + dz * dz < 64.0 * 64.0 {
                p.send(ViewUpdate::LevelEvent { kind, pos, data });
            }
        }
    }

    // ---- the actions ----

    /// Fires `PlayerInteract`; true if it was not cancelled (and the player is still there).
    pub(super) fn interact(
        &mut self,
        i: usize,
        action: InteractAction,
        hand: Hand,
        target: Option<(BlockPos, Face)>,
    ) -> bool {
        let mut event = Event::PlayerInteract {
            player: self.players[i].profile.uuid,
            action,
            hand,
            pos: target.map(|t| t.0),
            face: target.map(|t| t.1),
            cancelled: false,
        };
        self.fire(&mut event);
        !matches!(
            event,
            Event::PlayerInteract {
                cancelled: true,
                ..
            }
        ) && !self.players[i].closing
    }

    pub(super) fn dig_start(&mut self, i: usize, pos: BlockPos, face: Face) {
        if !self.begin_block_action(i, &[pos]) {
            return;
        }
        if self.protected_spawn(i, pos) {
            self.spawn_protection_message(i, pos);
            self.reject_blocks(i, &[pos]);
            return;
        }
        if !self.interact(
            i,
            InteractAction::LeftClickBlock,
            Hand::Main,
            Some((pos, face)),
        ) {
            self.reject_blocks(i, &[pos]);
            return;
        }
        let (mode, position, sneaking) = {
            let p = &self.players[i];
            (p.game_mode, p.position, p.sneaking)
        };
        if mode == GameMode::Adventure && !self.adventure_may_mine(i, pos) {
            self.clear_dig_overlay(i);
            self.reject_blocks(i, &[pos]);
            return;
        }
        if mode != GameMode::Spectator && self.player_within_reach(i, pos) {
            let _ = (position, sneaking);
            if self.note_block_attacked(pos) {
                self.award_custom(i, "play_noteblock", 1);
            }
            // A Bedrock client breaks an item frame as a block.
            if self.block_at(pos).is_some_and(|b| b.is_air())
                && let Some(id) = self.hanging_in_cell(pos)
            {
                self.hurt_hanging(id, super::hanging::HangingHit::Player(i));
                return;
            }
        }
        if mode != GameMode::Spectator
            && self.listening()
            && let Some(state) = self.block_at(pos).filter(|s| !s.is_air())
        {
            // BlockDamageEvent: the player starts to dig; `instabreak` when it goes at once.
            let ctx = self.mining_context(i);
            let held = self.held_item(i).map(|s| s.item);
            let insta = mode == GameMode::Creative || mining::break_ticks(state, held, &ctx) == Some(0);
            let uuid = self.players[i].profile.uuid.to_string();
            let mut nums = vec![
                f64::from(pos.x),
                f64::from(pos.y),
                f64::from(pos.z),
                f64::from(face as u8),
                f64::from(u8::from(insta)),
            ];
            let mut stacks = vec![self.held_item(i).cloned()];
            if self.occur_stacks("block_damage", vec![uuid], &mut nums, &mut stacks) {
                self.resync_block(i, pos);
                return;
            }
        }
        match mode {
            GameMode::Creative => {
                if self.creative_may_break(i) {
                    self.break_block(i, pos);
                } else {
                    self.resync_block(i, pos);
                }
            }
            GameMode::Survival | GameMode::Adventure => {
                if mode != self.players[i].game_mode
                    || (mode == GameMode::Adventure && !self.adventure_may_mine(i, pos))
                {
                    self.resync_block(i, pos);
                    return;
                }
                // `DragonEggBlock.attack`: a punched egg teleports instead of being mined.
                if self.player_within_reach(i, pos) && self.teleport_dragon_egg(pos) {
                    return;
                }
                let state = self
                    .block_at(pos)
                    .filter(|s| !s.is_air() && within_reach(position, sneaking, pos));
                let Some(state) = state else {
                    self.resync_block(i, pos);
                    return;
                };
                // Another dig started: the earlier one is abandoned.
                if let Some(old) = self.players[i].dig.map(|d| d.pos) {
                    self.clear_dig_overlay(i);
                    self.resync_block(i, old);
                }
                let ctx = self.mining_context(i);
                let held = self.held_item(i).map(|s| s.item);
                match mining::break_ticks(state, held, &ctx) {
                    None => self.resync_block(i, pos),
                    Some(0) => self.break_block(i, pos),
                    Some(_) => {
                        self.players[i].dig = Some(Dig {
                            pos,
                            face,
                            start_tick: self.ticks,
                            stage: None,
                        });
                        self.tick_dig(i);
                    }
                }
            }
            GameMode::Spectator => self.resync_block(i, pos),
        }
    }

    pub(super) fn dig_cancel(&mut self, i: usize, pos: BlockPos) {
        if self.players[i].dig.is_some_and(|d| d.pos == pos) {
            self.clear_dig_overlay(i);
            if self.listening() {
                // BlockDamageAbortEvent: the player stopped digging before the block broke.
                let uuid = self.players[i].profile.uuid.to_string();
                let mut nums = vec![f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)];
                let mut stacks = vec![self.held_item(i).cloned()];
                self.occur_stacks("block_damage_abort", vec![uuid], &mut nums, &mut stacks);
            }
        }
    }

    pub(super) fn dig_finish(&mut self, i: usize, pos: BlockPos, _face: Face) {
        if !self.begin_block_action(i, &[pos]) {
            return;
        }
        if self.protected_spawn(i, pos) {
            self.clear_dig_overlay(i);
            self.reject_blocks(i, &[pos]);
            return;
        }
        match self.players[i].game_mode {
            // Creative breaks on `DigStart`; vanilla ignores the finish as well.
            GameMode::Creative => {}
            GameMode::Survival | GameMode::Adventure => {
                let Some(dig) = self.players[i].dig.filter(|d| d.pos == pos) else {
                    self.resync_block(i, pos);
                    return;
                };
                let in_reach = self.player_within_reach(i, pos);
                let state = self
                    .block_at(pos)
                    .filter(|s| !s.is_air() && in_reach);
                let enough = state.is_some_and(|s| {
                    let elapsed = self.ticks.saturating_sub(dig.start_tick);
                    self.dig_rate(i, s) * (elapsed + 1) as f32 >= FINISH_PROGRESS
                });
                self.clear_dig_overlay(i);
                if enough {
                    self.break_block(i, pos);
                } else {
                    self.resync_block(i, pos);
                }
            }
            GameMode::Spectator => self.resync_block(i, pos),
        }
    }

    /// Breaks the block at `pos` for player `i`: checks, event, the change, drops, effects and
    /// tool wear. Rejections resynchronise the block.
    fn break_block(&mut self, i: usize, pos: BlockPos) {
        let p = &self.players[i];
        let game_mode = p.game_mode;
        let creative = game_mode == GameMode::Creative;
        let player = p.profile.uuid;
        let held_id = self.held_item(i).map(|s| s.item);
        let state = if self.player_within_reach(i, pos) && self.in_world_height(pos) {
            self.block_at(pos)
                .filter(|b| !b.is_air() && (creative || blocks::destroy_time(*b) >= 0.0))
        } else {
            None
        };
        let Some(state) = state else {
            self.resync_block(i, pos);
            return;
        };
        if game_mode == GameMode::Adventure && !self.adventure_may_mine(i, pos) {
            self.resync_block(i, pos);
            return;
        }
        // `ServerPlayerGameMode.destroyBlock`: game master blocks need an operator in creative.
        if super::command_blocks::is_game_master_block(state) && !self.can_use_game_master_blocks(i)
        {
            self.resync_block(i, pos);
            return;
        }
        let drop_items = !creative && mining::correct_tool_for_drops(state, held_id);
        // CraftBukkit rolls the block's experience before `BlockBreakEvent`, so a plugin can read and
        // change it. Without such a listener the core rolls it after the loot, as vanilla does.
        let exp_event = self.wants(crate::extension::interest::BREAK);
        let exp = if exp_event && drop_items {
            self.roll_block_experience(i, state)
        } else {
            0
        };
        let mut event = Event::BlockBreak {
            player,
            pos,
            state,
            drop_items,
            exp,
            cancelled: false,
        };
        self.fire(&mut event);
        let Event::BlockBreak {
            drop_items,
            exp,
            cancelled,
            ..
        } = event
        else {
            return;
        };
        // The extension may have changed the block, the player or the held item meanwhile.
        // The held item may legitimately change inside the event; drops and wear use whatever
        // is held now.
        let still = self.players[i].game_mode == game_mode
            && !self.players[i].closing
            && self.player_within_reach(i, pos)
            && (game_mode != GameMode::Adventure || self.adventure_may_mine(i, pos))
            && self.block_at(pos) == Some(state);
        if cancelled || !still || self.opaque_shulker_at(pos) {
            self.resync_block(i, pos);
            return;
        }
        // The block, the other half of a door / bed / tall plant and the cascade; popped
        // blocks and a container's items drop.
        // BeehiveBlock.playerDestroy: the bees come out unless the tool has Silk Touch.
        if !creative && composter_data::tags::block_has_tag(state, "beehives") {
            let silk = self
                .held_item(i)
                .is_some_and(|s| enchant_level(s, "minecraft:silk_touch") > 0);
            let bees = match self.chunks.entity(pos) {
                Some(composter_world::BlockEntity::Beehive(h)) => h.bees.len() as i32,
                _ => 0,
            };
            let tool = self.held_item(i).cloned();
            self.trigger_bee_nest_destroyed(i, pos, state, tool, bees);
            self.hive_broken(pos, Some(i), silk);
        }
        self.heart_will_destroy(i, pos, state);
        // `TripWireBlock.playerWillDestroy`: shears disarm the string first.
        let shears = self
            .held_item(i)
            .is_some_and(|s| items::name(s.item) == Some("minecraft:shears"));
        let state = self.tripwire_will_destroy(pos, state, shears);
        let creative_hive = if creative { self.creative_hive_stack(pos, state) } else { None };
        let shulker = self.shulker_item(pos, state);
        let decoration = self.decoration_at(pos).cloned();
        let (applied, partners) = self.break_with_cascade(pos, state);
        if applied.first().is_none_or(|a| a.pos != pos) {
            self.resync_block(i, pos);
            return;
        }
        let chunk = pos.chunk();
        for (n, o) in self.players.iter_mut().enumerate() {
            if n != i && o.sent_chunks.contains(&chunk) {
                o.send(ViewUpdate::BlockBreakEffect { pos, state });
            }
        }
        self.game_event(
            super::sculk::GameEvent::BlockDestroy,
            super::sculk::sensors::block_centre(pos),
            super::sculk::Source::entity_state(player, state),
        );
        // `BlockDropItemEvent`: the loot of this break is held back until the event has decided.
        let capture = self.wants(crate::extension::interest::DROP_ITEMS);
        if capture {
            self.drop_capture = Some(Vec::new());
        }
        if let Some(stack) = creative_hive {
            self.drop_creative_hive(pos, stack);
        } else if let Some(item) = shulker {
            if drop_items
                || creative
                    && item
                        .meta
                        .as_ref()
                        .is_some_and(|meta| meta.container.is_some())
            {
                self.spawn_block_drop(pos, item);
            }
        } else if drop_items {
            self.drop_block_loot(i, pos, state, &applied, decoration.as_ref());
            if !exp_event {
                self.drop_block_experience(i, pos, state);
            }
            // A removed partner checks the resulting world, where the mined half is gone.
            for (at, half) in partners {
                self.drop_loot(at, half, &LootContext::player(None, false, 0), &[]);
            }
        }
        // A suppressed or special drop does not go through the usual
        // loot table. Do not let its captured bees reach a later block.
        if composter_data::tags::block_has_tag(state, "beehives") {
            self.chunks.hive_bees.remove(&pos);
        }
        if exp_event && exp > 0 {
            // The experience stays whatever `setDropItems` says, and a plugin may add some to a block
            // that has none (`ServerPlayerGameMode.destroyBlock`).
            self.pop_block_experience(pos, exp);
        }
        if capture {
            let held = self.drop_capture.take().unwrap_or_default();
            self.release_block_drops(player, pos, state, held);
        }
        if !creative {
            // `Block.dropResources` -> `InfestedBlock.spawnAfterBreak` (the experience is rolled above).
            let silk = self.held_item(i).is_some_and(|s| enchant_level(s, "minecraft:silk_touch") > 0);
            if !silk {
                self.spawn_infestation(pos, state);
            }
            // `Block.playerDestroy`.
            if let Some(name) = blocks::block_id(state).and_then(blocks::block_name) {
                self.award_stat(i, super::stats::StatType::Mined, name, 1);
            }
            self.wear_tool(i, state);
            self.add_exhaustion_because(i, 0.005, "BLOCK_MINED");
        }
    }

    /// `CraftEventFactory.handleBlockDropItemEvent`: tells the extension what the broken block
    /// drops. Items it removes from the list never appear, a cancelled event drops nothing, and the
    /// rest spawns (each through `ItemSpawn`) with the stack the extension left.
    fn release_block_drops(
        &mut self,
        player: Uuid,
        pos: BlockPos,
        state: BlockState,
        held: Vec<(Position, Velocity, ItemStack)>,
    ) {
        if held.is_empty() {
            return;
        }
        let mut nums = vec![
            self.dim.index() as f64,
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
            f64::from(state.0),
            held.len() as f64,
        ];
        for (at, _, _) in &held {
            nums.extend([at.x, at.y, at.z]);
        }
        let mut stacks: Vec<Option<ItemStack>> =
            held.iter().map(|(_, _, stack)| Some(stack.clone())).collect();
        let cancelled = self.occur_stacks(
            "block_drop_items",
            vec![player.to_string()],
            &mut nums,
            &mut stacks,
        );
        if cancelled {
            return;
        }
        // A list that came back shorter or longer than it left cannot be matched up: keep all.
        let matched = stacks.len() == held.len();
        for (n, (at, velocity, original)) in held.into_iter().enumerate() {
            let stack = if matched {
                stacks[n].clone()
            } else {
                Some(original)
            };
            if let Some(stack) = stack {
                self.finish_popped_item(at, stack, velocity);
            }
        }
    }

    fn drop_block_loot(
        &mut self,
        i: usize,
        pos: BlockPos,
        state: BlockState,
        applied: &[composter_blocks::Applied],
        decoration: Option<&composter_world::Decoration>,
    ) {
        let (held, silk, fortune) = match self.held_item(i) {
            Some(s) => (
                Some(s.item),
                enchant_level(s, "minecraft:silk_touch") > 0,
                enchant_level(s, "minecraft:fortune"),
            ),
            None => (None, false, 0),
        };
        self.drop_loot_with_decoration(
            pos,
            state,
            &LootContext::player(held, silk, fortune),
            applied,
            decoration,
        );
    }

    /// The loot context of breaking a block with `tool` (`None`: bare hand).
    fn loot_context_of(tool: Option<&ItemStack>) -> LootContext {
        match tool {
            Some(s) => LootContext::player(
                Some(s.item),
                enchant_level(s, "minecraft:silk_touch") > 0,
                enchant_level(s, "minecraft:fortune"),
            ),
            None => LootContext::player(None, false, 0),
        }
    }

    /// What the loot table of the block at `pos` yields for `tool` (`CoreApi::block_drops`),
    /// without regard to whether the tool is the right one (that is the break's business, as in
    /// `Block.getDrops`). The generator advances like it does for a real break.
    pub(super) fn api_block_drops(
        &mut self,
        pos: BlockPos,
        tool: Option<&ItemStack>,
    ) -> Vec<ItemStack> {
        if !self.in_world_height(pos) || !self.chunks.ensure(pos.chunk()) {
            return Vec::new();
        }
        let Some(state) = self.block_at(pos).filter(|s| !s.is_air()) else {
            return Vec::new();
        };
        let ctx = Self::loot_context_of(tool);
        let drops = {
            let chunks = &self.chunks;
            let block_at = |p| chunks.block_at(p);
            composter_data::loot::block_drops_at(state, &ctx, pos, &block_at, &mut self.rng)
        };
        let mut out = Vec::new();
        for (item, mut count) in drops {
            let max = u32::from(items::max_stack_size(item).max(1));
            while count > 0 {
                let n = count.min(max);
                count -= n;
                let mut stack = ItemStack::new(item, n as u8);
                if let Some(data) = self.decoration_at(pos) {
                    super::decorations::copy_to_drop(state, data, &mut stack);
                }
                if ctx.silk_touch && composter_data::tags::block_has_tag(state, "beehives") {
                    let bees = match self.chunks.entity(pos) {
                        Some(composter_world::BlockEntity::Beehive(hive)) => hive.bees.as_slice(),
                        _ => &[],
                    };
                    super::mobs::bee::copy_hive_contents(&mut stack, state, bees);
                }
                out.push(stack);
            }
        }
        out
    }

    /// `CoreApi::break_block_naturally`.
    pub(super) fn api_break_naturally(
        &mut self,
        pos: BlockPos,
        tool: Option<&ItemStack>,
        drop_loot: bool,
    ) -> bool {
        if !self.in_world_height(pos) || !self.chunks.ensure(pos.chunk()) {
            return false;
        }
        let Some(state) = self.block_at(pos).filter(|s| !s.is_air()) else {
            return false;
        };
        // No tool: "regardless of the tool"; with one, it has to be the right one.
        let drops =
            drop_loot && tool.is_none_or(|t| mining::correct_tool_for_drops(state, Some(t.item)));
        let decoration = self.decoration_at(pos).cloned();
        let (applied, partners) = self.break_with_cascade(pos, state);
        if applied.first().is_none_or(|a| a.pos != pos) {
            return false;
        }
        let chunk = pos.chunk();
        for o in &mut self.players {
            if o.sent_chunks.contains(&chunk) {
                o.send(ViewUpdate::BlockBreakEffect { pos, state });
            }
        }
        if drops {
            self.drop_loot_with_decoration(pos, state, &Self::loot_context_of(tool), &applied, decoration.as_ref());
            for (at, half) in partners {
                self.drop_loot(at, half, &LootContext::player(None, false, 0), &[]);
            }
        }
        self.spawn_after_break(pos, state, tool, drops);
        true
    }

    /// `ItemStack.hurtAndBreak` for a mined block: `damage_per_block` points, each of which
    /// the unbreaking enchantment cancels with probability `level / (level + 1)`.
    fn wear_tool(&mut self, i: usize, state: BlockState) {
        let p = &self.players[i];
        let held = usize::from(p.held);
        let Some(stack) = p.inventory[held].clone() else {
            return;
        };
        let max = max_damage(stack.item);
        let Some(tool) = items::tool(stack.item) else {
            return;
        };
        if max == 0
            || tool.damage_per_block == 0
            || stack.meta.as_ref().is_some_and(|m| m.unbreakable)
            || blocks::destroy_time(state) == 0.0
        {
            return;
        }
        let unbreaking = u32::from(enchant_level(&stack, "minecraft:unbreaking"));
        let mut points = 0u16;
        for _ in 0..tool.damage_per_block {
            if self.rng.below(unbreaking + 1) == 0 {
                points += 1;
            }
        }
        if points == 0 {
            return;
        }
        let Some(points) = self.item_damage_allowed(i, &stack, points) else {
            return;
        };
        let mut worn = stack;
        self.trigger_item_durability(i, &worn, worn.damage.saturating_add(points));
        worn.damage = worn.damage.saturating_add(points);
        let slot = Slot::Inventory(held as u8);
        let broke = worn.damage >= max;
        let before = worn.clone();
        self.players[i].put_slot(slot, if broke { None } else { Some(worn) });
        if broke {
            self.award_item_stat(i, super::stats::StatType::Broken, before.item, 1);
            self.item_broke(i, before);
        }
    }

    // ---- pose flags ----

    pub(super) fn set_sneaking(&mut self, i: usize, on: bool) {
        if self.players[i].sneaking == on || self.players[i].closing {
            return;
        }
        let mut event = Event::PlayerToggleSneak {
            player: self.players[i].profile.uuid,
            sneaking: on,
        };
        self.fire(&mut event);
        self.players[i].sneaking = on;
        if on {
            self.sneak_dismount(i);
        }
    }

    pub(super) fn set_sprinting(&mut self, i: usize, on: bool) {
        if self.players[i].sprinting == on || self.players[i].closing {
            return;
        }
        let mut event = Event::PlayerToggleSprint {
            player: self.players[i].profile.uuid,
            sprinting: on,
        };
        self.fire(&mut event);
        self.players[i].sprinting = on;
    }

    /// `UseItem`: fires `PlayerInteract` (`RightClickAir`) and dispatches the held item.
    pub(super) fn use_item(
        &mut self,
        i: usize,
        hand: Hand,
        rotation: Option<crate::session::Rotation>,
    ) {
        if !self.players[i].loaded || self.players[i].closing || self.players[i].dead {
            return;
        }
        if !self.interact(i, InteractAction::RightClickAir, hand, None) {
            return;
        }
        // `ServerPlayerGameMode.useItem`: an item on cooldown passes.
        let held = self.hand_slot(i, hand);
        if self.players[i].inventory[held]
            .as_ref()
            .is_some_and(|stack| self.on_cooldown(i, stack.item))
        {
            return;
        }
        // `Item.use` of most items awards `used`; a bow, crossbow or trident does it on release.
        let item = self.players[i].inventory[held]
            .as_ref()
            .map(|stack| stack.item);
        let mut awards = true;
        let handled = self.use_bucket(i, hand, rotation)
            || self.use_spawn_egg_in_fluid(i, hand, rotation)
            || self.try_place_boat_item(i, hand, rotation)
            || self.try_boost_strider(i, hand)
            || self.try_use_fishing_rod(i, hand, rotation)
            || self.try_throw_projectile(i, hand, rotation)
            || self.try_use_eye_of_ender(i, hand)
            || self.try_fill_bottle(i, hand)
            || self.use_written_book(i, hand)
            || {
                let started = self.players[i].eating.is_none()
                    && self.try_start_ranged_use(i, hand, rotation);
                awards &= !started;
                started
            }
            || self.use_empty_map(i, hand)
            || self.use_knowledge_book(i, hand)
            || self.equip_hand_item(i, hand);
        if handled {
            if let (true, Some(item)) = (awards, item) {
                self.award_item_stat(i, super::stats::StatType::Used, item, 1);
            }
            return;
        }
        self.start_eating(i, hand);
    }
}

#[cfg(test)]
mod spawn_protection_tests {
    use super::spawn_protected;

    #[test]
    fn square_boundary_and_exemptions() {
        assert!(spawn_protected(true, true, false, 16, (0, 0), (-16, 16)));
        assert!(!spawn_protected(true, true, false, 16, (0, 0), (17, 0)));
        assert!(!spawn_protected(true, true, true, 16, (0, 0), (0, 0)));
        assert!(!spawn_protected(true, false, false, 16, (0, 0), (0, 0)));
        assert!(!spawn_protected(false, true, false, 16, (0, 0), (0, 0)));
        assert!(!spawn_protected(true, true, false, 0, (0, 0), (0, 0)));
        assert!(!spawn_protected(true, true, false, -1, (0, 0), (0, 0)));
    }
}
