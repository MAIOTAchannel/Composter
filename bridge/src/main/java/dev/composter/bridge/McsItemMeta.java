package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collection;
import java.util.EnumSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.function.Function;

import org.bukkit.Color;
import org.bukkit.Material;
import org.bukkit.Sound;
import org.bukkit.Tag;
import org.bukkit.damage.DamageType;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.components.AttackRangeComponent;
import org.bukkit.inventory.meta.components.BlocksAttacksComponent;
import org.bukkit.inventory.meta.components.EquippableComponent;
import org.bukkit.inventory.meta.components.FoodComponent;
import org.bukkit.inventory.meta.components.JukeboxPlayableComponent;
import org.bukkit.inventory.meta.components.KineticWeaponComponent;
import org.bukkit.inventory.meta.components.PiercingWeaponComponent;
import org.bukkit.inventory.meta.components.SwingAnimationComponent;
import org.bukkit.inventory.meta.components.ToolComponent;
import org.bukkit.inventory.meta.components.UseCooldownComponent;
import org.bukkit.inventory.meta.components.UseEffectsComponent;
import org.bukkit.inventory.meta.components.WeaponComponent;
import org.bukkit.inventory.meta.components.consumable.ConsumableComponent;
import org.bukkit.inventory.meta.tags.CustomItemTagContainer;
import org.bukkit.inventory.meta.tags.ItemTagAdapterContext;
import org.bukkit.inventory.meta.tags.ItemTagType;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.attribute.Attribute;
import org.bukkit.attribute.AttributeModifier;
import org.bukkit.configuration.serialization.ConfigurationSerializable;
import org.bukkit.configuration.serialization.SerializableAs;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.EquipmentSlotGroup;
import org.bukkit.inventory.ItemFlag;
import org.bukkit.inventory.ItemRarity;
import org.bukkit.inventory.meta.components.CustomModelDataComponent;
import org.bukkit.persistence.PersistentDataContainer;

import com.google.common.collect.ArrayListMultimap;
import com.google.common.collect.Multimap;

import dev.composter.bridge.stub.DamageableStub;

/**
 * The item meta of every item (it is always {@link org.bukkit.inventory.meta.Damageable}).
 *
 * <p>Display name, lore, enchantments, unbreakable and damage are the fields of the core's {@code ItemMeta} and the
 * stack's durability. Everything else that is modelled here lives in {@link #components}, a map of vanilla
 * components in their NBT form ({@code minecraft:custom_model_data}, {@code minecraft:attribute_modifiers},
 * {@code minecraft:tooltip_display} (item flags and hidden tooltip), {@code minecraft:item_name}, {@code max_stack_size},
 * {@code max_damage}, {@code rarity}, {@code item_model}, {@code tooltip_style}, {@code enchantment_glint_override},
 * {@code glider}, {@code damage_resistant}, {@code custom_data}), which the core keeps as the opaque
 * "preserved components" of the stack: they round-trip through every slot and the world save. Components this class
 * does not know are kept untouched. {@link org.bukkit.persistence.PersistentDataContainer} values are the
 * {@code PublicBukkitValues} of {@code minecraft:custom_data}.
 *
 * <p>Food, tool, equippable, consumable, use cooldown/remainder, enchantable, jukebox playable, break sound, damage
 * type/resistance, the weapon components and the rest of the item components are NBT-backed objects of
 * {@link ItemComponents}, stored in the same map in the vanilla codec form.
 */
@SerializableAs("ItemMeta")
public class McsItemMeta extends DamageableStub implements ConfigurationSerializable, org.bukkit.inventory.meta.Repairable {
    private static final String CUSTOM_MODEL_DATA = "minecraft:custom_model_data";
    private static final String ATTRIBUTES = "minecraft:attribute_modifiers";
    private static final String TOOLTIP = "minecraft:tooltip_display";
    private static final String ITEM_NAME = "minecraft:item_name";
    private static final String MAX_STACK = "minecraft:max_stack_size";
    private static final String MAX_DAMAGE = "minecraft:max_damage";
    private static final String RARITY = "minecraft:rarity";
    private static final String ITEM_MODEL = "minecraft:item_model";
    private static final String TOOLTIP_STYLE = "minecraft:tooltip_style";
    private static final String GLINT = "minecraft:enchantment_glint_override";
    private static final String GLIDER = "minecraft:glider";
    private static final String DAMAGE_RESISTANT = "minecraft:damage_resistant";
    private static final String CUSTOM_DATA = "minecraft:custom_data";
    private static final String PUBLIC_VALUES = "PublicBukkitValues";
    private static final String FIRE_TAG = "#minecraft:is_fire";

    private String displayName;
    private List<String> lore;
    private final Map<Enchantment, Integer> enchants = new LinkedHashMap<>();
    private boolean unbreakable;
    private int damage;
    /** Preserved vanilla components (NBT form), without {@code custom_data}'s {@code PublicBukkitValues}. */
    final Map<String, Object> components = new LinkedHashMap<>();
    private final Map<String, Object> pdc = new LinkedHashMap<>();

    McsItemMeta() {}

    McsItemMeta(McsItemMeta o) {
        displayName = o.displayName;
        lore = o.lore == null ? null : new ArrayList<>(o.lore);
        enchants.putAll(o.enchants);
        unbreakable = o.unbreakable;
        damage = o.damage;
        components.putAll(Nbt.copyMap(o.components));
        pdc.putAll(Nbt.copyMap(o.pdc));
    }

    /** Takes the common fields and the preserved components of another meta (a meta made for another material). */
    void absorb(McsItemMeta o) {
        displayName = o.displayName;
        lore = o.lore == null ? null : new ArrayList<>(o.lore);
        enchants.clear();
        enchants.putAll(o.enchants);
        unbreakable = o.unbreakable;
        damage = o.damage;
        components.clear();
        components.putAll(Nbt.copyMap(o.components));
        pdc.clear();
        pdc.putAll(Nbt.copyMap(o.pdc));
    }

    // ---- the core's components ----

    /**
     * The preserved components as hex of network-NBT bytes (what {@code Dto.Stack#components()} carries), or null when
     * there are none.
     */
    String componentsHex() {
        Map<String, Object> all = preserved();
        return all.isEmpty() ? null : Nbt.toHex(Nbt.write(all));
    }

