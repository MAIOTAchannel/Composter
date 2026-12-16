//! End gateways (`EndGatewayFeature`, `TheEndGatewayBlock`, `TheEndGatewayBlockEntity`).
//!
//! A gateway block carries its exit (`exit_portal`). The first time somebody uses a gateway
//! that has none, the exit is searched like vanilla does: 1024 blocks away along the gateway's
//! direction, stepping back over non-empty chunks and forward over empty ones; the closest end
//! stone with free space above it in that chunk, or a new island at height 75; then the tallest
//! block around it, 10 above, where a return gateway with the known exit is built. Players that
//! stand inside the block are moved to the exit, then the gateway cools down for 40 ticks.
//! Items, mobs, experience orbs and projectiles inside the block go through it too (the
//! entity portal events fire; the gateway's cooldown covers everybody).

use composter_data::blocks;
use composter_world::{BlockEntity, BlockPos, BlockState, ChunkPos, EndGateway, HeightmapKind};

use super::Game;
use super::blocks::ContainerFate;
use crate::session::{GameMode, Position};

const COOLDOWN_TICKS: u64 = 40;
const DISTANCE: f64 = 1024.0;
const HEIGHT_ABOVE_SURFACE: i32 = 10;

/// `findExitPortalXZPosTentative` without the chunk checks: the direction of the gateway from
/// the world centre, scaled to 1024 blocks. `None` for a gateway at the centre.
pub(in crate::game) fn exit_direction(gateway: BlockPos) -> [f64; 2] {
    let (x, z) = (f64::from(gateway.x), f64::from(gateway.z));
    let len = (x * x + z * z).sqrt();
    if len < 1.0e-5 {
        [0.0, 0.0]
    } else {
        [x / len, z / len]
    }
}

/// `findTallestBlock`: the highest full cube in the columns within `dist` of `around`
/// (excluding `around`'s own column unless `allow_bedrock`, and bedrock unless `allow_bedrock`).
pub(in crate::game) fn tallest_block(
    state_at: &dyn Fn(BlockPos) -> Option<BlockState>,
    around: BlockPos,
    dist: i32,
    allow_bedrock: bool,
    min_y: i32,
    max_y: i32,
) -> BlockPos {
    let mut tallest: Option<BlockPos> = None;
    for xd in -dist..=dist {
        for zd in -dist..=dist {
            if xd == 0 && zd == 0 && !allow_bedrock {
                continue;
            }
            let floor = tallest.map_or(min_y, |t| t.y);
            let mut y = max_y;
            while y > floor {
                let pos = BlockPos::new(around.x + xd, y, around.z + zd);
                if let Some(state) = state_at(pos)
                    && full_cube(state)
                    && (allow_bedrock || blocks::name(state) != Some("minecraft:bedrock"))
                {
                    tallest = Some(pos);
                    break;
                }
                y -= 1;
            }
        }
    }
    tallest.unwrap_or(around)
}

/// `isCollisionShapeFullBlock`.
fn full_cube(state: BlockState) -> bool {
    let boxes = blocks::collision_boxes(state);
    boxes.len() == 1
        && boxes[0].min_x <= 0.0
        && boxes[0].min_y <= 0.0
        && boxes[0].min_z <= 0.0
        && boxes[0].max_x >= 1.0
        && boxes[0].max_y >= 1.0
        && boxes[0].max_z >= 1.0
}

