package dev.composter.bridge;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;

import org.bukkit.DyeColor;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.entity.Entity;
import org.bukkit.entity.LivingEntity;
import org.bukkit.event.entity.EntityRemoveEvent;
import org.bukkit.event.entity.EntityTransformEvent;

import dev.composter.bridge.Dto.WorldEntityInfo;

/**
 * Core occurrences about the life of an entity ({@code Event::Occurrence}), reached through {@code CoreEvents.rich}.
 * Layouts ({@code strs}; {@code nums}, in/out):
 * <pre>
 * entity_spawn              []; [entity id]
 * entity_remove             [cause, optionally type, uuid]; [entity id, optionally x, y, z, vx, vy, vz]
 * entity_drop_item          []; [dropper id, item id]
 * item_merge                []; [absorbed item id, target item id]
 * cube_split                [entity type]; [cube id, child count (in/out)]
 * creeper_power             [cause]; [creeper id, lightning id or -1]
 * pig_zap                   []; [pig id, lightning id]
 * entity_transform          [reason, new type]; [old id, new x, y, z]
 * sheep_dye                 [player uuid]; [sheep id, dye colour id (in/out)]
 * sheep_regrow              []; [sheep id]
 * potion_splash             [hit player uuid, affected uuids...]; [potion id, hit, count, (entity id, intensity)...; intensity -1 drops it]
 * lingering_potion_splash   [hit player uuid]; [potion id, hit, cloud id]
 * area_effect_cloud_apply   [affected uuids...]; [cloud id, count, entity ids... (-1 drops one)]
 * exp_bottle                [hit player uuid]; [bottle id, hit, experience (in/out)]
 * firework_explode          []; [rocket id]
 * </pre>
 * {@code hit} is {@code [hit entity id or -1, 1 when a block was hit, x, y, z, face]}.
 */
final class EntityLifeEvents {
    private EntityLifeEvents() {}

    private static final int CANCELLED = Events.CANCELLED;
    private static final BlockFace[] FACES = {BlockFace.DOWN, BlockFace.UP, BlockFace.NORTH, BlockFace.SOUTH, BlockFace.WEST, BlockFace.EAST};

    private static McsServer s() {
        return Events.s();
    }

    static int rich(String kind, String[] strs, double[] n, List<Dto.Stack> stacks, Object[] output) {
        return switch (kind) {
            case "entity_spawn" -> spawn(n);
            case "entity_remove" -> removed(strs, n);
            case "entity_drop_item" -> dropItem(n);
            case "item_merge" -> itemMerge(n);
            case "cube_split" -> cubeSplit(strs, n);
            case "creeper_power" -> creeperPower(strs, n);
            case "pig_zap" -> pigZap(n);
            case "entity_transform" -> transform(strs, n);
            case "sheep_dye" -> sheepDye(strs, n);
            case "sheep_regrow" -> sheepRegrow(n);
            case "potion_splash" -> potionSplash(strs, n);
            case "lingering_potion_splash" -> lingeringSplash(strs, n);
            case "area_effect_cloud_apply" -> cloudApply(strs, n);
            case "exp_bottle" -> expBottle(strs, n);
            case "firework_explode" -> firework(n);
            default -> MobPlayerEvents.rich(kind, strs, n, stacks, output);
        };
    }

    /** A player (by uuid text) or any other entity of the core (by id). */
    private static Entity entity(String uuid, int id) {
        if (uuid != null && !uuid.isEmpty()) return Events.player(uuid);
        return id < 0 ? null : itemEntity(id);
    }

    // ---- API-side counterparts (the core raises no events for what a plugin does itself) ----

    /** {@code EntitySpawnEvent} for an entity a plugin just spawned; a cancelled one is removed again. False then. */
    static boolean spawned(Entity entity) {
        if (entity == null) return true;
        org.bukkit.event.entity.EntitySpawnEvent ev = new org.bukkit.event.entity.EntitySpawnEvent(entity);
        Events.call(ev);
        if (!ev.isCancelled()) return true;
        entity.remove();
        return false;
    }

    /** {@code EntityRemoveEvent} with {@code PLUGIN} for {@code Entity.remove()} on an entity that still exists. */
    static void pluginRemove(Entity entity, int id) {
        if (id < 0 || entity instanceof org.bukkit.entity.Player || itemEntity(id) == null) return;
        Events.call(new EntityRemoveEvent(entity, EntityRemoveEvent.Cause.PLUGIN));
    }

    // ---- core occurrences ----

