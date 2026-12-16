//! Item frames, glow item frames and paintings (`BlockAttachedEntity`, `HangingEntity`,
//! `ItemFrame`, `GlowItemFrame`, `Painting`, `HangingEntityItem`, `ItemFrameItem`).
//!
//! A hanging entity sits in the block cell `pos` and faces `facing`, away from the block it hangs
//! on. Its box is a thin plate (0.0625 deep) 0.46875 in front of the supporting block. Vanilla
//! checks every 100 ticks whether it still survives (`BlockAttachedEntity.tick`); one that does
//! not pops off and drops its item. A frame holds one item (a map is drawn from its map data and
//! makes the frame 1 x 1), turns it a eighth on every use and gives a comparator signal.
//!
//! The entity persists as `block_pos`, `Facing` / `facing`, `Item`, `ItemRotation`,
//! `ItemDropChance`, `Invisible`, `Fixed` and `variant`.

use composter_data::{blocks, items, paintings};
use composter_world::{
    BlockPos, EntityCommon, EntityData, EntityRecord, Face, HangingData, HangingKind,
    gamerules::Rule,
};
use uuid::Uuid;

use super::inventory::sanitize_stack;
use super::phys::{Bx, origin, state_boxes};
use super::{EntityState, Game};
use crate::session::{
    GameMode, Hand, HangingAppearance, HangingSpawn, ItemStack, Position, Rotation, Velocity,
};

/// Ticks between two survival checks (`BlockAttachedEntity.CHECK_INTERVAL`).
const CHECK_INTERVAL: u32 = 100;
/// How far in front of the block the plate sits (`0.46875`, half a block minus 1/32).
const SHIFT: f64 = 0.46875;
/// The plate's thickness.
const DEPTH: f64 = 0.0625;
/// `ItemFrame.NUM_ROTATIONS`.
const ROTATIONS: u8 = 8;

/// What is hung up.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::game) enum Decor {
    Frame {
        glow: bool,
        item: Option<ItemStack>,
        rotation: u8,
        drop_chance: f32,
        invisible: bool,
        fixed: bool,
    },
    Painting {
        /// Index into [`paintings::VARIANTS`].
        variant: u8,
    },
    /// A cushion (`Cushion`): free standing, see `cushion.rs`.
    Cushion(super::cushion::Pad),
    /// An armor stand (`ArmorStand`): free standing, see `armor_stand.rs`.
    ArmorStand(Box<super::armor_stand::Stand>),
}

pub(in crate::game) struct Hanging {
    pub uuid: Uuid,
    pub pos: BlockPos,
    pub facing: Face,
    pub decor: Decor,
    pub common: EntityCommon,
    /// `BlockAttachedEntity.ticksSinceLastCheck`.
    pub since_check: u32,
    /// What the viewers were last told.
    pub synced: HangingSpawn,
    /// Where the viewers last saw it (a stand falls).
    pub synced_state: EntityState,
}

/// Who breaks a hanging entity.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum HangingHit {
    Player(usize),
    Explosion,
    /// An arrow, a trident, a fireball, a wither skull or a wind charge.
    Projectile,
    /// Standing in fire or lava (`IN_FIRE`).
    Fire,
    /// Burning (`ON_FIRE`).
    Burn,
    /// A creeper-less, player-less cause (a failed survival check, a piston).
    Other,
}

fn step(face: Face) -> [f64; 3] {
    match face {
        Face::Down => [0.0, -1.0, 0.0],
        Face::Up => [0.0, 1.0, 0.0],
        Face::North => [0.0, 0.0, -1.0],
        Face::South => [0.0, 0.0, 1.0],
        Face::West => [-1.0, 0.0, 0.0],
        Face::East => [1.0, 0.0, 0.0],
    }
}

pub(in crate::game) fn opposite(face: Face) -> Face {
    match face {
        Face::Down => Face::Up,
        Face::Up => Face::Down,
        Face::North => Face::South,
        Face::South => Face::North,
        Face::West => Face::East,
        Face::East => Face::West,
    }
}

/// `Direction.getCounterClockWise` of a horizontal direction.
fn counter_clockwise(face: Face) -> Face {
    match face {
        Face::North => Face::West,
        Face::West => Face::South,
        Face::South => Face::East,
        Face::East => Face::North,
        other => other,
    }
}

fn is_horizontal(face: Face) -> bool {
    !matches!(face, Face::Down | Face::Up)
}

