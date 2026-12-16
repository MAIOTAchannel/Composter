//! The entities that carry their whole state as vanilla NBT: `block_display`, `item_display`,
//! `text_display`, `interaction`, `marker`, `evoker_fangs`, `leash_knot` and
//! `ominous_item_spawner`.
//!
//! A [`Special`] keeps the keys the species saves (`transformation`, `width`, `Warmup`,
//! `spawn_item_after_ticks`, ...) in `common.extra`, exactly as the entity file stores them, so
//! `/summon`, `/data`, the storage and the plugin API (`entity_data`) all read and write the
//! same compound. The clients' synched data ([`SpecialSpawn`]) is derived from it every tick and
//! sent again when it changed.
//!
//! * **Displays** (`Display`): transformation (the four parts, or a 16 number matrix),
//!   interpolation (`interpolation_duration`, `start_interpolation`, `teleport_duration`),
//!   billboard, brightness, view range, shadow, width, height and glow colour, and the content:
//!   `block_state`, `item` and `item_display`, or `text`, `line_width`, `background`,
//!   `text_opacity` and the style flags. They never tick and cannot be hurt.
//! * **Interaction**: `width`, `height`, `response`. A player's punch is stored as `attack`
//!   and a right click as `interaction` (`{player, timestamp}`); the punch counts as hurting the
//!   entity (`player_hurt_entity`) and is swallowed unless `response` is set.
//! * **Marker**: stored and addressable, never sent to a client.
//! * **Evoker fangs** (`EvokerFangs`): after `Warmup` ticks they bite everything alive in their
//!   box (grown by 0.2 on both horizontal axes) for 6 damage once, the bite event goes to the
//!   clients and they vanish 22 ticks later. The `Owner` is not hurt, nor are the owner's allies.
//! * **Leash knot** (`LeashFenceKnotEntity`): hangs on a fence; leads tied to the fence hold on
//!   to it and it goes when the last one is released or the fence is gone.
//! * **Ominous item spawner** (`OminousItemSpawner`): releases its `item` after
//!   `spawn_item_after_ticks` (60 to 120) and removes itself; 36 ticks before that the
//!   about-to-spawn sound plays.

use composter_nbt::{Compound, Tag};
use composter_world::{BlockPos, EntityCommon, EntityData, EntityRecord};
use uuid::Uuid;

use super::phys::Bx;
use super::{EntityState, Game};
use crate::extension::DamageCause;
use crate::session::{
    EntityStatus, ItemStack, Position, Rotation, SpecialKind, SpecialSpawn, SpecialValue,
    Velocity, ViewUpdate,
};

/// `EvokerFangs.lifeTicks`.
const FANGS_LIFE_TICKS: i32 = 22;
/// The damage of one bite.
const FANGS_DAMAGE: f32 = 6.0;
/// `OminousItemSpawner.TICKS_BEFORE_ABOUT_TO_SPAWN_SOUND`.
const ABOUT_TO_SPAWN: i64 = 36;
/// `LeashFenceKnotEntity.OFFSET_Y`.
pub(in crate::game) const KNOT_OFFSET_Y: f64 = 0.375;

pub(in crate::game) struct Special {
    pub uuid: Uuid,
    pub kind: SpecialKind,
    pub position: Position,
    pub rotation: Rotation,
    /// `Entity.tickCount`.
    pub age: i64,
    /// `EvokerFangs.lifeTicks` once the warm-up is over, and whether the bite event went out.
    pub life_ticks: i32,
    pub bite_sent: bool,
    /// The synched data the clients were last told.
    pub synced: Option<SpecialSpawn>,
    /// The position and rotation the clients were last told.
    pub synced_state: EntityState,
    pub common: EntityCommon,
}

// ---- reading the saved keys ----

fn number(tag: &Tag) -> Option<f64> {
    match tag {
        Tag::Byte(v) => Some(f64::from(*v)),
        Tag::Short(v) => Some(f64::from(*v)),
        Tag::Int(v) => Some(f64::from(*v)),
        Tag::Long(v) => Some(*v as f64),
        Tag::Float(v) => Some(f64::from(*v)),
        Tag::Double(v) => Some(*v),
        _ => None,
    }
}