    /** The preserved components with the persistent data merged back into {@code custom_data}. */
    Map<String, Object> preserved() {
        Map<String, Object> all = new LinkedHashMap<>(components);
        if (!pdc.isEmpty()) {
            Map<String, Object> data = all.get(CUSTOM_DATA) instanceof Map<?, ?> m ? new LinkedHashMap<>(cast(m)) : new LinkedHashMap<>();
            data.put(PUBLIC_VALUES, Nbt.copy(pdc));
            all.put(CUSTOM_DATA, data);
        }
        return all;
    }

    /**
     * Every component of the item in vanilla form: the preserved ones plus the display name, lore, enchantments,
     * unbreakable and damage this class keeps as fields.
     */
    Map<String, Object> allComponents() {
        Map<String, Object> all = new LinkedHashMap<>();
        if (displayName != null) all.put("minecraft:custom_name", displayName);
        if (hasLore()) all.put("minecraft:lore", new ArrayList<Object>(lore));
        if (!enchants.isEmpty()) {
            Map<String, Object> e = new LinkedHashMap<>();
            for (Map.Entry<Enchantment, Integer> en : enchants.entrySet()) e.put(en.getKey().getKey().toString(), en.getValue());
            all.put("minecraft:enchantments", e);
        }
        if (unbreakable) all.put("minecraft:unbreakable", new LinkedHashMap<String, Object>());
        if (damage > 0) all.put("minecraft:damage", damage);
        all.putAll(Nbt.copyMap(preserved()));
        return all;
    }

    /** The meta of {@link #allComponents()}'s form (what a stack in a {@code use_remainder} component carries). */
    static McsItemMeta fromAllComponents(Map<String, Object> all) {
        McsItemMeta meta = new McsItemMeta();
        Map<String, Object> rest = new LinkedHashMap<>();
        for (Map.Entry<String, Object> e : all.entrySet()) {
            String key = e.getKey().indexOf(':') < 0 ? "minecraft:" + e.getKey() : e.getKey();
            Object v = e.getValue();
            switch (key) {
                case "minecraft:custom_name" -> meta.displayName = plainText(v);
                case "minecraft:lore" -> {
                    if (v instanceof List<?> l) meta.setLore(l.stream().map(McsItemMeta::plainText).toList());
                }
                case "minecraft:enchantments" -> {
                    if (v instanceof Map<?, ?> m) {
                        for (Map.Entry<?, ?> en : m.entrySet()) {
                            NamespacedKey k = NamespacedKey.fromString(String.valueOf(en.getKey()));
                            Enchantment ench = k == null ? null : Registry.ENCHANTMENT.get(k);
                            if (ench instanceof McsEnchantment && en.getValue() instanceof Number n) meta.addEnchant(ench, n.intValue(), true);
                        }
                    }
                }
                case "minecraft:unbreakable" -> meta.unbreakable = true;
                case "minecraft:damage" -> meta.setDamage(v instanceof Number n ? n.intValue() : 0);
                default -> rest.put(key, Nbt.copy(v));
            }
        }
        meta.loadMap(rest);
        return meta;
    }

    /** Replaces the preserved components with those of {@link #componentsHex()}. */
    void loadComponents(String hex) {
        components.clear();
        pdc.clear();
        if (hex == null) return;
        loadMap(Nbt.read(Nbt.fromHex(hex)));
    }

    private void loadMap(Map<String, Object> all) {
        components.clear();
        pdc.clear();
        for (Map.Entry<String, Object> e : all.entrySet()) {
            String key = e.getKey().indexOf(':') < 0 ? "minecraft:" + e.getKey() : e.getKey();
            components.put(key, e.getValue());
        }
        if (components.get(CUSTOM_DATA) instanceof Map<?, ?> data) {
            Map<String, Object> d = new LinkedHashMap<>(cast(data));
            if (d.remove(PUBLIC_VALUES) instanceof Map<?, ?> values) pdc.putAll(cast(values));
            if (d.isEmpty()) components.remove(CUSTOM_DATA);
            else components.put(CUSTOM_DATA, d);
        }
    }

    @SuppressWarnings("unchecked")
    private static Map<String, Object> cast(Map<?, ?> m) {
        return (Map<String, Object>) m;
    }

    /** The data version a deserialised meta was written with; there is nothing to upgrade. */
    @Override public void setVersion(int version) {}

    boolean isEmpty() {
        return displayName == null && !hasLore() && enchants.isEmpty() && !unbreakable && damage == 0
                && components.isEmpty() && pdc.isEmpty();
    }

    private Map<String, Object> compound(String key, boolean create) {
        Object v = components.get(key);
        if (v instanceof Map<?, ?> m) return cast(m);
        if (!create) return null;
        Map<String, Object> m = new LinkedHashMap<>();
        components.put(key, m);
        return m;
    }

    private static String plainText(Object v) {
        if (v instanceof String s) return s;
        if (v instanceof Map<?, ?> m && m.get("text") instanceof String s) return s;
        return v == null ? null : v.toString();
    }

    // ---- display ----

    @Override public boolean hasDisplayName() { return displayName != null; }
    @Override public String getDisplayName() { return displayName; }
    @Override public void setDisplayName(String name) { displayName = name; }
    @Override public boolean hasLore() { return lore != null && !lore.isEmpty(); }
    @Override public List<String> getLore() { return lore == null ? null : new ArrayList<>(lore); }

    @Override
    public void setLore(List<String> l) {
        lore = l == null || l.isEmpty() ? null : new ArrayList<>(l);
    }

    @Override public boolean hasItemName() { return components.containsKey(ITEM_NAME); }

    @Override
    public String getItemName() {
        return hasItemName() ? plainText(components.get(ITEM_NAME)) : "";
    }

    @Override
    public void setItemName(String name) {
        if (name == null) components.remove(ITEM_NAME);
        else components.put(ITEM_NAME, name);
    }

    // ---- enchantments ----

    @Override public boolean hasEnchants() { return !enchants.isEmpty(); }
    @Override public boolean hasEnchant(Enchantment e) { return enchants.containsKey(e); }
    @Override public int getEnchantLevel(Enchantment e) { return enchants.getOrDefault(e, 0); }
    @Override public Map<Enchantment, Integer> getEnchants() { return new LinkedHashMap<>(enchants); }

    @Override
    public boolean addEnchant(Enchantment e, int level, boolean ignoreRestrictions) {
        Objects.requireNonNull(e, "enchantment");
        if (!(e instanceof McsEnchantment)) throw new IllegalArgumentException("unknown enchantment " + e);
        if (!ignoreRestrictions && (level < e.getStartLevel() || level > e.getMaxLevel())) return false;
        if (level < 1 || level > 255) return false;
        Integer old = enchants.put(e, level);
        return old == null || old != level;
    }

