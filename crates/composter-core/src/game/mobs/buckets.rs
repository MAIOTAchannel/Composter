//! Mob buckets (`Bucketable`, `MobBucketItem`): cod, salmon, pufferfish, tropical fish,
//! axolotls and tadpoles.
//!
//! A water bucket used on one of them takes it into a `<mob>_bucket` whose
//! `minecraft:bucket_entity_data` retains mob data such as `Health`; 26.3 stores tropical
//! fish and axolotl variants in their own item components (older buckets remain readable);
//! using that bucket on a block places the water and lets the animal out with that data and
//! `FromBucket` set, which keeps it from despawning. Java and Bedrock are told `FROM_BUCKET`.
//!
//! A tropical fish rolls its look at spawn (TropicalFish.finalizeSpawn: 9 in 10 one of the 22
//! common variants, else a random pattern and two colors) and stores it as the packed Variant
//! int; the bucket keeps it, so the same fish comes out. A dispenser empties a mob bucket in
//! front of it like a player does.

use composter_nbt::{Compound, Tag};
use composter_world::{BlockPos, ItemDiskComponents, ItemMeta};

use super::super::Game;
use super::Mob;
use crate::session::{ExtraValue, GameMode, Hand, ItemStack, MobPose, Position};

/// The bucket item of a bucketable mob.
pub(in crate::game) fn bucket_of_mob(name: &str) -> Option<&'static str> {
    Some(match name {
        "minecraft:cod" => "minecraft:cod_bucket",
        "minecraft:salmon" => "minecraft:salmon_bucket",
        "minecraft:pufferfish" => "minecraft:pufferfish_bucket",
        "minecraft:tropical_fish" => "minecraft:tropical_fish_bucket",
        "minecraft:axolotl" => "minecraft:axolotl_bucket",
        "minecraft:tadpole" => "minecraft:tadpole_bucket",
        _ => return None,
    })
}

/// The mob a bucket item holds.
pub(in crate::game) fn mob_of_bucket(item: &str) -> Option<&'static str> {
    Some(match item {
        "minecraft:cod_bucket" => "minecraft:cod",
        "minecraft:salmon_bucket" => "minecraft:salmon",
        "minecraft:pufferfish_bucket" => "minecraft:pufferfish",
        "minecraft:tropical_fish_bucket" => "minecraft:tropical_fish",
        "minecraft:axolotl_bucket" => "minecraft:axolotl",
        "minecraft:tadpole_bucket" => "minecraft:tadpole",
        SULFUR_CUBE_BUCKET => SULFUR_CUBE,
        _ => return None,
    })
}

pub(in crate::game) const SULFUR_CUBE: &str = "minecraft:sulfur_cube";
pub(in crate::game) const SULFUR_CUBE_BUCKET: &str = "minecraft:sulfur_cube_bucket";

/// Whether the bucket of `mob` holds water (the sulfur cube bucket is empty).
pub(in crate::game) fn bucket_has_water(mob: &str) -> bool {
    mob != SULFUR_CUBE
}

const KEPT: [&str; 5] = ["Variant", "variant", "Age", "AgeLocked", "BucketVariantTag"];

impl Mob {
    /// `Bucketable.fromBucket`: a tadpole always is.
    pub(in crate::game) fn is_from_bucket(&self) -> bool {
        self.name == super::frog::TADPOLE || self.flag("FromBucket")
    }

    /// `FROM_BUCKET` of the fish, axolotls and tadpoles.
    pub(in crate::game) fn bucket_data(&self, pose: MobPose) -> MobPose {
        if bucket_of_mob(self.name).is_none() {
            return pose;
        }
        let class = if self.name == "minecraft:axolotl" { "Axolotl" } else { "AbstractFish" };
        let pose = pose.with_extra(class, "FROM_BUCKET", ExtraValue::Bool(self.is_from_bucket()));
        if self.name == TROPICAL_FISH {
            return pose.with_extra(
                "TropicalFish",
                "DATA_ID_TYPE_VARIANT",
                ExtraValue::Int(self.tropical_variant()),
            );
        }
        pose
    }

    /// The look of a tropical fish as Bedrock keeps it: the shape (0 small, 1 large), the pattern
    /// index and the two dye colours.
    pub(in crate::game) fn tropical_look(&self) -> [u8; 4] {
        let packed = self.tropical_variant();
        [
            (packed & 0xFF) as u8,
            (packed >> 8 & 0xFF) as u8,
            (packed >> 16 & 0xFF) as u8,
            (packed >> 24 & 0xFF) as u8,
        ]
    }