/// `Direction.get2DDataValue` (`0` south, `1` west, `2` north, `3` east).
fn data_2d(face: Face) -> i8 {
    match face {
        Face::South => 0,
        Face::West => 1,
        Face::North => 2,
        Face::East => 3,
        _ => 0,
    }
}

fn from_data_2d(value: i8) -> Face {
    match value.rem_euclid(4) {
        0 => Face::South,
        1 => Face::West,
        2 => Face::North,
        _ => Face::East,
    }
}

fn data_3d(face: Face) -> i8 {
    match face {
        Face::Down => 0,
        Face::Up => 1,
        Face::North => 2,
        Face::South => 3,
        Face::West => 4,
        Face::East => 5,
    }
}

fn from_data_3d(value: i8) -> Face {
    match value {
        1 => Face::Up,
        2 => Face::North,
        3 => Face::South,
        4 => Face::West,
        5 => Face::East,
        _ => Face::Down,
    }
}

/// `AABB.ofSize(centre, x, y, z)`.
fn of_size(centre: [f64; 3], size: [f64; 3]) -> Bx {
    Bx {
        min: [
            centre[0] - size[0] / 2.0,
            centre[1] - size[1] / 2.0,
            centre[2] - size[2] / 2.0,
        ],
        max: [
            centre[0] + size[0] / 2.0,
            centre[1] + size[1] / 2.0,
            centre[2] + size[2] / 2.0,
        ],
    }
}

fn axis_of(face: Face) -> usize {
    match face {
        Face::West | Face::East => 0,
        Face::Down | Face::Up => 1,
        Face::North | Face::South => 2,
    }
}

impl Hanging {
    pub fn is_frame(&self) -> bool {
        matches!(self.decor, Decor::Frame { .. })
    }

    /// `ItemFrame.hasFramedMap`.
    pub fn has_map(&self) -> bool {
        matches!(&self.decor, Decor::Frame { item: Some(item), .. } if crate::maps::map_id(item).is_some())
    }

    fn plate(&self, with_map: bool) -> Bx {
        match &self.decor {
            Decor::Cushion(pad) => return pad.bbox(),
            Decor::ArmorStand(stand) => return stand.bbox(),
            _ => {}
        }
        let centre = {
            let c = [
                f64::from(self.pos.x) + 0.5,
                f64::from(self.pos.y) + 0.5,
                f64::from(self.pos.z) + 0.5,
            ];
            let s = step(self.facing);
            [
                c[0] - s[0] * SHIFT,
                c[1] - s[1] * SHIFT,
                c[2] - s[2] * SHIFT,
            ]
        };
        let axis = axis_of(self.facing);
        match &self.decor {
            Decor::Frame { .. } => {
                let width = if with_map { 1.0 } else { 0.75 };
                let mut size = [width; 3];
                size[axis] = DEPTH;
                of_size(centre, size)
            }
            Decor::Painting { variant } => {
                let v = &paintings::VARIANTS[usize::from(*variant)];
                let (w, h) = (f64::from(v.width), f64::from(v.height));
                let along = if v.width.is_multiple_of(2) { 0.5 } else { 0.0 };
                let up = if v.height.is_multiple_of(2) { 0.5 } else { 0.0 };
                let left = step(counter_clockwise(self.facing));
                let centre = [
                    centre[0] + left[0] * along,
                    centre[1] + up,
                    centre[2] + left[2] * along,
                ];
                let mut size = [w, h, w];
                size[axis] = DEPTH;
                of_size(centre, size)
            }
            Decor::Cushion(_) | Decor::ArmorStand(_) => unreachable!(),
        }
    }

    /// `calculateBoundingBox`.
    pub fn bbox(&self) -> Bx {
        self.plate(self.has_map())
    }

    /// `getPopBox`: the box that must be free (a frame with a map is checked as an empty one).
    fn pop_box(&self) -> Bx {
        match self.decor {
            Decor::Frame { .. } => self.plate(false),
            _ => self.bbox(),
        }
    }

    /// The centre of the box: the entity position (`recalculateBoundingBox`).
    pub fn centre(&self) -> Position {
        let b = self.bbox();
        Position {
            x: (b.min[0] + b.max[0]) / 2.0,
            y: (b.min[1] + b.max[1]) / 2.0,
            z: (b.min[2] + b.max[2]) / 2.0,
        }
    }

