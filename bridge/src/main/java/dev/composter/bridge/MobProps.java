package dev.composter.bridge;

import java.lang.reflect.Method;
import java.util.UUID;

import org.bukkit.Bukkit;
import org.bukkit.DyeColor;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.entity.AnimalTamer;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Villager;

/**
 * The state of the typed species interfaces that the core keeps on its mobs, read and written through the
 * {@code mob_prop}/{@code set_mob_prop} operations: {@code Ageable}, {@code Breedable}, {@code Animals},
 * {@code Tameable}, {@code Sittable}, {@code Wolf}/{@code Cat} collars, {@code Creeper}, {@code Steerable},
 * {@code Villager}, {@code Bee}, {@code AbstractHorse} domestication, {@code AbstractCubeMob} size and
 * {@code Zombie#isBaby}. Semantics follow CraftBukkit's {@code CraftAgeable}, {@code CraftAnimals},
 * {@code CraftTameableAnimal} and the species classes.
 */
final class MobProps {
    private MobProps() {}

    private static final int BABY_AGE = -24000;
    private static final int BREED_COOLDOWN = 6000;

    private static CoreBackend core() {
        return ((McsServer) Bukkit.getServer()).core();
    }

    private static String get(Entity e, String key) {
        String[] r = core().call("mob_prop", Integer.toString(e.getEntityId()), key);
        if (r == null || r.length == 0) throw new IllegalStateException("The core has no state " + key + " for " + e.getType());
        return r[0];
    }

    private static String getOrEmpty(Entity e, String key) {
        String[] r = core().call("mob_prop", Integer.toString(e.getEntityId()), key);
        if (r == null) throw new IllegalStateException("The core has no state " + key + " for " + e.getType());
        return r.length == 0 ? "" : r[0];
    }

    private static void set(Entity e, String key, Object v) {
        String[] r = core().call("set_mob_prop", Integer.toString(e.getEntityId()), key, String.valueOf(v));
        if (r == null) throw new IllegalArgumentException("The core refused " + key + "=" + v + " for " + e.getType());
    }

    private static int i(Entity e, String key) { return Integer.parseInt(get(e, key)); }

    private static boolean b(Entity e, String key) { return get(e, key).equals("1"); }

    private static void setB(Entity e, String key, boolean v) { set(e, key, v ? 1 : 0); }

    /** Returns {@link SpeciesApi#NONE} when {@code m} is not one of the methods handled here. */
    static Object handle(Method m, Entity e, Object[] a) {
        String name = m.getName();
        switch (m.getDeclaringClass().getSimpleName()) {
            case "Ageable", "Breedable", "Animals", "Zombie" -> {
                Object r = ageing(name, e, a);
                if (r != SpeciesApi.NONE) return r;
            }
            case "Tameable" -> {
                switch (name) {
                    case "isTamed" -> { return b(e, "tamed"); }
                    case "setTamed" -> { setB(e, "tamed", (Boolean) a[0]); return null; }
                    case "getOwner" -> {
                        String owner = getOrEmpty(e, "owner");
                        if (owner.isEmpty()) return null;
                        UUID id = UUID.fromString(owner);
                        AnimalTamer online = Bukkit.getPlayer(id);
                        return online != null ? online : Bukkit.getOfflinePlayer(id);
                    }
                    case "setOwner" -> {
                        AnimalTamer t = (AnimalTamer) a[0];
                        set(e, "owner", t == null ? "" : t.getUniqueId());
                        return null;
                    }
                    default -> { }
                }
            }
            case "Sittable" -> {
                if (name.equals("isSitting")) return b(e, "sitting");
                if (name.equals("setSitting")) { setB(e, "sitting", (Boolean) a[0]); return null; }
            }
            case "Wolf", "Cat" -> {
                if (name.equals("getVariant") || name.equals("getCatType")) {
                    NamespacedKey key = NamespacedKey.fromString(get(e, "pet_variant"));
                    return name.equals("getCatType") ? Registry.CAT_VARIANT.getOrThrow(key)
                            : Registry.WOLF_VARIANT.getOrThrow(key);
                }
                if (name.equals("setVariant") || name.equals("setCatType")) {
                    if (a[0] == null) throw new IllegalArgumentException("variant must not be null");
                    NamespacedKey key = ((org.bukkit.Keyed) a[0]).getKey();
                    if ((name.equals("setCatType") ? Registry.CAT_VARIANT.get(key) : Registry.WOLF_VARIANT.get(key)) == null)
                        throw new IllegalArgumentException("Unknown pet variant: " + key);
                    set(e, "pet_variant", key.toString());
                    return null;
                }
                if (name.equals("getCollarColor")) return DyeColor.values()[i(e, "collar")];
                if (name.equals("setCollarColor")) {
                    if (a[0] == null) throw new NullPointerException("color");
                    set(e, "collar", ((DyeColor) a[0]).ordinal());
                    return null;
                }
            }
            case "Creeper" -> {
                switch (name) {
                    case "isPowered" -> { return b(e, "powered"); }
                    case "setPowered" -> { setB(e, "powered", (Boolean) a[0]); return null; }
                    case "getMaxFuseTicks" -> { return i(e, "max_fuse"); }
                    case "setMaxFuseTicks" -> { set(e, "max_fuse", a[0]); return null; }
                    case "getFuseTicks" -> { return i(e, "fuse"); }
                    case "setFuseTicks" -> { set(e, "fuse", a[0]); return null; }
                    case "getExplosionRadius" -> { return i(e, "radius"); }
                    case "setExplosionRadius" -> { set(e, "radius", a[0]); return null; }
                    case "ignite" -> { setB(e, "ignited", true); return null; }
                    default -> { }
                }
            }
            case "Steerable" -> {
                if (name.equals("hasSaddle")) return b(e, "saddle");
                if (name.equals("setSaddle")) { setB(e, "saddle", (Boolean) a[0]); return null; }
            }
            case "AbstractHorse" -> {
                switch (name) {
                    case "getDomestication" -> { return i(e, "domestication"); }
                    case "setDomestication" -> {
                        int v = (Integer) a[0];
                        if (v < 0 || v > 100) throw new IllegalArgumentException("Domestication level (" + v + ") need to be between 0 and the maximum domestication (100)");
                        set(e, "domestication", v);
                        return null;
                    }
                    case "getMaxDomestication" -> { return 100; }
                    default -> { }
                }
            }
            case "AbstractCubeMob" -> {
                if (name.equals("getSize")) return i(e, "slime_size");
                if (name.equals("setSize")) {
                    int v = (Integer) a[0];
                    if (v < 1 || v > 127) throw new IllegalArgumentException("Size " + v + " is not between 1 and 127");
                    set(e, "slime_size", v);
                    return null;
                }
            }
            case "Bee" -> {
                switch (name) {
                    case "hasNectar" -> { return b(e, "nectar"); }
                    case "setHasNectar" -> { setB(e, "nectar", (Boolean) a[0]); return null; }
                    case "hasStung" -> { return b(e, "stung"); }
                    case "setHasStung" -> { setB(e, "stung", (Boolean) a[0]); return null; }
                    default -> { }
                }
            }
            case "Villager" -> {
                Object r = villager(name, e, a);
                if (r != SpeciesApi.NONE) return r;
            }
            default -> { }
        }
        return SpeciesApi.NONE;
    }

