//! Redstone propagation on the game thread. A deduplicated queue carries unfinished work
//! into the next tick. The chunk cache orders delayed transitions by due tick, priority and insertion order.
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use composter_blocks::redstone::{self, SignalView};
use composter_data::{blocks, items};
use composter_world::{BlockEntity, BlockPos, BlockState, ChunkPos, Face};

use super::Game;
use super::blocks::ContainerFate;

mod pressure_plate;

/// Ticks between the power edge and the dispense of a dropper or dispenser.
const DISPENSE_DELAY: u64 = 4;
const WORK_PER_TICK: usize = 4096;
// Player actions may propagate immediately, leaving room for overdue transitions and chunk scans.
const IMMEDIATE_BUDGET: usize = WORK_PER_TICK * 3 / 4;

struct WakeCursor {
    loaded: ChunkPos,
    neighbor: usize,
    section: usize,
    palette: usize,
    border: usize,
    cell: Option<usize>,
}

impl WakeCursor {
    fn new(loaded: ChunkPos) -> Self {
        Self {
            loaded,
            neighbor: 0,
            section: 0,
            palette: 0,
            border: 0,
            cell: None,
        }
    }

    fn next_section(&mut self) {
        self.section += 1;
        self.palette = 0;
        self.border = 0;
        self.cell = None;
    }
}

#[derive(Default)]
pub(super) struct Circuits {
    dirty: VecDeque<BlockPos>,
    queued: HashSet<BlockPos>,
    /// For `BlockPhysicsEvent`: the changed block that first queued each position. Filled only
    /// while the extension listens ([`crate::extension::interest::PHYSICS`]).
    sources: HashMap<BlockPos, BlockPos>,
    scan: Option<WakeCursor>,
    work: usize,
    // At most one bucket per game tick in the vanilla 60-tick burnout window.
    torch_toggles: VecDeque<(u64, HashSet<BlockPos>)>,
    /// Queued piston block events: position and whether the event extends.
    pub(super) piston_events: VecDeque<(BlockPos, bool)>,
}

impl SignalView for Game {
    fn has_opaque_block_entity(&self, pos: BlockPos) -> bool {
        match self.chunks.entity(pos) {
            Some(BlockEntity::Opaque) => true,
            // Piston pops do not yet transfer these components to an item. Do
            // not lose a profile, a pattern stack or private plugin values.
            Some(BlockEntity::Decoration(data)) => !data.fields().is_empty(),
            _ => false,
        }
    }
    fn comparator_output(&self, pos: BlockPos) -> u8 {
        match self
            .chunks
            .get(pos.chunk())
            .and_then(|c| c.block_entity(pos))
        {
            Some(BlockEntity::Comparator { output }) => *output,
            _ => 0,
        }
    }

    fn item_frame_output(&self, pos: BlockPos, facing: Face) -> Option<u8> {
        self.frame_signal(pos, facing)
    }

    fn analog_output(&self, pos: BlockPos) -> Option<u8> {
        if let Some(signal) = self.detector_rail_signal(pos) {
            return Some(signal);
        }
        if let Some(signal) = self.sculk_analog_output(pos) {
            return Some(signal);
        }
        if let Some(signal) = self.block_at(pos).and_then(super::composter::state_signal) {
            return Some(signal);
        }
        match self.chunks.entity(pos) {
            Some(BlockEntity::Jukebox(jukebox)) => {
                return Some(super::jukebox::comparator_signal(jukebox));
            }
            Some(BlockEntity::ChiseledBookshelf(shelf)) => {
                return Some(super::bookshelf::comparator_signal(shelf));
            }
            Some(BlockEntity::Lectern(lectern)) => {
                return Some(super::lectern::comparator_signal(lectern));
            }
            Some(BlockEntity::CreakingHeart(_)) => return Some(self.heart_analog_output(pos)),
            Some(BlockEntity::Crafter(crafter)) => {
                return Some(super::crafter::comparator_signal(crafter));
            }
            // `CommandBlock.getAnalogOutputSignal`: the success count, as is.
            Some(BlockEntity::CommandBlock(block)) => {
                return Some(block.success_count.clamp(0, 255) as u8);
            }
            _ => {}
        }
        let (slots, _) = self.chunks.container(pos)?;
        if slots.is_empty() {
            return Some(0);
        }
        let mut fullness = 0.0_f32;
        for stack in slots.iter().flatten() {
            let max = items::max_stack_size(stack.item).max(1);
            fullness += f32::from(stack.count.min(max)) / f32::from(max);
        }
        Some(if fullness > 0.0 {
            1 + (14.0 * fullness / slots.len() as f32).floor() as u8
        } else {
            0
        })
    }
}

