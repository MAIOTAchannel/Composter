//! Signs and hanging signs (`SignBlock`, `SignBlockEntity`, `SignText`).
//!
//! * Placing a sign opens the editor on its front (`SignBlock.setPlacedBy`).
//! * A click without an applicator opens the editor for the side the player faces
//!   (`getSlotPlayerIsFacing`), unless the sign is waxed (a sound and nothing else), another
//!   player is editing it, or its text has components that are not plain text.
//! * Dye, glow ink, ink and honeycomb change the side the player faces (`SignApplicator`); the
//!   item is used up in survival.
//! * The editor answers with the four lines of one side (`ServerboundSignUpdatePacket`).
//!   Only the player the server allowed ([`composter_world::Sign::editor`]) may change an unwaxed
//!   sign, and only while they stay in reach.

use std::sync::Arc;

use composter_data::{blocks, items};
use composter_world::{BlockEntity, BlockPos, BlockState, DYE_NAMES, Sign};

use super::Game;
use crate::session::{GameMode, Hand, ViewUpdate};

/// How far from the block a player may still finish an edit
/// (`isWithinBlockInteractionRange(pos, 4.0)`: the interaction range 4.5 plus 4).
const EDIT_RANGE: f64 = 8.5;

pub(super) fn is_sign(state: BlockState) -> bool {
    matches!(
        blocks::block_entity_type(state),
        Some("minecraft:sign" | "minecraft:hanging_sign")
    )
}

fn property(state: BlockState, key: &str) -> Option<&'static str> {
    blocks::properties(state).find_map(|(k, v)| (k == key).then_some(v))
}

/// `SignBlock.getYRotationDegrees`.
fn sign_yaw(state: BlockState) -> f32 {
    if let Some(rotation) = property(state, "rotation").and_then(|v| v.parse::<u8>().ok()) {
        return f32::from(rotation) * 22.5;
    }
    match property(state, "facing") {
        Some("west") => 90.0,
        Some("north") => 180.0,
        Some("east") => 270.0,
        _ => 0.0,
    }
}

/// `SignBlock.getSignHitboxCenterPosition`: the centre of the shape of a wall sign.
fn hitbox_centre(state: BlockState) -> (f64, f64) {
    let is_wall_sign = blocks::name(state).is_some_and(|n| n.ends_with("_wall_sign"));
    if !is_wall_sign {
        return (0.5, 0.5);
    }
    match property(state, "facing") {
        Some("north") => (0.5, 0.9375),
        Some("south") => (0.5, 0.0625),
        Some("west") => (0.9375, 0.5),
        Some("east") => (0.0625, 0.5),
        _ => (0.5, 0.5),
    }
}

/// `Mth.degreesDifferenceAbs`.
fn degrees_difference_abs(a: f32, b: f32) -> f32 {
    let d = (b - a).rem_euclid(360.0);
    if d > 180.0 { 360.0 - d } else { d }
}