    /// The packed look of a tropical fish (TropicalFish.getPackedVariant).
    pub(in crate::game) fn tropical_variant(&self) -> i32 {
        self.common.extra.get_i32("Variant").unwrap_or(DEFAULT_TROPICAL)
    }
}

pub(in crate::game) const TROPICAL_FISH: &str = "minecraft:tropical_fish";

/// TropicalFish.packVariant: the pattern id, the base color and the pattern color.
pub(in crate::game) const fn pack_tropical(pattern: i32, base: i32, pattern_color: i32) -> i32 {
    pattern & 0xFFFF | (base & 0xFF) << 16 | (pattern_color & 0xFF) << 24
}

/// Pattern.getPackedId of the small (kob .. spotty) and large (lopper .. clayfish)
/// patterns: the base shape in the low byte, the index in the next.
const KOB: i32 = 0;
const SUNSTREAK: i32 = 1 << 8;
const SNOOPER: i32 = 2 << 8;
const DASHER: i32 = 3 << 8;
const BRINELY: i32 = 4 << 8;
const SPOTTY: i32 = 5 << 8;
const FLOPPER: i32 = 1;
const STRIPEY: i32 = 1 | 1 << 8;
const GLITTER: i32 = 1 | 2 << 8;
const BLOCKFISH: i32 = 1 | 3 << 8;
const BETTY: i32 = 1 | 4 << 8;
const CLAYFISH: i32 = 1 | 5 << 8;

/// DyeColor ids.
const WHITE: i32 = 0;
const ORANGE: i32 = 1;
const LIGHT_BLUE: i32 = 3;
const YELLOW: i32 = 4;
const LIME: i32 = 5;
const PINK: i32 = 6;
const GRAY: i32 = 7;
const CYAN: i32 = 9;
const PURPLE: i32 = 10;
const BLUE: i32 = 11;
const RED: i32 = 14;

/// TropicalFish.DEFAULT_VARIANT: a white kob.
const DEFAULT_TROPICAL: i32 = pack_tropical(KOB, WHITE, WHITE);

/// TropicalFish.COMMON_VARIANTS (pattern, base color, pattern color).
pub(in crate::game) const COMMON_TROPICAL: [i32; 22] = [
    pack_tropical(STRIPEY, ORANGE, GRAY),
    pack_tropical(FLOPPER, GRAY, GRAY),
    pack_tropical(FLOPPER, GRAY, BLUE),
    pack_tropical(CLAYFISH, WHITE, GRAY),
    pack_tropical(SUNSTREAK, BLUE, GRAY),
    pack_tropical(KOB, ORANGE, WHITE),
    pack_tropical(SPOTTY, PINK, LIGHT_BLUE),
    pack_tropical(BLOCKFISH, PURPLE, YELLOW),
    pack_tropical(CLAYFISH, WHITE, RED),
    pack_tropical(SPOTTY, WHITE, YELLOW),
    pack_tropical(GLITTER, WHITE, GRAY),
    pack_tropical(CLAYFISH, WHITE, ORANGE),
    pack_tropical(DASHER, CYAN, PINK),
    pack_tropical(BRINELY, LIME, LIGHT_BLUE),
    pack_tropical(BETTY, RED, WHITE),
    pack_tropical(SNOOPER, GRAY, RED),
    pack_tropical(BLOCKFISH, RED, WHITE),
    pack_tropical(FLOPPER, WHITE, YELLOW),
    pack_tropical(KOB, RED, WHITE),
    pack_tropical(SUNSTREAK, GRAY, WHITE),
    pack_tropical(DASHER, CYAN, YELLOW),
    pack_tropical(FLOPPER, YELLOW, YELLOW),
];

/// All twelve patterns, in TropicalFish.Pattern.values() order.
const PATTERNS: [i32; 12] = [
    KOB, SUNSTREAK, SNOOPER, DASHER, BRINELY, SPOTTY, FLOPPER, STRIPEY, GLITTER, BLOCKFISH, BETTY,
    CLAYFISH,
];

// DataComponents + Axolotl/TropicalFish.saveToBucketTag: the item codecs use
// string names, unlike the int Variant stored on the actual entity.
const AXOLOTL_VARIANT: &str = "minecraft:axolotl/variant";
const FISH_PATTERN: &str = "minecraft:tropical_fish/pattern";
const FISH_BASE: &str = "minecraft:tropical_fish/base_color";
const FISH_COLOR: &str = "minecraft:tropical_fish/pattern_color";
const AXOLOTLS: [&str; 5] = ["lucy", "wild", "gold", "cyan", "blue"];
const FISH_PATTERNS: [&str; 12] = [
    "kob", "sunstreak", "snooper", "dasher", "brinely", "spotty",
    "flopper", "stripey", "glitter", "blockfish", "betty", "clayfish",
];