    private static Object ageing(String name, Entity e, Object[] a) {
        switch (name) {
            case "getAge" -> { return i(e, "age"); }
            case "setAge" -> { set(e, "age", a[0]); return null; }
            case "getAgeLock" -> { return b(e, "age_lock"); }
            case "setAgeLock" -> { setB(e, "age_lock", (Boolean) a[0]); return null; }
            case "isAdult" -> { return i(e, "age") >= 0; }
            case "setAdult" -> { if (i(e, "age") < 0) set(e, "age", 0); return null; }
            case "setBaby" -> {
                if (a != null && a.length == 1) setB(e, "baby", (Boolean) a[0]); // Zombie#setBaby(boolean)
                else if (i(e, "age") >= 0) set(e, "age", BABY_AGE);
                return null;
            }
            case "isBaby" -> { return i(e, "age") < 0; }
            case "canBreed" -> { return i(e, "age") == 0 && !b(e, "age_lock"); }
            case "setBreed" -> {
                if ((Boolean) a[0]) set(e, "age", 0);
                else if (i(e, "age") >= 0) set(e, "age", BREED_COOLDOWN);
                return null;
            }
            case "isLoveMode" -> { return i(e, "love") > 0; }
            case "getLoveModeTicks" -> { return i(e, "love"); }
            case "setLoveModeTicks" -> {
                int v = (Integer) a[0];
                if (v < 0) throw new IllegalArgumentException("Love mode ticks must be at least 0");
                set(e, "love", v);
                return null;
            }
            case "getBreedCause" -> {
                String s = getOrEmpty(e, "love_cause");
                return s.isEmpty() ? null : UUID.fromString(s);
            }
            case "setBreedCause" -> { set(e, "love_cause", a[0] == null ? "" : a[0]); return null; }
            default -> { return SpeciesApi.NONE; }
        }
    }

    private static Object villager(String name, Entity e, Object[] a) {
        switch (name) {
            case "getProfession" -> {
                Villager.Profession p = Registry.VILLAGER_PROFESSION.get(NamespacedKey.minecraft(get(e, "profession")));
                return p != null ? p : Villager.Profession.NONE;
            }
            case "setProfession" -> {
                if (a[0] == null) throw new NullPointerException("profession");
                set(e, "profession", ((Villager.Profession) a[0]).getKey().getKey());
                return null;
            }
            case "getVillagerType" -> {
                Villager.Type t = Registry.VILLAGER_TYPE.get(NamespacedKey.minecraft(get(e, "villager_type")));
                return t != null ? t : Villager.Type.PLAINS;
            }
            case "setVillagerType" -> {
                if (a[0] == null) throw new NullPointerException("type");
                set(e, "villager_type", ((Villager.Type) a[0]).getKey().getKey());
                return null;
            }
            case "getVillagerLevel" -> { return i(e, "villager_level"); }
            case "setVillagerLevel" -> {
                int v = (Integer) a[0];
                if (v < 1 || v > 5) throw new IllegalArgumentException("Level (" + v + ") must be between 1 and 5");
                set(e, "villager_level", v);
                return null;
            }
            case "getVillagerExperience" -> { return i(e, "villager_xp"); }
            case "setVillagerExperience" -> {
                int v = (Integer) a[0];
                if (v < 0) throw new IllegalArgumentException("Experience (" + v + ") must be positive");
                set(e, "villager_xp", v);
                return null;
            }
            default -> { return SpeciesApi.NONE; }
        }
    }
}
