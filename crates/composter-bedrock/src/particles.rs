//! Java particle name to Bedrock particle effect identifier.
//!
//! Source: the Geyser `mappings/particles.json` (`bedrock_id` entries naming a vanilla Bedrock
//! effect). Entries Geyser fills with custom `geyseropt:` effects, level events or built-in
//! handling are left out, so a Java particle without a vanilla Bedrock effect is dropped.

/// The vanilla Bedrock particle effect that shows Java particle `name` (no namespace).
pub(crate) fn effect(name: &str) -> Option<&'static str> {
    Some(match name {
        "angry_villager" => "minecraft:villager_angry",
        "block_crumble" => "minecraft:creaking_crumble_body",
        "bubble" => "minecraft:basic_bubble_particle_manual",
        "bubble_column_up" => "minecraft:bubble_column_up_particle",
        "bubble_pop" => "minecraft:bubble_column_bubble",
        "campfire_cosy_smoke" => "minecraft:campfire_smoke_particle",
        "campfire_signal_smoke" => "minecraft:campfire_tall_smoke_particle",
        "cherry_leaves" => "minecraft:cherry_leaves_particle",
        "cloud" => "minecraft:water_evaporation_bucket_emitter",
        "composter" => "minecraft:villager_happy",
        "copper_fire_flame" => "minecraft:green_flame_particle",
        "crit" => "minecraft:critical_hit_emitter",
        "current_down" => "minecraft:bubble_column_down_particle",
        "dolphin" => "minecraft:dolphin_move_particle",
        "dragon_breath" => "minecraft:dragon_breath_lingering",
        "dripping_dripstone_lava" => "minecraft:stalactite_lava_drip_particle",
        "dripping_dripstone_water" => "minecraft:stalactite_water_drip_particle",
        "dripping_honey" => "minecraft:honey_drip_particle",
        "dripping_lava" => "minecraft:lava_drip_particle",
        "dripping_obsidian_tear" => "minecraft:obsidian_tear_particle",
        "dripping_water" => "minecraft:water_drip_particle",
        "dust_pillar" => "minecraft:smash_ground_particle",
        "dust_plume" => "minecraft:dust_plume",
        "egg_crack" => "minecraft:villager_happy",
        "electric_spark" => "minecraft:electric_spark_particle",
        "enchant" => "minecraft:enchanting_table_particle",
        "end_rod" => "minecraft:endrod",
        "explosion" => "minecraft:large_explosion",
        "explosion_emitter" => "minecraft:huge_explosion_emitter",
        "falling_dripstone_lava" => "minecraft:stalactite_lava_drip_particle",
        "falling_dripstone_water" => "minecraft:stalactite_water_drip_particle",
        "falling_honey" => "minecraft:honey_drip_particle",
        "falling_lava" => "minecraft:lava_drip_particle",
        "falling_nectar" => "minecraft:nectar_drip_particle",
        "falling_obsidian_tear" => "minecraft:obsidian_tear_particle",
        "falling_spore_blossom" => "minecraft:spore_blossom_shower_particle",
        "falling_water" => "minecraft:water_splash_particle",
        "firefly" => "minecraft:firefly_particle",
        "firework" => "minecraft:sparkler_emitter",
        "fishing" => "minecraft:water_wake_particle",
        "flame" => "minecraft:basic_flame_particle",
        "glow" => "minecraft:glow_particle",
        "glow_squid_ink" => "minecraft:squid_ink_bubble",
        "gust" => "minecraft:wind_charged_emitter",
        "gust_emitter_large" => "minecraft:breeze_wind_explosion_emitter",
        "gust_emitter_small" => "minecraft:wind_explosion_emitter",
        "happy_villager" => "minecraft:villager_happy",
        "heart" => "minecraft:heart_particle",
        "infested" => "minecraft:infested_emitter",
        "large_smoke" => "minecraft:water_evaporation_actor_emitter",
        "lava" => "minecraft:lava_particle",
        "mycelium" => "minecraft:mycelium_dust_particle",
        "note" => "minecraft:note_particle",
        "noxious_gas" => "minecraft:noxious_gas_particle",
        "ominous_spawning" => "minecraft:ominous_spawning_particle",
        "orange_poplar_leaves" => "minecraft:orange_poplar_leaves_particle",
        "pale_oak_leaves" => "minecraft:pale_oak_leaves_particle",
        "pause_mob_growth" => "minecraft:pause_mob_growth",
        "poof" => "minecraft:explosion_manual",
        "portal" => "minecraft:mob_portal",
        "raid_omen" => "minecraft:raid_omen_ambient",
        "rain" => "minecraft:rain_splash_particle",
        "red_poplar_leaves" => "minecraft:red_poplar_leaves_particle",
        "reset_mob_growth" => "minecraft:reset_mob_growth",
        "reverse_portal" => "minecraft:portal_reverse_particle",
        "scrape" => "minecraft:wax_particle",
        "sculk_soul" => "minecraft:sculk_soul_particle",
        "shriek" => "minecraft:shriek_particle",
        "small_flame" => "minecraft:candle_flame_particle",
        "small_gust" => "minecraft:wind_charged_emitter",
        "smoke" => "minecraft:basic_smoke_particle",
        "sneeze" => "minecraft:sneeze",
        "snowflake" => "minecraft:snowflake_particle",
        "sonic_boom" => "minecraft:sonic_explosion",
        "soul" => "minecraft:soul_particle",
        "soul_fire_flame" => "minecraft:blue_flame_particle",
        "spit" => "minecraft:llama_spit_smoke",
        "splash" => "minecraft:water_splash_particle_manual",
        "spore_blossom_air" => "minecraft:spore_blossom_ambient_particle",
        "squid_ink" => "minecraft:squid_ink_bubble",
        "sulfur_bubbles" => "minecraft:sulfur_bubble_particle",
        "sulfur_cube_goo" => "minecraft:sulfur_cube_goo",
        "totem_of_undying" => "minecraft:totem_particle",
        "trial_omen" => "minecraft:trial_omen_emitter",
        "trial_spawner_detection" => "minecraft:trial_spawner_detection",
        "trial_spawner_detection_ominous" => "minecraft:trial_spawner_detection_ominous",
        "vault_connection" => "minecraft:vault_connection_particle",
        "wax_off" => "minecraft:wax_particle",
        "wax_on" => "minecraft:wax_particle",
        "white_smoke" => "minecraft:white_smoke_particle",
        "witch" => "minecraft:witchspell_emitter",
        "yellow_poplar_leaves" => "minecraft:yellow_poplar_leaves_particle",
        _ => return None,
    })
}

