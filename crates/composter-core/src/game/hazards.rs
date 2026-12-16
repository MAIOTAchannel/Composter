//! Block damage sources: the cactus (`CactusBlock.entityInside`), the magma block
//! (`MagmaBlock.stepOn`), the sweet berry bush (`SweetBerryBushBlock.entityInside`) and the pointed
//! dripstone: landing on a stalagmite (`fallOn`) and stalactites that fall once their support is gone
//! (`SpeleothemBlock.updateShape` / `tick` / `spawnFallingStalactite`).

use std::collections::HashMap;

use composter_data::blocks;
use composter_world::{BlockPos, BlockState, Face, Position};

use super::Game;
use super::fluids::property;
use super::phys::Bx;
use crate::extension::DamageCause;
use crate::session::GameMode;

const DRIPSTONE: &str = "minecraft:pointed_dripstone";
/// Movement per tick (in blocks, on either axis) a sweet berry bush needs to prick.
const BERRY_MOVEMENT: f64 = 0.003;

/// Position of an entity the previous tick, for the berry bush's movement test.
pub(super) type Previous = HashMap<i32, (f64, f64)>;

fn is_dripstone(state: BlockState, direction: &str) -> bool {
    blocks::name(state) == Some(DRIPSTONE) && property(state, "vertical_direction") == Some(direction)
}

/// An upward pointed dripstone with its tip on top (`fallOn`'s condition).
pub(super) fn is_stalagmite_tip(state: BlockState) -> bool {
    is_dripstone(state, "up") && property(state, "thickness") == Some("tip")
}

fn is_tip(state: BlockState) -> bool {
    matches!(property(state, "thickness"), Some("tip" | "tip_merge"))
}

/// The cells `bx` overlaps (shrunk a little, like `checkInsideBlocks`).
pub(super) fn cells(bx: &Bx) -> impl Iterator<Item = BlockPos> {
    let shrink = 1.0e-5;
    let lo = |a: usize| (bx.min[a] + shrink).floor() as i32;
    let hi = |a: usize| (bx.max[a] - shrink).floor() as i32;
    let (x0, x1, y0, y1, z0, z1) = (lo(0), hi(0), lo(1), hi(1), lo(2), hi(2));
    (y0..=y1).flat_map(move |y| {
        (z0..=z1).flat_map(move |z| (x0..=x1).map(move |x| BlockPos::new(x, y, z)))
    })
}

/// What a living thing standing in `bx` at `feet` takes this tick from the blocks around it, as
/// `(cause, damage, block)` (the block is where the damage came from).
struct Hazards {
    cactus: Option<BlockPos>,
    berry: Option<BlockPos>,
    magma: Option<BlockPos>,
    eggs: Option<(BlockPos, BlockState)>,
}

impl Game {
    fn hazards_at(&self, bx: &Bx, feet: Position, sneaking: bool) -> Hazards {
        let mut found = Hazards { cactus: None, berry: None, magma: None, eggs: None };
        for pos in cells(bx) {
            let Some(state) = self.block_at(pos) else {
                continue;
            };
            match blocks::name(state) {
                Some("minecraft:cactus") => found.cactus = found.cactus.or(Some(pos)),
                Some("minecraft:sweet_berry_bush") if property(state, "age") != Some("0") => {
                    found.berry = found.berry.or(Some(pos));
                }
                _ => {}
            }
        }
        // `Entity.getOnPos`: the block 0.2 under the feet; only a creature standing on it is hurt.
        let grounded = feet.y - feet.y.floor() < 1.0e-3 || (feet.y - feet.y.floor() - 1.0).abs() < 1.0e-3;
        if !sneaking {
            let below = BlockPos::new(
                feet.x.floor() as i32,
                (feet.y - 0.2).floor() as i32,
                feet.z.floor() as i32,
            );
            if let Some(state) = self.block_at(below) {
                match blocks::name(state) {
                    Some("minecraft:magma_block") if grounded => found.magma = Some(below),
                    // The top of an egg is only 7/16 high. Use the entity's actual
                    // on-ground flag, not the full-height magma test, at the call site.
                    Some("minecraft:turtle_egg") => found.eggs = Some((below, state)),
                    _ => {}
                }
            }
        }
        found
    }

