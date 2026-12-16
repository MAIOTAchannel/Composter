//! A port of the vanilla pathfinder (`net.minecraft.world.level.pathfinder`) and of the
//! navigation and move controls (`net.minecraft.world.entity.ai.navigation` / `.control`).
//!
//! The pieces mirror the reference classes one to one:
//!
//! * [`path_type`]: `PathType`, `PathComputationType`, `getPathTypeFromState`, `isPathfindable`;
//! * [`node`]: `Node`, `Target`, `BinaryHeap`, `Path`;
//! * [`evaluator`]: `WalkNodeEvaluator`, `AmphibiousNodeEvaluator`, `SwimNodeEvaluator`,
//!   `FlyNodeEvaluator`;
//! * [`finder`]: `PathFinder` (A* with the 1.5 heuristic fudge and `maxVisitedNodes`);
//! * [`navigation`]: `PathNavigation` and its ground, water-bound, amphibious, flying and
//!   wall-climber variants (path following, stuck detection, recomputation);
//! * [`control`]: `MoveControl`, `FlyingMoveControl`, `SmoothSwimmingMoveControl`;
//! * [`profiles`]: the per-species `setPathfindingMalus` calls, navigation kinds and attributes.
//!
//! The Game-facing API (steering a mob towards a goal) lives in `super::pathing`.

// The port keeps the reference classes' full surface (strafing, accessors, ...) even where no
// mob AI calls it yet.
#![allow(dead_code)]

pub(in crate::game) mod control;
pub(in crate::game) mod evaluator;
pub(in crate::game) mod finder;
pub(in crate::game) mod navigation;
pub(in crate::game) mod node;
pub(in crate::game) mod path_type;
pub(in crate::game) mod profile;
pub(in crate::game) mod profiles;

#[cfg(test)]
mod tests;
