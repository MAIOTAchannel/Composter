package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

import org.bukkit.entity.HumanEntity;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.Merchant;
import org.bukkit.inventory.MerchantRecipe;

import dev.composter.bridge.Dto.Stack;

/**
 * A merchant a plugin made ({@code Bukkit.createMerchant}): its offers live in the core (a trader without a body), so
 * the trade window works like a villager's. The recipes are copied in on every change; the uses the core counted come
 * back when they are read.
 */
final class McsMerchant implements Merchant {
    private final McsServer server;
    private final String title;
    private final int id;
    private final List<MerchantRecipe> recipes = new ArrayList<>();

    McsMerchant(McsServer server, String title) {
        this.server = server;
        this.title = title == null ? "Villager" : title;
        String[] r = server.core().call("merchant_create");
        if (r == null || r.length < 1) throw new IllegalStateException("The core could not create a merchant");
        this.id = Integer.parseInt(r[0]);
    }

    int id() { return id; }

    String title() { return title; }

    /** Writes the recipes to the core (the offers it holds are replaced; the trade window of a trader refreshes). */
    void push() {
        List<Stack> items = new ArrayList<>();
        List<String> args = new ArrayList<>();
        args.add(Integer.toString(id));
        for (MerchantRecipe r : recipes) {
            List<ItemStack> in = r.getIngredients();
            if (in.isEmpty()) continue;
            items.add(Items.toDto(in.get(0)));
            items.add(in.size() > 1 ? Items.toDto(in.get(1)) : null);
            items.add(Items.toDto(r.getResult()));
            args.add(r.getMaxUses() + ";" + r.getUses() + ";" + r.getVillagerExperience() + ";" + (r.hasExperienceReward() ? 1 : 0)
                    + ";" + r.getPriceMultiplier() + ";" + r.getDemand() + ";" + r.getSpecialPrice());
        }
        server.core().callItems("merchant_set_offers", items, args.toArray(new String[0]));
    }

    private void pull() {
        String[] uses = server.core().call("merchant_uses", Integer.toString(id));
        if (uses == null) return;
        // Recipes without an ingredient never reach the core; the others keep their order.
        int k = 0;
        for (MerchantRecipe r : recipes) {
            if (r.getIngredients().isEmpty()) continue;
            if (k < uses.length) r.setUses(Integer.parseInt(uses[k]));
            k++;
        }
    }

    private static MerchantRecipe copy(MerchantRecipe r) {
        if (r == null) throw new IllegalArgumentException("recipe cannot be null");
        MerchantRecipe c = new MerchantRecipe(r.getResult(), r.getUses(), r.getMaxUses(), r.hasExperienceReward(),
                r.getVillagerExperience(), r.getPriceMultiplier(), r.getDemand(), r.getSpecialPrice());
        c.setIngredients(r.getIngredients());
        return c;
    }

    @Override
    public List<MerchantRecipe> getRecipes() {
        pull();
        return java.util.Collections.unmodifiableList(recipes);
    }

    @Override
    public void setRecipes(List<MerchantRecipe> list) {
        recipes.clear();
        for (MerchantRecipe r : list) recipes.add(copy(r));
        push();
    }

    @Override
    public MerchantRecipe getRecipe(int i) throws IndexOutOfBoundsException {
        pull();
        return recipes.get(i);
    }

    @Override
    public void setRecipe(int i, MerchantRecipe recipe) throws IndexOutOfBoundsException {
        recipes.set(i, copy(recipe));
        push();
    }

    @Override public int getRecipeCount() { return recipes.size(); }

    @Override
    public boolean isTrading() {
        return getTrader() != null;
    }

    @Override
    public HumanEntity getTrader() {
        String[] r = server.core().call("merchant_trader", Integer.toString(id));
        if (r == null || r.length == 0) return null;
        return server.playerFor(UUID.fromString(r[0]));
    }
}