fn face_name(face: Face) -> &'static str {
    match face {
        Face::Down => "down",
        Face::Up => "up",
        Face::North => "north",
        Face::South => "south",
        Face::West => "west",
        Face::East => "east",
    }
}

/// Blocks whose placement, removal or state change updates more than their six neighbours.
fn updates_far(state: BlockState) -> bool {
    let Some(name) = blocks::name(state) else {
        return true;
    };
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    name == "redstone_wire"
        || name == "redstone_torch"
        || name == "redstone_wall_torch"
        || name == "lever"
        || name.ends_with("_button")
        || name == "repeater"
        || name == "comparator"
        || name == "observer"
        || name.ends_with("pressure_plate")
        || name == "detector_rail"
        || name == "target"
        || name == "daylight_detector"
        || name == "tripwire_hook"
        || name.ends_with("lightning_rod")
        || name == "trapped_chest"
        || name.ends_with("sculk_sensor")
        || name == "lectern"
        || name.contains("piston")
}

fn power_of(state: BlockState) -> i32 {
    blocks::properties(state)
        .find(|p| p.0 == "power")
        .and_then(|p| p.1.parse().ok())
        .unwrap_or(0)
}

fn with_power(state: BlockState, power: i32) -> Option<BlockState> {
    const NUMBERS: [&str; 16] = [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15",
    ];
    let name = blocks::name(state)?;
    let props: Vec<(&str, &str)> = blocks::properties(state)
        .map(|(k, v)| if k == "power" { (k, NUMBERS[power.clamp(0, 15) as usize]) } else { (k, v) })
        .collect();
    blocks::state_from_properties(name, &props)
}

fn is_powered(state: BlockState) -> bool {
    blocks::properties(state).any(|p| p == ("powered", "true"))
}

impl Game {
    /// `BlockPhysicsEvent` for the update of the block `state` at `pos` caused by `source`.
    fn physics_cancelled(&mut self, pos: BlockPos, state: BlockState, source: Option<BlockPos>) -> bool {
        let source = source.unwrap_or(pos);
        let mut nums = vec![
            self.dim.index() as f64,
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
            f64::from(state.0),
            f64::from(source.x),
            f64::from(source.y),
            f64::from(source.z),
        ];
        self.occur("block_physics", Vec::new(), &mut nums)
    }

    /// `CraftEventFactory.callRedstoneChange`: a `BlockRedstoneEvent` for the block at `pos` going from
    /// current `old` to `new`; returns the current the plugin left in it (`new` when nothing listens).
    pub(super) fn redstone_change(&mut self, pos: BlockPos, old: i32, new: i32) -> i32 {
        if !self.wants(crate::extension::interest::REDSTONE) {
            return new;
        }
        let mut nums = vec![
            self.dim.index() as f64,
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
            f64::from(old),
            f64::from(new),
        ];
        self.occur("block_redstone", Vec::new(), &mut nums);
        nums[5] as i32
    }

    /// `DiodeBlock.shouldPrioritize`: the block in front of the diode's output is a diode that
    /// does not point back at it.
    fn diode_feeds_diode(&self, pos: BlockPos, s: BlockState) -> bool {
        let facing = |s: BlockState| {
            blocks::properties(s).find_map(|(k, v)| (k == "facing").then_some(v))
        };
        let Some(input) = facing(s) else {
            return false;
        };
        let output = match input {
            "north" => Face::South,
            "south" => Face::North,
            "west" => Face::East,
            "east" => Face::West,
            _ => return false,
        };
        let target = output.offset(pos);
        self.block_at(target).is_some_and(|t| {
            matches!(
                blocks::name(t),
                Some("minecraft:repeater" | "minecraft:comparator")
            ) && facing(t) != Some(face_name(output))
        })
    }

