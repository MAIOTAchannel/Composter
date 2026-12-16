//! Bow, crossbow, trident and shield: use states, ammunition, durability and blocking.
//!
//! Follows vanilla Java Edition 26.3 (`BowItem`, `CrossbowItem`, `TridentItem`,
//! `ProjectileWeaponItem`, `BlocksAttacks`):
//! - A bow is drawn while the use button is held; on release the power is
//!   [`arrows::bow_power`] of the held ticks (nothing below `0.1`), the arrow flies at
//!   `power * 3` with inaccuracy `1.0`, is critical at full power and costs one durability.
//! - The ammunition is searched off hand, main hand, then the inventory slots in order. Creative
//!   players (and Infinity with a plain arrow) use no ammunition; such arrows can only be picked
//!   up by creative players.
//! - A crossbow loads once the charge time (`1.25 s`, less `0.25 s` per Quick Charge level) has
//!   passed and stores the arrows in its `charged_projectiles` component ([`crate::charged`]).
//!   Using a loaded crossbow fires everything in it at `3.15` with full-power (critical)
//!   arrows; Multishot adds two arrows at -10 and +10 degrees, Piercing lets arrows go through.
//! - A trident is thrown on release after at least 10 ticks (`2.5`, damage 8), costing one
//!   durability and the item. Riptide is not implemented: such a trident cannot be used.
//! - A shield blocks after 5 ticks of use. Attacks and projectiles from its front 180 degrees
//!   (except those that bypass shields) are absorbed completely; it loses `floor(1 + damage)`
//!   durability for blocked damage of 3 or more. An axe disables it for 100 ticks.
//!
//! Not modelled: firework rockets in a crossbow (there are no fireworks), Riptide, Channeling
//! (there is no thunder), attacker knockback from a blocked melee hit, cooldown display.

mod kinetic;

use composter_data::{items, tags};

use super::Game;
use super::arrows::{Pickup, ShotSpec, bow_power};
use super::enchant_effects;
use super::inventory::enchant_level;
use super::items::player_box;
use super::mining::eye_height;
use super::phys::Bx;
use super::projectiles::inherited_motion;
use crate::charged::{ChargedProjectile, charged_projectiles, is_charged, set_charged_projectiles};
use crate::extension::DamageCause;
use crate::session::Velocity;
use crate::session::{
    GameMode, Hand, ItemStack, OFFHAND_SLOT, Position, ProjectileKind, Rotation, Slot, ViewUpdate,
};

/// Ticks of use before a shield blocks (`block_delay_seconds` 0.25).
pub(super) const SHIELD_DELAY: u32 = 5;
/// Ticks a trident must be held before it can be thrown (`TridentItem.THROW_THRESHOLD_TIME`).
const TRIDENT_MIN_TICKS: u32 = 10;
/// Damage of the Riptide spin attack (`startAutoSpinAttack(20, 8.0F, ...)`).
const SPIN_DAMAGE: f32 = 8.0;
/// Ticks an axe disables a shield (5 seconds).
pub(super) const SHIELD_DISABLE_TICKS: u64 = 100;
const CROSSBOW_ARROW_POWER: f32 = 3.15;
const TRIDENT_POWER: f32 = 2.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UseKind {
    Bow,
    Crossbow,
    Trident,
    Shield,
    Spyglass,
    Spear,
    /// Items that only start the use animation (`startUsingItem` in `use`): bundles,
    /// goat horns and eyes of ender. What they do while used is not modelled.
    Held,
    /// A brush on a suspicious block (`BrushItem`); started by [`Game::use_brush`].
    Brush,
}

/// An item being used for more than an instant.
#[derive(Debug, Clone)]
pub(super) struct Using {
    pub hand: Hand,
    /// Inventory slot of the item (`held` for the main hand, `OFFHAND_SLOT`).
    pub slot: u8,
    pub item: u32,
    pub kind: UseKind,
    /// Ticks the item was used so far.
    pub ticks: u32,
    /// Unique living entity ids and the last contact tick in this one continuous use.
    pub contacts: std::collections::HashMap<i32, u64>,
}

impl Using {
    /// What observers see: the hand, and whether a shield is up.
    pub(super) fn display(&self) -> (Hand, bool) {
        (
            self.hand,
            self.kind == UseKind::Shield && self.ticks >= SHIELD_DELAY,
        )
    }
}

fn use_kind(item: u32) -> Option<UseKind> {
    match items::name(item)? {
        "minecraft:bow" => Some(UseKind::Bow),
        "minecraft:crossbow" => Some(UseKind::Crossbow),
        "minecraft:trident" => Some(UseKind::Trident),
        "minecraft:shield" => Some(UseKind::Shield),
        "minecraft:spyglass" => Some(UseKind::Spyglass),
        "minecraft:goat_horn" | "minecraft:ender_eye" => Some(UseKind::Held),
        name if name.ends_with("_bundle") => Some(UseKind::Held),
        name if name.ends_with("_spear") => Some(UseKind::Spear),
        "minecraft:bundle" => Some(UseKind::Held),
        _ => None,
    }
}

/// Ticks a [`UseKind::Held`] item is used before vanilla finishes the use on its own
/// (`getUseDuration`); the eye of ender and the spear stay in use until released.
fn held_ticks(item: u32) -> Option<u32> {
    match items::name(item)? {
        "minecraft:goat_horn" => Some(140),
        "minecraft:bundle" => Some(200),
        name if name.ends_with("_bundle") => Some(200),
        _ => None,
    }
}