fn float(c: &Compound, key: &str, default: f32) -> f32 {
    c.get(key).and_then(number).map_or(default, |v| v as f32)
}

fn int(c: &Compound, key: &str, default: i32) -> i32 {
    c.get(key).and_then(number).map_or(default, |v| v as i32)
}

fn long(c: &Compound, key: &str, default: i64) -> i64 {
    c.get(key).and_then(number).map_or(default, |v| v as i64)
}

fn flag(c: &Compound, key: &str) -> bool {
    c.get(key).and_then(number).is_some_and(|v| v != 0.0)
}

fn floats(tag: Option<&Tag>, n: usize) -> Option<Vec<f32>> {
    let Some(Tag::List(list)) = tag else { return None };
    let values: Vec<f32> = list.iter().filter_map(number).map(|v| v as f32).collect();
    (values.len() == n && list.len() == n).then_some(values)
}

/// The decoded `Transformation`: translation, left rotation (x, y, z, w), scale, right rotation.
pub(in crate::game) struct Transformation {
    pub translation: [f32; 3],
    pub left: [f32; 4],
    pub scale: [f32; 3],
    pub right: [f32; 4],
}

impl Default for Transformation {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            left: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
            right: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

/// A quaternion as `Transformation` stores it: `[x, y, z, w]`, or `{axis: [x, y, z], angle}`.
fn rotation_of(tag: &Tag) -> Option<[f32; 4]> {
    if let Some(q) = floats(Some(tag), 4) {
        return Some([q[0], q[1], q[2], q[3]]);
    }
    let Tag::Compound(c) = tag else { return None };
    let axis = floats(c.get("axis"), 3)?;
    let angle = c.get("angle").and_then(number)? as f32;
    let len = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    if len == 0.0 {
        return None;
    }
    let (s, w) = ((angle / 2.0).sin() / len, (angle / 2.0).cos());
    Some([axis[0] * s, axis[1] * s, axis[2] * s, w])
}

/// The quaternion of a rotation matrix (row major 3 x 3).
fn matrix_rotation(m: [[f32; 3]; 3]) -> [f32; 4] {
    let trace = m[0][0] + m[1][1] + m[2][2];
    if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [
            (m[2][1] - m[1][2]) / s,
            (m[0][2] - m[2][0]) / s,
            (m[1][0] - m[0][1]) / s,
            0.25 * s,
        ]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [
            0.25 * s,
            (m[0][1] + m[1][0]) / s,
            (m[0][2] + m[2][0]) / s,
            (m[2][1] - m[1][2]) / s,
        ]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [
            (m[0][1] + m[1][0]) / s,
            0.25 * s,
            (m[1][2] + m[2][1]) / s,
            (m[0][2] - m[2][0]) / s,
        ]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [
            (m[0][2] + m[2][0]) / s,
            (m[1][2] + m[2][1]) / s,
            0.25 * s,
            (m[1][0] - m[0][1]) / s,
        ]
    }
}

/// `Transformation.EXTENDED_CODEC`: the four parts or a 16 number row major matrix, which is
/// split into a translation, a rotation and a scale.
pub(in crate::game) fn transformation_of(tag: Option<&Tag>) -> Transformation {
    let identity = Transformation::default();
    match tag {
        Some(Tag::Compound(c)) => Transformation {
            translation: floats(c.get("translation"), 3).map_or(identity.translation, |v| [v[0], v[1], v[2]]),
            left: c
                .get("left_rotation")
                .and_then(rotation_of)
                .unwrap_or(identity.left),
            scale: floats(c.get("scale"), 3).map_or(identity.scale, |v| [v[0], v[1], v[2]]),
            right: c
                .get("right_rotation")
                .and_then(rotation_of)
                .unwrap_or(identity.right),
        },
        Some(list @ Tag::List(_)) => {
            let Some(m) = floats(Some(list), 16) else {
                return identity;
            };
            let col = |c: usize| [m[c], m[4 + c], m[8 + c]];
            let len = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            let scale = [len(col(0)), len(col(1)), len(col(2))];
            if scale.contains(&0.0) {
                return identity;
            }
            let rot = [
                [m[0] / scale[0], m[1] / scale[1], m[2] / scale[2]],
                [m[4] / scale[0], m[5] / scale[1], m[6] / scale[2]],
                [m[8] / scale[0], m[9] / scale[1], m[10] / scale[2]],
            ];
            Transformation {
                translation: [m[3], m[7], m[11]],
                left: matrix_rotation(rot),
                scale,
                right: identity.right,
            }
        }
        _ => identity,
    }
}

