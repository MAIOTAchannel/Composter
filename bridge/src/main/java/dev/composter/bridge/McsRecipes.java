package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.inventory.BlastingRecipe;
import org.bukkit.inventory.CampfireRecipe;
import org.bukkit.inventory.FurnaceRecipe;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.Recipe;
import org.bukkit.inventory.RecipeChoice;
import org.bukkit.inventory.ShapedRecipe;
import org.bukkit.inventory.ShapelessRecipe;
import org.bukkit.inventory.SmokingRecipe;

import dev.composter.bridge.Dto.Stack;

/**
 * The core's recipes as Bukkit {@link Recipe} objects: the shaped and shapeless crafting recipes and the furnace,
 * blast furnace, smoker and campfire recipes of the data pack ({@code composter_data::recipes}), and the ones plugins add.
 * The core's tables are the truth (they change through {@code recipe_add_*}, {@code recipe_remove}, {@code recipe_clear}
 * and {@code recipe_reset}); this view is rebuilt whenever the core's generation moves, and a recipe a plugin added
 * keeps the object the plugin gave. Recipes whose result item has no {@link Material} constant, and ingredient items
 * without one, are left out.
 */
final class McsRecipes {
    private final CoreBackend core;
    private final Map<NamespacedKey, Recipe> byKey = new LinkedHashMap<>();
    /** Crafting recipes in core order (index = the core's recipe index), null where a recipe could not be built. */
    private final List<Recipe> crafting = new ArrayList<>();

    /** The recipes plugins added, as they gave them (the core only knows the shape of them). */
    private final Map<NamespacedKey, Recipe> plugin = new LinkedHashMap<>();
    /** The core recipe names behind one plugin recipe (a stonecutting recipe with several inputs is several). */
    private final Map<NamespacedKey, List<String>> coreNames = new HashMap<>();
    private String generation;

    McsRecipes(CoreBackend core) {
        this.core = core;
        rebuild("");
    }

    private void rebuild(String generation) {
        byKey.clear();
        crafting.clear();
        loadCrafting();
        loadCooking();
        // A plugin's recipe keeps its own object (stonecutting recipes only exist as these: the core's data pack ones are not listed).
        byKey.putAll(plugin);
        this.generation = generation;
    }

    /** Brings the view up to date with the core's tables. */
    private synchronized void sync() {
        String[] g = core.call("recipe_generation");
        String now = g == null || g.length == 0 ? "" : g[0];
        if (!now.equals(generation)) rebuild(now);
    }

    private static NamespacedKey key(String name) {
        return NamespacedKey.fromString(name);
    }

    private static List<Material> materials(int[] data, int at, int n) {
        List<Material> out = new ArrayList<>(n);
        for (int i = 0; i < n; i++) {
            Material m = Items.material(data[at + i]);
            if (m != null) out.add(m);
        }
        return out;
    }

    private void loadCrafting() {
        int[] d = core.recipeData();
        String[] names = core.recipeNames();
        int at = 1;
        for (int r = 0; r < d[0]; r++) {
            int kind = d[at++];
            int width = d[at++];
            int height = d[at++];
            int result = d[at++];
            int count = d[at++];
            int cells = d[at++];
            List<List<Material>> choices = new ArrayList<>(cells);
            for (int c = 0; c < cells; c++) {
                int n = d[at++];
                choices.add(n == 0 ? null : materials(d, at, n));
                at += n;
            }
            Material resultMaterial = Items.material(result);
            Recipe built = null;
            boolean complete = resultMaterial != null && choices.stream().noneMatch(c -> c != null && c.isEmpty());
            if (complete) {
                ItemStack out = new ItemStack(resultMaterial, count);
                NamespacedKey key = key(names[r]);
                if (kind == 0) {
                    ShapedRecipe shaped = new ShapedRecipe(key, out);
                    java.util.Map<Character, List<Material>> letters = new java.util.LinkedHashMap<>();
                    String[] shape = new String[height];
                    char next = 'A';
                    for (int y = 0; y < height; y++) {
                        StringBuilder row = new StringBuilder();
                        for (int x = 0; x < width; x++) {
                            List<Material> choice = choices.get(y * width + x);
                            if (choice == null) {
                                row.append(' ');
                            } else {
                                char letter = next++;
                                row.append(letter);
                                letters.put(letter, choice);
                            }
                        }
                        shape[y] = row.toString();
                    }
                    shaped.shape(shape);
                    letters.forEach((letter, choice) -> shaped.setIngredient(letter, new RecipeChoice.MaterialChoice(choice)));
                    built = shaped;
                } else {
                    ShapelessRecipe shapeless = new ShapelessRecipe(key, out);
                    for (List<Material> choice : choices) shapeless.addIngredient(new RecipeChoice.MaterialChoice(choice));
                    built = shapeless;
                }
                byKey.put(key, built);
            }
            crafting.add(built);
        }
    }

