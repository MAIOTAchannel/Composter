package dev.composter.bridge;

import java.lang.reflect.Method;
import java.util.Locale;

import org.bukkit.Bukkit;
import org.bukkit.TreeSpecies;
import org.bukkit.entity.Boat;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Wither;
import org.bukkit.util.Vector;

/**
 * The methods of the typed vehicle, wither and wither skull proxies that only the specific API interfaces declare:
 * boats ({@code Boat}, {@code ChestBoat}) and minecarts ({@code Minecart}, {@code StorageMinecart}, {@code HopperMinecart},
 * {@code PoweredMinecart}, {@code ExplosiveMinecart}, {@code CommandMinecart}, {@code SpawnerMinecart}), {@code Wither}
 * and {@code WitherSkull}. The values live in the core and are read and written through its {@code vehicle_*},
 * {@code wither_*} and {@code skull_*} operations. What the core has no state for (the boat tuning, loot tables and the
 * display block of a minecart ...) throws {@code UnsupportedOperationException} naming the method.
 */
final class VehicleApi {
    private VehicleApi() {}

    private static CoreBackend core() {
        return ((McsServer) Bukkit.getServer()).core();
    }

    private static String[] call(String op, String... args) {
        String[] r = core().call(op, args);
        if (r == null) throw new IllegalStateException("The core refused " + op + " " + String.join(" ", args));
        return r;
    }

    private static String id(Entity e) {
        return Integer.toString(e.getEntityId());
    }

    private static String get(Entity e, String key) {
        return call("vehicle_get", id(e), key)[0];
    }

    private static String[] getAll(Entity e, String key) {
        return call("vehicle_get", id(e), key);
    }

    private static void set(Entity e, String key, String... values) {
        String[] args = new String[2 + values.length];
        args[0] = id(e);
        args[1] = key;
        System.arraycopy(values, 0, args, 2, values.length);
        call("vehicle_set", args);
    }

    private static Vector vector(String[] v) {
        return new Vector(Double.parseDouble(v[0]), Double.parseDouble(v[1]), Double.parseDouble(v[2]));
    }

    private static String num(double d) {
        return Double.toString(d);
    }

    private static UnsupportedOperationException unsupported(Method m, String typeKey) {
        return new UnsupportedOperationException(m.getDeclaringClass().getSimpleName() + "#" + m.getName()
                + " is not implemented by Composter for " + typeKey);
    }

    /** The wood of a boat or raft entity key ({@code minecraft:dark_oak_chest_boat} is {@code dark_oak}). */
    private static String wood(String typeKey) {
        String n = typeKey.substring(typeKey.indexOf(':') + 1);
        for (String suffix : new String[] {"_chest_boat", "_chest_raft", "_boat", "_raft"}) {
            if (n.endsWith(suffix)) return n.substring(0, n.length() - suffix.length());
        }
        return n;
    }

    static Boat.Type boatType(String typeKey) {
        try {
            return Boat.Type.valueOf(wood(typeKey).toUpperCase(Locale.ROOT));
        } catch (IllegalArgumentException e) {
            return Boat.Type.OAK; // the API has no pale oak
        }
    }

    @SuppressWarnings("deprecation")
    private static TreeSpecies species(String typeKey) {
        return switch (wood(typeKey)) {
            case "spruce" -> TreeSpecies.REDWOOD;
            case "birch" -> TreeSpecies.BIRCH;
            case "jungle" -> TreeSpecies.JUNGLE;
            case "acacia" -> TreeSpecies.ACACIA;
            case "dark_oak" -> TreeSpecies.DARK_OAK;
            default -> TreeSpecies.GENERIC;
        };
    }