/// `Display.BillboardConstraints` by its saved name.
fn billboard_id(name: Option<&str>) -> u8 {
    match name {
        Some("vertical") => 1,
        Some("horizontal") => 2,
        Some("center") => 3,
        _ => 0,
    }
}

/// `ItemDisplayContext` by its saved name.
fn item_context_id(name: Option<&str>) -> u8 {
    match name {
        Some("thirdperson_lefthand") => 1,
        Some("thirdperson_righthand") => 2,
        Some("firstperson_lefthand") => 3,
        Some("firstperson_righthand") => 4,
        Some("head") => 5,
        Some("gui") => 6,
        Some("ground") => 7,
        Some("fixed") => 8,
        Some("on_shelf") => 9,
        _ => 0,
    }
}

/// `Brightness.pack`, or `-1` for none.
fn brightness(c: &Compound) -> i32 {
    let Some(Tag::Compound(b)) = c.get("brightness") else {
        return -1;
    };
    let block = int(b, "block", 0).clamp(0, 15);
    let sky = int(b, "sky", 0).clamp(0, 15);
    block << 4 | sky << 20
}

fn item_of(c: &Compound, key: &str) -> Option<ItemStack> {
    c.get(key).and_then(composter_anvil::item_stack_from_nbt)
}

/// The synched data of the display entities' shared `Display` class.
fn display_data(e: &Compound) -> Vec<(u8, SpecialValue)> {
    let t = transformation_of(e.get("transformation"));
    vec![
        (8, SpecialValue::Int(int(e, "start_interpolation", 0))),
        (9, SpecialValue::Int(int(e, "interpolation_duration", 0))),
        (10, SpecialValue::Int(int(e, "teleport_duration", 0).clamp(0, 59))),
        (11, SpecialValue::Vector3(t.translation)),
        (12, SpecialValue::Vector3(t.scale)),
        (13, SpecialValue::Quaternion(t.left)),
        (14, SpecialValue::Quaternion(t.right)),
        (15, SpecialValue::Byte(billboard_id(e.get_str("billboard")))),
        (16, SpecialValue::Int(brightness(e))),
        (17, SpecialValue::Float(float(e, "view_range", 1.0))),
        (18, SpecialValue::Float(float(e, "shadow_radius", 0.0))),
        (19, SpecialValue::Float(float(e, "shadow_strength", 1.0))),
        (20, SpecialValue::Float(float(e, "width", 0.0))),
        (21, SpecialValue::Float(float(e, "height", 0.0))),
        (22, SpecialValue::Int(int(e, "glow_color_override", -1))),
    ]
}

/// `TextDisplay` style flags: shadow 1, see through 2, default background 4, left 8, right 16.
fn text_flags(e: &Compound) -> u8 {
    let mut flags = 0;
    for (key, bit) in [("shadow", 1u8), ("see_through", 2), ("default_background", 4)] {
        if flag(e, key) {
            flags |= bit;
        }
    }
    match e.get_str("alignment") {
        Some("left") => flags |= 8,
        Some("right") => flags |= 16,
        _ => {}
    }
    flags
}