    /// One tick of block damage for every player and mob.
    pub(super) fn tick_block_hazards(&mut self) {
        let mut seen = Previous::new();
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if !p.here || p.closing || p.dead || p.game_mode == GameMode::Spectator {
                continue;
            }
            let (id, feet, sneaking) = (p.entity_id, p.position, p.sneaking);
            let bx = super::items::player_box(p);
            let hazards = self.hazards_at(&bx, feet, sneaking);
            if let Some((pos, state)) = hazards.eggs
                && p.loaded && p.on_ground && self.rides.vehicle(id).is_none()
                && !self.protected_spawn(i, pos)
            {
                self.step_on_turtle_eggs(pos, state);
            }
            let moved = self.moved_horizontally(id, feet);
            seen.insert(id, (feet.x, feet.z));
            if hazards.cactus.is_some() {
                self.damage_player(i, DamageCause::Cactus, 1.0);
            }
            if hazards.berry.is_some() && moved {
                self.damage_player(i, DamageCause::SweetBerryBush, 1.0);
            }
            if hazards.magma.is_some() {
                self.damage_player(i, DamageCause::HotFloor, 1.0);
            }
        }
        let ids: Vec<i32> = self.mobs.keys().copied().collect();
        for id in ids {
            let Some(mob) = self.mobs.get(&id).filter(|m| m.alive()) else {
                continue;
            };
            if !self.chunks.is_loaded(mob.position.chunk()) {
                continue;
            }
            let (bx, feet, name, immune) = (mob.bbox(), mob.position, mob.name, mob.fire_immune());
            let hazards = self.hazards_at(&bx, feet, false);
            if let Some((pos, state)) = hazards.eggs
                && mob.on_ground && self.rides.vehicle(id).is_none()
                && !matches!(name, "minecraft:turtle" | "minecraft:bat")
                && self.rule(composter_world::gamerules::Rule::MobGriefing)
            {
                self.step_on_turtle_eggs(pos, state);
            }
            let moved = self.moved_horizontally(id, feet);
            seen.insert(id, (feet.x, feet.z));
            // The vanilla exceptions: foxes and bees slip through berry bushes; a cactus hurts all.
            let berry_proof = matches!(name, "minecraft:fox" | "minecraft:bee");
            if hazards.cactus.is_some() {
                self.hurt_mob(id, feet, 1.0);
            }
            if hazards.berry.is_some() && moved && !berry_proof {
                self.hurt_mob(id, feet, 1.0);
            }
            if hazards.magma.is_some() && !immune {
                self.hurt_mob(id, feet, 1.0);
            }
        }
        self.hazard_prev = seen;
    }

    fn moved_horizontally(&self, id: i32, now: Position) -> bool {
        self.hazard_prev
            .get(&id)
            .is_some_and(|&(x, z)| (now.x - x).abs() >= BERRY_MOVEMENT || (now.z - z).abs() >= BERRY_MOVEMENT)
    }

    /// The cell of the block under player `i`'s feet (`Entity.getOnPos`).
    pub(super) fn player_pos_below(&self, i: usize) -> BlockPos {
        let at = self.players[i].position;
        BlockPos::new(at.x.floor() as i32, (at.y - 0.2).floor() as i32, at.z.floor() as i32)
    }

    /// `SpeleothemBlock.canSurvive`: the block behind the tip is solid on that side or the same kind
    /// of dripstone pointing the same way.
    fn dripstone_survives(&self, pos: BlockPos, state: BlockState) -> bool {
        let (tip, behind) = match property(state, "vertical_direction") {
            Some("down") => (Face::Down, Face::Up),
            _ => (Face::Up, Face::Down),
        };
        let Some(back) = self.block_at(behind.offset(pos)) else {
            return true;
        };
        composter_blocks::is_face_sturdy(back, tip)
            || (blocks::name(back) == Some(DRIPSTONE)
                && property(back, "vertical_direction") == property(state, "vertical_direction"))
    }

    /// `SpeleothemBlock.updateShape`: a dripstone whose support at `pos` changed schedules its tick
    /// (a stalactite after 2 ticks, a stalagmite after 1) when it can no longer survive.
    pub(super) fn dripstone_changed(&mut self, pos: BlockPos) {
        let below = Face::Down.offset(pos);
        if let Some(s) = self.block_at(below).filter(|s| is_dripstone(*s, "down"))
            && !self.dripstone_survives(below, s)
        {
            self.schedule_circuit_tick(below, 2);
        }
        let above = Face::Up.offset(pos);
        if let Some(s) = self.block_at(above).filter(|s| is_dripstone(*s, "up"))
            && !self.dripstone_survives(above, s)
        {
            self.schedule_circuit_tick(above, 1);
        }
    }

    /// `SpeleothemBlock.tick`: a stalagmite without support breaks; a stalactite falls with every
    /// block of the column down to its tip.
    pub(super) fn tick_dripstone(&mut self, pos: BlockPos, state: BlockState) {
        if is_dripstone(state, "up") {
            if !self.dripstone_survives(pos, state) {
                self.api_break_naturally(pos, None, true);
            }
            return;
        }
        let mut at = pos;
        let mut current = state;
        while is_dripstone(current, "down") {
            let Some(id) = self.spawn_falling_block(at, current) else {
                break;
            };
            if is_tip(current) {
                let size = (1 + pos.y - at.y).max(6);
                if let Some(e) = self.falling.get_mut(&id) {
                    e.hurt_entities = true;
                    e.fall_hurt_amount = size as f32;
                    e.fall_hurt_max = 40;
                }
                break;
            }
            at = Face::Down.offset(at);
            match self.block_at(at) {
                Some(next) => current = next,
                None => break,
            }
        }
    }
}
