package dev.composter.bridge;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.BundleMeta;

/**
 * BundleContents is an ordered list of vanilla ItemStackTemplates. Reading is detached;
 * adding preserves existing templates verbatim (including an omitted count). Edits are
 * atomic and limited to ordinary stack weights the core can represent in sixty-fourths.
 */
final class McsBundleMeta extends McsItemMeta implements BundleMeta {
    static final String CONTENTS = "minecraft:bundle_contents";

    McsBundleMeta() {}
    private McsBundleMeta(McsBundleMeta source) { super(source); }
    @Override public McsBundleMeta clone() { return new McsBundleMeta(this); }

    private List<?> entries() {
        if (components.containsKey("!" + CONTENTS)) throw new IllegalStateException("Bundle component removed");
        Object data = components.get(CONTENTS);
        if (data == null) return List.of();
        if (!(data instanceof List<?> entries) || entries.size() > 64) {
            throw new IllegalStateException("Invalid bundle contents");
        }
        return entries;
    }

    @Override public boolean hasItems() { return !entries().isEmpty(); }

    @Override
    public List<ItemStack> getItems() {
        return entries().stream().map(McsBundleMeta::decode).toList();
    }

    @Override
    public void setItems(List<ItemStack> items) {
        // Do not overwrite a child whose data we cannot expose losslessly.
        getItems();
        if (items == null || items.isEmpty()) {
            components.remove(CONTENTS);
            return;
        }
        List<Object> replacement = new ArrayList<>();
        int remaining = 64;
        for (ItemStack stack : items) {
            remaining -= weight(stack);
            if (remaining < 0) throw new IllegalArgumentException("Bundle full");
            replacement.add(encode(stack));
        }
        components.put(CONTENTS, replacement);
    }

    @Override
    public void addItem(ItemStack item) {
        int remaining = 64 - weight(item);
        for (var stack : getItems()) remaining -= weight(stack);
        if (remaining < 0) throw new IllegalArgumentException("Bundle full");
        List<Object> next = new ArrayList<>(entries());
        next.add(encode(item));
        components.put(CONTENTS, next);
    }

    private static int weight(ItemStack stack) {
        if (stack == null || Items.itemId(stack.getType()) < 0 || stack.getAmount() < 1) {
            throw new IllegalArgumentException("Empty bundle entry");
        }
        String name = stack.getType().name();
        var meta = (McsItemMeta) stack.getItemMeta();
        int max = meta.hasMaxStackSize() ? meta.getMaxStackSize() : stack.getType().getMaxStackSize();
        if (name.endsWith("BUNDLE") || name.endsWith("SHULKER_BOX") || meta.components.containsKey(CONTENTS)
                || meta.components.containsKey("minecraft:bees") || max < 1 || 64 % max != 0 || stack.getAmount() > max) {
            throw new IllegalArgumentException("Unsupported bundle entry or weight: " + name);
        }
        return stack.getAmount() * (64 / max);
    }

    private static Map<String, Object> encode(ItemStack stack) {
        Map<String, Object> entry = new LinkedHashMap<>();
        entry.put("id", stack.getType().getKey().toString());
        entry.put("count", stack.getAmount());
        if (stack.hasItemMeta()) {
            var patch = ((McsItemMeta) stack.getItemMeta()).allComponents();
            if (!patch.isEmpty()) entry.put("components", patch);
        }
        return entry;
    }

    @SuppressWarnings("unchecked")
    private static ItemStack decode(Object raw) {
        if (!(raw instanceof Map<?, ?> entry) || !(entry.get("id") instanceof String id)
                || !java.util.Set.of("id", "count", "components").containsAll(entry.keySet())) {
            throw new IllegalStateException("Unrecognized bundle template");
        }
        NamespacedKey key = NamespacedKey.fromString(id);
        Material material = key != null && key.getNamespace().equals("minecraft")
                ? Items.material(Items.idOf(key.getKey())) : null;
        Object amount = entry.containsKey("count") ? entry.get("count") : 1;
        if (Items.itemId(material) < 0 || !(amount instanceof Integer count) || count < 1 || count > 99) {
            throw new IllegalStateException("Invalid bundle item");
        }
        var stack = new ItemStack(material, count);
        if (entry.containsKey("components")) {
            if (!(entry.get("components") instanceof Map<?, ?> patch)
                    || !stack.setItemMeta(fromAllComponents((Map<String, Object>) patch))
                    || !Nbt.same(patch, ((McsItemMeta) stack.getItemMeta()).allComponents())) {
                throw new IllegalStateException("Cannot represent bundle child components losslessly");
            }
        }
        return stack;
    }
}
