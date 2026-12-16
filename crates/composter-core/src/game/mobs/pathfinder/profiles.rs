//! Per-species navigation setup: which navigation and move control a mob has
//! (`createNavigation`, `moveControl`), its `setPathfindingMalus` calls and `PathNavigation`
//! flags, and its `FOLLOW_RANGE` / `STEP_HEIGHT` attributes.

use super::control::MoveKind;
use super::path_type::PathType as T;
use super::profile::{NavKind, NavProfile};

/// `Animal` constructor: `FIRE_IN_NEIGHBOR` 16, `FIRE` -1.
const ANIMAL: &[(T, f32)] = &[(T::FireInNeighbor, 16.0), (T::Fire, -1.0)];
const ANIMAL_WATER: &[(T, f32)] = &[(T::FireInNeighbor, 16.0), (T::Fire, -1.0), (T::Water, 0.0)];
const ANIMAL_POWDER: &[(T, f32)] = &[
    (T::FireInNeighbor, 16.0),
    (T::Fire, -1.0),
    (T::PowderSnow, -1.0),
    (T::OnTopOfPowderSnow, -1.0),
];
const FOX: &[(T, f32)] = &[
    (T::FireInNeighbor, 16.0),
    (T::Fire, -1.0),
    (T::DamagingInNeighbor, 0.0),
    (T::Damaging, 0.0),
];
const FROG: &[(T, f32)] = &[
    (T::FireInNeighbor, 16.0),
    (T::Fire, -1.0),
    (T::Water, 4.0),
    (T::Trapdoor, -1.0),
];
const TURTLE: &[(T, f32)] = &[
    (T::FireInNeighbor, 16.0),
    (T::Fire, -1.0),
    (T::Water, 0.0),
    (T::DoorIronClosed, -1.0),
    (T::DoorWoodClosed, -1.0),
    (T::DoorOpen, -1.0),
];
const SNIFFER: &[(T, f32)] = &[
    (T::FireInNeighbor, 16.0),
    (T::Fire, -1.0),
    (T::Water, -1.0),
    (T::OnTopOfPowderSnow, -1.0),
    (T::DamageCautious, -1.0),
];
const COPPER_GOLEM: &[(T, f32)] = &[
    (T::FireInNeighbor, 16.0),
    (T::DamagingInNeighbor, 16.0),
    (T::Fire, -1.0),
];
const VILLAGER: &[(T, f32)] = &[(T::FireInNeighbor, 16.0), (T::Fire, -1.0)];
const PIGLIN: &[(T, f32)] = &[(T::FireInNeighbor, 16.0), (T::Fire, -1.0)];
const BEE: &[(T, f32)] = &[
    (T::FireInNeighbor, 16.0),
    (T::Fire, -1.0),
    (T::Water, -1.0),
    (T::WaterBorder, 16.0),
    (T::Cocoa, -1.0),
    (T::Fence, -1.0),
];
const PARROT: &[(T, f32)] = &[
    (T::FireInNeighbor, -1.0),
    (T::Fire, -1.0),
    (T::Cocoa, -1.0),
];
const BLAZE: &[(T, f32)] = &[
    (T::Water, -1.0),
    (T::Lava, 8.0),
    (T::FireInNeighbor, 0.0),
    (T::Fire, 0.0),
];
const ENDERMAN: &[(T, f32)] = &[(T::Water, -1.0)];
const WATER_MOB: &[(T, f32)] = &[(T::Water, 0.0)];
const WARDEN: &[(T, f32)] = &[
    (T::UnpassableRail, 0.0),
    (T::Damaging, 8.0),
    (T::PowderSnow, 8.0),
    (T::Lava, 8.0),
    (T::Fire, 0.0),
    (T::FireInNeighbor, 0.0),
];
const RAVAGER: &[(T, f32)] = &[(T::Leaves, 0.0)];
const LAVA_WALKER: &[(T, f32)] = &[(T::Lava, 8.0)];
const WITHER_SKELETON: &[(T, f32)] = &[(T::Lava, 8.0)];
const CREAKING: &[(T, f32)] = &[
    (T::Damaging, 8.0),
    (T::PowderSnow, 8.0),
    (T::Lava, 8.0),
    (T::Fire, 0.0),
    (T::FireInNeighbor, 0.0),
];
const BREEZE: &[(T, f32)] = &[(T::OnTopOfTrapdoor, -1.0), (T::Fire, -1.0)];

