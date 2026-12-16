//! Packets of the screens that need more than a slot list: the enchanting table's options, the
//! merchant's trades, and the villager variants the client renders.

use composter_bedrock_protocol::packets::{
    EnchantInstance, EnchantOption as WireOption, PlayerEnchantOptions, UpdateTrade, container_type,
};
use composter_core::session::{EnchantOption, MerchantInfo, NpcState, TradeOffer};
use composter_nbt::{Compound, Tag};

use crate::items;

/// Bedrock uses the model's equipment numbers in the slot descriptions,
/// but the corresponding request indices are packed (a llama has no saddle).
pub(crate) fn mount_equipment(
    window_id: u8, kind: composter_core::session::ContainerKind,
) -> composter_bedrock_protocol::packets::UpdateEquip {
    use composter_core::session::ContainerKind;
    use composter_bedrock_protocol::packets::UpdateEquip;
    let ContainerKind::Mount { mob, columns, llama, saddle, armor } = kind else {
        unreachable!("mount inventory")
    };
    let item = |name: &str| Compound::new().with("Name", name).with("Aux", Tag::Short(i16::MAX));
    let slot = |number: i32, icon: &str, allowed: &[&str]| {
        let accepted = allowed.iter().map(|n| {
            Tag::Compound(Compound::new().with("slotItem", item(n)))
        }).collect();
        Tag::Compound(Compound::new().with("slotNumber", number)
            .with("item", item(icon)).with("acceptedItems", Tag::List(accepted)))
    };
    let mut slots = Vec::new();
    if saddle {
        slots.push(slot(0, "minecraft:saddle", &["minecraft:saddle"]));
    }
    if armor {
        slots.push(if llama {
            slot(1, "minecraft:carpet", &["minecraft:carpet"])
        } else {
            slot(1, "minecraft:horsearmoriron", &[
                "minecraft:horsearmorleather", "minecraft:horsearmoriron",
                "minecraft:horsearmorgold", "minecraft:horsearmordiamond",
                "minecraft:copper_horse_armor", "minecraft:netherite_horse_armor",
            ])
        });
    }
    UpdateEquip {
        window_id, window_type: container_type::HORSE,
        size: i32::from(columns) * 3 + slots.len() as i32,
        entity_unique_id: i64::from(mob),
        data: Compound::new().with("slots", Tag::List(slots)),
    }
}

/// The recipe network id of enchant option `n` is `ENCHANT_NET_ID_BASE + n` (the option id).
pub(crate) const ENCHANT_NET_ID_BASE: u32 = 0;
/// The recipe network id of trade `n` of the open merchant window.
pub(crate) const TRADE_NET_ID_BASE: u32 = 1_000_000;

/// The options of an enchanting table as the client wants them.
pub(crate) fn enchant_options(offers: &[EnchantOption; 3], seed: i32) -> PlayerEnchantOptions {
    let options = offers
        .iter()
        .enumerate()
        .filter(|(_, o)| o.cost > 0)
        .map(|(i, o)| {
            let hint =
                composter_data::enchantments::name(u32::try_from(o.enchantment).unwrap_or(u32::MAX))
                    .and_then(items::bedrock_enchantment_id)
                    .and_then(|id| {
                        Some(EnchantInstance {
                            kind: u8::try_from(id).ok()?,
                            level: u8::try_from(o.level).ok()?,
                        })
                    });
            let list: Vec<_> = hint.into_iter().collect();
            WireOption {
                cost: u8::try_from(o.cost).unwrap_or(u8::MAX),
                slot: i as i32,
                enchantments: [list.clone(), list.clone(), list],
                name: galactic_name(seed, i as u32),
                recipe_network_id: ENCHANT_NET_ID_BASE + i as u32,
            }
        })
        .collect();
    PlayerEnchantOptions { options }
}

/// A few letters that the client renders in the standard galactic alphabet; stable for a seed.
pub(crate) fn galactic_name(seed: i32, slot: u32) -> String {
    let mut x = (seed as u32) ^ slot.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    let mut name = String::new();
    for word in 0..3 {
        if word > 0 {
            name.push(' ');
        }
        for _ in 0..4 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            name.push(char::from(b'a' + (x % 26) as u8));
        }
    }
    name
}

/// The `Variant` (profession) the client renders for a Java profession id.
pub(crate) fn villager_variant(profession: u8) -> i32 {
    match profession {
        1 => 8,   // armorer
        2 => 11,  // butcher
        3 => 6,   // cartographer
        4 => 7,   // cleric
        5 => 1,   // farmer
        6 => 2,   // fisherman
        7 => 4,   // fletcher
        8 => 12,  // leatherworker
        9 => 5,   // librarian
        10 => 13, // mason
        11 => 14, // nitwit
        12 => 3,  // shepherd
        13 => 10, // toolsmith
        14 => 9,  // weaponsmith
        _ => 0,
    }
}

