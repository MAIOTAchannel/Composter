//! Respawn points: where a player comes back after dying, and where a new player starts.
//!
//! A player's respawn point (`ServerPlayer.RespawnConfig`, the `respawn` compound of the player
//! file) is a block in a dimension: a bed or respawn anchor, or a point forced by `/spawnpoint`.
//! On respawn the block is checked again ([`Game::find_respawn`]); a bed needs a free spot next
//! to it (`AbstractBedBlock.findStandUpPosition`, built on `DismountHelper`), an anchor needs
//! charge and a free spot around it (and loses one charge), a forced point only needs to be free.
//! Without a usable block the player comes back at the world spawn and is told so.
//!
//! New players are placed on a random suitable column within the `spawn_radius` of the world spawn
//! (`PlayerSpawnFinder`).

use composter_data::blocks::{self, FluidKind};
use composter_world::persist::RespawnData;
use composter_world::{BlockPos, BlockState, Dimension};

use super::Game;
use super::phys::{Bx, visit_static};
use crate::extension::{Event, SpawnChangeCause};
use crate::session::{Position, Rotation, ViewUpdate};

/// Horizontal step of a facing: `(dx, dz)`.
pub(super) type Step = (i32, i32);

pub(super) const NORTH: Step = (0, -1);
pub(super) const EAST: Step = (1, 0);
pub(super) const SOUTH: Step = (0, 1);
pub(super) const WEST: Step = (-1, 0);

pub(super) fn step_of(facing: &str) -> Option<Step> {
    Some(match facing {
        "north" => NORTH,
        "east" => EAST,
        "south" => SOUTH,
        "west" => WEST,
        _ => return None,
    })
}

fn clockwise((dx, dz): Step) -> Step {
    (-dz, dx)
}

fn opposite((dx, dz): Step) -> Step {
    (-dx, -dz)
}

/// `Direction.isFacingAngle`.
fn facing_angle((dx, dz): Step, yaw: f32) -> bool {
    let rad = yaw * (std::f32::consts::PI / 180.0);
    let (vx, vz) = (-rad.sin(), rad.cos());
    dx as f32 * vx + dz as f32 * vz > 0.0
}

/// What kind of block a respawn point is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SpawnKind {
    Bed,
    Anchor,
}

/// What [`Game::respawn`] gets from a respawn point.
pub(super) struct RespawnTarget {
    pub dim: Dimension,
    pub position: Position,
    pub rotation: Rotation,
    /// The player's own respawn block was missing or obstructed.
    pub missing: bool,
    /// A bed or an anchor the position came from (`None`: the world spawn or a forced point).
    pub kind: Option<SpawnKind>,
}

/// `ServerPlayer.RespawnPosAngle.calculateLookAtYaw`.
fn look_at_yaw(position: Position, at: BlockPos) -> f32 {
    let dx = f64::from(at.x) + 0.5 - position.x;
    let dz = f64::from(at.z) + 0.5 - position.z;
    let yaw = dz.atan2(dx).to_degrees() - 90.0;
    wrap_degrees(yaw as f32)
}

pub(super) fn wrap_degrees(angle: f32) -> f32 {
    let mut a = angle % 360.0;
    if a >= 180.0 {
        a -= 360.0;
    }
    if a < -180.0 {
        a += 360.0;
    }
    a
}

/// Blocks a player does not stand next to willingly (`EntityType.isBlockDangerous`).
fn dangerous(state: BlockState) -> bool {
    if blocks::fluid(state).is_some_and(|f| f.kind == FluidKind::Lava) {
        return true;
    }
    matches!(
        blocks::name(state),
        Some(
            "minecraft:fire"
                | "minecraft:soul_fire"
                | "minecraft:wither_rose"
                | "minecraft:sweet_berry_bush"
                | "minecraft:cactus"
                | "minecraft:powder_snow"
                | "minecraft:lava_cauldron"
        )
    ) || (matches!(
        blocks::name(state),
        Some("minecraft:campfire" | "minecraft:soul_campfire")
    ) && blocks::properties(state).any(|p| p == ("lit", "true")))
}

/// `BlockTags.CLIMBABLE` or an open trapdoor: `DismountHelper.nonClimbableShape` ignores them.
fn climbable(state: BlockState) -> bool {
    let Some(name) = blocks::name(state) else {
        return false;
    };
    matches!(
        name,
        "minecraft:ladder"
            | "minecraft:vine"
            | "minecraft:scaffolding"
            | "minecraft:weeping_vines"
            | "minecraft:weeping_vines_plant"
            | "minecraft:twisting_vines"
            | "minecraft:twisting_vines_plant"
            | "minecraft:cave_vines"
            | "minecraft:cave_vines_plant"
    ) || (name.ends_with("_trapdoor") && blocks::properties(state).any(|p| p == ("open", "true")))
}

