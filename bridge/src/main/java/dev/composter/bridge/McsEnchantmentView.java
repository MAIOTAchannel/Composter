package dev.composter.bridge;

import org.bukkit.enchantments.EnchantmentOffer;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.EnchantingInventory;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.view.EnchantmentView;

/** An enchanting view during offer preparation. */
final class McsEnchantmentView extends McsInventoryView implements EnchantmentView {
    private final EnchantmentOffer[] offers;
    private final int seed;

    McsEnchantmentView(McsServer server, McsPlayer player, McsInventory inventory,
                       int seed, EnchantmentOffer[] offers) {
        super(server, player, Kind.GENERIC, new EnchantingItems(server, inventory));
        this.seed = seed;
        this.offers = offers;
    }

    @Override public EnchantingInventory getTopInventory() { return (EnchantingInventory) top; }
    @Override public InventoryType getType() { return InventoryType.ENCHANTING; }
    private int[] current() {
        int[] state = server.core().enchantmentOffers(((McsInventory) top).id);
        if (state == null || state.length != 10) throw new IllegalStateException("Enchanting view is closed");
        return state;
    }
    @Override public int getEnchantmentSeed() { return offers == null ? current()[0] : seed; }
    @Override public EnchantmentOffer[] getOffers() {
        if (offers != null) return offers.clone();
        int[] state = current();
        var result = new EnchantmentOffer[3];
        for (int i = 0; i < 3; i++) {
            var enchant = McsEnchantment.byId(state[2 + 3*i]);
            if (enchant != null) result[i] = new EnchantmentOffer(enchant, state[3 + 3*i], state[1 + 3*i]);
        }
        return result;
    }
    @Override public void setOffers(EnchantmentOffer[] values) {
        if (values == null || values.length != 3) throw new IllegalArgumentException("Expected three offers");
        if (offers != null) { System.arraycopy(values, 0, offers, 0, 3); return; }
        int[] encoded = new int[9];
        for (int i = 0; i < 3; i++) {
            EnchantmentOffer offer = values[i];
            if (offer == null) { encoded[3*i + 1] = -1; encoded[3*i + 2] = -1; }
            else if (offer.getEnchantment() instanceof McsEnchantment enchant) {
                encoded[3*i] = offer.getCost(); encoded[3*i + 1] = enchant.id(); encoded[3*i + 2] = offer.getEnchantmentLevel();
            } else throw new IllegalArgumentException("Unknown enchantment");
        }
        if (!server.core().setEnchantmentOffers(((McsInventory) top).id, encoded)) throw new IllegalStateException("Enchanting view is closed");
    }

    private static final class EnchantingItems extends McsInventory implements EnchantingInventory {
        EnchantingItems(McsServer server, McsInventory inventory) {
            super(server, inventory.id, inventory.getHolder(), inventory.getSize(), inventory.title(), inventory.getLocation());
        }
        @Override public InventoryType getType() { return InventoryType.ENCHANTING; }
        @Override public void setItem(ItemStack item) { setItem(0, item); }
        @Override public ItemStack getItem() { return getItem(0); }
        @Override public void setSecondary(ItemStack item) { setItem(1, item); }
        @Override public ItemStack getSecondary() { return getItem(1); }
    }
}