/// The `MarkVariant` (biome skin) for a Java villager type id.
pub(crate) fn villager_mark_variant(villager_type: u8) -> i32 {
    match villager_type {
        0 => 1, // desert
        1 => 2, // jungle
        2 => 0, // plains
        3 => 3, // savanna
        4 => 4, // snow
        5 => 5, // swamp
        6 => 6, // taiga
        _ => 0,
    }
}

/// The experience a villager needs to reach each level (`TierExpRequirements`).
const TIER_EXP: [i32; 5] = [0, 10, 70, 150, 250];

fn recipe(index: usize, offer: &TradeOffer, level: i32) -> Compound {
    let mut c = Compound::new()
        .with("buyA", Tag::Compound(items::trade_item(&offer.cost_a)))
        .with("sell", Tag::Compound(items::trade_item(&offer.result)))
        .with("maxUses", Tag::Int(offer.max_uses))
        .with("uses", Tag::Int(offer.uses))
        .with("rewardExp", Tag::Byte(i8::from(offer.reward_exp)))
        .with("traderExp", Tag::Int(offer.xp))
        .with("priceMultiplierA", Tag::Float(offer.price_multiplier))
        .with("priceMultiplierB", Tag::Float(0.0))
        .with("demand", Tag::Int(offer.demand))
        .with("tier", Tag::Int((level - 1).max(0)))
        .with(
            "netId",
            Tag::Int((TRADE_NET_ID_BASE as usize + index) as i32),
        );
    if let Some(b) = &offer.cost_b {
        c.insert("buyB", Tag::Compound(items::trade_item(b)));
    }
    c
}

/// The loom pattern codes of [`loom_pattern`].
const LOOM_CODES: [&str; 42] = [
    "bl", "br", "tl", "tr", "bs", "ts", "ls", "rs", "cs", "ms", "drs", "dls", "ss", "cr", "sc",
    "bt", "tt", "bts", "tts", "ld", "rd", "lud", "rud", "mc", "mr", "vh", "hh", "vhr", "hhb", "bo",
    "cbo", "gra", "gru", "bri", "glb", "cre", "sku", "flo", "moj", "pig", "flw", "gus",
];

/// The Bedrock pattern code of a Java banner pattern (the inverse of [`loom_pattern`]).
pub(crate) fn loom_code(pattern: &str) -> Option<&'static str> {
    LOOM_CODES
        .iter()
        .copied()
        .find(|code| loom_pattern(code) == Some(pattern))
}

/// The Java banner pattern a Bedrock loom pattern code (`CraftLoom`) names. The codes are the
/// legacy ones both editions share (Java's `BannerPatternFormatFix` table); `flw` and `gus`
/// are Bedrock's own for the flow and guster patterns.
pub(crate) fn loom_pattern(code: &str) -> Option<&'static str> {
    Some(match code {
        "bl" => "minecraft:square_bottom_left",
        "br" => "minecraft:square_bottom_right",
        "tl" => "minecraft:square_top_left",
        "tr" => "minecraft:square_top_right",
        "bs" => "minecraft:stripe_bottom",
        "ts" => "minecraft:stripe_top",
        "ls" => "minecraft:stripe_left",
        "rs" => "minecraft:stripe_right",
        "cs" => "minecraft:stripe_center",
        "ms" => "minecraft:stripe_middle",
        "drs" => "minecraft:stripe_downright",
        "dls" => "minecraft:stripe_downleft",
        "ss" => "minecraft:small_stripes",
        "cr" => "minecraft:cross",
        "sc" => "minecraft:straight_cross",
        "bt" => "minecraft:triangle_bottom",
        "tt" => "minecraft:triangle_top",
        "bts" => "minecraft:triangles_bottom",
        "tts" => "minecraft:triangles_top",
        "ld" => "minecraft:diagonal_left",
        "rd" => "minecraft:diagonal_up_right",
        "lud" => "minecraft:diagonal_up_left",
        "rud" => "minecraft:diagonal_right",
        "mc" => "minecraft:circle",
        "mr" => "minecraft:rhombus",
        "vh" => "minecraft:half_vertical",
        "hh" => "minecraft:half_horizontal",
        "vhr" => "minecraft:half_vertical_right",
        "hhb" => "minecraft:half_horizontal_bottom",
        "bo" => "minecraft:border",
        "cbo" => "minecraft:curly_border",
        "gra" => "minecraft:gradient",
        "gru" => "minecraft:gradient_up",
        "bri" => "minecraft:bricks",
        "glb" => "minecraft:globe",
        "cre" => "minecraft:creeper",
        "sku" => "minecraft:skull",
        "flo" => "minecraft:flower",
        "moj" => "minecraft:mojang",
        "pig" => "minecraft:piglin",
        "flw" => "minecraft:flow",
        "gus" => "minecraft:guster",
        _ => return None,
    })
}