    @Override public boolean removeEnchant(Enchantment e) { return enchants.remove(e) != null; }
    @Override public void removeEnchantments() { enchants.clear(); }
    @Override public boolean hasConflictingEnchant(Enchantment e) {
        return enchants.keySet().stream().anyMatch(existing -> existing.conflictsWith(e));
    }

    private static final String REPAIR_COST = "minecraft:repair_cost";
    @Override public boolean hasRepairCost() { return getRepairCost() > 0; }
    @Override public int getRepairCost() {
        return components.get(REPAIR_COST) instanceof Number value ? value.intValue() : 0;
    }
    @Override public void setRepairCost(int cost) {
        if (cost < 0) throw new IllegalArgumentException("Negative repair cost");
        if (cost == 0) components.remove(REPAIR_COST);
        else components.put(REPAIR_COST, cost);
    }

    @Override public boolean hasEnchantmentGlintOverride() { return components.get(GLINT) instanceof Byte; }

    @Override
    public Boolean getEnchantmentGlintOverride() {
        if (!(components.get(GLINT) instanceof Byte b)) throw new IllegalStateException("We don't have an enchantment glint override, check hasEnchantmentGlintOverride first!");
        return b != 0;
    }

    @Override
    public void setEnchantmentGlintOverride(Boolean override) {
        if (override == null) components.remove(GLINT);
        else components.put(GLINT, (byte) (override ? 1 : 0));
    }

    // ---- durability ----

    @Override public boolean isUnbreakable() { return unbreakable; }
    @Override public void setUnbreakable(boolean b) { unbreakable = b; }
    @Override public boolean hasDamage() { return damage > 0; }
    @Override public int getDamage() { return damage; }

    @Override
    public void setDamage(int d) {
        damage = Math.max(0, d);
    }

    @Override public boolean hasMaxDamage() { return components.get(MAX_DAMAGE) instanceof Integer; }

    @Override
    public int getMaxDamage() {
        if (components.get(MAX_DAMAGE) instanceof Integer i) return i;
        throw new IllegalStateException("We don't have max_damage! Check hasMaxDamage first!");
    }

    @Override
    public void setMaxDamage(Integer max) {
        if (max != null && max <= 0) throw new IllegalArgumentException("Max damage must be positive");
        if (max == null) components.remove(MAX_DAMAGE);
        else components.put(MAX_DAMAGE, max);
    }

    @Override public boolean hasMaxStackSize() { return components.get(MAX_STACK) instanceof Integer; }

    @Override
    public int getMaxStackSize() {
        if (components.get(MAX_STACK) instanceof Integer i) return i;
        throw new IllegalStateException("We don't have max_stack_size! Check hasMaxStackSize first!");
    }

    @Override
    public void setMaxStackSize(Integer max) {
        if (max != null && (max < 1 || max > 99)) throw new IllegalArgumentException("Max stack size must be between 1 and 99");
        if (max == null) components.remove(MAX_STACK);
        else components.put(MAX_STACK, max);
    }

    // ---- tooltip and flags ----

    private List<Object> hiddenComponents(boolean create) {
        Map<String, Object> t = compound(TOOLTIP, create);
        if (t == null) return null;
        if (t.get("hidden_components") instanceof List<?> l) {
            @SuppressWarnings("unchecked") List<Object> out = (List<Object>) l;
            return out;
        }
        if (!create) return null;
        List<Object> out = new ArrayList<>();
        t.put("hidden_components", out);
        return out;
    }

    private void pruneTooltip() {
        Map<String, Object> t = compound(TOOLTIP, false);
        if (t == null) return;
        if (t.get("hidden_components") instanceof List<?> l && l.isEmpty()) t.remove("hidden_components");
        if (t.get("hide_tooltip") instanceof Byte b && b == 0) t.remove("hide_tooltip");
        if (t.isEmpty()) components.remove(TOOLTIP);
    }

    /** The component a flag hides; the legacy flags (no component of their own) map to their modern counterparts. */
    private static String flagId(ItemFlag flag) {
        if (flag.getComponent() != null) return flag.getComponent().toString();
        return "minecraft:" + switch (flag.name()) {
            case "HIDE_ENCHANTS" -> "enchantments";
            case "HIDE_ATTRIBUTES" -> "attribute_modifiers";
            case "HIDE_UNBREAKABLE" -> "unbreakable";
            case "HIDE_DESTROYS" -> "can_break";
            case "HIDE_PLACED_ON" -> "can_place_on";
            case "HIDE_DYE" -> "dyed_color";
            case "HIDE_ARMOR_TRIM" -> "trim";
            default -> flag.name().toLowerCase(java.util.Locale.ROOT);
        };
    }

    @Override
    public void addItemFlags(ItemFlag... f) {
        List<Object> hidden = hiddenComponents(true);
        for (ItemFlag flag : f) {
            String id = flagId(flag);
            if (!hidden.contains(id)) hidden.add(id);
        }
        pruneTooltip();
    }

    @Override
    public void removeItemFlags(ItemFlag... f) {
        List<Object> hidden = hiddenComponents(false);
        if (hidden == null) return;
        for (ItemFlag flag : f) hidden.remove(flagId(flag));
        pruneTooltip();
    }

    @Override
    public Set<ItemFlag> getItemFlags() {
        Set<ItemFlag> out = EnumSet.noneOf(ItemFlag.class);
        List<Object> hidden = hiddenComponents(false);
        if (hidden == null) return out;
        for (ItemFlag flag : ItemFlag.values()) {
            if (hidden.contains(flagId(flag))) out.add(flag);
        }
        return out;
    }

    @Override public boolean hasItemFlag(ItemFlag f) { return getItemFlags().contains(f); }

    @Override
    public boolean isHideTooltip() {
        Map<String, Object> t = compound(TOOLTIP, false);
        return t != null && t.get("hide_tooltip") instanceof Byte b && b != 0;
    }

    @Override
    public void setHideTooltip(boolean hide) {
        if (hide) compound(TOOLTIP, true).put("hide_tooltip", (byte) 1);
        else if (compound(TOOLTIP, false) != null) compound(TOOLTIP, false).remove("hide_tooltip");
        pruneTooltip();
    }

    @Override public boolean hasTooltipStyle() { return components.get(TOOLTIP_STYLE) instanceof String; }

    @Override
    public NamespacedKey getTooltipStyle() {
        return components.get(TOOLTIP_STYLE) instanceof String s ? NamespacedKey.fromString(s) : null;
    }

