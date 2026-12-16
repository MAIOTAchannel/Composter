package dev.composter.bridge;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

import org.bukkit.Location;
import org.bukkit.entity.Entity;

/**
 * Detached view of a spawn candidate or an entity added by the plugin.
 * Existing candidates export only supported edits and expire after transformation.
 * Added entities support age through the separate template mob output.
 */
final class StructureEntity implements InvocationHandler, AutoCloseable {
    private static final int BABY_START_AGE = -24000;
    private static final int BREED_COOLDOWN = 6000;
    private final Thread owner = Thread.currentThread();
    private final Entity original;
    private final Map<String, Object> fields;
    private final boolean addition;
    private final Map<String, Object> edits = new LinkedHashMap<>();
    private boolean closed;

    StructureEntity(Entity original, Map<String, Object> fields) {
        this(original, fields, false);
    }

    static StructureEntity addition(Entity original, Map<String, Object> fields) {
        return new StructureEntity(original, fields, true);
    }

    private StructureEntity(Entity original, Map<String, Object> fields, boolean addition) {
        this.original = original;
        this.fields = fields;
        this.addition = addition;
    }

    Entity view() {
        Class<?> api = original.getType().getEntityClass();
        if (api == null || !api.isInterface()) api = Entity.class;
        return (Entity) Proxy.newProxyInstance(Entity.class.getClassLoader(), new Class<?>[] {api}, this);
    }

    @Override public void close() { closed = true; }

    String changes() {
        return edits.isEmpty() ? null : Nbt.toHex(Nbt.write(edits));
    }

    void applyTo(Map<String, Object> target) { target.putAll(edits); }

    private org.bukkit.Registry<?> variants() {
        return switch (original.getType()) {
            case CHICKEN -> org.bukkit.Registry.CHICKEN_VARIANT;
            case COW -> org.bukkit.Registry.COW_VARIANT;
            case PIG -> org.bukkit.Registry.PIG_VARIANT;
            default -> null;
        };
    }

    private Object field(String key) { return edits.getOrDefault(key, fields.get(key)); }

    static void validateAge(int age) {
        if (age < BABY_START_AGE || age > BREED_COOLDOWN) {
            throw new IllegalArgumentException("Generation entity age must be between -24000 and 6000 ticks");
        }
    }

    private Object ageOperation(Object proxy, Method method, Object[] args) throws Throwable {
        if (!addition) return Unhandled.call(proxy, method, args);
        int age = field("Age") instanceof Integer ticks ? ticks : 0;
        return switch (method.getName()) {
            case "getAge" -> age;
            case "isAdult" -> age >= 0;
            case "canBreed" -> age == 0 && !flag("AgeLocked");
            case "setAge" -> {
                int requested = (int) args[0];
                validateAge(requested);
                edits.put("Age", requested);
                yield null;
            }
            case "setBaby" -> {
                if (age >= 0) edits.put("Age", BABY_START_AGE);
                yield null;
            }
            case "setAdult" -> {
                if (age < 0) edits.put("Age", 0);
                yield null;
            }
            case "setBreed" -> {
                if ((boolean) args[0]) edits.put("Age", 0);
                else if (age >= 0) edits.put("Age", BREED_COOLDOWN);
                yield null;
            }
            default -> Unhandled.call(proxy, method, args);
        };
    }

    private Object livestock(String method, Object[] args) {
        int age = field("Age") instanceof Integer n ? n : 0;
        double max = original.getType() == org.bukkit.entity.EntityType.CHICKEN ? 4.0 : 10.0;
        switch (method) {
            case "getHealth": return field("Health") instanceof Number n ? n.doubleValue() : max;
            case "setHealth": {
                double value = (double) args[0];
                // A dead candidate is excluded through the transformer's veto, not a Health patch.
                if (!((float) value > 0 && value <= max)) throw new IllegalArgumentException("Invalid generated health");
                edits.put("Health", (float) value);
                return null;
            }
            case "getAge": return age;
            case "isAdult": return age >= 0;
            case "setBaby": if (age >= 0) edits.put("Age", BABY_START_AGE); return null;
            case "setAdult": if (age < 0) edits.put("Age", 0); return null;
            case "setAge": {
                int value = (int) args[0];
                validateAge(value);
                edits.put("Age", value);
                return null;
            }
            case "canBreed": return age == 0 && !flag("AgeLocked");
            case "setBreed": {
                if ((boolean) args[0]) edits.put("Age", 0);
                else if (age >= 0) edits.put("Age", BREED_COOLDOWN);
                return null;
            }
            default: return SpeciesApi.NONE;
        }
    }

