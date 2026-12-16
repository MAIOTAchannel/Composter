//! Note blocks (`NoteBlock`): the instrument follows the block below (`composter-blocks` keeps the
//! `instrument` property up to date), a use cycles the pitch, and a note sounds when
//!
//! * the block is punched (`NoteBlock.attack`),
//! * a redstone signal arrives: on the rising edge of `powered`, if the cell above is free,
//! * a player right-clicks it (see `place.rs`).
//!
//! The pitch is `2^((note - 12) / 12)`; an instrument played through a mob head is the head's
//! sound at volume 3 with no pitch.

use composter_data::blocks;
use composter_world::{BlockPos, BlockState};

use super::Game;

fn powered(state: BlockState) -> bool {
    blocks::properties(state).any(|p| p == ("powered", "true"))
}

impl Game {
    /// `NoteBlock.neighborChanged`: a rising signal plays the note; `powered` follows the signal.
    pub(super) fn note_block_neighbor_changed(&mut self, pos: BlockPos, state: BlockState) {
        let signal = composter_blocks::redstone::has_neighbor_signal(self, pos);
        if signal == powered(state) {
            return;
        }
        if signal {
            self.play_tuned_note(pos, state);
        }
        let value = if signal { "true" } else { "false" };
        let props: Vec<(&str, &str)> = blocks::properties(state)
            .map(|(k, v)| if k == "powered" { (k, value) } else { (k, v) })
            .collect();
        if let Some(name) = blocks::name(state)
            && let Some(next) = blocks::state_from_properties(name, &props)
        {
            self.put_block(pos, next);
        }
    }

    /// `NoteBlock.attack`: a punch plays the note.
    pub(super) fn note_block_attacked(&mut self, pos: BlockPos) -> bool {
        if let Some(state) = self.block_at(pos)
            && blocks::name(state) == Some("minecraft:note_block")
        {
            self.play_tuned_note(pos, state);
            return true;
        }
        false
    }
}
