//! Mojang 1.26.60/1.26.70 ChangeMobProperty and PlayerUpdateEntityOverrides.
//! Both are clientbound. The latter is a Cereal variant: ordinal AND its name,
//! followed by a fixed-width value, not the ZigZag int used in packet 182.
use super::PacketBody;
use crate::codec::{Reader, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChangeMobProperty {
    pub entity_unique_id: i64,
    pub property: String,
    pub bool_value: bool,
    pub string_value: String,
    pub int_value: i32,
    pub float_value: f32,
}

impl PacketBody for ChangeMobProperty {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.entity_unique_id);
        w.string(&self.property);
        w.bool(self.bool_value);
        w.string(&self.string_value);
        w.var_i32(self.int_value);
        w.f32(self.float_value);
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_unique_id: r.var_i64()?,
            property: r.string()?,
            bool_value: r.bool()?,
            string_value: r.string()?,
            int_value: r.var_i32()?,
            float_value: r.f32()?,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OverrideUpdate {
    Clear,
    Remove,
    Int(i32),
    Float(f32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerUpdateEntityOverrides {
    pub entity_unique_id: i64,
    pub property_index: u32,
    pub update: OverrideUpdate,
}

const NAMES: [&str; 4] = [
    "clearoverrides",
    "removeoverride",
    "setintoverride",
    "setfloatoverride",
];

impl PacketBody for PlayerUpdateEntityOverrides {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i64(self.entity_unique_id);
        w.var_u32(self.property_index);
        let tag = match self.update {
            OverrideUpdate::Clear => 0,
            OverrideUpdate::Remove => 1,
            OverrideUpdate::Int(_) => 2,
            OverrideUpdate::Float(_) => 3,
        };
        w.var_u32(tag);
        w.string(NAMES[tag as usize]);
        match self.update {
            OverrideUpdate::Clear | OverrideUpdate::Remove => {}
            OverrideUpdate::Int(value) => w.i32(value),
            OverrideUpdate::Float(value) => w.f32(value),
        }
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let entity_unique_id = r.var_i64()?;
        let property_index = r.var_u32()?;
        let tag = r.var_u32()?;
        if NAMES.get(tag as usize).copied() != Some(r.string()?.as_str()) {
            return Err(ProtocolError::InvalidValue {
                what: "entity override discriminant/name",
                value: i64::from(tag),
            });
        }
        let update = match tag {
            0 => OverrideUpdate::Clear,
            1 => OverrideUpdate::Remove,
            2 => OverrideUpdate::Int(r.i32()?),
            3 => OverrideUpdate::Float(r.f32()?),
            _ => unreachable!("validated discriminant"),
        };
        Ok(Self {
            entity_unique_id,
            property_index,
            update,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packets::Packet;

    #[test]
    fn clientbound_actor_properties_match_the_wire_layout() {
        for v in [ProtocolVersion::V2225, ProtocolVersion::V2259] {
            let named = Packet::ChangeMobProperty(ChangeMobProperty {
                entity_unique_id: -2,
                property: "p".into(),
                bool_value: true,
                string_value: "a".into(),
                int_value: -3,
                float_value: 1.0,
            });
            let bytes = [0xb6, 1, 3, 1, b'p', 1, 1, b'a', 5, 0, 0, 128, 63];
            assert_eq!(named.encode(v).unwrap(), bytes);
            assert_eq!(Packet::decode_strict(&bytes, v).unwrap().1, named);
            for (tag, name, update, trailer) in [
                (0, "clearoverrides", OverrideUpdate::Clear, vec![]),
                (1, "removeoverride", OverrideUpdate::Remove, vec![]),
                (
                    2,
                    "setintoverride",
                    OverrideUpdate::Int(-2),
                    vec![254, 255, 255, 255],
                ),
                (
                    3,
                    "setfloatoverride",
                    OverrideUpdate::Float(0.5),
                    vec![0, 0, 0, 63],
                ),
            ] {
                let packet = Packet::PlayerUpdateEntityOverrides(PlayerUpdateEntityOverrides {
                    entity_unique_id: -2,
                    property_index: 128,
                    update,
                });
                let mut bytes = vec![0xc5, 2, 3, 0x80, 1, tag, name.len() as u8];
                bytes.extend_from_slice(name.as_bytes());
                bytes.extend(trailer);
                assert_eq!(packet.encode(v).unwrap(), bytes);
                assert_eq!(Packet::decode_strict(&bytes, v).unwrap().1, packet);
                assert!(Packet::decode_strict(&bytes[..bytes.len() - 1], v).is_err());
                bytes[7] = b'?';
                assert!(Packet::decode_strict(&bytes, v).is_err());
                bytes[5] = 4;
                assert!(Packet::decode_strict(&bytes, v).is_err());
            }
        }
    }
}
