//! Explosions (`ServerExplosion`, `ExplosionDamageCalculator`, `ServerLevel.explode`).
//!
//! 1. **Blocks**: 16 x 16 x 16 rays leave the centre through the faces of the cube; each ray
//!    starts with `radius * (0.7 + 0.6 * random)` power and loses `(resistance + 0.3) * 0.3`
//!    per 0.3-block step plus 0.225 for the step itself; a block is destroyed while power is
//!    left after paying for it ([`exploded_positions`], pure).
//! 2. **Entities** within `2 * radius` take `(p * p + p) / 2 * 7 * 2 * radius + 1` damage with
//!    `p = (1 - distance / (2 * radius)) * exposure` and are pushed away by `p` along the line
//!    from the centre to their eyes (their feet for TNT). The exposure is the share of a grid of
//!    points in the entity's box that sees the centre ([`Game::seen_percent`]).
//! 3. **Destroyed blocks** are removed in one cascade; each drops its loot (with the
//!    `survives_explosion` / `explosion_decay` conditions when the explosion decays drops)
//!    merged into stacks of at most 16 per block position; TNT blocks become primed TNT with a
//!    10 to 29 tick fuse instead of dropping.
//! 4. Fire explosions set a third of the cleared cells that stand on solid ground on fire.
//! 5. Every player within 64 blocks gets a [`ViewUpdate::Explosion`].
//!
//! Which rule applies comes from the `CoreConfig` flags `tnt_explodes` and `mob_griefing`
//! (the core has no game rules): TNT destroys blocks without decay, a mob explosion destroys
//! them with decay when mob griefing is on and leaves them alone otherwise.

use std::collections::BTreeSet;

use composter_data::blocks;
use composter_data::loot::{self, LootContext};
use composter_world::{BlockPos, BlockState, Difficulty};

use super::Game;
use super::blocks::ContainerFate;
use super::crystals::SIZE;
use super::phys::{Bx, ray_box, swept};
use crate::extension::{DamageCause, Event};
use crate::session::{GameMode, ItemStack, Position, Velocity, ViewUpdate};

/// `Explosion.BlockInteraction`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Interaction {
    Keep,
    Destroy,
    DestroyWithDecay,
    /// `TRIGGER_BLOCK`, the wind charge burst: nothing is hurt or destroyed, doors, buttons and
    /// the like are triggered and entities are pushed (`SimpleExplosionDamageCalculator` with
    /// no damage). A player's charge pushes 1.22 times as hard; a breeze's charge by 1.
    Trigger { player_charge: bool },
}

/// Who explodes: the entity that is excluded from the damage and named in loot conditions.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct Source {
    /// A mob (a creeper) that is excluded from damage and knockback.
    pub mob: Option<i32>,
    /// An entity caused the explosion (loot `this_entity`).
    pub entity: bool,
}

pub(super) struct Spec {
    pub center: [f64; 3],
    pub radius: f32,
    pub fire: bool,
    pub interaction: Interaction,
    pub source: Source,
}

impl Game {
    /// \Level.getDestroyType\: destroyed blocks drop with or without decay, by game rule.
    pub(super) fn destroy_interaction(
        &self,
        decay_rule: composter_world::gamerules::Rule,
    ) -> Interaction {
        if self.rule(decay_rule) {
            Interaction::DestroyWithDecay
        } else {
            Interaction::Destroy
        }
    }
}

/// Resistance of the cell for the ray: `None` outside the loaded world (the ray ends),
/// `Some(None)` for open air, `Some(Some(r))` for something with resistance `r`.
pub(super) type Resistance = Option<Option<f32>>;

