package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

import org.bukkit.Bukkit;
import org.bukkit.entity.Entity;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.MerchantRecipe;

import dev.composter.bridge.CoreBackend.StackAnswer;
import dev.composter.bridge.Dto.Stack;

/** The live offers of an AbstractVillager, never a duplicate virtual merchant. */
final class NpcMerchant {
    private NpcMerchant() {}

    static Object handle(Entity entity, String method, Object[] args) {
        if (entity.getEntityId() < 0) throw new IllegalStateException("A detached merchant has no offers");
        return ((McsWorld) entity.getWorld()).inDimension(() -> {
            var server = (McsServer) Bukkit.getServer();
            return switch (method) {
                case "getTrader", "isTrading" -> {
                    String[] trader = call(entity, "trader", List.of()).lines();
                    if (method.equals("isTrading")) yield trader.length != 0;
                    yield trader.length == 0 ? null : server.playerFor(UUID.fromString(trader[0]));
                }
                case "getRecipes" -> read(entity);
                case "getRecipe" -> read(entity).get((int) args[0]);
                case "getRecipeCount" -> count(entity);
                case "setRecipe" -> {
                    int index = java.util.Objects.checkIndex((int) args[0], count(entity));
                    write(entity, "replace:" + index, java.util.Collections.singletonList(args[1]));
                    yield null;
                }
                case "setRecipes" -> {
                    write(entity, "set", (List<?>) args[0]);
                    yield null;
                }
                default -> throw new AbstractMethodError(method);
            };
        });
    }

    private static StackAnswer call(Entity entity, String op, List<Stack> stacks, String... rows) {
        var args = new String[3 + rows.length];
        args[0] = Integer.toString(entity.getEntityId());
        args[1] = entity.getUniqueId().toString();
        args[2] = op;
        System.arraycopy(rows, 0, args, 3, rows.length);
        StackAnswer result = ((McsServer) Bukkit.getServer()).core().callStacks("npc_offers", stacks, args);
        if (result == null) throw new IllegalStateException("The merchant is no longer available");
        return result;
    }

    private static int count(Entity entity) {
        return Integer.parseInt(call(entity, "count", List.of()).lines()[0]);
    }

    private static List<MerchantRecipe> read(Entity entity) {
        var answer = call(entity, "read", List.of());
        var recipes = new ArrayList<MerchantRecipe>();
        int i = 0;
        for (String row : answer.lines()) {
            String[] fields = row.split(";");
            var recipe = new MerchantRecipe(Items.fromDto(answer.stacks().get(i + 2)),
                    Integer.parseInt(fields[1]), Integer.parseInt(fields[0]), fields[3].equals("1"),
                    Integer.parseInt(fields[2]), Float.parseFloat(fields[4]), Integer.parseInt(fields[5]),
                    Integer.parseInt(fields[6]));
            recipe.addIngredient(Items.fromDto(answer.stacks().get(i)));
            if (answer.stacks().get(i + 1) != null) recipe.addIngredient(Items.fromDto(answer.stacks().get(i + 1)));
            recipes.add(recipe);
            i += 3;
        }
        return List.copyOf(recipes);
    }

    private static Stack checked(ItemStack stack) {
        if (stack == null || stack.getAmount() < 1 || stack.getAmount() > 99) {
            throw new IllegalArgumentException("Invalid trade stack size");
        }
        Stack value = Items.toDto(stack);
        if (value == null) throw new IllegalArgumentException("Invalid trade item");
        return value;
    }

    private static void write(Entity entity, String op, List<?> recipes) {
        if (recipes == null || recipes.size() > 64) throw new IllegalArgumentException("Expected at most 64 trades");
        var stacks = new ArrayList<Stack>();
        var rows = new ArrayList<String>();
        for (Object raw : recipes) {
            if (!(raw instanceof MerchantRecipe r)) throw new IllegalArgumentException("Invalid recipe");
            var costs = r.getIngredients();
            if (costs.isEmpty() || costs.size() > 2 || !Float.isFinite(r.getPriceMultiplier())) {
                throw new IllegalArgumentException("Invalid trade ingredients or price");
            }
            stacks.add(checked(costs.get(0)));
            stacks.add(costs.size() > 1 ? checked(costs.get(1)) : null);
            stacks.add(checked(r.getResult()));
            rows.add(r.getMaxUses() + ";" + r.getUses() + ";" + r.getVillagerExperience() + ";"
                    + (r.hasExperienceReward() ? 1 : 0) + ";" + r.getPriceMultiplier() + ";"
                    + r.getDemand() + ";" + r.getSpecialPrice());
        }
        var result = call(entity, op, stacks, rows.toArray(String[]::new));
        if (result.lines().length != 0) throw new IllegalArgumentException("Unsupported merchant cost or result");
    }
}
