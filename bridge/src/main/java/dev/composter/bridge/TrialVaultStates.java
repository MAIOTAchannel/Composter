package dev.composter.bridge;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;

import org.bukkit.NamespacedKey;
import org.bukkit.block.BlockState;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;
import org.bukkit.inventory.ItemStack;
import org.bukkit.loot.LootTable;

/**
 * The block states of trial spawners and vaults: snapshots of the block entity settings that {@code update()}
 * writes back to the core. The per-spawner configurations ({@code getNormalConfiguration}) are the core's
 * configuration compounds (spawn counts, spawn range, rewards), written back by {@code update()}.
 */
final class TrialVaultStates {
    private TrialVaultStates() {}

    private static String[] pos(McsBlock b, String... more) {
        String[] a = new String[3 + more.length];
        a[0] = Integer.toString(b.getX());
        a[1] = Integer.toString(b.getY());
        a[2] = Integer.toString(b.getZ());
        System.arraycopy(more, 0, a, 3, more.length);
        return a;
    }

    private static Object proxy(Class<?> type, Object impl, BlockState base, String name) {
        return Proxy.newProxyInstance(TrialVaultStates.class.getClassLoader(), new Class<?>[] {type}, (p, m, a) -> {
            switch (m.getName()) {
                case "equals" -> { return p == a[0]; }
                case "hashCode" -> { return System.identityHashCode(p); }
                case "toString" -> { return name; }
                default -> { }
            }
            for (Object target : new Object[] {impl, base}) {
                try {
                    Method t = target.getClass().getMethod(m.getName(), m.getParameterTypes());
                    t.setAccessible(true);
                    return t.invoke(target, a);
                } catch (NoSuchMethodException e) {
                    // try the next delegate
                } catch (InvocationTargetException e) {
                    throw e.getCause();
                }
            }
            return Unhandled.call(p, m, a);
        });
    }

    /**
     * One of the two configurations of a trial spawner: the cooldown, range, ominous flag and tracked mobs are the
     * spawner's own; the spawn counts, the spawn range and the possible rewards are the values of the core's
     * configuration compound ({@code cfg}, read with {@code trial_config} and written back by {@code update()}), and
     * only the spawn entries are bridge-local state of the snapshot. Without a core configuration ({@code cfg} null)
     * everything is local.
     */
    private static org.bukkit.spawner.TrialSpawnerConfiguration configuration(McsServer server, Object owner, Map<String, Object> cfg) {
        Map<String, Object> beans = new LinkedHashMap<>();
        return (org.bukkit.spawner.TrialSpawnerConfiguration) Proxy.newProxyInstance(TrialVaultStates.class.getClassLoader(),
                new Class<?>[] {org.bukkit.spawner.TrialSpawnerConfiguration.class}, (p, m, a) -> {
                    switch (m.getName()) {
                        case "equals" -> { return p == a[0]; }
                        case "hashCode" -> { return System.identityHashCode(p); }
                        case "toString" -> { return "TrialSpawnerConfiguration"; }
                        default -> { }
                    }
                    if (cfg != null) {
                        Object r = coreValue(server, cfg, m, a == null ? new Object[0] : a);
                        if (r != EntityBeans.NONE) return r;
                    }
                    try {
                        Method t = owner.getClass().getMethod(m.getName(), m.getParameterTypes());
                        t.setAccessible(true);
                        return t.invoke(owner, a);
                    } catch (NoSuchMethodException e) {
                        // not the spawner's own value
                    } catch (InvocationTargetException e) {
                        throw e.getCause();
                    }
                    Object r = EntityBeans.handleBeans(m, beans, a == null ? new Object[0] : a);
                    return r == EntityBeans.NONE ? Unhandled.call(p, m, a) : r;
                });
    }

    private static final Map<String, String> CONFIG_FLOATS = Map.of(
            "BaseSpawnsBeforeCooldown", "total_mobs",
            "BaseSimultaneousEntities", "simultaneous_mobs",
            "AdditionalSpawnsBeforeCooldown", "total_mobs_added_per_player",
            "AdditionalSimultaneousEntities", "simultaneous_mobs_added_per_player");