/// `BlockBehaviour.isPossibleToRespawnInThis`: not solid and not a liquid.
fn possible_to_respawn_in(state: BlockState) -> bool {
    !blocks::is_solid(state) && blocks::fluid(state).is_none()
}

impl Game {
    /// The top of the collision shape of `pos` for `DismountHelper`: `None` when empty.
    fn dismount_shape_top(&self, pos: BlockPos) -> Option<f64> {
        let state = self.block_at(pos)?;
        if climbable(state) {
            return None;
        }
        blocks::collision_boxes(state)
            .iter()
            .map(|b| b.max_y)
            .reduce(f64::max)
    }

    /// `DismountHelper.findSafeDismountLocation` for a player.
    pub(super) fn safe_dismount(&self, pos: BlockPos, check_dangerous: bool) -> Option<Position> {
        let state = self.block_at(pos)?;
        if check_dangerous && dangerous(state) {
            return None;
        }
        let below = pos.offset_y(-1);
        let floor = match self.dismount_shape_top(pos) {
            Some(top) => top,
            None => match self.dismount_shape_top(below) {
                Some(top) if top >= 1.0 => top - 1.0,
                _ => return None,
            },
        };
        if floor >= 1.0 {
            return None;
        }
        if check_dangerous
            && floor <= 0.0
            && self.block_at(below).is_some_and(dangerous)
        {
            return None;
        }
        let position = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + floor,
            z: f64::from(pos.z) + 0.5,
        };
        let body = Bx::around(position, 0.6, 1.8);
        let mut free = true;
        visit_static(
            &body,
            |p| self.block_at(p),
            |_, b| {
                if b.intersects(&body) {
                    free = false;
                }
            },
        );
        if !free {
            return None;
        }
        // `BlockTags.INVALID_SPAWN_INSIDE`.
        let invalid = |s: Option<BlockState>| {
            s.and_then(blocks::name)
                .is_some_and(|n| matches!(n, "minecraft:end_portal" | "minecraft:end_gateway"))
        };
        if invalid(Some(state)) || invalid(self.block_at(pos.offset_y(1))) {
            return None;
        }
        self.border()
            .contains_body(position.x, position.z, 0.3)
            .then_some(position)
    }

    #[allow(clippy::too_many_arguments)]
    fn stand_up_at(
        &self,
        base: BlockPos,
        offsets: &[Step],
        check_dangerous: bool,
    ) -> Option<Position> {
        offsets.iter().find_map(|&(ox, oz)| {
            self.safe_dismount(BlockPos::new(base.x + ox, base.y, base.z + oz), check_dangerous)
        })
    }

    /// `AbstractBedBlock.findStandUpPosition`: where a player gets up from the bed whose head is
    /// at `head`. `forward` is the bed's facing (from the foot to the head).
    pub(super) fn bed_stand_up(&self, head: BlockPos, forward: Step, yaw: f32) -> Option<Position> {
        let right = clockwise(forward);
        let side = if facing_angle(right, yaw) {
            opposite(right)
        } else {
            right
        };
        let (fx, fz) = forward;
        let (sx, sz) = side;
        let surround: [Step; 10] = [
            (sx, sz),
            (sx - fx, sz - fz),
            (sx - fx * 2, sz - fz * 2),
            (-fx * 2, -fz * 2),
            (-sx - fx * 2, -sz - fz * 2),
            (-sx - fx, -sz - fz),
            (-sx, -sz),
            (-sx + fx, -sz + fz),
            (fx, fz),
            (sx + fx, sz + fz),
        ];
        let above: [Step; 2] = [(0, 0), (-fx, -fz)];
        let below = head.offset_y(-1);
        let bunk = self
            .block_at(below)
            .and_then(blocks::name)
            .is_some_and(|n| n.ends_with("_bed"));
        if bunk {
            return self
                .stand_up_at(head, &surround, true)
                .or_else(|| self.stand_up_at(below, &surround, true))
                .or_else(|| self.stand_up_at(head, &above, true))
                .or_else(|| self.stand_up_at(head, &surround, false))
                .or_else(|| self.stand_up_at(below, &surround, false))
                .or_else(|| self.stand_up_at(head, &above, false));
        }
        let all: Vec<Step> = surround.iter().chain(above.iter()).copied().collect();
        self.stand_up_at(head, &all, true)
            .or_else(|| self.stand_up_at(head, &all, false))
    }

    /// `RespawnAnchorBlock.findStandUpPosition`.
    pub(super) fn anchor_stand_up(&self, pos: BlockPos) -> Option<Position> {
        const HORIZONTAL: [(i32, i32); 8] = [
            (0, -1),
            (-1, 0),
            (0, 1),
            (1, 0),
            (-1, -1),
            (1, -1),
            (-1, 1),
            (1, 1),
        ];
        let mut offsets: Vec<(i32, i32, i32)> = HORIZONTAL.iter().map(|&(x, z)| (x, 0, z)).collect();
        offsets.extend(HORIZONTAL.iter().map(|&(x, z)| (x, -1, z)));
        offsets.extend(HORIZONTAL.iter().map(|&(x, z)| (x, 1, z)));
        offsets.push((0, 1, 0));
        for check in [true, false] {
            for &(x, y, z) in &offsets {
                if let Some(found) =
                    self.safe_dismount(BlockPos::new(pos.x + x, pos.y + y, pos.z + z), check)
                {
                    return Some(found);
                }
            }
        }
        None
    }

    /// Resolves a respawn point to a standing position, in its own dimension
    /// (`ServerPlayer.findRespawnAndUseSpawnBlock`). `consume` takes one charge from an anchor.
    /// Leaves the dimension of the point the active one.
    pub(super) fn find_respawn(
        &mut self,
        point: RespawnData,
        consume: bool,
    ) -> Option<(Position, Rotation, Option<SpawnKind>)> {
        if !self.has_world(point.dimension) {
            return None;
        }
        self.enter(point.dimension);
        self.chunks.ensure(point.pos.chunk());
        let state = self.block_at(point.pos)?;
        let name = blocks::name(state).unwrap_or("");
        let charge = blocks::properties(state)
            .find(|p| p.0 == "charges")
            .and_then(|p| p.1.parse::<u8>().ok())
            .unwrap_or(0);
        if name == "minecraft:respawn_anchor"
            && (point.forced || charge > 0)
            && self.dim.anchors_work()
        {
            let found = self.anchor_stand_up(point.pos);
            if !point.forced && consume && found.is_some() {
                let lower = charge.saturating_sub(1).to_string();
                if let Some(next) = blocks::state_from_properties(
                    "minecraft:respawn_anchor",
                    &[("charges", lower.as_str())],
                ) {
                    self.apply_block_changes(
                        &[(point.pos, next)],
                        super::blocks::ContainerFate::Discard,
                    );
                }
            }
            return found.map(|p| {
                (
                    p,
                    Rotation {
                        yaw: look_at_yaw(p, point.pos),
                        pitch: 0.0,
                    },
                    Some(SpawnKind::Anchor),
                )
            });
        }
        if name.ends_with("_bed") && name != "minecraft:straw_bed" && !self.dim.beds_explode() {
            let facing = blocks::properties(state)
                .find(|p| p.0 == "facing")
                .and_then(|p| step_of(p.1))?;
            return self.bed_stand_up(point.pos, facing, point.yaw).map(|p| {
                (
                    p,
                    Rotation {
                        yaw: look_at_yaw(p, point.pos),
                        pitch: 0.0,
                    },
                    Some(SpawnKind::Bed),
                )
            });
        }
        if !point.forced {
            return None;
        }
        let top = self.block_at(point.pos.offset_y(1))?;
        (possible_to_respawn_in(state) && possible_to_respawn_in(top)).then(|| {
            (
                Position {
                    x: f64::from(point.pos.x) + 0.5,
                    y: f64::from(point.pos.y) + 0.1,
                    z: f64::from(point.pos.z) + 0.5,
                },
                Rotation {
                    yaw: point.yaw,
                    pitch: point.pitch,
                },
                None,
            )
        })
    }

    /// `RespawnAnchorBlock.useItemOn` / `useWithoutItem`. `glowstone` is whether the hand holds
    /// glowstone. Returns whether the click was consumed.
    pub(super) fn use_respawn_anchor(
        &mut self,
        i: usize,
        hand: crate::session::Hand,
        pos: BlockPos,
        state: BlockState,
        glowstone: bool,
    ) -> bool {
        let charge = blocks::properties(state)
            .find(|p| p.0 == "charges")
            .and_then(|p| p.1.parse::<u8>().ok())
            .unwrap_or(0);
        if glowstone && charge < 4 {
            let next = (charge + 1).to_string();
            if let Some(next) = blocks::state_from_properties(
                "minecraft:respawn_anchor",
                &[("charges", next.as_str())],
            ) {
                self.apply_block_changes(&[(pos, next)], super::blocks::ContainerFate::Discard);
                self.consume_hand_item(i, hand);
                self.block_sound(pos, "block.respawn_anchor.charge", 1.0, 1.0, None);
            }
            return true;
        }
        if hand != crate::session::Hand::Main || charge == 0 {
            return false;
        }
        if !self.dim.anchors_work() {
            self.apply_block_changes(&[(pos, BlockState::AIR)], super::blocks::ContainerFate::Drop);
            self.explode(super::explosion::Spec {
                center: [
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y) + 0.5,
                    f64::from(pos.z) + 0.5,
                ],
                radius: 5.0,
                fire: true,
                interaction: super::explosion::Interaction::Destroy,
                source: Default::default(),
            });
            return true;
        }
        let p = &self.players[i];
        let point = RespawnData {
            dimension: p.dim,
            pos,
            yaw: p.rotation.yaw,
            pitch: p.rotation.pitch,
            forced: false,
        };
        if self.change_respawn_point(i, Some(point), SpawnChangeCause::RespawnAnchor) {
            self.block_sound(pos, "block.respawn_anchor.set_spawn", 1.0, 1.0, None);
        }
        true
    }

    /// The vanilla dimensions share a global spawn. Independently created
    /// plugin worlds keep their own level data.
    pub(super) fn world_spawn_dimension(&self) -> Dimension {
        if self.dim.is_custom() {
            return self.dim;
        }
        Dimension::from_key(&self.world.spawn_dimension)
            .filter(|&dim| self.has_world(dim))
            .unwrap_or(Dimension::Overworld)
    }

    /// Level.getWorldBorderAdjustedRespawnData. Keep the stored coordinates so
    /// enlarging the border restores the original point. The ordinary path is
    /// entirely in memory; an outside spawn needs at most the centre column.
    pub(super) fn effective_world_spawn(&mut self) -> (Dimension, Position) {
        let dim = self.world_spawn_dimension();
        let spawn = self.world.spawn;
        if self.border_of(dim).contains(spawn.x.floor(), spawn.z.floor()) {
            return (dim, spawn);
        }
        let (x, z) = self.protection_center(dim);
        let old = self.dim;
        self.enter(dim);
        self.chunks.ensure(BlockPos::new(x, 0, z).chunk());
        let y = self.column_top(x, z).map_or(spawn.y, f64::from);
        self.enter(old);
        (dim, Position { x: f64::from(x) + 0.5, y, z: f64::from(z) + 0.5 })
    }

    /// A valid personal bed/anchor or forced point takes precedence. Only
    /// search for a world spawn if the personal point was absent or unusable.
    pub(super) fn respawn_target(&mut self, i: usize, consume: bool) -> RespawnTarget {
        let personal = self.players[i].respawn;
        if let Some(point) = personal
            && let Some((position, rotation, kind)) = self.find_respawn(point, consume)
        {
            return RespawnTarget {
                dim: point.dimension,
                position,
                rotation,
                missing: false,
                kind,
            };
        }
        if self.dim.is_custom() {
            self.enter(Dimension::Overworld);
        }
        let (dim, spawn) = self.effective_world_spawn();
        let rotation = self.world.spawn_rotation;
        let salt = (self.players[i].profile.uuid.as_u128() >> 3) as u64 ^ self.world.age;
        self.enter(dim);
        RespawnTarget {
            dim,
            position: self.fuzzed_world_spawn(spawn, salt),
            rotation,
            missing: personal.is_some(),
            kind: None,
        }
    }

    /// `ServerPlayer.setRespawnPosition`: remembers `point` (`None` forgets it). A different
    /// position than before is announced when `show_message` is set.
    pub(super) fn set_respawn_point(
        &mut self,
        i: usize,
        point: Option<RespawnData>,
        show_message: bool,
    ) {
        let p = &mut self.players[i];
        let changed = point.is_some_and(|n| {
            p.respawn
                .is_none_or(|old| (old.dimension, old.pos) != (n.dimension, n.pos))
        });
        p.respawn = point;
        if show_message && changed {
            p.send(ViewUpdate::SystemMessage("Respawn point set".to_string()));
        }
    }

    /// Changes the respawn point through [`Event::PlayerSpawnChange`]; false when the extension
    /// cancelled it (the old point stays). Beds and anchors tell the player.
    pub(super) fn change_respawn_point(
        &mut self,
        i: usize,
        point: Option<RespawnData>,
        cause: SpawnChangeCause,
    ) -> bool {
        let uuid = self.players[i].profile.uuid;
        let mut event = Event::PlayerSpawnChange {
            player: uuid,
            location: point.map(|r| (r.dimension, r.pos)),
            cause,
            cancelled: false,
        };
        self.fire(&mut event);
        if matches!(event, Event::PlayerSpawnChange { cancelled: true, .. }) {
            return false;
        }
        let Some(i) = self.player_index(uuid) else {
            return false;
        };
        let show = matches!(
            cause,
            SpawnChangeCause::Bed | SpawnChangeCause::RespawnAnchor
        );
        self.set_respawn_point(i, point, show);
        true
    }

    /// `ServerPlayer.adjustSpawnLocation`: the world spawn, moved to a random suitable column
    /// within the `respawn_radius` rule (not in adventure mode). A player with a usable bed
    /// never gets here.
    pub(super) fn fuzzed_world_spawn(&mut self, spawn: Position, salt: u64) -> Position {
        let radius = self
            .rule_int(composter_world::gamerules::Rule::RespawnRadius)
            .max(0) as u32;
        if radius == 0 || self.config.default_game_mode == crate::session::GameMode::Adventure {
            return spawn;
        }
        self.find_spawn_near(spawn, radius, salt)
    }

    /// `PlayerSpawnFinder`: a suitable column within `radius` blocks of `around`, or `around`
    /// itself when none is found. The candidates are tried in an order that depends on `salt`.
    pub(super) fn find_spawn_near(&mut self, around: Position, radius: u32, salt: u64) -> Position {
        let radius = radius.min(1000) as i32;
        let side = radius * 2 + 1;
        let count = (i64::from(side) * i64::from(side)).min(1024) as u64;
        if count <= 1 {
            return around;
        }
        // A coprime step visits every candidate once, in a scrambled order.
        let mut step = ((salt >> 8) % count) | 1;
        while gcd(step, count) != 1 {
            step += 2;
        }
        let offset = salt % count;
        let (cx, cz) = (around.x.floor() as i32, around.z.floor() as i32);
        for n in 0..count {
            let value = ((offset + step * n) % count) as i32;
            let x = cx + value % side - radius;
            let z = cz + value / side - radius;
            if !self.in_border(f64::from(x) + 0.5, f64::from(z) + 0.5) {
                continue;
            }
            if let Some(y) = self.spawn_floor(x, z) {
                return Position {
                    x: f64::from(x) + 0.5,
                    y: f64::from(y),
                    z: f64::from(z) + 0.5,
                };
            }
        }
        around
    }

    /// `PlayerSpawnFinder.getLevelRespawnPos` + `noCollisionNoLiquid`: the feet level of a free
    /// standing spot in the column, if the highest block there is solid ground.
    fn spawn_floor(&mut self, x: i32, z: i32) -> Option<i32> {
        let chunk = BlockPos::new(x, 0, z).chunk();
        if !self.chunks.ensure(chunk) {
            return None;
        }
        let (low, height) = (self.dim.min_y(), self.dim.height());
        // PlayerSpawnFinder.getLevelRespawnPos starts at the generator's
        // spawn height + 1 under a ceiling, NOT at the Nether bedrock roof.
        // NoiseBasedChunkGenerator uses ChunkGenerator.getSpawnHeight() == 64.
        let high = if self.dim.has_ceiling() { 65 } else { low + height - 1 };
        let top = (low..=high)
            .rev()
            .find(|&y| {
                self.block_at(BlockPos::new(x, y, z))
                    .is_some_and(|s| blocks::blocks_motion(s) || blocks::fluid(s).is_some())
            })?;
        let ground = self.block_at(BlockPos::new(x, top, z))?;
        if blocks::fluid(ground).is_some() || !blocks::is_solid(ground) {
            return None;
        }
        let feet = BlockPos::new(x, top + 1, z);
        let at = Position {
            x: f64::from(x) + 0.5,
            y: f64::from(feet.y),
            z: f64::from(z) + 0.5,
        };
        let body = Bx::around(at, 0.6, 1.8);
        let mut free = true;
        visit_static(
            &body,
            |p| self.block_at(p),
            |_, b| {
                if b.intersects(&body) {
                    free = false;
                }
            },
        );
        let wet = |p: BlockPos| self.block_at(p).is_some_and(|s| blocks::fluid(s).is_some());
        (free && !wet(feet) && !wet(feet.offset_y(1))).then_some(feet.y)
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Vertical offsets of a block position.
pub(super) trait PosExt {
    fn offset_y(self, dy: i32) -> BlockPos;
}

impl PosExt for BlockPos {
    fn offset_y(self, dy: i32) -> BlockPos {
        BlockPos::new(self.x, self.y + dy, self.z)
    }
}
