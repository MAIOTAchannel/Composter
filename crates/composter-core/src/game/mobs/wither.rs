//! The wither (`WitherBoss`, `WitherSkull`, `WitherSkullBlock`), checked against the 26.3 source.
//!
//! - **Summoning** (`WitherSkullBlock.checkSpawn`): a wither skeleton skull placed next to a T of
//!   soul sand / soul soil (`#wither_summon_base_blocks`: three in a row, one below the middle)
//!   under three skulls, with air either side of the stem. `BlockPattern.find` tries every
//!   orientation (`forwards` and `up` over the six directions, flat or upside down too) from the
//!   27 start cells `origin .. origin + 2`. The nine cells are cleared (level event 2001), the
//!   wither appears on the lowest stem cell (`+ 0.55`), facing 0 (pattern in the Z plane axis X)
//!   or 90, charging for 220 ticks at a third of its health. Players within 50 blocks get
//!   `summoned_entity`. Nothing happens in peaceful or under the world.
//! - **Charging** (`customServerAiStep`): `Invul` counts down; the boss bar shows
//!   `1 - invul / 220`; every 10 ticks it heals 10; at the last tick it explodes with power 7 at
//!   its eye (the mob explosion rule decides on the blocks) and level event 1023 plays. It takes
//!   no damage and does nothing else meanwhile.
//! - **Heads**: slot 0 follows `getTarget()`; slots 1 and 2 pick their own victims among the
//!   living things within 20 blocks that it can see (not `#wither_friends`, i.e. the undead),
//!   every `10 + nextInt(10)` ticks, and shoot every `40 + nextInt(20)`. On normal and hard a head
//!   that has been idle for 16 updates shoots a blue skull at a random point instead. The middle
//!   head shoots from the goal (`RangedAttackGoal(1.0, 40, 20.0)`) and one skull in 1000 is blue.
//! - **Skulls** (`WitherSkull`): 8 damage (5 magic without a living owner), the wither effect
//!   (amplifier 1) for 10 s on normal and 40 s on hard, explosion of power 1; a victim killed this
//!   way heals the owner by 5. A blue skull is slower to fly (inertia 0.73) and lets the blast
//!   cap the resistance of every block that is not `#wither_immune` at 0.8.
//! - **Armor phase**: at half health or less arrows, tridents and wind charges do nothing. Damage
//!   from the undead and the other withers is ignored. Damage resets the 20 tick block breaking
//!   countdown, which breaks every block around it that is not `#wither_immune` (when
//!   `mob_griefing` is on; level event 1022) and raises the idle counters of the heads by 3.
//! - **Movement** (`aiStep`): a flying mover with gravity; its hover correction follows the
//!   centre head's target, vertical speed is damped by 0.6 and it chases a target farther than 3
//!   blocks away horizontally. It never takes effects and never despawns by distance.
//! - **Death**: experience 50, a nether star with an extended lifetime (age -6000).

use composter_data::{blocks, entities, items, tags};
use composter_nbt::Tag;
use composter_world::gamerules::Rule;
use composter_world::{BlockPos, BlockState, Difficulty, EffectInstance, EntityCommon};
use uuid::Uuid;

use super::species::dist2;
use crate::extension::DamageCause;
use crate::game::effects::{Target, ids as effect_ids, is_undead};
use crate::game::explosion::{Interaction, Source, Spec};
use crate::game::mining::eye_height;
use crate::game::projectiles::Projectile;
use crate::game::Game;
use crate::session::{
    BossBarColor, BossBarOverlay, BossBarUpdate, GameMode, Position, ProjectileKind, ViewUpdate,
};

pub(in crate::game) const NAME: &str = "minecraft:wither";
/// `WitherBoss.INVULNERABLE_TICKS`.
pub(in crate::game) const CHARGE_TICKS: i32 = 220;
/// `RangedAttackGoal(this, 1.0, 40, 20.0F)`.
const ATTACK_INTERVAL: i32 = 40;
const ATTACK_RADIUS: f64 = 20.0;
/// `Attributes.FOLLOW_RANGE` (`createAttributes`).
const FOLLOW_RANGE: f64 = 40.0;
/// `TARGETING_CONDITIONS`: `TargetingConditions.forCombat().range(20.0)`.
const HEAD_RANGE: f64 = 20.0;
const SKULL_DAMAGE: f32 = 8.0;
const SKULL_MAGIC_DAMAGE: f32 = 5.0;
const SKULL_HEAL: f32 = 5.0;
const GRAVITY: f64 = 0.08;
const SKULL_NAMES: [&str; 2] = ["minecraft:wither_skeleton_skull", "minecraft:wither_skeleton_wall_skull"];

/// `EntityDimensions` eye height of the wither: `3.5F * 0.85F`.
pub(in crate::game) fn eye_offset() -> f64 {
    f64::from(3.5_f32 * 0.85_f32)
}

// ---- the summon pattern ----

/// What a cell of the world is for the pattern.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum Cell {
    /// `#wither_summon_base_blocks`.
    Base,
    /// A wither skeleton skull or wall skull.
    Skull,
    Air,
    Other,
}

/// `Direction.values()` order: down, up, north, south, west, east.
const DIRECTIONS: [[i32; 3]; 6] = [[0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1], [-1, 0, 0], [1, 0, 0]];

/// A found T (`BlockPattern.BlockPatternMatch`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) struct Match {
    front_top_left: BlockPos,
    forwards: [i32; 3],
    up: [i32; 3],
}

impl Match {
    /// `BlockPattern.translateAndRotate`: the cell `right` across, `down` below the top and
    /// `forwards` deep.
    pub(in crate::game) fn block(&self, right: i32, down: i32, forwards: i32) -> BlockPos {
        let (f, u) = (self.forwards, self.up);
        let r = [
            f[1] * u[2] - f[2] * u[1],
            f[2] * u[0] - f[0] * u[2],
            f[0] * u[1] - f[1] * u[0],
        ];
        BlockPos::new(
            self.front_top_left.x - u[0] * down + r[0] * right + f[0] * forwards,
            self.front_top_left.y - u[1] * down + r[1] * right + f[1] * forwards,
            self.front_top_left.z - u[2] * down + r[2] * right + f[2] * forwards,
        )
    }

    /// The facing of the new wither: 0 for a pattern whose depth axis is X, 90 otherwise.
    pub(in crate::game) fn yaw(&self) -> f32 {
        if self.forwards[0] != 0 { 0.0 } else { 90.0 }
    }

    /// All nine cells, row by row.
    pub(in crate::game) fn cells(&self) -> [BlockPos; 9] {
        let mut out = [BlockPos::new(0, 0, 0); 9];
        for down in 0..3 {
            for right in 0..3 {
                out[(down * 3 + right) as usize] = self.block(right, down, 0);
            }
        }
        out
    }
}

