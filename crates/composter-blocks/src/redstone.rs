//! Local redstone rules. Directions in this module point from the source toward the receiver.
use composter_data::blocks;
use composter_world::{BlockPos, BlockState, Face};

use crate::BlockView;
use crate::interact::{button_sound, openable_sound, stone_button};
use crate::support::{Support, attached_direction, sturdy};
use crate::util::*;

const WIRE: &str = "minecraft:redstone_wire";
const LEVER: &str = "minecraft:lever";
const BLOCK: &str = "minecraft:redstone_block";
const REPEATER: &str = "minecraft:repeater";
const COMPARATOR: &str = "minecraft:comparator";
const TORCH: &str = "minecraft:redstone_torch";
const WALL_TORCH: &str = "minecraft:redstone_wall_torch";
const OBSERVER: &str = "minecraft:observer";

pub trait SignalView: BlockView {
    fn has_opaque_block_entity(&self, _pos: BlockPos) -> bool {
        false
    }
    fn comparator_output(&self, pos: BlockPos) -> u8;
    fn analog_output(&self, pos: BlockPos) -> Option<u8>;
    /// The comparator signal of the only item frame in the cell `pos` that faces `facing`
    /// (`ComparatorBlock.getItemFrame`).
    fn item_frame_output(&self, _pos: BlockPos, _facing: Face) -> Option<u8> {
        None
    }
}

/// Blocks that fall when nothing carries them (`FallingBlock`): they need a check whenever a
/// neighbour changes.
fn falling(state: BlockState) -> bool {
    let n = name(state);
    matches!(
        n,
        "minecraft:sand"
            | "minecraft:red_sand"
            | "minecraft:suspicious_sand"
            | "minecraft:gravel"
            | "minecraft:suspicious_gravel"
            | "minecraft:anvil"
            | "minecraft:chipped_anvil"
            | "minecraft:damaged_anvil"
            | "minecraft:dragon_egg"
    ) || n.ends_with("_concrete_powder")
}

/// Whether a block needs to recompute its own state when its surroundings change.
pub fn listens(state: BlockState) -> bool {
    matches!(
        name(state),
        WIRE | REPEATER
            | COMPARATOR
            | TORCH
            | WALL_TORCH
            | OBSERVER
            | "minecraft:daylight_detector"
            | "minecraft:redstone_lamp"
            | "minecraft:piston"
            | "minecraft:sticky_piston"
            | "minecraft:hopper"
            | "minecraft:dropper"
            | "minecraft:dispenser"
            | "minecraft:crafter"
            | "minecraft:tnt"
            | "minecraft:note_block"
            | "minecraft:bell"
            | "minecraft:structure_block"
            | "minecraft:command_block"
            | "minecraft:repeating_command_block"
            | "minecraft:chain_command_block"
    ) || falling(state)
        || openable_sound(state, false).is_some()
        || button_release_delay(state).is_some()
        || pressure_plate(state).is_some_and(|plate| plate.signal(state) > 0)
}

#[derive(Clone, Copy)]
pub enum PressurePlate {
    Stone,
    Wood,
    Weighted { capacity: u16 },
}

pub fn pressure_plate(state: BlockState) -> Option<PressurePlate> {
    match name(state) {
        "minecraft:stone_pressure_plate" | "minecraft:polished_blackstone_pressure_plate" => {
            Some(PressurePlate::Stone)
        }
        "minecraft:light_weighted_pressure_plate" => Some(PressurePlate::Weighted { capacity: 15 }),
        "minecraft:heavy_weighted_pressure_plate" => {
            Some(PressurePlate::Weighted { capacity: 150 })
        }
        n if n.ends_with("_pressure_plate") && is_a(state, "PressurePlateBlock") => {
            Some(PressurePlate::Wood)
        }
        _ => None,
    }
}

impl PressurePlate {
    pub fn counts_items(self) -> bool {
        !matches!(self, Self::Stone)
    }

    pub fn delay(self) -> u64 {
        match self {
            Self::Weighted { .. } => 10,
            _ => 20,
        }
    }

    pub fn signal(self, state: BlockState) -> u8 {
        match self {
            Self::Weighted { .. } => int_prop(state, "power").unwrap_or(0) as u8,
            _ => {
                if flag(state, "powered") {
                    15
                } else {
                    0
                }
            }
        }
    }