impl Game {
    /// `DragonEggBlock.teleport`: a clicked dragon egg hops to a random nearby empty block (up to
    /// 1000 tries within +-15 horizontally and +-7 vertically, onto an empty block with something below it
    /// inside the world border and build height). Returns whether `pos` was an egg.
    pub(super) fn teleport_dragon_egg(&mut self, pos: BlockPos) -> bool {
        let Some(state) = self.block_at(pos) else {
            return false;
        };
        if blocks::name(state) != Some("minecraft:dragon_egg") {
            return false;
        }
        for _ in 0..1000 {
            let dx = self.rng.below(16) as i32 - self.rng.below(16) as i32;
            let dy = self.rng.below(8) as i32 - self.rng.below(8) as i32;
            let dz = self.rng.below(16) as i32 - self.rng.below(16) as i32;
            let to = BlockPos::new(pos.x + dx, pos.y + dy, pos.z + dz);
            // The target must be empty over something that is not air (an unloaded cell reads as
            // air), inside the world border and the build height.
            let below = BlockPos::new(to.x, to.y - 1, to.z);
            if to == pos
                || !self.block_at(to).is_some_and(|b| b.is_air())
                || self.block_at(below).is_none_or(|b| b.is_air())
                || !self.in_border(f64::from(to.x), f64::from(to.z))
                || !(self.dim.min_y()..self.dim.min_y() + self.dim.height()).contains(&to.y)
            {
                continue;
            }
            self.apply_block_changes(&[(pos, BlockState::AIR), (to, state)], ContainerFate::Discard);
            return true;
        }
        true
    }

    fn gateway_data(&self, pos: BlockPos) -> EndGateway {
        match self.chunks.get(pos.chunk()).and_then(|c| c.block_entity(pos)) {
            Some(BlockEntity::EndGateway(g)) => g.clone(),
            _ => EndGateway::default(),
        }
    }

    fn set_gateway_data(&mut self, pos: BlockPos, data: EndGateway) {
        if let Some(chunk) = self.chunks.edit(pos.chunk()) {
            chunk.set_block_entity(pos, Some(BlockEntity::EndGateway(data)));
        }
    }

    /// `EndGatewayFeature.place`: the gateway block with its bedrock cross and clear air.
    /// With `exit`, the gateway leads there (`exact`: to that very block).
    pub(super) fn spawn_end_gateway(&mut self, origin: BlockPos, exit: Option<(BlockPos, bool)>) {
        let bedrock = blocks::default_state("minecraft:bedrock");
        let gateway = blocks::default_state("minecraft:end_gateway");
        let mut changes = Vec::new();
        for dx in -1..=1i32 {
            for dy in -2..=2i32 {
                for dz in -1..=1i32 {
                    let same_x = dx == 0;
                    let same_y = dy == 0;
                    let same_z = dz == 0;
                    let end = dy.abs() == 2;
                    let pos = BlockPos::new(origin.x + dx, origin.y + dy, origin.z + dz);
                    let state = if same_x && same_y && same_z {
                        gateway
                    } else if same_y {
                        Some(BlockState::AIR)
                    } else if end && same_x && same_z || (same_x || same_z) && !end {
                        bedrock
                    } else {
                        Some(BlockState::AIR)
                    };
                    if let Some(state) = state {
                        changes.push((pos, state));
                    }
                }
            }
        }
        self.apply_block_changes(&changes, ContainerFate::Discard);
        self.set_gateway_data(
            origin,
            EndGateway {
                age: 0,
                exit_portal: exit.map(|(p, _)| [p.x, p.y, p.z]),
                exact_teleport: exit.is_some_and(|(_, exact)| exact),
            },
        );
    }

    fn state_for_search(&self, pos: BlockPos) -> Option<BlockState> {
        self.block_at(pos)
    }

    /// `isChunkEmpty`: loads the chunk and looks for any block in it.
    fn chunk_is_empty(&mut self, x: f64, z: f64) -> bool {
        let pos = ChunkPos {
            x: (x / 16.0).floor() as i32,
            z: (z / 16.0).floor() as i32,
        };
        if !self.chunks.ensure(pos) {
            return false;
        }
        self.chunks.get(pos).is_none_or(|c| {
            c.heightmap(HeightmapKind::MotionBlocking)
                .iter()
                .all(|h| *h == 0)
        })
    }

