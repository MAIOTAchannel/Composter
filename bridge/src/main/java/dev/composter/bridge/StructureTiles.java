package dev.composter.bridge;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.bukkit.Material;
import org.bukkit.block.Barrel;
import org.bukkit.block.BlockState;
import org.bukkit.block.Chest;
import org.bukkit.block.Dispenser;
import org.bukkit.block.Dropper;
import org.bukkit.block.Hopper;
import org.bukkit.block.data.BlockData;

/**
 * Detached container metadata for a single placement. No live inventories,
 * loot resolution or world calls: snapshots decode fixed items only on demand.
 * Only snapshots obtained from the region have an update target.
 */
final class StructureTiles {
    private final StructureRegion region;
    private final java.util.concurrent.atomic.AtomicBoolean active = new java.util.concurrent.atomic.AtomicBoolean(true);
    private final Map<Integer, Map<String, Object>> rows = new LinkedHashMap<>();
    private final Map<String, Object> changes = new LinkedHashMap<>();
    private static final class Source {
        final int origin;
        final Map<String, Object> tags;
        final Map<String, Object> values;
        final boolean emptyPdc;
        final boolean simple;
        final McsPdc pdc;
        // Identity, not merely material, distinguishes a replacement at the same
        // position. A successful update advances only its own revision.
        Map<String, Object> expected;
        StructureInventory inventory;

        @SuppressWarnings("unchecked")
        Source(int origin, Map<String, Object> expected, BlockState base, Map<String, Object> input) {
            this.origin = origin;
            this.expected = expected;
            tags = Nbt.copyMap(input);
            values = tags.get("PublicBukkitValues") instanceof Map<?, ?> map
                    ? (Map<String, Object>) map : new LinkedHashMap<>();
            emptyPdc = values.isEmpty() && tags.containsKey("PublicBukkitValues");
            pdc = new McsPdc(values);
            simple = StructureInventory.supports(base.getBlockData());
        }

        void setLoot(org.bukkit.loot.LootTable table) {
            if (table == null && !tags.containsKey("LootTable")) return;
            // Neither discard fixed items nor revive an old Items list shadowed
            // by a pending table. Explicitly clear a fixed inventory first.
            if (inventory != null) {
                if (!inventory.isEmpty()) throw new IllegalStateException("Generation inventory is not empty");
            } else if (tags.containsKey("Items") && (!(tags.get("Items") instanceof List<?> items) || !items.isEmpty())) {
                throw new IllegalStateException("Pending table conflicts with fixed items");
            }
            if (table == null) {
                tags.remove("LootTable");
                return;
            }
            if (!(table instanceof McsExtras.McsLootTable || table instanceof StructureLoot)) {
                throw new IllegalArgumentException("Expected a server loot table");
            }
            if (inventory != null) inventory.retire();
            inventory = null;
            tags.remove("Items");
            tags.put("LootTable", table.getKey().toString());
        }

        Map<String, Object> materialize() {
            if (values.isEmpty() && !emptyPdc) tags.remove("PublicBukkitValues");
            else tags.put("PublicBukkitValues", values);
            if (inventory != null) inventory.flush(tags);
            return tags;
        }
    }

    private final java.util.IdentityHashMap<BlockState, Source> snapshots = new java.util.IdentityHashMap<>();

    @SuppressWarnings("unchecked")
    StructureTiles(StructureRegion region, String input) {
        this.region = region;
        if (input == null || input.isEmpty()) return;
        Nbt.read(Nbt.fromHex(input)).forEach((offset, data) ->
                rows.put(Integer.parseInt(offset), (Map<String, Object>) data));
    }

    void clear() {
        active.set(false);
        rows.clear();
        changes.clear();
        snapshots.clear();
    }

    boolean export(String[] io) {
        if (changes.isEmpty()) return false;
        byte[] data = Nbt.write(changes);
        if (data.length > 2 * 1024 * 1024) throw new IllegalArgumentException("Excessive structure tile data");
        io[1] = Nbt.toHex(data);
        return true;
    }

    static String kind(Material material) {
        return switch (material) {
            case CHEST -> "minecraft:chest";
            case TRAPPED_CHEST -> "minecraft:trapped_chest";
            case BARREL -> "minecraft:barrel";
            case DISPENSER -> "minecraft:dispenser";
            case DROPPER -> "minecraft:dropper";
            case HOPPER -> "minecraft:hopper";
            default -> null;
        };
    }

