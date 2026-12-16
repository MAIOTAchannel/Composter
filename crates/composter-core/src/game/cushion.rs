//! Cushions (`Cushion`, `CushionItem`): a 1.0 x 0.25 block seat in one of 16 colours.
//!
//! A cushion sits on the upper face of a block and is placed with the cushion item (only the
//! top face works; the cushion lies at the height of the click and faces the way the player
//! looks, snapped to a quarter turn). It needs a block below it (`hasAnchorBelow`) and must not be
//! buried in blocks. Using it (without sneaking, nobody sitting yet) makes the player ride it
//! (`entity.cushion.sit`); leaving it plays `entity.cushion.get_up`. Every 100 ticks it checks
//! that it still has its anchor; one without pops off as an item. Fire destroys it. It drops the
//! cushion of its colour (nothing for a creative player).

use composter_data::{blocks, items};
use composter_world::{BlockPos, EntityData, EntityRecord, Face, HangingData, HangingKind};

use super::hanging::{Decor, Hanging, HangingHit};
use super::phys::Bx;
use super::{Game, MAX_HORIZONTAL};
use crate::session::{GameMode, Hand, Position, Velocity};

/// The names of the 16 `DyeColor`s in id order.
pub(in crate::game) const COLORS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

const WIDTH: f64 = 1.0;
const HEIGHT: f64 = 0.25;

#[derive(Debug, Clone, PartialEq)]
pub(in crate::game) struct Pad {
    pub color: u8,
    /// The middle of the underside.
    pub at: Position,
    pub yaw: f32,
}

impl Pad {
    pub fn bbox(&self) -> Bx {
        Bx::around(self.at, WIDTH, HEIGHT)
    }
}

/// The colour a cushion item is, as a `DyeColor` id.
pub(in crate::game) fn item_color(name: &str) -> Option<u8> {
    let colour = name.strip_prefix("minecraft:")?.strip_suffix("_cushion")?;
    COLORS.iter().position(|c| *c == colour).map(|i| i as u8)
}

impl Hanging {
    pub(in crate::game) fn pad(&self) -> Option<&Pad> {
        match &self.decor {
            Decor::Cushion(pad) => Some(pad),
            _ => None,
        }
    }
}

fn cells_in(bx: &Bx) -> Vec<BlockPos> {
    let (lo, hi) = (
        [
            bx.min[0].floor() as i32,
            bx.min[1].floor() as i32,
            bx.min[2].floor() as i32,
        ],
        [
            bx.max[0].floor() as i32,
            bx.max[1].floor() as i32,
            bx.max[2].floor() as i32,
        ],
    );
    let mut out = Vec::new();
    for x in lo[0]..=hi[0] {
        for y in lo[1]..=hi[1] {
            for z in lo[2]..=hi[2] {
                out.push(BlockPos::new(x, y, z));
            }
        }
    }
    out
}

impl Game {
    /// `Cushion.hasAnchorBelow`: a block with a shape lies under the box.
    fn cushion_has_anchor(&self, bx: &Bx) -> bool {
        let anchor = Bx {
            min: [bx.min[0], bx.min[1] - 0.015625, bx.min[2]],
            max: [bx.max[0] - 1.0e-12, bx.min[1], bx.max[2] - 1.0e-12],
        };
        let region = Bx {
            min: [anchor.min[0], anchor.min[1] - 0.125, anchor.min[2]],
            ..anchor
        };
        let mut found = Vec::new();
        self.gather_collision(&region, None, &mut found);
        found.iter().any(|b| b.intersects(&anchor))
    }

    /// `Cushion.isCoveredBySuffocatingBlocks`.
    fn cushion_covered(&self, bx: &Bx) -> bool {
        let deflated = bx.inflate(-1.0e-7, -1.0e-7, -1.0e-7);
        cells_in(&deflated).into_iter().all(|cell| {
            self.block_at(cell)
                .is_some_and(blocks::is_solid_full_cube)
        })
    }

    /// `Cushion.isAnchorBuried`: the 1/64 slice at the bottom is covered by blocks entirely.
    fn cushion_buried(&self, bx: &Bx) -> bool {
        let slice = Bx {
            min: bx.min,
            max: [bx.max[0], bx.min[1] + 0.015625, bx.max[2]],
        }
        .inflate(-1.0e-7, -1.0e-7, -1.0e-7);
        let mut found = Vec::new();
        self.gather_collision(&slice, None, &mut found);
        found.iter().any(|b| {
            b.intersects(&slice)
                && b.min[0] <= slice.min[0]
                && b.max[0] >= slice.max[0]
                && b.min[2] <= slice.min[2]
                && b.max[2] >= slice.max[2]
        })
    }

    pub(super) fn cushion_survives(&self, pad: &Pad) -> bool {
        let bx = pad.bbox();
        self.cushion_has_anchor(&bx) && !self.cushion_covered(&bx)
    }

