//! Using an empty hand on a block, and removing the other half of double blocks.

use composter_data::{blocks, items};
use composter_world::{BlockPos, BlockState, Face};

use crate::util::{
    ALL_FACES, face_from_yaw, face_name, face_prop, flag, get, has_tag, is_a, name, offset,
    opposite, prop, same_block, with_bool, with_face,
};
use crate::{BlockView, Interaction, UseContext};

/// Wood family of a block name, which selects its sound events.
fn family(n: &str) -> &'static str {
    let n = n.trim_start_matches("minecraft:");
    if n.contains("copper") {
        "copper"
    } else if n.starts_with("cherry") {
        "cherry"
    } else if n.starts_with("bamboo") {
        "bamboo"
    } else if n.starts_with("crimson") || n.starts_with("warped") {
        "nether"
    } else if n.contains("iron") || n.contains("gold") {
        "iron"
    } else {
        "wood"
    }
}

fn door_sound(n: &str, open: bool) -> &'static str {
    let (o, c) = match family(n) {
        "copper" => ("block.copper_door.open", "block.copper_door.close"),
        "cherry" => (
            "block.cherry_wood_door.open",
            "block.cherry_wood_door.close",
        ),
        "bamboo" => (
            "block.bamboo_wood_door.open",
            "block.bamboo_wood_door.close",
        ),
        "nether" => (
            "block.nether_wood_door.open",
            "block.nether_wood_door.close",
        ),
        "iron" => ("block.iron_door.open", "block.iron_door.close"),
        _ => ("block.wooden_door.open", "block.wooden_door.close"),
    };
    if open { o } else { c }
}

fn trapdoor_sound(n: &str, open: bool) -> &'static str {
    let (o, c) = match family(n) {
        "copper" => ("block.copper_trapdoor.open", "block.copper_trapdoor.close"),
        "cherry" => (
            "block.cherry_wood_trapdoor.open",
            "block.cherry_wood_trapdoor.close",
        ),
        "bamboo" => (
            "block.bamboo_wood_trapdoor.open",
            "block.bamboo_wood_trapdoor.close",
        ),
        "nether" => (
            "block.nether_wood_trapdoor.open",
            "block.nether_wood_trapdoor.close",
        ),
        "iron" => ("block.iron_trapdoor.open", "block.iron_trapdoor.close"),
        _ => ("block.wooden_trapdoor.open", "block.wooden_trapdoor.close"),
    };
    if open { o } else { c }
}

fn gate_sound(n: &str, open: bool) -> &'static str {
    let (o, c) = match family(n) {
        "cherry" => (
            "block.cherry_wood_fence_gate.open",
            "block.cherry_wood_fence_gate.close",
        ),
        "bamboo" => (
            "block.bamboo_wood_fence_gate.open",
            "block.bamboo_wood_fence_gate.close",
        ),
        "nether" => (
            "block.nether_wood_fence_gate.open",
            "block.nether_wood_fence_gate.close",
        ),
        _ => ("block.fence_gate.open", "block.fence_gate.close"),
    };
    if open { o } else { c }
}

/// Doors and trapdoors of the iron set require an external trigger.
fn opens_by_hand(s: BlockState) -> bool {
    !matches!(name(s), "minecraft:iron_door" | "minecraft:iron_trapdoor")
}

pub(crate) fn openable_sound(s: BlockState, open: bool) -> Option<&'static str> {
    let n = name(s);
    if is_a(s, "DoorBlock") {
        Some(door_sound(n, open))
    } else if is_a(s, "TrapDoorBlock") {
        Some(trapdoor_sound(n, open))
    } else if is_a(s, "FenceGateBlock") {
        Some(gate_sound(n, open))
    } else {
        None
    }
}

pub(crate) fn stone_button(s: BlockState) -> bool {
    matches!(
        name(s),
        "minecraft:stone_button" | "minecraft:polished_blackstone_button"
    )
}

