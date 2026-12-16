//! Several dimensions in one game.
//!
//! Every system of the game (chunks, fluids, fire, mobs, ...) works on "the world" held in the
//! fields of [`Game`]. Instead of threading a dimension through all of them, the fields that
//! hold per-dimension state are *swapped*: the world of the active dimension sits in the
//! fields, the others wait in [`WorldSlot`]s ([`Game::enter`]). The tick runs the world systems
//! once per dimension, entering each in turn, and handles a player's actions inside the
//! player's own dimension.
//!
//! Players are not swapped: they live in one list (chat, the tab list and commands are
//! global). What of a player is tied to a dimension (the chunks the client has, the entities it
//! sees) is *parked* while the player is not in the active dimension: [`Player::here`] is false
//! and `sent_chunks`, `pending_chunks` and `visible` are empty, so every "is this chunk sent to
//! the player" or "does the player see this entity" test is naturally false for them. Systems
//! that look at player positions check `here` too.
//!
//! Only the overworld's pipeline owns the player, world and operator state storage.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;

use composter_world::persist::NullStateStorage;
use composter_world::{ChunkGenerator, ChunkPos, Dimension, PlatformGenerator};

use super::chunks::ChunkCache;
use super::experience::XpOrb;
use super::items::ItemEntity;
use super::mobs::Mob;
use super::projectiles::Projectile;
use super::{
    Game, Player, containers, fire, fluids, potions, random_ticks, redstone, tnt, weather,
};
use crate::server::DimensionBackend;

/// The world state of a dimension that is not the active one.
pub(super) struct WorldSlot {
    pub generator: Arc<dyn ChunkGenerator>,
    pub chunks: ChunkCache,
    pub items: BTreeMap<i32, ItemEntity>,
    pub orbs: BTreeMap<i32, XpOrb>,
    pub projectiles: BTreeMap<i32, Projectile>,
    pub mobs: BTreeMap<i32, Mob>,
    pub tnts: BTreeMap<i32, tnt::PrimedTnt>,
    pub crystals: BTreeMap<i32, super::crystals::Crystal>,
    pub specials: BTreeMap<i32, super::specials::Special>,
    pub hangings: BTreeMap<i32, super::hanging::Hanging>,
    pub falling: BTreeMap<i32, super::falling::FallingBlock>,
    pub vehicles: BTreeMap<i32, super::vehicles::Vehicle>,
    pub rail_pressed: BTreeMap<composter_world::BlockPos, u64>,
    pub rail_dirty: Vec<composter_world::BlockPos>,
    pub fire: fire::Fire,
    pub clouds: Vec<potions::Cloud>,
    pub lightning: BTreeMap<i32, weather::Lightning>,
    pub containers: containers::Containers,
    pub redstone: redstone::Circuits,
    pub fluids: fluids::Fluids,
    pub random_ticks: random_ticks::RandomTicks,
}

/// What of a player's view belongs to a dimension (see the module documentation).
#[derive(Default)]
pub(super) struct ParkedView {
    pub sent_chunks: HashSet<ChunkPos>,
    pub pending_chunks: VecDeque<ChunkPos>,
    pub visible: HashSet<i32>,
}

impl Player {
    /// Parks or restores the dimension-bound view of the player.
    fn set_here(&mut self, here: bool) {
        if self.here == here {
            return;
        }
        std::mem::swap(&mut self.sent_chunks, &mut self.parked.sent_chunks);
        std::mem::swap(&mut self.pending_chunks, &mut self.parked.pending_chunks);
        std::mem::swap(&mut self.visible, &mut self.parked.visible);
        self.here = here;
    }
}

impl Game {
    /// Creates the worlds of the Nether and the End (and wires the given backends in).
    pub(super) fn install_dimensions(&mut self, backends: Vec<DimensionBackend>) {
        let workers = (self.config.worker_threads / 2).max(1);
        let mut backends = backends;
        for dim in [Dimension::Nether, Dimension::End] {
            let (generator, storage): (Arc<dyn ChunkGenerator>, Box<dyn composter_world::ChunkStorage>) =
                match backends.iter().position(|b| b.dimension == dim) {
                    Some(at) => {
                        let b = backends.swap_remove(at);
                        (b.generator, b.storage)
                    }
                    None => (
                        Arc::new(if dim == Dimension::Nether {
                            PlatformGenerator::nether()
                        } else {
                            PlatformGenerator::end()
                        }),
                        Box::new(composter_world::NullStorage),
                    ),
                };
            let slot = self.new_slot(dim, generator, storage, workers);
            self.slots[dim.index()] = Some(slot);
        }
    }

