//! Maps (`MapItem`, `EmptyMapItem`, `MapItemSavedData`).
//!
//! A map is 128 x 128 packed colours (`MapColor` id * 4 + brightness) around a centre, at a scale
//! of 0 to 4 (one pixel covers `1 << scale` blocks). `MapItem.inventoryTick` redraws the part
//! around a player who holds an unlocked map (`update`); every player that carries a map is
//! told about changed pixels and decorations once per tick (`getUpdatePacket`).
//!
//! Maps persist as `data/minecraft/maps/<id>.dat` with the counter in `maps/last_id.dat`
//! (`MapIndex`). Decorations of players and item frames are derived, not saved; the frames are
//! saved so a frame knows its map after a restart.

use std::collections::{BTreeMap, BTreeSet};

use composter_data::{blocks, items, map_colors};
use composter_world::persist::{MapFrameRecord, MapRecord};
use composter_world::{BlockPos, BlockState, ChunkPos, Dimension};
use uuid::Uuid;

use super::hanging::{Decor, Hanging};
use super::{Game, Player};
use crate::maps::{map_id, with_map_id};
use crate::session::{Hand, ItemStack, MapIcon, MapIconKind, MapPatch, MapUpdate, ViewUpdate};

const SIZE: usize = 128;
/// `MapItemSavedData.MAX_SCALE`.
const MAX_SCALE: u8 = 4;
/// `MapItemSavedData.TRACKED_DECORATION_LIMIT`.
pub(in crate::game) const TRACKED_LIMIT: usize = 256;

/// What one player has been told about a map (`MapItemSavedData.HoldingPlayer`).
struct Holder {
    player: Uuid,
    dirty_data: bool,
    min_x: i32,
    min_y: i32,
    max_x: i32,
    max_y: i32,
    dirty_icons: bool,
    tick: u32,
    step: u32,
}

impl Holder {
    fn new(player: Uuid) -> Self {
        Self {
            player,
            dirty_data: true,
            min_x: 0,
            min_y: 0,
            max_x: SIZE as i32 - 1,
            max_y: SIZE as i32 - 1,
            dirty_icons: true,
            tick: 0,
            step: 0,
        }
    }

    fn mark_colors(&mut self, x: i32, y: i32) {
        if self.dirty_data {
            self.min_x = self.min_x.min(x);
            self.min_y = self.min_y.min(y);
            self.max_x = self.max_x.max(x);
            self.max_y = self.max_y.max(y);
        } else {
            self.dirty_data = true;
            (self.min_x, self.min_y, self.max_x, self.max_y) = (x, y, x, y);
        }
    }
}

#[derive(Clone, PartialEq)]
struct Frame {
    pos: BlockPos,
    rotation: i32,
    entity_id: i32,
}

fn frame_id(pos: BlockPos) -> String {
    format!("frame-{},{},{}", pos.x, pos.y, pos.z)
}

fn frame_key(entity_id: i32) -> String {
    format!("frame-{entity_id}")
}

/// `MapItemSavedData`.
pub(in crate::game) struct MapData {
    pub dimension: Dimension,
    pub center_x: i32,
    pub center_z: i32,
    pub scale: u8,
    pub colors: Vec<u8>,
    pub tracking_position: bool,
    pub unlimited_tracking: bool,
    pub locked: bool,
    /// Source of an in-session table lock, for the Bedrock copy acknowledgement only.
    locked_from: Option<i32>,
    /// A plugin's renderers draw the map (Bukkit MapView.getRenderers): the terrain is not drawn for it.
    pub custom: bool,
    banners: Vec<composter_nbt::Tag>,
    frames: BTreeMap<String, Frame>,
    /// Decorations in insertion order (vanilla keeps a `LinkedHashMap`).
    icons: Vec<(String, MapIcon)>,
    holders: Vec<Holder>,
}

impl MapData {
    /// `MapItemSavedData.createFresh`.
    fn fresh(
        origin_x: f64,
        origin_z: f64,
        scale: u8,
        tracking_position: bool,
        unlimited_tracking: bool,
        dimension: Dimension,
    ) -> Self {
        let size = 128 * (1 << scale);
        let area_x = ((origin_x + 64.0) / f64::from(size)).floor() as i32;
        let area_z = ((origin_z + 64.0) / f64::from(size)).floor() as i32;
        Self {
            dimension,
            center_x: area_x * size + size / 2 - 64,
            center_z: area_z * size + size / 2 - 64,
            scale,
            colors: vec![0; SIZE * SIZE],
            tracking_position,
            unlimited_tracking,
            locked: false,
            custom: false,
            locked_from: None,
            banners: Vec::new(),
            frames: BTreeMap::new(),
            icons: Vec::new(),
            holders: Vec::new(),
        }
    }

    fn holder_mut(&mut self, player: Uuid) -> &mut Holder {
        if let Some(at) = self.holders.iter().position(|h| h.player == player) {
            &mut self.holders[at]
        } else {
            self.holders.push(Holder::new(player));
            self.holders.last_mut().expect("just pushed")
        }
    }

    /// `updateColor`: whether the pixel changed.
    fn update_color(&mut self, x: i32, y: i32, color: u8) -> bool {
        let at = x as usize + y as usize * SIZE;
        if self.colors[at] == color {
            return false;
        }
        self.colors[at] = color;
        for holder in &mut self.holders {
            holder.mark_colors(x, y);
        }
        true
    }

    fn mark_icons_dirty(&mut self) {
        for holder in &mut self.holders {
            holder.dirty_icons = true;
        }
    }

    fn remove_icon(&mut self, key: &str) {
        self.icons.retain(|(k, _)| k != key);
        self.mark_icons_dirty();
    }

    fn tracked_count(&self) -> usize {
        self.icons.len()
    }

    /// `MapItemSavedData.isTrackedCountOverLimit`.
    pub fn over_limit(&self, limit: usize) -> bool {
        self.tracked_count() > limit
    }

    fn rotation_of(&self, game_time: u64, y_rot: f64) -> u8 {
        if self.dimension == Dimension::Nether {
            let s = (game_time / 10) as i32;
            return (s
                .wrapping_mul(s)
                .wrapping_mul(34_187_121)
                .wrapping_add(s.wrapping_mul(121))
                >> 15
                & 15) as u8;
        }
        let adjusted = if y_rot < 0.0 {
            y_rot - 8.0
        } else {
            y_rot + 8.0
        };
        ((adjusted * 16.0 / 360.0) as i32 as i8 as u8) & 15
    }