    /// The position the viewers get: the block corner (`ClientboundAddEntityPacket(entity,
    /// data, pos)`); the client works the box out from the direction.
    pub fn sync_state(&self) -> EntityState {
        match &self.decor {
            Decor::Cushion(pad) => {
                return EntityState {
                    position: pad.at,
                    rotation: Rotation {
                        yaw: pad.yaw,
                        pitch: 0.0,
                    },
                    on_ground: false,
                };
            }
            Decor::ArmorStand(stand) => {
                return EntityState {
                    position: stand.at,
                    rotation: Rotation {
                        yaw: stand.yaw,
                        pitch: 0.0,
                    },
                    on_ground: stand.on_ground,
                };
            }
            _ => {}
        }
        let (yaw, pitch) = self.rotation();
        EntityState {
            position: Position {
                x: f64::from(self.pos.x),
                y: f64::from(self.pos.y),
                z: f64::from(self.pos.z),
            },
            rotation: Rotation { yaw, pitch },
            on_ground: false,
        }
    }

    /// `(yaw, pitch)` in degrees (`ItemFrame.setDirection`, `HangingEntity.setDirection`).
    pub fn rotation(&self) -> (f32, f32) {
        match self.facing {
            Face::Up => (0.0, -90.0),
            Face::Down => (0.0, 90.0),
            horizontal => (f32::from(data_2d(horizontal)) * 90.0, 0.0),
        }
    }

    pub fn appearance(&self) -> HangingSpawn {
        HangingSpawn {
            block_pos: self.pos,
            facing: self.facing,
            kind: match &self.decor {
                Decor::Frame {
                    glow,
                    item,
                    rotation,
                    invisible,
                    ..
                } => HangingAppearance::ItemFrame {
                    glow: *glow,
                    item: item.clone(),
                    rotation: *rotation,
                    invisible: *invisible,
                },
                Decor::Painting { variant } => HangingAppearance::Painting { variant: *variant },
                Decor::Cushion(pad) => HangingAppearance::Cushion { color: pad.color },
                Decor::ArmorStand(stand) => {
                    let mut spawn = stand.spawn();
                    spawn.custom_name = self.common.custom_name();
                    spawn.name_visible = self.common.custom_name_visible();
                    HangingAppearance::ArmorStand(Box::new(spawn))
                }
            },
        }
    }

    /// `ItemFrame.getAnalogOutput`.
    pub fn analog_output(&self) -> u8 {
        match &self.decor {
            Decor::Frame {
                item: Some(_),
                rotation,
                ..
            } => rotation % ROTATIONS + 1,
            _ => 0,
        }
    }

    fn registry_name(&self) -> &'static str {
        match &self.decor {
            Decor::Frame { glow: true, .. } => "minecraft:glow_item_frame",
            Decor::Frame { .. } => "minecraft:item_frame",
            Decor::Painting { .. } => "minecraft:painting",
            Decor::Cushion(_) => "minecraft:cushion",
            Decor::ArmorStand(_) => "minecraft:armor_stand",
        }
    }

    pub(super) fn to_record(&self) -> EntityRecord {
        match &self.decor {
            Decor::Cushion(pad) => return Game::pad_record(self, pad),
            Decor::ArmorStand(stand) => return Game::stand_record(self, stand),
            _ => {}
        }
        let c = self.centre();
        let (yaw, pitch) = self.rotation();
        let data = HangingData {
            block_pos: [self.pos.x, self.pos.y, self.pos.z],
            facing: match &self.decor {
                Decor::Frame { .. } => data_3d(self.facing),
                _ => data_2d(self.facing),
            },
            kind: match &self.decor {
                Decor::Frame {
                    glow,
                    item,
                    rotation,
                    drop_chance,
                    invisible,
                    fixed,
                } => HangingKind::ItemFrame {
                    glow: *glow,
                    item: item.clone(),
                    rotation: *rotation,
                    drop_chance: *drop_chance,
                    invisible: *invisible,
                    fixed: *fixed,
                },
                Decor::Painting { variant } => HangingKind::Painting {
                    variant: format!(
                        "minecraft:{}",
                        paintings::VARIANTS[usize::from(*variant)].name
                    ),
                },
                Decor::Cushion(_) | Decor::ArmorStand(_) => unreachable!(),
            },
        };
        EntityRecord {
            id: self.registry_name().to_string(),
            uuid: self.uuid,
            position: [c.x, c.y, c.z],
            motion: [0.0; 3],
            rotation: [yaw, pitch],
            on_ground: false,
            common: self.common.clone(),
            data: EntityData::Hanging(data),
        }
    }
}

