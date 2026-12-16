//! Commit a resolved piston stroke and move players, mobs and dropped items in its path.
use std::collections::{HashMap, HashSet};

use composter_blocks::BlockView;
use composter_blocks::piston::{self, Stroke};
use composter_blocks::redstone::SignalView;
use composter_data::{blocks, loot::LootContext};
use composter_world::{BlockPos, BlockState, ChunkPos, Face, GameMode, PistonMotion};

use super::Game;
use super::blocks::ContainerFate;
use super::items::player_box;
use super::phys::{Bx, FULL, collide, origin, state_boxes, swept, visit_static_for};
use super::freezing::PowderSurface;
use crate::session::{Position, Velocity, ViewUpdate};

/// Redstone and the movement resolver see moving block entities as immovable
/// placeholders. A retracting piston finalizes the moving entity in its head cell
/// before attempting its pull, so that cell alone is returned as a removable head.
struct PistonView<'a> {
    game: &'a Game,
    retracting_head: Option<BlockPos>,
}
impl BlockView for PistonView<'_> {
    fn block(&self, pos: BlockPos) -> Option<BlockState> {
        if self.retracting_head == Some(pos) && self.game.chunks.pistons.cells.contains_key(&pos) {
            blocks::default_state("minecraft:piston_head")
        } else {
            self.game.physics_block_at(pos)
        }
    }
}
impl SignalView for PistonView<'_> {
    fn has_opaque_block_entity(&self, pos: BlockPos) -> bool {
        self.game.has_opaque_block_entity(pos)
    }
    fn comparator_output(&self, pos: BlockPos) -> u8 {
        self.game.comparator_output(pos)
    }
    fn analog_output(&self, pos: BlockPos) -> Option<u8> {
        self.game.analog_output(pos)
    }
}

