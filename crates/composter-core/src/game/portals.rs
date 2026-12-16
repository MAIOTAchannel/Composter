//! Nether and End portals.
//!
//! * A nether portal is lit when fire appears inside a complete obsidian frame
//!   ([`PortalShape`], `PortalShape.java`); it breaks when the frame stops being complete.
//! * A player that stands in a portal for `players_nether_portal_default_delay` ticks (80;
//!   `players_nether_portal_creative_delay`, 0, in creative mode) travels between the
//!   overworld and the nether at a coordinate scale of 8. Items and mobs travel at once
//!   (`PortalForcer`: find the closest portal, or build one).
//! * Standing in an end portal travels at once to the End platform or back to the spawn.
//! * Eyes of ender complete a ring of end portal frames.
//!
//! * Projectiles and experience orbs travel like items and mobs (`Entity.handlePortal`).
//!
//! The portal search (16 blocks in the nether, 128 in the overworld) looks at a portal index kept
//! by the chunk cache (vanilla's point-of-interest storage): it is read from
//! `<dimension>/poi/r.X.Z.mca` at startup and kept up to date as chunks load and save, so
//! portals in chunks that are not loaded are found too, also after a restart.

use std::collections::HashSet;
use std::sync::OnceLock;

use composter_data::blocks;
use composter_world::{BlockPos, BlockState, ChunkPos, Dimension, Face, Position, Rotation};

use super::Game;
use crate::extension::Event;
use crate::session::{GameMode, Velocity};

/// Ticks a survival player must stand in a nether portal.
/// Ticks before a player may use a portal again.
const PLAYER_COOLDOWN: i32 = 10;
/// Ticks before another entity may use a portal again.
const ENTITY_COOLDOWN: u64 = 300;
/// Chunks around the destination that are loaded to search for or build a portal.
const SEARCH_CHUNKS: i32 = 2;
/// Positions of the End platform (`ServerLevel.END_SPAWN_POINT` is (100, 50, 0)).
const END_SPAWN: (i32, i32, i32) = (100, 50, 0);

struct Ids {
    obsidian: u16,
    fire: u16,
    soul_fire: u16,
    nether_portal: u16,
    end_portal: u16,
    end_portal_frame: u16,
}

fn ids() -> &'static Ids {
    static IDS: OnceLock<Ids> = OnceLock::new();
    IDS.get_or_init(|| {
        let id = |name| blocks::block_id_by_name(name).expect("a block of the registry");
        Ids {
            obsidian: id("minecraft:obsidian"),
            fire: id("minecraft:fire"),
            soul_fire: id("minecraft:soul_fire"),
            nether_portal: id("minecraft:nether_portal"),
            end_portal: id("minecraft:end_portal"),
            end_portal_frame: id("minecraft:end_portal_frame"),
        }
    })
}

pub(super) fn is_nether_portal(state: BlockState) -> bool {
    blocks::block_id(state) == Some(ids().nether_portal)
}

fn is_obsidian(state: BlockState) -> bool {
    blocks::block_id(state) == Some(ids().obsidian)
}

fn is_fire(state: BlockState) -> bool {
    let id = blocks::block_id(state);
    id == Some(ids().fire) || id == Some(ids().soul_fire)
}

fn is_end_portal(state: BlockState) -> bool {
    blocks::block_id(state) == Some(ids().end_portal)
}

fn is_end_frame(state: BlockState) -> bool {
    blocks::block_id(state) == Some(ids().end_portal_frame)
}

/// `PortalShape.isEmpty`: what may fill the inside of a nether portal frame.
fn is_empty(state: BlockState) -> bool {
    state.is_air() || is_fire(state) || is_nether_portal(state)
}

/// The state of a nether portal block.
pub(super) fn portal_state(x_axis: bool) -> BlockState {
    let axis = if x_axis { "x" } else { "z" };
    blocks::state_from_properties("minecraft:nether_portal", &[("axis", axis)])
        .expect("the nether portal block")
}

/// Whether a portal block lies along the X axis (the portal plane contains the X direction).
fn portal_axis_is_x(state: BlockState) -> Option<bool> {
    if !is_nether_portal(state) {
        return None;
    }
    blocks::properties(state)
        .find(|(name, _)| *name == "axis")
        .map(|(_, value)| value == "x")
}

fn end_portal_state() -> BlockState {
    blocks::default_state("minecraft:end_portal").expect("the end portal block")
}

/// A frame of obsidian around portal space, as `PortalShape` finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PortalShape {
    pub x_axis: bool,
    /// The lowest corner on the `right` side of the opening (vanilla's "bottom left").
    pub bottom_left: BlockPos,
    pub width: i32,
    pub height: i32,
    /// Nether portal blocks already inside.
    pub portals: i32,
    right: (i32, i32),
}

impl PortalShape {
    pub fn is_valid(&self) -> bool {
        (2..=21).contains(&self.width) && (3..=21).contains(&self.height)
    }

    pub fn is_complete(&self) -> bool {
        self.is_valid() && self.portals == self.width * self.height
    }

    fn cell(&self, along: i32, up: i32) -> BlockPos {
        BlockPos::new(
            self.bottom_left.x + self.right.0 * along,
            self.bottom_left.y + up,
            self.bottom_left.z + self.right.1 * along,
        )
    }

    /// Every block inside the frame.
    pub fn interior(&self) -> Vec<BlockPos> {
        let mut out = Vec::new();
        for up in 0..self.height {
            for along in 0..self.width {
                out.push(self.cell(along, up));
            }
        }
        out
    }

