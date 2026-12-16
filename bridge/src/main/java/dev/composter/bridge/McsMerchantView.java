package dev.composter.bridge;

import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.Merchant;
import org.bukkit.inventory.MerchantInventory;
import org.bukkit.inventory.MerchantRecipe;
import org.bukkit.inventory.view.MerchantView;

/** The trading window of a villager, a wandering trader or a plugin's merchant: payment (0, 1) and result (2). */
final class McsMerchantView extends McsInventoryView implements MerchantView {
    private final Merchant merchant;

    McsMerchantView(McsServer server, McsPlayer player, McsInventory container, Merchant merchant, int selected) {
        super(server, player, Kind.GENERIC, new MerchantItems(server, container, merchant, selected));
        this.merchant = merchant;
    }

    @Override public MerchantInventory getTopInventory() { return (MerchantInventory) top; }
    @Override public Merchant getMerchant() { return merchant; }
    @Override public InventoryType getType() { return InventoryType.MERCHANT; }

    private static final class MerchantItems extends McsInventory implements MerchantInventory {
        private final Merchant merchant;
        private final int selected;

        MerchantItems(McsServer server, McsInventory inventory, Merchant merchant, int selected) {
            super(server, inventory.id, inventory.getHolder(), inventory.getSize(), inventory.title(), inventory.getLocation());
            this.merchant = merchant;
            this.selected = selected;
        }

        @Override public InventoryType getType() { return InventoryType.MERCHANT; }
        @Override public int getSelectedRecipeIndex() { return selected; }

        @Override
        public MerchantRecipe getSelectedRecipe() {
            return selected >= 0 && selected < merchant.getRecipeCount() ? merchant.getRecipe(selected) : null;
        }

        @Override public Merchant getMerchant() { return merchant; }
    }
}
