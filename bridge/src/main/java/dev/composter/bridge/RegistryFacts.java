package dev.composter.bridge;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.HashMap;
import java.util.Map;

/**
 * Facts of the data-driven registry values that the API reads off their objects (the registry order of
 * {@code ordinal()}, the size of a painting, the exhaustion and scaling of a damage type, translation keys), loaded from
 * {@code composter-registry-facts.tsv}, which {@code bridge/gen/gen_registry_facts.py} writes from the reference data pack.
 */
final class RegistryFacts {
    private RegistryFacts() {}

    private static final Map<String, Integer> ORDINAL = new HashMap<>();
    private static final Map<String, String[]> DAMAGE = new HashMap<>();
    private static final Map<String, int[]> PAINTING = new HashMap<>();
    private static final Map<String, String> LANG = new HashMap<>();

    static {
        try (var in = RegistryFacts.class.getResourceAsStream("/composter-registry-facts.tsv")) {
            if (in == null) throw new IllegalStateException("resource composter-registry-facts.tsv missing from the bridge jar");
            BufferedReader r = new BufferedReader(new InputStreamReader(in, StandardCharsets.UTF_8));
            for (String line; (line = r.readLine()) != null; ) {
                String[] f = line.split("\t");
                switch (f[0]) {
                    case "ordinal" -> ORDINAL.put(f[1] + "/" + f[2], Integer.parseInt(f[3]));
                    case "damage" -> DAMAGE.put(f[1], f);
                    case "painting" -> PAINTING.put(f[1], new int[] {Integer.parseInt(f[2]), Integer.parseInt(f[3])});
                    case "lang" -> LANG.put(f[1] + "/" + f[2], f[3]);
                    default -> { }
                }
            }
        } catch (java.io.IOException e) {
            throw new IllegalStateException(e);
        }
    }

    /** The registry name the facts use for an API type ({@code Art} is {@code painting_variant}). */
    static String registryOf(Class<?> type) {
        return switch (type.getSimpleName()) {
            case "Art" -> "painting_variant";
            case "PatternType" -> "banner_pattern";
            case "Type" -> type.getEnclosingClass() != null && type.getEnclosingClass().getSimpleName().equals("MapCursor") ? "map_decoration_type"
                    : type.getEnclosingClass() != null ? snake(type.getEnclosingClass().getSimpleName()) + "_type" : "type";
            case "Variant" -> type.getEnclosingClass() == null ? "variant" : snake(type.getEnclosingClass().getSimpleName()) + "_variant";
            case "Profession" -> "villager_profession";
            case "JukeboxSong" -> "jukebox_song";
            case "MusicInstrument" -> "instrument";
            case "PotionEffectType" -> "mob_effect";
            case "PotionType" -> "potion";
            default -> snake(type.getSimpleName());
        };
    }

    private static String snake(String camel) {
        return camel.replaceAll("([a-z0-9])([A-Z])", "$1_$2").toLowerCase(java.util.Locale.ROOT);
    }

    /** The position of {@code name} in its registry, or -1 for a name the data does not know. */
    static int ordinal(String registry, String name) {
        Integer o = ORDINAL.get(registry + "/" + name);
        return o == null ? -1 : o;
    }

    /** {@code [width, height]} of a painting, or null. */
    static int[] painting(String name) {
        return PAINTING.get(name);
    }

    /** {@code damage, name, message_id, exhaustion, scaling, effects or -, death_message_type or -}, or null. */
    static String[] damage(String name) {
        return DAMAGE.get(name);
    }

    static String lang(String registry, String name) {
        return LANG.get(registry + "/" + name);
    }
}
