//! What every player is told about players, dropped items and projectiles, once per tick.
//!
//! Visibility uses each entity's tracking range, scaled by the broadcast percentage and
//! capped by the observer's view distance. The square chunk test is an approximation of
//! the vanilla distance test. The pair scan is O(observers x entities).
//!
//! Order per observer: despawns, then state changes, then spawns. A spawn carries the current
//! state, so a fresh observer never also gets a redundant move. A spawned player entity is
//! followed by its equipment, flags and skin layers.

use std::collections::HashMap;

use composter_world::{ChunkPos, Rotation};
use uuid::Uuid;

use super::inventory::{EQUIPMENT_ORDER, MOB_EQUIPMENT_ORDER, equipment};
use super::{EntityState, Game, Player};
use crate::session::{
    ALL_SKIN_PARTS, EntityKind, EntitySpawn, ItemStack, MobState, ProjectileKind,
    ProjectileStateData, SKIN_PART_HAT, Velocity, ViewUpdate,
};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct ObserverFlags {
    sneaking: bool,
    sprinting: bool,
    swimming: bool,
    invisible: bool,
    glowing: bool,
    gliding: bool,
}

impl ObserverFlags {
    pub(super) fn update(self, entity_id: i32, on_fire: bool) -> ViewUpdate {
        ViewUpdate::EntityFlags {
            entity_id,
            sneaking: self.sneaking,
            sprinting: self.sprinting,
            swimming: self.swimming,
            invisible: self.invisible,
            glowing: self.glowing,
            gliding: self.gliding,
            on_fire,
        }
    }
}

/// One entity as the fan-out sees it this tick.
struct Thing {
    id: i32,
    uuid: Uuid,
    kind: ThingKind,
    state: EntityState,
    velocity: Velocity,
    chunk: ChunkPos,
    /// `EntityType.clientTrackingRange` in chunks; 0 until [`default_range`] fills it in.
    range: u32,
}

#[allow(clippy::large_enum_variant)]
enum ThingKind {
    Player,
    Item {
        stack: ItemStack,
    },
    Projectile {
        kind: ProjectileKind,
        owner: i32,
        stack: ItemStack,
        state: ProjectileStateData,
    },
    Mob(MobState),
    Lightning,
    Orb {
        value: i32,
    },
    Cloud {
        radius: f32,
        color: i32,
        visual: crate::session::CloudVisual,
    },
    PrimedTnt {
        fuse: i32,
    },
    Crystal {
        beam_target: Option<composter_world::BlockPos>,
        show_bottom: bool,
    },
    Special(crate::session::SpecialSpawn),
    FallingBlock {
        state: composter_world::BlockState,
    },
    Vehicle(crate::session::VehicleSpawn),
    Hanging(crate::session::HangingSpawn),
}

/// The tracking radius in chunks: the entity type's `clientTrackingRange` (`range`) scaled by the
/// percentage, rounded up and never beyond the view distance (`ChunkMap.TrackedEntity`).
fn tracking_radius(view_distance: u8, range: u32, percentage: u32) -> i32 {
    let view = i64::from(view_distance);
    let scaled = (i64::from(range) * i64::from(percentage.clamp(10, 1000)) + 99) / 100;
    scaled.min(view) as i32
}

/// `EntityType.clientTrackingRange` of a mob, in chunks. Entity types that do not name one use 5;
/// a species this table does not know is tracked as far as the common 8-chunk mobs.
fn mob_range(name: &str) -> u32 {
    match name.strip_prefix("minecraft:").unwrap_or(name) {
        "warden" => 16,
        "armadillo" | "axolotl" | "camel" | "cow" | "chicken" | "donkey" | "elder_guardian" | "frog"
        | "ghast" | "giant" | "glow_squid" | "goat" | "horse" | "iron_golem" | "llama" | "mooshroom"
        | "ocelot" | "panda" | "pig" | "polar_bear" | "ravager" | "sheep" | "shulker" | "skeleton_horse"
        | "slime" | "sniffer" | "strider" | "tadpole" | "trader_llama" | "turtle" | "villager"
        | "wandering_trader" | "wither" | "wolf" | "zombie_horse" | "ender_dragon" | "breeze"
        | "happy_ghast" | "nautilus" | "zombie_nautilus" => 10,
        "cod" | "salmon" | "pufferfish" | "tropical_fish" => 4,
        "bat" => 5,
        _ => 8,
    }
}