pub(crate) fn button_sound(s: BlockState, pressed: bool) -> &'static str {
    let (on, off) = match family(name(s)) {
        "cherry" => (
            "block.cherry_wood_button.click_on",
            "block.cherry_wood_button.click_off",
        ),
        "bamboo" => (
            "block.bamboo_wood_button.click_on",
            "block.bamboo_wood_button.click_off",
        ),
        "nether" => (
            "block.nether_wood_button.click_on",
            "block.nether_wood_button.click_off",
        ),
        _ if stone_button(s) => (
            "block.stone_button.click_on",
            "block.stone_button.click_off",
        ),
        _ => (
            "block.wooden_button.click_on",
            "block.wooden_button.click_off",
        ),
    };
    if pressed { on } else { off }
}

pub(crate) fn interaction(
    view: &dyn BlockView,
    pos: BlockPos,
    ctx: &UseContext,
) -> Option<Interaction> {
    let s = view.block(pos)?;
    let setting = match name(s) {
        "minecraft:note_block" => {
            let note = (crate::util::int_prop(s, "note").unwrap_or(0) + 1) % 25;
            Some((crate::util::with(s, &[("note", &note.to_string())]), None))
        }
        "minecraft:redstone_wire" => crate::redstone::toggle_wire(view, pos, s).map(|s| (s, None)),
        "minecraft:repeater" => {
            let delay = crate::util::int_prop(s, "delay").unwrap_or(1) % 4 + 1;
            Some((crate::util::with(s, &[("delay", &delay.to_string())]), None))
        }
        "minecraft:comparator" => {
            let mode = if prop(s, "mode") == Some("compare") {
                "subtract"
            } else {
                "compare"
            };
            Some((
                crate::util::with(s, &[("mode", mode)]),
                Some("block.comparator.click"),
            ))
        }
        _ => None,
    };
    if let Some((new, sound)) = setting {
        return Some(Interaction::Changes {
            changes: vec![(pos, new)],
            sound,
        });
    }
    if is_a(s, "DoorBlock") {
        if !opens_by_hand(s) {
            return None;
        }
        let open = !flag(s, "open");
        let mut changes = vec![(pos, with_bool(s, "open", open))];
        let other_pos = offset(
            pos,
            if prop(s, "half") == Some("lower") {
                Face::Up
            } else {
                Face::Down
            },
        );
        let other = get(view, other_pos);
        if is_a(other, "DoorBlock") && prop(other, "half") != prop(s, "half") {
            changes.push((other_pos, with_bool(other, "open", open)));
        }
        return Some(Interaction::Changes {
            changes,
            sound: Some(door_sound(name(s), open)),
        });
    }
    if is_a(s, "TrapDoorBlock") {
        if !opens_by_hand(s) {
            return None;
        }
        let open = !flag(s, "open");
        return Some(Interaction::Changes {
            changes: vec![(pos, with_bool(s, "open", open))],
            sound: Some(trapdoor_sound(name(s), open)),
        });
    }
    if is_a(s, "FenceGateBlock") {
        let (new, open) = if flag(s, "open") {
            (with_bool(s, "open", false), false)
        } else {
            let dir = face_from_yaw(f64::from(ctx.player_rotation.yaw));
            let mut n = with_bool(s, "open", true);
            if face_prop(s, "facing") == Some(opposite(dir)) {
                n = with_face(n, "facing", dir);
            }
            (n, true)
        };
        return Some(Interaction::Changes {
            changes: vec![(pos, new)],
            sound: Some(gate_sound(name(s), open)),
        });
    }
    if is_a(s, "LeverBlock") {
        return Some(Interaction::Changes {
            changes: vec![(pos, with_bool(s, "powered", !flag(s, "powered")))],
            sound: Some("block.lever.click"),
        });
    }
    if is_a(s, "ButtonBlock") {
        return Some(if flag(s, "powered") {
            Interaction::Nothing
        } else {
            Interaction::Changes {
                changes: vec![(pos, with_bool(s, "powered", true))],
                sound: Some(button_sound(s, true)),
            }
        });
    }
    if is_a(s, "ChestBlock") {
        let above = get(view, offset(pos, Face::Up));
        return Some(if blocks::is_solid_full_cube(above) {
            Interaction::Nothing
        } else {
            Interaction::OpenContainer
        });
    }
    if is_a(s, "BarrelBlock") {
        return Some(Interaction::OpenContainer);
    }
    if is_a(s, "AbstractFurnaceBlock")
        || is_a(s, "BrewingStandBlock")
        || is_a(s, "ShulkerBoxBlock")
        || is_a(s, "HopperBlock")
        || is_a(s, "DispenserBlock")
        || is_a(s, "CrafterBlock")
    {
        return Some(Interaction::OpenContainer);
    }
    // The smithing table is a `CraftingTableBlock` in the game's class tree: ask first.
    if is_a(s, "StonecutterBlock") {
        return Some(Interaction::OpenStonecutter);
    }
    if is_a(s, "LoomBlock") {
        return Some(Interaction::OpenLoom);
    }
    if is_a(s, "CartographyTableBlock") {
        return Some(Interaction::OpenCartographyTable);
    }
    if is_a(s, "SmithingTableBlock") {
        return Some(Interaction::OpenSmithingTable);
    }
    if is_a(s, "CraftingTableBlock") {
        return Some(Interaction::OpenCraftingTable);
    }
    if is_a(s, "EnchantingTableBlock") {
        return Some(Interaction::OpenEnchantingTable);
    }
    if is_a(s, "AnvilBlock") {
        return Some(Interaction::OpenAnvil);
    }
    if is_a(s, "GrindstoneBlock") {
        return Some(Interaction::OpenGrindstone);
    }
    None
}

