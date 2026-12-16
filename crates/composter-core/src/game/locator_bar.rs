//! The locator bar (`ServerWaypointManager`, `WaypointTransmitter`, `ClientboundTrackedWaypointPacket`).
//!
//! A *transmitter* is a living entity whose `waypoint_transmit_range` is above zero: every player (the
//! attribute defaults to 6.0E7 and the player must receive waypoints itself, see below) and any mob a
//! command gave a transmit range. A *receiver* is a Java player whose `waypoint_receive_range` is above
//! zero. The `locator_bar` game rule switches the bar off: every connection is dropped.
//!
//! Every tick the connection between a receiver and a transmitter is re-evaluated, which is what vanilla
//! does when either of them moves (`ServerWaypointManager.updateWaypoint` / `updatePlayer`):
//!
//! * the transmitter is ignored (no connection) when the receiver is not a spectator and the
//!   transmitter is a spectator, carries the receiver as a passenger, or is `min(transmit range of the
//!   source, receive range of the receiver)` or further away (`doesSourceIgnoreReceiver`);
//! * further away than 332 blocks the connection is an *azimuth* connection (only the direction),
//!   otherwise a *chunk* connection when the transmitter's chunk is outside the receiver's view
//!   distance, else a *block* connection (`Vec3i`);
//! * a connection breaks (and is made again, which may change its type) when its source moved more
//!   than one block (chunk) away from the last sent position or the rules above change.
//!
//! The transmit range a player has is the attribute with the sneaking modifier (`-1`, multiplied
//! total: sneaking hides the player), the invisibility effect and a head item with the hide modifier
//! (carved pumpkin and the mob heads).

use std::collections::HashMap;

use composter_world::gamerules::Rule;
use composter_world::{ChunkPos, Dimension};
use uuid::Uuid;

use super::Game;
use super::attributes::{ADD_MULTIPLIED_TOTAL, AttrMod};
use crate::session::{Edition, GameMode, ViewUpdate, WaypointOp, WaypointPosition};

/// `WaypointTransmitter.REALLY_FAR_DISTANCE`.
pub(in crate::game) const REALLY_FAR_DISTANCE: f32 = 332.0;
/// The azimuth change (half a degree) that makes an azimuth connection send an update.
pub(in crate::game) const AZIMUTH_EPSILON: f32 = 0.008_726_646;
/// The style of `WaypointStyleAssets.DEFAULT`.
const DEFAULT_STYLE: &str = "minecraft:default";
/// `Icon.cloneAndAssignStyle`: the colour of a black team.
const BLACK_TEAM_RGB: u32 = 0x30_3030;
/// The items that carry the `waypoint_transmit_range_hide` modifier on the head slot (`Waypoint.addHideAttribute`).
const HIDING_HEAD_ITEMS: [&str; 8] = [
    "minecraft:carved_pumpkin",
    "minecraft:skeleton_skull",
    "minecraft:wither_skeleton_skull",
    "minecraft:player_head",
    "minecraft:zombie_head",
    "minecraft:creeper_head",
    "minecraft:dragon_head",
    "minecraft:piglin_head",
];

/// The icon a connection sends (`Waypoint.Icon` after `cloneAndAssignStyle`).
#[derive(Debug, Clone, PartialEq)]
pub(in crate::game) struct Icon {
    style: String,
    color: Option<u32>,
}

/// The kind of a connection with the position it last sent.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Block([i32; 3]),
    Chunk(ChunkPos),
    Azimuth(f32),
}

#[derive(Debug, Clone)]
struct Connection {
    kind: Kind,
    icon: Icon,
}

/// A transmitter as of this tick.
struct Source {
    uuid: Uuid,
    /// Network entity id (the ride registry's key).
    entity_id: i32,
    pos: [f64; 3],
    spectator: bool,
    range: f64,
    icon: Icon,
}

/// A receiver as of this tick.
struct Receiver {
    uuid: Uuid,
    entity_id: i32,
    pos: [f64; 3],
    spectator: bool,
    range: f64,
    /// The player's tracking view: the centre chunk and the view distance.
    view: Option<(ChunkPos, i32)>,
}