    /// `PortalShape.findAnyShape`: the shape around `pos` in the given orientation (it may be
    /// invalid).
    pub fn find(get: &dyn Fn(BlockPos) -> BlockState, pos: BlockPos, x_axis: bool) -> Self {
        let right = if x_axis { (-1, 0) } else { (0, 1) };
        let invalid = |at: BlockPos, portals: i32| Self {
            x_axis,
            bottom_left: at,
            width: 0,
            height: 0,
            portals,
            right,
        };
        let Some(bottom_left) = bottom_left(get, right, pos) else {
            return invalid(pos, 0);
        };
        let width = distance_above_frame(get, bottom_left, right);
        if !(2..=21).contains(&width) {
            return invalid(bottom_left, 0);
        }
        let mut portals = 0;
        let mut height = 21;
        'rows: for h in 0..21 {
            let at = |along: i32| {
                BlockPos::new(
                    bottom_left.x + right.0 * along,
                    bottom_left.y + h,
                    bottom_left.z + right.1 * along,
                )
            };
            if !is_obsidian(get(at(-1))) || !is_obsidian(get(at(width))) {
                height = h;
                break;
            }
            for along in 0..width {
                let state = get(at(along));
                if !is_empty(state) {
                    height = h;
                    break 'rows;
                }
                if is_nether_portal(state) {
                    portals += 1;
                }
            }
        }
        let top = (0..width).all(|along| {
            is_obsidian(get(BlockPos::new(
                bottom_left.x + right.0 * along,
                bottom_left.y + height,
                bottom_left.z + right.1 * along,
            )))
        });
        if !(3..=21).contains(&height) || !top {
            height = 0;
        }
        Self {
            x_axis,
            bottom_left,
            width,
            height,
            portals,
            right,
        }
    }

    /// The portal blocks that fill this shape.
    pub fn portal_blocks(&self) -> Vec<(BlockPos, BlockState)> {
        let state = portal_state(self.x_axis);
        self.interior().into_iter().map(|p| (p, state)).collect()
    }
}

fn below(pos: BlockPos) -> BlockPos {
    BlockPos::new(pos.x, pos.y - 1, pos.z)
}

fn bottom_left(
    get: &dyn Fn(BlockPos) -> BlockState,
    right: (i32, i32),
    mut pos: BlockPos,
) -> Option<BlockPos> {
    let min_y = pos.y - 21;
    while pos.y > min_y && is_empty(get(below(pos))) {
        pos = below(pos);
    }
    let left = (-right.0, -right.1);
    let edge = distance_above_frame(get, pos, left) - 1;
    (edge >= 0).then(|| BlockPos::new(pos.x + left.0 * edge, pos.y, pos.z + left.1 * edge))
}

fn distance_above_frame(
    get: &dyn Fn(BlockPos) -> BlockState,
    pos: BlockPos,
    dir: (i32, i32),
) -> i32 {
    for width in 0..=21 {
        let at = BlockPos::new(pos.x + dir.0 * width, pos.y, pos.z + dir.1 * width);
        let state = get(at);
        if !is_empty(state) {
            return if is_obsidian(state) { width } else { 0 };
        }
        if !is_obsidian(get(below(at))) {
            break;
        }
    }
    0
}

/// A rectangle of portal blocks: `BlockUtil.FoundRectangle`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PortalRect {
    pub min: BlockPos,
    pub x_axis: bool,
    pub width: i32,
    pub height: i32,
}

/// How an entity moves between two portals (`PortalShape.getRelativePosition`).
struct Relative {
    right: f64,
    up: f64,
    forward: f64,
}

