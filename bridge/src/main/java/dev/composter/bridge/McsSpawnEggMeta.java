package dev.composter.bridge;

import java.util.Map;
import java.util.Set;

import org.bukkit.Material;
import org.bukkit.entity.EntitySnapshot;
import org.bukkit.entity.EntityType;
import org.bukkit.inventory.meta.SpawnEggMeta;

/** A same-species, restricted TypedEntityData component, never arbitrary entity NBT. */
final class McsSpawnEggMeta extends McsItemMeta implements SpawnEggMeta {
    private static final String DATA = "minecraft:entity_data";
    private static final Set<String> FIELDS = Set.of("id", "Age", "AgeLocked", "Health", "Motion",
            "CustomName", "CustomNameVisible", "PersistenceRequired");
    private final Material egg;

    McsSpawnEggMeta(Material egg) { this.egg = egg; }
    private McsSpawnEggMeta(McsSpawnEggMeta other) { super(other); this.egg = other.egg; }
    @Override public McsSpawnEggMeta clone() { return new McsSpawnEggMeta(this); }

    boolean appliesTo(Material material) {
        return material == egg || !components.containsKey(DATA);
    }

    // SpawnEggMeta marks BOTH legacy methods @Contract("... -> fail").
    @Override public EntityType getSpawnedType() {
        throw new UnsupportedOperationException("The item material determines the spawn egg type");
    }
    @Override public void setSpawnedType(EntityType type) {
        throw new UnsupportedOperationException("The item material determines the spawn egg type");
    }

    @Override
    @SuppressWarnings("unchecked")
    public EntitySnapshot getSpawnedEntity() {
        Object raw = components.get(DATA);
        if (raw == null) return null;
        if (!(raw instanceof Map<?, ?> data) || !FIELDS.containsAll(data.keySet())) {
            throw new IllegalStateException("Unsupported spawn egg data");
        }
        var snapshot = McsEntitySnapshot.fromData((Map<String, Object>) data);
        if (McsItemFactory.INSTANCE.getSpawnEgg(snapshot.getEntityType()) != egg) {
            throw new IllegalStateException("Entity type differs from the egg");
        }
        return snapshot;
    }

    @Override
    public void setSpawnedEntity(EntitySnapshot snapshot) {
        if (!(snapshot instanceof McsEntitySnapshot source) ||
                McsItemFactory.INSTANCE.getSpawnEgg(source.getEntityType()) != egg) {
            throw new IllegalArgumentException("Expected a snapshot of the egg's own species");
        }
        // Refuse to overwrite an unmodelled or explicitly removed entity component.
        if (components.containsKey("!" + DATA)) throw new IllegalStateException("Entity component removed");
        getSpawnedEntity();
        components.put(DATA, source.eggData());
    }
}