    pub fn with_contacts(self, state: BlockState, count: usize) -> BlockState {
        match self {
            Self::Weighted { capacity } => {
                let n = count.min(usize::from(capacity)) as f32;
                let signal = (n / f32::from(capacity) * 15.0).ceil() as u8;
                with(state, &[("power", &signal.to_string())])
            }
            _ => with_bool(state, "powered", count != 0),
        }
    }

    pub fn sound(self, state: BlockState, pressed: bool) -> &'static str {
        let (on, off) = match self {
            Self::Stone => (
                "block.stone_pressure_plate.click_on",
                "block.stone_pressure_plate.click_off",
            ),
            Self::Weighted { .. } => (
                "block.metal_pressure_plate.click_on",
                "block.metal_pressure_plate.click_off",
            ),
            Self::Wood => match name(state) {
                "minecraft:cherry_pressure_plate" => (
                    "block.cherry_wood_pressure_plate.click_on",
                    "block.cherry_wood_pressure_plate.click_off",
                ),
                "minecraft:bamboo_pressure_plate" => (
                    "block.bamboo_wood_pressure_plate.click_on",
                    "block.bamboo_wood_pressure_plate.click_off",
                ),
                "minecraft:crimson_pressure_plate" | "minecraft:warped_pressure_plate" => (
                    "block.nether_wood_pressure_plate.click_on",
                    "block.nether_wood_pressure_plate.click_off",
                ),
                _ => (
                    "block.wooden_pressure_plate.click_on",
                    "block.wooden_pressure_plate.click_off",
                ),
            },
        };
        if pressed { on } else { off }
    }
}

fn connects(s: BlockState, face: Face) -> bool {
    match name(s) {
        WIRE => true,
        REPEATER => face_prop(s, "facing").is_some_and(|f| axis_index(f) == axis_index(face)),
        OBSERVER => face_prop(s, "facing") == Some(face),
        _ => blocks::is_signal_source(s),
    }
}

/// Connection shape, including steps and blocks that accept wire on selected faces.
fn connection(view: &dyn BlockView, pos: BlockPos, dir: Face, headroom: bool) -> &'static str {
    let side = dir.offset(pos);
    let state = get(view, side);
    let upper = Face::Up.offset(side);
    if headroom
        && name(get(view, upper)) == WIRE
        && (sturdy(state, Face::Up, Support::Full)
            || name(state) == "minecraft:hopper"
            || is_a(state, "TrapDoorBlock"))
    {
        return if sturdy(state, opposite(dir), Support::Full) {
            "up"
        } else {
            "side"
        };
    }
    if connects(state, dir) {
        return "side";
    }
    let lower = Face::Down.offset(side);
    if !blocks::is_redstone_conductor(state) && name(get(view, lower)) == WIRE {
        return "side";
    }
    "none"
}

fn wire_shape(
    view: &dyn BlockView,
    pos: BlockPos,
    s: BlockState,
    keep_dot: bool,
) -> (BlockState, u8) {
    let headroom = !blocks::is_redstone_conductor(get(view, Face::Up.offset(pos)));
    let mut arms = ["none"; 4];
    let mut power = 0;
    for (idx, dir) in HORIZONTAL.into_iter().enumerate() {
        arms[idx] = connection(view, pos, dir, headroom);
        let neighbor = dir.offset(pos);
        let state = get(view, neighbor);
        let wire_at = |s| if name(s) == WIRE { wire_power(s) } else { 0 };
        let mut incoming = wire_at(state);
        if blocks::is_redstone_conductor(state) {
            if headroom {
                incoming = incoming.max(wire_at(get(view, Face::Up.offset(neighbor))));
            }
        } else {
            incoming = incoming.max(wire_at(get(view, Face::Down.offset(neighbor))));
        }
        power = power.max(incoming.saturating_sub(1));
    }
    if !(keep_dot && arms == ["none"; 4]) {
        let ns_empty = arms[0] == "none" && arms[2] == "none";
        let ew_empty = arms[1] == "none" && arms[3] == "none";
        for (i, arm) in arms.iter_mut().enumerate() {
            if *arm == "none" && (if i % 2 == 0 { ew_empty } else { ns_empty }) {
                *arm = "side";
            }
        }
    }
    (
        with(
            s,
            &[
                ("north", arms[0]),
                ("east", arms[1]),
                ("south", arms[2]),
                ("west", arms[3]),
            ],
        ),
        power,
    )
}

