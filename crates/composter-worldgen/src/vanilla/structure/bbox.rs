//! `BoundingBox` (inclusive integer box).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundingBox {
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_y: i32,
    pub max_z: i32,
}

impl BoundingBox {
    pub fn new(min_x: i32, min_y: i32, min_z: i32, max_x: i32, max_y: i32, max_z: i32) -> Self {
        Self { min_x, min_y, min_z, max_x, max_y, max_z }
    }

    pub fn from_corners(a: (i32, i32, i32), b: (i32, i32, i32)) -> Self {
        Self::new(a.0.min(b.0), a.1.min(b.1), a.2.min(b.2), a.0.max(b.0), a.1.max(b.1), a.2.max(b.2))
    }

    /// The block box of a chunk over the full world height.
    pub fn of_chunk(cx: i32, cz: i32, min_y: i32, max_y: i32) -> Self {
        Self::new(cx * 16, min_y, cz * 16, cx * 16 + 15, max_y, cz * 16 + 15)
    }

    pub fn moved(&self, dx: i32, dy: i32, dz: i32) -> Self {
        Self::new(self.min_x + dx, self.min_y + dy, self.min_z + dz, self.max_x + dx, self.max_y + dy, self.max_z + dz)
    }

    pub fn inflated(&self, n: i32) -> Self {
        Self::new(self.min_x - n, self.min_y - n, self.min_z - n, self.max_x + n, self.max_y + n, self.max_z + n)
    }

    pub fn intersects(&self, o: &BoundingBox) -> bool {
        self.max_x >= o.min_x
            && self.min_x <= o.max_x
            && self.max_z >= o.min_z
            && self.min_z <= o.max_z
            && self.max_y >= o.min_y
            && self.min_y <= o.max_y
    }

    pub fn intersects_xz(&self, min_x: i32, min_z: i32, max_x: i32, max_z: i32) -> bool {
        self.max_x >= min_x && self.min_x <= max_x && self.max_z >= min_z && self.min_z <= max_z
    }

    pub fn encapsulate(&self, o: &BoundingBox) -> Self {
        Self::new(
            self.min_x.min(o.min_x),
            self.min_y.min(o.min_y),
            self.min_z.min(o.min_z),
            self.max_x.max(o.max_x),
            self.max_y.max(o.max_y),
            self.max_z.max(o.max_z),
        )
    }

    pub fn encapsulate_pos(&self, x: i32, y: i32, z: i32) -> Self {
        Self::new(self.min_x.min(x), self.min_y.min(y), self.min_z.min(z), self.max_x.max(x), self.max_y.max(y), self.max_z.max(z))
    }

    pub fn contains(&self, x: i32, y: i32, z: i32) -> bool {
        x >= self.min_x && x <= self.max_x && y >= self.min_y && y <= self.max_y && z >= self.min_z && z <= self.max_z
    }

    pub fn x_span(&self) -> i32 {
        self.max_x - self.min_x + 1
    }

    pub fn y_span(&self) -> i32 {
        self.max_y - self.min_y + 1
    }

    pub fn z_span(&self) -> i32 {
        self.max_z - self.min_z + 1
    }

    pub fn center(&self) -> (i32, i32, i32) {
        (
            self.min_x + (self.max_x - self.min_x + 1) / 2,
            self.min_y + (self.max_y - self.min_y + 1) / 2,
            self.min_z + (self.max_z - self.min_z + 1) / 2,
        )
    }
}
