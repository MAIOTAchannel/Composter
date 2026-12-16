//! The bridge between item stacks and the loot evaluator of `composter_data::loot_json`: stacks are
//! converted to [`LootStack`]s (components as data pack JSON) and back, and the game's chunks
//! answer the evaluator's world queries. Also unpacking of `LootTable` containers
//! (`RandomizableContainer.unpackLootTable`).

use composter_data::loot_json::{BlockInfo, EntityInfo, JsonContext, LootStack, LootWorld};
use composter_data::{blocks, enchantments, items};
use composter_nbt::{Compound, Tag};
use composter_world::{BlockPos, BlockEntity, ItemDiskComponents};
use serde_json::{Map, Number, Value, json};

use super::chunks::ChunkCache;
use crate::session::{Enchantment, ItemMeta, ItemStack};

/// `ComponentSerialization` reduced to the plain text of a component.
pub(crate) fn plain_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Object(o) => {
            let mut out = o
                .get("text")
                .or_else(|| o.get("translate"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            for extra in o.get("extra").and_then(Value::as_array).into_iter().flatten() {
                out.push_str(&plain_text(extra));
            }
            out
        }
        Value::Array(list) => list.iter().map(plain_text).collect(),
        _ => String::new(),
    }
}

pub(crate) fn tag_to_json(tag: &Tag) -> Value {
    match tag {
        Tag::Byte(v) => json!(v),
        Tag::Short(v) => json!(v),
        Tag::Int(v) => json!(v),
        Tag::Long(v) => json!(v),
        Tag::Float(v) => Number::from_f64(f64::from(*v)).map_or(Value::Null, Value::Number),
        Tag::Double(v) => Number::from_f64(*v).map_or(Value::Null, Value::Number),
        Tag::String(s) => Value::String(s.clone()),
        Tag::ByteArray(v) => json!(v),
        Tag::IntArray(v) => json!(v),
        Tag::LongArray(v) => json!(v),
        Tag::List(list) => Value::Array(list.iter().map(tag_to_json).collect()),
        Tag::Compound(c) => Value::Object(c.0.iter().map(|(k, v)| (k.clone(), tag_to_json(v))).collect()),
    }
}

/// JSON to NBT the way the data pack codecs write it: integers are ints (longs when large),
/// fractions floats, booleans bytes.
pub(crate) fn json_to_tag(v: &Value) -> Tag {
    match v {
        Value::Null => Tag::Compound(Compound::new()),
        Value::Bool(b) => Tag::bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => i32::try_from(i).map_or(Tag::Long(i), Tag::Int),
            None => Tag::Float(n.as_f64().unwrap_or(0.0) as f32),
        },
        Value::String(s) => Tag::String(s.clone()),
        Value::Array(list) => {
            let tags: Vec<Tag> = list.iter().map(json_to_tag).collect();
            // A list holds one tag type: later elements follow the first.
            let first = tags.first().map(Tag::type_id);
            Tag::List(
                tags.into_iter()
                    .filter(|t| Some(t.type_id()) == first)
                    .collect(),
            )
        }
        Value::Object(o) => Tag::Compound(Compound(o.iter().map(|(k, v)| (k.clone(), json_to_tag(v))).collect())),
    }
}

fn enchantments_json(list: &[Enchantment]) -> Value {
    let mut map = Map::new();
    for e in list {
        if let Some(name) = enchantments::name(u32::from(e.id)) {
            map.insert(name.to_owned(), json!(e.level));
        }
    }
    Value::Object(map)
}

fn enchantments_from(v: &Value) -> Vec<Enchantment> {
    let map = v.get("levels").unwrap_or(v);
    map.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, level)| {
            let id = enchantments::id(&composter_data::loot_json::namespaced(name))?;
            let level = level.as_i64()?.clamp(1, 255) as u8;
            Some(Enchantment { id: id as u16, level })
        })
        .collect()
}