impl Game {
    /// Breaking an extending piston removes its matching head even while the
    /// head is represented by a moving block entity. Other moving payloads
    /// stay independent of the piston that pushed them.
    pub(super) fn removal_partners(
        &self,
        pos: BlockPos,
        old: BlockState,
    ) -> Vec<(BlockPos, BlockState)> {
        if !matches!(
            blocks::name(old),
            Some("minecraft:piston" | "minecraft:sticky_piston" | "minecraft:moving_piston")
        ) {
            return composter_blocks::on_removed(self, pos, old);
        }
        struct RemovalView<'a>(&'a Game);
        impl BlockView for RemovalView<'_> {
            fn block(&self, pos: BlockPos) -> Option<BlockState> {
                let game = self.0;
                if let Some(cell) = game.chunks.pistons.cells.get(&pos)
                    && cell.extending
                    && cell.head.is_some()
                {
                    return Some(cell.state);
                }
                game.block_at(pos)
            }
        }
        let view = RemovalView(self);
        composter_blocks::on_removed(&view, pos, view.block(pos).unwrap_or(old))
    }
    /// Queries that use the vanilla block identity must see the placeholder
    /// throughout a stroke, even though storage already has the final block.
    pub(super) fn physics_block_at(&self, pos: BlockPos) -> Option<BlockState> {
        if let Some(cell) = self.chunks.pistons.cells.get(&pos) {
            Some(cell.placeholder)
        } else {
            self.chunks.block_at(pos)
        }
    }

    /// `PistonBaseBlock.checkIfExtend`: a piston that should move queues a block event; the
    /// stroke itself happens in the tick's block event phase ([`Game::run_piston_events`]).
    pub(super) fn update_piston(&mut self, pos: BlockPos, state: BlockState) {
        if self.chunks.pistons.cells.contains_key(&pos) {
            return;
        }
        let Some((stroke, _)) = self.plan_piston(pos, state) else {
            return;
        };
        let event = (pos, stroke.extending);
        if !self.redstone.piston_events.contains(&event) {
            self.redstone.piston_events.push_back(event);
        }
    }

    /// `ServerLevel.runBlockEvents` for pistons: `PistonBaseBlock.triggerEvent` re-reads the
    /// signal, so a pulse that ended before the event (a 0-tick pulse) does nothing.
    pub(super) fn run_piston_events(&mut self) {
        let mut budget = 65536;
        while let Some((pos, extending)) = self.redstone.piston_events.pop_front() {
            budget -= 1;
            if budget == 0 {
                self.redstone.piston_events.clear();
                break;
            }
            if let Some(state) = self.block_at(pos)
                && matches!(
                    blocks::name(state),
                    Some("minecraft:piston" | "minecraft:sticky_piston")
                )
                && !self.chunks.pistons.cells.contains_key(&pos)
                && let Some((stroke, dropping)) = self.plan_piston(pos, state)
                && stroke.extending == extending
            {
                self.fire_piston(pos, state, stroke, dropping);
            }
            self.settle_circuits();
        }
    }

    fn plan_piston(&self, pos: BlockPos, state: BlockState) -> Option<(Stroke, bool)> {
        self.plan_piston_with(pos, state, false)
    }

    /// `force_drop` plans the retraction that leaves the pulled block where it is.
    fn plan_piston_with(
        &self,
        pos: BlockPos,
        state: BlockState,
        force_drop: bool,
    ) -> Option<(Stroke, bool)> {
        let facing = piston::facing(state)?;
        let extended = blocks::properties(state).any(|p| p == ("extended", "true"));
        let front = facing.offset(pos);
        let payload = facing.offset(front);
        let dropping = force_drop
            || extended
            && blocks::name(state) == Some("minecraft:sticky_piston")
            && self
                .chunks
                .pistons
                .cells
                .get(&payload)
                .is_some_and(|c| c.extending && c.direction == facing);
        let view = PistonView {
            game: self,
            retracting_head: extended.then_some(front),
        };
        piston::stroke(&view, pos, state, dropping).map(|stroke| (stroke, dropping))
    }

    /// `BlockPistonExtendEvent` / `BlockPistonRetractEvent` (`PistonBaseBlock.moveBlocks` and the
    /// retraction branches of `triggerEvent`): the verdict on a planned stroke. A cancelled
    /// extension or retraction stays undone (the piston keeps its state and is asked again the next
    /// time something updates it); a cancelled sticky pull still retracts the head but leaves the
    /// block where it is (`None`).
    fn piston_allowed(&mut self, pos: BlockPos, stroke: &Stroke) -> Option<bool> {
        let facing = stroke.facing;
        let pulling = !stroke.extending && !stroke.moving.is_empty();
        let listed = if stroke.extending || pulling {
            let head = (!stroke.extending).then(|| facing.offset(pos));
            let view = PistonView {
                game: self,
                retracting_head: head,
            };
            piston::event_blocks(&view, pos, facing, stroke.extending, head)
        } else {
            Vec::new()
        };
        let mut nums = vec![
            self.dim.index() as f64,
            f64::from(pos.x),
            f64::from(pos.y),
            f64::from(pos.z),
            f64::from(facing as u8),
            f64::from(u8::from(stroke.extending)),
            listed.len() as f64,
        ];
        for at in &listed {
            nums.extend([f64::from(at.x), f64::from(at.y), f64::from(at.z)]);
        }
        if !self.occur("piston", Vec::new(), &mut nums) {
            return Some(true);
        }
        if pulling { None } else { Some(false) }
    }

    fn fire_piston(&mut self, pos: BlockPos, state: BlockState, stroke: Stroke, dropping: bool) {
        let (stroke, dropping) = if self.wants(crate::extension::interest::PISTON) {
            match self.piston_allowed(pos, &stroke) {
                Some(true) => (stroke, dropping),
                Some(false) => return,
                None => match self.plan_piston_with(pos, state, true) {
                    Some((plain, _)) => (plain, true),
                    None => return,
                },
            }
        } else {
            (stroke, dropping)
        };
        let animation = ViewUpdate::PistonStroke {
            pos,
            piston: state,
            facing: stroke.facing,
            extending: stroke.extending,
            leave_pushed_block: dropping,
            moved: stroke.moving.clone().into(),
            settled: stroke.changes.clone().into(),
        };
        for player in &mut self.players {
            if player.sent_chunks.contains(&pos.chunk()) {
                player.send(animation.clone());
            }
        }
        self.cancel_circuit_tick(pos);
        let shulkers: Vec<_> = stroke
            .popped
            .iter()
            .map(|&(at, block)| self.shulker_item(at, block))
            .collect();
        let applied = self.apply_block_changes_queued(&stroke.changes, ContainerFate::Drop);
        self.begin_piston_motion(pos, &stroke, dropping);
        self.flush_piston_snapshots();
        for &(at, _) in &stroke.moving {
            // The native moving-piston transition also changes a cell where two
            // consecutive blocks had identical states. Notify its observers once.
            self.notify_observers(at);
        }
        for (&(at, block), shulker) in stroke.popped.iter().zip(shulkers) {
            if let Some(item) = shulker {
                self.spawn_block_drop(at, item);
            } else {
                self.drop_loot(at, block, &LootContext::player(None, false, 0), &applied);
            }
        }
        self.block_sound(
            pos,
            if stroke.extending {
                "block.piston.extend"
            } else {
                "block.piston.contract"
            },
            0.5,
            0.7,
            None,
        );
    }

    fn begin_piston_motion(&mut self, base: BlockPos, stroke: &Stroke, dropping: bool) {
        let front = stroke.facing.offset(base);
        if dropping {
            self.chunks.cancel_piston(stroke.facing.offset(front));
        }
        // Install tickers in native order: retracting head first, payloads in
        // reverse resolver order, extending head last.
        let mut add = |pos, state, source| {
            if self.chunks.block_at(pos) == Some(state) {
                self.chunks.cancel_piston(pos);
                let motion = PistonMotion {
                    pos,
                    state,
                    source,
                    facing: stroke.facing,
                    extending: stroke.extending,
                    step: 0,
                    current_step: 0,
                    base: Some(base),
                    order: self.chunks.next_tick_order,
                };
                self.chunks.next_tick_order = self.chunks.next_tick_order.saturating_add(1);
                self.chunks
                    .edit(pos.chunk())
                    .unwrap()
                    .moving_pistons
                    .push(motion);
                self.chunks.pistons.install(motion);
            }
        };
        let final_base = stroke.changes.iter().find(|c| c.0 == base).unwrap().1;
        if !stroke.extending {
            add(base, final_base, true);
        }
        for &(pos, state) in stroke.moving.iter().rev() {
            if !stroke.extending || pos != front {
                add(pos, state, false);
            }
        }
        if stroke.extending {
            let head = stroke.moving.last().unwrap().1;
            add(front, head, true);
        }
    }

    /// Check the same swept body against terrain and active pistons. One block
    /// (including all of its component boxes) counts as one shape.
    pub(super) fn collision_rejects_walk(&self, player: usize, motion: [f64; 3]) -> bool {
        let p = &self.players[player];
        if p.game_mode == GameMode::Spectator || motion == [0.; 3] {
            return false;
        }
        let old = player_box(p);
        let slack = -f64::from(1e-5_f32);
        let start = old.inflate(slack, slack, slack);
        let end = start.translate(motion);
        let mut owners = HashMap::<BlockPos, (bool, bool)>::new();
        let mut obstacles = Vec::new();
        let mut region = swept(&old, motion);
        region.max[1] += f64::from(0.6_f32);
        // With movement checks disabled, a single request can span arbitrary
        // coordinates. Bound the scan; even then check the destination shape.
        // Two accepted moves can be up to 2 * sqrt(300 * 5) blocks apart.
        let sweep = motion.iter().all(|d| d.abs() <= 80.0);
        let area = if sweep { &region } else { &end };
        let mut collect = |owner, bx: Bx| {
            let before = start.intersects(&bx);
            let after = end.intersects(&bx);
            if before || after {
                let overlaps = owners.entry(owner).or_default();
                overlaps.0 |= before;
                overlaps.1 |= after;
            }
            obstacles.push(bx);
        };
        // Unloaded chunks have no known collider. In particular a long move
        // with the gamerule off must not invent walls at the view boundary.
        visit_static_for(area, |pos| {
            Some(if self.chunks.pistons.cells.contains_key(&pos) {
                BlockState::AIR
            } else {
                self.chunks.block_at(pos).unwrap_or(BlockState::AIR)
            })
        }, self.player_powder_surface(player), &mut collect);
        self.chunks.pistons.visit(area, None, collect);
        // A block's composite VoxelShape is one collider: a player may leave or
        // move within a shape that already intersected them at packet start.
        if owners.values().any(|&(before, after)| after && !before) {
            return true;
        }
        if !sweep || p.game_mode == GameMode::Creative || obstacles.is_empty() {
            return false;
        }
        let mut allowed = collide(&old, motion, &obstacles);
        let landed = motion[1] < 0. && allowed[1] != motion[1];
        if (landed || p.on_ground) && (allowed[0] != motion[0] || allowed[2] != motion[2]) {
            let grounded = old.translate([0., if landed { allowed[1] } else { 0. }, 0.]);
            allowed = super::phys::step_up(&grounded, motion, allowed, &region, &obstacles);
        }
        // The native moved-wrongly check discards its vertical residual.
        let horizontal = (allowed[0] - motion[0]).powi(2) + (allowed[2] - motion[2]).powi(2);
        if horizontal <= 0.0625 {
            return false;
        }
        let mut embedded = false;
        self.visit_collision(&old, None, |_, bx| embedded |= old.intersects(&bx));
        !embedded
    }

    pub(super) fn gather_collision(&self, region: &Bx, noclip: Option<Face>, out: &mut Vec<Bx>) {
        self.visit_collision(region, noclip, |_, bx| out.push(bx));
    }

    pub(super) fn visit_collision(
        &self,
        region: &Bx,
        noclip: Option<Face>,
        visit: impl FnMut(BlockPos, Bx),
    ) {
        self.visit_collision_for(region, noclip, None, visit);
    }

    pub(super) fn visit_collision_for(
        &self,
        region: &Bx,
        noclip: Option<Face>,
        powder: Option<PowderSurface>,
        mut visit: impl FnMut(BlockPos, Bx),
    ) {
        visit_static_for(
            region,
            |pos| {
                if self.chunks.pistons.cells.contains_key(&pos) {
                    Some(BlockState::AIR)
                } else {
                    self.chunks.block_at(pos)
                }
            },
            powder,
            &mut visit,
        );
        self.chunks.pistons.visit(region, noclip, visit);
    }

    /// Entity.checkSupportingBlock first checks the thin slice at the new feet. When
    /// stepping off a support, the previous horizontal footprint gets a second chance.
    pub(super) fn supporting_block(
        &self,
        bx: Bx,
        moved: [f64; 3],
        was_unsupported: bool,
        noclip: Option<Face>,
    ) -> Option<BlockPos> {
        self.supporting_block_for(bx, moved, was_unsupported, noclip, None)
    }

    pub(super) fn supporting_block_for(
        &self,
        bx: Bx,
        moved: [f64; 3],
        was_unsupported: bool,
        noclip: Option<Face>,
        powder: Option<PowderSurface>,
    ) -> Option<BlockPos> {
        let mut feet = bx;
        feet.max[1] = feet.min[1];
        feet.min[1] -= 1e-6;
        let center = [
            (bx.min[0] + bx.max[0]) * 0.5,
            bx.min[1],
            (bx.min[2] + bx.max[2]) * 0.5,
        ];
        let find = |area: Bx| {
            let mut best = None;
            self.visit_collision_for(&area, noclip, powder, |pos, block| {
                if area.intersects(&block) {
                    let at = origin(pos);
                    let distance: f64 = (0..3).map(|a| (center[a] - at[a] - 0.5).powi(2)).sum();
                    // BlockPos.compareTo orders y, z, x, preferring the greater on ties.
                    let key = (pos.y, pos.z, pos.x);
                    if best.is_none_or(|(d, k, _)| distance < d || distance == d && key > k) {
                        best = Some((distance, key, pos));
                    }
                }
            });
            best.map(|(_, _, pos)| pos)
        };
        find(feet).or_else(|| {
            if was_unsupported || (moved[0] == 0. && moved[2] == 0.) {
                None
            } else {
                find(feet.translate([-moved[0], 0., -moved[2]]))
            }
        })
    }

    pub(super) fn tick_pistons(&mut self) {
        if self.chunks.pistons.order.is_empty() {
            return;
        }
        let mut deltas = HashMap::<i32, [f64; 3]>::new();
        // Keep positions in installation order. Other tickers see the updated progress
        // of earlier ones and the old progress of later ones.
        let order = std::mem::take(&mut self.chunks.pistons.order);
        for pos in order {
            if self.chunks.pistons_paused(pos.chunk()) {
                self.chunks.pistons.order.push(pos);
                continue;
            }
            let cell = self.chunks.pistons.cells[&pos];
            if cell.step == 2 {
                self.chunks.cancel_piston(pos);
                if blocks::name(cell.state) == Some("minecraft:observer") {
                    self.pulse_moved_observer(pos);
                }
                self.notify_circuits(pos);
                continue;
            }
            self.tick_moving_cell(cell, &mut deltas);
            // Java serializes progressO: advance the disk snapshot to the phase
            // that just performed its push, before advancing the live geometry.
            let record = self
                .chunks
                .edit(pos.chunk())
                .unwrap()
                .moving_pistons
                .iter_mut()
                .find(|m| m.pos == pos)
                .expect("ticker has a chunk snapshot");
            record.step = cell.step;
            record.current_step = cell.step + 1;
            self.chunks.pistons.view_dirty.insert(pos.chunk());
            self.chunks.pistons.cells.get_mut(&pos).unwrap().step += 1;
            self.chunks.pistons.order.push(pos);
        }
    }

    pub(super) fn flush_piston_snapshots(&mut self) {
        let mut changed: Vec<_> = self.chunks.pistons.view_dirty.drain().collect();
        changed.sort_unstable_by_key(|p| (p.x, p.z));
        for pos in changed {
            if let Some(chunk) = self.chunks.get(pos) {
                for p in &mut self.players {
                    if p.sent_chunks.contains(&pos) {
                        p.send(ViewUpdate::PistonChunkUpdate(chunk.clone()));
                    }
                }
            }
        }
    }

    fn tick_moving_cell(&mut self, cell: MovingCell, deltas: &mut HashMap<i32, [f64; 3]>) {
        let shape = PushShape::new(cell);
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if !p.here || p.dead || p.game_mode == GameMode::Spectator {
                continue;
            }
            let mut body = Body {
                id: p.entity_id,
                bx: player_box(p),
                pos: p.position,
                grounded: p.on_ground,
                support: p.supporting_block,
                velocity: None,
                no_physics: false,
                living: true,
            };
            shape.apply(self, &mut body, deltas);
            let p = &mut self.players[i];
            if p.position != body.pos {
                p.position = body.pos;
                p.send(ViewUpdate::Teleport {
                    position: p.position,
                    rotation: p.rotation,
                });
                if p.center != Some(p.position.chunk()) {
                    p.view_dirty = true;
                }
            }
            p.on_ground = body.grounded;
            p.supporting_block = body.support;
        }
        let ids: Vec<_> = self.mobs.keys().copied().collect();
        for id in ids {
            let mob = &self.mobs[&id];
            let mut body = Body {
                id,
                bx: mob.bbox(),
                pos: mob.position,
                grounded: mob.on_ground,
                support: None,
                velocity: Some(mob.velocity),
                living: true,
                no_physics: false,
            };
            shape.apply(self, &mut body, deltas);
            let mob = self.mobs.get_mut(&id).unwrap();
            mob.position = body.pos;
            mob.on_ground = body.grounded;
            mob.velocity = body.velocity.unwrap();
        }
        let ids: Vec<_> = self.items.keys().copied().collect();
        for id in ids {
            let item = &self.items[&id];
            let mut body = Body {
                id,
                bx: item.bbox(),
                pos: item.position,
                grounded: item.on_ground,
                support: item.supporting_block,
                velocity: Some(item.velocity),
                no_physics: item.no_physics,
                living: false,
            };
            shape.apply(self, &mut body, deltas);
            let item = self.items.get_mut(&id).unwrap();
            item.position = body.pos;
            item.on_ground = body.grounded;
            item.supporting_block = body.support;
            let velocity = body.velocity.unwrap();
            if velocity != item.velocity {
                item.velocity = velocity;
                item.velocity_dirty = true;
            }
        }
    }
}