    /// `addDecoration`: puts (or updates) the decoration `key` for a thing at (`x_pos`,
    /// `z_pos`), removing it when it is out of range.
    fn add_icon(
        &mut self,
        kind: MapIconKind,
        game_time: u64,
        key: String,
        x_pos: f64,
        z_pos: f64,
        y_rot: f64,
    ) {
        let scaling = f64::from(1 << self.scale);
        let dx = ((x_pos - f64::from(self.center_x)) / scaling) as f32;
        let dy = ((z_pos - f64::from(self.center_z)) / scaling) as f32;
        let inside = |x: f32, y: f32| (-63.0..=63.0).contains(&x) && (-63.0..=63.0).contains(&y);
        let clamp = |d: f32| -> i8 {
            if d <= -63.0 {
                -128
            } else if d >= 63.0 {
                127
            } else {
                (d * 2.0 + 0.5) as i32 as i8
            }
        };
        let kind = if kind == MapIconKind::Player {
            if inside(dx, dy) {
                Some(MapIconKind::Player)
            } else if dx.abs() < 320.0 && dy.abs() < 320.0 {
                Some(MapIconKind::PlayerOffMap)
            } else if self.unlimited_tracking {
                Some(MapIconKind::PlayerOffLimits)
            } else {
                None
            }
        } else if inside(dx, dy) || self.unlimited_tracking {
            Some(kind)
        } else {
            None
        };
        let Some(kind) = kind else {
            self.remove_icon(&key);
            return;
        };
        let icon = MapIcon {
            kind,
            x: clamp(dx),
            y: clamp(dy),
            rotation: self.rotation_of(game_time, y_rot),
            name: None,
        };
        match self.icons.iter_mut().find(|(k, _)| *k == key) {
            Some((_, old)) if *old == icon => {}
            Some((_, old)) => {
                *old = icon;
                self.mark_icons_dirty();
            }
            None => {
                self.icons.push((key, icon));
                self.mark_icons_dirty();
            }
        }
    }

    /// `removedFromFrame`.
    pub fn removed_from_frame(&mut self, pos: BlockPos, entity_id: i32) {
        self.remove_icon(&frame_key(entity_id));
        self.frames.remove(&frame_id(pos));
    }

    pub fn to_record(&self) -> MapRecord {
        MapRecord {
            dimension: self.dimension.key().to_string(),
            x_center: self.center_x,
            z_center: self.center_z,
            scale: self.scale as i8,
            colors: self.colors.clone(),
            tracking_position: self.tracking_position,
            unlimited_tracking: self.unlimited_tracking,
            locked: self.locked,
            banners: self.banners.clone(),
            frames: self
                .frames
                .values()
                .map(|f| MapFrameRecord {
                    pos: [f.pos.x, f.pos.y, f.pos.z],
                    rotation: f.rotation,
                    entity_id: f.entity_id,
                })
                .collect(),
        }
    }

    fn from_record(record: &MapRecord, game_time: u64) -> Option<Self> {
        let mut data = Self {
            // A created world that is not loaded yet keeps its maps.
            dimension: Dimension::from_key_or_reserve(&record.dimension)?,
            center_x: record.x_center,
            center_z: record.z_center,
            scale: record.scale.clamp(0, MAX_SCALE as i8) as u8,
            colors: record.colors.clone(),
            tracking_position: record.tracking_position,
            unlimited_tracking: record.unlimited_tracking,
            locked: record.locked,
            custom: false,
            locked_from: None,
            banners: record.banners.clone(),
            frames: BTreeMap::new(),
            icons: Vec::new(),
            holders: Vec::new(),
        };
        for f in &record.frames {
            let pos = BlockPos::new(f.pos[0], f.pos[1], f.pos[2]);
            let frame = Frame {
                pos,
                rotation: f.rotation,
                entity_id: f.entity_id,
            };
            data.add_icon(
                MapIconKind::Frame,
                game_time,
                frame_key(f.entity_id),
                f64::from(pos.x),
                f64::from(pos.z),
                f64::from(f.rotation),
            );
            data.frames.insert(frame_id(pos), frame);
        }
        Some(data)
    }
}

/// `MapDecorationTypes` in registry order: the id of a decoration on the wire.
pub(in crate::game) const DECORATION_TYPES: [&str; 40] = [
    "player",
    "frame",
    "red_marker",
    "blue_marker",
    "target_x",
    "target_point",
    "player_off_map",
    "player_off_limits",
    "mansion",
    "monument",
    "banner_white",
    "banner_orange",
    "banner_magenta",
    "banner_light_blue",
    "banner_yellow",
    "banner_lime",
    "banner_pink",
    "banner_gray",
    "banner_light_gray",
    "banner_cyan",
    "banner_purple",
    "banner_blue",
    "banner_brown",
    "banner_green",
    "banner_red",
    "banner_black",
    "red_x",
    "village_desert",
    "village_plains",
    "village_savanna",
    "village_snowy",
    "village_taiga",
    "jungle_temple",
    "swamp_hut",
    "trial_chambers",
    "abandoned_camp",
    "ancient_city",
    "desert_pyramid",
    "mineshaft",
    "ocean_ruin_warm",
];

/// The decoration kind of a `MapDecorationTypes` id (`minecraft:red_x`), `None` when unknown.
fn decoration_kind(id: &str) -> Option<MapIconKind> {
    let name = id.strip_prefix("minecraft:").unwrap_or(id);
    Some(match DECORATION_TYPES.iter().position(|d| *d == name)? {
        0 => MapIconKind::Player,
        1 => MapIconKind::Frame,
        6 => MapIconKind::PlayerOffMap,
        7 => MapIconKind::PlayerOffLimits,
        other => MapIconKind::Registry(other as u8),
    })
}

/// All maps of the world and what has to be saved.
#[derive(Default)]
pub(in crate::game) struct Maps {
    pub data: BTreeMap<i32, MapData>,
    pub last_id: Option<i32>,
    /// Structure starts an exploration map was already made for (`StructureStart.references`,
    /// `skip_existing_chunks`): `(structure, x, z)` of the locate position. Not saved.
    claimed: BTreeSet<(String, i32, i32)>,
    dirty: BTreeSet<i32>,
    counter_dirty: bool,
}

impl Maps {
    /// Loads what the world had saved.
    pub fn load(&mut self, saved: &[(i32, MapRecord)], last_id: Option<i32>, game_time: u64) {
        for (id, record) in saved {
            if let Some(data) = MapData::from_record(record, game_time) {
                self.data.insert(*id, data);
            }
        }
        let highest = self.data.keys().next_back().copied();
        self.last_id = last_id.max(highest);
    }

