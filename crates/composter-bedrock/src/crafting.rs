//! Advertise the same shaped and shapeless recipe table that the core validates.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use composter_bedrock_protocol::data;
use composter_bedrock_protocol::packets::{
    CraftingData, CraftingRecipe, ItemDescriptor, ItemDescriptorCount, ItemExtra, ItemStack,
    PotionContainerMix, PotionMix, SmithingRecipe,
};
use composter_data::recipes::{self, Recipe, RecipeKind, SmithingKind, StonecuttingRecipe};

use crate::items::bedrock_item;

/// Small packets leave room in the RakNet fragment budget even at a low MTU.
const RECIPES_PER_PACKET: usize = 96;
/// Avoid a combinatorial expansion when a Java ingredient list has no exact native tag.
const MAX_VARIANTS_PER_RECIPE: usize = 24;

/// The network id of stonecutter recipe `n` (an index into [`CraftingCatalog::stonecutter_ids`])
/// is `STONECUTTER_NET_ID_BASE + 1 + n`; smithing recipes work the same way.
pub(crate) const STONECUTTER_NET_ID_BASE: u32 = 2_000_000;
pub(crate) const SMITHING_NET_ID_BASE: u32 = 3_000_000;
/// Marks the single announced trim recipe (the Java trim recipes differ only in the template).
const TRIM_MARKER: usize = usize::MAX;

struct CraftingCatalog {
    packets: Arc<[CraftingData]>,
    recipe_ids: Vec<u32>,
    // Same index as recipe_ids: exactly the alternatives in the packet,
    // rather than all alternatives admitted by the underlying Java recipe.
    variants: Vec<Arc<AutoVariant>>,
    unlocks: HashMap<&'static str, Vec<Arc<str>>>,
    /// Core stonecutting recipe index per announced stonecutter network id.
    stonecutter_ids: Vec<usize>,
    /// Core smithing recipe index per announced smithing network id ([`TRIM_MARKER`] for trims).
    smithing_ids: Vec<usize>,
}

/// Core menu buttons in the order of this input's advertised stonecutter
/// entries. A skipped recipe must not shift selection onto another output.
pub(crate) fn stonecutter_buttons(item: u32) -> impl Iterator<Item = usize> {
    let all = recipes::stonecutting();
    let mut button = 0usize;
    let mut next = 0usize;
    let catalog = catalog();
    (0..catalog.stonecutter_ids.len()).filter_map(move |row| {
        let recipe_id = catalog.stonecutter_ids[row];
        if all[recipe_id].ingredient != item {
            return None;
        }
        while next < recipe_id {
            button += usize::from(all[next].ingredient == item);
            next += 1;
        }
        Some(button)
    })
}

/// The core stonecutting recipe an announced stonecutter network id stands for.
pub(crate) fn stonecutter_for_network_id(network_id: u32) -> Option<&'static StonecuttingRecipe> {
    let n = network_id.checked_sub(STONECUTTER_NET_ID_BASE + 1)?;
    let index = *catalog().stonecutter_ids.get(n as usize)?;
    recipes::stonecutting().get(index)
}

/// Whether `network_id` is one of the announced smithing recipes (the core decides what the
/// slots make; the id only has to be one this client was told about).
pub(crate) fn smithing_network_id_announced(network_id: u32) -> bool {
    network_id
        .checked_sub(SMITHING_NET_ID_BASE + 1)
        .is_some_and(|n| (n as usize) < catalog().smithing_ids.len())
}
pub(crate) fn crafting_data() -> Arc<[CraftingData]> {
    Arc::clone(&catalog().packets)
}

/// Only accept ids that were announced to this client. Different exact ingredient variants
/// may point to the same core recipe.
pub(crate) fn recipe_for_network_id(
    network_id: u32,
) -> Option<(&'static Recipe, Arc<AutoVariant>)> {
    let table = catalog();
    let index = network_id.checked_sub(1)? as usize;
    let recipe = recipes::get(*table.recipe_ids.get(index)?)?;
    Some((recipe, Arc::clone(table.variants.get(index)?)))
}