    @Override
    public void setTooltipStyle(NamespacedKey key) {
        if (key == null) components.remove(TOOLTIP_STYLE);
        else components.put(TOOLTIP_STYLE, key.toString());
    }

    @Override public boolean hasItemModel() { return components.get(ITEM_MODEL) instanceof String; }

    @Override
    public NamespacedKey getItemModel() {
        return components.get(ITEM_MODEL) instanceof String s ? NamespacedKey.fromString(s) : null;
    }

    @Override
    public void setItemModel(NamespacedKey key) {
        if (key == null) components.remove(ITEM_MODEL);
        else components.put(ITEM_MODEL, key.toString());
    }

    @Override public boolean hasRarity() { return components.get(RARITY) instanceof String; }

    @Override
    public ItemRarity getRarity() {
        if (!(components.get(RARITY) instanceof String s)) throw new IllegalStateException("We don't have rarity! Check hasRarity first!");
        return ItemRarity.valueOf(s.toUpperCase(Locale.ROOT));
    }

    @Override
    public void setRarity(ItemRarity rarity) {
        if (rarity == null) components.remove(RARITY);
        else components.put(RARITY, rarity.name().toLowerCase(Locale.ROOT));
    }

    @Override public boolean isGlider() { return components.get(GLIDER) instanceof Map; }

    @Override
    public void setGlider(boolean glider) {
        if (glider) components.put(GLIDER, new LinkedHashMap<String, Object>());
        else components.remove(GLIDER);
    }

    @Override public boolean hasDamageResistant() { return components.get(DAMAGE_RESISTANT) instanceof Map; }

    @Override
    public boolean isFireResistant() {
        return components.get(DAMAGE_RESISTANT) instanceof Map<?, ?> m && FIRE_TAG.equals(m.get("types"));
    }

    @Override
    public void setFireResistant(boolean fire) {
        if (fire) {
            Map<String, Object> m = new LinkedHashMap<>();
            m.put("types", FIRE_TAG);
            components.put(DAMAGE_RESISTANT, m);
        } else if (isFireResistant()) {
            components.remove(DAMAGE_RESISTANT);
        }
    }

    // ---- custom model data ----

    @SuppressWarnings("unchecked")
    private List<Object> cmdList(String name) {
        Map<String, Object> m = compound(CUSTOM_MODEL_DATA, false);
        return m != null && m.get(name) instanceof List<?> l ? (List<Object>) l : List.of();
    }

    @Override public boolean hasCustomModelData() { return !cmdList("floats").isEmpty(); }
    @Override public boolean hasCustomModelDataComponent() { return compound(CUSTOM_MODEL_DATA, false) != null; }

    @Override
    public int getCustomModelData() {
        List<Object> floats = cmdList("floats");
        if (floats.isEmpty()) throw new IllegalStateException("We don't have a custom model data, check hasCustomModelData first!");
        return ((Float) floats.get(0)).intValue();
    }

    @Override
    public void setCustomModelData(Integer data) {
        if (data == null) {
            components.remove(CUSTOM_MODEL_DATA);
            return;
        }
        Map<String, Object> m = compound(CUSTOM_MODEL_DATA, true);
        List<Object> floats = new ArrayList<>();
        floats.add(data.floatValue());
        m.put("floats", floats);
    }

    @Override
    public CustomModelDataComponent getCustomModelDataComponent() {
        Component c = new Component();
        for (Object o : cmdList("floats")) c.floats.add((Float) o);
        for (Object o : cmdList("flags")) c.flags.add(((Byte) o) != 0);
        for (Object o : cmdList("strings")) c.strings.add((String) o);
        for (Object o : cmdList("colors")) c.colors.add(Color.fromRGB(((Integer) o) & 0xFFFFFF));
        return c;
    }

    @Override
    public void setCustomModelDataComponent(CustomModelDataComponent c) {
        if (c == null) {
            components.remove(CUSTOM_MODEL_DATA);
            return;
        }
        Map<String, Object> m = new LinkedHashMap<>();
        if (!c.getFloats().isEmpty()) m.put("floats", new ArrayList<Object>(c.getFloats()));
        if (!c.getFlags().isEmpty()) {
            List<Object> l = new ArrayList<>();
            for (Boolean b : c.getFlags()) l.add((byte) (b ? 1 : 0));
            m.put("flags", l);
        }
        if (!c.getStrings().isEmpty()) m.put("strings", new ArrayList<Object>(c.getStrings()));
        if (!c.getColors().isEmpty()) {
            List<Object> l = new ArrayList<>();
            for (Color color : c.getColors()) l.add(color.asRGB());
            m.put("colors", l);
        }
        components.put(CUSTOM_MODEL_DATA, m);
    }

    /** A detached copy of the custom model data lists; applied with {@link #setCustomModelDataComponent}. */
    private static final class Component implements CustomModelDataComponent {
        final List<Float> floats = new ArrayList<>();
        final List<Boolean> flags = new ArrayList<>();
        final List<String> strings = new ArrayList<>();
        final List<Color> colors = new ArrayList<>();

        @Override public List<Float> getFloats() { return new ArrayList<>(floats); }
        @Override public void setFloats(List<Float> l) { floats.clear(); if (l != null) floats.addAll(l); }
        @Override public List<Boolean> getFlags() { return new ArrayList<>(flags); }
        @Override public void setFlags(List<Boolean> l) { flags.clear(); if (l != null) flags.addAll(l); }
        @Override public List<String> getStrings() { return new ArrayList<>(strings); }
        @Override public void setStrings(List<String> l) { strings.clear(); if (l != null) strings.addAll(l); }
        @Override public List<Color> getColors() { return new ArrayList<>(colors); }
        @Override public void setColors(List<Color> l) { colors.clear(); if (l != null) colors.addAll(l); }

        @Override
        public Map<String, Object> serialize() {
            Map<String, Object> m = new LinkedHashMap<>();
            m.put("floats", getFloats());
            m.put("flags", getFlags());
            m.put("strings", getStrings());
            m.put("colors", getColors());
            return m;
        }
    }

    // ---- attribute modifiers ----

    private static String operationName(AttributeModifier.Operation op) {
        return switch (op) {
            case ADD_NUMBER -> "add_value";
            case ADD_SCALAR -> "add_multiplied_base";
            case MULTIPLY_SCALAR_1 -> "add_multiplied_total";
        };
    }

