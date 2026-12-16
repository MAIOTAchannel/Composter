package dev.composter.bridge;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.UncheckedIOException;
import java.nio.charset.StandardCharsets;
import java.util.HashSet;
import java.util.Set;

import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.Sound;

/**
 * The sounds an entity makes, by its type: {@code entity.<type>.<event>} when the vanilla sound registry has it,
 * otherwise the generic sound of {@code Entity}/{@code LivingEntity} (what an entity class that does not override
 * the getter answers). The sound names come from {@code composter-sounds.txt} (the vanilla {@code sound_event} registry).
 */
final class Sounds {
    private Sounds() {}

    private static volatile Set<String> names;

    private static Set<String> names() {
        Set<String> n = names;
        if (n == null) {
            n = new HashSet<>();
            try (var in = Sounds.class.getResourceAsStream("/composter-sounds.txt")) {
                if (in == null) throw new IllegalStateException("composter-sounds.txt is missing");
                try (var r = new BufferedReader(new InputStreamReader(in, StandardCharsets.UTF_8))) {
                    for (String line; (line = r.readLine()) != null; ) if (!line.isBlank()) n.add(line.trim());
                }
            } catch (IOException e) {
                throw new UncheckedIOException(e);
            }
            names = n;
        }
        return n;
    }

    static boolean exists(String path) {
        return names().contains(path);
    }

    static Sound sound(String path) {
        return Registry.SOUNDS.getOrThrow(NamespacedKey.minecraft(path));
    }

    private static String type(String typeKey) {
        return typeKey.substring(typeKey.indexOf(':') + 1);
    }

    /** {@code entity.<type>.<event>} when it exists, else {@code entity.generic.<fallback>}. */
    static Sound of(String typeKey, String event, String fallback) {
        String own = "entity." + type(typeKey) + "." + event;
        return sound(exists(own) ? own : "entity.generic." + fallback);
    }

    /** Potions, milk and the bottles are drunk; everything else is eaten. */
    static boolean drinkable(org.bukkit.Material m) {
        return switch (m) {
            case POTION, MILK_BUCKET, HONEY_BOTTLE, OMINOUS_BOTTLE -> true;
            default -> false;
        };
    }

    static Sound hurt(String typeKey) { return of(typeKey, "hurt", "hurt"); }
    static Sound death(String typeKey) { return of(typeKey, "death", "death"); }
    static Sound swim(String typeKey) { return of(typeKey, "swim", "swim"); }
    static Sound splash(String typeKey) { return of(typeKey, "splash", "splash"); }
    static Sound highSpeedSplash(String typeKey) {
        String own = "entity." + type(typeKey) + ".splash_high_speed";
        return exists(own) ? sound(own) : splash(typeKey);
    }
    static Sound smallFall(String typeKey) { return of(typeKey, "small_fall", "small_fall"); }
    static Sound bigFall(String typeKey) { return of(typeKey, "big_fall", "big_fall"); }
}