    static Object handle(Method m, Entity e, Entity self, Object[] a, String typeKey) {
        String name = m.getName();
        String owner = m.getDeclaringClass().getSimpleName();
        switch (owner) {
            case "Vehicle" -> {
                if (name.equals("getVelocity")) return e.getVelocity();
                if (name.equals("setVelocity")) { e.setVelocity((Vector) a[0]); return null; }
            }
            case "Boat" -> {
                switch (name) {
                    case "getBoatType" -> { return boatType(typeKey); }
                    case "getWoodType" -> { return species(typeKey); }
                    case "getStatus" -> { return Boat.Status.valueOf(get(e, "status")); }
                    default -> { }
                }
            }
            case "ChestBoat", "StorageMinecart", "InventoryHolder" -> {
                if (name.equals("getInventory")) return ((McsServer) Bukkit.getServer()).vehicleInventory(self, typeKey);
            }
            case "Minecart" -> {
                switch (name) {
                    case "getDamage" -> { return Double.parseDouble(get(e, "damage")); }
                    case "setDamage" -> {
                        double d = (Double) a[0];
                        set(e, "damage", num(d));
                        return null;
                    }
                    case "getMaxSpeed" -> { return Double.parseDouble(get(e, "max_speed")); }
                    case "setMaxSpeed" -> {
                        double d = (Double) a[0];
                        if (d < 0) throw new IllegalArgumentException("Speed must be non-negative");
                        set(e, "max_speed", num(d));
                        return null;
                    }
                    case "isSlowWhenEmpty" -> { return get(e, "slow_when_empty").equals("1"); }
                    case "setSlowWhenEmpty" -> { set(e, "slow_when_empty", (Boolean) a[0] ? "1" : "0"); return null; }
                    case "getFlyingVelocityMod" -> { return vector(getAll(e, "flying_mod")); }
                    case "setFlyingVelocityMod" -> { vec(e, "flying_mod", (Vector) a[0]); return null; }
                    case "getDerailedVelocityMod" -> { return vector(getAll(e, "derailed_mod")); }
                    case "setDerailedVelocityMod" -> { vec(e, "derailed_mod", (Vector) a[0]); return null; }
                    case "getPoweredRailAccelerationMultiplier" -> { return Double.parseDouble(get(e, "rail_accel")); }
                    case "setPoweredRailAccelerationMultiplier" -> { set(e, "rail_accel", num((Double) a[0])); return null; }
                    default -> { }
                }
            }
            case "PoweredMinecart" -> {
                if (name.equals("getFuel")) return Integer.parseInt(get(e, "fuel"));
                if (name.equals("setFuel")) {
                    int fuel = (Integer) a[0];
                    if (fuel < 0) throw new IllegalArgumentException("ticks cannot be negative");
                    set(e, "fuel", Integer.toString(fuel));
                    return null;
                }
            }
            case "HopperMinecart" -> {
                if (name.equals("getInventory")) return ((McsServer) Bukkit.getServer()).vehicleInventory(self, typeKey);
                if (name.equals("isEnabled")) return get(e, "enabled").equals("1");
                if (name.equals("setEnabled")) { set(e, "enabled", (Boolean) a[0] ? "1" : "0"); return null; }
            }
            case "ExplosiveMinecart" -> {
                switch (name) {
                    case "getFuseTicks" -> { return Integer.parseInt(get(e, "fuse")); }
                    case "setFuseTicks" -> { set(e, "fuse", Integer.toString((Integer) a[0])); return null; }
                    case "isIgnited" -> { return Integer.parseInt(get(e, "fuse")) > -1; }
                    case "ignite" -> { call("vehicle_ignite", id(e)); return null; }
                    case "getExplosionSpeedFactor" -> { return Float.parseFloat(get(e, "tnt_factor")); }
                    case "setExplosionSpeedFactor" -> { set(e, "tnt_factor", Float.toString((Float) a[0])); return null; }
                    case "explode" -> {
                        double speed;
                        if (a == null || a.length == 0) {
                            Vector v = e.getVelocity();
                            speed = v.getX() * v.getX() + v.getZ() * v.getZ();
                        } else {
                            speed = (Double) a[0];
                            if (speed < 0 || speed > 5) {
                                throw new IllegalArgumentException("Power must be in range [0, 5] (got " + speed + ")");
                            }
                        }
                        call("vehicle_explode", id(e), num(speed));
                        return null;
                    }
                    default -> { }
                }
            }
            case "Explosive" -> {
                if (typeKey.equals("minecraft:tnt_minecart")) {
                    switch (name) {
                        case "getYield" -> { return Float.parseFloat(get(e, "tnt_power")); }
                        case "setYield" -> { set(e, "tnt_power", Float.toString((Float) a[0])); return null; }
                        case "isIncendiary" -> { return false; }
                        case "setIsIncendiary" -> { return null; }
                        default -> { }
                    }
                }
            }
            case "CommandMinecart" -> {
                switch (name) {
                    case "getCommand" -> { return get(e, "command"); }
                    case "setCommand" -> {
                        String c = (String) a[0];
                        set(e, "command", c == null ? "" : c);
                        return null;
                    }
                    case "setName" -> { e.setCustomName((String) a[0]); return null; }
                    default -> { }
                }
            }
            case "Spawner", "BaseSpawner" -> {
                Object r = spawner(m, e, a);
                if (r != SpeciesApi.NONE) return r;
            }
            case "WitherSkull" -> {
                if (name.equals("isCharged")) return call("skull_get", id(e))[0].equals("1");
                if (name.equals("setCharged")) { call("skull_set", id(e), (Boolean) a[0] ? "1" : "0"); return null; }
            }
            case "Wither" -> {
                switch (name) {
                    case "getInvulnerabilityTicks" -> { return Integer.parseInt(call("wither_get", id(e), "invul")[0]); }
                    case "setInvulnerabilityTicks" -> {
                        int ticks = (Integer) a[0];
                        if (ticks < 0) throw new IllegalArgumentException("ticks cannot be negative");
                        call("wither_set", id(e), "invul", Integer.toString(ticks));
                        return null;
                    }
                    case "getTarget" -> {
                        String head = Integer.toString(((Wither.Head) a[0]).ordinal());
                        int target = Integer.parseInt(call("wither_get", id(e), "target", head)[0]);
                        return target == 0 ? null : livingById(target);
                    }
                    case "setTarget" -> {
                        if (a.length == 1) return SpeciesApi.handle(mobSetTarget(), e, a);
                        LivingEntity t = (LivingEntity) a[1];
                        String head = Integer.toString(((Wither.Head) a[0]).ordinal());
                        call("wither_set", id(e), "target", head, t == null ? "0" : Integer.toString(t.getEntityId()));
                        return null;
                    }
                    default -> { }
                }
            }
            default -> { }
        }
        return SpeciesApi.NONE;
    }