    private static AttributeModifier.Operation operation(String name) {
        return switch (name) {
            case "add_multiplied_base" -> AttributeModifier.Operation.ADD_SCALAR;
            case "add_multiplied_total" -> AttributeModifier.Operation.MULTIPLY_SCALAR_1;
            default -> AttributeModifier.Operation.ADD_NUMBER;
        };
    }

    @SuppressWarnings("unchecked")
    private List<Object> attributeList(boolean create) {
        if (components.get(ATTRIBUTES) instanceof List<?> l) return (List<Object>) l;
        if (!create) return null;
        List<Object> l = new ArrayList<>();
        components.put(ATTRIBUTES, l);
        return l;
    }

    private static Map<String, Object> encode(Attribute attribute, AttributeModifier m) {
        Map<String, Object> e = new LinkedHashMap<>();
        e.put("type", attribute.getKey().toString());
        e.put("id", m.getKey().toString());
        e.put("amount", m.getAmount());
        e.put("operation", operationName(m.getOperation()));
        e.put("slot", m.getSlotGroup().toString().toLowerCase(Locale.ROOT));
        return e;
    }

    private static Attribute attributeOf(String type) {
        NamespacedKey key = NamespacedKey.fromString(type);
        return key == null ? null : Registry.ATTRIBUTE.get(key);
    }

    private static AttributeModifier decode(Map<?, ?> e) {
        NamespacedKey id = NamespacedKey.fromString(String.valueOf(e.get("id")));
        double amount = e.get("amount") instanceof Number n ? n.doubleValue() : 0;
        EquipmentSlotGroup group = e.get("slot") instanceof String s ? EquipmentSlotGroup.getByName(s) : EquipmentSlotGroup.ANY;
        return new AttributeModifier(id, amount, operation(String.valueOf(e.get("operation"))), group == null ? EquipmentSlotGroup.ANY : group);
    }

    private Multimap<Attribute, AttributeModifier> attributes() {
        Multimap<Attribute, AttributeModifier> out = ArrayListMultimap.create();
        List<Object> l = attributeList(false);
        if (l == null) return out;
        for (Object o : l) {
            if (!(o instanceof Map<?, ?> e)) continue;
            Attribute a = attributeOf(String.valueOf(e.get("type")));
            if (a != null) out.put(a, decode(e));
        }
        return out;
    }

    private void storeAttributes(Multimap<Attribute, AttributeModifier> all) {
        if (all.isEmpty()) {
            components.remove(ATTRIBUTES);
            return;
        }
        List<Object> l = new ArrayList<>();
        for (Map.Entry<Attribute, AttributeModifier> e : all.entries()) l.add(encode(e.getKey(), e.getValue()));
        components.put(ATTRIBUTES, l);
    }

    @Override public boolean hasAttributeModifiers() { return attributeList(false) != null && !attributeList(false).isEmpty(); }
    @Override public Multimap<Attribute, AttributeModifier> getAttributeModifiers() { return hasAttributeModifiers() ? attributes() : null; }

    @Override
    public Multimap<Attribute, AttributeModifier> getAttributeModifiers(EquipmentSlot slot) {
        Objects.requireNonNull(slot, "slot");
        Multimap<Attribute, AttributeModifier> out = ArrayListMultimap.create();
        for (Map.Entry<Attribute, AttributeModifier> e : attributes().entries()) {
            if (e.getValue().getSlotGroup().test(slot)) out.put(e.getKey(), e.getValue());
        }
        return out;
    }

    @Override
    public Collection<AttributeModifier> getAttributeModifiers(Attribute attribute) {
        Objects.requireNonNull(attribute, "attribute");
        Collection<AttributeModifier> c = attributes().get(attribute);
        return c.isEmpty() ? null : new ArrayList<>(c);
    }

    @Override
    public boolean addAttributeModifier(Attribute attribute, AttributeModifier modifier) {
        Objects.requireNonNull(attribute, "attribute");
        Objects.requireNonNull(modifier, "modifier");
        Multimap<Attribute, AttributeModifier> all = attributes();
        for (AttributeModifier existing : all.get(attribute)) {
            if (existing.getKey().equals(modifier.getKey())) {
                throw new IllegalArgumentException("Cannot register AttributeModifier. Modifier is already applied! " + modifier);
            }
        }
        all.put(attribute, modifier);
        storeAttributes(all);
        return true;
    }

    @Override
    public void setAttributeModifiers(Multimap<Attribute, AttributeModifier> modifiers) {
        if (modifiers == null || modifiers.isEmpty()) {
            components.remove(ATTRIBUTES);
            return;
        }
        Multimap<Attribute, AttributeModifier> all = ArrayListMultimap.create();
        for (Map.Entry<Attribute, AttributeModifier> e : modifiers.entries()) {
            if (e.getKey() != null && e.getValue() != null) all.put(e.getKey(), e.getValue());
        }
        storeAttributes(all);
    }

    @Override
    public boolean removeAttributeModifier(Attribute attribute) {
        Objects.requireNonNull(attribute, "attribute");
        Multimap<Attribute, AttributeModifier> all = attributes();
        boolean removed = !all.removeAll(attribute).isEmpty();
        if (removed) storeAttributes(all);
        return removed;
    }

    @Override
    public boolean removeAttributeModifier(EquipmentSlot slot) {
        Objects.requireNonNull(slot, "slot");
        Multimap<Attribute, AttributeModifier> all = attributes();
        boolean removed = all.entries().removeIf(e -> e.getValue().getSlotGroup().test(slot));
        if (removed) storeAttributes(all);
        return removed;
    }

    @Override
    public boolean removeAttributeModifier(Attribute attribute, AttributeModifier modifier) {
        Objects.requireNonNull(attribute, "attribute");
        Objects.requireNonNull(modifier, "modifier");
        Multimap<Attribute, AttributeModifier> all = attributes();
        boolean removed = all.remove(attribute, modifier);
        if (removed) storeAttributes(all);
        return removed;
    }

    // ---- persistent data ----

    @Override
    public PersistentDataContainer getPersistentDataContainer() {
        return new McsPdc(pdc);
    }

    // ---- item components (ItemComponents holds the NBT-backed component objects) ----

