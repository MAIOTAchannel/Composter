package dev.composter.bridge;

import org.bukkit.inventory.ItemStack;

/** Slot-level access an inventory gives {@link InvOps}. Empty slots are null. */
interface SlotIo {
    int size();

    /** Number of leading slots that add/remove/contains/first/... work on (36 for a player inventory). */
    int storageSize();

    /** One slot; a live stack (changes write back) or a detached copy. Null when empty. */
    ItemStack get(int i, boolean live);

    /** Null or air clears the slot. */
    void set(int i, ItemStack stack);

    /** All {@link #size()} slots. */
    ItemStack[] all(boolean live);

    int maxStack();
}