    /** The configuration accessors the core's compound backs ({@code NONE} for any other method). */
    @SuppressWarnings("unchecked")
    private static Object coreValue(McsServer server, Map<String, Object> cfg, Method m, Object[] a) {
        String n = m.getName();
        String stem = n.startsWith("get") || n.startsWith("set") ? n.substring(3) : "";
        String floatKey = CONFIG_FLOATS.get(stem);
        if (floatKey != null) {
            if (n.startsWith("get")) return ((Number) cfg.getOrDefault(floatKey, 0f)).floatValue();
            float v = (Float) a[0];
            if (v < 0) throw new IllegalArgumentException(stem + " cannot be negative");
            cfg.put(floatKey, v);
            return null;
        }
        if (stem.equals("SpawnRange") && m.getParameterCount() <= 1 && !n.startsWith("is")) {
            if (n.startsWith("get")) return ((Number) cfg.getOrDefault("spawn_range", 4)).intValue();
            int v = (Integer) a[0];
            if (v < 1 || v > 128) throw new IllegalArgumentException("Spawn range must be between 1 and 128");
            cfg.put("spawn_range", v);
            return null;
        }
        List<Object> loot = (List<Object>) cfg.computeIfAbsent("loot_tables_to_eject", k -> new ArrayList<>());
        switch (n) {
            case "getPossibleRewards" -> {
                Map<LootTable, Integer> out = new LinkedHashMap<>();
                for (Object o : loot) {
                    Map<String, Object> e = (Map<String, Object>) o;
                    LootTable t = table(server, (String) e.get("data"));
                    if (t != null) out.merge(t, ((Number) e.get("weight")).intValue(), Integer::sum);
                }
                return out;
            }
            case "addPossibleReward" -> {
                LootTable t = (LootTable) a[0];
                int w = (Integer) a[1];
                if (t == null) throw new IllegalArgumentException("Loot table cannot be null");
                if (w < 1) throw new IllegalArgumentException("Weight must be at least 1");
                loot.removeIf(o -> t.getKey().toString().equals(((Map<String, Object>) o).get("data")));
                loot.add(rewardEntry(t, w));
                return null;
            }
            case "removePossibleReward" -> {
                LootTable t = (LootTable) a[0];
                if (t != null) loot.removeIf(o -> t.getKey().toString().equals(((Map<String, Object>) o).get("data")));
                return null;
            }
            case "setPossibleRewards" -> {
                loot.clear();
                for (Map.Entry<LootTable, Integer> e : ((Map<LootTable, Integer>) a[0]).entrySet()) {
                    if (e.getValue() < 1) throw new IllegalArgumentException("Weight must be at least 1");
                    loot.add(rewardEntry(e.getKey(), e.getValue()));
                }
                return null;
            }
            default -> { return EntityBeans.NONE; }
        }
    }

    private static Map<String, Object> rewardEntry(LootTable t, int weight) {
        Map<String, Object> e = new LinkedHashMap<>();
        e.put("weight", weight);
        e.put("data", t.getKey().toString());
        return e;
    }

    /** The core's configuration compound of the spawner ({@code ominous} or normal), or null when it has none. */
    @SuppressWarnings("unchecked")
    private static Map<String, Object> loadConfig(McsServer server, McsBlock block, boolean ominous) {
        String[] r = server.core().call("trial_config", pos(block, ominous ? "1" : "0"));
        if (r == null || r.length == 0 || r[0].isEmpty()) return null;
        return (Map<String, Object>) Nbt.read(Nbt.fromHex(r[0])).get("v");
    }

