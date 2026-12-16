//! Per-item gameplay facts (`data/item_data.bin`, magic `MCSJ`), taken from the default
//! item components of the official data generator (`reports/.../components/item`).
//!
//! Layout after the header: item count `u32`, tool count `u32`; per tool `default speed
//! f32`, `damage per block u8`, `creative u8`, `rule count u8` and per rule `block set u32`
//! (index into the block set pool, see [`crate::tags`]), `speed f32` (NaN: none),
//! `correct for drops u8` (0 absent, 1 false, 2 true); then one record per item:
//! `stack u8`, `max damage u16`, `equip slot u8`, `flags u8` (bit 0 food, 1 can always
//! eat, 2 consumable, 3 attack modifiers, 4 armor modifiers), `nutrition u8`,
//! `saturation f32`, `attack damage f32`, `attack speed f32`, `armor f32`, `toughness
//! f32`, `knockback resistance f32`, `armor slot u8`, `consume ticks u16`, `animation u8`
//! (1 eat, 2 drink, 3 other), `use remainder u16` (`0xFFFF` none), `fuel ticks u16`,
//! `tool u16` (`0xFFFF` none).

use std::sync::OnceLock;

use crate::Reader;

static BLOB: &[u8] = include_bytes!("../data/item_data.bin");

/// Equipment slot (from the `equippable` component, or of an attribute modifier).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EquipSlot {
    Head,
    Chest,
    Legs,
    Feet,
    Offhand,
    /// Animal body armor slot (horse/wolf armor).
    Body,
    Saddle,
    MainHand,
}

impl EquipSlot {
    fn from_code(code: u8) -> Option<EquipSlot> {
        Some(match code {
            1 => EquipSlot::Head,
            2 => EquipSlot::Chest,
            3 => EquipSlot::Legs,
            4 => EquipSlot::Feet,
            5 => EquipSlot::Offhand,
            6 => EquipSlot::Body,
            7 => EquipSlot::Saddle,
            8 => EquipSlot::MainHand,
            _ => return None,
        })
    }
}

/// The `food` component.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Food {
    pub nutrition: u8,
    pub saturation: f32,
    pub can_always_eat: bool,
}

/// How a consumable is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumeAnimation {
    Eat,
    Drink,
    Other,
}

/// The `consumable` component (eating/drinking).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Consumable {
    /// Time the item must be held, in ticks (`consume_seconds * 20`).
    pub ticks: u16,
    pub animation: ConsumeAnimation,
}

/// Main hand attribute modifiers: bonuses added to the player's base values (base attack
/// damage is 1, base attack speed is 4), so a diamond sword has `damage = 6`... minus the
/// base: the stored value is the modifier only (diamond pickaxe: `damage 4`, `speed -2.8`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Attack {
    pub damage: f32,
    pub speed: f32,
}

/// Armor related attribute modifiers and the slot they apply to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Armor {
    pub armor: f32,
    pub toughness: f32,
    pub knockback_resistance: f32,
    pub slot: EquipSlot,
}

/// One rule of the `tool` component.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolRule {
    /// Sorted block ids the rule applies to.
    pub blocks: &'static [u16],
    pub speed: Option<f32>,
    pub correct_for_drops: Option<bool>,
}

/// The `tool` component.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub rules: Vec<ToolRule>,
    pub default_mining_speed: f32,
    pub damage_per_block: u8,
    pub can_destroy_blocks_in_creative: bool,
}

impl Tool {
    /// Mining speed on block `block` (first rule with a speed that matches, else default).
    pub fn mining_speed(&self, block: u16) -> f32 {
        for r in &self.rules {
            if let Some(speed) = r.speed
                && r.blocks.binary_search(&block).is_ok()
            {
                return speed;
            }
        }
        self.default_mining_speed
    }

    /// Whether the tool counts as the correct tool for drops on `block`
    /// (first matching rule with a `correct_for_drops` decides; default false).
    pub fn is_correct_for_drops(&self, block: u16) -> bool {
        for r in &self.rules {
            if let Some(correct) = r.correct_for_drops
                && r.blocks.binary_search(&block).is_ok()
            {
                return correct;
            }
        }
        false
    }
}

#[derive(Clone, Copy)]
struct Rec {
    stack: u8,
    max_damage: u16,
    equip: u8,
    flags: u8,
    nutrition: u8,
    saturation: f32,
    attack_damage: f32,
    attack_speed: f32,
    armor: f32,
    toughness: f32,
    knockback: f32,
    armor_slot: u8,
    consume_ticks: u16,
    animation: u8,
    remainder: u16,
    fuel: u16,
    tool: u16,
}

#[derive(Default)]
struct Tables {
    tools: Vec<Tool>,
    items: Vec<Rec>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| parse().unwrap_or_default())
}

