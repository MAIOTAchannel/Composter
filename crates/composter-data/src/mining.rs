//! Block breaking speed, following vanilla:
//!
//! - `BlockBehaviour.getDestroyProgress`: `speed / hardness / (30 if the correct tool for
//!   drops else 100)` per tick, `0` for unbreakable blocks;
//! - `Player.getDestroySpeed`: the held item's speed (tool component, else `1`), plus the
//!   `mining_efficiency` attribute when the speed is above `1` (efficiency enchantment:
//!   `level² + 1`), times haste `1 + 0.2 * level`, times mining fatigue `0.3^level`, times
//!   the `submerged_mining_speed` attribute when the eyes are in water (`0.2`, or `1.0`
//!   with aqua affinity), divided by `5` when not on the ground;
//! - `Player.hasCorrectToolForDrops`: `!requires_correct_tool || tool rule says correct`.

use composter_world::BlockState;

/// Player state that influences mining speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MiningContext {
    pub on_ground: bool,
    /// The player's eyes are inside water.
    pub in_water: bool,
    /// Level of the efficiency enchantment on the held item (`0` none).
    pub efficiency: u8,
    /// Level of the haste effect (`amplifier + 1`, `0` none).
    pub haste: u8,
    /// Level of the mining fatigue effect (`amplifier + 1`, `0` none).
    pub mining_fatigue: u8,
    /// An aqua affinity helmet is worn.
    pub aqua_affinity: bool,
}

impl Default for MiningContext {
    /// Standing on the ground, in air, no enchantments or effects.
    fn default() -> Self {
        MiningContext {
            on_ground: true,
            in_water: false,
            efficiency: 0,
            haste: 0,
            mining_fatigue: 0,
            aqua_affinity: false,
        }
    }
}

/// True if the held item counts as the correct tool for `state`'s drops
/// (always true for blocks that do not require a tool). `held` is an item id.
pub fn correct_tool_for_drops(state: BlockState, held: Option<u32>) -> bool {
    if !crate::blocks::requires_correct_tool(state) {
        return true;
    }
    let (Some(block), Some(tool)) = (
        crate::blocks::block_id(state),
        held.and_then(crate::items::tool),
    ) else {
        return false;
    };
    tool.is_correct_for_drops(block)
}

/// Mining speed of the player (`Player.getDestroySpeed`).
pub fn destroy_speed(state: BlockState, held: Option<u32>, ctx: &MiningContext) -> f32 {
    let mut speed = 1.0f32;
    if let (Some(block), Some(tool)) = (
        crate::blocks::block_id(state),
        held.and_then(crate::items::tool),
    ) {
        speed = tool.mining_speed(block);
    }
    if speed > 1.0 {
        let level = f32::from(ctx.efficiency);
        if ctx.efficiency > 0 {
            speed += level * level + 1.0;
        }
    }
    if ctx.haste > 0 {
        speed *= 1.0 + f32::from(ctx.haste) * 0.2;
    }
    if ctx.mining_fatigue > 0 {
        speed *= 0.3f32.powi(i32::from(ctx.mining_fatigue));
    }
    if ctx.in_water {
        speed *= if ctx.aqua_affinity { 1.0 } else { 0.2 };
    }
    if !ctx.on_ground {
        speed /= 5.0;
    }
    speed
}

/// Fraction of the block that is broken per tick (`1.0` or more: instant).
/// `0.0` for unbreakable blocks.
pub fn break_progress_per_tick(state: BlockState, held: Option<u32>, ctx: &MiningContext) -> f32 {
    let hardness = crate::blocks::destroy_time(state);
    if hardness < 0.0 {
        return 0.0;
    }
    let modifier = if correct_tool_for_drops(state, held) {
        30.0
    } else {
        100.0
    };
    destroy_speed(state, held, ctx) / hardness / modifier
}

/// Number of ticks of continuous mining until the block breaks: `None` if it cannot be
/// broken, `Some(0)` if it breaks instantly.
pub fn break_ticks(state: BlockState, held: Option<u32>, ctx: &MiningContext) -> Option<u32> {
    if crate::blocks::destroy_time(state) < 0.0 {
        return None;
    }
    let progress = break_progress_per_tick(state, held, ctx);
    if progress >= 1.0 {
        return Some(0);
    }
    if progress.is_nan() || progress <= 0.0 {
        return None;
    }
    // Smallest n with `progress * n >= 1` in f32, like the vanilla comparison.
    let mut n = (1.0 / f64::from(progress)).ceil() as u64;
    while progress * (n as f32) < 1.0 {
        n += 1;
    }
    while n > 1 && progress * ((n - 1) as f32) >= 1.0 {
        n -= 1;
    }
    u32::try_from(n).ok()
}
