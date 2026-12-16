package dev.composter.bridge;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.UncheckedIOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.BitSet;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.bukkit.NamespacedKey;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.enchantments.EnchantmentTarget;
import org.bukkit.inventory.ItemStack;

/**
 * An enchantment of the core's registry ({@code composter-enchantments.tsv}: {@code name, id, maxLevel}; ids are the
 * core's enchantment ids). Eligibility and exclusion sets come from composter-data's MCSQ v1 rules.
 */
final class McsEnchantment extends Enchantment {
    /**
     * Held in a separate class so loading {@code composter-enchantments.tsv} does not deadlock with
     * {@link Enchantment}'s static initializer (which queries {@link #all()} while initializing).
     */
    private static final class Table {
        static final Map<String, McsEnchantment> BY_NAME = new LinkedHashMap<>();
        static final List<McsEnchantment> BY_ID = new ArrayList<>();

        static {
            try (var in = McsEnchantment.class.getResourceAsStream("/composter-enchantments.tsv")) {
                if (in == null) {
                    throw new IllegalStateException("resource composter-enchantments.tsv missing from the bridge jar");
                }
                BufferedReader r = new BufferedReader(new InputStreamReader(in, StandardCharsets.UTF_8));
                String line;
                while ((line = r.readLine()) != null) {
                    if (line.isBlank()) continue;
                    String[] f = line.split("\t");
                    McsEnchantment e = new McsEnchantment(f[0], Integer.parseInt(f[1]), Integer.parseInt(f[2]));
                    BY_NAME.put(f[0], e);
                    while (BY_ID.size() <= e.id) BY_ID.add(null);
                    BY_ID.set(e.id, e);
                }
            } catch (IOException e) {
                throw new UncheckedIOException(e);
            }
        }
    }

    /** Read lazily, after the Bukkit registry has finished bootstrapping. */
    private record Rule(boolean treasure, boolean curse, BitSet excluded, BitSet supported) {
        static final Rule[] ALL = read();

        private static Rule[] read() {
            try (var in = McsEnchantment.class.getResourceAsStream("/enchant_rules.bin")) {
                if (in == null) throw new IllegalStateException("Missing enchant_rules.bin");
                ByteBuffer b = ByteBuffer.wrap(in.readAllBytes()).order(ByteOrder.LITTLE_ENDIAN);
                if (b.getInt() != 0x5153434d || b.getInt() != 1) throw new IllegalStateException("Expected MCSQ v1");
                int items = b.getInt();
                b.position(b.position() + items); // enchanting-table quality per item
                int count = b.getInt();
                if (count != Table.BY_ID.size()) throw new IllegalStateException("Enchantment registry mismatch");
                Rule[] rules = new Rule[count];
                for (int i = 0; i < count; ++i) {
                    b.position(b.position() + 18); // weight, anvil cost, four cost parameters
                    byte flags = b.get();
                    b.get(); // table order
                    BitSet exclusive = new BitSet(count);
                    for (int n = Byte.toUnsignedInt(b.get()); n > 0; --n) exclusive.set(Byte.toUnsignedInt(b.get()));
                    BitSet supported = new BitSet(items);
                    for (int n = Short.toUnsignedInt(b.getShort()); n > 0; --n) supported.set(Short.toUnsignedInt(b.getShort()));
                    int primary = Short.toUnsignedInt(b.getShort());
                    b.position(b.position() + 2 * primary);
                    rules[i] = new Rule((flags & 2) != 0, (flags & 4) != 0, exclusive, supported);
                }
                return rules;
            } catch (IOException e) {
                throw new UncheckedIOException(e);
            }
        }
    }

    private final String name;
    private final int id;
    private final int maxLevel;
    private final NamespacedKey key;

    private McsEnchantment(String name, int id, int maxLevel) {
        this.name = name;
        this.id = id;
        this.maxLevel = maxLevel;
        this.key = NamespacedKey.minecraft(name);
    }

    /** Null for an unknown key. */
    static McsEnchantment byKey(NamespacedKey key) {
        return key == null || !key.getNamespace().equals(NamespacedKey.MINECRAFT) ? null : Table.BY_NAME.get(key.getKey());
    }

    static McsEnchantment byId(int id) {
        return id >= 0 && id < Table.BY_ID.size() ? Table.BY_ID.get(id) : null;
    }

    static List<McsEnchantment> all() {
        return List.copyOf(Table.BY_NAME.values());
    }

    int id() {
        return id;
    }

    @Override
    public String getName() {
        return name.toUpperCase(java.util.Locale.ROOT);
    }

    @Override
    public int getMaxLevel() {
        return maxLevel;
    }

    @Override
    public int getStartLevel() {
        return 1;
    }

    @Override
    public EnchantmentTarget getItemTarget() {
        return switch (name) {
            case "protection", "fire_protection", "blast_protection", "projectile_protection", "thorns" -> EnchantmentTarget.ARMOR;
            case "feather_falling", "depth_strider", "frost_walker", "soul_speed" -> EnchantmentTarget.ARMOR_FEET;
            case "swift_sneak" -> EnchantmentTarget.ARMOR_LEGS;
            case "respiration", "aqua_affinity" -> EnchantmentTarget.ARMOR_HEAD;
            case "sharpness", "smite", "bane_of_arthropods", "knockback", "fire_aspect", "looting", "sweeping_edge" -> EnchantmentTarget.WEAPON;
            case "efficiency", "silk_touch", "fortune" -> EnchantmentTarget.TOOL;
            case "power", "punch", "flame", "infinity" -> EnchantmentTarget.BOW;
            case "luck_of_the_sea", "lure" -> EnchantmentTarget.FISHING_ROD;
            case "loyalty", "impaling", "riptide", "channeling" -> EnchantmentTarget.TRIDENT;
            case "multishot", "quick_charge", "piercing" -> EnchantmentTarget.CROSSBOW;
            case "unbreaking", "mending" -> EnchantmentTarget.BREAKABLE;
            case "binding_curse" -> EnchantmentTarget.WEARABLE;
            case "vanishing_curse" -> EnchantmentTarget.VANISHABLE;
            default -> EnchantmentTarget.ALL;
        };
    }

    @Override
    public boolean isTreasure() {
        return Rule.ALL[id].treasure();
    }

    @Override
    public boolean isCursed() {
        return Rule.ALL[id].curse();
    }

    @Override
    public boolean conflictsWith(Enchantment other) {
        if (!(other instanceof McsEnchantment e)) return false;
        return id == e.id || Rule.ALL[id].excluded().get(e.id) || Rule.ALL[e.id].excluded().get(id);
    }

    @Override
    public boolean canEnchantItem(ItemStack item) {
        int itemId = Items.itemId(item.getType());
        return itemId >= 0 && Rule.ALL[id].supported().get(itemId);
    }

    @Override
    public NamespacedKey getKeyOrThrow() {
        return key;
    }

    @Override
    public NamespacedKey getKeyOrNull() {
        return key;
    }

    @Override
    public NamespacedKey getKey() {
        return key;
    }

    @Override
    public String getTranslationKey() {
        return "enchantment.minecraft." + name;
    }

    @Override
    public boolean isRegistered() {
        return true;
    }

    @Override
    public boolean equals(Object o) {
        return o instanceof McsEnchantment e && e.id == id;
    }

    @Override
    public int hashCode() {
        return id;
    }

    @Override
    public String toString() {
        return "McsEnchantment[" + key + "]";
    }
}
