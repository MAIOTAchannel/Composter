//! Enchantments on boots: Depth Strider, Soul Speed and Frost Walker, and the frosted ice
//! the last one leaves behind (`FrostedIceBlock`).
//!
//! In 26.3 these are data-driven enchantment effects. They run when the wearer changes the block
//! it stands in, or when the boots change (`EnchantmentHelper.runLocationChangedEffects`):
//!
//! - Depth Strider is an `ATTRIBUTES` effect, `water_movement_efficiency` + 1/3 per level.
//! - Soul Speed adds `movement_speed` `0.0405 + 0.0105 * (level - 1)` and `movement_efficiency`
//!   `+1` (it cancels the speed factor of soul sand and soil) while the wearer walks on a
//!   `#soul_speed_blocks` block, and keeps them in the air until it lands elsewhere. Every block
//!   change on such a block (on the ground) wears the boots by 1 with a 4% chance. While walking
//!   there, a soul sound plays about once per five ticks.
//! - Frost Walker turns the still water source below an on-ground wearer into frosted ice in a
//!   disk of radius `3 + (level - 1)`.
//!
//! The movement itself is the client's (a Java client reads the attributes), so the server sends
//! the modifiers as `Update Attributes`. A Bedrock client applies its own enchantments to its
//! own movement; only the blocks and the boot wear are the server's there.
//!
//! Frosted ice ages and melts back into water through a scheduled tick (`FrostedIceBlock.tick`).

use composter_data::blocks;
use composter_data::items::{self, EquipSlot};
use composter_world::{BlockPos, BlockState};

use super::blocks::ContainerFate;
use super::attributes::{ADD_MULTIPLIED_TOTAL, ADD_VALUE};
use super::effects;
use super::inventory::enchant_level;
use super::phys::Bx;
use super::{Game, Player};
use crate::session::{
    AttributeSnapshot, Edition, FEET_SLOT, GameMode, ItemStack, Position, Slot, ViewUpdate,
};

/// `minecraft:attribute` registry ids.
pub(super) const ATTRIBUTE_MOVEMENT_EFFICIENCY: i32 = 25;
pub(super) const ATTRIBUTE_MOVEMENT_SPEED: i32 = 26;
pub(super) const ATTRIBUTE_WATER_MOVEMENT_EFFICIENCY: i32 = 37;
/// The base of a player's `movement_speed`.
const PLAYER_SPEED: f64 = 0.1;

const FROSTED_ICE: &str = "minecraft:frosted_ice";

/// What the client was last told about the wearer's boots.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct BootSync {
    /// Depth Strider level.
    depth: u8,
    /// Soul Speed level while it is active, else 0.
    soul: u8,
    /// Whether a movement-speed list was sent (so it is cleared again).
    speed_sent: bool,
    sprinting: bool,
    speed_effect: u32,
    slowness_effect: u32,
    /// The `minecraft:powder_snow` speed modifier amount (0: none).
    frost: f64,
}

/// The enchantments of the boots a player wears, if they are boots.
fn boots_of(p: &Player) -> Option<&ItemStack> {
    p.inventory[usize::from(FEET_SLOT)]
        .as_ref()
        .filter(|s| items::armor(s.item).is_some_and(|a| a.slot == EquipSlot::Feet))
}

fn is_soul_block(state: BlockState) -> bool {
    matches!(
        blocks::name(state),
        Some("minecraft:soul_sand" | "minecraft:soul_soil")
    )
}

/// Soul Speed's `movement_speed` amount.
pub(super) fn soul_speed_bonus(level: u8) -> f64 {
    0.0405 + 0.0105 * f64::from(level.saturating_sub(1))
}

impl Game {
    /// The block whose properties move the entity (`getBlockPosBelowThatAffectsMyMovement`).
    fn block_below_feet(&self, at: Position) -> Option<BlockState> {
        self.block_at(BlockPos::new(
            at.x.floor() as i32,
            (at.y - 0.500_001).floor() as i32,
            at.z.floor() as i32,
        ))
    }

