//! Java "modified UTF-8" as used by `DataOutputStream.writeUTF` (NUL as C0 80, supplementary
//! characters as surrogate pairs of two 3-byte sequences).

use crate::error::{NbtError, Result};

pub fn encode(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for c in s.chars() {
        let cp = c as u32;
        match cp {
            0 => out.extend_from_slice(&[0xC0, 0x80]),
            1..=0x7F => out.push(cp as u8),
            0x80..=0x7FF => {
                out.push(0xC0 | (cp >> 6) as u8);
                out.push(0x80 | (cp & 0x3F) as u8);
            }
            0x800..=0xFFFF => push3(&mut out, cp),
            _ => {
                let v = cp - 0x10000;
                push3(&mut out, 0xD800 + (v >> 10));
                push3(&mut out, 0xDC00 + (v & 0x3FF));
            }
        }
    }
    out
}

fn push3(out: &mut Vec<u8>, unit: u32) {
    out.push(0xE0 | (unit >> 12) as u8);
    out.push(0x80 | ((unit >> 6) & 0x3F) as u8);
    out.push(0x80 | (unit & 0x3F) as u8);
}

pub fn decode(bytes: &[u8]) -> Result<String> {
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b & 0x80 == 0 {
            units.push(u16::from(b));
            i += 1;
        } else if b & 0xE0 == 0xC0 {
            let c = *bytes.get(i + 1).ok_or(NbtError::InvalidString)?;
            if c & 0xC0 != 0x80 {
                return Err(NbtError::InvalidString);
            }
            units.push((u16::from(b & 0x1F) << 6) | u16::from(c & 0x3F));
            i += 2;
        } else if b & 0xF0 == 0xE0 {
            let (c, d) = match (bytes.get(i + 1), bytes.get(i + 2)) {
                (Some(c), Some(d)) => (*c, *d),
                _ => return Err(NbtError::InvalidString),
            };
            if c & 0xC0 != 0x80 || d & 0xC0 != 0x80 {
                return Err(NbtError::InvalidString);
            }
            units.push(
                (u16::from(b & 0x0F) << 12) | (u16::from(c & 0x3F) << 6) | u16::from(d & 0x3F),
            );
            i += 3;
        } else {
            return Err(NbtError::InvalidString);
        }
    }
    String::from_utf16(&units).map_err(|_| NbtError::InvalidString)
}
