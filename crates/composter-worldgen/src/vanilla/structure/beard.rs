//! `Beardifier`: the terrain adaptation density (beard_thin, beard_box, bury, encapsulate) of the
//! structures that touch a chunk.

use std::sync::{Arc, OnceLock};

use super::bbox::BoundingBox;
use super::jigsaw::{Junction, Projection};
use super::start::{PieceData, StructureStart};
use crate::vanilla::density::BeardifierSource;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adaptation {
    None,
    Bury,
    BeardThin,
    BeardBox,
    Encapsulate,
}

impl Adaptation {
    pub fn parse(s: &str) -> Adaptation {
        match s {
            "bury" => Adaptation::Bury,
            "beard_thin" => Adaptation::BeardThin,
            "beard_box" => Adaptation::BeardBox,
            "encapsulate" => Adaptation::Encapsulate,
            _ => Adaptation::None,
        }
    }
}

struct Rigid {
    bb: BoundingBox,
    adaptation: Adaptation,
    ground_level_delta: i32,
}

pub struct Beardifier {
    rigids: Vec<Rigid>,
    junctions: Vec<Junction>,
    affected: Option<BoundingBox>,
}

const KERNEL_SIZE: i32 = 24;

fn kernel() -> &'static [f32] {
    static K: OnceLock<Vec<f32>> = OnceLock::new();
    K.get_or_init(|| {
        let mut k = vec![0f32; 13824];
        for zi in 0..24 {
            for xi in 0..24 {
                for yi in 0..24 {
                    let (dx, dy, dz) = (f64::from(xi - 12), f64::from(yi - 12) + 0.5, f64::from(zi - 12));
                    let dist_sq = dx * dx + dy * dy + dz * dz;
                    k[(zi * 24 * 24 + xi * 24 + yi) as usize] = std::f64::consts::E.powf(-dist_sq / 16.0) as f32;
                }
            }
        }
        k
    })
}

fn fast_inv_sqrt(x: f64) -> f64 {
    let xhalf = 0.5 * x;
    let i = x.to_bits() as i64;
    let i = 6910469410427058090i64.wrapping_sub(i >> 1);
    let x = f64::from_bits(i as u64);
    x * (1.5 - xhalf * x * x)
}

fn bury_contribution(dx: f32, dy: f32, dz: f32) -> f32 {
    let dist_sq = dx * dx + dy * dy + dz * dz;
    if dist_sq >= 36.0 { 0.0 } else { 1.0 - (f64::from(dist_sq).sqrt() as f32) / 6.0 }
}

fn beard_contribution(dx: i32, dy: i32, dz: i32, y_to_ground: i32) -> f32 {
    let (xi, yi, zi) = (dx + 12, dy + 12, dz + 12);
    let in_range = |v: i32| (0..KERNEL_SIZE).contains(&v);
    if in_range(xi) && in_range(yi) && in_range(zi) {
        let dy_off = y_to_ground as f32 + 0.5;
        let (fx, fz) = (dx as f32, dz as f32);
        let dist_sqr = fx * fx + dy_off * dy_off + fz * fz;
        let value = -dy_off * (fast_inv_sqrt(f64::from(dist_sqr / 2.0)) as f32) / 2.0;
        value * kernel()[(zi * 24 * 24 + xi * 24 + yi) as usize]
    } else {
        0.0
    }
}

impl Beardifier {
    /// `Beardifier.forStructuresInChunk`: `starts` are the starts touching chunk `(cx, cz)` and
    /// `adaptation` gives the terrain adaptation of a structure index.
    pub fn for_chunk(cx: i32, cz: i32, starts: &[Arc<StructureStart>], adaptation: &dyn Fn(usize) -> Adaptation) -> Option<Beardifier> {
        let (x0, z0) = (cx * 16, cz * 16);
        let mut rigids = Vec::new();
        let mut junctions = Vec::new();
        let mut any: Option<BoundingBox> = None;
        let include =|any: &mut Option<BoundingBox>, bb: BoundingBox| *any = Some(any.map_or(bb, |a| a.encapsulate(&bb)));
        for start in starts {
            let adapt = adaptation(start.structure);
            if adapt == Adaptation::None {
                continue;
            }
            for piece in &start.pieces {
                if !piece.bb.intersects_xz(x0 - 12, z0 - 12, x0 + 15 + 12, z0 + 15 + 12) {
                    continue;
                }
                match &piece.data {
                    PieceData::Jigsaw(j) => {
                        if j.element.projection == Projection::Rigid {
                            rigids.push(Rigid { bb: piece.bb, adaptation: adapt, ground_level_delta: j.ground_level_delta });
                            include(&mut any, piece.bb);
                        }
                        for junction in &j.junctions {
                            if junction.source_x > x0 - 12
                                && junction.source_z > z0 - 12
                                && junction.source_x < x0 + 15 + 12
                                && junction.source_z < z0 + 15 + 12
                            {
                                junctions.push(junction.clone());
                                let b = BoundingBox::new(
                                    junction.source_x,
                                    junction.source_ground_y,
                                    junction.source_z,
                                    junction.source_x,
                                    junction.source_ground_y,
                                    junction.source_z,
                                );
                                include(&mut any, b);
                            }
                        }
                    }
                    PieceData::Template(_) | PieceData::Legacy(_) => {
                        rigids.push(Rigid { bb: piece.bb, adaptation: adapt, ground_level_delta: 0 });
                        include(&mut any, piece.bb);
                    }
                }
            }
        }
        let affected = any?.inflated(24);
        Some(Beardifier { rigids, junctions, affected: Some(affected) })
    }