    /// Runs the location-changed effects of the boots when the wearer entered another block or
    /// changed boots, and keeps the client's attribute modifiers in step.
    pub(super) fn tick_boots(&mut self, i: usize) {
        let p = &self.players[i];
        if p.closing || p.dead || !p.loaded || !p.here {
            return;
        }
        let cell = BlockPos::new(
            p.position.x.floor() as i32,
            p.position.y.floor() as i32,
            p.position.z.floor() as i32,
        );
        let boots = boots_of(p);
        let depth = boots.map_or(0, |s| enchant_level(s, "minecraft:depth_strider"));
        let soul = boots.map_or(0, |s| enchant_level(s, "minecraft:soul_speed"));
        let frost = boots.map_or(0, |s| enchant_level(s, "minecraft:frost_walker"));
        let boots_id = boots.map(|s| s.item);
        let changed = p.boot_cell != Some(cell) || p.boot_sig != (boots_id, depth, soul, frost);
        if changed {
            let moved = p.boot_cell != Some(cell);
            let player = &mut self.players[i];
            player.boot_cell = Some(cell);
            player.boot_sig = (boots_id, depth, soul, frost);
            self.boots_location_changed(i, cell, depth, soul, frost, moved);
        }
        self.soul_speed_tick(i, soul);
        self.sync_boot_attributes(i, depth);
    }

    fn boots_location_changed(
        &mut self,
        i: usize,
        cell: BlockPos,
        depth: u8,
        soul: u8,
        frost: u8,
        moved: bool,
    ) {
        let _ = depth;
        let p = &self.players[i];
        let riding = self.rides.vehicle(p.entity_id).is_some();
        let on_ground = p.on_ground;
        let position = p.position;
        let flying = p.flying;
        // Soul Speed: switch on over soul sand / soil, stay on in the air.
        let on_soul = self.block_below_feet(position).is_some_and(is_soul_block);
        let was = self.players[i].soul_active;
        let active =
            soul > 0 && !riding && !flying && if was { on_soul || !on_ground } else { on_soul };
        self.players[i].soul_active = active;
        // Wear: 4% per block change on soul ground.
        if soul > 0
            && moved
            && !riding
            && on_ground
            && on_soul
            && self.players[i].game_mode != GameMode::Creative
            && self.rng.next_f32() < 0.04
        {
            self.damage_boots(i, 1);
        }
        if frost > 0 && !riding && on_ground {
            self.frost_walk(i, cell, frost);
        }
    }

    /// One point of direct wear on the boots (`ChangeItemDamage`).
    fn damage_boots(&mut self, i: usize, amount: u16) {
        let Some(mut stack) = self.players[i].inventory[usize::from(FEET_SLOT)].clone() else {
            return;
        };
        let max = items::max_damage(stack.item);
        if max == 0 {
            return;
        }
        stack.damage = stack.damage.saturating_add(amount);
        let broke = stack.damage >= max;
        let item = stack.item;
        self.players[i].put_slot(Slot::Inventory(FEET_SLOT), (!broke).then_some(stack));
        if broke {
            self.award_item_stat(i, super::stats::StatType::Broken, item, 1);
            let at = self.players[i].position;
            self.emit_sound("minecraft:entity.item.break", at, 0.8, 1.0);
        }
    }

    /// Soul Speed's `TICK` sound: every fifth tick of walking on soul ground, 35% of the time.
    fn soul_speed_tick(&mut self, i: usize, soul: u8) {
        let p = &self.players[i];
        if soul == 0
            || !p.on_ground
            || !p.soul_active
            || !self.ticks.is_multiple_of(5)
            || (p.position.x - p.move_origin.x).hypot(p.position.z - p.move_origin.z) < 1.0e-5
            || !self.block_below_feet(p.position).is_some_and(is_soul_block)
        {
            return;
        }
        if self.rng.next_f32() < 0.35 {
            let at = self.players[i].position;
            let pitch = 0.6 + self.rng.next_f32() * 0.4;
            self.emit_sound("minecraft:particle.soul_escape", at, 0.6, pitch);
        }
    }