    /// The (waiting) world of `dim` with `generator` and `storage`.
    pub(super) fn new_slot(
        &self,
        dim: Dimension,
        generator: Arc<dyn ChunkGenerator>,
        storage: Box<dyn composter_world::ChunkStorage>,
        workers: usize,
    ) -> Box<WorldSlot> {
        {
            let mut chunks = ChunkCache::new(
                Arc::clone(&generator),
                storage,
                Box::new(NullStateStorage),
                workers,
            );
            chunks.y_range = (dim.min_y(), dim.min_y() + dim.height());
            Box::new(WorldSlot {
                generator,
                chunks,
                items: BTreeMap::new(),
                orbs: BTreeMap::new(),
                projectiles: BTreeMap::new(),
                mobs: BTreeMap::new(),
                tnts: BTreeMap::new(),
                crystals: BTreeMap::new(),
                specials: BTreeMap::new(),
                hangings: BTreeMap::new(),
                falling: BTreeMap::new(),
                vehicles: BTreeMap::new(),
                rail_pressed: BTreeMap::new(),
                rail_dirty: Vec::new(),
                fire: fire::Fire::new(self.config.seed ^ (dim.index() as i64)),
                clouds: Vec::new(),
                lightning: BTreeMap::new(),
                containers: containers::Containers::default(),
                redstone: redstone::Circuits::default(),
                fluids: fluids::Fluids::default(),
                random_ticks: random_ticks::RandomTicks::new(self.world.seed),
            })
        }
    }

    fn swap_world(&mut self, slot: &mut WorldSlot) {
        std::mem::swap(&mut self.generator, &mut slot.generator);
        std::mem::swap(&mut self.chunks, &mut slot.chunks);
        std::mem::swap(&mut self.items, &mut slot.items);
        std::mem::swap(&mut self.orbs, &mut slot.orbs);
        std::mem::swap(&mut self.projectiles, &mut slot.projectiles);
        std::mem::swap(&mut self.mobs, &mut slot.mobs);
        std::mem::swap(&mut self.tnts, &mut slot.tnts);
        std::mem::swap(&mut self.crystals, &mut slot.crystals);
        std::mem::swap(&mut self.specials, &mut slot.specials);
        std::mem::swap(&mut self.hangings, &mut slot.hangings);
        std::mem::swap(&mut self.falling, &mut slot.falling);
        std::mem::swap(&mut self.vehicles, &mut slot.vehicles);
        std::mem::swap(&mut self.rail_pressed, &mut slot.rail_pressed);
        std::mem::swap(&mut self.rail_dirty, &mut slot.rail_dirty);
        std::mem::swap(&mut self.fire, &mut slot.fire);
        std::mem::swap(&mut self.clouds, &mut slot.clouds);
        std::mem::swap(&mut self.lightning, &mut slot.lightning);
        std::mem::swap(&mut self.containers, &mut slot.containers);
        std::mem::swap(&mut self.redstone, &mut slot.redstone);
        std::mem::swap(&mut self.fluids, &mut slot.fluids);
        std::mem::swap(&mut self.random_ticks, &mut slot.random_ticks);
    }

    /// Makes `dim` the active dimension: its world is in the game's fields afterwards and the
    /// players of other dimensions have their view parked.
    ///
    /// A created world also brings its level data (time, weather, game rules, ...) into
    /// `self.world` (see [`super::worlds`]). Entering a dimension that has no world (an
    /// unloaded created world) changes nothing.
    pub(super) fn enter(&mut self, dim: Dimension) {
        if self.dim != dim {
            let Some(mut incoming) = self.slots.get_mut(dim.index()).and_then(Option::take) else {
                tracing::debug!(?dim, "no world for the dimension; staying in {:?}", self.dim);
                self.refresh_here();
                return;
            };
            self.swap_world(&mut incoming);
            let leaving = self.dim;
            self.slots[leaving.index()] = Some(incoming);
            self.dim = dim;
            self.swap_custom_level(leaving);
            self.swap_custom_level(dim);
        }
        self.refresh_here();
    }

    /// Whether `dim` has a world in this game (the vanilla ones always do).
    pub(super) fn has_world(&self, dim: Dimension) -> bool {
        dim == self.dim || self.slots.get(dim.index()).is_some_and(Option::is_some)
    }

    /// Re-evaluates which players are in the active dimension. Cheap; called by [`Game::enter`]
    /// and whenever a player appears or changes dimension.
    pub(super) fn refresh_here(&mut self) {
        let dim = self.dim;
        for p in &mut self.players {
            p.set_here(p.dim == dim);
        }
    }

    /// The overworld's chunk cache, which owns the state storage; for the active dimension it is
    /// `self.chunks`.
    pub(super) fn overworld_cache(&mut self) -> &mut ChunkCache {
        if self.dim == Dimension::Overworld {
            &mut self.chunks
        } else {
            &mut self.slots[Dimension::Overworld.index()]
                .as_mut()
                .expect("the overworld waits in its slot")
                .chunks
        }
    }