fn relative_position(rect: &PortalRect, pos: Position, w: f64, h: f64) -> Relative {
    let (along, forward_coord, min_along, min_forward) = if rect.x_axis {
        (pos.x, pos.z, rect.min.x, rect.min.z)
    } else {
        (pos.z, pos.x, rect.min.z, rect.min.x)
    };
    let span = f64::from(rect.width) - w;
    let right = if span > 0.0 {
        ((along - (f64::from(min_along) + w / 2.0)) / span).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let tall = f64::from(rect.height) - h;
    let up = if tall > 0.0 {
        ((pos.y - f64::from(rect.min.y)) / tall).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Relative {
        right,
        up,
        forward: forward_coord - (f64::from(min_forward) + 0.5),
    }
}

/// Where an entity ends up in the portal `rect` (`createDimensionTransition`).
fn arrival_position(rect: &PortalRect, rel: &Relative, w: f64, h: f64) -> Position {
    let right = w / 2.0 + (f64::from(rect.width) - w) * rel.right;
    let up = (f64::from(rect.height) - h) * rel.up;
    let forward = 0.5 + rel.forward;
    if rect.x_axis {
        Position {
            x: f64::from(rect.min.x) + right,
            y: f64::from(rect.min.y) + up,
            z: f64::from(rect.min.z) + forward,
        }
    } else {
        Position {
            x: f64::from(rect.min.x) + forward,
            y: f64::from(rect.min.y) + up,
            z: f64::from(rect.min.z) + right,
        }
    }
}

/// What a body stands in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Touch {
    Nether(BlockPos),
    End,
}

/// `BlockPos.spiralAround(origin, radius, EAST, SOUTH)` as offsets from the origin, in the order
/// vanilla visits them (it decides ties between equally distant frame sites).
fn spiral_offsets(radius: i32) -> Vec<(i32, i32)> {
    // Directions EAST, SOUTH, WEST, NORTH as (x, z) steps.
    const DIRS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    let legs = 4 * radius;
    let mut out = Vec::new();
    let (mut x, mut z) = (0, 1);
    let (mut leg, mut leg_index, mut leg_size) = (-1_i32, 0_i32, 0_i32);
    loop {
        let step = DIRS[((leg + 4) % 4) as usize];
        x += step.0;
        z += step.1;
        if leg_index >= leg_size {
            if leg >= legs {
                return out;
            }
            leg += 1;
            leg_index = 0;
            leg_size = leg / 2 + 1;
        }
        leg_index += 1;
        out.push((x, z));
    }
}

/// A body that may use a portal: its feet, width and height.
#[derive(Clone, Copy)]
pub(super) struct Body {
    pub(super) position: Position,
    pub(super) width: f64,
    pub(super) height: f64,
}

/// Where a portal sends a body.
struct Arrival {
    dimension: Dimension,
    position: Position,
    /// Added to the yaw (a nether portal on the other axis turns the body by 90 degrees).
    yaw_add: f32,
}

impl Game {
    // ---- the portal block itself ----

    /// Called by `write_block` after a state change: fire may light a portal, and a changed
    /// neighbour may break one.
    pub(super) fn portal_block_changed(&mut self, pos: BlockPos, old: BlockState, new: BlockState) {
        if self.dim == Dimension::End {
            return;
        }
        if is_fire(new) && !is_fire(old) {
            self.portal_queue.push((self.dim, pos));
        }
        if !is_nether_portal(new) {
            for face in [
                Face::Down,
                Face::Up,
                Face::North,
                Face::South,
                Face::West,
                Face::East,
            ] {
                let next = face.offset(pos);
                if self.block_at(next).is_some_and(is_nether_portal) {
                    self.portal_queue.push((self.dim, next));
                }
            }
        }
    }

    pub(super) fn tick_portals(&mut self) {
        self.process_portal_queue();
        self.tick_portal_players();
        self.tick_portal_entities();
        if self.ticks.is_multiple_of(600) {
            let now = self.ticks;
            self.portal_cooldowns.retain(|_, until| *until > now);
        }
    }

    /// Lights portals for new fire and breaks portals that lost their frame.
    pub(super) fn process_portal_queue(&mut self) {
        let dim = self.dim;
        let mut budget = 4096;
        while budget > 0 {
            let Some(at) = self.portal_queue.iter().position(|(d, _)| *d == dim) else {
                return;
            };
            let (_, pos) = self.portal_queue.remove(at);
            budget -= 1;
            let state = self.block_or_air(pos);
            if is_fire(state) {
                self.try_light_portal(pos);
            } else if let Some(x_axis) = portal_axis_is_x(state) {
                self.validate_portal(pos, x_axis);
            }
        }
    }

    fn try_light_portal(&mut self, pos: BlockPos) {
        let shape = {
            let get = |p| self.block_or_air(p);
            let x = PortalShape::find(&get, pos, true);
            if x.is_valid() && x.portals == 0 {
                Some(x)
            } else {
                let z = PortalShape::find(&get, pos, false);
                (z.is_valid() && z.portals == 0).then_some(z)
            }
        };
        if let Some(shape) = shape {
            let portal = shape.portal_blocks();
            if self.listening() {
                // PortalCreateEvent (reason FIRE): the interior blocks that become portal; a plugin can cancel it.
                let mut nums = vec![0.0, portal.len() as f64];
                for (p, state) in &portal {
                    nums.extend([f64::from(p.x), f64::from(p.y), f64::from(p.z), f64::from(state.0)]);
                }
                if self.occur("portal_create", Vec::new(), &mut nums) {
                    return;
                }
            }
            for (p, state) in portal {
                self.put_block(p, state);
            }
        }
    }

    /// `NetherPortalBlock.updateShape`: a portal block disappears unless its shape is complete.
    fn validate_portal(&mut self, pos: BlockPos, x_axis: bool) {
        let complete = {
            let get = |p| self.block_or_air(p);
            PortalShape::find(&get, pos, x_axis).is_complete()
        };
        if !complete {
            self.put_block(pos, BlockState::AIR);
        }
    }

    // ---- bodies in portals ----

    fn touching(&self, body: Body) -> Option<Touch> {
        let half = body.width / 2.0;
        let (min_x, max_x) = (body.position.x - half, body.position.x + half);
        let (min_y, max_y) = (body.position.y, body.position.y + body.height);
        let (min_z, max_z) = (body.position.z - half, body.position.z + half);
        let mut touch = None;
        for x in (min_x.floor() as i32)..=(max_x.floor() as i32) {
            for y in (min_y.floor() as i32)..=(max_y.floor() as i32) {
                for z in (min_z.floor() as i32)..=(max_z.floor() as i32) {
                    let pos = BlockPos::new(x, y, z);
                    let Some(state) = self.block_at(pos) else {
                        continue;
                    };
                    if let Some(x_axis) = portal_axis_is_x(state) {
                        // The thin slab 6/16..10/16 across the portal plane.
                        let (lo, hi) = if x_axis {
                            (f64::from(z) + 0.375, f64::from(z) + 0.625)
                        } else {
                            (f64::from(x) + 0.375, f64::from(x) + 0.625)
                        };
                        let (a, b) = if x_axis { (min_z, max_z) } else { (min_x, max_x) };
                        if a < hi && b > lo && touch.is_none() {
                            touch = Some(Touch::Nether(pos));
                        }
                    } else if is_end_portal(state) {
                        let (lo, hi) = (f64::from(y) + 0.375, f64::from(y) + 0.75);
                        if min_y < hi && max_y > lo {
                            return Some(Touch::End);
                        }
                    }
                }
            }
        }
        touch
    }

    fn tick_portal_players(&mut self) {
        let src = self.dim;
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if !p.here || p.dead || p.closing || p.game_mode == GameMode::Spectator || !p.loaded {
                continue;
            }
            let body = Body {
                position: p.position,
                width: 0.6,
                height: if p.sneaking { 1.5 } else { 1.8 },
            };
            let touch = self.touching(body);
            let nether_allowed = self.rule(composter_world::gamerules::Rule::AllowEnteringNetherUsingPortals);
            let creative_delay = self.rule_int(composter_world::gamerules::Rule::PlayersNetherPortalCreativeDelay);
            let default_delay = self.rule_int(composter_world::gamerules::Rule::PlayersNetherPortalDefaultDelay);
            let p = &mut self.players[i];
            if p.portal_cooldown > 0 {
                p.portal_cooldown -= 1;
            }
            let touch = touch.filter(|t| nether_allowed || !matches!(t, Touch::Nether(_)));
            let Some(touch) = touch else {
                p.portal_time = (p.portal_time - 4).max(0);
                continue;
            };
            if p.portal_cooldown > 0 {
                p.portal_cooldown = PLAYER_COOLDOWN;
                continue;
            }
            let wait = match (touch, p.game_mode) {
                (Touch::End, _) => 0,
                (Touch::Nether(_), GameMode::Creative) => creative_delay,
                _ => default_delay,
            };
            if p.portal_time < wait {
                p.portal_time += 1;
                continue;
            }
            p.portal_time = 0;
            let (uuid, rotation, from) = (p.profile.uuid, p.rotation, p.position);
            let arrival = match touch {
                Touch::Nether(entry) => self.nether_arrival(entry, body),
                Touch::End => self.end_arrival(Some(i), body),
            };
            self.enter(src);
            let Some(arrival) = arrival else {
                continue;
            };
            let mut event = Event::PlayerPortal {
                player: uuid,
                from_dimension: src,
                to_dimension: arrival.dimension,
                from,
                to: arrival.position,
                cancelled: false,
            };
            self.fire(&mut event);
            let Some(i) = self.player_index(uuid) else {
                continue;
            };
            let Event::PlayerPortal { to, cancelled, .. } = event else {
                continue;
            };
            let p = &mut self.players[i];
            p.portal_cooldown = PLAYER_COOLDOWN;
            let finite = to.x.is_finite() && to.y.is_finite() && to.z.is_finite();
            if cancelled || !finite || p.dim != src {
                continue;
            }
            let rotation = match (touch, arrival.dimension) {
                (Touch::End, Dimension::End) => Rotation {
                    yaw: 90.0,
                    pitch: 0.0,
                },
                (Touch::End, _) => self.world.spawn_rotation,
                _ => Rotation {
                    yaw: rotation.yaw + arrival.yaw_add,
                    pitch: rotation.pitch,
                },
            };
            if src == Dimension::End && arrival.dimension != Dimension::End && matches!(touch, Touch::End) {
                // `ServerPlayer.teleport`: leaving the End for good rolls the credits instead of
                // travelling; the client's respawn request ends the trip.
                self.win_game(i);
                self.enter(src);
                continue;
            }
            self.change_dimension(i, arrival.dimension, to, rotation, true);
            self.enter(src);
        }
    }

    fn tick_portal_entities(&mut self) {
        let src = self.dim;
        let now = self.ticks;
        let travellers = self.portal_travellers();
        for (id, body) in travellers {
            if self.portal_cooldowns.get(&id).is_some_and(|until| *until > now) {
                continue;
            }
            let Some(touch) = self.touching(body) else {
                continue;
            };
            // `EntityPortalEnterEvent`: a non-player entity has no portal wait, so it enters and
            // travels in the same tick.
            let at = body.position;
            self.occur(
                "entity_portal_enter",
                Vec::new(),
                &mut vec![f64::from(id), at.x, at.y, at.z],
            );
            if !self.is_traveller(id) {
                continue;
            }
            let arrival = match touch {
                Touch::Nether(entry) => self.nether_arrival(entry, body),
                Touch::End => self.end_arrival(None, body),
            };
            self.enter(src);
            if let Some(arrival) = arrival {
                self.travel_through_portal(id, body.position, arrival.dimension, arrival.position);
                self.portal_cooldowns.insert(id, now + ENTITY_COOLDOWN);
            }
        }
    }

    /// Every item, mob, orb and projectile that may use a portal, with its body.
    pub(super) fn portal_travellers(&self) -> Vec<(i32, Body)> {
        let mut travellers: Vec<(i32, Body)> = self
            .items
            .values()
            .map(|e| {
                (
                    e.id,
                    Body {
                        position: e.position,
                        width: 0.25,
                        height: 0.25,
                    },
                )
            })
            .collect();
        travellers.extend(self.mobs.iter().filter_map(|(id, m)| {
            m.portal_body().map(|(width, height)| {
                (
                    *id,
                    Body {
                        position: m.position,
                        width,
                        height,
                    },
                )
            })
        }));
        travellers.extend(self.orbs.values().map(|o| {
            (
                o.id,
                Body {
                    position: o.position,
                    width: 0.5,
                    height: 0.5,
                },
            )
        }));
        travellers.extend(self.projectiles.iter().filter(|(_, p)| p.fishing.is_none()).map(|(id, p)| {
            let size = if p.shot.is_some() { 0.5 } else { 0.25 };
            (
                *id,
                Body {
                    position: p.position,
                    width: size,
                    height: size,
                },
            )
        }));
        travellers
    }

    /// Whether `id` is still an item, mob, orb or projectile of this dimension.
    fn is_traveller(&self, id: i32) -> bool {
        self.items.contains_key(&id)
            || self.mobs.contains_key(&id)
            || self.orbs.contains_key(&id)
            || self.projectiles.contains_key(&id)
    }

    pub(super) fn traveller_velocity(&self, id: i32) -> Velocity {
        if let Some(i) = self.items.get(&id) {
            i.velocity
        } else if let Some(m) = self.mobs.get(&id) {
            m.velocity
        } else if let Some(o) = self.orbs.get(&id) {
            o.velocity
        } else if let Some(p) = self.projectiles.get(&id) {
            p.velocity
        } else {
            Velocity::default()
        }
    }

    fn set_traveller_position(&mut self, id: i32, position: Position) {
        if let Some(i) = self.items.get_mut(&id) {
            i.position = position;
            i.supporting_block = None;
        } else if let Some(m) = self.mobs.get_mut(&id) {
            m.position = position;
            m.on_ground = false;
        } else if let Some(o) = self.orbs.get_mut(&id) {
            o.position = position;
            o.supporting_block = None;
        } else if let Some(p) = self.projectiles.get_mut(&id) {
            p.position = position;
        }
    }

    pub(super) fn set_traveller_velocity(&mut self, id: i32, v: Velocity) {
        if let Some(i) = self.items.get_mut(&id) {
            i.velocity = v;
            i.velocity_dirty = true;
        } else if let Some(m) = self.mobs.get_mut(&id) {
            m.velocity = v;
        } else if let Some(o) = self.orbs.get_mut(&id) {
            o.velocity = v;
        } else if let Some(p) = self.projectiles.get_mut(&id) {
            p.velocity = v;
        }
    }

    /// `EntityPortalEvent` (the destination may change or the trip be cancelled), the move and
    /// `EntityPortalExitEvent` (the velocity after the trip may change). The extension finds the
    /// entity in the dimension it is in, so each event is announced from there.
    pub(super) fn travel_through_portal(&mut self, id: i32, from: Position, dst: Dimension, to: Position) {
        let src = self.dim;
        let mut nums = vec![
            f64::from(id),
            from.x,
            from.y,
            from.z,
            to.x,
            to.y,
            to.z,
            src.index() as f64,
            dst.index() as f64,
        ];
        if self.occur("entity_portal", Vec::new(), &mut nums) || nums.len() < 7 {
            return;
        }
        let to = Position {
            x: nums[4],
            y: nums[5],
            z: nums[6],
        };
        if !(to.x.is_finite() && to.y.is_finite() && to.z.is_finite()) || !self.is_traveller(id) {
            return;
        }
        let before = self.traveller_velocity(id);
        if dst == src {
            self.set_traveller_position(id, to);
        } else {
            self.move_entity_to(id, dst, to);
        }
        self.enter(dst);
        let mut nums = vec![
            f64::from(id),
            to.x,
            to.y,
            to.z,
            before.x,
            before.y,
            before.z,
            before.x,
            before.y,
            before.z,
        ];
        self.occur("entity_portal_exit", Vec::new(), &mut nums);
        if nums.len() >= 10 && nums[7..10].iter().all(|v| v.is_finite()) {
            self.set_traveller_velocity(
                id,
                Velocity {
                    x: nums[7],
                    y: nums[8],
                    z: nums[9],
                },
            );
        }
        self.enter(src);
    }

    /// Moves an item or a mob to another dimension; the active dimension stays the one it was.
    fn move_entity_to(&mut self, id: i32, dst: Dimension, position: Position) {
        let src = self.dim;
        if src == dst {
            return;
        }
        enum Moved {
            Item(Box<super::items::ItemEntity>),
            Mob(Box<super::mobs::Mob>),
            Orb(Box<super::experience::XpOrb>),
            Projectile(Box<super::projectiles::Projectile>),
        }
        let moved = if let Some(item) = self.items.remove(&id) {
            Moved::Item(Box::new(item))
        } else if let Some(mob) = self.mobs.remove(&id) {
            Moved::Mob(Box::new(mob))
        } else if let Some(orb) = self.orbs.remove(&id) {
            Moved::Orb(Box::new(orb))
        } else if let Some(projectile) = self.projectiles.remove(&id) {
            Moved::Projectile(Box::new(projectile))
        } else {
            return;
        };
        self.enter(dst);
        self.chunks.ensure(position.chunk());
        match moved {
            Moved::Item(mut item) => {
                item.position = position;
                item.supporting_block = None;
                self.items.insert(id, *item);
            }
            Moved::Mob(mut mob) => {
                mob.position = position;
                self.mobs.insert(id, *mob);
            }
            Moved::Orb(mut orb) => {
                orb.position = position;
                orb.supporting_block = None;
                self.orbs.insert(id, *orb);
            }
            Moved::Projectile(mut projectile) => {
                projectile.position = position;
                self.projectiles.insert(id, *projectile);
            }
        }
        self.enter(src);
    }

    // ---- nether portals ----

    /// The rectangle of portal blocks around `pos` in the active dimension.
    fn portal_rect(&self, pos: BlockPos) -> Option<PortalRect> {
        let x_axis = portal_axis_is_x(self.block_at(pos)?)?;
        let is_portal = |p: BlockPos| {
            self.block_at(p)
                .is_some_and(|s| portal_axis_is_x(s) == Some(x_axis))
        };
        let step = |p: BlockPos, n: i32| {
            if x_axis {
                BlockPos::new(p.x + n, p.y, p.z)
            } else {
                BlockPos::new(p.x, p.y, p.z + n)
            }
        };
        let mut min = pos;
        while is_portal(step(min, -1)) && (pos.x - min.x).abs() + (pos.z - min.z).abs() < 21 {
            min = step(min, -1);
        }
        while is_portal(below(min)) && pos.y - min.y < 21 {
            min = below(min);
        }
        let mut width = 1;
        while is_portal(step(min, width)) && width < 21 {
            width += 1;
        }
        let mut height = 1;
        while is_portal(BlockPos::new(min.x, min.y + height, min.z)) && height < 21 {
            height += 1;
        }
        Some(PortalRect {
            min,
            x_axis,
            width,
            height,
        })
    }

    /// `NetherPortalBlock.getPortalDestination`: finds or builds the portal on the other side.
    /// Leaves the destination dimension active.
    fn nether_arrival(&mut self, entry: BlockPos, body: Body) -> Option<Arrival> {
        let src = self.dim;
        // A created world links like its environment (CraftBukkit compares the level's type key):
        // to the vanilla Nether from an overworld-type level, back to the overworld from a
        // Nether-type one.
        let dst = match src.environment() {
            Dimension::Nether => Dimension::Overworld,
            Dimension::End => return None,
            _ => Dimension::Nether,
        };
        let src_rect = self.portal_rect(entry)?;
        let rel = relative_position(&src_rect, body.position, body.width, body.height);
        let scale = src.coordinate_scale() / dst.coordinate_scale();
        let limit = 29_999_872.0;
        let approx = BlockPos::new(
            (body.position.x * scale).clamp(-limit, limit).floor() as i32,
            body.position.y.floor() as i32,
            (body.position.z * scale).clamp(-limit, limit).floor() as i32,
        );
        self.enter(dst);
        let chunk = approx.chunk();
        for dx in -SEARCH_CHUNKS..=SEARCH_CHUNKS {
            for dz in -SEARCH_CHUNKS..=SEARCH_CHUNKS {
                self.chunks.ensure(ChunkPos {
                    x: chunk.x + dx,
                    z: chunk.z + dz,
                });
            }
        }
        let radius = if dst == Dimension::Nether { 16 } else { 128 };
        let found = self.closest_portal_pos(approx, radius).and_then(|pos| {
            // The portal may lie in a chunk that is indexed but no longer loaded.
            let chunk = pos.chunk();
            for dx in -1..=1 {
                for dz in -1..=1 {
                    self.chunks.ensure(ChunkPos {
                        x: chunk.x + dx,
                        z: chunk.z + dz,
                    });
                }
            }
            self.portal_rect(pos)
        });
        let rect = match found {
            Some(rect) => rect,
            None => self.create_portal(approx, src_rect.x_axis)?,
        };
        let position = arrival_position(&rect, &rel, body.width, body.height);
        Some(Arrival {
            dimension: dst,
            position,
            yaw_add: if rect.x_axis == src_rect.x_axis {
                0.0
            } else {
                90.0
            },
        })
    }

    /// `PortalForcer.findClosestPortalPosition` over the portal index (loaded or not): the closest
    /// portal block, the lower one on a tie.
    pub(super) fn closest_portal_pos(&self, center: BlockPos, radius: i32) -> Option<BlockPos> {
        let mut best: Option<(i64, i32, BlockPos)> = None;
        for (chunk, set) in &self.chunks.portal_blocks {
            if (chunk.x * 16 + 15) < center.x - radius
                || (chunk.x * 16) > center.x + radius
                || (chunk.z * 16 + 15) < center.z - radius
                || (chunk.z * 16) > center.z + radius
            {
                continue;
            }
            for &pos in set {
                if (pos.x - center.x).abs() > radius || (pos.z - center.z).abs() > radius {
                    continue;
                }
                let d = i64::from(pos.x - center.x).pow(2)
                    + i64::from(pos.y - center.y).pow(2)
                    + i64::from(pos.z - center.z).pow(2);
                if best.is_none_or(|(bd, by, _)| (d, pos.y) < (bd, by)) {
                    best = Some((d, pos.y, pos));
                }
            }
        }
        best.map(|(_, _, pos)| pos)
    }

    fn can_portal_replace(&self, pos: BlockPos) -> bool {
        self.block_at(pos)
            .is_some_and(|s| blocks::is_replaceable(s) && blocks::fluid(s).is_none())
    }

    fn can_host_frame(&self, origin: BlockPos, dir: (i32, i32), offset: i32) -> bool {
        let clockwise = (-dir.1, dir.0);
        for width in -1..3 {
            for height in -1..4 {
                let pos = BlockPos::new(
                    origin.x + dir.0 * width + clockwise.0 * offset,
                    origin.y + height,
                    origin.z + dir.1 * width + clockwise.1 * offset,
                );
                if height < 0 {
                    if !self.block_at(pos).is_some_and(blocks::is_solid) {
                        return false;
                    }
                } else if !self.can_portal_replace(pos) {
                    return false;
                }
            }
        }
        true
    }

    /// `PortalForcer.createPortal`.
    fn create_portal(&mut self, origin: BlockPos, x_axis: bool) -> Option<PortalRect> {
        let dir = if x_axis { (1, 0) } else { (0, 1) };
        let clockwise = (-dir.1, dir.0);
        let dim = self.dim;
        let min_y = dim.min_y();
        let max_placeable = (min_y + dim.height() - 1).min(min_y + dim.logical_height() - 1);
        let mut full: Option<(i64, BlockPos)> = None;
        let mut partial: Option<(i64, BlockPos)> = None;
        for (dx, dz) in spiral_offsets(16) {
            let (x, z) = (origin.x + dx, origin.z + dz);
            let top = self
                .chunks
                .get(BlockPos::new(x, 0, z).chunk())
                .map_or(max_placeable, |chunk| {
                    let height = chunk.height(
                        composter_world::HeightmapKind::MotionBlocking,
                        x.rem_euclid(16) as usize,
                        z.rem_euclid(16) as usize,
                    );
                    max_placeable.min(chunk.min_y() + i32::from(height))
                });
            let mut y = top;
            while y >= min_y {
                let at = BlockPos::new(x, y, z);
                if self.can_portal_replace(at) {
                    let first_empty = y;
                    while y > min_y && self.can_portal_replace(BlockPos::new(x, y - 1, z)) {
                        y -= 1;
                    }
                    if y + 4 <= max_placeable {
                        let delta = first_empty - y;
                        if delta <= 0 || delta >= 3 {
                            let column = BlockPos::new(x, y, z);
                            if self.can_host_frame(column, dir, 0) {
                                let distance = i64::from(dx).pow(2)
                                    + i64::from(y - origin.y).pow(2)
                                    + i64::from(dz).pow(2);
                                if self.can_host_frame(column, dir, -1)
                                    && self.can_host_frame(column, dir, 1)
                                    && full.is_none_or(|(d, _)| d > distance)
                                {
                                    full = Some((distance, column));
                                }
                                if full.is_none() && partial.is_none_or(|(d, _)| d > distance) {
                                    partial = Some((distance, column));
                                }
                            }
                        }
                    }
                }
                y -= 1;
            }
        }
        let base = match full.or(partial) {
            Some((_, base)) => base,
            None => {
                let low = (min_y + 1).max(70);
                let high = max_placeable - 9;
                if high < low {
                    return None;
                }
                let base = BlockPos::new(
                    origin.x - dir.0,
                    origin.y.clamp(low, high),
                    origin.z - dir.1,
                );
                let obsidian = blocks::default_state("minecraft:obsidian")?;
                for boxed in -1..2 {
                    for width in 0..2 {
                        for height in -1..3 {
                            let state = if height < 0 { obsidian } else { BlockState::AIR };
                            self.put_block(
                                BlockPos::new(
                                    base.x + width * dir.0 + boxed * clockwise.0,
                                    base.y + height,
                                    base.z + width * dir.1 + boxed * clockwise.1,
                                ),
                                state,
                            );
                        }
                    }
                }
                base
            }
        };
        let obsidian = blocks::default_state("minecraft:obsidian")?;
        for width in -1..3 {
            for height in -1..4 {
                if width == -1 || width == 2 || height == -1 || height == 3 {
                    self.put_block(
                        BlockPos::new(
                            base.x + width * dir.0,
                            base.y + height,
                            base.z + width * dir.1,
                        ),
                        obsidian,
                    );
                }
            }
        }
        let portal = portal_state(x_axis);
        for width in 0..2 {
            for height in 0..3 {
                self.put_block(
                    BlockPos::new(
                        base.x + width * dir.0,
                        base.y + height,
                        base.z + width * dir.1,
                    ),
                    portal,
                );
            }
        }
        Some(PortalRect {
            min: base,
            x_axis,
            width: 2,
            height: 3,
        })
    }

    // ---- end portals ----

    /// `EndPortalBlock.getPortalDestination`. Leaves the destination dimension active.
    fn end_arrival(&mut self, player: Option<usize>, body: Body) -> Option<Arrival> {
        let _ = (player, body);
        if self.dim == Dimension::End {
            let spawn = self.world.spawn;
            self.enter(Dimension::Overworld);
            self.chunks.ensure(spawn.chunk());
            return Some(Arrival {
                dimension: Dimension::Overworld,
                position: spawn,
                yaw_add: 0.0,
            });
        }
        self.enter(Dimension::End);
        let (x, y, z) = END_SPAWN;
        let origin = BlockPos::new(x, y - 1, z);
        for dx in -2..=2 {
            for dz in -2..=2 {
                self.chunks.ensure(BlockPos::new(x + dx, y, z + dz).chunk());
            }
        }
        self.make_end_platform(origin);
        Some(Arrival {
            dimension: Dimension::End,
            position: Position {
                x: f64::from(x) + 0.5,
                y: f64::from(y) - 1.0,
                z: f64::from(z) + 0.5,
            },
            yaw_add: 0.0,
        })
    }

    /// `EndPlatformFeature.createEndPlatform`: obsidian below `origin`, air above.
    pub(super) fn make_end_platform(&mut self, origin: BlockPos) {
        let obsidian = blocks::default_state("minecraft:obsidian").expect("obsidian");
        for dx in -2..=2 {
            for dz in -2..=2 {
                for dy in -1..=2 {
                    let pos = BlockPos::new(origin.x + dx, origin.y + dy, origin.z + dz);
                    let state = if dy == -1 { obsidian } else { BlockState::AIR };
                    self.put_block(pos, state);
                }
            }
        }
    }

    // ---- eyes of ender ----

    /// Places an eye of ender into an end portal frame that has none; completes the portal
    /// when the ring of twelve frames is full.
    pub(super) fn insert_ender_eye(&mut self, pos: BlockPos, frame: BlockState) -> bool {
        if !is_end_frame(frame) || frame_has_eye(frame) {
            return false;
        }
        let Some(filled) = with_eye(frame) else {
            return false;
        };
        self.put_block(pos, filled);
        self.block_sound(pos, "block.end_portal_frame.fill", 1.0, 1.0, None);
        if let Some(centre) = self.complete_end_ring(pos) {
            let portal = end_portal_state();
            for dx in -1..=1 {
                for dz in -1..=1 {
                    self.put_block(BlockPos::new(centre.x + dx, centre.y, centre.z + dz), portal);
                }
            }
            if !self.global_sound(
                "minecraft:block.end_portal.spawn",
                super::blocks::block_centre(centre),
                1.0,
            ) {
                self.block_sound(centre, "block.end_portal.spawn", 1.0, 1.0, None);
            }
        }
        true
    }

    /// The centre of a full ring of twelve eyes that includes the frame at `pos`.
    fn complete_end_ring(&self, pos: BlockPos) -> Option<BlockPos> {
        for cx in (pos.x - 2)..=(pos.x + 2) {
            for cz in (pos.z - 2)..=(pos.z + 2) {
                let on_ring = (pos.x - cx).abs().max((pos.z - cz).abs()) == 2
                    && (pos.x - cx).abs().min((pos.z - cz).abs()) <= 1;
                if !on_ring {
                    continue;
                }
                let centre = BlockPos::new(cx, pos.y, cz);
                if self.end_ring_full(centre) {
                    return Some(centre);
                }
            }
        }
        None
    }

    fn end_ring_full(&self, centre: BlockPos) -> bool {
        let mut seen = HashSet::new();
        for k in -1..=1 {
            // (offset from the centre, the direction the frame faces)
            for (dx, dz, facing) in [
                (k, -2, "south"),
                (k, 2, "north"),
                (-2, k, "east"),
                (2, k, "west"),
            ] {
                let at = BlockPos::new(centre.x + dx, centre.y, centre.z + dz);
                let Some(state) = self.block_at(at) else {
                    return false;
                };
                if !is_end_frame(state)
                    || !frame_has_eye(state)
                    || frame_facing(state) != Some(facing)
                {
                    return false;
                }
                seen.insert(at);
            }
        }
        seen.len() == 12
    }
}

