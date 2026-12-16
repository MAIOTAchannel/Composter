package dev.composter.bridge;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.UncheckedIOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;

import org.bukkit.Material;

/**
 * Block tables loaded from {@code composter-blocks.tsv}: {@code name, firstState, lastState, defaultState, properties}.
 * {@code properties} is empty or {@code prop=v1,v2,...;prop2=...}: properties sorted by name, values in the
 * vanilla order. State id = first + mixed-radix index over the properties, the FIRST property being the most
 * significant digit and the last the least significant.
 */
final class BlockIds {
    /** One block kind. */
    record Kind(String name, int first, int last, int defaultState, String[] props, String[][] values) {
        int propIndex(String p) {
            return Arrays.asList(props).indexOf(p);
        }
    }

    private static final Map<String, Kind> BY_NAME = new HashMap<>();
    private static Kind[] kinds;
    private static int[] firsts;

    static {
        List<Kind> rows = new ArrayList<>();
        try (var in = BlockIds.class.getResourceAsStream("/composter-blocks.tsv")) {
            if (in == null) throw new IllegalStateException("resource composter-blocks.tsv missing from the bridge jar");
            BufferedReader r = new BufferedReader(new InputStreamReader(in, StandardCharsets.UTF_8));
            String line;
            while ((line = r.readLine()) != null) {
                if (line.isBlank()) continue;
                String[] f = line.split("\t", -1);
                String spec = f.length > 4 ? f[4] : "";
                String[] props;
                String[][] values;
                if (spec.isEmpty()) {
                    props = new String[0];
                    values = new String[0][];
                } else {
                    String[] parts = spec.split(";");
                    props = new String[parts.length];
                    values = new String[parts.length][];
                    for (int i = 0; i < parts.length; i++) {
                        int eq = parts[i].indexOf('=');
                        props[i] = parts[i].substring(0, eq);
                        values[i] = parts[i].substring(eq + 1).split(",");
                    }
                }
                Kind k = new Kind(f[0], Integer.parseInt(f[1]), Integer.parseInt(f[2]), Integer.parseInt(f[3]), props, values);
                rows.add(k);
                BY_NAME.put(k.name(), k);
            }
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
        kinds = rows.toArray(new Kind[0]);
        firsts = rows.stream().mapToInt(Kind::first).toArray();
    }

    private BlockIds() {}

    static Kind kind(String name) {
        return BY_NAME.get(name);
    }

    /** The block owning a state id, or null. */
    static Kind kindOf(int state) {
        int i = Arrays.binarySearch(firsts, state);
        if (i < 0) i = -i - 2;
        if (i < 0 || i >= kinds.length || state > kinds[i].last()) return null;
        return kinds[i];
    }

    /** Default block state of the block named like {@code material}, or -1 if it is not a block. */
    static int defaultState(Material material) {
        Kind k = BY_NAME.get(material.name().toLowerCase(Locale.ROOT));
        return k == null ? -1 : k.defaultState();
    }

    /** Block name (without namespace) owning the state, or null. */
    static String blockName(int state) {
        Kind k = kindOf(state);
        return k == null ? null : k.name();
    }

    /** Material for a state ID; AIR when the block has no Material constant. */
    static Material material(int state) {
        String name = blockName(state);
        if (name == null) return Material.AIR;
        try {
            return Material.valueOf(name.toUpperCase(Locale.ROOT));
        } catch (IllegalArgumentException e) {
            return Material.AIR;
        }
    }

    /** Property values of a state, in property order. */
    static Map<String, String> values(Kind k, int state) {
        Map<String, String> out = new LinkedHashMap<>();
        int rest = state - k.first();
        String[] picked = new String[k.props().length];
        for (int i = k.props().length - 1; i >= 0; i--) {
            int n = k.values()[i].length;
            picked[i] = k.values()[i][rest % n];
            rest /= n;
        }
        for (int i = 0; i < picked.length; i++) out.put(k.props()[i], picked[i]);
        return out;
    }

    /** State id for fully specified values; throws IllegalArgumentException for unknown values. */
    static int state(Kind k, Map<String, String> values) {
        int idx = 0;
        for (int i = 0; i < k.props().length; i++) {
            String v = values.get(k.props()[i]);
            int vi = v == null ? -1 : Arrays.asList(k.values()[i]).indexOf(v);
            if (vi < 0) throw new IllegalArgumentException("Cannot set property " + k.props()[i] + " of " + k.name() + " to " + v);
            idx = idx * k.values()[i].length + vi;
        }
        return k.first() + idx;
    }

    /** Material of a block name, or null. */
    static Material materialOf(String name) {
        try {
            return Material.valueOf(name.toUpperCase(Locale.ROOT));
        } catch (IllegalArgumentException e) {
            return null;
        }
    }
}
