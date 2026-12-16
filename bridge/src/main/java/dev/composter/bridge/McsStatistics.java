package dev.composter.bridge;

import java.util.HashMap;
import java.util.Map;
import java.util.UUID;

import org.bukkit.Material;
import org.bukkit.Statistic;
import org.bukkit.entity.EntityType;

/**
 * Per-player statistic counters. An online player's statistics are the core's ({@code ServerStatsCounter}: they are
 * saved with the player, shown on the client's statistics screen and followed by scoreboard objectives); the
 * counters of an offline player are written to its players/stats/<uuid>.json (what is not modelled stays in memory). The argument rules are those of the
 * Bukkit implementation.
 */
final class McsStatistics {
    private final Map<UUID, Map<String, Integer>> values = new HashMap<>();
    private final McsServer server;

    McsStatistics(McsServer server) {
        this.server = server;
    }

    /** The core's {type, key} of the statistic and qualifier, or null when the player is not online or the statistic has no core name. */
    private String[] online(UUID player, Statistic s, String q) {
        if (server.getPlayer(player) == null) return null;
        return key(s, q);
    }

    private java.nio.file.Path statsPath(UUID player, boolean legacy) {
        return server.getWorldContainer().toPath().resolve(server.getWorlds().get(0).getName())
                .resolve(legacy ? "stats" : "players/stats").resolve(player + ".json");
    }

    // Same narrow exception as AnvilStateStorage: the 26.3 DataFixer registers no
    // newer schema after 5016. No coercion of quoted numbers or fractional values.
    private static boolean compatibleVersion(com.google.gson.JsonElement version) {
        if (version == null) return true; // unversioned legacy MCS document
        int v = Integer.parseInt(version.toString());
        return v == McsUnsafe.DATA_VERSION || (McsUnsafe.DATA_VERSION == 5023 && v >= 5016 && v <= 5022);
    }

    /** Only fall back when absent. A damaged canonical file must not be replaced by stale legacy data. */
    private com.google.gson.JsonObject readStats(UUID player) throws java.io.IOException {
        java.nio.file.Path file = statsPath(player, false);
        if (java.nio.file.Files.notExists(file)) file = statsPath(player, true);
        com.google.gson.JsonObject root;
        if (java.nio.file.Files.notExists(file)) {
            root = new com.google.gson.JsonObject();
            root.add("stats", new com.google.gson.JsonObject());
        } else {
            try (var json = new com.google.gson.stream.JsonReader(java.nio.file.Files.newBufferedReader(file))) {
                json.setStrictness(com.google.gson.Strictness.STRICT);
                root = com.google.gson.JsonParser.parseReader(json).getAsJsonObject();
                if (json.peek() != com.google.gson.stream.JsonToken.END_DOCUMENT) {
                    throw new java.io.IOException("Trailing data in statistics document");
                }
            }
            if (!root.has("stats") || !root.get("stats").isJsonObject()
                    || !compatibleVersion(root.get("DataVersion"))) {
                throw new java.io.IOException("Invalid or unsupported statistics document");
            }
            for (var group : root.getAsJsonObject("stats").entrySet()) {
                for (var entry : group.getValue().getAsJsonObject().entrySet()) {
                    Integer.parseInt(entry.getValue().toString());
                }
            }
        }
        root.addProperty("DataVersion", McsUnsafe.DATA_VERSION);
        return root;
    }

    private int stored(UUID player, Statistic s, String q) {
        String[] core = key(s, q);
        if (core == null) return 0;
        try {
            var stats = readStats(player).getAsJsonObject("stats");
            var kind = stats.getAsJsonObject(full(core[0]));
            if (kind == null) return 0;
            var v = kind.get(full(core[1]));
            return v == null ? 0 : v.getAsInt();
        } catch (java.io.IOException | RuntimeException e) {
            return 0;
        }
    }

    private static String full(String key) {
        return key.indexOf(58) >= 0 ? key : "minecraft:" + key;
    }

    private String[] key(Statistic s, String q) {
        Material m = null;
        EntityType e = null;
        if (!q.isEmpty()) {
            if (s.getType() == Statistic.Type.ENTITY) e = EntityType.valueOf(q);
            else m = Material.valueOf(q);
        }
        return StatMap.core(s, m, e);
    }

    private static void untyped(Statistic s) {
        if (s == null) throw new IllegalArgumentException("Statistic cannot be null");
        if (s.getType() != Statistic.Type.UNTYPED) throw new IllegalArgumentException("Must supply additional parameter for this statistic");
    }

    private static String qualifier(Statistic s, Material m) {
        if (s == null) throw new IllegalArgumentException("Statistic cannot be null");
        if (m == null) throw new IllegalArgumentException("Material cannot be null");
        if (s.getType() != Statistic.Type.ITEM && s.getType() != Statistic.Type.BLOCK) {
            throw new IllegalArgumentException("This statistic does not take a Material parameter");
        }
        boolean valid = s.getType() == Statistic.Type.BLOCK ? m.isBlock() : m.isItem();
        if (!valid) throw new IllegalArgumentException("Invalid material for this statistic: " + m);
        return m.name();
    }

