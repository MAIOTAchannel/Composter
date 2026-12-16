//! The Ender Dragon fight of the End (`EnderDragonFight`, `DragonRespawnStage`,
//! `EndPodiumFeature`).
//!
//! The state is global to the game (it is saved in `data/minecraft/ender_dragon_fight.dat`) and
//! ticks while the End is the active dimension. Vanilla keeps the arena loaded with a ticket
//! while a player is within 192 blocks of the centre; here the fight holds the chunks within 6 of
//! chunk (0, 0) while a player is in range. Spike crystals are not created by world generation
//! (generation cannot add entities), so the first scan of the state spawns them.

use std::collections::BTreeMap;

use composter_data::{blocks, entities};
use composter_world::end::{end_spikes, shuffled_gateways};
use composter_world::persist::EndFightData;
use composter_world::{BlockPos, BlockState, ChunkPos};
use uuid::Uuid;

use super::Game;
use super::blocks::ContainerFate;
use super::explosion::{Interaction, Source, Spec};
use super::mobs::dragon::Phase;
use super::phys::Bx;
use crate::session::{BossBarColor, BossBarOverlay, BossBarUpdate, Position, ViewUpdate};

/// Chunk radius held loaded while players fight.
const ARENA_RADIUS: i32 = 6;
/// Players within this distance of `(0, 128, 0)` see the boss bar.
const PLAYER_RANGE: f64 = 192.0;
const DRAGON_SPAWN_Y: f64 = 128.0;
const BAR_NAME: &str = "Ender Dragon";

/// `DragonRespawnStage`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::game) enum RespawnStage {
    Start,
    PreparingToSummonPillars,
    SummoningPillars,
    SummoningDragon,
    End,
}

impl RespawnStage {
    pub(in crate::game) fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::PreparingToSummonPillars => "preparing_to_summon_pillars",
            Self::SummoningPillars => "summoning_pillars",
            Self::SummoningDragon => "summoning_dragon",
            Self::End => "end",
        }
    }

    pub(in crate::game) fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "start" => Self::Start,
            "preparing_to_summon_pillars" => Self::PreparingToSummonPillars,
            "summoning_pillars" => Self::SummoningPillars,
            "summoning_dragon" => Self::SummoningDragon,
            "end" => Self::End,
            _ => return None,
        })
    }
}

pub(in crate::game) struct EndFight {
    pub needs_state_scanning: bool,
    pub dragon_killed: bool,
    pub previously_killed: bool,
    pub respawn_stage: Option<RespawnStage>,
    pub respawn_time: i32,
    pub dragon_uuid: Option<Uuid>,
    pub exit_portal: Option<BlockPos>,
    pub gateways: Vec<i32>,
    pub respawn_crystals: Vec<Uuid>,
    /// `aliveCrystals`.
    pub alive_crystals: i32,
    /// Whether the gateway list has been filled (`init`).
    gateways_ready: bool,
    bar: Uuid,
    /// The players that have the bar.
    pub bar_players: Vec<Uuid>,
    bar_progress: f32,
    bar_visible: bool,
    since_player_scan: i32,
    since_dragon_seen: i32,
    since_crystal_scan: i32,
    /// Whether the arena chunks are held.
    held: bool,
    /// Gateways that were just used: block position to the tick they work again.
    pub gateway_cooldowns: BTreeMap<BlockPos, u64>,
}

impl Default for EndFight {
    fn default() -> Self {
        Self::from_data(None)
    }
}

impl EndFight {
    pub(in crate::game) fn from_data(data: Option<EndFightData>) -> Self {
        let data = data.unwrap_or_default();
        Self {
            needs_state_scanning: data.needs_state_scanning,
            dragon_killed: data.dragon_killed,
            previously_killed: data.previously_killed,
            respawn_stage: data.respawn_stage.as_deref().and_then(RespawnStage::from_name),
            respawn_time: data.respawn_time,
            dragon_uuid: data.dragon_uuid,
            exit_portal: data
                .exit_portal_location
                .map(|p| BlockPos::new(p[0], p[1], p[2])),
            gateways_ready: !data.gateways.is_empty(),
            gateways: data.gateways,
            respawn_crystals: data.respawn_crystals,
            alive_crystals: 0,
            bar: Uuid::from_u128(0x6f1d_0000_0000_4000_8000_0000_0000_0001),
            bar_players: Vec::new(),
            bar_progress: 1.0,
            bar_visible: false,
            since_player_scan: 0,
            since_dragon_seen: 0,
            since_crystal_scan: 0,
            held: false,
            gateway_cooldowns: BTreeMap::new(),
        }
    }