impl Special {
    /// The synched data the entity shows its clients (`defineSynchedData` defaults filled in).
    pub fn spawn_data(&self) -> SpecialSpawn {
        let e = &self.common.extra;
        let data = match self.kind {
            SpecialKind::BlockDisplay => {
                let mut data = display_data(e);
                let state = e
                    .get("block_state")
                    .and_then(composter_anvil::block_state_from_nbt)
                    .unwrap_or(composter_world::BlockState::AIR);
                data.push((23, SpecialValue::BlockState(state.0)));
                data
            }
            SpecialKind::ItemDisplay => {
                let mut data = display_data(e);
                data.push((23, SpecialValue::Item(item_of(e, "item"))));
                data.push((24, SpecialValue::Byte(item_context_id(e.get_str("item_display")))));
                data
            }
            SpecialKind::TextDisplay => {
                let mut data = display_data(e);
                data.push((
                    23,
                    SpecialValue::Component(e.get("text").cloned().unwrap_or_else(|| Tag::String(String::new()))),
                ));
                data.push((24, SpecialValue::Int(int(e, "line_width", 200))));
                data.push((25, SpecialValue::Int(int(e, "background", 1_073_741_824))));
                data.push((26, SpecialValue::Byte(int(e, "text_opacity", -1) as i8 as u8)));
                data.push((27, SpecialValue::Byte(text_flags(e))));
                data
            }
            SpecialKind::Interaction => vec![
                (8, SpecialValue::Float(float(e, "width", 1.0))),
                (9, SpecialValue::Float(float(e, "height", 1.0))),
                (10, SpecialValue::Bool(flag(e, "response"))),
            ],
            SpecialKind::OminousItemSpawner => vec![(8, SpecialValue::Item(item_of(e, "item")))],
            SpecialKind::Marker | SpecialKind::EvokerFangs | SpecialKind::LeashKnot => Vec::new(),
        };
        SpecialSpawn { kind: self.kind, data }
    }

    /// Width and height of the entity's box (`EntityType` dimensions; an interaction is scalable).
    pub fn size(&self) -> (f64, f64) {
        let e = &self.common.extra;
        match self.kind {
            SpecialKind::Interaction => (f64::from(float(e, "width", 1.0)), f64::from(float(e, "height", 1.0))),
            SpecialKind::EvokerFangs => (0.5, 0.8),
            SpecialKind::LeashKnot => (0.375, 0.5),
            SpecialKind::OminousItemSpawner => (0.25, 0.25),
            _ => (0.0, 0.0),
        }
    }

    pub fn bbox(&self) -> Bx {
        let (w, h) = self.size();
        Bx::around(self.position, w, h)
    }

    pub fn state(&self) -> EntityState {
        EntityState {
            position: self.position,
            rotation: self.rotation,
            on_ground: false,
        }
    }

    /// `BlockAttachedEntity.getPos` of a leash knot.
    pub fn knot_block(&self) -> Option<BlockPos> {
        let Some(Tag::IntArray(a)) = self.common.extra.get("block_pos") else {
            return None;
        };
        let [x, y, z] = a[..] else { return None };
        Some(BlockPos::new(x, y, z))
    }

    pub(super) fn to_record(&self) -> EntityRecord {
        EntityRecord {
            id: self.kind.name().to_owned(),
            uuid: self.uuid,
            position: [self.position.x, self.position.y, self.position.z],
            motion: [0.0; 3],
            rotation: [self.rotation.yaw, self.rotation.pitch],
            on_ground: false,
            common: self.common.clone(),
            data: EntityData::Special,
        }
    }
}

/// The starting keys of a freshly created entity, as `defineSynchedData` and the constructors
/// leave them in the saved form.
fn defaults(kind: SpecialKind) -> Compound {
    let mut c = Compound::new();
    match kind {
        SpecialKind::EvokerFangs => {
            c.insert("Warmup", 0);
        }
        SpecialKind::OminousItemSpawner => {
            c.insert("spawn_item_after_ticks", Tag::Long(0));
        }
        _ => {}
    }
    c
}

