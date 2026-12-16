//! Monster spawner blocks (`SpawnerBlock`, `SpawnerBlockEntity`, `BaseSpawner`).
//!
//! * A spawner ticks while a living, non-spectator player is within `RequiredPlayerRange`
//!   (a sphere around the block centre) and `spawner_blocks_work` is on. Neither condition
//!   advances the delay.
//! * `Delay` of -1 draws a fresh delay (`MinSpawnDelay` plus a random part of the span up to
//!   `MaxSpawnDelay`); a positive delay counts down. At zero, up to `SpawnCount` tries run: a
//!   random position within `SpawnRange` blocks horizontally and one block up or down (or the
//!   `Pos` of the entity tag) must have room for the mob and pass the placement check, and fewer
//!   than `MaxNearbyEntities` mobs of the same type may stand in the block's box inflated by
//!   `SpawnRange`. A full box ends the tries and restarts the delay.
//! * A delay restart (`delay`) draws the next delay and, when `SpawnPotentials` has entries, picks
//!   the next `SpawnData` from them by weight. Java clients get the next display entity and
//!   use a block event to restart their rotation countdown.
//! * A spawn egg used on a spawner sets the id of the next `SpawnData` and is used up (also in
//!   creative mode, like `ItemStack.shrink`); with `spawner_blocks_work` off the player is told
//!   so and nothing changes.
//!
//! A configured mob uses the entity NBT loader instead of running fresh-spawn initialization.
//! Equipment tables are shared with trial spawners. Delay restarts pick the next `SpawnData` and
//! emit `BlockEvent(1, 0)` via the server block-event queue (or `EntityEvent(1)` on spawner
//! minecarts) so Java clients update their rotating mob preview and flame/smoke particles.
//! Non-mob passengers and custom environment overrides are not modeled here.

mod equipment;
mod passengers;
mod placement;

use composter_data::entities;
use composter_data::spawns::Category;
use composter_nbt::{Compound, Tag};
use composter_world::gamerules::Rule;
use composter_world::{BlockEntity, BlockPos, Difficulty, Spawner};

use super::mobs::species::category_of;
use super::phys::Bx;
use super::Game;
use crate::session::{Edition, GameMode, Position, ViewUpdate};

pub(in crate::game) const SPAWNER: &str = "minecraft:spawner";

fn number(tag: Option<&Tag>) -> Option<i64> {
    match tag? {
        Tag::Byte(v) => Some(i64::from(*v)),
        Tag::Short(v) => Some(i64::from(*v)),
        Tag::Int(v) => Some(i64::from(*v)),
        Tag::Long(v) => Some(*v),
        _ => None,
    }
}

/// `InclusiveRange<Integer>` of `custom_spawn_rules`: `{min_inclusive, max_inclusive}`.
pub(super) fn in_range(rules: &Compound, key: &str, value: u8) -> bool {
    let value = i64::from(value);
    match rules.get(key) {
        Some(Tag::Compound(range)) => {
            let min = number(range.get("min_inclusive")).unwrap_or(0);
            let max = number(range.get("max_inclusive")).unwrap_or(15);
            (min..=max).contains(&value)
        }
        Some(other) => number(Some(other)).is_none_or(|exact| exact == value),
        None => true,
    }
}

/// Vec3.CODEC reads three numbers, not only a list of doubles.
fn entity_pos(entity: &Compound) -> Option<Position> {
    let Some(Tag::List(list)) = entity.get("Pos") else {
        return None;
    };
    let [x, y, z] = list.as_slice() else {
        return None;
    };
    let coord = |tag: &Tag| match tag {
        Tag::Float(n) => Some(f64::from(*n)),
        Tag::Double(n) => Some(*n),
        other => number(Some(other)).map(|n| n as f64),
    };
    Some(Position { x: coord(x)?, y: coord(y)?, z: coord(z)? })
}

/// What carries the spawner: a spawner block or a spawner minecart (`MinecartSpawner`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Host {
    Block(BlockPos),
    Cart(i32),
}