    /// `findOrCreateValidTeleportPos`.
    fn find_or_create_teleport_pos(&mut self, gateway: BlockPos) -> BlockPos {
        let [dx, dz] = exit_direction(gateway);
        let (mut x, mut z) = (dx * DISTANCE, dz * DISTANCE);
        let mut limit = 16;
        while !self.chunk_is_empty(x, z) && limit > 0 {
            limit -= 1;
            x -= dx * 16.0;
            z -= dz * 16.0;
        }
        let mut limit = 16;
        while self.chunk_is_empty(x, z) && limit > 0 {
            limit -= 1;
            x += dx * 16.0;
            z += dz * 16.0;
        }
        let chunk = ChunkPos {
            x: (x / 16.0).floor() as i32,
            z: (z / 16.0).floor() as i32,
        };
        let found = self.valid_spawn_in_chunk(chunk);
        let pos = match found {
            Some(p) => p,
            None => {
                let at = BlockPos::new((x + 0.5).floor() as i32, 75, (z + 0.5).floor() as i32);
                self.place_end_island(at);
                at
            }
        };
        let (min_y, max_y) = (self.dim.min_y(), self.dim.min_y() + self.dim.height() - 1);
        let game = &*self;
        tallest_block(&|p| game.state_for_search(p), pos, 16, true, min_y, max_y)
    }

    /// `findValidSpawnInChunk`: the end stone closest to the origin with two free blocks above.
    fn valid_spawn_in_chunk(&self, chunk: ChunkPos) -> Option<BlockPos> {
        let mut best: Option<(f64, BlockPos)> = None;
        for x in chunk.x * 16..chunk.x * 16 + 16 {
            for z in chunk.z * 16..chunk.z * 16 + 16 {
                for y in 30..self.dim.min_y() + self.dim.height() - 2 {
                    let pos = BlockPos::new(x, y, z);
                    let Some(state) = self.block_at(pos) else {
                        continue;
                    };
                    if blocks::name(state) != Some("minecraft:end_stone") {
                        continue;
                    }
                    let free = |dy: i32| {
                        self.block_at(BlockPos::new(x, y + dy, z))
                            .is_none_or(|s| !full_cube(s))
                    };
                    if free(1) && free(2) {
                        let d = (f64::from(x) + 0.5).powi(2)
                            + (f64::from(y) + 0.5).powi(2)
                            + (f64::from(z) + 0.5).powi(2);
                        if best.is_none_or(|(bd, _)| d < bd) {
                            best = Some((d, pos));
                        }
                    }
                }
            }
        }
        best.map(|(_, p)| p)
    }

    /// `EndIslandFeature`: a small ellipsoid of end stone (radius 4 shrinking by half a block
    /// per layer going down), used when the exit chunk has nothing to stand on.
    fn place_end_island(&mut self, origin: BlockPos) {
        let Some(stone) = blocks::default_state("minecraft:end_stone") else {
            return;
        };
        let mut radius = 4.0_f32;
        let mut y = 0;
        let mut changes = Vec::new();
        while radius > 0.5 {
            let r = radius.ceil() as i32;
            for dx in -r..=r {
                for dz in -r..=r {
                    if ((dx * dx + dz * dz) as f32) <= (radius + 1.0) * (radius + 1.0) {
                        changes.push((
                            BlockPos::new(origin.x + dx, origin.y + y, origin.z + dz),
                            stone,
                        ));
                    }
                }
            }
            radius -= 0.5;
            y -= 1;
        }
        self.apply_block_changes(&changes, ContainerFate::Discard);
    }