/// `EntityType.clientTrackingRange` of everything that is not a mob, in chunks.
fn default_range(kind: &ThingKind) -> u32 {
    match kind {
        ThingKind::Player => 32,
        ThingKind::Item { .. } | ThingKind::Orb { .. } => 6,
        ThingKind::Projectile { kind, .. } => match kind {
            ProjectileKind::ShulkerBullet => 8,
            _ => 4,
        },
        ThingKind::Mob(_) => 8,
        ThingKind::Lightning | ThingKind::Crystal { .. } => 16,
        ThingKind::Cloud { .. } | ThingKind::PrimedTnt { .. } | ThingKind::FallingBlock { .. } => 10,
        ThingKind::Vehicle(spawn) => {
            if spawn.name.contains("minecart") { 8 } else { 10 }
        }
        ThingKind::Hanging(_) => 10,
        ThingKind::Special(s) => match s.kind {
            crate::session::SpecialKind::EvokerFangs => 6,
            crate::session::SpecialKind::OminousItemSpawner => 8,
            // Displays, interactions and leash knots. Markers are filtered before fan-out.
            _ => 10,
        },
    }
}


/// Whether `chunk` is within the observer's tracking range: the view distance, scaled by
/// `entity-broadcast-range-percentage` (`ChunkMap.TrackedEntity`, capped by the view distance).
fn in_view(observer: &Player, chunk: ChunkPos, range: u32, percentage: u32) -> bool {
    match observer.center {
        Some(c) => {
            let r = tracking_radius(observer.view_distance, range, percentage);
            (chunk.x - c.x).abs() <= r && (chunk.z - c.z).abs() <= r
        }
        None => false,
    }
}