    static Map<String, Object> template(BlockData block, Map<String, Object> nbt, int x, int y, int z) {
        String kind = kind(block.getMaterial());
        if (kind == null || !kind.equals(nbt.getOrDefault("id", kind))) {
            throw new UnsupportedOperationException("Unsupported generation tile: " + block.getMaterial());
        }
        var copy = Nbt.copyMap(nbt);
        copy.put("id", kind);
        copy.put("x", x);
        copy.put("y", y);
        copy.put("z", z);
        return copy;
    }

    void replaced(int index) {
        rows.remove(index);
        changes.remove(Integer.toString(index));
    }

    boolean same(int index, Map<String, Object> tags) {
        return Nbt.same(rows.get(index), tags);
    }

    void put(int index, Map<String, Object> tags) {
        if (index < 0) throw new IllegalArgumentException("Outside generation region");
        var snapshot = Nbt.copyMap(tags);
        rows.put(index, snapshot);
        changes.put(Integer.toString(index), snapshot);
    }

    List<BlockState> all() {
        List<BlockState> result = new ArrayList<>();
        for (int index : rows.keySet()) {
            BlockState state = region.stateAt(index);
            if (state != null && !state.getType().isAir()
                    && (!(rows.get(index).get("id") instanceof String id)
                        || !List.of("minecraft:barrel", "minecraft:chest", "minecraft:trapped_chest",
                                "minecraft:dispenser", "minecraft:dropper", "minecraft:hopper").contains(id)
                        || id.equals(kind(state.getType())))) result.add(state);
        }
        return result;
    }

    BlockState snapshot(int index, BlockState base) {
        var nbt = rows.get(index);
        if (nbt == null || kind(base.getType()) == null || !kind(base.getType()).equals(nbt.get("id"))) {
            return base;
        }
        return container(base, new Source(index, nbt, base, nbt), true);
    }

    BlockState proposed(int index, BlockState base, Map<String, Object> template) {
        var tags = template == null ? rows.get(index) : template;
        String id = kind(base.getType());
        return tags == null || id == null || !id.equals(tags.get("id"))
                ? base : container(base, new Source(index, tags, base, tags), false);
    }

    void finish(int index, BlockState result, Map<String, Object> template) {
        var original = template == null ? rows.get(index) : template;
        if (original == null) return;
        String id = kind(result.getType());
        if (id == null || !id.equals(original.get("id"))) {
            if (template == null) replaced(index);
            return;
        }
        var source = snapshots.get(result);
        // A transformer may return another block's state. It must not transplant
        // that inventory (including a copy moved to this location) into this tile.
        var replacement = source == null || source.origin != index || source.expected != original
                || source.simple != StructureInventory.supports(result.getBlockData())
                ? original : source.materialize();
        if (id.equals(replacement.get("id")) && (template != null || !Nbt.same(original, replacement))) {
            put(index, replacement);
        }
    }

    /** Generation runs outside the live container API. Encode only the predicates
     * whose representation is identical to the key produced by the Anvil codec.
     * Count is not part of the lock. Never broaden an unsupported item to its type. */
    private static Map<String, Object> itemLock(org.bukkit.inventory.ItemStack key) {
        if (key.getType().isAir() || key.getAmount() <= 0 || Items.itemId(key.getType()) < 0) {
            throw new IllegalArgumentException("Empty key item");
        }
        var lock = new LinkedHashMap<String, Object>();
        lock.put("items", key.getType().getKey().toString());
        if (key.hasItemMeta()) {
            if (!(key.getItemMeta() instanceof McsItemMeta meta)) {
                throw new IllegalArgumentException("Unsupported generation key");
            }
            var components = meta.allComponents();
            if (!java.util.Set.of("minecraft:custom_name", "minecraft:lore", "minecraft:damage",
                    "minecraft:enchantments", "minecraft:unbreakable", "minecraft:custom_data")
                    .containsAll(components.keySet()) || components.isEmpty()) {
                throw new IllegalArgumentException("Unsupported generation key components");
            }
            lock.put("components", components);
        }
        return lock;
    }

