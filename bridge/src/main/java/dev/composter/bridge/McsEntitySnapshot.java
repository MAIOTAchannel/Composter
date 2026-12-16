package dev.composter.bridge;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.attribute.Attribute;
import org.bukkit.attribute.AttributeInstance;
import org.bukkit.entity.Ageable;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntitySnapshot;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Item;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Player;
import org.bukkit.inventory.EntityEquipment;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;
import org.bukkit.potion.PotionEffect;
import org.bukkit.util.Vector;

/**
 * A copy of what a plugin can read from an entity ({@code Entity.createSnapshot}). Only the Location overload
 * spawns immediately. The bridge cannot read an entity's whole NBT, so the snapshot holds what the Bukkit
 * API exposes: position and look, motion, the name, the common flags, fire and freezing, tags, health, absorption, the
 * AI flags, potion effects, the equipment, age, and a dropped item's stack. An entity's data this does not cover (a
 * villager's trades, the inner state of a mob) is not copied.
 */
final class McsEntitySnapshot implements EntitySnapshot {
    private final EntityType type;
    private final Map<String, Object> data = new LinkedHashMap<>();

    McsEntitySnapshot(EntityType type) {
        this.type = type;
    }

    /** Entities made by {@code copy()} / {@code World.createEntity} that no world holds yet, and what they will be. */
    private static final Map<Entity, McsEntitySnapshot> PENDING = java.util.Collections.synchronizedMap(new java.util.WeakHashMap<>());

    /** A snapshot of a default entity of {@code type} at {@code loc}. */
    static McsEntitySnapshot ofType(EntityType type, Location loc) {
        McsEntitySnapshot s = new McsEntitySnapshot(type);
        s.data.put("Pos", new double[] {loc.getX(), loc.getY(), loc.getZ()});
        s.data.put("Rotation", new float[] {loc.getYaw(), loc.getPitch()});
        return s;
    }

    /** Decode the supported subset without interpreting commands, UUIDs or nested entity data. */
    static McsEntitySnapshot fromData(Map<String, Object> fields) {
        if (!(fields.get("id") instanceof String id)) throw new IllegalArgumentException("Missing entity ID");
        var key = org.bukkit.NamespacedKey.fromString(id);
        var type = key == null ? null : org.bukkit.Registry.ENTITY_TYPE.get(key);
        if (type == null || !type.isSpawnable() || type == EntityType.ITEM) {
            throw new IllegalArgumentException("Unsupported snapshot type: " + id);
        }
        var snapshot = ofType(type, new Location(null, 0, 0, 0));
        for (var field : fields.entrySet()) {
            String name = field.getKey();
            Object value = field.getValue();
            switch (name) {
                case "id" -> { }
                case "Motion", "Pos", "Rotation" -> {
                    int size = name.equals("Rotation") ? 2 : 3;
                    if (!(value instanceof List<?> list) || list.size() != size) throw new IllegalArgumentException(name);
                    double[] vector = new double[size];
                    for (int i = 0; i < size; i++) {
                        if (!(list.get(i) instanceof Number number) || !Double.isFinite(number.doubleValue())) {
                            throw new IllegalArgumentException(name);
                        }
                        vector[i] = number.doubleValue();
                    }
                    if (size == 2) {
                        float yaw = (float) vector[0], pitch = (float) vector[1];
                        if (!Float.isFinite(yaw) || !Float.isFinite(pitch)) throw new IllegalArgumentException(name);
                        snapshot.data.put(name, new float[] {yaw, pitch});
                    } else if (name.equals("Motion")) {
                        snapshot.data.put(name, new Vector(vector[0], vector[1], vector[2]));
                    } else {
                        snapshot.data.put(name, vector);
                    }
                }
                case "CustomName" -> {
                    if (!(value instanceof String)) throw new IllegalArgumentException(name);
                    snapshot.data.put(name, value);
                }
                case "Health" -> {
                    if (!(value instanceof Number n) || !Float.isFinite(n.floatValue()) || n.doubleValue() < 0) {
                        throw new IllegalArgumentException(name);
                    }
                    snapshot.data.put(name, n.doubleValue());
                }
                case "Age", "Fire" -> {
                    if (!(value instanceof Integer || value instanceof Short)) throw new IllegalArgumentException(name);
                    snapshot.data.put(name, ((Number) value).intValue());
                }
                case "AgeLocked", "CustomNameVisible", "Glowing", "Silent", "NoGravity",
                        "Invulnerable", "NoAI", "PersistenceRequired" -> {
                    if (!(value instanceof Byte b) || (b != 0 && b != 1)) throw new IllegalArgumentException(name);
                    snapshot.data.put(name, b != 0);
                }
                default -> throw new IllegalArgumentException("Unsupported snapshot field: " + name);
            }
        }
        return snapshot;
    }