    private static Method mobSetTarget() {
        try {
            return org.bukkit.entity.Mob.class.getMethod("setTarget", LivingEntity.class);
        } catch (NoSuchMethodException ex) {
            throw new IllegalStateException(ex);
        }
    }

    private static Entity livingById(int id) {
        Entity e = Riding.byId((McsServer) Bukkit.getServer(), id);
        return e instanceof LivingEntity ? e : null;
    }

    private static void vec(Entity e, String key, Vector v) {
        if (v == null) throw new IllegalArgumentException("vector cannot be null");
        set(e, key, num(v.getX()), num(v.getY()), num(v.getZ()));
    }

    private static int spawnerField(Entity e, int index) {
        return Integer.parseInt(getAll(e, "spawner")[index]);
    }

    private static void setSpawner(Entity e, String key, int value) {
        set(e, "spawner", key, Integer.toString(value));
    }

    private static Object spawner(Method m, Entity e, Object[] a) {
        switch (m.getName()) {
            case "getSpawnedType" -> {
                String entity = getAll(e, "spawner")[7];
                return org.bukkit.Registry.ENTITY_TYPE.get(org.bukkit.NamespacedKey.fromString(entity));
            }
            case "setSpawnedType" -> {
                EntityType t = (EntityType) a[0];
                if (t == null || t == EntityType.UNKNOWN || t.getKey() == null) {
                    throw new IllegalArgumentException("Spawner type must be a spawnable entity");
                }
                set(e, "spawner", "entity", t.getKey().toString());
                return null;
            }
            case "getDelay" -> { return spawnerField(e, 0); }
            case "setDelay" -> { setSpawner(e, "delay", (Integer) a[0]); return null; }
            case "getMinSpawnDelay" -> { return spawnerField(e, 1); }
            case "setMinSpawnDelay" -> {
                int d = (Integer) a[0];
                if (d > spawnerField(e, 2)) {
                    throw new IllegalArgumentException("Minimum Spawn Delay must be less than or equal to Maximum Spawn Delay");
                }
                setSpawner(e, "min_delay", d);
                return null;
            }
            case "getMaxSpawnDelay" -> { return spawnerField(e, 2); }
            case "setMaxSpawnDelay" -> {
                int d = (Integer) a[0];
                if (d <= 0) throw new IllegalArgumentException("Maximum Spawn Delay must be greater than 0.");
                if (d < spawnerField(e, 1)) {
                    throw new IllegalArgumentException("Maximum Spawn Delay must be greater than or equal to Minimum Spawn Delay");
                }
                setSpawner(e, "max_delay", d);
                return null;
            }
            case "getSpawnCount" -> { return spawnerField(e, 3); }
            case "setSpawnCount" -> { setSpawner(e, "count", (Integer) a[0]); return null; }
            case "getMaxNearbyEntities" -> { return spawnerField(e, 4); }
            case "setMaxNearbyEntities" -> { setSpawner(e, "max_nearby", (Integer) a[0]); return null; }
            case "getRequiredPlayerRange" -> { return spawnerField(e, 5); }
            case "setRequiredPlayerRange" -> { setSpawner(e, "player_range", (Integer) a[0]); return null; }
            case "getSpawnRange" -> { return spawnerField(e, 6); }
            case "setSpawnRange" -> { setSpawner(e, "spawn_range", (Integer) a[0]); return null; }
            default -> { return SpeciesApi.NONE; }
        }
    }
}