    /// A real block state write wakes only observers facing the changed position.
    /// Inventory updates and load scans can recompute power without creating edges.
    pub(super) fn notify_observers(&mut self, changed: BlockPos) {
        for face in [
            Face::Down,
            Face::Up,
            Face::North,
            Face::South,
            Face::West,
            Face::East,
        ] {
            let observer = face.offset(changed);
            // `ObserverBlock.updateShape`: only an unpowered observer starts a pulse.
            if self.block_at(observer).is_some_and(|s| {
                redstone::observer_watches(s, observer, changed) && redstone::powered(s, false) == s
            }) {
                self.schedule_circuit_tick(observer, 2);
            }
        }
    }

    pub(super) fn pulse_moved_observer(&mut self, pos: BlockPos) {
        if let Some(s) = self.block_at(pos)
            && blocks::name(s) == Some("minecraft:observer")
        {
            // Adjacent observers can exchange cells in a stroke. The destination may
            // still carry the previous observer's tick even if its block kind never changed.
            self.cancel_circuit_tick(pos);
            let off = redstone::powered(s, false);
            if off != s {
                self.put_block(pos, off);
                self.notify_circuits(pos);
            }
            self.schedule_circuit_tick(pos, 2);
        }
    }

    pub(super) fn cancel_circuit_tick(&mut self, pos: BlockPos) {
        self.chunks.cancel_tick(pos);
    }

    pub(super) fn notify_circuits(&mut self, pos: BlockPos) {
        self.notify_circuits_reaching(pos, true);
    }

    /// A block change from `old` to `new`. Vanilla's `updateNeighborsAt` reaches only the six
    /// neighbours; components (wire, torches, levers, diodes ...) also update their neighbours'
    /// neighbours. A piston two blocks from a plain block change is therefore not re-checked,
    /// which keeps quasi-connectivity (BUD) states pending as in vanilla.
    pub(super) fn notify_block_change(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        self.notify_circuits_reaching(pos, updates_far(old) || updates_far(new));
    }

    fn notify_circuits_reaching(&mut self, pos: BlockPos, far: bool) {
        self.queue_rail_update(pos);
        let physics = self.wants(crate::extension::interest::PHYSICS);
        // Direct neighbours, stair-step wires, targets behind a conducting block, and the
        // changed block itself. Never loads or generates a neighbouring chunk.
        for dx in -2i32..=2 {
            for dy in -(2 - dx.abs())..=(2 - dx.abs()) {
                let r = 2 - dx.abs() - dy.abs();
                for dz in -r..=r {
                    let at = BlockPos::new(
                        pos.x.saturating_add(dx),
                        pos.y.saturating_add(dy),
                        pos.z.saturating_add(dz),
                    );
                    let distant = dx.abs() + dy.abs() + dz.abs() == 2;
                    if self.block_at(at).is_some_and(|s| {
                        redstone::listens(s)
                            // `FallingBlock.updateShape`: only a direct neighbour wakes it.
                            && !(distant && super::falling::kind_of(s).is_some())
                            && (far
                                || !distant
                                || !matches!(
                                    blocks::name(s),
                                    Some("minecraft:piston" | "minecraft:sticky_piston")
                                ))
                    }) && self.redstone.queued.insert(at)
                    {
                        self.redstone.dirty.push_back(at);
                        if physics {
                            self.redstone.sources.insert(at, pos);
                        }
                    }
                }
            }
        }
    }

    pub(super) fn schedule_circuit_tick(&mut self, pos: BlockPos, delay: u64) {
        if let Some(block) = self.block_at(pos).and_then(blocks::name) {
            self.chunks.schedule_tick(pos, block, delay);
        }
    }

