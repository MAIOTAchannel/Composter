//! Transaction plan for carried bundles. Bedrock numbers entries from
//! oldest to newest. The retained Java bundle_contents list puts the most
//! recently inserted (or merged) stack first, as in BundleContents.Mutable.
//! Work on a copy. Never drop unmodelled child metadata on a round trip.
use crate::session::{ItemStack, MAIN_INVENTORY_SLOTS, Slot};
use composter_data::items;
use composter_nbt::{Compound, Tag};

const CONTENTS: &str = "minecraft:bundle_contents";

/// Internal binding to one physical chest and one open of that chest.
/// The recycled Bedrock window number is not an authorization token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChestSession {
    pub container: crate::extension::ContainerId,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BundleMove {
    pub owner: Slot,
    pub bundle: ItemStack,
    pub peer: Slot,
    /// Server-issued block container identity, never a client window number.
    /// Only required for an external peer. The tick thread verifies it again.
    pub chest: Option<ChestSession>,
    pub other: Option<ItemStack>,
    pub index: u8,
    pub count: u8,
    pub deposit: bool,
}

fn carried(slot: Slot) -> bool {
    matches!(slot, Slot::Cursor) || matches!(slot, Slot::Inventory(n) if n < MAIN_INVENTORY_SLOTS)
}

pub fn is_bundle(id: u32) -> bool {
    items::name(id).is_some_and(|name| name == "minecraft:bundle" || name.ends_with("_bundle"))
}

/// Exact sixty-fourths. Special weights and item-backed containers are
/// deliberately not editable until their own semantics are supported.
fn units(s: &ItemStack) -> Option<u16> {
    let max = items::max_stack_size(s.item);
    if s.count == 0
        || s.count > max
        || s.meta.is_some()
        || s.damage != 0
        || is_bundle(s.item)
        || items::is_shulker_box(s.item)
        || !matches!(max, 1 | 16 | 64)
        || items::name(s.item)? == "minecraft:air"
    {
        return None;
    }
    Some(u16::from(s.count) * (64 / u16::from(max)))
}

fn encode(s: &ItemStack) -> Option<Tag> {
    Some(Tag::Compound(
        Compound::new()
            .with("id", items::name(s.item)?)
            .with("count", i32::from(s.count)),
    ))
}

fn used_units(entries: &[ItemStack]) -> Option<u16> {
    entries
        .iter()
        .try_fold(0u16, |total, s| total.checked_add(units(s)?))
}

impl BundleMove {
    /// Plain, exactly reconstructible contents in Java order. Never project
    /// part of a list or invent empty slots for unsupported components.
    pub fn plain_contents(bundle: &ItemStack) -> Option<Vec<ItemStack>> {
        if !is_bundle(bundle.item)
            || bundle.count != 1
            || crate::components::has(bundle, "!minecraft:bundle_contents")
        {
            return None;
        }
        let entries = crate::item_wire::bundle_contents(bundle)?;
        if let Some(raw) = crate::components::get(bundle, CONTENTS) {
            let normalized = entries.iter().map(encode).collect::<Option<Vec<_>>>()?;
            if raw != Tag::List(normalized) {
                return None;
            }
        }
        (used_units(&entries)? <= 64).then_some(entries)
    }

    /// Convert a Java menu click into the same snapshot-validated transfer
    /// the core commits on the tick thread. The selected index is newest
    /// first, while BundleMove numbers entries oldest first.
    pub fn player_menu(
        owner: Slot,
        bundle: &ItemStack,
        peer: Slot,
        other: Option<&ItemStack>,
        selected: Option<u8>,
        deposit: bool,
    ) -> Option<Self> {
        if owner == peer || !carried(owner) || !carried(peer) {
            return None;
        }
        let entries = Self::plain_contents(bundle)?;
        let (index, count) = if deposit {
            let stack = other?;
            let weight = units(stack)? / u16::from(stack.count);
            let room = (64 - used_units(&entries)?) / weight;
            (entries.len(), stack.count.min(room as u8))
        } else {
            if other.is_some() {
                return None;
            }
            let i = usize::from(selected.unwrap_or(0));
            let entry = entries.get(i)?;
            (entries.len() - 1 - i, entry.count)
        };
        if count == 0 {
            return None;
        }
        Some(Self {
            owner,
            bundle: bundle.clone(),
            peer,
            chest: None,
            other: other.cloned(),
            index: index as u8,
            count,
            deposit,
        })
    }

    /// Result for the bundle itself and its peer slot. An invalid transfer
    /// returns no plan, including a requested count exceeding available room.
    pub fn plan(&self) -> Option<(ItemStack, Option<ItemStack>)> {
        if self.owner == self.peer
            || !carried(self.owner)
            || !match self.chest {
                Some(_) => matches!(self.peer, Slot::Container(0..=53)),
                None => carried(self.peer),
            }
            || self.count == 0
            || self.index >= 64
        {
            return None;
        }
        let mut entries = Self::plain_contents(&self.bundle)?;
        let used = used_units(&entries)?;
        let wire = usize::from(self.index);
        let mut other = self.other.clone();
        if let Some(s) = &other {
            units(s)?;
        }
        if self.deposit {
            let src = other.as_mut()?;
            let mut moved = src.clone();
            moved.count = self.count;
            if used + units(&moved)? > 64 {
                return None;
            }
            src.count = src.count.checked_sub(self.count)?;
            if src.count == 0 {
                other = None;
            }
            let merge = entries.iter().position(|s| s.stacks_with(&moved));
            if wire != entries.len() && merge.map(|i| entries.len() - 1 - i) != Some(wire) {
                return None;
            }
            if let Some(i) = merge {
                moved.count = entries.remove(i).count.checked_add(self.count)?;
                units(&moved)?;
            }
            entries.insert(0, moved);
        } else {
            let i = entries.len().checked_sub(wire + 1)?;
            let mut moved = entries[i].clone();
            entries[i].count = moved.count.checked_sub(self.count)?;
            if entries[i].count == 0 {
                entries.remove(i);
            }
            moved.count = self.count;
            if let Some(dst) = &other {
                if !dst.stacks_with(&moved) {
                    return None;
                }
                moved.count = moved.count.checked_add(dst.count)?;
            }
            units(&moved)?;
            other = Some(moved);
        }
        let mut bundle = self.bundle.clone();
        let list = entries.iter().map(encode).collect::<Option<Vec<_>>>()?;
        let value = (!list.is_empty()).then_some(Tag::List(list));
        crate::components::set(&mut bundle, CONTENTS, value.clone());
        if crate::components::get(&bundle, CONTENTS) != value {
            return None;
        }
        Some((bundle, other))
    }
}
