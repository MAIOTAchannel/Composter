package dev.composter.bridge;

import java.util.HashMap;
import java.util.List;
import java.util.ListIterator;

import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.entity.HumanEntity;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;

import dev.composter.bridge.Dto.SlotRef;
import dev.composter.bridge.Dto.Stack;
import dev.composter.bridge.stub.PlayerInventoryStub;

/** The 41-slot inventory of a player (Bukkit numbering: 0..8 hotbar, 9..35 storage, 36..39 boots..helmet, 40 off hand). */
final class McsPlayerInventory extends PlayerInventoryStub implements SlotIo {
    static final int SIZE = 41;
    static final int STORAGE = 36;
    private final McsServer server;
    private final McsPlayer player;
    private int maxStack = 64;

    McsPlayerInventory(McsServer server, McsPlayer player) {
        this.server = server;
        this.player = player;
    }

    private List<Stack> inv() {
        List<Stack> inv = server.core().inventory(player.getUniqueId());
        if (inv == null) throw new IllegalStateException("Player " + player.getName() + " is not online");
        return inv;
    }

    private ItemStack wrap(Stack s, int i, boolean live) {
        return live ? Items.live(s, st -> set(i, st)) : s == null ? null : Items.fromDto(s);
    }

    @Override public int size() { return SIZE; }
    @Override public int storageSize() { return STORAGE; }
    @Override public int maxStack() { return maxStack; }

    @Override
    public ItemStack get(int i, boolean live) {
        if (i < 0 || i >= SIZE) throw new IndexOutOfBoundsException("slot " + i);
        Dto.SlotRead r = server.core().slot(player.getUniqueId(), SlotRef.inv(i));
        if (!r.exists()) throw new IllegalStateException("Player " + player.getName() + " is not online");
        return wrap(r.stack(), i, live);
    }

    @Override
    public void set(int i, ItemStack stack) {
        if (i < 0 || i >= SIZE) throw new IndexOutOfBoundsException("slot " + i);
        if (!server.core().setSlot(player.getUniqueId(), SlotRef.inv(i), Items.toDto(stack))) {
            throw new IllegalArgumentException("The core refused the stack for inventory slot " + i
                    + " (player offline or invalid stack)");
        }
    }

    @Override
    public ItemStack[] all(boolean live) {
        List<Stack> inv = inv();
        ItemStack[] out = new ItemStack[SIZE];
        for (int i = 0; i < SIZE; i++) out[i] = wrap(inv.get(i), i, live);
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
    @Override public InventoryType getType() { return InventoryType.PLAYER; }
    @Override public HumanEntity getHolder() { return player; }
    @Override public Location getLocation() { return player.getLocation(); }
    @Override public List<HumanEntity> getViewers() { return List.of(); }

    // PlayerInventory
    @Override
    public ItemStack[] getArmorContents() {
        return new ItemStack[] {get(36, true), get(37, true), get(38, true), get(39, true)};
    }

    @Override
    public void setArmorContents(ItemStack[] items) {
        if (items != null && items.length > 4) {
            throw new IllegalArgumentException("Invalid inventory size (" + items.length + "); expected 4 or less");
        }
        for (int i = 0; i < 4; i++) set(36 + i, items == null || i >= items.length ? null : items[i]);
    }

    @Override public ItemStack[] getExtraContents() { return new ItemStack[] {get(40, true)}; }

    @Override
    public void setExtraContents(ItemStack[] items) {
        if (items != null && items.length > 1) {
            throw new IllegalArgumentException("Invalid inventory size (" + items.length + "); expected 1 or less");
        }
        set(40, items == null || items.length == 0 ? null : items[0]);
    }

    @Override public ItemStack getBoots() { return get(36, true); }
    @Override public ItemStack getLeggings() { return get(37, true); }
    @Override public ItemStack getChestplate() { return get(38, true); }
    @Override public ItemStack getHelmet() { return get(39, true); }
    @Override public void setBoots(ItemStack s) { set(36, s); }
    @Override public void setLeggings(ItemStack s) { set(37, s); }
    @Override public void setChestplate(ItemStack s) { set(38, s); }
    @Override public void setHelmet(ItemStack s) { set(39, s); }
    @Override public int getHeldItemSlot() { return player.heldSlot(); }

    @Override
    public void setHeldItemSlot(int slot) {
        if (slot < 0 || slot > 8) throw new IllegalArgumentException("Slot is not between 0 and 8 inclusive");
        server.core().setHeldSlot(player.getUniqueId(), slot);
    }

    @Override public ItemStack getItemInMainHand() { return get(getHeldItemSlot(), true); }
    @Override public void setItemInMainHand(ItemStack s) { set(getHeldItemSlot(), s); }
    @Override public ItemStack getItemInOffHand() { return get(40, true); }
    @Override public void setItemInOffHand(ItemStack s) { set(40, s); }
    @Override public ItemStack getItemInHand() { return getItemInMainHand(); }
    @Override public void setItemInHand(ItemStack s) { setItemInMainHand(s); }

    private static int slotOf(EquipmentSlot slot, int held) {
        return switch (slot) {
            case HAND -> held;
            case OFF_HAND -> 40;
            case FEET -> 36;
            case LEGS -> 37;
            case CHEST -> 38;
            case HEAD -> 39;
            default -> throw new IllegalArgumentException("Not implemented. This is a bug");
        };
    }

    @Override public ItemStack getItem(EquipmentSlot slot) { return get(slotOf(slot, getHeldItemSlot()), true); }
    @Override public void setItem(EquipmentSlot slot, ItemStack s) { set(slotOf(slot, getHeldItemSlot()), s); }

    @Override
    public String toString() {
        return "McsPlayerInventory{" + player.getName() + "}";
    }
}
