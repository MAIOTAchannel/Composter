//! The dimensions of the server: the three vanilla ones and the worlds created at runtime
//! (Bukkit `Server.createWorld`), and the facts the rest of the server needs about them.
//!
//! Chunks are always stored as 24 sections (`-64..320`), whatever the dimension; the Nether and
//! the End only use `0..256` of them. A frontend sends the part of a chunk that the client's
//! dimension type covers (`min_y` / `height` of `data/minecraft/dimension_type/*.json`).
//!
//! A created world is a [`Dimension::Custom`]: a level with its own key (`minecraft:<name>`)
//! whose dimension type is the one of its *environment*, one of the vanilla dimensions (like
//! CraftBukkit, which builds the `LevelStem` of a created world from the environment's vanilla
//! dimension type). Every property of the dimension type (height, sky light, ceiling, fixed
//! time, ...) is therefore the environment's; only the identity (key, index) is the world's own.
//! Code that asks "is this the Nether?" by comparing with [`Dimension::Nether`] keeps meaning
//! "the vanilla Nether level"; code that asks about the dimension type uses the methods below.
//!
//! The custom dimensions live in a process-wide registry so that the type stays `Copy` and the
//! frontends can resolve keys without talking to the core. An entry is never removed: unloading
//! a world only marks it unloaded, and creating it again reuses its id.

use std::sync::RwLock;

/// A dimension (level) of the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum Dimension {
    #[default]
    Overworld,
    Nether,
    End,
    /// A world created at runtime; the number is its position in the registry.
    Custom(u16),
}

/// A registered custom dimension.
#[derive(Debug, Clone)]
struct CustomEntry {
    /// Level key, for example `minecraft:skyblock`; leaked once per key.
    key: &'static str,
    /// The vanilla dimension whose dimension type the world uses.
    environment: Dimension,
    loaded: bool,
}

static CUSTOM: RwLock<Vec<CustomEntry>> = RwLock::new(Vec::new());

fn custom<R>(f: impl FnOnce(&Vec<CustomEntry>) -> R) -> R {
    f(&CUSTOM.read().unwrap_or_else(|e| e.into_inner()))
}

/// Whether `key` is a valid level key (`namespace:path` with the identifier characters).
pub fn valid_level_key(key: &str) -> bool {
    let Some((ns, path)) = key.split_once(':') else {
        return false;
    };
    let ok = |s: &str, extra: &[char]| {
        !s.is_empty()
            && s.chars().all(|c| {
                c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || "_-.".contains(c)
                    || extra.contains(&c)
            })
    };
    ok(ns, &[]) && ok(path, &['/'])
}

impl Dimension {
    /// The three vanilla dimensions.
    pub const ALL: [Dimension; 3] = [Dimension::Overworld, Dimension::Nether, Dimension::End];

    /// Registers (or finds) the custom dimension `key` with the dimension type of
    /// `environment` and marks it loaded. `None` when `key` is a vanilla level key, is not a
    /// valid identifier, or when `environment` is not a vanilla dimension.
    pub fn register(key: &str, environment: Dimension) -> Option<Dimension> {
        if environment.is_custom()
            || !valid_level_key(key)
            || Self::ALL.iter().any(|d| d.key() == key)
        {
            return None;
        }
        let mut list = CUSTOM.write().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = list.iter().position(|e| e.key == key) {
            list[at].environment = environment;
            list[at].loaded = true;
            return Some(Dimension::Custom(at as u16));
        }
        if list.len() >= usize::from(u16::MAX) {
            return None;
        }
        list.push(CustomEntry {
            key: Box::leak(key.to_owned().into_boxed_str()),
            environment,
            loaded: true,
        });
        Some(Dimension::Custom((list.len() - 1) as u16))
    }

    /// [`Dimension::from_key`], and for a valid unknown key an *unloaded* custom dimension
    /// (environment: overworld) so that saved data naming a world that is not loaded yet keeps
    /// its identity: the core sends such a player to the main world, and creating the world
    /// later gives it the same id.
    pub fn from_key_or_reserve(key: &str) -> Option<Dimension> {
        if let Some(d) = Self::from_key(key) {
            return Some(d);
        }
        if !valid_level_key(key) {
            return None;
        }
        let mut list = CUSTOM.write().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = list.iter().position(|e| e.key == key) {
            return Some(Dimension::Custom(at as u16));
        }
        if list.len() >= usize::from(u16::MAX) {
            return None;
        }
        list.push(CustomEntry {
            key: Box::leak(key.to_owned().into_boxed_str()),
            environment: Dimension::Overworld,
            loaded: false,
        });
        Some(Dimension::Custom((list.len() - 1) as u16))
    }

