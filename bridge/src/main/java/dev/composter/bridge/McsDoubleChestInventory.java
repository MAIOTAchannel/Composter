package dev.composter.bridge;

import org.bukkit.block.DoubleChest;
import org.bukkit.inventory.DoubleChestInventory;
import org.bukkit.inventory.Inventory;

/** The core supplies both halves in slot order, independent of the clicked half. */
final class McsDoubleChestInventory extends McsInventory implements DoubleChestInventory {
    private final McsInventory left;
    private final McsInventory right;
    private final DoubleChest chest;

    McsDoubleChestInventory(McsServer server, long id, McsInventory left, McsInventory right) {
        super(server, id, null, 54, "Large Chest", left.getLocation().add(right.getLocation()).multiply(0.5));
        this.left = left;
        this.right = right;
        chest = new DoubleChest(this);
    }

    @Override public Inventory getLeftSide() { return left; }
    @Override public Inventory getRightSide() { return right; }
    @Override public DoubleChest getHolder() { return chest; }
}