    private BlockState container(BlockState base, Source source, boolean attached) {
        Class<?> type = switch (base.getType()) {
            case BARREL -> Barrel.class;
            case DISPENSER -> Dispenser.class;
            case DROPPER -> Dropper.class;
            case HOPPER -> Hopper.class;
            default -> Chest.class;
        };
        var tags = source.tags;
        int index = source.origin;
        var snapshot = (BlockState) Proxy.newProxyInstance(Chest.class.getClassLoader(), new Class<?>[] {type},
                (proxy, method, args) -> {
                    switch (method.getName()) {
                        case "getInventory", "getBlockInventory", "getSnapshotInventory": {
                            if (!source.simple || !StructureInventory.supports(base.getBlockData())
                                    || !tags.get("id").equals(kind(base.getType()))) {
                                throw new IllegalStateException("Only a single generation container has a snapshot inventory");
                            }
                            if (source.inventory == null) {
                                source.inventory = new StructureInventory((org.bukkit.inventory.InventoryHolder) proxy, tags);
                            }
                            return source.inventory;
                        }
                        case "getPersistentDataContainer": return source.pdc;
                        case "getCustomName": {
                            Object name = tags.get("CustomName");
                            if (name instanceof Map<?, ?> component) name = component.get("text");
                            return name instanceof String text ? text : null;
                        }
                        case "setCustomName": {
                            String name = (String) args[0];
                            if (name == null || name.isEmpty()) tags.remove("CustomName");
                            else tags.put("CustomName", name);
                            return null;
                        }
                        case "isLocked": {
                            var lock = tags.get("lock");
                            if (lock instanceof String name) return !name.isEmpty();
                            return lock != null && (!(lock instanceof Map<?, ?> map) || !map.isEmpty());
                        }
                        case "getLock": {
                            var lock = tags.get("lock");
                            if (lock instanceof String name) return name;
                            if (lock instanceof Map<?, ?> predicate && predicate.get("components") instanceof Map<?, ?> c
                                    && c.get("minecraft:custom_name") instanceof String name) return name;
                            return "";
                        }
                        case "setLock": {
                            String name = (String) args[0];
                            if (name == null || name.isEmpty()) tags.remove("lock");
                            else tags.put("lock", Map.of("components", Map.of("minecraft:custom_name", name)));
                            return null;
                        }
                        case "setLockItem": {
                            if (args[0] == null) tags.remove("lock");
                            else tags.put("lock", itemLock((org.bukkit.inventory.ItemStack) args[0]));
                            return null;
                        }
                        case "getLootTable": {
                            if (!(tags.get("LootTable") instanceof String name)) return null;
                            var key = org.bukkit.NamespacedKey.fromString(name);
                            if (key == null) throw new IllegalStateException("Invalid stored loot table key");
                            return new StructureLoot(key, active);
                        }
                        case "setLootTable": source.setLoot((org.bukkit.loot.LootTable) args[0]); return null;
                        case "getSeed": return tags.get("LootTableSeed") instanceof Number n ? n.longValue() : 0L;
                        case "setSeed": tags.put("LootTableSeed", args[0]); return null;
                        case "open", "close": throw new IllegalStateException("A snapshot that is not placed has no lid");
                        case "dispense", "drop": throw new IllegalStateException("A snapshot that is not placed cannot dispense or drop");
                        case "getBlockProjectileSource": return null;
                        case "getBlock": return base.getBlock();
                        case "equals": return proxy == args[0];
                        case "hashCode": return System.identityHashCode(proxy);
                        case "update", "copy": {
                            if (method.getName().equals("copy")) {
                                var copy = args == null ? base.copy() : base.copy((org.bukkit.Location) args[0]);
                                if (!tags.get("id").equals(kind(copy.getType()))) return copy;
                                return container(copy, new Source(index, source.expected, copy, source.materialize()), false);
                            }
                            if (!attached) return true; // a detached copy never acquires an update target
                            region.requireActive();
                            if (rows.get(index) != source.expected
                                    || source.simple != StructureInventory.supports(base.getBlockData())
                                    || !region.updateTile(index, base, source.materialize())) return false;
                            source.expected = rows.get(index);
                            return true;
                        }
                    }
                    if (!method.getDeclaringClass().isInstance(base)) {
                        return Unhandled.call(proxy, method, args);
                    }
                    try {
                        return method.invoke(base, args);
                    } catch (InvocationTargetException ex) {
                        throw ex.getCause();
                    }
                });
        snapshots.put(snapshot, source);
        return snapshot;
    }
}