    fn sample(&self, bx: i32, by: i32, bz: i32) -> f32 {
        let mut noise = 0.0f32;
        for r in &self.rigids {
            let b = &r.bb;
            let dx = 0.max((b.min_x - bx).max(bx - b.max_x));
            let dz = 0.max((b.min_z - bz).max(bz - b.max_z));
            let ground_y = b.min_y + r.ground_level_delta;
            let dy_to_ground = by - ground_y;
            let dy = match r.adaptation {
                Adaptation::None => 0,
                Adaptation::Bury | Adaptation::BeardThin => dy_to_ground,
                Adaptation::BeardBox => 0.max((ground_y - by).max(by - b.max_y)),
                Adaptation::Encapsulate => 0.max((b.min_y - by).max(by - b.max_y)),
            };
            noise += match r.adaptation {
                Adaptation::None => 0.0,
                Adaptation::Bury => bury_contribution(dx as f32, dy as f32 / 2.0, dz as f32),
                Adaptation::BeardThin | Adaptation::BeardBox => beard_contribution(dx, dy, dz, dy_to_ground) * 0.8,
                Adaptation::Encapsulate => bury_contribution(dx as f32 / 2.0, dy as f32 / 2.0, dz as f32 / 2.0) * 0.8,
            };
        }
        for j in &self.junctions {
            let dx = bx - j.source_x;
            let dy = by - j.source_ground_y;
            let dz = bz - j.source_z;
            noise += beard_contribution(dx, dy, dz, dy) * 0.4;
        }
        noise
    }
}

impl BeardifierSource for Beardifier {
    fn density(&self, x: i32, y: i32, z: i32) -> f32 {
        match &self.affected {
            Some(a) if a.contains(x, y, z) => self.sample(x, y, z),
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encapsulating(bb: BoundingBox) -> Beardifier {
        Beardifier {
            rigids: vec![Rigid { bb, adaptation: Adaptation::Encapsulate, ground_level_delta: 0 }],
            junctions: Vec::new(),
            affected: Some(bb.inflated(24)),
        }
    }

    #[test]
    fn terrain_adaptation_names_are_parsed() {
        assert_eq!(Adaptation::parse("encapsulate"), Adaptation::Encapsulate);
        assert_eq!(Adaptation::parse("beard_thin"), Adaptation::BeardThin);
        assert_eq!(Adaptation::parse("none"), Adaptation::None);
    }

    #[test]
    fn encapsulate_fills_the_box_and_fades_over_twelve_blocks() {
        let b = encapsulating(BoundingBox::new(0, 0, 0, 10, 10, 10));
        let at = |x, y, z| b.density(x, y, z);
        // Inside the box: bury(0, 0, 0) * 0.8.
        assert!((at(5, 5, 5) - 0.8).abs() < 1e-6);
        // Horizontal distances are halved: 6 blocks out is 3 in the kernel, (1 - 3/6) * 0.8.
        assert!((at(16, 5, 5) - 0.4).abs() < 1e-6);
        assert!((at(5, 5, 16) - 0.4).abs() < 1e-6);
        // Vertical distance above and below is measured to the box, not to the ground, and halved too.
        assert!((at(5, 16, 5) - 0.4).abs() < 1e-6);
        assert!((at(5, -6, 5) - 0.4).abs() < 1e-6);
        // 12 blocks out (6 in the kernel) the contribution is gone.
        assert_eq!(at(22, 5, 5), 0.0);
        assert_eq!(at(5, 22, 5), 0.0);
    }

    #[test]
    fn encapsulate_is_zero_outside_the_affected_box() {
        let b = encapsulating(BoundingBox::new(0, 0, 0, 10, 10, 10));
        assert_eq!(b.density(200, 5, 5), 0.0);
    }

    #[test]
    fn bury_is_measured_from_the_ground_not_the_box_bottom() {
        let bb = BoundingBox::new(0, 0, 0, 10, 10, 10);
        let bury = Beardifier {
            rigids: vec![Rigid { bb, adaptation: Adaptation::Bury, ground_level_delta: 4 }],
            junctions: Vec::new(),
            affected: Some(bb.inflated(24)),
        };
        // At the ground (y = 4) with dx = dz = 0 the contribution is 1.0; encapsulate would give 0.8 here.
        assert!((bury.density(5, 4, 5) - 1.0).abs() < 1e-6);
    }
}