impl Game {
    /// Adds a special entity at `position`; `data` are the saved keys that override the defaults.
    /// `None` when an extension vetoed the spawn.
    pub(super) fn spawn_special(
        &mut self,
        kind: SpecialKind,
        position: Position,
        rotation: Rotation,
        data: Compound,
    ) -> Option<i32> {
        let id = self.alloc_entity_id();
        let mut extra = defaults(kind);
        for (key, value) in data.0 {
            extra.insert(key, value);
        }
        let special = Special {
            uuid: self.rng.uuid(),
            kind,
            position,
            rotation,
            age: 0,
            life_ticks: FANGS_LIFE_TICKS,
            bite_sent: false,
            synced: None,
            synced_state: EntityState {
                position,
                rotation,
                on_ground: false,
            },
            common: EntityCommon {
                extra,
                ..EntityCommon::default()
            },
        };
        self.specials.insert(id, special);
        if !self.entity_spawn_allowed(id) {
            self.specials.remove(&id);
            return None;
        }
        Some(id)
    }

    pub(super) fn restore_special(&mut self, record: EntityRecord) -> Option<i32> {
        if !matches!(record.data, EntityData::Special) {
            return None;
        }
        let kind = SpecialKind::from_name(&record.id)?;
        let id = self.alloc_entity_id();
        self.specials.insert(
            id,
            Special {
                uuid: record.uuid,
                kind,
                position: Position {
                    x: record.position[0],
                    y: record.position[1],
                    z: record.position[2],
                },
                rotation: Rotation {
                    yaw: record.rotation[0],
                    pitch: record.rotation[1],
                },
                age: 0,
                life_ticks: FANGS_LIFE_TICKS,
                bite_sent: false,
                synced: None,
                synced_state: EntityState {
                    position: Position {
                        x: record.position[0],
                        y: record.position[1],
                        z: record.position[2],
                    },
                    rotation: Rotation {
                        yaw: record.rotation[0],
                        pitch: record.rotation[1],
                    },
                    on_ground: false,
                },
                common: record.common,
            },
        );
        Some(id)
    }

    /// Removes a special entity without any effect (`Entity.discard`).
    pub(super) fn discard_special(&mut self, id: i32) -> bool {
        self.specials.remove(&id).is_some()
    }

    /// The tick of every special entity.
    pub(super) fn tick_specials(&mut self) {
        if self.specials.is_empty() {
            return;
        }
        let ids: Vec<i32> = self.specials.keys().copied().collect();
        for id in ids {
            let Some(special) = self.specials.get_mut(&id) else {
                continue;
            };
            special.age += 1;
            match special.kind {
                SpecialKind::EvokerFangs => self.tick_fangs_entity(id),
                SpecialKind::OminousItemSpawner => self.tick_item_spawner(id),
                SpecialKind::LeashKnot => self.tick_leash_knot(id),
                _ => {}
            }
        }
    }

    /// `EvokerFangs.tick`.
    fn tick_fangs_entity(&mut self, id: i32) {
        let Some(special) = self.specials.get_mut(&id) else {
            return;
        };
        let warmup = int(&special.common.extra, "Warmup", 0) - 1;
        special.common.extra.insert("Warmup", warmup);
        if warmup >= 0 {
            return;
        }
        let (bbox, at, owner) = (
            special.bbox().inflate(0.2, 0.0, 0.2),
            special.position,
            super::mobs::pets::uuid_from_ints(special.common.extra.get("Owner")),
        );
        if warmup == -8 {
            self.fangs_bite(&bbox, at, owner);
        }
        let Some(special) = self.specials.get_mut(&id) else {
            return;
        };
        let send = !special.bite_sent;
        special.bite_sent = true;
        special.life_ticks -= 1;
        let gone = special.life_ticks < 0;
        if send {
            // `EntityEvent` 4: the clients start the bite animation.
            self.broadcast_special_status(id, at, EntityStatus::Event(4));
        }
        if gone {
            self.specials.remove(&id);
        }
    }

