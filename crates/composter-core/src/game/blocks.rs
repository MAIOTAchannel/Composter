//! Block changes with vanilla behaviour, through `composter-blocks`: the [`composter_blocks::BlockWorld`]
//! over the chunk cache, neighbour cascades, what popped blocks drop, and keeping containers
//! consistent with the blocks whatever changed them.
//!
//! Every block change goes through [`Game::put_block`] (one block, through the light engine,
//! fanned out as `BlockChange` to the chunk's viewers). [`Game::apply_block_changes`] runs a list
//! of changes plus the neighbour cascade ([`composter_blocks::apply_changes`] with
//! [`composter_blocks::CASCADE_LIMIT`]) and then, at a safe point, deals with the consequences:
//! blocks popped by the cascade drop their loot (bare-hand context), and every container whose
//! block is gone (or became another kind of container) is removed: its windows close, and its
//! items drop or are lost depending on who removed it ([`ContainerFate`]).

use composter_blocks::{Applied, BlockView, BlockWorld};
use composter_data::loot::{self, LootContext};
use composter_data::{blocks, items};
use composter_world::{BlockEntity, BlockPos, BlockState};

use super::Game;
use super::mobs::bee::copy_hive_contents;
use crate::session::{ItemStack, Position, ViewUpdate};

/// What happens to the items of a container removed by the changes a caller asked for.
/// Containers removed by the cascade (popped) always drop their items.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ContainerFate {
    /// A player broke it: the items drop.
    Drop,
    /// The extension replaced it: the items are lost.
    Discard,
}

impl BlockView for Game {
    fn block(&self, pos: BlockPos) -> Option<BlockState> {
        self.block_at(pos)
    }

    fn raw_brightness(&self, pos: BlockPos) -> u8 {
        self.chunks.get(pos.chunk()).map_or(0, |chunk| {
            let x = (pos.x & 15) as usize;
            let z = (pos.z & 15) as usize;
            chunk
                .sky_light(x, pos.y, z)
                .max(chunk.block_light(x, pos.y, z))
        })
    }
}

/// The game as `composter-blocks` changes it. Containers removed on the way are collected and
/// handled after the cascade, when no borrow into the game is held.
struct World<'a> {
    game: &'a mut Game,
    removed: Vec<(BlockPos, Vec<ItemStack>)>,
    /// Owned only by this cascade: a later break at this position cannot pick up stale data.
    decorations: std::collections::HashMap<BlockPos, composter_world::Decoration>,
    /// Smelts a removed furnace had not paid out yet.
    smelted: Vec<(BlockPos, std::collections::BTreeMap<String, u32>)>,
    /// Jukeboxes that went away with their block: their song stops.
    stopped: Vec<(BlockPos, composter_world::Jukebox)>,
}

impl BlockView for World<'_> {
    fn block(&self, pos: BlockPos) -> Option<BlockState> {
        self.game.block_at(pos)
    }

    fn raw_brightness(&self, pos: BlockPos) -> u8 {
        self.game.raw_brightness(pos)
    }
}

