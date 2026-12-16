//! Tripwire and tripwire hooks (`TripWireBlock`, `TripWireHookBlock`).
//!
//! A body inside the string's box presses it (`entityInside`); it releases one tick after the
//! last body has left, re-checking every 10 ticks while pressed. The hook at either end of a
//! string line (up to 41 blocks) turns that into attached / powered states with the vanilla
//! sounds and game events.

use std::collections::BTreeSet;

use composter_data::blocks;
use composter_world::{BlockPos, BlockState, Face};

use crate::session::GameMode;

use super::Game;
use super::items::player_box;
use super::phys::Bx;
use super::sculk::{GameEvent, Source, sensors::block_centre};

pub(super) const WIRE: &str = "minecraft:tripwire";
pub(super) const HOOK: &str = "minecraft:tripwire_hook";

/// `TripWireBlock.RECHECK_PERIOD` / the delay of the hook's own recheck.
const RECHECK: u64 = 10;

fn prop(state: BlockState, key: &str) -> Option<&'static str> {
    blocks::properties(state).find(|p| p.0 == key).map(|p| p.1)
}

fn flag(state: BlockState, key: &str) -> bool {
    prop(state, key) == Some("true")
}

fn with(state: BlockState, changes: &[(&str, bool)]) -> BlockState {
    let Some(name) = blocks::name(state) else {
        return state;
    };
    let props: Vec<(&str, &str)> = blocks::properties(state)
        .map(|(k, v)| match changes.iter().find(|c| c.0 == k) {
            Some(c) => (k, if c.1 { "true" } else { "false" }),
            None => (k, v),
        })
        .collect();
    blocks::state_from_properties(name, &props).unwrap_or(state)
}

fn facing_of(state: BlockState) -> Option<Face> {
    Some(match prop(state, "facing")? {
        "north" => Face::North,
        "south" => Face::South,
        "west" => Face::West,
        "east" => Face::East,
        _ => return None,
    })
}

fn with_facing(state: BlockState, facing: Face) -> BlockState {
    let Some(name) = blocks::name(state) else {
        return state;
    };
    let value = match facing {
        Face::North => "north",
        Face::South => "south",
        Face::West => "west",
        Face::East => "east",
        Face::Up => "up",
        Face::Down => "down",
    };
    let props: Vec<(&str, &str)> = blocks::properties(state)
        .map(|(k, v)| if k == "facing" { (k, value) } else { (k, v) })
        .collect();
    blocks::state_from_properties(name, &props).unwrap_or(state)
}

fn opposite(face: Face) -> Face {
    match face {
        Face::Down => Face::Up,
        Face::Up => Face::Down,
        Face::North => Face::South,
        Face::South => Face::North,
        Face::West => Face::East,
        Face::East => Face::West,
    }
}

fn is_wire(state: BlockState) -> bool {
    blocks::name(state) == Some(WIRE)
}

fn is_hook(state: BlockState) -> bool {
    blocks::name(state) == Some(HOOK)
}

fn relative(pos: BlockPos, face: Face, steps: i32) -> BlockPos {
    let mut at = pos;
    for _ in 0..steps {
        at = face.offset(at);
    }
    at
}

/// `TripWireBlock.SHAPE_ATTACHED` / `SHAPE_NOT_ATTACHED` as a box inside the block.
pub(super) fn shape(state: BlockState) -> Bx {
    let (lo, hi) = if flag(state, "attached") {
        (1.0 / 16.0, 2.5 / 16.0)
    } else {
        (0.0, 8.0 / 16.0)
    };
    Bx {
        min: [0.0, lo, 0.0],
        max: [1.0, hi, 1.0],
    }
}

/// What a tripwire reads from a hook while recalculating a line.
struct Line {
    wires: [Option<BlockState>; 42],
}

impl Game {
    /// `TripWireBlock.updateSource`: every hook reachable along the string to the south and west
    /// of `pos` recomputes its line with `state` standing in for the string at `pos`.
    pub(super) fn tripwire_update_source(&mut self, pos: BlockPos, state: BlockState) {
        for direction in [Face::South, Face::West] {
            for i in 1..42 {
                let test = relative(pos, direction, i);
                let block = self.block_at(test).unwrap_or(BlockState::AIR);
                if is_hook(block) {
                    if facing_of(block) == Some(opposite(direction)) {
                        self.tripwire_hook_calculate(test, block, false, true, i, Some(state));
                    }
                    break;
                }
                if !is_wire(block) {
                    break;
                }
            }
        }
    }

