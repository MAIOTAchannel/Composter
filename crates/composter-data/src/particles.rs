//! The `minecraft:particle_type` registry (`data/particles.tsv`, written by
//! `docs/parity/game/gen_command_data.py`): name, protocol id and whether the particle carries
//! no extra data (a `SimpleParticleType`).

use std::sync::OnceLock;

static TABLE: &str = include_str!("../data/particles.tsv");

/// One registry entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Particle {
    pub name: &'static str,
    pub id: i32,
    /// True when the particle needs no options (`minecraft:flame`, as opposed to `minecraft:dust`).
    pub simple: bool,
}

fn entries() -> &'static [Particle] {
    static ENTRIES: OnceLock<Vec<Particle>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        TABLE
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('\t');
                Some(Particle {
                    name: parts.next()?,
                    id: parts.next()?.parse().ok()?,
                    simple: parts.next()? == "1",
                })
            })
            .collect()
    })
}

/// Every particle type in protocol id order.
pub fn all() -> &'static [Particle] {
    entries()
}

/// The particle named `name`; the `minecraft:` namespace is optional.
pub fn find(name: &str) -> Option<Particle> {
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    entries().iter().find(|p| p.name == name).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_is_complete() {
        assert_eq!(all().len(), 128);
        assert_eq!(find("minecraft:flame").map(|p| p.simple), Some(true));
        assert_eq!(find("dust").map(|p| p.simple), Some(false));
        assert_eq!(find("sweep_attack").map(|p| p.id), Some(77));
        assert!(find("nope").is_none());
    }
}