/// `ServerExplosion.calculateExplodedPositions`. `random` yields floats in `[0, 1)`.
pub(super) fn exploded_positions(
    center: [f64; 3],
    radius: f32,
    random: &mut dyn FnMut() -> f32,
    resistance: &dyn Fn(BlockPos) -> Resistance,
) -> BTreeSet<BlockPos> {
    let mut blown = BTreeSet::new();
    for xx in 0..16 {
        for yy in 0..16 {
            for zz in 0..16 {
                if !(xx == 0 || xx == 15 || yy == 0 || yy == 15 || zz == 0 || zz == 15) {
                    continue;
                }
                let mut xd = f64::from(xx as f32 / 15.0 * 2.0 - 1.0);
                let mut yd = f64::from(yy as f32 / 15.0 * 2.0 - 1.0);
                let mut zd = f64::from(zz as f32 / 15.0 * 2.0 - 1.0);
                let d = (xd * xd + yd * yd + zd * zd).sqrt();
                xd /= d;
                yd /= d;
                zd /= d;
                let mut power = radius * (0.7 + random() * 0.6);
                let (mut xp, mut yp, mut zp) = (center[0], center[1], center[2]);
                while power > 0.0 {
                    let pos =
                        BlockPos::new(xp.floor() as i32, yp.floor() as i32, zp.floor() as i32);
                    let Some(here) = resistance(pos) else {
                        break;
                    };
                    if let Some(r) = here {
                        power -= (r + 0.3) * 0.3;
                    }
                    if power > 0.0 {
                        blown.insert(pos);
                    }
                    xp += xd * f64::from(0.3_f32);
                    yp += yd * f64::from(0.3_f32);
                    zp += zd * f64::from(0.3_f32);
                    power -= 0.225_000_01;
                }
            }
        }
    }
    blown
}

/// Everything about an entity the explosion needs, gathered before anything changes.
struct Target {
    kind: TargetKind,
    /// Feet position.
    feet: Position,
    /// Where the push direction points to: the eyes (the feet for TNT).
    origin: Position,
    bx: Bx,
}

#[derive(Clone, Copy)]
enum TargetKind {
    Player(usize),
    Mob(i32),
    Item(i32),
    Tnt(i32),
    /// An end crystal: it only vanishes.
    Crystal(i32),
    /// An item frame or painting: it breaks and drops.
    Hanging(i32),
    /// One part of the dragon (id, part).
    DragonPart(i32, usize),
}

impl Game {
    /// The cost of a ray crossing `pos`.
    fn explosion_resistance_at(&self, pos: BlockPos) -> Resistance {
        if !self.in_world_height(pos) {
            return None;
        }
        let state = self.block_at(pos)?;
        let fluid = blocks::fluid(state);
        if state.is_air() && fluid.is_none() {
            return Some(None);
        }
        let block = blocks::explosion_resistance(state);
        // Water and lava both resist with 100.
        let resistance = if fluid.is_some() {
            block.max(100.0)
        } else {
            block
        };
        // `WitherSkull.getBlockExplosionResistance`: a blue skull's blast breaks through.
        Some(Some(super::mobs::wither::skull_block_resistance(
            self.blue_skull_blast,
            super::mobs::wither::can_destroy(state),
            resistance,
        )))
    }

    /// `ServerExplosion.getSeenPercent`: the fraction of the box's sample points that see
    /// `center` without a collision shape in between.
    pub(super) fn seen_percent(&self, center: [f64; 3], bx: &Bx) -> f32 {
        let size = [
            bx.max[0] - bx.min[0],
            bx.max[1] - bx.min[1],
            bx.max[2] - bx.min[2],
        ];
        let step = [
            1.0 / (size[0] * 2.0 + 1.0),
            1.0 / (size[1] * 2.0 + 1.0),
            1.0 / (size[2] * 2.0 + 1.0),
        ];
        let x_offset = (1.0 - (1.0 / step[0]).floor() * step[0]) / 2.0;
        let z_offset = (1.0 - (1.0 / step[2]).floor() * step[2]) / 2.0;
        let hull = swept(
            bx,
            [
                center[0] - bx.min[0],
                center[1] - bx.min[1],
                center[2] - bx.min[2],
            ],
        );
        let mut obstacles = Vec::new();
        self.gather_collision(&hull, None, &mut obstacles);
        let (mut hits, mut count) = (0u32, 0u32);
        let lerp = |t: f64, a: f64, b: f64| a + t * (b - a);
        let mut xx = 0.0;
        while xx <= 1.0 {
            let mut yy = 0.0;
            while yy <= 1.0 {
                let mut zz = 0.0;
                while zz <= 1.0 {
                    let from = [
                        lerp(xx, bx.min[0], bx.max[0]) + x_offset,
                        lerp(yy, bx.min[1], bx.max[1]),
                        lerp(zz, bx.min[2], bx.max[2]) + z_offset,
                    ];
                    let movement = [
                        center[0] - from[0],
                        center[1] - from[1],
                        center[2] - from[2],
                    ];
                    let blocked = obstacles
                        .iter()
                        .any(|shape| ray_box(from, movement, shape).is_some());
                    if !blocked {
                        hits += 1;
                    }
                    count += 1;
                    zz += step[2];
                }
                yy += step[1];
            }
            xx += step[0];
        }
        if count == 0 {
            0.0
        } else {
            hits as f32 / count as f32
        }
    }

