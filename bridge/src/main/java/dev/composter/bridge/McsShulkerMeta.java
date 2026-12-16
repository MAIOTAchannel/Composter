package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.Set;

import org.bukkit.Material;
import org.bukkit.block.BlockState;
import org.bukkit.block.ShulkerBox;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.BlockStateMeta;

/**
 * The portable 27-slot inventory of a shulker box. The item owns no live
 * tile: the returned snapshot is detached and setBlockState is the only
 * point at which a mutation is copied back onto the item.
 */
final class McsShulkerMeta extends McsItemMeta implements BlockStateMeta {
    private static final String CONTENTS = "minecraft:container";
    private final Material material;

    McsShulkerMeta(Material material) { this.material = material; }
    private McsShulkerMeta(McsShulkerMeta source) { super(source); this.material = source.material; }
    @Override public McsShulkerMeta clone() { return new McsShulkerMeta(this); }

    static boolean supports(Material material) {
        return material == Material.SHULKER_BOX || material.name().endsWith("_SHULKER_BOX");
    }

    @Override public boolean hasBlockState() {
        return components.containsKey(CONTENTS) || components.containsKey("minecraft:block_entity_data")
                || components.containsKey("minecraft:container_loot") || components.containsKey("minecraft:lock");
    }

    private static void validate(ItemStack item) {
        if (item == null || Items.itemId(item.getType()) < 0 || supports(item.getType()) ||
                item.getAmount() < 1 || item.getAmount() > item.getMaxStackSize()) {
            throw new IllegalArgumentException("Invalid shulker box item");
        }
    }

    private List<Dto.Stack> readSlots() {
        for (String key : Set.of("!" + CONTENTS, "minecraft:block_entity_data", "minecraft:container_loot", "minecraft:lock")) {
            if (components.containsKey(key)) throw new IllegalStateException("Unsupported shulker component: " + key);
        }
        if (!(components.getOrDefault(CONTENTS, List.of()) instanceof List<?> entries) || entries.size() > 27) {
            throw new IllegalStateException("Invalid shulker inventory");
        }
        var slots = new ArrayList<Dto.Stack>(Collections.nCopies(27, null));
        for (var element : entries) {
            if (!(element instanceof Map<?, ?> entry) || entry.size() != 2 ||
                    !(entry.get("slot") instanceof Integer slot) || slot < 0 || slot >= 27 ||
                    slots.get(slot) != null || !(entry.get("item") instanceof Map<?, ?> raw)) {
                throw new IllegalStateException("Invalid shulker slot");
            }
            ItemStack child = CoreBeans.itemFromNbt(raw);
            validate(child);
            var dto = Items.toDto(child);
            // Unknown tags, styled names and unsupported component types must
            // not be flattened by viewing and writing back a snapshot.
            if (!Nbt.same(raw, CoreBeans.itemToNbt(Items.fromDto(dto)))) {
                throw new IllegalStateException("Non-reversible shulker child");
            }
            slots.set(slot, dto);
        }
        return slots;
    }

    @Override public ShulkerBox getBlockState() {
        var base = new McsStructureManager.TemplateBlockState(McsBlockData.ofMaterial(material), 0, 0, 0);
        return (ShulkerBox) ContainerStates.snapshot(Bridge.server(), base, readSlots(),
                hasDisplayName() ? getDisplayName() : null, Map.of());
    }

    @Override public void setBlockState(BlockState state) {
        if (!(state instanceof ShulkerBox box) || box.getType() != material || box.isLocked()
                || box.getLootTable() != null || box.getSeed() != 0 || !box.getPersistentDataContainer().isEmpty()) {
            throw new IllegalArgumentException("Expected matching shulker snapshot with ordinary inventory");
        }
        readSlots();
        var items = box.getSnapshotInventory().getContents();
        if (items.length != 27) throw new IllegalArgumentException("Invalid shulker inventory size");
        List<Object> entries = new ArrayList<>();
        for (int slot = 0; slot < items.length; slot++) {
            ItemStack child = items[slot];
            if (child == null || child.getType().isAir()) continue;
            validate(child);
            entries.add(Map.of("slot", slot, "item", CoreBeans.itemToNbt(child)));
        }
        // No partial writes on validation failure.
        setDisplayName(box.getCustomName());
        components.put(CONTENTS, entries);
    }
}
