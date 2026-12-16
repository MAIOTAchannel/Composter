package dev.composter.bridge;

import java.util.Collection;
import java.util.Random;
import java.util.concurrent.atomic.AtomicBoolean;

import org.bukkit.Bukkit;
import org.bukkit.NamespacedKey;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.ItemStack;
import org.bukkit.loot.LootContext;
import org.bukkit.loot.LootTable;

/** A reference from a structure's stored tag. Do not consult a world or roll a
 * table in a generation callback. No region, tile or chunk is retained here. */
record StructureLoot(NamespacedKey key, AtomicBoolean active) implements LootTable {
    @Override public NamespacedKey getKey() { return key; }

    private LootTable live() {
        if (active.get() || !Bukkit.isPrimaryThread()) {
            throw new IllegalStateException("Loot can only be rolled on the main thread after generation");
        }
        LootTable result = Bukkit.getLootTable(key);
        if (result == null) throw new IllegalStateException("Unknown loot table " + key);
        return result;
    }

    @Override public Collection<ItemStack> populateLoot(Random random, LootContext context) {
        return live().populateLoot(random, context);
    }

    @Override public void fillInventory(Inventory target, Random random, LootContext context) {
        live().fillInventory(target, random, context);
    }
}