    /// The maps that changed since the last save, and the counter when it moved.
    pub fn take_dirty(&mut self) -> (Vec<(i32, MapRecord)>, Option<i32>) {
        let ids = std::mem::take(&mut self.dirty);
        let changed = ids
            .into_iter()
            .filter_map(|id| Some((id, self.data.get(&id)?.to_record())))
            .collect();
        let counter = std::mem::take(&mut self.counter_dirty)
            .then_some(self.last_id)
            .flatten();
        (changed, counter)
    }

    /// `MapItem.createNewSavedData`: a new map around (`x`, `z`) in `dim`.
    pub fn create(&mut self, x: i32, z: i32, scale: u8, tracking: bool, unlimited: bool, dim: Dimension) -> i32 {
        let id = self.next_id();
        let data = MapData::fresh(f64::from(x), f64::from(z), scale, tracking, unlimited, dim);
        self.data.insert(id, data);
        self.mark_dirty(id);
        id
    }

    fn next_id(&mut self) -> i32 {
        let id = self.last_id.map_or(0, |last| last + 1);
        self.last_id = Some(id);
        self.counter_dirty = true;
        id
    }

    pub fn mark_dirty(&mut self, id: i32) {
        self.dirty.insert(id);
    }
}

/// `Blocks.getMapColor` of a state.
fn color_of(state: BlockState) -> u8 {
    map_colors::of_state(state.0)
}

/// What a column of the map shows: its colour id, its water depth and its surface height.
struct Column {
    color: u8,
    water_depth: i32,
    height: i32,
}

impl Game {
    fn filled_map_item() -> Option<u32> {
        items::id("minecraft:filled_map")
    }

    /// `Level.getFreeMapId` + `setMapData` for `MapItem.create`: a new map around (`x`, `z`).
    pub(super) fn create_map(
        &mut self,
        x: i32,
        z: i32,
        scale: u8,
        tracking: bool,
        unlimited: bool,
    ) -> i32 {
        let dim = self.dim;
        let id = self.maps.create(x, z, scale, tracking, unlimited, dim);
        self.announce_map(id);
        id
    }

    /// `MapInitializeEvent`: a map the world just created exists now.
    fn announce_map(&mut self, id: i32) {
        if self.listening() {
            self.occur("map_initialize", Vec::new(), &mut vec![f64::from(id)]);
        }
    }

    /// `MapItem.create`: a filled map around the block position.
    pub(super) fn filled_map(
        &mut self,
        x: i32,
        z: i32,
        scale: u8,
        tracking: bool,
        unlimited: bool,
    ) -> Option<ItemStack> {
        let item = Self::filled_map_item()?;
        let id = self.create_map(x, z, scale, tracking, unlimited);
        Some(with_map_id(ItemStack::new(item, 1), id))
    }

    /// Bind exactly one compass. Creative keeps the original; a full inventory drops the copy.
    pub(super) fn use_lodestone(&mut self, i: usize, hand: Hand, pos: BlockPos, clicked: BlockState) -> bool {
        if blocks::name(clicked) != Some("minecraft:lodestone") {
            return false;
        }
        let slot = self.hand_slot(i, hand);
        let Some(mut compass) = self.players[i].inventory[slot].clone() else { return false };
        if items::name(compass.item) != Some("minecraft:compass") {
            return false;
        }
        self.block_sound(pos, "item.lodestone_compass.lock", 1.0, 1.0, None);
        crate::maps::set_lodestone(&mut compass, Some((self.dim.key(), pos)));
        if compass.count == 1 && self.players[i].game_mode != crate::session::GameMode::Creative {
            self.players[i].put_slot(crate::session::Slot::Inventory(slot as u8), Some(compass));
        } else {
            compass.count = 1;
            self.consume_hand_item(i, hand);
            if super::inventory::add_to_main(&mut self.players[i], compass.clone()) != 0 {
                self.throw_stack(i, compass);
            }
        }
        true
    }

    /// A missing chunk is not proof the lodestone was destroyed. Recheck on load, without
    /// pulling remote chunks into the world for inventory ticks.
    fn tick_compass(&mut self, i: usize, slot: usize) {
        let Some(stack) = self.players[i].inventory[slot].as_ref() else { return };
        if stack.meta.is_none() || items::name(stack.item) != Some("minecraft:compass") {
            return;
        }
        let Some(crate::maps::LodestoneTracker { target: Some((dim, pos)), tracked: true }) =
            crate::maps::lodestone_tracker(stack) else { return };
        if dim != self.dim.key() || !self.block_at(pos).is_some_and(|b| blocks::name(b) != Some("minecraft:lodestone")) {
            return;
        }
        let mut compass = stack.clone();
        crate::maps::set_lodestone(&mut compass, None);
        self.players[i].put_slot(crate::session::Slot::Inventory(slot as u8), Some(compass));
    }

    /// `EmptyMapItem.use`: the empty map becomes a map of the area around the player.
    pub(super) fn use_empty_map(&mut self, i: usize, hand: Hand) -> bool {
        let slot = self.hand_slot(i, hand);
        let Some(stack) = self.players[i].inventory[slot].as_ref() else { return false };
        let tracking = crate::maps::empty_map_tracks(stack);
        if items::name(stack.item) != Some("minecraft:map")
            || self.players[i].game_mode == crate::session::GameMode::Spectator
        {
            return false;
        }
        let (x, z) = {
            let p = &self.players[i].position;
            (p.x.floor() as i32, p.z.floor() as i32)
        };
        self.consume_hand_item(i, hand);
        let at = self.players[i].position;
        self.block_sound(
            BlockPos::new(
                at.x.floor() as i32,
                at.y.floor() as i32,
                at.z.floor() as i32,
            ),
            "ui.cartography_table.take_result",
            1.0,
            1.0,
            None,
        );
        let Some(map) = self.filled_map(x, z, 0, tracking, false) else {
            return true;
        };
        let emptied = self.players[i].inventory[slot].is_none();
        if emptied {
            self.players[i].put_slot(crate::session::Slot::Inventory(slot as u8), Some(map));
        } else if super::inventory::add_to_main(&mut self.players[i], map.clone()) != 0 {
            self.throw_stack(i, map);
        }
        true
    }

