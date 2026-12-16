//! A chunk's pending transitions stop counting down when eviction begins, even
//! when its asynchronous save is retried. Reacquiring the chunk resumes them.
use std::collections::hash_map::Entry;
use std::sync::Arc;

use composter_world::{BlockPos, BlockTick, ChunkPos};

use super::ChunkCache;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ActiveTick {
    when: i64,
    priority: i32,
    order: u64,
    pos: BlockPos,
    block: &'static str,
}

impl ChunkCache {
    pub(super) fn resume_ticks(&mut self, pos: ChunkPos) {
        let now = self.tick as i64;
        let Some(l) = self.loaded_mut(pos) else {
            return;
        };
        if !l.ticks_paused {
            return;
        }
        l.ticks_paused = false;
        let saved = Arc::clone(&l.chunk);
        for tick in &saved.block_ticks {
            let active = ActiveTick {
                when: now.saturating_add(i64::from(tick.delay)),
                priority: tick.priority,
                order: tick.order,
                pos: tick.pos,
                block: tick.block,
            };
            if tick.pos.chunk() == pos
                && self.tick_target_matches(tick.pos, tick.block)
            {
                self.insert_active(active);
                self.next_tick_order = self.next_tick_order.max(tick.order.saturating_add(1));
            }
        }
    }

    /// A scheduled tick names a block, or a fluid type for fluid ticks (`minecraft:water`,
    /// `minecraft:flowing_lava`, ...); it is stale once the position holds something else.
    fn tick_target_matches(&self, pos: BlockPos, name: &str) -> bool {
        let state = self.block_at(pos);
        if crate::game::fluids::is_fluid_tick(name) {
            state.and_then(composter_data::blocks::fluid_type_name) == Some(name)
        } else {
            state.and_then(composter_data::blocks::name) == Some(name)
        }
    }

