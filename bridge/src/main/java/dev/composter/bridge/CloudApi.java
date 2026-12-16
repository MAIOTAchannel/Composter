package dev.composter.bridge;

import java.util.Map;
import java.util.UUID;

import org.bukkit.Bukkit;
import org.bukkit.Color;
import org.bukkit.entity.Entity;
import org.bukkit.entity.LivingEntity;
import org.bukkit.potion.PotionData;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.bukkit.potion.PotionType;

/** Live AreaEffectCloud accessors. Like lingering items, a cloud retains unscaled potion contents. */
final class CloudApi {
    private CloudApi() {}

    static Object handle(Entity cloud, String method, Object[] args) {
        if (cloud.getEntityId() < 0) return SpeciesApi.NONE;
        return ((McsWorld) cloud.getWorld()).inDimension(() -> {
            var live = ((McsServer) Bukkit.getServer()).core().worldEntity(cloud.getEntityId());
            if (live == null || !cloud.getUniqueId().equals(live.uuid()) || !"minecraft:area_effect_cloud".equals(live.type())) {
                throw new IllegalStateException("The cloud is no longer present");
            }
            return operate(cloud, method, args);
        });
    }

    private static void store(Entity cloud, String key, Object value) {
        if (!CoreBeans.store(cloud, key, value)) throw new IllegalStateException("Cannot write cloud " + key);
    }

    private static Object operate(Entity cloud, String method, Object[] args) {
        String key = method.substring(3);
        switch (key) {
            case "Duration", "DurationOnUse", "ReapplicationDelay", "WaitTime",
                    "Radius", "RadiusPerTick", "RadiusOnUse", "Color" -> {
                if (method.startsWith("set")) {
                    Object value = args[0];
                    if (value == null || value instanceof Float f && !Float.isFinite(f)) {
                        throw new IllegalArgumentException("Invalid cloud " + key);
                    }
                    store(cloud, key, value instanceof Color color ? color.asRGB() : value);
                    return null;
                }
                if (!(CoreBeans.fetch(cloud, key) instanceof Number number)) {
                    throw new IllegalStateException("Missing cloud " + key);
                }
                if (key.equals("Color")) return Color.fromRGB(number.intValue() & 0xffffff);
                if (key.startsWith("Radius")) return number.floatValue();
                return number.intValue();
            }
            case "Source" -> {
                if (method.startsWith("set")) {
                    if (args[0] == null) {
                        store(cloud, "Owner", null);
                    } else if (args[0] instanceof LivingEntity source && source.getWorld().equals(cloud.getWorld())) {
                        UUID id = source.getUniqueId();
                        long high = id.getMostSignificantBits();
                        long low = id.getLeastSignificantBits();
                        store(cloud, "Owner", new int[]{(int) (high >>> 32), (int) high, (int) (low >>> 32), (int) low});
                    } else {
                        throw new IllegalArgumentException("Expected a living cloud owner in the same world");
                    }
                    return null;
                }
                if (!(CoreBeans.fetch(cloud, "Owner") instanceof int[] bits) || bits.length != 4) return null;
                var id = new UUID((long) bits[0] << 32 | Integer.toUnsignedLong(bits[1]),
                        (long) bits[2] << 32 | Integer.toUnsignedLong(bits[3]));
                var player = Bukkit.getPlayer(id);
                if (player != null && player.getWorld().equals(cloud.getWorld())) return player;
                return cloud.getWorld().getEntities().stream().filter(e -> e instanceof LivingEntity
                        && id.equals(e.getUniqueId())).findFirst().orElse(null);
            }
            case "Particle" -> {
                CoreBackend core = ((McsServer) Bukkit.getServer()).core();
                String id = Integer.toString(cloud.getEntityId());
                String uuid = cloud.getUniqueId().toString();
                if (method.equals("getParticle")) {
                    String[] value = core.call("cloud_particle", id, uuid);
                    if (value != null && value.length == 1) {
                        var p = org.bukkit.Registry.PARTICLE_TYPE.get(org.bukkit.NamespacedKey.minecraft(value[0]));
                        if (p != null) return p;
                    }
                    throw new IllegalStateException("Missing cloud particle");
                }
                if (!(args[0] instanceof org.bukkit.Particle particle)) throw new IllegalArgumentException("particle");
                Object data = args.length == 2 ? args[1] : null;
                if (data != null && !particle.getDataType().isInstance(data)) {
                    throw new IllegalArgumentException("Expected particle data " + particle.getDataType());
                }
                if (data instanceof org.bukkit.inventory.ItemStack stack && stack.hasItemMeta()) {
                    throw new IllegalArgumentException("Particle item components are not supported");
                }
                String options = particle == org.bukkit.Particle.DRAGON_BREATH && data instanceof Float power
                        ? "{power:" + power + "f}" : Particles.options(particle, data);
                if (core.call("cloud_particle", id, uuid, particle.getKey().getKey(), options) == null) {
                    throw new IllegalArgumentException("Invalid cloud particle data for " + particle);
                }
                return null;
            }
            default -> { return potion(cloud, method, args); }
        }
    }

    @SuppressWarnings("deprecation")
    private static Object potion(Entity cloud, String method, Object[] args) {
        var potion = new ComponentMetas.Potion();
        Object raw = CoreBeans.fetch(cloud, "potion_contents");
        if (raw instanceof Map<?, ?>) potion.components.put(ComponentMetas.Potion.KEY, raw);
        Object result = null;
        switch (method) {
            case "getBasePotionType" -> { return potion.getBasePotionType(); }
            case "getBasePotionData" -> { return potion.getBasePotionType() == null ? null : potion.getBasePotionData(); }
            case "setBasePotionData" -> {
                if (args[0] == null) potion.setBasePotionType(null);
                else potion.setBasePotionData((PotionData) args[0]);
            }
            case "setBasePotionType" -> potion.setBasePotionType((PotionType) args[0]);
            case "getCustomEffects" -> { return potion.getCustomEffects(); }
            case "hasCustomEffects" -> { return potion.hasCustomEffects(); }
            case "hasCustomEffect" -> { return args[0] != null && potion.hasCustomEffect((PotionEffectType) args[0]); }
            case "addCustomEffect" -> result = potion.addCustomEffect((PotionEffect) args[0], (Boolean) args[1]);
            case "removeCustomEffect" -> result = potion.removeCustomEffect((PotionEffectType) args[0]);
            case "clearCustomEffects" -> potion.clearCustomEffects();
            default -> { return SpeciesApi.NONE; }
        }
        if (!Boolean.FALSE.equals(result)) store(cloud, "potion_contents", potion.components.get(ComponentMetas.Potion.KEY));
        return result;
    }
}
