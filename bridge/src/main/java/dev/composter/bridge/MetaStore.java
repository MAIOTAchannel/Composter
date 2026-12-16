package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

import org.bukkit.metadata.MetadataValue;
import org.bukkit.plugin.Plugin;

/** In-memory {@code Metadatable} storage (key to plugin to value) shared by entities. */
final class MetaStore {
    private final Map<String, Map<Plugin, MetadataValue>> values = new ConcurrentHashMap<>();

    void set(String key, MetadataValue value) {
        if (value == null) throw new IllegalArgumentException("value cannot be null");
        if (value.getOwningPlugin() == null) throw new IllegalArgumentException("Plugin cannot be null");
        values.computeIfAbsent(key, k -> new ConcurrentHashMap<>()).put(value.getOwningPlugin(), value);
    }

    List<MetadataValue> get(String key) {
        Map<Plugin, MetadataValue> m = values.get(key);
        return m == null ? new ArrayList<>() : new ArrayList<>(m.values());
    }

    boolean has(String key) {
        Map<Plugin, MetadataValue> m = values.get(key);
        return m != null && !m.isEmpty();
    }

    void remove(String key, Plugin plugin) {
        Map<Plugin, MetadataValue> m = values.get(key);
        if (m == null) return;
        m.remove(plugin);
        if (m.isEmpty()) values.remove(key);
    }
}