    /** The egg's eventual spawn point and UUID are supplied by the game, never by the source entity. */
    Map<String, Object> eggData() {
        Map<String, Object> out = new LinkedHashMap<>();
        out.put("id", type.getKey().toString());
        if (data.get("CustomName") instanceof String text) {
            if (text.getBytes(java.nio.charset.StandardCharsets.UTF_8).length > 1024) {
                throw new IllegalArgumentException("Custom name too long");
            }
            out.put("CustomName", text);
        }
        for (String flag : List.of("CustomNameVisible", "PersistenceRequired", "AgeLocked")) {
            if (data.get(flag) instanceof Boolean on) out.put(flag, (byte) (on ? 1 : 0));
        }
        if (data.get("Age") instanceof Integer age) {
            if (age == Integer.MIN_VALUE) throw new IllegalArgumentException("Invalid age");
            out.put("Age", age);
        }
        if (data.get("Health") instanceof Double health) {
            if (!(health.floatValue() > 0) || !Float.isFinite(health.floatValue())) {
                throw new IllegalArgumentException("Invalid health");
            }
            out.put("Health", health.floatValue());
        }
        if (data.get("Motion") instanceof Vector velocity) {
            velocity.checkFinite();
            var motion = List.of(velocity.getX(), velocity.getY(), velocity.getZ());
            if (motion.stream().anyMatch(n -> Math.abs(n) > 10)) throw new IllegalArgumentException("Invalid motion");
            out.put("Motion", motion);
        }
        for (String key : List.of("Tags", "Effects", "Equipment", "Glowing", "Silent", "NoGravity",
                "Invulnerable", "NoAI", "CanPickUpLoot", "AbsorptionAmount", "Fire", "TicksFrozen")) {
            Object value = data.get(key);
            if (Boolean.TRUE.equals(value) || value instanceof Number n && n.doubleValue() > 0
                    || value instanceof List<?> l && !l.isEmpty() || value instanceof Map<?, ?> m && !m.isEmpty()) {
                throw new IllegalArgumentException("Unsupported egg property: " + key);
            }
        }
        return out;
    }

    /** An entity that is in no world yet; {@code World.addEntity} spawns it from the snapshot. */
    Entity pending(McsServer server) {
        return pending(server, 0);
    }

    private McsEntitySnapshot copy() {
        var copy = new McsEntitySnapshot(type);
        // Store changes by replacement only; never mutate a captured vector/list in place.
        copy.data.putAll(data);
        return copy;
    }

    Entity pending(McsServer server, int dimension) {
        double[] p = get("Pos");
        Class<? extends Entity> cls = type.getEntityClass();
        boolean living = cls != null && LivingEntity.class.isAssignableFrom(cls);
        String key = type.getKey().toString();
        var pos = new Dto.Pos(p[0], p[1], p[2]);
        Entity detached = Entities.typed(living ? McsLiving.detached(server, key, pos, dimension)
                : McsEntity.detached(server, key, pos, dimension), key);
        PENDING.put(detached, copy());
        return detached;
    }

    /** Spawns the pending entity {@code e} in {@code world} (null when {@code e} was not made by a copy). */
    static Entity spawnPending(World world, Entity e) {
        McsEntitySnapshot s = PENDING.remove(e);
        if (s == null) return null;
        double[] p = s.get("Pos");
        float[] r = s.get("Rotation");
        return s.createEntity(new Location(world, p[0], p[1], p[2], r[0], r[1]));
    }

    /** Pending typed entities have no core ID. Keep their changes local until addEntity. */
    static Object pendingOperation(Entity entity, String name, Object[] args) {
        var pending = PENDING.get(entity);
        if (pending == null) return SpeciesApi.NONE;
        var fields = pending.data;
        switch (name) {
            case "isDead": return false;
            case "getAsString": return pending.getAsString();
            case "createSnapshot": return pending.copy();
            case "getCustomName": return fields.get("CustomName");
            case "setCustomName": fields.put("CustomName", args[0]); return null;
            case "getHealth": return fields.getOrDefault("Health", SpeciesApi.NONE);
            case "getMaxHealth": return fields.getOrDefault("MaxHealth", SpeciesApi.NONE);
            case "setHealth": {
                if (!(fields.get("MaxHealth") instanceof Double max)) return SpeciesApi.NONE;
                double health = (double) args[0];
                if (!Double.isFinite(health) || health < 0 || health > max) throw new IllegalArgumentException("Invalid health");
                fields.put("Health", health);
                return null;
            }
            case "getAge": return fields.getOrDefault("Age", 0);
            case "setAge": fields.put("Age", args[0]); return null;
            case "isAdult": return (int) fields.getOrDefault("Age", 0) >= 0;
            case "setBaby": fields.put("Age", -24000); return null;
            case "setAdult": fields.put("Age", 0); return null;
            case "getAgeLock": return fields.getOrDefault("AgeLocked", false);
            case "setAgeLock": fields.put("AgeLocked", args[0]); return null;
            case "getVelocity": return fields.get("Motion") instanceof Vector motion ? motion.clone() : new Vector();
            case "setVelocity": {
                var velocity = (Vector) args[0];
                velocity.checkFinite();
                fields.put("Motion", velocity.clone());
                return null;
            }
            default: return SpeciesApi.NONE;
        }
    }