#[derive(Default)]
pub(super) struct MovingPistons {
    cells: HashMap<BlockPos, MovingCell>,
    order: Vec<BlockPos>,
    view_dirty: HashSet<ChunkPos>,
}

impl MovingPistons {
    /// Only a settled full payload (or the completed retracting source) fills
    /// the whole unit cube at its owner position.
    pub(super) fn collision_full(&self, pos: BlockPos) -> Option<bool> {
        let cell = self.cells.get(&pos)?;
        Some(
            cell.step == 2
                && (cell.head.is_some_and(|h| h.extended_base.is_some())
                    || blocks::is_solid_full_cube(cell.state)),
        )
    }

    fn install(&mut self, saved: PistonMotion) {
        self.cells.insert(saved.pos, MovingCell::from_saved(saved));
        self.order.push(saved.pos);
        self.view_dirty.insert(saved.pos.chunk());
    }
    pub(super) fn restore_chunk(&mut self, chunk: &composter_world::Chunk, next_order: &mut u64) {
        if chunk.moving_pistons.is_empty() {
            return;
        }
        for &motion in &chunk.moving_pistons {
            if motion.pos.chunk() != chunk.pos
                || motion.step > 2
                || self.cells.contains_key(&motion.pos)
            {
                continue;
            }
            self.install(motion);
            *next_order = (*next_order).max(motion.order.saturating_add(1));
        }
        // A freshly loaded chunk can contain a ticker older than every resident
        // ticker. Position breaks ties for records from independently made saves.
        self.order
            .sort_unstable_by_key(|p| (self.cells[p].order, *p));
    }