fn base() -> NavProfile {
    NavProfile::ground()
}

/// `createNavigation` and the constructor setup of the species `name`.
pub(in crate::game) fn nav_profile(name: &str) -> NavProfile {
    let mut p = base();
    match name {
        // `Zombie`: follow range 35; the existing zombies pass wooden doors.
        "minecraft:zombie" | "minecraft:husk" | "minecraft:zombie_villager" => {
            p.follow_range = 35.0;
            p.can_open_doors = true;
        }
        "minecraft:drowned" => {
            p.follow_range = 35.0;
            p.maluses = WATER_MOB;
            p.can_open_doors = true;
            p.kind = NavKind::Amphibious {
                prefers_shallow: false,
            };
        }
        "minecraft:zombified_piglin" => {
            p.follow_range = 35.0;
            p.maluses = LAVA_WALKER;
            p.can_open_doors = true;
        }
        "minecraft:spider" | "minecraft:cave_spider" => p.kind = NavKind::WallClimber,
        "minecraft:wither_skeleton" => p.maluses = WITHER_SKELETON,
        "minecraft:enderman" => {
            p.follow_range = 64.0;
            p.maluses = ENDERMAN;
        }
        "minecraft:blaze" => {
            p.follow_range = 48.0;
            p.maluses = BLAZE;
        }
        "minecraft:piglin" => {
            p.maluses = PIGLIN;
            p.can_open_doors = true;
        }
        "minecraft:piglin_brute" => {
            p.follow_range = 12.0;
            p.maluses = PIGLIN;
            p.can_open_doors = true;
        }
        "minecraft:villager" => {
            p.follow_range = 48.0;
            p.maluses = VILLAGER;
            p.can_open_doors = true;
            p.can_float = true;
            p.required_path_length = Some(48.0);
        }
        "minecraft:wandering_trader" => {
            p.maluses = VILLAGER;
            p.can_open_doors = true;
            p.can_float = true;
            p.required_path_length = Some(48.0);
        }
        "minecraft:vindicator" => {
            p.follow_range = 12.0;
            p.can_open_doors = true;
        }
        "minecraft:evoker" => p.follow_range = 12.0,
        "minecraft:illusioner" => p.follow_range = 18.0,
        "minecraft:pillager" => p.follow_range = 32.0,
        "minecraft:ravager" => {
            p.follow_range = 32.0;
            p.maluses = RAVAGER;
        }
        "minecraft:warden" => {
            p.follow_range = 24.0;
            p.maluses = WARDEN;
            p.can_float = true;
            p.horizontal_distance = true;
        }
        "minecraft:creaking" => {
            p.follow_range = 32.0;
            p.maluses = CREAKING;
        }
        "minecraft:breeze" => {
            p.follow_range = 24.0;
            p.maluses = BREEZE;
        }
        "minecraft:wolf" => p.maluses = ANIMAL_POWDER,
        "minecraft:goat" => {
            p.maluses = ANIMAL_POWDER;
            p.can_float = true;
        }
        "minecraft:fox" => {
            p.follow_range = 32.0;
            p.maluses = FOX;
            p.required_path_length = Some(32.0);
        }
        "minecraft:llama" | "minecraft:trader_llama" => {
            p.maluses = ANIMAL;
            p.required_path_length = Some(40.0);
        }
        "minecraft:horse" | "minecraft:donkey" | "minecraft:mule" | "minecraft:skeleton_horse"
        | "minecraft:zombie_horse" | "minecraft:camel" => {
            p.maluses = ANIMAL;
            p.max_up_step = 1.0;
        }
        "minecraft:polar_bear" => {
            p.follow_range = 20.0;
            p.maluses = ANIMAL;
        }
        "minecraft:frog" => {
            p.maluses = FROG;
            p.can_float = true;
        }
        "minecraft:turtle" => p.maluses = TURTLE,
        "minecraft:sniffer" => {
            p.maluses = SNIFFER;
            p.can_float = true;
        }
        "minecraft:armadillo" => {
            p.maluses = ANIMAL;
            p.can_float = true;
        }
        "minecraft:chicken" => p.maluses = ANIMAL_WATER,
        "minecraft:copper_golem" => {
            p.maluses = COPPER_GOLEM;
            p.can_open_doors = true;
            p.required_path_length = Some(48.0);
        }
        "minecraft:slime" | "minecraft:magma_cube" => p.can_float = true,
        // Flying navigation.
        "minecraft:allay" => {
            p.kind = NavKind::Flying;
            p.follow_range = 48.0;
            p.can_float = true;
            p.required_path_length = Some(48.0);
        }
        "minecraft:bee" => {
            p.kind = NavKind::Flying;
            p.follow_range = 48.0;
            p.maluses = BEE;
            p.required_path_length = Some(48.0);
        }
        "minecraft:parrot" => {
            p.kind = NavKind::Flying;
            p.maluses = PARROT;
            p.can_float = true;
        }
        "minecraft:wither" => {
            p.kind = NavKind::Flying;
            p.follow_range = 40.0;
            p.can_float = true;
        }
        "minecraft:happy_ghast" => {
            p.kind = NavKind::Flying;
            p.can_float = true;
            p.required_path_length = Some(48.0);
        }
        // Water-bound navigation.
        "minecraft:cod" | "minecraft:salmon" | "minecraft:pufferfish"
        | "minecraft:tropical_fish" | "minecraft:tadpole" | "minecraft:guardian"
        | "minecraft:elder_guardian" | "minecraft:nautilus" | "minecraft:zombie_nautilus" => {
            p.kind = NavKind::WaterBound { breaching: false };
            p.maluses = WATER_MOB;
            p.can_pass_doors = false;
        }
        "minecraft:dolphin" => {
            p.kind = NavKind::WaterBound { breaching: true };
            p.maluses = WATER_MOB;
            p.can_pass_doors = false;
        }
        "minecraft:axolotl" => {
            p.kind = NavKind::Amphibious {
                prefers_shallow: false,
            };
            p.maluses = ANIMAL_WATER;
        }
        other => {
            // Every other land animal (`Animal` constructor).
            if super::super::species::category_of(other)
                == Some(composter_data::spawns::Category::Creature)
            {
                p.maluses = ANIMAL;
            }
        }
    }
    p
}

/// The move control class of the species (`Mob.moveControl`).
pub(in crate::game) fn move_kind(name: &str) -> MoveKind {
    match name {
        "minecraft:allay" | "minecraft:bee" => MoveKind::Flying {
            max_turn: 20,
            hovers: true,
        },
        "minecraft:parrot" | "minecraft:wither" => MoveKind::Flying {
            max_turn: 10,
            hovers: false,
        },
        "minecraft:happy_ghast" => MoveKind::Flying {
            max_turn: 180,
            hovers: true,
        },
        "minecraft:dolphin" | "minecraft:frog" | "minecraft:tadpole" => MoveKind::SmoothSwimming {
            max_turn_x: 85,
            max_turn_y: 10,
            in_water_speed: 0.02,
            outside_water_speed: 0.1,
            gravity: true,
        },
        "minecraft:nautilus" | "minecraft:zombie_nautilus" => MoveKind::SmoothSwimming {
            max_turn_x: 85,
            max_turn_y: 10,
            in_water_speed: 0.011,
            outside_water_speed: 0.0,
            gravity: true,
        },
        _ => MoveKind::Ground,
    }
}
