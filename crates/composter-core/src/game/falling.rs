//! Falling blocks (`FallingBlock`, `FallingBlockEntity`, `ConcretePowderBlock`, `AnvilBlock`).
//!
//! Sand, red sand, gravel (and their suspicious variants), concrete powder, anvils and the dragon
//! egg fall when the block below them is free (air, fire, a fluid or a replaceable block). A
//! block that is placed or whose neighbour changes schedules a tick two ticks ahead
//! (`FallingBlock.onPlace` / `updateShape`); when that tick finds nothing below, the block is
//! removed and a `minecraft:falling_block` entity is spawned 0.01 above its cell.
//!
//! The entity falls with gravity 0.04 and drag 0.98. On landing it places its block again when
//! the cell is replaceable and the block below is solid, otherwise it breaks into the block's
//! item. Concrete powder solidifies when it lands in or beside water. An anvil hurts living
//! entities it lands on (`ceil(distance - 1) * 2`, at most 40) and may chip. The entity is
//! shown to Java as `minecraft:falling_block` with the block state id as spawn data and to
//! Bedrock as a `minecraft:falling_block` actor whose `variant` is the block runtime id.
//!
//! The entity persists as `BlockState`, `Time`, `DropItem`, `HurtEntities`, `FallHurtAmount`,
//! `FallHurtMax` and `CancelDrop`.

use composter_data::{blocks, items};
use composter_world::{BlockPos, BlockState, EntityCommon, EntityData, EntityRecord};
use uuid::Uuid;

use super::blocks::ContainerFate;
use super::items::player_box;
use super::phys::{Bx, collide, swept};
use super::{EntityState, Game};
use crate::extension::{BlockChangeKind, DamageCause};
use crate::session::{Face, GameMode, ItemStack, Position, Rotation, Velocity};

const GRAVITY: f64 = 0.04;
const DRAG: f64 = 0.98;
const SIZE: f64 = 0.98;
const ANVIL_HURT_AMOUNT: f32 = 2.0;
const ANVIL_HURT_MAX: i32 = 40;

/// What kind of falling block a state is, if any.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Sand,
    Gravel,
    ConcretePowder,
    Anvil,
    DragonEgg,
}

pub(super) fn kind_of(state: BlockState) -> Option<Kind> {
    let name = blocks::name(state)?;
    Some(match name {
        "minecraft:sand"
        | "minecraft:red_sand"
        | "minecraft:suspicious_sand" => Kind::Sand,
        "minecraft:gravel" | "minecraft:suspicious_gravel" => Kind::Gravel,
        "minecraft:anvil" | "minecraft:chipped_anvil" | "minecraft:damaged_anvil" => Kind::Anvil,
        "minecraft:dragon_egg" => Kind::DragonEgg,
        n if n.ends_with("_concrete_powder") => Kind::ConcretePowder,
        _ => return None,
    })
}

/// `FallingBlock.isFree`.
pub(super) fn is_free(state: BlockState) -> bool {
    state.is_air()
        || matches!(
            blocks::name(state),
            Some(
                "minecraft:fire" | "minecraft:soul_fire" | "minecraft:water" | "minecraft:lava"
            )
        )
        || blocks::is_replaceable(state)
}

/// `AnvilBlock.damage`: anvil, chipped, damaged, gone (`None`). Keeps the facing.
pub(super) fn damaged_anvil(state: BlockState) -> Option<BlockState> {
    let next = match blocks::name(state)? {
        "minecraft:anvil" => "minecraft:chipped_anvil",
        "minecraft:chipped_anvil" => "minecraft:damaged_anvil",
        _ => return None,
    };
    let props: Vec<(&str, &str)> = blocks::properties(state).collect();
    blocks::state_from_properties(next, &props)
}

fn solid_concrete(state: BlockState) -> Option<BlockState> {
    let name = blocks::name(state)?.strip_suffix("_powder")?;
    blocks::default_state(name)
}

