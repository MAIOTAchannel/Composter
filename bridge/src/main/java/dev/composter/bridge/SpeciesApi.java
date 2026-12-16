package dev.composter.bridge;

import java.lang.reflect.Method;
import java.util.UUID;

import org.bukkit.Bukkit;
import org.bukkit.DyeColor;
import org.bukkit.entity.Entity;
import org.bukkit.entity.LivingEntity;

/**
 * The species-only methods of the typed entity proxies that the core can answer through its {@code ext} channel:
 * {@code Mob#getTarget}, {@code Sheep}/{@code Bogged} shearing, the sheep colour, the goat's horns and
 * screaming state, and the snow golem's pumpkin.
 */
final class SpeciesApi {
    /** Returned when the method is not one of those handled here. */
    static final Object NONE = new Object();

    private SpeciesApi() {}

    private static CoreBackend core() {
        return ((McsServer) Bukkit.getServer()).core();
    }

    private static String[] call(String op, String... args) {
        String[] r = core().call(op, args);
        if (r == null) throw new IllegalStateException("The core refused " + op);
        return r;
    }

    private static Object allay(Entity e, McsWorld world, String method, Object[] args) {
        String id = Integer.toString(e.getEntityId());
        String uuid = e.getUniqueId().toString();
        String[] result;
        if (method.equals("startDancing") && args.length == 1) {
            if (!(args[0] instanceof org.bukkit.Location p) || !world.equals(p.getWorld())) {
                throw new IllegalArgumentException("A jukebox in the allay's world is required");
            }
            p.checkFinite();
            result = call("allay", id, uuid, method, Integer.toString(p.getBlockX()),
                    Integer.toString(p.getBlockY()), Integer.toString(p.getBlockZ()));
            if (result.length == 1 && "not_jukebox".equals(result[0])) {
                throw new IllegalArgumentException("Not a jukebox");
            }
        } else {
            result = args.length == 0 ? call("allay", id, uuid, method)
                    : call("allay", id, uuid, method, args[0].toString());
        }
        switch (method) {
            case "getJukebox" -> {
                if (result.length == 0) return null;
                if (result.length == 3) return new org.bukkit.Location(world, Integer.parseInt(result[0]),
                        Integer.parseInt(result[1]), Integer.parseInt(result[2]));
            }
            case "canDuplicate", "isDancing" -> {
                if (result.length == 1 && ("true".equals(result[0]) || "false".equals(result[0]))) {
                    return Boolean.valueOf(result[0]);
                }
            }
            case "getDuplicationCooldown" -> {
                if (result.length == 1) return Long.valueOf(result[0]);
            }
            case "duplicateAllay" -> {
                if (result.length == 2) return finishDuplication(world, id, uuid,
                        Integer.parseInt(result[0]), UUID.fromString(result[1]));
            }
            case "setCanDuplicate", "setDuplicationCooldown", "resetDuplicationCooldown",
                    "startDancing", "stopDancing" -> {
                if (result.length == 0) return null;
            }
            default -> { }
        }
        throw new IllegalStateException("Invalid core answer to Allay#" + method);
    }

    // The core cannot dispatch a nested Rust extension while a plugin is running.
    // Announce the actual child exactly once, in the same dimension, before committing.
    private static org.bukkit.entity.Allay finishDuplication(McsWorld world, String id, String uuid,
            int childId, UUID childUuid) {
        boolean committed = false;
        try {
            for (Dto.WorldEntityInfo entry : core().worldEntities()) {
                if (entry.entityId() != childId || !childUuid.equals(entry.uuid())) continue;
                var child = (org.bukkit.entity.Allay) Entities.wrap((McsServer) Bukkit.getServer(), entry, world.dimension());
                var event = new org.bukkit.event.entity.CreatureSpawnEvent(child,
                        org.bukkit.event.entity.CreatureSpawnEvent.SpawnReason.DUPLICATION);
                Events.call(event);
                if (event.isCancelled() || !child.isValid()) return null;
                call("allay", id, uuid, "resetDuplicationCooldown");
                committed = true;
                return child;
            }
            throw new IllegalStateException("The core lost a staged allay");
        } finally {
            if (!committed) {
                core().removeEntity(childId);
                ((McsServer) Bukkit.getServer()).forgetLocal(childUuid);
            }
        }
    }