    /** The snapshot of {@code e}, or null for a player (players cannot be copied). */
    static McsEntitySnapshot of(Entity e) {
        if (e instanceof Player) return null;
        McsEntitySnapshot s = new McsEntitySnapshot(e.getType());
        Location l = e.getLocation();
        s.data.put("Pos", new double[] {l.getX(), l.getY(), l.getZ()});
        s.data.put("Rotation", new float[] {l.getYaw(), l.getPitch()});
        s.read(() -> s.data.put("Motion", e.getVelocity().clone()));
        s.read(() -> s.data.put("CustomName", e.getCustomName()));
        s.read(() -> s.data.put("CustomNameVisible", e.isCustomNameVisible()));
        s.read(() -> s.data.put("Glowing", e.isGlowing()));
        s.read(() -> s.data.put("Silent", e.isSilent()));
        s.read(() -> s.data.put("NoGravity", !e.hasGravity()));
        s.read(() -> s.data.put("Invulnerable", e.isInvulnerable()));
        s.read(() -> s.data.put("Fire", e.getFireTicks()));
        s.read(() -> s.data.put("TicksFrozen", e.getFreezeTicks()));
        s.read(() -> s.data.put("Persistent", e.isPersistent()));
        s.read(() -> s.data.put("Tags", new ArrayList<>(e.getScoreboardTags())));
        if (e instanceof Item item) {
            s.read(() -> s.data.put("Item", item.getItemStack().clone()));
            s.read(() -> s.data.put("PickupDelay", item.getPickupDelay()));
        }
        if (e instanceof Ageable a) {
            s.read(() -> s.data.put("Age", a.getAge()));
            s.read(() -> s.data.put("AgeLocked", a.getAgeLock()));
        }
        if (e instanceof LivingEntity le) {
            s.read(() -> s.data.put("Health", le.getHealth()));
            s.read(() -> {
                AttributeInstance max = le.getAttribute(Attribute.MAX_HEALTH);
                if (max != null) s.data.put("MaxHealth", max.getBaseValue());
            });
            s.read(() -> s.data.put("AbsorptionAmount", le.getAbsorptionAmount()));
            s.read(() -> s.data.put("NoAI", !le.hasAI()));
            s.read(() -> s.data.put("Collidable", le.isCollidable()));
            s.read(() -> s.data.put("CanPickUpLoot", le.getCanPickupItems()));
            s.read(() -> s.data.put("PersistenceRequired", !le.getRemoveWhenFarAway()));
            s.read(() -> s.data.put("Effects", new ArrayList<>(le.getActivePotionEffects())));
            s.read(() -> {
                EntityEquipment eq = le.getEquipment();
                if (eq == null) return;
                Map<EquipmentSlot, ItemStack> gear = new LinkedHashMap<>();
                for (EquipmentSlot slot : new EquipmentSlot[] {EquipmentSlot.HEAD, EquipmentSlot.CHEST, EquipmentSlot.LEGS,
                        EquipmentSlot.FEET, EquipmentSlot.HAND, EquipmentSlot.OFF_HAND}) {
                    ItemStack item = eq.getItem(slot);
                    if (item != null && !item.getType().isAir()) gear.put(slot, item.clone());
                }
                s.data.put("Equipment", gear);
            });
        }
        return s;
    }

    /** Reads one property; one the entity does not offer is left out. */
    private void read(Runnable r) {
        try {
            r.run();
        } catch (UnsupportedOperationException | IllegalStateException | IllegalArgumentException ignored) {
            // not part of what this entity can tell
        }
    }

    private void apply(Runnable r) {
        try {
            r.run();
        } catch (RuntimeException ignored) {
            // a property that was not captured, or one this entity does not take
        }
    }

    @SuppressWarnings("unchecked")
    private <T> T get(String key) {
        return (T) data.get(key);
    }

    @Override public EntityType getEntityType() { return type; }

    @Override
    public Entity createEntity(World world) {
        if (!(world instanceof McsWorld target)) throw new IllegalArgumentException("World required");
        return pending(target.server(), target.dimension());
    }