    pub(super) fn settle_circuits(&mut self) {
        // `CollectingNeighborUpdater`: with `max-chained-neighbor-updates` set, a cascade that
        // goes past it skips the rest ("Too many chained neighbor updates").
        let limit = usize::try_from(self.config.max_chained_neighbor_updates).unwrap_or(usize::MAX);
        let mut chained = 0usize;
        while self.redstone.work < IMMEDIATE_BUDGET && chained < limit && self.advance_dirty() {
            chained += 1;
        }
        if chained >= limit && !self.redstone.dirty.is_empty() {
            tracing::warn!(limit, "Too many chained neighbor updates. Skipping the rest");
            self.redstone.dirty.clear();
            self.redstone.queued.clear();
            self.redstone.sources.clear();
        }
    }

    /// Queues a position as if a neighbour changed (tests of the chain limit).
    #[cfg(test)]
    pub(super) fn queue_circuit_for_test(&mut self, pos: BlockPos) {
        if self.redstone.queued.insert(pos) {
            self.redstone.dirty.push_back(pos);
        }
    }

    #[cfg(test)]
    pub(super) fn queued_circuits_for_test(&self) -> usize {
        self.redstone.dirty.len()
    }

    fn advance_dirty(&mut self) -> bool {
        let Some(pos) = self.redstone.dirty.pop_front() else {
            return false;
        };
        self.redstone.queued.remove(&pos);
        self.redstone.work += 1;
        let source = self.redstone.sources.remove(&pos);
        if let Some(s) = self.block_at(pos) {
            // `NeighborUpdater.executeUpdate`: a plugin cancelling `BlockPhysicsEvent` stops the update.
            if self.wants(crate::extension::interest::PHYSICS) && self.physics_cancelled(pos, s, source) {
                return true;
            }
            match blocks::name(s) {
                Some("minecraft:piston" | "minecraft:sticky_piston") => self.update_piston(pos, s),
                Some("minecraft:redstone_wire") => {
                    let mut updated = redstone::updated_wire(self, pos, s);
                    // `RedStoneWireBlock.updatePowerStrength`: the plugin may change the new power.
                    if updated != s && power_of(updated) != power_of(s) {
                        let new = power_of(updated);
                        let current = self.redstone_change(pos, power_of(s), new).clamp(0, 15);
                        if current != new {
                            updated = with_power(updated, current).unwrap_or(updated);
                        }
                    }
                    if updated != s && self.put_block(pos, updated).is_some() {
                        self.notify_circuits(pos);
                    }
                }
                Some("minecraft:redstone_lamp") => {
                    let new = redstone::lamp_state(self, pos, s);
                    if new != s {
                        if blocks::light_emission(new) > 0 {
                            // `RedstoneLampBlock.neighborChanged`: lighting needs the plugin's consent.
                            if self.redstone_change(pos, 0, 15) == 15 {
                                self.put_block(pos, new);
                            }
                        } else {
                            self.schedule_circuit_tick(pos, 4);
                        }
                    }
                }
                Some("minecraft:redstone_torch" | "minecraft:redstone_wall_torch") => {
                    if redstone::torch_state(self, pos, s) != s
                        && !self.chunks.will_tick_this_tick(pos)
                    {
                        self.schedule_circuit_tick(pos, 2);
                    }
                }
                Some("minecraft:structure_block") => self.structure_block_neighbor_changed(pos),
                Some("minecraft:tnt") => self.tnt_neighbor_changed(pos),
                Some("minecraft:note_block") => self.note_block_neighbor_changed(pos, s),
                Some("minecraft:bell") => self.bell_neighbor_changed(pos, s),
                Some(
                    "minecraft:command_block"
                    | "minecraft:repeating_command_block"
                    | "minecraft:chain_command_block",
                ) => self.command_block_neighbor_changed(pos, s),
                _ if super::falling::kind_of(s).is_some() => self.schedule_circuit_tick(pos, 2),
                Some("minecraft:hopper") => {
                    let enabled = redstone::hopper_state(self, pos, s);
                    if enabled != s {
                        self.put_block(pos, enabled);
                    }
                }
                Some("minecraft:crafter") => self.crafter_neighbor_changed(pos, s),
                Some("minecraft:dropper" | "minecraft:dispenser") => {
                    let (next, schedule) = redstone::dispenser_update(self, pos, s);
                    if schedule {
                        self.schedule_circuit_tick(pos, DISPENSE_DELAY);
                    }
                    if next != s {
                        self.put_block(pos, next);
                    }
                }
                Some("minecraft:observer")
                    if redstone::powered(s, false) != s
                        && !self.chunks.will_tick_this_tick(pos) =>
                {
                    // Recover a powered observer from a chunk that had no saved falling edge.
                    self.schedule_circuit_tick(pos, 2);
                }
                Some("minecraft:comparator" | "minecraft:repeater") => {
                    let update = redstone::diode_update(self, pos, s);
                    if update.state != s {
                        self.put_block(pos, update.state);
                    }
                    let powered = blocks::properties(s).any(|p| p == ("powered", "true"));
                    let output_changed = blocks::name(s) == Some("minecraft:comparator")
                        && self.comparator_output(pos) != update.output;
                    // `DiodeBlock.checkTickOnNeighbor`: not while this tick's batch still holds
                    // the diode's own tick, and with the vanilla tick priority.
                    if !update.locked
                        && (powered != (update.output > 0) || output_changed)
                        && !self.chunks.will_tick_this_tick(pos)
                    {
                        let comparator = blocks::name(s) == Some("minecraft:comparator");
                        let prioritize = self.diode_feeds_diode(pos, s);
                        let priority = match (comparator, prioritize, powered) {
                            (true, true, _) => -1,
                            (true, false, _) => 0,
                            (false, true, _) => -3,
                            (false, false, true) => -2,
                            (false, false, false) => -1,
                        };
                        if let Some(block) = blocks::name(s) {
                            self.chunks
                                .schedule_tick_with_priority(pos, block, update.delay, priority);
                        }
                    }
                }
                _ => {
                    if let Some(delay) = redstone::button_release_delay(s) {
                        // Keep a saved release pending, or recover a pressed button without one.
                        self.schedule_circuit_tick(pos, delay);
                    } else if let Some(plate) = redstone::pressure_plate(s) {
                        // As with buttons, preserve a saved deadline and recover a powered
                        // palette state if the chunk had no scheduled recheck.
                        if plate.signal(s) > 0 {
                            self.schedule_circuit_tick(pos, plate.delay());
                        }
                    } else if let Some((new, sound)) = redstone::update_openable(self, pos, s)
                        // Doors, trap doors and fence gates: `BlockRedstoneEvent` when the powered state flips.
                        && (is_powered(new) == is_powered(s)
                            || (self.redstone_change(
                                pos,
                                if is_powered(s) { 15 } else { 0 },
                                if is_powered(new) { 15 } else { 0 },
                            ) > 0)
                                == is_powered(new))
                    {
                        let applied =
                            self.apply_block_changes_queued(&[(pos, new)], ContainerFate::Drop);
                        if !applied.is_empty()
                            && let Some(sound) = sound
                        {
                            let pitch = self.rng.next_f32() * 0.1 + 0.9;
                            self.block_sound(pos, sound, 1.0, pitch, None);
                        }
                    }
                }
            }
        }
        true
    }