    /// `EvokerFangs.dealDamageTo` for everything alive in `bbox`.
    fn fangs_bite(&mut self, bbox: &Bx, at: Position, owner: Option<Uuid>) {
        let owner_mob = owner.and_then(|u| self.mobs.iter().find(|(_, m)| m.uuid == u).map(|(&id, _)| id));
        let players: Vec<usize> = self
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                !p.closing
                    && !p.dead
                    && p.dim == self.dim
                    && !matches!(p.game_mode, crate::session::GameMode::Creative | crate::session::GameMode::Spectator)
                    && Some(p.profile.uuid) != owner
                    && super::items::player_box(p).intersects(bbox)
            })
            .map(|(i, _)| i)
            .collect();
        for i in players {
            let cause = match owner {
                Some(attacker) => DamageCause::Attack { attacker },
                None => DamageCause::Magic,
            };
            self.damage_player_from(i, cause, FANGS_DAMAGE, Some(at), false);
        }
        let owner_illager = owner_mob
            .and_then(|id| self.mobs.get(&id))
            .is_some_and(|m| super::mobs::illagers::is_illager(m.name));
        let mobs: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(mid, m)| {
                Some(**mid) != owner_mob
                    && m.alive()
                    && !(owner_illager && super::mobs::illagers::is_illager(m.name))
                    && m.bbox().intersects(bbox)
            })
            .map(|(&mid, _)| mid)
            .collect();
        for mid in mobs {
            match owner_mob {
                Some(o) => self.hurt_mob_by(o, mid, at, FANGS_DAMAGE),
                None => self.hurt_mob(mid, at, FANGS_DAMAGE),
            };
        }
    }

    fn broadcast_special_status(&mut self, id: i32, at: Position, status: EntityStatus) {
        let chunk = at.chunk();
        for p in &mut self.players {
            if p.here && p.sent_chunks.contains(&chunk) && p.visible.contains(&id) {
                p.send(ViewUpdate::EntityStatus {
                    entity_id: id,
                    status,
                });
            }
        }
    }

    /// `OminousItemSpawner.tickServer`.
    fn tick_item_spawner(&mut self, id: i32) {
        let Some(special) = self.specials.get(&id) else {
            return;
        };
        let after = long(&special.common.extra, "spawn_item_after_ticks", 0);
        let (age, at) = (special.age, special.position);
        let item = item_of(&special.common.extra, "item");
        if age == after - ABOUT_TO_SPAWN {
            self.block_sound(super::triggers::block_of(at), "block.trial_spawner.about_to_spawn_item", 1.0, 1.0, None);
        }
        if age >= after {
            if let Some(item) = item {
                // `ProjectileItem`s are shot downwards by vanilla; here they drop as items.
                self.spawn_item_raw(at, item, Velocity::default(), 10);
                self.send_level_event(3021, super::triggers::block_of(at), 1);
            }
            self.specials.remove(&id);
        }
    }

    /// `BlockAttachedEntity.tick`: a knot whose fence is gone goes (checked every 100 ticks).
    fn tick_leash_knot(&mut self, id: i32) {
        let Some(special) = self.specials.get(&id) else {
            return;
        };
        if special.age % 100 != 0 {
            return;
        }
        let Some(pos) = special.knot_block() else {
            return;
        };
        if !self.block_at(pos).is_some_and(super::vehicles::is_fence) {
            self.release_fence_leads(pos);
            self.specials.remove(&id);
        }
    }

    /// `LeashFenceKnotEntity.getOrCreateKnot`.
    pub(super) fn get_or_create_knot(&mut self, pos: BlockPos) -> Option<i32> {
        if let Some((&id, _)) = self
            .specials
            .iter()
            .find(|(_, s)| s.kind == SpecialKind::LeashKnot && s.knot_block() == Some(pos))
        {
            return Some(id);
        }
        let position = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + KNOT_OFFSET_Y,
            z: f64::from(pos.z) + 0.5,
        };
        let data = Compound::new().with("block_pos", Tag::IntArray(vec![pos.x, pos.y, pos.z]));
        self.spawn_special(SpecialKind::LeashKnot, position, Rotation::default(), data)
    }

    /// `LeashFenceKnotEntity.notifyLeasheeRemoved`: the knot at `pos` goes once no mob is tied to it.
    pub(super) fn knot_leashee_removed(&mut self, pos: BlockPos) {
        if self
            .mobs
            .values()
            .any(|m| m.holder() == Some(super::mobs::pets::Holder::Fence([pos.x, pos.y, pos.z])))
        {
            return;
        }
        let gone: Vec<i32> = self
            .specials
            .iter()
            .filter(|(_, s)| s.kind == SpecialKind::LeashKnot && s.knot_block() == Some(pos))
            .map(|(&id, _)| id)
            .collect();
        for id in gone {
            self.specials.remove(&id);
        }
    }

    /// Every mob tied to the fence at `pos` lets go (the fence was broken).
    fn release_fence_leads(&mut self, pos: BlockPos) {
        let drop_item = self.rule(composter_world::gamerules::Rule::EntityDrops);
        let tied: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.holder() == Some(super::mobs::pets::Holder::Fence([pos.x, pos.y, pos.z])))
            .map(|(&id, _)| id)
            .collect();
        for id in tied {
            self.release_leash(id, drop_item);
        }
    }

    /// The special entity a player punches or right clicks: `attack` or `interaction` record of
    /// an `interaction` entity. True when the click was handled (an interaction answers it).
    pub(super) fn interact_special(&mut self, i: usize, id: i32, attack: bool) -> bool {
        let Some(special) = self.specials.get(&id) else {
            return false;
        };
        let uuid = self.players[i].profile.uuid;
        let now = self.ticks as i64;
        match special.kind {
            SpecialKind::Interaction => {
                let response = flag(&special.common.extra, "response");
                let record = Compound::new()
                    .with("player", Tag::IntArray(super::mobs::pets::uuid_to_ints(uuid)))
                    .with("timestamp", Tag::Long(now));
                let key = if attack { "attack" } else { "interaction" };
                self.specials
                    .get_mut(&id)
                    .expect("checked")
                    .common
                    .extra
                    .insert(key, Tag::Compound(record));
                if attack {
                    // `skipAttackInteraction`: `player_hurt_entity` with 1 damage.
                    self.trigger_player_hurt_special(i, id);
                }
                // An attack is swallowed (no knockback, no damage) unless `response` is set.
                attack && !response || !attack
            }
            SpecialKind::LeashKnot if !attack => self.interact_leash_knot(i, id),
            SpecialKind::LeashKnot if attack => self.attack_leash_knot(i, id),
            _ => false,
        }
    }

    /// `LeashFenceKnotEntity.interact` for a player holding no shears: the player's leashed mobs
    /// tie to the knot, or with none the knot's mobs go back to the player.
    fn interact_leash_knot(&mut self, i: usize, id: i32) -> bool {
        let Some(pos) = self.specials.get(&id).and_then(Special::knot_block) else {
            return false;
        };
        if self.protected_spawn(i, pos) {
            return false;
        }
        self.interact_knot(i, pos)
    }

    /// `BlockAttachedEntity.skipAttackInteraction` / `hurtServer` on a leash knot.
    fn attack_leash_knot(&mut self, i: usize, id: i32) -> bool {
        let Some(special) = self.specials.get(&id) else {
            return false;
        };
        let Some(pos) = special.knot_block() else {
            return false;
        };
        if special.common.invulnerable
            && self.players[i].game_mode != crate::session::GameMode::Creative
        {
            return false;
        }
        if self.protected_spawn(i, pos) {
            return false;
        }
        let centre = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + 0.5,
            z: f64::from(pos.z) + 0.5,
        };
        self.release_fence_leads(pos);
        self.specials.remove(&id);
        self.world_sound("item.lead.untied", centre, 1.0, 1.0);
        true
    }

    /// `Interaction.skipAttackInteraction`: the punch hurts the entity for 1 as far as the
    /// advancements go.
    fn trigger_player_hurt_special(&mut self, i: usize, id: i32) {
        let Some(special) = self.specials.get(&id) else {
            return;
        };
        let facts = super::predicates::EntityFacts::at(special.kind.name(), special.position, self.dim.key());
        self.trigger_hurt_entity_facts(i, facts);
    }
}