/// The expected cell of the pattern `"^^^", "###", "~#~"`.
fn expected(right: i32, down: i32) -> Cell {
    match (down, right) {
        (0, _) => Cell::Skull,
        (1, _) | (2, 1) => Cell::Base,
        _ => Cell::Air,
    }
}

/// `BlockPattern.find(level, origin)` for the full wither pattern: the first match over the 27
/// start cells (x fastest), the six `forwards` and the four `up` that are not along it.
pub(in crate::game) fn find_pattern(origin: BlockPos, cell: &dyn Fn(BlockPos) -> Cell) -> Option<Match> {
    for dz in 0..3 {
        for dy in 0..3 {
            for dx in 0..3 {
                let start = BlockPos::new(origin.x + dx, origin.y + dy, origin.z + dz);
                for forwards in DIRECTIONS {
                    for up in DIRECTIONS {
                        let same_axis = (0..3).all(|k| forwards[k] == up[k] || forwards[k] == -up[k]);
                        if same_axis {
                            continue;
                        }
                        let found = Match { front_top_left: start, forwards, up };
                        let fits = (0..3).all(|down| {
                            (0..3).all(|right| cell(found.block(right, down, 0)) == expected(right, down))
                        });
                        if fits {
                            return Some(found);
                        }
                    }
                }
            }
        }
    }
    None
}

/// `WitherBoss.canDestroy`: neither air nor `#wither_immune`.
pub(in crate::game) fn can_destroy(state: BlockState) -> bool {
    !state.is_air() && !tags::block_has_tag(state, "minecraft:wither_immune")
}

/// `WitherSkull.getBlockExplosionResistance`.
pub(in crate::game) fn skull_block_resistance(dangerous: bool, destroyable: bool, resistance: f32) -> f32 {
    if dangerous && destroyable { resistance.min(0.8) } else { resistance }
}

/// Seconds of the wither effect a skull gives (`WitherSkull.onHitEntity`).
pub(in crate::game) fn skull_wither_seconds(difficulty: Difficulty) -> i32 {
    match difficulty {
        Difficulty::Normal => 10,
        Difficulty::Hard => 40,
        Difficulty::Peaceful | Difficulty::Easy => 0,
    }
}

/// `WitherBoss.isPowered`: the armor phase.
pub(in crate::game) fn is_powered(health: f32, max_health: f32) -> bool {
    health <= max_health / 2.0
}

/// `Mth.wrapDegrees`.
pub(in crate::game) fn wrap_degrees(value: f32) -> f32 {
    let mut f = value % 360.0;
    if f >= 180.0 {
        f -= 360.0;
    }
    if f < -180.0 {
        f += 360.0;
    }
    f
}

/// `WitherBoss.rotlerp`.
pub(in crate::game) fn rotlerp(a: f32, b: f32, max: f32) -> f32 {
    a + wrap_degrees(b - a).clamp(-max, max)
}

/// `getHeadX/Y/Z`: head 0 is the middle one; the others sit 1.3 blocks to the side of the body.
pub(in crate::game) fn head_position(at: [f64; 3], y_body_rot: f32, index: usize) -> [f64; 3] {
    if index == 0 {
        return [at[0], at[1] + 3.0, at[2]];
    }
    let angle = (y_body_rot + 180.0 * (index as f32 - 1.0)) * (std::f32::consts::PI / 180.0);
    [
        at[0] + f64::from(angle.cos()) * 1.3,
        at[1] + f64::from(2.2_f32),
        at[2] + f64::from(angle.sin()) * 1.3,
    ]
}

/// The velocity `WitherBoss.aiStep` gives the wither before it moves: vertical speed damped by
/// 0.6, a lift towards the centre head's target and a pull when it is more than 3 blocks away.
pub(in crate::game) fn hover_velocity(
    velocity: [f64; 3],
    at: [f64; 3],
    target: Option<[f64; 3]>,
    powered: bool,
) -> [f64; 3] {
    let mut delta = [velocity[0], velocity[1] * 0.6, velocity[2]];
    if let Some(t) = target {
        let mut yd = delta[1];
        if at[1] < t[1] || (!powered && at[1] < t[1] + 5.0) {
            yd = yd.max(0.0);
            yd += 0.3 - yd * f64::from(0.6_f32);
        }
        delta[1] = yd;
        let (dx, dz) = (t[0] - at[0], t[2] - at[2]);
        let horizontal = dx * dx + dz * dz;
        if horizontal > 9.0 {
            let length = horizontal.sqrt();
            delta[0] += dx / length * 0.3 - delta[0] * 0.6;
            delta[2] += dz / length * 0.3 - delta[2] * 0.6;
        }
    }
    delta
}

// ---- the state ----

/// A living thing the wither may look at, aim at or fight.
#[derive(Clone, Copy)]
struct Living {
    id: i32,
    uuid: Uuid,
    position: Position,
    eye_y: f64,
    alive: bool,
    /// `attackable()` and not spectating: players in survival or adventure, living mobs.
    attackable: bool,
    player: Option<usize>,
}

/// Wither only state (`None` for every other species).
pub(in crate::game) struct Wither {
    /// `DATA_ID_INV`.
    pub invul: i32,
    /// `DATA_TARGET_A..C`: entity ids, 0 for none.
    pub targets: [i32; 3],
    pub x_rot_heads: [f32; 2],
    pub y_rot_heads: [f32; 2],
    pub next_head_update: [u32; 2],
    pub idle_head_updates: [i32; 2],
    pub destroy_blocks_tick: i32,
    /// `Entity.tickCount`.
    pub age: u32,
    /// `RangedAttackGoal.seeTime` and `attackTime`.
    pub see_time: i32,
    pub attack_time: i32,
    /// `LivingEntity.yBodyRot`.
    pub y_body_rot: f32,
    /// The last player that hurt it and when (`getLastHurtByMob`).
    pub last_hurt_by: Option<(Uuid, u64)>,
    handled_hurt: u64,
    /// A random flight destination of the stroll goal and its age.
    stroll: Option<([f64; 3], u32)>,
    /// `ServerBossEvent`: its id, the players that have it and the progress they were sent.
    bar: Uuid,
    bar_players: Vec<Uuid>,
    pub bar_progress: f32,
    sent_progress: f32,
}