/// The connections of the locator bar and the transmit ranges commands gave to mobs.
#[derive(Default)]
pub(in crate::game) struct LocatorBar {
    /// `(receiver, transmitter)` -> connection.
    connections: HashMap<(Uuid, Uuid), Connection>,
    /// `waypoint_transmit_range` base of mobs (`/attribute`); a mob has 0 by default.
    pub(in crate::game) mob_range: HashMap<Uuid, f64>,
}

impl LocatorBar {
    /// The transmitters a receiver is connected to (for tests and commands).
    #[cfg(test)]
    pub(in crate::game) fn connected(&self, receiver: Uuid) -> Vec<Uuid> {
        let mut out: Vec<Uuid> = self
            .connections
            .keys()
            .filter(|(r, _)| *r == receiver)
            .map(|(_, t)| *t)
            .collect();
        out.sort();
        out
    }
}

/// `Entity.distanceTo`: the distance as a float computed from float differences.
fn distance_to(a: [f64; 3], b: [f64; 3]) -> f32 {
    let xd = (a[0] - b[0]) as f32;
    let yd = (a[1] - b[1]) as f32;
    let zd = (a[2] - b[2]) as f32;
    (xd * xd + yd * yd + zd * zd).sqrt()
}

fn block_of(pos: [f64; 3]) -> [i32; 3] {
    [
        pos[0].floor() as i32,
        pos[1].floor() as i32,
        pos[2].floor() as i32,
    ]
}

fn chunk_of(pos: [f64; 3]) -> ChunkPos {
    let b = block_of(pos);
    ChunkPos {
        x: b[0] >> 4,
        z: b[2] >> 4,
    }
}

fn manhattan(a: [i32; 3], b: [i32; 3]) -> i64 {
    (0..3).map(|i| i64::from((a[i] - b[i]).abs())).sum()
}

fn chessboard(a: ChunkPos, b: ChunkPos) -> i32 {
    (a.x - b.x).abs().max((a.z - b.z).abs())
}

/// `ChunkTrackingView.isInViewDistance`.
fn chunk_visible(chunk: ChunkPos, view: Option<(ChunkPos, i32)>) -> bool {
    let Some((center, distance)) = view else {
        return false;
    };
    let dx = i64::from(((chunk.x - center.x).abs() - 1).max(0));
    let dz = i64::from(((chunk.z - center.z).abs() - 1).max(0));
    dx * dx + dz * dz < i64::from(distance) * i64::from(distance)
}

/// The angle of an `EntityAzimuthConnection`: where the receiver is seen from the source, rotated
/// clockwise by 90 degrees, as `Mth.atan2`.
fn azimuth(source: [f64; 3], receiver: [f64; 3]) -> f32 {
    let (dx, dz) = (receiver[0] - source[0], receiver[2] - source[2]);
    // `rotateClockwise90`: (x, z) -> (-z, x).
    super::mobs::dragon_math::atan2(dx, -dz) as f32
}

impl Game {
    /// The transmit range of player `i`: the attribute with its modifiers, the sneaking modifier, the
    /// invisibility effect (through the effect modifiers) and the head item's hide modifier.
    pub(in crate::game) fn player_waypoint_transmit_range(&self, i: usize) -> f64 {
        let p = &self.players[i];
        let mut extra =
            super::effects::attribute_effect_mods(&p.effects, "waypoint_transmit_range");
        let hide = |id: &str| AttrMod {
            id: id.to_owned(),
            amount: -1.0,
            op: ADD_MULTIPLIED_TOTAL,
        };
        if p.sneaking {
            extra.push(hide("minecraft:waypoint_transmit_range_crouch"));
        }
        let head = p.inventory[39]
            .as_ref()
            .and_then(|s| composter_data::items::name(s.item));
        if head.is_some_and(|n| HIDING_HEAD_ITEMS.contains(&n)) {
            extra.push(hide("minecraft:waypoint_transmit_range_hide"));
        }
        p.attrs
            .value_with("waypoint_transmit_range", &extra)
            .unwrap_or(0.0)
    }