fn write_bucket_variant(m: &Mob, out: &mut Compound) {
    match m.name {
        "minecraft:axolotl" => {
            let variant = m.common.extra.get_i32("Variant").unwrap_or(0) as usize;
            out.insert(AXOLOTL_VARIANT, AXOLOTLS.get(variant).copied().unwrap_or("lucy"));
        }
        TROPICAL_FISH => {
            let variant = m.tropical_variant();
            let pattern = PATTERNS.iter().position(|&id| id == variant & 0xffff).unwrap_or(0);
            out.insert(FISH_PATTERN, FISH_PATTERNS[pattern]);
            let [_, _, base, pattern_color] = m.tropical_look();
            for (key, id) in [(FISH_BASE, base), (FISH_COLOR, pattern_color)] {
                out.insert(key, composter_world::DYE_NAMES.get(usize::from(id)).copied().unwrap_or("white"));
            }
        }
        _ => {}
    }
}

fn apply_bucket_variant(m: &mut Mob, components: &Compound) {
    let index = |key: &str, names: &[&str]| {
        let value = components.get_str(key)?;
        names.iter().position(|&name| name == value)
    };
    match m.name {
        "minecraft:axolotl" => {
            if let Some(variant) = index(AXOLOTL_VARIANT, &AXOLOTLS) {
                m.common.extra.insert("Variant", variant as i32);
            }
        }
        TROPICAL_FISH => {
            // Implicit components override only the corresponding part of
            // the spawned (or legacy) variant, not the entire packed value.
            let old = m.tropical_variant();
            let pattern = index(FISH_PATTERN, &FISH_PATTERNS).map_or(old & 0xffff, |i| PATTERNS[i]);
            let dye = |key, shift| {
                index(key, &composter_world::DYE_NAMES).map_or((old >> shift) & 0xff, |i| i as i32)
            };
            let variant = pack_tropical(pattern, dye(FISH_BASE, 16), dye(FISH_COLOR, 24));
            m.common.extra.insert("Variant", variant);
        }
        _ => {}
    }
}

impl Game {
    /// TropicalFish.finalizeSpawn (without the school): the look of a new fish.
    pub(super) fn init_tropical_fish(&mut self, id: i32) {
        let variant = self.mob_rng(id, |r| {
            if r.next_f32() < 0.9 {
                COMMON_TROPICAL[r.below(22) as usize]
            } else {
                let pattern = PATTERNS[r.below(12) as usize];
                pack_tropical(pattern, r.below(16) as i32, r.below(16) as i32)
            }
        });
        if let Some(m) = self.mobs.get_mut(&id) {
            m.common.extra.insert("Variant", variant);
        }
    }

    /// A water bucket in hand and a bucketable mob clicked. True when the mob was caught.
    pub(in crate::game) fn interact_bucket_mob(
        &mut self,
        i: usize,
        target: i32,
        hand: Hand,
        held: Option<&'static str>,
    ) -> bool {
        if held != Some("minecraft:water_bucket") {
            return false;
        }
        let Some(m) = self.mobs.get(&target).filter(|m| m.alive()) else {
            return false;
        };
        let Some(bucket) = bucket_of_mob(m.name) else {
            return false;
        };
        if !matches!(self.players[i].game_mode, GameMode::Survival | GameMode::Creative) {
            return false;
        }
        let mut data = Compound::new();
        for key in KEPT {
            if matches!(m.name, TROPICAL_FISH | "minecraft:axolotl")
                && matches!(key, "Variant" | "variant" | "BucketVariantTag")
            {
                continue;
            }
            if let Some(tag) = m.common.extra.get(key) {
                data.insert(key, tag.clone());
            }
        }
        data.insert("Health", Tag::Float(m.health));
        let (name, position) = (m.name, m.position);
        let Some(item) = composter_data::items::id(bucket) else {
            return false;
        };
        let mut components = Compound::new().with("minecraft:bucket_entity_data", Tag::Compound(data));
        write_bucket_variant(m, &mut components);
        let mut stack = ItemStack::new(item, 1);
        if let Ok(disk) = ItemDiskComponents::from_nbt(components) {
            stack.meta = Some(std::sync::Arc::new(ItemMeta {
                disk_components: Some(disk),
                ..Default::default()
            }));
        }
        let sound = match name {
            "minecraft:axolotl" => "item.bucket.fill_axolotl",
            "minecraft:tadpole" => "item.bucket.fill_tadpole",
            _ => "item.bucket.fill_fish",
        };
        // `PlayerBucketEntityEvent` / `PlayerBucketFishEvent`: a cancelled catch leaves the mob where it is.
        if let Some(water) = composter_data::items::id("minecraft:water_bucket")
            && !self.bucket_entity_allowed(i, target, hand, &ItemStack::new(water, 1), &stack)
        {
            return true;
        }
        self.mobs.remove(&target);
        self.world_sound(sound, position, 1.0, 1.0);
        self.give_bucket_result(i, hand, stack, true);
        true
    }