    /// Allocate only on a validated take, never for a result preview. A scaled map
    /// starts blank on its new grid; a locked one keeps the exact old pixels and markers.
    pub(super) fn process_map(&mut self, source: i32, scale: bool) -> Option<i32> {
        let old = self.maps.data.get(&source)?;
        if old.locked || (scale && old.scale >= MAX_SCALE) {
            return None;
        }
        let mut copy = MapData::fresh(
            f64::from(old.center_x), f64::from(old.center_z), old.scale + u8::from(scale),
            old.tracking_position, old.unlimited_tracking, old.dimension,
        );
        if !scale {
            copy.center_x = old.center_x;
            copy.center_z = old.center_z;
            copy.locked = true;
            copy.locked_from = Some(source);
            copy.colors.clone_from(&old.colors);
            copy.banners.clone_from(&old.banners);
            copy.icons.clone_from(&old.icons);
        }
        let id = self.maps.next_id();
        self.maps.data.insert(id, copy);
        self.maps.mark_dirty(id);
        self.announce_map(id);
        Some(id)
    }

    /// The client does not allocate map IDs: a station transaction must have paid
    /// for and created this exact locked copy. Replays may only refresh its pixels.
    pub(super) fn map_copy_request(&mut self, i: usize, original: i32, copy: i32) {
        if self.maps.data.get(&copy).is_some_and(|data| data.locked && data.locked_from == Some(original)) {
            self.map_info_request(i, copy);
        }
    }

    /// Whether `stack` is a filled map that has data.
    fn map_of(&self, stack: &ItemStack) -> Option<i32> {
        crate::maps::is_map_item(stack.item)
            .then(|| map_id(stack))
            .flatten()
            .filter(|id| self.maps.data.contains_key(id))
    }

    fn inventory_holds_map(p: &Player, id: i32) -> bool {
        p.inventory
            .iter()
            .flatten()
            .any(|s| crate::maps::is_map_item(s.item) && map_id(s) == Some(id))
    }

    /// `MapItemSavedData.tickCarriedBy`: `frame` is the frame the map hangs in, if any.
    fn map_tick_carried_by(
        &mut self,
        i: usize,
        id: i32,
        stack: &ItemStack,
        frame: Option<(i32, BlockPos, i32)>,
    ) {
        let Some(mut data) = self.maps.data.remove(&id) else {
            return;
        };
        let time = self.world.age;
        let uuid = self.players[i].profile.uuid;
        let name = self.players[i].profile.name.clone();
        data.holder_mut(uuid);
        if !Self::inventory_holds_map(&self.players[i], id) && frame.is_none() {
            data.remove_icon(&name);
        }
        let mut gone = Vec::new();
        for (n, holder) in data.holders.iter().enumerate() {
            let other = self
                .players
                .iter()
                .find(|p| p.profile.uuid == holder.player);
            let alive = other.filter(|p| !p.closing);
            match alive {
                Some(p) if frame.is_some() || Self::inventory_holds_map(p, id) => {
                    if frame.is_none() && p.dim == data.dimension && data.tracking_position {
                        let key = p.profile.name.clone();
                        let (px, pz, yaw) = (p.position.x, p.position.z, f64::from(p.rotation.yaw));
                        // Added after the loop: the holders are borrowed here.
                        gone.push((n, Some((key, px, pz, yaw))));
                    }
                }
                _ => gone.push((n, None)),
            }
        }
        let mut removed = Vec::new();
        for (n, placed) in gone {
            match placed {
                Some((key, px, pz, yaw)) => {
                    data.add_icon(MapIconKind::Player, time, key, px, pz, yaw)
                }
                None => removed.push(n),
            }
        }
        for &n in removed.iter().rev() {
            let holder = data.holders.remove(n);
            if let Some(p) = self
                .players
                .iter()
                .find(|p| p.profile.uuid == holder.player)
            {
                data.remove_icon(&p.profile.name.clone());
            }
        }
        if let Some((frame_entity, pos, rotation)) = frame
            && data.tracking_position
        {
            let existing = data.frames.get(&frame_id(pos)).cloned();
            if let Some(old) = existing
                && old.entity_id != frame_entity
            {
                data.remove_icon(&frame_key(old.entity_id));
            }
            data.add_icon(
                MapIconKind::Frame,
                time,
                frame_key(frame_entity),
                f64::from(pos.x),
                f64::from(pos.z),
                f64::from(rotation),
            );
            let new = Frame {
                pos,
                rotation,
                entity_id: frame_entity,
            };
            if data.frames.insert(frame_id(pos), new.clone()) != Some(new) {
                self.maps.mark_dirty(id);
            }
        }
        // `MapDecorations` of the item (the target of an exploration map).
        for (key, kind, x, z, rotation) in crate::maps::map_decorations(stack) {
            if data.icons.iter().any(|(k, _)| *k == key) {
                continue;
            }
            if let Some(kind) = decoration_kind(&kind) {
                data.add_icon(kind, time, key, x, z, rotation);
            }
        }
        self.maps.data.insert(id, data);
    }

    /// `MapItem.update`: redraws the part of the map around player `i`.
    fn update_map(&mut self, i: usize, id: i32) {
        let Some(mut data) = self.maps.data.remove(&id) else {
            return;
        };
        if self.dim == data.dimension && !data.custom {
            let player = self.players[i].position;
            let uuid = self.players[i].profile.uuid;
            let changed = self.redraw(&mut data, player.x, player.z, uuid);
            if changed {
                self.maps.mark_dirty(id);
            }
        }
        self.maps.data.insert(id, data);
    }

