package dev.composter.bridge;

import org.bukkit.NamespacedKey;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;

import dev.composter.bridge.Dto.EffectDto;

/** The core's mob effects (protocol ids of {@code minecraft:mob_effect}) as Bukkit potion effects. */
final class Effects {
    private Effects() {}

    /** Effect names by protocol id. */
    static final String[] NAMES = {
        "speed", "slowness", "haste", "mining_fatigue", "strength", "instant_health", "instant_damage", "jump_boost",
        "nausea", "regeneration", "resistance", "fire_resistance", "water_breathing", "invisibility", "blindness",
        "night_vision", "hunger", "weakness", "poison", "wither", "health_boost", "absorption", "saturation", "glowing",
        "levitation", "luck", "unluck", "slow_falling", "conduit_power", "dolphins_grace", "bad_omen",
        "hero_of_the_village", "darkness", "trial_omen", "raid_omen", "wind_charged", "weaving", "oozing", "infested",
        "breath_of_the_nautilus"};

    static PotionEffectType type(int id) {
        if (id < 0 || id >= NAMES.length) return null;
        return PotionEffectType.getByKey(NamespacedKey.minecraft(NAMES[id]));
    }

    /** The protocol id of an effect type, or -1. */
    static int id(PotionEffectType type) {
        if (type == null) return -1;
        String key = type.getKey().getKey();
        for (int i = 0; i < NAMES.length; i++) if (NAMES[i].equals(key)) return i;
        return -1;
    }

    static EffectDto toDto(PotionEffect e) {
        int id = id(e.getType());
        if (id < 0) throw new IllegalArgumentException("Unknown potion effect type " + e.getType());
        int duration = e.isInfinite() ? -1 : e.getDuration();
        return new EffectDto(id, Math.max(0, Math.min(255, e.getAmplifier())), duration, e.isAmbient(), e.hasParticles(), e.hasIcon());
    }

    static PotionEffect fromDto(EffectDto e) {
        PotionEffectType t = type(e.effect());
        if (t == null) throw new IllegalStateException("No potion effect type for id " + e.effect());
        return new PotionEffect(t, e.duration() < 0 ? PotionEffect.INFINITE_DURATION : e.duration(), e.amplifier(),
                e.ambient(), e.particles(), e.icon());
    }
}
