//! Pure functions of the seed and the horizontal position: height, climate, biome and
//! surface kind. Nothing here looks at generated blocks, so any chunk can ask about
//! any column (needed for features that cross chunk borders).

use crate::noise::{Fbm, hash, mix, smoothstep};

/// Sea level as a block Y: water occupies `y <= SEA_LEVEL - 1`.
pub const SEA_LEVEL: i32 = 63;
/// Top water block.
pub(crate) const WATER_TOP: i32 = SEA_LEVEL - 1;

/// Biomes the generator produces. Names are entries of `minecraft:worldgen/biome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Biome {
    Plains,
    Forest,
    BirchForest,
    Taiga,
    SnowyTaiga,
    SnowyPlains,
    Desert,
    Ocean,
    DeepOcean,
    ColdOcean,
    DeepColdOcean,
    FrozenOcean,
    DeepFrozenOcean,
    LukewarmOcean,
    DeepLukewarmOcean,
    WarmOcean,
    Beach,
    SnowyBeach,
    River,
    FrozenRiver,
    StonyPeaks,
    FrozenPeaks,
}

impl Biome {
    pub const ALL: [Biome; 22] = [
        Biome::Plains,
        Biome::Forest,
        Biome::BirchForest,
        Biome::Taiga,
        Biome::SnowyTaiga,
        Biome::SnowyPlains,
        Biome::Desert,
        Biome::Ocean,
        Biome::DeepOcean,
        Biome::ColdOcean,
        Biome::DeepColdOcean,
        Biome::FrozenOcean,
        Biome::DeepFrozenOcean,
        Biome::LukewarmOcean,
        Biome::DeepLukewarmOcean,
        Biome::WarmOcean,
        Biome::Beach,
        Biome::SnowyBeach,
        Biome::River,
        Biome::FrozenRiver,
        Biome::StonyPeaks,
        Biome::FrozenPeaks,
    ];

    /// Registry name, e.g. `minecraft:birch_forest`.
    pub const fn name(self) -> &'static str {
        match self {
            Biome::Plains => "minecraft:plains",
            Biome::Forest => "minecraft:forest",
            Biome::BirchForest => "minecraft:birch_forest",
            Biome::Taiga => "minecraft:taiga",
            Biome::SnowyTaiga => "minecraft:snowy_taiga",
            Biome::SnowyPlains => "minecraft:snowy_plains",
            Biome::Desert => "minecraft:desert",
            Biome::Ocean => "minecraft:ocean",
            Biome::DeepOcean => "minecraft:deep_ocean",
            Biome::ColdOcean => "minecraft:cold_ocean",
            Biome::DeepColdOcean => "minecraft:deep_cold_ocean",
            Biome::FrozenOcean => "minecraft:frozen_ocean",
            Biome::DeepFrozenOcean => "minecraft:deep_frozen_ocean",
            Biome::LukewarmOcean => "minecraft:lukewarm_ocean",
            Biome::DeepLukewarmOcean => "minecraft:deep_lukewarm_ocean",
            Biome::WarmOcean => "minecraft:warm_ocean",
            Biome::Beach => "minecraft:beach",
            Biome::SnowyBeach => "minecraft:snowy_beach",
            Biome::River => "minecraft:river",
            Biome::FrozenRiver => "minecraft:frozen_river",
            Biome::StonyPeaks => "minecraft:stony_peaks",
            Biome::FrozenPeaks => "minecraft:frozen_peaks",
        }
    }

    pub(crate) fn is_frozen_water(self) -> bool {
        matches!(
            self,
            Biome::FrozenOcean | Biome::DeepFrozenOcean | Biome::FrozenRiver
        )
    }

    pub fn is_ocean(self) -> bool {
        matches!(
            self,
            Biome::Ocean
                | Biome::DeepOcean
                | Biome::ColdOcean
                | Biome::DeepColdOcean
                | Biome::FrozenOcean
                | Biome::DeepFrozenOcean
                | Biome::LukewarmOcean
                | Biome::DeepLukewarmOcean
                | Biome::WarmOcean
        )
    }
}

/// How the top layers of a column look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Surface {
    Grass,
    SnowyGrass,
    Podzol,
    DesertSand,
    BeachSand,
    SeaSand,
    Gravel,
    Clay,
    Stone,
    Snowcap,
}

impl Surface {
    /// Plants and trees can root here.
    pub(crate) fn is_soil(self) -> bool {
        matches!(self, Surface::Grass | Surface::SnowyGrass | Surface::Podzol)
    }
}

/// Raw per-column terrain values.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    pub h: i32,
    pub cont: f64,
    pub temp: f64,
    pub humid: f64,
    pub variant: f64,
    pub river: f64,
    pub mount: f64,
}

