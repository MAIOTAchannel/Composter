package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

import org.bukkit.Color;
import org.bukkit.NamespacedKey;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.bukkit.potion.PotionEffectTypeCategory;

/** A mob effect of the core ({@link Effects#NAMES}, in protocol id order); legacy ids are the protocol id plus one. */
final class McsPotionEffectType extends PotionEffectType {
    private final int index;
    private final NamespacedKey key;

    private McsPotionEffectType(int index) {
        this.index = index;
        this.key = NamespacedKey.minecraft(Effects.NAMES[index]);
    }

    static List<McsPotionEffectType> all() {
        List<McsPotionEffectType> out = new ArrayList<>();
        for (int i = 0; i < Effects.NAMES.length; i++) out.add(new McsPotionEffectType(i));
        return out;
    }

    private boolean in(String... names) {
        for (String n : names) if (n.equals(key.getKey())) return true;
        return false;
    }

    @Override public PotionEffect createEffect(int duration, int amplifier) { return new PotionEffect(this, isInstant() ? 1 : (int) (duration * getDurationModifier()), amplifier); }
    @Override public boolean isInstant() { return in("instant_health", "instant_damage", "saturation"); }

    @Override
    public PotionEffectTypeCategory getCategory() {
        if (in("slowness", "mining_fatigue", "instant_damage", "nausea", "blindness", "hunger", "weakness", "poison", "wither", "levitation", "unluck", "darkness", "bad_omen", "raid_omen", "trial_omen", "infested", "oozing", "weaving", "wind_charged")) return PotionEffectTypeCategory.HARMFUL;
        return PotionEffectTypeCategory.BENEFICIAL;
    }

    @Override public Color getColor() { return Color.fromRGB(Math.floorMod(key.getKey().hashCode(), 0x1000000)); }
    @Override public NamespacedKey getKey() { return key; }
    @Override public double getDurationModifier() { return in("poison", "regeneration") ? 0.5 : 1.0; }
    @Override public int getId() { return index + 1; }
    @Override public String getName() { return key.getKey().toUpperCase(Locale.ROOT); }
    @Override public String getTranslationKey() { return "effect.minecraft." + key.getKey(); }
    @Override public NamespacedKey getKeyOrThrow() { return key; }
    @Override public NamespacedKey getKeyOrNull() { return key; }
    @Override public boolean isRegistered() { return true; }
    @Override public String toString() { return "PotionEffectType[" + key + "]"; }
}