/// A stack as the evaluator sees it.
pub(crate) fn to_loot(stack: &ItemStack) -> LootStack {
    let mut out = LootStack::new(items::name(stack.item).unwrap_or("minecraft:air"), i32::from(stack.count));
    if let Some(meta) = &stack.meta {
        if let Some(disk) = &meta.disk_components {
            for (key, tag) in &disk.to_nbt().0 {
                out.components.insert(key.clone(), tag_to_json(tag));
            }
        }
        if let Some(name) = &meta.custom_name {
            out.components.insert(
                "minecraft:custom_name".into(),
                match meta.custom_name_tag() {
                    Some(tag @ (Tag::Compound(_) | Tag::List(_))) => tag_to_json(&tag),
                    _ => json!(name),
                },
            );
        }
        if !meta.lore.is_empty() {
            out.components.insert("minecraft:lore".into(), json!(meta.lore));
        }
        if !meta.enchantments.is_empty() {
            out.components
                .insert("minecraft:enchantments".into(), enchantments_json(&meta.enchantments));
        }
        if !meta.stored_enchantments.is_empty() {
            out.components.insert(
                "minecraft:stored_enchantments".into(),
                enchantments_json(&meta.stored_enchantments),
            );
        }
        if meta.unbreakable {
            out.components.insert("minecraft:unbreakable".into(), json!({}));
        }
        if meta.repair_cost > 0 {
            out.components.insert("minecraft:repair_cost".into(), json!(meta.repair_cost));
        }
    }
    if stack.damage > 0 {
        out.components.insert("minecraft:damage".into(), json!(stack.damage));
    }
    out
}

/// The stack `new` describes, built on `base` so that components the evaluator did not touch keep
/// their exact stored form. `None` for an empty or invalid result.
pub(crate) fn from_loot(base: &ItemStack, new: &LootStack) -> Option<ItemStack> {
    if new.count <= 0 {
        return None;
    }
    let item = items::id(&new.name).filter(|&i| i != 0)?;
    let max = items::max_stack_size(item).max(1);
    let mut stack = base.clone();
    stack.item = item;
    stack.count = new.count.clamp(1, i32::from(max)) as u8;
    if item != base.item {
        stack.damage = 0;
    }
    let old = to_loot(base).components;
    let mut meta: ItemMeta = stack.meta.as_deref().cloned().unwrap_or_default();
    let mut disk = meta.disk_components.as_ref().map(ItemDiskComponents::to_nbt).unwrap_or_default();
    let mut set = |key: &str, value: Option<&Value>, stack: &mut ItemStack, meta: &mut ItemMeta| {
        match key {
            "minecraft:custom_name" => {
                meta.custom_name = value.map(plain_text).filter(|s| !s.is_empty());
                meta.custom_name_component = value
                    .zip(meta.custom_name.as_deref())
                    .and_then(|(v, text)| composter_world::NameComponent::of(text, &json_to_tag(v)));
            }
            "minecraft:lore" => {
                meta.lore = value
                    .and_then(Value::as_array)
                    .map(|l| l.iter().map(plain_text).collect())
                    .unwrap_or_default();
            }
            "minecraft:enchantments" => meta.enchantments = value.map(enchantments_from).unwrap_or_default(),
            "minecraft:stored_enchantments" => {
                meta.stored_enchantments = value.map(enchantments_from).unwrap_or_default();
            }
            "minecraft:unbreakable" => meta.unbreakable = value.is_some(),
            "minecraft:repair_cost" => {
                meta.repair_cost = value.and_then(Value::as_u64).unwrap_or(0).min(u64::from(u32::MAX)) as u32;
            }
            "minecraft:damage" => {
                stack.damage = value.and_then(Value::as_u64).unwrap_or(0).min(u64::from(u16::MAX)) as u16;
            }
            other => match value {
                Some(v) => {
                    disk.insert(other, json_to_tag(v));
                }
                None => {
                    disk.0.remove(other);
                }
            },
        }
    };
    for (key, value) in &new.components {
        if old.get(key) != Some(value) {
            set(key, Some(value), &mut stack, &mut meta);
        }
    }
    for key in old.keys() {
        if !new.components.contains_key(key) {
            set(key, None, &mut stack, &mut meta);
        }
    }
    meta.disk_components = if disk.is_empty() { None } else { ItemDiskComponents::from_nbt(disk).ok() };
    stack.meta = if meta == ItemMeta::default() { None } else { Some(meta.into()) };
    super::inventory::sanitize_stack(&stack)
}

/// An item freshly made by the evaluator.
pub(crate) fn new_item(loot: &LootStack) -> Option<ItemStack> {
    let item = items::id(&loot.name).filter(|&i| i != 0)?;
    from_loot(&ItemStack::new(item, 1), loot)
}

/// The enchantments of a stack's main components by name (`minecraft:looting` -> 2).
pub(crate) fn enchantment_list(stack: &ItemStack) -> Vec<(String, i32)> {
    let Some(meta) = &stack.meta else {
        return Vec::new();
    };
    meta.enchantments
        .iter()
        .filter_map(|e| Some((enchantments::name(u32::from(e.id))?.to_owned(), i32::from(e.level))))
        .collect()
}