/// Everything the generator decides per column.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Column {
    pub h: i32,
    pub biome: Biome,
    pub surface: Surface,
    pub steep: bool,
    /// Highest Y that caves may carve in this column.
    pub cave_top: i32,
    /// A cave mouth may open here: the surface is carved and wider tunnels are allowed.
    pub entrance: bool,
    /// Low-frequency noise used for patches (sand/gravel/podzol/ice).
    pub patch: f64,
}

pub(crate) struct Terrain {
    seed: u64,
    warp_x: Fbm,
    warp_z: Fbm,
    cont: Fbm,
    hills: Fbm,
    peaks: Fbm,
    ridge: Fbm,
    river: Fbm,
    temp: Fbm,
    humid: Fbm,
    variant: Fbm,
    patch: Fbm,
    entrance: Fbm,
}

/// Continentalness to base height (smoothly interpolated knots).
const SPLINE: [(f64, f64); 10] = [
    (-1.0, 16.0),
    (-0.6, 28.0),
    (-0.35, 42.0),
    (-0.18, 54.0),
    (-0.08, 60.5),
    (0.0, 63.8),
    (0.08, 66.0),
    (0.3, 71.0),
    (0.6, 76.0),
    (1.0, 82.0),
];

fn base_height(c: f64) -> f64 {
    for w in SPLINE.windows(2) {
        let ((c0, h0), (c1, h1)) = (w[0], w[1]);
        if c <= c1 {
            return mix(h0, h1, smoothstep(c0, c1, c));
        }
    }
    SPLINE[SPLINE.len() - 1].1
}

impl Terrain {
    pub(crate) fn new(seed: u64) -> Self {
        Self {
            seed,
            warp_x: Fbm::new(seed, 1, 2),
            warp_z: Fbm::new(seed, 2, 2),
            cont: Fbm::new(seed, 3, 4),
            hills: Fbm::new(seed, 4, 4),
            peaks: Fbm::new(seed, 5, 3),
            ridge: Fbm::new(seed, 6, 3),
            river: Fbm::new(seed, 7, 3),
            temp: Fbm::new(seed, 8, 2),
            humid: Fbm::new(seed, 9, 2),
            variant: Fbm::new(seed, 10, 2),
            patch: Fbm::new(seed, 11, 2),
            entrance: Fbm::new(seed, 12, 2),
        }
    }

    pub(crate) fn sample(&self, wx: i32, wz: i32) -> Sample {
        let (x, z) = (f64::from(wx), f64::from(wz));
        let xw = x + 70.0 * self.warp_x.get2(x / 260.0, z / 260.0);
        let zw = z + 70.0 * self.warp_z.get2(x / 260.0, z / 260.0);

        let cont = self.cont.get2(xw / 1100.0, zw / 1100.0);
        let land = smoothstep(-0.1, 0.25, cont);
        let mut h = base_height(cont);
        h += self.hills.get2(x / 120.0, z / 120.0) * mix(3.5, 16.0, land);

        let pk = self.peaks.get2(xw / 650.0, zw / 650.0);
        let mount = smoothstep(0.05, 0.4, pk) * smoothstep(0.1, 0.4, cont);
        if mount > 0.0 {
            let r = 1.0 - self.ridge.get2(x / 260.0, z / 260.0).abs();
            h += mount * (24.0 + 92.0 * r * r);
        }

        let rv = self.river.get2(xw / 450.0, zw / 450.0).abs();
        let river = (1.0 - smoothstep(0.015, 0.085, rv))
            * smoothstep(-0.04, 0.12, cont)
            * (1.0 - mount.min(1.0));
        if river > 0.0 && h > 57.0 {
            h = mix(h, 57.0, river);
        }

        Sample {
            h: (h.round() as i32).clamp(-40, 300),
            cont,
            temp: self.temp.get2(xw / 850.0, zw / 850.0),
            humid: self.humid.get2(xw / 600.0, zw / 600.0),
            variant: self.variant.get2(x / 300.0, z / 300.0),
            river,
            mount,
        }
    }

    pub(crate) fn patch(&self, wx: i32, wz: i32) -> f64 {
        self.patch.get2(f64::from(wx) / 22.0, f64::from(wz) / 22.0)
    }

