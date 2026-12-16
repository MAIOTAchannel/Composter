//! Which chunks a player has.
//!
//! The wanted set is the square of `view_distance` chunks around the player's centre chunk,
//! nearest first. Chunks the client no longer needs are unloaded at once. New ones are
//! *requested* (a viewer is registered and the cache asks the pipeline), at most
//! [`Game::chunk_load_cap`](super::Game) at a time; as results arrive they are sent in the
//! order they were requested, so the order a client sees is nearest first however the workers
//! happen to finish. A player who leaves or moves on releases both the chunks it has and the
//! ones it only asked for, so no request or viewer count outlives its need.

use std::collections::HashSet;

use composter_world::ChunkPos;

use super::Game;
use crate::session::ViewUpdate;

impl Game {
    /// Re-evaluates the view of player `i` when it is dirty.
    pub(super) fn update_view_if_dirty(&mut self, i: usize) {
        if self.players[i].view_dirty && !self.players[i].closing {
            self.update_view_if_dirty_force(i);
        }
    }

    /// Brings the player's chunks in line with its centre and view distance. The player keeps
    /// the dirty flag while chunks are still missing or on their way.
    pub(super) fn update_view_if_dirty_force(&mut self, i: usize) {
        let load_cap = self.chunk_load_cap;
        // `ChunkMap.skipPlayer`: with `spectators_generate_chunks` off a spectator only gets the
        // chunks that already exist, so it never makes the world generate new ones.
        let existing_only = self.players[i].game_mode == crate::session::GameMode::Spectator
            && !self.rule(composter_world::gamerules::Rule::SpectatorsGenerateChunks);
        let p = &mut self.players[i];
        let center = p.position.chunk();
        if p.center != Some(center) {
            p.center = Some(center);
            p.send(ViewUpdate::CenterChunk(center));
        }

        let radius = i32::from(p.view_distance);
        let mut wanted: Vec<(i32, i32, i32)> =
            Vec::with_capacity(((2 * radius + 1) * (2 * radius + 1)) as usize);
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                wanted.push((dx * dx + dz * dz, dx, dz));
            }
        }
        wanted.sort_unstable();
        let wanted: Vec<ChunkPos> = wanted
            .into_iter()
            .map(|(_, dx, dz)| ChunkPos {
                x: center.x + dx,
                z: center.z + dz,
            })
            .collect();
        let wanted_set: HashSet<ChunkPos> = wanted.iter().copied().collect();

        // Chunks the client has but no longer needs.
        let mut unload: Vec<ChunkPos> = p
            .sent_chunks
            .iter()
            .filter(|c| !wanted_set.contains(c))
            .copied()
            .collect();
        unload.sort_unstable_by_key(|c| (c.x, c.z));
        for pos in unload {
            p.sent_chunks.remove(&pos);
            self.chunks.release(pos);
            p.send(ViewUpdate::ChunkUnload(pos));
        }
        // Requests that became pointless: the client never had those chunks.
        let kept: Vec<ChunkPos> = p.pending_chunks.drain(..).collect();
        for pos in kept {
            if wanted_set.contains(&pos) {
                p.pending_chunks.push_back(pos);
            } else {
                self.chunks.release(pos);
            }
        }

        // Alternate between sending what has arrived (in request order) and asking for more
        // (nearest first); chunks that are already cached arrive at once.
        let mut complete;
        loop {
            while let Some(&pos) = p.pending_chunks.front() {
                let Some(chunk) = self.chunks.get(pos) else {
                    break;
                };
                let chunk = std::sync::Arc::clone(chunk);
                p.pending_chunks.pop_front();
                p.sent_chunks.insert(pos);
                p.send(ViewUpdate::ChunkLoad(chunk));
            }
            let mut asked = 0;
            complete = true;
            for pos in &wanted {
                if p.sent_chunks.contains(pos) || p.pending_chunks.contains(pos) {
                    continue;
                }
                if p.pending_chunks.len() >= load_cap {
                    complete = false;
                    break;
                }
                if existing_only && !self.chunks.generated(*pos) {
                    continue;
                }
                self.chunks.acquire(*pos);
                p.pending_chunks.push_back(*pos);
                asked += 1;
            }
            let deliverable = p
                .pending_chunks
                .front()
                .is_some_and(|pos| self.chunks.is_loaded(*pos));
            if asked == 0 || !deliverable {
                break;
            }
        }
        p.view_dirty = !complete || !p.pending_chunks.is_empty();
    }
}