    /// `CushionItem.useOn`.
    pub(super) fn use_cushion_item(
        &mut self,
        i: usize,
        hand: Hand,
        clicked: BlockPos,
        face: Face,
        cursor: [f32; 3],
    ) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].clone() else {
            return false;
        };
        let Some(color) = items::name(stack.item).and_then(item_color) else {
            return false;
        };
        if face != Face::Up
            || !matches!(
                self.players[i].game_mode,
                GameMode::Survival | GameMode::Creative
            )
        {
            return true;
        }
        let cell = if self.block_at(clicked).is_some_and(blocks::is_replaceable) {
            clicked
        } else {
            face.offset(clicked)
        };
        // `Vec3.atCenterOfWithY(cell, clickY)`; the click is on the top face of `clicked`.
        let click_y = f64::from(clicked.y) + f64::from(cursor[1]);
        let pad = Pad {
            color,
            at: Position {
                x: f64::from(cell.x) + 0.5,
                y: click_y,
                z: f64::from(cell.z) + 0.5,
            },
            yaw: self.players[i].rotation.yaw.rem_euclid(360.0),
        };
        let bx = pad.bbox();
        if !self.cushion_survives(&pad) || self.cushion_buried(&bx) {
            return true;
        }
        if self.hangings.values().any(|h| {
            h.pad().is_some() && h.bbox().intersects(&bx)
        }) {
            return true;
        }
        let mut pad = pad;
        // `Direction.fromYRot`: the nearest of south, west, north and east.
        pad.yaw = ((f64::from(pad.yaw) / 90.0 + 0.5).floor().rem_euclid(4.0) * 90.0) as f32;
        let mut hanging = self.new_hanging(cell, Face::Up, Decor::Cushion(pad));
        hanging.synced = hanging.appearance();
        hanging.synced_state = hanging.sync_state();
        let at = hanging.pad().map(|p| p.at);
        let id = self.alloc_entity_id();
        self.hangings.insert(id, hanging);
        if let Some(at) = at {
            self.world_sound("entity.cushion.place", at, 0.75, 0.8);
        }
        self.consume_hand_item(i, hand);
        self.cushion_fire_check(id);
        true
    }

    /// `Cushion.interact`: sit down.
    pub(super) fn interact_cushion(&mut self, i: usize, id: i32) -> bool {
        let rider = self.players[i].entity_id;
        if self.players[i].sneaking || self.rides.is_ridden(id) {
            return false;
        }
        if self.mount_entity(rider, id)
            && let Some(at) = self.hangings.get(&id).and_then(Hanging::pad).map(|p| p.at)
        {
            self.world_sound("entity.cushion.sit", at, 1.0, 1.0);
        }
        true
    }

    /// `Cushion.hurtServer` through `BlockAttachedEntity`: any hurt breaks it, except for a player
    /// who may not build.
    pub(super) fn hurt_cushion(&mut self, id: i32, hit: HangingHit) -> bool {
        if let HangingHit::Player(i) = hit
            && self.players[i].game_mode == GameMode::Adventure
        {
            return false;
        }
        self.break_hanging(id, hit);
        true
    }

    /// `Cushion.dropItem`.
    pub(super) fn drop_cushion(&mut self, id: i32, hit: HangingHit) {
        let Some(pad) = self.hangings.get(&id).and_then(Hanging::pad).cloned() else {
            return;
        };
        self.world_sound("entity.cushion.break", pad.at, 1.0, 1.0);
        let infinite =
            matches!(hit, HangingHit::Player(i) if self.players[i].game_mode == GameMode::Creative);
        if !self.rule(composter_world::gamerules::Rule::EntityDrops) || infinite {
            return;
        }
        let name = format!("minecraft:{}_cushion", COLORS[usize::from(pad.color) % 16]);
        if let Some(item) = items::id(&name) {
            let at = Position {
                y: pad.at.y + HEIGHT * 0.5,
                ..pad.at
            };
            self.spawn_item_raw(at, crate::session::ItemStack::new(item, 1), Velocity::default(), 10);
        }
    }

    /// `Cushion.destroyIfInFire`.
    pub(super) fn cushion_fire_check(&mut self, id: i32) {
        let Some(pad) = self.hangings.get(&id).and_then(Hanging::pad) else {
            return;
        };
        let deflated = pad.bbox().inflate(-1.0e-7, -1.0e-7, -1.0e-7);
        let burning = cells_in(&deflated).into_iter().any(|cell| {
            self.block_at(cell).is_some_and(|s| {
                matches!(
                    blocks::name(s),
                    Some("minecraft:fire" | "minecraft:soul_fire")
                )
            })
        });
        if burning {
            self.break_hanging(id, HangingHit::Other);
        }
    }

    pub(super) fn pad_record(h: &Hanging, pad: &Pad) -> EntityRecord {
        EntityRecord {
            id: "minecraft:cushion".to_owned(),
            uuid: h.uuid,
            position: [pad.at.x, pad.at.y, pad.at.z],
            motion: [0.0; 3],
            rotation: [pad.yaw, 0.0],
            on_ground: false,
            common: h.common.clone(),
            data: EntityData::Hanging(HangingData {
                block_pos: [h.pos.x, h.pos.y, h.pos.z],
                facing: 0,
                kind: HangingKind::Cushion { color: pad.color },
            }),
        }
    }

    pub(super) fn pad_from_record(&mut self, record: EntityRecord) -> Option<i32> {
        let EntityData::Hanging(HangingData {
            kind: HangingKind::Cushion { color },
            ..
        }) = record.data
        else {
            return None;
        };
        let at = Position {
            x: record.position[0].clamp(-MAX_HORIZONTAL, MAX_HORIZONTAL),
            y: record.position[1].clamp(-2.0e7, 2.0e7),
            z: record.position[2].clamp(-MAX_HORIZONTAL, MAX_HORIZONTAL),
        };
        let pad = Pad {
            color: color % 16,
            at,
            yaw: record.rotation[0],
        };
        let cell = BlockPos::new(
            at.x.floor() as i32,
            at.y.floor() as i32,
            at.z.floor() as i32,
        );
        let mut hanging = self.new_hanging(cell, Face::Up, Decor::Cushion(pad));
        hanging.uuid = record.uuid;
        hanging.common = record.common;
        hanging.synced = hanging.appearance();
        hanging.synced_state = hanging.sync_state();
        let id = self.alloc_entity_id();
        self.hangings.insert(id, hanging);
        Some(id)
    }
}