    /// Marks a custom dimension unloaded: it no longer appears in [`Dimension::loaded`], but its
    /// key still resolves (saved data may name it).
    pub fn mark_unloaded(self) {
        if let Dimension::Custom(n) = self {
            let mut list = CUSTOM.write().unwrap_or_else(|e| e.into_inner());
            if let Some(e) = list.get_mut(usize::from(n)) {
                e.loaded = false;
            }
        }
    }

    /// Whether the dimension is a vanilla one or a loaded custom one.
    pub fn is_loaded(self) -> bool {
        match self {
            Dimension::Custom(n) => custom(|l| l.get(usize::from(n)).is_some_and(|e| e.loaded)),
            _ => true,
        }
    }

    /// The vanilla dimensions, then the loaded custom ones in creation order.
    pub fn loaded() -> Vec<Dimension> {
        let mut out = Self::ALL.to_vec();
        custom(|l| {
            out.extend(
                l.iter()
                    .enumerate()
                    .filter(|(_, e)| e.loaded)
                    .map(|(i, _)| Dimension::Custom(i as u16)),
            )
        });
        out
    }

    pub const fn is_custom(self) -> bool {
        matches!(self, Dimension::Custom(_))
    }

    /// The vanilla dimension whose dimension type this one uses (itself for a vanilla one).
    pub fn environment(self) -> Dimension {
        match self {
            Dimension::Custom(n) => custom(|l| l.get(usize::from(n)).map(|e| e.environment))
                .unwrap_or(Dimension::Overworld),
            d => d,
        }
    }

    /// Position in [`Dimension::ALL`] for the vanilla dimensions, `3 + n` for `Custom(n)`.
    pub const fn index(self) -> usize {
        match self {
            Dimension::Overworld => 0,
            Dimension::Nether => 1,
            Dimension::End => 2,
            Dimension::Custom(n) => 3 + n as usize,
        }
    }

    /// The dimension with [`Dimension::index`] `index`, if it is vanilla or registered.
    pub fn from_index(index: usize) -> Option<Dimension> {
        match index {
            0..3 => Some(Self::ALL[index]),
            _ => {
                let n = u16::try_from(index - 3).ok()?;
                custom(|l| l.get(usize::from(n)).map(|_| Dimension::Custom(n)))
            }
        }
    }