    /// Runs one explosion. Returns the number of blocks it destroyed.
    pub(super) fn explode(&mut self, spec: Spec) -> usize {
        let Spec {
            center,
            radius,
            fire,
            interaction,
            source,
        } = spec;
        let mut rng = std::mem::replace(&mut self.rng, super::rng::Rng::new(0));
        let mut random = || rng.next_f32();
        let trigger = matches!(interaction, Interaction::Trigger { .. });
        let blown = exploded_positions(center, radius, &mut random, &|pos| {
            if trigger {
                self.wind_resistance_at(pos)
            } else {
                self.explosion_resistance_at(pos)
            }
        });
        self.rng = rng;
        let mut blown: Vec<BlockPos> = blown.into_iter().collect();
        // `Util.shuffle`: the order decides the order of the loot's random draws.
        for n in (1..blown.len()).rev() {
            let k = self.rng.below(n as u32 + 1) as usize;
            blown.swap(n, k);
        }
        let mut event = Event::Explosion {
            entity: source.mob,
            entity_source: source.entity,
            center: Position {
                x: center[0],
                y: center[1],
                z: center[2],
            },
            radius,
            fire,
            blocks: blown.clone(),
            cancelled: false,
            blocks_cancelled: false,
        };
        self.fire(&mut event);
        let mut keep_blocks = false;
        if let Event::Explosion {
            blocks,
            cancelled,
            blocks_cancelled,
            ..
        } = event
        {
            if cancelled {
                return 0;
            }
            blown.retain(|p| blocks.contains(p));
            keep_blocks = blocks_cancelled;
        }
        if keep_blocks {
            blown.clear();
        }
        let hit_players = self.hurt_entities_by_explosion(center, radius, source, interaction);
        if let Interaction::Trigger { player_charge } = interaction {
            self.trigger_blocks(&blown, player_charge, source);
        } else if interaction != Interaction::Keep && !blown.is_empty() {
            self.destroy_blocks(center, radius, interaction, source, &blown);
        }
        if fire {
            self.explosion_fire(&blown);
        }
        // `Explosion.explode`: the `EXPLODE` game event.
        self.game_event(super::sculk::GameEvent::Explode, center, super::sculk::Source::none());
        // Every player within 64 blocks hears and sees it.
        let at = Position {
            x: center[0],
            y: center[1],
            z: center[2],
        };
        let small = radius < 2.0 || interaction == Interaction::Keep;
        for (i, p) in self.players.iter_mut().enumerate() {
            let d = (p.position.x - at.x).powi(2)
                + (p.position.y - at.y).powi(2)
                + (p.position.z - at.z).powi(2);
            if !p.here || p.closing || d >= 4096.0 {
                continue;
            }
            let knockback = hit_players.iter().find(|(n, _)| *n == i).map(|(_, v)| *v);
            p.send(ViewUpdate::Explosion {
                center: at,
                radius,
                block_count: if trigger { 0 } else { blown.len() as u32 },
                knockback,
                small,
                wind: trigger,
            });
        }
        blown.len()
    }

