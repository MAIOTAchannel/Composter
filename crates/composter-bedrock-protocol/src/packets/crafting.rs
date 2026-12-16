//! Typed crafting vectors and the two Cereal item-descriptor formats. The layouts
//! are shared by Cloudburst's v2225/v2259 codecs and gophertunnel's v2225 codec.

use uuid::Uuid;

use super::{ItemExtra, ItemStack, PacketBody};
use crate::codec::{MAX_STRING_LEN, Reader, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemDescriptor {
    Empty,
    Item { name: String, metadata: i32 },
    Molang { expression: String, version: i16 },
    Tag(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemDescriptorCount {
    pub descriptor: ItemDescriptor,
    pub count: u16,
}

impl ItemDescriptorCount {
    fn encode_recipe(&self, w: &mut Writer) {
        match &self.descriptor {
            ItemDescriptor::Empty => {
                w.var_u32(0);
                w.var_i32(32767);
            }
            ItemDescriptor::Item { name, metadata } => {
                w.var_u32(1);
                w.string("name");
                w.string(name);
                w.var_i32(*metadata);
            }
            ItemDescriptor::Molang { expression, .. } | ItemDescriptor::Tag(expression) => {
                w.var_u32(1);
                w.string(if matches!(self.descriptor, ItemDescriptor::Tag(_)) {
                    "item_tag"
                } else {
                    "tags"
                });
                w.string(expression);
                w.var_i32(32767);
            }
        }
        w.var_i32(i32::from(self.count));
    }

    fn decode_recipe(r: &mut Reader<'_>) -> Result<Self> {
        let variant = r.var_u32()?;
        let descriptor = match variant {
            0 => {
                r.var_i32()?;
                ItemDescriptor::Empty
            }
            1 => {
                let kind = r.string()?;
                let name = r.string()?;
                let metadata = r.var_i32()?;
                match kind.as_str() {
                    "name" => ItemDescriptor::Item { name, metadata },
                    "tags" => ItemDescriptor::Molang {
                        expression: name,
                        version: 0,
                    },
                    "item_tag" => ItemDescriptor::Tag(name),
                    _ => return Err(invalid("recipe descriptor string", 1)),
                }
            }
            _ => return Err(invalid("recipe descriptor variant", variant.into())),
        };
        let count = r.var_i32()?;
        Ok(Self {
            descriptor,
            count: u16::try_from(count)
                .map_err(|_| invalid("recipe descriptor count", count.into()))?,
        })
    }

    pub(crate) fn encode_request(&self, w: &mut Writer) {
        let variant = match &self.descriptor {
            ItemDescriptor::Empty => 0,
            ItemDescriptor::Item { .. } => 1,
            ItemDescriptor::Molang { .. } => 2,
            ItemDescriptor::Tag(_) => 3,
        };
        w.var_u32(variant);
        w.u8(variant as u8);
        match &self.descriptor {
            ItemDescriptor::Empty => {}
            ItemDescriptor::Item { name, metadata } => {
                w.string(name);
                w.var_i32(*metadata);
            }
            ItemDescriptor::Molang {
                expression,
                version,
            } => {
                w.string(expression);
                w.i16(*version);
            }
            ItemDescriptor::Tag(tag) => w.string(tag),
        }
        w.u16(self.count);
    }

    pub(crate) fn decode_request(r: &mut Reader<'_>) -> Result<Self> {
        let variant = r.var_u32()?;
        r.u8()?; // legacy descriptor id
        let descriptor = match variant {
            0 => ItemDescriptor::Empty,
            1 => ItemDescriptor::Item {
                name: r.string()?,
                metadata: r.var_i32()?,
            },
            2 => ItemDescriptor::Molang {
                expression: r.string()?,
                version: r.i16()?,
            },
            3 => ItemDescriptor::Tag(r.string()?),
            _ => return Err(invalid("stack request descriptor variant", variant.into())),
        };
        Ok(Self {
            descriptor,
            count: r.u16()?,
        })
    }
}

/// Client-predicted output. The server must calculate its own crafting result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackRequestItem {
    pub item: Option<(String, i32)>,
    pub count: i16,
    pub block_runtime_id: u32,
    pub extra: ItemExtra,
}

impl StackRequestItem {
    pub(crate) fn encode(&self, w: &mut Writer) {
        let variant = u8::from(self.item.is_some());
        w.var_u32(variant.into());
        w.u8(variant);
        if let Some((item, metadata)) = &self.item {
            w.string(item);
            w.var_i32(*metadata);
        }
        w.i16(self.count);
        w.var_u32(self.block_runtime_id);
        self.extra.write(w, self.item.is_some());
    }

    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let variant = r.var_u32()?;
        r.u8()?; // legacy descriptor id
        let item = match variant {
            0 => None,
            1 => Some((r.string()?, r.var_i32()?)),
            _ => return Err(invalid("stack request item variant", variant.into())),
        };
        Ok(Self {
            item,
            count: r.i16()?,
            block_runtime_id: r.var_u32()?,
            extra: ItemExtra::read(r)?,
        })
    }
}

/// Normal table recipes advertised by this server. Other station and chemistry vectors
/// are empty. A shaped recipe carries its dimensions separately from its ingredient list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CraftingRecipe {
    pub id: String,
    pub shape: Option<(i32, i32)>,
    pub ingredients: Vec<ItemDescriptorCount>,
    pub outputs: Vec<ItemStack>,
    pub network_id: u32,
    /// The crafting block the recipe belongs to (`crafting_table`, `stonecutter`).
    pub tag: String,
}