    /// Level key (for the vanilla dimensions also the key of their dimension type).
    pub fn key(self) -> &'static str {
        match self {
            Dimension::Overworld => "minecraft:overworld",
            Dimension::Nether => "minecraft:the_nether",
            Dimension::End => "minecraft:the_end",
            Dimension::Custom(n) => {
                custom(|l| l.get(usize::from(n)).map(|e| e.key)).unwrap_or("minecraft:overworld")
            }
        }
    }

    /// Key of the dimension type (`minecraft:dimension_type` registry): the environment's.
    pub fn type_key(self) -> &'static str {
        self.environment().key()
    }

    pub fn from_key(key: &str) -> Option<Dimension> {
        if let Some(d) = Self::ALL.into_iter().find(|d| d.key() == key) {
            return Some(d);
        }
        custom(|l| {
            l.iter()
                .position(|e| e.key == key)
                .map(|i| Dimension::Custom(i as u16))
        })
    }

    /// Short name used by commands (`/execute in the_nether`): the key without `minecraft:`.
    pub fn short_name(self) -> &'static str {
        let key = self.key();
        key.strip_prefix("minecraft:").unwrap_or(key)
    }

    /// `dimension_type.min_y`.
    pub fn min_y(self) -> i32 {
        match self.environment() {
            Dimension::Overworld => -64,
            _ => 0,
        }
    }

    /// `dimension_type.height`.
    pub fn height(self) -> i32 {
        match self.environment() {
            Dimension::Overworld => 384,
            _ => 256,
        }
    }

    /// `dimension_type.logical_height`: portals are only made below it.
    pub fn logical_height(self) -> i32 {
        match self.environment() {
            Dimension::Nether => 128,
            Dimension::End => 256,
            _ => 384,
        }
    }

    /// `dimension_type.coordinate_scale`.
    pub fn coordinate_scale(self) -> f64 {
        match self.environment() {
            Dimension::Nether => 8.0,
            _ => 1.0,
        }
    }

    pub fn has_skylight(self) -> bool {
        self.environment() != Dimension::Nether
    }

    pub fn has_ceiling(self) -> bool {
        self.environment() == Dimension::Nether
    }

    /// Whether the time of day is fixed (no day cycle).
    pub fn has_fixed_time(self) -> bool {
        self.environment() != Dimension::Overworld
    }

    /// Rain and thunder only exist in overworld-type levels.
    pub fn has_weather(self) -> bool {
        self.environment() == Dimension::Overworld
    }

    /// `gameplay/water_evaporates` and `gameplay/fast_lava`.
    pub fn is_ultrawarm(self) -> bool {
        self.environment() == Dimension::Nether
    }

    /// Whether beds explode instead of setting the spawn (`bed_rule.can_sleep = never`).
    pub fn beds_explode(self) -> bool {
        self.environment() != Dimension::Overworld
    }

    /// Whether respawn anchors work here (`gameplay/respawn_anchor_works`): only in the Nether.
    pub fn anchors_work(self) -> bool {
        self.environment() == Dimension::Nether
    }

    /// The dimension id of the Bedrock protocol. Bedrock only knows its three dimensions: a
    /// custom world is shown as the one of its environment.
    pub fn bedrock_id(self) -> i32 {
        match self.environment() {
            Dimension::Nether => 1,
            Dimension::End => 2,
            _ => 0,
        }
    }

    pub const fn from_bedrock_id(id: i32) -> Option<Dimension> {
        match id {
            0 => Some(Dimension::Overworld),
            1 => Some(Dimension::Nether),
            2 => Some(Dimension::End),
            _ => None,
        }
    }

    /// Height in blocks of the Bedrock dimension (the Nether is 128 blocks high there).
    pub fn bedrock_height(self) -> i32 {
        match self.environment() {
            Dimension::Nether => 128,
            Dimension::End => 256,
            _ => 384,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_ids_round_trip() {
        for d in Dimension::ALL {
            assert_eq!(Dimension::from_key(d.key()), Some(d));
            assert_eq!(Dimension::from_bedrock_id(d.bedrock_id()), Some(d));
            assert_eq!(Dimension::ALL[d.index()], d);
            assert_eq!(Dimension::from_index(d.index()), Some(d));
            assert_eq!(d.environment(), d);
            assert_eq!(d.type_key(), d.key());
        }
        assert_eq!(Dimension::from_key("minecraft:nowhere"), None);
        assert_eq!(Dimension::Nether.coordinate_scale(), 8.0);
        assert_eq!(Dimension::Nether.bedrock_height(), 128);
    }

    #[test]
    fn custom_dimensions_take_the_type_of_their_environment() {
        let d = Dimension::register("minecraft:dim_test_caves", Dimension::Nether).unwrap();
        assert!(d.is_custom() && d.is_loaded());
        assert_eq!(d.key(), "minecraft:dim_test_caves");
        assert_eq!(d.short_name(), "dim_test_caves");
        assert_eq!(d.type_key(), "minecraft:the_nether");
        assert_eq!(Dimension::from_key("minecraft:dim_test_caves"), Some(d));
        assert_eq!(Dimension::from_index(d.index()), Some(d));
        assert_eq!((d.min_y(), d.height(), d.logical_height()), (0, 256, 128));
        assert!(d.has_ceiling() && !d.has_weather() && d.anchors_work());
        assert_eq!(d.bedrock_id(), 1);
        assert!(Dimension::loaded().contains(&d));
        // The same key again: the same id.
        assert_eq!(
            Dimension::register("minecraft:dim_test_caves", Dimension::Nether),
            Some(d)
        );
        d.mark_unloaded();
        assert!(!d.is_loaded() && !Dimension::loaded().contains(&d));
        assert_eq!(Dimension::from_key("minecraft:dim_test_caves"), Some(d));
        assert_ne!(d, Dimension::Nether);
    }

    #[test]
    fn vanilla_and_invalid_keys_are_refused() {
        assert_eq!(
            Dimension::register("minecraft:overworld", Dimension::Overworld),
            None
        );
        assert_eq!(
            Dimension::register("minecraft:Bad Name", Dimension::Overworld),
            None
        );
        assert_eq!(Dimension::register("nocolon", Dimension::Overworld), None);
        let c = Dimension::register("minecraft:dim_test_env", Dimension::Overworld).unwrap();
        assert_eq!(Dimension::register("minecraft:dim_test_env2", c), None);
        assert!(valid_level_key("plugin:worlds/a_b-c.d"));
        let r = Dimension::from_key_or_reserve("minecraft:dim_test_later").unwrap();
        assert!(r.is_custom() && !r.is_loaded());
        assert_eq!(
            Dimension::register("minecraft:dim_test_later", Dimension::End),
            Some(r)
        );
        assert!(r.is_loaded() && r.environment() == Dimension::End);
        assert_eq!(
            Dimension::from_key_or_reserve("minecraft:overworld"),
            Some(Dimension::Overworld)
        );
    }
}
