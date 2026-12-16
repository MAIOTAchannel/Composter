//! Buried treasure (`BuriedTreasureStructure` / `BuriedTreasurePieces.BuriedTreasurePiece`).

use composter_data::blocks as bd;
use composter_world::BlockState;

use super::bbox::BoundingBox;
use super::legacy::{Frame, LegacyPiece, Writer, into_piece, st};
use super::start::Piece;
use super::template::Pos;
use crate::vanilla::random::RandomSource;

pub(super) const ID: &str = "minecraft:btp";
const LOOT: &str = "minecraft:chests/buried_treasure";

#[derive(Debug, Clone)]
pub struct BuriedTreasure {
    frame: Frame,
}

/// `BuriedTreasureStructure.generatePieces`: one piece whose box is the block `(x + 9, 90, z + 9)`.
pub fn pieces(cx: i32, cz: i32) -> Vec<Piece> {
    let (x, y, z) = (cx * 16 + 9, 90, cz * 16 + 9);
    let frame = Frame::new(BoundingBox::new(x, y, z, x, y, z), None, 0);
    vec![into_piece(ID, Box::new(BuriedTreasure { frame }))]
}

fn name(state: u16) -> Option<&'static str> {
    bd::name(BlockState(u32::from(state)))
}

fn is_liquid(state: u16) -> bool {
    matches!(name(state), Some("minecraft:water" | "minecraft:lava"))
}

fn is_air_or_liquid(state: u16) -> bool {
    BlockState(u32::from(state)).is_air() || is_liquid(state)
}

impl LegacyPiece for BuriedTreasure {
    fn clone_box(&self) -> Box<dyn LegacyPiece> {
        Box::new(self.clone())
    }

    fn frame(&self) -> &Frame {
        &self.frame
    }

    fn frame_mut(&mut self) -> &mut Frame {
        &mut self.frame
    }

    /// `BuriedTreasurePiece.postProcess`: scans down from the ocean floor to the first stone-like
    /// block, surrounds the position with sand (or the block itself) and places the chest.
    fn post_process(&self, w: &mut Writer, random: &mut dyn RandomSource, _reference: Pos) {
        let bb = self.frame.bb;
        let (x, z) = (bb.min_x, bb.min_z);
        let mut y = w.g.terrain_height(true, x, z);
        let min_y = w.region.min_y;
        // Direction.values(): DOWN, UP, NORTH, SOUTH, WEST, EAST; the flag marks UP.
        const DIRS: [(i32, i32, i32, bool); 6] =
            [(0, -1, 0, false), (0, 1, 0, true), (0, 0, -1, false), (0, 0, 1, false), (-1, 0, 0, false), (1, 0, 0, false)];
        while y > min_y {
            let state = w.region.get(x, y, z);
            let below = w.region.get(x, y - 1, z);
            if matches!(
                name(below),
                Some("minecraft:sandstone" | "minecraft:stone" | "minecraft:andesite" | "minecraft:granite" | "minecraft:diorite")
            ) {
                let replacement = if is_air_or_liquid(state) { st("minecraft:sand") } else { state };
                for (dx, dy, dz, up) in DIRS {
                    let rel = (x + dx, y + dy, z + dz);
                    if is_air_or_liquid(w.region.get(rel.0, rel.1, rel.2)) {
                        let under = w.region.get(rel.0, rel.1 - 1, rel.2);
                        let s = if is_air_or_liquid(under) && !up { below } else { replacement };
                        w.region.set(rel.0, rel.1, rel.2, s);
                    }
                }
                // Vanilla moves the one-block bounding box after finding a
                // suitable floor. Keep the shared Y=90 layout intact.
                if let Some(key) = w.key
                    && key.start == (w.region.cx, w.region.cz)
                {
                    let mut saved = self.clone();
                    saved.frame.bb = BoundingBox::new(x, y, z, x, y, z);
                    w.region.scattered_pieces.push((key, into_piece(ID, Box::new(saved))));
                }
                w.create_chest_at(random, (x, y, z), LOOT, None);
                return;
            }
            y -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piece_is_single_block_at_chunk_offset_nine() {
        let p = pieces(-3, 5);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].ty, "minecraft:btp");
        let b = p[0].bb;
        assert_eq!((b.min_x, b.min_y, b.min_z, b.max_x, b.max_y, b.max_z), (-39, 90, 89, -39, 90, 89));
    }
}