impl Game {
    fn spawner_at(&self, host: Host) -> Option<&Spawner> {
        match host {
            Host::Block(pos) => match self.chunks.entity(pos)? {
                BlockEntity::Spawner(spawner) => Some(spawner),
                _ => None,
            },
            Host::Cart(id) => self.vehicles.get(&id)?.spawner.as_ref(),
        }
    }

    fn spawner_mut(&mut self, host: Host) -> Option<&mut Spawner> {
        match host {
            Host::Block(pos) => match self.chunks.entity_mut(pos)? {
                BlockEntity::Spawner(spawner) => Some(spawner),
                _ => None,
            },
            Host::Cart(id) => self.vehicles.get_mut(&id)?.spawner.as_mut(),
        }
    }

    /// The block of the host (`blockPosition()` for a cart).
    fn host_pos(&self, host: Host) -> Option<BlockPos> {
        match host {
            Host::Block(pos) => Some(pos),
            Host::Cart(id) => self.vehicle_block(id),
        }
    }

    /// `Level.hasNearbyAlivePlayer` at the centre of the block.
    fn player_near_spawner(&self, pos: BlockPos, range: i32) -> bool {
        let centre = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y) + 0.5,
            z: f64::from(pos.z) + 0.5,
        };
        self.players.iter().any(|p| {
            p.here
                && !p.closing
                && !p.dead
                && p.game_mode != GameMode::Spectator
                && (range < 0
                    || super::mobs::distance_squared(p.position, centre)
                        < f64::from(range) * f64::from(range))
        })
    }

    /// Every loaded spawner (`SpawnerBlockEntity.serverTick`).
    pub(super) fn tick_spawners(&mut self) {
        let spawners: Vec<BlockPos> = self
            .chunks
            .tickers
            .iter()
            .copied()
            .filter(|pos| self.spawner_at(Host::Block(*pos)).is_some())
            .collect();
        for pos in spawners {
            if self.chunks.pistons_paused(pos.chunk()) {
                continue;
            }
            if self.block_at(pos).and_then(composter_data::blocks::name) != Some(SPAWNER) {
                self.chunks.tickers.remove(&pos);
                continue;
            }
            self.spawner_tick(Host::Block(pos));
        }
    }

    /// `ServerLevel.runBlockEvents`: an id-1 event resets the client's delay to `MinSpawnDelay`.
    pub(super) fn run_spawner_events(&mut self) {
        for pos in std::mem::take(&mut self.chunks.pending_spawner_events) {
            if self.chunks.pistons_paused(pos.chunk()) {
                self.chunks.pending_spawner_events.insert(pos);
                continue;
            }
            let Some(state) = self.block_at(pos) else {
                continue;
            };
            if composter_data::blocks::name(state) != Some(SPAWNER)
                || self.spawner_at(Host::Block(pos)).is_none()
            {
                continue;
            }
            let origin = Position {
                x: f64::from(pos.x),
                y: f64::from(pos.y),
                z: f64::from(pos.z),
            };
            for p in &mut self.players {
                if p.here
                    && !p.closing
                    && p.profile.edition == Edition::Java
                    && super::mobs::distance_squared(p.position, origin) < 64.0 * 64.0
                {
                    p.send(ViewUpdate::BlockEvent {
                        pos,
                        state,
                        kind: 1,
                        data: 0,
                    });
                }
            }
        }
    }

    /// `MinecartSpawner.tick`: the spawner logic of a spawner minecart.
    pub(super) fn tick_spawner_cart(&mut self, id: i32) {
        self.spawner_tick(Host::Cart(id));
    }

    /// `BaseSpawner.delay`.
    fn spawner_delay(&mut self, host: Host) {
        let Some(spawner) = self.spawner_at(host) else {
            return;
        };
        let (min, max) = (spawner.min_delay, spawner.max_delay);
        let delay = if max <= min {
            min
        } else {
            min.saturating_add(self.rng.below((max - min) as u32) as i32)
        };
        if let Some(spawner) = self.spawner_mut(host) {
            spawner.delay = delay;
        }
        if let Some(data) = self.pick_potential(host) {
            self.set_spawner_next_data(host, data);
        }
        match host {
            Host::Block(pos) => {
                self.chunks.pending_spawner_events.insert(pos);
            }
            Host::Cart(id) => {
                self.mob_status(id, crate::session::EntityStatus::Event(1));
            }
        }
    }

    /// `SpawnerBlockEntity` sends a fresh update tag whenever the next spawn data is chosen.
    fn set_spawner_next_data(&mut self, host: Host, data: Compound) {
        if let Some(spawner) = self.spawner_mut(host) {
            spawner.spawn_data = Some(data);
            if let Host::Block(pos) = host {
                self.send_block_entity(pos);
            }
        }
    }

    /// `WeightedList.getRandom`.
    fn pick_potential(&mut self, host: Host) -> Option<Compound> {
        let potentials = &self.spawner_at(host)?.spawn_potentials;
        let total: i64 = potentials.iter().map(|p| i64::from(p.weight.max(0))).sum();
        if total <= 0 {
            return None;
        }
        let mut roll = i64::from(self.rng.below(total.min(i64::from(u32::MAX)) as u32));
        for potential in &self.spawner_at(host)?.spawn_potentials {
            roll -= i64::from(potential.weight.max(0));
            if roll < 0 {
                return Some(passengers::checked_copy(&potential.data));
            }
        }
        None
    }

    /// `BaseSpawner.getOrCreateNextSpawnData`.
    fn spawner_next_data(&mut self, host: Host) -> Option<Compound> {
        if let Some(data) = self.spawner_at(host)?.spawn_data.as_ref() {
            return Some(passengers::checked_copy(data));
        }
        let data = self
            .pick_potential(host)
            .unwrap_or_else(Spawner::default_spawn_data);
        self.set_spawner_next_data(host, data.clone());
        Some(data)
    }

    /// `BaseSpawner.serverTick`.
    fn spawner_tick(&mut self, host: Host) {
        let Some(pos) = self.host_pos(host) else {
            return;
        };
        let Some(spawner) = self.spawner_at(host) else {
            return;
        };
        if !self.player_near_spawner(pos, spawner.required_player_range)
            || !self.rule(Rule::SpawnerBlocksWork)
        {
            return;
        }
        if spawner.delay == -1 {
            self.spawner_delay(host);
        }
        let Some(spawner) = self.spawner_at(host) else {
            return;
        };
        if spawner.delay > 0 {
            let delay = spawner.delay - 1;
            if let Some(spawner) = self.spawner_mut(host) {
                spawner.delay = delay;
            }
            return;
        }
        let (count, range, max_nearby) = (
            spawner.spawn_count,
            spawner.spawn_range,
            spawner.max_nearby_entities,
        );
        let Some(data) = self.spawner_next_data(host) else {
            return;
        };
        let Some(Tag::Compound(entity)) = data.get("entity") else {
            self.spawner_delay(host);
            return;
        };
        let mut spawned = false;
        for _ in 0..count.max(0) {
            let Some(name) = entity.get_str("id") else {
                self.spawner_delay(host);
                return;
            };
            let qualified;
            let name = if name.contains(':') {
                name
            } else {
                qualified = format!("minecraft:{name}");
                &qualified
            };
            let Some(kind) = entities::id(name).filter(|&k| entities::mob(k).is_some()) else {
                self.spawner_delay(host);
                return;
            };
            let position = entity_pos(entity).unwrap_or_else(|| {
                let x = f64::from(pos.x)
                    + (self.rng.next_f64() - self.rng.next_f64()) * f64::from(range)
                    + 0.5;
                let y = f64::from(pos.y + self.rng.below(3) as i32 - 1);
                let z = f64::from(pos.z)
                    + (self.rng.next_f64() - self.rng.next_f64()) * f64::from(range)
                    + 0.5;
                Position { x, y, z }
            });
            if !self.valid_mob_position(position) || !self.spawn_unobstructed(kind, position) {
                continue;
            }
            let at = BlockPos::new(
                position.x.floor() as i32,
                position.y.floor() as i32,
                position.z.floor() as i32,
            );
            let rules = data.get("custom_spawn_rules");
            match rules {
                Some(Tag::Compound(rules)) => {
                    let friendly = category_of(name)
                        .is_some_and(|c| !matches!(c, Category::Monster));
                    if !friendly && self.world.difficulty == Difficulty::Peaceful {
                        continue;
                    }
                    let Some((sky, block)) = self.light_levels(at) else {
                        continue;
                    };
                    let sky = if self.dim.has_skylight() { sky } else { 0 };
                    if !in_range(rules, "block_light_limit", block)
                        || !in_range(rules, "sky_light_limit", sky)
                    {
                        continue;
                    }
                }
                _ => {
                    if !self.spawner_placement(name, at) {
                        continue;
                    }
                }
            }
            let nearby = self.mobs_in_spawner_box(pos, range, kind);
            if nearby >= max_nearby.max(0) as usize {
                self.spawner_delay(host);
                return;
            }
            // A custom light range replaces placement rules, not physical obstruction.
            if (!matches!(rules, Some(Tag::Compound(_))) && !self.spawner_walk_target(name, at))
                || !self.spawner_body_clear(name, kind, position, at)
            {
                continue;
            }
            let Some(group) = self.spawn_from_template(position, entity, &data) else {
                self.spawner_delay(host);
                return;
            };
            let id = group[0];
            let mut event = crate::extension::Event::SpawnerSpawn {
                entity_id: id,
                spawner: pos,
                cancelled: false,
            };
            self.fire(&mut event);
            if matches!(event, crate::extension::Event::SpawnerSpawn { cancelled: true, .. })
                || group.iter().any(|id| !self.mobs.contains_key(id))
            {
                self.discard_spawn_group(&group);
                continue;
            }
            if let Some(mob) = self.mobs.get(&id) {
                let source = super::sculk::Source::entity(mob.uuid);
                self.send_level_event(2004, pos, 0);
                self.game_event(super::sculk::GameEvent::EntityPlace, super::sculk::sensors::block_centre(at), source);
                spawned = true;
            }
        }
        if spawned {
            self.spawner_delay(host);
        }
    }

    /// The mobs of type `kind` in the spawner's block box inflated by `range`.
    fn mobs_in_spawner_box(&self, pos: BlockPos, range: i32, kind: u32) -> usize {
        let r = f64::from(range);
        let region = Bx {
            min: [
                f64::from(pos.x) - r,
                f64::from(pos.y) - r,
                f64::from(pos.z) - r,
            ],
            max: [
                f64::from(pos.x) + 1.0 + r,
                f64::from(pos.y) + 1.0 + r,
                f64::from(pos.z) + 1.0 + r,
            ],
        };
        self.mobs
            .values()
            .filter(|m| m.kind == kind && m.health > 0.0 && m.bbox().intersects(&region))
            .count()
    }

    /// `SpawnEggItem.useOn` on a spawner. True when the click is consumed.
    pub(super) fn use_spawn_egg_on_spawner(
        &mut self,
        i: usize,
        hand: crate::session::Hand,
        pos: BlockPos,
        kind: u32,
    ) -> bool {
        if !self.chunks.ensure_data_entity(pos) {
            return false;
        }
        if !self.rule(Rule::SpawnerBlocksWork) {
            self.players[i].send(crate::session::ViewUpdate::SystemMessage(
                "Spawner blocks are not enabled".to_owned(),
            ));
            return true;
        }
        let Some(name) = entities::name(kind) else {
            return false;
        };
        if self.trial_override_entity(pos, name) {
            // `TrialSpawnerBlockEntity.setEntityId` resets the fight and sends the block entity itself.
        } else if let Some(spawner) = self.spawner_mut(Host::Block(pos)) {
            spawner.set_entity_id(name);
        }
        self.send_block_entity(pos);
        // `ItemStack.shrink(1)`: no creative exception.
        let slot = self.hand_slot(i, hand);
        let p = &mut self.players[i];
        if let Some(mut stack) = p.inventory[slot].clone() {
            stack.count -= 1;
            p.put_slot(
                crate::session::Slot::Inventory(slot as u8),
                (stack.count > 0).then_some(stack),
            );
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use composter_data::blocks;
    use composter_nbt::{Compound, Tag};
    use composter_world::{BlockEntity, BlockPos, SpawnPotential, Spawner};

    use super::*;
    use crate::extension::CommandSource;
    use crate::game::tests::{Client, game, join_as, settle, fresh_uuid};
    use crate::session::{ClientAction, GameMode, ViewUpdate};

    const AT: BlockPos = BlockPos::new(4, -60, 1);

    fn setup() -> (Game, Client) {
        let mut g = game(4, 4);
        let mut client = join_as(&mut g, "alice", fresh_uuid(), 2);
        settle(&mut g);
        client.send(ClientAction::Loaded);
        for _ in 0..4 {
            g.tick();
        }
        g.players[0].game_mode = GameMode::Survival;
        client.drain();

        g.set_block(AT, blocks::default_state("minecraft:spawner").unwrap());
        g.chunks.ensure_data_entity(AT);
        client.drain();
        (g, client)
    }

    fn spawner_mut(g: &mut Game) -> &mut Spawner {
        match g.chunks.entity_mut(AT) {
            Some(BlockEntity::Spawner(s)) => s,
            other => panic!("expected spawner at {AT:?}, got {other:?}"),
        }
    }

    fn data_for(id: &str) -> Compound {
        let mut entity = Compound::new();
        entity.insert("id", Tag::String(id.to_owned()));
        let mut data = Compound::new();
        data.insert("entity", Tag::Compound(entity));
        data
    }

    #[test]
    fn active_spawner_sends_block_event_level_event_and_updated_spawn_data() {
        let (mut g, mut c) = setup();
        {
            let s = spawner_mut(&mut g);
            s.spawn_data = None;
            s.spawn_potentials = vec![SpawnPotential {
                weight: 1,
                data: data_for("minecraft:cow"),
            }];
            s.spawn_count = 8;
            s.delay = 0;
            s.min_delay = 5;
            s.max_delay = 5;
        }

        let mut updates = Vec::new();
        for _ in 0..10 {
            g.tick();
            updates.extend(c.drain());
            if updates.iter().any(|u| matches!(
                u,
                ViewUpdate::BlockEvent { pos, kind: 1, data: 0, .. } if *pos == AT
            )) {
                break;
            }
        }
        assert!(
            updates.iter().any(|u| matches!(
                u,
                ViewUpdate::BlockEvent { pos, kind: 1, data: 0, .. } if *pos == AT
            )),
            "expected spawner BlockEvent(1, 0) on delay restart: {updates:?}"
        );
        assert!(
            updates.iter().any(|u| matches!(
                u,
                ViewUpdate::LevelEvent { kind: 2004, pos, data: 0 } if *pos == AT
            )),
            "expected spawner LevelEvent(2004) on spawn: {updates:?}"
        );
        assert!(
            updates.iter().any(|u| matches!(
                u,
                ViewUpdate::BlockEntity { pos, entity, .. }
                    if *pos == AT && matches!(entity.as_ref(), BlockEntity::Spawner(_))
            )),
            "expected spawner BlockEntity sync when SpawnData is populated/picked: {updates:?}"
        );
    }

    #[test]
    fn inactive_spawner_does_not_emit_visual_updates() {
        let (mut g, mut c) = setup();
        {
            let s = spawner_mut(&mut g);
            s.spawn_data = Some(data_for("minecraft:cow"));
            s.delay = 0;
            s.required_player_range = 1;
        }
        g.tick();
        let updates = c.drain();
        assert!(
            !updates.iter().any(|u| matches!(
                u,
                ViewUpdate::BlockEvent { pos, .. }
                    | ViewUpdate::LevelEvent { pos, .. }
                    | ViewUpdate::BlockEntity { pos, .. }
                    if *pos == AT
            )),
            "out-of-range spawner must not emit visual updates: {updates:?}"
        );

        spawner_mut(&mut g).required_player_range = 64;
        g.run_core_command(CommandSource::Console, "gamerule spawner_blocks_work false");
        c.drain();
        g.tick();
        let updates = c.drain();
        assert!(
            !updates.iter().any(|u| matches!(
                u,
                ViewUpdate::BlockEvent { pos, .. }
                    | ViewUpdate::LevelEvent { pos, .. }
                    | ViewUpdate::BlockEntity { pos, .. }
                    if *pos == AT
            )),
            "disabled spawner_blocks_work must not emit visual updates: {updates:?}"
        );
    }
}