    /// Inspect one palette entry or one block, retaining the cursor when the tick runs
    /// out of time. Most circuits need two blocks across each border; pistons can
    /// depend on a newly loaded destination farther away.
    fn advance_scan(&mut self) -> bool {
        if self.redstone.scan.is_none() {
            let Some(pos) = self.chunks.circuit_loads.pop_front() else {
                return false;
            };
            self.redstone.scan = Some(WakeCursor::new(pos));
        }
        self.redstone.work += 1;
        let scan = self.redstone.scan.as_mut().unwrap();
        let dx = (scan.neighbor % 3) as i32 - 1;
        let dz = (scan.neighbor / 3) as i32 - 1;
        let column = ChunkPos {
            x: scan.loaded.x + dx,
            z: scan.loaded.z + dz,
        };
        let Some((chunk, section)) = self
            .chunks
            .get(column)
            .and_then(|c| c.sections.get(scan.section).map(|s| (c, s)))
        else {
            scan.neighbor += 1;
            scan.section = 0;
            scan.palette = 0;
            scan.border = 0;
            scan.cell = None;
            if scan.neighbor == 9 {
                self.redstone.scan = None;
            }
            return true;
        };
        let Some(cell) = scan.cell else {
            let palette = section.blocks.palette();
            // An evicted/reloaded section may have a shorter palette than before.
            if let Some(&state) = palette.get(scan.palette) {
                if matches!(
                    blocks::name(state),
                    Some("minecraft:piston" | "minecraft:sticky_piston")
                ) {
                    // A loaded column can complete a stroke across up to twelve moved
                    // blocks plus its head, or provide the far face of a sticky branch.
                    scan.border = 14;
                } else if redstone::listens(state) {
                    scan.border = scan.border.max(2);
                }
            }
            scan.palette += 1;
            if scan.border == 14
                || scan.palette >= palette.len()
                || (dx == 0 && dz == 0 && scan.border > 0)
            {
                if scan.border > 0 {
                    scan.cell = Some(0);
                } else {
                    scan.next_section();
                }
            }
            return true;
        };
        let range = |d| match d {
            -1 => (16 - scan.border, scan.border),
            1 => (0, scan.border),
            _ => (0, 16),
        };
        let (x0, width) = range(dx);
        let (z0, depth) = range(dz);
        let x = x0 + cell % width;
        let z = z0 + (cell / width) % depth;
        let y = cell / (width * depth);
        if redstone::listens(section.get_block(x, y, z)) {
            let pos = BlockPos::new(
                column.x * 16 + x as i32,
                chunk.min_y() + (scan.section * 16 + y) as i32,
                column.z * 16 + z as i32,
            );
            if self.redstone.queued.insert(pos) {
                self.redstone.dirty.push_back(pos);
            }
        }
        if cell + 1 == width * depth * 16 {
            scan.next_section();
        } else {
            scan.cell = Some(cell + 1);
        }
        true
    }