    /// Whether `entity_id` is used by any entity of any dimension.
    pub(super) fn entity_id_in_use(&self, id: i32) -> bool {
        let used = |items: &BTreeMap<i32, ItemEntity>,
                    orbs: &BTreeMap<i32, XpOrb>,
                    projectiles: &BTreeMap<i32, Projectile>,
                    mobs: &BTreeMap<i32, Mob>,
                    tnts: &BTreeMap<i32, tnt::PrimedTnt>,
                    crystals: &BTreeMap<i32, super::crystals::Crystal>,
                    specials: &BTreeMap<i32, super::specials::Special>,
                    hangings: &BTreeMap<i32, super::hanging::Hanging>,
                    falling: &BTreeMap<i32, super::falling::FallingBlock>,
                    lightning: &BTreeMap<i32, weather::Lightning>,
                    vehicles: &BTreeMap<i32, super::vehicles::Vehicle>| {
            items.contains_key(&id)
                || orbs.contains_key(&id)
                || projectiles.contains_key(&id)
                || mobs.contains_key(&id)
                // The dragon's parts take the ids after its own.
                || mobs.range(id - 8..id).any(|(k, m)| m.dragon.is_some() && *k < id)
                || tnts.contains_key(&id)
                || crystals.contains_key(&id)
                || specials.contains_key(&id)
                || hangings.contains_key(&id)
                || falling.contains_key(&id)
                || vehicles.contains_key(&id)
                || lightning.contains_key(&id)
        };
        used(
            &self.items,
            &self.orbs,
            &self.projectiles,
            &self.mobs,
            &self.tnts,
            &self.crystals,
            &self.specials,
            &self.hangings,
            &self.falling,
            &self.lightning,
            &self.vehicles,
        ) || self.slots.iter().flatten().any(|s| {
            used(
                &s.items,
                &s.orbs,
                &s.projectiles,
                &s.mobs,
                &s.tnts,
                &s.crystals,
                &s.specials,
                &s.hangings,
                &s.falling,
                &s.lightning,
                &s.vehicles,
            )
        }) || self.clouds.iter().any(|c| c.id == id)
            || self
                .slots
                .iter()
                .flatten()
                .any(|s| s.clouds.iter().any(|c| c.id == id))
            || self.players.iter().any(|p| p.entity_id == id)
    }

    /// Moves player `i` to `position` in `target` (portal, command or death). The client gets a
    /// [`ViewUpdate::ChangeDimension`], then the chunks of the new world follow as usual.
    /// Leaves `target` the active dimension.
    pub(super) fn change_dimension(
        &mut self,
        i: usize,
        target: Dimension,
        position: composter_world::Position,
        rotation: composter_world::Rotation,
        keep_data: bool,
    ) {
        use crate::session::{DimensionChange, ViewUpdate};
        if !self.has_world(target) {
            return;
        }
        let source = self.players[i].dim;
        let left_at = self.players[i].position;
        self.enter(source);
        if self.players[i].window.is_some() {
            self.close_window(i);
        }
        self.clear_dig_overlay(i);
        // The client forgets its world: give back what it held in the old one.
        let held: Vec<ChunkPos> = {
            let p = &mut self.players[i];
            p.visible.clear();
            p.center = None;
            p.sent_chunks
                .drain()
                .chain(p.pending_chunks.drain(..))
                .collect()
        };
        for pos in held {
            self.chunks.release(pos);
        }
        {
            let p = &mut self.players[i];
            p.dim = target;
            p.set_here(false);
            p.position = position;
            p.rotation = rotation;
            p.on_ground = false;
            p.supporting_block = None;
            p.fall_distance = 0.0;
            p.move_origin = position;
            p.synced = p.state();
            p.portal_time = 0;
            p.view_dirty = true;
        }
        self.enter(target);
        self.chunks.ensure(position.chunk());
        let (spawn_dimension, spawn) = self.effective_world_spawn();
        let change = DimensionChange {
            dimension: target,
            position,
            rotation,
            spawn_dimension,
            spawn_rotation: self.world.spawn_rotation,
            spawn: (spawn.x.floor() as i32, spawn.y.floor() as i32, spawn.z.floor() as i32),
            sea_level: self.generator.sea_level(),
            is_flat: self.generator.is_flat(),
            seed: self.world.seed,
            keep_data,
        };
        let weather = self.weather_for_join();
        let time = ViewUpdate::Time {
            world_age: self.world.age,
            time_of_day: self.world.time_of_day,
            clock: self.network_clock(),
        };
        let difficulty = ViewUpdate::Difficulty(self.world.difficulty);
        let p = &mut self.players[i];
        p.send(ViewUpdate::ChangeDimension(change));
        p.send(difficulty);
        p.send(time);
        p.send(weather.unwrap_or(ViewUpdate::Weather {
            raining: false,
            rain_level: 0.0,
            thunder_level: 0.0,
        }));
        p.health_synced = (-1.0, 0, -1.0);
        p.xp_dirty = true;
        self.send_border_init(i);
        self.sync_health(i);
        self.sync_experience(i);
        self.resend_player_attributes(i);
        self.update_view_if_dirty_force(i);
        if source != target {
            self.fire_trigger(
                i,
                "changed_dimension",
                &super::triggers::Ctx {
                    from: Some(source.key()),
                    to: Some(target.key()),
                    ..Default::default()
                },
            );
            self.trigger_nether_travel(i, source, target, left_at);
            let mut event = crate::extension::Event::PlayerChangedWorld {
                player: self.players[i].profile.uuid,
                from_dimension: source,
            };
            self.fire(&mut event);
        }
    }
}