/// Java particles Bedrock plays as a `LevelEvent` instead (Geyser `level_event` entries), with the
/// event id from `LevelEvent` of gophertunnel.
pub(crate) fn level_event(name: &str) -> Option<i32> {
    Some(match name {
        // PARTICLE_SOUND_GUARDIAN_GHOST
        "elder_guardian" => 2006,
        // SCULK_CHARGE_POP
        "sculk_charge_pop" => 2038,
        // ANIMATION_SPAWN_COBWEB
        "item_cobweb" => 9814,
        _ => return None,
    })
}

/// `LevelEvent` types at and above this value add a particle of type `event_type & 0x3fff`
/// (Cloudburst `LEVEL_EVENT_PARTICLE_TYPE`).
const PARTICLE_TYPE: i32 = 0x4000;
/// `ParticleType.RED_DUST` (the coloured redstone dust particle).
const RED_DUST: i32 = 11;
/// `ParticleType.ICON_CRACK` (the crumbs of an item; `data` is `network id << 16 | metadata`).
const ICON_CRACK: i32 = 13;
/// `ParticleType.MOB_SPELL` and `MOB_SPELL_INSTANTANEOUS` (the swirls of an effect; `data` is the
/// ARGB colour). Positions in the Cloudburst `ParticleType` enum after the inserts of every codec.
const MOB_SPELL: i32 = 32;
const MOB_SPELL_INSTANTANEOUS: i32 = 34;
/// `LevelEvent` `ParticlesDestroyBlock`: the pieces of a broken block of the runtime id in `data`.
const DESTROY_BLOCK: i32 = 2001;