    static BlockState trialSpawner(McsServer server, McsBlock block, McsBlockState base) {
        String[] r = server.core().call("trial_get", pos(block));
        if (r == null || r.length < 4) return base;
        int[] v = {Integer.parseInt(r[0]), Integer.parseInt(r[1])};
        int[] orig = v.clone();
        boolean[] ominous = {r[2].equals("1")};
        boolean origOminous = ominous[0];
        List<UUID> players = new ArrayList<>();
        List<UUID> mobs = new ArrayList<>();
        String[] tracked = server.core().call("trial_tracked", pos(block));
        if (tracked != null) for (String line : tracked) {
            (line.startsWith("p:") ? players : mobs).add(UUID.fromString(line.substring(2)));
        }
        @SuppressWarnings("unchecked")
        Map<String, Object>[] cfgs = new Map[] {loadConfig(server, block, false), loadConfig(server, block, true)};
        @SuppressWarnings("unchecked")
        Map<String, Object>[] origCfgs = new Map[] {cfgs[0] == null ? null : Nbt.copyMap(cfgs[0]), cfgs[1] == null ? null : Nbt.copyMap(cfgs[1])};
        List<UUID> origPlayers = new ArrayList<>(players);
        List<UUID> origMobs = new ArrayList<>(mobs);
        Object impl = new Object() {
            @SuppressWarnings("unused") public int getCooldownLength() { return v[0]; }
            @SuppressWarnings("unused") public void setCooldownLength(int n) { v[0] = n; }
            @SuppressWarnings("unused") public int getRequiredPlayerRange() { return v[1]; }
            @SuppressWarnings("unused") public void setRequiredPlayerRange(int n) { v[1] = n; }
            private org.bukkit.spawner.TrialSpawnerConfiguration normal;
            private org.bukkit.spawner.TrialSpawnerConfiguration ominousConfig;
            @SuppressWarnings("unused") public org.bukkit.spawner.TrialSpawnerConfiguration getNormalConfiguration() {
                if (normal == null) normal = configuration(server, this, cfgs[0]);
                return normal;
            }
            @SuppressWarnings("unused") public org.bukkit.spawner.TrialSpawnerConfiguration getOminousConfiguration() {
                if (ominousConfig == null) ominousConfig = configuration(server, this, cfgs[1]);
                return ominousConfig;
            }
            @SuppressWarnings("unused") public boolean isOminous() { return ominous[0]; }
            @SuppressWarnings("unused") public void setOminous(boolean o) { ominous[0] = o; }
            @SuppressWarnings("unused") public Collection<Player> getTrackedPlayers() {
                List<Player> out = new ArrayList<>();
                for (UUID id : players) {
                    Player p = server.getPlayer(id);
                    if (p != null) out.add(p);
                }
                return out;
            }
            @SuppressWarnings("unused") public boolean isTrackingPlayer(Player p) { return players.contains(p.getUniqueId()); }
            @SuppressWarnings("unused") public void startTrackingPlayer(Player p) {
                if (p == null) throw new IllegalArgumentException("Player cannot be null");
                if (!players.contains(p.getUniqueId())) players.add(p.getUniqueId());
            }
            @SuppressWarnings("unused") public void stopTrackingPlayer(Player p) { players.remove(p.getUniqueId()); }
            @SuppressWarnings("unused") public Collection<Entity> getTrackedEntities() {
                List<Entity> out = new ArrayList<>();
                for (UUID id : mobs) {
                    Entity e = server.getEntity(id);
                    if (e != null) out.add(e);
                }
                return out;
            }
            @SuppressWarnings("unused") public boolean isTrackingEntity(Entity e) { return mobs.contains(e.getUniqueId()); }
            @SuppressWarnings("unused") public void startTrackingEntity(Entity e) {
                if (e == null) throw new IllegalArgumentException("Entity cannot be null");
                if (!mobs.contains(e.getUniqueId())) mobs.add(e.getUniqueId());
            }
            @SuppressWarnings("unused") public void stopTrackingEntity(Entity e) { mobs.remove(e.getUniqueId()); }
            @SuppressWarnings("unused") public boolean update(boolean force, boolean applyPhysics) {
                if (v[0] != orig[0]) server.core().call("trial_set", pos(block, "cooldown", Integer.toString(v[0])));
                if (v[1] != orig[1]) server.core().call("trial_set", pos(block, "range", Integer.toString(v[1])));
                for (int i = 0; i < 2; i++) {
                    if (cfgs[i] != null && !Nbt.same(cfgs[i], origCfgs[i])) {
                        server.core().call("trial_config_set", pos(block, i == 1 ? "1" : "0",
                                Nbt.toHex(Nbt.write(new LinkedHashMap<>(Map.of("v", cfgs[i]))))));
                        origCfgs[i] = Nbt.copyMap(cfgs[i]);
                    }
                }
                sync(server, block, "p", origPlayers, players);
                sync(server, block, "e", origMobs, mobs);
                if (ominous[0] != origOminous) server.core().call("trial_set", pos(block, "ominous", ominous[0] ? "1" : "0"));
                System.arraycopy(v, 0, orig, 0, 2);
                origPlayers.clear();
                origPlayers.addAll(players);
                origMobs.clear();
                origMobs.addAll(mobs);
                return true;
            }
            @SuppressWarnings("unused") public boolean update(boolean force) { return update(force, true); }
            @SuppressWarnings("unused") public boolean update() { return update(false, true); }
        };
        return (BlockState) proxy(org.bukkit.block.TrialSpawner.class, impl, base, "McsTrialSpawnerState{" + block + "}");
    }

