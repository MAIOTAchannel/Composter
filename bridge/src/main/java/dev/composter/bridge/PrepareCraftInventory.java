package dev.composter.bridge;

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

import dev.composter.bridge.stub.CraftingInventoryStub;

/**
 * The crafting grid as it was when the core announced {@code PrepareItemCraftEvent}: a detached copy (index 0 is the
 * result, then the grid row-major). A plugin that sets the result to null blocks the craft; any other result is not
 * applied by the core. All {@code Inventory} algorithms run over that copy through {@link InvOps}.
 */
final class PrepareCraftInventory extends CraftingInventoryStub implements SlotIo {
    private final ItemStack[] slots;
    private final InventoryHolder holder;
    private int maxStack = 64;

    PrepareCraftInventory(ItemStack result, ItemStack[] grid, InventoryHolder holder) {
        this.slots = new ItemStack[grid.length + 1];
        this.slots[0] = result;
        System.arraycopy(grid, 0, slots, 1, grid.length);
        this.holder = holder;
    }

    private void check(int i) {
        if (i < 0 || i >= slots.length) throw new IndexOutOfBoundsException("slot " + i);
    }

    @Override public int size() { return slots.length; }
    @Override public int storageSize() { return slots.length; }
    @Override public int maxStack() { return maxStack; }

    @Override
    public ItemStack get(int i, boolean live) {
        check(i);
        ItemStack s = slots[i];
        if (s == null || s.getType() == Material.AIR) return null;
        return live ? s : new ItemStack(s);
    }

    @Override
    public void set(int i, ItemStack stack) {
        check(i);
        slots[i] = stack == null || stack.getType() == Material.AIR ? null : stack;
    }

    @Override
    public ItemStack[] all(boolean live) {
        ItemStack[] out = new ItemStack[slots.length];
        for (int i = 0; i < slots.length; i++) out[i] = get(i, live);
        return out;
    }

    @Override public int getSize() { return slots.length; }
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
    @Override public void clear() { for (int i = 0; i < slots.length; i++) slots[i] = null; }
    @Override public boolean isEmpty() { return InvOps.isEmpty(this); }
    @Override public ListIterator<ItemStack> iterator() { return InvOps.iterator(this, 0); }
    @Override public ListIterator<ItemStack> iterator(int index) { return InvOps.iterator(this, index); }
    @Override public int getMaxStackSize() { return maxStack; }
    @Override public void setMaxStackSize(int n) { maxStack = n; }
    @Override public List<HumanEntity> getViewers() { return holder instanceof HumanEntity h ? List.of(h) : List.of(); }

    @Override public ItemStack getResult() { return get(0, true); }
    @Override public void setResult(ItemStack s) { set(0, s); }
    @Override public ItemStack[] getMatrix() { return java.util.Arrays.copyOfRange(all(true), 1, slots.length); }

    @Override
    public void setMatrix(ItemStack[] m) {
        if (m.length > slots.length - 1) {
            throw new IllegalArgumentException("Invalid inventory size (" + m.length + "); expected " + (slots.length - 1) + " or less");
        }
        for (int i = 1; i < slots.length; i++) set(i, i - 1 < m.length ? m[i - 1] : null);
    }

    @Override public Recipe getRecipe() { return null; }
    @Override public InventoryType getType() { return slots.length > 5 ? InventoryType.WORKBENCH : InventoryType.CRAFTING; }
    @Override public InventoryHolder getHolder() { return holder; }
    @Override public Location getLocation() { return null; }
}