/// What the evaluator may ask the game's chunks.
pub(crate) struct ChunkWorld<'a> {
    pub chunks: &'a ChunkCache,
    /// Makes the maps of `exploration_map`.
    explorer: super::maps::MapExplorer<'a>,
}

impl<'a> ChunkWorld<'a> {
    pub(super) fn new(
        chunks: &'a ChunkCache,
        maps: &'a mut super::maps::Maps,
        generator: &'a dyn composter_world::ChunkGenerator,
        dim: composter_world::Dimension,
    ) -> Self {
        Self { chunks, explorer: super::maps::MapExplorer { maps, generator, dim } }
    }
}

impl LootWorld for ChunkWorld<'_> {
    fn explore(&mut self, request: &composter_data::loot_json::ExploreRequest) -> Option<Map<String, Value>> {
        self.explorer.explore(request)
    }

    fn block_at(&mut self, x: i32, y: i32, z: i32) -> Option<BlockInfo> {
        let state = self.chunks.block_at(BlockPos::new(x, y, z))?;
        Some(BlockInfo {
            name: blocks::name(state)?.to_owned(),
            properties: blocks::properties(state)
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
        })
    }

    fn biome_at(&mut self, x: i32, y: i32, z: i32) -> Option<String> {
        let pos = BlockPos::new(x, y, z);
        let chunk = self.chunks.get(pos.chunk())?;
        let section = chunk.sections.get(usize::try_from((y - chunk.min_y()).div_euclid(16)).ok()?)?;
        let index = composter_world::Section::biome_index(
            (x & 15) as usize / 4,
            (y - chunk.min_y()).rem_euclid(16) as usize / 4,
            (z & 15) as usize / 4,
        );
        Some(section.biomes.get(index).clone())
    }
}

/// The entity facts a predicate can see for a player.
pub(crate) fn player_info(mainhand: Option<&ItemStack>) -> EntityInfo {
    EntityInfo {
        kind: "minecraft:player".into(),
        equipment: mainhand.map(|s| vec![("mainhand".to_owned(), to_loot(s))]).unwrap_or_default(),
        ..Default::default()
    }
}

/// Context values a loot roll takes from the block entity of a container.
pub(crate) fn container_context(pos: BlockPos, player: Option<EntityInfo>, dimension: &str) -> JsonContext {
    JsonContext {
        origin: Some([f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5]),
        this_entity: player,
        dimension: Some(dimension.to_owned()),
        ..Default::default()
    }
}

/// Whether `entity` is a container that still holds an unrolled loot table.
pub(crate) fn pending_loot(entity: &BlockEntity) -> Option<(&str, i64)> {
    match entity {
        BlockEntity::Container { loot_table: Some((table, seed)), .. } => Some((table.as_str(), *seed)),
        BlockEntity::DecoratedPot(composter_world::DecoratedPot { loot_table: Some((table, seed)), .. }) => {
            Some((table.as_str(), *seed))
        }
        _ => None,
    }
}

impl super::Game {
    /// `RandomizableContainer.unpackLootTable`: rolls the pending loot table of the container at
    /// `pos` into its slots, with `LootTableSeed` seeding the random source. `player` is the
    /// one who opens it (`THIS_ENTITY`).
    pub(super) fn unpack_loot(&mut self, pos: BlockPos, player: Option<usize>) {
        let Some((table, seed)) = self
            .chunks
            .entity(pos)
            .and_then(pending_loot)
            .map(|(table, seed)| (table.to_owned(), seed))
        else {
            return;
        };
        let Some(size) = self.chunks.container(pos).map(|(items, _)| items.len()) else {
            return;
        };
        if let Some(i) = player {
            self.trigger_generates_container_loot(i, &table);
        }
        // The table is cleared first, so a failing roll does not repeat.
        match self.chunks.entity_mut(pos) {
            Some(BlockEntity::Container { loot_table, .. }) => *loot_table = None,
            Some(BlockEntity::DecoratedPot(pot)) => pot.loot_table = None,
            _ => {}
        }
        let filled = self.roll_container_loot(pos, &table, seed, size, player);
        // `DecoratedPotBlockEntity.getTheItem` fills its single slot.
        if let Some(BlockEntity::DecoratedPot(pot)) = self.chunks.entity_mut(pos) {
            if let Some(Some(item)) = filled.into_iter().next() {
                pot.item = Some(item);
            }
            return;
        }
        if let Some((items, _)) = self.chunks.container_mut(pos) {
            for (slot, item) in filled.into_iter().enumerate() {
                if item.is_some() && slot < items.len() {
                    items[slot] = item;
                }
            }
        }
    }

