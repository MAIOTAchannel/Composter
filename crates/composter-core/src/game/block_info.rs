//! The static facts of a block that `org.bukkit.block.BlockType` reports (`isSolid`, `isOccluding`, `getHardness`,
//! `getBlastResistance`, `getSlipperiness`, `isBurnable`, `isFlammable`, `hasGravity`, `isInteractable`), read through
//! `CoreApi::ext_op` as `block_info <name>`. Every value comes from the tables the game itself uses (block data,
//! fire odds, falling blocks); the friction of the few slippery blocks and the list of blocks a player can use are
//! the vanilla constants.

use composter_data::blocks;

use composter_data::items;

use super::{composter, falling, fire};

/// `Block.getFriction` of the blocks that differ from the default 0.6.
fn slipperiness(name: &str) -> f32 {
    match name {
        "minecraft:ice" | "minecraft:packed_ice" | "minecraft:frosted_ice" => 0.98,
        "minecraft:blue_ice" => 0.989,
        "minecraft:slime_block" => 0.8,
        _ => 0.6,
    }
}

/// Blocks with a `use` action (`BlockBehaviour.useWithoutItem`/`useItemOn` overridden).
fn interactable(name: &str) -> bool {
    let n = name.strip_prefix("minecraft:").unwrap_or(name);
    const SUFFIXES: [&str; 18] = [
        "_door", "_trapdoor", "_button", "_fence_gate", "_bed", "_shulker_box", "_sign", "_candle", "_candle_cake",
        "_anvil", "_head", "_skull", "_chest", "_bookshelf", "_copper_golem_statue", "_shelf", "_hanging_sign", "_wall_sign",
    ];
    const NAMES: [&str; 40] = [
        "chest", "trapped_chest", "ender_chest", "barrel", "furnace", "blast_furnace", "smoker", "hopper", "dropper",
        "dispenser", "crafting_table", "enchanting_table", "brewing_stand", "beacon", "anvil", "grindstone", "stonecutter",
        "loom", "cartography_table", "smithing_table", "fletching_table", "lectern", "lever", "repeater", "comparator",
        "daylight_detector", "note_block", "jukebox", "bell", "composter", "cake", "respawn_anchor", "cauldron",
        "water_cauldron", "lava_cauldron", "powder_snow_cauldron", "command_block", "chain_command_block",
        "repeating_command_block", "crafter",
    ];
    NAMES.contains(&n) || SUFFIXES.iter().any(|s| n.ends_with(s) && n != "iron_door" && n != "iron_trapdoor")
}

/// `[solid, occluding, hardness, blast resistance, slipperiness, flammable, burnable, gravity, interactable]`, or
/// `None` for a name that is no block.
pub(super) fn block_info(name: &str) -> Option<Vec<String>> {
    let full = if name.contains(':') { name.to_owned() } else { format!("minecraft:{name}") };
    let state = blocks::default_state(&full)?;
    let flag = |b: bool| u8::from(b).to_string();
    let (ignite, burn) = fire::flammability(state);
    Some(vec![
        flag(blocks::is_solid(state)),
        flag(blocks::is_solid_render(state)),
        blocks::destroy_time(state).to_string(),
        blocks::explosion_resistance(state).to_string(),
        slipperiness(&full).to_string(),
        flag(ignite > 0 || burn > 0),
        flag(ignite > 0),
        flag(falling::kind_of(state).is_some() || full == "minecraft:pointed_dripstone"),
        // iron doors and trapdoors cannot be opened by hand
        flag(interactable(&full)),
    ])
}

/// `[edible, record, fuel, compost chance percent (0 when not compostable), remainder item name ("" for none)]` of an
/// item (`ItemType.isEdible`, `isRecord`, `isFuel`, `getCompostChance`, `getCraftingRemainingItem`).
pub(super) fn item_info(name: &str) -> Option<Vec<String>> {
    let full = if name.contains(':') { name.to_owned() } else { format!("minecraft:{name}") };
    let id = items::id(&full)?;
    let flag = |b: bool| u8::from(b).to_string();
    Some(vec![
        flag(items::food(id).is_some()),
        flag(full.starts_with("minecraft:music_disc_")),
        flag(items::fuel_ticks(id) > 0),
        composter::compost_chance(id).unwrap_or(0).to_string(),
        items::use_remainder(id).and_then(items::name).unwrap_or("").to_owned(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str) -> Vec<String> {
        block_info(name).unwrap_or_else(|| panic!("{name} is a block"))
    }

    #[test]
    fn stone_is_a_hard_solid_occluding_block() {
        let v = info("stone");
        assert_eq!(&v[..2], ["1", "1"]);
        assert_eq!(v[2], "1.5");
        assert_eq!(v[3], "6");
        assert_eq!(&v[5..], ["0", "0", "0", "0"]);
    }

    #[test]
    fn wood_burns_sand_falls_and_doors_are_used() {
        assert_eq!(info("oak_planks")[6], "1");
        assert_eq!(info("minecraft:sand")[7], "1");
        assert_eq!(info("oak_door")[8], "1");
        assert_eq!(info("iron_door")[8], "0");
        assert_eq!(info("blue_ice")[4], "0.989");
        assert_eq!(info("glass")[1], "0");
        assert_eq!(info("air")[0], "0");
    }

    #[test]
    fn unknown_names_are_refused() {
        assert!(block_info("not_a_block").is_none());
        assert!(item_info("not_an_item").is_none());
    }

    #[test]
    fn items_report_food_fuel_compost_and_discs() {
        assert_eq!(item_info("bread").unwrap()[0], "1");
        assert_eq!(item_info("coal").unwrap()[2], "1");
        assert_eq!(item_info("wheat").unwrap()[3], "65");
        assert_eq!(item_info("music_disc_cat").unwrap()[1], "1");
        assert_eq!(item_info("stone").unwrap()[..4], ["0", "0", "0", "0"]);
        assert_eq!(item_info("mushroom_stew").unwrap()[4], "minecraft:bowl");
    }
}
