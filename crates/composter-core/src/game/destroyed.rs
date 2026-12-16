//! Blocks destroyed by something other than a player (`Level.destroyBlock(pos, true)`, `/fill destroy`,
//! `Block.breakNaturally`) and what vanilla's `spawnAfterBreak` adds to the loot:
//!
//! - the experience of ores, sculk sensors, shriekers and catalysts and of spawners
//!   (`tryDropExperience`, `popExperience`), unless the tool has Silk Touch (not the spawner) or the
//!   `block_drops` rule is off. `BlockExpEvent` lets a plugin change the amount. Explosions pass `false`
//!   for `dropExperience` and give none.
//! - the silverfish of an infested block (`InfestedBlock.spawnAfterBreak`), unless the tool has Silk Touch
//!   (`#prevents_infested_spawns`) or the `block_drops` rule is off; explosions spawn them too.

use composter_data::blocks;
use composter_world::{BlockPos, BlockState};

use super::Game;
use super::inventory::enchant_level;
use crate::session::{ItemStack, Position};

impl Game {
    /// `Level.destroyBlock(pos, true)` without a player: the block and its other half go, the loot drops and
    /// `spawnAfterBreak` runs. False when the position holds no block that could be removed.
    pub(super) fn destroy_block_dropping(&mut self, pos: BlockPos) -> bool {
        let Some(old) = self.block_at(pos).filter(|s| !s.is_air()) else {
            return false;
        };
        let (applied, partners) = self.break_with_cascade(pos, old);
        if applied.first().is_none_or(|a| a.pos != pos) {
            return false;
        }
        let context = composter_data::loot::LootContext::player(None, false, 0);
        self.drop_loot(pos, old, &context, &applied);
        for (at, half) in partners {
            self.drop_loot(at, half, &context, &[]);
        }
        let chunk = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(crate::session::ViewUpdate::BlockBreakEffect { pos, state: old });
            }
        }
        self.spawn_after_break(pos, old, None, true);
        true
    }

    /// `Block.spawnAfterBreak(state, level, pos, tool, dropExperience)` for the block that was at `pos`.
    pub(super) fn spawn_after_break(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        tool: Option<&ItemStack>,
        drop_experience: bool,
    ) {
        let silk = tool.is_some_and(|t| enchant_level(t, "minecraft:silk_touch") > 0);
        if drop_experience && self.rule(composter_world::gamerules::Rule::BlockDrops) {
            let amount = self.roll_experience_of(state, silk);
            if amount > 0 || self.wants_exp_event(state) {
                let amount = self.block_exp_event(pos, amount);
                if amount > 0 {
                    self.pop_block_experience(pos, amount);
                }
            }
        }
        if !silk {
            self.spawn_infestation(pos, state);
        }
    }

    fn wants_exp_event(&self, state: BlockState) -> bool {
        self.listening() && super::experience::has_block_experience(state)
    }

    /// `BlockExpEvent`: the points to drop after a plugin looked at them.
    fn block_exp_event(&mut self, pos: BlockPos, amount: i32) -> i32 {
        if !self.listening() {
            return amount;
        }
        let mut nums = vec![f64::from(pos.x), f64::from(pos.y), f64::from(pos.z), f64::from(amount)];
        self.occur("block_exp", Vec::new(), &mut nums);
        nums.get(3).map_or(amount, |n| (*n as i32).max(0))
    }

    /// `InfestedBlock.spawnInfestation` when `state` is an infested block and `block_drops` is on.
    pub(super) fn spawn_infestation(&mut self, pos: BlockPos, state: BlockState) {
        if blocks::name(state).is_none_or(|n| !n.starts_with("minecraft:infested_"))
            || !self.rule(composter_world::gamerules::Rule::BlockDrops)
        {
            return;
        }
        let Some(kind) = composter_data::entities::id("minecraft:silverfish") else {
            return;
        };
        let at = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y),
            z: f64::from(pos.z) + 0.5,
        };
        if let Some(id) = self.spawn_mob(kind, at)
            && let Some(m) = self.mobs.get_mut(&id)
        {
            m.rotation = Default::default();
        }
    }
}