/// A `smithing_transform` (with a result) or `smithing_trim` (without) recipe. The three
/// ingredients are one descriptor each; a descriptor may name an item tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmithingRecipe {
    pub id: String,
    pub template: ItemDescriptorCount,
    pub base: ItemDescriptorCount,
    pub addition: ItemDescriptorCount,
    pub result: Option<ItemStack>,
    pub tag: String,
    pub network_id: u32,
}

impl SmithingRecipe {
    fn validate(&self) -> Result<()> {
        if self.network_id == 0 {
            return Err(invalid("smithing recipe network id", 0));
        }
        validate_length("smithing recipe id", self.id.len(), MAX_STRING_LEN)?;
        validate_length("smithing recipe tag", self.tag.len(), MAX_STRING_LEN)?;
        if self.id.is_empty() || self.tag.is_empty() {
            return Err(invalid("smithing recipe id length", 0));
        }
        for part in [&self.template, &self.base, &self.addition] {
            let identifier = match &part.descriptor {
                ItemDescriptor::Item { name, .. } | ItemDescriptor::Tag(name) => name,
                _ => return Err(invalid("smithing ingredient descriptor", 0)),
            };
            validate_length(
                "smithing ingredient identifier",
                identifier.len(),
                MAX_STRING_LEN,
            )?;
            if identifier.is_empty() || part.count == 0 {
                return Err(invalid("smithing ingredient", part.count.into()));
            }
        }
        if let Some(result) = &self.result
            && (result.network_id == 0 || result.count == 0)
        {
            return Err(invalid("smithing result item", result.network_id.into()));
        }
        Ok(())
    }

    fn encode(&self, w: &mut Writer) {
        w.string(&self.id);
        self.template.encode_recipe(w);
        self.base.encode_recipe(w);
        self.addition.encode_recipe(w);
        if let Some(result) = &self.result {
            result.encode(w);
        }
        w.string(&self.tag);
        w.var_u32(self.network_id);
    }

    fn decode(r: &mut Reader<'_>, transform: bool) -> Result<Self> {
        let recipe = Self {
            id: r.string()?,
            template: ItemDescriptorCount::decode_recipe(r)?,
            base: ItemDescriptorCount::decode_recipe(r)?,
            addition: ItemDescriptorCount::decode_recipe(r)?,
            result: if transform {
                Some(ItemStack::decode(r)?)
            } else {
                None
            },
            tag: r.string()?,
            network_id: r.var_u32()?,
        };
        recipe.validate()?;
        Ok(recipe)
    }
}

const MAX_RECIPE_SLOTS: usize = 9;

impl CraftingRecipe {
    fn validate(&self, shaped: bool) -> Result<()> {
        if self.shape.is_some() != shaped || self.network_id == 0 {
            return Err(invalid("crafting recipe entry", self.network_id.into()));
        }
        if let Some((width, height)) = self.shape
            && (!(1..=3).contains(&width)
                || !(1..=3).contains(&height)
                || (width * height) as usize != self.ingredients.len())
        {
            return Err(invalid(
                "crafting grid shape",
                self.ingredients.len() as i64,
            ));
        }
        validate_length(
            "crafting ingredients",
            self.ingredients.len(),
            MAX_RECIPE_SLOTS,
        )?;
        validate_length("crafting outputs", self.outputs.len(), MAX_RECIPE_SLOTS)?;
        validate_length("crafting recipe id", self.id.len(), MAX_STRING_LEN)?;
        validate_length("crafting recipe tag", self.tag.len(), MAX_STRING_LEN)?;
        if self.id.is_empty() || self.tag.is_empty() {
            return Err(invalid("crafting recipe id length", 0));
        }
        let mut occupied = false;
        for ingredient in &self.ingredients {
            let identifier = match &ingredient.descriptor {
                ItemDescriptor::Empty if shaped && ingredient.count == 0 => continue,
                ItemDescriptor::Empty => {
                    return Err(invalid(
                        "empty crafting ingredient count",
                        ingredient.count.into(),
                    ));
                }
                ItemDescriptor::Item { name, .. } | ItemDescriptor::Tag(name) => name,
                ItemDescriptor::Molang {
                    expression,
                    version: 0,
                } => expression,
                ItemDescriptor::Molang { version, .. } => {
                    return Err(invalid(
                        "crafting ingredient Molang version",
                        (*version).into(),
                    ));
                }
            };
            validate_length(
                "crafting ingredient identifier",
                identifier.len(),
                MAX_STRING_LEN,
            )?;
            if identifier.is_empty() || ingredient.count == 0 {
                return Err(invalid("crafting ingredient", ingredient.count.into()));
            }
            occupied = true;
        }
        if !occupied {
            return Err(invalid("occupied crafting ingredients", 0));
        }
        if self.outputs.is_empty() {
            return Err(invalid("crafting outputs", 0));
        }
        for output in &self.outputs {
            if output.network_id == 0 || output.count == 0 {
                return Err(invalid("crafting output item", output.network_id.into()));
            }
        }
        Ok(())
    }