    private static int spawn(double[] n) {
        Entity e = itemEntity((int) n[0]);
        if (e == null) return 0;
        org.bukkit.event.entity.EntitySpawnEvent ev = new org.bukkit.event.entity.EntitySpawnEvent(e);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int removed(String[] strs, double[] n) {
        Entity e = itemEntity((int) n[0]);
        if (e == null && strs.length >= 3 && n.length >= 7) {
            // An entity that was already out of the core's tables when the removal was announced.
            e = described((int) n[0], strs[1], strs[2], n[1], n[2], n[3], n[4], n[5], n[6]);
        }
        if (e == null) return 0;
        EntityRemoveEvent.Cause cause;
        try {
            cause = EntityRemoveEvent.Cause.valueOf(strs[0]);
        } catch (IllegalArgumentException x) {
            cause = EntityRemoveEvent.Cause.DESPAWN;
        }
        Events.call(new EntityRemoveEvent(e, cause));
        return 0;
    }

    /** A wrapper for an entity the core no longer lists (dying or already gone), built from the event payload. */
    private static Entity described(int id, String type, String uuid, double x, double y, double z, double vx, double vy, double vz) {
        WorldEntityInfo info = new WorldEntityInfo(id, UUID.fromString(uuid), type, new Dto.Pos(x, y, z),
                new Dto.Vel(vx, vy, vz), 0, -1, 0, 0.98, 0.98);
        return Entities.wrap(s(), info, 0);
    }

    private static int dropItem(double[] n) {
        Entity dropper = itemEntity((int) n[0]);
        if (dropper == null || !(itemEntity((int) n[1]) instanceof org.bukkit.entity.Item item)) return 0;
        org.bukkit.event.entity.EntityDropItemEvent ev = new org.bukkit.event.entity.EntityDropItemEvent(dropper, item);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    /** A dropped item by id: the core answers with an item record, not a world entity record. */
    private static Entity itemEntity(int id) {
        Dto.EntityInfo item = Events.core().entity(id);
        if (item != null && item.kind() == Dto.EntityInfo.KIND_ITEM) return new McsItem(s(), item);
        return MoreEvents.anyEntity(id);
    }

    private static int itemMerge(double[] n) {
        if (!(itemEntity((int) n[0]) instanceof org.bukkit.entity.Item from)
                || !(itemEntity((int) n[1]) instanceof org.bukkit.entity.Item into)) return 0;
        org.bukkit.event.entity.ItemMergeEvent ev = new org.bukkit.event.entity.ItemMergeEvent(from, into);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int cubeSplit(String[] strs, double[] n) {
        Entity e = itemEntity((int) n[0]);
        // The dying cube is no longer a world entity: describe it from the payload.
        if (e == null && strs.length >= 2 && n.length >= 5) e = described((int) n[0], strs[0], strs[1], n[2], n[3], n[4], 0, 0, 0);
        org.bukkit.event.entity.CubeMobSplitEvent ev;
        if (e instanceof org.bukkit.entity.Slime slime) {
            ev = new org.bukkit.event.entity.SlimeSplitEvent(slime, (int) n[1]);
        } else if (e instanceof org.bukkit.entity.AbstractCubeMob cube) {
            ev = new org.bukkit.event.entity.CubeMobSplitEvent(cube, (int) n[1]);
        } else {
            return 0;
        }
        Events.call(ev);
        n[1] = ev.getCount();
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int creeperPower(String[] strs, double[] n) {
        if (!(itemEntity((int) n[0]) instanceof org.bukkit.entity.Creeper creeper)) return 0;
        org.bukkit.event.entity.CreeperPowerEvent.PowerCause cause;
        try {
            cause = org.bukkit.event.entity.CreeperPowerEvent.PowerCause.valueOf(strs[0]);
        } catch (IllegalArgumentException x) {
            cause = org.bukkit.event.entity.CreeperPowerEvent.PowerCause.SET_ON;
        }
        Entity bolt = n[1] >= 0 ? itemEntity((int) n[1]) : null;
        org.bukkit.event.entity.CreeperPowerEvent ev = bolt instanceof org.bukkit.entity.LightningStrike l
                ? new org.bukkit.event.entity.CreeperPowerEvent(creeper, l, cause)
                : new org.bukkit.event.entity.CreeperPowerEvent(creeper, cause);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static Entity detachedAt(String type, Entity near) {
        org.bukkit.Location at = near.getLocation();
        return Entities.detached(s(), type, new Dto.Pos(at.getX(), at.getY(), at.getZ()), true);
    }

    private static int pigZap(double[] n) {
        Entity pig = itemEntity((int) n[0]);
        Entity bolt = itemEntity((int) n[1]);
        if (!(pig instanceof org.bukkit.entity.Pig p) || !(bolt instanceof org.bukkit.entity.LightningStrike l)) return 0;
        if (!(detachedAt("minecraft:zombified_piglin", pig) instanceof org.bukkit.entity.PigZombie zombie)) return 0;
        org.bukkit.event.entity.PigZapEvent ev = new org.bukkit.event.entity.PigZapEvent(p, l, zombie);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int transform(String[] strs, double[] n) {
        Entity old = itemEntity((int) n[0]);
        if (old == null) return 0;
        EntityTransformEvent.TransformReason reason;
        try {
            reason = EntityTransformEvent.TransformReason.valueOf(strs[0]);
        } catch (IllegalArgumentException x) {
            reason = EntityTransformEvent.TransformReason.UNKNOWN;
        }
        Entity created = Entities.detached(s(), strs[1], new Dto.Pos(n[1], n[2], n[3]), true);
        EntityTransformEvent ev = new EntityTransformEvent(old, new ArrayList<>(List.of(created)), reason);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int sheepDye(String[] strs, double[] n) {
        if (!(itemEntity((int) n[0]) instanceof org.bukkit.entity.Sheep sheep)) return 0;
        DyeColor[] colors = DyeColor.values();
        DyeColor color = colors[Math.max(0, Math.min(colors.length - 1, (int) n[1]))];
        org.bukkit.event.entity.SheepDyeWoolEvent ev = new org.bukkit.event.entity.SheepDyeWoolEvent(sheep, color,
                strs.length > 0 && !strs[0].isEmpty() ? Events.player(strs[0]) : null);
        Events.call(ev);
        n[1] = ev.getColor().ordinal();
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int sheepRegrow(double[] n) {
        if (!(itemEntity((int) n[0]) instanceof org.bukkit.entity.Sheep sheep)) return 0;
        org.bukkit.event.entity.SheepRegrowWoolEvent ev = new org.bukkit.event.entity.SheepRegrowWoolEvent(sheep);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    /** The entity hit by a thrown projectile ({@code hit} layout at {@code at}). */
    private static Entity hitEntity(String uuid, double[] n, int at) {
        return entity(uuid, (int) n[at]);
    }

    private static Block hitBlock(double[] n, int at) {
        return n[at + 1] == 0 ? null : new McsBlock(s().world(), (int) n[at + 2], (int) n[at + 3], (int) n[at + 4]);
    }

    private static BlockFace hitFace(double[] n, int at) {
        return n[at + 1] == 0 ? null : FACES[Math.max(0, Math.min(5, (int) n[at + 5]))];
    }

    private static int potionSplash(String[] strs, double[] n) {
        if (!(itemEntity((int) n[0]) instanceof org.bukkit.entity.ThrownPotion potion)) return 0;
        int count = (int) n[7];
        List<LivingEntity> order = new ArrayList<>();
        Map<LivingEntity, Double> affected = new LinkedHashMap<>();
        for (int j = 0; j < count; j++) {
            Entity e = entity(strs[1 + j], (int) n[8 + 2 * j]);
            if (e instanceof LivingEntity le) {
                order.add(le);
                affected.put(le, n[9 + 2 * j]);
            } else {
                order.add(null);
            }
        }
        org.bukkit.event.entity.PotionSplashEvent ev = new org.bukkit.event.entity.PotionSplashEvent(potion,
                hitEntity(strs[0], n, 1), hitBlock(n, 1), hitFace(n, 1), affected);
        Events.call(ev);
        for (int j = 0; j < count; j++) {
            LivingEntity le = order.get(j);
            n[9 + 2 * j] = le != null && ev.getAffectedEntities().contains(le) ? ev.getIntensity(le) : -1;
        }
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int lingeringSplash(String[] strs, double[] n) {
        if (!(itemEntity((int) n[0]) instanceof org.bukkit.entity.ThrownPotion potion)
                || !(itemEntity((int) n[7]) instanceof org.bukkit.entity.AreaEffectCloud cloud)) return 0;
        org.bukkit.event.entity.LingeringPotionSplashEvent ev = new org.bukkit.event.entity.LingeringPotionSplashEvent(potion,
                hitEntity(strs[0], n, 1), hitBlock(n, 1), hitFace(n, 1), cloud);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int cloudApply(String[] strs, double[] n) {
        if (!(itemEntity((int) n[0]) instanceof org.bukkit.entity.AreaEffectCloud cloud)) return 0;
        int count = (int) n[1];
        List<LivingEntity> order = new ArrayList<>();
        List<LivingEntity> affected = new ArrayList<>();
        for (int j = 0; j < count; j++) {
            Entity e = entity(strs[j], (int) n[2 + j]);
            LivingEntity le = e instanceof LivingEntity l ? l : null;
            order.add(le);
            if (le != null) affected.add(le);
        }
        org.bukkit.event.entity.AreaEffectCloudApplyEvent ev = new org.bukkit.event.entity.AreaEffectCloudApplyEvent(cloud, affected);
        Events.call(ev);
        for (int j = 0; j < count; j++) {
            LivingEntity le = order.get(j);
            if (le == null || !ev.getAffectedEntities().contains(le)) n[2 + j] = -1;
        }
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int expBottle(String[] strs, double[] n) {
        if (!(itemEntity((int) n[0]) instanceof org.bukkit.entity.ThrownExpBottle bottle)) return 0;
        int last = n.length - 1;
        org.bukkit.event.entity.ExpBottleEvent ev = new org.bukkit.event.entity.ExpBottleEvent(bottle,
                hitEntity(strs[0], n, 1), hitBlock(n, 1), hitFace(n, 1), (int) n[last]);
        Events.call(ev);
        n[last] = ev.getExperience();
        return 0;
    }

    private static int firework(double[] n) {
        if (!(itemEntity((int) n[0]) instanceof org.bukkit.entity.Firework rocket)) return 0;
        org.bukkit.event.entity.FireworkExplodeEvent ev = new org.bukkit.event.entity.FireworkExplodeEvent(rocket);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }
}
