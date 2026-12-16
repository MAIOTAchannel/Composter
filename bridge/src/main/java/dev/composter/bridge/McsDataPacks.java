package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;

import org.bukkit.FeatureFlag;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.World;
import org.bukkit.block.BlockType;
import org.bukkit.entity.EntityType;
import org.bukkit.inventory.ItemType;
import org.bukkit.packs.DataPack;
import org.bukkit.packs.DataPackFormat;
import org.bukkit.packs.DataPackManager;

/**
 * {@code Server.getDataPackManager()}: the packs the core really loaded (the built-in {@code vanilla} pack and the
 * folders of the world's {@code datapacks} directory), read through the core's {@code datapacks} op.
 */
final class McsDataPackManager implements DataPackManager {
    private static final char SEP = '\u001f';

    private final McsServer server;

    McsDataPackManager(McsServer server) {
        this.server = server;
    }

    private List<DataPack> all() {
        String[] lines = server.core().call("datapacks");
        List<DataPack> out = new ArrayList<>();
        if (lines == null) return out;
        for (String line : lines) {
            String[] f = line.split(String.valueOf(SEP), -1);
            if (f.length < 12) continue;
            out.add(new McsDataPack(f));
        }
        return out;
    }

    @Override
    public Collection<DataPack> getDataPacks() {
        return Collections.unmodifiableList(all());
    }

    @Override
    public DataPack getDataPack(NamespacedKey key) {
        if (key == null) throw new IllegalArgumentException("key cannot be null");
        for (DataPack pack : all()) {
            if (pack.getKey().equals(key)) return pack;
        }
        return null;
    }

    @Override
    public Collection<DataPack> getEnabledDataPacks(World world) {
        if (world == null) throw new IllegalArgumentException("world cannot be null");
        List<DataPack> out = new ArrayList<>();
        for (DataPack pack : all()) if (pack.isEnabled()) out.add(pack);
        return Collections.unmodifiableList(out);
    }

    @Override
    public Collection<DataPack> getDisabledDataPacks(World world) {
        if (world == null) throw new IllegalArgumentException("world cannot be null");
        List<DataPack> out = new ArrayList<>();
        for (DataPack pack : all()) if (!pack.isEnabled()) out.add(pack);
        return Collections.unmodifiableList(out);
    }

    // No block, item or entity of the game needs a feature flag other than vanilla's: the experimental
    // flags (trade_rebalance, redstone_experiments, minecart_improvements) gate no type, so every type is enabled.

    @Override
    public boolean isEnabledByFeature(Material material, World world) {
        if (material == null) throw new IllegalArgumentException("material cannot be null");
        if (world == null) throw new IllegalArgumentException("world cannot be null");
        if (material.isLegacy()) throw new IllegalArgumentException("Cannot check legacy material " + material);
        return true;
    }

    @Override
    public boolean isEnabledByFeature(ItemType itemType, World world) {
        if (itemType == null) throw new IllegalArgumentException("itemType cannot be null");
        if (world == null) throw new IllegalArgumentException("world cannot be null");
        return true;
    }

    @Override
    public boolean isEnabledByFeature(BlockType blockType, World world) {
        if (blockType == null) throw new IllegalArgumentException("blockType cannot be null");
        if (world == null) throw new IllegalArgumentException("world cannot be null");
        return true;
    }

    @Override
    public boolean isEnabledByFeature(EntityType entityType, World world) {
        if (entityType == null) throw new IllegalArgumentException("entityType cannot be null");
        if (world == null) throw new IllegalArgumentException("world cannot be null");
        if (entityType == EntityType.UNKNOWN) throw new IllegalArgumentException("EntityType.UNKNOWN has no feature flags");
        return true;
    }

    /** One pack, from a {@code datapacks} line. Like CraftDataPack its answers are snapshots. */
    static final class McsDataPack implements DataPack {
        private final String id;
        private final boolean enabled;
        private final boolean required;
        private final Source source;
        private final String title;
        private final String description;
        private final McsFormat min;
        private final McsFormat max;
        private final Compatibility compatibility;
        private final Set<FeatureFlag> features;

