//! Axis-aligned boxes and collision resolution against block collision shapes
//! (`Entity.collide` / `Shapes.collide` of the reference, restated).

use composter_data::blocks::collision_boxes;
use composter_world::{BlockPos, BlockState};

use composter_world::{WORLD_HEIGHT, WORLD_MIN_Y};

/// The widest height range of any dimension; the `block` closure of the caller knows the real one.
fn in_world_height(pos: BlockPos) -> bool {
    (WORLD_MIN_Y..WORLD_MIN_Y + WORLD_HEIGHT).contains(&pos.y)
}
use crate::session::Position;

/// Slack used where the reference uses `1.0E-7`.
const EPS: f64 = 1.0e-7;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Bx {
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl Bx {
    /// The box of an entity of the given size standing at `feet` (centred on x and z).
    pub fn around(feet: Position, width: f64, height: f64) -> Bx {
        let h = width / 2.0;
        Bx {
            min: [feet.x - h, feet.y, feet.z - h],
            max: [feet.x + h, feet.y + height, feet.z + h],
        }
    }

    pub fn inflate(self, dx: f64, dy: f64, dz: f64) -> Bx {
        Bx {
            min: [self.min[0] - dx, self.min[1] - dy, self.min[2] - dz],
            max: [self.max[0] + dx, self.max[1] + dy, self.max[2] + dz],
        }
    }

    pub fn translate(self, d: [f64; 3]) -> Bx {
        Bx {
            min: [self.min[0] + d[0], self.min[1] + d[1], self.min[2] + d[2]],
            max: [self.max[0] + d[0], self.max[1] + d[1], self.max[2] + d[2]],
        }
    }

    /// Strict overlap on every axis (boxes that only touch do not intersect).
    pub fn intersects(&self, o: &Bx) -> bool {
        (0..3).all(|a| self.min[a] < o.max[a] && o.min[a] < self.max[a])
    }

    fn overlaps_axis(&self, o: &Bx, a: usize) -> bool {
        self.max[a] > o.min[a] + EPS && self.min[a] < o.max[a] - EPS
    }
}

pub(super) const FULL: Bx = Bx {
    min: [0.0; 3],
    max: [1.0; 3],
};

/// Visits static collision boxes in the cells around `region`. `block` answers
/// `None` for a position whose chunk is not loaded; such a position counts as a full cube, so
/// nothing leaves the loaded world sideways or falls into unloaded terrain. Above and below the
/// world's height there is nothing.
pub(super) fn visit_static(
    region: &Bx,
    block: impl Fn(BlockPos) -> Option<BlockState>,
    visit: impl FnMut(BlockPos, Bx),
) {
    visit_static_for(region, block, None, visit);
}

/// Context-dependent shapes supplement the registry's empty-context boxes.
pub(super) fn visit_static_for(
    region: &Bx,
    block: impl Fn(BlockPos) -> Option<BlockState>,
    powder: Option<super::freezing::PowderSurface>,
    mut visit: impl FnMut(BlockPos, Bx),
) {
    let lo = |a: usize| (region.min[a] - EPS).floor() as i32;
    let hi = |a: usize| (region.max[a] + EPS).floor() as i32;
    // One more layer below: fences and walls reach 0.5 above their block.
    for y in (lo(1) - 1)..=hi(1) {
        for z in lo(2)..=hi(2) {
            for x in lo(0)..=hi(0) {
                let pos = BlockPos::new(x, y, z);
                if !in_world_height(pos) {
                    continue;
                }
                let at = origin(pos);
                match block(pos) {
                    None => visit(pos, FULL.translate(at)),
                    Some(state) => {
                        if let Some(height) = powder.and_then(|context| context.height(pos, state)) {
                            let mut shape = FULL;
                            shape.max[1] = height;
                            visit(pos, shape.translate(at));
                            continue;
                        }
                        for bx in state_boxes(state, at) {
                            visit(pos, bx);
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn origin(pos: BlockPos) -> [f64; 3] {
    [f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)]
}

pub(super) fn state_boxes(state: BlockState, at: [f64; 3]) -> impl Iterator<Item = Bx> {
    collision_boxes(state).iter().map(move |b| {
        Bx {
            min: [b.min_x, b.min_y, b.min_z],
            max: [b.max_x, b.max_y, b.max_z],
        }
        .translate(at)
    })
}

fn clip(bx: &Bx, obstacles: &[Bx], axis: usize, mut d: f64) -> f64 {
    let (a, b) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    for o in obstacles {
        if !bx.overlaps_axis(o, a) || !bx.overlaps_axis(o, b) {
            continue;
        }
        if d > 0.0 && o.min[axis] >= bx.max[axis] - EPS {
            d = d.min((o.min[axis] - bx.max[axis]).max(0.0));
        } else if d < 0.0 && o.max[axis] <= bx.min[axis] + EPS {
            d = d.max((o.max[axis] - bx.min[axis]).min(0.0));
        }
    }
    d
}

/// The part of `motion` the box can travel without entering an obstacle: vertical first, then
/// the horizontal axis with the larger motion first (no step-up).
pub(super) fn collide(bx: &Bx, motion: [f64; 3], obstacles: &[Bx]) -> [f64; 3] {
    let mut out = [0.0; 3];
    let mut at = *bx;
    out[1] = clip(&at, obstacles, 1, motion[1]);
    at = at.translate([0.0, out[1], 0.0]);
    let z_first = motion[0].abs() < motion[2].abs();
    let order = if z_first { [2, 0] } else { [0, 2] };
    for axis in order {
        out[axis] = clip(&at, obstacles, axis, motion[axis]);
        let mut d = [0.0; 3];
        d[axis] = out[axis];
        at = at.translate(d);
    }
    out
}

/// Tests the same ascending float heights as Entity.collectCandidateStepUpHeights.
pub(super) fn step_up(
    bx: &Bx,
    motion: [f64; 3],
    clipped: [f64; 3],
    region: &Bx,
    obstacles: &[Bx],
) -> [f64; 3] {
    let mut heights: Vec<_> = obstacles
        .iter()
        .filter(|b| region.intersects(b))
        .flat_map(|b| [b.min[1], b.max[1]])
        .map(|h| (h - bx.min[1]) as f32)
        .filter(|&h| (0.0..=0.6).contains(&h) && h != clipped[1] as f32)
        .collect();
    heights.sort_unstable_by(f32::total_cmp);
    heights.dedup();
    for height in heights {
        let step = collide(bx, [motion[0], f64::from(height), motion[2]], obstacles);
        if step[0] * step[0] + step[2] * step[2] > clipped[0] * clipped[0] + clipped[2] * clipped[2]
        {
            return step;
        }
    }
    clipped
}

/// The region a move sweeps: the box before and after `motion`.
pub(super) fn swept(bx: &Bx, motion: [f64; 3]) -> Bx {
    let mut r = *bx;
    for a in 0..3 {
        r.min[a] = r.min[a].min(bx.min[a] + motion[a]);
        r.max[a] = r.max[a].max(bx.max[a] + motion[a]);
    }
    r
}

/// First parametric intersection of a finite line segment with a box.
/// `AABB.clip`: like [`ray_box`] but a ray that starts inside `shape` does not hit it (only
/// faces crossed from outside count). Projectiles test entities this way
/// (`ProjectileUtil.getEntityHitResult`).
pub(super) fn clip_box(origin: [f64; 3], movement: [f64; 3], shape: &Bx) -> Option<f64> {
    ray_box(origin, movement, shape).filter(|t| *t > 0.0)
}

pub(super) fn ray_box(origin: [f64; 3], movement: [f64; 3], shape: &Bx) -> Option<f64> {
    let (mut enter, mut leave) = (0.0_f64, 1.0_f64);
    for axis in 0..3 {
        if movement[axis] == 0.0 {
            if origin[axis] < shape.min[axis] || origin[axis] > shape.max[axis] {
                return None;
            }
            continue;
        }
        let a = (shape.min[axis] - origin[axis]) / movement[axis];
        let b = (shape.max[axis] - origin[axis]) / movement[axis];
        enter = enter.max(a.min(b));
        leave = leave.min(a.max(b));
        if enter > leave {
            return None;
        }
    }
    Some(enter)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(min: [f64; 3], max: [f64; 3]) -> Bx {
        Bx { min, max }
    }

    #[test]
    fn falls_onto_a_floor_and_stops_at_a_wall() {
        let floor = bx([-5.0, 0.0, -5.0], [5.0, 1.0, 5.0]);
        let item = bx([0.0, 1.5, 0.0], [0.25, 1.75, 0.25]);
        let out = collide(&item, [0.0, -1.0, 0.0], &[floor]);
        assert_eq!(out, [0.0, -0.5, 0.0]);

        let wall = bx([1.0, 0.0, -5.0], [2.0, 5.0, 5.0]);
        let on_floor = bx([0.5, 1.0, 0.0], [0.75, 1.25, 0.25]);
        let out = collide(&on_floor, [1.0, 0.0, 0.5], &[floor, wall]);
        assert!((out[0] - 0.25).abs() < 1e-9);
        assert_eq!(out[2], 0.5);
    }

    #[test]
    fn touching_is_not_intersecting() {
        let a = bx([0.0; 3], [1.0; 3]);
        let b = bx([1.0, 0.0, 0.0], [2.0, 1.0, 1.0]);
        assert!(!a.intersects(&b));
        assert!(a.intersects(&bx([0.5; 3], [1.5; 3])));
    }
}
