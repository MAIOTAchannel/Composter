//! The world border of every dimension (`WorldBorder`, `data/minecraft/world_border.dat`).
//!
//! In 26.3 the border is no longer a part of `level.dat`: every dimension has its own saved-data
//! file below `dimensions/minecraft/<dimension>/data/minecraft/` (`LevelDatToSavedDataFileFix`
//! splits an old `level.dat` border into the overworld, nether and end files). A border has a
//! centre, a size (a static one or one that moves linearly over some ticks), a damage buffer
//! (`safe_zone`), the damage per block outside of it, and the warning distance and time the client
//! tints its screen for.
//!
//! The border is kept per dimension in [`Game::borders`] (not swapped with the world: its state
//! is tiny). Java clients get the `Initialize`/`Size`/`Lerp`/`Center`/`Warning*` packets
//! ([`BorderUpdate`]); Bedrock has no border screen effect, so Bedrock clients are only held back
//! by the server: moves outside the border are corrected (movement), blocks cannot be used or
//! placed outside it (`place`), and a player who stands outside takes damage.

use composter_world::Dimension;
use composter_world::persist::BorderData;

use super::Game;
use crate::extension::DamageCause;
use crate::session::{BorderUpdate, ViewUpdate};

/// `WorldBorder.MAX_SIZE`.
pub(super) fn max_size() -> f64 {
    f64::from(5.999_997E7_f32)
}
/// `WorldBorder.MAX_CENTER_COORDINATE`.
pub(super) const MAX_CENTER: f64 = 2.999_998_4E7;
/// `MinecraftServer.getAbsoluteMaxWorldSize` (the `max-world-size` property).
pub(super) const ABSOLUTE_MAX_SIZE: i32 = 29_999_984;

