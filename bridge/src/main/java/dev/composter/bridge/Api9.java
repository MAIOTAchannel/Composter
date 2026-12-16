package dev.composter.bridge;

import java.util.UUID;

import org.bukkit.Color;
import org.bukkit.NamespacedKey;
import org.bukkit.entity.Entity;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.memory.MemoryKey;
import org.bukkit.util.Vector;

/** The state of the ninth API round that LivingEntity and Player share: waypoint icons, memories and launched projectiles. */
final class Api9 {
    private Api9() {}

    // ---- waypoint icon (the core's /waypoint modify state) ----

    private static String[] waypoint(McsServer server, UUID uuid) {
        String[] r = server.core().call("waypoint_get", uuid.toString());
        if (r == null) throw new IllegalStateException("The entity no longer exists");
        return r;
    }

    static Color waypointColor(McsServer server, UUID uuid) {
        String[] r = waypoint(server, uuid);
        return r.length < 1 || r[0].isEmpty() ? null : Color.fromRGB(Integer.parseInt(r[0]) & 0xFFFFFF);
    }

    static void setWaypointColor(McsServer server, UUID uuid, Color color) {
        if (server.core().call("waypoint_set", uuid.toString(), "color", color == null ? "" : Integer.toString(color.asRGB())) == null) {
            throw new IllegalStateException("The entity no longer exists");
        }
    }

    static NamespacedKey waypointStyle(McsServer server, UUID uuid) {
        String[] r = waypoint(server, uuid);
        return r.length < 2 || r[1].isEmpty() ? null : NamespacedKey.fromString(r[1]);
    }

    static void setWaypointStyle(McsServer server, UUID uuid, NamespacedKey style) {
        if (server.core().call("waypoint_set", uuid.toString(), "style", style == null ? "" : style.toString()) == null) {
            throw new IllegalStateException("The entity no longer exists");
        }
    }

    // ---- brain memories (held by the core per entity; a bee's angry_at is the bee's own anger) ----

    @SuppressWarnings("unchecked")
    static <T> T getMemory(McsServer server, int entityId, MemoryKey<T> key) {
        if (key == null) throw new IllegalArgumentException("memoryKey");
        String[] r = server.core().call("memory_get", Integer.toString(entityId), key.getKey().toString());
        if (r == null || r.length == 0 || r[0].isEmpty()) return null;
        Class<T> type = key.getMemoryClass();
        String s = r[0];
        try {
            if (type == java.util.UUID.class) return (T) java.util.UUID.fromString(s);
            if (type == Boolean.class) return (T) Boolean.valueOf(s);
            if (type == Integer.class) return (T) Integer.valueOf(s);
            if (type == Long.class) return (T) Long.valueOf(s);
            if (type == org.bukkit.Location.class) {
                String[] p = s.split(";");
                org.bukkit.World w = org.bukkit.Bukkit.getWorld(p[0]);
                return (T) new org.bukkit.Location(w, Double.parseDouble(p[1]), Double.parseDouble(p[2]), Double.parseDouble(p[3]),
                        Float.parseFloat(p[4]), Float.parseFloat(p[5]));
            }
        } catch (RuntimeException e) {
            return null;
        }
        return null;
    }

    static <T> void setMemory(McsServer server, int entityId, MemoryKey<T> key, T value) {
        if (key == null) throw new IllegalArgumentException("memoryKey");
        String text = "";
        if (value != null) {
            Class<T> type = key.getMemoryClass();
            if (!type.isInstance(value)) {
                throw new IllegalArgumentException("Memory " + key.getKey() + " takes a " + type.getSimpleName() + ", not a " + value.getClass().getSimpleName());
            }
            if (value instanceof org.bukkit.Location l) {
                text = (l.getWorld() == null ? "" : l.getWorld().getName()) + ";" + l.getX() + ";" + l.getY() + ";" + l.getZ() + ";" + l.getYaw() + ";" + l.getPitch();
            } else {
                text = value.toString();
            }
        }
        if (server.core().call("memory_set", Integer.toString(entityId), key.getKey().toString(), text) == null) {
            throw new IllegalArgumentException("Cannot store a memory on entity " + entityId);
        }
    }
    // ---- launched projectiles ----

    /** The core's name of the projectile an API class stands for, or null. */
    static String projectileKind(Class<?> cls) {
        if (org.bukkit.entity.Snowball.class.isAssignableFrom(cls)) return "snowball";
        if (org.bukkit.entity.Egg.class.isAssignableFrom(cls)) return "egg";
        if (org.bukkit.entity.EnderPearl.class.isAssignableFrom(cls)) return "ender_pearl";
        if (org.bukkit.entity.ThrownExpBottle.class.isAssignableFrom(cls)) return "experience_bottle";
        if (org.bukkit.entity.LingeringPotion.class.isAssignableFrom(cls)) return "lingering_potion";
        if (org.bukkit.entity.ThrownPotion.class.isAssignableFrom(cls)) return "splash_potion";
        if (org.bukkit.entity.SmallFireball.class.isAssignableFrom(cls)) return "small_fireball";
        if (org.bukkit.entity.DragonFireball.class.isAssignableFrom(cls)) return "dragon_fireball";
        if (org.bukkit.entity.LargeFireball.class.isAssignableFrom(cls)) return "fireball";
        return null;
    }

    /** The speed a thrown item leaves the hand with ({@code Projectile.shootFromRotation}). */
    static double speed(String kind) {
        return switch (kind) {
            case "experience_bottle" -> 0.7;
            case "splash_potion", "lingering_potion" -> 0.5;
            default -> 1.5;
        };
    }

    static <T extends org.bukkit.entity.Projectile> T launch(LivingEntity shooter, Class<T> cls, Vector velocity) {
        if (cls == null) throw new IllegalArgumentException("projectile");
        if (!(shooter.getWorld() instanceof McsWorld world)) throw new IllegalStateException("The entity is not in a world of this server");
        return world.launch(shooter, cls, velocity);
    }

    static Entity entity(Entity e) {
        return e;
    }
}
