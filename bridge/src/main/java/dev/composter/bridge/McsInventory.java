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

/** A generic container of the core ({@code rows x 9} slots): window-only or the inventory of a chest-like block. */
class McsInventory extends InventoryStub implements SlotIo {
    final McsServer server;
    final long id;
    private final int size;
    private final String title;
    private InventoryHolder holder;
    private final Location location;
    private int maxStack = 64;
    private InventoryType type = InventoryType.CHEST;

    McsInventory(McsServer server, long id, InventoryHolder holder, int size, String title, Location location) {
        this.server = server;
        this.id = id;
        this.holder = holder;
        this.size = size;
        this.title = title;
        this.location = location;
    }

    String title() {
        return title;
    }

    int rows() {
        return size / 9;
    }

    void holder(InventoryHolder h) {
        this.holder = h;
    }

    private List<Stack> local;

    static McsInventory detached(McsServer server, InventoryHolder holder, InventoryType type, List<Stack> slots) {
        return new McsInventory(server, holder, type, slots);
    }

    /** A detached, single-block container. No core inventory id or live viewers. */
    McsInventory(McsServer server, InventoryHolder holder, InventoryType type, List<Stack> slots) {
        this(server, -1, holder, type.getDefaultSize(), type.getDefaultTitle(), null);
        this.type = type;
        int n = type.getDefaultSize();
        this.local = new ArrayList<>(java.util.Collections.nCopies(n, null));
        for (int i = 0; i < Math.min(n, slots.size()); i++) local.set(i, slots.get(i));
    }

    /**
     * An inventory of a given type that no window of the core backs: a plugin can store items in it and hand it
     * to its own code, but only chest sized ones can be shown to players.
     */
    static McsInventory standalone(McsServer server, InventoryHolder holder, InventoryType type, String title) {
        if (!type.isCreatable()) throw new IllegalArgumentException("Cannot create an inventory of type " + type);
        int size = type.getDefaultSize();
        McsInventory inventory = new McsInventory(server, -1, holder, size, title, null).type(type);
        inventory.local = new ArrayList<>(java.util.Collections.nCopies(size, null));
        return inventory;
    }

    List<Stack> snapshotSlots() {
        return new ArrayList<>(local);
    }

    List<Stack> items() {
        if (local != null) return local;
        List<Stack> items = server.core().containerItems(id);
        if (items == null) throw new IllegalStateException("The container no longer exists");
        return items;
    }

    // SlotIo
    @Override public int size() { return size; }
    @Override public int storageSize() { return size; }
    @Override public int maxStack() { return maxStack; }

    @Override
    public ItemStack get(int i, boolean live) {
        if (i < 0 || i >= size) throw new IndexOutOfBoundsException("slot " + i);
        return wrap(items().get(i), i, live);
    }

    private ItemStack wrap(Stack s, int i, boolean live) {
        return live ? Items.live(s, st -> set(i, st)) : s == null ? null : Items.fromDto(s);
    }

    @Override
    public void set(int i, ItemStack stack) {
        if (i < 0 || i >= size) throw new IndexOutOfBoundsException("slot " + i);
        if (local != null) {
            local.set(i, Items.toDto(stack));
            return;
        }
        if (!server.core().setContainerSlot(id, i, Items.toDto(stack))) {
            throw new IllegalArgumentException("The core refused the stack for container slot " + i);
        }
    }

    @Override
    public ItemStack[] all(boolean live) {
        List<Stack> items = items();
        ItemStack[] out = new ItemStack[size];
        for (int i = 0; i < size; i++) out[i] = wrap(items.get(i), i, live);
        return out;
    }

    // Inventory
    @Override public int getSize() { return size; }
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
    @Override public InventoryType getType() { return type; }

    McsInventory type(InventoryType t) {
        this.type = t;
        return this;
    }
    @Override public InventoryHolder getHolder() { return holder; }
    @Override public Location getLocation() { return location == null ? null : location.clone(); }

    @Override
    public List<HumanEntity> getViewers() {
        if (local != null) return List.of();
        List<HumanEntity> out = new ArrayList<>();
        for (UUID u : server.core().containerViewers(id)) {
            McsPlayer p = server.playerFor(u);
            if (p != null) out.add(p);
        }
        return out;
    }

    @Override
    public String toString() {
        return "McsInventory{id=" + id + ", size=" + size + "}";
    }
}