    /// `ReplaceDisk` of Frost Walker: still water with air above and nothing in the way, within
    /// `radius` of the wearer below the feet, becomes frosted ice.
    fn frost_walk(&mut self, i: usize, cell: BlockPos, level: u8) {
        let radius = (3 + i32::from(level.saturating_sub(1))).clamp(0, 16);
        let at = self.players[i].position;
        let centre = BlockPos::new(cell.x, cell.y - 1, cell.z);
        let Some(ice) = blocks::state_from_properties("minecraft:frosted_ice", &[("age", "0")])
        else {
            return;
        };
        let mut changes = Vec::new();
        for x in centre.x - radius..=centre.x + radius {
            for z in centre.z - radius..=centre.z + radius {
                let (dx, dz) = (f64::from(x) + 0.5 - at.x, f64::from(z) + 0.5 - at.z);
                if dx * dx + dz * dz >= f64::from(radius * radius) {
                    continue;
                }
                let pos = BlockPos::new(x, centre.y, z);
                let still_water = self.block_at(pos).is_some_and(|s| {
                    blocks::name(s) == Some("minecraft:water")
                        && blocks::properties(s).any(|(k, v)| k == "level" && v == "0")
                });
                let air_above = self
                    .block_at(BlockPos::new(x, centre.y + 1, z))
                    .is_some_and(blocks::is_air);
                if still_water
                    && air_above
                    && self.frost_cell_unobstructed(pos)
                    && self.entity_block_form_allowed(Some(i), -1, pos, ice)
                {
                    changes.push((pos, ice));
                }
            }
        }
        if changes.is_empty() {
            return;
        }
        self.apply_block_changes(&changes, ContainerFate::Discard);
    }