pub(crate) fn placed_wire(view: &dyn BlockView, pos: BlockPos, s: BlockState) -> BlockState {
    wire_shape(view, pos, s, false).0
}

pub(crate) fn toggle_wire(
    view: &dyn BlockView,
    pos: BlockPos,
    s: BlockState,
) -> Option<BlockState> {
    let dot = HORIZONTAL
        .iter()
        .all(|&f| prop(s, face_name(f)) == Some("none"));
    let cross = HORIZONTAL
        .iter()
        .all(|&f| prop(s, face_name(f)) != Some("none"));
    (dot || cross)
        .then(|| wire_shape(view, pos, s, cross).0)
        .filter(|&new| new != s)
}

fn wire_power(s: BlockState) -> u8 {
    int_prop(s, "power").unwrap_or(0) as u8
}

fn source(
    view: &dyn SignalView,
    pos: BlockPos,
    toward: Face,
    strong: bool,
    allow_wire: bool,
) -> u8 {
    let s = get(view, pos);
    match name(s) {
        BLOCK if !strong => 15,
        "minecraft:daylight_detector" | "minecraft:target" if !strong => wire_power(s),
        // `SculkSensorBlock.getSignal` / `getDirectSignal`: the power property, to the block below
        // only when strong; the calibrated sensor gives nothing out of its front.
        "minecraft:sculk_sensor" | "minecraft:calibrated_sculk_sensor"
            if (!strong || toward == Face::Down)
                && !(name(s) == "minecraft:calibrated_sculk_sensor"
                    && face_prop(s, "facing") == Some(opposite(toward))) =>
        {
            wire_power(s)
        }
        // `LecternBlock.ownSignal` is 15 while powered, `getDirectSignal` only for the block below.
        "minecraft:lectern" if flag(s, "powered") && (!strong || toward == Face::Down) => 15,
        TORCH | WALL_TORCH
            if flag(s, "lit") && toward != torch_support(s) && (!strong || toward == Face::Up) =>
        {
            15
        }
        OBSERVER if flag(s, "powered") && face_prop(s, "facing") == Some(opposite(toward)) => 15,
        // `TripWireHookBlock.ownSignal` / `getDirectSignal`: 15 while powered; direct only toward
        // the block it hangs on. A struck `LightningRodBlock` behaves the same way.
        "minecraft:tripwire_hook"
        | "minecraft:lightning_rod"
        | "minecraft:exposed_lightning_rod"
        | "minecraft:weathered_lightning_rod"
        | "minecraft:oxidized_lightning_rod"
        | "minecraft:waxed_lightning_rod"
        | "minecraft:waxed_exposed_lightning_rod"
        | "minecraft:waxed_weathered_lightning_rod"
        | "minecraft:waxed_oxidized_lightning_rod"
            if flag(s, "powered")
                && (!strong || face_prop(s, "facing") == Some(opposite(toward))) =>
        {
            15
        }
        REPEATER | COMPARATOR
            if flag(s, "powered") && face_prop(s, "facing") == Some(opposite(toward)) =>
        {
            if name(s) == REPEATER {
                15
            } else {
                view.comparator_output(pos)
            }
        }
        WIRE if allow_wire
            && (toward == Face::Down
                || is_horizontal(toward) && prop(s, face_name(toward)) != Some("none")) =>
        {
            wire_power(s)
        }
        "minecraft:detector_rail" if flag(s, "powered") && (!strong || toward == Face::Down) => 15,
        _ if (name(s) == LEVER || is_a(s, "ButtonBlock"))
            && flag(s, "powered")
            && (!strong || attached_direction(s) == Some(toward)) =>
        {
            15
        }
        _ if !strong || toward == Face::Down => {
            pressure_plate(s).map_or(0, |plate| plate.signal(s))
        }
        _ => 0,
    }
}

fn signal(view: &dyn SignalView, receiver: BlockPos, from: Face, allow_wire: bool) -> u8 {
    let pos = from.offset(receiver);
    let mut power = source(view, pos, opposite(from), false, allow_wire);
    if power < 15 && blocks::is_redstone_conductor(get(view, pos)) {
        for dir in ALL_FACES {
            power = power.max(source(
                view,
                dir.offset(pos),
                opposite(dir),
                true,
                allow_wire,
            ));
        }
    }
    power
}

