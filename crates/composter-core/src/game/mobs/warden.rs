//! The warden (`Warden`, `WardenAi`, `AngerManagement`, `WardenSpawnTracker`).
//!
//! The brain is restated as one state machine that keeps the memories the behaviours use as
//! countdowns: the activities are chosen in the vanilla order (emerge, dig, roar, fight,
//! investigate, sniff, idle) and each runs the behaviours of `WardenAi` for its duration
//! (`Emerging` 134 ticks, `Roar` 84, `Sniffing` 84, `Digging` 100, `SonicBoom` 60).
//!
//! A warden hears vibrations (`#warden_can_listen`, radius 16, see `sculk/vibration.rs`), gains
//! anger at what caused them (35, 10 for a projectile's first hit), turns toward the place
//! (`DISTURBANCE_LOCATION`), sniffs now and then, roars at whoever it is angry at (80 or more)
//! and then fights it with a sonic boom (10 damage past armor, from 15 blocks) and melee (30). It
//! digs into the ground 1200 ticks after anything last disturbed it.
//!
//! Not modelled: the brain's pathfinding cost table (it walks the shared route planner), its
//! saved `Brain` memories and `listener` data (the anger and the dig cooldown are saved), the
//! client animations (they follow from the pose, the sonic charge and the tendril events).

use composter_nbt::Tag;
use composter_world::{BlockPos, EntityCommon};
use uuid::Uuid;

use super::Mob;
use super::species::Walk;
use crate::extension::DamageCause;
use crate::game::phys::{Bx, ray_box, swept};
use crate::game::sculk::vibration::{Actor, VibrationData};
use crate::game::sculk::{Listener, Source};
use crate::game::{Game, mining::eye_height};
use crate::session::{EntityStatus, GameMode, Position, Velocity, ViewUpdate};

pub(in crate::game) const EMERGE_TICKS: u32 = 134;
const ROAR_TICKS: u32 = 84;
const ROAR_SOUND_AT: u32 = 25;
const SNIFF_TICKS: u32 = 84;
const DIG_TICKS: u32 = 100;
const DIG_COOLDOWN: u32 = 1200;
const SONIC_TICKS: u32 = 60;
const SONIC_SOUND_AT: u32 = 34;
const MELEE_COOLDOWN: u32 = 18;
const FOLLOW_RANGE: f64 = 24.0;
const MELEE_REACH: f64 = 0.828;
const DEFAULT_ANGER: i32 = 35;
const PROJECTILE_ANGER: i32 = 10;
const ANGRY: i32 = 80;
const MAX_ANGER: i32 = 150;
const WARDEN_HEIGHT: f64 = 2.9;
const BURIED_HEIGHT: f64 = 1.0;

