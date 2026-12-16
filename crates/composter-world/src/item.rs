//! Item stacks. They live in this crate (below the game core) because chunks carry the
//! contents of containers.

use std::sync::Arc;

use composter_nbt::{Compound, Limits, NbtError, Tag, read_network, write_network};

const DISK_COMPONENT_LIMITS: Limits = Limits {
    max_depth: 512,
    max_bytes: 64 * 1024 * 1024,
};

/// The additional vanilla components retained when reading a disk item. Canonical compound
/// bytes give stack comparisons full NBT equality, including exact floating-point bit patterns.
/// Frontends and plugin adapters expose only the explicitly modelled fields of [`ItemMeta`].
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ItemDiskComponents(Arc<[u8]>);

impl std::fmt::Debug for ItemDiskComponents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ItemDiskComponents")
            .field("bytes", &self.0.len())
            .finish()
    }
}

impl ItemDiskComponents {
    /// `components` comes from an already bounded Anvil NBT read.
    pub fn from_nbt(components: Compound) -> Result<Self, NbtError> {
        let mut bytes = Vec::new();
        write_network(&Tag::Compound(components), &mut bytes)?;
        read_network(&mut bytes.as_slice(), DISK_COMPONENT_LIMITS)?;
        Ok(Self(bytes.into()))
    }

    /// The canonical network-NBT bytes (an unnamed compound root).
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Parses bytes produced by [`ItemDiskComponents::as_bytes`] (or any network-NBT
    /// compound); the bytes are validated and re-encoded canonically.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, NbtError> {
        match read_network(&mut &*bytes, DISK_COMPONENT_LIMITS)? {
            Tag::Compound(components) => Self::from_nbt(components),
            other => Err(NbtError::BadRoot(other.type_id())),
        }
    }

    pub fn to_nbt(&self) -> Compound {
        let Tag::Compound(components) = read_network(&mut self.0.as_ref(), DISK_COMPONENT_LIMITS)
            .expect("validated disk item components")
        else {
            unreachable!()
        };
        components
    }

    pub fn has_nonempty_container(&self) -> bool {
        let components = self.to_nbt();
        components
            .get("minecraft:container")
            .or_else(|| components.get("container"))
            .is_some_and(|tag| !matches!(tag, Tag::List(items) if items.is_empty()))
    }
}

/// An enchantment on an item. No gameplay effect yet except where the core says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Enchantment {
    /// Enchantment registry id of Java Edition 26.3 (see `composter_data::enchantments`).
    pub id: u16,
    pub level: u8,
}

/// The full `custom_name` text component a stack was read with, kept next to its flattened text so styled names
/// (colour, bold, translatable parts) survive onto an entity named by a name tag. Only valid while
/// [`ItemMeta::custom_name`] still equals `text` (anything that renames the stack just sets the string).
#[derive(Debug, Clone, PartialEq)]
pub struct NameComponent {
    /// The plain text of `tag` (what `custom_name` held when the component was read).
    pub text: String,
    /// The component as NBT (a string, a compound or a list).
    pub tag: Tag,
}

impl Eq for NameComponent {}

impl std::hash::Hash for NameComponent {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.text.hash(state);
        format!("{:?}", self.tag).hash(state);
    }
}

impl NameComponent {
    /// Components larger than this (as debug text) are not kept; the plain text stays.
    const MAX_DEBUG_LEN: usize = 16 * 1024;

    /// The component for `text`, unless it is just a string or too large to carry.
    pub fn of(text: &str, tag: &Tag) -> Option<Self> {
        (!matches!(tag, Tag::String(_)) && format!("{tag:?}").len() <= Self::MAX_DEBUG_LEN)
            .then(|| Self { text: text.to_owned(), tag: tag.clone() })
    }
}

/// The optional, rarely present part of an [`ItemStack`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ItemMeta {
    pub custom_name: Option<String>,
    /// The styled component behind `custom_name`, if it was read as one (see [`NameComponent`]).
    pub custom_name_component: Option<NameComponent>,
    pub lore: Vec<String>,
    pub enchantments: Vec<Enchantment>,
    /// `stored_enchantments`: what an enchanted book carries.
    pub stored_enchantments: Vec<Enchantment>,
    /// `repair_cost`: the anvil's prior work penalty.
    pub repair_cost: u32,
    pub unbreakable: bool,
    /// Contents of a portable shulker box, indexed by slot.
    pub container: Option<Arc<[Option<ItemStack>]>>,
    pub disk_components: Option<ItemDiskComponents>,
}

/// A stack of items. `count` is at least 1; an empty slot is `Option::None`, never a stack
/// with count 0.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ItemStack {
    /// Item registry id of Java Edition 26.3 (see `composter_data::items`).
    pub item: u32,
    pub count: u8,
    /// Durability used up (0 = new). Always 0 for items that cannot be damaged.
    pub damage: u16,
    /// `None` when the stack has no metadata (the usual case).
    /// `Some` never holds an all-default [`ItemMeta`].
    pub meta: Option<Arc<ItemMeta>>,
}

impl ItemMeta {
    /// `custom_name` as a text component: the styled one it was read with while it still matches, else the string.
    pub fn custom_name_tag(&self) -> Option<Tag> {
        let name = self.custom_name.as_ref()?;
        match &self.custom_name_component {
            Some(c) if &c.text == name => Some(c.tag.clone()),
            _ => Some(Tag::String(name.clone())),
        }
    }
}

impl ItemStack {
    pub fn new(item: u32, count: u8) -> Self {
        Self {
            item,
            count,
            damage: 0,
            meta: None,
        }
    }

    /// Whether the two stacks may be merged (same item, damage and meta; counts aside).
    pub fn stacks_with(&self, other: &ItemStack) -> bool {
        self.item == other.item && self.damage == other.damage && self.meta == other.meta
    }
}