    fn encode(&self, w: &mut Writer) {
        w.string(&self.id);
        if let Some((width, height)) = self.shape {
            w.var_i32(width);
            w.var_i32(height);
        }
        w.array_with(&self.ingredients, |w, item| item.encode_recipe(w));
        w.array_with(&self.outputs, |w, item| item.encode(w));
        w.uuid(&Uuid::nil()); // legacy CraftingEvent recipe UUID
        w.string(&self.tag);
        w.var_i32(0); // priority
        if self.shape.is_some() {
            w.bool(true); // the core accepts mirrored patterns
        }
        w.bool(false); // Unlock state is sent separately by UnlockedRecipes.
        w.var_u32(self.network_id);
    }

    fn decode(r: &mut Reader<'_>, shaped: bool) -> Result<Self> {
        let id = r.string()?;
        let shape = if shaped {
            Some((r.var_i32()?, r.var_i32()?))
        } else {
            None
        };
        let ingredients = r.array_with_max(
            3,
            MAX_RECIPE_SLOTS,
            "crafting ingredients",
            ItemDescriptorCount::decode_recipe,
        )?;
        let outputs =
            r.array_with_max(6, MAX_RECIPE_SLOTS, "crafting outputs", ItemStack::decode)?;
        r.uuid()?;
        let tag = r.string()?;
        r.var_i32()?;
        if shaped {
            r.bool()?;
        }
        if r.bool()? {
            r.var_i32()?;
            if r.bool()? {
                r.array_with_max(
                    3,
                    9,
                    "crafting unlock ingredients",
                    ItemDescriptorCount::decode_recipe,
                )?;
            }
        }
        let recipe = Self {
            id,
            shape,
            ingredients,
            outputs,
            network_id: r.var_u32()?,
            tag,
        };
        recipe.validate(shaped)?;
        Ok(recipe)
    }
}

/// The supported 2225 and 2259 codecs retain the v589 format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlockedRecipes {
    pub action: u32,
    pub recipes: Vec<String>,
}

impl UnlockedRecipes {
    pub const INITIAL: u32 = 1;
    pub const ADD: u32 = 2;
    pub const REMOVE: u32 = 3;
}

impl PacketBody for UnlockedRecipes {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u32(self.action);
        w.array_with(&self.recipes, |w, name| w.string(name));
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            action: r.u32()?,
            recipes: r.array_with_max(1, 4096, "unlocked recipes", Reader::string)?,
        })
    }
}

/// A brewing-stand mix, including the Bedrock potion aux values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PotionMix {
    pub input: i32,
    pub input_metadata: i32,
    pub reagent: i32,
    pub reagent_metadata: i32,
    pub output: i32,
    pub output_metadata: i32,
}

/// Container changes retain potion contents and therefore carry no aux values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PotionContainerMix {
    pub input: i32,
    pub reagent: i32,
    pub output: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CraftingData {
    pub shaped: Vec<CraftingRecipe>,
    pub shapeless: Vec<CraftingRecipe>,
    pub smithing_transform: Vec<SmithingRecipe>,
    pub smithing_trim: Vec<SmithingRecipe>,
    pub potion_mixes: Vec<PotionMix>,
    pub container_mixes: Vec<PotionContainerMix>,
    pub clear_recipes: bool,
}