    fn advance_due(&mut self, contacts: &mut Option<BTreeMap<BlockPos, usize>>) -> bool {
        let Some((pos, block)) = self.chunks.pop_due_tick() else {
            return false;
        };
        self.redstone.work += 1;
        if super::fluids::is_fluid_tick(block) {
            self.run_fluid_tick(pos, block);
            return true;
        }
        if let Some(state) = self.block_at(pos)
            && blocks::name(state) == Some(block)
        {
            if block == "minecraft:fire" {
                self.tick_fire_block(pos, state);
            } else if block == "minecraft:frosted_ice" {
                self.tick_frosted_ice(pos, state);
            } else if block == super::mobs::sniffer::EGG {
                self.tick_sniffer_egg(pos, state);
            } else if block == super::mobs::happy_ghast::DRIED {
                self.tick_dried_ghast(pos, state);
            } else if block == super::mobs::frog::FROGSPAWN {
                self.tick_frogspawn(pos);
            } else if self.growth_scheduled_tick(pos, state) {
            } else if super::dripleaf::is_dripleaf(state) {
                self.dripleaf_tick(pos);
            } else if super::eyeblossom::is_eyeblossom(state) {
                self.eyeblossom_tick(pos, state);
            } else if super::lightning_rod::is_rod(state) {
                self.lightning_rod_tick(pos);
            } else if block == super::tripwire::WIRE {
                self.tripwire_tick(pos);
            } else if block == super::tripwire::HOOK {
                self.tripwire_hook_tick(pos);
            } else if let Some(plate) = redstone::pressure_plate(state) {
                let counts = contacts.get_or_insert_with(|| self.pressure_plate_contacts());
                self.update_pressure_plate(
                    pos,
                    state,
                    plate,
                    counts.get(&pos).copied().unwrap_or(0),
                );
            } else {
                self.run_circuit_tick(pos);
            }
        }
        true
    }

    pub(super) fn tick_circuits(&mut self) {
        self.settle_circuits();
        let mut contacts = None;
        // Each backlog gets a turn before the next round. Under light load a transition
        // still propagates its output immediately, before the next transition runs.
        while self.redstone.work < WORK_PER_TICK {
            let mut progressed = self.advance_scan();
            if self.redstone.work < WORK_PER_TICK {
                progressed |= self.advance_due(&mut contacts);
            }
            if self.redstone.work < WORK_PER_TICK {
                progressed |= self.advance_dirty();
            }
            if !progressed {
                break;
            }
        }
        self.redstone.work = 0;
    }

