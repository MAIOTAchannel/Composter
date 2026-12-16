//! The options of `/particle <name>{...}` (`ParticleArgument` with the `MapCodec` of each
//! `ParticleType`), encoded as the `ParticleOptions` stream codec the Java client reads after
//! the particle id.

use composter_nbt::{Compound, Tag};

use super::nbt;

fn varint(out: &mut Vec<u8>, value: i32) {
    let mut v = value as u32;
    loop {
        if v & !0x7f == 0 {
            out.push(v as u8);
            return;
        }
        out.push((v & 0x7f) as u8 | 0x80);
        v >>= 7;
    }
}

fn int(out: &mut Vec<u8>, value: i32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn float(out: &mut Vec<u8>, value: f32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn double(out: &mut Vec<u8>, value: f64) {
    out.extend_from_slice(&value.to_be_bytes());
}

/// `Mth.floor(value * 255)` as `ARGB.as8BitChannel`.
fn channel(value: f64) -> u32 {
    (((value as f32) * 255.0) as i32).clamp(0, 255) as u32
}

struct Options<'a> {
    compound: &'a Compound,
}

impl<'a> Options<'a> {
    fn missing(&self, key: &str) -> String {
        format!("No key {key} in MapLike[{}]", nbt::snbt(&Tag::Compound(self.compound.clone())))
    }

    fn get(&self, key: &str) -> Result<&'a Tag, String> {
        self.compound.get(key).ok_or_else(|| self.missing(key))
    }

    fn number(tag: &Tag) -> Result<f64, String> {
        nbt::number(tag).ok_or_else(|| format!("Not a number: {}", nbt::snbt(tag)))
    }

    fn int(&self, key: &str) -> Result<i32, String> {
        Ok(Self::number(self.get(key)?)? as i32)
    }

    fn int_or(&self, key: &str, default: i32) -> Result<i32, String> {
        match self.compound.get(key) {
            Some(tag) => Ok(Self::number(tag)? as i32),
            None => Ok(default),
        }
    }

    fn positive_int(&self, key: &str) -> Result<i32, String> {
        let value = self.int(key)?;
        if value < 1 {
            return Err(format!("Value must be positive: {value}"));
        }
        Ok(value)
    }

    fn float(&self, key: &str) -> Result<f32, String> {
        Ok(Self::number(self.get(key)?)? as f32)
    }

    fn float_or(&self, key: &str, default: f32) -> Result<f32, String> {
        match self.compound.get(key) {
            Some(tag) => Ok(Self::number(tag)? as f32),
            None => Ok(default),
        }
    }

    fn scale(&self) -> Result<f32, String> {
        let value = self.float("scale")?;
        if !(0.01..=4.0).contains(&value) {
            return Err(format!("Value must be within range [0.01;4.0]: {value}"));
        }
        Ok(value)
    }

    /// `ExtraCodecs.RGB_COLOR_CODEC` (an int, or `[r, g, b]` floats) or the ARGB form (`[r, g, b, a]`).
    fn color_value(tag: &Tag, alpha: bool) -> Result<i32, String> {
        match tag {
            Tag::List(list) => {
                let values = list.iter().map(Self::number).collect::<Result<Vec<_>, _>>()?;
                let n = if alpha { 4 } else { 3 };
                if values.len() != n {
                    return Err(format!(
                        "Input is not a list of {n} elements: {}",
                        nbt::snbt(tag)
                    ));
                }
                let a = if alpha { channel(values[3]) } else { 255 };
                Ok(((a << 24) | (channel(values[0]) << 16) | (channel(values[1]) << 8) | channel(values[2])) as i32)
            }
            other => Ok(Self::number(other)? as i32),
        }
    }

    fn color(&self, key: &str, alpha: bool) -> Result<i32, String> {
        Self::color_value(self.get(key)?, alpha)
    }

    /// A block state: a block id or `{Name, Properties}` (`BlockState.CODEC`).
    fn block_state(tag: &Tag) -> Result<i32, String> {
        let (name, props): (String, Vec<(String, String)>) = match tag {
            Tag::String(name) => (name.clone(), Vec::new()),
            Tag::Compound(c) => {
                let Some(Tag::String(name)) = c.get("Name") else {
                    return Err(format!("No key Name in MapLike[{}]", nbt::snbt(tag)));
                };
                let props = match c.get("Properties") {
                    Some(Tag::Compound(p)) => p
                        .0
                        .iter()
                        .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
                        .collect(),
                    _ => Vec::new(),
                };
                (name.clone(), props)
            }
            other => return Err(format!("Not a block state: {}", nbt::snbt(other))),
        };
        let name = if name.contains(':') { name } else { format!("minecraft:{name}") };
        let state = if props.is_empty() {
            composter_data::blocks::default_state(&name)
        } else {
            let refs: Vec<(&str, &str)> = props.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            composter_data::blocks::state_from_properties(&name, &refs)
        };
        let state = state.ok_or_else(|| format!("Unknown block type '{name}'"))?;
        Ok(state.0 as i32)
    }

    /// An `ItemStackTemplate`: an item id or `{id, count, components}`.
    fn item(tag: &Tag, out: &mut Vec<u8>) -> Result<(), String> {
        let (id, count) = match tag {
            Tag::String(id) => (id.clone(), 1),
            Tag::Compound(c) => {
                let Some(Tag::String(id)) = c.get("id") else {
                    return Err(format!("No key id in MapLike[{}]", nbt::snbt(tag)));
                };
                let count = match c.get("count") {
                    Some(t) => Self::number(t)? as i32,
                    None => 1,
                };
                if !(1..=99).contains(&count) {
                    return Err(format!("Value {count} outside of range [1:99]"));
                }
                if c.get("components").is_some_and(|t| !matches!(t, Tag::Compound(c) if c.0.is_empty())) {
                    return Err("Item components are not supported in particles on this server".into());
                }
                (id.clone(), count)
            }
            other => return Err(format!("Not an item: {}", nbt::snbt(other))),
        };
        let id = if id.contains(':') { id } else { format!("minecraft:{id}") };
        let item = composter_data::items::id(&id).ok_or_else(|| format!("Unknown item '{id}'"))?;
        varint(out, item as i32);
        varint(out, count);
        varint(out, 0);
        varint(out, 0);
        Ok(())
    }

    /// A `PositionSource` (`{type: "block", pos: [x, y, z]}`).
    fn position_source(tag: &Tag, out: &mut Vec<u8>) -> Result<(), String> {
        let Tag::Compound(c) = tag else {
            return Err(format!("Not a position source: {}", nbt::snbt(tag)));
        };
        let kind = c.get("type").and_then(Tag::as_str).unwrap_or("");
        match kind.strip_prefix("minecraft:").unwrap_or(kind) {
            "block" => {
                let pos: Vec<i32> = match c.get("pos") {
                    Some(Tag::IntArray(v)) if v.len() == 3 => v.clone(),
                    Some(Tag::List(v)) if v.len() == 3 => v
                        .iter()
                        .map(|t| Self::number(t).map(|n| n as i32))
                        .collect::<Result<_, _>>()?,
                    _ => return Err(format!("No key pos in MapLike[{}]", nbt::snbt(tag))),
                };
                varint(out, 0);
                let packed = ((i64::from(pos[0]) & 0x3FF_FFFF) << 38)
                    | ((i64::from(pos[2]) & 0x3FF_FFFF) << 12)
                    | (i64::from(pos[1]) & 0xFFF);
                out.extend_from_slice(&packed.to_be_bytes());
                Ok(())
            }
            "entity" => Err("Entity position sources are not supported on this server".into()),
            other => Err(format!("Unknown position source type '{other}'")),
        }
    }
}