    /// The Frost Walker block predicate tests a full cube against entities that block building.
    fn frost_cell_unobstructed(&self, pos: BlockPos) -> bool {
        let min = [f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)];
        let cube = Bx {
            min,
            max: [min[0] + 1.0, min[1] + 1.0, min[2] + 1.0],
        };
        !self.players.iter().any(|p| {
            p.here
                && !p.closing
                && !p.dead
                && p.game_mode != GameMode::Spectator
                && super::items::player_box(p).intersects(&cube)
        }) && !self
            .mobs
            .values()
            .any(|m| m.alive() && m.bbox().intersects(&cube))
            && !self.vehicles.values().any(|v| v.bbox().intersects(&cube))
            && !self.tnts.values().any(|t| t.bbox().intersects(&cube))
            && !self.falling.values().any(|f| f.bbox().intersects(&cube))
            && !self.crystals.values().any(|c| c.bbox().intersects(&cube))
    }

    /// `FrostedIceBlock.tick`: the ice ages (or melts) once the light is bright enough, and
    /// keeps rescheduling itself until it is water again.
    pub(super) fn tick_frosted_ice(&mut self, pos: BlockPos, state: BlockState) {
        let age = blocks::properties(state)
            .find(|(k, _)| *k == "age")
            .and_then(|(_, v)| v.parse::<u8>().ok())
            .unwrap_or(0);
        if self.rng.below(3) == 0 || self.frosted_neighbours(pos) < 4 {
            let light = if self.dim == composter_world::Dimension::End {
                self.block_brightness(pos)
            } else {
                self.max_local_brightness(pos)
            };
            // `brightness > 11 - age - state.getLightDampening()`.
            let dampening = i32::from(blocks::light_opacity(state));
            if i32::from(light) > 11 - i32::from(age) - dampening
                && self.frosted_slightly_melt(pos, age)
            {
                for dir in NEIGHBOURS {
                    let n = BlockPos::new(pos.x + dir[0], pos.y + dir[1], pos.z + dir[2]);
                    let Some(ns) = self.block_at(n) else {
                        continue;
                    };
                    if blocks::name(ns) == Some(FROSTED_ICE) {
                        let nage = blocks::properties(ns)
                            .find(|(k, _)| *k == "age")
                            .and_then(|(_, v)| v.parse::<u8>().ok())
                            .unwrap_or(0);
                        if !self.frosted_slightly_melt(n, nage) {
                            let delay = 20 + u64::from(self.rng.below(21));
                            self.chunks.schedule_tick(n, FROSTED_ICE, delay);
                        }
                    }
                }
                return;
            }
        }
        let delay = 20 + u64::from(self.rng.below(21));
        self.chunks.schedule_tick(pos, FROSTED_ICE, delay);
    }

    /// `slightlyMelt`: one more age, or the melt (true) once it is 3.
    fn frosted_slightly_melt(&mut self, pos: BlockPos, age: u8) -> bool {
        if age < 3 {
            let next =
                blocks::state_from_properties(FROSTED_ICE, &[("age", &(age + 1).to_string())]);
            if let Some(next) = next {
                self.apply_block_changes(&[(pos, next)], ContainerFate::Discard);
            }
            false
        } else {
            self.melt_frosted_ice(pos);
            true
        }
    }

    /// `IceBlock.melt`: water (the Nether evaporates it).
    fn melt_frosted_ice(&mut self, pos: BlockPos) {
        if let Some(state) = self.frosted_melt_state()
            && self.block_change_allowed(crate::extension::BlockChangeKind::Fade, pos, state, None)
        {
            self.apply_block_changes(&[(pos, state)], ContainerFate::Discard);
        }
    }

    pub(super) fn frosted_melt_state(&self) -> Option<BlockState> {
        if self.dim.is_ultrawarm() {
            blocks::default_state("minecraft:air")
        } else {
            blocks::state_from_properties("minecraft:water", &[("level", "0")])
        }
    }

    pub(super) fn frosted_neighbours(&self, pos: BlockPos) -> usize {
        NEIGHBOURS
            .iter()
            .filter(|d| {
                self.block_at(BlockPos::new(pos.x + d[0], pos.y + d[1], pos.z + d[2]))
                    .is_some_and(|s| blocks::name(s) == Some(FROSTED_ICE))
            })
            .count()
    }

    /// The End uses only block light for frosted ice, even if sky light is present.
    fn block_brightness(&self, pos: BlockPos) -> u8 {
        self.chunks.get(pos.chunk()).map_or(0, |chunk| {
            chunk.block_light((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
        })
    }

    /// `Level.getMaxLocalRawBrightness`: block light or sky light reduced by sky darkness.
    pub(super) fn max_local_brightness(&self, pos: BlockPos) -> u8 {
        self.chunks.get(pos.chunk()).map_or(0, |chunk| {
            let (x, z) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
            chunk.block_light(x, pos.y, z).max(
                chunk
                    .sky_light(x, pos.y, z)
                    .saturating_sub(self.sky_darkness()),
            )
        })
    }

    /// The `movement_speed` snapshot the Java client gets: the base and modifiers set through the API, then the
    /// sprint, speed effect, slowness, Soul Speed and powder snow modifiers (the packet replaces the list).
    pub(super) fn movement_speed_snapshot(
        &self,
        i: usize,
        template: AttributeSnapshot,
    ) -> AttributeSnapshot {
        let p = &self.players[i];
        let soul = if p.soul_active {
            boots_of(p).map_or(0, |s| enchant_level(s, "minecraft:soul_speed"))
        } else {
            0
        };
        let frost = self.frost_speed_amount(i);
        let speed_effect = effects::level(&p.effects, effects::ids::SPEED).unwrap_or(0);
        let slowness_effect = effects::level(&p.effects, effects::ids::SLOWNESS).unwrap_or(0);
        let mut speed: Vec<(String, f64, u8)> = p
            .attrs
            .modifiers("movement_speed")
            .iter()
            .map(|m| (m.id.clone(), m.amount, m.op))
            .collect();
        if p.sprinting {
            speed.push(("minecraft:sprinting".to_owned(), 0.3, ADD_MULTIPLIED_TOTAL));
        }
        if speed_effect > 0 {
            speed.push((
                "minecraft:effect.speed".to_owned(),
                0.2 * f64::from(speed_effect),
                ADD_MULTIPLIED_TOTAL,
            ));
        }
        if slowness_effect > 0 {
            speed.push((
                "minecraft:effect.slowness".to_owned(),
                -0.15 * f64::from(slowness_effect),
                ADD_MULTIPLIED_TOTAL,
            ));
        }
        if soul > 0 {
            speed.push((
                "minecraft:enchantment.soul_speed/feet".to_owned(),
                soul_speed_bonus(soul),
                ADD_VALUE,
            ));
        }
        if frost != 0.0 {
            speed.push(("minecraft:powder_snow".to_owned(), frost, ADD_VALUE));
        }
        AttributeSnapshot {
            attribute: template.attribute,
            base: p.attrs.base("movement_speed").unwrap_or(PLAYER_SPEED),
            modifiers: speed,
        }
    }

    /// Sends the attribute modifiers the boots and the speed effects imply when they changed
    /// (Java only; the packet replaces the modifier list of the attribute).
    fn sync_boot_attributes(&mut self, i: usize, depth: u8) {
        let p = &self.players[i];
        if p.profile.edition != Edition::Java {
            return;
        }
        let soul = if p.soul_active {
            boots_of(p).map_or(0, |s| enchant_level(s, "minecraft:soul_speed"))
        } else {
            0
        };
        let speed_effect = effects::level(&p.effects, effects::ids::SPEED).unwrap_or(0);
        let slowness_effect = effects::level(&p.effects, effects::ids::SLOWNESS).unwrap_or(0);
        let frost = self.frost_speed_amount(i);
        let p = &self.players[i];
        let now = BootSync {
            depth,
            frost,
            soul,
            speed_sent: soul > 0 || frost != 0.0 || p.boot_sync.speed_sent && p.boot_sync.soul > 0,
            sprinting: p.sprinting,
            speed_effect,
            slowness_effect,
        };
        let before = p.boot_sync;
        // The speed list matters only while Soul Speed (or its removal) is involved.
        let speed_relevant = soul > 0
            || before.soul > 0
            || frost != 0.0
            || before.frost != 0.0
            || p.attrs.customized("movement_speed");
        let speed_changed = speed_relevant
            && (soul != before.soul
                || frost != before.frost
                || now.sprinting != before.sprinting
                || speed_effect != before.speed_effect
                || slowness_effect != before.slowness_effect);
        let depth_changed = depth != before.depth;
        if !speed_changed && !depth_changed {
            self.players[i].boot_sync.sprinting = now.sprinting;
            self.players[i].boot_sync.speed_effect = speed_effect;
            self.players[i].boot_sync.slowness_effect = slowness_effect;
            return;
        }
        let mut attributes = Vec::new();
        if depth_changed {
            attributes.push(AttributeSnapshot {
                attribute: ATTRIBUTE_WATER_MOVEMENT_EFFICIENCY,
                base: 0.0,
                modifiers: if depth > 0 {
                    vec![(
                        "minecraft:enchantment.depth_strider/feet".to_owned(),
                        f64::from(0.333_333_34_f32) * f64::from(depth),
                        ADD_VALUE,
                    )]
                } else {
                    Vec::new()
                },
            });
        }
        if speed_changed {
            let speed = self.movement_speed_snapshot(
                i,
                AttributeSnapshot {
                    attribute: ATTRIBUTE_MOVEMENT_SPEED,
                    base: PLAYER_SPEED,
                    modifiers: Vec::new(),
                },
            );
            attributes.push(speed);
            attributes.push(AttributeSnapshot {
                attribute: ATTRIBUTE_MOVEMENT_EFFICIENCY,
                base: 0.0,
                modifiers: if soul > 0 {
                    vec![(
                        "minecraft:enchantment.soul_speed/feet".to_owned(),
                        1.0,
                        ADD_VALUE,
                    )]
                } else {
                    Vec::new()
                },
            });
        }
        self.players[i].boot_sync = now;
        self.players[i].send(ViewUpdate::AttributeModifiers { attributes });
    }
}

const NEIGHBOURS: [[i32; 3]; 6] = [
    [0, -1, 0],
    [0, 1, 0],
    [0, 0, -1],
    [0, 0, 1],
    [-1, 0, 0],
    [1, 0, 0],
];
