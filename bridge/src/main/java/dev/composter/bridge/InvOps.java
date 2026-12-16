package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.List;
import java.util.ListIterator;
import java.util.Objects;

import org.bukkit.Material;
import org.bukkit.inventory.ItemStack;

/** The Bukkit {@code Inventory} algorithms (add/remove/contains/...), written once over {@link SlotIo}. */
final class InvOps {
    private InvOps() {}

    private static boolean empty(ItemStack s) {
        return s == null || s.getType().isAir() || s.getAmount() <= 0;
    }

    private static ItemStack copy(ItemStack s) {
        return new ItemStack(s);
    }

    static ItemStack[] contents(SlotIo io) {
        return io.all(true);
    }

    static ItemStack[] storage(SlotIo io, boolean live) {
        ItemStack[] all = io.all(live);
        return all.length == io.storageSize() ? all : Arrays.copyOf(all, io.storageSize());
    }

    static void setContents(SlotIo io, ItemStack[] items) {
        Objects.requireNonNull(items, "items");
        if (items.length > io.size()) {
            throw new IllegalArgumentException("Invalid inventory size (" + items.length + "); expected " + io.size() + " or less");
        }
        for (int i = 0; i < io.size(); i++) io.set(i, i < items.length ? items[i] : null);
    }

    static void setStorage(SlotIo io, ItemStack[] items) {
        Objects.requireNonNull(items, "items");
        if (items.length > io.storageSize()) {
            throw new IllegalArgumentException("Invalid inventory size (" + items.length + "); expected " + io.storageSize() + " or less");
        }
        for (int i = 0; i < io.storageSize(); i++) io.set(i, i < items.length ? items[i] : null);
    }

    static HashMap<Integer, ItemStack> addItem(SlotIo io, ItemStack... items) {
        Objects.requireNonNull(items, "Item cannot be null");
        HashMap<Integer, ItemStack> left = new HashMap<>();
        ItemStack[] slots = storage(io, false);
        boolean[] dirty = new boolean[slots.length];
        for (int i = 0; i < items.length; i++) {
            ItemStack item = Objects.requireNonNull(items[i], "Item cannot be null");
            if (empty(item)) continue;
            ItemStack rest = copy(item);
            int max = Math.max(1, Math.min(item.getMaxStackSize(), io.maxStack()));
            for (int s = 0; s < slots.length && rest.getAmount() > 0; s++) {
                if (slots[s] != null && slots[s].isSimilar(rest) && slots[s].getAmount() < max) {
                    int add = Math.min(max - slots[s].getAmount(), rest.getAmount());
                    slots[s].setAmount(slots[s].getAmount() + add);
                    rest.setAmount(rest.getAmount() - add);
                    dirty[s] = true;
                }
            }
            for (int s = 0; s < slots.length && rest.getAmount() > 0; s++) {
                if (slots[s] == null) {
                    int add = Math.min(max, rest.getAmount());
                    ItemStack placed = copy(rest);
                    placed.setAmount(add);
                    slots[s] = placed;
                    rest.setAmount(rest.getAmount() - add);
                    dirty[s] = true;
                }
            }
            if (rest.getAmount() > 0) left.put(i, rest);
        }
        for (int s = 0; s < slots.length; s++) if (dirty[s]) io.set(s, slots[s]);
        return left;
    }

    static HashMap<Integer, ItemStack> removeItem(SlotIo io, ItemStack... items) {
        Objects.requireNonNull(items, "Items cannot be null");
        HashMap<Integer, ItemStack> left = new HashMap<>();
        ItemStack[] slots = storage(io, false);
        boolean[] dirty = new boolean[slots.length];
        for (int i = 0; i < items.length; i++) {
            ItemStack item = Objects.requireNonNull(items[i], "ItemStack cannot be null");
            int toDelete = item.getAmount();
            for (int s = 0; s < slots.length && toDelete > 0; s++) {
                ItemStack cur = slots[s];
                if (cur == null || !cur.isSimilar(item)) continue;
                if (cur.getAmount() <= toDelete) {
                    toDelete -= cur.getAmount();
                    slots[s] = null;
                } else {
                    cur.setAmount(cur.getAmount() - toDelete);
                    toDelete = 0;
                }
                dirty[s] = true;
            }
            if (toDelete > 0) {
                ItemStack rest = copy(item);
                rest.setAmount(toDelete);
                left.put(i, rest);
            }
        }
        for (int s = 0; s < slots.length; s++) if (dirty[s]) io.set(s, slots[s]);
        return left;
    }