fn pot_contents_name(pot: &str) -> Option<String> {
    let contents = pot.strip_prefix("minecraft:potted_")?;
    Some(format!(
        "minecraft:{}",
        match contents {
            "azalea_bush" => "azalea",
            "flowering_azalea_bush" => "flowering_azalea",
            _ => contents,
        }
    ))
}

pub(crate) fn flower_pot_contents(s: BlockState) -> Option<u32> {
    items::id(&pot_contents_name(name(s))?)
}

pub(crate) fn potted_plant(item: u32) -> Option<BlockState> {
    let block = items::block_item(item)?;
    let plant = blocks::block_name(block.block)?;
    let plant = plant.strip_prefix("minecraft:")?;
    let suffix = match plant {
        "azalea" => "azalea_bush",
        "flowering_azalea" => "flowering_azalea_bush",
        _ => plant,
    };
    blocks::default_state(&format!("minecraft:potted_{suffix}"))
}

pub(crate) fn next_statue_pose(s: BlockState) -> Option<BlockState> {
    if !is_a(s, "CopperGolemStatueBlock") {
        return None;
    }
    let next = match prop(s, "copper_golem_pose")? {
        "standing" => "sitting",
        "sitting" => "running",
        "running" => "star",
        _ => "standing",
    };
    Some(crate::util::with(s, &[("copper_golem_pose", next)]))
}

pub(crate) fn ignition(view: &dyn BlockView, ctx: &UseContext) -> Option<(BlockPos, BlockState)> {
    let clicked = view.block(ctx.clicked)?;
    if (is_a(clicked, "CampfireBlock") || is_a(clicked, "AbstractCandleBlock"))
        && prop(clicked, "lit") == Some("false")
        && !flag(clicked, "waterlogged")
    {
        return Some((ctx.clicked, with_bool(clicked, "lit", true)));
    }
    let pos = offset(ctx.clicked, ctx.face);
    view.block(pos)?.is_air().then_some(())?;
    let below = get(view, offset(pos, Face::Down));
    if has_tag(below, "soul_fire_base_blocks") {
        return Some((pos, blocks::default_state("minecraft:soul_fire")?));
    }
    let fire = blocks::default_state("minecraft:fire")?;
    Some((pos, fire_shape(view, pos, fire)?))
}

fn flammable(s: BlockState) -> bool {
    !flag(s, "waterlogged") && crate::placement_facts::flammable(s)
}

/// `BaseFireBlock.getState`: soul fire on the soul fire base blocks, otherwise fire with the
/// side faces of an unsupported fire attached to the flammable neighbours.
pub(crate) fn fire_state(view: &dyn BlockView, pos: BlockPos) -> Option<BlockState> {
    view.block(pos)?;
    let below = get(view, offset(pos, Face::Down));
    if has_tag(below, "soul_fire_base_blocks") {
        return blocks::default_state("minecraft:soul_fire");
    }
    let fire = blocks::default_state("minecraft:fire")?;
    Some(fire_shape(view, pos, fire).unwrap_or(fire))
}