/// The `UpdateTrade` that opens (and refreshes) a merchant window.
pub(crate) fn update_trade(
    window_id: u8,
    info: &MerchantInfo,
    player_unique_id: i64,
    name: &str,
) -> UpdateTrade {
    let recipes: Vec<Tag> = info
        .offers
        .iter()
        .enumerate()
        .map(|(i, o)| Tag::Compound(recipe(i, o, info.level)))
        .collect();
    let tiers: Vec<Tag> = TIER_EXP
        .iter()
        .enumerate()
        .map(|(i, xp)| Tag::Compound(Compound::new().with(i.to_string(), Tag::Int(*xp))))
        .collect();
    UpdateTrade {
        window_id,
        window_type: container_type::TRADE,
        size: 0,
        trade_tier: (info.level - 1).max(0),
        // Mojang UpdateTradePacketPayload ordinals 4/5: Entity Unique Id,
        // then Last Trading Player (not a second copy of the merchant ID).
        villager_unique_id: i64::from(info.mob),
        entity_unique_id: player_unique_id,
        display_name: name.to_owned(),
        new_trade_ui: true,
        demand_based_prices: true,
        offers: Compound::new()
            .with("Recipes", Tag::List(recipes))
            .with("TierExpRequirements", Tag::List(tiers)),
    }
}

/// The trade state entity data of a villager.
pub(crate) fn trade_state(npc: &NpcState) -> (i32, i32, i32, i32) {
    let tier = (npc.level - 1).clamp(0, 4);
    (
        villager_variant(npc.profession),
        villager_mark_variant(npc.villager_type),
        tier,
        npc.xp,
    )
}

#[cfg(test)]
mod tests {
    use composter_core::session::ItemStack;

    use super::*;

    #[test]
    fn every_loom_pattern_has_a_unique_bedrock_code() {
        let codes = [
            "bl", "br", "tl", "tr", "bs", "ts", "ls", "rs", "cs", "ms", "drs", "dls", "ss", "cr",
            "sc", "bt", "tt", "bts", "tts", "ld", "rd", "lud", "rud", "mc", "mr", "vh", "hh",
            "vhr", "hhb", "bo", "cbo", "gra", "gru", "bri", "glb", "cre", "sku", "flo", "moj",
            "pig", "flw", "gus",
        ];
        let names: std::collections::BTreeSet<_> =
            codes.iter().map(|c| loom_pattern(c).unwrap()).collect();
        assert_eq!(names.len(), codes.len());
        // The patterns the core's loom can offer are all reachable from the client.
        let plain = composter_core::station_rules::loom_selectable(None);
        assert_eq!(plain.len(), 32);
        assert!(plain.iter().all(|p| names.contains(p)));
        for item in [
            "flower",
            "creeper",
            "skull",
            "mojang",
            "globe",
            "piglin",
            "flow",
            "guster",
            "field_masoned",
            "bordure_indented",
        ] {
            let stack = ItemStack::new(
                composter_data::items::id(&format!("minecraft:{item}_banner_pattern")).unwrap(),
                1,
            );
            let list = composter_core::station_rules::loom_selectable(Some(&stack));
            assert_eq!(list.len(), 1, "{item}");
            assert!(names.contains(list[0]), "{item}");
        }
        assert_eq!(loom_pattern("nope"), None);
    }

    #[test]
    fn variants_follow_the_reference_tables() {
        assert_eq!(villager_variant(5), 1); // farmer
        assert_eq!(villager_variant(0), 0);
        assert_eq!(villager_variant(14), 9); // weaponsmith
        assert_eq!(villager_mark_variant(2), 0); // plains
        assert_eq!(villager_mark_variant(4), 4); // snow
    }

    #[test]
    fn enchant_options_skip_empty_offers_and_use_the_option_id() {
        let offers = [
            EnchantOption {
                cost: 1,
                enchantment: 0,
                level: 1,
            },
            EnchantOption {
                cost: 0,
                enchantment: -1,
                level: -1,
            },
            EnchantOption {
                cost: 30,
                enchantment: -1,
                level: -1,
            },
        ];
        let packet = enchant_options(&offers, 7);
        assert_eq!(packet.options.len(), 2);
        assert_eq!(packet.options[0].recipe_network_id, 0);
        assert_eq!(packet.options[1].slot, 2);
        assert_eq!(packet.options[1].recipe_network_id, 2);
        assert!(packet.options[1].enchantments.iter().all(Vec::is_empty));
        assert_eq!(galactic_name(7, 0), galactic_name(7, 0));
        assert_ne!(galactic_name(7, 0), galactic_name(7, 1));
    }
}