/// `AngerLevel.byAnger`: 0 calm, 40 agitated, 80 angry.
fn level_of(anger: i32) -> u8 {
    match anger {
        a if a >= ANGRY => 2,
        a if a >= 40 => 1,
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) enum Pose {
    Standing,
    Roaring,
    Sniffing,
    Emerging,
    Digging,
}

impl Pose {
    /// The Java `Pose` ordinal.
    fn id(self) -> u8 {
        match self {
            Pose::Standing => 0,
            Pose::Roaring => 11,
            Pose::Sniffing => 12,
            Pose::Emerging => 13,
            Pose::Digging => 14,
        }
    }
}

/// What a warden remembers.
#[derive(Clone, Debug)]
pub(in crate::game) struct Warden {
    /// The vibration the warden is waiting for.
    pub vib: VibrationData,
    pub pose: Pose,
    /// Ticks the current pose or behaviour has run.
    pose_ticks: u32,
    /// `AngerManagement`: the suspects and their anger.
    pub suspects: Vec<(Uuid, i32)>,
    attack: Option<Uuid>,
    roar: Option<Uuid>,
    /// `NEAREST_ATTACKABLE`.
    nearest: Option<Uuid>,
    disturbance: Option<(BlockPos, u32)>,
    /// `DIG_COOLDOWN` (absent when 0).
    pub dig_cooldown: u32,
    vibration_cooldown: u32,
    touch_cooldown: u32,
    recent_projectile: u32,
    sniff_cooldown: u32,
    sonic_cooldown: u32,
    melee_cooldown: u32,
    /// Ticks into the running sonic boom.
    sonic: Option<u32>,
    sonic_fired: bool,
    /// The roar sound played for the running roar.
    roar_sound: bool,
    /// `Entity.tickCount`.
    age: u32,
    /// `CLIENT_ANGER_LEVEL`.
    client_anger: i32,
    /// A stroll in progress (`RandomStroll`): heading and ticks left.
    stroll: Option<(f64, u32)>,
    idle_until: u32,
    /// The behaviour has started (the sound of `Emerging.start` played).
    started: bool,
}

impl Warden {
    pub(in crate::game) fn fresh() -> Self {
        Self {
            vib: VibrationData::default(),
            pose: Pose::Standing,
            pose_ticks: 0,
            suspects: Vec::new(),
            attack: None,
            roar: None,
            nearest: None,
            disturbance: None,
            // `finalizeSpawn`.
            dig_cooldown: DIG_COOLDOWN,
            vibration_cooldown: 0,
            touch_cooldown: 0,
            recent_projectile: 0,
            sniff_cooldown: 0,
            sonic_cooldown: 0,
            melee_cooldown: 0,
            sonic: None,
            sonic_fired: false,
            roar_sound: false,
            age: 0,
            client_anger: 0,
            stroll: None,
            idle_until: 0,
            started: false,
        }
    }

    pub(in crate::game) fn pose_id(&self) -> u8 {
        self.pose.id()
    }

    pub(in crate::game) fn sonic_boom(&self) -> bool {
        self.sonic.is_some()
    }

    pub(in crate::game) fn client_anger(&self) -> i32 {
        self.client_anger
    }

    fn digging_or_emerging(&self) -> bool {
        matches!(self.pose, Pose::Digging | Pose::Emerging)
    }

    /// `AngerManagement.increaseAnger`.
    fn raise(&mut self, who: Uuid, by: i32) -> i32 {
        match self.suspects.iter_mut().find(|(u, _)| *u == who) {
            Some((_, anger)) => {
                *anger = (*anger + by).min(MAX_ANGER);
                *anger
            }
            None => {
                let anger = by.min(MAX_ANGER);
                self.suspects.push((who, anger));
                anger
            }
        }
    }

    fn anger_of(&self, who: Uuid) -> i32 {
        self.suspects
            .iter()
            .find(|(u, _)| *u == who)
            .map_or(0, |(_, a)| *a)
    }

    /// `AngerManagement.getActiveAnger`.
    fn active_anger(&self) -> i32 {
        match self.attack {
            Some(target) => self.anger_of(target),
            None => self.suspects.iter().map(|(_, a)| *a).max().unwrap_or(0),
        }
    }

    /// Writes `anger` (the suspects) and `mcs:warden` (the dig cooldown).
    pub(in crate::game) fn store(&self, common: &mut EntityCommon) {
        let suspects: Vec<Tag> = self
            .suspects
            .iter()
            .map(|(uuid, anger)| {
                let mut c = composter_nbt::Compound::new();
                c.insert("uuid", uuid_tag(*uuid));
                c.insert("anger", *anger);
                Tag::Compound(c)
            })
            .collect();
        let mut anger = composter_nbt::Compound::new();
        anger.insert("suspects", Tag::List(suspects));
        common.extra.insert("anger", Tag::Compound(anger));
        let mut own = composter_nbt::Compound::new();
        own.insert("dig_cooldown", self.dig_cooldown.min(i32::MAX as u32) as i32);
        common.extra.insert("mcs:warden", Tag::Compound(own));
    }

    pub(in crate::game) fn load(common: &EntityCommon) -> Self {
        let mut w = Self::fresh();
        if let Some(Tag::Compound(anger)) = common.extra.get("anger")
            && let Some(Tag::List(list)) = anger.get("suspects")
        {
            for entry in list {
                let Tag::Compound(c) = entry else { continue };
                let (Some(uuid), Some(Tag::Int(a))) = (c.get("uuid").and_then(uuid_of), c.get("anger"))
                else {
                    continue;
                };
                if *a > 0 {
                    w.suspects.push((uuid, (*a).min(MAX_ANGER)));
                }
            }
        }
        // Without the saved cooldown (a vanilla save) the warden keeps the spawn default.
        if let Some(Tag::Compound(own)) = common.extra.get("mcs:warden")
            && let Some(Tag::Int(c)) = own.get("dig_cooldown")
        {
            w.dig_cooldown = (*c).max(0) as u32;
        }
        w.client_anger = w.active_anger();
        w
    }
}

fn uuid_tag(uuid: Uuid) -> Tag {
    let n = uuid.as_u128();
    Tag::IntArray(vec![
        (n >> 96) as u32 as i32,
        (n >> 64) as u32 as i32,
        (n >> 32) as u32 as i32,
        n as u32 as i32,
    ])
}

fn uuid_of(tag: &Tag) -> Option<Uuid> {
    let Tag::IntArray(a) = tag else { return None };
    let [a, b, c, d] = a.as_slice() else {
        return None;
    };
    let n = (u128::from(*a as u32) << 96)
        | (u128::from(*b as u32) << 64)
        | (u128::from(*c as u32) << 32)
        | u128::from(*d as u32);
    Some(Uuid::from_u128(n))
}

/// Where the warden's game event listener sits (`EntityPositionSource` at its eye height).
pub(in crate::game) fn eye_position(m: &Mob) -> [f64; 3] {
    [
        m.position.x,
        m.position.y + m.height * 0.85,
        m.position.z,
    ]
}

/// A living target of a warden.
#[derive(Clone, Copy)]
struct Foe {
    actor: Actor,
    position: Position,
    body: Bx,
    eye: f64,
}

impl Game {
    fn warden(&self, id: i32) -> Option<&Warden> {
        self.mobs.get(&id)?.warden.as_deref()
    }

    fn warden_mut(&mut self, id: i32) -> Option<&mut Warden> {
        self.mobs.get_mut(&id)?.warden.as_deref_mut()
    }

    fn foe(&self, uuid: Uuid) -> Option<Foe> {
        match self.actor(uuid)? {
            actor @ Actor::Player(i) => {
                let p = &self.players[i];
                Some(Foe {
                    actor,
                    position: p.position,
                    body: crate::game::items::player_box(p),
                    eye: p.position.y + eye_height(p.sneaking),
                })
            }
            actor @ Actor::Mob(id) => {
                let m = self.mobs.get(&id)?;
                Some(Foe {
                    actor,
                    position: m.position,
                    body: m.bbox(),
                    eye: m.position.y + m.height * 0.85,
                })
            }
        }
    }

    /// `Warden.canTargetEntity`.
    fn warden_can_target(&self, uuid: Uuid) -> bool {
        match self.actor(uuid) {
            Some(Actor::Player(i)) => {
                let p = &self.players[i];
                p.here
                    && p.loaded
                    && !p.dead
                    && !p.closing
                    && matches!(p.game_mode, GameMode::Survival | GameMode::Adventure)
                    && self.in_border(p.position.x, p.position.z)
            }
            Some(Actor::Mob(id)) => self.mobs.get(&id).is_some_and(|m| {
                m.alive() && m.warden.is_none() && self.in_border(m.position.x, m.position.z)
            }),
            None => false,
        }
    }

    fn voice_pitch(&mut self) -> f32 {
        (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0
    }

    fn warden_sound(&mut self, id: i32, sound: &str, volume: f32) {
        let Some(m) = self.mobs.get(&id) else { return };
        let at = m.position;
        let pitch = self.voice_pitch();
        self.world_sound(&format!("minecraft:entity.warden.{sound}"), at, volume, pitch);
    }

    /// `Entity.setPose` with the dimensions of a buried warden.
    fn warden_set_pose(&mut self, id: i32, pose: Pose) {
        let Some(m) = self.mobs.get_mut(&id) else { return };
        let Some(w) = m.warden.as_deref_mut() else { return };
        w.pose = pose;
        w.pose_ticks = 0;
        m.height = if matches!(pose, Pose::Digging | Pose::Emerging) {
            BURIED_HEIGHT
        } else {
            WARDEN_HEIGHT
        };
    }

    /// `WardenAi.setDigCooldown`.
    fn warden_refresh_dig(&mut self, id: i32) {
        if let Some(w) = self.warden_mut(id)
            && w.dig_cooldown > 0
        {
            w.dig_cooldown = DIG_COOLDOWN;
        }
    }

    /// `Warden.getAngerLevel().isAngry()`.
    fn warden_angry(&self, id: i32) -> bool {
        self.warden(id)
            .is_some_and(|w| level_of(w.active_anger()) == 2)
    }

    /// `AngerManagement.getActiveEntity`: the angriest target it can still attack.
    fn warden_top_suspect(&self, id: i32) -> Option<Uuid> {
        let w = self.warden(id)?;
        let mut ranked: Vec<(Uuid, i32)> = w.suspects.clone();
        ranked.sort_by(|a, b| {
            let rank = |s: &(Uuid, i32)| {
                (
                    level_of(s.1) == 2,
                    matches!(self.actor(s.0), Some(Actor::Player(_))),
                )
            };
            rank(b).cmp(&rank(a)).then(b.1.cmp(&a.1))
        });
        ranked
            .into_iter()
            .map(|(u, _)| u)
            .find(|u| self.warden_can_target(*u))
    }

    /// `Warden.getEntityAngryAt`.
    fn warden_angry_at(&self, id: i32) -> Option<Uuid> {
        if self.warden_angry(id) {
            self.warden_top_suspect(id)
        } else {
            None
        }
    }

    /// `Warden.increaseAngerAt`.
    pub(in crate::game) fn warden_increase_anger(
        &mut self,
        id: i32,
        who: Option<Uuid>,
        amount: i32,
        sound: bool,
    ) {
        let Some(who) = who.filter(|u| self.warden_can_target(*u)) else {
            return;
        };
        self.warden_refresh_dig(id);
        let attack_is_player = self
            .warden(id)
            .and_then(|w| w.attack)
            .is_some_and(|t| matches!(self.actor(t), Some(Actor::Player(_))));
        let Some(w) = self.warden_mut(id) else { return };
        let anger = w.raise(who, amount);
        let player = matches!(self.actor(who), Some(Actor::Player(_)));
        if player && !attack_is_player && level_of(anger) == 2
            && let Some(w) = self.warden_mut(id)
        {
            w.attack = None;
        }
        if sound {
            self.warden_listening_sound(id);
        }
    }

    fn warden_listening_sound(&mut self, id: i32) {
        let Some(w) = self.warden(id) else { return };
        if w.pose == Pose::Roaring {
            return;
        }
        let sound = if level_of(w.active_anger()) == 0 {
            "listening"
        } else {
            "listening_angry"
        };
        self.warden_sound(id, sound, 10.0);
    }

    /// `WardenAi.setDisturbanceLocation`.
    fn warden_disturb(&mut self, id: i32, pos: BlockPos) {
        if !self.in_border(f64::from(pos.x), f64::from(pos.z)) {
            return;
        }
        if self.warden_angry_at(id).is_some() || self.warden(id).is_none_or(|w| w.attack.is_some())
        {
            return;
        }
        self.warden_refresh_dig(id);
        if let Some(w) = self.warden_mut(id) {
            w.sniff_cooldown = 100;
            w.disturbance = Some((pos, 100));
            w.stroll = None;
        }
    }

    /// `Warden.setAttackTarget`.
    fn warden_set_attack(&mut self, id: i32, target: Uuid) {
        if let Some(w) = self.warden_mut(id) {
            w.roar = None;
            w.attack = Some(target);
            w.sonic_cooldown = 200;
        }
    }

    /// `VibrationUser.canReceiveVibration` of the warden.
    pub(in crate::game) fn warden_can_receive_vibration(
        &self,
        id: i32,
        pos: BlockPos,
        source: &Source,
    ) -> bool {
        let (Some(m), Some(w)) = (self.mobs.get(&id), self.warden(id)) else {
            return false;
        };
        if !m.alive()
            || w.vibration_cooldown > 0
            || w.digging_or_emerging()
            || !self.in_border(f64::from(pos.x), f64::from(pos.z))
        {
            return false;
        }
        // A living source the warden cannot attack (a creative player) is not heard.
        !source
            .entity
            .is_some_and(|u| self.actor(u).is_some() && !self.warden_can_target(u))
    }

    /// `VibrationUser.onReceiveVibration` of the warden.
    pub(in crate::game) fn warden_receive_vibration(
        &mut self,
        id: i32,
        origin: BlockPos,
        entity: Option<Actor>,
        owner: Option<Actor>,
    ) {
        if self.mobs.get(&id).is_none_or(|m| !m.alive()) {
            return;
        }
        if let Some(w) = self.warden_mut(id) {
            w.vibration_cooldown = 40;
        }
        self.mob_status(id, EntityStatus::TendrilsShiver);
        self.warden_sound(id, "tendril_clicks", 5.0);
        let actor_uuid = |game: &Game, a: Option<Actor>| match a? {
            Actor::Player(i) => game.players.get(i).map(|p| p.profile.uuid),
            Actor::Mob(m) => game.mobs.get(&m).map(|m| m.uuid),
        };
        let (entity_uuid, owner_uuid) = (actor_uuid(self, entity), actor_uuid(self, owner));
        let mut suspicious = origin;
        if let Some(owner_id) = owner_uuid {
            let position = self.mobs[&id].position;
            let close = self.foe(owner_id).is_some_and(|f| {
                crate::game::mobs::distance_squared(position, f.position) < 30.0 * 30.0
            });
            if close {
                if self.warden(id).is_some_and(|w| w.recent_projectile > 0) {
                    if self.warden_can_target(owner_id)
                        && let Some(f) = self.foe(owner_id)
                    {
                        suspicious = block_of(f.position);
                    }
                    self.warden_increase_anger(id, Some(owner_id), DEFAULT_ANGER, true);
                } else {
                    self.warden_increase_anger(id, Some(owner_id), PROJECTILE_ANGER, true);
                }
            }
            if let Some(w) = self.warden_mut(id) {
                w.recent_projectile = 100;
            }
        } else {
            self.warden_increase_anger(id, entity_uuid, DEFAULT_ANGER, true);
        }
        if !self.warden_angry(id) {
            let active = self.warden_top_suspect(id);
            if owner_uuid.is_some() || active.is_none() || active == entity_uuid {
                self.warden_disturb(id, suspicious);
            }
        }
    }

    /// `Warden.hurtServer`: the attacker (a player's melee hit) becomes the target.
    pub(in crate::game) fn warden_hurt(&mut self, id: i32, attacker: Option<Uuid>) {
        let Some(w) = self.warden(id) else { return };
        if w.digging_or_emerging() {
            return;
        }
        let Some(attacker) = attacker else { return };
        self.warden_increase_anger(id, Some(attacker), ANGRY + 20, false);
        if self.warden(id).is_some_and(|w| w.attack.is_none())
            && self.warden_can_target(attacker)
        {
            self.warden_set_attack(id, attacker);
        }
    }

    /// Whether a warden cannot be hurt (`Warden.isInvulnerableTo`: buried).
    pub(in crate::game) fn warden_buried(&self, id: i32) -> bool {
        self.warden(id).is_some_and(Warden::digging_or_emerging)
    }

    // ---- the tick ----

    pub(in crate::game) fn tick_warden(&mut self, id: i32) {
        self.vibration_tick(Listener::Mob(id));
        let Some(m) = self.mobs.get(&id) else { return };
        let persistent = m.persistence_required;
        if persistent {
            self.warden_refresh_dig(id);
        }
        let Some(w) = self.warden_mut(id) else { return };
        w.age += 1;
        w.pose_ticks += 1;
        for t in [
            &mut w.dig_cooldown,
            &mut w.vibration_cooldown,
            &mut w.touch_cooldown,
            &mut w.recent_projectile,
            &mut w.sniff_cooldown,
            &mut w.sonic_cooldown,
            &mut w.melee_cooldown,
        ] {
            *t = t.saturating_sub(1);
        }
        if let Some((_, left)) = w.disturbance.as_mut() {
            *left = left.saturating_sub(1);
            if *left == 0 {
                w.disturbance = None;
            }
        }
        let age = w.age;
        if (age + id as u32).is_multiple_of(20) {
            self.warden_sense(id);
        }
        self.warden_touch(id);
        let mut walk: Option<(f64, f64)> = None;
        match self.warden(id).map(|w| w.pose) {
            Some(Pose::Emerging) => self.warden_emerging(id),
            Some(Pose::Digging) => {
                if self.warden_digging(id) {
                    return;
                }
            }
            _ => {
                // The sniff activity ends when anything with a higher priority starts.
                if self.warden(id).is_some_and(|w| {
                    w.pose == Pose::Sniffing
                        && (w.roar.is_some() || w.attack.is_some() || w.disturbance.is_some())
                }) {
                    self.warden_set_pose(id, Pose::Standing);
                }
                if self.warden(id).is_some_and(|w| w.dig_cooldown == 0)
                    && self.warden(id).is_some_and(|w| w.roar.is_none())
                {
                    if self.warden_start_digging(id) {
                        return;
                    }
                } else if self.warden(id).is_some_and(|w| w.roar.is_some() || w.pose == Pose::Roaring)
                {
                    self.warden_roar(id);
                } else if self.warden(id).is_some_and(|w| w.attack.is_some()) {
                    walk = self.warden_fight(id);
                } else if self.warden(id).is_some_and(|w| w.disturbance.is_some()) {
                    walk = self.warden_investigate(id);
                } else if self.warden(id).is_some_and(|w| w.pose == Pose::Sniffing) {
                    self.warden_sniffing(id);
                } else {
                    walk = self.warden_idle(id);
                }
            }
        }
        // Not fighting any more: a running sonic boom stops (`Behavior.doStop`).
        if self.warden(id).is_some_and(|w| w.attack.is_none() && w.sonic.is_some())
            && let Some(w) = self.warden_mut(id)
        {
            w.sonic = None;
            w.sonic_cooldown = 40;
        }
        let frozen = self
            .warden(id)
            .is_some_and(|w| w.digging_or_emerging() || w.pose != Pose::Standing || w.sonic.is_some());
        let speed = f64::from(self.mobs[&id].attributes.speed) * 0.55;
        let walk = if frozen { None } else { walk };
        self.walk(
            id,
            Walk {
                heading: walk.map(|(h, _)| h),
                speed: walk.map_or(0.0, |(_, factor)| speed * factor),
                swim_to: None,
                climber: false,
                hop: walk.is_some(),
            },
        );
        // `customServerAiStep`: darkness every 120 ticks, anger every 20.
        let Some(w) = self.warden(id) else { return };
        let age = w.age;
        let at = self.mobs[&id].position;
        if (age + id as u32).is_multiple_of(120) {
            self.apply_darkness_around([at.x, at.y, at.z], Some(id), 20.0);
        }
        if age.is_multiple_of(20) {
            self.warden_tick_anger(id);
        }
    }

    /// `AngerManagement.tick` and `syncClientAngerLevel`.
    fn warden_tick_anger(&mut self, id: i32) {
        let suspects: Vec<(Uuid, i32)> = self.warden(id).map(|w| w.suspects.clone()).unwrap_or_default();
        let mut kept = Vec::with_capacity(suspects.len());
        for (uuid, anger) in suspects {
            let present = self.actor(uuid).is_some();
            if anger > 1 && (!present || self.warden_can_target(uuid)) {
                kept.push((uuid, anger - 1));
            }
        }
        let Some(w) = self.warden_mut(id) else { return };
        w.suspects = kept;
        w.client_anger = w.active_anger();
    }

    /// `WardenEntitySensor`: the nearest attackable, players first.
    fn warden_sense(&mut self, id: i32) {
        let position = self.mobs[&id].position;
        let mut best: Option<(bool, f64, Uuid)> = None;
        let mut consider = |player: bool, d: f64, uuid: Uuid| {
            let better = best.is_none_or(|(p, bd, _)| (player, -d) > (p, -bd));
            if better {
                best = Some((player, d, uuid));
            }
        };
        for p in &self.players {
            let d = crate::game::mobs::distance_squared(position, p.position);
            if (p.position.x - position.x).hypot(p.position.z - position.z) < FOLLOW_RANGE
                && (p.position.y - position.y).abs() < FOLLOW_RANGE / 2.0
                && self.warden_can_target(p.profile.uuid)
            {
                consider(true, d, p.profile.uuid);
            }
        }
        for (other, m) in &self.mobs {
            if *other == id || m.warden.is_some() {
                continue;
            }
            let d = crate::game::mobs::distance_squared(position, m.position);
            if (m.position.x - position.x).hypot(m.position.z - position.z) < FOLLOW_RANGE
                && (m.position.y - position.y).abs() < FOLLOW_RANGE / 2.0
                && self.warden_can_target(m.uuid)
            {
                consider(false, d, m.uuid);
            }
        }
        let nearest = best.map(|(_, _, u)| u);
        if let Some(w) = self.warden_mut(id) {
            w.nearest = nearest;
        }
    }

    /// `Warden.doPush`: anything that bumps into the warden angers it.
    fn warden_touch(&mut self, id: i32) {
        if self.warden(id).is_none_or(|w| w.touch_cooldown > 0) {
            return;
        }
        let body = self.mobs[&id].bbox();
        let touching = self
            .players
            .iter()
            .filter(|p| p.here && !p.closing && p.dim == self.dim)
            .map(|p| (p.profile.uuid, crate::game::items::player_box(p)))
            .chain(
                self.mobs
                    .iter()
                    .filter(|(other, m)| **other != id && m.alive())
                    .map(|(_, m)| (m.uuid, m.bbox())),
            )
            .find(|(uuid, b)| b.intersects(&body) && self.warden_can_target(*uuid));
        let Some((uuid, _)) = touching else { return };
        if self.warden(id).is_some_and(Warden::digging_or_emerging) {
            return;
        }
        if let Some(w) = self.warden_mut(id) {
            w.touch_cooldown = 20;
        }
        self.warden_increase_anger(id, Some(uuid), DEFAULT_ANGER, true);
        if let Some(f) = self.foe(uuid) {
            self.warden_disturb(id, block_of(f.position));
        }
    }

    // ---- behaviours ----

    /// `Emerging`: 134 ticks, then the warden stands.
    fn warden_emerging(&mut self, id: i32) {
        let Some(w) = self.warden_mut(id) else { return };
        if !w.started {
            w.started = true;
            self.warden_sound(id, "emerge", 5.0);
        }
        if self.warden(id).is_some_and(|w| w.pose_ticks >= EMERGE_TICKS) {
            self.warden_set_pose(id, Pose::Standing);
            if let Some(w) = self.warden_mut(id) {
                w.started = false;
            }
        }
    }

    /// `Digging.start` when the activity begins; true if the warden is gone.
    fn warden_start_digging(&mut self, id: i32) -> bool {
        if self.warden(id).is_some_and(|w| w.attack.is_some()) {
            return false;
        }
        let m = &self.mobs[&id];
        let grounded = m.on_ground;
        if grounded {
            self.warden_set_pose(id, Pose::Digging);
            self.warden_sound(id, "dig", 5.0);
            false
        } else {
            self.warden_sound(id, "agitated", 5.0);
            self.mobs.remove(&id);
            true
        }
    }

    /// The running `Digging`; true once the warden is removed.
    fn warden_digging(&mut self, id: i32) -> bool {
        if self.warden(id).is_some_and(|w| w.pose_ticks >= DIG_TICKS) {
            self.mobs.remove(&id);
            return true;
        }
        false
    }

    /// `SetRoarTarget`: roar at whoever the warden is angry at.
    fn warden_set_roar_target(&mut self, id: i32) -> bool {
        let Some(w) = self.warden(id) else { return false };
        if w.roar.is_some() || w.attack.is_some() {
            return false;
        }
        let Some(target) = self.warden_angry_at(id) else {
            return false;
        };
        if let Some(w) = self.warden_mut(id) {
            w.roar = Some(target);
        }
        true
    }

    /// `Roar`: 84 ticks, a sound at 25, then the target becomes the attack target.
    fn warden_roar(&mut self, id: i32) {
        let Some(w) = self.warden(id) else { return };
        let Some(target) = w.roar else {
            self.warden_set_pose(id, Pose::Standing);
            return;
        };
        if w.pose != Pose::Roaring {
            // `Roar.start`.
            if let Some(f) = self.foe(target) {
                self.warden_face(id, f.position);
            }
            self.warden_set_pose(id, Pose::Roaring);
            if let Some(w) = self.warden_mut(id) {
                w.roar_sound = false;
            }
            self.warden_increase_anger(id, Some(target), 20, false);
            return;
        }
        let ticks = w.pose_ticks;
        let sounded = w.roar_sound;
        if ticks >= ROAR_SOUND_AT && !sounded {
            if let Some(w) = self.warden_mut(id) {
                w.roar_sound = true;
            }
            self.warden_sound(id, "roar", 3.0);
        }
        if ticks >= ROAR_TICKS {
            self.warden_set_pose(id, Pose::Standing);
            self.warden_set_attack(id, target);
        }
    }

    /// `Sniffing`: the nearest attackable within 6 x 20 blocks angers the warden.
    fn warden_sniffing(&mut self, id: i32) {
        if self.warden_set_roar_target(id) {
            self.warden_set_pose(id, Pose::Standing);
            return;
        }
        let Some(w) = self.warden(id) else { return };
        let (ticks, nearest) = (w.pose_ticks, w.nearest);
        if ticks == 1 {
            self.warden_sound(id, "sniff", 5.0);
        }
        if ticks < SNIFF_TICKS {
            return;
        }
        self.warden_set_pose(id, Pose::Standing);
        let Some(entity) = nearest.filter(|u| self.warden_can_target(*u)) else {
            return;
        };
        let position = self.mobs[&id].position;
        let Some(f) = self.foe(entity) else { return };
        if (f.position.x - position.x).hypot(f.position.z - position.z) < 6.0
            && (f.position.y - position.y).abs() < 20.0
        {
            self.warden_increase_anger(id, Some(entity), DEFAULT_ANGER, true);
        }
        if self.warden(id).is_some_and(|w| w.disturbance.is_none()) {
            self.warden_disturb(id, block_of(f.position));
        }
    }

    /// The idle activity: `SetRoarTarget`, `TryToSniff`, a stroll or standing still.
    fn warden_idle(&mut self, id: i32) -> Option<(f64, f64)> {
        if self.warden_set_roar_target(id) {
            return None;
        }
        let w = self.warden(id)?;
        if w.sniff_cooldown == 0 && w.nearest.is_some() && w.disturbance.is_none() {
            let cooldown = 100 + self.rng.below(101);
            if let Some(w) = self.warden_mut(id) {
                w.sniff_cooldown = cooldown;
                w.stroll = None;
            }
            self.warden_set_pose(id, Pose::Sniffing);
            return None;
        }
        // `RunOne`: a stroll (weight 2) or `DoNothing(30, 60)` (weight 1).
        let age = w.age;
        let stroll = w.stroll;
        if let Some((heading, left)) = stroll {
            let w = self.warden_mut(id)?;
            w.stroll = (left > 1).then_some((heading, left - 1));
            return Some((heading, 0.5));
        }
        if age < self.warden(id)?.idle_until {
            return None;
        }
        let pick = self.rng.below(3);
        let heading = self.rng.range(-std::f64::consts::PI, std::f64::consts::PI);
        let stroll_ticks = 30 + self.rng.below(60);
        let idle = 30 + self.rng.below(31);
        let w = self.warden_mut(id)?;
        if pick < 2 {
            w.stroll = Some((heading, stroll_ticks));
        } else {
            w.idle_until = age + idle;
        }
        None
    }

    /// `GoToTargetLocation(DISTURBANCE_LOCATION, 2, 0.7)` and `SetRoarTarget`.
    fn warden_investigate(&mut self, id: i32) -> Option<(f64, f64)> {
        if self.warden_set_roar_target(id) {
            return None;
        }
        let (pos, _) = self.warden(id)?.disturbance?;
        let at = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y),
            z: f64::from(pos.z) + 0.5,
        };
        self.warden_face(id, at);
        let position = self.mobs[&id].position;
        if crate::game::mobs::distance_squared(position, at) <= 4.0 {
            return None;
        }
        let waypoint = self.chase_waypoint(id, at, FOLLOW_RANGE).map_or(at, |(w, _)| w);
        Some(((waypoint.z - position.z).atan2(waypoint.x - position.x), 0.7))
    }

    /// The fight activity: validity, walking, `SonicBoom`, `MeleeAttack`.
    fn warden_fight(&mut self, id: i32) -> Option<(f64, f64)> {
        self.warden_refresh_dig(id);
        let target = self.warden(id)?.attack?;
        let valid = self.warden_angry(id) && self.warden_can_target(target);
        if !valid {
            // `StopAttackingIfTargetInvalid`: forget it and, if it cannot be attacked, its anger.
            let can = self.warden_can_target(target);
            if let Some(w) = self.warden_mut(id) {
                w.attack = None;
                w.sonic = None;
                if !can {
                    w.suspects.retain(|(u, _)| *u != target);
                }
            }
            self.warden_refresh_dig(id);
            return None;
        }
        let foe = self.foe(target)?;
        let position = self.mobs[&id].position;
        self.warden_face(id, foe.position);
        // `SonicBoom`.
        if self.warden(id)?.sonic.is_some() {
            self.warden_sonic_tick(id, target);
            return None;
        }
        let near = |dxz: f64, dy: f64| {
            (foe.position.x - position.x).hypot(foe.position.z - position.z) < dxz
                && (foe.position.y - position.y).abs() < dy
        };
        if self.warden(id)?.sonic_cooldown == 0 && near(15.0, 20.0) {
            // `SonicBoom.start` (it also blocks melee for its duration).
            let w = self.warden_mut(id)?;
            w.sonic = Some(0);
            w.sonic_fired = false;
            w.melee_cooldown = SONIC_TICKS;
            self.mob_status(id, EntityStatus::SonicCharge);
            self.warden_sound(id, "sonic_charge", 3.0);
            return None;
        }
        // `MeleeAttack(18)` when the target is within the attack box and visible.
        let body = self.mobs[&id].bbox().inflate(MELEE_REACH, 0.0, MELEE_REACH);
        let reach = body.intersects(&foe.body);
        if reach {
            if self.warden(id)?.melee_cooldown == 0 && self.line_clear(id, &foe) {
                self.warden_melee(id, target, foe);
            }
            return None;
        }
        // `SetWalkTargetFromAttackTargetIfTargetOutOfReach(1.2)`.
        let waypoint = self
            .chase_waypoint(id, foe.position, FOLLOW_RANGE)
            .map_or(foe.position, |(w, _)| w);
        Some(((waypoint.z - position.z).atan2(waypoint.x - position.x), 1.2))
    }

    /// The running sonic boom: the shot comes at tick 34 and the behaviour ends at 60.
    fn warden_sonic_tick(&mut self, id: i32, target: Uuid) {
        let Some(w) = self.warden_mut(id) else { return };
        let ticks = w.sonic.map_or(0, |t| t + 1);
        w.sonic = Some(ticks);
        let fire = ticks >= SONIC_SOUND_AT && !w.sonic_fired;
        if fire {
            w.sonic_fired = true;
        }
        if fire {
            self.warden_sonic_shot(id, target);
        }
        if ticks >= SONIC_TICKS
            && let Some(w) = self.warden_mut(id)
        {
            w.sonic = None;
            w.sonic_cooldown = 40;
        }
    }

    fn warden_sonic_shot(&mut self, id: i32, target: Uuid) {
        let position = self.mobs[&id].position;
        let yaw = self.mobs[&id].rotation.yaw;
        let Some(foe) = self.foe(target) else { return };
        if !self.warden_can_target(target)
            || (foe.position.x - position.x).hypot(foe.position.z - position.z) >= 15.0
            || (foe.position.y - position.y).abs() >= 20.0
        {
            return;
        }
        // `WARDEN_CHEST`: 1.6 blocks up.
        let source = [position.x, position.y + 1.6, position.z];
        let _ = yaw;
        let delta = [
            foe.position.x - source[0],
            foe.eye - source[1],
            foe.position.z - source[2],
        ];
        let length = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
        if length < 1.0e-6 {
            return;
        }
        let dir = [delta[0] / length, delta[1] / length, delta[2] / length];
        if let Some(particle) = composter_data::particles::find("sonic_boom") {
            let steps = length.floor() as i32 + 7;
            let mut shown = Vec::new();
            for i in 1..steps {
                let d = f64::from(i);
                shown.push(Position {
                    x: source[0] + dir[0] * d,
                    y: source[1] + dir[1] * d,
                    z: source[2] + dir[2] * d,
                });
            }
            for p in &mut self.players {
                if p.here && !p.closing && p.dim == self.dim {
                    for at in &shown {
                        p.send(ViewUpdate::Particle {
                            id: particle.id,
                            name: particle.name,
                            position: *at,
                            delta: [0.0; 3],
                            speed: 0.0,
                            count: 1,
                            force: false,
                            options: Vec::new(),
                        });
                    }
                }
            }
        }
        self.warden_sound(id, "sonic_boom", 3.0);
        let attacker = self.mobs[&id].uuid;
        let landed = match foe.actor {
            Actor::Player(i) => self.damage_player_from(
                i,
                DamageCause::SonicBoom { attacker },
                10.0,
                Some(position),
                true,
            ),
            Actor::Mob(m) => {
                self.mob_attacker = None;
                self.hurt_mob_by(id, m, position, 10.0)
            }
        };
        if landed {
            // `1 - KNOCKBACK_RESISTANCE`: a player has none.
            let push = Velocity {
                x: dir[0] * 2.5,
                y: dir[1] * 0.5,
                z: dir[2] * 2.5,
            };
            match foe.actor {
                Actor::Player(i) => self.players[i].send(ViewUpdate::Velocity(push)),
                Actor::Mob(m) => {
                    if let Some(m) = self.mobs.get_mut(&m) {
                        m.velocity.x += push.x;
                        m.velocity.y += push.y;
                        m.velocity.z += push.z;
                    }
                }
            }
        }
    }

    /// `Warden.doHurtTarget`.
    fn warden_melee(&mut self, id: i32, target: Uuid, foe: Foe) {
        let (attacker, from, damage, yaw) = {
            let m = &self.mobs[&id];
            (m.uuid, m.position, m.attributes.damage, m.rotation.yaw)
        };
        self.mob_status(id, EntityStatus::MeleeAttack);
        self.warden_sound(id, "attack_impact", 10.0);
        if let Some(w) = self.warden_mut(id) {
            w.sonic_cooldown = 40;
            w.melee_cooldown = MELEE_COOLDOWN;
        }
        let _ = target;
        // `ATTACK_KNOCKBACK` 1.5 halves to 0.75 along the warden's facing.
        let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
        match foe.actor {
            Actor::Player(i) => {
                if self.damage_player_from(
                    i,
                    DamageCause::Attack { attacker },
                    damage,
                    Some(from),
                    false,
                ) {
                    self.players[i].send(ViewUpdate::Velocity(Velocity {
                        x: -sin * 0.75,
                        y: 0.4,
                        z: cos * 0.75,
                    }));
                }
            }
            Actor::Mob(m) => {
                self.mob_attacker = None;
                if self.hurt_mob_by(id, m, from, damage)
                    && let Some(victim) = self.mobs.get_mut(&m)
                {
                    victim.velocity.x = -sin * 0.75;
                    victim.velocity.y = 0.4;
                    victim.velocity.z = cos * 0.75;
                }
            }
        }
    }

    /// Turns the warden toward a point (`LookControl`).
    fn warden_face(&mut self, id: i32, at: Position) {
        if let Some(m) = self.mobs.get_mut(&id) {
            let (dx, dz) = (at.x - m.position.x, at.z - m.position.z);
            if dx.abs() > 1.0e-6 || dz.abs() > 1.0e-6 {
                m.rotation.yaw = dz.atan2(dx).to_degrees() as f32 - 90.0;
            }
        }
    }

    /// Whether nothing solid lies between the warden's eye and the target's centre.
    fn line_clear(&self, id: i32, foe: &Foe) -> bool {
        let m = &self.mobs[&id];
        let eye = [m.position.x, m.position.y + m.height * 0.85, m.position.z];
        let movement = [
            foe.position.x - eye[0],
            foe.eye - eye[1],
            foe.position.z - eye[2],
        ];
        let region = swept(&Bx { min: eye, max: eye }, movement);
        let mut obstacles = Vec::new();
        self.gather_collision(&region, None, &mut obstacles);
        !obstacles
            .iter()
            .any(|shape| ray_box(eye, movement, shape).is_some())
    }

    // ---- the spawn tracker and the shrieker's summons ----

    /// `ServerPlayer.tick`: every player's `WardenSpawnTracker.tick`.
    pub(in crate::game) fn tick_warden_trackers(&mut self) {
        for p in &self.players {
            if p.dim != self.dim || p.closing {
                continue;
            }
            let t = self
                .mob_world
                .warden_trackers
                .entry(p.profile.uuid)
                .or_default();
            if t.ticks_since_last_warning >= 12_000 {
                t.warning_level = (t.warning_level - 1).clamp(0, 4);
                t.ticks_since_last_warning = 0;
            } else {
                t.ticks_since_last_warning += 1;
            }
            if t.cooldown_ticks > 0 {
                t.cooldown_ticks -= 1;
            }
        }
    }

    /// `WardenSpawnTracker.tryWarn`: the new warning level for the shrieker at `pos`, or `None`
    /// when a warden is already near or somebody's tracker is cooling down.
    pub(in crate::game) fn warden_try_warn(&mut self, pos: BlockPos, player: usize) -> Option<i32> {
        let centre = [
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        ];
        if self.mobs.values().any(|m| {
            m.warden.is_some()
                && (m.position.x - centre[0]).abs() <= 24.0
                && (m.position.y - centre[1]).abs() <= 24.0
                && (m.position.z - centre[2]).abs() <= 24.0
        }) {
            return None;
        }
        let mut nearby: Vec<Uuid> = self
            .players
            .iter()
            .enumerate()
            .filter(|(i, p)| {
                *i != player
                    && p.dim == self.dim
                    && !p.closing
                    && !p.dead
                    && p.game_mode != GameMode::Spectator
                    && (p.position.x - centre[0]).powi(2)
                        + (p.position.y - centre[1]).powi(2)
                        + (p.position.z - centre[2]).powi(2)
                        < 16.0 * 16.0
            })
            .map(|(_, p)| p.profile.uuid)
            .collect();
        nearby.push(self.players.get(player)?.profile.uuid);
        let trackers = &mut self.mob_world.warden_trackers;
        if nearby
            .iter()
            .any(|u| trackers.get(u).is_some_and(|t| t.cooldown_ticks > 0))
        {
            return None;
        }
        let mut best = nearby
            .iter()
            .map(|u| trackers.get(u).copied().unwrap_or_default())
            .max_by_key(|t| t.warning_level)?;
        best.ticks_since_last_warning = 0;
        best.cooldown_ticks = 200;
        best.warning_level = (best.warning_level + 1).clamp(0, 4);
        for u in nearby {
            trackers.insert(u, best);
        }
        Some(best.warning_level)
    }

    /// `SpawnUtil.trySpawnMob(WARDEN, TRIGGERED, ..., ON_TOP_OF_COLLIDER)`.
    pub(in crate::game) fn spawn_warden_near(
        &mut self,
        start: BlockPos,
        attempts: u32,
        range_xz: i32,
        range_y: i32,
    ) -> Option<i32> {
        let kind = composter_data::entities::id("minecraft:warden")?;
        for _ in 0..attempts {
            let dx = self.rng.below(range_xz as u32 * 2 + 1) as i32 - range_xz;
            let dz = self.rng.below(range_xz as u32 * 2 + 1) as i32 - range_xz;
            let mut at = BlockPos::new(start.x + dx, start.y + range_y, start.z + dz);
            if !self.in_border(f64::from(at.x), f64::from(at.z)) {
                continue;
            }
            // `moveToPossibleSpawnPosition`: the first block down with air-like space above it
            // and a full top face.
            let mut found = false;
            for _ in 0..=(range_y * 2) {
                at = BlockPos::new(at.x, at.y - 1, at.z);
                let above = BlockPos::new(at.x, at.y + 1, at.z);
                if self.collision_empty(above) && self.top_face_full(at) {
                    at = above;
                    found = true;
                    break;
                }
            }
            if !found {
                continue;
            }
            let position = Position {
                x: f64::from(at.x) + 0.5,
                y: f64::from(at.y),
                z: f64::from(at.z) + 0.5,
            };
            if !self.warden_space_free(position) {
                continue;
            }
            let Some(id) = self.spawn_mob(kind, position) else {
                continue;
            };
            self.warden_set_pose(id, Pose::Emerging);
            self.warden_sound(id, "agitated", 5.0);
            return Some(id);
        }
        None
    }

    /// The collision boxes of the block at `pos` alone (`BlockState.getCollisionShape`).
    fn cell_boxes(&self, pos: BlockPos) -> Vec<Bx> {
        let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
        let region = Bx {
            min: [x, y, z],
            max: [x + 1.0, y + 1.0, z + 1.0],
        };
        let mut boxes = Vec::new();
        self.gather_collision(&region, None, &mut boxes);
        const E: f64 = 1.0e-6;
        boxes.retain(|b| {
            b.min[0] >= x - E
                && b.max[0] <= x + 1.0 + E
                && b.min[2] >= z - E
                && b.max[2] <= z + 1.0 + E
                && b.min[1] >= y - E
                && b.min[1] < y + 1.0 - E
        });
        boxes
    }

    /// The block at `pos` has no collision box.
    fn collision_empty(&self, pos: BlockPos) -> bool {
        self.cell_boxes(pos).is_empty()
    }

    /// `Block.isFaceFull(collisionShape, UP)`: one box covers the top of the cell.
    fn top_face_full(&self, pos: BlockPos) -> bool {
        let (x, z) = (f64::from(pos.x), f64::from(pos.z));
        let top = f64::from(pos.y + 1);
        const E: f64 = 1.0e-6;
        self.cell_boxes(pos).iter().any(|b| {
            (b.max[1] - top).abs() < E
                && b.min[0] <= x + E
                && b.max[0] >= x + 1.0 - E
                && b.min[2] <= z + E
                && b.max[2] >= z + 1.0 - E
        })
    }

    /// `checkSpawnObstruction`: no block collision and no liquid in the warden's box.
    fn warden_space_free(&self, position: Position) -> bool {
        let body = Bx::around(position, 0.9, WARDEN_HEIGHT);
        let mut boxes = Vec::new();
        self.gather_collision(&body, None, &mut boxes);
        if boxes.iter().any(|b| b.intersects(&body)) {
            return false;
        }
        for y in body.min[1].floor() as i32..=body.max[1].floor() as i32 {
            for x in body.min[0].floor() as i32..=body.max[0].floor() as i32 {
                for z in body.min[2].floor() as i32..=body.max[2].floor() as i32 {
                    if self.fluid_at(BlockPos::new(x, y, z)).is_some() {
                        return false;
                    }
                }
            }
        }
        true
    }
}

fn block_of(p: Position) -> BlockPos {
    BlockPos::new(
        p.x.floor() as i32,
        p.y.floor() as i32,
        p.z.floor() as i32,
    )
}