    pub(in crate::game) fn to_data(&self) -> EndFightData {
        EndFightData {
            needs_state_scanning: self.needs_state_scanning,
            dragon_killed: self.dragon_killed,
            previously_killed: self.previously_killed,
            respawn_stage: self.respawn_stage.map(|s| s.name().to_string()),
            respawn_time: self.respawn_time,
            dragon_uuid: self.dragon_uuid,
            exit_portal_location: self.exit_portal.map(|p| [p.x, p.y, p.z]),
            gateways: self.gateways.clone(),
            respawn_crystals: self.respawn_crystals.clone(),
        }
    }
}

/// The blocks of `EndPodiumFeature` around `origin` (`origin` is the top of the island, the
/// block the portal's floor is in). Everything except the torches.
pub(in crate::game) fn podium_blocks(
    origin: BlockPos,
    active: bool,
) -> BTreeMap<BlockPos, BlockState> {
    let bedrock = blocks::default_state("minecraft:bedrock");
    let end_stone = blocks::default_state("minecraft:end_stone");
    let portal = blocks::default_state("minecraft:end_portal");
    let mut out = BTreeMap::new();
    for dx in -4..=4i32 {
        for dy in -1..=32i32 {
            for dz in -4..=4i32 {
                let d2 = f64::from(dx * dx + dy * dy + dz * dz);
                let inside = d2 < 2.5 * 2.5;
                if !(inside || d2 < 3.5 * 3.5) {
                    continue;
                }
                let state = if dy < 0 {
                    if inside { bedrock } else { end_stone }
                } else if dy > 0 {
                    Some(BlockState::AIR)
                } else if !inside {
                    bedrock
                } else if active {
                    portal
                } else {
                    Some(BlockState::AIR)
                };
                if let Some(state) = state {
                    out.insert(BlockPos::new(origin.x + dx, origin.y + dy, origin.z + dz), state);
                }
            }
        }
    }
    if let Some(bedrock) = bedrock {
        for y in 0..4 {
            out.insert(BlockPos::new(origin.x, origin.y + y, origin.z), bedrock);
        }
    }
    out
}

/// The four wall torches around the pillar of the podium.
pub(in crate::game) fn podium_torches(origin: BlockPos) -> Vec<(BlockPos, BlockState)> {
    let centre = BlockPos::new(origin.x, origin.y + 2, origin.z);
    [
        ("north", 0, -1),
        ("south", 0, 1),
        ("west", -1, 0),
        ("east", 1, 0),
    ]
    .into_iter()
    .filter_map(|(face, dx, dz)| {
        blocks::state_from_properties("minecraft:wall_torch", &[("facing", face)])
            .map(|s| (BlockPos::new(centre.x + dx, centre.y, centre.z + dz), s))
    })
    .collect()
}

fn arena_chunks() -> Vec<ChunkPos> {
    let mut out = Vec::new();
    for x in -ARENA_RADIUS..=ARENA_RADIUS {
        for z in -ARENA_RADIUS..=ARENA_RADIUS {
            out.push(ChunkPos { x, z });
        }
    }
    out
}

impl Game {
    pub(in crate::game) fn alive_crystals(&self) -> i32 {
        self.end_fight.alive_crystals
    }

    /// The entity id of the dragon of the fight, if it is alive in this dimension.
    fn fight_dragon(&self) -> Option<i32> {
        let uuid = self.end_fight.dragon_uuid?;
        self.mobs
            .iter()
            .find(|(_, m)| m.uuid == uuid && m.dragon.is_some())
            .map(|(&id, _)| id)
    }

    fn any_dragon(&self) -> Option<i32> {
        self.mobs
            .iter()
            .find(|(_, m)| m.dragon.is_some() && m.alive())
            .map(|(&id, _)| id)
    }

    // ---- boss bar ----

