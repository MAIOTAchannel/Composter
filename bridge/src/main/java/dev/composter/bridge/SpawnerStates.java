package dev.composter.bridge;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;

import org.bukkit.Location;
import org.bukkit.NamespacedKey;
import org.bukkit.block.spawner.SpawnRule;
import org.bukkit.block.spawner.SpawnerEntry;
import org.bukkit.entity.EntitySnapshot;
import org.bukkit.Registry;
import org.bukkit.block.BlockState;
import org.bukkit.block.CreatureSpawner;
import org.bukkit.entity.EntityType;

/**
 * The block state of a spawner: a snapshot of the spawner block entity's settings that {@code update()} writes back
 * to the core. What the core does not hold (spawn potentials, spawn rules) throws.
 */
final class SpawnerStates {
    private static final String[] KEYS = {"delay", "min_delay", "max_delay", "count", "max_nearby", "player_range", "spawn_range"};

    private SpawnerStates() {}

    static BlockState wrap(McsServer server, McsBlock block, McsBlockState base) {
        String[] r = server.core().call("spawner_get", Integer.toString(block.getX()), Integer.toString(block.getY()),
                Integer.toString(block.getZ()));
        if (r == null || r.length < 8) return base;
        int[] v = new int[KEYS.length];
        for (int i = 0; i < v.length; i++) v[i] = Integer.parseInt(r[i]);
        int[] orig = v.clone();
        String[] entity = {r[7]};
        String[] origEntity = {r[7]};
        String[] lines = server.core().call("spawner_potentials", Integer.toString(block.getX()), Integer.toString(block.getY()),
                Integer.toString(block.getZ()));
        java.util.List<SpawnerEntry> potentials = new java.util.ArrayList<>();
        if (lines != null) for (String line : lines) {
            SpawnerEntry entry = parse(line, block);
            if (entry != null) potentials.add(entry);
        }
        boolean[] potentialsDirty = {false};
        Object impl = new Object() {
            @SuppressWarnings("unused") public EntityType getSpawnedType() {
                return Registry.ENTITY_TYPE.get(NamespacedKey.fromString(entity[0]));
            }
            @SuppressWarnings("unused") public void setSpawnedType(EntityType t) {
                if (t == null || t == EntityType.UNKNOWN || t.getKey() == null)
                    throw new IllegalArgumentException("Spawner type must be a spawnable entity");
                entity[0] = t.getKey().toString();
                potentials.clear();
                potentials.add(new SpawnerEntry(McsEntitySnapshot.ofType(t, new Location(null, 0, 0, 0)), 1, null));
            }
            @SuppressWarnings("unused") public EntitySnapshot getSpawnedEntity() {
                EntityType t = getSpawnedType();
                return t == null ? null : McsEntitySnapshot.ofType(t, new Location(null, block.getX() + 0.5, block.getY(), block.getZ() + 0.5));
            }
            @SuppressWarnings("unused") public void setSpawnedEntity(EntitySnapshot snapshot) {
                if (snapshot == null) throw new IllegalArgumentException("Snapshot cannot be null");
                setSpawnedType(snapshot.getEntityType());
                potentials.clear();
                potentials.add(new SpawnerEntry(snapshot, 1, null));
            }
            @SuppressWarnings("unused") public void setSpawnedEntity(SpawnerEntry entry) {
                if (entry == null) throw new IllegalArgumentException("Entry cannot be null");
                setSpawnedType(entry.getSnapshot().getEntityType());
                potentials.clear();
                potentials.add(entry);
                potentialsDirty[0] = true;
            }
            @SuppressWarnings("unused") public void addPotentialSpawn(EntitySnapshot snapshot, int weight, SpawnRule rule) {
                addPotentialSpawn(new SpawnerEntry(snapshot, weight, rule));
            }
            @SuppressWarnings("unused") public void addPotentialSpawn(SpawnerEntry entry) {
                if (entry == null) throw new IllegalArgumentException("Entry cannot be null");
                if (entry.getSpawnWeight() < 1) throw new IllegalArgumentException("Spawn weight must be at least 1");
                potentials.add(entry);
                potentialsDirty[0] = true;
            }
            @SuppressWarnings("unused") public void setPotentialSpawns(java.util.Collection<SpawnerEntry> entries) {
                if (entries == null) throw new IllegalArgumentException("Entries cannot be null");
                potentials.clear();
                potentials.addAll(entries);
                potentialsDirty[0] = true;
            }
            @SuppressWarnings("unused") public java.util.List<SpawnerEntry> getPotentialSpawns() {
                return new java.util.ArrayList<>(potentials);
            }
            private McsPdc pdc;
            @SuppressWarnings("unused") public org.bukkit.persistence.PersistentDataContainer getPersistentDataContainer() {
                if (pdc == null) pdc = TilePdc.snapshot(server, block);
                return pdc;
            }
            /** The legacy name of the spawned type (CraftBukkit: the entity type's name, null when there is none). */
            @SuppressWarnings("unused") public String getCreatureTypeName() {
                EntityType t = getSpawnedType();
                return t == null ? null : t.getName();
            }
            @SuppressWarnings("unused") public void setCreatureTypeByName(String name) {
                EntityType t = name == null ? null : name.indexOf(':') >= 0
                        ? Registry.ENTITY_TYPE.get(NamespacedKey.fromString(name.toLowerCase(java.util.Locale.ROOT)))
                        : EntityType.fromName(name);
                if (t == null || t == EntityType.UNKNOWN || !t.isSpawnable()) return; // CraftBukkit ignores names it cannot spawn
                setSpawnedType(t);
            }
            @SuppressWarnings("unused") public int getDelay() { return v[0]; }
            @SuppressWarnings("unused") public void setDelay(int d) { v[0] = d; }
            @SuppressWarnings("unused") public int getMinSpawnDelay() { return v[1]; }
            @SuppressWarnings("unused") public void setMinSpawnDelay(int d) {
                if (d > v[2]) throw new IllegalArgumentException("Minimum Spawn Delay must be less than or equal to Maximum Spawn Delay");
                v[1] = d;
            }
            @SuppressWarnings("unused") public int getMaxSpawnDelay() { return v[2]; }
            @SuppressWarnings("unused") public void setMaxSpawnDelay(int d) {
                if (d <= 0) throw new IllegalArgumentException("Maximum Spawn Delay must be greater than 0.");
                if (d < v[1]) throw new IllegalArgumentException("Maximum Spawn Delay must be greater than or equal to Minimum Spawn Delay");
                v[2] = d;
            }
            @SuppressWarnings("unused") public int getSpawnCount() { return v[3]; }
            @SuppressWarnings("unused") public void setSpawnCount(int d) { v[3] = d; }
            @SuppressWarnings("unused") public int getMaxNearbyEntities() { return v[4]; }
            @SuppressWarnings("unused") public void setMaxNearbyEntities(int d) { v[4] = d; }
            @SuppressWarnings("unused") public int getRequiredPlayerRange() { return v[5]; }
            @SuppressWarnings("unused") public void setRequiredPlayerRange(int d) { v[5] = d; }
            @SuppressWarnings("unused") public int getSpawnRange() { return v[6]; }
            @SuppressWarnings("unused") public void setSpawnRange(int d) { v[6] = d; }
            @SuppressWarnings("unused") public boolean update(boolean force, boolean applyPhysics) {
                for (int i = 0; i < v.length; i++) {
                    if (v[i] != orig[i]) {
                        server.core().call("spawner_set", Integer.toString(block.getX()), Integer.toString(block.getY()),
                                Integer.toString(block.getZ()), KEYS[i], Integer.toString(v[i]));
                        orig[i] = v[i];
                    }
                }
                if (!entity[0].equals(origEntity[0])) {
                    server.core().call("spawner_set", Integer.toString(block.getX()), Integer.toString(block.getY()),
                            Integer.toString(block.getZ()), "entity", entity[0]);
                    origEntity[0] = entity[0];
                }
                if (potentialsDirty[0]) {
                    String[] a = new String[3 + potentials.size()];
                    a[0] = Integer.toString(block.getX());
                    a[1] = Integer.toString(block.getY());
                    a[2] = Integer.toString(block.getZ());
                    for (int i = 0; i < potentials.size(); i++) a[3 + i] = format(potentials.get(i));
                    if (server.core().call("set_spawner_potentials", a) == null) {
                        throw new IllegalArgumentException("The spawner cannot take these potential spawns");
                    }
                    potentialsDirty[0] = false;
                }
                if (pdc != null) TilePdc.commit(server, block, pdc);
                return true;
            }
            @SuppressWarnings("unused") public boolean update(boolean force) { return update(force, true); }
            @SuppressWarnings("unused") public boolean update() { return update(false, true); }
        };
        return (BlockState) Proxy.newProxyInstance(SpawnerStates.class.getClassLoader(), new Class<?>[] {CreatureSpawner.class}, (p, m, a) -> {
            switch (m.getName()) {
                case "equals" -> { return p == a[0]; }
                case "hashCode" -> { return System.identityHashCode(p); }
                case "toString" -> { return "McsSpawnerState{" + block + "}"; }
                case "setSpawnedType", "setSpawnedEntity", "setPotentialSpawns", "addPotentialSpawn" -> {
                    // Bukkit throws for a null type and for one that cannot be spawned
                    return invoke(impl, m, a);
                }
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

    private static SpawnerEntry parse(String line, McsBlock block) {
        String[] f = line.split(";");
        if (f.length != 6) return null;
        EntityType type = Registry.ENTITY_TYPE.get(NamespacedKey.fromString(f[1]));
        if (type == null) return null;
        int b0 = Integer.parseInt(f[2]), b1 = Integer.parseInt(f[3]), s0 = Integer.parseInt(f[4]), s1 = Integer.parseInt(f[5]);
        SpawnRule rule = b0 < 0 && s0 < 0 ? null : new SpawnRule(b0 < 0 ? 0 : b0, b0 < 0 ? 15 : b1, s0 < 0 ? 0 : s0, s0 < 0 ? 15 : s1);
        return new SpawnerEntry(McsEntitySnapshot.ofType(type, new Location(null, block.getX() + 0.5, block.getY(), block.getZ() + 0.5)),
                Integer.parseInt(f[0]), rule);
    }

    private static String format(SpawnerEntry e) {
        SpawnRule r = e.getSpawnRule();
        return e.getSpawnWeight() + ";" + e.getSnapshot().getEntityType().getKey() + ";"
                + (r == null ? "-1;-1;-1;-1" : r.getMinBlockLight() + ";" + r.getMaxBlockLight() + ";" + r.getMinSkyLight() + ";" + r.getMaxSkyLight());
    }

    private static Object invoke(Object impl, Method m, Object[] a) throws Throwable {
        try {
            Method t = impl.getClass().getMethod(m.getName(), m.getParameterTypes());
            t.setAccessible(true);
            return t.invoke(impl, a);
        } catch (InvocationTargetException e) {
            throw e.getCause();
        }
    }
}