    pub(super) fn remove(&mut self, pos: BlockPos) -> bool {
        if self.cells.remove(&pos).is_some() {
            self.order.retain(|&p| p != pos);
            self.view_dirty.insert(pos.chunk());
            return true;
        }
        false
    }

    pub(super) fn unload(&mut self, chunks: &[ChunkPos]) {
        self.cells.retain(|pos, _| !chunks.contains(&pos.chunk()));
        self.order.retain(|pos| self.cells.contains_key(pos));
    }

    pub(super) fn visit(
        &self,
        region: &Bx,
        noclip: Option<Face>,
        mut visit: impl FnMut(BlockPos, Bx),
    ) {
        if self.cells.is_empty() {
            return;
        }
        // A translated head rod or tall payload can reach outside the owning cell.
        let lo = region.min.map(|v| (v - 3.).ceil() as i32);
        let hi = region.max.map(|v| (v + 2.).floor() as i32);
        let cells_in_region = (0..3)
            .map(|a| i64::from(hi[a]) - i64::from(lo[a]) + 1)
            .fold(1i64, i64::saturating_mul);
        let mut append = |cell: &MovingCell| {
            let at = origin(cell.pos);
            if let Some(base) = cell.head.and_then(|h| h.extended_base) {
                for bx in state_boxes(base, at) {
                    visit(cell.pos, bx);
                }
            }
            if cell.step < 2 && noclip == Some(cell.direction) {
                return;
            }
            let state = cell.head.map_or(cell.state, |h| {
                let short = h.extended_base.is_none() != (cell.step == 2);
                if short { h.short } else { h.long }
            });
            for bx in state_boxes(state, cell.at()) {
                visit(cell.pos, bx);
            }
        };
        if self.cells.len() as i64 <= cells_in_region {
            for cell in self.cells.values() {
                let pos = [cell.pos.x, cell.pos.y, cell.pos.z];
                if (0..3).all(|a| (lo[a]..=hi[a]).contains(&pos[a])) {
                    append(cell);
                }
            }
        } else {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    for x in lo[0]..=hi[0] {
                        if let Some(cell) = self.cells.get(&BlockPos::new(x, y, z)) {
                            append(cell);
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct HeadShapes {
    long: BlockState,
    short: BlockState,
    extended_base: Option<BlockState>,
}

#[derive(Clone, Copy)]
struct MovingCell {
    placeholder: BlockState,
    pos: BlockPos,
    state: BlockState,
    direction: Face,
    extending: bool,
    head: Option<HeadShapes>,
    step: u8,
    order: u64,
}

impl MovingCell {
    fn from_saved(motion: PistonMotion) -> Self {
        let (opposite, facing) = match motion.facing {
            Face::Down => (Face::Up, "down"),
            Face::Up => (Face::Down, "up"),
            Face::West => (Face::East, "west"),
            Face::East => (Face::West, "east"),
            Face::North => (Face::South, "north"),
            Face::South => (Face::North, "south"),
        };
        let head = motion.source.then(|| {
            let head = |short| {
                blocks::state_from_properties(
                    "minecraft:piston_head",
                    &[("facing", facing), ("short", short)],
                )
                .unwrap()
            };
            HeadShapes {
                long: head("false"),
                short: head("true"),
                extended_base: if motion.extending {
                    None
                } else {
                    blocks::name(motion.state).and_then(|name| {
                        blocks::state_from_properties(
                            name,
                            &[("facing", facing), ("extended", "true")],
                        )
                    })
                },
            }
        });
        Self {
            pos: motion.pos,
            placeholder: composter_data::piston::placeholder(&motion),
            state: motion.state,
            direction: if motion.extending {
                motion.facing
            } else {
                opposite
            },
            extending: motion.extending,
            head,
            step: motion.step,
            order: motion.order,
        }
    }

    fn at(self) -> [f64; 3] {
        let mut at = origin(self.pos);
        let (axis, sign) = axis_sign(self.direction);
        at[axis] += sign * (0.5 * f64::from(self.step) - 1.0);
        at
    }
}

fn axis_sign(direction: Face) -> (usize, f64) {
    match direction {
        Face::East => (0, 1.),
        Face::West => (0, -1.),
        Face::Up => (1, 1.),
        Face::Down => (1, -1.),
        Face::South => (2, 1.),
        Face::North => (2, -1.),
    }
}

struct Body {
    id: i32,
    bx: Bx,
    pos: Position,
    grounded: bool,
    support: Option<BlockPos>,
    velocity: Option<Velocity>, // Players report their velocity from the client.
    living: bool,
    no_physics: bool,
}

struct PushShape {
    cell: MovingCell,
    axis: usize,
    sign: f64,
    swept_bounds: Option<Bx>,
    edges: Vec<Bx>,
    honey: Option<Bx>,
    slime: bool,
}

impl PushShape {
    fn new(cell: MovingCell) -> Self {
        let (axis, sign) = axis_sign(cell.direction);
        let at = cell.at();
        let state = match cell.head {
            Some(h) if h.extended_base.is_some() => {
                if cell.step == 0 {
                    h.long
                } else {
                    h.short
                }
            }
            _ => cell.state,
        };
        let mut swept_bounds = None::<Bx>;
        let mut edges = Vec::new();
        let mut delta = [0.; 3];
        delta[axis] = 0.5 * sign;
        for bx in state_boxes(state, at) {
            let area = swept(&bx, delta);
            let bounds = swept_bounds.get_or_insert(area);
            for a in 0..3 {
                bounds.min[a] = bounds.min[a].min(area.min[a]);
                bounds.max[a] = bounds.max[a].max(area.max[a]);
            }
            let mut face = bx;
            if sign > 0. {
                face.min[axis] = face.max[axis];
            } else {
                face.max[axis] = face.min[axis];
            }
            edges.push(swept(&face, delta));
        }
        let honey = if axis != 1 && blocks::name(state) == Some("minecraft:honey_block") {
            swept_bounds.map(|bounds| Bx {
                min: [at[0], bounds.max[1], at[2]],
                max: [at[0] + 1., at[1] + 1.500001, at[2] + 1.],
            })
        } else {
            None
        };
        Self {
            cell,
            axis,
            sign,
            swept_bounds,
            edges,
            honey,
            slime: blocks::name(state) == Some("minecraft:slime_block"),
        }
    }

    fn apply(&self, game: &Game, body: &mut Body, deltas: &mut HashMap<i32, [f64; 3]>) {
        let candidate = self.swept_bounds.is_some_and(|b| b.intersects(&body.bx));
        if candidate {
            if self.slime
                && let Some(v) = &mut body.velocity
            {
                *axis_velocity(v, self.axis) = self.sign;
            }
            let amount = self
                .edges
                .iter()
                .filter(|e| e.intersects(&body.bx))
                .map(|edge| self.overlap(edge, &body.bx, self.sign))
                .fold(0., f64::max);
            if amount > 0. {
                self.move_body(game, body, deltas, self.sign * (amount.min(0.5) + 0.01));
                if self.cell.head.is_some_and(|h| h.extended_base.is_some()) {
                    let base = FULL.translate(origin(self.cell.pos));
                    if base.intersects(&body.bx) {
                        let mut inside = body.bx;
                        for a in 0..3 {
                            inside.min[a] = inside.min[a].max(base.min[a]);
                            inside.max[a] = inside.max[a].min(base.max[a]);
                        }
                        let distance = self.overlap(&base, &body.bx, -self.sign) + 0.01;
                        let inside_distance = self.overlap(&base, &inside, -self.sign) + 0.01;
                        if (distance - inside_distance).abs() < 0.01 {
                            self.move_body(
                                game,
                                body,
                                deltas,
                                -self.sign * (distance.min(0.5) + 0.01),
                            );
                        }
                    }
                }
            }
        }
        if let Some(top) = self.honey
            && body.grounded
            && top.intersects(&body.bx)
            && (body.support == Some(self.cell.pos)
                || ((top.min[0]..=top.max[0]).contains(&body.pos.x)
                    && (top.min[2]..=top.max[2]).contains(&body.pos.z)))
        {
            self.move_body(game, body, deltas, self.sign * 0.5);
        }
    }

    fn overlap(&self, edge: &Bx, bx: &Bx, sign: f64) -> f64 {
        if sign > 0. {
            edge.max[self.axis] - bx.min[self.axis]
        } else {
            bx.max[self.axis] - edge.min[self.axis]
        }
    }

    fn move_body(
        &self,
        game: &Game,
        body: &mut Body,
        deltas: &mut HashMap<i32, [f64; 3]>,
        distance: f64,
    ) {
        if body.no_physics {
            let mut d = [0.; 3];
            d[self.axis] = distance;
            body.translate(d);
            return;
        }
        let accumulated = &mut deltas.entry(body.id).or_default()[self.axis];
        let limited = (*accumulated + distance).clamp(-0.51, 0.51) - *accumulated;
        *accumulated += limited;
        if limited.abs() <= f64::from(1e-5_f32) {
            return;
        }
        let mut motion = [0.; 3];
        motion[self.axis] = limited;
        let mut obstacles = Vec::new();
        game.gather_collision(
            &swept(&body.bx, motion),
            Some(self.cell.direction),
            &mut obstacles,
        );
        let mut moved = collide(&body.bx, motion, &obstacles);
        if body.living && body.grounded && self.axis != 1 && moved[self.axis] != limited {
            let mut region = swept(&body.bx, motion);
            region.min[1] -= f64::from(1e-5_f32);
            region.max[1] += f64::from(0.6_f32);
            obstacles.clear();
            game.gather_collision(&region, Some(self.cell.direction), &mut obstacles);
            moved = super::phys::step_up(&body.bx, motion, moved, &region, &obstacles);
        }
        body.translate(moved);
        if self.axis == 1 || !body.living {
            let was_unsupported = body.grounded && body.support.is_none();
            body.grounded = self.axis == 1 && limited < 0. && limited != moved[1];
            body.support = body
                .grounded
                .then(|| {
                    game.supporting_block(
                        body.bx,
                        moved,
                        was_unsupported,
                        Some(self.cell.direction),
                    )
                })
                .flatten();
        }
        if let Some(v) = &mut body.velocity {
            let component = axis_velocity(v, self.axis);
            if self.axis != 1 && (limited - moved[self.axis]).abs() >= 1e-5 {
                *component = 0.0;
            } else if self.axis == 1 && limited != moved[1] {
                let restitution = if body.grounded && -*component > 0.04 {
                    body.support
                        .filter(|p| !game.chunks.pistons.cells.contains_key(p))
                        .and_then(|p| game.chunks.block_at(p))
                        .and_then(blocks::name)
                        .map_or(0., |name| match name {
                            "minecraft:slime_block" => 0.8_f32,
                            "minecraft:shelf_mushroom" => 0.75 * 0.8_f32,
                            bed if bed.ends_with("_bed") => 0.75 * 0.8_f32,
                            _ => 0.,
                        })
                } else {
                    0.
                };
                *component = if restitution > 0. {
                    if body.living {
                        -*component * f64::from(restitution / 0.8)
                    } else {
                        let portion = moved[1] / *component;
                        (portion * 0.04 - *component)
                            * (1.0 + portion * (f64::from(0.98_f32) - 1.0))
                            * f64::from(restitution)
                    }
                } else {
                    0.
                };
            }
            let speed = game.item_speed_factor(body.pos, body.support);
            v.x *= speed;
            v.z *= speed;
        }
    }
}

impl Body {
    fn translate(&mut self, moved: [f64; 3]) {
        self.bx = self.bx.translate(moved);
        self.pos.x += moved[0];
        self.pos.y += moved[1];
        self.pos.z += moved[2];
    }
}

fn axis_velocity(velocity: &mut Velocity, axis: usize) -> &mut f64 {
    match axis {
        0 => &mut velocity.x,
        1 => &mut velocity.y,
        _ => &mut velocity.z,
    }
}