/// `ChatFormatting.stripFormatting`: removes every section sign and the code after it.
fn strip_formatting(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{a7}' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

fn dye_id(item: u32) -> Option<u8> {
    let name = items::name(item)?
        .strip_prefix("minecraft:")?
        .strip_suffix("_dye")?;
    DYE_NAMES.iter().position(|n| *n == name).map(|i| i as u8)
}

impl Game {
    fn sign_at(&self, pos: BlockPos) -> Option<&Sign> {
        match self.chunks.entity(pos)? {
            BlockEntity::Sign(sign) => Some(sign),
            _ => None,
        }
    }

    /// The player allowed to edit while still near enough; a stale permission does not lock the
    /// sign (`clearInvalidPlayerWhoMayEdit`).
    fn live_editor(&self, pos: BlockPos, sign: &Sign) -> Option<uuid::Uuid> {
        let editor = sign.editor?;
        self.players
            .iter()
            .any(|p| {
                p.profile.uuid == editor
                    && !p.closing
                    && super::mining::within_range(p.position, p.sneaking, pos, EDIT_RANGE)
            })
            .then_some(editor)
    }

    /// `getSlotPlayerIsFacing`: true for the front.
    pub(super) fn facing_front(&self, i: usize, pos: BlockPos, state: BlockState) -> bool {
        let p = &self.players[i];
        let (cx, cz) = hitbox_centre(state);
        let xd = p.position.x - (f64::from(pos.x) + cx);
        let zd = p.position.z - (f64::from(pos.z) + cz);
        let player_yaw = (zd.atan2(xd) * 180.0 / std::f64::consts::PI) as f32 - 90.0;
        degrees_difference_abs(sign_yaw(state), player_yaw) <= 90.0
    }

    /// Shows the changed block entity to everybody viewing its chunk.
    pub(super) fn send_block_entity(&mut self, pos: BlockPos) {
        let (Some(entity), Some(state)) = (self.chunks.entity(pos).cloned(), self.block_at(pos))
        else {
            return;
        };
        let entity = Arc::new(entity);
        let chunk = pos.chunk();
        for p in &mut self.players {
            if p.sent_chunks.contains(&chunk) {
                p.send(ViewUpdate::BlockEntity {
                    pos,
                    state,
                    entity: Arc::clone(&entity),
                });
            }
        }
    }

    /// Opens the sign editor for one side. `cause` is the `PlayerSignOpenEvent.Cause` name: a
    /// listener may veto it (nothing opens, nobody becomes the allowed editor).
    pub(super) fn open_sign_editor(&mut self, i: usize, pos: BlockPos, front: bool, cause: &'static str) {
        let uuid = self.players[i].profile.uuid;
        let Some(sign) = self.sign_at(pos).cloned() else {
            return;
        };
        if self.listening() {
            // PlayerSignOpenEvent (`SignBlock.openTextEdit`): the sign as it is now, both sides.
            let mut strs = vec![uuid.to_string(), cause.to_owned(), u8::from(front).to_string()];
            for side in [&sign.front, &sign.back] {
                strs.extend(side.messages.iter().map(|line| line.text()));
            }
            for side in [&sign.front, &sign.back] {
                strs.push(side.color.to_string());
                strs.push(u8::from(side.glowing).to_string());
            }
            strs.push(u8::from(sign.waxed).to_string());
            let mut nums = vec![f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)];
            if self.occur("player_sign_open", strs, &mut nums) {
                return;
            }
        }
        if let Some(BlockEntity::Sign(sign)) = self.chunks.entity_mut(pos) {
            sign.editor = Some(uuid);
            self.players[i].send(ViewUpdate::OpenSignEditor { pos, front });
        }
    }

    /// `SignBlock.setPlacedBy`: a placed sign opens its editor on the front.
    pub(super) fn sign_placed(&mut self, i: usize, pos: BlockPos) {
        if !self.block_at(pos).is_some_and(is_sign) || !self.chunks.ensure_data_entity(pos) {
            return;
        }
        let editable = self
            .sign_at(pos)
            .is_some_and(|s| !s.waxed && s.front.has_editable_text());
        if editable {
            self.open_sign_editor(i, pos, true, "PLACE");
        }
    }

    /// `SignBlock.useItemOn` and `useWithoutItem`. True when the click is consumed.
    pub(super) fn use_sign(
        &mut self,
        i: usize,
        hand: Hand,
        pos: BlockPos,
        state: BlockState,
        item: Option<u32>,
    ) -> bool {
        if !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        let Some(sign) = self.sign_at(pos).cloned() else {
            return false;
        };
        let may_build = matches!(
            self.players[i].game_mode,
            GameMode::Survival | GameMode::Creative
        );
        let uuid = self.players[i].profile.uuid;
        let other_editing = self
            .live_editor(pos, &sign)
            .is_some_and(|editor| editor != uuid);
        let front = self.facing_front(i, pos, state);
        let name = item.and_then(items::name);
        let dye = item.and_then(dye_id);
        let applicator = dye.is_some()
            || matches!(
                name,
                Some("minecraft:glow_ink_sac" | "minecraft:ink_sac" | "minecraft:honeycomb")
            );
        if applicator && may_build && !sign.waxed && !other_editing {
            let mut next = sign.clone();
            let side = if front {
                &mut next.front
            } else {
                &mut next.back
            };
            let sound = match (name, dye) {
                (_, Some(dye)) => {
                    let changed = side.color != dye;
                    side.color = dye;
                    changed.then_some("item.dye.use")
                }
                (Some("minecraft:glow_ink_sac"), _) => {
                    let changed = !side.glowing;
                    side.glowing = true;
                    changed.then_some("item.glow_ink_sac.use")
                }
                (Some("minecraft:ink_sac"), _) => {
                    let changed = side.glowing;
                    side.glowing = false;
                    changed.then_some("item.ink_sac.use")
                }
                _ => {
                    next.waxed = true;
                    Some("item.honeycomb.wax_on")
                }
            };
            if let Some(sound) = sound {
                if let Some(BlockEntity::Sign(stored)) = self.chunks.entity_mut(pos) {
                    **stored = next;
                }
                self.send_block_entity(pos);
                self.block_sound(pos, sound, 1.0, 1.0, None);
                self.consume_hand_item(i, hand);
                return true;
            }
        }
        if hand != Hand::Main {
            return false;
        }
        if sign.waxed {
            let sound = if blocks::name(state).is_some_and(|n| n.contains("hanging")) {
                "block.hanging_sign.waxed_interact_fail"
            } else {
                "block.sign.waxed_interact_fail"
            };
            self.block_sound(pos, sound, 1.0, 1.0, None);
            return true;
        }
        let text = if front { &sign.front } else { &sign.back };
        if !other_editing && may_build && text.has_editable_text() {
            self.open_sign_editor(i, pos, front, "INTERACT");
            return true;
        }
        false
    }

    /// `ServerGamePacketListenerImpl.updateSignText` / `SignBlockEntity.updateSignText`.
    pub(super) fn update_sign(&mut self, i: usize, pos: BlockPos, front: bool, lines: [String; 4]) {
        let uuid = self.players[i].profile.uuid;
        let Some(sign) = self.sign_at(pos).cloned() else {
            return;
        };
        if sign.waxed || self.live_editor(pos, &sign) != Some(uuid) {
            tracing::warn!(
                player = %self.players[i].profile.name,
                "tried to change a sign that they may not edit"
            );
            return;
        }
        if self.listening() {
            // SignChangeEvent: the player, the block, the side and the four lines; a listener can cancel the edit.
            let mut strs = vec![uuid.to_string(), u8::from(front).to_string()];
            strs.extend(lines.iter().cloned());
            let mut nums = vec![f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)];
            if self.occur("sign_change", strs, &mut nums) {
                self.send_block_entity(pos);
                return;
            }
        }
        if let Some(BlockEntity::Sign(stored)) = self.chunks.entity_mut(pos) {
            let side = if front {
                &mut stored.front
            } else {
                &mut stored.back
            };
            for (n, line) in lines.iter().enumerate() {
                side.messages[n] = side.messages[n].with_text(&strip_formatting(line));
            }
            side.filtered = None;
            stored.editor = None;
        }
        self.send_block_entity(pos);
    }
}