    /// `ServerExplosion.hurtEntities`. Returns the knockback of every pushed player.
    fn hurt_entities_by_explosion(
        &mut self,
        center: [f64; 3],
        radius: f32,
        source: Source,
        interaction: Interaction,
    ) -> Vec<(usize, Velocity)> {
        // `SimpleExplosionDamageCalculator(.., damagesEntities = false, knockback 1.22 | default)`.
        let wind = match interaction {
            Interaction::Trigger { player_charge } => Some(if player_charge { 1.22_f32 } else { 1.0 }),
            _ => None,
        };
        let mut hit_players = Vec::new();
        if radius < 1.0e-5 {
            return hit_players;
        }
        let double_radius = f64::from(radius * 2.0);
        let area = Bx {
            min: [
                (center[0] - double_radius - 1.0).floor(),
                (center[1] - double_radius - 1.0).floor(),
                (center[2] - double_radius - 1.0).floor(),
            ],
            max: [
                (center[0] + double_radius + 1.0).floor(),
                (center[1] + double_radius + 1.0).floor(),
                (center[2] + double_radius + 1.0).floor(),
            ],
        };
        let mut targets = Vec::new();
        for (i, p) in self.players.iter().enumerate() {
            if !p.here || p.closing || p.dead || p.game_mode == GameMode::Spectator {
                continue;
            }
            let eye = Position {
                y: p.position.y + super::mining::eye_height(p.sneaking),
                ..p.position
            };
            targets.push(Target {
                kind: TargetKind::Player(i),
                feet: p.position,
                origin: eye,
                bx: super::items::player_box(p),
            });
        }
        for (&id, crystal) in self.crystals.iter().filter(|_| wind.is_none()) {
            targets.push(Target {
                kind: TargetKind::Crystal(id),
                feet: crystal.position,
                origin: Position {
                    y: crystal.position.y + SIZE * 0.85,
                    ..crystal.position
                },
                bx: crystal.bbox(),
            });
        }
        // ServerExplosion.shouldAffectBlocklikeEntities is evaluated before
        // both damage and knockback. KEEP alone is not sufficient: with
        // mob_griefing on it still affects these entities. Wind never does.
        let grief = self.rule(composter_world::gamerules::Rule::MobGriefing);
        let affect_blocklike = wind.is_none()
            && (grief || matches!(interaction, Interaction::Destroy | Interaction::DestroyWithDecay));
        // ItemEntity / ArmorStand / BlockAttachedEntity also have a separate
        // hurtServer guard. The source may have been removed before explode.
        let damage_blocklike = grief || source.mob.is_none();
        for (&id, hanging) in self.hangings.iter().filter(|_| affect_blocklike) {
            let at = hanging.centre();
            targets.push(Target {
                kind: TargetKind::Hanging(id),
                feet: at,
                origin: at,
                bx: hanging.bbox(),
            });
        }
        for (&id, mob) in &self.mobs {
            // The dragon is hit part by part (every part is an entity of its own in vanilla).
            if let Some(d) = &mob.dragon
                && mob.alive()
            {
                if wind.is_some() {
                    continue;
                }
                for part in 0..super::mobs::dragon::PART_COUNT {
                    let bx = d.part_box(part);
                    let feet = Position {
                        x: d.parts[part][0],
                        y: d.parts[part][1],
                        z: d.parts[part][2],
                    };
                    targets.push(Target {
                        kind: TargetKind::DragonPart(id, part),
                        feet,
                        origin: Position {
                            y: feet.y + (bx.max[1] - bx.min[1]) * 0.85,
                            ..feet
                        },
                        bx,
                    });
                }
                continue;
            }
            if mob.alive() && Some(id) != source.mob {
                let eye = Position {
                    y: mob.position.y + (mob.bbox().max[1] - mob.position.y) * 0.85,
                    ..mob.position
                };
                targets.push(Target {
                    kind: TargetKind::Mob(id),
                    feet: mob.position,
                    origin: eye,
                    bx: mob.bbox(),
                });
            }
        }
        for (&id, item) in self.items.iter().filter(|_| affect_blocklike) {
            let eye = Position {
                y: item.position.y + 0.25 * 0.85,
                ..item.position
            };
            targets.push(Target {
                kind: TargetKind::Item(id),
                feet: item.position,
                origin: eye,
                bx: item.bbox(),
            });
        }
        for (&id, tnt) in &self.tnts {
            targets.push(Target {
                kind: TargetKind::Tnt(id),
                feet: tnt.position,
                origin: tnt.position,
                bx: tnt.bbox(),
            });
        }
        let at = Position {
            x: center[0],
            y: center[1],
            z: center[2],
        };
        for target in targets {
            if !area.intersects(&target.bx) {
                continue;
            }
            let dist = ((target.feet.x - center[0]).powi(2)
                + (target.feet.y - center[1]).powi(2)
                + (target.feet.z - center[2]).powi(2))
            .sqrt()
                / double_radius;
            if dist > 1.0 {
                continue;
            }
            let mut direction = [
                target.origin.x - center[0],
                target.origin.y - center[1],
                target.origin.z - center[2],
            ];
            let length =
                (direction[0].powi(2) + direction[1].powi(2) + direction[2].powi(2)).sqrt();
            if length > 1.0e-5 {
                for c in &mut direction {
                    *c /= length;
                }
            } else {
                direction = [0.0; 3];
            }
            let exposure = f64::from(self.seen_percent(center, &target.bx));
            let mut power = (1.0 - dist) * exposure;
            let amount = ((power * power + power) / 2.0 * 7.0 * double_radius + 1.0) as f32;
            if let Some(multiplier) = wind {
                // `getKnockbackMultiplier`: zero for a player flying in creative mode.
                let flying = matches!(target.kind, TargetKind::Player(i)
                    if self.players[i].flying && self.players[i].game_mode == GameMode::Creative);
                power *= if flying { 0.0 } else { f64::from(multiplier) };
            }
            let push = Velocity {
                x: direction[0] * power,
                y: direction[1] * power,
                z: direction[2] * power,
            };
            match target.kind {
                TargetKind::Player(i) => {
                    if wind.is_none() {
                        let amount = self.scale_explosion_damage(amount);
                        self.damage_player(i, DamageCause::Explosion, amount);
                    }
                    if let Some(p) = self.players.get(i)
                        && !p.dead
                    {
                        hit_players.push((i, push));
                        // `ServerPlayer.onExplosionHit`.
                        let at = p.position;
                        self.players[i].adv_sync.explosion = Some((at, self.explosion_cause));
                    }
                }
                TargetKind::Mob(id) => {
                    if wind.is_none() && !self.cube_explosion_hit(id) {
                        // The causing mob (creeper, ghast, wither) is the attacker of the damage source.
                        match source.mob {
                            Some(cause) => self.hurt_mob_by(cause, id, at, amount),
                            None => self.hurt_mob(id, at, amount),
                        };
                    }
                    if let Some(mob) = self.mobs.get_mut(&id) {
                        mob.velocity.x += push.x;
                        mob.velocity.y += push.y;
                        mob.velocity.z += push.z;
                    }
                }
                TargetKind::Crystal(id) => {
                    self.hit_crystal(id, super::crystals::CrystalHit::Explosion);
                }
                TargetKind::Hanging(id) => {
                    // A nonzero push also detaches a BlockAttachedEntity, even
                    // when hurtServer refused damage. ArmorStand is not one.
                    let detach = power > 0.0
                        && direction != [0.0; 3]
                        && self.hangings.get(&id).is_some_and(|h| h.stand().is_none());
                    if damage_blocklike || detach {
                        self.hurt_hanging(id, super::hanging::HangingHit::Explosion);
                    }
                }
                TargetKind::DragonPart(id, part) => {
                    self.hurt_dragon(id, part, amount, super::mobs::dragon::HitSource::Explosion);
                }
                TargetKind::Item(id) => {
                    if (!damage_blocklike || !self.damage_item(id, amount))
                        && let Some(item) = self.items.get_mut(&id)
                    {
                        item.velocity.x += push.x;
                        item.velocity.y += push.y;
                        item.velocity.z += push.z;
                        item.velocity_dirty = true;
                    }
                }
                TargetKind::Tnt(id) => {
                    if let Some(tnt) = self.tnts.get_mut(&id) {
                        tnt.velocity.x += push.x;
                        tnt.velocity.y += push.y;
                        tnt.velocity.z += push.z;
                    }
                }
            }
        }
        hit_players
    }

