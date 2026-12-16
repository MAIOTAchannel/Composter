use crate::{BlockState, PalettedStorage};

/// Bytes in one light array: 4096 nibbles.
pub const LIGHT_BYTES: usize = 2048;

/// 4096 light levels (0..=15), two per byte, low nibble first. Index is
/// `(y * 16 + z) * 16 + x` in section-local coordinates, the same order as blocks.
pub type LightArray = [u8; LIGHT_BYTES];

/// A 16x16x16 cube of a chunk.
#[derive(Debug, Clone)]
pub struct Section {
    /// Indexed `(y * 16 + z) * 16 + x`.
    pub blocks: PalettedStorage<BlockState>,
    /// 4x4x4 biome cells (each covers 4x4x4 blocks), indexed `(y * 4 + z) * 4 + x`.
    /// Values are biome identifiers such as `minecraft:plains`; frontends map them
    /// to their own numeric IDs.
    pub biomes: PalettedStorage<String>,
    non_air: u16,
    /// `None` means not computed; treat as all zero.
    pub sky_light: Option<Box<LightArray>>,
    /// `None` means no block light; treat as all zero.
    pub block_light: Option<Box<LightArray>>,
}

impl Section {
    pub fn new(biome: &str) -> Self {
        Self {
            blocks: PalettedStorage::new(4096, BlockState::AIR),
            biomes: PalettedStorage::new(64, biome.to_string()),
            non_air: 0,
            sky_light: None,
            block_light: None,
        }
    }

    /// Assembles a section from decoded storages; light is left unset.
    /// Returns `None` unless the storages have 4096 and 64 entries.
    pub fn from_storage(
        blocks: PalettedStorage<BlockState>,
        biomes: PalettedStorage<String>,
    ) -> Option<Self> {
        if blocks.len() != 4096 || biomes.len() != 64 {
            return None;
        }
        let non_air = blocks.iter().filter(|b| !b.is_air()).count() as u16;
        Some(Self {
            blocks,
            biomes,
            non_air,
            sky_light: None,
            block_light: None,
        })
    }

    /// Number of blocks that are not air (air, cave air and void air all count as air).
    pub fn non_air_count(&self) -> u16 {
        self.non_air
    }

    pub fn is_empty(&self) -> bool {
        self.non_air == 0
    }

    pub fn block_index(x: usize, y: usize, z: usize) -> usize {
        (y * 16 + z) * 16 + x
    }

    pub fn get_block(&self, x: usize, y: usize, z: usize) -> BlockState {
        *self.blocks.get(Self::block_index(x, y, z))
    }

    pub fn set_block(&mut self, x: usize, y: usize, z: usize, state: BlockState) {
        let i = Self::block_index(x, y, z);
        let old = *self.blocks.get(i);
        match (old.is_air(), state.is_air()) {
            (true, false) => self.non_air += 1,
            (false, true) => self.non_air -= 1,
            _ => {}
        }
        self.blocks.set(i, state);
    }

    pub fn biome_index(qx: usize, qy: usize, qz: usize) -> usize {
        (qy * 4 + qz) * 4 + qx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_non_air() {
        let mut s = Section::new("minecraft:plains");
        assert!(s.is_empty());
        s.set_block(1, 2, 3, BlockState::DIRT);
        s.set_block(1, 2, 3, BlockState::BEDROCK);
        s.set_block(0, 0, 0, BlockState::CAVE_AIR);
        assert_eq!(s.non_air_count(), 1);
        s.set_block(1, 2, 3, BlockState::AIR);
        assert_eq!(s.non_air_count(), 0);
        assert_eq!(s.get_block(1, 2, 3), BlockState::AIR);
        assert_eq!(s.biomes.get(63), "minecraft:plains");
    }
}