    private void loadCooking() {
        int[] d = core.cookingData();
        String[] names = core.cookingNames();
        int at = 1;
        for (int r = 0; r < d[0]; r++) {
            int kind = d[at++];
            int result = d[at++];
            int count = d[at++];
            int time = d[at++];
            float xp = Float.intBitsToFloat(d[at++]);
            int n = d[at++];
            List<Material> input = materials(d, at, n);
            at += n;
            Material resultMaterial = Items.material(result);
            if (resultMaterial == null || input.isEmpty()) continue;
            ItemStack out = new ItemStack(resultMaterial, count);
            NamespacedKey key = key(names[r]);
            RecipeChoice choice = new RecipeChoice.MaterialChoice(input);
            Recipe recipe = switch (kind) {
                case 0 -> new FurnaceRecipe(key, out, choice, xp, time);
                case 1 -> new BlastingRecipe(key, out, choice, xp, time);
                case 2 -> new SmokingRecipe(key, out, choice, xp, time);
                default -> new CampfireRecipe(key, out, choice, xp, time);
            };
            byKey.put(key, recipe);
        }
    }

    synchronized Recipe get(NamespacedKey key) {
        sync();
        return byKey.get(key);
    }

    synchronized List<Recipe> all() {
        sync();
        return Collections.unmodifiableList(new ArrayList<>(byKey.values()));
    }

    synchronized List<Recipe> forResult(ItemStack result) {
        sync();
        List<Recipe> out = new ArrayList<>();
        for (Recipe r : byKey.values()) {
            if (result.isSimilar(r.getResult())) out.add(r);
        }
        return out;
    }

    Iterator<Recipe> iterator() {
        Iterator<Recipe> it = all().iterator();
        return new Iterator<>() {
            @Override public boolean hasNext() { return it.hasNext(); }
            @Override public Recipe next() { return it.next(); }
        };
    }

    /** The crafting recipe a 2x2 or 3x3 grid (row-major, null or air = empty) matches, or null. */
    synchronized Recipe match(ItemStack[] matrix) {
        sync();
        int side = matrix.length == 4 ? 2 : matrix.length == 9 ? 3 : 0;
        if (side == 0) throw new IllegalArgumentException("Crafting recipes only support 2x2 or 3x3 grids");
        int[] cells = new int[matrix.length];
        for (int i = 0; i < matrix.length; i++) {
            Stack s = Items.toDto(matrix[i]);
            cells[i] = s == null ? -1 : s.item();
        }
        int index = core.matchCrafting(cells, side, side);
        return index < 0 || index >= crafting.size() ? null : crafting.get(index);
    }

    // ---- changing the recipes ----

    /** The item ids a recipe choice accepts, joined by commas, or null when the choice cannot be listed. */
    private static String choiceIds(RecipeChoice choice) {
        List<Material> materials = new ArrayList<>();
        if (choice instanceof RecipeChoice.MaterialChoice m) {
            materials.addAll(m.getChoices());
        } else if (choice instanceof RecipeChoice.ExactChoice e) {
            // Item data of an exact choice is not matched: the core's recipes see item types only.
            for (ItemStack s : e.getChoices()) materials.add(s.getType());
        } else {
            return null;
        }
        java.util.StringJoiner ids = new java.util.StringJoiner(",");
        java.util.Set<Integer> seen = new java.util.HashSet<>();
        for (Material m : materials) {
            int id = Items.itemId(m);
            if (id >= 0 && seen.add(id)) ids.add(Integer.toString(id));
        }
        return seen.isEmpty() ? null : ids.toString();
    }

    private static Stack resultOf(ItemStack result) {
        if (result == null || result.getType().isAir() || result.getAmount() <= 0) {
            throw new IllegalArgumentException("Recipe result must not be empty");
        }
        Stack s = Items.toDto(result);
        if (s == null) throw new IllegalArgumentException("Recipe result has no item type");
        return s;
    }

