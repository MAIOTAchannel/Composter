package dev.composter.bridge;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;

import org.bukkit.NamespacedKey;
import org.bukkit.persistence.PersistentDataAdapterContext;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.persistence.PersistentDataType;

/**
 * A {@link PersistentDataContainer} over an NBT compound ({@code "namespace:key"} to NBT value, the layout of the
 * {@code PublicBukkitValues} compound). On an item it is stored in the stack's {@code minecraft:custom_data} component
 * and so survives the trip through the core's slots and the world save.
 */
final class McsPdc implements PersistentDataContainer {
    private final Map<String, Object> values;
    private final PersistentDataAdapterContext context = () -> new McsPdc(new LinkedHashMap<>());

    McsPdc(Map<String, Object> values) {
        this.values = values;
    }

    Map<String, Object> raw() {
        return values;
    }

    @Override
    public <P, C> void set(NamespacedKey key, PersistentDataType<P, C> type, C value) {
        Objects.requireNonNull(key, "The provided key for the custom value was null");
        Objects.requireNonNull(type, "The provided type for the custom value was null");
        Objects.requireNonNull(value, "The provided value for the custom value was null");
        P primitive = type.toPrimitive(value, context);
        values.put(key.toString(), toNbt(primitive));
    }

    @Override
    public <P, C> boolean has(NamespacedKey key, PersistentDataType<P, C> type) {
        Objects.requireNonNull(key, "The provided key for the custom value was null");
        Objects.requireNonNull(type, "The provided type for the custom value was null");
        Object v = values.get(key.toString());
        return v != null && fits(v, type.getPrimitiveType());
    }

    @Override
    public boolean has(NamespacedKey key) {
        Objects.requireNonNull(key, "The provided key for the custom value was null");
        return values.containsKey(key.toString());
    }

    @Override
    public <P, C> C get(NamespacedKey key, PersistentDataType<P, C> type) {
        Objects.requireNonNull(key, "The provided key for the custom value was null");
        Objects.requireNonNull(type, "The provided type for the custom value was null");
        Object v = values.get(key.toString());
        if (v == null) return null;
        if (!fits(v, type.getPrimitiveType())) {
            throw new IllegalArgumentException("The found object is of the type " + v.getClass().getSimpleName()
                    + ", which is not storable as " + type.getPrimitiveType().getSimpleName());
        }
        return type.fromPrimitive(type.getPrimitiveType().cast(fromNbt(v, type.getPrimitiveType())), context);
    }

    @Override
    public <P, C> C getOrDefault(NamespacedKey key, PersistentDataType<P, C> type, C defaultValue) {
        C c = get(key, type);
        return c != null ? c : defaultValue;
    }

    @Override
    public Set<NamespacedKey> getKeys() {
        Set<NamespacedKey> out = new LinkedHashSet<>();
        for (String k : values.keySet()) {
            NamespacedKey nk = NamespacedKey.fromString(k);
            if (nk != null) out.add(nk);
        }
        return out;
    }

    @Override
    public void remove(NamespacedKey key) {
        Objects.requireNonNull(key, "The provided key for the custom value was null");
        values.remove(key.toString());
    }

    @Override
    public boolean isEmpty() {
        return values.isEmpty();
    }

    @Override
    public void copyTo(PersistentDataContainer other, boolean replace) {
        Objects.requireNonNull(other, "The target container cannot be null");
        if (!(other instanceof McsPdc target)) {
            throw new IllegalArgumentException("Cannot copy to a foreign container " + other.getClass());
        }
        for (Map.Entry<String, Object> e : values.entrySet()) {
            if (replace || !target.values.containsKey(e.getKey())) target.values.put(e.getKey(), Nbt.copy(e.getValue()));
        }
    }

    @Override
    public PersistentDataAdapterContext getAdapterContext() {
        return context;
    }

    @Override
    public boolean equals(Object o) {
        return o instanceof McsPdc p && Nbt.same(values, p.values);
    }

    @Override
    public int hashCode() {
        return values.keySet().hashCode();
    }

    @Override
    public String toString() {
        return "McsPdc" + values.keySet();
    }

    // ---- primitive <-> NBT ----

    private static boolean fits(Object nbt, Class<?> primitive) {
        if (primitive == Byte.class) return nbt instanceof Byte;
        if (primitive == Short.class) return nbt instanceof Short;
        if (primitive == Integer.class) return nbt instanceof Integer;
        if (primitive == Long.class) return nbt instanceof Long;
        if (primitive == Float.class) return nbt instanceof Float;
        if (primitive == Double.class) return nbt instanceof Double;
        if (primitive == String.class) return nbt instanceof String;
        if (primitive == byte[].class) return nbt instanceof byte[];
        if (primitive == int[].class) return nbt instanceof int[];
        if (primitive == long[].class) return nbt instanceof long[];
        if (primitive == PersistentDataContainer.class) return nbt instanceof Map;
        if (primitive == PersistentDataContainer[].class) return nbt instanceof List;
        if (primitive == List.class) return nbt instanceof List;
        return false;
    }

    private static Object toNbt(Object primitive) {
        if (primitive instanceof McsPdc p) return Nbt.copy(p.values);
        if (primitive instanceof PersistentDataContainer) {
            throw new IllegalArgumentException("Cannot store a foreign container " + primitive.getClass());
        }
        if (primitive instanceof PersistentDataContainer[] a) {
            List<Object> out = new ArrayList<>();
            for (PersistentDataContainer c : a) out.add(toNbt(c));
            return out;
        }
        if (primitive instanceof List<?> l) {
            List<Object> out = new ArrayList<>();
            for (Object o : l) out.add(toNbt(o));
            return out;
        }
        if (primitive instanceof byte[] a) return a.clone();
        if (primitive instanceof int[] a) return a.clone();
        if (primitive instanceof long[] a) return a.clone();
        if (primitive instanceof Byte || primitive instanceof Short || primitive instanceof Integer
                || primitive instanceof Long || primitive instanceof Float || primitive instanceof Double
                || primitive instanceof String) {
            return primitive;
        }
        throw new IllegalArgumentException("Could not store a " + primitive.getClass() + " in a persistent data container");
    }

    @SuppressWarnings("unchecked")
    private Object fromNbt(Object nbt, Class<?> primitive) {
        if (primitive == PersistentDataContainer.class) return new McsPdc((Map<String, Object>) Nbt.copy(nbt));
        if (primitive == PersistentDataContainer[].class) {
            List<Object> l = (List<Object>) nbt;
            PersistentDataContainer[] out = new PersistentDataContainer[l.size()];
            for (int i = 0; i < out.length; i++) out[i] = new McsPdc((Map<String, Object>) Nbt.copy(l.get(i)));
            return out;
        }
        if (primitive == List.class) {
            List<Object> out = new ArrayList<>();
            for (Object o : (List<Object>) nbt) out.add(o instanceof Map<?, ?> ? new McsPdc((Map<String, Object>) Nbt.copy(o)) : Nbt.copy(o));
            return out;
        }
        return Nbt.copy(nbt);
    }
}