    /// The transmit range of a mob: what a command set, scaled by the invisibility effect.
    fn mob_waypoint_transmit_range(&self, mob: &super::mobs::Mob) -> f64 {
        let base = self
            .locator
            .mob_range
            .get(&mob.uuid)
            .copied()
            .unwrap_or(0.0);
        let extra = super::effects::attribute_effect_mods(&mob.effects, "waypoint_transmit_range");
        let total: f64 = extra.iter().fold(1.0, |t, m| t * (1.0 + m.amount));
        (base * total).clamp(0.0, 60_000_000.0)
    }

    /// `Icon.cloneAndAssignStyle`: the style and colour of the waypoint, the team colour when none was set.
    fn locator_icon(&self, uuid: Uuid, member: &str) -> Icon {
        let set = self.cmd.waypoints.get(&uuid);
        let style = set
            .and_then(|i| i.style.clone())
            .unwrap_or_else(|| DEFAULT_STYLE.to_owned());
        let color = set.and_then(|i| i.color).or_else(|| {
            let team = self
                .world
                .scoreboard
                .teams
                .iter()
                .find(|t| t.members.contains(member))?;
            let name = team.color?;
            let (_, rgb) = super::commands::extra::TEAM_COLORS
                .iter()
                .find(|(n, _)| *n == name)?;
            Some(if name == "black" {
                BLACK_TEAM_RGB
            } else {
                *rgb
            })
        });
        Icon { style, color }
    }

    /// The transmitters of the dimension that is entered: players with a transmit and a receive range,
    /// and the mobs a command gave a transmit range.
    fn locator_sources(&self) -> Vec<Source> {
        let mut out = Vec::new();
        for (i, p) in self.players.iter().enumerate() {
            if p.closing || p.dim != self.dim || !p.loaded {
                continue;
            }
            // `removePlayer` (a receive range of 0) also untracks the player as a transmitter.
            if self
                .player_attribute_value(i, "waypoint_receive_range")
                .unwrap_or(0.0)
                <= 0.0
            {
                continue;
            }
            let range = self.player_waypoint_transmit_range(i);
            if range <= 0.0 {
                continue;
            }
            out.push(Source {
                uuid: p.profile.uuid,
                entity_id: p.entity_id,
                pos: [p.position.x, p.position.y, p.position.z],
                spectator: p.game_mode == GameMode::Spectator,
                range,
                icon: self.locator_icon(p.profile.uuid, &p.profile.name),
            });
        }
        for (id, mob) in &self.mobs {
            if !mob.alive() {
                continue;
            }
            let range = self.mob_waypoint_transmit_range(mob);
            if range <= 0.0 {
                continue;
            }
            out.push(Source {
                uuid: mob.uuid,
                entity_id: *id,
                pos: [mob.position.x, mob.position.y, mob.position.z],
                spectator: false,
                range,
                icon: self.locator_icon(mob.uuid, &mob.uuid.to_string()),
            });
        }
        out
    }

    /// The Java players of the entered dimension that receive waypoints.
    fn locator_receivers(&self) -> Vec<Receiver> {
        let mut out = Vec::new();
        for (index, p) in self.players.iter().enumerate() {
            if p.closing || p.dim != self.dim || !p.loaded || p.profile.edition != Edition::Java {
                continue;
            }
            let range = self
                .player_attribute_value(index, "waypoint_receive_range")
                .unwrap_or(0.0);
            if range <= 0.0 {
                continue;
            }
            out.push(Receiver {
                uuid: p.profile.uuid,
                entity_id: p.entity_id,
                pos: [p.position.x, p.position.y, p.position.z],
                spectator: p.game_mode == GameMode::Spectator,
                range,
                view: p.center.map(|c| (c, i32::from(p.view_distance))),
            });
        }
        out
    }

