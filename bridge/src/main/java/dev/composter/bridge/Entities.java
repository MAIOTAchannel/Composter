package dev.composter.bridge;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.Locale;

import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.SpawnCategory;

import dev.composter.bridge.Dto.WorldEntityInfo;

/** Builds the Bukkit objects of the core's non-player entities. */
final class Entities {
    private Entities() {}

    static EntityType entityType(String key) {
        String name = key.substring(key.indexOf(':') + 1).toUpperCase(Locale.ROOT);
        try {
            return EntityType.valueOf(name);
        } catch (IllegalArgumentException e) {
            return switch (name) {
                case "TNT" -> EntityType.TNT;
                case "LIGHTNING_BOLT" -> EntityType.LIGHTNING_BOLT;
                default -> EntityType.UNKNOWN;
            };
        }
    }

    static SpawnCategory spawnCategory(String key) {
        String n = key.substring(key.indexOf(':') + 1);
        return switch (n) {
            case "cow", "pig", "sheep", "chicken", "horse", "donkey", "mule", "rabbit", "cat", "wolf", "llama", "mooshroom",
                    "fox", "goat", "panda", "turtle" -> SpawnCategory.ANIMAL;
            case "zombie", "skeleton", "creeper", "spider", "enderman", "witch", "slime", "husk", "stray", "drowned",
                    "blaze", "ghast", "pillager", "vindicator", "evoker" -> SpawnCategory.MONSTER;
            case "villager", "wandering_trader", "iron_golem", "snow_golem" -> SpawnCategory.MISC;
            case "bat" -> SpawnCategory.AMBIENT;
            default -> SpawnCategory.MISC;
        };
    }

    /** The Bukkit entity object of a non-player entity of the core. */
    static Entity wrap(McsServer server, WorldEntityInfo info, int dimension) {
        if ("minecraft:item".equals(info.type())) {
            return null; // dropped items have their own view; callers use McsItem
        }
        Entity base = info.living() ? new McsLiving(server, info, dimension) : new McsEntity(server, info, dimension);
        return typed(base, info.type());
    }

    /** An entity of the given type that does not exist yet (or is only being announced). */
    static Entity detached(McsServer server, String typeKey, Dto.Pos pos, boolean living) {
        Entity base = living ? McsLiving.detached(server, typeKey, pos) : McsEntity.detached(server, typeKey, pos);
        return typed(base, typeKey);
    }

    /**
     * The entity as an object of the API interface of its type ({@code Zombie}, {@code TNTPrimed} ...): a proxy that
     * forwards what {@code Entity}/{@code LivingEntity} declare to the bridge object and answers what only the
     * specific interface declares through the species handlers, the core's mob state and {@link EntityBeans}.
     */
    static Entity typed(Entity base, String typeKey) {
        Class<? extends Entity> iface = entityType(typeKey).getEntityClass();
        if (iface == null || iface.isInstance(base) || !iface.isInterface()) return base;
        InvocationHandler h = (proxy, m, args) -> {
            switch (m.getName()) {
                case "equals" -> {
                    if (m.getParameterCount() == 1) {
                        Object o = args[0];
                        return o == proxy || (o instanceof Entity e && e.getUniqueId().equals(base.getUniqueId()));
                    }
                }
                case "hashCode" -> {
                    if (m.getParameterCount() == 0) return base.hashCode();
                }
                case "toString" -> {
                    if (m.getParameterCount() == 0) return base.toString();
                }
                default -> { }
            }
            if (base.getEntityId() < 0) {
                Object value = McsEntitySnapshot.pendingOperation((Entity) proxy, m.getName(), args);
                if (value != SpeciesApi.NONE) return value;
            }
            if (m.getName().equals("getInventory") && m.getParameterCount() == 0
                    && (proxy instanceof org.bukkit.entity.AbstractVillager || proxy instanceof org.bukkit.entity.Allay)) {
                return new CarrierInventory((Entity) proxy);
            }
            if (m.getDeclaringClass() == org.bukkit.inventory.Merchant.class && proxy instanceof org.bukkit.entity.AbstractVillager) {
                return NpcMerchant.handle(base, m.getName(), args);
            }
            if (m.getDeclaringClass() == org.bukkit.entity.AreaEffectCloud.class) {
                Object r = CloudApi.handle(base, m.getName(), args);
                if (r != SpeciesApi.NONE) return r;
            }
            if (m.getDeclaringClass() == org.bukkit.entity.Villager.class) {
                Object r = VillagerReputations.handle((org.bukkit.entity.Villager) proxy, m.getName(), args);
                if (r != SpeciesApi.NONE) return r;
            }
            // The core tracks armor stands as hangings, not ordinary mob snapshots.
            if (proxy instanceof org.bukkit.entity.ArmorStand stand) {
                Object r = McsExtras.McsMobEquipment.armorStand(base, stand, m.getName(), args);
                if (r != SpeciesApi.NONE) return r;
            }
            if (!m.getDeclaringClass().isInstance(base)) {
                Object r = VehicleApi.handle(m, base, (Entity) proxy, args, typeKey);
                if (r != SpeciesApi.NONE) return r;
                r = SpeciesApi.handle(m, base, args);
                if (r != SpeciesApi.NONE) return r;
            }
            if (m.getDeclaringClass().isInstance(base)) {
                try {
                    return m.invoke(base, args);
                } catch (InvocationTargetException e) {
                    throw e.getCause();
                }
            }
            if (m.isDefault()) return InvocationHandler.invokeDefault(proxy, m, args);
            Object r = EntityBeans.handle(m, base, args);
            if (r != EntityBeans.NONE) return r;
            // Every method of the entity interfaces is an accessor EntityBeans serves or one a handler above answers
            // (EntityInterfacesTest walks them all), so only an interface of a newer API can reach this line.
            throw new AbstractMethodError(m.getDeclaringClass().getSimpleName() + "#" + m.getName() + " has no implementation for " + typeKey);
        };
        Class<?>[] ifaces = base instanceof org.bukkit.entity.LivingEntity ? new Class<?>[] {iface} : new Class<?>[] {iface};
        return (Entity) Proxy.newProxyInstance(Entities.class.getClassLoader(), ifaces, h);
    }

    /** Unwraps a typed proxy to the bridge object (identity for everything else). */
    static Entity base(Entity e) {
        return e;
    }

    @SuppressWarnings("unused")
    private static Method unused;
}