impl Wither {
    pub(in crate::game) fn new(bar: Uuid, y_body_rot: f32) -> Self {
        Self {
            invul: 0,
            targets: [0; 3],
            x_rot_heads: [0.0; 2],
            y_rot_heads: [0.0; 2],
            next_head_update: [0; 2],
            idle_head_updates: [0; 2],
            destroy_blocks_tick: 0,
            age: 0,
            see_time: 0,
            attack_time: -1,
            y_body_rot,
            last_hurt_by: None,
            handled_hurt: 0,
            stroll: None,
            bar,
            bar_players: Vec::new(),
            bar_progress: 1.0,
            sent_progress: -1.0,
        }
    }

    /// `readAdditionalSaveData`: only `Invul` is read.
    pub(in crate::game) fn load(common: &EntityCommon, bar: Uuid, y_body_rot: f32) -> Self {
        let mut w = Self::new(bar, y_body_rot);
        if let Some(Tag::Int(v)) = common.extra.get("Invul") {
            w.invul = *v;
        }
        w
    }

    /// `addAdditionalSaveData`.
    pub(in crate::game) fn store(&self, common: &mut EntityCommon) {
        common.extra.insert("Invul", self.invul);
    }

    /// `makeInvulnerable`'s charge-up share of the bar: `1 - invul / 220`.
    pub(in crate::game) fn charge_progress(invul: i32) -> f32 {
        1.0 - invul as f32 / CHARGE_TICKS as f32
    }
}

impl Game {
    fn wither(&self, id: i32) -> Option<&Wither> {
        self.mobs.get(&id)?.wither.as_deref()
    }

    fn wither_mut(&mut self, id: i32) -> Option<&mut Wither> {
        self.mobs.get_mut(&id)?.wither.as_deref_mut()
    }

    /// Whether the wither with entity id `id` is in its armor phase.
    pub(in crate::game) fn wither_powered(&self, id: i32) -> bool {
        self.mobs
            .get(&id)
            .is_some_and(|m| m.wither.is_some() && is_powered(m.health, m.attributes.health))
    }

    /// Whether the wither with this id is a wither (any state).
    pub(in crate::game) fn is_wither(&self, id: i32) -> bool {
        self.wither(id).is_some()
    }

