package dev.composter.bridge;

import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.Recipe;
import org.bukkit.inventory.SmithingInventory;

/** The window of a smithing table: template, base and addition (0..2) and the result (3). */
final class McsSmithingView extends McsInventoryView {
    McsSmithingView(McsServer server, McsPlayer player, McsInventory container) {
        super(server, player, Kind.GENERIC, new SmithingItems(server, container));
    }

    @Override public SmithingInventory getTopInventory() { return (SmithingInventory) top; }
    @Override public InventoryType getType() { return InventoryType.SMITHING; }

    @Override
    public InventoryType.SlotType getSlotType(int raw) {
        if (raw >= 0 && raw <= 2) return InventoryType.SlotType.CRAFTING;
        return raw == 3 ? InventoryType.SlotType.RESULT : super.getSlotType(raw);
    }

    private static final class SmithingItems extends McsInventory implements SmithingInventory {
        SmithingItems(McsServer server, McsInventory inventory) {
            super(server, inventory.id, inventory.getHolder(), inventory.getSize(), inventory.title(), inventory.getLocation());
        }

        @Override public InventoryType getType() { return InventoryType.SMITHING; }
        @Override public ItemStack getResult() { return getItem(3); }
        @Override public void setResult(ItemStack stack) { setItem(3, stack); }
        @Override public Recipe getRecipe() { return null; }
    }
}
