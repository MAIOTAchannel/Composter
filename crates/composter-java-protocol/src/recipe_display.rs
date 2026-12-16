//! Cuts the `RecipeDisplay` out of a `RecipeDisplayEntry` (`recipe_book_add` wire form).
//!
//! `place_ghost_recipe` carries only the display, while the recipe book data holds whole entries
//! (display id, display, group, category, crafting requirements). The display is walked field by
//! field (`RecipeDisplay` and `SlotDisplay` stream codecs of 26.3) so its end is known exactly;
//! the rest of the entry is walked too, so an entry that does not parse to its last byte is refused
//! instead of guessed at.

/// A read position over the bytes of one entry.
struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn varint(&mut self) -> Option<u32> {
        let mut value = 0u32;
        for shift in (0..35).step_by(7) {
            let byte = *self.data.get(self.at)?;
            self.at += 1;
            value |= u32::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        let end = self.at.checked_add(n)?;
        (end <= self.data.len()).then(|| self.at = end)
    }

    /// `ByteBufCodecs.holderSet`: `0` and a tag name, or `n + 1` ids.
    fn holder_set(&mut self) -> Option<()> {
        match self.varint()? {
            0 => {
                let len = self.varint()? as usize;
                self.skip(len)
            }
            n => {
                for _ in 1..n {
                    self.varint()?;
                }
                Some(())
            }
        }
    }

    /// `SlotDisplay.STREAM_CODEC`; displays carrying components beyond the empty patch are refused.
    fn slot_display(&mut self, depth: u8) -> Option<()> {
        if depth > 8 {
            return None;
        }
        match self.varint()? {
            // empty, any_fuel
            0 | 1 => Some(()),
            // with_any_potion
            2 => self.slot_display(depth + 1),
            // only_with_component
            3 => {
                self.slot_display(depth + 1)?;
                self.varint().map(|_| ())
            }
            // item
            4 => self.varint().map(|_| ()),
            // item_stack: item, count, the (empty) component patch
            5 => {
                self.varint()?;
                self.varint()?;
                (self.varint()? == 0 && self.varint()? == 0).then_some(())
            }
            // tag
            6 => self.holder_set(),
            // dyed, with_remainder
            7 | 9 => {
                self.slot_display(depth + 1)?;
                self.slot_display(depth + 1)
            }
            // composite
            10 => {
                for _ in 0..self.varint()? {
                    self.slot_display(depth + 1)?;
                }
                Some(())
            }
            // smithing_trim carries a trim pattern holder, which no recipe display of the game uses
            _ => None,
        }
    }

    fn slots(&mut self, count: usize) -> Option<()> {
        (0..count).try_for_each(|_| self.slot_display(0))
    }

    /// `RecipeDisplay.STREAM_CODEC`.
    fn recipe_display(&mut self) -> Option<()> {
        match self.varint()? {
            // crafting_shapeless: ingredients, result, station
            0 => {
                let n = self.varint()? as usize;
                self.slots(n + 2)
            }
            // crafting_shaped: width, height, ingredients, result, station
            1 => {
                self.varint()?;
                self.varint()?;
                let n = self.varint()? as usize;
                self.slots(n + 2)
            }
            // furnace: ingredient, fuel, result, station, duration, experience
            2 => {
                self.slots(4)?;
                self.varint()?;
                self.skip(4)
            }
            // stonecutter: input, result, station
            3 => self.slots(3),
            // smithing: template, base, addition, result, station
            4 => self.slots(5),
            _ => None,
        }
    }
}

/// The `RecipeDisplay` bytes of a `RecipeDisplayEntry`, or `None` when the entry uses something
/// this reader does not know (a display with item components, a trim pattern) or does not end
/// where its fields end.
pub fn display_of_entry(entry: &[u8]) -> Option<Vec<u8>> {
    let mut cursor = Cursor { data: entry, at: 0 };
    cursor.varint()?; // the display id
    let start = cursor.at;
    cursor.recipe_display()?;
    let end = cursor.at;
    cursor.varint()?; // group, `n + 1` or 0
    cursor.varint()?; // category
    // crafting requirements: a presence flag and a list of ingredients (holder sets)
    let present = *entry.get(cursor.at)?;
    cursor.at += 1;
    match present {
        0 => {}
        1 => {
            for _ in 0..cursor.varint()? {
                cursor.holder_set()?;
            }
        }
        _ => return None,
    }
    (cursor.at == entry.len()).then(|| entry[start..end].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(out: &mut Vec<u8>, mut v: u32) {
        while v >= 0x80 {
            out.push((v & 0x7F) as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    #[test]
    fn a_shaped_entry_yields_its_display() {
        // shaped 2x1: an item and a tag of two items; the result is an item stack; the station an item
        let mut display = Vec::new();
        varint(&mut display, 1); // shaped
        varint(&mut display, 2); // width
        varint(&mut display, 1); // height
        varint(&mut display, 2); // two ingredients
        varint(&mut display, 4);
        varint(&mut display, 7); // item 7
        varint(&mut display, 6);
        varint(&mut display, 3); // a tag of two items
        varint(&mut display, 11);
        varint(&mut display, 12);
        varint(&mut display, 5); // item_stack
        varint(&mut display, 20);
        varint(&mut display, 1);
        varint(&mut display, 0);
        varint(&mut display, 0);
        varint(&mut display, 4); // station
        varint(&mut display, 58);
        let mut entry = Vec::new();
        varint(&mut entry, 99); // display id
        entry.extend_from_slice(&display);
        varint(&mut entry, 0); // no group
        varint(&mut entry, 3); // category
        entry.push(1);
        varint(&mut entry, 1);
        varint(&mut entry, 2); // one ingredient: one item
        varint(&mut entry, 7);
        assert_eq!(display_of_entry(&entry), Some(display));
        // a byte too many or too few is refused
        let mut longer = entry.clone();
        longer.push(0);
        assert_eq!(display_of_entry(&longer), None);
        assert_eq!(display_of_entry(&entry[..entry.len() - 1]), None);
    }
}