/// Whether the particle `name` (without namespace) takes options at all.
pub(in crate::game) fn takes_options(name: &str) -> bool {
    matches!(
        name,
        "block" | "block_marker" | "falling_dust" | "dust_pillar" | "block_crumble" | "geyser"
            | "geyser_plume" | "geyser_base" | "geyser_poof" | "dragon_breath" | "dust"
            | "dust_color_transition" | "effect" | "instant_effect" | "entity_effect"
            | "tinted_leaves" | "flash" | "sculk_charge" | "shriek" | "item" | "vibration" | "trail"
    )
}

/// The stream-codec bytes of the options of particle `name`, read from `{...}`.
pub(in crate::game) fn encode(name: &str, given: Option<&Compound>) -> Result<Vec<u8>, String> {
    let empty = Compound::default();
    let o = Options { compound: given.unwrap_or(&empty) };
    let mut out = Vec::new();
    match name {
        "block" | "block_marker" | "falling_dust" | "dust_pillar" | "block_crumble" => {
            varint(&mut out, Options::block_state(o.get("block_state")?)?);
        }
        "geyser" | "geyser_plume" => int(&mut out, o.positive_int("water_blocks")?),
        "geyser_base" | "geyser_poof" => {
            int(&mut out, o.positive_int("water_blocks")?);
            float(&mut out, o.float("burst_impulse_base")?);
        }
        "dragon_breath" => float(&mut out, o.float_or("power", 1.0)?),
        "dust" => {
            int(&mut out, o.color("color", false)?);
            float(&mut out, o.scale()?);
        }
        "dust_color_transition" => {
            int(&mut out, o.color("from_color", false)?);
            int(&mut out, o.color("to_color", false)?);
            float(&mut out, o.scale()?);
        }
        "effect" | "instant_effect" => {
            let color = match given.and_then(|c| c.get("color")) {
                Some(tag) => Options::color_value(tag, false)?,
                None => -1,
            };
            int(&mut out, color);
            float(&mut out, o.float_or("power", 1.0)?);
        }
        "entity_effect" | "tinted_leaves" | "flash" => int(&mut out, o.color("color", true)?),
        "sculk_charge" => float(&mut out, o.float("roll")?),
        "shriek" => varint(&mut out, o.int("delay")?),
        "item" => Options::item(o.get("item")?, &mut out)?,
        "vibration" => {
            Options::position_source(o.get("destination")?, &mut out)?;
            varint(&mut out, o.int_or("arrival_in_ticks", i32::MIN).and_then(|v| {
                if v == i32::MIN { Err(o.missing("arrival_in_ticks")) } else { Ok(v) }
            })?);
        }
        "trail" => {
            let Tag::List(target) = o.get("target")? else {
                return Err("target must be a list of 3 numbers".into());
            };
            if target.len() != 3 {
                return Err(format!("Input is not a list of 3 elements: {}", nbt::snbt(&Tag::List(target.clone()))));
            }
            for t in target {
                double(&mut out, Options::number(t)?);
            }
            int(&mut out, o.color("color", false)?);
            varint(&mut out, o.positive_int("duration")?);
        }
        _ => {}
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Compound {
        match nbt::parse_snbt(text).unwrap() {
            Tag::Compound(c) => c,
            _ => panic!("not a compound"),
        }
    }

    #[test]
    fn dust_encodes_color_and_scale() {
        let bytes = encode("dust", Some(&parse("{color:[1.0,0.0,0.0],scale:2.0}"))).unwrap();
        assert_eq!(bytes[..4], 0xFFFF0000u32.to_be_bytes());
        assert_eq!(bytes[4..], 2.0f32.to_be_bytes());
        assert!(encode("dust", Some(&parse("{color:1,scale:9}"))).is_err());
        assert!(encode("dust", None).is_err());
    }

    #[test]
    fn blocks_and_items_encode_registry_ids() {
        let stone = composter_data::blocks::default_state("minecraft:stone").unwrap().0 as i32;
        let bytes = encode("block", Some(&parse("{block_state:\"minecraft:stone\"}"))).unwrap();
        let mut expected = Vec::new();
        varint(&mut expected, stone);
        assert_eq!(bytes, expected);
        assert!(encode("block", Some(&parse("{block_state:\"minecraft:nope\"}"))).is_err());
        assert!(encode("item", Some(&parse("{item:\"minecraft:diamond\"}"))).is_ok());
        assert!(encode("item", Some(&parse("{item:{id:\"minecraft:diamond\",count:100}}"))).is_err());
    }
}
