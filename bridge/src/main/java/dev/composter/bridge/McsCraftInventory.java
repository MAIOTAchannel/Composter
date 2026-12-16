package dev.composter.bridge;

import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.ListIterator;

import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.entity.HumanEntity;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.Recipe;

import dev.composter.bridge.Dto.SlotRef;
import dev.composter.bridge.stub.CraftingInventoryStub;

/**
 * The crafting grid of one player as a Bukkit crafting inventory: index 0 is the result, then the grid row-major
 * (4 slots without a crafting table, 9 with one). A result a plugin sets is kept by the bridge until the grid changes; the core crafts from the grid.
 */
final class McsCraftInventory extends CraftingInventoryStub implements SlotIo {
    private final McsServer server;
    private final McsPlayer player;
    private final int grid;
    /** The result a plugin put into slot 0 (the core computes the real one from the grid; a change of the grid drops this). */
    private ItemStack resultOverride;
    private int maxStack = 64;

    McsCraftInventory(McsServer server, McsPlayer player, int grid) {
        this.server = server;
        this.player = player;
        this.grid = grid;
    }

    private static SlotRef ref(int i) {
        return i == 0 ? SlotRef.RESULT : SlotRef.craft(i - 1);
    }

    @Override public int size() { return grid + 1; }
    @Override public int storageSize() { return grid + 1; }
    @Override public int maxStack() { return 64; }

    @Override
    public ItemStack get(int i, boolean live) {
        if (i < 0 || i > grid) throw new IndexOutOfBoundsException("slot " + i);
        Dto.SlotRead r = server.core().slot(player.getUniqueId(), ref(i));
        if (!r.exists()) throw new IllegalStateException("The crafting grid is not available");
        if (i == 0 && resultOverride != null) return resultOverride.clone();
        if (!live || i == 0) return r.stack() == null ? null : Items.fromDto(r.stack());
        return Items.live(r.stack(), st -> set(i, st));
    }

    @Override
    public void set(int i, ItemStack stack) {
        if (i < 0 || i > grid) throw new IndexOutOfBoundsException("slot " + i);
        if (i == 0) {
            resultOverride = Items.toDto(stack) == null ? null : stack.clone();
            return;
        }
        resultOverride = null;
        if (!server.core().setSlot(player.getUniqueId(), ref(i), Items.toDto(stack))) {
            throw new IllegalArgumentException("The core refused the stack for crafting slot " + i);
        }
    }

    @Override
    public ItemStack[] all(boolean live) {
        ItemStack[] out = new ItemStack[grid + 1];
        for (int i = 0; i <= grid; i++) out[i] = get(i, live);
        return out;
    }

    @Override public int getSize() { return grid + 1; }
    @Override public int getMaxStackSize() { return maxStack; }
    @Override public void setMaxStackSize(int n) { maxStack = n; }
    @Override public ItemStack getItem(int i) { return get(i, true); }
    @Override public void setItem(int i, ItemStack s) { set(i, s); }
    @Override public ItemStack[] getContents() { return InvOps.contents(this); }
    @Override public void setContents(ItemStack[] items) { InvOps.setContents(this, items); }
    @Override public ItemStack[] getStorageContents() { return InvOps.storage(this, true); }
    @Override public void setStorageContents(ItemStack[] items) { InvOps.setContents(this, items); }
    @Override public HashMap<Integer, ItemStack> addItem(ItemStack... items) { return InvOps.addItem(this, items); }
    @Override public HashMap<Integer, ItemStack> removeItem(ItemStack... items) { return InvOps.removeItem(this, items); }
    @Override public HashMap<Integer, ? extends ItemStack> all(Material m) { return InvOps.all(this, m); }
    @Override public HashMap<Integer, ? extends ItemStack> all(ItemStack i) { return InvOps.all(this, i); }
    @Override public boolean contains(Material m) { return InvOps.contains(this, m); }
    @Override public boolean contains(ItemStack i) { return InvOps.contains(this, i); }
    @Override public boolean contains(Material m, int n) { return InvOps.contains(this, m, n); }
    @Override public boolean contains(ItemStack i, int n) { return InvOps.contains(this, i, n); }
    @Override public boolean containsAtLeast(ItemStack i, int n) { return InvOps.containsAtLeast(this, i, n); }
    @Override public int first(Material m) { return InvOps.first(this, m); }
    @Override public int first(ItemStack i) { return InvOps.first(this, i); }
    @Override public int firstEmpty() { return InvOps.firstEmpty(this); }
    @Override public void remove(Material m) { InvOps.remove(this, m); }
    @Override public void remove(ItemStack i) { InvOps.remove(this, i); }
    @Override public void clear(int i) { set(i, null); }

    @Override
    public void clear() {
        for (int i = 1; i <= grid; i++) set(i, null);
    }

    @Override public boolean isEmpty() { return InvOps.isEmpty(this); }
    @Override public ListIterator<ItemStack> iterator() { return InvOps.iterator(this, 0); }
    @Override public ListIterator<ItemStack> iterator(int index) { return InvOps.iterator(this, index); }
    @Override public InventoryType getType() { return grid == 9 ? InventoryType.WORKBENCH : InventoryType.CRAFTING; }
    @Override public InventoryHolder getHolder() { return player; }
    @Override public Location getLocation() { return null; }
    @Override public List<HumanEntity> getViewers() { return List.of(player); }

    @Override public ItemStack[] getMatrix() { return Arrays.copyOfRange(all(true), 1, grid + 1); }

    @Override
    public void setMatrix(ItemStack[] items) {
        if (items.length > grid) {
            throw new IllegalArgumentException("Invalid inventory size (" + items.length + "); expected " + grid + " or less");
        }
        for (int i = 0; i < grid; i++) set(i + 1, i < items.length ? items[i] : null);
    }

    @Override public ItemStack getResult() { return get(0, false); }
    @Override public void setResult(ItemStack s) { set(0, s); }
    @Override public Recipe getRecipe() { return null; }
}