    /// `TripWireHookBlock.calculateState`.
    pub(super) fn tripwire_hook_calculate(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        destroyed: bool,
        can_update: bool,
        wire_source: i32,
        wire_source_state: Option<BlockState>,
    ) {
        let Some(direction) = facing_of(state) else {
            return;
        };
        let was_attached = flag(state, "attached");
        let was_powered = flag(state, "powered");
        let mut attached = !destroyed;
        let mut powered = false;
        let mut receiver = 0;
        let mut line = Line { wires: [None; 42] };
        for i in 1..42 {
            let test = relative(pos, direction, i);
            let mut wire = self.block_at(test).unwrap_or(BlockState::AIR);
            if is_hook(wire) {
                if facing_of(wire) == Some(opposite(direction)) {
                    receiver = i;
                }
                break;
            }
            if !is_wire(wire) && i != wire_source {
                line.wires[i as usize] = None;
                attached = false;
            } else {
                if i == wire_source {
                    wire = wire_source_state.unwrap_or(wire);
                }
                let armed = !flag(wire, "disarmed");
                let wire_powered = flag(wire, "powered");
                powered |= armed && wire_powered;
                line.wires[i as usize] = Some(wire);
                if i == wire_source {
                    self.chunks.schedule_tick(pos, HOOK, RECHECK);
                    attached &= armed;
                }
            }
        }
        attached &= receiver > 1;
        powered &= attached;
        let new_state = with(state, &[("attached", attached), ("powered", powered)]);
        if receiver > 0 {
            let test = relative(pos, direction, receiver);
            let opposite_dir = opposite(direction);
            self.put_block(test, with_facing(new_state, opposite_dir));
            self.tripwire_notify(test, opposite_dir);
            if !self.block_at(pos).is_some_and(is_hook) {
                self.tripwire_hook_removed(new_state, pos);
                return;
            }
            self.tripwire_emit(test, attached, powered, was_attached, was_powered);
        }
        self.tripwire_emit(pos, attached, powered, was_attached, was_powered);
        if !destroyed {
            self.put_block(pos, with_facing(new_state, direction));
            if can_update {
                self.tripwire_notify(pos, direction);
            }
        }
        if was_attached != attached {
            for i in 1..receiver {
                let test = relative(pos, direction, i);
                if let Some(data) = line.wires[i as usize]
                    && self
                        .block_at(test)
                        .is_some_and(|s| is_wire(s) || is_hook(s))
                {
                    self.put_block(test, with(data, &[("attached", attached)]));
                }
            }
        }
    }

    /// `TripWireHookBlock.notifyNeighbors`: the hook and the block it hangs on.
    fn tripwire_notify(&mut self, pos: BlockPos, direction: Face) {
        self.notify_circuits(pos);
        self.notify_circuits(opposite(direction).offset(pos));
        self.settle_circuits();
    }

    /// `TripWireHookBlock.emitState`.
    fn tripwire_emit(
        &mut self,
        pos: BlockPos,
        attached: bool,
        powered: bool,
        was_attached: bool,
        was_powered: bool,
    ) {
        let (sound, pitch, event) = if powered && !was_powered {
            ("block.tripwire.click_on", 0.6, GameEvent::BlockActivate)
        } else if !powered && was_powered {
            ("block.tripwire.click_off", 0.5, GameEvent::BlockDeactivate)
        } else if attached && !was_attached {
            ("block.tripwire.attach", 0.7, GameEvent::BlockAttach)
        } else if !attached && was_attached {
            let pitch = 1.2 / (self.rng.next_f32() * 0.2 + 0.9);
            ("block.tripwire.detach", pitch, GameEvent::BlockDetach)
        } else {
            return;
        };
        self.block_sound(pos, sound, 0.4, pitch, None);
        self.game_event(event, block_centre(pos), Source::none());
    }

    /// `TripWireHookBlock.onRemoved`.
    fn tripwire_hook_removed(&mut self, state: BlockState, pos: BlockPos) {
        let attached = flag(state, "attached");
        let powered = flag(state, "powered");
        if attached || powered {
            self.tripwire_hook_calculate(pos, state, true, false, -1, None);
        }
        if powered && let Some(facing) = facing_of(state) {
            self.tripwire_notify(pos, facing);
        }
    }

    /// `TripWireHookBlock.setPlacedBy`.
    pub(super) fn tripwire_hook_placed(&mut self, pos: BlockPos) {
        if let Some(state) = self.block_at(pos).filter(|s| is_hook(*s)) {
            self.tripwire_hook_calculate(pos, state, false, false, -1, None);
        }
    }

    /// The `onPlace` / `affectNeighborsAfterRemoval` hooks of both blocks for one applied change.
    pub(super) fn tripwire_changed(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        let (was_wire, is_wire_now) = (is_wire(old), is_wire(new));
        if is_wire_now && !was_wire {
            self.tripwire_update_source(pos, new);
        } else if was_wire && !is_wire_now {
            // Not for a piston: `movedByPiston` never reaches this path.
            self.tripwire_update_source(pos, with(old, &[("powered", true)]));
        }
        if is_hook(old) && !is_hook(new) {
            self.tripwire_hook_removed(old, pos);
        }
    }