        McsDataPack(String[] f) {
            this.id = f[0];
            this.enabled = "1".equals(f[1]);
            this.required = "1".equals(f[2]);
            this.source = "built_in".equals(f[3]) ? Source.BUILT_IN : "feature".equals(f[3]) ? Source.FEATURE
                    : "server".equals(f[3]) ? Source.SERVER : "default".equals(f[3]) ? Source.DEFAULT : Source.WORLD;
            this.title = f[4];
            this.description = f[5];
            this.min = new McsFormat(parse(f[6]), parse(f[7]));
            this.max = new McsFormat(parse(f[8]), parse(f[9]));
            this.compatibility = switch (f[10]) {
                case "new" -> Compatibility.NEW;
                case "old" -> Compatibility.OLD;
                case "compatible" -> Compatibility.COMPATIBLE;
                default -> Compatibility.UNKNOWN;
            };
            Set<FeatureFlag> flags = new LinkedHashSet<>();
            for (String name : f[11].split(",")) {
                if (name.isEmpty()) continue;
                NamespacedKey key = NamespacedKey.fromString(name);
                FeatureFlag flag = key == null ? null : org.bukkit.Bukkit.getUnsafe().getFeatureFlag(key);
                if (flag != null) flags.add(flag);
            }
            if (source == Source.BUILT_IN && flags.isEmpty()) {
                FeatureFlag vanilla = org.bukkit.Bukkit.getUnsafe().getFeatureFlag(NamespacedKey.minecraft("vanilla"));
                if (vanilla != null) flags.add(vanilla);
            }
            this.features = Collections.unmodifiableSet(flags);
        }

        private static int parse(String s) {
            try {
                return Integer.parseInt(s);
            } catch (NumberFormatException e) {
                return 0;
            }
        }

        @Override
        public NamespacedKey getKey() {
            NamespacedKey key = NamespacedKey.fromString(id);
            if (key != null) return key;
            StringBuilder path = new StringBuilder();
            for (char c : id.toLowerCase(Locale.ROOT).toCharArray()) {
                boolean ok = c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '_' || c == '-' || c == '.' || c == '/';
                path.append(ok ? c : '_');
            }
            return NamespacedKey.minecraft(path.toString());
        }

        @Override public String getTitle() { return title; }
        @Override public String getDescription() { return description; }
        @Override public int getPackFormat() { return min.getMajor(); }
        @Override public int getMinSupportedPackFormat() { return min.getMajor(); }
        @Override public int getMaxSupportedPackFormat() { return max.getMajor(); }
        @Override public DataPackFormat getMinSupportedFormat() { return min; }
        @Override public DataPackFormat getMaxSupportedFormat() { return max; }
        @Override public boolean isEnabled() { return enabled; }
        @Override public boolean isRequired() { return required; }
        @Override public Compatibility getCompatibility() { return compatibility; }
        @Override public Set<FeatureFlag> getRequestedFeatures() { return features; }
        @Override public Source getSource() { return source; }

        @Override
        public boolean equals(Object o) {
            return o instanceof McsDataPack p && p.id.equals(id);
        }

        @Override public int hashCode() { return id.hashCode(); }

        @Override
        public String toString() {
            return "McsDataPack{key=" + getKey() + ",title=" + title + ",enabled=" + enabled + ",source=" + source + "}";
        }
    }

    /** {@code major.minor}, ordered like vanilla's {@code PackFormat}. */
    record McsFormat(int major, int minor) implements DataPackFormat {
        @Override public int getMajor() { return major; }
        @Override public int getMinor() { return minor; }

        @Override
        public int compareTo(DataPackFormat other) {
            int c = Integer.compare(major, other.getMajor());
            return c != 0 ? c : Integer.compare(minor, other.getMinor());
        }
    }
}