impl Game {
    pub(super) fn sync_entities(&mut self) {
        let mut things: Vec<Thing> = self
            .players
            .iter()
            .filter(|p| !p.closing && p.here)
            .map(|p| Thing {
                id: p.entity_id,
                uuid: p.profile.uuid,
                kind: ThingKind::Player,
                state: p.state(),
                velocity: Velocity::default(),
                chunk: p.position.chunk(),
                range: 0,
            })
            .collect();
        things.extend(self.items.values().map(|it| Thing {
            id: it.id,
            uuid: it.uuid,
            kind: ThingKind::Item {
                stack: it.stack.clone(),
            },
            state: it.state(),
            velocity: it.velocity,
            chunk: it.position.chunk(),
            range: 0,
        }));
        things.extend(self.projectiles.iter().map(|(&id, p)| {
            Thing {
                id,
                uuid: p.uuid,
                kind: ThingKind::Projectile {
                    kind: p.kind,
                    owner: p.owner,
                    stack: p.stack.clone(),
                    state: p
                        .shot
                        .as_ref()
                        .map(|s| s.display(p.kind, &p.stack))
                        .unwrap_or_default(),
                },
                state: p.state(),
                velocity: p.velocity,
                chunk: p.position.chunk(),
                range: 0,
            }
        }));
        things.extend(self.mobs.iter().map(|(&id, mob)| Thing {
            id,
            uuid: mob.uuid,
            kind: ThingKind::Mob(mob.appearance()),
            state: mob.state(),
            velocity: mob.velocity,
            chunk: mob.position.chunk(),
            range: mob_range(mob.name()),
        }));
        things.extend(self.lightning.iter().map(|(&id, bolt)| Thing {
            id,
            uuid: bolt.uuid,
            kind: ThingKind::Lightning,
            state: EntityState {
                position: bolt.position,
                rotation: Rotation::default(),
                on_ground: false,
            },
            velocity: Velocity::default(),
            chunk: bolt.position.chunk(),
            range: 0,
        }));
        things.extend(self.orbs.values().map(|orb| Thing {
            id: orb.id,
            uuid: orb.uuid,
            kind: ThingKind::Orb { value: orb.value },
            state: orb.state(),
            velocity: orb.velocity,
            chunk: orb.position.chunk(),
            range: 0,
        }));
        things.extend(self.clouds.iter().map(|c| Thing {
            id: c.id,
            uuid: c.uuid,
            kind: ThingKind::Cloud {
                radius: c.radius,
                color: c.color,
                visual: c.visual(),
            },
            state: EntityState {
                position: c.position,
                rotation: Rotation::default(),
                on_ground: false,
            },
            velocity: Velocity::default(),
            chunk: c.position.chunk(),
            range: 0,
        }));
        things.extend(self.tnts.iter().map(|(&id, tnt)| Thing {
            id,
            uuid: tnt.uuid,
            kind: ThingKind::PrimedTnt { fuse: tnt.fuse },
            state: tnt.state(),
            velocity: tnt.velocity,
            chunk: tnt.position.chunk(),
            range: 0,
        }));
        things.extend(self.crystals.iter().map(|(&id, c)| Thing {
            id,
            uuid: c.uuid,
            kind: ThingKind::Crystal {
                beam_target: c.beam_target,
                show_bottom: c.show_bottom,
            },
            state: c.state(),
            velocity: Velocity::default(),
            chunk: c.position.chunk(),
            range: 0,
        }));
        // Markers are never sent to a client.
        things.extend(
            self.specials
                .iter()
                .filter(|(_, s)| s.kind != crate::session::SpecialKind::Marker)
                .map(|(&id, s)| Thing {
                    id,
                    uuid: s.uuid,
                    kind: ThingKind::Special(s.spawn_data()),
                    state: s.state(),
                    velocity: Velocity::default(),
                    chunk: s.position.chunk(),
                    range: 0,
                }),
        );
        things.extend(self.falling.iter().map(|(&id, f)| Thing {
            id,
            uuid: f.uuid,
            kind: ThingKind::FallingBlock { state: f.state },
            state: f.state(),
            velocity: f.velocity,
            chunk: f.position.chunk(),
            range: 0,
        }));
        things.extend(self.vehicles.iter().map(|(&id, v)| Thing {
            id,
            uuid: v.uuid,
            kind: ThingKind::Vehicle(v.spawn()),
            state: v.state(),
            velocity: v.velocity,
            chunk: v.position.chunk(),
            range: 0,
        }));
        things.extend(self.hangings.iter().map(|(&id, h)| Thing {
            id,
            uuid: h.uuid,
            kind: ThingKind::Hanging(h.appearance()),
            state: h.sync_state(),
            velocity: Velocity::default(),
            chunk: h.pos.chunk(),
            range: 0,
        }));
        for t in &mut things {
            if t.range == 0 {
                t.range = default_range(&t.kind);
            }
        }
        let by_id: HashMap<i32, &Thing> = things.iter().map(|t| (t.id, t)).collect();

        let range = self.config.entity_broadcast_range_percentage;
        // Despawns.
        for observer in self.players.iter_mut().filter(|p| !p.closing && p.here) {
            let mut gone: Vec<i32> = observer
                .visible
                .iter()
                .copied()
                .filter(|id| !by_id.get(id).is_some_and(|t| in_view(observer, t.chunk, t.range, range)))
                .collect();
            if !gone.is_empty() {
                gone.sort_unstable();
                for id in &gone {
                    observer.visible.remove(id);
                }
                observer.send(ViewUpdate::EntityDespawn(gone));
            }
        }

        // State changes: collected once, sent to whoever already sees the entity.
        let mut updates: Vec<(i32, ViewUpdate)> = Vec::new();
        for p in self.players.iter_mut().filter(|p| !p.closing && p.here) {
            let state = p.state();
            if state != p.synced {
                p.synced = state;
                updates.push((
                    p.entity_id,
                    ViewUpdate::EntityMove {
                        entity_id: p.entity_id,
                        position: state.position,
                        rotation: state.rotation,
                        on_ground: state.on_ground,
                    },
                ));
            }
            let flags = ObserverFlags {
                sneaking: p.sneaking,
                sprinting: p.sprinting,
                swimming: p.swimming,
                invisible: p.effects
                    .iter()
                    .any(|e| e.effect == super::effects::ids::INVISIBILITY)
                    || p.api_invisible,
                glowing: p.effects
                    .iter()
                    .any(|e| e.effect == super::effects::ids::GLOWING),
                gliding: p.gliding,
            };
            if flags != p.flags_synced {
                let update = flags.update(p.entity_id, p.fire_synced);
                if flags.swimming != p.flags_synced.swimming {
                    p.send(update.clone());
                }
                p.flags_synced = flags;
                updates.push((p.entity_id, update));
            }
            // An observer must know the held item before displaying its use.
            let now = equipment(p);
            for (index, slot) in EQUIPMENT_ORDER.iter().enumerate() {
                if now[index] != p.equip_synced[index] {
                    updates.push((
                        p.entity_id,
                        ViewUpdate::EntityEquipment {
                            entity_id: p.entity_id,
                            slot: *slot,
                            item: now[index].clone(),
                        },
                    ));
                }
            }
            p.equip_synced = now;
            if p.use_state() != p.use_synced || (p.spin_ticks > 0) != p.spin_synced {
                p.use_synced = p.use_state();
                if (p.spin_ticks > 0) != p.spin_synced {
                    p.send(ViewUpdate::SpinAttack {
                        active: p.spin_ticks > 0,
                    });
                }
                p.spin_synced = p.spin_ticks > 0;
                updates.push((
                    p.entity_id,
                    ViewUpdate::EntityUse {
                        entity_id: p.entity_id,
                        using: p.use_synced.map(|(hand, _)| hand),
                        blocking: p.use_synced.is_some_and(|(_, blocking)| blocking),
                        spinning: p.spin_synced,
                    },
                ));
            }
        }
        for item in self.items.values_mut() {
            let state = item.state();
            let moved = state != item.synced;
            if moved {
                item.synced = state;
                updates.push((
                    item.id,
                    ViewUpdate::EntityMove {
                        entity_id: item.id,
                        position: state.position,
                        rotation: state.rotation,
                        on_ground: state.on_ground,
                    },
                ));
            }
            if item.stack != item.synced_stack {
                item.synced_stack = item.stack.clone();
                updates.push((
                    item.id,
                    ViewUpdate::EntityItem {
                        entity_id: item.id,
                        stack: item.stack.clone(),
                    },
                ));
            }
            let burning = item.common.fire > 0;
            if burning != item.synced_fire {
                item.synced_fire = burning;
                updates.push((
                    item.id,
                    ViewUpdate::EntityFire {
                        entity_id: item.id,
                        on_fire: burning,
                    },
                ));
            }
            if std::mem::take(&mut item.velocity_dirty) {
                updates.push((
                    item.id,
                    ViewUpdate::EntityVelocity {
                        entity_id: item.id,
                        velocity: item.velocity,
                        prediction_ground: (!moved).then_some(state.on_ground),
                    },
                ));
            }
        }
        for (&id, tnt) in &mut self.tnts {
            let state = tnt.state();
            if state != tnt.synced {
                tnt.synced = state;
                updates.push((
                    id,
                    ViewUpdate::EntityMove {
                        entity_id: id,
                        position: state.position,
                        rotation: state.rotation,
                        on_ground: state.on_ground,
                    },
                ));
            }
        }
        for (&id, f) in &mut self.falling {
            let state = f.state();
            if state != f.synced {
                f.synced = state;
                updates.push((
                    id,
                    ViewUpdate::EntityMove {
                        entity_id: id,
                        position: state.position,
                        rotation: state.rotation,
                        on_ground: state.on_ground,
                    },
                ));
            }
        }
        for (&id, projectile) in &mut self.projectiles {
            let state = projectile.state();
            if state != projectile.synced {
                projectile.synced = state;
                updates.push((
                    id,
                    ViewUpdate::EntityMove {
                        entity_id: id,
                        position: state.position,
                        rotation: state.rotation,
                        on_ground: false,
                    },
                ));
            }
            if let Some(hook) = &mut projectile.fishing {
                let now = hook.display();
                if now != hook.synced {
                    hook.synced = now;
                    updates.push((
                        id,
                        ViewUpdate::FishingHook {
                            entity_id: id,
                            hooked: now.0,
                            biting: now.1,
                        },
                    ));
                }
            }
            if let Some(shot) = &mut projectile.shot {
                let now = shot.display(projectile.kind, &projectile.stack);
                if now != shot.synced {
                    shot.synced = now;
                    updates.push((
                        id,
                        ViewUpdate::ProjectileState {
                            entity_id: id,
                            state: now,
                        },
                    ));
                }
            }
        }
        for (&id, orb) in &mut self.orbs {
            let state = orb.state();
            if state != orb.synced {
                orb.synced = state;
                updates.push((
                    id,
                    ViewUpdate::EntityMove {
                        entity_id: id,
                        position: state.position,
                        rotation: state.rotation,
                        on_ground: state.on_ground,
                    },
                ));
            }
        }
        for cloud in &mut self.clouds {
            let current = cloud.visual();
            let visual = (cloud.synced_visual.as_ref() != Some(&current)).then_some(current);
            if cloud.radius != cloud.synced_radius || visual.is_some() {
                cloud.synced_radius = cloud.radius;
                if let Some(v) = &visual {
                    cloud.synced_visual = Some(v.clone());
                }
                updates.push((
                    cloud.id,
                    ViewUpdate::AreaEffectCloudRadius {
                        entity_id: cloud.id,
                        radius: cloud.radius,
                        visual,
                    },
                ));
            }
        }
        for (&id, crystal) in &mut self.crystals {
            if crystal.beam_target != crystal.synced_beam {
                crystal.synced_beam = crystal.beam_target;
                updates.push((
                    id,
                    ViewUpdate::CrystalBeam {
                        entity_id: id,
                        beam_target: crystal.beam_target,
                    },
                ));
            }
        }
        for (&id, s) in &mut self.specials {
            let state = s.state();
            if state != s.synced_state {
                s.synced_state = state;
                updates.push((
                    id,
                    ViewUpdate::EntityMove {
                        entity_id: id,
                        position: state.position,
                        rotation: state.rotation,
                        on_ground: state.on_ground,
                    },
                ));
            }
            let now = s.spawn_data();
            if s.synced.as_ref() != Some(&now) {
                if s.synced.is_some() {
                    updates.push((
                        id,
                        ViewUpdate::SpecialData {
                            entity_id: id,
                            data: now.clone(),
                        },
                    ));
                }
                s.synced = Some(now);
            }
        }
        for (&id, h) in &mut self.hangings {
            let state = h.sync_state();
            if state != h.synced_state {
                h.synced_state = state;
                updates.push((
                    id,
                    ViewUpdate::EntityMove {
                        entity_id: id,
                        position: state.position,
                        rotation: state.rotation,
                        on_ground: state.on_ground,
                    },
                ));
            }
            let now = h.appearance();
            if now != h.synced {
                h.synced = now.clone();
                updates.push((
                    id,
                    ViewUpdate::HangingUpdate {
                        entity_id: id,
                        hanging: now,
                    },
                ));
            }
        }
        for (&id, v) in &mut self.vehicles {
            let state = v.state();
            if state != v.synced {
                v.synced = state;
                updates.push((
                    id,
                    ViewUpdate::EntityMove {
                        entity_id: id,
                        position: state.position,
                        rotation: state.rotation,
                        on_ground: state.on_ground,
                    },
                ));
            }
        }
        for (&id, mob) in &mut self.mobs {
            let state = mob.state();
            if state != mob.synced {
                mob.synced = state;
                updates.push((
                    id,
                    ViewUpdate::EntityMove {
                        entity_id: id,
                        position: state.position,
                        rotation: state.rotation,
                        on_ground: state.on_ground,
                    },
                ));
            }
            let now = mob.equipment_stacks();
            for (index, slot) in MOB_EQUIPMENT_ORDER.iter().enumerate() {
                if now[index] != mob.beh.equip_synced[index] {
                    updates.push((
                        id,
                        ViewUpdate::EntityEquipment {
                            entity_id: id,
                            slot: *slot,
                            item: now[index].clone(),
                        },
                    ));
                }
            }
            mob.beh.equip_synced = now;
            let appearance = mob.appearance();
            if appearance != mob.synced_appearance {
                mob.synced_appearance = appearance.clone();
                updates.push((
                    id,
                    ViewUpdate::EntityMobState {
                        entity_id: id,
                        mob: appearance,
                    },
                ));
            }
        }
        let thing_ids: Vec<i32> = things.iter().map(|t| t.id).collect();
        updates.extend(self.name_updates(&thing_ids));
        if !updates.is_empty() {
            for observer in self.players.iter_mut().filter(|p| !p.closing && p.here) {
                for (id, update) in &updates {
                    if observer.visible.contains(id) {
                        observer.send(update.clone());
                    }
                }
            }
        }

        // Spawns.
        let players_by_id: HashMap<i32, usize> = self
            .players
            .iter()
            .enumerate()
            .map(|(i, p)| (p.entity_id, i))
            .collect();
        let mut spawns: Vec<(usize, i32)> = Vec::new();
        for (oi, observer) in self
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.closing && p.here)
        {
            for t in &things {
                if t.id != observer.entity_id
                    && !observer.visible.contains(&t.id)
                    && !observer.hidden.contains(&t.id)
                    && in_view(observer, t.chunk, t.range, range)
                {
                    spawns.push((oi, t.id));
                }
            }
        }
        for (oi, id) in spawns {
            let t = by_id[&id];
            let kind = match &t.kind {
                ThingKind::Player => EntityKind::Player,
                ThingKind::Item { stack } => EntityKind::Item {
                    stack: stack.clone(),
                },
                ThingKind::Projectile {
                    kind, owner, stack, ..
                } => EntityKind::Projectile {
                    kind: *kind,
                    owner: *owner,
                    stack: stack.clone(),
                },
                ThingKind::Mob(mob) => EntityKind::Mob(mob.clone()),
                ThingKind::Lightning => EntityKind::Lightning,
                ThingKind::Orb { value } => EntityKind::ExperienceOrb { value: *value },
                ThingKind::Cloud { radius, color, visual } => EntityKind::AreaEffectCloud {
                    radius: *radius,
                    color: *color,
                    visual: visual.clone(),
                },
                ThingKind::PrimedTnt { fuse } => EntityKind::PrimedTnt { fuse: *fuse },
                ThingKind::FallingBlock { state } => EntityKind::FallingBlock { state: *state },
                ThingKind::Crystal {
                    beam_target,
                    show_bottom,
                } => EntityKind::EndCrystal {
                    beam_target: *beam_target,
                    show_bottom: *show_bottom,
                },
                ThingKind::Vehicle(spawn) => EntityKind::Vehicle(*spawn),
                ThingKind::Hanging(spawn) => EntityKind::Hanging(spawn.clone()),
                ThingKind::Special(spawn) => EntityKind::Special(spawn.clone()),
            };
            let mut follow: Vec<ViewUpdate> = Vec::new();
            if let ThingKind::Projectile { state, .. } = &t.kind
                && *state != ProjectileStateData::default()
            {
                follow.push(ViewUpdate::ProjectileState {
                    entity_id: t.id,
                    state: *state,
                });
            }
            if matches!(t.kind, ThingKind::Player)
                && let Some(&pi) = players_by_id.get(&t.id)
            {
                let subject = &self.players[pi];
                for (index, item) in subject.equip_synced.iter().enumerate() {
                    if let Some(item) = item {
                        follow.push(ViewUpdate::EntityEquipment {
                            entity_id: t.id,
                            slot: EQUIPMENT_ORDER[index],
                            item: Some(item.clone()),
                        });
                    }
                }
                if subject.flags_synced != ObserverFlags::default() || subject.fire_synced {
                    follow.push(subject.flags_synced.update(t.id, subject.fire_synced));
                }
                if let Some(update) = self.shoulder_follow(pi) {
                    follow.push(update);
                }
                if subject.frozen_synced > 0 {
                    follow.push(ViewUpdate::TicksFrozen {
                        entity_id: t.id,
                        ticks: subject.frozen_synced,
                    });
                }
                if let Some(sleeping) = subject.sleeping {
                    follow.push(ViewUpdate::EntitySleeping {
                        entity_id: t.id,
                        bed: Some(sleeping.bed),
                    });
                }
                if subject.use_synced.is_some() || subject.spin_synced {
                    follow.push(ViewUpdate::EntityUse {
                        entity_id: t.id,
                        using: subject.use_synced.map(|(hand, _)| hand),
                        blocking: subject.use_synced.is_some_and(|(_, b)| b),
                        spinning: subject.spin_synced,
                    });
                }
                follow.push(ViewUpdate::EntitySkinParts {
                    entity_id: t.id,
                    parts: subject.profile.skin_parts,
                });
            }
            if let ThingKind::Special(spawn) = &t.kind
                && spawn.kind == crate::session::SpecialKind::LeashKnot
                && let Some(pos) = self.specials.get(&t.id).and_then(|s| s.knot_block())
            {
                // The leads that were tied to this fence before the viewer saw its knot.
                let fence = super::mobs::pets::Holder::Fence([pos.x, pos.y, pos.z]);
                for (&mob_id, mob) in &self.mobs {
                    if mob.holder() == Some(fence) && self.players[oi].visible.contains(&mob_id) {
                        follow.push(ViewUpdate::Leash {
                            entity_id: mob_id,
                            holder: Some(t.id),
                        });
                    }
                }
            }
            if matches!(t.kind, ThingKind::Mob(_)) {
                follow.extend(self.tame_follow(t.id));
                if let Some(mob) = self.mobs.get(&t.id) {
                    for (index, item) in mob.beh.equip_synced.iter().enumerate() {
                        if let Some(item) = item {
                            follow.push(ViewUpdate::EntityEquipment {
                                entity_id: t.id,
                                slot: MOB_EQUIPMENT_ORDER[index],
                                item: Some(item.clone()),
                            });
                        }
                    }
                }
            }
            if matches!(t.kind, ThingKind::Item { .. })
                && self.items.get(&t.id).is_some_and(|item| item.synced_fire)
            {
                follow.push(ViewUpdate::EntityFire {
                    entity_id: t.id,
                    on_fire: true,
                });
            }
            let (custom_name, name_visible) = self.generic_entity_name(t.id);
            let observer = &mut self.players[oi];
            observer.visible.insert(t.id);
            observer.send(ViewUpdate::EntitySpawn(EntitySpawn {
                entity_id: t.id,
                uuid: t.uuid,
                kind,
                position: t.state.position,
                rotation: t.state.rotation,
                velocity: t.velocity,
                custom_name,
                name_visible,
            }));
            for update in follow {
                observer.send(update);
            }
        }
    }

    pub(super) fn set_signed_skin(&mut self, i: usize, property: crate::session::ProfileProperty) {
        use crate::session::Edition;
        let player = &mut self.players[i];
        if player.profile.edition != Edition::Bedrock
            || property.name != "textures"
            || property.signature.is_none()
            || player.profile.properties.contains(&property)
        {
            return;
        }
        player.profile.properties.retain(|p| p.name != "textures");
        player.profile.properties.push(property);
        self.refresh_java_profile(i);
    }

    pub(super) fn update_bedrock_skin(
        &mut self,
        i: usize,
        native: std::sync::Arc<[u8]>,
        pixels: Option<std::sync::Arc<crate::session::Skin>>,
    ) {
        use crate::session::Edition;
        let player = &mut self.players[i];
        if player.profile.edition != Edition::Bedrock
            || player.profile.bedrock_skin.as_deref() == Some(native.as_ref())
        {
            return;
        }
        let java_changed = player.profile.skin != pixels;
        player.profile.skin = pixels;
        player.profile.bedrock_skin = Some(native.clone());
        let old_len = player.profile.properties.len();
        if java_changed {
            player.profile.properties.retain(|p| p.name != "textures");
        }
        let removed_texture = old_len != player.profile.properties.len();
        let uuid = player.profile.uuid;
        let pixels = player.profile.skin.clone();
        for viewer in self
            .players
            .iter_mut()
            .filter(|p| !p.closing && p.profile.edition == Edition::Bedrock)
        {
            viewer.send(ViewUpdate::BedrockSkin {
                uuid,
                native: native.clone(),
                pixels: pixels.clone(),
            });
        }
        if removed_texture {
            self.refresh_java_profile(i);
        }
    }

    fn refresh_java_profile(&mut self, i: usize) {
        use crate::session::Edition;
        let player = &self.players[i];
        let entry = player.list_entry();
        let id = player.entity_id;
        for viewer in self
            .players
            .iter_mut()
            .filter(|p| !p.closing && p.profile.edition == Edition::Java)
        {
            if viewer.visible.remove(&id) {
                viewer.send(ViewUpdate::EntityDespawn(vec![id]));
            }
            viewer.send(ViewUpdate::PlayerListRemove(vec![entry.profile.uuid]));
            if !viewer.hidden.contains(&id) {
                viewer.send(ViewUpdate::PlayerListAdd(vec![entry.clone()]));
            }
        }
        // sync_entities respawns only viewers in range, with the replacement profile already listed.
    }

    pub(super) fn set_skin_parts(&mut self, i: usize, parts: u8) {
        let parts = parts & ALL_SKIN_PARTS;
        let subject = &mut self.players[i];
        let old_parts = subject.profile.skin_parts;
        if old_parts == parts {
            return;
        }
        subject.profile.skin_parts = parts;
        let entity_id = subject.entity_id;
        if (old_parts ^ parts) & SKIN_PART_HAT != 0 {
            self.broadcast(ViewUpdate::PlayerListHat {
                uuid: self.players[i].profile.uuid,
                show_hat: parts & SKIN_PART_HAT != 0,
            });
        }
        for observer in self.players.iter_mut().filter(|p| !p.closing && p.here) {
            if observer.entity_id == entity_id || observer.visible.contains(&entity_id) {
                observer.send(ViewUpdate::EntitySkinParts { entity_id, parts });
            }
        }
    }
}