impl PacketBody for CraftingData {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        for (shaped, recipes) in [(true, &self.shaped), (false, &self.shapeless)] {
            w.count(recipes.len());
            for recipe in recipes {
                recipe.validate(shaped)?;
                recipe.encode(w);
            }
        }
        // Multi, user data shapeless, shapeless chemistry and shaped chemistry recipes.
        for _ in 0..4 {
            w.count(0);
        }
        for (transform, recipes) in [
            (true, &self.smithing_transform),
            (false, &self.smithing_trim),
        ] {
            w.count(recipes.len());
            for recipe in recipes {
                recipe.validate()?;
                if recipe.result.is_some() != transform {
                    return Err(invalid(
                        "smithing recipe kind",
                        i64::from(recipe.network_id),
                    ));
                }
                recipe.encode(w);
            }
        }
        w.array_with(&self.potion_mixes, |w, m| {
            w.var_i32(m.input);
            w.var_i32(m.input_metadata);
            w.var_i32(m.reagent);
            w.var_i32(m.reagent_metadata);
            w.var_i32(m.output);
            w.var_i32(m.output_metadata);
        });
        w.array_with(&self.container_mixes, |w, m| {
            w.var_i32(m.input);
            w.var_i32(m.reagent);
            w.var_i32(m.output);
        });
        w.count(0); // Education material reducers
        w.bool(self.clear_recipes);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let shaped = r.array_with(24, |r| CraftingRecipe::decode(r, true))?;
        let shapeless = r.array_with(22, |r| CraftingRecipe::decode(r, false))?;
        let empty = |r: &mut Reader<'_>| {
            let count = r.var_u32()?;
            if count != 0 {
                return Err(invalid(
                    "unsupported crafting recipe vector size",
                    count.into(),
                ));
            }
            Ok(())
        };
        for _ in 0..4 {
            empty(r)?;
        }
        let smithing_transform = r.array_with(8, |r| SmithingRecipe::decode(r, true))?;
        let smithing_trim = r.array_with(6, |r| SmithingRecipe::decode(r, false))?;
        let potion_mixes = r.array_with(6, |r| {
            Ok(PotionMix {
                input: r.var_i32()?,
                input_metadata: r.var_i32()?,
                reagent: r.var_i32()?,
                reagent_metadata: r.var_i32()?,
                output: r.var_i32()?,
                output_metadata: r.var_i32()?,
            })
        })?;
        let container_mixes = r.array_with(3, |r| {
            Ok(PotionContainerMix {
                input: r.var_i32()?,
                reagent: r.var_i32()?,
                output: r.var_i32()?,
            })
        })?;
        empty(r)?;
        Ok(Self {
            potion_mixes,
            container_mixes,
            shaped,
            shapeless,
            smithing_transform,
            smithing_trim,
            clear_recipes: r.bool()?,
        })
    }
}

fn validate_length(what: &'static str, len: usize, max: usize) -> Result<()> {
    if len > max {
        return Err(ProtocolError::TooLarge { what, len, max });
    }
    Ok(())
}

fn invalid(what: &'static str, value: i64) -> ProtocolError {
    ProtocolError::InvalidValue { what, value }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Packet;

    fn recipe() -> CraftingRecipe {
        CraftingRecipe {
            id: "minecraft:example".into(),
            shape: Some((1, 1)),
            ingredients: vec![ItemDescriptorCount {
                descriptor: ItemDescriptor::Item {
                    name: "minecraft:stick".into(),
                    metadata: 0,
                },
                count: 1,
            }],
            outputs: vec![ItemStack {
                network_id: 1,
                count: 1,
                ..ItemStack::default()
            }],
            network_id: 1,
            tag: "crafting_table".into(),
        }
    }

    #[test]
    fn malformed_recipes_are_rejected_in_both_directions() {
        let cases: [fn(&mut CraftingRecipe); 8] = [
            |recipe| recipe.shape = Some((i32::MAX, i32::MAX)),
            |recipe| recipe.shape = Some((1, 2)),
            |recipe| {
                recipe.shape = None;
                recipe.ingredients.resize(10, recipe.ingredients[0].clone());
            },
            |recipe| recipe.ingredients[0].count = 0,
            |recipe| recipe.outputs.clear(),
            |recipe| recipe.outputs.resize(10, recipe.outputs[0].clone()),
            |recipe| recipe.outputs[0].network_id = 0,
            |recipe| recipe.network_id = 0,
        ];
        for version in ProtocolVersion::all() {
            for mutate in cases {
                let mut recipe = recipe();
                mutate(&mut recipe);
                let shaped = recipe.shape.is_some();
                let packet = if shaped {
                    CraftingData {
                        shaped: vec![recipe.clone()],
                        clear_recipes: true,
                        ..CraftingData::default()
                    }
                } else {
                    CraftingData {
                        shapeless: vec![recipe.clone()],
                        clear_recipes: true,
                        ..CraftingData::default()
                    }
                };
                let encode_error = Packet::from(packet).encode(version).unwrap_err();
                let mut raw_recipe = Writer::new();
                recipe.encode(&mut raw_recipe);
                let decode_error =
                    CraftingRecipe::decode(&mut Reader::new(raw_recipe.as_slice()), shaped)
                        .unwrap_err();
                assert_eq!(encode_error, decode_error);
            }
        }
    }
}
