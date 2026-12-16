//! Structure generation: structure sets and placement (random spread, concentric rings),
//! structure starts and pieces, the template system and jigsaw assembly.

pub mod bbox;
pub mod beard;
pub mod buried;
pub mod command;
pub mod end_city;
pub mod entities;
pub mod fortress;
pub mod jar;
pub mod jigsaw;
pub mod legacy;
pub mod mansion;
pub mod mineshaft;
pub mod monument;
pub mod nbt;
pub mod placed;
pub mod pieces;
pub mod place;
pub mod placement;
pub mod scattered;
pub mod start;
pub mod stronghold;
pub mod template;
pub mod world;

pub use bbox::BoundingBox;
pub use placement::StructureManager;
pub use start::{Piece, StructureStart};
