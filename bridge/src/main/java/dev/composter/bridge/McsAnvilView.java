package dev.composter.bridge;

import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.AnvilInventory;
import org.bukkit.inventory.view.AnvilView;

/** Mutable anvil state while its result is prepared. */
final class McsAnvilView extends McsInventoryView implements AnvilView {
    private final String rename;
    private final int[] costs;

    McsAnvilView(McsServer server, McsPlayer player, McsInventory container, String rename, int[] costs) {
        super(server, player, Kind.GENERIC, new AnvilItems(server, container));
        this.rename = rename;
        this.costs = costs;
        ((AnvilItems) top).view = this;
    }

    @Override public AnvilInventory getTopInventory() { return (AnvilInventory) top; }
    @Override public InventoryType getType() { return InventoryType.ANVIL; }
    private long containerId() { return ((McsInventory) top).id; }
    private int[] current() {
        if (costs != null) return costs;
        int[] state = server.core().anvilState(containerId());
        if (state == null || state.length != 3) throw new IllegalStateException("Anvil view is closed");
        return state;
    }
    private void set(int index, int value) {
        int[] state = current();
        state[index] = value;
        if (costs == null && !server.core().setAnvilState(containerId(), state)) throw new IllegalStateException("Anvil view is closed");
    }
    @Override public String getRenameText() { return costs == null ? server.core().anvilRename(containerId()) : rename; }
    @Override public int getRepairItemCountCost() { return current()[1]; }
    @Override public int getRepairCost() { return current()[0]; }
    @Override public int getMaximumRepairCost() { return current()[2]; }
    @Override public void setRepairItemCountCost(int value) { set(1, Math.max(0, Math.min(255, value))); }
    @Override public void setRepairCost(int value) { set(0, value); }
    @Override public void setMaximumRepairCost(int value) { set(2, Math.max(1, value)); }

    private static final class AnvilItems extends McsInventory implements AnvilInventory {
        McsAnvilView view;
        AnvilItems(McsServer server, McsInventory inventory) {
            super(server, inventory.id, inventory.getHolder(), inventory.getSize(), inventory.title(), inventory.getLocation());
        }
        @Override public InventoryType getType() { return InventoryType.ANVIL; }
        @Override public String getRenameText() { return view.getRenameText(); }
        @Override public int getRepairCostAmount() { return view.getRepairItemCountCost(); }
        @Override public void setRepairCostAmount(int value) { view.setRepairItemCountCost(value); }
        @Override public int getRepairCost() { return view.getRepairCost(); }
        @Override public void setRepairCost(int value) { view.setRepairCost(value); }
        @Override public int getMaximumRepairCost() { return view.getMaximumRepairCost(); }
        @Override public void setMaximumRepairCost(int value) { view.setMaximumRepairCost(value); }
    }
}
