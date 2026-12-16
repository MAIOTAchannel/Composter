package dev.composter.bridge;

import java.util.Collections;
import java.util.Set;

import org.bukkit.Keyed;
import org.bukkit.NamespacedKey;
import org.bukkit.Tag;

/** A tag with fixed members (the block and item tags of the data pack, as {@link org.bukkit.Material}s). */
final class McsTag<T extends Keyed> implements Tag<T> {
    private final NamespacedKey key;
    private final Set<T> values;

    McsTag(NamespacedKey key, Set<T> values) {
        this.key = key;
        this.values = Collections.unmodifiableSet(values);
    }

    @Override public boolean isTagged(T item) { return values.contains(item); }
    @Override public Set<T> getValues() { return values; }
    @Override public NamespacedKey getKey() { return key; }

    @Override
    public String toString() {
        return "McsTag{" + key + ", " + values.size() + " values}";
    }
}