    fn bar_update(&mut self, player: Uuid, update: BossBarUpdate) {
        let entity_id = self.fight_dragon().unwrap_or(0);
        let id = self.end_fight.bar;
        if let Some(i) = self.player_index(player) {
            self.players[i].send(ViewUpdate::BossBar {
                id,
                entity_id,
                update,
            });
        }
    }

    fn bar_add(&mut self, player: Uuid) {
        let progress = self.end_fight.bar_progress;
        self.bar_update(
            player,
            BossBarUpdate::Add {
                name: BAR_NAME.to_string(),
                progress,
                color: BossBarColor::Pink,
                overlay: BossBarOverlay::Progress,
                darken_screen: false,
                play_music: true,
                create_fog: true,
            },
        );
    }

    /// `EnderDragonFight.updateDragon`: the bar follows the dragon's health.
    pub(in crate::game) fn fight_update_dragon(&mut self, uuid: Uuid, health: f32, max: f32) {
        if self.end_fight.dragon_uuid != Some(uuid) {
            return;
        }
        self.end_fight.since_dragon_seen = 0;
        let progress = (health / max).clamp(0.0, 1.0);
        if (progress - self.end_fight.bar_progress).abs() > f32::EPSILON {
            self.end_fight.bar_progress = progress;
            if self.end_fight.bar_visible {
                for p in self.end_fight.bar_players.clone() {
                    self.bar_update(p, BossBarUpdate::Progress(progress));
                }
            }
        }
    }

    fn set_bar_visible(&mut self, visible: bool) {
        if self.end_fight.bar_visible == visible {
            return;
        }
        self.end_fight.bar_visible = visible;
        for p in self.end_fight.bar_players.clone() {
            if visible {
                self.bar_add(p);
            } else {
                self.bar_update(p, BossBarUpdate::Remove);
            }
        }
    }

    /// `updatePlayers`: everyone within 192 blocks of `(0, 128, 0)` gets the bar.
    fn fight_update_players(&mut self) {
        let valid: Vec<Uuid> = self
            .players
            .iter()
            .filter(|p| {
                p.here && p.loaded && !p.dead && !p.closing && {
                    let d = (p.position.x).powi(2)
                        + (p.position.y - DRAGON_SPAWN_Y).powi(2)
                        + (p.position.z).powi(2);
                    d < PLAYER_RANGE * PLAYER_RANGE
                }
            })
            .map(|p| p.profile.uuid)
            .collect();
        for &u in &valid {
            if !self.end_fight.bar_players.contains(&u) {
                self.end_fight.bar_players.push(u);
                if self.end_fight.bar_visible {
                    self.bar_add(u);
                }
            }
        }
        let gone: Vec<Uuid> = self
            .end_fight
            .bar_players
            .iter()
            .copied()
            .filter(|u| !valid.contains(u))
            .collect();
        for u in gone {
            self.end_fight.bar_players.retain(|p| *p != u);
            if self.end_fight.bar_visible {
                self.bar_update(u, BossBarUpdate::Remove);
            }
        }
    }

    // ---- tick ----

    /// `EnderDragonFight.tick` (run with the End active).
    pub(super) fn tick_end_fight(&mut self) {
        if !self.end_fight.gateways_ready {
            self.end_fight.gateways = shuffled_gateways(self.world.seed);
            self.end_fight.gateways_ready = true;
        }
        let visible = !self.end_fight.dragon_killed;
        self.set_bar_visible(visible);
        self.end_fight.since_player_scan += 1;
        if self.end_fight.since_player_scan >= 20 {
            self.fight_update_players();
            self.end_fight.since_player_scan = 0;
        }
        if self.end_fight.bar_players.is_empty() {
            if self.end_fight.held {
                for pos in arena_chunks() {
                    self.chunks.release(pos);
                }
                self.end_fight.held = false;
            }
            return;
        }
        if !self.end_fight.held {
            for pos in arena_chunks() {
                self.chunks.acquire(pos);
            }
            self.end_fight.held = true;
        }
        if !arena_chunks().iter().all(|&p| self.chunks.is_loaded(p)) {
            return;
        }
        if self.end_fight.needs_state_scanning {
            self.fight_scan_state();
            self.end_fight.needs_state_scanning = false;
        }
        if let Some(stage) = self.end_fight.respawn_stage {
            let crystals: Vec<i32> = self
                .end_fight
                .respawn_crystals
                .iter()
                .filter_map(|u| self.crystal_by_uuid(*u))
                .collect();
            if crystals.is_empty() {
                self.abort_respawn();
                return;
            }
            let time = self.end_fight.respawn_time;
            self.end_fight.respawn_time += 1;
            self.respawn_stage_tick(stage, &crystals, time);
        }
        if !self.end_fight.dragon_killed {
            self.end_fight.since_dragon_seen += 1;
            if self.end_fight.dragon_uuid.is_none() || self.end_fight.since_dragon_seen >= 1200 {
                self.find_or_create_dragon();
                self.end_fight.since_dragon_seen = 0;
            }
            self.end_fight.since_crystal_scan += 1;
            if self.end_fight.since_crystal_scan >= 100 {
                self.update_crystal_count();
                self.end_fight.since_crystal_scan = 0;
            }
        }
    }