/// Whether a block holds a hanging entity up (`HangingEntity.isSupportingBlock`).
fn supports(state: composter_world::BlockState) -> bool {
    blocks::is_solid(state)
        || matches!(
            blocks::name(state),
            Some("minecraft:repeater" | "minecraft:comparator")
        )
}

fn is_diode(state: composter_world::BlockState) -> bool {
    matches!(
        blocks::name(state),
        Some("minecraft:repeater" | "minecraft:comparator")
    )
}

/// The cells a box touches (`BlockPos.betweenClosed` over its corners).
fn cells(bx: &Bx) -> impl Iterator<Item = BlockPos> {
    let lo = |a: usize| bx.min[a].floor() as i32;
    let hi = |a: usize| bx.max[a].floor() as i32;
    let (x0, x1, y0, y1, z0, z1) = (lo(0), hi(0), lo(1), hi(1), lo(2), hi(2));
    (x0..=x1).flat_map(move |x| {
        (y0..=y1).flat_map(move |y| (z0..=z1).map(move |z| BlockPos::new(x, y, z)))
    })
}

/// The item a frame of this kind drops.
fn frame_item(glow: bool) -> Option<ItemStack> {
    items::id(if glow {
        "minecraft:glow_item_frame"
    } else {
        "minecraft:item_frame"
    })
    .map(|id| ItemStack::new(id, 1))
}

impl Game {
    /// `Level.noBlockCollision`: no collision box of a loaded block overlaps `bx`.
    pub(super) fn free_of_blocks(&self, bx: &Bx) -> bool {
        !cells(bx).any(|cell| {
            self.block_at(cell)
                .is_some_and(|state| state_boxes(state, origin(cell)).any(|b| b.intersects(bx)))
        })
    }

    /// `HangingEntity.canCoexist`.
    fn can_coexist(&self, this: Option<i32>, h: &Hanging, allow_same_type: bool) -> bool {
        let pop = h.pop_box();
        !self.hangings.iter().any(|(&id, other)| {
            let same_type = std::mem::discriminant(&other.decor)
                == std::mem::discriminant(&h.decor)
                && matches!(
                    (&other.decor, &h.decor),
                    (Decor::Painting { .. }, Decor::Painting { .. })
                        | (
                            Decor::Frame { glow: false, .. },
                            Decor::Frame { glow: false, .. }
                        )
                        | (
                            Decor::Frame { glow: true, .. },
                            Decor::Frame { glow: true, .. }
                        )
                );
            Some(id) != this
                && other.bbox().intersects(&pop)
                && ((!allow_same_type && same_type) || other.facing == h.facing)
        })
    }

    /// `ItemFrame.survives` / `HangingEntity.survives`. A support block in an unloaded chunk is
    /// taken to hold (the check never loads chunks).
    pub(super) fn hanging_survives(&self, this: Option<i32>, h: &Hanging) -> bool {
        match &h.decor {
            Decor::Frame { fixed: true, .. } | Decor::ArmorStand(_) => return true,
            Decor::Cushion(pad) => return self.cushion_survives(pad),
            _ => {}
        }
        if !self.free_of_blocks(&h.pop_box()) {
            return false;
        }
        match &h.decor {
            Decor::Frame { .. } => {
                let behind = opposite(h.facing).offset(h.pos);
                let held = match self.block_at(behind) {
                    None => true,
                    Some(state) => {
                        blocks::is_solid(state) || (is_horizontal(h.facing) && is_diode(state))
                    }
                };
                held && self.can_coexist(this, h, true)
            }
            Decor::Painting { .. } => {
                let s = step(h.facing);
                let mut support = h.bbox();
                for a in 0..3 {
                    support.min[a] = support.min[a] - s[a] * 0.5 + 1.0e-7;
                    support.max[a] = support.max[a] - s[a] * 0.5 - 1.0e-7;
                }
                cells(&support).all(|cell| self.block_at(cell).is_none_or(supports))
                    && self.can_coexist(this, h, false)
            }
            Decor::Cushion(_) | Decor::ArmorStand(_) => true,
        }
    }