fn is_arrow(item: u32) -> bool {
    tags::item_has_tag(item, "minecraft:arrows")
}

/// Ticks a crossbow needs to load (`CrossbowItem.getChargeDuration`).
pub(super) fn crossbow_charge_ticks(quick_charge: u8) -> u32 {
    let seconds = (1.25_f32 - 0.25 * f32::from(quick_charge)).max(0.0);
    (seconds * 20.0).floor() as u32
}

/// The angle of each of `count` projectiles (`ProjectileWeaponItem.shoot`): the first flies
/// straight, the others alternate to the left and right.
pub(super) fn shot_angles(count: usize, max_angle: f32) -> Vec<f32> {
    let step = if count <= 1 {
        0.0
    } else {
        2.0 * max_angle / (count - 1) as f32
    };
    let offset = ((count.max(1) - 1) % 2) as f32 * step / 2.0;
    let mut direction = 1.0;
    (0..count)
        .map(|i| {
            let angle = offset + direction * i.div_ceil(2) as f32 * step;
            direction = -direction;
            angle
        })
        .collect()
}

/// Looking direction for yaw and pitch in degrees (`Entity.calculateViewVector`).
pub(in crate::game) fn view_vector(rotation: Rotation) -> [f64; 3] {
    let (sy, cy) = f64::from(rotation.yaw).to_radians().sin_cos();
    let (sp, cp) = f64::from(rotation.pitch).to_radians().sin_cos();
    [-sy * cp, -sp, cy * cp]
}

/// Rotates `v` around the unit `axis` by `degrees` (Rodrigues).
fn rotate_about(v: [f64; 3], axis: [f64; 3], degrees: f64) -> [f64; 3] {
    let (s, c) = degrees.to_radians().sin_cos();
    let dot = v[0] * axis[0] + v[1] * axis[1] + v[2] * axis[2];
    let cross = [
        axis[1] * v[2] - axis[2] * v[1],
        axis[2] * v[0] - axis[0] * v[2],
        axis[0] * v[1] - axis[1] * v[0],
    ];
    std::array::from_fn(|k| v[k] * c + cross[k] * s + axis[k] * dot * (1.0 - c))
}

fn shot_kind(item: u32) -> ProjectileKind {
    if items::name(item) == Some("minecraft:spectral_arrow") {
        ProjectileKind::SpectralArrow
    } else {
        ProjectileKind::Arrow
    }
}

/// Whether a shield held by a player facing `yaw` blocks damage coming from `source`
/// (within 90 degrees to either side horizontally; no source position always blocks nothing
/// from behind, `None` counts as behind).
pub(super) fn shield_covers(yaw: f32, at: Position, source: Option<Position>) -> bool {
    let Some(source) = source else {
        return false;
    };
    let (sy, cy) = f64::from(yaw).to_radians().sin_cos();
    let facing = [-sy, cy];
    let (dx, dz) = (source.x - at.x, source.z - at.z);
    let length = dx.hypot(dz);
    let dot = if length > 0.0 {
        (dx / length) * facing[0] + (dz / length) * facing[1]
    } else {
        0.0
    };
    dot.clamp(-1.0, 1.0).acos() <= 90.0_f64.to_radians()
}

/// Durability a shield loses for `blocked` damage.
pub(super) fn shield_wear(blocked: f32) -> u16 {
    if blocked < 3.0 {
        0
    } else {
        (1.0 + blocked).floor() as u16
    }
}

fn bypasses_shield(cause: DamageCause) -> bool {
    !matches!(
        cause,
        DamageCause::Attack { .. } | DamageCause::Projectile { .. }
    )
}

impl Game {
    /// Plays `sound` for every player near `position`.
    pub(super) fn emit_sound(&mut self, sound: &str, position: Position, volume: f32, pitch: f32) {
        self.emit_sound_except(sound, position, volume, pitch, None);
    }

    /// `ServerLevel.globalLevelEvent` for the sound events (dragon death, end portal opening):
    /// with `global_sound_events` every player in every dimension hears it, from two blocks away
    /// in the direction of `position` (what the client does with a global level event). Returns
    /// false when the rule is off; the caller then plays the ordinary local sound.
    pub(super) fn global_sound(&mut self, sound: &str, position: Position, volume: f32) -> bool {
        if !self.rule(composter_world::gamerules::Rule::GlobalSoundEvents) {
            return false;
        }
        for p in self.players.iter_mut().filter(|p| p.here && !p.closing) {
            let (dx, dy, dz) = (
                position.x - p.position.x,
                position.y - p.position.y,
                position.z - p.position.z,
            );
            let distance = (dx * dx + dy * dy + dz * dz).sqrt();
            let at = if p.dim == self.dim && distance > 2.0 {
                let scale = 2.0 / distance;
                Position {
                    x: p.position.x + dx * scale,
                    y: p.position.y + dy * scale,
                    z: p.position.z + dz * scale,
                }
            } else {
                p.position
            };
            p.send(ViewUpdate::Sound {
                source: 0,
                seed: 0,
                sound: sound.to_owned(),
                position: at,
                volume,
                pitch: 1.0,
            });
        }
        true
    }