    private static final String FOOD = "minecraft:food";
    private static final String TOOL = "minecraft:tool";
    private static final String EQUIPPABLE = "minecraft:equippable";
    private static final String CONSUMABLE = "minecraft:consumable";
    private static final String USE_COOLDOWN = "minecraft:use_cooldown";
    private static final String USE_REMAINDER = "minecraft:use_remainder";
    private static final String ENCHANTABLE = "minecraft:enchantable";
    private static final String JUKEBOX = "minecraft:jukebox_playable";
    private static final String BREAK_SOUND = "minecraft:break_sound";
    private static final String DAMAGE_TYPE = "minecraft:damage_type";
    private static final String MIN_ATTACK_CHARGE = "minecraft:minimum_attack_charge";
    private static final String TRADE_COST = "minecraft:additional_trade_cost";
    private static final String WEAPON = "minecraft:weapon";
    private static final String BLOCKS_ATTACKS = "minecraft:blocks_attacks";
    private static final String ATTACK_RANGE = "minecraft:attack_range";
    private static final String KINETIC = "minecraft:kinetic_weapon";
    private static final String PIERCING = "minecraft:piercing_weapon";
    private static final String SWING = "minecraft:swing_animation";
    private static final String USE_EFFECTS = "minecraft:use_effects";
    private static final String LOC_NAME = "LocName";

    private boolean has(String key) {
        return components.get(key) instanceof Map;
    }

    /** A detached component object over a copy of the stored compound (a fresh one when the component is absent). */
    private <T> T component(String key, Function<Map<String, Object>, T> make) {
        return make.apply(has(key) ? Nbt.copyMap(ItemComponents.cast(components.get(key))) : new LinkedHashMap<>());
    }

    private void putComponent(String key, ConfigurationSerializable c, Class<? extends ItemComponents.Base> type) {
        if (c == null) {
            components.remove(key);
            return;
        }
        if (!type.isInstance(c)) throw new IllegalArgumentException("Unsupported component implementation " + c.getClass().getName());
        components.put(key, Nbt.copyMap(((ItemComponents.Base) c).m));
    }

    private IllegalStateException missing(String what, String has) {
        return new IllegalStateException("We don't have " + what + "! Check " + has + " first!");
    }

    @Override public boolean hasFood() { return has(FOOD); }
    @Override public FoodComponent getFood() { return component(FOOD, ItemComponents.Food::new); }
    @Override public void setFood(FoodComponent c) { putComponent(FOOD, c, ItemComponents.Food.class); }

    @Override public boolean hasTool() { return has(TOOL); }
    @Override public ToolComponent getTool() { return component(TOOL, ItemComponents.Tool::new); }
    @Override public void setTool(ToolComponent c) { putComponent(TOOL, c, ItemComponents.Tool.class); }

    @Override public boolean hasEquippable() { return has(EQUIPPABLE); }
    @Override public EquippableComponent getEquippable() { return component(EQUIPPABLE, ItemComponents.Equippable::new); }
    @Override public void setEquippable(EquippableComponent c) { putComponent(EQUIPPABLE, c, ItemComponents.Equippable.class); }

    @Override public boolean hasConsumable() { return has(CONSUMABLE); }
    @Override public ConsumableComponent getConsumable() { return component(CONSUMABLE, ItemComponents.Consumable::new); }
    @Override public void setConsumable(ConsumableComponent c) { putComponent(CONSUMABLE, c, ItemComponents.Consumable.class); }

    @Override public boolean hasUseCooldown() { return has(USE_COOLDOWN); }
    @Override public UseCooldownComponent getUseCooldown() { return component(USE_COOLDOWN, ItemComponents.UseCooldown::new); }
    @Override public void setUseCooldown(UseCooldownComponent c) { putComponent(USE_COOLDOWN, c, ItemComponents.UseCooldown.class); }

    @Override public boolean hasWeapon() { return has(WEAPON); }
    @Override public WeaponComponent getWeapon() { return component(WEAPON, ItemComponents.Weapon::new); }
    @Override public void setWeapon(WeaponComponent c) { putComponent(WEAPON, c, ItemComponents.Weapon.class); }

    @Override public boolean hasBlocksAttacks() { return has(BLOCKS_ATTACKS); }
    @Override public BlocksAttacksComponent getBlocksAttacks() { return component(BLOCKS_ATTACKS, ItemComponents.BlocksAttacks::new); }
    @Override public void setBlocksAttacks(BlocksAttacksComponent c) { putComponent(BLOCKS_ATTACKS, c, ItemComponents.BlocksAttacks.class); }

    @Override public boolean hasAttackRange() { return has(ATTACK_RANGE); }
    @Override public AttackRangeComponent getAttackRange() { return component(ATTACK_RANGE, ItemComponents.AttackRange::new); }
    @Override public void setAttackRange(AttackRangeComponent c) { putComponent(ATTACK_RANGE, c, ItemComponents.AttackRange.class); }

    @Override public boolean hasKineticWeapon() { return has(KINETIC); }
    @Override public KineticWeaponComponent getKineticWeapon() { return component(KINETIC, ItemComponents.Kinetic::new); }
    @Override public void setKineticWeapon(KineticWeaponComponent c) { putComponent(KINETIC, c, ItemComponents.Kinetic.class); }

    @Override public boolean hasPiercingWeapon() { return has(PIERCING); }
    @Override public PiercingWeaponComponent getPiercingWeapon() { return component(PIERCING, ItemComponents.PiercingWeapon::new); }
    @Override public void setPiercingWeapon(PiercingWeaponComponent c) { putComponent(PIERCING, c, ItemComponents.PiercingWeapon.class); }

    @Override public boolean hasSwingAnimation() { return has(SWING); }
    @Override public SwingAnimationComponent getSwingAnimation() { return component(SWING, ItemComponents.SwingAnimation::new); }
    @Override public void setSwingAnimation(SwingAnimationComponent c) { putComponent(SWING, c, ItemComponents.SwingAnimation.class); }

    @Override public boolean hasUseEffects() { return has(USE_EFFECTS); }
    @Override public UseEffectsComponent getUseEffects() { return component(USE_EFFECTS, ItemComponents.UseEffects::new); }
    @Override public void setUseEffects(UseEffectsComponent c) { putComponent(USE_EFFECTS, c, ItemComponents.UseEffects.class); }

    // ---- enchantable, trade cost, attack charge ----

    @Override public boolean hasEnchantable() { return has(ENCHANTABLE); }

    @Override
    public int getEnchantable() {
        if (!has(ENCHANTABLE)) throw missing("enchantable", "hasEnchantable");
        return ItemComponents.i(ItemComponents.cast(components.get(ENCHANTABLE)), "value", 1);
    }

    @Override
    public void setEnchantable(Integer value) {
        if (value == null) {
            components.remove(ENCHANTABLE);
            return;
        }
        if (value <= 0) throw new IllegalArgumentException("Enchantability must be positive");
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("value", value);
        components.put(ENCHANTABLE, m);
    }

