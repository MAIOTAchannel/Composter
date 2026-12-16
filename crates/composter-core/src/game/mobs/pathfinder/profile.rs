//! What the pathfinder needs to know about a mob (`Mob` as seen by `NodeEvaluator`) and about
//! the world (`PathNavigationRegion` / `CollisionGetter`).

use composter_world::BlockState;

use super::path_type::PathType;
use crate::game::phys::Bx;

/// Read access to the blocks around a search.
pub(in crate::game) trait PathLevel {
    /// The block at the cell, `None` when its chunk is not loaded.
    fn state(&self, x: i32, y: i32, z: i32) -> Option<BlockState>;

    /// `CollisionGetter.noCollision` restricted to block collision shapes (`false` = collides).
    fn collides(&self, region: &Bx) -> bool;

    fn min_y(&self) -> i32 {
        composter_world::WORLD_MIN_Y
    }

    /// The highest block y of the dimension.
    fn max_y(&self) -> i32 {
        composter_world::WORLD_MIN_Y + composter_world::WORLD_HEIGHT - 1
    }

    fn sea_level(&self) -> i32 {
        63
    }

    /// `Level.canSeeSky` for the cell.
    fn can_see_sky(&self, _x: i32, _y: i32, _z: i32) -> bool {
        false
    }

    /// `PathNavigation.isClearForMovementBetween`: a collider-only ray (also blocked by fluids
    /// when `fluids` is set) from `from` to `to` hits nothing.
    fn clear_between(&self, _from: [f64; 3], _to: [f64; 3], _fluids: bool) -> bool {
        true
    }
}

/// Which node evaluator and navigation rules a mob uses (`Mob.createNavigation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum NavKind {
    /// `GroundPathNavigation` + `WalkNodeEvaluator`.
    Ground,
    /// `WallClimberNavigation` (spiders): ground rules, plus a straight pull at the target.
    WallClimber,
    /// `WaterBoundPathNavigation` + `SwimNodeEvaluator`; `breaching` is the dolphin variant.
    WaterBound { breaching: bool },
    /// `AmphibiousPathNavigation` + `AmphibiousNodeEvaluator` (axolotl, drowned).
    Amphibious { prefers_shallow: bool },
    /// `FlyingPathNavigation` + `FlyNodeEvaluator`.
    Flying,
}

/// The mob state a search reads. A copy: the evaluators may change maluses for the length of a
/// search without touching the mob.
#[derive(Clone, Debug)]
pub(in crate::game) struct PathMob {
    pub position: [f64; 3],
    pub width: f64,
    pub height: f64,
    pub on_ground: bool,
    /// Body in water (`Entity.isInWater`).
    pub in_water: bool,
    /// Body in water or lava (`Entity.isInLiquid`, also `isInFloatableFluid`).
    pub in_liquid: bool,
    /// `Attributes.STEP_HEIGHT`.
    pub max_up_step: f32,
    /// `Mob.getMaxFallDistance`.
    pub max_fall_distance: i32,
    malus: [f32; PathType::COUNT],
    /// `NodeEvaluator.canPassDoors` / `canOpenDoors` / `canFloat` / `canWalkOverFences`.
    pub can_pass_doors: bool,
    pub can_open_doors: bool,
    pub can_float: bool,
    pub can_walk_over_fences: bool,
}

impl PathMob {
    pub(in crate::game) fn new(position: [f64; 3], width: f64, height: f64) -> Self {
        let mut malus = [0.0; PathType::COUNT];
        for (index, slot) in malus.iter_mut().enumerate() {
            *slot = ALL_TYPES[index].malus();
        }
        PathMob {
            position,
            width,
            height,
            on_ground: true,
            in_water: false,
            in_liquid: false,
            max_up_step: 0.6,
            max_fall_distance: 3,
            malus,
            can_pass_doors: true,
            can_open_doors: false,
            can_float: false,
            can_walk_over_fences: false,
        }
    }

    /// `Mob.getPathfindingMalus`.
    pub(in crate::game) fn malus(&self, ty: PathType) -> f32 {
        self.malus[ty.index()]
    }

    /// `Mob.setPathfindingMalus`.
    pub(in crate::game) fn set_malus(&mut self, ty: PathType, cost: f32) {
        self.malus[ty.index()] = cost;
    }

    pub(in crate::game) fn block_pos(&self) -> [i32; 3] {
        [
            self.position[0].floor() as i32,
            self.position[1].floor() as i32,
            self.position[2].floor() as i32,
        ]
    }

    pub(in crate::game) fn bbox(&self) -> Bx {
        let half = self.width / 2.0;
        Bx {
            min: [
                self.position[0] - half,
                self.position[1],
                self.position[2] - half,
            ],
            max: [
                self.position[0] + half,
                self.position[1] + self.height,
                self.position[2] + half,
            ],
        }
    }
}

const ALL_TYPES: [PathType; PathType::COUNT] = [
    PathType::Blocked,
    PathType::Open,
    PathType::Walkable,
    PathType::WalkableDoor,
    PathType::Trapdoor,
    PathType::PowderSnow,
    PathType::OnTopOfPowderSnow,
    PathType::Fence,
    PathType::Lava,
    PathType::Water,
    PathType::WaterBorder,
    PathType::Rail,
    PathType::UnpassableRail,
    PathType::FireInNeighbor,
    PathType::Fire,
    PathType::DamagingInNeighbor,
    PathType::Damaging,
    PathType::DoorOpen,
    PathType::DoorWoodClosed,
    PathType::DoorIronClosed,
    PathType::Breach,
    PathType::Leaves,
    PathType::StickyHoney,
    PathType::Cocoa,
    PathType::DamageCautious,
    PathType::OnTopOfTrapdoor,
    PathType::BigMobsCloseToDanger,
];

/// Per-species navigation setup: the navigation kind, the `setPathfindingMalus` calls of the
/// constructor and the `PathNavigation.setCan...` flags.
#[derive(Clone, Debug)]
pub(in crate::game) struct NavProfile {
    pub kind: NavKind,
    pub maluses: &'static [(PathType, f32)],
    pub can_open_doors: bool,
    pub can_pass_doors: bool,
    pub can_float: bool,
    pub can_walk_over_fences: bool,
    pub avoid_sun: bool,
    /// `FOLLOW_RANGE` attribute.
    pub follow_range: f32,
    /// `PathNavigation.setRequiredPathLength`, when the species calls it.
    pub required_path_length: Option<f32>,
    /// The warden's `PathFinder.distance` override (`distanceToXZ`).
    pub horizontal_distance: bool,
    pub max_up_step: f32,
}

impl NavProfile {
    pub(in crate::game) const fn ground() -> Self {
        NavProfile {
            kind: NavKind::Ground,
            maluses: &[],
            can_open_doors: false,
            can_pass_doors: true,
            can_float: false,
            can_walk_over_fences: false,
            avoid_sun: false,
            follow_range: 16.0,
            required_path_length: None,
            horizontal_distance: false,
            max_up_step: 0.6,
        }
    }
}
