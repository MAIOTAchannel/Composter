package dev.composter.bridge;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.UncheckedIOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.EnumMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.function.Consumer;

import org.bukkit.Material;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.ItemMeta;

import dev.composter.bridge.Dto.Ench;
import dev.composter.bridge.Dto.Stack;

/**
 * Item tables ({@code composter-items.tsv}: {@code name, id, maxStack, maxDamage}; id is the item registry / protocol id)
 * and conversion between Bukkit {@link ItemStack}s and {@link Stack}s.
 */
final class Items {
    private static final Map<Material, Integer> ID = new EnumMap<>(Material.class);
    private static Material[] byId = new Material[0];
    private static int[] maxStack = new int[0];
    private static int[] maxDamage = new int[0];

    static {
        List<String[]> rows = new ArrayList<>();
        int max = -1;
        try (var in = Items.class.getResourceAsStream("/composter-items.tsv")) {
            if (in == null) throw new IllegalStateException("resource composter-items.tsv missing from the bridge jar");
            BufferedReader r = new BufferedReader(new InputStreamReader(in, StandardCharsets.UTF_8));
            String line;
            while ((line = r.readLine()) != null) {
                if (line.isBlank()) continue;
                String[] f = line.split("\t");
                rows.add(f);
                max = Math.max(max, Integer.parseInt(f[1]));
            }
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
        byId = new Material[max + 1];
        maxStack = new int[max + 1];
        maxDamage = new int[max + 1];
        for (String[] f : rows) {
            int id = Integer.parseInt(f[1]);
            maxStack[id] = Integer.parseInt(f[2]);
            maxDamage[id] = Integer.parseInt(f[3]);
            Material m;
            try {
                m = Material.valueOf(f[0].toUpperCase(Locale.ROOT));
            } catch (IllegalArgumentException e) {
                continue; // an item this API version has no constant for
            }
            byId[id] = m;
            ID.put(m, id);
        }
    }

    private static final java.util.Set<String> NAMES = new java.util.HashSet<>();

    static {
        try (var in = Items.class.getResourceAsStream("/composter-items.tsv")) {
            BufferedReader r = new BufferedReader(new InputStreamReader(in, StandardCharsets.UTF_8));
            String line;
            while ((line = r.readLine()) != null) {
                if (!line.isBlank()) NAMES.add(line.substring(0, line.indexOf('\t')));
            }
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
    }

    private Items() {}

    /** True when the core's item registry has an item of this (lower-case, namespace-less) name. */
    static boolean hasName(String name) {
        return NAMES.contains(name);
    }

    /** Item id by name, or -1. */
    static int idOf(String name) {
        Material m;
        try {
            m = Material.valueOf(name.toUpperCase(Locale.ROOT));
        } catch (IllegalArgumentException e) {
            return -1;
        }
        Integer id = ID.get(m);
        return id == null ? (m == Material.AIR && NAMES.contains("air") ? 0 : -1) : id;
    }

    /** Item registry id of a material, or -1 when it is not an item (or air). */
    static int itemId(Material m) {
        if (m == null || m == Material.AIR || m == Material.CAVE_AIR || m == Material.VOID_AIR) return -1;
        Integer id = ID.get(m);
        return id == null ? -1 : id;
    }

    /** The material of an item id; null if unknown. */
    static Material material(int id) {
        return id >= 0 && id < byId.length ? byId[id] : null;
    }

    static int maxStackOf(int id) {
        return id >= 0 && id < maxStack.length ? maxStack[id] : 64;
    }

    static int maxDamageOf(int id) {
        return id >= 0 && id < maxDamage.length ? maxDamage[id] : 0;
    }

    /** Empty (null, air, amount 0 or not an item) gives null. */
    static Stack toDto(ItemStack s) {
        if (s == null || s.getAmount() <= 0) return null;
        int id = itemId(s.getType());
        if (id < 0) return null;
        String name = null;
        List<String> lore = List.of();
        List<Ench> enchants = List.of();
        boolean unbreakable = false;
        int damage = 0;
        String components = null;
        if (s.hasItemMeta() && s.getItemMeta() instanceof McsItemMeta m) {
            name = m.hasDisplayName() ? m.getDisplayName() : null;
            lore = m.hasLore() ? m.getLore() : List.of();
            unbreakable = m.isUnbreakable();
            damage = m.getDamage();
            components = m.componentsHex();
            List<Ench> e = new ArrayList<>();
            for (Map.Entry<Enchantment, Integer> en : m.getEnchants().entrySet()) {
                if (en.getKey() instanceof McsEnchantment me) e.add(new Ench(me.id(), en.getValue()));
            }
            enchants = e;
        }
        return new Stack(id, s.getAmount(), damage, name, lore, enchants, unbreakable, components);
    }

    /** A plain (detached) ItemStack; null for an empty slot gives an AIR stack as Bukkit does. */
    static ItemStack fromDto(Stack s) {
        if (s == null) return new ItemStack(Material.AIR);
        Material m = material(s.item());
        if (m == null) return new ItemStack(Material.AIR);
        ItemStack out = new ItemStack(m, s.count());
        applyMeta(out, s);
        return out;
    }

    private static void applyMeta(ItemStack out, Stack s) {
        if (s.name() == null && s.lore().isEmpty() && s.enchants().isEmpty() && !s.unbreakable() && s.damage() == 0
                && s.components() == null) {
            return;
        }
        Material material = out.getType();
        McsItemMeta meta = ComponentMetas.forMaterial(material);
        meta.setDisplayName(s.name());
        meta.setLore(s.lore());
        meta.setUnbreakable(s.unbreakable());
        meta.setDamage(s.damage());
        meta.loadComponents(s.components());
        for (Ench e : s.enchants()) {
            McsEnchantment en = McsEnchantment.byId(e.id());
            if (en != null) meta.addEnchant(en, e.level(), true);
        }
        out.setItemMeta(meta);
    }

    /**
     * An ItemStack that writes every change back through {@code writer} (Bukkit hands out live stacks from
     * {@code getItem}; plugins rely on {@code stack.setAmount(...)} sticking). Null for an empty slot.
     */
    static ItemStack live(Stack s, Consumer<ItemStack> writer) {
        if (s == null) return null;
        Material m = material(s.item());
        if (m == null) return null;
        LiveStack out = new LiveStack(m, s.count());
        applyMeta(out, s);
        out.writer = writer;
        return out;
    }

    /** See {@link #live}. Mutators write back after the change; {@code clone()} detaches. */
    static final class LiveStack extends ItemStack {
        private Consumer<ItemStack> writer;

        LiveStack(Material m, int amount) {
            super(m, amount);
        }

        private void flush() {
            if (writer != null) writer.accept(this);
        }

        @Override
        public void setAmount(int amount) {
            super.setAmount(amount);
            flush();
        }

        @Override
        public void setType(Material type) {
            super.setType(type);
            flush();
        }

        @Override
        public boolean setItemMeta(ItemMeta meta) {
            boolean r = super.setItemMeta(meta);
            flush();
            return r;
        }

        @Override
        public void setDurability(short d) {
            super.setDurability(d);
            flush();
        }

        @Override
        public void addUnsafeEnchantment(Enchantment e, int level) {
            super.addUnsafeEnchantment(e, level);
            flush();
        }

        @Override
        public int removeEnchantment(Enchantment e) {
            int r = super.removeEnchantment(e);
            flush();
            return r;
        }

        @Override
        public ItemStack clone() {
            ItemStack c = new ItemStack(getType(), getAmount());
            if (hasItemMeta()) c.setItemMeta(getItemMeta());
            return c;
        }
    }
}
