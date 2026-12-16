//! Map colours (`MapColor`): the colour id of every block state (`data/map_colors.bin`, one byte
//! per Java block state id, dumped from the real game code by `xtask/java/MapColors.java`) and
//! the RGB of every colour id.
//!
//! A map pixel is the packed byte `colour id * 4 + brightness id` (`MapColor.getPackedId`).

static STATE_COLORS: &[u8] = include_bytes!("../data/map_colors.bin");

/// `MapColor.NONE`: the colour id of blocks a map sees through.
pub const NONE: u8 = 0;
/// `MapColor.WATER`.
pub const WATER: u8 = 12;

/// `MapColor.Brightness`: the id (low two bits of a pixel) and the RGB scale of each.
pub const BRIGHTNESS_LOW: u8 = 0;
pub const BRIGHTNESS_NORMAL: u8 = 1;
pub const BRIGHTNESS_HIGH: u8 = 2;
pub const BRIGHTNESS_LOWEST: u8 = 3;
const MODIFIER: [u32; 4] = [180, 220, 255, 135];

/// RGB (`MapColor.col`) of colour ids `0..62`; ids 62 and 63 are unused and read as `NONE`.
const RGB: [u32; 62] = [
    0x000000, 0x7FB238, 0xF7E9A3, 0xC7C7C7, 0xFF0000, 0xA0A0FF, 0xA7A7A7, 0x007C00, 0xFFFFFF,
    0xA4A8B8, 0x976D4D, 0x707070, 0x4040FF, 0x8F7748, 0xFFFCF5, 0xD87F33, 0xB24CD8, 0x6699D8,
    0xE5E533, 0x7FCC19, 0xF27FA5, 0x4C4C4C, 0x999999, 0x4C7F99, 0x7F3FB2, 0x334CB2, 0x664C33,
    0x667F33, 0x993333, 0x191919, 0xFAEE4D, 0x5CDBD5, 0x4A80FF, 0x00D93A, 0x815631, 0x700200,
    0xD1B1A1, 0x9F5224, 0x95576C, 0x706C8A, 0xBA8524, 0x677535, 0xA04D4E, 0x392923, 0x876B62,
    0x575C5C, 0x7A4958, 0x4C3E5C, 0x4C3223, 0x4C522A, 0x8E3C2E, 0x251610, 0xBD3031, 0x943F61,
    0x5C191D, 0x167E86, 0x3A8E8C, 0x562C3E, 0x14B485, 0x646464, 0xD8AF93, 0x7FA796,
];

/// The colour id of a block state (`0` for a state out of range).
pub fn of_state(state: u32) -> u8 {
    STATE_COLORS.get(state as usize).copied().unwrap_or(NONE)
}

/// The packed pixel of `colour` at `brightness` (`MapColor.getPackedId`).
pub const fn packed(colour: u8, brightness: u8) -> u8 {
    (colour << 2) | (brightness & 3)
}

/// ARGB of a packed pixel (`MapColor.getColorFromPackedId`); `0` (transparent) for `NONE`.
pub fn argb(packed: u8) -> u32 {
    let colour = usize::from(packed >> 2);
    if colour == 0 || colour >= RGB.len() {
        return 0;
    }
    let scale = MODIFIER[usize::from(packed & 3)];
    let rgb = RGB[colour];
    let channel = |shift: u32| (((rgb >> shift) & 0xff) * scale / 255) & 0xff;
    0xff00_0000 | (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn air_is_see_through_and_grass_is_green() {
        assert_eq!(of_state(0), NONE);
        let grass = crate::blocks::default_state("minecraft:grass_block").unwrap();
        assert_eq!(of_state(grass.0), 1);
        let water = crate::blocks::default_state("minecraft:water").unwrap();
        assert_eq!(of_state(water.0), WATER);
    }

    #[test]
    fn pixels_scale_by_brightness() {
        // `MapColor.GRASS` is 0x7FB238; NORMAL scales by 220/255.
        assert_eq!(argb(packed(1, BRIGHTNESS_HIGH)), 0xff7f_b238);
        assert_eq!(argb(packed(1, BRIGHTNESS_NORMAL)), 0xff6d_9930);
        assert_eq!(argb(packed(0, BRIGHTNESS_NORMAL)), 0);
    }
}