    pub(crate) fn biome_of(&self, s: &Sample) -> Biome {
        let t = s.temp - f64::from((s.h - 100).max(0)) * 0.006;
        if s.h < WATER_TOP {
            if s.river > 0.25 {
                return if t < -0.3 {
                    Biome::FrozenRiver
                } else {
                    Biome::River
                };
            }
            let deep = s.h < 46;
            return match (t, deep) {
                (t, true) if t < -0.45 => Biome::DeepFrozenOcean,
                (t, false) if t < -0.45 => Biome::FrozenOcean,
                (t, true) if t < -0.2 => Biome::DeepColdOcean,
                (t, false) if t < -0.2 => Biome::ColdOcean,
                (t, true) if t < 0.3 => Biome::DeepOcean,
                (t, false) if t < 0.3 => Biome::Ocean,
                (t, true) if t < 0.5 => Biome::DeepLukewarmOcean,
                (t, false) if t < 0.5 => Biome::LukewarmOcean,
                _ => Biome::WarmOcean,
            };
        }
        if s.h <= WATER_TOP + 1 && s.river > 0.45 {
            return if t < -0.3 {
                Biome::FrozenRiver
            } else {
                Biome::River
            };
        }
        if s.mount > 0.4 && s.h >= 100 {
            return if t < -0.25 {
                Biome::FrozenPeaks
            } else {
                Biome::StonyPeaks
            };
        }
        if s.h <= 65 && s.cont < -0.01 && s.river < 0.25 {
            return if t < -0.45 {
                Biome::SnowyBeach
            } else {
                Biome::Beach
            };
        }
        if t < -0.45 {
            if s.humid > -0.1 {
                Biome::SnowyTaiga
            } else {
                Biome::SnowyPlains
            }
        } else if t < -0.2 {
            if s.humid > -0.15 {
                Biome::Taiga
            } else {
                Biome::Plains
            }
        } else if t > 0.28 && s.humid < 0.12 {
            Biome::Desert
        } else if s.humid > 0.05 {
            if s.variant > 0.0 {
                Biome::Forest
            } else {
                Biome::BirchForest
            }
        } else {
            Biome::Plains
        }
    }

    fn surface_of(&self, biome: Biome, patch: f64, steep: bool) -> Surface {
        match biome {
            Biome::Ocean | Biome::DeepOcean => {
                if patch > 0.3 {
                    Surface::Gravel
                } else if biome == Biome::Ocean {
                    Surface::SeaSand
                } else {
                    Surface::Gravel
                }
            }
            Biome::ColdOcean
            | Biome::DeepColdOcean
            | Biome::FrozenOcean
            | Biome::DeepFrozenOcean => Surface::Gravel,
            Biome::LukewarmOcean | Biome::DeepLukewarmOcean | Biome::WarmOcean => {
                if patch > 0.55 {
                    Surface::Gravel
                } else {
                    Surface::SeaSand
                }
            }
            Biome::River | Biome::FrozenRiver => {
                if patch > 0.3 {
                    Surface::Gravel
                } else if patch < -0.35 {
                    Surface::Clay
                } else {
                    Surface::SeaSand
                }
            }
            Biome::Beach | Biome::SnowyBeach => Surface::BeachSand,
            Biome::Desert => Surface::DesertSand,
            Biome::StonyPeaks => Surface::Stone,
            Biome::FrozenPeaks => Surface::Snowcap,
            Biome::Plains | Biome::Forest | Biome::BirchForest => {
                if steep {
                    Surface::Stone
                } else {
                    Surface::Grass
                }
            }
            Biome::Taiga => {
                if steep {
                    Surface::Stone
                } else if patch > 0.3 {
                    Surface::Podzol
                } else {
                    Surface::Grass
                }
            }
            Biome::SnowyTaiga | Biome::SnowyPlains => {
                if steep {
                    Surface::Stone
                } else {
                    Surface::SnowyGrass
                }
            }
        }
    }

    /// Column data around (`wx`, `wz`); `get` supplies samples for the 3x3 neighbourhood.
    pub(crate) fn column(&self, wx: i32, wz: i32, get: &dyn Fn(i32, i32) -> Sample) -> Column {
        let s = get(wx, wz);
        let mut min_h = s.h;
        let mut max_drop = 0;
        for dz in -1..=1 {
            for dx in -1..=1 {
                if dx == 0 && dz == 0 {
                    continue;
                }
                let n = get(wx + dx, wz + dz);
                min_h = min_h.min(n.h);
                if dx == 0 || dz == 0 {
                    max_drop = max_drop.max((s.h - n.h).abs());
                }
            }
        }
        let steep = max_drop >= 3;
        let biome = self.biome_of(&s);
        let patch = self.patch(wx, wz);
        let surface = self.surface_of(biome, patch, steep);
        let entrance_noise = self
            .entrance
            .get2(f64::from(wx) / 26.0, f64::from(wz) / 26.0);
        let entrance = entrance_noise > 0.45
            && min_h >= 67
            && (surface.is_soil() || surface == Surface::Stone);
        let cave_top = if entrance { s.h } else { min_h - 6 };
        Column {
            h: s.h,
            biome,
            surface,
            steep,
            cave_top,
            entrance,
            patch,
        }
    }

    /// Hash of (`wx`, `wz`) for per-column random decisions.
    pub(crate) fn column_hash(&self, wx: i32, wz: i32, salt: i64) -> u64 {
        hash(self.seed, i64::from(wx), i64::from(wz), salt, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spline_is_monotonic() {
        let mut last = f64::MIN;
        for i in -100..=100 {
            let h = base_height(f64::from(i) / 100.0);
            assert!(h >= last - 1e-9);
            last = h;
        }
    }
}