    @Override public boolean hasAdditionalTradeCost() { return components.get(TRADE_COST) instanceof Integer; }

    @Override
    public int getAdditionalTradeCost() {
        if (components.get(TRADE_COST) instanceof Integer i) return i;
        throw missing("additional trade cost", "hasAdditionalTradeCost");
    }

    @Override
    public void setAdditionalTradeCost(Integer cost) {
        if (cost == null) components.remove(TRADE_COST);
        else components.put(TRADE_COST, cost);
    }

    @Override public boolean hasMinimumAttackCharge() { return components.get(MIN_ATTACK_CHARGE) instanceof Float; }

    @Override
    public float getMinimumAttackCharge() {
        if (components.get(MIN_ATTACK_CHARGE) instanceof Float f) return f;
        throw missing("minimum attack charge", "hasMinimumAttackCharge");
    }

    @Override
    public void setMinimumAttackCharge(Float charge) {
        if (charge == null) {
            components.remove(MIN_ATTACK_CHARGE);
            return;
        }
        components.put(MIN_ATTACK_CHARGE, ItemComponents.range(charge, 0, 1, "minimum attack charge"));
    }

    // ---- sounds, jukebox, damage type ----

    @Override public boolean hasBreakSound() { return components.get(BREAK_SOUND) != null; }

    @Override
    public Sound getBreakSound() {
        Sound s = ItemComponents.sound(components.get(BREAK_SOUND));
        if (s == null) throw missing("break sound", "hasBreakSound");
        return s;
    }

    @Override
    public void setBreakSound(Sound sound) {
        if (sound == null) components.remove(BREAK_SOUND);
        else components.put(BREAK_SOUND, ItemComponents.soundKey(sound));
    }

    @Override public boolean hasJukeboxPlayable() { return components.get(JUKEBOX) instanceof String || has(JUKEBOX); }

    @Override
    public JukeboxPlayableComponent getJukeboxPlayable() {
        Object v = components.get(JUKEBOX);
        if (v instanceof Map<?, ?> m) v = m.get("song");
        NamespacedKey key = ItemComponents.key(v);
        return new ItemComponents.Jukebox(key != null ? key : NamespacedKey.minecraft("13"));
    }

    @Override
    public void setJukeboxPlayable(JukeboxPlayableComponent c) {
        if (c == null) components.remove(JUKEBOX);
        else components.put(JUKEBOX, Objects.requireNonNull(c.getSongKey(), "song").toString());
    }

    @Override public boolean hasDamageType() { return components.get(DAMAGE_TYPE) instanceof String; }

    @Override
    public NamespacedKey getDamageTypeKey() {
        if (components.get(DAMAGE_TYPE) instanceof String s) return NamespacedKey.fromString(s);
        throw missing("damage type", "hasDamageType");
    }

    @Override
    public DamageType getDamageType() {
        return ItemComponents.damageType(getDamageTypeKey());
    }

    @Override
    public void setDamageTypeKey(NamespacedKey key) {
        if (key == null) components.remove(DAMAGE_TYPE);
        else components.put(DAMAGE_TYPE, key.toString());
    }

    @Override
    public void setDamageType(DamageType type) {
        setDamageTypeKey(type == null ? null : type.getKey());
    }

    // ---- damage resistance ----

    @Override
    public Tag<DamageType> getDamageResistant() {
        if (components.get(DAMAGE_RESISTANT) instanceof Map<?, ?> m) {
            NamespacedKey k = ItemComponents.tagKey(m.get("types"));
            if (k != null) return new McsTag<>(k, new java.util.LinkedHashSet<>());
        }
        return null;
    }

    @Override
    public Collection<DamageType> getDamageResistances() {
        if (components.get(DAMAGE_RESISTANT) instanceof Map<?, ?> m && !ItemComponents.isTag(m.get("types"))) {
            return ItemComponents.resolve(m.get("types"), ItemComponents::damageType);
        }
        return null;
    }

    @Override
    public void setDamageResistant(Tag<DamageType> tag) {
        if (tag == null) {
            components.remove(DAMAGE_RESISTANT);
            return;
        }
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("types", ItemComponents.encodeTag(tag));
        components.put(DAMAGE_RESISTANT, m);
    }

    @Override
    public void setDamageResistant(Collection<DamageType> types) {
        if (types == null) {
            components.remove(DAMAGE_RESISTANT);
            return;
        }
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("types", ItemComponents.encodeKeys(types));
        components.put(DAMAGE_RESISTANT, m);
    }

    // ---- use remainder ----

    @Override public boolean hasUseRemainder() { return has(USE_REMAINDER); }

    @Override
    public ItemStack getUseRemainder() {
        if (!(components.get(USE_REMAINDER) instanceof Map<?, ?> raw)) return null;
        Map<String, Object> m = cast(raw);
        Material type = m.get("id") instanceof String s ? Material.matchMaterial(s) : null;
        if (type == null || type.isAir()) return null;
        ItemStack out = new ItemStack(type, ItemComponents.i(m, "count", 1));
        if (m.get("components") instanceof Map<?, ?> c) {
            McsItemMeta meta = fromAllComponents(Nbt.copyMap(cast(c)));
            if (!meta.isEmpty()) out.setItemMeta(meta);
        }
        return out;
    }

    @Override
    public void setUseRemainder(ItemStack stack) {
        if (stack == null) {
            components.remove(USE_REMAINDER);
            return;
        }
        if (stack.getType().isAir() || stack.getAmount() <= 0) throw new IllegalArgumentException("The use remainder must not be empty");
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("id", stack.getType().getKey().toString());
        if (stack.getAmount() != 1) m.put("count", stack.getAmount());
        if (stack.hasItemMeta() && stack.getItemMeta() instanceof McsItemMeta meta) {
            Map<String, Object> c = meta.allComponents();
            if (!c.isEmpty()) m.put("components", c);
        }
        components.put(USE_REMAINDER, m);
    }

    // ---- legacy: the localized name and the custom tag container ----

    @Override
    public boolean hasLocalizedName() {
        return components.get(CUSTOM_DATA) instanceof Map<?, ?> m && m.get(LOC_NAME) instanceof String;
    }

    @Override
    public String getLocalizedName() {
        return hasLocalizedName() ? (String) compound(CUSTOM_DATA, false).get(LOC_NAME) : "";
    }

