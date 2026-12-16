package dev.composter.bridge;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.ListIterator;
import java.util.UUID;

import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.entity.HumanEntity;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemStack;

import dev.composter.bridge.Dto.Stack;
import dev.composter.bridge.stub.InventoryStub;

/** A player's ender chest (27 slots, persisted by the core, shared by every ender chest). */
final class McsEnderInventory extends InventoryStub implements SlotIo {
    private static final int SIZE = 27;
    private final McsServer server;
    private final McsPlayer owner;
    private int maxStack = 64;

    McsEnderInventory(McsServer server, McsPlayer owner) {
        this.server = server;
        this.owner = owner;
    }

    McsPlayer owner() {
        return owner;
    }

    private List<Stack> items() {
        List<Stack> items = server.core().enderItems(owner.getUniqueId());
        if (items == null) throw new IllegalStateException("The player is not online");
        return items;
    }

    // SlotIo
    @Override public int size() { return SIZE; }
    @Override public int storageSize() { return SIZE; }
    @Override public int maxStack() { return maxStack; }

    @Override
    public ItemStack get(int i, boolean live) {
        if (i < 0 || i >= SIZE) throw new IndexOutOfBoundsException("slot " + i);
        return wrap(items().get(i), i, live);
    }

    private ItemStack wrap(Stack s, int i, boolean live) {
        return live ? Items.live(s, st -> set(i, st)) : s == null ? null : Items.fromDto(s);
    }

    @Override
    public void set(int i, ItemStack stack) {
        if (i < 0 || i >= SIZE) throw new IndexOutOfBoundsException("slot " + i);
        if (!server.core().setEnderSlot(owner.getUniqueId(), i, Items.toDto(stack))) {
            throw new IllegalArgumentException("The core refused the stack for ender chest slot " + i);
        }
    }

    @Override
    public ItemStack[] all(boolean live) {
        List<Stack> items = items();
        ItemStack[] out = new ItemStack[SIZE];
        for (int i = 0; i < SIZE; i++) out[i] = wrap(items.get(i), i, live);
        return out;
    }

    // Inventory
    @Override public int getSize() { return SIZE; }
    @Override public int getMaxStackSize() { return maxStack; }
    @Override public void setMaxStackSize(int n) { maxStack = n; }
    @Override public ItemStack getItem(int i) { return get(i, true); }
    @Override public void setItem(int i, ItemStack s) { set(i, s); }
    @Override public ItemStack[] getContents() { return InvOps.contents(this); }
    @Override public void setContents(ItemStack[] items) { InvOps.setContents(this, items); }
    @Override public ItemStack[] getStorageContents() { return InvOps.storage(this, true); }
    @Override public void setStorageContents(ItemStack[] items) { InvOps.setStorage(this, items); }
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
    @Override public void clear() { InvOps.clear(this); }
    @Override public boolean isEmpty() { return InvOps.isEmpty(this); }
    @Override public ListIterator<ItemStack> iterator() { return InvOps.iterator(this, 0); }
    @Override public ListIterator<ItemStack> iterator(int index) { return InvOps.iterator(this, index); }
    @Override public InventoryType getType() { return InventoryType.ENDER_CHEST; }
    @Override public InventoryHolder getHolder() { return owner; }
    @Override public Location getLocation() { return null; }

    @Override
    public List<HumanEntity> getViewers() {
        return new ArrayList<>();
    }

    @Override
    public String toString() {
        return "McsEnderInventory{owner=" + owner.getName() + "}";
    }
}