    /// `scanState` plus the creation of the spike crystals.
    fn fight_scan_state(&mut self) {
        let active = self.active_exit_portal_exists();
        if active {
            self.end_fight.previously_killed = true;
        } else {
            self.end_fight.previously_killed = false;
            if !self.exit_portal_built() {
                self.spawn_exit_portal(false);
            }
        }
        match self.any_dragon() {
            None => self.end_fight.dragon_killed = true,
            Some(id) => {
                self.end_fight.dragon_uuid = Some(self.mobs[&id].uuid);
                self.end_fight.dragon_killed = false;
                if !active {
                    self.mobs.remove(&id);
                    self.end_fight.dragon_uuid = None;
                }
            }
        }
        if !self.end_fight.previously_killed && self.end_fight.dragon_killed {
            self.end_fight.dragon_killed = false;
        }
        self.spawn_spike_crystals();
        self.update_crystal_count();
    }

    /// Whether an end portal block stands in the podium column.
    fn active_exit_portal_exists(&self) -> bool {
        (0..256).any(|y| {
            self.block_at(BlockPos::new(0, y, 0))
                .is_some_and(|s| blocks::name(s) == Some("minecraft:end_portal"))
        })
    }

    /// Whether the podium's bedrock pillar stands at the stored (or default) location.
    fn exit_portal_built(&self) -> bool {
        let Some(o) = self.end_fight.exit_portal else {
            return false;
        };
        self.block_at(BlockPos::new(o.x, o.y + 3, o.z))
            .is_some_and(|s| blocks::name(s) == Some("minecraft:bedrock"))
    }

    /// The crystals on top of the spikes that do not have one yet.
    fn spawn_spike_crystals(&mut self) {
        for spike in end_spikes(self.world.seed) {
            let (min, max) = spike.top_bounds();
            let bx = Bx { min, max };
            if !self.crystals_in(&bx).is_empty() {
                continue;
            }
            self.spawn_crystal(
                Position {
                    x: f64::from(spike.center_x) + 0.5,
                    y: f64::from(spike.height + 1),
                    z: f64::from(spike.center_z) + 0.5,
                },
                true,
                None,
                false,
            );
        }
    }

    /// `updateCrystalCount`.
    fn update_crystal_count(&mut self) {
        let mut count = 0;
        for spike in end_spikes(self.world.seed) {
            let (min, max) = spike.top_bounds();
            count += self.crystals_in(&Bx { min, max }).len() as i32;
        }
        self.end_fight.alive_crystals = count;
    }

    fn find_or_create_dragon(&mut self) {
        match self.any_dragon() {
            Some(id) => self.end_fight.dragon_uuid = Some(self.mobs[&id].uuid),
            None => {
                self.create_new_dragon();
            }
        }
    }

    /// `createNewDragon`: a dragon above the podium in the holding pattern.
    pub(in crate::game) fn create_new_dragon(&mut self) -> Option<i32> {
        self.chunks.ensure(ChunkPos { x: 0, z: 0 });
        let kind = entities::id("minecraft:ender_dragon")?;
        let id = self.spawn_mob(
            kind,
            Position {
                x: 0.0,
                y: DRAGON_SPAWN_Y,
                z: 0.0,
            },
        )?;
        self.set_dragon_phase(id, Phase::HoldingPattern);
        self.end_fight.dragon_uuid = Some(self.mobs[&id].uuid);
        self.end_fight.since_dragon_seen = 0;
        self.end_fight.bar_progress = 1.0;
        Some(id)
    }

