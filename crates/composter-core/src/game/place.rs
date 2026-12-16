//! Using a hand on a block (`UseItemOn`): interacting with the block or placing the held block
//! item, with vanilla's rules from `composter-blocks`.
//!
//! Order (`ServerPlayerGameMode.useItemOn`):
//!
//! 1. `PlayerInteract` (cancellable), then the common checks (game mode, reach, loaded block).
//! 2. Unless the player sneaks with an item in either hand: [`composter_blocks::interaction`] —
//!    doors, trapdoors, fence gates and levers toggle, and buttons press (with their sound for the other viewers;
//!    the clicking client plays it itself), chests and barrels open (`ContainerOpen`), the
//!    crafting table opens, `Nothing` consumes the click.
//! 3. A block that consumes the click without an implemented interaction
//!    ([`composter_blocks::is_interactive`]: furnaces, beds, ...) stops here.
//! 4. Survival, creative, or Adventure with an explicit can_place_on match: [`composter_blocks::placement`] gives the block changes (the
//!    oriented state, second halves, double slabs); none of their collision boxes may overlap a
//!    live non-spectator player; `BlockPlace` fires (the extension may change the state, which
//!    is then validated again: another state of the same block keeps the other parts, another
//!    block replaces the whole placement); the changes are applied with the neighbour cascade.
//!    A two-part block whose state the extension changed (a door with another facing, hinge or
//!    `open`) ends up with both halves matching the new half: the other half takes the
//!    properties through its neighbour update, as in vanilla. The same holds for a door half
//!    set through `CoreApi::set_block`. Non-creative placement consumes one item of the used hand. A placed
//!    container takes the item's custom name.
//!
//! Anything refused answers the client with the true state of the clicked block, the block on
//! the clicked face and both hands.

use composter_blocks::{Interaction, UseContext, redstone};
use composter_data::{blocks, items, tags};
use composter_world::{BlockPos, BlockState};

use super::Game;
use super::blocks::ContainerFate;
use super::inventory::{add_to_main, enchant_level};
use super::items::player_box;
use super::phys::Bx;
use crate::extension::{Event, InteractAction};
use crate::session::{Edition, Face, GameMode, Hand, ItemStack, OFFHAND_SLOT, Slot};

fn cursor_ok(cursor: [f32; 3]) -> bool {
    cursor
        .iter()
        .all(|c| c.is_finite() && (0.0..=1.0).contains(c))
}