#[cfg(test)]
mod range_tests {
    use super::tracking_radius;

    #[test]
    fn the_percentage_scales_down_and_is_capped_by_the_view_distance() {
        assert_eq!(tracking_radius(10, 10, 100), 10);
        assert_eq!(tracking_radius(10, 10, 50), 5);
        assert_eq!(tracking_radius(10, 10, 1000), 10);
        assert_eq!(tracking_radius(10, 10, 10), 1);
        assert_eq!(tracking_radius(7, 10, 50), 5);
        assert_eq!(tracking_radius(10, 10, 0), 1);
    }

    #[test]
    fn each_entity_type_has_its_own_range() {
        // A zombie is tracked 8 chunks out, an arrow 4, a cow 10; a larger percentage reaches
        // further, never past the view distance.
        assert_eq!(tracking_radius(10, super::mob_range("minecraft:zombie"), 100), 8);
        assert_eq!(tracking_radius(10, 4, 100), 4);
        assert_eq!(tracking_radius(10, super::mob_range("minecraft:cow"), 100), 10);
        assert_eq!(tracking_radius(10, 4, 200), 8);
        assert_eq!(tracking_radius(10, super::mob_range("minecraft:cod"), 1000), 10);
        assert_eq!(tracking_radius(32, 32, 100), 32);
    }
}
