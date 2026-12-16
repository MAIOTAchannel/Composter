use composter_world::BlockState;

/// Block ids of one chunk column, indexed `((y + 64) * 16 + z) * 16 + x`.
pub(crate) struct Buf {
    pub data: Vec<u16>,
    /// World coordinates of the chunk's minimum corner.
    pub x0: i32,
    pub z0: i32,
}

pub(crate) const MIN_Y: i32 = -64;
pub(crate) const MAX_Y: i32 = 319;
const HEIGHT: usize = 384;

pub(crate) fn id(s: BlockState) -> u16 {
    s.0 as u16
}

impl Buf {
    pub(crate) fn new(cx: i32, cz: i32) -> Self {
        Self {
            data: vec![0; 16 * 16 * HEIGHT],
            x0: cx * 16,
            z0: cz * 16,
        }
    }

    pub(crate) fn idx(lx: usize, y: i32, lz: usize) -> usize {
        ((y - MIN_Y) as usize * 16 + lz) * 16 + lx
    }

    pub(crate) fn get(&self, lx: usize, y: i32, lz: usize) -> u16 {
        self.data[Self::idx(lx, y, lz)]
    }

    pub(crate) fn set(&mut self, lx: usize, y: i32, lz: usize, s: BlockState) {
        self.data[Self::idx(lx, y, lz)] = id(s);
    }

    /// Index of world position (`wx`, `y`, `wz`) when it lies inside this chunk.
    pub(crate) fn locate(&self, wx: i32, y: i32, wz: i32) -> Option<usize> {
        let (lx, lz) = (wx - self.x0, wz - self.z0);
        if !(0..16).contains(&lx) || !(0..16).contains(&lz) || !(MIN_Y..=MAX_Y).contains(&y) {
            return None;
        }
        Some(Self::idx(lx as usize, y, lz as usize))
    }
}