    fn redraw(&self, data: &mut MapData, px: f64, pz: f64, uuid: Uuid) -> bool {
        let scale = 1_i32 << data.scale;
        let (center_x, center_z) = (data.center_x, data.center_z);
        let player_x = (px - f64::from(center_x)).floor() as i32 / scale + 64;
        let player_y = (pz - f64::from(center_z)).floor() as i32 / scale + 64;
        let mut radius = 128 / scale;
        let ceiling = self.dim.has_ceiling();
        if ceiling {
            radius /= 2;
        }
        let step = {
            let holder = data.holder_mut(uuid);
            holder.step += 1;
            holder.step
        };
        let mut changed = false;
        let mut consecutive = false;
        for img_x in (player_x - radius + 1)..(player_x + radius) {
            if (img_x & 15) as u32 != (step & 15) && !consecutive {
                continue;
            }
            consecutive = false;
            let mut previous_height = 0.0_f64;
            for img_y in (player_y - radius - 1)..(player_y + radius) {
                if !(0..128).contains(&img_x) || !(-1..128).contains(&img_y) {
                    continue;
                }
                let distance_sq = (img_x - player_x).pow(2) + (img_y - player_y).pow(2);
                let dither_black = distance_sq > (radius - 2) * (radius - 2);
                let min_x = (center_x / scale + img_x - 64) * scale;
                let min_z = (center_z / scale + img_y - 64) * scale;
                if self
                    .chunks
                    .get(ChunkPos {
                        x: min_x >> 4,
                        z: min_z >> 4,
                    })
                    .is_none()
                {
                    continue;
                }
                let mut counts: Vec<(u8, i32)> = Vec::new();
                let mut count = |color: u8, n: i32| {
                    if let Some(entry) = counts.iter_mut().find(|(c, _)| *c == color) {
                        entry.1 += n;
                    } else {
                        counts.push((color, n));
                    }
                };
                let mut water_depth = 0;
                let mut average_height = 0.0_f64;
                if ceiling {
                    let mut noise = min_x.wrapping_add(min_z.wrapping_mul(231_871));
                    noise = noise
                        .wrapping_mul(noise)
                        .wrapping_mul(31_287_121)
                        .wrapping_add(noise.wrapping_mul(11));
                    if (noise >> 20) & 1 == 0 {
                        count(color_of(default_block("minecraft:dirt")), 10);
                    } else {
                        count(color_of(default_block("minecraft:stone")), 100);
                    }
                    average_height = 100.0;
                } else {
                    for dx in 0..scale {
                        for dz in 0..scale {
                            let column = self.column(min_x + dx, min_z + dz);
                            water_depth += column.water_depth;
                            average_height += f64::from(column.height) / f64::from(scale * scale);
                            count(column.color, 1);
                        }
                    }
                }
                water_depth /= scale * scale;
                // `Multisets.copyHighestCountFirst`: the first of the highest counts.
                let color = counts
                    .iter()
                    .fold(None::<(u8, i32)>, |best, &(c, n)| match best {
                        Some((_, bn)) if bn >= n => best,
                        _ => Some((c, n)),
                    })
                    .map_or(map_colors::NONE, |(c, _)| c);
                let brightness = if color == map_colors::WATER {
                    let diff = f64::from(water_depth) * 0.1 + f64::from((img_x + img_y) & 1) * 0.2;
                    if diff < 0.5 {
                        map_colors::BRIGHTNESS_HIGH
                    } else if diff > 0.9 {
                        map_colors::BRIGHTNESS_LOW
                    } else {
                        map_colors::BRIGHTNESS_NORMAL
                    }
                } else {
                    let diff = (average_height - previous_height) * 4.0 / f64::from(scale + 4)
                        + (f64::from((img_x + img_y) & 1) - 0.5) * 0.4;
                    if diff > 0.6 {
                        map_colors::BRIGHTNESS_HIGH
                    } else if diff < -0.6 {
                        map_colors::BRIGHTNESS_LOW
                    } else {
                        map_colors::BRIGHTNESS_NORMAL
                    }
                };
                previous_height = average_height;
                if img_y >= 0
                    && distance_sq < radius * radius
                    && (!dither_black || (img_x + img_y) & 1 != 0)
                {
                    let packed = map_colors::packed(color, brightness);
                    let hit = data.update_color(img_x, img_y, packed);
                    changed |= hit;
                    consecutive |= hit;
                }
            }
        }
        changed
    }

    /// The map colour of the column at (`x`, `z`) as `MapItem.update` finds it.
    fn column(&self, x: i32, z: i32) -> Column {
        let min_y = self.dim.min_y();
        let Some(chunk) = self.chunks.get(ChunkPos {
            x: x >> 4,
            z: z >> 4,
        }) else {
            return Column {
                color: map_colors::NONE,
                water_depth: 0,
                height: min_y,
            };
        };
        let top = i32::from(chunk.height(
            composter_world::HeightmapKind::WorldSurface,
            (x & 15) as usize,
            (z & 15) as usize,
        ));
        let mut column_y = top + min_y;
        let mut water_depth = 0;
        #[allow(clippy::needless_late_init)]
        let state;
        if column_y <= min_y {
            state = default_block("minecraft:bedrock");
        } else {
            let mut found;
            loop {
                column_y -= 1;
                found = self
                    .block_at(BlockPos::new(x, column_y, z))
                    .unwrap_or(BlockState::AIR);
                if color_of(found) != map_colors::NONE || column_y <= min_y {
                    break;
                }
            }
            let mut shown = found;
            if column_y > min_y
                && let Some(fluid) = blocks::fluid(found)
            {
                let mut solid_y = column_y - 1;
                loop {
                    let below = self
                        .block_at(BlockPos::new(x, solid_y, z))
                        .unwrap_or(BlockState::AIR);
                    solid_y -= 1;
                    water_depth += 1;
                    if solid_y <= min_y || blocks::fluid(below).is_none() {
                        break;
                    }
                }
                // `getCorrectStateForFluidBlock`: a fluid that is not under a sturdy top shows as
                // the fluid itself.
                if !blocks::is_solid_full_cube(found) {
                    shown = default_block(match fluid.kind {
                        blocks::FluidKind::Water => "minecraft:water",
                        blocks::FluidKind::Lava => "minecraft:lava",
                    });
                }
            }
            state = shown;
        }
        Column {
            color: color_of(state),
            water_depth,
            height: column_y,
        }
    }

    /// The per-player part of the tick: carried maps are kept up to date and sent.
    pub(super) fn tick_maps(&mut self, i: usize) {
        for slot in 0..self.players[i].inventory.len() {
            self.tick_compass(i, slot);
        }
        let held = usize::from(self.players[i].held);
        let offhand = usize::from(crate::session::OFFHAND_SLOT);
        let carried: Vec<(usize, i32, ItemStack)> = self.players[i]
            .inventory
            .iter()
            .enumerate()
            .filter_map(|(slot, s)| {
                let s = s.as_ref().filter(|s| crate::maps::is_map_item(s.item))?;
                let id = self.map_of(s)?;
                Some((slot, id, s.clone()))
            })
            .collect();
        if carried.is_empty() {
            return;
        }
        for (slot, id, stack) in &carried {
            self.map_tick_carried_by(i, *id, stack, None);
            let in_hand = *slot == held || *slot == offhand;
            if in_hand && self.maps.data.get(id).is_some_and(|d| !d.locked) {
                self.update_map(i, *id);
            }
        }
        let mut sent = BTreeSet::new();
        for (_, id, _) in &carried {
            if sent.insert(*id) {
                self.send_map_update(i, *id);
            }
        }
    }

