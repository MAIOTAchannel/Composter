package dev.composter.bridge;

import java.lang.reflect.Method;
import java.util.Map;
import java.util.concurrent.ThreadLocalRandom;

import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.Tag;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.util.Vector;

/**
 * The action methods (not accessors) of the typed entity interfaces: what {@code Firework#detonate},
 * {@code Creeper#explode}, {@code Enderman#teleport}, {@code Villager#zombify},
 * {@code Warden#increaseAnger} ... do, built from the bridge's own world, explosion, spawn and animation calls
 * ({@code EntityBeans} keeps the state they change).
 */
final class EntityActions {
    private EntityActions() {}

    private static final Object NONE = EntityBeans.NONE;

    private static Map<String, Object> beans(Entity e) {
        return EntityBeans.local(e).beans;
    }

    private static void put(Entity e, String key, Object v) {
        Map<String, Object> b = beans(e);
        synchronized (b) { b.put(key, v); }
    }

    private static Object get(Entity e, String key, Object dflt) {
        Map<String, Object> b = beans(e);
        synchronized (b) { return b.getOrDefault(key, dflt); }
    }

    private static CoreBackend core() {
        return ((McsServer) Bukkit.getServer()).core();
    }

    static Object handle(Method m, Entity e, Object[] a) {
        String owner = m.getDeclaringClass().getSimpleName();
        String n = m.getName();
        switch (owner) {
            case "Display" -> {
                if (n.equals("setTransformationMatrix")) {
                    // e is the underlying McsEntity, not the public typed proxy.
                    try {
                        Method setter = org.bukkit.entity.Display.class.getMethod("setTransformation", org.bukkit.util.Transformation.class);
                        return EntityBeans.handle(setter, e, new Object[] {DisplayTransforms.decompose((org.joml.Matrix4f) a[0])});
                    } catch (NoSuchMethodException error) {
                        throw new IllegalStateException(error);
                    }
                }
                if (n.equals("setTeleportDuration") && ((int) a[0] < 0 || (int) a[0] > 59)) {
                    throw new IllegalArgumentException("Teleport duration must be between 0 and 59 ticks");
                }
            }
            case "Allay" -> {
                switch (n) {
                    case "startDancing" -> { put(e, "Dancing", true); return null; }
                    case "stopDancing" -> { put(e, "Dancing", false); return null; }
                    case "resetDuplicationCooldown" -> {
                        put(e, "DuplicationCooldown", 6000L);
                        put(e, "CanDuplicate", false);
                        return null;
                    }
                    case "duplicateAllay" -> throw new IllegalStateException("An unspawned allay cannot duplicate");
                    default -> { }
                }
            }
            case "AbstractWindCharge" -> {
                if (n.equals("explode")) {
                    Location l = e.getLocation();
                    e.remove();
                    l.getWorld().createExplosion(l, 1.2f, false, false);
                    return null;
                }
            }
            case "Creeper" -> {
                if (n.equals("explode")) {
                    Object radius = SpeciesApi.handle(creeperMethod("getExplosionRadius"), e, new Object[0]);
                    Object powered = SpeciesApi.handle(creeperMethod("isPowered"), e, new Object[0]);
                    float power = ((Number) radius).floatValue() * (Boolean.TRUE.equals(powered) ? 2 : 1);
                    Location l = e.getLocation();
                    e.remove();
                    l.getWorld().createExplosion(l, power, false, true);
                    return null;
                }
            }
            case "Creaking" -> {
                if (n.equals("activate")) { put(e, "Active", true); return null; }
                if (n.equals("deactivate")) { put(e, "Active", false); return null; }
            }
            case "Enderman" -> {
                if (n.equals("teleport")) {
                    ThreadLocalRandom r = ThreadLocalRandom.current();
                    Location from = e.getLocation();
                    for (int i = 0; i < 16; i++) {
                        Location to = from.clone().add(r.nextDouble(-32, 32), r.nextInt(-8, 9), r.nextDouble(-32, 32));
                        if (standable(to)) return e.teleport(to);
                    }
                    return false;
                }
                if (n.equals("teleportTowards")) {
                    Entity target = (Entity) a[0];
                    if (target == null) throw new NullPointerException("entity");
                    Vector d = e.getLocation().toVector().subtract(target.getLocation().toVector()).normalize();
                    Location to = e.getLocation().add(
                            (ThreadLocalRandom.current().nextDouble() - 0.5) * 8 - d.getX() * 16,
                            ThreadLocalRandom.current().nextInt(-8, 9) - d.getY() * 16,
                            (ThreadLocalRandom.current().nextDouble() - 0.5) * 8 - d.getZ() * 16);
                    return standable(to) && e.teleport(to);
                }
            }
            case "Firework" -> {
                if (n.equals("detonate")) {
                    put(e, "Detonated", true);
                    core().animate(e.getEntityId(), Animations.FIREWORK_EXPLODE);
                    e.remove();
                    return null;
                }
            }
            case "FishHook" -> {
                if (n.equals("pullHookedEntity")) {
                    Object hooked = get(e, "HookedEntity", null);
                    Object shooter = ((org.bukkit.entity.Projectile) e).getShooter();
                    if (!(hooked instanceof Entity h) || !(shooter instanceof Entity angler)) return false;
                    Vector pull = angler.getLocation().toVector().subtract(h.getLocation().toVector()).multiply(0.1);
                    h.setVelocity(h.getVelocity().add(pull));
                    return true;
                }
            }
            case "LightningStrike" -> {
                if (n.equals("spigot")) {
                    return new org.bukkit.entity.LightningStrike.Spigot() {
                        @Override public boolean isSilent() { return Boolean.TRUE.equals(get(e, "Silent", false)); }
                    };
                }
            }
            case "Sniffer" -> {
                if (n.equals("findPossibleDigLocation")) {
                    Location base = e.getLocation();
                    World w = base.getWorld();
                    for (int d = 1; d <= 4; d++) {
                        for (int dx = -d; dx <= d; dx++) {
                            for (int dz = -d; dz <= d; dz++) {
                                Block b = w.getBlockAt(base.getBlockX() + dx, base.getBlockY() - 1, base.getBlockZ() + dz);
                                Block above = b.getRelative(0, 1, 0);
                                if (Tag.SNIFFER_DIGGABLE_BLOCK.isTagged(b.getType()) && above.getType() == Material.AIR) {
                                    return b.getLocation().add(0.5, 1, 0.5);
                                }
                            }
                        }
                    }
                    return null;
                }
            }
            case "Villager" -> {
                switch (n) {
                    case "shakeHead" -> { put(e, "HeadShakeTicks", 40); return null; }
                    case "sleep" -> {
                        Location bed = (Location) a[0];
                        if (bed == null) throw new NullPointerException("location");
                        if (!Tag.BEDS.isTagged(bed.getBlock().getType())) return false;
                        put(e, "SleepingAt", bed.clone());
                        return true;
                    }
                    case "wakeup" -> {
                        Map<String, Object> b = beans(e);
                        synchronized (b) {
                            if (!b.containsKey("SleepingAt")) throw new IllegalStateException("Cannot wakeup if not sleeping");
                            b.remove("SleepingAt");
                        }
                        return null;
                    }
                    case "zombify" -> {
                        Location l = e.getLocation();
                        org.bukkit.entity.Villager v = (org.bukkit.entity.Villager) e;
                        org.bukkit.entity.ZombieVillager z = (org.bukkit.entity.ZombieVillager) l.getWorld().spawnEntity(l, EntityType.ZOMBIE_VILLAGER);
                        z.setVillagerProfession(v.getProfession());
                        z.setVillagerType(v.getVillagerType());
                        e.remove();
                        return z;
                    }
                    default -> { }
                }
            }
            case "Warden" -> {
                switch (n) {
                    case "increaseAnger" -> {
                        Entity t = (Entity) a[0];
                        if (t == null) throw new NullPointerException("entity");
                        String k = "Anger:" + t.getUniqueId();
                        int v = Math.max(0, Math.min(150, ((Number) get(e, k, 0)).intValue() + (Integer) a[1]));
                        put(e, k, v);
                        return null;
                    }
                    case "clearAnger" -> {
                        Map<String, Object> b = beans(e);
                        synchronized (b) { b.remove("Anger:" + ((Entity) a[0]).getUniqueId()); }
                        return null;
                    }
                    default -> { }
                }
            }
            default -> { }
        }
        return NONE;
    }

    private static Method creeperMethod(String name) {
        try {
            return org.bukkit.entity.Creeper.class.getMethod(name);
        } catch (NoSuchMethodException ex) {
            throw new IllegalStateException(ex);
        }
    }

    private static boolean standable(Location l) {
        Block feet = l.getBlock();
        return feet.getType() == Material.AIR && feet.getRelative(0, 1, 0).getType() == Material.AIR
                && feet.getRelative(0, -1, 0).getType().isSolid();
    }

}