    pub(super) fn refresh_circuit(&mut self, pos: BlockPos) {
        if self.redstone.work < IMMEDIATE_BUDGET {
            self.redstone.work += 1;
            self.run_circuit_tick(pos);
        } else {
            self.schedule_circuit_tick(pos, 0);
        }
    }
    fn run_circuit_tick(&mut self, pos: BlockPos) {
        let Some(s) = self.block_at(pos) else {
            return;
        };
        if let Some((new, sound)) = redstone::release_button(s) {
            // `ButtonBlock.tick`: a plugin leaving a current above 0 keeps the button pressed.
            if self.redstone_change(pos, 15, 0) > 0 {
                return;
            }
            self.apply_block_changes(&[(pos, new)], ContainerFate::Drop);
            self.block_sound(pos, sound, 1.0, 1.0, None);
            return;
        }
        match blocks::name(s) {
            Some("minecraft:redstone_torch" | "minecraft:redstone_wall_torch") => {
                self.tick_torch(pos, s);
                return;
            }
            Some("minecraft:dropper" | "minecraft:dispenser") => {
                self.dispense_from(pos, s);
                return;
            }
            Some("minecraft:crafter") => {
                self.crafter_craft(pos, s);
                return;
            }
            Some("minecraft:pointed_dripstone") => {
                self.tick_dripstone(pos, s);
                return;
            }
            _ if super::falling::kind_of(s).is_some() => {
                self.brushable_check_reset(pos);
                let s = self.block_at(pos).unwrap_or(s);
                self.tick_falling_block(pos, s);
                return;
            }
            Some("minecraft:composter") => {
                self.tick_composter(pos, s);
                return;
            }
            Some(
                "minecraft:cauldron"
                | "minecraft:water_cauldron"
                | "minecraft:lava_cauldron"
                | "minecraft:powder_snow_cauldron",
            ) => {
                self.cauldron_tick(pos, s);
                return;
            }
            Some("minecraft:lectern") => {
                self.lectern_tick(pos, s);
                return;
            }
            Some(
                "minecraft:command_block"
                | "minecraft:repeating_command_block"
                | "minecraft:chain_command_block",
            ) => {
                self.command_block_tick(pos, s);
                return;
            }
            Some("minecraft:target") => {
                self.target_tick(pos);
                return;
            }
            Some(
                "minecraft:sculk_sensor"
                | "minecraft:calibrated_sculk_sensor"
                | "minecraft:sculk_shrieker"
                | "minecraft:sculk_catalyst",
            ) => {
                self.sculk_block_tick(pos, s);
                return;
            }
            Some("minecraft:observer") => {
                let on = redstone::powered(s, false) == s;
                self.put_block(pos, redstone::powered(s, on));
                if on {
                    self.schedule_circuit_tick(pos, 2);
                }
                self.notify_circuits(pos);
                self.settle_circuits();
                return;
            }
            _ => {}
        }
        if blocks::name(s) == Some("minecraft:redstone_lamp") {
            let new = redstone::lamp_state(self, pos, s);
            if new != s {
                // `RedstoneLampBlock.tick`: the lamp goes dark only if the plugin leaves 0.
                let lit = blocks::light_emission(new) > 0;
                let (old_current, wanted) = if lit { (0, 15) } else { (15, 0) };
                if self.redstone_change(pos, old_current, wanted) == wanted {
                    self.put_block(pos, new);
                }
            }
            return;
        }
        let comparator = blocks::name(s) == Some("minecraft:comparator");
        if !comparator && blocks::name(s) != Some("minecraft:repeater") {
            return;
        }
        let update = redstone::diode_update(self, pos, s);
        if update.locked {
            return;
        }
        let on = if comparator {
            if self.comparator_output(pos) != update.output
                && let Some(chunk) = self.chunks.edit(pos.chunk())
            {
                chunk.set_block_entity(
                    pos,
                    Some(BlockEntity::Comparator {
                        output: update.output,
                    }),
                );
            }
            update.output > 0
        } else {
            // Even a pulse shorter than the setting produces one delay-length pulse.
            !blocks::properties(s).any(|p| p == ("powered", "true")) || update.output > 0
        };
        let new = redstone::powered(update.state, on);
        if new != s {
            self.put_block(pos, new);
        }
        self.notify_circuits(pos);
        self.settle_circuits();
    }