    /// `WaypointTransmitter.doesSourceIgnoreReceiver`.
    fn source_ignores(&self, source: &Source, receiver: &Receiver) -> bool {
        if receiver.spectator {
            return false;
        }
        if source.spectator || self.rides.rides_on(receiver.entity_id, source.entity_id) {
            return true;
        }
        let broadcast = source.range.min(receiver.range);
        f64::from(distance_to(source.pos, receiver.pos)) >= broadcast
    }

    /// `LivingEntity.makeWaypointConnectionWith`.
    fn make_connection(&self, source: &Source, receiver: &Receiver) -> Option<Connection> {
        if self.source_ignores(source, receiver) {
            return None;
        }
        let kind = if distance_to(source.pos, receiver.pos) > REALLY_FAR_DISTANCE {
            Kind::Azimuth(azimuth(source.pos, receiver.pos))
        } else if !chunk_visible(chunk_of(source.pos), receiver.view) {
            Kind::Chunk(chunk_of(source.pos))
        } else {
            Kind::Block(block_of(source.pos))
        };
        Some(Connection {
            kind,
            icon: source.icon.clone(),
        })
    }

    /// `Connection.isBroken` of the three connection types.
    fn connection_broken(&self, c: &Connection, source: &Source, receiver: &Receiver) -> bool {
        let ignores = self.source_ignores(source, receiver);
        match c.kind {
            Kind::Azimuth(_) => {
                ignores
                    || chunk_visible(chunk_of(source.pos), receiver.view)
                    || distance_to(source.pos, receiver.pos) <= REALLY_FAR_DISTANCE
            }
            Kind::Block(last) => manhattan(last, block_of(source.pos)) > 1 || ignores,
            Kind::Chunk(last) => {
                chessboard(last, chunk_of(source.pos)) > 1
                    || ignores
                    || chunk_visible(last, receiver.view)
            }
        }
    }

    /// Runs the locator bar for the entered dimension (`ServerWaypointManager` updates).
    pub(in crate::game) fn tick_locator_bar(&mut self) {
        let enabled = self.rule(Rule::LocatorBar);
        let sources = self.locator_sources();
        let receivers = if enabled {
            self.locator_receivers()
        } else {
            Vec::new()
        };
        let dim: Dimension = self.dim;
        let mut messages: Vec<(Uuid, ViewUpdate)> = Vec::new();
        let message = |op: WaypointOp, id: Uuid, icon: &Icon, position: WaypointPosition| {
            ViewUpdate::Waypoint {
                op,
                id,
                style: icon.style.clone(),
                color: icon.color,
                position,
            }
        };
        let untrack = |id: Uuid| ViewUpdate::Waypoint {
            op: WaypointOp::Untrack,
            id,
            style: DEFAULT_STYLE.to_owned(),
            color: None,
            position: WaypointPosition::Empty,
        };

        // Connections of receivers in this dimension that are no longer valid: the bar is off, the
        // receiver stopped receiving or the transmitter left, stopped transmitting or changed dimension.
        let mut stale = Vec::new();
        for &(rx, tx) in self.locator.connections.keys() {
            let Some(r) = self.players.iter().find(|p| p.profile.uuid == rx) else {
                stale.push((rx, tx, false));
                continue;
            };
            if r.closing {
                stale.push((rx, tx, false));
            } else if r.dim == dim
                && (!receivers.iter().any(|x| x.uuid == rx)
                    || !sources.iter().any(|s| s.uuid == tx))
            {
                stale.push((rx, tx, true));
            }
        }
        for (rx, tx, notify) in stale {
            self.locator.connections.remove(&(rx, tx));
            if notify {
                messages.push((rx, untrack(tx)));
            }
        }

        for receiver in &receivers {
            for source in &sources {
                if source.uuid == receiver.uuid {
                    continue;
                }
                let key = (receiver.uuid, source.uuid);
                match self.locator.connections.get(&key).cloned() {
                    None => {
                        if let Some(c) = self.make_connection(source, receiver) {
                            messages.push((
                                receiver.uuid,
                                message(WaypointOp::Track, source.uuid, &c.icon, wire(c.kind)),
                            ));
                            self.locator.connections.insert(key, c);
                        }
                    }
                    Some(c) if self.connection_broken(&c, source, receiver) => {
                        match self.make_connection(source, receiver) {
                            Some(n) => {
                                messages.push((
                                    receiver.uuid,
                                    message(WaypointOp::Track, source.uuid, &n.icon, wire(n.kind)),
                                ));
                                self.locator.connections.insert(key, n);
                            }
                            None => {
                                messages.push((receiver.uuid, untrack(source.uuid)));
                                self.locator.connections.remove(&key);
                            }
                        }
                    }
                    Some(mut c) => {
                        let update = match c.kind {
                            Kind::Block(last) => {
                                let now = block_of(source.pos);
                                (manhattan(last, now) > 0).then_some(Kind::Block(now))
                            }
                            Kind::Chunk(last) => {
                                let now = chunk_of(source.pos);
                                (chessboard(last, now) > 0).then_some(Kind::Chunk(now))
                            }
                            Kind::Azimuth(last) => {
                                let now = azimuth(source.pos, receiver.pos);
                                ((now - last).abs() > AZIMUTH_EPSILON).then_some(Kind::Azimuth(now))
                            }
                        };
                        if let Some(kind) = update {
                            c.kind = kind;
                            messages.push((
                                receiver.uuid,
                                message(WaypointOp::Update, source.uuid, &c.icon, wire(kind)),
                            ));
                            self.locator.connections.insert(key, c);
                        }
                    }
                }
            }
        }
        for (uuid, update) in messages {
            if let Some(i) = self.player_index(uuid) {
                self.players[i].send(update);
            }
        }
    }