    /// `getPortalPosition`: where a gateway at `pos` leads, creating the exit on first use.
    pub(super) fn gateway_destination(&mut self, pos: BlockPos) -> Option<Position> {
        let mut data = self.gateway_data(pos);
        if data.exit_portal.is_none() && self.dim == composter_world::Dimension::End {
            let base = self.find_or_create_teleport_pos(pos);
            let exit = BlockPos::new(base.x, base.y + HEIGHT_ABOVE_SURFACE, base.z);
            self.spawn_end_gateway(exit, Some((pos, false)));
            data.exit_portal = Some([exit.x, exit.y, exit.z]);
            self.set_gateway_data(pos, data.clone());
        }
        let exit = data.exit_portal?;
        let exit = BlockPos::new(exit[0], exit[1], exit[2]);
        let target = if data.exact_teleport {
            exit
        } else {
            let (min_y, max_y) = (self.dim.min_y(), self.dim.min_y() + self.dim.height() - 1);
            let game = &*self;
            let tallest = tallest_block(
                &|p| game.state_for_search(p),
                BlockPos::new(exit.x, exit.y + 2, exit.z),
                5,
                false,
                min_y,
                max_y,
            );
            BlockPos::new(tallest.x, tallest.y + 1, tallest.z)
        };
        self.chunks.ensure(target.chunk());
        Some(Position {
            x: f64::from(target.x) + 0.5,
            y: f64::from(target.y),
            z: f64::from(target.z) + 0.5,
        })
    }

    /// Players standing inside a gateway block are sent to its exit.
    pub(super) fn tick_gateways(&mut self) {
        if self.dim != composter_world::Dimension::End {
            return;
        }
        let now = self.ticks;
        self.end_fight.gateway_cooldowns.retain(|_, until| *until > now);
        for i in 0..self.players.len() {
            let p = &self.players[i];
            if !p.here
                || !p.loaded
                || p.dead
                || p.closing
                || p.game_mode == GameMode::Spectator
            {
                continue;
            }
            let bx = super::items::player_box(p);
            let mut inside = None;
            for x in bx.min[0].floor() as i32..=bx.max[0].floor() as i32 {
                for y in bx.min[1].floor() as i32..=bx.max[1].floor() as i32 {
                    for z in bx.min[2].floor() as i32..=bx.max[2].floor() as i32 {
                        let pos = BlockPos::new(x, y, z);
                        if inside.is_none()
                            && self
                                .block_at(pos)
                                .is_some_and(|s| blocks::name(s) == Some("minecraft:end_gateway"))
                        {
                            inside = Some(pos);
                        }
                    }
                }
            }
            let Some(gateway) = inside else {
                continue;
            };
            if self.end_fight.gateway_cooldowns.contains_key(&gateway) {
                continue;
            }
            self.end_fight
                .gateway_cooldowns
                .insert(gateway, now + COOLDOWN_TICKS);
            if let Some(destination) = self.gateway_destination(gateway) {
                let rotation = self.players[i].rotation;
                let dim = self.players[i].dim;
                self.teleport_evented(i, dim, destination, rotation, crate::extension::TeleportCause::EndGateway);
            }
        }
        // Items, mobs, orbs and projectiles inside a gateway go through it as well.
        for (id, body) in self.portal_travellers() {
            if self.portal_cooldowns.get(&id).is_some_and(|until| *until > now) {
                continue;
            }
            let half = body.width / 2.0;
            let mut inside = None;
            for x in (body.position.x - half).floor() as i32..=(body.position.x + half).floor() as i32 {
                for y in body.position.y.floor() as i32..=(body.position.y + body.height).floor() as i32 {
                    for z in (body.position.z - half).floor() as i32..=(body.position.z + half).floor() as i32 {
                        let pos = BlockPos::new(x, y, z);
                        if inside.is_none()
                            && self
                                .block_at(pos)
                                .is_some_and(|s| blocks::name(s) == Some("minecraft:end_gateway"))
                        {
                            inside = Some(pos);
                        }
                    }
                }
            }
            let Some(gateway) = inside else {
                continue;
            };
            if self.end_fight.gateway_cooldowns.contains_key(&gateway) {
                continue;
            }
            self.end_fight
                .gateway_cooldowns
                .insert(gateway, now + COOLDOWN_TICKS);
            let at = body.position;
            self.occur(
                "entity_portal_enter",
                Vec::new(),
                &mut vec![f64::from(id), at.x, at.y, at.z],
            );
            if let Some(destination) = self.gateway_destination(gateway) {
                self.travel_through_portal(id, at, self.dim, destination);
                self.portal_cooldowns.insert(id, now + COOLDOWN_TICKS);
            }
        }
    }
}