/// A Bedrock actor stores the particle type itself, not the LevelEvent marker.
/// Only map types whose colour and particle id have a defined translation.
pub(crate) fn cloud_particle(id: i32, options: &[u8]) -> Option<(i32, i32)> {
    let name = composter_data::particles::all().iter().find(|p| p.id == id)?.name;
    match name {
        "entity_effect" | "effect" | "instant_effect" | "dust" | "dust_color_transition" => {
            let (code, color) = parameterised(name, options)?;
            Some((code & !PARTICLE_TYPE, color))
        }
        _ => None,
    }
}

/// A VarInt at the start of `bytes` and the bytes it took.
fn var_int(bytes: &[u8]) -> Option<(u32, usize)> {
    let mut value = 0u32;
    for (i, byte) in bytes.iter().take(5).enumerate() {
        value |= u32::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

fn int_at(bytes: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// How many times a dust particle is played so that its size shows: Bedrock's redstone dust has
/// one size, so a Java `scale` of 2 or more (the default is 1) becomes that many particles,
/// at most four.
pub(crate) fn dust_copies(name: &str, options: &[u8]) -> usize {
    let at = match name {
        "dust" => 4,
        "dust_color_transition" => 8,
        _ => return 1,
    };
    match options.get(at..at + 4) {
        Some(bytes) => {
            let scale = f32::from_be_bytes(bytes.try_into().unwrap_or([0; 4]));
            if scale.is_finite() { (scale.round() as usize).clamp(1, 4) } else { 1 }
        }
        None => 1,
    }
}

/// The Molang variables of a Bedrock effect that takes a colour. A Java `note` particle with a
/// count of zero carries its note (0 to 24) as `delta.x / 24`; the colour is the hue the Java
/// client derives from it, given as `variable.note_color` (the variable the vanilla
/// `note_particle` reads, as Geyser fills it).
pub(crate) fn molang(name: &str, count: i32, delta: [f32; 3]) -> Option<String> {
    if name != "note" {
        return None;
    }
    let note = if count == 0 { delta[0].clamp(0.0, 1.0) } else { 0.0 };
    let channel = |shift: f32| {
        let angle = (note + shift) * std::f32::consts::TAU;
        (angle.sin() * 0.65 + 0.35).max(0.0)
    };
    let member = |name: &str, value: f32| {
        serde_json::json!({ "name": name, "value": { "type": "float", "value": value } })
    };
    Some(
        serde_json::json!([{
            "name": "variable.note_color",
            "value": { "type": "member_array", "value": [
                member("r", channel(0.0)), member("g", channel(1.0 / 3.0)),
                member("b", channel(2.0 / 3.0)), member("a", 1.0)] },
        }])
        .to_string(),
    )
}

/// Particles whose Java options (`/particle dust{...}`, block states) become the `data` of a
/// `LevelEvent`: the colour of dust (`0xAARRGGBB`; the size is [`dust_copies`]), the colour of an
/// effect, the item of an item particle, the block of a block particle. `options` are the stream-codec bytes the core wrote after the particle id.
pub(crate) fn parameterised(name: &str, options: &[u8]) -> Option<(i32, i32)> {
    match name {
        // `dust` and the starting colour of `dust_color_transition`: an ARGB int, then floats.
        "dust" | "dust_color_transition" => {
            let rgb = i32::from_be_bytes(options.get(..4)?.try_into().ok()?);
            Some((PARTICLE_TYPE | RED_DUST, (0xFF00_0000u32 as i32) | (rgb & 0x00FF_FFFF)))
        }
        // `entity_effect`: an ARGB int. `effect` and `instant_effect`: an ARGB int (-1 for none, so
        // white), then the power.
        "entity_effect" | "effect" | "instant_effect" => {
            let argb = int_at(options, 0)?;
            let kind = if name == "instant_effect" { MOB_SPELL_INSTANTANEOUS } else { MOB_SPELL };
            Some((PARTICLE_TYPE | kind, argb))
        }
        // An item: its registry id, the count and the (empty) patch, as VarInts.
        "item" => {
            let (id, _) = var_int(options)?;
            let (item, mapped) = crate::items::bedrock_item(id);
            if !mapped {
                return None;
            }
            let data = (i32::from(item.network_id) << 16) | (item.metadata & 0xffff) as i32;
            Some((PARTICLE_TYPE | ICON_CRACK, data))
        }
        // A block state id as a VarInt.
        "block" | "falling_dust" | "block_marker" | "dust_pillar" | "block_crumble" => {
            let mut state = 0u32;
            for (i, byte) in options.iter().take(5).enumerate() {
                state |= u32::from(byte & 0x7f) << (7 * i);
                if byte & 0x80 == 0 {
                    let runtime = composter_bedrock_protocol::blocks::try_java_state_to_bedrock(state)?;
                    return Some((DESTROY_BLOCK, runtime as i32));
                }
            }
            None
        }
        _ => None,
    }
}

/// The offsets of the particles of one Java particle packet. A positive `count` spreads that many
/// particles with a gaussian of `delta` per axis (capped at 16 for the packet rate); zero is a
/// single particle (Java uses `delta` as its velocity or colour then, which Bedrock cannot take).
pub(crate) fn offsets(count: i32, delta: [f32; 3], seed: u32) -> Vec<[f32; 3]> {
    if count <= 0 {
        return vec![[0.0; 3]];
    }
    let mut state = seed | 1;
    let mut uniform = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f32 / u32::MAX as f32
    };
    (0..count.min(16))
        .map(|_| {
            let mut out = [0.0; 3];
            for (axis, value) in out.iter_mut().enumerate() {
                // Sum of four uniforms: close enough to a gaussian with unit variance after scaling.
                let g = (uniform() + uniform() + uniform() + uniform() - 2.0) * 1.732;
                *value = g * delta[axis];
            }
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vanilla_effects_are_mapped_and_custom_ones_are_not() {
        assert_eq!(effect("sonic_boom"), Some("minecraft:sonic_explosion"));
        assert_eq!(effect("sculk_soul"), Some("minecraft:sculk_soul_particle"));
        assert_eq!(effect("shriek"), Some("minecraft:shriek_particle"));
        assert_eq!(effect("gust_emitter_large"), Some("minecraft:breeze_wind_explosion_emitter"));
        assert_eq!(effect("fishing"), Some("minecraft:water_wake_particle"));
        // Geyser fills these with a custom `geyseropt:` effect.
        assert_eq!(effect("sweep_attack"), None);
        assert_eq!(effect("dust"), None);
        assert_eq!(level_event("sculk_charge_pop"), Some(2038));
    }

    #[test]
    fn dust_colour_and_block_options_become_level_event_data() {
        // `dust{color:[1,0,0],scale:2}`: 0x00FF0000 then the scale.
        let mut options = 0x00FF_0000i32.to_be_bytes().to_vec();
        options.extend_from_slice(&2.0f32.to_be_bytes());
        let (event, data) = parameterised("dust", &options).unwrap();
        assert_eq!(event, 0x4000 | 11);
        assert_eq!(data as u32, 0xFFFF_0000);
        assert!(parameterised("dust", &[1, 2]).is_none());
        // Air (Java state 0) as a VarInt: a block particle of its Bedrock runtime id.
        let (event, data) = parameterised("block", &[0]).unwrap();
        assert_eq!(event, 2001);
        assert_eq!(data as u32, composter_bedrock_protocol::blocks::java_state_to_bedrock(0));
        assert!(parameterised("flame", &[]).is_none());
    }

    #[test]
    fn effects_items_notes_and_dust_sizes() {
        // `entity_effect` 0xFF336699; `effect` with no colour (-1) and power 1.
        let colour = 0xFF33_6699u32 as i32;
        assert_eq!(
            parameterised("entity_effect", &colour.to_be_bytes()),
            Some((0x4000 | 32, colour))
        );
        let mut effect = (-1i32).to_be_bytes().to_vec();
        effect.extend_from_slice(&1.0f32.to_be_bytes());
        assert_eq!(parameterised("effect", &effect), Some((0x4000 | 32, -1)));
        assert_eq!(parameterised("instant_effect", &effect), Some((0x4000 | 34, -1)));
        assert!(parameterised("effect", &[1]).is_none());

        // An item: id, count 1, no patch. Its data is the network id and the metadata.
        let diamond = composter_data::items::id("minecraft:diamond").unwrap();
        let mut item = Vec::new();
        let mut v = diamond;
        while v >= 0x80 {
            item.push((v & 0x7f) as u8 | 0x80);
            v >>= 7;
        }
        item.push(v as u8);
        item.extend_from_slice(&[1, 0, 0]);
        let (event, data) = parameterised("item", &item).unwrap();
        assert_eq!(event, 0x4000 | 13);
        let (bedrock, _) = crate::items::bedrock_item(diamond);
        assert_eq!(data >> 16, i32::from(bedrock.network_id));

        // The note of a count-zero particle sets the colour: note 0 is red-heavy, 12/24 is not.
        let low = molang("note", 0, [0.0, 0.0, 0.0]).unwrap();
        let high = molang("note", 0, [0.5, 0.0, 0.0]).unwrap();
        assert_ne!(low, high);
        let parsed: serde_json::Value = serde_json::from_str(&low).unwrap();
        assert_eq!(parsed[0]["name"], "variable.note_color");
        assert_eq!(parsed[0]["value"]["type"], "member_array");
        assert_eq!(parsed[0]["value"]["value"].as_array().unwrap().len(), 4);
        assert!(molang("flame", 0, [0.0; 3]).is_none());

        // Dust is played once per whole unit of its scale, at most four times.
        let mut dust = 0x00FF_0000i32.to_be_bytes().to_vec();
        dust.extend_from_slice(&1.0f32.to_be_bytes());
        assert_eq!(dust_copies("dust", &dust), 1);
        dust[4..].copy_from_slice(&2.4f32.to_be_bytes());
        assert_eq!(dust_copies("dust", &dust), 2);
        dust[4..].copy_from_slice(&4.0f32.to_be_bytes());
        assert_eq!(dust_copies("dust", &dust), 4);
        assert_eq!(dust_copies("dust", &[1]), 1);
        let mut transition = vec![0; 8];
        transition.extend_from_slice(&3.0f32.to_be_bytes());
        assert_eq!(dust_copies("dust_color_transition", &transition), 3);
        assert_eq!(dust_copies("flame", &transition), 1);
    }

    #[test]
    fn counts_spread_particles_by_delta() {
        assert_eq!(offsets(0, [1.0; 3], 5), vec![[0.0; 3]]);
        let spread = offsets(10, [0.5, 0.0, 2.0], 99);
        assert_eq!(spread.len(), 10);
        assert!(spread.iter().all(|o| o[1] == 0.0));
        assert!(spread.iter().any(|o| o[0] != 0.0 && o[2] != 0.0));
        assert_eq!(offsets(1000, [1.0; 3], 1).len(), 16);
        // The same seed gives the same spread.
        assert_eq!(offsets(4, [1.0; 3], 7), offsets(4, [1.0; 3], 7));
    }
}