    /// Unpacks the chest at `pos` and, for a double chest, its other half (the combined
    /// container reads both).
    pub(super) fn unpack_loot_chest(&mut self, pos: BlockPos, player: Option<usize>) {
        self.unpack_loot(pos, player);
        let Some(state) = self.block_at(pos) else {
            return;
        };
        if !matches!(blocks::name(state), Some("minecraft:chest" | "minecraft:trapped_chest")) {
            return;
        }
        let (Some(side), Some(facing)) = (
            super::hoppers::prop(state, "type").filter(|t| *t != "single"),
            composter_blocks::piston::facing(state),
        ) else {
            return;
        };
        let towards = if side == "left" {
            super::hoppers::clockwise(facing)
        } else {
            super::hoppers::opposite(super::hoppers::clockwise(facing))
        };
        let other = towards.offset(pos);
        if self.block_at(other).is_some_and(|s| blocks::block_id(s) == blocks::block_id(state)) {
            self.unpack_loot(other, player);
        }
    }

    /// `LootTable.fill` into an empty container of `size` slots.
    pub(super) fn roll_container_loot(
        &mut self,
        pos: BlockPos,
        table: &str,
        seed: i64,
        size: usize,
        player: Option<usize>,
    ) -> Vec<Option<ItemStack>> {
        let origin = [f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5];
        self.roll_container_loot_at(origin, pos, table, seed, size, player)
    }

    /// `LootTable.fill` with the given `origin` of the loot context (the position of a
    /// container entity); `pos` names the container for events.
    pub(super) fn roll_container_loot_at(
        &mut self,
        origin: [f64; 3],
        pos: BlockPos,
        table: &str,
        seed: i64,
        size: usize,
        player: Option<usize>,
    ) -> Vec<Option<ItemStack>> {
        let mut out = vec![None; size];
        let Some(value) = composter_data::datapack::loot_table(table) else {
            tracing::warn!(table, "missing loot table in a container");
            return out;
        };
        let info = player.map(|i| player_info(self.players[i].inventory[usize::from(self.players[i].held)].as_ref()));
        let mut ctx = container_context(pos, info, "");
        // `RandomizableContainer.unpackLootTable`: `withLuck(player.getLuck())` for a player.
        if let Some(i) = player {
            ctx.luck = self.player_attribute_value(i, "luck").unwrap_or(0.0) as f32;
        }
        ctx.origin = Some(origin);
        let mut rng = super::enchanting::JavaRandom::new(if seed != 0 { seed } else { self.rng.next_u64() as i64 });
        let free: Vec<usize> = (0..size).collect();
        let filled = {
            let mut world = ChunkWorld::new(&self.chunks, &mut self.maps, &*self.generator, self.dim);
            composter_data::loot_json::fill_container(value, &ctx, &mut world, &mut rng, &free)
        };
        for (slot, loot) in filled {
            if let Some(item) = new_item(&loot) {
                out[slot] = Some(item);
            }
        }
        self.loot_generate(pos, table, player, out)
    }

    /// `LootGenerateEvent`: the extension may cancel the roll, or replace the list of items. The items
    /// keep the slots they were rolled into; added ones take the slots in front of the free ones.
    fn loot_generate(
        &mut self,
        pos: BlockPos,
        table: &str,
        player: Option<usize>,
        rolled: Vec<Option<ItemStack>>,
    ) -> Vec<Option<ItemStack>> {
        if !self.listening() {
            return rolled;
        }
        let size = rolled.len();
        let mut stacks: Vec<Option<ItemStack>> = rolled.iter().filter(|s| s.is_some()).cloned().collect();
        let looter = player
            .map(|i| self.players[i].profile.uuid.to_string())
            .unwrap_or_default();
        let mut nums = vec![self.dim.index() as f64, f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)];
        if self.occur_stacks("loot_generate", vec![table.to_owned(), looter], &mut nums, &mut stacks) {
            return vec![None; size];
        }
        let order = (0..size)
            .filter(|slot| rolled[*slot].is_some())
            .chain((0..size).filter(|slot| rolled[*slot].is_none()));
        let mut out = vec![None; size];
        for (item, slot) in stacks.into_iter().flatten().zip(order) {
            out[slot] = Some(item);
        }
        out
    }
}