    static HashMap<Integer, ItemStack> all(SlotIo io, Material m) {
        Objects.requireNonNull(m, "Material cannot be null");
        HashMap<Integer, ItemStack> out = new HashMap<>();
        ItemStack[] slots = storage(io, true);
        for (int i = 0; i < slots.length; i++) if (slots[i] != null && slots[i].getType() == m) out.put(i, slots[i]);
        return out;
    }

    static HashMap<Integer, ItemStack> all(SlotIo io, ItemStack item) {
        HashMap<Integer, ItemStack> out = new HashMap<>();
        if (item == null) return out;
        ItemStack[] slots = storage(io, true);
        for (int i = 0; i < slots.length; i++) if (item.equals(slots[i])) out.put(i, slots[i]);
        return out;
    }

    static boolean contains(SlotIo io, Material m) {
        Objects.requireNonNull(m, "Material cannot be null");
        for (ItemStack s : storage(io, false)) if (s != null && s.getType() == m) return true;
        return false;
    }

    static boolean contains(SlotIo io, ItemStack item) {
        if (item == null) return false;
        for (ItemStack s : storage(io, false)) if (item.equals(s)) return true;
        return false;
    }

    static boolean contains(SlotIo io, Material m, int amount) {
        Objects.requireNonNull(m, "Material cannot be null");
        if (amount <= 0) return true;
        for (ItemStack s : storage(io, false)) {
            if (s != null && s.getType() == m && (amount -= s.getAmount()) <= 0) return true;
        }
        return false;
    }

    static boolean contains(SlotIo io, ItemStack item, int amount) {
        if (item == null) return false;
        if (amount <= 0) return true;
        for (ItemStack s : storage(io, false)) if (item.equals(s) && --amount <= 0) return true;
        return false;
    }

    static boolean containsAtLeast(SlotIo io, ItemStack item, int amount) {
        if (item == null) return false;
        if (amount <= 0) return true;
        for (ItemStack s : storage(io, false)) if (item.isSimilar(s) && (amount -= s.getAmount()) <= 0) return true;
        return false;
    }

    static int first(SlotIo io, Material m) {
        Objects.requireNonNull(m, "Material cannot be null");
        ItemStack[] slots = storage(io, false);
        for (int i = 0; i < slots.length; i++) if (slots[i] != null && slots[i].getType() == m) return i;
        return -1;
    }

    static int first(SlotIo io, ItemStack item) {
        if (item == null) return -1;
        ItemStack[] slots = storage(io, false);
        for (int i = 0; i < slots.length; i++) if (item.equals(slots[i])) return i;
        return -1;
    }

    static int firstEmpty(SlotIo io) {
        ItemStack[] slots = storage(io, false);
        for (int i = 0; i < slots.length; i++) if (slots[i] == null) return i;
        return -1;
    }

    static void remove(SlotIo io, Material m) {
        Objects.requireNonNull(m, "Material cannot be null");
        ItemStack[] slots = storage(io, false);
        for (int i = 0; i < slots.length; i++) if (slots[i] != null && slots[i].getType() == m) io.set(i, null);
    }

    static void remove(SlotIo io, ItemStack item) {
        if (item == null) return;
        ItemStack[] slots = storage(io, false);
        for (int i = 0; i < slots.length; i++) if (item.equals(slots[i])) io.set(i, null);
    }

    static void clear(SlotIo io) {
        for (int i = 0; i < io.size(); i++) io.set(i, null);
    }

    static boolean isEmpty(SlotIo io) {
        for (ItemStack s : storage(io, false)) if (s != null) return false;
        return true;
    }

    static ListIterator<ItemStack> iterator(SlotIo io, int index) {
        List<ItemStack> snapshot = new ArrayList<>(Arrays.asList(io.all(true)));
        return new ListIterator<>() {
            int at = index < 0 ? snapshot.size() + index : index;
            int last = -1;

            @Override public boolean hasNext() { return at < snapshot.size(); }
            @Override public ItemStack next() { last = at; return snapshot.get(at++); }
            @Override public boolean hasPrevious() { return at > 0; }
            @Override public ItemStack previous() { last = --at; return snapshot.get(at); }
            @Override public int nextIndex() { return at; }
            @Override public int previousIndex() { return at - 1; }
            @Override public void remove() { throw new UnsupportedOperationException(); }

            @Override
            public void set(ItemStack e) {
                if (last < 0) throw new IllegalStateException();
                snapshot.set(last, e);
                io.set(last, e);
            }

            @Override public void add(ItemStack e) { throw new UnsupportedOperationException(); }
        };
    }
}
