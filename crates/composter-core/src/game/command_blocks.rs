//! Command blocks (`CommandBlock`, `CommandBlockEntity`, `BaseCommandBlock`).
//!
//! * Three kinds: the impulse block (`command_block`, mode `REDSTONE`) runs on a rising power edge,
//!   the repeating block (`AUTO`) runs every tick while powered or "Always Active", the chain
//!   block (`SEQUENCE`) runs when the block behind it ran and its own command succeeded.
//! * A rising edge (`neighborChanged`) sets `powered` and schedules a tick one game tick later;
//!   the tick runs the command (once per game tick: `LastExecution`) and then the chain in the
//!   block's facing direction, at most `max_command_sequence_length` blocks long.
//! * `conditional` blocks run only when the block behind them has a `SuccessCount` above zero.
//! * `SuccessCount` counts the successes of the command and is what a comparator reads; it is
//!   reset by an edit and by every run that does not happen.
//! * The command runs with a block command source: the centre of the block, the block's facing
//!   as the yaw, permission level 2 and the name `@` (or the custom name). Output goes to
//!   `LastOutput` (as `[HH:mm:ss] text`) while `TrackOutput` is set; operators are told too while
//!   `command_block_output` is on, and nobody sees the replies on the console.
//! * `command_blocks_work` off: the blocks still tick but run nothing.
//! * The edit screen is opened by sending the block entity to the player (`openCommandBlock`) and
//!   answered with `set_command_block`; only operators in creative mode may use it.

use composter_data::blocks;
use composter_world::gamerules::Rule;
use composter_world::{BlockEntity, BlockPos, BlockState, CommandBlock, Component, Face};

use super::commands::selector::Exec;
use super::fluids::property;
use super::hoppers::opposite;
use super::Game;
use crate::extension::{CommandSource, Event};
use crate::session::{GameMode, Position, Rotation, ViewUpdate};

const COMMAND_BLOCK: &str = "minecraft:command_block";
const REPEATING: &str = "minecraft:repeating_command_block";
const CHAIN: &str = "minecraft:chain_command_block";

/// `CommandBlockEntity.Mode`, in the order of the network enum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum Mode {
    Sequence,
    Auto,
    Redstone,
}

pub(in crate::game) fn is_command_block(state: BlockState) -> bool {
    matches!(blocks::name(state), Some(COMMAND_BLOCK | REPEATING | CHAIN))
}

/// `GameMasterBlock`: breaking and editing needs an operator in creative mode.
pub(in crate::game) fn is_game_master_block(state: BlockState) -> bool {
    is_command_block(state)
        || matches!(
            blocks::name(state),
            Some(
                "minecraft:structure_block"
                    | "minecraft:jigsaw"
                    | "minecraft:test_block"
                    | "minecraft:test_instance_block"
            )
        )
}

fn mode_of(state: BlockState) -> Mode {
    match blocks::name(state) {
        Some(REPEATING) => Mode::Auto,
        Some(CHAIN) => Mode::Sequence,
        _ => Mode::Redstone,
    }
}

pub(in crate::game) fn block_for(mode: Mode) -> &'static str {
    match mode {
        Mode::Sequence => CHAIN,
        Mode::Auto => REPEATING,
        Mode::Redstone => COMMAND_BLOCK,
    }
}

pub(in crate::game) fn facing(state: BlockState) -> Face {
    match property(state, "facing") {
        Some("down") => Face::Down,
        Some("up") => Face::Up,
        Some("south") => Face::South,
        Some("west") => Face::West,
        Some("east") => Face::East,
        _ => Face::North,
    }
}

pub(in crate::game) fn face_name(face: Face) -> &'static str {
    match face {
        Face::Down => "down",
        Face::Up => "up",
        Face::North => "north",
        Face::South => "south",
        Face::West => "west",
        Face::East => "east",
    }
}

fn conditional(state: BlockState) -> bool {
    property(state, "conditional") == Some("true")
}

/// `Direction.toYRot`: south 0, west 90, north 180, east 270; the vertical directions share the
/// `data2d` of -1, which `& 3` makes 270.
fn yaw_of(face: Face) -> f32 {
    match face {
        Face::South => 0.0,
        Face::West => 90.0,
        Face::North => 180.0,
        Face::East | Face::Up | Face::Down => 270.0,
    }
}

