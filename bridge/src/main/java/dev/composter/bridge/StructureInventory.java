package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.Set;

import org.bukkit.Material;
import org.bukkit.block.data.BlockData;
import org.bukkit.block.data.type.Chest;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemStack;

import dev.composter.bridge.Dto.Stack;

/**
 * A local 27-slot snapshot, never a live window. Only changed slots are encoded.
 * Reading an item through Bukkit may flatten rich text; keep the original compound
 * for unchanged slots and count-only edits, including unknown components.
 */
final class StructureInventory extends McsInventory {
    private final List<Stack> initial;
    private final List<?> raw;
    private final boolean hadItems;
    private boolean retired;

    void retire() { retired = true; }

    static boolean supports(BlockData data) {
        return switch (data.getMaterial()) {
            case BARREL, DISPENSER, DROPPER, HOPPER -> true;
            default -> data instanceof Chest chest && chest.getType() == Chest.Type.SINGLE;
        };
    }

    private static InventoryType inventoryType(InventoryHolder holder) {
        if (holder instanceof org.bukkit.block.Barrel) return InventoryType.BARREL;
        if (holder instanceof org.bukkit.block.Dispenser) return InventoryType.DISPENSER;
        if (holder instanceof org.bukkit.block.Dropper) return InventoryType.DROPPER;
        if (holder instanceof org.bukkit.block.Hopper) return InventoryType.HOPPER;
        return InventoryType.CHEST;
    }

    private static int slotCount(InventoryType type) {
        return switch (type) {
            case DISPENSER, DROPPER -> 9;
            case HOPPER -> 5;
            default -> 27;
        };
    }

    StructureInventory(InventoryHolder holder, Map<String, Object> tags) {
        this(holder, inventoryType(holder), tags);
    }

    private StructureInventory(InventoryHolder holder, InventoryType type, Map<String, Object> tags) {
        super(Bridge.server(), holder, type, read(tags, slotCount(type)));
        initial = snapshotSlots();
        hadItems = tags.containsKey("Items");
        raw = (List<?>) tags.getOrDefault("Items", List.of());
    }

    private static List<Stack> read(Map<String, Object> tags, int size) {
        if (tags.containsKey("LootTable")) {
            throw new IllegalStateException("Cannot resolve pending loot during generation");
        }
        if (!(tags.getOrDefault("Items", List.of()) instanceof List<?> rows) || rows.size() > size) {
            throw new IllegalStateException("Invalid generation inventory");
        }
        List<Stack> slots = new ArrayList<>(Collections.nCopies(size, null));
        for (Object entry : rows) {
            if (!(entry instanceof Map<?, ?> row) || !(row.get("Slot") instanceof Byte slot)
                    || slot < 0 || slot >= size || slots.get(slot) != null
                    || !(row.get("id") instanceof String name)
                    || (row.containsKey("components") && !(row.get("components") instanceof Map<?, ?>))) {
                throw new IllegalStateException("Invalid generation inventory slot");
            }
            String key = name.startsWith("minecraft:") ? name.substring(10) : name;
            int item = Items.idOf(key);
            if (!Items.hasName(key) || item < 0 || (row.containsKey("count")
                    && (!(row.get("count") instanceof Integer n) || n < 1 || n > Items.maxStackOf(item)))) {
                throw new IllegalStateException("Invalid generation inventory item");
            }
            Stack stack = Items.toDto(CoreBeans.itemFromNbt(row));
            if (stack == null || stack.item() != item) throw new IllegalStateException("Unknown generation inventory item");
            slots.set(slot, stack);
        }
        return slots;
    }

    private void validate(int slot, ItemStack item) {
        if (retired) throw new IllegalStateException("Generation inventory was replaced by pending loot");
        if (slot < 0 || slot >= getSize()) throw new IndexOutOfBoundsException("slot " + slot);
        if (item != null && !item.getType().isAir() && item.getAmount() != 0) {
            int id = Items.itemId(item.getType());
            if (id < 0 || item.getAmount() < 0 || item.getAmount() > Items.maxStackOf(id)) {
                throw new IllegalArgumentException("Invalid generation item or stack size");
            }
            // Do not introduce arbitrary component patches in a structure. Existing
            // opaque values survive both an unchanged snapshot and count-only edits.
            if (!Items.toDto(item).stacksWith(initial.get(slot)) && item.hasItemMeta()) {
                var meta = item.getItemMeta();
                if (!(meta instanceof McsItemMeta m) || !Set.of("minecraft:custom_name", "minecraft:lore",
                        "minecraft:enchantments", "minecraft:damage", "minecraft:unbreakable",
                        "minecraft:custom_data").containsAll(m.allComponents().keySet())) {
                    throw new IllegalArgumentException("Unsupported generation item components");
                }
            }
        }
    }

    @Override public void set(int slot, ItemStack item) {
        validate(slot, item);
        super.set(slot, item);
    }

    @Override public void setContents(ItemStack[] items) {
        if (items.length > getSize()) throw new IllegalArgumentException("Invalid generation inventory size");
        for (int i = 0; i < items.length; i++) validate(i, items[i]);
        super.setContents(items);
    }

    @Override public void setStorageContents(ItemStack[] items) {
        setContents(items);
    }

    @SuppressWarnings("unchecked")
    void flush(Map<String, Object> tags) {
        var slots = snapshotSlots();
        if (initial.equals(slots)) {
            if (hadItems) tags.put("Items", raw);
            else tags.remove("Items");
            return;
        }
        List<Map<String, Object>> rows = new ArrayList<>();
        for (Object value : raw) {
            var row = (Map<String, Object>) value;
            int slot = (Byte) row.get("Slot");
            var now = slots.get(slot);
            if (now == null) continue;
            if (now.stacksWith(initial.get(slot))) {
                if (now.count() != initial.get(slot).count()) {
                    row = Nbt.copyMap(row);
                    row.put("count", now.count());
                }
                rows.add(row);
            } else {
                rows.add(encode(slot, now));
            }
        }
        for (int slot = 0; slot < slots.size(); slot++) {
            if (initial.get(slot) == null && slots.get(slot) != null) rows.add(encode(slot, slots.get(slot)));
        }
        tags.put("Items", rows);
    }

    private static Map<String, Object> encode(int slot, Stack stack) {
        var row = CoreBeans.itemToNbt(Items.fromDto(stack));
        row.put("Slot", (byte) slot);
        return row;
    }
}
