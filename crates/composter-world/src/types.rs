//! Basic value types shared by the storage contracts and the game core.

use crate::{BlockPos, ChunkPos};

/// Feet position in Java Edition world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Position {
    pub fn chunk(&self) -> ChunkPos {
        ChunkPos {
            x: (self.x.floor() as i32) >> 4,
            z: (self.z.floor() as i32) >> 4,
        }
    }
}

/// Look direction in degrees, Java Edition convention (yaw 0 = +Z, pitch +90 = down).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rotation {
    pub yaw: f32,
    pub pitch: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameMode {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

/// A block face (the side of a block that was clicked).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    /// -Y
    Down,
    /// +Y
    Up,
    /// -Z
    North,
    /// +Z
    South,
    /// -X
    West,
    /// +X
    East,
}

impl Face {
    /// The block position next to `pos` on this face.
    pub fn offset(self, pos: BlockPos) -> BlockPos {
        let (dx, dy, dz) = match self {
            Face::Down => (0, -1, 0),
            Face::Up => (0, 1, 0),
            Face::North => (0, 0, -1),
            Face::South => (0, 0, 1),
            Face::West => (-1, 0, 0),
            Face::East => (1, 0, 0),
        };
        BlockPos::new(
            pos.x.saturating_add(dx),
            pos.y.saturating_add(dy),
            pos.z.saturating_add(dz),
        )
    }
}

/// Game difficulty; its discriminant is the Java and Bedrock network ID.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Difficulty {
    Peaceful,
    Easy,
    #[default]
    Normal,
    Hard,
}
impl Difficulty {
    pub fn name(self) -> &'static str {
        match self {
            Self::Peaceful => "peaceful",
            Self::Easy => "easy",
            Self::Normal => "normal",
            Self::Hard => "hard",
        }
    }
    /// The difficulty with the network id id (Difficulty.byId).
    pub fn from_id(id: i32) -> Option<Self> {
        [Self::Peaceful, Self::Easy, Self::Normal, Self::Hard]
            .into_iter()
            .find(|d| i32::from(*d as u8) == id)
    }
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Peaceful, Self::Easy, Self::Normal, Self::Hard]
            .into_iter()
            .find(|d| d.name() == name)
    }
}