    /// `Bucketable.bucketMobPickup` for the sulfur cube: an empty bucket takes an adult into a
    /// `sulfur_cube_bucket` that keeps the block it holds, its health and its age.
    pub(in crate::game) fn catch_sulfur_cube(&mut self, i: usize, target: i32, hand: Hand) -> bool {
        let Some(m) = self.mobs.get(&target).filter(|m| m.alive() && m.name == SULFUR_CUBE) else {
            return false;
        };
        let mut data = Compound::new();
        data.insert("Health", Tag::Float(m.health));
        data.insert("age", Tag::Int(0));
        data.insert("age_locked", Tag::Byte(0));
        let body = m.equipment("body").map(str::to_owned);
        if let Some(body) = &body {
            data.insert("Body", Tag::String(body.clone()));
        }
        let position = m.position;
        let Some(item) = composter_data::items::id(SULFUR_CUBE_BUCKET) else {
            return false;
        };
        let mut components = Compound::new().with("minecraft:bucket_entity_data", Tag::Compound(data));
        if let Some(body) = body {
            components = components.with(
                "minecraft:sulfur_cube_content",
                Tag::Compound(Compound::new().with("id", body.as_str()).with("count", 1)),
            );
        }
        let mut stack = ItemStack::new(item, 1);
        if let Ok(disk) = ItemDiskComponents::from_nbt(components) {
            stack.meta = Some(std::sync::Arc::new(ItemMeta { disk_components: Some(disk), ..Default::default() }));
        }
        if let Some(empty) = composter_data::items::id("minecraft:bucket")
            && !self.bucket_entity_allowed(i, target, hand, &ItemStack::new(empty, 1), &stack)
        {
            return true;
        }
        self.mobs.remove(&target);
        self.world_sound("item.bucket.fill_sulfur_cube", position, 1.0, 1.0);
        self.give_bucket_result(i, hand, stack, true);
        true
    }

    /// `MobBucketItem.spawn`: the animal swims out of the bucket at `pos`.
    pub(in crate::game) fn release_bucket_mob(
        &mut self,
        name: &str,
        pos: BlockPos,
        bucket: Option<&ItemStack>,
    ) {
        let Some(kind) = composter_data::entities::id(name) else {
            return;
        };
        let at = Position {
            x: f64::from(pos.x) + 0.5,
            y: f64::from(pos.y),
            z: f64::from(pos.z) + 0.5,
        };
        let Some(id) = self.spawn_mob(kind, at) else {
            return;
        };
        let components = bucket
            .and_then(|s| s.meta.as_ref())
            .and_then(|m| m.disk_components.as_ref())
            .map(ItemDiskComponents::to_nbt)
            .unwrap_or_default();
        let m = self.mobs.get_mut(&id).unwrap();
        m.persistence_required = true;
        m.set_flag("FromBucket", true);
        if let Some(Tag::Compound(data)) = components.get("minecraft:bucket_entity_data") {
            if name == TROPICAL_FISH && let Some(old) = data.get_i32("BucketVariantTag") {
                m.common.extra.insert("Variant", old);
            }
            for key in KEPT {
                if let Some(tag) = data.get(key) {
                    m.common.extra.insert(key, tag.clone());
                }
            }
            if let Some(Tag::Float(h)) = data.get("Health") {
                m.health = h.clamp(0.5, m.attributes.health);
            }
            if let Some(Tag::String(body)) = data.get("Body")
                && name == SULFUR_CUBE
            {
                m.equip("body", body);
            }
        }
        apply_bucket_variant(m, &components);
        m.synced_appearance = m.appearance();
    }
}