/// Redstone power that the block next to `receiver` in direction `from` delivers to
/// `receiver` (`Level.getSignal`): weak output of that block, or strong power passed through it
/// when it is a conductor.
pub fn signal_from(view: &dyn SignalView, receiver: BlockPos, from: Face) -> u8 {
    signal(view, receiver, from, true)
}

/// A piston ignores weak power from its front. Strong power through its own base and
/// power around the space above it (Java quasi-connectivity) also count.
pub(crate) fn piston_power(view: &dyn SignalView, pos: BlockPos, face: Face) -> Option<bool> {
    let inputs = ALL_FACES
        .into_iter()
        .filter(|d| *d != face)
        .map(|d| (pos, d))
        .chain(ALL_FACES.into_iter().map(|d| (Face::Up.offset(pos), d)));
    input_power(view, inputs)
}

fn input_power(
    view: &dyn SignalView,
    inputs: impl IntoIterator<Item = (BlockPos, Face)>,
) -> Option<bool> {
    let known = |p: BlockPos| {
        !(composter_world::WORLD_MIN_Y..composter_world::WORLD_MIN_Y + composter_world::WORLD_HEIGHT).contains(&p.y)
            || view.block(p).is_some()
    };
    let mut complete = true;
    for (receiver, from) in inputs {
        if signal(view, receiver, from, true) > 0 {
            return Some(true);
        }
        let source = from.offset(receiver);
        complete &= known(source)
            && (!blocks::is_redstone_conductor(get(view, source))
                || ALL_FACES.into_iter().all(|d| known(d.offset(source))));
    }
    complete.then_some(false)
}

fn openable_power(view: &dyn SignalView, pos: BlockPos, state: BlockState) -> Option<bool> {
    let partner = is_a(state, "DoorBlock").then(|| {
        if prop(state, "half") == Some("lower") {
            Face::Up.offset(pos)
        } else {
            Face::Down.offset(pos)
        }
    });
    let inputs = std::iter::once(pos)
        .chain(partner)
        .flat_map(|receiver| ALL_FACES.map(|face| (receiver, face)));
    input_power(view, inputs)
}

/// Start a door, trapdoor or gate in its already-powered state when placed next to power.
pub fn initialize_openable(view: &dyn SignalView, changes: &mut [(BlockPos, BlockState)]) {
    if let Some(&(pos, state)) = changes.first()
        && openable_sound(state, true).is_some()
        && openable_power(view, pos, state) == Some(true)
    {
        for (_, state) in changes {
            *state = with_bool(powered(*state, true), "open", true);
        }
    }
}

/// A power edge sets both properties. Using an openable by hand can leave them different
/// until the next edge. The shape cascade copies a door change to its other half.
pub fn update_openable(
    view: &dyn SignalView,
    pos: BlockPos,
    state: BlockState,
) -> Option<(BlockState, Option<&'static str>)> {
    let was_open = flag(state, "open");
    let sound = openable_sound(state, !was_open)?;
    let has_power = openable_power(view, pos, state)?;
    (has_power != flag(state, "powered")).then(|| {
        let new = with_bool(powered(state, has_power), "open", has_power);
        (new, (was_open != has_power).then_some(sound))
    })
}

/// Stone buttons stay pressed for one second and wooden buttons for one and a half.
pub fn button_release_delay(state: BlockState) -> Option<u64> {
    (is_a(state, "ButtonBlock") && flag(state, "powered"))
        .then(|| if stone_button(state) { 20 } else { 30 })
}

pub fn release_button(state: BlockState) -> Option<(BlockState, &'static str)> {
    button_release_delay(state).map(|_| (powered(state, false), button_sound(state, false)))
}

pub fn updated_wire(view: &dyn SignalView, pos: BlockPos, s: BlockState) -> BlockState {
    let dot = HORIZONTAL
        .iter()
        .all(|&f| prop(s, face_name(f)) == Some("none"));
    let (shape, mut power) = wire_shape(view, pos, s, dot);
    for dir in ALL_FACES {
        power = power.max(signal(view, pos, dir, false));
    }
    with(shape, &[("power", &power.to_string())])
}

pub struct DiodeUpdate {
    /// Immediate change to the repeater's lock indicator.
    pub state: BlockState,
    pub output: u8,
    pub locked: bool,
    pub delay: u64,
}