fn parse() -> Option<Tables> {
    let mut r = Reader { data: BLOB, at: 0 };
    r.header(b"MCSJ")?;
    let items = r.u32()? as usize;
    let tool_count = r.u32()? as usize;
    let mut tools = Vec::with_capacity(tool_count);
    for _ in 0..tool_count {
        let default_mining_speed = r.f32()?;
        let damage_per_block = r.u8()?;
        let can_destroy_blocks_in_creative = r.u8()? != 0;
        let rules = r.u8()?;
        let mut list = Vec::with_capacity(usize::from(rules));
        for _ in 0..rules {
            let set = r.u32()?;
            let speed = r.f32()?;
            let correct = r.u8()?;
            list.push(ToolRule {
                blocks: crate::tags::block_set(set),
                speed: (!speed.is_nan()).then_some(speed),
                correct_for_drops: match correct {
                    0 => None,
                    c => Some(c == 2),
                },
            });
        }
        tools.push(Tool {
            rules: list,
            default_mining_speed,
            damage_per_block,
            can_destroy_blocks_in_creative,
        });
    }
    let mut recs = Vec::with_capacity(items);
    for _ in 0..items {
        let rec = Rec {
            stack: r.u8()?,
            max_damage: r.u16()?,
            equip: r.u8()?,
            flags: r.u8()?,
            nutrition: r.u8()?,
            saturation: r.f32()?,
            attack_damage: r.f32()?,
            attack_speed: r.f32()?,
            armor: r.f32()?,
            toughness: r.f32()?,
            knockback: r.f32()?,
            armor_slot: r.u8()?,
            consume_ticks: r.u16()?,
            animation: r.u8()?,
            remainder: r.u16()?,
            fuel: r.u16()?,
            tool: r.u16()?,
        };
        if rec.tool != 0xFFFF && usize::from(rec.tool) >= tools.len() {
            return None;
        }
        recs.push(rec);
    }
    Some(Tables { tools, items: recs })
}

fn rec(item: u32) -> Option<&'static Rec> {
    tables().items.get(item as usize)
}

/// Maximum stack size (`max_stack_size` component). Unknown items report 64.
pub fn max_stack_size(item: u32) -> u8 {
    rec(item).map_or(64, |r| r.stack)
}

/// Durability (`max_damage` component); `0` means the item cannot be damaged.
pub fn max_damage(item: u32) -> u16 {
    rec(item).map_or(0, |r| r.max_damage)
}

/// Slot the item can be worn in (`equippable` component), if any.
pub fn equipment_slot(item: u32) -> Option<EquipSlot> {
    EquipSlot::from_code(rec(item)?.equip)
}

/// `food` component.
pub fn food(item: u32) -> Option<Food> {
    let r = rec(item)?;
    (r.flags & 1 != 0).then_some(Food {
        nutrition: r.nutrition,
        saturation: r.saturation,
        can_always_eat: r.flags & 2 != 0,
    })
}

/// `consumable` component: how long it takes to eat/drink the item.
pub fn consumable(item: u32) -> Option<Consumable> {
    let r = rec(item)?;
    (r.flags & 4 != 0).then_some(Consumable {
        ticks: r.consume_ticks,
        animation: match r.animation {
            1 => ConsumeAnimation::Eat,
            2 => ConsumeAnimation::Drink,
            _ => ConsumeAnimation::Other,
        },
    })
}

/// Main hand attack damage/speed modifiers (weapons and tools).
pub fn attack(item: u32) -> Option<Attack> {
    let r = rec(item)?;
    (r.flags & 8 != 0).then_some(Attack {
        damage: r.attack_damage,
        speed: r.attack_speed,
    })
}

/// Armor, toughness and knockback resistance modifiers (armor pieces, harnesses...).
pub fn armor(item: u32) -> Option<Armor> {
    let r = rec(item)?;
    let slot = EquipSlot::from_code(r.armor_slot)?;
    let any = r.armor != 0.0 || r.toughness != 0.0 || r.knockback != 0.0;
    (r.flags & 16 != 0 || any).then_some(Armor {
        armor: r.armor,
        toughness: r.toughness,
        knockback_resistance: r.knockback,
        slot,
    })
}

/// Item left behind after use (`use_remainder`, e.g. the bowl of a stew).
pub fn use_remainder(item: u32) -> Option<u32> {
    match rec(item)?.remainder {
        0xFFFF => None,
        id => Some(u32::from(id)),
    }
}

/// Furnace burn time in ticks (`cooking_fuel` component, normal furnace); `0` if the item
/// is not a fuel.
pub fn fuel_ticks(item: u32) -> u32 {
    rec(item).map_or(0, |r| u32::from(r.fuel))
}

/// `tool` component.
pub fn tool(item: u32) -> Option<&'static Tool> {
    match rec(item)?.tool {
        0xFFFF => None,
        i => tables().tools.get(usize::from(i)),
    }
}