    /// A client that asks for a map (Bedrock `MapInfoRequest`) gets all of it again, but only
    /// for a map it carries.
    pub(super) fn map_info_request(&mut self, i: usize, id: i32) {
        if !Self::inventory_holds_map(&self.players[i], id) {
            return;
        }
        let uuid = self.players[i].profile.uuid;
        if let Some(data) = self.maps.data.get_mut(&id) {
            let holder = data.holder_mut(uuid);
            *holder = Holder::new(uuid);
        }
        self.send_map_update(i, id);
    }

    /// `HoldingPlayer.nextUpdatePacket`.
    fn send_map_update(&mut self, i: usize, id: i32) {
        let uuid = self.players[i].profile.uuid;
        let Some(data) = self.maps.data.get_mut(&id) else {
            return;
        };
        let (scale, locked, dimension) = (data.scale, data.locked, data.dimension);
        let center = (data.center_x, data.center_z);
        let icon_list: Vec<MapIcon> = data.icons.iter().map(|(_, icon)| icon.clone()).collect();
        let colors = data.colors.clone();
        let holder = data.holder_mut(uuid);
        let patch = if holder.dirty_data {
            holder.dirty_data = false;
            let (x0, y0) = (holder.min_x as usize, holder.min_y as usize);
            let width = holder.max_x as usize + 1 - x0;
            let height = holder.max_y as usize + 1 - y0;
            let mut pixels = Vec::with_capacity(width * height);
            for y in 0..height {
                let row = (y0 + y) * SIZE + x0;
                pixels.extend_from_slice(&colors[row..row + width]);
            }
            Some(MapPatch {
                start_x: x0 as u8,
                start_y: y0 as u8,
                width: width as u8,
                height: height as u8,
                colors: pixels,
            })
        } else {
            None
        };
        let icons = if holder.dirty_icons && {
            let due = holder.tick.is_multiple_of(5);
            holder.tick += 1;
            due
        } {
            holder.dirty_icons = false;
            Some(icon_list)
        } else {
            None
        };
        if patch.is_none() && icons.is_none() {
            return;
        }
        self.players[i].send(ViewUpdate::MapData(MapUpdate {
            map_id: id,
            scale,
            locked,
            dimension,
            center,
            icons,
            patch,
        }));
    }

    /// `ServerEntity.sendChanges` for a frame with a map: every ten ticks the viewers of the
    /// frame are made carriers of the map and get its changes.
    pub(super) fn tick_frame_maps(&mut self) {
        if !self.ticks.is_multiple_of(10) || self.hangings.is_empty() {
            return;
        }
        let frames: Vec<(i32, i32, ItemStack, BlockPos, i32)> = self
            .hangings
            .iter()
            .filter_map(|(&entity, h)| {
                let Decor::Frame {
                    item: Some(item), ..
                } = &h.decor
                else {
                    return None;
                };
                let id = self.map_of(item)?;
                Some((entity, id, item.clone(), h.pos, facing_rotation(h)))
            })
            .collect();
        for (entity, id, stack, pos, rotation) in frames {
            let viewers: Vec<usize> = (0..self.players.len())
                .filter(|&p| {
                    let p = &self.players[p];
                    !p.closing && p.here && p.visible.contains(&entity)
                })
                .collect();
            for i in viewers {
                self.map_tick_carried_by(i, id, &stack, Some((entity, pos, rotation)));
                self.send_map_update(i, id);
            }
        }
    }

    /// `ItemFrame.removeFramedMap`.
    pub(super) fn release_framed_map(&mut self, h: &Hanging, entity: i32) {
        if let Decor::Frame {
            item: Some(item), ..
        } = &h.decor
            && let Some(id) = map_id(item)
            && let Some(data) = self.maps.data.get_mut(&id)
        {
            data.removed_from_frame(h.pos, entity);
            self.maps.mark_dirty(id);
        }
    }

    /// Whether the map in `stack` already tracks more than the limit (`isTrackedCountOverLimit`).
    pub(super) fn map_over_limit(&self, stack: &ItemStack) -> bool {
        self.map_of(stack)
            .and_then(|id| self.maps.data.get(&id))
            .is_some_and(|d| d.over_limit(TRACKED_LIMIT))
    }
}

/// `placedInFrame.getDirection().get2DDataValue() * 90`.
fn facing_rotation(h: &Hanging) -> i32 {
    match h.facing {
        composter_world::Face::South => 0,
        composter_world::Face::West => 90,
        composter_world::Face::North => 180,
        composter_world::Face::East => 270,
        _ => 0,
    }
}

fn default_block(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or(BlockState::AIR)
}

/// What the loot evaluator's `exploration_map` needs: the generator that finds the structure and
/// the maps it creates (`ExplorationMapFunction`).
pub(in crate::game) struct MapExplorer<'a> {
    pub maps: &'a mut Maps,
    pub generator: &'a dyn composter_world::ChunkGenerator,
    pub dim: Dimension,
}

/// `BiomeTags.WATER_ON_MAP_OUTLINES`: oceans, rivers and swamps.
fn water_on_map_outline(biome: &str) -> bool {
    matches!(
        biome.strip_prefix("minecraft:").unwrap_or(biome),
        "frozen_ocean"
            | "ocean"
            | "cold_ocean"
            | "lukewarm_ocean"
            | "warm_ocean"
            | "deep_frozen_ocean"
            | "deep_cold_ocean"
            | "deep_ocean"
            | "deep_lukewarm_ocean"
            | "river"
            | "frozen_river"
            | "swamp"
            | "mangrove_swamp"
    )
}