/// Per-connection mapping between the core recipe book and the Bedrock catalogue.
/// A single unlock may cover several exact variants, and all Java trims share one
/// Bedrock recipe. Removing a trim must not remove the other unlocked trims.
#[derive(Default)]
pub(crate) struct RecipeBook {
    known: std::collections::HashSet<String>,
    shown: std::collections::BTreeSet<Arc<str>>,
}

impl RecipeBook {
    pub(crate) fn update(
        &mut self,
        names: impl IntoIterator<Item = String>,
        add: bool,
        initial: bool,
    ) -> Vec<composter_bedrock_protocol::packets::UnlockedRecipes> {
        if initial {
            self.known.clear();
        }
        for name in names {
            if add {
                self.known.insert(name);
            } else {
                self.known.remove(&name);
            }
        }
        self.sync(initial)
    }

    /// CraftingData with clear_recipes also invalidates the client's previous
    /// network names. Rebuild its book after a plugin changes the catalogue.
    pub(crate) fn sync(
        &mut self,
        initial: bool,
    ) -> Vec<composter_bedrock_protocol::packets::UnlockedRecipes> {
        use composter_bedrock_protocol::packets::UnlockedRecipes;
        let table = catalog();
        let mut next = std::collections::BTreeSet::new();
        for name in &self.known {
            if let Some(variants) = table.unlocks.get(name.as_str()) {
                next.extend(variants.iter().cloned());
            }
        }
        let mut packets = Vec::new();
        if initial {
            self.shown.clear();
        } else {
            let removed: Vec<_> = self
                .shown
                .difference(&next)
                .map(ToString::to_string)
                .collect();
            for chunk in removed.chunks(256) {
                packets.push(UnlockedRecipes {
                    action: UnlockedRecipes::REMOVE,
                    recipes: chunk.to_vec(),
                });
            }
        }
        let added: Vec<_> = next
            .difference(&self.shown)
            .map(ToString::to_string)
            .collect();
        if initial && added.is_empty() {
            packets.push(UnlockedRecipes {
                action: UnlockedRecipes::INITIAL,
                recipes: Vec::new(),
            });
        }
        for (i, chunk) in added.chunks(256).enumerate() {
            let action = if initial && i == 0 {
                UnlockedRecipes::INITIAL
            } else {
                UnlockedRecipes::ADD
            };
            packets.push(UnlockedRecipes {
                action,
                recipes: chunk.to_vec(),
            });
        }
        self.shown = next;
        packets
    }
}

/// Readers own a snapshot. After a plugin reload the old wire catalogue can
/// be released as soon as the last connection finishes sending it.
fn catalog() -> Arc<CraftingCatalog> {
    static CATALOG: RwLock<Option<(u64, Arc<CraftingCatalog>)>> = RwLock::new(None);
    let generation = recipes::generation();
    if let Some((built, catalog)) = &*CATALOG.read().unwrap_or_else(|e| e.into_inner())
        && *built == generation
    {
        return Arc::clone(catalog);
    }
    let mut slot = CATALOG.write().unwrap_or_else(|e| e.into_inner());
    loop {
        let generation = recipes::generation();
        if let Some((built, catalog)) = &*slot
            && *built == generation
        {
            return Arc::clone(catalog);
        }
        let catalog = Arc::new(build());
        if recipes::generation() == generation {
            *slot = Some((generation, Arc::clone(&catalog)));
            return catalog;
        }
    }
}