    private static void sync(McsServer server, McsBlock block, String kind, List<UUID> before, List<UUID> now) {
        Set<UUID> all = new LinkedHashSet<>(before);
        all.addAll(now);
        for (UUID id : all) {
            boolean was = before.contains(id), is = now.contains(id);
            if (was != is) server.core().call("trial_track", pos(block, kind, id.toString(), is ? "1" : "0"));
        }
    }

    private static LootTable table(McsServer server, String key) {
        return key == null || key.isEmpty() ? null : McsExtras.McsLootTable.of(server, NamespacedKey.fromString(key));
    }

    static BlockState vault(McsServer server, McsBlock block, McsBlockState base) {
        String[] r = server.core().call("vault_get", pos(block));
        if (r == null || r.length < 4) return base;
        double[] range = {Double.parseDouble(r[0]), Double.parseDouble(r[1])};
        double[] orig = range.clone();
        String[] loot = {r[2], r[3]};
        String[] origLoot = loot.clone();
        var keyAnswer = server.core().callStacks("vault_key_get", List.of(), pos(block));
        Dto.Stack[] key = {keyAnswer == null || keyAnswer.stacks().isEmpty() ? null : keyAnswer.stacks().get(0)};
        Dto.Stack origKey = key[0];
        Set<UUID> rewarded = new LinkedHashSet<>();
        String[] who = server.core().call("vault_rewarded", pos(block));
        if (who != null) for (String id : who) rewarded.add(UUID.fromString(id));
        Object impl = new Object() {
            @SuppressWarnings("unused") public double getActivationRange() { return range[0]; }
            @SuppressWarnings("unused") public void setActivationRange(double d) {
                if (d < 0) throw new IllegalArgumentException("Activation range cannot be negative");
                if (d > range[1]) throw new IllegalArgumentException("Activation range cannot be greater than deactivation range");
                range[0] = d;
            }
            @SuppressWarnings("unused") public double getDeactivationRange() { return range[1]; }
            @SuppressWarnings("unused") public void setDeactivationRange(double d) {
                if (d < range[0]) throw new IllegalArgumentException("Deactivation range cannot be less than activation range");
                range[1] = d;
            }
            @SuppressWarnings("unused") public LootTable getLootTable() { return table(server, loot[0]); }
            @SuppressWarnings("unused") public void setLootTable(LootTable t) {
                if (t == null) throw new IllegalArgumentException("Loot table cannot be null");
                loot[0] = t.getKey().toString();
            }
            @SuppressWarnings("unused") public LootTable getDisplayLootTable() { return table(server, loot[1]); }
            @SuppressWarnings("unused") public void setDisplayLootTable(LootTable t) { loot[1] = t == null ? "" : t.getKey().toString(); }
            @SuppressWarnings("unused") public ItemStack getKeyItem() {
                return key[0] == null ? new ItemStack(org.bukkit.Material.AIR) : Items.fromDto(key[0]);
            }
            @SuppressWarnings("unused") public void setKeyItem(ItemStack item) {
                if (item == null) throw new IllegalArgumentException("Key item cannot be null");
                key[0] = item.getType().isAir() ? null : Items.toDto(item);
            }
            @SuppressWarnings("unused") public Set<UUID> getRewardedPlayers() { return java.util.Collections.unmodifiableSet(rewarded); }
            @SuppressWarnings("unused") public boolean update(boolean force, boolean applyPhysics) {
                if (range[0] != orig[0]) server.core().call("vault_set", pos(block, "activation", Double.toString(range[0])));
                if (range[1] != orig[1]) server.core().call("vault_set", pos(block, "deactivation", Double.toString(range[1])));
                if (!loot[0].equals(origLoot[0])) server.core().call("vault_set", pos(block, "loot", loot[0]));
                if (!loot[1].equals(origLoot[1])) server.core().call("vault_set", pos(block, "display", loot[1]));
                if (key[0] != origKey) {
                    server.core().callStacks("vault_key_set", key[0] == null ? List.of() : List.of(key[0]), pos(block));
                }
                System.arraycopy(range, 0, orig, 0, 2);
                System.arraycopy(loot, 0, origLoot, 0, 2);
                return true;
            }
            @SuppressWarnings("unused") public boolean update(boolean force) { return update(force, true); }
            @SuppressWarnings("unused") public boolean update() { return update(false, true); }
        };
        return (BlockState) proxy(org.bukkit.block.Vault.class, impl, base, "McsVaultState{" + block + "}");
    }
}