impl MapExplorer<'_> {
    /// `ExplorationMapFunction.run` for the map item at `request.origin`: the components
    /// (`map_id`, the `+` target in `map_decorations`) of the map for the nearest structure.
    pub fn explore(
        &mut self,
        request: &composter_data::loot_json::ExploreRequest,
    ) -> Option<serde_json::Map<String, serde_json::Value>> {
        use serde_json::json;
        let ox = request.origin[0].floor() as i32;
        let oz = request.origin[2].floor() as i32;
        let skip = request.skip_existing_chunks;
        let claimed = &self.maps.claimed;
        let (structure, x, z) = self.generator.locate_map_structure(
            &request.destination,
            ox,
            oz,
            request.search_radius,
            &mut |s, x, z| !skip || !claimed.contains(&(s.to_owned(), x, z)),
        )?;
        if skip {
            self.maps.claimed.insert((structure, x, z));
        }
        let zoom = request.zoom.clamp(0, i32::from(MAX_SCALE)) as u8;
        let id = self.maps.create(x, z, zoom, true, true, self.dim);
        self.render_biome_preview(id);
        let decoration = if request.decoration.contains(':') {
            request.decoration.clone()
        } else {
            format!("minecraft:{}", request.decoration)
        };
        let mut components = serde_json::Map::new();
        components.insert("minecraft:map_id".into(), json!(id));
        components.insert(
            "minecraft:map_decorations".into(),
            json!({"+": {"type": decoration, "x": x, "z": z, "rotation": 180.0}}),
        );
        Some(components)
    }

    /// `MapItem.renderBiomePreviewMap`: the watery biomes drawn as an outline.
    fn render_biome_preview(&mut self, id: i32) {
        let Some(data) = self.maps.data.get_mut(&id) else {
            return;
        };
        if data.dimension != self.dim {
            return;
        }
        let scale = 1i32 << data.scale;
        let start_x = data.center_x / scale - 64;
        let start_z = data.center_z / scale - 64;
        let sea_level = self.generator.sea_level();
        let watery: Vec<bool> = (0..SIZE * SIZE)
            .map(|i| {
                let (column, row) = ((i % SIZE) as i32, (i / SIZE) as i32);
                self.generator
                    .biome_name_at((start_x + column) * scale, sea_level, (start_z + row) * scale)
                    .is_some_and(|b| water_on_map_outline(&b))
            })
            .collect();
        let is_watery = |x: i32, z: i32| watery[x as usize + z as usize * SIZE];
        for mx in 1..127 {
            for mz in 1..127 {
                let mut around = 0;
                for dx in -1..2 {
                    for dz in -1..2 {
                        if (dx != 0 || dz != 0) && is_watery(mx + dx, mz + dz) {
                            around += 1;
                        }
                    }
                }
                let mut brightness = map_colors::BRIGHTNESS_LOWEST;
                let mut color = map_colors::NONE;
                if is_watery(mx, mz) {
                    // `MapColor.COLOR_ORANGE`.
                    color = 15;
                    if around > 7 && mz % 2 == 0 {
                        brightness = match (mx + (((mz as f32).sin() * 7.0) as i32)) / 8 % 5 {
                            0 | 4 => map_colors::BRIGHTNESS_LOW,
                            1 | 3 => map_colors::BRIGHTNESS_NORMAL,
                            _ => map_colors::BRIGHTNESS_HIGH,
                        };
                    } else if around > 7 {
                        color = map_colors::NONE;
                    } else if around > 5 {
                        brightness = map_colors::BRIGHTNESS_NORMAL;
                    } else if around > 1 {
                        brightness = map_colors::BRIGHTNESS_LOW;
                    }
                } else if around > 0 {
                    // `MapColor.COLOR_BROWN`.
                    color = 26;
                    brightness = if around > 3 {
                        map_colors::BRIGHTNESS_NORMAL
                    } else {
                        map_colors::BRIGHTNESS_LOWEST
                    };
                }
                if color != map_colors::NONE {
                    data.colors[mx as usize + mz as usize * SIZE] = map_colors::packed(color, brightness);
                }
            }
        }
    }
}

/// The destination tag and decoration of the exploration maps villagers sell
/// (`VillagerTrades.createBasicExplorerMapTrades` and the monument, trial chambers and mansion
/// trades), by the item they give.
fn trade_map(item: &str) -> Option<(&'static str, &'static str)> {
    Some(match item.strip_prefix("minecraft:")? {
        "taiga_village_map" => ("#minecraft:on_taiga_village_maps", "minecraft:village_taiga"),
        "swamp_hut_map" => ("#minecraft:on_swamp_hut_maps", "minecraft:swamp_hut"),
        "snowy_village_map" => ("#minecraft:on_snowy_village_maps", "minecraft:village_snowy"),
        "savanna_village_map" => ("#minecraft:on_savanna_village_maps", "minecraft:village_savanna"),
        "plains_village_map" => ("#minecraft:on_plains_village_maps", "minecraft:village_plains"),
        "jungle_pyramid_map" => ("#minecraft:on_jungle_pyramid_maps", "minecraft:jungle_temple"),
        "desert_village_map" => ("#minecraft:on_desert_village_maps", "minecraft:village_desert"),
        "ocean_monument_map" => ("#minecraft:on_ocean_monument_maps", "minecraft:monument"),
        "buried_trial_chambers_map" => ("#minecraft:on_buried_trial_chambers_maps", "minecraft:trial_chambers"),
        "woodland_mansion_map" => ("#minecraft:on_woodland_mansion_maps", "minecraft:mansion"),
        _ => return None,
    })
}

/// `ExplorationMapFunction` for the map a cartographer sells: gives `stack` its map and target.
/// `false` when the item is no explorer map or no structure is near `origin`.
pub(in crate::game) fn fill_trade_map(
    maps: &mut Maps,
    generator: &dyn composter_world::ChunkGenerator,
    dim: Dimension,
    origin: [f64; 3],
    stack: &mut ItemStack,
) -> bool {
    let Some((destination, decoration)) = items::name(stack.item).and_then(trade_map) else {
        return false;
    };
    let request = composter_data::loot_json::ExploreRequest {
        origin,
        destination: destination.to_owned(),
        decoration: decoration.to_owned(),
        zoom: 2,
        search_radius: 100,
        skip_existing_chunks: true,
    };
    let Some(components) = (MapExplorer { maps, generator, dim }).explore(&request) else {
        return false;
    };
    let mut loot = super::loot_items::to_loot(stack);
    loot.components.extend(components);
    match super::loot_items::from_loot(stack, &loot) {
        Some(filled) => {
            *stack = filled;
            true
        }
        None => false,
    }
}

// ---- the Bukkit map API (`MapView`, `MapCanvas`) ----------------------------------------------------------------

/// Prefix of the keys of the decorations a plugin's renderers put on a map.
const PLUGIN_ICON: &str = "bukkit-";

fn hex_of(colors: &[u8]) -> String {
    colors.iter().map(|b| format!("{b:02x}")).collect()
}

