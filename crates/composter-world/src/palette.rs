/// A fixed-size array of values stored as a palette plus packed indices.
///
/// The packed layout is the one Java Edition uses (`SimpleBitStorage`): entries are
/// `bits_per_entry` wide, `64 / bits` entries per `u64`, and an entry never spans two
/// longs (the top bits of each long may be unused). Entry `i` lives in long
/// `i / per_long` at bit offset `(i % per_long) * bits`. With a single palette entry,
/// `bits_per_entry` is 0 and `data` is empty.
#[derive(Debug, Clone)]
pub struct PalettedStorage<T> {
    len: usize,
    palette: Vec<T>,
    bits: u8,
    data: Vec<u64>,
}

impl<T: Clone + PartialEq> PalettedStorage<T> {
    /// Storage of `len` entries, all equal to `value`.
    pub fn new(len: usize, value: T) -> Self {
        Self {
            len,
            palette: vec![value],
            bits: 0,
            data: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Distinct values; the packed data holds indices into this slice.
    /// Entries may linger after all their uses were overwritten.
    pub fn palette(&self) -> &[T] {
        &self.palette
    }

    /// Width of one packed index in bits; 0 means every entry equals `palette()[0]`.
    pub fn bits_per_entry(&self) -> u8 {
        self.bits
    }

    /// Raw packed words (empty when `bits_per_entry() == 0`).
    pub fn data(&self) -> &[u64] {
        &self.data
    }

    pub fn is_single_value(&self) -> bool {
        self.bits == 0
    }

    pub fn get(&self, index: usize) -> &T {
        assert!(index < self.len, "index {index} out of range {}", self.len);
        &self.palette[self.raw(index)]
    }

    pub fn set(&mut self, index: usize, value: T) {
        assert!(index < self.len, "index {index} out of range {}", self.len);
        let id = match self.palette.iter().position(|v| *v == value) {
            Some(id) => id,
            None => {
                self.palette.push(value);
                let needed = bits_for(self.palette.len());
                if needed > self.bits {
                    self.resize_bits(needed);
                }
                self.palette.len() - 1
            }
        };
        self.write(index, id);
    }

    /// Builds storage from a palette and one palette index per entry. Duplicate palette
    /// values are merged. Returns `None` for an empty palette or an out-of-range index.
    pub fn from_palette_indices(palette: Vec<T>, indices: &[usize]) -> Option<Self> {
        if palette.is_empty() {
            return None;
        }
        // Map every palette slot to the first slot holding an equal value.
        let mut unique: Vec<T> = Vec::with_capacity(palette.len());
        let mut slot_to_unique = Vec::with_capacity(palette.len());
        for value in palette {
            let at = match unique.iter().position(|v| *v == value) {
                Some(at) => at,
                None => {
                    unique.push(value);
                    unique.len() - 1
                }
            };
            slot_to_unique.push(at);
        }
        let bits = bits_for(unique.len());
        let mut out = Self {
            len: indices.len(),
            palette: unique,
            bits,
            data: vec![0; words_for(indices.len(), bits)],
        };
        for (i, &slot) in indices.iter().enumerate() {
            let id = *slot_to_unique.get(slot)?;
            out.write(i, id);
        }
        Some(out)
    }

    /// Palette index of every entry, in entry order (indices into [`Self::palette`]).
    pub fn palette_indices(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.len).map(|i| self.raw(i))
    }

    /// Values in index order.
    pub fn iter(&self) -> impl Iterator<Item = &T> + '_ {
        (0..self.len).map(|i| &self.palette[self.raw(i)])
    }

    /// Palette indices re-packed at `bits` per entry (for wire formats with a minimum
    /// width). `bits` must be at least `bits_per_entry()` and at most 32.
    pub fn repacked(&self, bits: u8) -> Vec<u64> {
        assert!(bits >= self.bits && bits <= 32 && bits > 0);
        let mut out = vec![0u64; words_for(self.len, bits)];
        let per_long = 64 / bits as usize;
        for i in 0..self.len {
            out[i / per_long] |= (self.raw(i) as u64) << ((i % per_long) * bits as usize);
        }
        out
    }

    fn raw(&self, index: usize) -> usize {
        if self.bits == 0 {
            return 0;
        }
        let bits = self.bits as usize;
        let per_long = 64 / bits;
        let word = self.data[index / per_long];
        ((word >> ((index % per_long) * bits)) & ((1u64 << bits) - 1)) as usize
    }

    fn write(&mut self, index: usize, id: usize) {
        if self.bits == 0 {
            return;
        }
        let bits = self.bits as usize;
        let per_long = 64 / bits;
        let shift = (index % per_long) * bits;
        let mask = ((1u64 << bits) - 1) << shift;
        let word = &mut self.data[index / per_long];
        *word = (*word & !mask) | ((id as u64) << shift);
    }