pub(crate) fn fire_shape(
    view: &dyn BlockView,
    pos: BlockPos,
    mut s: BlockState,
) -> Option<BlockState> {
    use crate::support::{Support, sturdy};
    let below = get(view, offset(pos, Face::Down));
    let on_ground = flammable(below) || sturdy(below, Face::Up, Support::Full);
    let mut has_fuel = on_ground;
    for direction in ALL_FACES {
        if direction == Face::Down {
            continue;
        }
        let supported = !on_ground && flammable(get(view, offset(pos, direction)));
        s = with_bool(s, face_name(direction), supported);
        has_fuel |= supported;
    }
    has_fuel.then_some(s)
}

/// True when vanilla's `useWithoutItem` of this block consumes the click (opens a screen,
/// toggles, sleeps ...), so that holding a block item and clicking it does not place the
/// block. [`crate::interaction`] implements only a subset of these. Cakes are not listed: the
/// core eats from them for a player who can, and otherwise the click goes on to the item.
pub(crate) fn is_interactive(s: BlockState) -> bool {
    if (is_a(s, "DoorBlock") || is_a(s, "TrapDoorBlock")) && !opens_by_hand(s) {
        return false;
    }
    [
        "AbstractBedBlock",
        "BedBlock",
        "AbstractFurnaceBlock",
        "AnvilBlock",
        "BarrelBlock",
        "BeaconBlock",
        "BellBlock",
        "BrewingStandBlock",
        "ButtonBlock",
        "CartographyTableBlock",
        "ChestBlock",
        "ChiseledBookShelfBlock",
        "CommandBlock",
        "ComparatorBlock",
        "ComposterBlock",
        "CrafterBlock",
        "CraftingTableBlock",
        "DaylightDetectorBlock",
        "DecoratedPotBlock",
        "DispenserBlock",
        "DoorBlock",
        "DragonEggBlock",
        "EnchantingTableBlock",
        "EnderChestBlock",
        "FenceGateBlock",
        "FlowerPotBlock",
        "GrindstoneBlock",
        "HopperBlock",
        "JigsawBlock",
        "JukeboxBlock",
        "LecternBlock",
        "LeverBlock",
        "LoomBlock",
        "NoteBlock",
        "RepeaterBlock",
        "RespawnAnchorBlock",
        "ShulkerBoxBlock",
        "SmithingTableBlock",
        "StonecutterBlock",
        "StructureBlock",
        "TrapDoorBlock",
    ]
    .iter()
    .any(|c| is_a(s, c))
}

/// The other half of a door, bed or tall plant that disappears with `old` at `pos`.
pub(crate) fn on_removed(
    view: &dyn BlockView,
    pos: BlockPos,
    old: BlockState,
) -> Vec<(BlockPos, BlockState)> {
    let partner = if is_a(old, "PistonBaseBlock") || name(old) == "minecraft:piston_head" {
        crate::piston::partner(view, pos, old)
    } else if is_a(old, "DoorBlock") || is_a(old, "DoublePlantBlock") {
        let dir = if prop(old, "half") == Some("lower") {
            Face::Up
        } else {
            Face::Down
        };
        let p = offset(pos, dir);
        let n = get(view, p);
        let ok = same_block(n, old) && prop(n, "half") != prop(old, "half");
        ok.then_some(p)
    } else if is_a(old, "BedBlock") || is_a(old, "AbstractBedBlock") {
        match (prop(old, "part"), face_prop(old, "facing")) {
            (Some(part), Some(f)) => {
                let dir = if part == "foot" { f } else { opposite(f) };
                let p = offset(pos, dir);
                let n = get(view, p);
                (same_block(n, old) && prop(n, "part") != Some(part)).then_some(p)
            }
            _ => None,
        }
    } else {
        None
    };
    partner.map(|p| (p, BlockState::AIR)).into_iter().collect()
}