impl Game {
    /// Whether the collision shape of `state` at `pos` would overlap a player's body.
    pub(super) fn blocks_a_player(&self, pos: BlockPos, state: BlockState) -> bool {
        let at = [f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)];
        let shape: Vec<Bx> = blocks::collision_boxes(state)
            .iter()
            .map(|b| Bx {
                min: [at[0] + b.min_x, at[1] + b.min_y, at[2] + b.min_z],
                max: [at[0] + b.max_x, at[1] + b.max_y, at[2] + b.max_z],
            })
            .collect();
        self.players
            .iter()
            .filter(|p| !p.closing && p.solid_body())
            .any(|p| {
                let body = player_box(p);
                shape.iter().any(|b| b.intersects(&body))
            })
    }

    pub(super) fn hand_slot(&self, i: usize, hand: Hand) -> usize {
        match hand {
            Hand::Main => usize::from(self.players[i].held),
            Hand::Off => usize::from(OFFHAND_SLOT),
        }
    }

    /// `ServerPlayerGameMode.useItemOn`: the click, then `item_used_on_block` unless the client had
    /// to be corrected (nothing consumed the click).
    pub(super) fn use_item_on(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        face: Face,
        cursor: [f32; 3],
    ) {
        let tool = self.players[i].inventory[self.hand_slot(i, hand)].clone();
        let before = (
            self.block_at(pos),
            self.players[i].window.is_some(),
            self.players[i].sleeping.is_some(),
        );
        self.use_rejected = false;
        self.default_block_use = false;
        self.use_item_on_block(i, hand, pos, face, cursor);
        if i < self.players.len() {
            self.stats_for_block_use(i, pos, before);
        }
        let default_use = std::mem::take(&mut self.default_block_use);
        if !std::mem::take(&mut self.use_rejected) && i < self.players.len() {
            // `ServerPlayerGameMode.useItemOn`: the item's use fires `item_used_on_block`; the
            // block's own use (`useWithoutItem`) fires `default_block_use` instead.
            if default_use {
                self.trigger_block_use(i, pos, None, "default_block_use");
            } else {
                self.trigger_item_used_on_block(i, pos, tool.clone());
            }
            self.trigger_block_use(i, pos, tool, "any_block_use");
        }
    }

    fn use_item_on_block(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        face: Face,
        cursor: [f32; 3],
    ) {
        let target = face.offset(pos);
        if !self.begin_block_action(i, &[pos, target]) {
            self.use_rejected = true;
            return;
        }
        if self.protected_spawn(i, pos) {
            self.spawn_protection_message(i, pos);
            self.reject_blocks(i, &[pos, target]);
            return;
        }
        if !cursor_ok(cursor)
            || !self.interact(i, InteractAction::RightClickBlock, hand, Some((pos, face)))
        {
            self.reject_blocks(i, &[pos, target]);
            return;
        }
        // A Bedrock client clicks an item frame as a block: the frame stands in an air cell.
        if self.block_at(pos).is_some_and(|b| b.is_air())
            && let Some(id) = self.hanging_in_cell(pos)
        {
            self.use_rejected = true;
            if self.may_use_block(i, pos) {
                self.interact_hanging(i, id, hand, None);
            }
            return;
        }
        // A client cannot click air; vanilla's ray never hits it.
        let Some(clicked) = self.block_at(pos).filter(|b| !b.is_air()) else {
            self.reject_blocks(i, &[pos, target]);
            return;
        };
        if !self.may_use_block(i, pos) || self.players[i].game_mode == GameMode::Spectator {
            self.reject_blocks(i, &[pos, target]);
            return;
        }
        let held_item = self.players[i].inventory[self.hand_slot(i, hand)]
            .as_ref()
            .map(|stack| stack.item);
        if self.use_bucket_click(i, hand, pos, face, clicked) {
            if let Some(item) = held_item {
                self.award_item_stat(i, super::stats::StatType::Used, item, 1);
            }
            return;
        }
        let p = &self.players[i];
        let ctx = UseContext {
            clicked: pos,
            face,
            cursor,
            player_feet: p.position,
            player_rotation: p.rotation,
            sneaking: p.sneaking,
        };
        let has_item = p.inventory[usize::from(p.held)].is_some()
            || p.inventory[usize::from(OFFHAND_SLOT)].is_some();
        if p.game_mode == GameMode::Adventure
            && matches!(
                blocks::name(clicked),
                Some("minecraft:comparator" | "minecraft:repeater" | "minecraft:redstone_wire")
            )
        {
            self.reject_blocks(i, &[pos, target]);
            return;
        }
        let slot = self.hand_slot(i, hand);
        let item = p.inventory[slot].as_ref().map(|stack| stack.item);
        let place_head_on_note = blocks::name(clicked) == Some("minecraft:note_block")
            && face == Face::Up
            && item.is_some_and(|item| tags::item_has_tag(item, "note_block_top_instruments"));
        if !(p.sneaking && has_item) {
            if hand == Hand::Main
                && blocks::name(clicked) == Some(super::bell::BELL)
                && self.use_bell(i, pos, clicked, face, cursor[1])
            {
                self.award_custom(i, "bell_ring", 1);
                self.default_block_use = true;
                return;
            }
            if self.use_special_block(i, hand, pos, clicked, item, face, cursor) {
                self.default_block_use = !matches!(
                    blocks::name(clicked),
                    Some(super::spawners::SPAWNER | super::trial_spawner::TRIAL_SPAWNER | super::vault::VAULT)
                );
                return;
            }
            if self.ignite_block(i, hand, &ctx, true) {
                return;
            }
            match (hand == Hand::Main && !place_head_on_note)
                .then(|| composter_blocks::interaction(self, pos, &ctx))
                .flatten()
            {
                Some(Interaction::Changes { changes, sound }) => {
                    self.toggle_blocks(i, &changes, sound);
                    // Stripping, tilling and flattening use the tool; a door does not use the hand.
                    if let Some(item) = item.filter(|item| {
                        ["axes", "hoes", "shovels"]
                            .iter()
                            .any(|tag| tags::item_has_tag(*item, tag))
                    }) {
                        self.award_item_stat(i, super::stats::StatType::Used, item, 1);
                    } else {
                        self.default_block_use = true;
                    }
                    return;
                }
                Some(Interaction::OpenContainer) => {
                    self.default_block_use = true;
                    self.use_container_block(i, pos);
                    return;
                }
                Some(Interaction::OpenCraftingTable) => {
                    self.default_block_use = true;
                    self.use_crafting_table(i, pos);
                    return;
                }
                Some(Interaction::OpenEnchantingTable) => {
                    self.default_block_use = true;
                    self.use_station_block(i, pos, super::stations::StationKind::Enchanting);
                    return;
                }
                Some(Interaction::OpenAnvil) => {
                    self.default_block_use = true;
                    self.use_station_block(i, pos, super::stations::StationKind::Anvil);
                    return;
                }
                Some(Interaction::OpenGrindstone) => {
                    self.default_block_use = true;
                    self.use_station_block(i, pos, super::stations::StationKind::Grindstone);
                    return;
                }
                Some(
                    interaction @ (Interaction::OpenStonecutter
                    | Interaction::OpenLoom
                    | Interaction::OpenCartographyTable
                    | Interaction::OpenSmithingTable),
                ) => {
                    use super::stations::StationKind;
                    let kind = match interaction {
                        Interaction::OpenStonecutter => StationKind::Stonecutter,
                        Interaction::OpenLoom => StationKind::Loom,
                        Interaction::OpenCartographyTable => StationKind::Cartography,
                        _ => StationKind::Smithing,
                    };
                    self.use_station_block(i, pos, kind);
                    self.default_block_use = true;
                    return;
                }
                Some(Interaction::Nothing) => return,
                None => {}
            }
            if hand == Hand::Main && !place_head_on_note && composter_blocks::is_interactive(clicked) {
                // Consumed by the block (a screen or action the core does not implement).
                self.reject_blocks(i, &[target]);
                return;
            }
        }
        if !self.ignite_block(i, hand, &ctx, false)
            && !(super::vehicles::is_fence(clicked) && self.tie_to_fence(i, pos))
            && !self.use_lodestone(i, hand, pos, clicked)
            && !self.use_end_crystal(i, hand, pos, clicked)
            && !self.use_hanging_item(i, hand, pos, face)
            && !self.use_brush(i, hand)
            && !self.use_armor_stand_item(i, hand, pos, face)
            && !self.use_cushion_item(i, hand, pos, face, cursor)
            && !self.use_copper_statue(i, hand, pos, clicked)
            && !self.use_copper_tool(i, hand, pos, clicked)
            && !self.use_minecart_item(i, hand, pos, clicked)
            && !self.use_spawn_egg(i, hand, pos, face, clicked)
            && !self.use_bone_meal(i, hand, pos, face)
            // Java sends `UseItem` after an unconsumed `UseItemOn`; only a Bedrock click on a block
            // stands for both (`EmptyMapItem` has no `useOn`).
            && !(self.players[i].profile.edition == Edition::Bedrock
                && self.use_empty_map(i, hand))
            && !self.use_firework(i, hand, pos, face, cursor)
            && !self.place_block(i, hand, &ctx)
        {
            self.reject_blocks(i, &[pos, target]);
        } else if let Some(item) = item {
            // `ItemStack.useOn`: the item did something.
            self.award_item_stat(i, super::stats::StatType::Used, item, 1);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn use_special_block(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        clicked: BlockState,
        item: Option<u32>,
        face: Face,
        cursor: [f32; 3],
    ) -> bool {
        let name = blocks::name(clicked).unwrap_or("");
        if matches!(name, super::spawners::SPAWNER | super::trial_spawner::TRIAL_SPAWNER)
            && self.use_spawn_egg(i, hand, pos, face, clicked)
        {
            return true;
        }
        if name == super::vault::VAULT && self.use_vault(i, hand, pos) {
            return true;
        }
        if hand == Hand::Main && self.use_berries(i, hand, pos, clicked, item) {
            return true;
        }
        if hand == Hand::Main
            && name == "minecraft:moving_piston"
            && self
                .chunks
                .get(pos.chunk())
                .is_some_and(|chunk| !chunk.moving_pistons.iter().any(|motion| motion.pos == pos))
        {
            self.apply_block_changes(&[(pos, BlockState::AIR)], ContainerFate::Discard);
            return true;
        }
        if hand == Hand::Main && name.ends_with("_bed") && self.dim.beds_explode() {
            // `BedBlock.useWithoutItem`: beds do not work here and blow up (power 5, with fire).
            self.apply_block_changes(&[(pos, BlockState::AIR)], ContainerFate::Drop);
            self.explode(super::explosion::Spec {
                center: [
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y) + 0.5,
                    f64::from(pos.z) + 0.5,
                ],
                radius: 5.0,
                fire: true,
                interaction: self
                    .destroy_interaction(composter_world::gamerules::Rule::BlockExplosionDropDecay),
                source: Default::default(),
            });
            return true;
        }
        if hand == Hand::Main && self.teleport_dragon_egg(pos) {
            return true;
        }
        if hand == Hand::Main && name.ends_with("_bed") {
            self.use_bed(i, pos, clicked);
            return true;
        }
        if name == "minecraft:respawn_anchor" {
            let glowstone =
                item.is_some_and(|item| items::name(item) == Some("minecraft:glowstone"));
            if self.use_respawn_anchor(i, hand, pos, clicked, glowstone) {
                return true;
            }
        }
        if name == "minecraft:end_portal_frame"
            && item.is_some_and(|item| items::name(item) == Some("minecraft:ender_eye"))
            && self.insert_ender_eye(pos, clicked)
        {
            self.consume_hand_item(i, hand);
            return true;
        }
        if super::daylight::is_detector(clicked)
            && hand == Hand::Main
            && self.players[i].game_mode != GameMode::Adventure
        {
            self.update_daylight_detector(pos, clicked, true);
            // DaylightDetectorBlock.useWithoutItem emits BLOCK_CHANGE for a
            // player inversion, never for the regular daylight recalculation.
            let inverted = |state| blocks::properties(state).any(|p| p == ("inverted", "true"));
            if let Some(next) = self.block_at(pos).filter(|s| super::daylight::is_detector(*s))
                && inverted(next) != inverted(clicked)
            {
                self.game_event(
                    super::sculk::GameEvent::BlockChange,
                    super::sculk::sensors::block_centre(pos),
                    super::sculk::Source::entity_state(self.players[i].profile.uuid, next),
                );
            }
            return true;
        }
        if name == "minecraft:ender_chest" && hand == Hand::Main {
            return self.use_ender_chest(i, pos, clicked);
        }
        if (name == "minecraft:cake"
            || tags::block_has_tag(clicked, "candles")
            || tags::block_has_tag(clicked, "candle_cakes"))
            && self.use_cake_or_candle(i, hand, pos, clicked, item, cursor)
        {
            return true;
        }
        if name == "minecraft:composter" && self.use_composter(i, hand, pos, clicked, item) {
            return true;
        }
        if super::signs::is_sign(clicked) && self.use_sign(i, hand, pos, clicked, item) {
            return true;
        }
        if name == super::bookshelf::BOOKSHELF
            && self.use_bookshelf(i, hand, pos, clicked, face, cursor)
        {
            return true;
        }
        if name == super::lectern::LECTERN && self.use_lectern(i, hand, pos, clicked) {
            return true;
        }
        if name == super::pot::POT && self.use_decorated_pot(i, hand, pos) {
            return true;
        }
        if super::command_blocks::is_command_block(clicked)
            && hand == Hand::Main
            && self.use_command_block(i, pos)
        {
            return true;
        }
        if matches!(name, "minecraft:structure_block" | "minecraft:jigsaw")
            && hand == Hand::Main
            && self.use_structure_or_jigsaw(i, pos)
        {
            return true;
        }
        if name == "minecraft:beacon" && self.use_beacon(i, hand, pos) {
            return true;
        }
        if self.use_cauldron_block(i, hand, pos, clicked) {
            return true;
        }
        if name == super::jukebox::JUKEBOX && self.use_jukebox(i, hand, pos, clicked, item) {
            return true;
        }
        if super::campfire::is_campfire(clicked) && self.use_campfire(i, hand, pos, clicked, item) {
            return true;
        }
        if composter_data::tags::block_has_tag(clicked, "beehives")
            && self.use_beehive(i, hand, pos, clicked, item)
        {
            return true;
        }
        if name == "minecraft:flower_pot" || name.starts_with("minecraft:potted_") {
            if let Some(potted) = item.and_then(composter_blocks::potted_plant) {
                if name == "minecraft:flower_pot" {
                    self.apply_block_changes(&[(pos, potted)], ContainerFate::Drop);
                    self.consume_hand_item(i, hand);
                    self.award_custom(i, "pot_flower", 1);
                }
                return true;
            }
            if hand == Hand::Main {
                if let Some(plant) = composter_blocks::flower_pot_contents(clicked)
                    && let Some(empty) = blocks::default_state("minecraft:flower_pot")
                {
                    self.apply_block_changes(&[(pos, empty)], ContainerFate::Drop);
                    let plant = ItemStack::new(plant, 1);
                    if add_to_main(&mut self.players[i], plant.clone()) != 0 {
                        self.throw_stack(i, plant);
                    }
                }
                return true;
            }
        }
        if let Some(next) = composter_blocks::next_statue_pose(clicked) {
            let axe = item.is_some_and(|item| tags::item_has_tag(item, "axes"));
            if !axe {
                self.apply_block_changes(&[(pos, next)], ContainerFate::Drop);
                self.block_sound(pos, "entity.copper_golem_become_statue", 1.0, 1.0, None);
                return true;
            }
        }
        if matches!(
            name,
            "minecraft:redstone_ore" | "minecraft:deepslate_redstone_ore"
        ) {
            if let Some(lit) = blocks::state_from_properties(name, &[("lit", "true")]) {
                self.apply_block_changes(&[(pos, lit)], ContainerFate::Drop);
            }
            return item.and_then(items::block_item).is_none();
        }
        false
    }

    pub(super) fn consume_hand_item(&mut self, i: usize, hand: Hand) {
        if self.players[i].game_mode == GameMode::Creative {
            return;
        }
        let slot = self.hand_slot(i, hand);
        let p = &mut self.players[i];
        if let Some(mut stack) = p.inventory[slot].clone() {
            stack.count -= 1;
            p.put_slot(
                Slot::Inventory(slot as u8),
                (stack.count > 0).then_some(stack),
            );
        }
    }

    fn ignite_block(&mut self, i: usize, hand: Hand, ctx: &UseContext, clicked_only: bool) -> bool {
        let mode = self.players[i].game_mode;
        if !matches!(mode, GameMode::Survival | GameMode::Creative) {
            return false;
        }
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].clone() else {
            return false;
        };
        let sound = match items::name(stack.item) {
            Some("minecraft:flint_and_steel") => "item.flintandsteel.use",
            Some("minecraft:fire_charge") => "item.firecharge.use",
            _ => return false,
        };
        if self
            .block_at(ctx.clicked)
            .is_some_and(|b| blocks::name(b) == Some("minecraft:tnt"))
        {
            // `TntBlock.useItemOn`: the block becomes primed TNT instead of catching fire.
            if !self.ignite_tnt_block(ctx.clicked, super::tnt::Prime::Player(i)) {
                return false;
            }
            self.wear_igniter(i, hand);
            return true;
        }
        let Some((pos, state)) = composter_blocks::ignition(self, ctx) else {
            return false;
        };
        if clicked_only && pos != ctx.clicked {
            return false;
        }
        if self
            .apply_block_changes(&[(pos, state)], ContainerFate::Drop)
            .is_empty()
        {
            return false;
        }
        let flint = items::name(stack.item) == Some("minecraft:flint_and_steel");
        let pitch = if flint {
            0.8 + self.rng.next_f32() * 0.4
        } else {
            1.0 + (self.rng.next_f32() - self.rng.next_f32()) * 0.2
        };
        self.block_sound(pos, sound, 1.0, pitch, None);
        self.wear_igniter(i, hand);
        true
    }

    /// Survival wear of flint and steel (one point, unbreaking aware) or one fire charge.
    pub(super) fn wear_igniter(&mut self, i: usize, hand: Hand) {
        if self.players[i].game_mode != GameMode::Survival {
            return;
        }
        let slot = self.hand_slot(i, hand);
        let Some(mut stack) = self.players[i].inventory[slot].clone() else {
            return;
        };
        if items::name(stack.item) == Some("minecraft:flint_and_steel") {
            let unbreaking = u32::from(enchant_level(&stack, "minecraft:unbreaking"));
            if !stack.meta.as_ref().is_some_and(|m| m.unbreakable)
                && self.rng.below(unbreaking + 1) == 0
            {
                self.trigger_item_durability(i, &stack, stack.damage + 1);
                stack.damage += 1;
                let max = items::max_damage(stack.item);
                let item = stack.item;
                let broke = stack.damage >= max;
                self.players[i].put_slot(Slot::Inventory(slot as u8), (!broke).then_some(stack));
                if broke {
                    self.award_item_stat(i, super::stats::StatType::Broken, item, 1);
                }
            }
        } else {
            self.consume_hand_item(i, hand);
        }
    }

    /// Apply a block interaction and play its sound for the other viewers.
    pub(super) fn toggle_blocks(
        &mut self,
        i: impl Into<Option<usize>>,
        changes: &[(BlockPos, BlockState)],
        sound: Option<&'static str>,
    ) {
        // `None`: no player did it (a wind charge burst), so everybody hears the sound.
        let i: Option<usize> = i.into();
        // `LeverBlock.use` / `ButtonBlock.use`: a plugin keeping the old current stops the toggle.
        if let Some(&(at, new)) = changes.first()
            && let Some(old) = self.block_at(at)
            && (matches!(blocks::name(old), Some("minecraft:lever"))
                || redstone::button_release_delay(new).is_some())
            && let (true, true) = (
                blocks::properties(old).any(|p| p.0 == "powered"),
                blocks::properties(new).any(|p| p.0 == "powered"),
            )
        {
            let (was, will) = (
                blocks::properties(old).any(|p| p == ("powered", "true")),
                blocks::properties(new).any(|p| p == ("powered", "true")),
            );
            if was != will
                && (self.redstone_change(at, if was { 15 } else { 0 }, if will { 15 } else { 0 }) > 0)
                    != will
            {
                return;
            }
        }
        let applied = self.apply_block_changes_queued(changes, ContainerFate::Drop);
        let Some(first) = applied.first() else {
            return;
        };
        let button = redstone::button_release_delay(first.new);
        if let Some(delay) = button {
            self.schedule_circuit_tick(first.pos, delay);
        }
        self.settle_circuits();
        // `BLOCK_OPEN` / `BLOCK_CLOSE` (doors, trapdoors, gates) and `BLOCK_ACTIVATE` /
        // `BLOCK_DEACTIVATE` (levers, buttons) by the player.
        let flag = |s: BlockState, key: &str| blocks::properties(s).find(|p| p.0 == key).map(|p| p.1 == "true");
        let event = match (flag(first.old, "open"), flag(first.new, "open")) {
            (Some(false), Some(true)) => Some(super::sculk::GameEvent::BlockOpen),
            (Some(true), Some(false)) => Some(super::sculk::GameEvent::BlockClose),
            _ => match (flag(first.old, "powered"), flag(first.new, "powered")) {
                (Some(false), Some(true)) => Some(super::sculk::GameEvent::BlockActivate),
                (Some(true), Some(false)) => Some(super::sculk::GameEvent::BlockDeactivate),
                _ => None,
            },
        };
        if let Some(event) = event {
            self.game_event(
                event,
                super::sculk::sensors::block_centre(first.pos),
                match i {
                    Some(i) => super::sculk::Source::entity_state(self.players[i].profile.uuid, first.new),
                    None => super::sculk::Source::none(),
                },
            );
        }
        if blocks::name(first.new) == Some("minecraft:note_block") {
            self.play_tuned_note(first.pos, first.new);
        }
        if let Some(sound) = sound {
            let (volume, pitch) = if sound == "block.comparator.click" {
                // Cycling the mode refreshes the output immediately, unlike a neighbour update.
                self.refresh_circuit(first.pos);
                let subtract = blocks::properties(first.new).any(|p| p == ("mode", "subtract"));
                (0.3, if subtract { 0.55 } else { 0.5 })
            } else if sound.contains("lever") {
                let on = blocks::properties(first.new).any(|p| p == ("powered", "true"));
                (0.3, if on { 0.6 } else { 0.5 })
            } else if button.is_some() {
                (1.0, 1.0)
            } else {
                (1.0, self.rng.next_f32() * 0.1 + 0.9)
            };
            // Vanilla plays it for everybody but the clicking player, whose client plays it.
            self.block_sound(changes[0].0, sound, volume, pitch, i);
        }
    }

    pub(super) fn play_tuned_note(&mut self, pos: BlockPos, state: BlockState) {
        self.allay_hear_note(pos);
        let properties = || blocks::properties(state);
        let instrument = properties().find_map(|(key, val)| (key == "instrument").then_some(val));
        let Some(instrument) = instrument else {
            return;
        };
        if self.listening()
            && (matches!(instrument, "custom_head" | "dragon" | "zombie" | "skeleton" | "creeper" | "wither_skeleton" | "piglin")
                || self.block_at(Face::Up.offset(pos)).is_some_and(BlockState::is_air))
        {
            // NotePlayEvent: the block, the instrument and the note (0..=24).
            let note = properties()
                .find_map(|(key, val)| (key == "note").then(|| val.parse::<f64>().ok()).flatten())
                .unwrap_or(0.0);
            let mut nums = vec![f64::from(pos.x), f64::from(pos.y), f64::from(pos.z), note];
            if self.occur("note_play", vec![instrument.to_string()], &mut nums) {
                return;
            }
        }
        self.game_event(
            super::sculk::GameEvent::NoteBlockPlay,
            super::sculk::sensors::block_centre(pos),
            super::sculk::Source::none(),
        );
        if instrument == "custom_head" {
            // NoteBlock.getCustomSoundId looks up the skull *after* NotePlayEvent.
            if let Some(composter_world::BlockEntity::Decoration(head)) = self.chunks.entity(Face::Up.offset(pos))
                && head.id() == "minecraft:skull"
                && let Some(sound) = head.fields().get_str("note_block_sound")
            {
                self.block_sound(pos, sound, 3.0, 1.0, None);
            }
            return;
        }
        let head = match instrument {
            "dragon" => Some("ender_dragon"),
            "zombie" | "skeleton" | "creeper" | "wither_skeleton" | "piglin" => Some(instrument),
            _ => None,
        };
        if let Some(head) = head {
            self.block_sound(
                pos,
                &format!("block.note_block.imitate.{head}"),
                3.0,
                1.0,
                None,
            );
        } else if self
            .block_at(Face::Up.offset(pos))
            .is_some_and(BlockState::is_air)
        {
            let note = properties()
                .find_map(|(key, val)| (key == "note").then(|| val.parse::<f32>().ok()).flatten())
                .unwrap_or(0.0);
            self.block_sound(
                pos,
                &format!("block.note_block.{instrument}"),
                3.0,
                2.0_f32.powf((note - 12.0) / 12.0),
                None,
            );
        }
    }

    /// Places the block item in `hand` with the rules of `composter-blocks`. False: rejected.
    /// `MossyCarpetBlock.setPlacedBy`: a placed pale moss carpet may grow a topper above it,
    /// each side surviving a coin flip.
    pub(super) fn moss_carpet_placed(&mut self, pos: BlockPos) {
        if self.block_at(pos).and_then(blocks::name) != Some("minecraft:pale_moss_carpet") {
            return;
        }
        // The view borrows the game, so the generator works on a copy that is written back.
        let mut rng = self.rng.clone();
        let topper = composter_blocks::moss_carpet_topper(self, pos, &mut || rng.below(2) == 0);
        self.rng = rng;
        if !topper.is_air() {
            self.apply_block_changes(&[(Face::Up.offset(pos), topper)], ContainerFate::Drop);
        }
    }

    fn place_block(&mut self, i: usize, hand: Hand, ctx: &UseContext) -> bool {
        let p = &self.players[i];
        let mode = p.game_mode;
        if mode == GameMode::Spectator || p.closing {
            return false;
        }
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].clone() else {
            return false;
        };
        // ItemStack.useOn tests the clicked support, not the adjacent air.
        let permitted = |game: &Self| {
            let player = &game.players[i];
            player.dim == game.dim
                && game.hand_slot(i, hand) == slot
                && player.inventory[slot].as_ref() == Some(&stack)
                && game.may_use_block(i, ctx.clicked)
                && !game.protected_spawn(i, ctx.clicked)
                && game.block_at(ctx.clicked).is_some_and(|state| {
                    crate::adventure::permits(&stack, crate::adventure::CAN_PLACE, state)
                })
        };
        if mode == GameMode::Adventure && !permitted(self) {
            return false;
        }
        if super::shulker::has_unsupported_contents(&stack) {
            return false;
        }
        if matches!(
            items::name(stack.item),
            Some(
                "minecraft:command_block"
                    | "minecraft:chain_command_block"
                    | "minecraft:repeating_command_block"
                    | "minecraft:structure_block"
                    | "minecraft:jigsaw"
                    | "minecraft:test_block"
                    | "minecraft:test_instance_block"
            )
        ) && (mode != GameMode::Creative || !self.is_op_uuid(p.profile.uuid))
        {
            return false;
        }
        let Some(mut changes) = composter_blocks::placement(self, stack.item, ctx) else {
            return false;
        };
        let may_change = |game: &Self, at: BlockPos| {
            game.in_world_height(at)
                && !game.protected_spawn(i, at)
                && game.border_of(game.players[i].dim)
                    .contains(f64::from(at.x) + 0.5, f64::from(at.z) + 0.5)
        };
        if changes.is_empty()
            || (mode == GameMode::Adventure && changes.iter().any(|(at, _)| !may_change(self, *at)))
        {
            return false;
        }
        changes[0].1 = super::mobs::bee::placed_hive_state(&stack, changes[0].1);
        redstone::initialize_openable(self, &mut changes);
        let (first_pos, first_state) = changes[0];
        // `BlockCanBuildEvent`: the placement is valid unless an entity stands in the way; a plugin
        // may overrule that either way.
        let in_the_way = changes.iter().any(|(at, s)| self.blocks_a_player(*at, *s));
        let (_, nums, _) = self.block_occurrence(
            "block_can_build",
            vec![self.players[i].profile.uuid.to_string()],
            first_pos,
            &[f64::from(first_state.0), f64::from(u8::from(!in_the_way))],
            Vec::new(),
        );
        let overruled = in_the_way && nums[5] != 0.0;
        if nums[5] == 0.0 {
            return false;
        }
        let replaced: Vec<Option<BlockState>> =
            changes.iter().map(|(at, _)| self.block_at(*at)).collect();
        let Some(first_replaced) = replaced[0] else {
            return false;
        };
        let others = changes
            .iter()
            .zip(&replaced)
            .skip(1)
            .filter_map(|((at, new), was)| Some((*at, *new, (*was)?)))
            .collect();
        let mut event = Event::BlockPlace {
            player: self.players[i].profile.uuid,
            pos: first_pos,
            state: first_state,
            replaced: first_replaced,
            hand,
            others,
            cancelled: false,
        };
        self.fire(&mut event);
        let Event::BlockPlace {
            state: new_state,
            cancelled,
            ..
        } = event
        else {
            return false;
        };
        // The extension may have changed the world, the player or the held stack.
        let p = &self.players[i];
        if cancelled
            || p.closing
            || p.game_mode != mode
            || (mode == GameMode::Adventure
                && (!permitted(self) || changes.iter().any(|(at, _)| !may_change(self, *at))))
            || new_state.0 >= blocks::STATE_COUNT
            || p.inventory[slot].as_ref().map(|s| s.item) != Some(stack.item)
            || ((items::is_shulker_box(stack.item)
                || tags::block_has_tag(first_state, "beehives")
                || matches!(blocks::block_entity_type(first_state), Some("minecraft:skull" | "minecraft:banner")))
                && p.inventory[slot].as_ref() != Some(&stack))
            || changes
                .iter()
                .zip(&replaced)
                .any(|((at, _), was)| self.block_at(*at) != *was)
        {
            return false;
        }
        if new_state != first_state {
            // Another state of the same block keeps the other parts (the second half of a
            // door); another block replaces the whole placement.
            if blocks::block_id(new_state) != blocks::block_id(first_state) {
                changes.truncate(1);
            }
            changes[0].1 = new_state;
        }
        if !overruled && changes.iter().any(|(at, s)| self.blocks_a_player(*at, *s)) {
            return false;
        }
        let Ok(decoration) = super::decorations::from_item(new_state, &stack) else {
            return false;
        };
        let applied = self.apply_block_changes(&changes, ContainerFate::Drop);
        if applied.first().is_none_or(|a| a.pos != first_pos) {
            return false;
        }
        if let Some(data) = decoration {
            self.place_decoration(first_pos, new_state, data);
        }
        self.try_build_golem(first_pos);
        self.try_build_wither(first_pos);
        if let Some(block) = self.block_at(first_pos) {
            self.game_event(
                super::sculk::GameEvent::BlockPlace,
                super::sculk::sensors::block_centre(first_pos),
                super::sculk::Source::entity_state(self.players[i].profile.uuid, block),
            );
            self.fire_trigger(
                i,
                "placed_block",
                &super::triggers::Ctx {
                    block: Some(block),
                    origin: Some([
                        f64::from(first_pos.x) + 0.5,
                        f64::from(first_pos.y) + 0.5,
                        f64::from(first_pos.z) + 0.5,
                    ]),
                    tool: Some(stack.clone()),
                    item: Some(stack.clone()),
                    ..Default::default()
                },
            );
        }
        self.place_shulker_contents(first_pos, &stack);
        self.sign_placed(i, first_pos);
        self.pot_placed(first_pos, &stack);
        self.tripwire_hook_placed(first_pos);
        self.hive_placed(first_pos, &stack);
        self.moss_carpet_placed(first_pos);
        self.command_block_placed(first_pos);
        if self.block_at(first_pos).is_some_and(|s| blocks::name(s) == Some("minecraft:structure_block")) {
            self.structure_block_placed(i, first_pos);
        }
        if let Some(name) = stack.meta.as_ref().and_then(|m| m.custom_name.clone())
            && let Some((_, custom_name)) = self.chunks.container_mut(first_pos)
        {
            *custom_name = Some(name);
        }
        if matches!(mode, GameMode::Survival | GameMode::Adventure) {
            if items::name(stack.item) == Some("minecraft:powder_snow_bucket")
                && let Some(bucket) = items::id("minecraft:bucket")
            {
                self.players[i]
                    .put_slot(Slot::Inventory(slot as u8), Some(ItemStack::new(bucket, 1)));
            } else {
                self.consume_hand_item(i, hand);
            }
        }
        true
    }
}