    fn resize_bits(&mut self, new_bits: u8) {
        let old: Vec<usize> = (0..self.len).map(|i| self.raw(i)).collect();
        self.bits = new_bits;
        self.data = vec![0; words_for(self.len, new_bits)];
        for (i, id) in old.into_iter().enumerate() {
            self.write(i, id);
        }
    }
}

/// Bits needed to index `palette_len` entries.
fn bits_for(palette_len: usize) -> u8 {
    if palette_len <= 1 {
        0
    } else {
        (usize::BITS - (palette_len - 1).leading_zeros()) as u8
    }
}

fn words_for(len: usize, bits: u8) -> usize {
    if bits == 0 {
        0
    } else {
        len.div_ceil(64 / bits as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_value_path() {
        let mut s = PalettedStorage::new(4096, 7u32);
        assert_eq!(s.bits_per_entry(), 0);
        assert!(s.data().is_empty());
        assert_eq!(*s.get(4095), 7);
        s.set(10, 7);
        assert!(s.is_single_value());
        assert_eq!(s.palette(), &[7]);
    }

    #[test]
    fn grows_across_bit_widths() {
        let mut s = PalettedStorage::new(4096, 0u32);
        let mut expected_bits = 0;
        for n in 1..=300u32 {
            s.set(n as usize, n);
            let bits = match n + 1 {
                1 => 0,
                2 => 1,
                3..=4 => 2,
                5..=8 => 3,
                9..=16 => 4,
                17..=32 => 5,
                33..=64 => 6,
                65..=128 => 7,
                129..=256 => 8,
                _ => 9,
            };
            assert_eq!(s.bits_per_entry(), bits, "palette size {}", n + 1);
            expected_bits = bits;
            // Earlier values survive every re-pack.
            assert_eq!(*s.get(n as usize), n);
            assert_eq!(*s.get(1), 1);
            assert_eq!(*s.get(0), 0);
        }
        assert_eq!(expected_bits, 9);
        for n in 1..=300u32 {
            assert_eq!(*s.get(n as usize), n);
        }
        assert_eq!(*s.get(4095), 0);
    }

    #[test]
    fn entries_do_not_span_longs() {
        // 5 bits: 12 per long, 4 unused bits. 4096 entries -> ceil(4096/12) = 342 longs.
        let mut s = PalettedStorage::new(4096, 0u32);
        for v in 1..20u32 {
            s.set(v as usize, v);
        }
        assert_eq!(s.bits_per_entry(), 5);
        assert_eq!(s.data().len(), 342);
        // Entry 11 is the last of long 0, entry 12 the first of long 1.
        s.set(11, 31);
        s.set(12, 30);
        assert_eq!((s.data()[0] >> 55) & 0x1f, 20); // palette index of 31
        assert_eq!(s.data()[0] >> 60, 0);
        assert_eq!(s.data()[1] & 0x1f, 21); // palette index of 30
    }

    #[test]
    fn boundary_indices_and_overwrite() {
        let mut s = PalettedStorage::new(4096, 0u32);
        s.set(0, 1);
        s.set(4095, 2);
        s.set(63, 3);
        s.set(64, 3);
        assert_eq!(
            (*s.get(0), *s.get(4095), *s.get(63), *s.get(64)),
            (1, 2, 3, 3)
        );
        s.set(0, 2);
        assert_eq!(*s.get(0), 2);
        assert_eq!(*s.get(1), 0);
    }

    #[test]
    fn from_palette_indices_roundtrip() {
        let idx: Vec<usize> = (0..64).map(|i| i % 3).collect();
        let s = PalettedStorage::from_palette_indices(vec![5u32, 6, 5], &idx).unwrap();
        assert_eq!(s.palette(), &[5, 6]);
        assert_eq!(s.bits_per_entry(), 1);
        let v: Vec<u32> = s.iter().copied().collect();
        assert_eq!(&v[..4], &[5, 6, 5, 5]);
        assert_eq!(
            s.palette_indices().take(4).collect::<Vec<_>>(),
            [0, 1, 0, 0]
        );
        assert!(PalettedStorage::from_palette_indices(vec![1u32], &[0, 1]).is_none());
        assert!(PalettedStorage::<u32>::from_palette_indices(vec![], &[]).is_none());
        let one = PalettedStorage::from_palette_indices(vec![9u32], &[0; 10]).unwrap();
        assert!(one.is_single_value());
    }

    #[test]
    fn iter_and_repack() {
        let mut s = PalettedStorage::new(64, 0u32);
        s.set(3, 9);
        s.set(40, 8);
        let v: Vec<u32> = s.iter().copied().collect();
        assert_eq!(v.len(), 64);
        assert_eq!((v[3], v[40], v[0]), (9, 8, 0));
        assert_eq!(s.bits_per_entry(), 2);
        let wide = s.repacked(4);
        assert_eq!(wide.len(), 4);
        let id9 = s.palette().iter().position(|&p| p == 9).unwrap() as u64;
        assert_eq!((wide[0] >> 12) & 0xf, id9);
        // Same width yields the stored data.
        assert_eq!(s.repacked(2), s.data());
    }
}