    /// `WaypointCommand.mutateIcon`: the waypoint is untracked, its icon changes and it is tracked again
    /// (by the next [`Game::tick_locator_bar`]).
    pub(in crate::game) fn locator_untrack(&mut self, transmitter: Uuid) {
        let dropped: Vec<(Uuid, Uuid)> = self
            .locator
            .connections
            .keys()
            .filter(|(_, t)| *t == transmitter)
            .copied()
            .collect();
        for (rx, tx) in dropped {
            self.locator.connections.remove(&(rx, tx));
            if let Some(i) = self.player_index(rx) {
                self.players[i].send(ViewUpdate::Waypoint {
                    op: WaypointOp::Untrack,
                    id: tx,
                    style: DEFAULT_STYLE.to_owned(),
                    color: None,
                    position: WaypointPosition::Empty,
                });
            }
        }
    }

    /// The names of the transmitters of `dim` (`ServerWaypointManager.transmitters`); the mobs of a
    /// dimension are only known while it is the entered one.
    pub(in crate::game) fn locator_transmitter_names(&self, dim: Dimension) -> Vec<String> {
        let mut names = Vec::new();
        for (i, p) in self.players.iter().enumerate() {
            if p.closing
                || p.dim != dim
                || self
                    .player_attribute_value(i, "waypoint_receive_range")
                    .unwrap_or(0.0)
                    <= 0.0
                || self.player_waypoint_transmit_range(i) <= 0.0
            {
                continue;
            }
            names.push(p.profile.name.clone());
        }
        for (&id, mob) in self.mobs.iter().filter(|_| dim == self.dim) {
            // WaypointCommand.mutateIcon explicitly registers the transmitter
            // even with no positive range. Listing is distinct from visibility.
            if mob.alive() && (self.mob_waypoint_transmit_range(mob) > 0.0
                || self.cmd.waypoints.contains_key(&mob.uuid))
            {
                names.push(self.ent_label(super::commands::selector::Ent::Mob(id)));
            }
        }
        names
    }
}

fn wire(kind: Kind) -> WaypointPosition {
    match kind {
        Kind::Block(pos) => WaypointPosition::Block(pos),
        Kind::Chunk(c) => WaypointPosition::Chunk { x: c.x, z: c.z },
        Kind::Azimuth(angle) => WaypointPosition::Azimuth(angle),
    }
}