pub fn diode_update(view: &dyn SignalView, pos: BlockPos, s: BlockState) -> DiodeUpdate {
    let facing = face_prop(s, "facing").expect("diodes have a facing");
    let rear = facing.offset(pos);
    let rear_state = get(view, rear);
    let repeater = name(s) == REPEATER;
    let mut input = signal(view, pos, facing, true);
    if name(rear_state) == WIRE {
        input = input.max(wire_power(rear_state));
    }
    if !repeater {
        if let Some(analog) = view.analog_output(rear) {
            input = analog;
        } else if input < 15 && blocks::is_redstone_conductor(rear_state) {
            let beyond = facing.offset(rear);
            // `Math.max(itemFrame signal, block signal)`: either may be absent.
            let found = [
                view.item_frame_output(beyond, facing),
                view.analog_output(beyond),
            ]
            .into_iter()
            .flatten()
            .max();
            if let Some(analog) = found {
                input = analog;
            }
        }
    }
    let mut side = 0;
    for dir in [clockwise(facing), counter_clockwise(facing)] {
        let side_pos = dir.offset(pos);
        let state = get(view, side_pos);
        let control = match name(state) {
            REPEATER | COMPARATOR => source(view, side_pos, opposite(dir), true, true),
            _ if repeater => 0,
            BLOCK => 15,
            WIRE => wire_power(state),
            _ => source(view, side_pos, opposite(dir), true, true),
        };
        side = side.max(control);
    }
    if repeater {
        DiodeUpdate {
            state: with_bool(s, "locked", side > 0),
            output: if input > 0 { 15 } else { 0 },
            locked: side > 0,
            delay: 2 * int_prop(s, "delay").unwrap_or(1) as u64,
        }
    } else {
        let output = if prop(s, "mode") == Some("subtract") {
            input.saturating_sub(side)
        } else if input >= side {
            input
        } else {
            0
        };
        DiodeUpdate {
            state: s,
            output,
            locked: false,
            delay: 2,
        }
    }
}

pub fn powered(s: BlockState, on: bool) -> BlockState {
    with_bool(s, "powered", on)
}

fn torch_support(s: BlockState) -> Face {
    face_prop(s, "facing").map_or(Face::Down, opposite)
}

/// Invert only the signal arriving from the block to which this torch is attached.
pub fn torch_state(view: &dyn SignalView, pos: BlockPos, s: BlockState) -> BlockState {
    with_bool(s, "lit", signal(view, pos, torch_support(s), true) == 0)
}

/// Observers watch their facing neighbour. Their red output is on the opposite side.
pub fn observer_watches(s: BlockState, observer: BlockPos, changed: BlockPos) -> bool {
    name(s) == OBSERVER
        && !flag(s, "powered")
        && face_prop(s, "facing").is_some_and(|face| face.offset(observer) == changed)
}

/// Returns the lamp's state if it responds to the power currently reaching it.
pub fn lamp_state(view: &dyn SignalView, pos: BlockPos, state: BlockState) -> BlockState {
    with_bool(
        state,
        "lit",
        ALL_FACES
            .into_iter()
            .any(|dir| signal(view, pos, dir, true) > 0),
    )
}

/// `Level.hasNeighborSignal`: any of the six neighbours powers `pos`.
pub fn has_neighbor_signal(view: &dyn SignalView, pos: BlockPos) -> bool {
    ALL_FACES
        .into_iter()
        .any(|dir| signal(view, pos, dir, true) > 0)
}

/// A hopper is enabled while no neighbour powers it (`HopperBlock.checkPoweredState`).
pub fn hopper_state(view: &dyn SignalView, pos: BlockPos, state: BlockState) -> BlockState {
    with_bool(state, "enabled", !has_neighbor_signal(view, pos))
}

/// What a dropper or dispenser does when its surroundings change (`DispenserBlock.neighborChanged`):
/// the state with `triggered` following the power at the block or the block above it
/// (quasi-connectivity), and whether the rising edge needs the 4-tick dispense scheduled.
pub fn dispenser_update(
    view: &dyn SignalView,
    pos: BlockPos,
    state: BlockState,
) -> (BlockState, bool) {
    let powered = has_neighbor_signal(view, pos) || has_neighbor_signal(view, Face::Up.offset(pos));
    let triggered = flag(state, "triggered");
    if powered == triggered {
        (state, false)
    } else {
        (with_bool(state, "triggered", powered), powered)
    }
}