    fn tick_torch(&mut self, pos: BlockPos, state: BlockState) {
        let updated = redstone::torch_state(self, pos, state);
        if updated == state {
            return;
        }
        let turning_off = blocks::light_emission(updated) == 0;
        // `RedstoneTorchBlock.tick`: a plugin keeping the current ends the transition before any burnout bookkeeping.
        if turning_off && self.redstone_change(pos, 15, 0) != 0 {
            return;
        }
        let now = self.chunks.tick;
        let toggles = &mut self.redstone.torch_toggles;
        while toggles.front().is_some_and(|(tick, _)| now - tick > 60) {
            toggles.pop_front();
        }
        if turning_off {
            if toggles.back().is_none_or(|(tick, _)| *tick != now) {
                toggles.push_back((now, HashSet::new()));
            }
            toggles.back_mut().unwrap().1.insert(pos);
        }
        let burnt_out = toggles
            .iter()
            .filter(|(_, positions)| positions.contains(&pos))
            .count()
            >= 8;
        if burnt_out && !turning_off {
            return;
        }
        if !turning_off && self.redstone_change(pos, 0, 15) != 15 {
            return;
        }
        self.put_block(pos, updated);
        if burnt_out {
            for player in &mut self.players {
                if player.sent_chunks.contains(&pos.chunk()) {
                    player.send(crate::session::ViewUpdate::RedstoneTorchBurnout(pos));
                }
            }
            self.schedule_circuit_tick(pos, 160);
        }
        self.notify_circuits(pos);
        self.settle_circuits();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::tests::game;

    #[test]
    fn redstone_saturated_dirty_due_and_chunk_backlogs_share_the_tick_and_drain_in_order() {
        let mut g = game(1, 2);
        let count = WORK_PER_TICK * 2;
        assert!(g.chunks.ensure(ChunkPos { x: 0, z: 0 }));
        g.chunks.circuit_loads.clear();
        let at = |n: usize| BlockPos::new((n % 16) as i32, (n / 256) as i32, (n / 16 % 16) as i32);
        // Each missing column scan consumes exactly nine steps (the 3x3 neighbourhood).
        let column = ChunkPos { x: 71, z: 74 };
        for n in 0..count {
            let pos = at(n);
            g.schedule_circuit_tick(pos, 0);
            g.redstone.dirty.push_back(pos);
            g.redstone.queued.insert(pos);
        }
        let columns = 700;
        g.chunks
            .circuit_loads
            .extend(std::iter::repeat_n(column, columns));
        g.settle_circuits(); // Simulate player actions consuming their immediate allowance.
        assert_eq!(g.redstone.work, IMMEDIATE_BUDGET);
        g.tick_circuits();
        let due_done = count - g.chunks.queued_ticks().len();
        let dirty_done = count - g.redstone.dirty.len();
        let mut scan_done = (columns - g.chunks.circuit_loads.len()) * 9;
        if let Some(scan) = &g.redstone.scan {
            scan_done -= 9 - scan.neighbor;
        }
        assert!(due_done > 0 && dirty_done > IMMEDIATE_BUDGET && scan_done > 0);
        assert_eq!(due_done + dirty_done + scan_done, WORK_PER_TICK);
        assert_eq!(g.chunks.queued_ticks().next(), Some(at(due_done)));
        // Overdue work keeps its original timestamp and FIFO position after the tick advances.
        for _ in 0..12 {
            g.ticks += 1;
            g.chunks.tick = g.ticks;
            g.tick_circuits();
        }
        assert_eq!(g.chunks.queued_ticks().len(), 0);
        assert!(g.redstone.dirty.is_empty() && g.redstone.queued.is_empty());
        assert!(g.chunks.circuit_loads.is_empty() && g.redstone.scan.is_none());
    }
}