    fn emit_sound_except(
        &mut self,
        sound: &str,
        position: Position,
        volume: f32,
        pitch: f32,
        except: Option<usize>,
    ) {
        let range = 16.0 * f64::from(volume.max(1.0));
        for (index, p) in self.players.iter_mut().enumerate() {
            if p.dim != self.dim || Some(index) == except {
                continue;
            }
            let (dx, dy, dz) = (
                p.position.x - position.x,
                p.position.y - position.y,
                p.position.z - position.z,
            );
            if dx * dx + dy * dy + dz * dz <= range * range {
                p.send(ViewUpdate::Sound {
                    source: 0,
                    seed: 0,
                    sound: sound.to_owned(),
                    position,
                    volume,
                    pitch,
                });
            }
        }
    }

    /// The projectile a bow or crossbow would use (`Player.getProjectile`): the off hand, the
    /// main hand, then every inventory slot in order.
    pub(super) fn find_ammo(&self, i: usize) -> Option<(u8, ItemStack)> {
        self.find_ammo_for(i, false)
    }

    /// `find_ammo`; a crossbow also takes firework rockets (`CROSSBOW_ALL_PROJECTILES`).
    pub(super) fn find_ammo_for(&self, i: usize, crossbow: bool) -> Option<(u8, ItemStack)> {
        let p = &self.players[i];
        let held = usize::from(p.held);
        let order = [usize::from(OFFHAND_SLOT), held]
            .into_iter()
            .chain(0..p.inventory.len());
        for slot in order {
            if let Some(stack) = &p.inventory[slot]
                && (is_arrow(stack.item) || (crossbow && super::fireworks::is_rocket(stack.item)))
            {
                return Some((slot as u8, stack.clone()));
            }
        }
        None
    }

    /// Takes the ammunition for one shot of `count` projectiles from the inventory.
    pub(super) fn draw_ammo(
        &mut self,
        i: usize,
        weapon: &ItemStack,
        count: usize,
    ) -> Vec<ChargedProjectile> {
        let creative = self.players[i].game_mode == GameMode::Creative;
        let crossbow = items::name(weapon.item) == Some("minecraft:crossbow");
        let (slot, ammo) = match self.find_ammo_for(i, crossbow) {
            Some((slot, ammo)) => (Some(slot), ammo),
            None if creative => (
                None,
                ItemStack::new(items::id("minecraft:arrow").expect("arrow item"), 1),
            ),
            None => return Vec::new(),
        };
        let plain_arrow = items::name(ammo.item) == Some("minecraft:arrow");
        let infinite = creative || (plain_arrow && enchant_level(weapon, "minecraft:infinity") > 0);
        let mut single = ammo.clone();
        single.count = 1;
        let mut drawn = vec![ChargedProjectile {
            stack: single.clone(),
            intangible: infinite,
        }];
        if !infinite && let Some(slot) = slot {
            let mut left = ammo;
            left.count -= 1;
            self.players[i].put_slot(Slot::Inventory(slot), (left.count > 0).then_some(left));
        }
        for _ in 1..count {
            drawn.push(ChargedProjectile {
                stack: single.clone(),
                intangible: true,
            });
        }
        drawn
    }

    /// Fires [`Event::PlayerItemDamage`] for `points` of wear on `stack`; the points to apply, or
    /// `None` when a plugin cancelled (or reduced them to nothing).
    pub(super) fn item_damage_allowed(
        &mut self,
        i: usize,
        stack: &ItemStack,
        points: u16,
    ) -> Option<u16> {
        let mut event = crate::extension::Event::PlayerItemDamage {
            player: self.players[i].profile.uuid,
            item: stack.clone(),
            damage: i32::from(points),
            cancelled: false,
        };
        self.fire(&mut event);
        match event {
            crate::extension::Event::PlayerItemDamage {
                damage,
                cancelled: false,
                ..
            } if damage > 0 => Some(u16::try_from(damage).unwrap_or(u16::MAX)),
            _ => None,
        }
    }

    /// Fires [`Event::PlayerItemBreak`] for the item that just broke.
    pub(super) fn item_broke(&mut self, i: usize, item: ItemStack) {
        let mut event = crate::extension::Event::PlayerItemBreak {
            player: self.players[i].profile.uuid,
            item,
        };
        self.fire(&mut event);
    }

    /// Wears the item in `slot` by `points` (Unbreaking rolls per point). Creative players do
    /// not wear items. A broken item vanishes.
    pub(super) fn wear_item(&mut self, i: usize, slot: usize, points: u16) {
        if self.players[i].game_mode == GameMode::Creative || points == 0 {
            return;
        }
        let Some(stack) = self.players[i].inventory[slot].clone() else {
            return;
        };
        let max = items::max_damage(stack.item);
        if max == 0 || stack.meta.as_ref().is_some_and(|m| m.unbreakable) {
            return;
        }
        let unbreaking = u32::from(enchant_level(&stack, "minecraft:unbreaking"));
        let mut worn = 0u16;
        for _ in 0..points {
            if self.rng.below(unbreaking + 1) == 0 {
                worn += 1;
            }
        }
        if worn == 0 {
            return;
        }
        let Some(worn) = self.item_damage_allowed(i, &stack, worn) else {
            return;
        };
        let mut stack = stack;
        self.trigger_item_durability(i, &stack, stack.damage.saturating_add(worn));
        stack.damage = stack.damage.saturating_add(worn);
        let broke = stack.damage >= max;
        let before = stack.clone();
        self.players[i].put_slot(
            Slot::Inventory(slot as u8),
            if broke { None } else { Some(stack) },
        );
        if broke {
            self.award_item_stat(i, super::stats::StatType::Broken, before.item, 1);
            self.item_broke(i, before);
            let at = self.players[i].position;
            self.emit_sound("minecraft:entity.item.break", at, 0.8, 1.0);
        }
    }

