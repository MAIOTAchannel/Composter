//! Painting variants of Java Edition 26.3 (`data/minecraft/painting_variant/*.json` and the
//! `placeable` tag of the official data pack), in registry order (the protocol id).
//!
//! Generated from the reference data pack; do not edit by hand.

/// One painting variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaintingVariant {
    /// Name without the `minecraft:` prefix.
    pub name: &'static str,
    /// Width in blocks.
    pub width: u8,
    /// Height in blocks.
    pub height: u8,
    /// Whether the variant is in the `placeable` tag (a painting item picks among those).
    pub placeable: bool,
}

/// Every variant, indexed by registry id.
pub const VARIANTS: [PaintingVariant; 51] = [
    PaintingVariant {
        name: "alban",
        width: 1,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "aztec",
        width: 1,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "aztec2",
        width: 1,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "backyard",
        width: 3,
        height: 4,
        placeable: true,
    },
    PaintingVariant {
        name: "baroque",
        width: 2,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "bomb",
        width: 1,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "bouquet",
        width: 3,
        height: 3,
        placeable: true,
    },
    PaintingVariant {
        name: "burning_skull",
        width: 4,
        height: 4,
        placeable: true,
    },
    PaintingVariant {
        name: "bust",
        width: 2,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "cavebird",
        width: 3,
        height: 3,
        placeable: true,
    },
    PaintingVariant {
        name: "changing",
        width: 4,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "cotan",
        width: 3,
        height: 3,
        placeable: true,
    },
    PaintingVariant {
        name: "courbet",
        width: 2,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "creebet",
        width: 2,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "dennis",
        width: 3,
        height: 3,
        placeable: true,
    },
    PaintingVariant {
        name: "donkey_kong",
        width: 4,
        height: 3,
        placeable: true,
    },
    PaintingVariant {
        name: "earth",
        width: 2,
        height: 2,
        placeable: false,
    },
    PaintingVariant {
        name: "endboss",
        width: 3,
        height: 3,
        placeable: true,
    },
    PaintingVariant {
        name: "fern",
        width: 3,
        height: 3,
        placeable: true,
    },
    PaintingVariant {
        name: "fighters",
        width: 4,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "finding",
        width: 4,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "fire",
        width: 2,
        height: 2,
        placeable: false,
    },
    PaintingVariant {
        name: "graham",
        width: 1,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "humble",
        width: 2,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "kebab",
        width: 1,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "lowmist",
        width: 4,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "match",
        width: 2,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "meditative",
        width: 1,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "orb",
        width: 4,
        height: 4,
        placeable: true,
    },
    PaintingVariant {
        name: "owlemons",
        width: 3,
        height: 3,
        placeable: true,
    },
    PaintingVariant {
        name: "passage",
        width: 4,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "pigscene",
        width: 4,
        height: 4,
        placeable: true,
    },
    PaintingVariant {
        name: "plant",
        width: 1,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "pointer",
        width: 4,
        height: 4,
        placeable: true,
    },
    PaintingVariant {
        name: "pond",
        width: 3,
        height: 4,
        placeable: true,
    },
    PaintingVariant {
        name: "pool",
        width: 2,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "prairie_ride",
        width: 1,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "sea",
        width: 2,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "skeleton",
        width: 4,
        height: 3,
        placeable: true,
    },
    PaintingVariant {
        name: "skull_and_roses",
        width: 2,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "stage",
        width: 2,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "sunflowers",
        width: 3,
        height: 3,
        placeable: true,
    },
    PaintingVariant {
        name: "sunset",
        width: 2,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "tides",
        width: 3,
        height: 3,
        placeable: true,
    },
    PaintingVariant {
        name: "unpacked",
        width: 4,
        height: 4,
        placeable: true,
    },
    PaintingVariant {
        name: "void",
        width: 2,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "wanderer",
        width: 1,
        height: 2,
        placeable: true,
    },
    PaintingVariant {
        name: "wasteland",
        width: 1,
        height: 1,
        placeable: true,
    },
    PaintingVariant {
        name: "water",
        width: 2,
        height: 2,
        placeable: false,
    },
    PaintingVariant {
        name: "wind",
        width: 2,
        height: 2,
        placeable: false,
    },
    PaintingVariant {
        name: "wither",
        width: 2,
        height: 2,
        placeable: true,
    },
];