    @Override
    public Entity createEntity(Location loc) {
        if (loc == null || loc.getWorld() == null) throw new IllegalArgumentException("location needs a world");
        Entity e;
        if (type == EntityType.ITEM) {
            e = loc.getWorld().dropItem(loc, ((ItemStack) data.get("Item")).clone());
        } else {
            e = loc.getWorld().spawnEntity(loc, type);
        }
        applyTo(e);
        return e;
    }

    /** Puts the snapshot's data on {@code e} (the position is the spawn's). */
    void applyTo(Entity e) {
        if (data.containsKey("Motion")) apply(() -> e.setVelocity(get("Motion")));
        if (data.get("CustomName") != null) apply(() -> e.setCustomName(get("CustomName")));
        apply(() -> e.setCustomNameVisible(get("CustomNameVisible")));
        apply(() -> e.setGlowing(get("Glowing")));
        apply(() -> e.setSilent(get("Silent")));
        apply(() -> e.setGravity(!(Boolean) data.get("NoGravity")));
        apply(() -> e.setInvulnerable(get("Invulnerable")));
        apply(() -> e.setFireTicks(get("Fire")));
        apply(() -> e.setFreezeTicks(get("TicksFrozen")));
        apply(() -> e.setPersistent(get("Persistent")));
        List<String> tags = get("Tags");
        if (tags != null) for (String t : tags) apply(() -> e.addScoreboardTag(t));
        if (e instanceof Item item && data.containsKey("Item")) {
            apply(() -> item.setItemStack(get("Item")));
            apply(() -> item.setPickupDelay(get("PickupDelay")));
        }
        if (e instanceof Ageable a && data.containsKey("Age")) {
            apply(() -> a.setAge(get("Age")));
            apply(() -> a.setAgeLock(get("AgeLocked")));
        }
        if (e instanceof LivingEntity le && data.containsKey("Health")) {
            apply(() -> {
                AttributeInstance max = le.getAttribute(Attribute.MAX_HEALTH);
                if (max != null && data.containsKey("MaxHealth")) max.setBaseValue((Double) data.get("MaxHealth"));
            });
            apply(() -> le.setHealth(Math.min((Double) data.get("Health"), le.getAttribute(Attribute.MAX_HEALTH).getValue())));
            apply(() -> le.setAbsorptionAmount(get("AbsorptionAmount")));
            apply(() -> le.setAI(!(Boolean) data.get("NoAI")));
            apply(() -> le.setCollidable(get("Collidable")));
            apply(() -> le.setCanPickupItems(get("CanPickUpLoot")));
            apply(() -> le.setRemoveWhenFarAway(!(Boolean) data.get("PersistenceRequired")));
            List<PotionEffect> effects = get("Effects");
            if (effects != null) for (PotionEffect fx : effects) apply(() -> le.addPotionEffect(fx));
            Map<EquipmentSlot, ItemStack> gear = get("Equipment");
            if (gear != null) {
                EntityEquipment eq = le.getEquipment();
                if (eq != null) for (Map.Entry<EquipmentSlot, ItemStack> g : gear.entrySet()) {
                    apply(() -> eq.setItem(g.getKey(), g.getValue().clone()));
                }
            }
        }
    }

    /** SNBT of what the snapshot holds (the entity id, position, motion, rotation and the simple fields). */
    @Override
    public String getAsString() {
        StringBuilder b = new StringBuilder("{id:\"").append(type.getKey()).append('"');
        double[] p = get("Pos");
        b.append(",Pos:[").append(p[0]).append("d,").append(p[1]).append("d,").append(p[2]).append("d]");
        Vector m = get("Motion");
        if (m != null) b.append(",Motion:[").append(m.getX()).append("d,").append(m.getY()).append("d,").append(m.getZ()).append("d]");
        float[] r = get("Rotation");
        b.append(",Rotation:[").append(r[0]).append("f,").append(r[1]).append("f]");
        String name = get("CustomName");
        if (name != null) b.append(",CustomName:'").append(name.replace("\\", "\\\\").replace("'", "\\'")).append('\'');
        for (String flag : new String[] {"AgeLocked", "CustomNameVisible", "Glowing", "Silent", "NoGravity", "Invulnerable", "NoAI", "PersistenceRequired"}) {
            Object v = data.get(flag);
            if (v instanceof Boolean on && on) b.append(',').append(flag).append(":1b");
        }
        if (data.get("Fire") instanceof Integer fire) b.append(",Fire:").append(fire).append('s');
        if (data.get("Health") instanceof Double health) b.append(",Health:").append(health).append('f');
        if (data.get("Age") instanceof Integer age) b.append(",Age:").append(age);
        return b.append('}').toString();
    }

    @Override public String toString() { return "McsEntitySnapshot{" + getAsString() + "}"; }
}