    /// Launches one arrow from the shooter's eyes. `angle` turns the shot around the
    /// shooter's up vector (Multishot).
    #[allow(clippy::too_many_arguments)]
    fn shoot_arrow(
        &mut self,
        i: usize,
        ammo: &ChargedProjectile,
        weapon: &ItemStack,
        power: f32,
        angle: f32,
        crit: bool,
        rotation: Rotation,
    ) -> i32 {
        let p = &self.players[i];
        let position = Position {
            x: p.position.x,
            y: p.position.y + eye_height(p.sneaking) - f64::from(0.1_f32),
            z: p.position.z,
        };
        let view = view_vector(rotation);
        let direction = if angle == 0.0 {
            view
        } else {
            let up = view_vector(Rotation {
                yaw: rotation.yaw,
                pitch: rotation.pitch + 90.0,
            });
            rotate_about(view, up, f64::from(angle))
        };
        if super::fireworks::is_rocket(ammo.stack.item) {
            // `CrossbowItem.createProjectile`: a rocket leaves from `eyeY - 0.15`, flying
            // straight (`shot_at_angle`) at the crossbow's power of 1.6.
            let owner = p.entity_id;
            let at = Position {
                y: p.position.y + eye_height(p.sneaking) - f64::from(0.15_f32),
                ..p.position
            };
            let length =
                (direction[0].powi(2) + direction[1].powi(2) + direction[2].powi(2)).sqrt();
            let mut jitter = || (self.rng.next_f64() - self.rng.next_f64()) * 0.0172275;
            let velocity = Velocity {
                x: direction[0] / length * 1.6 + jitter() * 1.6,
                y: direction[1] / length * 1.6 + jitter() * 1.6,
                z: direction[2] / length * 1.6 + jitter() * 1.6,
            };
            return self.spawn_firework(owner, ammo.stack.clone(), at, Some(velocity), true);
        }
        let spec = ShotSpec {
            kind: shot_kind(ammo.stack.item),
            stack: ammo.stack.clone(),
            owner: p.entity_id,
            owner_uuid: Some(p.profile.uuid),
            position,
            direction,
            power,
            uncertainty: 1.0,
            inherit: inherited_motion(p),
            crit,
            pickup: if ammo.intangible {
                Pickup::CreativeOnly
            } else {
                Pickup::Allowed
            },
            weapon: Some(weapon.clone()),
        };
        self.spawn_arrow(spec)
    }