    // ---- the podium ----

    /// `spawnExitPortal`.
    pub(in crate::game) fn spawn_exit_portal(&mut self, active: bool) {
        let origin = match self.end_fight.exit_portal {
            Some(o) => o,
            None => {
                let top = self.column_top(0, 0).unwrap_or(65);
                let mut y = top - 1;
                while self
                    .block_at(BlockPos::new(0, y, 0))
                    .is_some_and(|s| blocks::name(s) == Some("minecraft:bedrock"))
                    && y > 63
                {
                    y -= 1;
                }
                let o = BlockPos::new(0, y.max(self.dim.min_y() + 1), 0);
                self.end_fight.exit_portal = Some(o);
                o
            }
        };
        let changes: Vec<_> = podium_blocks(origin, active).into_iter().collect();
        // `EntityCreatePortalEvent`: the dragon's death opens the exit portal; a plugin may veto it.
        if active
            && self.listening()
            && let Some(dragon) = self
                .mobs
                .iter()
                .find(|(_, m)| Some(m.uuid) == self.end_fight.dragon_uuid)
                .map(|(&id, _)| id)
        {
            let mut nums = vec![f64::from(dragon), changes.len() as f64];
            for (pos, state) in &changes {
                nums.extend([f64::from(pos.x), f64::from(pos.y), f64::from(pos.z), f64::from(state.0)]);
            }
            if self.occur("entity_create_portal", vec!["ENDER".to_owned()], &mut nums) {
                return;
            }
        }
        self.apply_block_changes(&changes, ContainerFate::Drop);
        self.apply_block_changes(&podium_torches(origin), ContainerFate::Drop);
    }

    /// The position of the dragon egg: the top of the podium's pillar.
    fn egg_position(&self) -> BlockPos {
        let y = self
            .column_top(0, 0)
            .or_else(|| self.end_fight.exit_portal.map(|o| o.y + 4))
            .unwrap_or(68);
        BlockPos::new(0, y, 0)
    }

    // ---- the end of the fight ----

    /// `setDragonKilled`.
    pub(in crate::game) fn fight_dragon_killed(&mut self, uuid: Uuid) {
        if self.end_fight.dragon_uuid != Some(uuid) {
            return;
        }
        self.end_fight.bar_progress = 0.0;
        self.set_bar_visible(false);
        self.spawn_exit_portal(true);
        self.spawn_next_gateway();
        if !self.end_fight.previously_killed
            && let Some(egg) = blocks::default_state("minecraft:dragon_egg")
        {
            let at = self.egg_position();
            self.apply_block_changes(&[(at, egg)], ContainerFate::Drop);
        }
        self.end_fight.previously_killed = true;
        self.end_fight.dragon_killed = true;
    }

    /// `spawnNewGateway`: the next one of the shuffled ring.
    fn spawn_next_gateway(&mut self) {
        let Some(gateway) = self.end_fight.gateways.pop() else {
            return;
        };
        let [x, y, z] = composter_world::end::gateway_position(gateway);
        self.spawn_end_gateway(BlockPos::new(x, y, z), None);
    }

    // ---- crystals ----

    /// `onCrystalDestroyed`.
    pub(in crate::game) fn fight_crystal_destroyed(
        &mut self,
        crystal: i32,
        uuid: Uuid,
        position: Position,
        by_player: Option<usize>,
    ) {
        if self.dim != composter_world::Dimension::End {
            return;
        }
        if self.end_fight.respawn_stage.is_some() && self.end_fight.respawn_crystals.contains(&uuid)
        {
            self.abort_respawn();
        } else {
            self.update_crystal_count();
            self.dragon_crystal_destroyed(crystal, position, by_player);
        }
    }

    // ---- the respawn ritual ----

