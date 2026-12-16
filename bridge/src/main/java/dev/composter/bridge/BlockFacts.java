package dev.composter.bridge;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.UncheckedIOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Objects;

import org.bukkit.Color;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.Sound;
import org.bukkit.SoundGroup;
import org.bukkit.block.BlockFace;
import org.bukkit.block.BlockSupport;

/**
 * State-only BlockData answers from the 26.3 registry. No live world reads: like
 * the data object, the face-support query has no location or neighbouring blocks.
 * See xtask/java/DumpBlockData.java for the reference probe and table layout.
 */
record BlockFacts(SoundGroup soundGroup, Color mapColor, boolean occluding, int supportMask) {
    private static final BlockFacts[] STATES = load();

    static BlockFacts of(int state) {
        return STATES[state];
    }

    boolean isFaceSturdy(BlockFace face, BlockSupport support) {
        if (face == null || support == null) throw new IllegalArgumentException("face and support are required");
        int direction = switch (face) {
            case DOWN -> 0;
            case UP -> 1;
            case NORTH -> 2;
            case SOUTH -> 3;
            case WEST -> 4;
            case EAST -> 5;
            default -> throw new IllegalArgumentException("not a block face: " + face);
        };
        int type = switch (support) {
            case FULL -> 0;
            case CENTER -> 1;
            case RIGID -> 2;
        };
        return (supportMask & (1 << (17 - 3 * direction - type))) != 0;
    }

    private record Group(float volume, float pitch, NamespacedKey broken, NamespacedKey step,
                         NamespacedKey place, NamespacedKey hit, NamespacedKey fall) implements SoundGroup {
        // Do not bootstrap Bukkit registries when reading a colour or shape, or
        // retain a bridge-specific registry instance across plugin server restarts.
        private Sound sound(NamespacedKey key) {
            return Objects.requireNonNull(Registry.SOUNDS.get(key), () -> "Unknown sound " + key);
        }

        @Override public float getVolume() { return volume; }
        @Override public float getPitch() { return pitch; }
        @Override public Sound getBreakSound() { return sound(broken); }
        @Override public Sound getStepSound() { return sound(step); }
        @Override public Sound getPlaceSound() { return sound(place); }
        @Override public Sound getHitSound() { return sound(hit); }
        @Override public Sound getFallSound() { return sound(fall); }
    }

    private static NamespacedKey key(String name) {
        return Objects.requireNonNull(NamespacedKey.fromString(name), name);
    }

    private static BlockFacts[] load() {
        List<Group> groups = new ArrayList<>();
        List<BlockFacts> properties = new ArrayList<>();
        List<BlockFacts> states = new ArrayList<>();
        try (var stream = BlockFacts.class.getResourceAsStream("/composter-block-facts.tsv")) {
            if (stream == null) throw new IllegalStateException("Missing composter-block-facts.tsv");
            var reader = new BufferedReader(new InputStreamReader(stream, StandardCharsets.UTF_8));
            for (String row; (row = reader.readLine()) != null; ) {
                if (row.startsWith("#")) continue;
                String[] f = row.split("\t");
                switch (f[0]) {
                    case "S" -> groups.add(new Group(Float.parseFloat(f[1]), Float.parseFloat(f[2]),
                            key(f[3]), key(f[4]), key(f[5]), key(f[6]), key(f[7])));
                    case "P" -> properties.add(new BlockFacts(groups.get(Integer.parseInt(f[1])),
                            Color.fromRGB(Integer.parseInt(f[2])), f[3].equals("1"), Integer.parseInt(f[4])));
                    case "B" -> {
                        BlockIds.Kind kind = BlockIds.kind(f[1]);
                        if (kind == null || kind.first() != states.size() || kind.first() != Integer.parseInt(f[2]))
                            throw new IllegalStateException("Mismatched state table at " + f[1]);
                        BlockFacts value = null;
                        for (int i = 3; i < f.length; i++) {
                            int split = f[i].indexOf(':');
                            int start = Integer.parseInt(f[i], 0, split, 10);
                            // The first run starts at the block's first id. Subsequent
                            // runs strictly advance, without crossing into the next block.
                            if (start > kind.last() || (i == 3 ? start != kind.first() : start <= states.size()))
                                throw new IllegalStateException("Invalid state run at " + f[i]);
                            while (states.size() < start) states.add(value);
                            value = properties.get(Integer.parseInt(f[i], split + 1, f[i].length(), 10));
                        }
                        Objects.requireNonNull(value, f[1]);
                        while (states.size() <= kind.last()) states.add(value);
                    }
                    default -> throw new IllegalStateException("Invalid block facts row: " + row);
                }
            }
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
        if (BlockIds.kindOf(states.size()) != null) throw new IllegalStateException("Incomplete state table");
        return states.toArray(BlockFacts[]::new);
    }
}