    /**
     * Adds a recipe to the core. False when the key is taken or the kind of recipe is not one the core's tables can
     * hold (smithing, transmute, special recipes).
     */
    synchronized boolean add(Recipe recipe) {
        if (!(recipe instanceof org.bukkit.Keyed keyed)) throw new IllegalArgumentException("Recipe must be keyed");
        NamespacedKey key = keyed.getKey();
        sync();
        if (byKey.containsKey(key)) return false;
        String name = key.toString();
        boolean added;
        List<String> names = new ArrayList<>(List.of(name));
        if (recipe instanceof ShapedRecipe shaped) {
            String[] shape = shaped.getShape();
            int width = 0;
            for (String row : shape) width = Math.max(width, row.length());
            List<String> args = new ArrayList<>(List.of(name, Integer.toString(width), Integer.toString(shape.length)));
            Map<Character, RecipeChoice> choices = shaped.getChoiceMap();
            for (String row : shape) {
                for (int x = 0; x < width; x++) {
                    char c = x < row.length() ? row.charAt(x) : ' ';
                    RecipeChoice choice = c == ' ' ? null : choices.get(c);
                    if (choice == null) {
                        args.add("-");
                    } else {
                        String ids = choiceIds(choice);
                        if (ids == null) return false;
                        args.add(ids);
                    }
                }
            }
            String[] r = core.callItems("recipe_add_shaped", List.of(resultOf(shaped.getResult())), args.toArray(String[]::new));
            added = r != null;
        } else if (recipe instanceof ShapelessRecipe shapeless) {
            List<String> args = new ArrayList<>(List.of(name));
            for (RecipeChoice choice : shapeless.getChoiceList()) {
                String ids = choiceIds(choice);
                if (ids == null) return false;
                args.add(ids);
            }
            String[] r = core.callItems("recipe_add_shapeless", List.of(resultOf(shapeless.getResult())), args.toArray(String[]::new));
            added = r != null;
        } else if (recipe instanceof org.bukkit.inventory.CookingRecipe<?> cooking) {
            int kind = recipe instanceof BlastingRecipe ? 1 : recipe instanceof SmokingRecipe ? 2 : recipe instanceof CampfireRecipe ? 3 : 0;
            String ids = choiceIds(cooking.getInputChoice());
            if (ids == null) return false;
            String[] r = core.callItems("recipe_add_cooking", List.of(resultOf(cooking.getResult())), name, Integer.toString(kind),
                    Integer.toString(cooking.getCookingTime()), Float.toString(cooking.getExperience()), ids);
            added = r != null;
        } else if (recipe instanceof org.bukkit.inventory.StonecuttingRecipe cutting) {
            String ids = choiceIds(cutting.getInputChoice());
            if (ids == null) return false;
            added = true;
            names.clear();
            int n = 0;
            for (String id : ids.split(",")) {
                String coreName = n == 0 ? name : name + "/" + n;
                n++;
                String[] r = core.callItems("recipe_add_stonecutting", List.of(resultOf(cutting.getResult())), coreName, id);
                if (r == null) {
                    added = false;
                    break;
                }
                names.add(coreName);
            }
            if (!added) {
                for (String done : names) core.call("recipe_remove", done);
                return false;
            }
        } else {
            return false;
        }
        if (!added) return false;
        plugin.put(key, recipe);
        coreNames.put(key, names);
        generation = null;
        return true;
    }

    synchronized boolean remove(NamespacedKey key) {
        sync();
        List<String> names = coreNames.getOrDefault(key, List.of(key.toString()));
        boolean removed = false;
        for (String name : names) removed |= core.call("recipe_remove", name) != null;
        plugin.remove(key);
        coreNames.remove(key);
        generation = null;
        return removed;
    }

    synchronized void clear() {
        core.call("recipe_clear");
        plugin.clear();
        coreNames.clear();
        generation = null;
    }

    synchronized void reset() {
        core.call("recipe_reset");
        plugin.clear();
        coreNames.clear();
        generation = null;
    }

    /** What crafting the matrix once makes: the recipe's result, the matrix less one of each ingredient, the leftovers. */
    org.bukkit.inventory.ItemCraftResult craft(ItemStack[] matrix) {
        Recipe recipe = match(matrix);
        ItemStack[] left = new ItemStack[matrix.length];
        for (int i = 0; i < matrix.length; i++) left[i] = matrix[i] == null ? null : matrix[i].clone();
        List<ItemStack> overflow = new ArrayList<>();
        ItemStack result = new ItemStack(Material.AIR);
        if (recipe != null) {
            result = recipe.getResult().clone();
            for (int i = 0; i < left.length; i++) {
                ItemStack s = left[i];
                if (s == null || s.getType().isAir()) continue;
                Material remainder = s.getType().getCraftingRemainingItem();
                s.setAmount(s.getAmount() - 1);
                if (s.getAmount() <= 0) left[i] = null;
                if (remainder != null && !remainder.isAir()) {
                    if (left[i] == null) left[i] = new ItemStack(remainder);
                    else overflow.add(new ItemStack(remainder));
                }
            }
        }
        ItemStack res = result;
        List<ItemStack> over = List.copyOf(overflow);
        return new org.bukkit.inventory.ItemCraftResult() {
            @Override public ItemStack getResult() { return res; }
            @Override public ItemStack[] getResultingMatrix() { return left; }
            @Override public List<ItemStack> getOverflowItems() { return over; }
        };
    }
    /** Distinct recipe kinds by count, for tests. */
    Map<String, Integer> counts() {
        Map<String, Integer> out = new HashMap<>();
        for (Recipe r : byKey.values()) out.merge(r.getClass().getSimpleName(), 1, Integer::sum);
        return out;
    }
}
