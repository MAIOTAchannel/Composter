//! Atomic validation of Bukkit Banner / Skull snapshots. Never send arbitrary
//! block entity NBT to the world; the delta codec accepts only decoration keys.
use composter_data::blocks;
use composter_nbt::Compound;
use composter_world::{BlockEntity, BlockPos, BlockState, Decoration, ItemStack};

use super::Game;
use super::structures::{hex, unhex};

/// ItemStack components and their block entity names. The generic item custom
/// data and a tile's PublicBukkitValues are *not* interchangeable.
fn fields(kind: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        "minecraft:banner" => &[("minecraft:banner_patterns", "patterns")],
        "minecraft:skull" => &[
            ("minecraft:profile", "profile"),
            ("minecraft:note_block_sound", "note_block_sound"),
        ],
        _ => &[],
    }
}

fn name_key(kind: &str) -> &'static str {
    if kind == "minecraft:banner" { "CustomName" } else { "custom_name" }
}

/// Validate before applying placement or consuming the held item. A plugin may
/// replace the placement with a different block, which has no claim to this data.
pub(super) fn from_item(state: BlockState, item: &ItemStack) -> Result<Option<Decoration>, ()> {
    let Some(id @ ("minecraft:skull" | "minecraft:banner")) = blocks::block_entity_type(state) else {
        return Ok(None);
    };
    if blocks::item(state) != Some(item.item) {
        return Ok(None);
    }
    let Some(meta) = &item.meta else { return Ok(None) };
    let mut tags = Compound::new();
    if let Some(name) = meta.custom_name_tag() {
        tags.insert(name_key(id), name);
    }
    if let Some(disk) = meta.disk_components.as_ref() {
        let components = disk.to_nbt();
        for &(component, field) in fields(id) {
            if let Some(value) = components.get(component)
                .or_else(|| components.get(component.trim_start_matches("minecraft:")))
            {
                tags.insert(field, value.clone());
            }
        }
    }
    if tags.is_empty() { return Ok(None); }
    Decoration::capture(id, &tags).map(Some).ok_or(())
}

/// VanillaBlockLoot: all skulls copy custom names, only player heads copy
/// profile and note_block_sound; banners copy their ordered pattern layers.
pub(super) fn copy_to_drop(state: BlockState, data: &Decoration, stack: &mut ItemStack) {
    if blocks::item(state) != Some(stack.item) || blocks::block_entity_type(state) != Some(data.id()) {
        return;
    }
    let tags = data.fields();
    if let Some(name) = tags.get(name_key(data.id())) {
        let text = composter_world::Component(name.clone()).text();
        let mut meta = stack.meta.as_deref().cloned().unwrap_or_default();
        meta.custom_name_component = composter_world::NameComponent::of(&text, name);
        meta.custom_name = Some(text);
        stack.meta = Some(std::sync::Arc::new(meta));
    }
    if data.id() == "minecraft:banner" || composter_data::items::name(stack.item) == Some("minecraft:player_head") {
        for &(component, field) in fields(data.id()) {
            if let Some(value) = tags.get(field) {
                crate::components::set(stack, component, Some(value.clone()));
            }
        }
    }
}

impl Game {
    pub(super) fn decoration_at(&self, pos: BlockPos) -> Option<&Decoration> {
        match self.chunks.entity(pos) {
            Some(BlockEntity::Decoration(data)) => Some(data),
            _ => None,
        }
    }

    pub(super) fn place_decoration(&mut self, pos: BlockPos, state: BlockState, data: Decoration) {
        if self.block_at(pos).and_then(blocks::block_id) == blocks::block_id(state)
            && let Some(BlockEntity::Decoration(actual)) = self.chunks.entity_mut(pos)
            && actual.id() == data.id()
        {
            *actual = data;
            self.send_block_entity(pos);
        }
    }

    pub(super) fn decoration_op(&mut self, op: &str, a: &[String]) -> Option<Vec<String>> {
        let [x, y, z, snapshot, rest @ ..] = a else { return None };
        let pos = BlockPos::new(x.parse().ok()?, y.parse().ok()?, z.parse().ok()?);
        let original = BlockState(snapshot.parse().ok()?);
        let id = blocks::block_entity_type(original)?;
        if !matches!(id, "minecraft:banner" | "minecraft:skull")
            || !self.in_world_height(pos)
            || !self.chunks.ensure(pos.chunk())
        {
            return None;
        }
        let current = self.block_at(pos)?;
        // Even a forced update is confined to the same tile family.
        if blocks::block_entity_type(current) != Some(id) {
            return None;
        }
        let data = match self.chunks.entity(pos) {
            Some(BlockEntity::Decoration(data)) if data.id() == id => data.clone(),
            None => Decoration::capture(id, &composter_nbt::Compound::new())?,
            _ => return None, // opaque, stale or foreign payload
        };
        if op == "decoration_get" {
            return (current == original && rest.is_empty()).then(|| vec![hex(data.bytes())]);
        }
        let [state, force, physics, delta] = rest else { return None };
        let state = BlockState(state.parse().ok()?);
        let force = force.parse::<bool>().ok()?;
        let physics = physics.parse::<bool>().ok()?;
        if blocks::block_entity_type(state) != Some(id)
            || (!force && blocks::block_id(current) != blocks::block_id(original))
            || delta.len() > 2 * composter_nbt::Limits::default().max_bytes
        {
            return None;
        }
        let bytes = unhex(delta)?;
        let next = data.updated(&bytes)?;
        if current != state {
            if physics {
                self.api_set_block(pos, state);
            } else {
                self.set_block(pos, state);
            }
        }
        if self.block_at(pos) != Some(state) || !self.chunks.ensure_data_entity(pos) {
            return None;
        }
        let BlockEntity::Decoration(live) = self.chunks.entity_mut(pos)? else { return None };
        if live.id() != id {
            return None;
        }
        // A physics callback may have committed independent fields. Merge into
        // the latest payload rather than rolling back its unrelated changes.
        *live = if live == &data { next } else { live.updated(&bytes)? };
        self.send_block_entity(pos);
        Some(Vec::new())
    }
}