    /// Starts using the item in `hand` if it is a bow, crossbow, trident or shield. A loaded
    /// crossbow fires instead. Returns whether the item was one of those (the use is handled).
    pub(super) fn try_start_ranged_use(
        &mut self,
        i: usize,
        hand: Hand,
        rotation: Option<Rotation>,
    ) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].clone() else {
            return false;
        };
        let Some(kind) = use_kind(stack.item) else {
            return false;
        };
        let p = &self.players[i];
        if p.game_mode == GameMode::Spectator {
            return true;
        }
        let creative = p.game_mode == GameMode::Creative;
        match kind {
            UseKind::Bow => {
                if !creative && self.find_ammo(i).is_none() {
                    return true;
                }
            }
            UseKind::Crossbow => {
                if is_charged(&stack) {
                    self.fire_crossbow(i, hand, rotation);
                    return true;
                }
                if !creative && self.find_ammo_for(i, true).is_none() {
                    return true;
                }
            }
            UseKind::Trident => {
                let max = items::max_damage(stack.item);
                // `TridentItem.use`: a Riptide trident needs water or rain.
                if (enchant_level(&stack, "minecraft:riptide") > 0 && !self.in_water_or_rain(i))
                    || (max > 0 && stack.damage + 1 >= max)
                {
                    return true;
                }
            }
            UseKind::Shield => {
                if self.ticks < p.shield_disabled_until {
                    return true;
                }
            }
            UseKind::Spyglass | UseKind::Held | UseKind::Brush | UseKind::Spear => {}
        }
        let p = &mut self.players[i];
        if p.using
            .as_ref()
            .is_some_and(|u| u.hand == hand && u.item == stack.item)
        {
            // Already in use: a repeated use packet does not restart the charge.
            return true;
        }
        p.eating = None;
        p.using = Some(Using {
            hand,
            slot: slot as u8,
            item: stack.item,
            kind,
            ticks: 0,
            contacts: Default::default(),
        });
        let at = p.position;
        if kind == UseKind::Spear {
            let sound = if items::name(stack.item) == Some("minecraft:wooden_spear") {
                "minecraft:item.spear_wood.use"
            } else {
                "minecraft:item.spear.use"
            };
            self.emit_sound_except(sound, at, 1.0, 1.0, Some(i));
        } else if kind == UseKind::Spyglass {
            self.emit_sound_except("minecraft:item.spyglass.use", at, 1.0, 1.0, Some(i));
        } else if items::name(stack.item) == Some("minecraft:goat_horn") {
            // `InstrumentItem.play` with the stack instrument (default ponder) (range 256 blocks),
            // then `getCooldowns().addCooldown(stack, floor(use_duration * 20))`.
            let variant = crate::item_wire::goat_horn(&stack).unwrap_or(0);
            self.emit_sound(&format!("minecraft:item.goat_horn.sound.{variant}"), at, 16.0, 1.0);
            self.start_cooldown(i, stack.item, super::cooldowns::GOAT_HORN_COOLDOWN);
        }
        true
    }

    /// Per-tick use: loads a crossbow, drops the use when the item left the hand.
    pub(super) fn tick_using(&mut self, i: usize) {
        let Some(active) = self.players[i].using.as_mut() else {
            return;
        };
        // Keep the use visible to callbacks, but move its contact history instead of
        // copying an ever-growing set every tick.
        let contacts = std::mem::take(&mut active.contacts);
        let mut using = active.clone();
        using.contacts = contacts;
        let p = &self.players[i];
        let slot = usize::from(using.slot);
        let still_there = p.loaded
            && !p.closing
            && !p.dead
            && p.game_mode != GameMode::Spectator
            && (using.hand == Hand::Off || p.held == using.slot)
            && p.inventory[slot]
                .as_ref()
                .is_some_and(|s| s.item == using.item);
        if !still_there {
            self.players[i].using = None;
            return;
        }
        self.fire_trigger(
            i,
            "using_item",
            &super::triggers::Ctx {
                item: self.players[i].inventory[slot].clone(),
                ..Default::default()
            },
        );
        // The reference observes the elapsed count before decrementing remaining use time.
        if using.kind == UseKind::Spear {
            self.tick_spear(i, &mut using);
            if self.players[i].using.is_none()
                || self.players[i].inventory[slot].as_ref().is_none_or(|s| s.item != using.item)
            {
                self.players[i].using = None;
                return;
            }
        }
        using.ticks += 1;
        if (using.kind == UseKind::Spyglass && using.ticks >= 1200)
            || (using.kind == UseKind::Spear && using.ticks >= 72_000)
        {
            self.release_using(i);
            return;
        }
        if using.kind == UseKind::Brush && !self.tick_brush(i, using.ticks) {
            self.players[i].using = None;
            return;
        }
        if using.kind == UseKind::Held && held_ticks(using.item).is_some_and(|t| using.ticks >= t)
        {
            self.players[i].using = None;
            return;
        }
        if using.kind == UseKind::Crossbow {
            let stack = self.players[i].inventory[slot]
                .clone()
                .expect("checked above");
            let quick = enchant_level(&stack, "minecraft:quick_charge");
            if !is_charged(&stack) && using.ticks >= crossbow_charge_ticks(quick) {
                self.load_crossbow(i, slot);
            }
        }
        self.players[i].using = Some(using);
    }

    fn load_crossbow(&mut self, i: usize, slot: usize) {
        let Some(mut weapon) = self.players[i].inventory[slot].clone() else {
            return;
        };
        let count = 1 + 2 * usize::from(enchant_level(&weapon, "minecraft:multishot"));
        let drawn = self.draw_ammo(i, &weapon, count);
        if drawn.is_empty() {
            return;
        }
        set_charged_projectiles(&mut weapon, &drawn);
        self.players[i].put_slot(Slot::Inventory(slot as u8), Some(weapon));
        let at = self.players[i].position;
        let pitch = 1.0 / (self.rng.next_f32() * 0.5 + 1.0) + 0.2;
        self.emit_sound("minecraft:item.crossbow.loading_end", at, 1.0, pitch);
    }

    /// Fires everything a loaded crossbow holds.
    fn fire_crossbow(&mut self, i: usize, hand: Hand, rotation: Option<Rotation>) {
        let slot = self.hand_slot(i, hand);
        let Some(mut weapon) = self.players[i].inventory[slot].clone() else {
            return;
        };
        let loaded = charged_projectiles(&weapon);
        if loaded.is_empty() {
            return;
        }
        let rotation = rotation
            .filter(|r| r.yaw.is_finite() && r.pitch.is_finite())
            .map_or(self.players[i].rotation, |r| Rotation {
                yaw: r.yaw % 360.0,
                pitch: r.pitch.clamp(-90.0, 90.0),
            });
        let multishot = enchant_level(&weapon, "minecraft:multishot");
        let max_angle = 10.0 * f32::from(multishot);
        let angles = shot_angles(loaded.len(), max_angle);
        set_charged_projectiles(&mut weapon, &[]);
        self.award_item_stat(i, super::stats::StatType::Used, weapon.item, 1);
        self.players[i].put_slot(Slot::Inventory(slot as u8), Some(weapon.clone()));
        self.fire_trigger(
            i,
            "shot_crossbow",
            &super::triggers::Ctx {
                item: Some(weapon.clone()),
                ..Default::default()
            },
        );
        for (index, (ammo, angle)) in loaded.iter().zip(angles).enumerate() {
            let id = self.shoot_arrow(
                i,
                ammo,
                &weapon,
                CROSSBOW_ARROW_POWER,
                angle,
                true,
                rotation,
            );
            if self.shoot_bow_cancelled(i, id, &weapon, &ammo.stack, 1.0, slot) {
                continue;
            }
            let pitch = if index == 0 {
                1.0
            } else {
                let high = index % 2 == 1;
                1.0 / (self.rng.next_f32() * 0.5 + 1.8) + if high { 0.63 } else { 0.43 }
            };
            let at = self.players[i].position;
            self.emit_sound("minecraft:item.crossbow.shoot", at, 1.0, pitch);
            // `getDurabilityUse`: a firework rocket costs 3 points, an arrow 1.
            let points = if super::fireworks::is_rocket(ammo.stack.item) {
                3
            } else {
                1
            };
            self.wear_item(i, slot, points);
            if self.players[i].inventory[slot].is_none() {
                break;
            }
        }
    }

    /// `EntityShootBowEvent` for the projectile `id` just launched from `weapon`: true when a plugin cancelled
    /// it (the projectile is removed again).
    fn shoot_bow_cancelled(
        &mut self,
        i: usize,
        id: i32,
        weapon: &ItemStack,
        ammo: &ItemStack,
        force: f32,
        slot: usize,
    ) -> bool {
        if !self.listening() || !self.projectiles.contains_key(&id) {
            return false;
        }
        let uuid = self.players[i].profile.uuid.to_string();
        let mut stacks = vec![Some(weapon.clone()), Some(ammo.clone())];
        let mut nums = vec![f64::from(id), f64::from(force), f64::from(u8::from(slot == usize::from(OFFHAND_SLOT)))];
        if self.occur_stacks("entity_shoot_bow", vec![uuid], &mut nums, &mut stacks) {
            self.projectiles.remove(&id);
            return true;
        }
        false
    }

    /// `ClientAction::ReleaseItem` for the item in use: throws a trident, looses an arrow.
    pub(super) fn release_using(&mut self, i: usize) {
        let Some(using) = self.players[i].using.take() else {
            return;
        };
        let slot = usize::from(using.slot);
        let p = &self.players[i];
        let Some(weapon) = p.inventory[slot].clone().filter(|w| w.item == using.item) else {
            return;
        };
        if p.dead || p.closing || p.game_mode == GameMode::Spectator {
            return;
        }
        match using.kind {
            UseKind::Bow => {
                let power = bow_power(using.ticks);
                if power < 0.1 {
                    return;
                }
                let before = self.find_ammo_for(i, false);
                let Some(ammo) = self.draw_ammo(i, &weapon, 1).pop() else {
                    return;
                };
                let rotation = self.players[i].rotation;
                let id = self.shoot_arrow(i, &ammo, &weapon, power * 3.0, 0.0, power == 1.0, rotation);
                if self.shoot_bow_cancelled(i, id, &weapon, &ammo.stack, power, slot) {
                    // EntityShootBowEvent cancelled: no arrow, and the ammunition is given back.
                    if let Some((at, stack)) = before {
                        self.players[i].put_slot(Slot::Inventory(at), Some(stack));
                    }
                    return;
                }
                self.award_item_stat(i, super::stats::StatType::Used, weapon.item, 1);
                self.wear_item(i, slot, 1);
                let at = self.players[i].position;
                let pitch = 1.0 / (self.rng.next_f32() * 0.4 + 1.2) + power * 0.5;
                self.emit_sound("minecraft:entity.arrow.shoot", at, 1.0, pitch);
            }
            UseKind::Trident => self.throw_trident(i, using, weapon),
            UseKind::Spyglass => {
                self.emit_sound_except(
                    "minecraft:item.spyglass.stop_using",
                    p.position,
                    1.0,
                    1.0,
                    Some(i),
                );
            }
            UseKind::Crossbow | UseKind::Shield | UseKind::Held | UseKind::Brush | UseKind::Spear => {}
        }
    }

    fn throw_trident(&mut self, i: usize, using: Using, weapon: ItemStack) {
        let max = items::max_damage(weapon.item);
        let riptide = enchant_level(&weapon, "minecraft:riptide");
        if using.ticks < TRIDENT_MIN_TICKS
            || (riptide > 0
                && (!self.in_water_or_rain(i)
                    || self.rides.vehicle(self.players[i].entity_id).is_some()))
            || (max > 0 && weapon.damage + 1 >= max)
        {
            return;
        }
        if riptide > 0 {
            self.riptide(i, using, weapon, riptide);
            return;
        }
        let slot = usize::from(using.slot);
        let creative = self.players[i].game_mode == GameMode::Creative;
        // `hurtWithoutBreaking(1)`: one point of wear, never breaking it.
        let mut thrown = weapon;
        if !creative && max > 0 {
            let unbreaking = u32::from(enchant_level(&thrown, "minecraft:unbreaking"));
            if self.rng.below(unbreaking + 1) == 0 {
                thrown.damage += 1;
            }
        }
        thrown.count = 1;
        if !creative {
            self.players[i].put_slot(Slot::Inventory(slot as u8), None);
        }
        let p = &self.players[i];
        let rotation = p.rotation;
        let position = Position {
            x: p.position.x,
            y: p.position.y + eye_height(p.sneaking) - f64::from(0.1_f32),
            z: p.position.z,
        };
        let spec = ShotSpec {
            kind: ProjectileKind::Trident,
            stack: thrown.clone(),
            owner: p.entity_id,
            owner_uuid: Some(p.profile.uuid),
            position,
            direction: view_vector(rotation),
            power: TRIDENT_POWER,
            uncertainty: 1.0,
            inherit: inherited_motion(p),
            crit: false,
            pickup: if creative {
                Pickup::CreativeOnly
            } else {
                Pickup::Allowed
            },
            weapon: Some(thrown),
        };
        let trident = spec.stack.item;
        self.spawn_arrow(spec);
        self.award_item_stat(i, super::stats::StatType::Used, trident, 1);
        let at = self.players[i].position;
        self.emit_sound("minecraft:item.trident.throw", at, 1.0, 1.0);
    }

    /// `Entity.isInWaterOrRain`: standing in water, or rained on at the feet or the head.
    pub(super) fn in_water_or_rain(&self, i: usize) -> bool {
        if self.player_in_water(i) {
            return true;
        }
        let p = &self.players[i];
        [0.0, 1.8].into_iter().any(|dy| {
            self.precipitation_at(composter_world::BlockPos::new(
                p.position.x.floor() as i32,
                (p.position.y + dy).floor() as i32,
                p.position.z.floor() as i32,
            )) == super::weather::Precipitation::Rain
        })
    }

    /// `TridentItem.releaseUsing` with Riptide: the trident stays in hand (one point of wear
    /// that never breaks it), the player is flung along the view vector with strength
    /// `1.5 + 0.75 * (level - 1)` and spins for 20 ticks.
    fn riptide(&mut self, i: usize, using: Using, mut weapon: ItemStack, level: u8) {
        let slot = usize::from(using.slot);
        let creative = self.players[i].game_mode == GameMode::Creative;
        let max = items::max_damage(weapon.item);
        if !creative && max > 0 {
            let unbreaking = u32::from(enchant_level(&weapon, "minecraft:unbreaking"));
            if self.rng.below(unbreaking + 1) == 0 {
                weapon.damage += 1;
                self.players[i].put_slot(Slot::Inventory(slot as u8), Some(weapon.clone()));
            }
        }
        self.award_item_stat(i, super::stats::StatType::Used, weapon.item, 1);
        if self.listening() {
            // `PlayerRiptideEvent`: informational, the item and the player.
            let strs = vec![
                self.players[i].profile.uuid.to_string(),
                items::name(weapon.item).unwrap_or_default().to_owned(),
            ];
            self.occur("riptide", strs, &mut vec![f64::from(level)]);
        }
        let strength = 1.5 + 0.75 * f32::from(level - 1);
        let rotation = self.players[i].rotation;
        let (yaw, pitch) = (rotation.yaw.to_radians(), rotation.pitch.to_radians());
        let mut dir = [
            -yaw.sin() * pitch.cos(),
            -pitch.sin(),
            yaw.cos() * pitch.cos(),
        ];
        let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        for d in &mut dir {
            *d *= strength / len;
        }
        let p = &mut self.players[i];
        p.spin_ticks = 20;
        p.spin_prev = p.position;
        p.spin_weapon = Some(weapon);
        p.using = None;
        p.send(ViewUpdate::Velocity(Velocity {
            x: f64::from(dir[0]),
            y: f64::from(dir[1]),
            z: f64::from(dir[2]),
        }));
        let at = self.players[i].position;
        let sound = format!("minecraft:item.trident.riptide_{}", level.clamp(1, 3));
        self.emit_sound(&sound, at, 1.0, 1.0);
    }

    /// `LivingEntity.checkAutoSpinAttack`: the first living entity in the box swept this tick
    /// takes the spin attack (8 plus enchantments) and ends the spin; walls end it as well.
    pub(super) fn tick_spin_attack(&mut self, i: usize) {
        if self.players[i].spin_ticks == 0 {
            return;
        }
        let p = &self.players[i];
        if p.dead || p.closing {
            self.players[i].spin_ticks = 0;
            return;
        }
        self.players[i].spin_ticks -= 1;
        let now = player_box(&self.players[i]);
        let before = self.players[i].spin_prev;
        self.players[i].spin_prev = self.players[i].position;
        let moved = Bx {
            min: [
                now.min[0].min(now.min[0] - self.players[i].position.x + before.x),
                now.min[1].min(now.min[1] - self.players[i].position.y + before.y),
                now.min[2].min(now.min[2] - self.players[i].position.z + before.z),
            ],
            max: [
                now.max[0].max(now.max[0] - self.players[i].position.x + before.x),
                now.max[1].max(now.max[1] - self.players[i].position.y + before.y),
                now.max[2].max(now.max[2] - self.players[i].position.z + before.z),
            ],
        };
        let overlaps = |b: &Bx| (0..3).all(|k| b.min[k] < moved.max[k] && b.max[k] > moved.min[k]);
        let me = self.players[i].entity_id;
        let mob = self
            .mobs
            .iter()
            .find(|(_, m)| m.alive() && overlaps(&m.bbox()))
            .map(|(&id, _)| id);
        let other = self.players.iter().position(|q| {
            q.entity_id != me
                && q.loaded
                && !q.dead
                && !q.closing
                && q.game_mode != GameMode::Spectator
                && overlaps(&player_box(q))
        });
        if mob.is_none() && other.is_none() {
            return;
        }
        let weapon = self.players[i].spin_weapon.clone();
        let from = self.players[i].position;
        let uuid = self.players[i].profile.uuid;
        let kb = weapon
            .as_ref()
            .map_or(0.0, enchant_effects::knockback_bonus);
        let fire = weapon
            .as_ref()
            .map_or(0, enchant_effects::fire_aspect_ticks);
        if let Some(id) = mob {
            let name = self.mobs.get(&id).map(|m| m.name);
            let bonus = weapon
                .as_ref()
                .map_or(0.0, |w| enchant_effects::melee_damage_bonus(w, name));
            let looting = weapon
                .as_ref()
                .map_or(0, |w| enchant_level(w, "minecraft:looting"));
            if self.hurt_mob_enchanted(id, from, SPIN_DAMAGE + bonus, kb, looting) && fire > 0 {
                self.set_on_fire(id, fire);
            }
        } else if let Some(t) = other {
            let bonus = weapon
                .as_ref()
                .map_or(0.0, |w| enchant_effects::melee_damage_bonus(w, None));
            self.damage_player_from(
                t,
                DamageCause::Attack { attacker: uuid },
                SPIN_DAMAGE + bonus,
                Some(from),
                false,
            );
        }
        // The touch bounces the spinner back (`delta * -0.2`) and ends the spin.
        self.players[i].spin_ticks = 0;
        self.players[i].spin_weapon = None;
        self.players[i].send(ViewUpdate::Velocity(Velocity {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        }));
    }

    // ---- shield ----

    /// The slot of the shield player `i` is holding up, if it is up.
    fn raised_shield(&self, i: usize) -> Option<usize> {
        let using = self.players[i].using.as_ref()?;
        (using.kind == UseKind::Shield && using.ticks >= SHIELD_DELAY)
            .then_some(usize::from(using.slot))
    }

    /// Whether player `i` raises a shield towards `source`.
    pub(super) fn shield_blocks(&self, i: usize, source: Option<Position>) -> bool {
        self.raised_shield(i).is_some()
            && shield_covers(
                self.players[i].rotation.yaw,
                self.players[i].position,
                source,
            )
    }

    /// The shield absorbs `amount`; wears it and plays its sound. Returns what was absorbed.
    fn shield_absorb(&mut self, i: usize, source: Option<Position>, amount: f32) -> f32 {
        if amount <= 0.0 || !self.shield_blocks(i, source) {
            return 0.0;
        }
        let slot = self.raised_shield(i).expect("blocking");
        self.wear_item(i, slot, shield_wear(amount));
        if self.players[i].inventory[slot].is_none() {
            self.players[i].using = None;
        }
        let at = self.players[i].position;
        let pitch = 0.8 + self.rng.next_f32() * 0.4;
        self.emit_sound("minecraft:item.shield.block", at, 1.0, pitch);
        amount
    }

    /// [`Game::damage_player`] for damage that comes from a place: a raised shield absorbs
    /// what hits its front (not piercing arrows, not damage that bypasses shields).
    pub(super) fn damage_player_from(
        &mut self,
        i: usize,
        cause: DamageCause,
        amount: f32,
        source: Option<Position>,
        piercing: bool,
    ) -> bool {
        let mut amount = amount;
        if let DamageCause::Attack { attacker } = cause
            && let Some(p) = self.players.get(i)
        {
            let uuid = p.profile.uuid;
            self.mob_world.owner_attacker.insert(uuid, (attacker, self.ticks));
            // `DamageSource.scalesWithDifficulty` (`mob_attack`: caused by a living non-player):
            // easy `min(d / 2 + 1, d)`, hard `d * 3 / 2`.
            if self.mobs.values().any(|m| m.uuid == attacker) {
                amount = match self.world.difficulty {
                    composter_world::Difficulty::Peaceful => 0.0,
                    composter_world::Difficulty::Easy => (amount / 2.0 + 1.0).min(amount),
                    composter_world::Difficulty::Normal => amount,
                    composter_world::Difficulty::Hard => amount * 1.5,
                };
            }
        }
        let blocked = if bypasses_shield(cause) || piercing {
            0.0
        } else {
            self.shield_absorb(i, source, amount)
        };
        let rest = amount - blocked;
        if rest <= 0.0 {
            return false;
        }
        self.damage_player(i, cause, rest)
    }

    /// An axe hit: the shield cannot be raised for `ticks`.
    pub(super) fn disable_shield(&mut self, i: usize, ticks: u64) {
        let until = self.ticks + ticks;
        let p = &mut self.players[i];
        p.shield_disabled_until = until;
        if p.using.as_ref().is_some_and(|u| u.kind == UseKind::Shield) {
            p.using = None;
        }
        p.send(ViewUpdate::ItemCooldown {
            item: "minecraft:shield".to_owned(),
            ticks: ticks as u32,
        });
        let at = self.players[i].position;
        let pitch = 0.8 + self.rng.next_f32() * 0.4;
        self.emit_sound("minecraft:item.shield.break", at, 0.8, pitch);
    }

    /// Hits with an axe disable a raised shield (`Weapon.disable_blocking_for_seconds` 5).
    pub(super) fn is_axe(item: u32) -> bool {
        items::name(item).is_some_and(|n| n.ends_with("_axe"))
    }
}
