package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.potion.PotionEffectType;
import org.junit.jupiter.api.Test;

class RegistryInitializationTest extends Env {
    /** In a fresh JVM ask the registry first, before loading the API class declaring its constants. */
    @Test
    void registryFirstLookupRetainsTheInstancesUsedByStaticConstants() {
        var speed = Registry.EFFECT.getOrThrow(NamespacedKey.minecraft("speed"));
        assertSame(PotionEffectType.SPEED, speed);
        assertSame(speed, Registry.EFFECT.get(NamespacedKey.minecraft("speed")));
        assertSame(PotionEffectType.POISON, Registry.EFFECT.get(NamespacedKey.minecraft("poison")));
        assertNull(Registry.EFFECT.get(NamespacedKey.minecraft("no_such_effect")));

        var sharpness = Registry.ENCHANTMENT.getOrThrow(NamespacedKey.minecraft("sharpness"));
        assertSame(Enchantment.SHARPNESS, sharpness);
        assertNull(Registry.ENCHANTMENT.get(NamespacedKey.minecraft("no_such_enchantment")));
    }
}