    /// `TripWireBlock.playerWillDestroy`: shears disarm the string before it breaks.
    pub(super) fn tripwire_will_destroy(&mut self, pos: BlockPos, state: BlockState, shears: bool) -> BlockState {
        if shears && is_wire(state) {
            let disarmed = with(state, &[("disarmed", true)]);
            // Flag 260: no neighbour update and no client update.
            self.write_block(pos, disarmed, false);
            self.game_event(GameEvent::Shear, block_centre(pos), Source::none());
            return disarmed;
        }
        state
    }

    /// `TripWireBlock.checkPressed`.
    fn tripwire_check_pressed(&mut self, pos: BlockPos, pressed: bool) {
        let Some(state) = self.block_at(pos).filter(|s| is_wire(*s)) else {
            return;
        };
        let was = flag(state, "powered");
        if pressed != was {
            let next = with(state, &[("powered", pressed)]);
            self.put_block(pos, next);
            self.notify_circuits(pos);
            self.tripwire_update_source(pos, next);
        }
        if pressed {
            self.chunks.schedule_tick(pos, WIRE, RECHECK);
        } else if was {
            self.chunks.schedule_tick(pos, WIRE, 1);
        }
    }

    /// Boxes of everything that can trip a wire (`!isIgnoringBlockTriggers`, not a spectator).
    fn tripwire_bodies(&self) -> Vec<(Bx, Option<i32>)> {
        let mut bodies: Vec<(Bx, Option<i32>)> = self
            .players
            .iter()
            .filter(|p| !p.closing && !p.dead && p.game_mode != GameMode::Spectator)
            .map(|p| (player_box(p), None))
            .collect();
        bodies.extend(
            self.mobs
                .iter()
                .filter(|(_, m)| m.alive() && m.name != "minecraft:bat")
                .map(|(&id, m)| (m.bbox(), Some(id))),
        );
        bodies.extend(self.items.values().map(|item| (item.bbox(), Some(item.id))));
        bodies.extend(self.orbs.values().map(|orb| (orb.bbox(), None)));
        bodies.extend(self.projectiles.values().map(|p| {
            let size = if p.shot.is_some() { 0.5 } else { 0.25 };
            (Bx::around(p.position, size, size), None)
        }));
        bodies.extend(self.tnts.values().map(|t| (t.bbox(), None)));
        bodies.extend(self.falling.values().map(|f| (f.bbox(), None)));
        bodies
    }

    /// `TripWireBlock.entityInside` for every body this tick: an unpowered string with no tick
    /// pending is pressed at once.
    pub(in crate::game) fn tick_tripwires(&mut self) {
        let mut pressed: BTreeSet<BlockPos> = BTreeSet::new();
        for (body, entity) in self.tripwire_bodies() {
            let lo = body.min.map(|n| n.floor() as i32);
            let hi = body.max.map(|n| n.floor() as i32);
            for x in lo[0]..=hi[0] {
                for y in lo[1]..=hi[1] {
                    for z in lo[2]..=hi[2] {
                        let pos = BlockPos::new(x, y, z);
                        let Some(state) = self.block_at(pos).filter(|s| is_wire(*s)) else {
                            continue;
                        };
                        if flag(state, "powered")
                            || pressed.contains(&pos)
                            || !body.intersects(&shape(state).translate([
                                f64::from(x),
                                f64::from(y),
                                f64::from(z),
                            ]))
                        {
                            continue;
                        }
                        if let Some(id) = entity
                            && !self.entity_interact_allowed(id, pos)
                        {
                            continue;
                        }
                        pressed.insert(pos);
                    }
                }
            }
        }
        for pos in pressed {
            if self.block_at(pos).is_some_and(|s| is_wire(s) && !flag(s, "powered"))
                && self.chunks.pending_tick(pos) != Some(WIRE)
            {
                self.tripwire_check_pressed(pos, true);
            }
        }
    }

    /// `TripWireBlock.tick`: a powered string looks again for bodies in its box.
    pub(super) fn tripwire_tick(&mut self, pos: BlockPos) {
        let Some(state) = self.block_at(pos).filter(|s| is_wire(*s)) else {
            return;
        };
        if !flag(state, "powered") {
            return;
        }
        let area = shape(state).translate([f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)]);
        let pressed = self.tripwire_bodies().iter().any(|(b, _)| b.intersects(&area));
        self.tripwire_check_pressed(pos, pressed);
    }

    /// `TripWireHookBlock.tick`.
    pub(super) fn tripwire_hook_tick(&mut self, pos: BlockPos) {
        if let Some(state) = self.block_at(pos).filter(|s| is_hook(*s)) {
            self.tripwire_hook_calculate(pos, state, false, true, -1, None);
        }
    }
}