type IngredientKey = (&'static str, u32);

/// One announced recipe. Non-empty cells keep their exact Java alternatives,
/// plus the Bedrock identities with which a client may narrow them.
pub(crate) struct AutoVariant {
    cells: Vec<Vec<u16>>,
    tags: HashMap<String, usize>,
    materials: Vec<(u16, IngredientKey)>,
}

impl AutoVariant {
    fn new(
        recipe: &Recipe,
        wire: &[ItemDescriptorCount],
        registry: &HashMap<i16, &'static str>,
    ) -> Self {
        let mut cells = Vec::new();
        let mut tags = HashMap::new();
        let mut materials = Vec::new();
        for (cell, announced) in recipe.ingredients.iter().zip(wire) {
            let Some(items) = cell else { continue };
            let mut ids = Vec::new();
            if let ItemDescriptor::Tag(tag) = &announced.descriptor {
                tags.insert(tag.clone(), cells.len());
            }
            for &id in *items {
                let Some(key) = ingredient_key(id, items, registry) else {
                    continue;
                };
                match &announced.descriptor {
                    // cell_descriptors emits a tag only on exact set equality.
                    ItemDescriptor::Tag(_) => {}
                    ItemDescriptor::Item { name, metadata }
                        if key.0 == name && key.1 as i32 == *metadata => {}
                    _ => continue,
                }
                ids.push(id);
                materials.push((id, key));
            }
            cells.push(ids);
        }
        materials.sort_unstable();
        materials.dedup();
        Self {
            cells,
            tags,
            materials,
        }
    }

    /// Counts on the wire can describe one pattern or the entire batch.
    /// A named material may narrow a tag; it can never widen an exact item.
    fn demands(
        &self,
        descriptors: &[ItemDescriptorCount],
        times: u8,
    ) -> Option<Vec<(Vec<u16>, u16)>> {
        if descriptors.is_empty() {
            return Some(Vec::new());
        }
        let total = descriptors
            .iter()
            .try_fold(0u16, |sum, d| sum.checked_add(d.count))?;
        let scale = if total == self.cells.len() as u16 {
            u16::from(times)
        } else {
            1
        };
        let mut demands = Vec::new();
        for d in descriptors {
            let ids = match &d.descriptor {
                ItemDescriptor::Empty if d.count == 0 => continue,
                ItemDescriptor::Item { name, metadata } => self
                    .materials
                    .iter()
                    .filter(|(_, (key, aux))| {
                        *key == name && (*metadata == 32767 || *metadata == *aux as i32)
                    })
                    .map(|(id, _)| *id)
                    .collect(),
                ItemDescriptor::Tag(tag) => self.cells[*self.tags.get(tag)?].clone(),
                _ => return None,
            };
            if ids.is_empty() || d.count == 0 {
                return None;
            }
            demands.push((ids, d.count.checked_mul(scale)?));
        }
        (!demands.is_empty()).then_some(demands)
    }

    pub(crate) fn select(
        &self,
        descriptors: &[ItemDescriptorCount],
        times: u8,
        width: u8,
        explicit: Vec<composter_core::crafting::CraftSlot>,
        read: impl Fn(composter_core::session::Slot) -> Option<composter_core::session::ItemStack>,
    ) -> Option<Vec<composter_core::crafting::CraftSlot>> {
        let demands = self.demands(descriptors, times)?;
        let cells: Vec<_> = self.cells.iter().map(Vec::as_slice).collect();
        let choices: Vec<_> = demands
            .iter()
            .map(|(ids, n)| (ids.as_slice(), *n))
            .collect();
        composter_core::crafting::select_auto_inputs(&cells, &choices, times, width, explicit, read)
    }
}

/// When a tag is unavailable, a plain truncated Cartesian product only varies
/// the final cells, hiding recipes made entirely of the other material. Keep
/// the existing exact order for small products and cover uniform substitutions
/// first for a large product, then spend the remaining budget on mixed ones.
fn ingredient_variants(cells: &[Vec<ItemDescriptorCount>]) -> Vec<Vec<ItemDescriptorCount>> {
    let mut variants = vec![Vec::new()];
    let mut truncated = false;
    for cell in cells {
        truncated |= variants.len().saturating_mul(cell.len()) > MAX_VARIANTS_PER_RECIPE;
        variants = variants
            .into_iter()
            .flat_map(|prefix| {
                cell.iter().map(move |item| {
                    let mut ingredients = prefix.clone();
                    ingredients.push(item.clone());
                    ingredients
                })
            })
            .take(MAX_VARIANTS_PER_RECIPE)
            .collect();
    }
    if !truncated || variants.is_empty() {
        return variants;
    }
    let limit = cells
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .min(MAX_VARIANTS_PER_RECIPE);
    let mut result: Vec<Vec<_>> = (0..limit)
        .map(|i| {
            cells
                .iter()
                .map(|items| items[i % items.len()].clone())
                .collect()
        })
        .collect();
    for variant in variants {
        if result.len() == MAX_VARIANTS_PER_RECIPE {
            break;
        }
        if !result.contains(&variant) {
            result.push(variant);
        }
    }
    result
}

/// The two BDS packs describe log-to-plank recipes as distinct 1x1
/// patterns, not a generic shapeless log tag with synthetic variant names.
/// Only project known vanilla input/output pairs; leave custom recipes alone.
fn native_plank_name(recipe: &Recipe, ingredients: &[ItemDescriptorCount]) -> Option<String> {
    let family = recipe
        .name
        .strip_prefix("minecraft:")?
        .strip_suffix("_planks")?;
    if recipe.kind != RecipeKind::Shapeless
        || composter_data::items::name(recipe.result_item)? != recipe.name
        || recipe.result_count != if family == "bamboo" { 2 } else { 4 }
    {
        return None;
    }
    let [
        ItemDescriptorCount {
            descriptor: ItemDescriptor::Item { name, metadata: 0 },
            count: 1,
        },
    ] = ingredients
    else {
        return None;
    };
    let input = name.strip_prefix("minecraft:")?;
    let plain = input.strip_prefix("stripped_").unwrap_or(input);
    let stripped = input != plain;
    let part = plain.strip_prefix(family)?;
    let suffix = match (family, part, stripped) {
        ("bamboo", "_block", false) | ("crimson" | "warped", "_stem", false) => "",
        ("bamboo", "_block", true) => "_from_stripped",
        ("crimson" | "warped", "_stem", true) => "_from_stripped_log",
        ("crimson" | "warped", "_hyphae", _) => {
            return Some(format!("{}_from_{input}", recipe.name));
        }
        ("cherry" | "pale_oak" | "poplar", "_log", false) => "_from_log",
        ("cherry" | "pale_oak" | "poplar" | "mangrove", "_log", true) => "_from_stripped_log",
        ("acacia" | "birch" | "dark_oak" | "jungle" | "oak" | "spruce", "_log", true) => {
            "_from_stripped"
        }
        (
            "acacia" | "birch" | "dark_oak" | "jungle" | "oak" | "spruce" | "mangrove",
            "_log",
            false,
        ) => "",
        (_, "_wood", false) => "_from_wood",
        (_, "_wood", true) => "_from_stripped_wood",
        _ => return None,
    };
    Some(format!("{}{suffix}", recipe.name))
}

fn build() -> CraftingCatalog {
    // Hold the same immutable slices for both wire IDs and unlock mappings.
    let crafting = recipes::all();
    let cutting = recipes::stonecutting();
    let upgrades = recipes::smithing();
    let registry: HashMap<_, _> = data::item_registry()
        .items
        .iter()
        .map(|item| (item.runtime_id, item.name.as_str()))
        .collect();
    let tags: HashMap<Vec<IngredientKey>, &str> = data::recipe_item_tags()
        .filter_map(|(tag, members)| {
            let mut members: Vec<_> = members.map(|name| (name, 0)).collect();
            members.sort_unstable();
            members.dedup();
            (members.len() > 1).then_some((members, tag))
        })
        .collect();
    let mut recipe_ids = Vec::new();
    let mut announced_variants = Vec::new();
    let mut wire_recipes = Vec::new();
    let no_tags = HashMap::new();
    for recipe in crafting {
        let (result, mapped) = bedrock_item(recipe.result_item);
        if !mapped || result.network_id == 0 {
            continue;
        }
        // Native tags exist for these families but would collapse four
        // distinct plank recipe names into a single substitution each.
        let recipe_tags = if matches!(
            recipe.name,
            "minecraft:crimson_planks" | "minecraft:warped_planks" | "minecraft:mangrove_planks"
        ) {
            &no_tags
        } else {
            &tags
        };
        let Some(cells) = recipe
            .ingredients
            .iter()
            .map(|cell| cell_descriptors(*cell, &registry, recipe_tags))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let output = output_stack(recipe.result_item, recipe.result_count)
            .expect("the result was checked to map");
        let shape = match recipe.kind {
            RecipeKind::Shaped => Some((i32::from(recipe.width), i32::from(recipe.height))),
            RecipeKind::Shapeless => None,
        };
        let variants = ingredient_variants(&cells);
        // Use all native names or none: a plugin may have registered one
        // of the aliases. Falling back just that alias could duplicate IDs.
        let native: Option<Vec<_>> = variants
            .iter()
            .map(|ingredients| {
                native_plank_name(recipe, ingredients)
                    .filter(|name| name == recipe.name || !crafting.iter().any(|r| r.name == name))
            })
            .collect();
        let shape = if native.is_some() {
            Some((1, 1))
        } else {
            shape
        };
        for (variant, ingredients) in variants.into_iter().enumerate() {
            recipe_ids.push(recipe.id);
            announced_variants.push(Arc::new(AutoVariant::new(recipe, &ingredients, &registry)));
            wire_recipes.push(CraftingRecipe {
                id: if let Some(names) = &native {
                    names[variant].clone()
                } else if variant == 0 {
                    recipe.name.to_owned()
                } else {
                    format!("{}/mcs_variant/{variant}", recipe.name)
                },
                shape,
                ingredients,
                outputs: vec![output.clone()],
                network_id: recipe_ids.len() as u32,
                tag: "crafting_table".to_owned(),
            });
        }
    }
    let stonecutter_ids = stonecutter_recipes(cutting, &registry, &tags, &mut wire_recipes);
    let mut packets: Vec<CraftingData> = wire_recipes
        .chunks(RECIPES_PER_PACKET)
        .enumerate()
        .map(|(index, recipes)| {
            let (shaped, shapeless) = recipes.iter().cloned().partition(|r| r.shape.is_some());
            CraftingData {
                shaped,
                shapeless,
                clear_recipes: index == 0,
                ..CraftingData::default()
            }
        })
        .collect();
    let (mut smithing, smithing_ids) = smithing_recipes(upgrades, &registry, &tags);
    add_brewing(&mut smithing);
    packets.push(smithing);
    let mut unlocks: HashMap<&'static str, Vec<Arc<str>>> = HashMap::new();
    for packet in &packets {
        for wire in packet.shaped.iter().chain(&packet.shapeless) {
            let name = if wire.network_id > STONECUTTER_NET_ID_BASE {
                let index =
                    stonecutter_ids[(wire.network_id - STONECUTTER_NET_ID_BASE - 1) as usize];
                cutting[index].name
            } else {
                let index = recipe_ids[(wire.network_id - 1) as usize];
                crafting[index as usize].name
            };
            unlocks
                .entry(name)
                .or_default()
                .push(Arc::from(wire.id.as_str()));
        }
        for wire in &packet.smithing_transform {
            let index = smithing_ids[(wire.network_id - SMITHING_NET_ID_BASE - 1) as usize];
            unlocks
                .entry(upgrades[index].name)
                .or_default()
                .push(Arc::from(wire.id.as_str()));
        }
        for wire in &packet.smithing_trim {
            for recipe in upgrades
                .iter()
                .filter(|r| matches!(r.kind, SmithingKind::Trim { .. }))
            {
                unlocks
                    .entry(recipe.name)
                    .or_default()
                    .push(Arc::from(wire.id.as_str()));
            }
        }
    }
    CraftingCatalog {
        unlocks,
        packets: packets.into(),
        recipe_ids,
        variants: announced_variants,
        stonecutter_ids,
        smithing_ids,
    }
}

/// Advertise the same conversions the core accepts. A bottle-type change has
/// one wire entry covering every potion type; regular mixes retain all aux data.
fn add_brewing(data: &mut CraftingData) {
    let lookup = |name: &str| data::java_item_to_bedrock_item(&format!("minecraft:{name}"));
    let mut containers = std::collections::HashSet::new();
    for recipe in composter_data::alchemy::brewing_recipes() {
        let (Some(input), Some(reagent), Some(output)) = (
            lookup(recipe.input_item),
            lookup(recipe.reagent),
            lookup(recipe.output_item),
        ) else {
            continue;
        };
        let (Some(from), Some(to)) = (
            crate::items::potion_aux(recipe.input_potion),
            crate::items::potion_aux(recipe.output_potion),
        ) else {
            continue;
        };
        let ids = PotionContainerMix {
            input: i32::from(input.network_id),
            reagent: i32::from(reagent.network_id),
            output: i32::from(output.network_id),
        };
        if ids.input != ids.output && from == to && reagent.metadata == 0 {
            if containers.insert(ids) {
                data.container_mixes.push(ids);
            }
        } else {
            data.potion_mixes.push(PotionMix {
                input: ids.input,
                input_metadata: from as i32,
                reagent: ids.reagent,
                reagent_metadata: reagent.metadata as i32,
                output: ids.output,
                output_metadata: to as i32,
            });
        }
    }
}

/// The wire stack of a Java item, `None` when the item has no Bedrock counterpart.
fn output_stack(item: u32, count: u8) -> Option<ItemStack> {
    let (result, mapped) = bedrock_item(item);
    if !mapped || result.network_id == 0 {
        return None;
    }
    Some(ItemStack {
        network_id: i32::from(result.network_id),
        count: u16::from(count),
        metadata: result.metadata,
        block_runtime_id: result.block_runtime_id,
        extra: if composter_data::items::name(item) == Some("minecraft:shield") {
            ItemExtra::shield(0)
        } else {
            ItemExtra::standard()
        },
    })
}

/// Appends the stonecutting recipes as shapeless `stonecutter` recipes (the client lists them
/// itself); returns the core index behind each network id.
fn stonecutter_recipes(
    cutting: &[StonecuttingRecipe],
    registry: &HashMap<i16, &str>,
    tags: &HashMap<Vec<IngredientKey>, &str>,
    wire: &mut Vec<CraftingRecipe>,
) -> Vec<usize> {
    let mut ids = Vec::new();
    for (index, recipe) in cutting.iter().enumerate() {
        let Some(output) = output_stack(recipe.result_item, recipe.result_count) else {
            continue;
        };
        let Ok(item) = u16::try_from(recipe.ingredient) else {
            continue;
        };
        let Some(choices) = cell_descriptors(Some(&[item]), registry, tags) else {
            continue;
        };
        for (variant, ingredient) in choices.into_iter().enumerate() {
            ids.push(index);
            wire.push(CraftingRecipe {
                id: if variant == 0 {
                    recipe.name.to_owned()
                } else {
                    format!("{}/mcs_variant/{variant}", recipe.name)
                },
                shape: None,
                ingredients: vec![ingredient],
                outputs: vec![output.clone()],
                network_id: STONECUTTER_NET_ID_BASE + ids.len() as u32,
                tag: "stonecutter".to_owned(),
            });
        }
    }
    ids
}

/// The smithing transforms as they are, and one trim recipe over the Bedrock trim tags;
/// returns the packet and the core index behind each network id.
fn smithing_recipes(
    upgrades: &[recipes::SmithingRecipe],
    registry: &HashMap<i16, &str>,
    tags: &HashMap<Vec<IngredientKey>, &str>,
) -> (CraftingData, Vec<usize>) {
    let mut data = CraftingData::default();
    let mut ids = Vec::new();
    for (index, recipe) in upgrades.iter().enumerate() {
        let SmithingKind::Transform { item, count } = recipe.kind else {
            continue;
        };
        let Some(output) = output_stack(item, count) else {
            continue;
        };
        let parts = [recipe.template, recipe.base, recipe.addition]
            .map(|set| cell_descriptors(set, registry, tags));
        let [Some(template), Some(base), Some(addition)] = parts else {
            continue;
        };
        for (variant, parts) in ingredient_variants(&[template, base, addition])
            .into_iter()
            .enumerate()
        {
            let [template, base, addition] = parts.as_slice() else {
                unreachable!()
            };
            ids.push(index);
            data.smithing_transform.push(SmithingRecipe {
                id: if variant == 0 {
                    recipe.name.to_owned()
                } else {
                    format!("{}/mcs_variant/{variant}", recipe.name)
                },
                template: template.clone(),
                base: base.clone(),
                addition: addition.clone(),
                result: Some(output.clone()),
                tag: "smithing_table".to_owned(),
                network_id: SMITHING_NET_ID_BASE + ids.len() as u32,
            });
        }
    }
    if upgrades
        .iter()
        .any(|r| matches!(r.kind, SmithingKind::Trim { .. }))
    {
        ids.push(TRIM_MARKER);
        let tag = |name: &str| ItemDescriptorCount {
            descriptor: ItemDescriptor::Tag(name.to_owned()),
            count: 1,
        };
        data.smithing_trim.push(SmithingRecipe {
            id: "minecraft:smithing_armor_trim".to_owned(),
            template: tag("minecraft:trim_templates"),
            base: tag("minecraft:trimmable_armors"),
            addition: tag("minecraft:trim_materials"),
            result: None,
            tag: "smithing_table".to_owned(),
            network_id: SMITHING_NET_ID_BASE + ids.len() as u32,
        });
    }
    (data, ids)
}

/// A descriptor must map back to an item accepted by this same cell.
/// Share this check between the catalogue and the automatic selection path.
fn ingredient_key<'a>(
    id: u16,
    allowed: &[u16],
    registry: &HashMap<i16, &'a str>,
) -> Option<(&'a str, u32)> {
    let java_name = composter_data::items::name(u32::from(id))?;
    let bedrock = data::java_item_to_bedrock_item(java_name)?;
    let canonical = data::bedrock_item_to_java(bedrock.network_id, bedrock.metadata)?;
    let canonical = u16::try_from(composter_data::items::id(canonical)?).ok()?;
    allowed.binary_search(&canonical).ok()?;
    Some((*registry.get(&bedrock.network_id)?, bedrock.metadata))
}