    /// `tryRespawn`: four crystals around the portal start the ritual.
    pub(in crate::game) fn fight_try_respawn(&mut self) {
        if !self.end_fight.dragon_killed || self.end_fight.respawn_stage.is_some() {
            return;
        }
        let location = match self.end_fight.exit_portal {
            Some(l) => l,
            None => {
                self.spawn_exit_portal(true);
                match self.end_fight.exit_portal {
                    Some(l) => l,
                    None => return,
                }
            }
        };
        let centre = BlockPos::new(location.x, location.y + 1, location.z);
        let mut found = Vec::new();
        for (dx, dz) in [(0, -3), (0, 3), (-3, 0), (3, 0)] {
            let cell = BlockPos::new(centre.x + dx, centre.y, centre.z + dz);
            let bx = Bx {
                min: [f64::from(cell.x), f64::from(cell.y), f64::from(cell.z)],
                max: [
                    f64::from(cell.x) + 1.0,
                    f64::from(cell.y) + 1.0,
                    f64::from(cell.z) + 1.0,
                ],
            };
            let crystals = self.crystals_in(&bx);
            if crystals.is_empty() {
                return;
            }
            found.extend(crystals);
        }
        self.respawn_dragon(&found);
    }

    fn respawn_dragon(&mut self, crystals: &[i32]) {
        self.end_fight.respawn_stage = Some(RespawnStage::Start);
        self.end_fight.respawn_time = 0;
        self.spawn_exit_portal(false);
        self.end_fight.respawn_crystals = crystals
            .iter()
            .filter_map(|id| self.crystals.get(id).map(|c| c.uuid))
            .collect();
    }

    /// `setRespawnStage`.
    fn set_respawn_stage(&mut self, stage: RespawnStage) {
        self.end_fight.respawn_time = 0;
        if stage == RespawnStage::End {
            self.end_fight.respawn_stage = None;
            self.end_fight.dragon_killed = false;
            self.create_new_dragon();
        } else {
            self.end_fight.respawn_stage = Some(stage);
        }
    }

    fn abort_respawn(&mut self) {
        self.end_fight.respawn_stage = None;
        self.end_fight.respawn_time = 0;
        self.reset_spike_crystals();
        self.spawn_exit_portal(true);
    }

    /// `resetSpikeCrystals`.
    fn reset_spike_crystals(&mut self) {
        for spike in end_spikes(self.world.seed) {
            let (min, max) = spike.top_bounds();
            for id in self.crystals_in(&Bx { min, max }) {
                let mut changed = false;
                if let Some(c) = self.crystals.get_mut(&id) {
                    c.common.invulnerable = false;
                    changed = c.beam_target.take().is_some();
                }
                let _ = changed;
            }
        }
    }

    fn set_beam(&mut self, crystals: &[i32], target: Option<BlockPos>) {
        for id in crystals {
            if let Some(c) = self.crystals.get_mut(id) {
                c.beam_target = target;
            }
        }
    }

    /// `DragonRespawnStage.tick`.
    fn respawn_stage_tick(&mut self, stage: RespawnStage, crystals: &[i32], time: i32) {
        let top = BlockPos::new(0, 128, 0);
        match stage {
            RespawnStage::Start => {
                self.set_beam(crystals, Some(top));
                self.set_respawn_stage(RespawnStage::PreparingToSummonPillars);
            }
            RespawnStage::PreparingToSummonPillars => {
                if time >= 100 {
                    self.set_respawn_stage(RespawnStage::SummoningPillars);
                }
            }
            RespawnStage::SummoningPillars => {
                let start = time % 40 == 0;
                let end = time % 40 == 39;
                if start || end {
                    let spikes = end_spikes(self.world.seed);
                    let index = (time / 40) as usize;
                    if let Some(spike) = spikes.get(index) {
                        if start {
                            self.set_beam(
                                crystals,
                                Some(BlockPos::new(spike.center_x, spike.height + 1, spike.center_z)),
                            );
                        } else {
                            self.regenerate_spike(index);
                        }
                    } else if start {
                        self.set_respawn_stage(RespawnStage::SummoningDragon);
                    }
                }
            }
            RespawnStage::SummoningDragon => {
                if time >= 100 {
                    self.set_respawn_stage(RespawnStage::End);
                    self.reset_spike_crystals();
                    for &id in crystals {
                        let Some(c) = self.crystals.remove(&id) else {
                            continue;
                        };
                        self.explode(Spec {
                            center: [c.position.x, c.position.y, c.position.z],
                            radius: 6.0,
                            fire: false,
                            interaction: Interaction::Keep,
                            source: Source::default(),
                        });
                    }
                } else if time == 0 {
                    self.set_beam(crystals, Some(top));
                }
            }
            RespawnStage::End => {}
        }
    }

