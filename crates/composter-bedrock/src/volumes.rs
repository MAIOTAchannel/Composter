//! Bedrock 2225 add-on volumes are visible while any intersecting chunk is subscribed.
//! No synthetic volume is inferred from Java terrain or biome effects.
use std::collections::{HashMap, HashSet};

use composter_bedrock_protocol::ProtocolVersion;
use composter_bedrock_protocol::codec::BlockPos;
use composter_bedrock_protocol::packets::{AddVolumeEntity, RemoveVolumeEntity};
use composter_nbt::{Compound, LeFormat, Limits, Tag};
use composter_world::{ChunkPos, Dimension};

use crate::conn::{Conn, ConnError};

const MAX_BYTES: usize = 65536;
const MAX_VOLUMES: usize = 64;

/// A fixed add-on definition. Components are supplied by the operator, not a client.
#[derive(Clone, Debug)]
pub struct BedrockVolume {
    identifier: String,
    instance: String,
    dimension: i32,
    min: BlockPos,
    max: BlockPos,
    engine_version: String,
    components: Compound,
}

impl BedrockVolume {
    /// Decode exactly one unnamed network little-endian NBT compound.
    pub fn from_network_nbt(
        identifier: String,
        instance: String,
        dimension: i32,
        min: [i32; 3],
        max: [i32; 3],
        engine_version: String,
        mut components: &[u8],
    ) -> Result<Self, String> {
        let valid = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
        };
        if identifier.len() > 256
            || !identifier.split_once(':').is_some_and(|(ns, path)| {
                ns != "minecraft" && valid(ns) && path.split('/').all(valid)
            })
        {
            return Err("expected a non-minecraft namespace:path volume identifier".into());
        }
        if instance.trim().is_empty()
            || instance.len() > 256
            || instance.chars().any(char::is_control)
        {
            return Err("invalid volume instance name".into());
        }
        if !(0..=2).contains(&dimension) || min.iter().zip(max).any(|(&a, b)| a > b) {
            return Err("invalid volume dimension or inverted bounds".into());
        }
        if engine_version.split('.').count() != 3
            || !engine_version.split('.').all(|s| {
                s.bytes().all(|b| b.is_ascii_digit())
                    && s.parse::<u16>().is_ok()
                    && (s.len() == 1 || !s.starts_with('0'))
            })
        {
            return Err("expected a numeric major.minor.patch engine version".into());
        }
        if components.len() > MAX_BYTES {
            return Err("volume components exceed 65536 bytes".into());
        }
        let (name, tag) = composter_nbt::read_le(
            &mut components,
            LeFormat::NetworkLittleEndian,
            Limits {
                max_bytes: MAX_BYTES,
                max_depth: 32,
            },
        )
        .map_err(|e| e.to_string())?;
        let Tag::Compound(data) = tag else {
            return Err("volume components must be a compound".into());
        };
        if !name.is_empty() || !components.is_empty() {
            return Err("expected a single unnamed volume compound".into());
        }
        let pos = |[x, y, z]: [i32; 3]| BlockPos { x, y, z };
        Ok(Self {
            identifier,
            instance,
            dimension,
            min: pos(min),
            max: pos(max),
            engine_version,
            components: data,
        })
    }

    fn overlaps(&self, dim: Dimension, pos: ChunkPos) -> bool {
        !matches!(dim, Dimension::Custom(_))
            && self.dimension == dim.bedrock_id()
            && (self.min.x >> 4..=self.max.x >> 4).contains(&pos.x)
            && (self.min.z >> 4..=self.max.z >> 4).contains(&pos.z)
    }
}

pub(crate) fn validate(defs: &[BedrockVolume]) -> Result<(), String> {
    if defs.len() > MAX_VOLUMES {
        return Err("at most 64 volumes may be configured".into());
    }
    let mut seen = HashSet::new();
    for d in defs {
        if !seen.insert((d.dimension, &d.instance)) {
            return Err(format!(
                "duplicate volume instance {} in dimension {}",
                d.instance, d.dimension
            ));
        }
    }
    Ok(())
}