fn frame_has_eye(state: BlockState) -> bool {
    blocks::properties(state).any(|(k, v)| k == "eye" && v == "true")
}

fn frame_facing(state: BlockState) -> Option<&'static str> {
    blocks::properties(state)
        .find(|(k, _)| *k == "facing")
        .map(|(_, v)| v)
}

fn with_eye(state: BlockState) -> Option<BlockState> {
    let facing = frame_facing(state)?;
    blocks::state_from_properties(
        "minecraft:end_portal_frame",
        &[("eye", "true"), ("facing", facing)],
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn world(width: i32, height: i32, x_axis: bool) -> HashMap<BlockPos, BlockState> {
        let obsidian = blocks::default_state("minecraft:obsidian").unwrap();
        let mut map = HashMap::new();
        let at = |along: i32, up: i32| {
            if x_axis {
                BlockPos::new(100 + along, 64 + up, 100)
            } else {
                BlockPos::new(100, 64 + up, 100 + along)
            }
        };
        for along in -1..=width {
            for up in -1..=height {
                if along == -1 || along == width || up == -1 || up == height {
                    map.insert(at(along, up), obsidian);
                }
            }
        }
        map
    }

    fn find(map: &HashMap<BlockPos, BlockState>, pos: BlockPos, x: bool) -> PortalShape {
        let get = |p| map.get(&p).copied().unwrap_or(BlockState::AIR);
        PortalShape::find(&get, pos, x)
    }

    #[test]
    fn the_frame_site_search_spirals_like_block_pos_spiral_around() {
        let spiral = spiral_offsets(16);
        assert_eq!(spiral[..5], [(0, 0), (1, 0), (1, 1), (0, 1), (-1, 1)]);
        let unique: HashSet<_> = spiral.iter().copied().collect();
        assert_eq!(unique.len(), spiral.len());
        assert!(spiral.iter().all(|&(x, z)| x.abs() <= 17 && z.abs() <= 17));
    }

    #[test]
    fn frames_from_2x3_to_21x21_are_found() {
        for (w, h) in [(2, 3), (3, 3), (2, 5), (4, 5), (10, 7), (21, 21)] {
            for x_axis in [true, false] {
                let map = world(w, h, x_axis);
                let inside = BlockPos::new(100, 64, 100);
                let shape = find(&map, inside, x_axis);
                assert!(shape.is_valid(), "{w}x{h} axis {x_axis}");
                assert_eq!((shape.width, shape.height), (w, h));
                assert_eq!(shape.interior().len() as i32, w * h);
            }
        }
    }

    #[test]
    fn too_small_or_too_big_frames_are_refused() {
        for (w, h) in [(1, 3), (2, 2), (22, 5), (3, 22), (1, 1)] {
            let map = world(w, h, true);
            let shape = find(&map, BlockPos::new(100, 64, 100), true);
            assert!(!shape.is_valid(), "{w}x{h}");
        }
    }

    #[test]
    fn a_frame_with_a_hole_is_not_a_portal() {
        let mut map = world(2, 3, true);
        map.remove(&BlockPos::new(100, 67, 100));
        let shape = find(&map, BlockPos::new(100, 64, 100), true);
        assert!(!shape.is_valid());
        // The wrong orientation finds nothing either.
        let map = world(2, 3, true);
        assert!(!find(&map, BlockPos::new(100, 64, 100), false).is_valid());
    }

    #[test]
    fn portal_blocks_fill_the_interior_and_complete_it() {
        let mut map = world(3, 4, false);
        let shape = find(&map, BlockPos::new(100, 65, 101), false);
        assert!(shape.is_valid() && shape.portals == 0);
        for (p, s) in shape.portal_blocks() {
            map.insert(p, s);
        }
        let again = find(&map, BlockPos::new(100, 65, 101), false);
        assert!(again.is_complete());
        // One portal block gone: no longer complete (it is not re-lit by fire either).
        map.remove(&BlockPos::new(100, 65, 101));
        assert!(!find(&map, BlockPos::new(100, 64, 100), false).is_complete());
    }
}