#[derive(Clone)]
pub(super) struct FallingBlock {
    pub id: i32,
    pub uuid: Uuid,
    pub position: Position,
    pub velocity: Velocity,
    pub state: BlockState,
    pub time: i32,
    pub drop_item: bool,
    pub hurt_entities: bool,
    pub fall_hurt_amount: f32,
    pub fall_hurt_max: i32,
    pub cancel_drop: bool,
    pub fall_distance: f64,
    pub on_ground: bool,
    pub synced: EntityState,
    pub common: EntityCommon,
}

impl FallingBlock {
    pub fn bbox(&self) -> Bx {
        Bx::around(self.position, SIZE, SIZE)
    }

    pub fn state(&self) -> EntityState {
        EntityState {
            position: self.position,
            rotation: Rotation::default(),
            on_ground: self.on_ground,
        }
    }

    pub fn to_record(&self) -> EntityRecord {
        let mut common = self.common.clone();
        common.fall_distance = self.fall_distance;
        EntityRecord {
            id: "minecraft:falling_block".to_string(),
            uuid: self.uuid,
            position: [self.position.x, self.position.y, self.position.z],
            motion: [self.velocity.x, self.velocity.y, self.velocity.z],
            rotation: [0.0, 0.0],
            on_ground: self.on_ground,
            common,
            data: EntityData::FallingBlock {
                state: self.state,
                time: self.time,
                drop_item: self.drop_item,
                hurt_entities: self.hurt_entities,
                fall_hurt_amount: self.fall_hurt_amount,
                fall_hurt_max: self.fall_hurt_max,
                cancel_drop: self.cancel_drop,
            },
        }
    }
}

impl Game {
    /// Whether the cell of `pos` or one of its sides (not below) holds water
    /// (`ConcretePowderBlock.shouldSolidify`).
    fn powder_touches_water(&self, pos: BlockPos) -> bool {
        let water = |p: BlockPos| {
            self.block_at(p)
                .and_then(blocks::fluid)
                .is_some_and(|f| f.kind == blocks::FluidKind::Water)
        };
        water(pos)
            || [
                Face::Up,
                Face::North,
                Face::South,
                Face::West,
                Face::East,
            ]
            .iter()
            .any(|f| water(f.offset(pos)))
    }

    /// Schedules the check of `FallingBlock` for `pos` and its sides when `pos` changed
    /// (`getDelayAfterPlace`: two ticks, five for the dragon egg).
    pub(super) fn falling_block_changed(&mut self, pos: BlockPos) {
        self.dripstone_changed(pos);
        use Face::{Down, East, North, South, Up, West};
        let delay = |state: BlockState| match kind_of(state) {
            Some(Kind::DragonEgg) => Some(5),
            Some(_) => Some(2),
            None => None,
        };
        for face in [Down, Up, North, South, West, East] {
            let at = face.offset(pos);
            if let Some(ticks) = self.block_at(at).and_then(delay) {
                self.schedule_circuit_tick(at, ticks);
            }
        }
        if let Some(ticks) = self.block_at(pos).and_then(delay) {
            self.schedule_circuit_tick(pos, ticks);
        }
    }

    /// `FallingBlock.tick` / `ConcretePowderBlock` for the falling block at `pos`.
    pub(super) fn tick_falling_block(&mut self, pos: BlockPos, state: BlockState) {
        let Some(kind) = kind_of(state) else {
            return;
        };
        if kind == Kind::ConcretePowder
            && self.powder_touches_water(pos)
            && let Some(solid) = solid_concrete(state)
        {
            if self.block_change_allowed(BlockChangeKind::Form, pos, solid, None) {
                self.apply_block_changes(&[(pos, solid)], ContainerFate::Drop);
            }
            return;
        }
        if pos.y < self.dim.min_y() {
            return;
        }
        let Some(below) = self.block_at(Face::Down.offset(pos)) else {
            return;
        };
        if !is_free(below) {
            return;
        }
        self.spawn_falling_block(pos, state);
    }

