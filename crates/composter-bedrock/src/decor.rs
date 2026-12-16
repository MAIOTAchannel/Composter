//! Hanging entities and maps for Bedrock clients.
//!
//! Bedrock draws an item frame as a block (`minecraft:frame` / `minecraft:glow_frame`) with an
//! `ItemFrame` block entity, not as an actor, so a frame is overlaid on the chunk the way the
//! pistons are: `UpdateBlock` plus `BlockActorData` once the chunk has been sent. A painting is
//! an actor made with `AddPainting`.

use std::collections::BTreeMap;

use composter_bedrock_protocol::blocks::{StateValue, air_block, network_block_hash};
use composter_bedrock_protocol::codec::BlockPos as WirePos;
use composter_bedrock_protocol::packets::{
    BlockActorData, ClientBoundMapItemData, MapDecoration, Packet, UpdateBlock, block_update_flags,
    map_decoration,
};
use composter_core::session::{ItemStack, MapIconKind, MapUpdate};
use composter_nbt::{Compound, Tag};
use composter_world::{BlockPos, Face};

use crate::items;

/// An item frame as the client was last told about it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ShownFrame {
    pub pos: BlockPos,
    /// The direction the frame faces (away from the block it hangs on).
    pub facing: Face,
    pub glow: bool,
    pub item: Option<ItemStack>,
    /// Eighths of a turn.
    pub rotation: u8,
}

fn wire(p: BlockPos) -> WirePos {
    WirePos {
        x: p.x,
        y: p.y,
        z: p.z,
    }
}

/// `facing_direction` of the frame block (the same numbering as the Java `Direction` order).
fn facing_direction(face: Face) -> i32 {
    match face {
        Face::Down => 0,
        Face::Up => 1,
        Face::North => 2,
        Face::South => 3,
        Face::West => 4,
        Face::East => 5,
    }
}

/// Whether the framed item is a filled map (`item_frame_map_bit`).
fn holds_map(frame: &ShownFrame) -> bool {
    frame
        .item
        .as_ref()
        .is_some_and(|s| composter_core::maps::map_id(s).is_some())
}

/// The block and its block entity that make the client draw `frame`.
pub(crate) fn frame_packets(frame: &ShownFrame) -> Vec<Packet> {
    let name = if frame.glow {
        "minecraft:glow_frame"
    } else {
        "minecraft:frame"
    };
    let states = BTreeMap::from([
        (
            "facing_direction".to_owned(),
            StateValue::Int(facing_direction(frame.facing)),
        ),
        (
            "item_frame_map_bit".to_owned(),
            StateValue::Byte(i8::from(holds_map(frame))),
        ),
        ("item_frame_photo_bit".to_owned(), StateValue::Byte(0)),
    ]);
    let mut data = Compound::new()
        .with(
            "id",
            if frame.glow {
                "GlowItemFrame"
            } else {
                "ItemFrame"
            },
        )
        .with("x", frame.pos.x)
        .with("y", frame.pos.y)
        .with("z", frame.pos.z)
        .with("isMovable", Tag::Byte(1))
        .with("ItemDropChance", 1.0_f32)
        .with("ItemRotation", Tag::Byte(frame.rotation as i8));
    if let Some(stack) = &frame.item {
        data.insert("Item", Tag::Compound(items::trade_item(stack)));
    }
    vec![
        UpdateBlock {
            position: wire(frame.pos),
            block_runtime_id: network_block_hash(name, &states),
            flags: block_update_flags::DEFAULT,
            layer: 0,
        }
        .into(),
        BlockActorData {
            position: wire(frame.pos),
            data,
        }
        .into(),
    ]
}

/// Takes the frame block away again.
pub(crate) fn frame_clear(pos: BlockPos) -> Packet {
    UpdateBlock {
        position: wire(pos),
        block_runtime_id: air_block(),
        flags: block_update_flags::DEFAULT,
        layer: 0,
    }
    .into()
}

/// The `AddPainting` direction of a painting facing `face`: 0 south, 1 west, 2 north, 3 east.
pub(crate) fn painting_direction(face: Face) -> i32 {
    match face {
        Face::West => 1,
        Face::North => 2,
        Face::East => 3,
        _ => 0,
    }
}