/// What a command block collects while its command runs.
#[derive(Debug, Default)]
pub(in crate::game) struct BlockOutput {
    /// `TrackOutput`: the source exists at all (else the command's source is `CommandSource.NULL`).
    pub track: bool,
    /// The name of the source (`@` or the custom name).
    pub name: String,
    /// What `sendSystemMessage` recorded last.
    pub last: Option<String>,
    /// Number of successful callbacks from the current /execute subtree.
    /// None for a leaf, whose one callback uses the command's success bit.
    pub branches: Option<i32>,
}

/// `[HH:mm:ss] ` of the system clock (UTC; the zone of the host is not known here).
fn time_prefix() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        % 86_400;
    format!(
        "[{:02}:{:02}:{:02}] ",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

impl BlockOutput {
    /// `CloseableCommandBlockSource.sendSystemMessage`.
    pub(in crate::game) fn record(&mut self, text: &str) {
        if self.track {
            self.last = Some(format!("{}{text}", time_prefix()));
        }
    }
}

impl Game {
    fn command_block_at(&self, pos: BlockPos) -> Option<&CommandBlock> {
        match self.chunks.entity(pos)? {
            BlockEntity::CommandBlock(block) => Some(block),
            _ => None,
        }
    }

    fn command_block_mut(&mut self, pos: BlockPos) -> Option<&mut CommandBlock> {
        match self.chunks.entity_mut(pos)? {
            BlockEntity::CommandBlock(block) => Some(block),
            _ => None,
        }
    }

    /// Changes the value `SuccessCount` and tells the comparators around (`updateNeighbourForOutputSignal`).
    fn set_success_count(&mut self, pos: BlockPos, count: i32) {
        let Some(block) = self.command_block_at(pos) else {
            return;
        };
        if block.success_count == count {
            return;
        }
        if let Some(block) = self.command_block_mut(pos) {
            block.success_count = count;
        }
        self.notify_circuits(pos);
    }

    /// `CommandBlockEntity.markConditionMet`.
    fn mark_condition_met(&mut self, pos: BlockPos, state: BlockState) -> bool {
        let mut met = true;
        if conditional(state) {
            let behind = opposite(facing(state)).offset(pos);
            met = self.block_at(behind).is_some_and(is_command_block)
                && self
                    .command_block_at(behind)
                    .is_some_and(|b| b.success_count > 0);
        }
        if let Some(block) = self.command_block_mut(pos) {
            block.condition_met = met;
        }
        met
    }

    /// `CommandBlock.neighborChanged` and `setPlacedBy`'s last step.
    pub(in crate::game) fn command_block_neighbor_changed(&mut self, pos: BlockPos, state: BlockState) {
        let signal = composter_blocks::redstone::has_neighbor_signal(self, pos);
        self.command_block_set_powered(pos, state, signal);
    }

    /// `CommandBlock.setPoweredAndUpdate`.
    fn command_block_set_powered(&mut self, pos: BlockPos, state: BlockState, powered: bool) {
        let Some(block) = self.command_block_at(pos) else {
            return;
        };
        if block.powered == powered {
            return;
        }
        let auto = block.auto;
        if let Some(block) = self.command_block_mut(pos) {
            block.powered = powered;
        }
        if powered && !auto && mode_of(state) != Mode::Sequence {
            self.mark_condition_met(pos, state);
            self.schedule_circuit_tick(pos, 1);
        }
    }

    /// `CommandBlock.setPlacedBy`: the output tracking follows `send_command_feedback`, the
    /// block starts "Always Active" when it is a repeating or chain block, and a power already
    /// present counts as an edge.
    pub(in crate::game) fn command_block_placed(&mut self, pos: BlockPos) {
        let Some(state) = self.block_at(pos).filter(|s| is_command_block(*s)) else {
            return;
        };
        if !self.chunks.ensure_data_entity(pos) {
            return;
        }
        let feedback = self.rule(Rule::SendCommandFeedback);
        if let Some(block) = self.command_block_mut(pos) {
            block.track_output = feedback;
            block.auto = mode_of(state) != Mode::Redstone;
        }
        self.send_block_entity(pos);
        self.command_block_neighbor_changed(pos, state);
    }

    /// `CommandBlockEntity.setAutomatic`: switching on "Always Active" starts an idle block.
    fn command_block_set_auto(&mut self, pos: BlockPos, state: BlockState, auto: bool) {
        let Some(block) = self.command_block_at(pos) else {
            return;
        };
        let (was, powered) = (block.auto, block.powered);
        if let Some(block) = self.command_block_mut(pos) {
            block.auto = auto;
        }
        if !was && auto && !powered && mode_of(state) != Mode::Sequence {
            self.command_block_schedule(pos, state);
        }
    }

    /// `CommandBlockEntity.scheduleTick`.
    fn command_block_schedule(&mut self, pos: BlockPos, state: BlockState) {
        self.mark_condition_met(pos, state);
        self.schedule_circuit_tick(pos, 1);
    }

    /// `CommandBlock.tick`.
    pub(in crate::game) fn command_block_tick(&mut self, pos: BlockPos, state: BlockState) {
        let Some(block) = self.command_block_at(pos) else {
            return;
        };
        let (not_empty, met, powered, auto) = (
            !block.command.is_empty(),
            block.condition_met,
            block.powered,
            block.auto,
        );
        match mode_of(state) {
            Mode::Auto => {
                self.mark_condition_met(pos, state);
                if met {
                    self.command_block_execute(pos, state, not_empty);
                } else if conditional(state) {
                    self.set_success_count(pos, 0);
                }
                if powered || auto {
                    self.schedule_circuit_tick(pos, 1);
                }
            }
            Mode::Redstone => {
                if met {
                    self.command_block_execute(pos, state, not_empty);
                } else if conditional(state) {
                    self.set_success_count(pos, 0);
                }
            }
            Mode::Sequence => {}
        }
        self.notify_circuits(pos);
    }

    /// `CommandBlock.execute`.
    fn command_block_execute(&mut self, pos: BlockPos, state: BlockState, not_empty: bool) {
        if not_empty {
            self.perform_command_block(pos);
        } else {
            self.set_success_count(pos, 0);
        }
        self.command_block_chain(pos, facing(state));
    }

    /// `CommandBlock.executeChain`.
    fn command_block_chain(&mut self, start: BlockPos, mut direction: Face) {
        let mut at = start;
        let mut left = self.rule_int(Rule::MaxCommandSequenceLength);
        loop {
            if left <= 0 {
                tracing::warn!(
                    "Command Block chain tried to execute more than {} steps!",
                    self.rule_int(Rule::MaxCommandSequenceLength).max(0)
                );
                return;
            }
            left -= 1;
            at = direction.offset(at);
            let Some(state) = self
                .block_at(at)
                .filter(|s| blocks::name(*s) == Some(CHAIN))
            else {
                return;
            };
            let Some(block) = self.command_block_at(at) else {
                return;
            };
            if block.powered || block.auto {
                if self.mark_condition_met(at, state) {
                    if !self.perform_command_block(at) {
                        return;
                    }
                    self.notify_circuits(start);
                } else if conditional(state) {
                    self.set_success_count(at, 0);
                }
            }
            direction = facing(state);
        }
    }

    /// `BaseCommandBlock.performCommand`: false when the block already ran in this game tick.
    fn perform_command_block(&mut self, pos: BlockPos) -> bool {
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        let game_time = self.world.age as i64;
        let Some(block) = self.command_block_at(pos).cloned() else {
            return false;
        };
        if game_time == block.last_execution {
            return false;
        }
        if block.command.eq_ignore_ascii_case("Searge") {
            if let Some(b) = self.command_block_mut(pos) {
                b.last_output = Some(Component::plain("#itzlipofutzli"));
                b.success_count = 1;
            }
            return true;
        }
        let mut success = 0;
        let mut last_output = block.last_output.clone();
        if self.rule(Rule::CommandBlocksWork) && !block.command.is_empty() {
            last_output = None;
            let out = BlockOutput {
                track: block.track_output,
                name: block
                    .custom_name
                    .as_ref()
                    .map_or_else(|| "@".to_owned(), Component::text),
                last: None,
                branches: None,
            };
            let facing_dir = facing(state);
            let exec = Exec {
                reply_to: CommandSource::Console,
                executor: None,
                pos: Position {
                    x: f64::from(pos.x) + 0.5,
                    y: f64::from(pos.y) + 0.5,
                    z: f64::from(pos.z) + 0.5,
                },
                rot: Rotation {
                    yaw: yaw_of(facing_dir),
                    pitch: 0.0,
                },
                dim: self.dim,
                op: true,
                level: 2,
                eyes: false,
            };
            let (count, out) = self.run_block_command(exec, out, &block.command);
            success = count;
            if let Some(text) = out.last {
                last_output = Some(Component::plain(&text));
            }
        }
        if let Some(b) = self.command_block_mut(pos) {
            b.success_count = success;
            b.last_output = last_output;
            b.last_execution = if b.update_last_execution { game_time } else { -1 };
        }
        if block.success_count != success {
            self.notify_circuits(pos);
        }
        if block.track_output {
            self.send_block_entity(pos);
        }
        true
    }

    /// `BaseCommandBlock.performCommand` of a command block minecart: false when it already ran
    /// in this game tick. The source stands at the cart, rotated like it, with the permission of
    /// a game master (the cart itself is not a selectable executor).
    pub(in crate::game) fn perform_cart_command(&mut self, id: i32) -> bool {
        let game_time = self.world.age as i64;
        let Some((block, at, yaw)) = self
            .vehicles
            .get(&id)
            .and_then(|v| Some((v.command.clone()?, v.position, v.rotation.yaw)))
        else {
            return false;
        };
        if game_time == block.last_execution {
            return false;
        }
        let mut success = 0;
        let mut last_output = block.last_output.clone();
        if block.command.eq_ignore_ascii_case("Searge") {
            last_output = Some(Component::plain("#itzlipofutzli"));
            success = 1;
        } else {
            if self.rule(Rule::CommandBlocksWork) && !block.command.is_empty() {
                last_output = None;
                let out = BlockOutput {
                    track: block.track_output,
                    name: block
                        .custom_name
                        .as_ref()
                        .map_or_else(|| "@".to_owned(), Component::text),
                    last: None,
                    branches: None,
                };
                let exec = Exec {
                    reply_to: CommandSource::Console,
                    executor: None,
                    pos: at,
                    rot: Rotation { yaw, pitch: 0.0 },
                    dim: self.dim,
                    op: true,
                level: 2,
                    eyes: false,
                };
                let (count, out) = self.run_block_command(exec, out, &block.command);
                success = count;
                if let Some(text) = out.last {
                    last_output = Some(Component::plain(&text));
                }
            }
        }
        if let Some(c) = self.vehicles.get_mut(&id).and_then(|v| v.command.as_mut()) {
            c.success_count = success;
            c.last_output = last_output;
            if !block.command.eq_ignore_ascii_case("Searge") {
                c.last_execution = if c.update_last_execution { game_time } else { -1 };
            }
        }
        true
    }

    /// `ServerboundSetCommandMinecartPacket`: a game master edited the command of a command
    /// block minecart (`handleSetCommandMinecart`). The success count restarts at zero.
    pub(in crate::game) fn set_minecart_command(
        &mut self,
        i: usize,
        entity: i32,
        command: String,
        track_output: bool,
    ) {
        if !self.can_use_game_master_blocks(i) {
            self.players[i].send(ViewUpdate::SystemMessage(
                "Must be an opped player in creative mode".to_owned(),
            ));
            return;
        }
        let Some(c) = self.vehicles.get_mut(&entity).and_then(|v| v.command.as_mut()) else {
            return;
        };
        c.command.clone_from(&command);
        c.track_output = track_output;
        if !track_output {
            c.last_output = None;
        }
        c.success_count = 0;
        if !command.is_empty() {
            let text = if self.rule(Rule::CommandBlocksWork) {
                format!("Command set: {command}")
            } else {
                format!("Command set: {command}, but command blocks are still disabled")
            };
            self.players[i].send(ViewUpdate::SystemMessage(text));
        }
    }

    /// BaseCommandBlock increments SuccessCount once per successful callback,
    /// independent of that callback's numerical result or output tracking.
    fn run_block_command(&mut self, exec: Exec, out: BlockOutput, command: &str) -> (i32, BlockOutput) {
        let previous_exec = self.exec.replace(exec);
        let previous_out = self.cmd.block.replace(out);
        self.finish(0, false);
        let line = command.strip_prefix('/').unwrap_or(command).to_owned();
        let mut event = Event::Command {
            source: CommandSource::Console,
            line: line.clone(),
            handled: false,
        };
        self.fire(&mut event);
        let handled = matches!(event, Event::Command { handled: true, .. });
        if handled {
            self.finish(1, true);
        } else {
            self.run_core_command_in(CommandSource::Console, &line);
        }
        let out = std::mem::replace(&mut self.cmd.block, previous_out).unwrap_or_default();
        self.exec = previous_exec;
        (out.branches.unwrap_or(i32::from(self.cmd.success)), out)
    }

    /// Whether the player may use game master blocks (`Player.canUseGameMasterBlocks`).
    pub(in crate::game) fn can_use_game_master_blocks(&self, i: usize) -> bool {
        let p = &self.players[i];
        p.game_mode == GameMode::Creative && p.op && !p.closing
    }

    /// `CommandBlock.useWithoutItem`: opening the edit screen sends the block entity.
    pub(in crate::game) fn use_command_block(&mut self, i: usize, pos: BlockPos) -> bool {
        if !self.can_use_game_master_blocks(i) || !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        let (Some(entity), Some(state)) = (self.chunks.entity(pos).cloned(), self.block_at(pos))
        else {
            return false;
        };
        self.players[i].send(ViewUpdate::BlockEntity {
            pos,
            state,
            entity: std::sync::Arc::new(entity),
        });
        true
    }

    /// `ServerboundSetCommandBlockPacket` (Java) and `CommandBlockUpdatePacket` (Bedrock):
    /// `ServerGamePacketListenerImpl.handleSetCommandBlock`.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::game) fn set_command_block(
        &mut self,
        i: usize,
        pos: BlockPos,
        command: &str,
        mode: Mode,
        track_output: bool,
        conditional_flag: bool,
        automatic: bool,
    ) {
        if !self.can_use_game_master_blocks(i) {
            self.players[i].send(ViewUpdate::SystemMessage(
                "Must be an opped player in creative mode".to_owned(),
            ));
            return;
        }
        let Some(state) = self.block_at(pos).filter(|s| is_command_block(*s)) else {
            return;
        };
        if !self.chunks.ensure_data_entity(pos) {
            return;
        }
        let old_mode = mode_of(state);
        let new_name = block_for(mode);
        let new_state = blocks::state_from_properties(
            new_name,
            &[
                ("facing", face_name(facing(state))),
                ("conditional", if conditional_flag { "true" } else { "false" }),
            ],
        );
        if let Some(new_state) = new_state
            && new_state != state
        {
            // `setBlock(.., 2)` keeps the block entity and does not update the neighbours.
            self.write_block(pos, new_state, false);
        }
        let state = self.block_at(pos).unwrap_or(state);
        if let Some(block) = self.command_block_mut(pos) {
            block.command = command.to_owned();
            block.success_count = 0;
            block.track_output = track_output;
            if !track_output {
                block.last_output = None;
            }
        }
        self.command_block_set_auto(pos, state, automatic);
        if old_mode != mode
            && automatic_or_powered(self.command_block_at(pos))
            && mode == Mode::Auto
        {
            // `onModeSwitch`: a repeating block that is powered or active starts at once.
            self.command_block_schedule(pos, state);
        }
        self.send_block_entity(pos);
        self.notify_circuits(pos);
        if !command.is_empty() {
            let text = if self.rule(Rule::CommandBlocksWork) {
                format!("Command set: {command}")
            } else {
                format!("Command set: {command}, but command blocks are still disabled")
            };
            self.players[i].send(ViewUpdate::SystemMessage(text));
        }
    }
}

fn automatic_or_powered(block: Option<&CommandBlock>) -> bool {
    block.is_some_and(|b| b.powered || b.auto)
}