    /// `FallingBlockEntity.fall`: removes the block and puts the entity in its place.
    pub(super) fn spawn_falling_block(&mut self, pos: BlockPos, state: BlockState) -> Option<i32> {
        // A waterlogged block leaves its water behind.
        let remains = match blocks::fluid(state) {
            Some(f) if f.is_source => {
                let name = match f.kind {
                    blocks::FluidKind::Water => "minecraft:water",
                    blocks::FluidKind::Lava => "minecraft:lava",
                };
                blocks::default_state(name).unwrap_or(BlockState::AIR)
            }
            _ => BlockState::AIR,
        };
        self.apply_block_changes(&[(pos, remains)], ContainerFate::Discard);
        // `FallingBlockEntity.fall`: the entity starts at the bottom of the cell.
        let position = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y),
            z: f64::from(pos.z) + 0.5,
        };
        let id = self.spawn_falling_entity(position, state);
        self.falling.contains_key(&id).then_some(id)
    }

    /// The falling block entity of `state` at exactly `position` (no block is removed).
    pub(super) fn spawn_falling_entity(&mut self, position: Position, state: BlockState) -> i32 {
        let anvil = kind_of(state) == Some(Kind::Anvil);
        let id = self.alloc_entity_id();
        self.falling.insert(
            id,
            FallingBlock {
                id,
                uuid: self.rng.uuid(),
                position,
                velocity: Velocity::default(),
                state,
                time: 0,
                drop_item: true,
                hurt_entities: anvil,
                fall_hurt_amount: if anvil { ANVIL_HURT_AMOUNT } else { 0.0 },
                fall_hurt_max: if anvil { ANVIL_HURT_MAX } else { 40 },
                cancel_drop: false,
                fall_distance: 0.0,
                on_ground: false,
                synced: EntityState {
                    position,
                    rotation: Rotation::default(),
                    on_ground: false,
                },
                common: EntityCommon::default(),
            },
        );
        // `EntitySpawnEvent`: cancelling removes the entity (the block it came from is gone, as in CraftBukkit).
        if !self.entity_spawn_allowed(id) {
            self.falling.remove(&id);
        }
        id
    }

    /// `FallingBlockEntity.tick` for every falling block in a loaded chunk.
    pub(super) fn tick_falling_blocks(&mut self) {
        let ids: Vec<i32> = self.falling.keys().copied().collect();
        for id in ids {
            let Some(mut e) = self.falling.remove(&id) else {
                continue;
            };
            if !self.chunks.is_loaded(e.position.chunk()) {
                self.falling.insert(id, e);
                continue;
            }
            if self.step_falling_block(&mut e) {
                self.falling.insert(id, e);
            }
        }
    }

    /// One tick of `e`; false when the entity is gone afterwards.
    fn step_falling_block(&mut self, e: &mut FallingBlock) -> bool {
        e.time += 1;
        e.velocity.y -= GRAVITY;
        let motion = [e.velocity.x, e.velocity.y, e.velocity.z];
        let bx = e.bbox();
        let mut obstacles = Vec::new();
        self.gather_collision(&swept(&bx, motion), None, &mut obstacles);
        let moved = collide(&bx, motion, &obstacles);
        e.position.x += moved[0];
        e.position.y += moved[1];
        e.position.z += moved[2];
        e.on_ground = moved[1] != motion[1] && motion[1] < 0.0;
        if moved[0] != motion[0] {
            e.velocity.x = 0.0;
        }
        if moved[2] != motion[2] {
            e.velocity.z = 0.0;
        }
        if moved[1] < 0.0 {
            e.fall_distance -= moved[1];
        }
        if e.on_ground {
            if e.fall_distance > 0.0 {
                self.falling_block_hurts(e);
            }
            e.fall_distance = 0.0;
        }

        let cell = BlockPos::new(
            e.position.x.floor() as i32,
            (e.position.y + 1.0e-5).floor() as i32,
            e.position.z.floor() as i32,
        );
        let concrete = kind_of(e.state) == Some(Kind::ConcretePowder);
        let in_water = |g: &Game, p: BlockPos| {
            g.block_at(p)
                .and_then(blocks::fluid)
                .is_some_and(|f| f.kind == blocks::FluidKind::Water)
        };
        let concrete_in_water = concrete && in_water(self, cell);
        if !e.on_ground && !concrete_in_water {
            let (min_y, height) = (self.dim.min_y(), self.dim.height());
            if (e.time > 100 && (cell.y <= min_y || cell.y > min_y + height)) || e.time > 600 {
                if e.drop_item {
                    self.falling_block_item(cell, e.state);
                }
                return false;
            }
        } else if !self.land_falling_block(e, cell, concrete, concrete_in_water) {
            return false;
        }
        e.velocity.x *= DRAG;
        e.velocity.y *= DRAG;
        e.velocity.z *= DRAG;
        true
    }

    /// The landing branch of `FallingBlockEntity.tick`. False when the entity is discarded.
    fn land_falling_block(
        &mut self,
        e: &mut FallingBlock,
        cell: BlockPos,
        concrete: bool,
        concrete_in_water: bool,
    ) -> bool {
        e.velocity.x *= 0.7;
        e.velocity.y *= -0.5;
        e.velocity.z *= 0.7;
        let Some(there) = self.block_at(cell) else {
            return true;
        };
        if blocks::name(there) == Some("minecraft:moving_piston") {
            return true;
        }
        if e.cancel_drop {
            return false;
        }
        let below_free = self
            .block_at(Face::Down.offset(cell))
            .is_none_or(is_free);
        // `isFree && (!concrete || !concreteInWater)` makes the block break instead of land.
        let still_free = below_free && (!concrete || !concrete_in_water);
        let lands = blocks::is_replaceable(there) && !still_free;
        if !lands {
            if e.drop_item {
                self.broken_after_fall(cell, e.state);
                self.falling_block_item(cell, e.state);
            }
            return false;
        }
        let mut placed = e.state;
        if blocks::fluid(there).is_some_and(|f| f.kind == blocks::FluidKind::Water && f.is_source)
            && blocks::properties(placed).any(|(k, _)| k == "waterlogged")
        {
            let mut props: Vec<(&str, &str)> = blocks::properties(placed).collect();
            for p in &mut props {
                if p.0 == "waterlogged" {
                    p.1 = "true";
                }
            }
            if let Some(name) = blocks::name(placed)
                && let Some(s) = blocks::state_from_properties(name, &props)
            {
                placed = s;
            }
        }
        let entity_id = e.id;
        // The entity is out of the map while it ticks; plugins look it up by id during the event.
        self.falling.insert(entity_id, e.clone());
        let allowed = self.entity_change_block_allowed(entity_id, cell, placed);
        self.falling.remove(&entity_id);
        if !allowed
            || self
                .apply_block_changes(&[(cell, placed)], ContainerFate::Drop)
                .is_empty()
        {
            if e.drop_item {
                self.falling_block_item(cell, e.state);
            }
            return false;
        }
        // FallingBlockEntity.tick sends the visual only to tracking players, after the
        // authoritative update and before onLand (which may harden concrete powder).
        let state = self.block_at(cell).unwrap_or(placed);
        for p in &mut self.players {
            if p.here && !p.closing && p.profile.edition == crate::session::Edition::Java
                && p.visible.contains(&entity_id) && p.sent_chunks.contains(&cell.chunk())
            {
                p.send(crate::session::ViewUpdate::TransientBlock { pos: cell, state });
            }
        }
        self.landed(cell, placed, there);
        false
    }

    /// `Fallable.onLand`.
    fn landed(&mut self, cell: BlockPos, placed: BlockState, replaced: BlockState) {
        match kind_of(placed) {
            Some(Kind::Anvil) => {
                let at = block_centre(cell);
                let pitch = 0.9 + self.rng.next_f32() * 0.2;
                self.world_sound("minecraft:block.anvil.land", at, 0.3, pitch);
            }
            Some(Kind::ConcretePowder) => {
                let wet = blocks::fluid(replaced)
                    .is_some_and(|f| f.kind == blocks::FluidKind::Water)
                    || self.powder_touches_water(cell);
                if wet
                    && let Some(solid) = solid_concrete(placed)
                    && self.block_change_allowed(BlockChangeKind::Form, cell, solid, None)
                {
                    self.apply_block_changes(&[(cell, solid)], ContainerFate::Drop);
                }
            }
            _ => {}
        }
    }

    /// `Fallable.onBrokenAfterFall`.
    fn broken_after_fall(&mut self, cell: BlockPos, state: BlockState) {
        if kind_of(state) == Some(Kind::Anvil) {
            let at = block_centre(cell);
            let pitch = 0.9 + self.rng.next_f32() * 0.2;
            self.world_sound("minecraft:block.anvil.destroy", at, 1.0, pitch);
        }
    }

    fn falling_block_item(&mut self, cell: BlockPos, state: BlockState) {
        if let Some(item) = blocks::name(state).and_then(items::id) {
            self.spawn_block_drop(cell, ItemStack::new(item, 1));
        }
    }

    /// `FallingBlockEntity.causeFallDamage`.
    fn falling_block_hurts(&mut self, e: &mut FallingBlock) {
        if !e.hurt_entities {
            return;
        }
        let distance = (e.fall_distance - 1.0).ceil() as i32;
        if distance < 0 {
            return;
        }
        let amount = ((distance as f32 * e.fall_hurt_amount).floor()).min(e.fall_hurt_max as f32);
        let area = e.bbox();
        let source = e.position;
        let victims: Vec<usize> = self
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.here
                    && !p.closing
                    && !p.dead
                    && !matches!(p.game_mode, GameMode::Creative | GameMode::Spectator)
                    && player_box(p).intersects(&area)
            })
            .map(|(i, _)| i)
            .collect();
        for i in victims {
            let cause = if blocks::name(e.state) == Some("minecraft:pointed_dripstone") {
                DamageCause::FallingStalactite
            } else {
                DamageCause::FallingBlock
            };
            self.damage_player(i, cause, amount);
        }
        let mobs: Vec<i32> = self
            .mobs
            .iter()
            .filter(|(_, m)| m.alive() && m.bbox().intersects(&area))
            .map(|(&id, _)| id)
            .collect();
        for id in mobs {
            self.hurt_mob(id, source, amount);
        }
        if kind_of(e.state) == Some(Kind::Anvil)
            && amount > 0.0
            && self.rng.next_f32() < 0.05 + distance as f32 * 0.05
        {
            match damaged_anvil(e.state) {
                Some(next) => e.state = next,
                None => e.cancel_drop = true,
            }
        }
    }

    /// Brings a stored falling block back with a fresh entity id and its saved UUID.
    pub(super) fn restore_falling_block(&mut self, record: EntityRecord) -> Option<i32> {
        let EntityData::FallingBlock {
            state,
            time,
            drop_item,
            hurt_entities,
            fall_hurt_amount,
            fall_hurt_max,
            cancel_drop,
        } = record.data
        else {
            return None;
        };
        let position = Position {
            x: record.position[0],
            y: record.position[1],
            z: record.position[2],
        };
        let id = self.alloc_entity_id();
        self.falling.insert(
            id,
            FallingBlock {
                id,
                uuid: record.uuid,
                position,
                velocity: Velocity {
                    x: record.motion[0],
                    y: record.motion[1],
                    z: record.motion[2],
                },
                state,
                time,
                drop_item,
                hurt_entities,
                fall_hurt_amount: if fall_hurt_amount.is_finite() {
                    fall_hurt_amount
                } else {
                    0.0
                },
                fall_hurt_max,
                cancel_drop,
                fall_distance: record.common.fall_distance,
                on_ground: record.on_ground,
                synced: EntityState {
                    position,
                    rotation: Rotation::default(),
                    on_ground: record.on_ground,
                },
                common: record.common,
            },
        );
        Some(id)
    }
}

fn block_centre(pos: BlockPos) -> Position {
    Position {
        x: f64::from(pos.x) + 0.5,
        y: f64::from(pos.y) + 0.5,
        z: f64::from(pos.z) + 0.5,
    }
}