    pub(super) fn new_hanging(&mut self, pos: BlockPos, facing: Face, decor: Decor) -> Hanging {
        let mut h = Hanging {
            uuid: self.rng.uuid(),
            pos,
            facing,
            decor,
            common: EntityCommon::default(),
            since_check: 0,
            synced: HangingSpawn {
                block_pos: pos,
                facing,
                kind: HangingAppearance::Painting { variant: 0 },
            },
            synced_state: EntityState {
                position: Position { x: 0.0, y: 0.0, z: 0.0 },
                rotation: Rotation { yaw: 0.0, pitch: 0.0 },
                on_ground: false,
            },
        };
        h.synced = h.appearance();
        h.synced_state = h.sync_state();
        h
    }

    /// `HangingEntityItem.useOn` for an item frame, a glow item frame or a painting held in
    /// `hand`, used on the `face` of `clicked`. Returns whether the use was handled.
    pub(super) fn use_hanging_item(
        &mut self,
        i: usize,
        hand: Hand,
        clicked: BlockPos,
        face: Face,
    ) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].clone() else {
            return false;
        };
        let name = items::name(stack.item).unwrap_or("");
        let (glow, painting) = match name {
            "minecraft:item_frame" => (false, false),
            "minecraft:glow_item_frame" => (true, false),
            "minecraft:painting" => (false, true),
            _ => return false,
        };
        if !matches!(
            self.players[i].game_mode,
            GameMode::Survival | GameMode::Creative
        ) {
            // `mayUseItemAt`: Adventure mode needs a `can_place_on` list the server does not model.
            return true;
        }
        let cell = face.offset(clicked);
        let vertical = !is_horizontal(face);
        if (painting && vertical)
            || (!painting
                && !(self.dim.min_y()..self.dim.min_y() + self.dim.height()).contains(&cell.y))
        {
            return true;
        }
        let entity = if painting {
            let Some(variant) = self.pick_painting_variant(cell, face) else {
                return true;
            };
            let variant = crate::maps::painting_variant(&stack)
                .and_then(|name| {
                    paintings::VARIANTS
                        .iter()
                        .position(|v| format!("minecraft:{}", v.name) == name)
                })
                .map_or(variant, |index| index as u8);
            self.new_hanging(cell, face, Decor::Painting { variant })
        } else {
            let mut decor = Decor::Frame {
                glow,
                item: None,
                rotation: 0,
                drop_chance: 1.0,
                invisible: false,
                fixed: false,
            };
            if let (
                Decor::Frame {
                    invisible,
                    fixed,
                    rotation,
                    drop_chance,
                    ..
                },
                Some(data),
            ) = (&mut decor, crate::maps::entity_data(&stack))
            {
                // `EntityType.createDefaultStackConfig`: the `entity_data` component is loaded
                // into the new entity.
                let flag = |key: &str| {
                    data.get(key).and_then(|t| match t {
                        composter_nbt::Tag::Byte(b) => Some(*b != 0),
                        _ => None,
                    })
                };
                *invisible = flag("Invisible").unwrap_or(*invisible);
                *fixed = flag("Fixed").unwrap_or(*fixed);
                if let Some(composter_nbt::Tag::Byte(r)) = data.get("ItemRotation") {
                    *rotation = r.rem_euclid(8) as u8;
                }
                if let Some(composter_nbt::Tag::Float(c)) = data.get("ItemDropChance") {
                    *drop_chance = *c;
                }
            }
            self.new_hanging(cell, face, decor)
        };
        if !self.hanging_survives(None, &entity) {
            return true;
        }
        let sound = match &entity.decor {
            Decor::Frame { glow: true, .. } => "entity.glow_item_frame.place",
            Decor::Frame { .. } => "entity.item_frame.place",
            Decor::Painting { .. } => "entity.painting.place",
            Decor::Cushion(_) | Decor::ArmorStand(_) => return true,
        };
        let id = self.alloc_entity_id();
        self.hangings.insert(id, entity);
        if self.listening() {
            // HangingPlaceEvent: the player, the block it hangs on, the face and the hand; cancelling removes it again.
            let uuid = self.players[i].profile.uuid.to_string();
            let mut nums = vec![
                f64::from(id),
                f64::from(clicked.x),
                f64::from(clicked.y),
                f64::from(clicked.z),
                f64::from(face as u8),
                f64::from(u8::from(hand == Hand::Off)),
            ];
            let mut stacks = vec![Some(stack)];
            if self.occur_stacks("hanging_place", vec![uuid], &mut nums, &mut stacks) {
                self.hangings.remove(&id);
                return true;
            }
            // `EntitySpawnEvent` follows `HangingPlaceEvent`.
            if !self.entity_spawn_allowed(id) {
                self.hangings.remove(&id);
                return true;
            }
        }
        self.block_sound(cell, sound, 1.0, 1.0, None);
        self.consume_hand_item(i, hand);
        true
    }

    /// `Painting.create`: of the placeable variants that fit, the largest area, at random.
    fn pick_painting_variant(&mut self, cell: BlockPos, facing: Face) -> Option<u8> {
        let mut fitting: Vec<u8> = Vec::new();
        for (index, variant) in paintings::VARIANTS.iter().enumerate() {
            if !variant.placeable {
                continue;
            }
            let candidate = self.new_hanging(
                cell,
                facing,
                Decor::Painting {
                    variant: index as u8,
                },
            );
            if self.hanging_survives(None, &candidate) {
                fitting.push(index as u8);
            }
        }
        let area = |v: u8| {
            let variant = &paintings::VARIANTS[usize::from(v)];
            u32::from(variant.width) * u32::from(variant.height)
        };
        let largest = fitting.iter().map(|&v| area(v)).max()?;
        fitting.retain(|&v| area(v) == largest);
        let pick = self.rng.below(fitting.len() as u32) as usize;
        fitting.get(pick).copied()
    }

    /// `ItemFrame.interact` for player `i` using `hand` on the hanging entity `id`.
    pub(super) fn interact_hanging(
        &mut self,
        i: usize,
        id: i32,
        hand: Hand,
        location: Option<[f64; 3]>,
    ) -> bool {
        // Spawn protection (`Entity.mayInteract`) covers frames, stands and cushions alike.
        if let Some(h) = self.hangings.get(&id)
            && self.protected_spawn(i, h.pos)
        {
            return true;
        }
        match self.hangings.get(&id).map(|h| &h.decor) {
            Some(Decor::Cushion(_)) => return self.interact_cushion(i, id),
            Some(Decor::ArmorStand(_)) => return self.interact_stand(i, id, hand, location),
            _ => {}
        }
        let slot = self.hand_slot(i, hand);
        let held = self.players[i].inventory[slot].clone();
        // `ItemFrame.interact`: a map that tracks too many objects does not fit in.
        let over_limit = held.as_ref().is_some_and(|s| self.map_over_limit(s));
        let Some(h) = self.hangings.get_mut(&id) else {
            return false;
        };
        let pos = h.pos;
        let Decor::Frame {
            glow,
            item,
            rotation,
            fixed,
            ..
        } = &mut h.decor
        else {
            return false;
        };
        if *fixed {
            return true;
        }
        let glow = *glow;
        let sound = |what: &str| {
            format!(
                "entity.{}item_frame.{what}",
                if glow { "glow_" } else { "" }
            )
        };
        let played;
        if item.is_none() {
            let Some(held) = held else {
                return true;
            };
            if over_limit {
                return true;
            }
            let mut one = held;
            one.count = 1;
            *item = Some(one);
            played = sound("add_item");
            self.consume_hand_item(i, hand);
        } else {
            *rotation = (*rotation + 1) % ROTATIONS;
            played = sound("rotate_item");
        }
        self.block_sound(pos, &played, 1.0, 1.0, None);
        self.notify_circuits(pos);
        true
    }

    /// Breaks the hanging entity `id`: it is removed and drops what vanilla drops.
    /// `ItemFrame.hurtServer` / `BlockAttachedEntity.hurtServer`. Returns whether anything
    /// happened.
    pub(super) fn hurt_hanging(&mut self, id: i32, hit: HangingHit) -> bool {
        if let HangingHit::Player(i) = hit
            && let Some(h) = self.hangings.get(&id)
            && self.protected_spawn(i, h.pos)
        {
            return false;
        }
        match self.hangings.get(&id).map(|h| &h.decor) {
            Some(Decor::ArmorStand(_)) => return self.hurt_stand(id, hit),
            Some(Decor::Cushion(_)) => return self.hurt_cushion(id, hit),
            _ => {}
        }
        let creative_player = match hit {
            HangingHit::Player(i) => self.players[i].game_mode == GameMode::Creative,
            _ => false,
        };
        let Some(h) = self.hangings.get_mut(&id) else {
            return false;
        };
        let pos = h.pos;
        if let Decor::Frame {
            fixed, item, glow, ..
        } = &mut h.decor
        {
            if *fixed {
                // `canHurtWhenFixed`: only creative players (and void or kill damage).
                if !creative_player {
                    return false;
                }
            } else if hit != HangingHit::Explosion && item.is_some() {
                let glow = *glow;
                self.drop_frame_item(id, hit, false);
                self.block_sound(
                    pos,
                    if glow {
                        "entity.glow_item_frame.remove_item"
                    } else {
                        "entity.item_frame.remove_item"
                    },
                    1.0,
                    1.0,
                    None,
                );
                self.notify_circuits(pos);
                return true;
            }
        }
        self.break_hanging(id, hit);
        true
    }

    /// `BlockAttachedEntity.kill` + `dropItem`.
    pub(super) fn break_hanging(&mut self, id: i32, hit: HangingHit) {
        let Some(h) = self.hangings.get(&id) else {
            return;
        };
        let pos = h.pos;
        let by_player = match hit {
            HangingHit::Player(pi) => self.players.get(pi).map(|p| p.profile.uuid.to_string()),
            _ => None,
        };
        if let Some(uuid) = by_player.filter(|_| self.listening()) {
            // HangingBreakByEntityEvent (the player removes it); it is a HangingBreakEvent too.
            if self.occur("hanging_break_by_entity", vec![uuid], &mut vec![f64::from(id)]) {
                return;
            }
        } else {
            let mut event = crate::extension::Event::HangingBreak {
                entity_id: id,
                pos,
                cancelled: false,
            };
            self.fire(&mut event);
            if matches!(
                event,
                crate::extension::Event::HangingBreak {
                    cancelled: true,
                    ..
                }
            ) {
                return;
            }
        }
        let Some(h) = self.hangings.get(&id) else {
            return;
        };
        let sound = match &h.decor {
            Decor::Frame { glow: true, .. } => "entity.glow_item_frame.break",
            Decor::Frame { .. } => "entity.item_frame.break",
            Decor::Painting { .. } => "entity.painting.break",
            Decor::Cushion(_) | Decor::ArmorStand(_) => "",
        };
        let cushion = matches!(h.decor, Decor::Cushion(_));
        let painting = matches!(h.decor, Decor::Painting { .. });
        let fixed = matches!(h.decor, Decor::Frame { fixed: true, .. });
        if !fixed && !cushion && !(painting && !self.rule(Rule::EntityDrops)) {
            self.block_sound(pos, sound, 1.0, 1.0, None);
        }
        if cushion {
            self.drop_cushion(id, hit);
        } else if painting {
            self.drop_painting(id, hit);
        } else {
            self.drop_frame_item(id, hit, true);
        }
        if let Some(h) = self.hangings.remove(&id) {
            self.rides.forget(id);
            self.release_framed_map(&h, id);
            self.notify_circuits(pos);
        }
    }

    fn drop_position(h: &Hanging) -> Position {
        let c = h.centre();
        let s = step(h.facing);
        // `spawnAtLocation`: 0.15 in front of the entity.
        Position {
            x: c.x + (s[0] as f32 * 0.15) as f64,
            y: c.y,
            z: c.z + (s[2] as f32 * 0.15) as f64,
        }
    }

    /// `ItemFrame.dropItem(level, causedBy, withFrame)`.
    fn drop_frame_item(&mut self, id: i32, hit: HangingHit, with_frame: bool) {
        let infinite =
            matches!(hit, HangingHit::Player(i) if self.players[i].game_mode == GameMode::Creative);
        let drops = self.rule(Rule::EntityDrops);
        let roll = self.rng.next_f32();
        let Some(h) = self.hangings.get_mut(&id) else {
            return;
        };
        let Decor::Frame {
            item,
            glow,
            drop_chance,
            fixed,
            ..
        } = &mut h.decor
        else {
            return;
        };
        if *fixed {
            return;
        }
        let taken = item.take();
        let (glow, chance) = (*glow, *drop_chance);
        let at = Self::drop_position(h);
        if !drops || infinite {
            return;
        }
        if with_frame && let Some(frame) = frame_item(glow) {
            self.spawn_item_raw(at, frame, Velocity::default(), 10);
        }
        if let Some(stack) = taken
            && roll < chance
        {
            self.spawn_item_raw(at, stack, Velocity::default(), 10);
        }
    }

    fn drop_painting(&mut self, id: i32, hit: HangingHit) {
        let infinite =
            matches!(hit, HangingHit::Player(i) if self.players[i].game_mode == GameMode::Creative);
        if !self.rule(Rule::EntityDrops) || infinite {
            return;
        }
        let Some(h) = self.hangings.get(&id) else {
            return;
        };
        let at = Self::drop_position(h);
        if let Some(item) = items::id("minecraft:painting") {
            self.spawn_item_raw(at, ItemStack::new(item, 1), Velocity::default(), 10);
        }
    }

    /// `BlockAttachedEntity.tick`: the survival check, every 100 ticks.
    pub(super) fn tick_hangings(&mut self) {
        let stands: Vec<i32> = self
            .hangings
            .iter()
            .filter(|(_, h)| matches!(h.decor, Decor::ArmorStand(_)))
            .map(|(&id, _)| id)
            .collect();
        for id in stands {
            self.tick_stand(id);
        }
        let due: Vec<i32> = self
            .hangings
            .iter_mut()
            .filter_map(|(&id, h)| {
                h.since_check += 1;
                if h.since_check >= CHECK_INTERVAL {
                    h.since_check = 0;
                    Some(id)
                } else {
                    None
                }
            })
            .collect();
        for id in due {
            let Some(h) = self.hangings.get(&id) else {
                continue;
            };
            if !self.hanging_survives(Some(id), h) {
                self.break_hanging(id, HangingHit::Other);
            } else if matches!(h.decor, Decor::Cushion(_)) {
                self.cushion_fire_check(id);
            }
        }
    }

    /// The comparator signal of the only frame in `cell` that faces `facing`
    /// (`ComparatorBlock.getItemFrame`).
    pub(super) fn frame_signal(&self, cell: BlockPos, facing: Face) -> Option<u8> {
        let unit = Bx {
            min: origin(cell),
            max: [
                f64::from(cell.x) + 1.0,
                f64::from(cell.y) + 1.0,
                f64::from(cell.z) + 1.0,
            ],
        };
        let mut frames = self
            .hangings
            .values()
            .filter(|h| h.is_frame() && h.facing == facing && h.bbox().intersects(&unit));
        let first = frames.next()?;
        frames.next().is_none().then(|| first.analog_output())
    }

    /// The frame that stands in `cell` (a Bedrock client clicks the frame as if it were a block).
    pub(super) fn hanging_in_cell(&self, cell: BlockPos) -> Option<i32> {
        self.hangings
            .iter()
            .find(|(_, h)| h.pos == cell && h.is_frame())
            .map(|(&id, _)| id)
    }

    pub(super) fn restore_hanging(&mut self, record: EntityRecord) -> Option<i32> {
        if matches!(record.data, EntityData::ArmorStand(_)) {
            return self.stand_from_record(record);
        }
        if matches!(
            &record.data,
            EntityData::Hanging(HangingData {
                kind: HangingKind::Cushion { .. },
                ..
            })
        ) {
            return self.pad_from_record(record);
        }
        let EntityData::Hanging(data) = record.data else {
            return None;
        };
        let pos = BlockPos::new(data.block_pos[0], data.block_pos[1], data.block_pos[2]);
        let (facing, decor) = match data.kind {
            HangingKind::Painting { variant } => (
                from_data_2d(data.facing),
                Decor::Painting {
                    variant: paintings::VARIANTS
                        .iter()
                        .position(|v| format!("minecraft:{}", v.name) == variant)?
                        as u8,
                },
            ),
            HangingKind::ItemFrame {
                glow,
                item,
                rotation,
                drop_chance,
                invisible,
                fixed,
            } => (
                from_data_3d(data.facing),
                Decor::Frame {
                    glow,
                    item: match item {
                        Some(stack) => Some(sanitize_stack(&stack)?),
                        None => None,
                    },
                    rotation,
                    drop_chance,
                    invisible,
                    fixed,
                },
            ),
            HangingKind::Cushion { .. } => return None,
        };
        let mut h = self.new_hanging(pos, facing, decor);
        h.uuid = record.uuid;
        h.common = record.common;
        let id = self.alloc_entity_id();
        self.hangings.insert(id, h);
        Some(id)
    }

    /// Commands and tests: puts a hanging entity into the world without any check.
    #[cfg(test)]
    pub(super) fn put_hanging(&mut self, pos: BlockPos, facing: Face, decor: Decor) -> i32 {
        let h = self.new_hanging(pos, facing, decor);
        let id = self.alloc_entity_id();
        self.hangings.insert(id, h);
        id
    }
}