/// The Bedrock motive title of a Java painting variant (`donkey_kong` is `DonkeyKong`).
pub(crate) fn painting_title(variant: u8) -> String {
    let name = composter_data::paintings::VARIANTS
        .get(usize::from(variant))
        .map_or("kebab", |v| v.name);
    name.split('_')
        .map(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
                .unwrap_or_default()
        })
        .collect()
}

/// A map update as a `ClientBoundMapItemData`.
pub(crate) fn map_packet(map: &MapUpdate) -> ClientBoundMapItemData {
    let dimension = map.dimension.bedrock_id() as u8;
    ClientBoundMapItemData {
        map_id: i64::from(map.map_id),
        dimension,
        locked: map.locked,
        origin: WirePos {
            x: map.center.0,
            y: 0,
            z: map.center.1,
        },
        maps_included_in: Some(vec![i64::from(map.map_id)]),
        scale: Some(map.scale),
        tracked_objects: None,
        decorations: map.icons.as_ref().map(|icons| {
            icons
                .iter()
                .map(|icon| {
                    let (kind, colour) = match icon.kind {
                        MapIconKind::Player => (map_decoration::PLAYER, WHITE),
                        MapIconKind::Frame => (map_decoration::FRAME, WHITE),
                        MapIconKind::PlayerOffMap => (map_decoration::PLAYER_OFF_MAP, WHITE),
                        MapIconKind::PlayerOffLimits => (map_decoration::PLAYER_OFF_LIMITS, WHITE),
                        MapIconKind::Registry(id) => bedrock_decoration(id),
                    };
                    MapDecoration {
                        kind,
                        rotation: icon.rotation,
                        x: icon.x as u8,
                        y: icon.y as u8,
                        label: icon.name.clone().unwrap_or_default(),
                        colour,
                    }
                })
                .collect()
        }),
        width: map.patch.as_ref().map(|p| i32::from(p.width)),
        height: map.patch.as_ref().map(|p| i32::from(p.height)),
        x_offset: map.patch.as_ref().map(|p| i32::from(p.start_x)),
        y_offset: map.patch.as_ref().map(|p| i32::from(p.start_y)),
        pixels: map.patch.as_ref().map(|p| {
            p.colors
                .iter()
                .map(|c| composter_data::map_colors::argb(*c))
                .collect()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn painting_titles_are_camel_case() {
        let at = |name: &str| {
            composter_data::paintings::VARIANTS
                .iter()
                .position(|v| v.name == name)
                .expect("variant") as u8
        };
        assert_eq!(painting_title(at("kebab")), "Kebab");
        assert_eq!(painting_title(at("donkey_kong")), "DonkeyKong");
        assert_eq!(painting_title(at("skull_and_roses")), "SkullAndRoses");
    }

    #[test]
    fn a_frame_is_a_block_and_a_block_entity() {
        let frame = ShownFrame {
            pos: BlockPos { x: 1, y: 70, z: 2 },
            facing: Face::East,
            glow: false,
            item: None,
            rotation: 3,
        };
        let packets = frame_packets(&frame);
        assert_eq!(packets.len(), 2);
        assert!(matches!(&packets[0], Packet::UpdateBlock(u) if u.position.y == 70));
        let Packet::BlockActorData(actor) = &packets[1] else {
            panic!("block entity expected");
        };
        assert_eq!(actor.data.get("id"), Some(&Tag::String("ItemFrame".into())));
        assert_eq!(actor.data.get("ItemRotation"), Some(&Tag::Byte(3)));
        assert!(actor.data.get("Item").is_none());
    }

    #[test]
    fn a_map_update_becomes_argb_pixels() {
        let update = MapUpdate {
            map_id: 4,
            scale: 1,
            locked: false,
            dimension: composter_world::Dimension::Nether,
            center: (64, -64),
            icons: None,
            patch: Some(composter_core::session::MapPatch {
                start_x: 2,
                start_y: 3,
                width: 2,
                height: 1,
                colors: vec![0, composter_data::map_colors::packed(1, 1)],
            }),
        };
        let packet = map_packet(&update);
        assert_eq!(packet.dimension, 1);
        assert_eq!(packet.x_offset, Some(2));
        assert_eq!(packet.pixels.as_ref().map(Vec::len), Some(2));
        assert_eq!(packet.pixels.unwrap()[0], 0);
    }
}

const WHITE: u32 = 0xffff_ffff;

/// Banner marker colours by dye (`minecraft:banner_*`, Java registry ids 10..=25), as the
/// Geyser mapping `map_decorations.json` lists them (`0xAARRGGBB`; white banners have none).
const BANNER_COLOURS: [u32; 16] = [
    WHITE,
    0xFFF9_801D,
    0xFFC7_4EBD,
    0xFF3A_B3DA,
    0xFFFE_D83D,
    0xFF80_C71F,
    0xFFF3_8BAA,
    0xFF47_4F52,
    0xFF9D_9D97,
    0xFF16_9C9C,
    0xFF89_32B8,
    0xFF3C_44AA,
    0xFF83_5432,
    0xFF5E_7C16,
    0xFFB0_2E26,
    0xFF1D_1D21,
];

/// The Bedrock decoration type and colour of a Java `MapDecorationTypes` registry id
/// (registration order of `MapDecorationTypes`; the Bedrock numbers are `MapDecoration::Type`
/// of the protocol documentation, and match the Geyser `map_decorations.json`).
fn bedrock_decoration(java: u8) -> (u8, u32) {
    match java {
        // red_marker, blue_marker
        2 => (2, WHITE),
        3 => (3, WHITE),
        // target_x (a black cross), target_point (red triangle)
        4 => (map_decoration::CROSS_WHITE, 0xFF00_0000),
        5 => (5, WHITE),
        // player_off_map, player_off_limits
        6 => (map_decoration::PLAYER_OFF_MAP, WHITE),
        7 => (map_decoration::PLAYER_OFF_LIMITS, WHITE),
        // mansion, monument
        8 => (map_decoration::MANSION, WHITE),
        9 => (map_decoration::MONUMENT, WHITE),
        // banner_white ..= banner_black share the small square, tinted by the dye
        10..=25 => (
            map_decoration::PLAYER_OFF_LIMITS,
            BANNER_COLOURS[usize::from(java - 10)],
        ),
        // red_x
        26 => (map_decoration::CROSS_WHITE, WHITE),
        // village_desert, plains, savanna, snowy, taiga
        27..=31 => (map_decoration::VILLAGE_DESERT + (java - 27), WHITE),
        // jungle_temple, swamp_hut, trial_chambers
        32 => (map_decoration::JUNGLE_TEMPLE, WHITE),
        33 => (map_decoration::WITCH_HUT, WHITE),
        34 => (map_decoration::TRIAL_CHAMBERS, WHITE),
        // abandoned_camp, ancient_city, desert_pyramid, mineshaft, ocean_ruin_warm
        35 => (map_decoration::ABANDONED_CAMP, WHITE),
        36 => (map_decoration::BURIED_ANCIENT_CITY, WHITE),
        37 => (map_decoration::DESERT_PYRAMID, WHITE),
        38 => (map_decoration::BURIED_MINESHAFT, WHITE),
        39 => (map_decoration::WARM_OCEAN_RUINS, WHITE),
        _ => (map_decoration::CROSS_WHITE, WHITE),
    }
}

#[cfg(test)]
mod decoration_tests {
    use super::*;

    #[test]
    fn java_decorations_map_to_the_documented_bedrock_types() {
        assert_eq!(bedrock_decoration(8), (14, WHITE));
        assert_eq!(bedrock_decoration(9), (15, WHITE));
        // banner_black
        assert_eq!(bedrock_decoration(25), (13, 0xFF1D_1D21));
        assert_eq!(bedrock_decoration(10), (13, WHITE));
        assert_eq!(bedrock_decoration(27).0, 17);
        assert_eq!(bedrock_decoration(31).0, 21);
        assert_eq!(bedrock_decoration(35).0, 25);
        // ancient_city, desert_pyramid, mineshaft, ocean_ruin_warm
        assert_eq!(bedrock_decoration(36).0, 26);
        assert_eq!(bedrock_decoration(37).0, 28);
        assert_eq!(bedrock_decoration(38).0, 27);
        assert_eq!(bedrock_decoration(39).0, 29);
    }
}