/// `WorldBorder.BorderExtent`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Extent {
    Static {
        size: f64,
    },
    Moving {
        from: f64,
        to: f64,
        duration: i64,
        /// Ticks until `to` is reached.
        left: i64,
        size: f64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Border {
    pub absolute_max_size: i32,
    pub center_x: f64,
    pub center_z: f64,
    pub damage_per_block: f64,
    pub safe_zone: f64,
    pub warning_blocks: i32,
    pub warning_time: i32,
    extent: Extent,
    /// Changed since it was last written.
    pub dirty: bool,
}

impl Default for Border {
    fn default() -> Self {
        Self::from_data(&BorderData::default(), 0)
    }
}

impl Border {
    /// `WorldBorder.applyInitialSettings`.
    pub fn from_data(data: &BorderData, _game_time: u64) -> Self {
        let mut border = Self {
            absolute_max_size: ABSOLUTE_MAX_SIZE,
            center_x: data.center_x,
            center_z: data.center_z,
            damage_per_block: data.damage_per_block,
            safe_zone: data.safe_zone,
            warning_blocks: data.warning_blocks,
            warning_time: data.warning_time,
            extent: Extent::Static { size: data.size },
            dirty: false,
        };
        if data.lerp_time > 0 {
            border.lerp(data.size, data.lerp_target, data.lerp_time);
            border.dirty = false;
        }
        border
    }

    /// `WorldBorder.Settings(worldBorder)`.
    pub fn data(&self) -> BorderData {
        BorderData {
            center_x: self.center_x,
            center_z: self.center_z,
            damage_per_block: self.damage_per_block,
            safe_zone: self.safe_zone,
            warning_blocks: self.warning_blocks,
            warning_time: self.warning_time,
            size: self.size(),
            lerp_time: self.lerp_ticks(),
            lerp_target: self.lerp_target(),
        }
    }

    pub fn size(&self) -> f64 {
        match self.extent {
            Extent::Static { size } | Extent::Moving { size, .. } => size,
        }
    }

    /// Ticks the current size change has left (0 when the border is not moving).
    pub fn lerp_ticks(&self) -> i64 {
        match self.extent {
            Extent::Static { .. } => 0,
            Extent::Moving { left, .. } => left,
        }
    }

    pub fn lerp_target(&self) -> f64 {
        match self.extent {
            Extent::Static { size } => size,
            Extent::Moving { to, .. } => to,
        }
    }

    pub fn set_size(&mut self, size: f64) {
        self.extent = Extent::Static { size };
        self.dirty = true;
    }

    /// `WorldBorder.lerpSizeBetween`.
    pub fn lerp(&mut self, from: f64, to: f64, ticks: i64) {
        self.extent = if from == to || ticks <= 0 {
            Extent::Static { size: to }
        } else {
            Extent::Moving {
                from,
                to,
                duration: ticks,
                left: ticks,
                size: from,
            }
        };
        self.dirty = true;
    }

    pub fn set_center(&mut self, x: f64, z: f64) {
        self.center_x = x;
        self.center_z = z;
        self.dirty = true;
    }

    /// `WorldBorder.tick`: one tick of a moving border.
    pub fn tick(&mut self) {
        if let Extent::Moving {
            from,
            to,
            duration,
            left,
            ..
        } = self.extent
        {
            let left = left - 1;
            self.dirty = true;
            self.extent = if left <= 0 {
                Extent::Static { size: to }
            } else {
                let progress = (duration - left) as f64 / duration as f64;
                Extent::Moving {
                    from,
                    to,
                    duration,
                    left,
                    size: from + (to - from) * progress,
                }
            };
        }
    }

    fn limit(&self, v: f64) -> f64 {
        v.clamp(-f64::from(self.absolute_max_size), f64::from(self.absolute_max_size))
    }

    pub fn min_x(&self) -> f64 {
        self.limit(self.center_x - self.size() / 2.0)
    }
    pub fn max_x(&self) -> f64 {
        self.limit(self.center_x + self.size() / 2.0)
    }
    pub fn min_z(&self) -> f64 {
        self.limit(self.center_z - self.size() / 2.0)
    }
    pub fn max_z(&self) -> f64 {
        self.limit(self.center_z + self.size() / 2.0)
    }

    /// `isWithinBounds(x, z)`.
    pub fn contains(&self, x: f64, z: f64) -> bool {
        x >= self.min_x() && x < self.max_x() && z >= self.min_z() && z < self.max_z()
    }

    /// `isWithinBounds(AABB)`: a body of `half_width` around `(x, z)`.
    pub fn contains_body(&self, x: f64, z: f64, half_width: f64) -> bool {
        let e = 1.0E-5;
        self.contains(x - half_width, z - half_width)
            && self.contains(x + half_width - e, z + half_width - e)
    }

    /// `getDistanceToBorder`: negative outside.
    pub fn distance(&self, x: f64, z: f64) -> f64 {
        (x - self.min_x())
            .min(self.max_x() - x)
            .min(z - self.min_z())
            .min(self.max_z() - z)
    }

    /// `clampVec3ToBound` for the horizontal axes.
    pub fn clamp(&self, x: f64, z: f64) -> (f64, f64) {
        let e = f64::from(1.0E-5_f32);
        (
            x.clamp(self.min_x(), (self.max_x() - e).max(self.min_x())),
            z.clamp(self.min_z(), (self.max_z() - e).max(self.min_z())),
        )
    }

    /// `ClientboundInitializeBorderPacket`.
    pub fn initialize(&self) -> BorderUpdate {
        BorderUpdate::Initialize {
            center_x: self.center_x,
            center_z: self.center_z,
            old_size: self.size(),
            new_size: self.lerp_target(),
            lerp_ticks: self.lerp_ticks(),
            absolute_max_size: self.absolute_max_size,
            warning_blocks: self.warning_blocks,
            warning_ticks: self.warning_time,
        }
    }
}

/// Half the width of a player's body.
const PLAYER_HALF_WIDTH: f64 = 0.3;


impl Game {
    /// The border of the active dimension.
    pub(super) fn border(&self) -> &Border {
        &self.borders[self.dim.index()]
    }

    /// Whether `(x, z)` is inside the border of the active dimension.
    pub(super) fn in_border(&self, x: f64, z: f64) -> bool {
        self.border().contains(x, z)
    }

    /// Reads the stored borders (startup only, before any player exists).
    pub(super) fn apply_loaded_borders(
        &mut self,
        stored: Vec<(
            Dimension,
            Result<Option<BorderData>, composter_world::StorageError>,
        )>,
    ) {
        for (dim, result) in stored {
            match result {
                Ok(Some(data)) => {
                    self.borders[dim.index()] = Border::from_data(&data, self.world.age);
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::error!(%error, ?dim,
                        "cannot read the world border; using the default and not saving it this session");
                    self.border_persist[dim.index()] = false;
                }
            }
            self.borders[dim.index()].absolute_max_size = self.config.max_world_size.clamp(1, ABSOLUTE_MAX_SIZE);
        }
    }

    /// Queues the write of every border that changed.
    pub(super) fn save_borders(&mut self) {
        for dim in Dimension::ALL {
            let i = dim.index();
            if !self.border_persist[i] || !self.borders[i].dirty {
                continue;
            }
            self.borders[i].dirty = false;
            let data = self.borders[i].data();
            self.overworld_cache().io.save_border(dim, data);
        }
    }

    /// `ServerLevel.tick`: `getWorldBorder().tick()` for the active dimension.
    pub(super) fn tick_world_border(&mut self) {
        let dim = self.dim;
        self.borders[dim.index()].tick();
    }

    /// The border is a wall for items and mobs (`Entity.collideBoundingBox` adds its shape): one
    /// that crosses the line is put back with the outward speed gone. What is already well
    /// outside (a shrinking border, a spawn by command) is left alone.
    pub(super) fn confine_to_border(&mut self) {
        let border = self.border().clone();
        let e = f64::from(1.0E-5_f32);
        let confine = |x: &mut f64, z: &mut f64, vx: &mut f64, vz: &mut f64, half: f64| {
            if border.contains_body(*x, *z, half) || border.distance(*x, *z) < -(half + 1.0) {
                return;
            }
            if *x - half < border.min_x() {
                *x = border.min_x() + half;
                *vx = vx.max(0.0);
            } else if *x + half >= border.max_x() {
                *x = border.max_x() - half - e;
                *vx = vx.min(0.0);
            }
            if *z - half < border.min_z() {
                *z = border.min_z() + half;
                *vz = vz.max(0.0);
            } else if *z + half >= border.max_z() {
                *z = border.max_z() - half - e;
                *vz = vz.min(0.0);
            }
        };
        for item in self.items.values_mut() {
            let p = &mut item.position;
            let v = &mut item.velocity;
            confine(&mut p.x, &mut p.z, &mut v.x, &mut v.z, 0.125);
        }
        for mob in self.mobs.values_mut() {
            let bx = mob.bbox();
            let half = (bx.max[0] - bx.min[0]) / 2.0;
            let p = &mut mob.position;
            let v = &mut mob.velocity;
            confine(&mut p.x, &mut p.z, &mut v.x, &mut v.z, half);
        }
    }

    /// Tells every player in `dim` about a border change.
    pub(super) fn send_border_update(&mut self, dim: Dimension, update: BorderUpdate) {
        for p in &mut self.players {
            if p.dim == dim && p.border_view.is_none() {
                p.send(ViewUpdate::Border(update));
            }
        }
    }

    /// The whole border of the player's dimension, for a joining or arriving player.
    pub(super) fn send_border_init(&mut self, i: usize) {
        let update = self.players[i]
            .border_view
            .unwrap_or_else(|| self.borders[self.players[i].dim.index()].initialize());
        self.players[i].send(ViewUpdate::Border(update));
    }

    /// `LivingEntity.baseTick`: a player whose body leaves the border takes damage once it is
    /// further out than the damage buffer.
    pub(super) fn tick_border_damage(&mut self, i: usize) {
        let p = &self.players[i];
        if p.dead || !p.here || !p.loaded {
            return;
        }
        let border = self.border();
        if border.contains_body(p.position.x, p.position.z, PLAYER_HALF_WIDTH) {
            return;
        }
        let dist = border.distance(p.position.x, p.position.z) + border.safe_zone;
        let per_block = border.damage_per_block;
        if dist < 0.0 && per_block > 0.0 {
            let amount = ((-dist * per_block).floor() as f32).max(1.0);
            self.damage_player(i, DamageCause::Border, amount);
        }
    }

    /// Keeps a movement of a player inside the border: a step that ends outside is turned back
    /// unless it brings a player who is outside already closer to the border. Returns the
    /// position the player may have, which differs from `target` when it must be corrected.
    pub(super) fn border_limited_move(
        &self,
        i: usize,
        target: crate::session::Position,
    ) -> crate::session::Position {
        let p = &self.players[i];
        let border = &self.borders[p.dim.index()];
        if border.contains_body(target.x, target.z, PLAYER_HALF_WIDTH) {
            return target;
        }
        let was_inside = border.contains_body(p.position.x, p.position.z, PLAYER_HALF_WIDTH);
        let closer = border.distance(target.x, target.z) > border.distance(p.position.x, p.position.z);
        if !was_inside && closer {
            return target;
        }
        let (x, z) = border.clamp(target.x, target.z);
        // Outside already and not getting closer: stay where the player is.
        if !was_inside {
            return p.position;
        }
        // Keep the body inside, not only the centre.
        let (x, z) = (
            x.clamp(border.min_x() + PLAYER_HALF_WIDTH, (border.max_x() - PLAYER_HALF_WIDTH).max(border.min_x() + PLAYER_HALF_WIDTH)),
            z.clamp(border.min_z() + PLAYER_HALF_WIDTH, (border.max_z() - PLAYER_HALF_WIDTH).max(border.min_z() + PLAYER_HALF_WIDTH)),
        );
        crate::session::Position {
            x,
            y: target.y,
            z,
        }
    }

    /// The border of `dim`.
    pub(super) fn border_of(&self, dim: Dimension) -> &Border {
        &self.borders[dim.index()]
    }

    /// `WorldBorder.setSize` / `lerpSizeBetween` and the packets for it: a positive `ticks`
    /// moves the border there, otherwise it jumps.
    pub(super) fn set_border_size(&mut self, dim: Dimension, to: f64, ticks: i64) {
        let border = &mut self.borders[dim.index()];
        let from = border.size();
        if ticks > 0 && from != to {
            border.lerp(from, to, ticks);
            self.send_border_update(
                dim,
                BorderUpdate::Lerp {
                    old_size: from,
                    new_size: to,
                    ticks,
                },
            );
        } else {
            border.set_size(to);
            self.send_border_update(dim, BorderUpdate::Size(to));
        }
    }

    pub(super) fn set_border_center(&mut self, dim: Dimension, x: f64, z: f64) {
        self.borders[dim.index()].set_center(x, z);
        self.send_border_update(dim, BorderUpdate::Center { x, z });
    }

    pub(super) fn set_border_damage(&mut self, dim: Dimension, per_block: f64, safe_zone: f64) {
        let border = &mut self.borders[dim.index()];
        border.damage_per_block = per_block;
        border.safe_zone = safe_zone;
        border.dirty = true;
    }

    pub(super) fn set_border_warning(&mut self, dim: Dimension, blocks: i32, ticks: i32) {
        let border = &mut self.borders[dim.index()];
        let (old_blocks, old_ticks) = (border.warning_blocks, border.warning_time);
        border.warning_blocks = blocks;
        border.warning_time = ticks;
        border.dirty = true;
        if old_ticks != ticks {
            self.send_border_update(dim, BorderUpdate::WarningTime(ticks));
        }
        if old_blocks != blocks {
            self.send_border_update(dim, BorderUpdate::WarningBlocks(blocks));
        }
    }
}

#[cfg(test)]
mod max_world_size_tests {
    use super::Border;
    use crate::session::BorderUpdate;

    #[test]
    fn limit_applies_to_bounds_and_client_packet() {
        let border = Border { absolute_max_size: 100, ..Border::default() };
        assert!(border.contains(99.0, -100.0));
        assert!(!border.contains(100.0, 0.0));
        assert!(!border.contains(0.0, -101.0));
        assert!(matches!(border.initialize(), BorderUpdate::Initialize { absolute_max_size: 100, .. }));
    }
}