// Core actor IDs are positive i32. Reserve a disjoint u32 range for these static IDs.
fn runtime_id(index: usize) -> u32 {
    0x8000_0000 + index as u32
}

pub(crate) struct Subscriptions<'a> {
    defs: &'a [BedrockVolume],
    chunks: HashMap<ChunkPos, u64>,
    counts: [usize; MAX_VOLUMES],
}

impl<'a> Subscriptions<'a> {
    pub fn new(version: ProtocolVersion, defs: &'a [BedrockVolume]) -> Self {
        Self {
            defs: if version == ProtocolVersion::V2225 {
                defs
            } else {
                &[]
            },
            chunks: HashMap::new(),
            counts: [0; MAX_VOLUMES],
        }
    }

    pub fn load(
        &mut self,
        conn: &mut Conn,
        dim: Dimension,
        pos: ChunkPos,
    ) -> Result<(), ConnError> {
        if self.defs.is_empty() || self.chunks.contains_key(&pos) {
            return Ok(());
        }
        let mut bits = 0;
        for (i, d) in self.defs.iter().enumerate() {
            if !d.overlaps(dim, pos) {
                continue;
            }
            if self.counts[i] == 0 {
                conn.queue(AddVolumeEntity {
                    entity_runtime_id: runtime_id(i),
                    components: d.components.clone(),
                    json_identifier: d.identifier.clone(),
                    instance_name: d.instance.clone(),
                    min_bounds: d.min,
                    max_bounds: d.max,
                    dimension: d.dimension,
                    engine_version: d.engine_version.clone(),
                })?;
            }
            self.counts[i] += 1;
            bits |= 1_u64 << i;
        }
        if bits != 0 {
            self.chunks.insert(pos, bits);
        }
        Ok(())
    }

    fn remove(&self, conn: &mut Conn, i: usize) -> Result<(), ConnError> {
        conn.queue(RemoveVolumeEntity {
            entity_runtime_id: runtime_id(i),
            dimension: self.defs[i].dimension,
        })
    }

    pub fn unload(&mut self, conn: &mut Conn, pos: ChunkPos) -> Result<(), ConnError> {
        let Some(mut bits) = self.chunks.remove(&pos) else {
            return Ok(());
        };
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            self.counts[i] -= 1;
            if self.counts[i] == 0 {
                self.remove(conn, i)?;
            }
        }
        Ok(())
    }

    pub fn clear(&mut self, conn: &mut Conn) -> Result<(), ConnError> {
        for i in 0..self.defs.len() {
            if self.counts[i] != 0 {
                self.remove(conn, i)?;
                self.counts[i] = 0;
            }
        }
        self.chunks.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_inputs_are_bounded_and_dimension_specific() {
        let make = |data: &[u8]| {
            BedrockVolume::from_network_nbt(
                "example:test".into(),
                "test".into(),
                0,
                [-17, -64, -16],
                [0, 10, -1],
                "1.26.60".into(),
                data,
            )
        };
        for data in [
            &[10, 0, 0, 0][..],
            &[10, 1, 65, 0],
            &[1, 0, 1],
            &[10, 0],
            &vec![0; MAX_BYTES + 1],
        ] {
            assert!(make(data).is_err());
        }
        let v = make(&[10, 0, 0]).unwrap();
        let p = ChunkPos { x: -2, z: -1 };
        assert!(v.overlaps(Dimension::Overworld, p));
        assert!(!v.overlaps(Dimension::Nether, p));
        assert!(!v.overlaps(Dimension::Custom(1), p));
        assert!(!v.overlaps(Dimension::Overworld, ChunkPos { x: 0, z: 0 }));
        assert!(validate(&[v.clone(), v.clone()]).is_err());
        assert!(validate(&vec![v; MAX_VOLUMES + 1]).is_err());
    }
}