    private boolean flag(String key) { return field(key) instanceof Number n && n.byteValue() != 0; }

    private Object setFlag(String key, boolean value) {
        edits.put(key, (byte) (value ? 1 : 0));
        return null;
    }

    private Set<String> tags() {
        Set<String> out = new LinkedHashSet<>();
        if (field("Tags") instanceof List<?> list) {
            for (Object tag : list) if (tag instanceof String text) out.add(text);
        }
        return out;
    }

    private boolean tag(String text, boolean add) {
        if (text == null || text.length() > 256) throw new IllegalArgumentException("Invalid entity tag");
        Set<String> tags = tags();
        if (add ? tags.size() >= 1024 || !tags.add(text) : !tags.remove(text)) return false;
        edits.put("Tags", new ArrayList<>(tags));
        return true;
    }

    @Override public Object invoke(Object proxy, Method method, Object[] args) throws Throwable {
        if (Thread.currentThread() != owner || closed) {
            throw new IllegalStateException("Generated entity is only valid in its transformer");
        }
        if (original.getType() == org.bukkit.entity.EntityType.COW
                || original.getType() == org.bukkit.entity.EntityType.PIG
                || original.getType() == org.bukkit.entity.EntityType.CHICKEN) {
            Object result = livestock(method.getName(), args);
            if (result != SpeciesApi.NONE) return result;
        }
        return switch (method.getName()) {
            case "getType" -> original.getType();
            case "getUniqueId" -> original.getUniqueId();
            case "getLocation" -> args == null ? original.getLocation() : original.getLocation((Location) args[0]);
            case "getWorld" -> null;
            case "isValid", "isDead" -> false;
            case "toString" -> original.toString();
            case "hashCode" -> original.hashCode();
            case "equals" -> proxy == args[0];
            case "getCustomName" -> {
                Object name = field("CustomName");
                if (name instanceof Map<?, ?> component) name = component.get("text");
                yield name instanceof String text && !text.isEmpty() ? text : null;
            }
            case "setCustomName" -> {
                String name = args[0] == null ? "" : (String) args[0];
                if (name.length() > 256) throw new IllegalArgumentException("Entity name exceeds 256 characters");
                edits.put("CustomName", name);
                yield null;
            }
            case "getVariant" -> {
                var registry = variants();
                if (registry == null) yield Unhandled.call(proxy, method, args);
                String key = StructureAdditions.variant(field("variant") instanceof String s ? s : "temperate");
                yield registry.get(org.bukkit.NamespacedKey.fromString(key));
            }
            case "setVariant" -> {
                if (variants() == null) yield Unhandled.call(proxy, method, args);
                var variant = (org.bukkit.Keyed) java.util.Objects.requireNonNull(args[0], "variant");
                edits.put("variant", StructureAdditions.variant(variant.getKey().toString()));
                yield null;
            }
            case "isCustomNameVisible" -> flag("CustomNameVisible");
            case "setCustomNameVisible" -> setFlag("CustomNameVisible", (boolean) args[0]);
            case "isSilent" -> flag("Silent");
            case "setSilent" -> setFlag("Silent", (boolean) args[0]);
            case "isInvulnerable" -> flag("Invulnerable");
            case "setInvulnerable" -> setFlag("Invulnerable", (boolean) args[0]);
            case "isGlowing" -> flag("Glowing");
            case "setGlowing" -> setFlag("Glowing", (boolean) args[0]);
            case "hasGravity" -> !flag("NoGravity");
            case "setGravity" -> setFlag("NoGravity", !(boolean) args[0]);
            case "hasAI" -> !flag("NoAI");
            case "setAI" -> setFlag("NoAI", !(boolean) args[0]);
            case "getCanPickupItems" -> flag("CanPickUpLoot");
            case "setCanPickupItems" -> setFlag("CanPickUpLoot", (boolean) args[0]);
            case "getRemoveWhenFarAway" -> !flag("PersistenceRequired");
            case "setRemoveWhenFarAway" -> setFlag("PersistenceRequired", !(boolean) args[0]);
            case "getScoreboardTags" -> Collections.unmodifiableSet(tags());
            case "addScoreboardTag" -> tag((String) args[0], true);
            case "removeScoreboardTag" -> tag((String) args[0], false);
            case "getAge", "setAge", "isAdult", "setBaby", "setAdult", "canBreed", "setBreed" ->
                    ageOperation(proxy, method, args);
            default -> Unhandled.call(proxy, method, args);
        };
    }
}