    /// `DamageType.scaling = always` for explosions: Peaceful 0, Easy `min(d / 2 + 1, d)`,
    /// Normal `d`, Hard `d * 1.5`.
    fn scale_explosion_damage(&self, damage: f32) -> f32 {
        match self.world.difficulty {
            Difficulty::Peaceful => 0.0,
            Difficulty::Easy => (damage / 2.0 + 1.0).min(damage),
            Difficulty::Normal => damage,
            Difficulty::Hard => damage * 1.5,
        }
    }

    /// `interactWithBlocks`: removes the blocks, drops what they drop and primes TNT.
    fn destroy_blocks(
        &mut self,
        _center: [f64; 3],
        radius: f32,
        interaction: Interaction,
        source: Source,
        blown: &[BlockPos],
    ) {
        let ctx = LootContext {
            held_item: None,
            silk_touch: false,
            fortune: 0,
            by_entity: source.entity,
            explosion_radius: (interaction == Interaction::DestroyWithDecay).then_some(radius),
        };
        let mut changes = Vec::new();
        let mut drops: Vec<(BlockPos, u32, u32)> = Vec::new();
        let mut primed = Vec::new();
        let mut infested = Vec::new();
        for &pos in blown {
            let Some(state) = self.block_at(pos) else {
                continue;
            };
            if state.is_air() {
                continue;
            }
            // `BeehiveBlock.onExplosionHit`.
            if composter_data::tags::block_has_tag(state, "beehives") {
                self.anger_bees_near(pos);
            }
            infested.push((pos, state));
            if blocks::name(state) == Some("minecraft:tnt") {
                primed.push(pos);
            } else if loot::has_table(state) {
                let block_at = |p| self.chunks.block_at(p);
                let found = loot::block_drops_at(state, &ctx, pos, &block_at, &mut self.rng);
                for (item, count) in found {
                    add_to_stacks(&mut drops, pos, item, count);
                }
            }
            changes.push((pos, BlockState::AIR));
        }
        if changes.is_empty() {
            return;
        }
        self.apply_block_changes(&changes, ContainerFate::Drop);
        for &(pos, state) in &infested {
            // `spawnAfterBreak(.., false)`: the silverfish come out, but no experience.
            self.spawn_infestation(pos, state);
        }
        for pos in primed {
            self.prime_tnt_with_short_fuse(pos);
        }
        for (pos, item, count) in drops {
            let max = u32::from(composter_data::items::max_stack_size(item));
            let mut left = count;
            while left > 0 {
                let n = left.min(max);
                left -= n;
                self.spawn_block_drop(pos, ItemStack::new(item, n as u8));
            }
        }
    }

    /// `ServerExplosion.createFire`.
    fn explosion_fire(&mut self, blown: &[BlockPos]) {
        for &pos in blown {
            if self.rng.below(3) != 0 {
                continue;
            }
            let below = BlockPos::new(pos.x, pos.y - 1, pos.z);
            let solid = self
                .block_at(below)
                .is_some_and(|s| blocks::is_solid_full_cube(s) && blocks::light_opacity(s) == 15);
            if self.block_at(pos).is_some_and(BlockState::is_air)
                && solid
                && let Some(fire) = composter_blocks::fire_state(self, pos)
            {
                self.set_fire_block(pos, None, crate::extension::IgniteCause::Explosion, fire);
            }
        }
    }
}

/// `addOrAppendStack`: equal items merge into the first collector that has room (16 per
/// combined stack).
fn add_to_stacks(stacks: &mut Vec<(BlockPos, u32, u32)>, pos: BlockPos, item: u32, count: u32) {
    let mut left = count;
    for (_, other, have) in stacks.iter_mut() {
        if *other == item && *have < 16 {
            let take = left.min(16 - *have);
            *have += take;
            left -= take;
            if left == 0 {
                return;
            }
        }
    }
    stacks.push((pos, item, left));
}
