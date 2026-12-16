//! Occurrences about blocks and stations that need a Bukkit event of their own: bells, furnace,
//! campfire and brewing stand starts, cauldron levels, sponges, priming TNT, sculk blooms, hopper
//! searches and the like. The layouts are documented by the bridge's `BlockMiscEvents`.
//!
//! The hot ones (fluid levels, moisture, hopper searches) are only built while the extension asks
//! for them ([`crate::extension::interest`]).

use composter_world::{BlockPos, BlockState, Face};

use super::Game;
use crate::extension::Event;
use crate::session::ItemStack;

/// What the extension left in an occurrence.
pub(super) struct Outcome {
    pub cancelled: bool,
    pub nums: Vec<f64>,
}

/// Announces an occurrence through `fire` (the plain one of a block entity tick) and returns what the
/// extension made of it. Without an extension the input comes back untouched.
pub(super) fn announce(
    fire: &mut dyn FnMut(&mut Event),
    kind: &'static str,
    strs: Vec<String>,
    nums: Vec<f64>,
    stacks: Vec<Option<ItemStack>>,
) -> Outcome {
    let mut event = Event::Occurrence {
        kind,
        strs,
        nums,
        stacks,
        cancelled: false,
    };
    fire(&mut event);
    match event {
        Event::Occurrence {
            nums, cancelled, ..
        } => Outcome { cancelled, nums },
        _ => unreachable!("the event keeps its kind"),
    }
}

impl Game {
    /// The dimension index as the first number of an occurrence.
    pub(super) fn dim_num(&self) -> f64 {
        self.dim.index() as f64
    }

    /// `[dim, x, y, z]` of a block.
    pub(super) fn block_nums(&self, pos: BlockPos) -> Vec<f64> {
        vec![
            self.dim_num(),
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
        ]
    }

    /// The uuid text of player `i`, or empty.
    pub(super) fn player_text(&self, i: Option<usize>) -> String {
        i.and_then(|i| self.players.get(i))
            .map(|p| p.profile.uuid.to_string())
            .unwrap_or_default()
    }

    /// `EntityBlockFormEvent` (a `BlockFormEvent`): an entity turns the block at `pos` into `state` (snow
    /// under a snow golem, frosted ice under a Frost Walker wearer); `player` is the wearer, else
    /// `mob` the mob's id. False when a plugin vetoed it.
    pub(super) fn entity_block_form_allowed(
        &mut self,
        player: Option<usize>,
        mob: i32,
        pos: BlockPos,
        state: BlockState,
    ) -> bool {
        let (cancelled, _, _) = self.block_occurrence(
            "entity_block_form",
            vec![self.player_text(player)],
            pos,
            &[f64::from(state.0), f64::from(mob)],
            Vec::new(),
        );
        !cancelled
    }

    /// Announces an occurrence about the block at `pos` with `extra` numbers after its coordinates;
    /// returns what the extension left (`None` when it cancelled).
    pub(super) fn block_occurrence(
        &mut self,
        kind: &'static str,
        strs: Vec<String>,
        pos: BlockPos,
        extra: &[f64],
        stacks: Vec<Option<ItemStack>>,
    ) -> (bool, Vec<f64>, Vec<Option<ItemStack>>) {
        let mut nums = self.block_nums(pos);
        nums.extend_from_slice(extra);
        let mut stacks = stacks;
        let cancelled = self.occur_stacks(kind, strs, &mut nums, &mut stacks);
        (cancelled, nums, stacks)
    }
}

/// The index of a face in the core's `Face` order (down, up, north, south, west, east).
pub(super) fn face_index(face: Face) -> f64 {
    match face {
        Face::Down => 0.0,
        Face::Up => 1.0,
        Face::North => 2.0,
        Face::South => 3.0,
        Face::West => 4.0,
        Face::East => 5.0,
    }
}