impl Game {
    /// The operations behind `MapView`: see `api12.rs` for the argument shapes.
    pub(super) fn api_map_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        let int = |i: usize| a.get(i).and_then(|s| s.parse::<i32>().ok());
        let text = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
        match op {
            // dimension key, centre x, z, scale, tracking, unlimited -> [id]
            "map_create" => {
                let dim = Dimension::from_key(text(0))?;
                let scale = u8::try_from(int(3)?).ok().filter(|s| *s <= MAX_SCALE)?;
                let id = self.maps.create(int(1)?, int(2)?, scale, text(4) == "1", text(5) == "1", dim);
                self.maps.data.get_mut(&id)?.custom = true;
                Some(vec![id.to_string()])
            }
            // id -> [dimension key, centre x, centre z, scale, locked, tracking, unlimited, custom]; none when unknown
            "map_get" => {
                let d = self.maps.data.get(&int(0)?)?;
                Some(vec![
                    d.dimension.key().to_owned(),
                    d.center_x.to_string(),
                    d.center_z.to_string(),
                    d.scale.to_string(),
                    u8::from(d.locked).to_string(),
                    u8::from(d.tracking_position).to_string(),
                    u8::from(d.unlimited_tracking).to_string(),
                    u8::from(d.custom).to_string(),
                ])
            }
            // id, key, value: centre_x, centre_z, scale, locked, tracking, unlimited, custom, dimension
            "map_set" => {
                let id = int(0)?;
                let data = self.maps.data.get_mut(&id)?;
                let v = text(2);
                match text(1) {
                    "centre_x" => data.center_x = v.parse().ok()?,
                    "centre_z" => data.center_z = v.parse().ok()?,
                    "scale" => data.scale = v.parse::<u8>().ok().filter(|s| *s <= MAX_SCALE)?,
                    "locked" => data.locked = v == "1",
                    "tracking" => data.tracking_position = v == "1",
                    "unlimited" => data.unlimited_tracking = v == "1",
                    "custom" => data.custom = v == "1",
                    "dimension" => data.dimension = Dimension::from_key(v)?,
                    _ => return None,
                }
                data.mark_icons_dirty();
                self.maps.mark_dirty(id);
                Some(Vec::new())
            }
            // id -> [the 128 x 128 colour ids as hex]
            "map_pixels" => Some(vec![hex_of(&self.maps.data.get(&int(0)?)?.colors)]),
            // id, x, y, width, height, colours as hex -> [number of pixels that changed]
            "map_paint" => {
                let id = int(0)?;
                let (x0, y0) = (usize::try_from(int(1)?).ok()?, usize::try_from(int(2)?).ok()?);
                let (w, h) = (usize::try_from(int(3)?).ok()?, usize::try_from(int(4)?).ok()?);
                if x0 + w > SIZE || y0 + h > SIZE || text(5).len() != w * h * 2 {
                    return None;
                }
                let bytes: Option<Vec<u8>> = (0..w * h)
                    .map(|i| u8::from_str_radix(text(5).get(i * 2..i * 2 + 2)?, 16).ok())
                    .collect();
                let bytes = bytes?;
                let data = self.maps.data.get_mut(&id)?;
                let mut changed = 0;
                for y in 0..h {
                    for x in 0..w {
                        changed += i32::from(data.update_color((x0 + x) as i32, (y0 + y) as i32, bytes[y * w + x]));
                    }
                }
                if changed > 0 {
                    self.maps.mark_dirty(id);
                }
                Some(vec![changed.to_string()])
            }
            // id, then one "type;x;y;rotation;caption" per decoration: replaces the plugin's decorations
            "map_icons" => {
                let id = int(0)?;
                let data = self.maps.data.get_mut(&id)?;
                let before = data.icons.len();
                data.icons.retain(|(k, _)| !k.starts_with(PLUGIN_ICON));
                let mut changed = data.icons.len() != before;
                for (n, line) in a[1..].iter().enumerate() {
                    let f: Vec<&str> = line.splitn(5, ';').collect();
                    let [kind, x, y, rotation, caption] = f.as_slice() else { return None };
                    let icon = MapIcon {
                        kind: decoration_kind(kind)?,
                        x: x.parse().ok()?,
                        y: y.parse().ok()?,
                        rotation: rotation.parse::<u8>().ok()? & 15,
                        name: (!caption.is_empty()).then(|| (*caption).to_owned()),
                    };
                    data.icons.push((format!("{PLUGIN_ICON}{n}"), icon));
                    changed = true;
                }
                if changed {
                    data.mark_icons_dirty();
                    self.maps.mark_dirty(id);
                }
                Some(Vec::new())
            }
            // player uuid, id: `Player.sendMap`: the whole map is sent again
            "map_send" => {
                let i = self.player_index(Uuid::parse_str(text(0)).ok()?)?;
                let id = int(1)?;
                let data = self.maps.data.get_mut(&id)?;
                let uuid = self.players[i].profile.uuid;
                *data.holder_mut(uuid) = Holder::new(uuid);
                self.send_map_update(i, id);
                Some(Vec::new())
            }
            // -> one "player uuid;map id" per map in a main or off hand
            "maps_held" => {
                let mut out = Vec::new();
                for p in &self.players {
                    for slot in [usize::from(p.held), usize::from(crate::session::OFFHAND_SLOT)] {
                        let Some(s) = p.inventory.get(slot).and_then(Option::as_ref) else { continue };
                        if let Some(id) = self.map_of(s) {
                            out.push(format!("{};{id}", p.profile.uuid));
                        }
                    }
                }
                Some(out)
            }
            // id: whether the map exists
            "map_exists" => int(0).filter(|id| self.maps.data.contains_key(id)).map(|_| Vec::new()),
            _ => None,
        }
    }

    /// `Server.createExplorerMap` / `ItemFactory.createExplorerMap`: a filled map for the nearest structure.
    pub(super) fn api_explorer_map(&mut self, a: &[String]) -> Option<ItemStack> {
        let f = |i: usize| a.get(i).and_then(|s| s.parse::<f64>().ok());
        let dim = Dimension::from_key(a.first()?)?;
        let request = composter_data::loot_json::ExploreRequest {
            origin: [f(1)?, f(2)?, f(3)?],
            destination: a.get(4)?.clone(),
            decoration: a.get(5)?.clone(),
            zoom: a.get(6)?.parse().ok()?,
            search_radius: a.get(7)?.parse().ok()?,
            skip_existing_chunks: a.get(8).is_some_and(|s| s == "1"),
        };
        let generator = self.generator_of(dim)?;
        let mut explorer = MapExplorer { maps: &mut self.maps, generator: &*generator, dim };
        let components = explorer.explore(&request)?;
        let item = Self::filled_map_item()?;
        let loot = composter_data::loot_json::LootStack { name: "minecraft:filled_map".into(), count: 1, components };
        super::loot_items::from_loot(&ItemStack::new(item, 1), &loot)
    }
}