    @Override
    public void setLocalizedName(String name) {
        if (name != null) {
            compound(CUSTOM_DATA, true).put(LOC_NAME, name);
            return;
        }
        Map<String, Object> data = compound(CUSTOM_DATA, false);
        if (data == null) return;
        data.remove(LOC_NAME);
        if (data.isEmpty()) components.remove(CUSTOM_DATA);
    }

    @Override
    @SuppressWarnings("deprecation")
    public CustomItemTagContainer getCustomTagContainer() {
        return new LegacyTags(getPersistentDataContainer());
    }

    /** The deprecated item tag container as a view of the persistent data container. */
    @SuppressWarnings({"deprecation", "unchecked", "rawtypes"})
    private static final class LegacyTags implements CustomItemTagContainer {
        private final PersistentDataContainer pdc;

        LegacyTags(PersistentDataContainer pdc) {
            this.pdc = pdc;
        }

        private static PersistentDataType type(Class<?> primitive) {
            if (primitive == Byte.class) return PersistentDataType.BYTE;
            if (primitive == Short.class) return PersistentDataType.SHORT;
            if (primitive == Integer.class) return PersistentDataType.INTEGER;
            if (primitive == Long.class) return PersistentDataType.LONG;
            if (primitive == Float.class) return PersistentDataType.FLOAT;
            if (primitive == Double.class) return PersistentDataType.DOUBLE;
            if (primitive == String.class) return PersistentDataType.STRING;
            if (primitive == byte[].class) return PersistentDataType.BYTE_ARRAY;
            if (primitive == int[].class) return PersistentDataType.INTEGER_ARRAY;
            if (primitive == long[].class) return PersistentDataType.LONG_ARRAY;
            if (CustomItemTagContainer.class.isAssignableFrom(primitive)) return PersistentDataType.TAG_CONTAINER;
            throw new IllegalArgumentException("Unsupported item tag primitive " + primitive);
        }

        @Override
        public <T, Z> void setCustomTag(NamespacedKey key, ItemTagType<T, Z> type, Z value) {
            Objects.requireNonNull(key, "key");
            Object prim = type.toPrimitive(value, getAdapterContext());
            if (prim instanceof LegacyTags t) prim = t.pdc;
            pdc.set(key, type(type.getPrimitiveType()), prim);
        }

        @Override
        public <T, Z> boolean hasCustomTag(NamespacedKey key, ItemTagType<T, Z> type) {
            return pdc.has(key, type(type.getPrimitiveType()));
        }

        @Override
        public <T, Z> Z getCustomTag(NamespacedKey key, ItemTagType<T, Z> type) {
            Object raw = pdc.get(key, type(type.getPrimitiveType()));
            if (raw == null) return null;
            if (raw instanceof PersistentDataContainer c) raw = new LegacyTags(c);
            return type.fromPrimitive((T) raw, getAdapterContext());
        }

        @Override public void removeCustomTag(NamespacedKey key) { pdc.remove(Objects.requireNonNull(key, "key")); }
        @Override public boolean isEmpty() { return pdc.isEmpty(); }

        @Override
        public ItemTagAdapterContext getAdapterContext() {
            return () -> new LegacyTags(pdc.getAdapterContext().newPersistentDataContainer());
        }
    }

    // ---- string forms ----

    /** The SNBT of the item's components (vanilla's compound printing, namespaced keys quoted). */
    @Override
    public String getAsString() {
        return ItemComponents.snbt(allComponents());
    }

    /** The components the way vanilla prints an item's component patch: {@code [food={...},rarity="epic"]}. */
    @Override
    public String getAsComponentString() {
        return ItemComponents.componentString(allComponents());
    }
    // ---- object ----

    @Override
    public Map<String, Object> serialize() {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("meta-type", "UNSPECIFIC");
        if (displayName != null) m.put("display-name", displayName);
        if (hasLore()) m.put("lore", new ArrayList<>(lore));
        if (!enchants.isEmpty()) {
            Map<String, Object> e = new LinkedHashMap<>();
            for (Map.Entry<Enchantment, Integer> en : enchants.entrySet()) e.put(en.getKey().getKey().toString(), en.getValue());
            m.put("enchants", e);
        }
        if (unbreakable) m.put("Unbreakable", true);
        if (damage > 0) m.put("Damage", damage);
        if (!components.isEmpty() || !pdc.isEmpty()) m.put("composter-components", componentsHex());
        return m;
    }

    /** {@link org.bukkit.configuration.serialization.ConfigurationSerialization} entry point (alias {@code ItemMeta}). */
    public static McsItemMeta deserialize(Map<String, Object> m) {
        McsItemMeta meta = new McsItemMeta();
        if (m.get("display-name") instanceof String s) meta.displayName = s;
        if (m.get("lore") instanceof List<?> l) {
            meta.setLore(l.stream().map(String::valueOf).toList());
        }
        if (m.get("enchants") instanceof Map<?, ?> e) {
            for (Map.Entry<?, ?> en : e.entrySet()) {
                NamespacedKey key = NamespacedKey.fromString(String.valueOf(en.getKey()));
                Enchantment ench = key == null ? null : Registry.ENCHANTMENT.get(key);
                if (ench instanceof McsEnchantment && en.getValue() instanceof Number n) meta.addEnchant(ench, n.intValue(), true);
            }
        }
        if (m.get("Unbreakable") instanceof Boolean b) meta.unbreakable = b;
        if (m.get("Damage") instanceof Number n) meta.setDamage(n.intValue());
        if (m.get("composter-components") instanceof String hex) meta.loadComponents(hex);
        return meta;
    }

    @Override
    public McsItemMeta clone() {
        return new McsItemMeta(this);
    }

    @Override
    public boolean equals(Object o) {
        return o instanceof McsItemMeta m && Objects.equals(displayName, m.displayName)
                && Objects.equals(hasLore() ? lore : null, m.hasLore() ? m.lore : null) && enchants.equals(m.enchants)
                && unbreakable == m.unbreakable && damage == m.damage && Nbt.same(components, m.components)
                && Nbt.same(pdc, m.pdc);
    }

    @Override
    public int hashCode() {
        return Objects.hash(displayName, hasLore() ? lore : null, enchants, unbreakable, damage, components.keySet(), pdc.keySet());
    }

    @Override
    public String toString() {
        return "McsItemMeta{name=" + displayName + ", lore=" + lore + ", enchants=" + enchants + ", unbreakable="
                + unbreakable + ", damage=" + damage + ", components=" + components.keySet() + ", pdc=" + pdc.keySet() + "}";
    }
}