    /// The wither and skull operations of the Bukkit bridge (`CoreApi::ext_op`): `wither_get id invul`,
    /// `wither_get id target head` (entity id, 0 for none), `wither_set id invul ticks`,
    /// `wither_set id target head entity-id` (0 clears) and `skull_get id` / `skull_set id 0|1`
    /// (`WitherSkull.isCharged`). `None` is the failure answer.
    pub(in crate::game) fn wither_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        let num = |i: usize| a.get(i).and_then(|s| s.parse::<i32>().ok());
        let id = num(0)?;
        let key = a.get(1).map(String::as_str).unwrap_or("");
        match (op, key) {
            ("wither_get", "invul") => Some(vec![self.wither(id)?.invul.to_string()]),
            ("wither_get", "target") => {
                let head = usize::try_from(num(2)?).ok().filter(|h| *h < 3)?;
                Some(vec![self.wither(id)?.targets[head].to_string()])
            }
            ("wither_set", "invul") => {
                let ticks = num(2)?.clamp(0, i32::MAX);
                let w = self.wither_mut(id)?;
                w.invul = ticks;
                // The boss bar shows how far the charge has come (the tick keeps it up to date, then
                // goes back to the health).
                if ticks > 0 {
                    w.bar_progress = Wither::charge_progress(ticks);
                }
                Some(Vec::new())
            }
            ("wither_set", "target") => {
                let head = usize::try_from(num(2)?).ok().filter(|h| *h < 3)?;
                let target = num(3)?;
                if target != 0 && !self.living_by_id(target).is_some_and(|l| l.alive) {
                    return None;
                }
                self.wither_mut(id)?.targets[head] = target;
                Some(Vec::new())
            }
            ("skull_get", _) => {
                let p = self.projectiles.get(&id)?;
                matches!(p.kind, ProjectileKind::WitherSkull | ProjectileKind::DangerousWitherSkull)
                    .then(|| vec![u8::from(p.kind == ProjectileKind::DangerousWitherSkull).to_string()])
            }
            ("skull_set", _) => {
                let dangerous = num(1)? != 0;
                let p = self.projectiles.get_mut(&id)?;
                if !matches!(p.kind, ProjectileKind::WitherSkull | ProjectileKind::DangerousWitherSkull) {
                    return None;
                }
                let kind = if dangerous { ProjectileKind::DangerousWitherSkull } else { ProjectileKind::WitherSkull };
                if p.kind != kind {
                    p.kind = kind;
                    // The blue flag is sent with the spawn: viewers get the skull spawned again.
                    for observer in &mut self.players {
                        if observer.visible.remove(&id) {
                            observer.send(ViewUpdate::EntityDespawn(vec![id]));
                        }
                    }
                }
                Some(Vec::new())
            }
            _ => None,
        }
    }

    // ---- summoning ----

    fn cell_of(&self, pos: BlockPos) -> Option<Cell> {
        let state = self.block_at(pos)?;
        Some(if state.is_air() {
            Cell::Air
        } else if tags::block_has_tag(state, "minecraft:wither_summon_base_blocks") {
            Cell::Base
        } else if blocks::name(state).is_some_and(|n| SKULL_NAMES.contains(&n)) {
            Cell::Skull
        } else {
            Cell::Other
        })
    }

    /// `WitherSkullBlock.checkSpawn` after a wither skeleton skull was placed at `pos`. True when
    /// a wither was built.
    pub(in crate::game) fn try_build_wither(&mut self, pos: BlockPos) -> bool {
        if self.cell_of(pos) != Some(Cell::Skull)
            || pos.y < self.dim.min_y()
            || self.world.difficulty == Difficulty::Peaceful
        {
            return false;
        }
        let Some(found) = find_pattern(pos, &|p| self.cell_of(p).unwrap_or(Cell::Other)) else {
            return false;
        };
        let Some(kind) = entities::id(NAME) else {
            return false;
        };
        let base = found.block(1, 2, 0);
        let position = Position {
            x: f64::from(base.x) + 0.5,
            y: f64::from(base.y) + 0.55,
            z: f64::from(base.z) + 0.5,
        };
        // `addFreshEntity(wither, SpawnReason.BUILD_WITHER)`: a plugin that cancels the spawn keeps the T.
        self.spawn_reason = Some("BUILD_WITHER");
        let spawned = self.spawn_mob(kind, position);
        self.spawn_reason = None;
        let Some(id) = spawned else {
            return false;
        };
        let yaw = found.yaw();
        {
            let m = self.mobs.get_mut(&id).expect("spawned");
            m.rotation.yaw = yaw;
            m.rotation.pitch = 0.0;
            m.persistence_required = true;
            // `makeInvulnerable`.
            m.health = m.attributes.health / 3.0;
            if let Some(w) = m.wither.as_deref_mut() {
                w.y_body_rot = yaw;
                w.invul = CHARGE_TICKS;
                w.bar_progress = 0.0;
            }
        }
        // `CarvedPumpkinBlock.clearPatternBlocks`.
        let air = blocks::default_state("minecraft:air").expect("air");
        let cells = found.cells();
        let old: Vec<_> = cells.iter().map(|c| self.block_at(*c)).collect();
        let changes: Vec<_> = cells.iter().map(|c| (*c, air)).collect();
        self.apply_block_changes(&changes, crate::game::blocks::ContainerFate::Drop);
        for (cell, was) in cells.iter().zip(old) {
            if let Some(was) = was.filter(|s| !s.is_air()) {
                self.send_level_event(2001, *cell, was.0 as i32);
            }
        }
        // `CriteriaTriggers.SUMMONED_ENTITY` for every player within 50 blocks of its box.
        if let Some(facts) = self.mob_facts(id) {
            let body = self.mobs[&id].bbox().inflate(50.0, 50.0, 50.0);
            let near: Vec<usize> = (0..self.players.len())
                .filter(|&n| {
                    let p = &self.players[n];
                    p.dim == self.dim && body.intersects(&crate::game::items::player_box(p))
                })
                .collect();
            for n in near {
                self.fire_trigger(
                    n,
                    "summoned_entity",
                    &crate::game::triggers::Ctx {
                        entities: vec![("entity", facts.clone())],
                        ..Default::default()
                    },
                );
            }
        }
        true
    }

    // ---- who is there ----

    fn living_by_id(&self, id: i32) -> Option<Living> {
        if let Some((i, p)) = self
            .players
            .iter()
            .enumerate()
            .find(|(_, p)| p.entity_id == id && p.here && p.loaded && !p.closing)
        {
            return Some(Living {
                id,
                uuid: p.profile.uuid,
                position: p.position,
                eye_y: p.position.y + eye_height(p.sneaking),
                alive: !p.dead,
                attackable: !p.dead && matches!(p.game_mode, GameMode::Survival | GameMode::Adventure),
                player: Some(i),
            });
        }
        let m = self.mobs.get(&id)?;
        Some(Living {
            id,
            uuid: m.uuid,
            position: m.position,
            eye_y: m.position.y + m.height * 0.85,
            alive: m.alive(),
            attackable: m.alive() && m.dragon.is_none(),
            player: None,
        })
    }

    fn living_by_uuid(&self, uuid: Uuid) -> Option<Living> {
        let id = self
            .players
            .iter()
            .find(|p| p.profile.uuid == uuid)
            .map(|p| p.entity_id)
            .or_else(|| self.mobs.iter().find(|(_, m)| m.uuid == uuid).map(|(&id, _)| id))?;
        self.living_by_id(id)
    }

    /// The living things the wither may attack, in entity id order: the players in survival or
    /// adventure and the mobs that are not `#wither_friends` (the undead).
    fn wither_victims(&self, id: i32) -> Vec<Living> {
        let mut ids: Vec<i32> = self
            .players
            .iter()
            .map(|p| p.entity_id)
            .chain(
                self.mobs
                    .iter()
                    .filter(|(other, m)| **other != id && !is_undead(m.name))
                    .map(|(&other, _)| other),
            )
            .collect();
        ids.sort_unstable();
        ids.into_iter()
            .filter_map(|n| self.living_by_id(n))
            .filter(|l| l.attackable)
            .collect()
    }

    fn wither_eye(&self, id: i32) -> [f64; 3] {
        let m = &self.mobs[&id];
        [m.position.x, m.position.y + eye_offset(), m.position.z]
    }

    fn wither_sees(&self, id: i32, target: &Living) -> bool {
        self.clear_line(self.wither_eye(id), [target.position.x, target.eye_y, target.position.z])
    }

    // ---- the tick ----

    /// One tick of a live wither: `aiStep` (hover), the goals, `customServerAiStep`, movement and
    /// the head rotations, in the order of `LivingEntity.aiStep`.
    pub(in crate::game) fn tick_wither(&mut self, id: i32) {
        let Some(w) = self.wither_mut(id) else {
            return;
        };
        w.age += 1;
        self.wither_hover(id);
        let wanted = self.wither_goals(id);
        self.wither_custom_step(id);
        if !self.mobs.get(&id).is_some_and(|m| m.alive()) {
            return;
        }
        self.wither_move(id, wanted);
        self.wither_heads(id);
        self.wither_flush_bar(id);
    }

    /// The first half of `WitherBoss.aiStep`.
    fn wither_hover(&mut self, id: i32) {
        let (velocity, at, powered, head) = {
            let m = &self.mobs[&id];
            (
                [m.velocity.x, m.velocity.y, m.velocity.z],
                [m.position.x, m.position.y, m.position.z],
                is_powered(m.health, m.attributes.health),
                m.wither.as_ref().map_or(0, |w| w.targets[0]),
            )
        };
        let target = (head > 0)
            .then(|| self.living_by_id(head))
            .flatten()
            .map(|l| [l.position.x, l.position.y, l.position.z]);
        let delta = hover_velocity(velocity, at, target, powered);
        let m = self.mobs.get_mut(&id).unwrap();
        m.velocity.x = delta[0];
        m.velocity.y = delta[1];
        m.velocity.z = delta[2];
        if delta[0] * delta[0] + delta[2] * delta[2] > 0.05 {
            m.rotation.yaw = ((delta[2].atan2(delta[0]) as f32) * (180.0 / std::f32::consts::PI)) - 90.0;
        }
    }

    /// Target selection (`HurtByTargetGoal`, `NearestAttackableTargetGoal`) and the goals
    /// (`WitherDoNothingGoal`, `RangedAttackGoal`, the stroll). Returns where the navigation
    /// wants to go this tick.
    fn wither_goals(&mut self, id: i32) -> Option<[f64; 3]> {
        let (age, invul) = {
            let w = self.wither(id)?;
            (w.age, w.invul)
        };
        if invul > 0 {
            // `WitherDoNothingGoal` holds the move, jump and look flags: the ranged attack stops.
            let w = self.wither_mut(id)?;
            w.see_time = 0;
            w.attack_time = -1;
            w.stroll = None;
            return None;
        }
        // `Mob.serverAiStep`: the selectors start goals on every other tick.
        let full = age <= 1 || (i64::from(age) + i64::from(id)) % 2 == 0;
        let position = self.mobs[&id].position;
        self.drop_dead_target(id);
        // The target stays while it can be attacked and is within the follow range
        // (`TargetGoal.canContinueToUse`).
        if let Some(t) = self.mob_target(id) {
            let keep = self
                .living_by_uuid(t)
                .is_some_and(|l| l.attackable && dist2(position, l.position) <= FOLLOW_RANGE * FOLLOW_RANGE);
            if !keep {
                self.retarget(id, None, "forgot_target");
            }
        }
        if full {
            // `HurtByTargetGoal` (priority 1).
            let hurt = self.wither(id).and_then(|w| w.last_hurt_by.filter(|(_, at)| *at > w.handled_hurt));
            if let Some((who, at)) = hurt {
                if let Some(w) = self.wither_mut(id) {
                    w.handled_hurt = at;
                }
                if let Some(l) = self.living_by_uuid(who).filter(|l| l.attackable) {
                    self.retarget(id, Some(l.uuid), "target_attacked_entity");
                }
            }
            // `NearestAttackableTargetGoal<LivingEntity>` (priority 2, every update).
            if self.mob_target(id).is_none() {
                let nearest = self
                    .wither_victims(id)
                    .into_iter()
                    .map(|l| (dist2(position, l.position), l))
                    .filter(|(d, _)| *d <= FOLLOW_RANGE * FOLLOW_RANGE)
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((_, l)) = nearest {
                    let reason = if l.player.is_some() { "closest_player" } else { "closest_entity" };
                    self.retarget(id, Some(l.uuid), reason);
                }
            }
        }
        let target = self.mob_target(id).and_then(|t| self.living_by_uuid(t)).filter(|l| l.alive);
        let Some(t) = target else {
            let w = self.wither_mut(id)?;
            w.see_time = 0;
            w.attack_time = -1;
            return self.wither_stroll(id, full);
        };
        // `RangedAttackGoal.tick`.
        let d2 = dist2(position, t.position);
        let sees = self.wither_sees(id, &t);
        let attack_now = {
            let w = self.wither_mut(id)?;
            w.stroll = None;
            w.see_time = if sees { w.see_time + 1 } else { 0 };
            w.attack_time -= 1;
            if w.attack_time == 0 {
                if sees {
                    w.attack_time = ATTACK_INTERVAL;
                    true
                } else {
                    false
                }
            } else {
                if w.attack_time < 0 {
                    w.attack_time = ATTACK_INTERVAL;
                }
                false
            }
        };
        if attack_now {
            self.wither_shoot_at(id, 0, &t);
        }
        let see_time = self.wither(id)?.see_time;
        if d2 <= ATTACK_RADIUS * ATTACK_RADIUS && see_time >= 5 {
            None
        } else {
            Some([t.position.x, t.position.y, t.position.z])
        }
    }

    /// `WaterAvoidingRandomFlyingGoal` (simplified): one in 120 updates it picks a point within
    /// 8 blocks and flies there.
    fn wither_stroll(&mut self, id: i32, full: bool) -> Option<[f64; 3]> {
        let position = self.mobs[&id].position;
        let current = self.wither(id)?.stroll;
        if let Some((to, since)) = current {
            let reached = dist2(position, Position { x: to[0], y: to[1], z: to[2] }) < 1.0;
            if reached || since > 200 {
                self.wither_mut(id)?.stroll = None;
                return None;
            }
            self.wither_mut(id)?.stroll = Some((to, since + 1));
            return Some(to);
        }
        if !full || self.rng.below(120) != 0 {
            return None;
        }
        let to = [
            position.x + self.rng.range(-8.0, 8.0),
            position.y + self.rng.range(-3.0, 4.0),
            position.z + self.rng.range(-8.0, 8.0),
        ];
        self.wither_mut(id)?.stroll = Some((to, 0));
        Some(to)
    }

    /// `performRangedAttack(head, target)`: aims at the middle of the target's body.
    fn wither_shoot_at(&mut self, id: i32, head: usize, target: &Living) {
        let height = target.eye_y - target.position.y;
        let dangerous = head == 0 && self.rng.next_f32() < 0.001_f32;
        let aim = [target.position.x, target.position.y + height * 0.5, target.position.z];
        self.wither_shoot(id, head, aim, dangerous);
    }

    /// `performRangedAttack(head, x, y, z, dangerous)`: level event 1024 and a skull from the head.
    fn wither_shoot(&mut self, id: i32, head: usize, aim: [f64; 3], dangerous: bool) {
        let (at, body, cell) = {
            let m = &self.mobs[&id];
            let w = m.wither.as_ref().expect("a wither");
            (
                [m.position.x, m.position.y, m.position.z],
                w.y_body_rot,
                BlockPos::new(m.position.x.floor() as i32, m.position.y.floor() as i32, m.position.z.floor() as i32),
            )
        };
        let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.0;
        self.emit_sound(
            "minecraft:entity.wither.shoot",
            Position {
                x: f64::from(cell.x) + 0.5,
                y: f64::from(cell.y) + 0.5,
                z: f64::from(cell.z) + 0.5,
            },
            2.0,
            pitch,
        );
        let head_at = head_position(at, body, head);
        let direction = [aim[0] - head_at[0], aim[1] - head_at[1], aim[2] - head_at[2]];
        let kind = if dangerous { ProjectileKind::DangerousWitherSkull } else { ProjectileKind::WitherSkull };
        self.launch_fireball(
            kind,
            id,
            Position { x: head_at[0], y: head_at[1], z: head_at[2] },
            direction,
            0,
        );
    }

    /// `WitherBoss.customServerAiStep`.
    fn wither_custom_step(&mut self, id: i32) {
        let Some((invul, age)) = self.wither(id).map(|w| (w.invul, w.age)) else {
            return;
        };
        if invul > 0 {
            let new_count = invul - 1;
            if let Some(w) = self.wither_mut(id) {
                w.bar_progress = Wither::charge_progress(new_count);
            }
            if new_count <= 0 {
                let eye = self.wither_eye(id);
                let griefing = self.rule(Rule::MobGriefing);
                self.explode(Spec {
                    center: eye,
                    radius: 7.0,
                    fire: false,
                    interaction: if griefing {
                        self.destroy_interaction(Rule::MobExplosionDropDecay)
                    } else {
                        Interaction::Keep
                    },
                    source: Source { mob: Some(id), entity: true },
                });
                // `globalLevelEvent(1023)`: the spawn sound.
                let at = self.mobs.get(&id).map(|m| m.position);
                if let Some(at) = at
                    && !self.global_sound("minecraft:entity.wither.spawn", at, 1.0)
                {
                    self.world_sound("minecraft:entity.wither.spawn", at, 1.0, 1.0);
                }
            }
            if let Some(w) = self.wither_mut(id) {
                w.invul = new_count;
            }
            if age % 10 == 0 {
                self.mob_heal(id, 10.0);
            }
            return;
        }
        self.wither_heads_ai(id, age);
        // `setAlternativeTarget(0, getTarget())`.
        let head = self
            .mob_target(id)
            .and_then(|t| self.living_by_uuid(t))
            .map_or(0, |l| l.id);
        if let Some(w) = self.wither_mut(id) {
            w.targets[0] = head;
        }
        self.wither_break_blocks(id);
        if age % 20 == 0 {
            self.mob_heal(id, 1.0);
        }
        if let Some(m) = self.mobs.get(&id) {
            let progress = (m.health / m.attributes.health).clamp(0.0, 1.0);
            if let Some(w) = self.wither_mut(id) {
                w.bar_progress = progress;
            }
        }
    }

    /// The side heads' own targets and attacks (`for (int i = 1; i < 3; i++)`).
    fn wither_heads_ai(&mut self, id: i32, age: u32) {
        let difficulty = self.world.difficulty;
        for i in 1..3usize {
            let due = self.wither(id).is_some_and(|w| age >= w.next_head_update[i - 1]);
            if !due {
                continue;
            }
            let delay = self.rng.below(10);
            let (position, idle) = {
                let m = &self.mobs[&id];
                let w = m.wither.as_ref().unwrap();
                (m.position, w.idle_head_updates[i - 1])
            };
            if let Some(w) = self.wither_mut(id) {
                w.next_head_update[i - 1] = age + 10 + delay;
            }
            if matches!(difficulty, Difficulty::Normal | Difficulty::Hard) {
                if let Some(w) = self.wither_mut(id) {
                    w.idle_head_updates[i - 1] += 1;
                }
                if idle > 15 {
                    let aim = [
                        self.rng.range(position.x - 10.0, position.x + 10.0),
                        self.rng.range(position.y - 5.0, position.y + 5.0),
                        self.rng.range(position.z - 10.0, position.z + 10.0),
                    ];
                    self.wither_shoot(id, i + 1, aim, true);
                    if let Some(w) = self.wither_mut(id) {
                        w.idle_head_updates[i - 1] = 0;
                    }
                }
            }
            let head_target = self.wither(id).map_or(0, |w| w.targets[i]);
            if head_target > 0 {
                let current = self.living_by_id(head_target).filter(|l| l.attackable);
                let ok = current.filter(|l| dist2(position, l.position) <= 900.0 && self.wither_sees(id, l));
                if let Some(l) = ok {
                    self.wither_shoot_at(id, i + 1, &l);
                    let extra = self.rng.below(20);
                    if let Some(w) = self.wither_mut(id) {
                        w.next_head_update[i - 1] = age + 40 + extra;
                        w.idle_head_updates[i - 1] = 0;
                    }
                } else if let Some(w) = self.wither_mut(id) {
                    w.targets[i] = 0;
                }
            } else {
                let near = self.wither_near_victims(id);
                if !near.is_empty() {
                    let pick = near[self.rng.below(near.len() as u32) as usize];
                    if let Some(w) = self.wither_mut(id) {
                        w.targets[i] = pick.id;
                    }
                }
            }
        }
    }

    /// `level.getNearbyEntities(LivingEntity, TARGETING_CONDITIONS, this, box.inflate(20, 8, 20))`:
    /// attackable things within 20 blocks that it can see.
    fn wither_near_victims(&self, id: i32) -> Vec<Living> {
        let body = self.mobs[&id].bbox().inflate(20.0, 8.0, 20.0);
        let position = self.mobs[&id].position;
        self.wither_victims(id)
            .into_iter()
            .filter(|l| {
                (body.min[0]..=body.max[0]).contains(&l.position.x)
                    && (body.min[1]..=body.max[1]).contains(&l.position.y)
                    && (body.min[2]..=body.max[2]).contains(&l.position.z)
                    && dist2(position, l.position) <= HEAD_RANGE * HEAD_RANGE
                    && self.wither_sees(id, l)
            })
            .collect()
    }

    /// The `destroyBlocksTick` part of `customServerAiStep`.
    fn wither_break_blocks(&mut self, id: i32) {
        let Some(w) = self.wither_mut(id) else {
            return;
        };
        if w.destroy_blocks_tick <= 0 {
            return;
        }
        w.destroy_blocks_tick -= 1;
        if w.destroy_blocks_tick != 0 || !self.rule(Rule::MobGriefing) {
            return;
        }
        let (position, width, height) = {
            let m = &self.mobs[&id];
            (m.position, m.width as f32, m.height as f32)
        };
        let reach = (width / 2.0 + 1.0).floor() as i32;
        let up = height.floor() as i32;
        let (bx, by, bz) = (
            position.x.floor() as i32,
            position.y.floor() as i32,
            position.z.floor() as i32,
        );
        let mut destroyed = false;
        for z in bz - reach..=bz + reach {
            for y in by..=by + up {
                for x in bx - reach..=bx + reach {
                    let pos = BlockPos::new(x, y, z);
                    if self.block_at(pos).is_some_and(can_destroy) {
                        destroyed = self.destroy_block_dropping(pos) || destroyed;
                    }
                }
            }
        }
        if destroyed {
            // Level event 1022.
            self.emit_sound(
                "minecraft:entity.wither.break_block",
                Position {
                    x: f64::from(bx) + 0.5,
                    y: f64::from(by) + 0.5,
                    z: f64::from(bz) + 0.5,
                },
                1.0,
                1.0,
            );
        }
    }

    /// `FlyingMoveControl.tick` and `LivingEntity.travel`: gravity unless it is flying to
    /// `wanted`; the speed is its 0.6 flying speed.
    fn wither_move(&mut self, id: i32, wanted: Option<[f64; 3]>) {
        let (body, velocity, at, on_ground, mut yaw) = {
            let m = &self.mobs[&id];
            (m.bbox(), m.velocity, m.position, m.on_ground, m.rotation.yaw)
        };
        let speed = 0.6_f32;
        let (mut yya, mut zza, mut no_gravity) = (0.0_f32, 0.0_f32, false);
        if let Some(w) = wanted {
            no_gravity = true;
            let (xd, yd, zd) = (w[0] - at.x, w[1] - at.y, w[2] - at.z);
            if xd * xd + yd * yd + zd * zd >= f64::from(2.500_000_3e-7_f32) {
                let wanted_yaw = (zd.atan2(xd) as f32) * (180.0 / std::f32::consts::PI) - 90.0;
                yaw = rotlerp(yaw, wanted_yaw, 90.0);
                zza = speed;
                let sd = (xd * xd + zd * zd).sqrt();
                if yd.abs() > f64::from(1.0e-5_f32) || sd.abs() > f64::from(1.0e-5_f32) {
                    yya = if yd > 0.0 { speed } else { -speed };
                }
            }
        }
        // `LivingEntity.aiStep`: the forward input is damped by 0.98.
        zza *= 0.98;
        // `moveRelative`: 0.6 on the ground, 0.02 in the air (`getFlyingSpeed`).
        let accel = if on_ground { 0.6_f32 } else { 0.02 };
        let input = [0.0_f64, f64::from(yya), f64::from(zza)];
        let length2 = input[0] * input[0] + input[1] * input[1] + input[2] * input[2];
        let mut motion = [velocity.x, velocity.y, velocity.z];
        if length2 >= 1.0e-7 {
            let scale = if length2 > 1.0 { 1.0 / length2.sqrt() } else { 1.0 } * f64::from(accel);
            let v = [input[0] * scale, input[1] * scale, input[2] * scale];
            let angle = yaw * (std::f32::consts::PI / 180.0);
            let (sin, cos) = (f64::from(angle.sin()), f64::from(angle.cos()));
            motion[0] += v[0] * cos - v[2] * sin;
            motion[1] += v[1];
            motion[2] += v[2] * cos + v[0] * sin;
        }
        self.mobs.get_mut(&id).unwrap().rotation.yaw = yaw;
        let blocked = self.move_with_collision(id, body, motion, false);
        for axis in 0..3 {
            if blocked[axis] {
                motion[axis] = 0.0;
            }
        }
        let friction = if on_ground { 0.6 } else { 1.0 } * f64::from(0.91_f32);
        let mut y = motion[1];
        if !no_gravity {
            y -= GRAVITY;
        }
        let m = self.mobs.get_mut(&id).unwrap();
        m.velocity.x = motion[0] * friction;
        m.velocity.y = y * f64::from(0.98_f32);
        m.velocity.z = motion[2] * friction;
        // `yBodyRot` follows the facing.
        if let Some(w) = m.wither.as_deref_mut() {
            w.y_body_rot += wrap_degrees(m.rotation.yaw - w.y_body_rot) * 0.3;
        }
    }

    /// The second half of `WitherBoss.aiStep`: the side heads turn towards their targets.
    fn wither_heads(&mut self, id: i32) {
        let (at, body, targets, x_rot, y_rot) = {
            let m = &self.mobs[&id];
            let w = m.wither.as_ref().unwrap();
            (
                [m.position.x, m.position.y, m.position.z],
                w.y_body_rot,
                w.targets,
                w.x_rot_heads,
                w.y_rot_heads,
            )
        };
        let (mut x_rot, mut y_rot) = (x_rot, y_rot);
        for i in 0..2 {
            let target = (targets[i + 1] > 0).then(|| self.living_by_id(targets[i + 1])).flatten();
            if let Some(t) = target {
                let head = head_position(at, body, i + 1);
                let (xd, yd, zd) = (t.position.x - head[0], t.eye_y - head[1], t.position.z - head[2]);
                let sd = (xd * xd + zd * zd).sqrt();
                let y_rot_d = (zd.atan2(xd) as f32) * 180.0 / std::f32::consts::PI - 90.0;
                let x_rot_d = -((yd.atan2(sd) as f32) * 180.0 / std::f32::consts::PI);
                x_rot[i] = rotlerp(x_rot[i], x_rot_d, 40.0);
                y_rot[i] = rotlerp(y_rot[i], y_rot_d, 10.0);
            } else {
                y_rot[i] = rotlerp(y_rot[i], body, 10.0);
            }
        }
        if let Some(w) = self.wither_mut(id) {
            w.x_rot_heads = x_rot;
            w.y_rot_heads = y_rot;
        }
    }

    // ---- damage ----

    /// What `WitherBoss.hurtServer` does before the damage: false when it takes none (the
    /// charge-up). Damage resets the block breaking countdown and rushes the idle heads.
    pub(in crate::game) fn wither_accepts_hurt(&mut self, id: i32) -> bool {
        let attacker = self
            .mob_attacker
            .or_else(|| self.adv_attacker.as_ref().map(|a| a.player));
        let now = self.ticks;
        let Some(w) = self.wither_mut(id) else {
            return true;
        };
        if w.invul > 0 {
            return false;
        }
        if w.destroy_blocks_tick <= 0 {
            w.destroy_blocks_tick = 20;
        }
        for idle in &mut w.idle_head_updates {
            *idle += 3;
        }
        if let Some(who) = attacker {
            w.last_hurt_by = Some((who, now));
        }
        true
    }

    /// Whether the wither with entity id `id` ignores a hit by a projectile or by `shooter`: the
    /// armor phase stops arrows, tridents and wind charges (`projectile`); anything that is
    /// `#wither_friends` or a wither does no harm.
    pub(in crate::game) fn wither_shrugs_off(&self, id: i32, projectile: bool, shooter: Option<Uuid>) -> bool {
        if !self.is_wither(id) {
            return false;
        }
        if projectile && self.wither_powered(id) {
            return true;
        }
        shooter
            .and_then(|u| self.mobs.values().find(|m| m.uuid == u))
            .is_some_and(|m| is_undead(m.name))
    }

    // ---- the skull ----

    /// `WitherSkull.onHitEntity` and `onHit` at `at`: the hit, the wither effect and the blast.
    pub(in crate::game) fn wither_skull_impact(
        &mut self,
        p: &Projectile,
        at: Position,
        who: Option<Result<usize, i32>>,
    ) {
        let dangerous = p.kind == ProjectileKind::DangerousWitherSkull;
        let owner_mob = self.mobs.contains_key(&p.owner).then_some(p.owner);
        let owner_living = owner_mob.is_some() || self.players.iter().any(|o| o.entity_id == p.owner);
        let shooter = self.owner_uuid(p.owner);
        let seconds = skull_wither_seconds(self.world.difficulty);
        let wither_effect = EffectInstance::new(effect_ids::WITHER, 20 * seconds, 1);
        match who {
            Some(Ok(i)) => {
                let (cause, damage) = if owner_living {
                    (DamageCause::Projectile { shooter }, SKULL_DAMAGE)
                } else {
                    (DamageCause::Magic, SKULL_MAGIC_DAMAGE)
                };
                let hurt = self.damage_player_from(i, cause, damage, Some(at), false);
                if hurt && self.players[i].dead
                    && let Some(o) = owner_mob
                {
                    self.mob_heal(o, SKULL_HEAL);
                }
                if hurt && seconds > 0 {
                    self.add_effect(Target::Player(i), wither_effect);
                }
            }
            Some(Err(mob_id)) => {
                // `source.getEntity() instanceof WitherBoss`: a wither shrugs off a wither's skull.
                let blocked = owner_mob.is_some_and(|o| self.is_wither(o)) && self.is_wither(mob_id);
                let damage = if owner_living { SKULL_DAMAGE } else { SKULL_MAGIC_DAMAGE };
                let hurt = !blocked && !self.wither_shrugs_off(mob_id, false, shooter) && self.hurt_mob_from(p.owner, mob_id, at, damage);
                if hurt && !self.mobs.get(&mob_id).is_some_and(|m| m.alive())
                    && let Some(o) = owner_mob
                {
                    self.mob_heal(o, SKULL_HEAL);
                }
                if hurt && seconds > 0 {
                    self.add_effect(Target::Mob(mob_id), wither_effect);
                }
            }
            None => {}
        }
        let griefing = self.rule(Rule::MobGriefing);
        self.blue_skull_blast = dangerous;
        self.explode(Spec {
            center: [at.x, at.y, at.z],
            radius: 1.0,
            fire: false,
            interaction: if griefing {
                self.destroy_interaction(Rule::MobExplosionDropDecay)
            } else {
                Interaction::Keep
            },
            source: Source { mob: owner_mob, entity: true },
        });
        self.blue_skull_blast = false;
    }

    // ---- death ----

    /// LivingEntity.getKillCredit prefers a recent player hit. On the
    /// lethal hit revenge has not been persisted yet; a later environmental
    /// death may still credit the most recent living attacker.
    pub(super) fn wither_kill_credit(&self, target: i32) -> bool {
        let victim = &self.mobs[&target];
        let recent = |tick| self.ticks.saturating_sub(tick) <= super::revenge::REVENGE_TICKS;
        if self.mob_attacker.is_some() || self.adv_attacker.is_some() || victim.beh.fauna.player_credit_at.is_some_and(recent) {
            return false;
        }
        if let Some((id, uuid)) = self.mob_world.hurt_by {
            return id != target && self.mobs.get(&id).is_some_and(|m| m.uuid == uuid && m.name == NAME);
        }
        victim.beh.fauna.revenge.is_some_and(|(uuid, tick)| {
            recent(tick) && self.mobs.values().any(|m| m.uuid == uuid && m.name == NAME && m.alive())
        })
    }

    /// LivingEntity.createWitherRose runs after ordinary loot, even when
    /// mob_drops is off. A non-replaceable cell, unsupported soil or a veto
    /// leaves one item instead. Recheck world state after the callback.
    pub(super) fn create_wither_rose(&mut self, target: i32, position: Position) {
        let pos = BlockPos::new(position.x.floor() as i32, position.y.floor() as i32, position.z.floor() as i32);
        let below = BlockPos::new(pos.x, pos.y.saturating_sub(1), pos.z);
        let can_place = |g: &Game| {
            g.rule(Rule::MobGriefing)
                && g.state_at(pos).is_some_and(|s| s.is_air())
                && g.state_at(below).is_some_and(|s| tags::block_has_tag(s, "minecraft:supports_wither_rose"))
        };
        if let Some(rose) = blocks::default_state("minecraft:wither_rose")
            && can_place(self)
            && self.entity_change_block_allowed(target, pos, rose)
            && can_place(self)
        {
            self.apply_block_changes(&[(pos, rose)], crate::game::blocks::ContainerFate::Drop);
            return;
        }
        if let Some(item) = items::id("minecraft:wither_rose") {
            let velocity = self.drop_velocity();
            self.spawn_item_raw(position, crate::session::ItemStack::new(item, 1), velocity, 0);
        }
    }

    /// `dropCustomDeathLoot`: a nether star that lasts 12000 ticks.
    pub(in crate::game) fn wither_drop_star(&mut self, id: i32, position: Position) {
        let Some(star) = items::id("minecraft:nether_star") else {
            return;
        };
        let stack = crate::session::ItemStack::new(star, 1);
        let velocity = crate::session::Velocity { x: 0.0, y: 0.2, z: 0.0 };
        if let Some(item) = self.drop_item_from(id, position, stack, velocity, 10)
            && let Some(e) = self.items.get_mut(&item)
        {
            // `setExtendedLifetime`: the age starts at -6000.
            e.age_bias = 6000;
        }
    }

    // ---- the boss bar ----

    /// `startSeenByPlayer` / `stopSeenByPlayer`: every player that sees the wither has its bar.
    fn wither_flush_bar(&mut self, id: i32) {
        let Some((bar, shown, progress, sent)) = self
            .wither(id)
            .map(|w| (w.bar, w.bar_players.clone(), w.bar_progress, w.sent_progress))
        else {
            return;
        };
        let watching: Vec<Uuid> = self
            .players
            .iter()
            .filter(|p| p.here && !p.closing && p.visible.contains(&id))
            .map(|p| p.profile.uuid)
            .collect();
        let mut now = Vec::new();
        for uuid in &shown {
            let Some(i) = self.player_index(*uuid) else {
                continue;
            };
            if !watching.contains(uuid) {
                self.players[i].send(ViewUpdate::BossBar { id: bar, entity_id: id, update: BossBarUpdate::Remove });
                continue;
            }
            if (progress - sent).abs() > f32::EPSILON {
                self.players[i].send(ViewUpdate::BossBar {
                    id: bar,
                    entity_id: id,
                    update: BossBarUpdate::Progress(progress),
                });
            }
            now.push(*uuid);
        }
        for uuid in watching {
            if shown.contains(&uuid) {
                continue;
            }
            if let Some(i) = self.player_index(uuid) {
                self.players[i].send(ViewUpdate::BossBar {
                    id: bar,
                    entity_id: id,
                    update: BossBarUpdate::Add {
                        name: "Wither".to_string(),
                        progress,
                        color: BossBarColor::Purple,
                        overlay: BossBarOverlay::Progress,
                        darken_screen: true,
                        play_music: false,
                        create_fog: false,
                    },
                });
                now.push(uuid);
            }
        }
        if let Some(w) = self.wither_mut(id) {
            w.bar_players = now;
            w.sent_progress = progress;
        }
    }

    /// The wither is gone: its bar goes with it.
    pub(in crate::game) fn wither_bar_clear(&mut self, id: i32) {
        let Some((bar, shown)) = self.wither(id).map(|w| (w.bar, w.bar_players.clone())) else {
            return;
        };
        for uuid in shown {
            if let Some(i) = self.player_index(uuid) {
                self.players[i].send(ViewUpdate::BossBar { id: bar, entity_id: id, update: BossBarUpdate::Remove });
            }
        }
        if let Some(w) = self.wither_mut(id) {
            w.bar_players.clear();
        }
    }
}