    private static String qualifier(Statistic s, EntityType e) {
        if (s == null) throw new IllegalArgumentException("Statistic cannot be null");
        if (e == null) throw new IllegalArgumentException("EntityType cannot be null");
        if (s.getType() != Statistic.Type.ENTITY) throw new IllegalArgumentException("This statistic does not take an EntityType parameter");
        if (e == EntityType.UNKNOWN) throw new IllegalArgumentException("Invalid entity type: " + e);
        return e.name();
    }

    private synchronized int get(UUID player, Statistic s, String q) {
        String[] core = online(player, s, q);
        if (core != null) {
            int v = server.core().playerStatistic(player, core[0], core[1]);
            if (v >= 0) return v;
            // a statistic the core does not count: the bridge keeps the value a plugin set, like for an offline player
        }
        Integer set = values.getOrDefault(player, Map.of()).get(s.name() + ":" + q);
        return set != null ? set : stored(player, s, q);
    }

    private synchronized void put(UUID player, Statistic s, String q, int value) {
        if (value < 0) throw new IllegalArgumentException("Value must be greater than or equal to 0");
        String[] core = online(player, s, q);
        if (core != null && server.core().setPlayerStatistic(player, core[0], core[1], value)) return;
        if (writeStored(player, s, q, value)) {
            Map<String, Integer> m = values.get(player);
            if (m != null) m.remove(s.name() + ":" + q);
            return;
        }
        Map<String, Integer> m = values.computeIfAbsent(player, k -> new HashMap<>());
        if (value == 0) m.remove(s.name() + ":" + q);
        else m.put(s.name() + ":" + q, value);
    }

    /**
     * Writes the count of a player that is not online into {@code players/stats/<uuid>.json} (the other entries and fields of the
     * file stay), through a temporary file so a reader never sees half of it. False when the statistic is not modelled
     * or the file cannot be written (the value then stays in memory).
     */
    private boolean writeStored(UUID player, Statistic s, String q, int value) {
        String[] core;
        try {
            core = key(s, q);
        } catch (UnsupportedOperationException e) {
            return false;
        }
        if (core == null) return false;
        var file = statsPath(player, false);
        var dir = file.getParent();
        try {
            var root = readStats(player);
            var stats = root.getAsJsonObject("stats");
            String kindKey = full(core[0]);
            String statKey = full(core[1]);
            com.google.gson.JsonObject kind = stats.has(kindKey) && stats.get(kindKey).isJsonObject() ? stats.getAsJsonObject(kindKey) : new com.google.gson.JsonObject();
            if (value == 0) kind.remove(statKey);
            else kind.addProperty(statKey, value);
            if (kind.size() == 0) stats.remove(kindKey);
            else stats.add(kindKey, kind);
            java.nio.file.Files.createDirectories(dir);
            java.nio.file.Path tmp = java.nio.file.Files.createTempFile(dir, player + "-", ".tmp");
            java.nio.file.Files.writeString(tmp, root.toString());
            java.nio.file.Files.move(tmp, file, java.nio.file.StandardCopyOption.REPLACE_EXISTING, java.nio.file.StandardCopyOption.ATOMIC_MOVE);
            return true;
        } catch (java.io.IOException | RuntimeException e) {
            return false;
        }
    }

    private static int amount(int amount) {
        if (amount <= 0) throw new IllegalArgumentException("Amount must be greater than 0");
        return amount;
    }

    int get(UUID p, Statistic s) { untyped(s); return get(p, s, ""); }
    int get(UUID p, Statistic s, Material m) { return get(p, s, qualifier(s, m)); }
    int get(UUID p, Statistic s, EntityType e) { return get(p, s, qualifier(s, e)); }

    void set(UUID p, Statistic s, int v) { untyped(s); put(p, s, "", v); }
    void set(UUID p, Statistic s, Material m, int v) { put(p, s, qualifier(s, m), v); }
    void set(UUID p, Statistic s, EntityType e, int v) { put(p, s, qualifier(s, e), v); }

    void add(UUID p, Statistic s, int by) { untyped(s); put(p, s, "", get(p, s, "") + amount(by)); }
    void add(UUID p, Statistic s, Material m, int by) { String q = qualifier(s, m); put(p, s, q, get(p, s, q) + amount(by)); }
    void add(UUID p, Statistic s, EntityType e, int by) { String q = qualifier(s, e); put(p, s, q, get(p, s, q) + amount(by)); }

    void sub(UUID p, Statistic s, int by) { untyped(s); put(p, s, "", get(p, s, "") - amount(by)); }
    void sub(UUID p, Statistic s, Material m, int by) { String q = qualifier(s, m); put(p, s, q, get(p, s, q) - amount(by)); }
    void sub(UUID p, Statistic s, EntityType e, int by) { String q = qualifier(s, e); put(p, s, q, get(p, s, q) - amount(by)); }
}
