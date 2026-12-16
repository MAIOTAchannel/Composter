use crate::error::{NbtError, Result};
use crate::mutf8;
use crate::tag::{Compound, Tag};

/// Write a network-NBT root (type byte + payload, no name).
pub fn write_network(tag: &Tag, out: &mut Vec<u8>) -> Result<()> {
    out.push(tag.type_id());
    write_payload(tag, out)
}

/// Write the "absent" network root (a single END byte) or the tag.
pub fn write_network_optional(tag: Option<&Tag>, out: &mut Vec<u8>) -> Result<()> {
    match tag {
        Some(t) => write_network(t, out),
        None => {
            out.push(0);
            Ok(())
        }
    }
}

/// Write a root with a name (file form).
pub fn write_named(name: &str, tag: &Tag, out: &mut Vec<u8>) -> Result<()> {
    out.push(tag.type_id());
    write_string(name, out)?;
    write_payload(tag, out)
}

fn write_string(s: &str, out: &mut Vec<u8>) -> Result<()> {
    let bytes = mutf8::encode(s);
    let len = u16::try_from(bytes.len()).map_err(|_| NbtError::StringTooLong)?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&bytes);
    Ok(())
}

fn len_i32(len: usize) -> Result<[u8; 4]> {
    i32::try_from(len)
        .map(i32::to_be_bytes)
        .map_err(|_| NbtError::ListTooLong)
}

fn write_payload(tag: &Tag, out: &mut Vec<u8>) -> Result<()> {
    match tag {
        Tag::Byte(v) => out.push(*v as u8),
        Tag::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::Double(v) => out.extend_from_slice(&v.to_be_bytes()),
        Tag::ByteArray(v) => {
            out.extend_from_slice(&len_i32(v.len())?);
            out.extend(v.iter().map(|b| *b as u8));
        }
        Tag::String(s) => write_string(s, out)?,
        Tag::List(items) => {
            let type_id = items.first().map_or(0, Tag::type_id);
            if items.iter().any(|t| t.type_id() != type_id) {
                return Err(NbtError::MixedList);
            }
            out.push(type_id);
            out.extend_from_slice(&len_i32(items.len())?);
            for item in items {
                write_payload(item, out)?;
            }
        }
        Tag::Compound(c) => write_compound(c, out)?,
        Tag::IntArray(v) => {
            out.extend_from_slice(&len_i32(v.len())?);
            for x in v {
                out.extend_from_slice(&x.to_be_bytes());
            }
        }
        Tag::LongArray(v) => {
            out.extend_from_slice(&len_i32(v.len())?);
            for x in v {
                out.extend_from_slice(&x.to_be_bytes());
            }
        }
    }
    Ok(())
}

fn write_compound(c: &Compound, out: &mut Vec<u8>) -> Result<()> {
    for (key, value) in &c.0 {
        out.push(value.type_id());
        write_string(key, out)?;
        write_payload(value, out)?;
    }
    out.push(0);
    Ok(())
}