    /// The end of a summoning beam: the spike is blown up and rebuilt with an invulnerable
    /// crystal that points its beam at the podium.
    fn regenerate_spike(&mut self, index: usize) {
        let Some(spike) = end_spikes(self.world.seed).get(index).cloned() else {
            return;
        };
        let air = BlockState::AIR;
        let mut clear = Vec::new();
        for x in spike.center_x - 10..=spike.center_x + 10 {
            for y in spike.height - 10..=spike.height + 10 {
                for z in spike.center_z - 10..=spike.center_z + 10 {
                    let pos = BlockPos::new(x, y, z);
                    if self.block_at(pos).is_some_and(|s| !s.is_air()) {
                        clear.push((pos, air));
                    }
                }
            }
        }
        self.apply_block_changes(&clear, ContainerFate::Discard);
        self.explode(Spec {
            center: [
                f64::from(spike.center_x) + 0.5,
                f64::from(spike.height),
                f64::from(spike.center_z) + 0.5,
            ],
            radius: 5.0,
            fire: false,
            interaction: self.destroy_interaction(composter_world::gamerules::Rule::BlockExplosionDropDecay),
            source: Source::default(),
        });
        self.place_spike(&spike, true, Some(BlockPos::new(0, 128, 0)));
    }

    /// `EndSpikeFeature.placeSpike` at run time.
    pub(in crate::game) fn place_spike(
        &mut self,
        spike: &composter_world::end::EndSpike,
        crystal_invulnerable: bool,
        beam: Option<BlockPos>,
    ) {
        let obsidian = blocks::default_state("minecraft:obsidian");
        let mut changes = Vec::new();
        let r = spike.radius;
        for x in spike.center_x - r..=spike.center_x + r {
            for z in spike.center_z - r..=spike.center_z + r {
                let d = (x - spike.center_x).pow(2) + (z - spike.center_z).pow(2);
                if d > r * r + 1 {
                    continue;
                }
                for y in self.dim.min_y()..spike.height {
                    if let Some(o) = obsidian {
                        changes.push((BlockPos::new(x, y, z), o));
                    }
                }
            }
        }
        if spike.guarded {
            for dx in -2..=2i32 {
                for dz in -2..=2i32 {
                    for dy in 0..=3i32 {
                        let x_side = dx.abs() == 2;
                        let z_side = dz.abs() == 2;
                        let top = dy == 3;
                        if !(x_side || z_side || top) {
                            continue;
                        }
                        let x_edge = dx == -2 || dx == 2 || top;
                        let z_edge = dz == -2 || dz == 2 || top;
                        let flag = |b: bool| if b { "true" } else { "false" };
                        if let Some(bars) = blocks::state_from_properties(
                            "minecraft:iron_bars",
                            &[
                                ("north", flag(x_edge && dz != -2)),
                                ("south", flag(x_edge && dz != 2)),
                                ("west", flag(z_edge && dx != -2)),
                                ("east", flag(z_edge && dx != 2)),
                            ],
                        ) {
                            changes.push((
                                BlockPos::new(
                                    spike.center_x + dx,
                                    spike.height + dy,
                                    spike.center_z + dz,
                                ),
                                bars,
                            ));
                        }
                    }
                }
            }
        }
        self.apply_block_changes(&changes, ContainerFate::Drop);
        let crystal_pos = BlockPos::new(spike.center_x, spike.height + 1, spike.center_z);
        let finish: Vec<_> = [
            ("minecraft:bedrock", BlockPos::new(crystal_pos.x, crystal_pos.y - 1, crystal_pos.z)),
            ("minecraft:fire", crystal_pos),
        ]
        .into_iter()
        .filter_map(|(name, pos)| blocks::default_state(name).map(|s| (pos, s)))
        .collect();
        self.apply_block_changes(&finish, ContainerFate::Drop);
        self.spawn_crystal(
            Position {
                x: f64::from(spike.center_x) + 0.5,
                y: f64::from(spike.height + 1),
                z: f64::from(spike.center_z) + 0.5,
            },
            true,
            beam,
            crystal_invulnerable,
        );
    }
}