    private static String flag(Entity e, String key) {
        return call("mob_flag", Integer.toString(e.getEntityId()), key)[0];
    }

    private static void setFlag(Entity e, String key, int v) {
        call("set_mob_flag", Integer.toString(e.getEntityId()), key, Integer.toString(v));
    }

    static Object handle(Method m, Entity e, Object[] a) {
        String name = m.getName();
        String owner = m.getDeclaringClass().getSimpleName();
        Object props = MobProps.handle(m, e, a);
        if (props != NONE) return props;
        switch (owner) {
            case "Mob" -> {
                if (name.equals("getTarget")) {
                    String[] r = call("mob_target", Integer.toString(e.getEntityId()));
                    if (r.length == 0) return null;
                    Entity t = Bukkit.getEntity(UUID.fromString(r[0]));
                    return t instanceof LivingEntity ? t : null;
                }
                if (name.equals("setTarget")) {
                    LivingEntity t = (LivingEntity) a[0];
                    call("set_mob_target", Integer.toString(e.getEntityId()), t == null ? "" : t.getUniqueId().toString());
                    return null;
                }
            }
            case "Sheep", "Shearable", "Colorable", "Bogged" -> {
                switch (name) {
                    case "isSheared" -> { return flag(e, "sheared").equals("1"); }
                    case "setSheared" -> { setFlag(e, "sheared", (Boolean) a[0] ? 1 : 0); return null; }
                    case "getColor" -> { return DyeColor.values()[Integer.parseInt(flag(e, "color"))]; }
                    case "setColor" -> { setFlag(e, "color", ((DyeColor) a[0]).ordinal()); return null; }
                    default -> { }
                }
            }
            case "Allay" -> {
                if (e.getEntityId() >= 0) {
                    McsWorld world = (McsWorld) e.getWorld();
                    return world.inDimension(() -> allay(e, world, name, a == null ? new Object[0] : a));
                }
            }
            case "Goat" -> {
                String key = switch (name) {
                    case "hasLeftHorn", "setLeftHorn" -> "HasLeftHorn";
                    case "hasRightHorn", "setRightHorn" -> "HasRightHorn";
                    case "isScreaming", "setScreaming" -> "IsScreamingGoat";
                    default -> null;
                };
                if (key == null) return NONE;
                boolean write = name.startsWith("set");
                if (e.getEntityId() < 0) {
                    // An unspawned event snapshot has no live id. Never use this
                    // local state for a live or removed entity, even after failure.
                    var local = EntityBeans.local(e).beans;
                    synchronized (local) {
                        if (!write) return local.getOrDefault(key, !key.equals("IsScreamingGoat"));
                        local.put(key, a[0]);
                        return null;
                    }
                }
                String id = Integer.toString(e.getEntityId());
                String uuid = e.getUniqueId().toString();
                return ((McsWorld) e.getWorld()).inDimension(() -> {
                    if (write) {
                        call("set_mob_flag", id, key, (Boolean) a[0] ? "1" : "0", uuid);
                        return null;
                    }
                    String[] answer = call("mob_flag", id, key, uuid);
                    if (answer.length != 1 || !("0".equals(answer[0]) || "1".equals(answer[0]))) {
                        throw new IllegalStateException("Missing live goat flag " + key);
                    }
                    return "1".equals(answer[0]);
                });
            }
            case "Zombie" -> {
                if (name.equals("canBreakDoors")) return flag(e, "can_break_doors").equals("1");
                if (name.equals("setCanBreakDoors")) { setFlag(e, "can_break_doors", (Boolean) a[0] ? 1 : 0); return null; }
            }
            case "Snowman" -> {
                if (name.equals("isDerp")) return flag(e, "pumpkin").equals("0");
                if (name.equals("setDerp")) { setFlag(e, "pumpkin", (Boolean) a[0] ? 0 : 1); return null; }
            }
            default -> { }
        }
        return NONE;
    }
}