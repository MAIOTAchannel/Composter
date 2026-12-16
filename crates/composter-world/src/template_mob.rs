//! Bounded additions made by a detached generation callback. Only this
//! validated subset may reach the natural chunk or /place entity loader.
use crate::{BlockPos, ChunkPos};
use composter_nbt::{Compound, Tag};

#[derive(Clone, Debug)]
pub struct TemplateMob {
    data: Compound,
    at: BlockPos,
}

impl TemplateMob {
    pub const LIMIT: usize = 64;

    /// There is no UUID, equipment, command, rider tree or arbitrary NBT in
    /// this protocol. The receiving world assigns identity, not the template.
    pub fn new(mut data: Compound, chunk: ChunkPos, min_y: i32, height: i32) -> Option<Self> {
        let max_health = match data.get_str("id")? {
            "minecraft:cow" | "minecraft:pig" => 10.0,
            "minecraft:chicken" => 4.0,
            _ => return None,
        };
        let Tag::List(coords) = data.get("Pos")? else {
            return None;
        };
        let [Tag::Double(x), Tag::Double(y), Tag::Double(z)] = coords.as_slice() else {
            return None;
        };
        if !x.is_finite()
            || !y.is_finite()
            || !z.is_finite()
            || !(-30_000_000.0..30_000_000.0).contains(x)
            || !(-30_000_000.0..30_000_000.0).contains(z)
            || !(f64::from(min_y)..f64::from(min_y.checked_add(height)?)).contains(y)
        {
            return None;
        }
        let at = BlockPos::new(x.floor() as i32, y.floor() as i32, z.floor() as i32);
        if at.chunk() != chunk {
            return None;
        }
        for (key, tag) in &data.0 {
            match (key.as_str(), tag) {
                ("id" | "Pos", _) => {}
                ("Rotation", Tag::List(v))
                    if matches!(v.as_slice(), [Tag::Float(a), Tag::Float(b)]
                    if a.is_finite() && b.is_finite() && b.abs() <= 90.0) => {}
                ("variant", Tag::String(s))
                    if matches!(
                        s.as_str(),
                        "minecraft:cold" | "minecraft:temperate" | "minecraft:warm"
                    ) => {}
                ("Health", Tag::Float(h)) if *h > 0.0 && *h <= max_health => {}
                ("Age", Tag::Int(-24000..=6000)) => {}
                ("CustomName", Tag::String(s)) if s.encode_utf16().count() <= 256 => {}
                ("Tags", Tag::List(v))
                    if v.len() <= 1024
                        && v.iter().all(|t| {
                            t.as_str().is_some_and(|s| s.encode_utf16().count() <= 256)
                        }) => {}
                (
                    "CustomNameVisible"
                    | "Silent"
                    | "Invulnerable"
                    | "NoAI"
                    | "Glowing"
                    | "NoGravity"
                    | "PersistenceRequired"
                    | "CanPickUpLoot",
                    Tag::Byte(0 | 1),
                ) => {}
                _ => return None,
            }
        }
        if data.get("Health").is_none() {
            data.insert("Health", Tag::Float(max_health));
        }
        if data.get("variant").is_none() {
            data.insert("variant", "minecraft:temperate");
        }
        if data.get_str("CustomName") == Some("") {
            data.0.remove("CustomName");
        }
        data.insert("Fire", Tag::Short(-1));
        Some(Self { data, at })
    }

    pub fn at(&self) -> BlockPos {
        self.at
    }
    pub fn data(&self) -> &Compound {
        &self.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_mob_validates_identity_coordinates_and_payload() {
        let entry = |x, y| {
            Compound::new().with("id", "minecraft:cow").with(
                "Pos",
                Tag::List(vec![Tag::Double(x), Tag::Double(y), Tag::Double(47.99)]),
            )
        };
        let parse = |tag| TemplateMob::new(tag, ChunkPos { x: -1, z: 2 }, -64, 384);
        let good = entry(-0.1, -64.0);
        assert_eq!(
            parse(good.clone()).unwrap().at(),
            BlockPos::new(-1, -64, 47)
        );
        for bad in [
            entry(0.0, 0.0),
            entry(-16.1, 0.0),
            entry(-1.0, 320.0),
            entry(f64::NAN, 0.0),
            good.clone().with("id", "minecraft:player"),
            good.clone().with("variant", "minecraft:missing"),
            good.clone().with("Health", Tag::Float(f32::INFINITY)),
            good.clone().with("UUID", Tag::IntArray(vec![0; 4])),
            good.clone().with("Passengers", Tag::List(vec![])),
            good.with("NoAI", Tag::Int(1)),
        ] {
            assert!(parse(bad).is_none());
        }
    }
}