    /// The block or fluid name of the tick pending at `pos`, if any.
    pub(in crate::game) fn pending_tick(&self, pos: BlockPos) -> Option<&'static str> {
        let l = match &self.entries.get(&pos.chunk())?.state {
            super::State::Loaded(l) => l,
            super::State::Pending { .. } => return None,
        };
        if l.ticks_paused {
            l.chunk
                .block_ticks
                .iter()
                .find(|tick| tick.pos == pos)
                .map(|tick| tick.block)
        } else {
            l.active_ticks.get(&pos).map(|tick| tick.block)
        }
    }

    fn insert_active(&mut self, tick: ActiveTick) -> bool {
        let Some(l) = self.loaded_mut(tick.pos.chunk()) else {
            return false;
        };
        if let Entry::Vacant(slot) = l.active_ticks.entry(tick.pos) {
            slot.insert(tick);
            self.circuit_due.insert(tick);
            return true;
        }
        false
    }

    pub(in crate::game) fn schedule_tick(
        &mut self,
        pos: BlockPos,
        block: &'static str,
        delay: u64,
    ) {
        self.schedule_tick_with_priority(pos, block, delay, 0);
    }

    /// `LevelTicks.willTickThisTick`: the tick at `pos` was collected for this tick's run and
    /// has not run yet.
    pub(in crate::game) fn will_tick_this_tick(&self, pos: BlockPos) -> bool {
        self.running.iter().any(|t| t.pos == pos)
    }

    /// `TickPriority`: lower runs first among ticks due at the same game tick
    /// (EXTREMELY_HIGH = -3 ... NORMAL = 0).
    pub(in crate::game) fn schedule_tick_with_priority(
        &mut self,
        pos: BlockPos,
        block: &'static str,
        delay: u64,
        priority: i32,
    ) {
        let order = self.next_tick_order;
        let Some(l) = self.loaded_mut(pos.chunk()) else {
            return;
        };
        if l.ticks_paused {
            if !l.chunk.block_ticks.iter().any(|tick| tick.pos == pos) {
                Arc::make_mut(&mut l.chunk).block_ticks.push(BlockTick {
                    pos,
                    block,
                    delay: i32::try_from(delay).unwrap_or(i32::MAX),
                    priority,
                    order,
                });
                self.next_tick_order = order.saturating_add(1);
                self.mark_ticks_dirty(pos);
            }
            return;
        }
        let tick = ActiveTick {
            when: (self.tick as i64).saturating_add(delay as i64),
            priority,
            order: self.next_tick_order,
            pos,
            block,
        };
        if self.insert_active(tick) {
            self.next_tick_order = self.next_tick_order.saturating_add(1);
            self.mark_ticks_dirty(pos);
        }
    }

    pub(in crate::game) fn cancel_tick(&mut self, pos: BlockPos) {
        let Some(l) = self.loaded_mut(pos.chunk()) else {
            return;
        };
        if l.ticks_paused {
            if let Some(index) = l.chunk.block_ticks.iter().position(|tick| tick.pos == pos) {
                Arc::make_mut(&mut l.chunk).block_ticks.remove(index);
                self.mark_ticks_dirty(pos);
            }
        } else if let Some(tick) = l.active_ticks.remove(&pos) {
            self.circuit_due.remove(&tick);
            self.mark_ticks_dirty(pos);
        }
    }

    fn mark_ticks_dirty(&mut self, pos: BlockPos) {
        let l = self
            .loaded_mut(pos.chunk())
            .expect("active tick in loaded chunk");
        l.dirty = true;
        l.version += 1;
    }

    /// `LevelTicks.tick`: on the first call of a tick every due tick is taken out of the schedule
    /// at once (block ticks before fluid ticks, as `ServerLevel.tick` runs `blockTicks` before
    /// `fluidTicks`); later calls hand them out in order. A block whose tick was collected can
    /// schedule a new one while the batch runs, as `hasScheduledTick` no longer sees it.
    pub(in crate::game) fn pop_due_tick(&mut self) -> Option<(BlockPos, &'static str)> {
        if self.running.is_empty() && self.collected_at != Some(self.tick) {
            self.collected_at = Some(self.tick);
            let now = self.tick as i64;
            let mut due = Vec::new();
            while let Some(tick) = self.circuit_due.first().copied() {
                if tick.when > now {
                    break;
                }
                self.cancel_tick(tick.pos);
                due.push(tick);
            }
            let (fluid, block): (Vec<_>, Vec<_>) = due
                .into_iter()
                .partition(|t| crate::game::fluids::is_fluid_tick(t.block));
            self.running.extend(block);
            self.running.extend(fluid);
        }
        let tick = self.running.pop_front()?;
        Some((tick.pos, tick.block))
    }

    #[cfg(test)]
    pub(in crate::game) fn queued_ticks(&self) -> impl ExactSizeIterator<Item = BlockPos> + '_ {
        self.running
            .iter()
            .chain(self.circuit_due.iter())
            .map(|tick| tick.pos)
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// Store remaining time and order in the chunk snapshot before handing it to I/O.
    /// A viewed chunk keeps running. An unviewed chunk freezes at this save boundary.
    pub(super) fn snapshot_ticks(&mut self, pos: ChunkPos, pause: bool) {
        let now = self.tick as i64;
        let owed: Vec<ActiveTick> = self
            .running
            .iter()
            .filter(|t| t.pos.chunk() == pos)
            .copied()
            .collect();
        let Some(l) = self.loaded_mut(pos) else {
            return;
        };
        if l.ticks_paused {
            return;
        }
        let mut active: Vec<_> = l.active_ticks.values().copied().collect();
        // Collected ticks a saturated tick did not reach yet are still owed to the chunk.
        active.extend(owed.iter().copied());
        active.sort_unstable();
        let saved: Vec<_> = active
            .iter()
            .map(|t| BlockTick {
                pos: t.pos,
                block: t.block,
                priority: t.priority,
                order: t.order,
                delay: t
                    .when
                    .saturating_sub(now)
                    .clamp(i32::MIN.into(), i32::MAX.into()) as i32,
            })
            .collect();
        if l.chunk.block_ticks != saved {
            Arc::make_mut(&mut l.chunk).block_ticks = saved;
            l.version += 1;
            l.dirty = true;
        }
        if pause {
            l.ticks_paused = true;
            l.active_ticks.clear();
            for tick in active {
                self.circuit_due.remove(&tick);
            }
            if !owed.is_empty() {
                self.running.retain(|t| t.pos.chunk() != pos);
            }
        }
    }
}