impl BlockWorld for World<'_> {
    fn set_block(&mut self, pos: BlockPos, state: BlockState) {
        let shulker = self.game.block_at(pos).and_then(blocks::block_entity_type)
            == Some(super::shulker::BLOCK_ENTITY);
        let items = match self.game.put_block(pos, state) {
            Some(Some(BlockEntity::Decoration(data))) => {
                self.decorations.insert(pos, data);
                None
            }
            Some(Some(BlockEntity::Container { .. })) if shulker => Some(Vec::new()),
            Some(Some(BlockEntity::Container {
                items,
                loot_table: Some((table, seed)),
                ..
            })) => {
                // Breaking a loot container rolls its table first (`getItem` unpacks it).
                let size = items.len();
                let rolled = self.game.roll_container_loot(pos, &table, seed, size, None);
                Some(rolled)
            }
            Some(Some(BlockEntity::Container { items, .. })) => Some(items),
            Some(Some(BlockEntity::Furnace(furnace))) => {
                if !furnace.recipes_used.is_empty() {
                    self.smelted.push((pos, furnace.recipes_used));
                }
                Some(furnace.items)
            }
            Some(Some(BlockEntity::Hopper { items, .. })) => Some(items),
            Some(Some(BlockEntity::Crafter(crafter))) => Some(crafter.items),
            Some(Some(BlockEntity::DecoratedPot(mut pot))) if pot.loot_table.is_some() => {
                // `BlockEntity.preRemoveSideEffects` drops the container's contents through
                // `getItem`, which unpacks the pending loot table first; the sherds go to the loot table.
                if let Some((table, seed)) = pot.loot_table.take() {
                    pot.item = self.game.roll_container_loot(pos, &table, seed, 1, None).into_iter().next().flatten();
                }
                if let Some(sherds) = &pot.sherds {
                    self.game.chunks.pot_sherds.insert(pos, sherds.clone());
                }
                BlockEntity::DecoratedPot(pot)
                    .removal_drops()
                    .map(|drops| drops.into_iter().map(Some).collect())
            }
            Some(Some(other)) => {
                if let BlockEntity::Jukebox(jukebox) = &other {
                    self.stopped.push((pos, jukebox.clone()));
                }
                if let BlockEntity::DecoratedPot(pot) = &other
                    && let Some(sherds) = &pot.sherds
                {
                    self.game.chunks.pot_sherds.insert(pos, sherds.clone());
                }
                if let BlockEntity::CreakingHeart(heart) = &other {
                    self.game.heart_removed(heart.creaking);
                }
                if let BlockEntity::Beehive(hive) = &other {
                    if hive.bees.is_empty() {
                        self.game.chunks.hive_bees.remove(&pos);
                    } else {
                        self.game.chunks.hive_bees.insert(pos, hive.bees.clone());
                    }
                }
                other
                    .removal_drops()
                    .map(|drops| drops.into_iter().map(Some).collect())
            }
            _ => None,
        };
        if let Some(items) = items {
            self.removed
                .push((pos, items.into_iter().flatten().collect()));
        }
    }
}

/// A Java sound event name with its namespace (`composter-blocks` names them without one).
pub(super) fn sound_name(sound: &str) -> String {
    if sound.contains(':') {
        sound.to_string()
    } else {
        format!("minecraft:{sound}")
    }
}

pub(super) fn block_centre(pos: BlockPos) -> Position {
    Position {
        x: f64::from(pos.x) + 0.5,
        y: f64::from(pos.y) + 0.5,
        z: f64::from(pos.z) + 0.5,
    }
}

impl Game {
    /// Fires [`Event::BlockChange`] (`BlockFormEvent`, `BlockSpreadEvent`, `BlockFadeEvent`);
    /// false when a plugin vetoed the change.
    pub(super) fn block_change_allowed(
        &mut self,
        kind: crate::extension::BlockChangeKind,
        pos: BlockPos,
        state: BlockState,
        source: Option<BlockPos>,
    ) -> bool {
        let mut event = crate::extension::Event::BlockChange {
            kind,
            pos,
            state,
            source,
            cancelled: false,
        };
        self.fire(&mut event);
        !matches!(
            event,
            crate::extension::Event::BlockChange {
                cancelled: true,
                ..
            }
        )
    }

    /// Fires [`Event::EntityChangeBlock`] (`EntityChangeBlockEvent`); false when a plugin vetoed it.
    pub(super) fn entity_change_block_allowed(
        &mut self,
        entity_id: i32,
        pos: BlockPos,
        state: BlockState,
    ) -> bool {
        let mut event = crate::extension::Event::EntityChangeBlock {
            entity_id,
            pos,
            state,
            cancelled: false,
        };
        self.fire(&mut event);
        !matches!(
            event,
            crate::extension::Event::EntityChangeBlock {
                cancelled: true,
                ..
            }
        )
    }