fn cell_descriptors(
    items: Option<&[u16]>,
    registry: &HashMap<i16, &str>,
    tags: &HashMap<Vec<IngredientKey>, &str>,
) -> Option<Vec<ItemDescriptorCount>> {
    let Some(items) = items else {
        return Some(vec![ItemDescriptorCount {
            descriptor: ItemDescriptor::Empty,
            count: 0,
        }]);
    };
    let mut choices: Vec<_> = items
        .iter()
        .filter_map(|&id| ingredient_key(id, items, registry))
        .collect();
    choices.sort_unstable();
    choices.dedup();
    if choices.is_empty() {
        return None;
    }
    if let Some(tag) = tags.get(&choices) {
        return Some(vec![ItemDescriptorCount {
            descriptor: ItemDescriptor::Tag((*tag).to_owned()),
            count: 1,
        }]);
    }
    Some(
        choices
            .into_iter()
            .map(|(name, metadata)| ItemDescriptorCount {
                descriptor: ItemDescriptor::Item {
                    name: name.to_owned(),
                    metadata: metadata as i32,
                },
                count: 1,
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use composter_bedrock_protocol::{Packet, ProtocolVersion};
    use std::collections::BTreeSet;

    #[test]
    fn native_plank_variants_match_both_bds_packs() {
        use sha2::{Digest, Sha256};
        let book = catalog();
        let mut lines = Vec::new();
        for wire in book
            .packets
            .iter()
            .flat_map(|p| p.shaped.iter().chain(&p.shapeless))
        {
            if wire.tag != "crafting_table" {
                continue;
            }
            let out = &wire.outputs[0];
            let Some(result) = data::bedrock_item_to_java(out.network_id as i16, out.metadata)
            else {
                continue;
            };
            if !result.ends_with("_planks") {
                continue;
            }
            assert_eq!(wire.shape, Some((1, 1)), "{}", wire.id);
            let [
                ItemDescriptorCount {
                    descriptor: ItemDescriptor::Item { name, metadata: 0 },
                    count: 1,
                },
            ] = wire.ingredients.as_slice()
            else {
                panic!("{}", wire.id)
            };
            let (recipe, variant) = recipe_for_network_id(wire.network_id).unwrap();
            assert_eq!(recipe.name, result);
            assert!(book.unlocks[result].iter().any(|id| id.as_ref() == wire.id));
            assert_eq!(
                variant.cells,
                [vec![composter_data::items::id(name).unwrap() as u16]]
            );
            lines.push(format!("{}\t{name}\t{result}\t{}\n", wire.id, out.count));
        }
        assert_eq!(lines.len(), 50);
        lines.sort_unstable();
        // Reproduce with docs/parity/network/bedrock_recipe_materials.py
        // on the 1.26.60.6 and 1.26.70.3 official Linux archives.
        let digest = Sha256::digest(lines.concat().as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "e549ba252cc065637d65d3d05925b1ce7477bce95e5258af44bddd846b44906e"
        );
    }

    #[test]
    fn limited_variants_include_each_uniform_material() {
        let choices: Vec<_> = (0..8)
            .map(|n| ItemDescriptorCount {
                descriptor: ItemDescriptor::Item {
                    name: format!("test:wood_{n}"),
                    metadata: 0,
                },
                count: 1,
            })
            .collect();
        let variants = ingredient_variants(&vec![choices.clone(); 9]);
        assert_eq!(variants.len(), MAX_VARIANTS_PER_RECIPE);
        for choice in choices {
            assert!(variants.contains(&vec![choice; 9]));
        }
        for (i, variant) in variants.iter().enumerate() {
            assert!(!variants[..i].contains(variant));
        }
    }

    #[test]
    fn recipe_book_roundtrips_station_variants_and_shared_trim_unlocks() {
        use composter_bedrock_protocol::packets::UnlockedRecipes;
        let mut book = RecipeBook::default();
        let trims: Vec<_> = recipes::smithing()
            .iter()
            .filter(|r| matches!(r.kind, SmithingKind::Trim { .. }))
            .map(|r| r.name.to_owned())
            .collect();
        let transform = recipes::smithing()
            .iter()
            .find(|r| matches!(r.kind, SmithingKind::Transform { .. }))
            .unwrap();
        let cutting = recipes::stonecutting()[0].name;
        let changes = book.update(
            [
                cutting.to_owned(),
                transform.name.to_owned(),
                trims[0].clone(),
            ],
            true,
            true,
        );
        assert_eq!(changes[0].action, UnlockedRecipes::INITIAL);
        for name in [cutting, transform.name, "minecraft:smithing_armor_trim"] {
            assert!(changes[0].recipes.iter().any(|s| s == name));
        }
        assert!(book.update([trims[1].clone()], true, false).is_empty());
        assert!(book.update([trims[0].clone()], false, false).is_empty());
        assert_eq!(book.sync(true), changes);
        let removed = book.update([trims[1].clone()], false, false);
        assert_eq!(removed[0].action, UnlockedRecipes::REMOVE);
        assert_eq!(removed[0].recipes, ["minecraft:smithing_armor_trim"]);
        let all = book.update(
            catalog().unlocks.keys().map(|s| (*s).to_owned()),
            true,
            true,
        );
        assert!(all.len() > 1);
        assert_eq!(all[0].action, UnlockedRecipes::INITIAL);
        assert!(all[1..].iter().all(|p| p.action == UnlockedRecipes::ADD));
        assert!(all.iter().all(|p| p.recipes.len() <= 256));
        assert_eq!(
            all.iter().map(|p| p.recipes.len()).sum::<usize>(),
            book.shown.len()
        );
    }

    #[test]
    fn catalog_network_ids_resolve_to_core_recipes() {
        let catalog = catalog();
        let wire_ids: BTreeSet<_> = catalog
            .packets
            .iter()
            .flat_map(|packet| packet.shaped.iter().chain(&packet.shapeless))
            .filter(|recipe| recipe.tag == "crafting_table")
            .map(|recipe| recipe.network_id)
            .collect();
        assert_eq!(wire_ids.len(), catalog.recipe_ids.len());
        for (index, recipe_id) in catalog.recipe_ids.iter().enumerate() {
            let network_id = 1 + index as u32;
            assert!(wire_ids.contains(&network_id));
            assert_eq!(recipe_for_network_id(network_id).unwrap().0.id, *recipe_id);
        }
        assert!(recipe_for_network_id(0).is_none());
        assert!(recipe_for_network_id(1 + catalog.recipe_ids.len() as u32).is_none());
        let core_ids: BTreeSet<_> = catalog.recipe_ids.iter().copied().collect();
        assert_eq!(core_ids.len(), recipes::count() as usize);
        for version in ProtocolVersion::all() {
            let largest = catalog
                .packets
                .iter()
                .map(|packet| Packet::from(packet.clone()).encode(version).unwrap().len())
                .max()
                .unwrap();
            assert!(largest < 40 * 1024, "recipe packet too large: {largest}");
        }
    }
}