    /// Sets one block (through the light engine, keeping the chunk's containers consistent)
    /// and shows the change to every player viewing the chunk. `None` when nothing changed
    /// (chunk not cached, outside the height, or already that state); otherwise the container
    /// the change removed, if any. Chunks whose light changed are queued; their viewers get one
    /// new light snapshot at the end of the tick ([`Game::flush_light_updates`]).
    ///
    /// Low level: records the actual state change for observers. The caller handles the
    /// neighbour cascade and any removed container (see [`Game::container_block_removed`]).
    pub(super) fn put_block(
        &mut self,
        pos: BlockPos,
        state: BlockState,
    ) -> Option<Option<BlockEntity>> {
        self.write_block(pos, state, true)
    }

    pub(super) fn write_block(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        notify: bool,
    ) -> Option<Option<BlockEntity>> {
        let old = self.block_at(pos)?;
        if old == state {
            return None;
        }
        // A command may replace a moving placeholder with its eventual payload. Its backing
        // palette already holds that state, but the visible mutation still ends the stroke.
        let removed = if self.chunks.block_at(pos) == Some(state) {
            self.chunks.cancel_piston(pos);
            None
        } else {
            self.chunks.set_block(pos, state)?
        };
        if blocks::block_id(old) != blocks::block_id(state)
            || (composter_blocks::redstone::button_release_delay(old).is_some()
                && composter_blocks::redstone::button_release_delay(state).is_none())
        {
            self.cancel_circuit_tick(pos);
        }
        if notify {
            self.notify_observers(pos);
        }
        self.fire_block_changed(pos, old, state);
        self.portal_block_changed(pos, old, state);
        let chunk_pos = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk_pos) {
                p.send(ViewUpdate::BlockChange { pos, state });
            }
        }
        self.fluid_block_changed(pos, old, state);
        self.falling_block_changed(pos);
        self.leaves_next_to_changed(pos, old, state);
        // FrostedIceBlock.onPlace schedules melting regardless of how the block was placed.
        if blocks::name(state) == Some("minecraft:frosted_ice")
            && blocks::name(old) != Some("minecraft:frosted_ice")
        {
            let delay = 60 + u64::from(self.rng.below(61));
            self.chunks
                .schedule_tick(pos, "minecraft:frosted_ice", delay);
        }
        if blocks::name(state) == Some(super::mobs::sniffer::EGG) {
            self.schedule_sniffer_egg(pos);
        }
        if blocks::name(state) == Some(super::mobs::frog::FROGSPAWN)
            && blocks::name(old) != Some(super::mobs::frog::FROGSPAWN)
        {
            self.schedule_frogspawn(pos);
        }
        Some(removed)
    }

    /// Sets one block without neighbour updates. A container at `pos` that does not survive
    /// the change is removed and its items are lost (its windows close). False when nothing
    /// changed. (Used by tests to build worlds; the game itself uses the cascade.)
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn set_block(&mut self, pos: BlockPos, state: BlockState) -> bool {
        match self.put_block(pos, state) {
            None => false,
            Some(removed) => {
                if removed.is_some() {
                    self.container_block_removed(pos, Vec::new());
                }
                true
            }
        }
    }

    /// Applies `changes` and the neighbour cascade they cause, then handles the consequences:
    /// popped blocks drop their loot, removed containers close their windows and drop their
    /// items (or lose them, for a container at one of the positions of `changes` when `fate`
    /// is [`ContainerFate::Discard`]). Returns every change made, in order.
    pub(super) fn apply_block_changes(
        &mut self,
        changes: &[(BlockPos, BlockState)],
        fate: ContainerFate,
    ) -> Vec<Applied> {
        let applied = self.apply_block_changes_queued(changes, fate);
        self.settle_circuits();
        applied
    }

    /// Circuit devices already run inside the budgeted queue. Their writes enqueue
    /// neighbours for that loop instead of recursively entering it.
    pub(super) fn apply_block_changes_queued(
        &mut self,
        changes: &[(BlockPos, BlockState)],
        fate: ContainerFate,
    ) -> Vec<Applied> {
        let mut applied = self.apply_block_changes_once(changes, fate);
        let mut index = 0;
        while index < applied.len() {
            let change = &applied[index];
            let removed_ice = blocks::name(change.old) == Some("minecraft:frosted_ice")
                && blocks::name(change.new) != Some("minecraft:frosted_ice");
            let pos = change.pos;
            index += 1;
            if !removed_ice {
                continue;
            }
            for offset in [
                [0, -1, 0],
                [0, 1, 0],
                [0, 0, -1],
                [0, 0, 1],
                [-1, 0, 0],
                [1, 0, 0],
            ] {
                let neighbour =
                    BlockPos::new(pos.x + offset[0], pos.y + offset[1], pos.z + offset[2]);
                if self.block_at(neighbour).and_then(blocks::name) == Some("minecraft:frosted_ice")
                    && self.frosted_neighbours(neighbour) < 2
                    && let Some(melted) = self.frosted_melt_state()
                {
                    applied.extend(self.apply_block_changes_once(
                        &[(neighbour, melted)],
                        ContainerFate::Discard,
                    ));
                }
            }
        }
        applied
    }

    fn apply_block_changes_once(
        &mut self,
        changes: &[(BlockPos, BlockState)],
        fate: ContainerFate,
    ) -> Vec<Applied> {
        let mut world = World {
            game: self,
            removed: Vec::new(),
            decorations: Default::default(),
            smelted: Vec::new(),
            stopped: Vec::new(),
        };
        let applied = composter_blocks::apply_changes(&mut world, changes, composter_blocks::CASCADE_LIMIT);
        let mut decorations = world.decorations;
        let (removed, smelted, stopped) = (world.removed, world.smelted, world.stopped);
        for (pos, jukebox) in stopped {
            self.jukebox_removed(pos, &jukebox);
        }
        for (pos, items) in removed {
            let direct = changes.iter().any(|(p, _)| *p == pos);
            let popped = applied.iter().any(|a| a.pos == pos && a.popped);
            let drop = fate == ContainerFate::Drop || popped || !direct;
            self.container_block_removed(pos, if drop { items } else { Vec::new() });
        }
        for (pos, used) in smelted {
            self.award_smelting_experience(block_centre(pos), &used);
        }
        for (index, a) in applied.iter().enumerate().filter(|(_, a)| a.popped) {
            let chunk = a.pos.chunk();
            for p in &mut self.players {
                if p.sent_chunks.contains(&chunk) {
                    p.send(ViewUpdate::BlockBreakEffect {
                        pos: a.pos,
                        state: a.old,
                    });
                }
            }
            self.drop_loot_with_decoration(
                a.pos,
                a.old,
                &LootContext::player(None, false, 0),
                &applied[index + 1..],
                decorations.remove(&a.pos).as_ref(),
            );
            let remains = self.after_removal(a.old);
            if !remains.is_air() && self.block_at(a.pos).is_some_and(|s| s.is_air()) {
                self.put_block(a.pos, remains);
            }
        }
        for change in &applied {
            self.notify_block_change(change.pos, change.old, change.new);
        }
        for change in &applied {
            self.tripwire_changed(change.pos, change.old, change.new);
            self.lightning_rod_changed(change.pos, change.old, change.new);
            self.dripleaf_neighbour_changed(change.pos);
        }
        applied
    }

    /// Spawns loot with the neighbouring states at the time the block broke.
    /// `later` contains changes applied after that point in the break sequence.
    pub(super) fn drop_loot(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        ctx: &LootContext,
        later: &[Applied],
    ) {
        self.drop_loot_with_decoration(pos, state, ctx, later, None);
    }

    pub(super) fn drop_loot_with_decoration(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        ctx: &LootContext,
        later: &[Applied],
        decoration: Option<&composter_world::Decoration>,
    ) {
        if let Some(stacks) = self.pot_loot(pos, state) {
            self.chunks.pot_sherds.remove(&pos);
            for stack in stacks {
                self.spawn_block_drop(pos, stack);
            }
            return;
        }
        self.chunks.pot_sherds.remove(&pos);
        let hive_bees = self.chunks.hive_bees.remove(&pos);
        let block_at = |pos| {
            later
                .iter()
                .find(|change| change.pos == pos)
                .map_or_else(|| self.chunks.block_at(pos), |change| Some(change.old))
        };
        let drops = loot::block_drops_at(state, ctx, pos, &block_at, &mut self.rng);
        for (item, mut count) in drops {
            let max = u32::from(items::max_stack_size(item));
            while count > 0 {
                let n = count.min(max);
                count -= n;
                let mut stack = ItemStack::new(item, n as u8);
                if let Some(data) = decoration {
                    super::decorations::copy_to_drop(state, data, &mut stack);
                }
                // `BeehiveBlock` loot with Silk Touch: `copy_components` of `bees`.
                if ctx.silk_touch && composter_data::tags::block_has_tag(state, "beehives") {
                    copy_hive_contents(&mut stack, state, hive_bees.as_deref().unwrap_or_default());
                }
                self.spawn_block_drop(pos, stack);
            }
        }
    }

    /// Breaks the block at `pos` the way a player does: the block, the other half of a door,
    /// bed or tall plant and the cascade. A container's items drop. The broken block's own loot
    /// is the caller's business; so is the other half's (`partners`, as returned here: vanilla
    /// removes it with `destroyBlock`, so its own loot table decides, which yields the single
    /// item of a door or bed whichever half was broken). Returns the changes made (empty if the
    /// block could not be changed) and the other half's position and state, if it was removed.
    pub(super) fn break_with_cascade(
        &mut self,
        pos: BlockPos,
        old: BlockState,
    ) -> (Vec<Applied>, Vec<(BlockPos, BlockState)>) {
        let mut changes = vec![(pos, self.after_removal(old))];
        changes.extend(self.removal_partners(pos, old));
        let applied = self.apply_block_changes(&changes, ContainerFate::Drop);
        let partners = applied
            .iter()
            .filter(|a| !a.popped && a.pos != pos && changes[1..].iter().any(|c| c.0 == a.pos))
            .map(|a| (a.pos, a.old))
            .collect();
        (applied, partners)
    }

    /// `CoreApi::set_block` after its checks: the change, the other half of a door or bed
    /// that is replaced by another block, and the cascade. A container at `pos` is lost unless
    /// the new block is the same kind of container; containers popped by the cascade drop.
    pub(super) fn api_set_block(&mut self, pos: BlockPos, state: BlockState) {
        let Some(old) = self.block_at(pos) else {
            return;
        };
        if old == state {
            return;
        }
        let mut changes = vec![(pos, state)];
        if blocks::block_id(old) != blocks::block_id(state) {
            changes.extend(self.removal_partners(pos, old));
        }
        self.apply_block_changes(&changes, ContainerFate::Discard);
    }

    /// Sends a sound to every player viewing the chunk of `pos`, except `except`.
    pub(super) fn block_sound(
        &mut self,
        pos: BlockPos,
        sound: &str,
        volume: f32,
        pitch: f32,
        except: Option<usize>,
    ) {
        let chunk = pos.chunk();
        let sound = sound_name(sound);
        let position = block_centre(pos);
        for (n, p) in self.players.iter_mut().enumerate() {
            if Some(n) != except && p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::Sound {
                    source: 4,
                    seed: 0,
                    sound: sound.clone(),
                    position,
                    volume,
                    pitch,
                });
            }
        }
    }
}
