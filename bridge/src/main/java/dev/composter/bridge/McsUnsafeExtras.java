package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.advancement.Advancement;
import org.bukkit.attribute.Attribute;
import org.bukkit.attribute.AttributeModifier;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.EquipmentSlotGroup;
import org.bukkit.inventory.ItemStack;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.bukkit.potion.PotionType;

import com.google.common.collect.ImmutableMultimap;
import com.google.common.collect.Multimap;

/** The {@code UnsafeValues} methods that read game data or change the loaded data packs, over the core's string ops. */
final class McsUnsafeExtras {
    private static final char SEP = '\u001f';

    private McsUnsafeExtras() {}

    /** The default attribute modifiers of an item, the ones active in {@code slot}. */
    static Multimap<Attribute, AttributeModifier> defaultAttributeModifiers(McsServer server, Material material, EquipmentSlot slot) {
        if (material == null) throw new IllegalArgumentException("material cannot be null");
        if (slot == null) throw new IllegalArgumentException("slot cannot be null");
        ImmutableMultimap.Builder<Attribute, AttributeModifier> out = ImmutableMultimap.builder();
        if (!material.isItem()) return out.build();
        String[] lines = server.core().call("item_modifiers", material.getKey().toString());
        if (lines == null) return out.build();
        for (String line : lines) {
            String[] f = line.split(String.valueOf(SEP), -1);
            if (f.length < 5) continue;
            EquipmentSlotGroup group = EquipmentSlotGroup.getByName(f[3]);
            if (group == null || !group.test(slot)) continue;
            NamespacedKey attributeKey = NamespacedKey.fromString(f[0]);
            Attribute attribute = attributeKey == null ? null : Registry.ATTRIBUTE.get(attributeKey);
            NamespacedKey id = NamespacedKey.fromString(f[4]);
            if (attribute == null || id == null) continue;
            AttributeModifier.Operation operation = switch (f[2]) {
                case "add_multiplied_base" -> AttributeModifier.Operation.ADD_SCALAR;
                case "add_multiplied_total" -> AttributeModifier.Operation.MULTIPLY_SCALAR_1;
                default -> AttributeModifier.Operation.ADD_NUMBER;
            };
            out.put(attribute, new AttributeModifier(id, Double.parseDouble(f[1]), operation, group));
        }
        return out.build();
    }

    /** The effects and flags of a potion, as {@code PotionType.getEffectType/getPotionEffects/...} ask for them. */
    static PotionType.InternalPotionData potionData(McsServer server, NamespacedKey key) {
        if (key == null) throw new IllegalArgumentException("key cannot be null");
        String[] lines = server.core().call("potion_data", key.toString());
        if (lines == null || lines.length == 0) throw new IllegalArgumentException("Unknown potion " + key);
        String[] flags = lines[0].split(",");
        boolean upgradeable = flags.length > 0 && flags[0].equals("1");
        boolean extendable = flags.length > 1 && flags[1].equals("1");
        boolean instant = flags.length > 2 && flags[2].equals("1");
        List<PotionEffect> effects = new ArrayList<>();
        for (int i = 1; i < lines.length; i++) {
            String[] f = lines[i].split(",");
            NamespacedKey effectKey = NamespacedKey.fromString(f[0]);
            PotionEffectType type = effectKey == null ? null : Registry.EFFECT.get(effectKey);
            if (type == null || f.length < 3) continue;
            effects.add(new PotionEffect(type, Integer.parseInt(f[1]), Integer.parseInt(f[2])));
        }
        List<PotionEffect> list = List.copyOf(effects);
        return new PotionType.InternalPotionData() {
            @Override public PotionEffectType getEffectType() { return list.isEmpty() ? null : list.get(0).getType(); }
            @Override public List<PotionEffect> getPotionEffects() { return list; }
            @Override public boolean isInstant() { return instant; }
            @Override public boolean isUpgradeable() { return upgradeable; }
            @Override public boolean isExtendable() { return extendable; }
            @Override public int getMaxLevel() { return upgradeable ? 2 : 1; }
        };
    }

    /** {@code UnsafeValues.loadAdvancement}: stored in the world's {@code datapacks/bukkit} pack. */
    static Advancement loadAdvancement(McsServer server, NamespacedKey key, String advancement) {
        if (key == null) throw new IllegalArgumentException("key cannot be null");
        if (advancement == null) throw new IllegalArgumentException("advancement cannot be null");
        if (McsAdvancement.find(server, key.toString()) != null) {
            throw new IllegalArgumentException("Advancement " + key + " already exists");
        }
        String[] r = server.core().call("adv_load", key.toString(), advancement);
        if (r == null) return null;
        return McsAdvancement.find(server, key.toString());
    }

    static boolean removeAdvancement(McsServer server, NamespacedKey key) {
        if (key == null) throw new IllegalArgumentException("key cannot be null");
        return server.core().call("adv_remove", key.toString()) != null;
    }

    /** {@code UnsafeValues.modifyItemStack}: the component arguments ({@code [custom_name='x']}) applied to the stack. */
    static ItemStack modifyItemStack(McsServer server, ItemStack stack, String arguments) {
        if (stack == null) throw new IllegalArgumentException("stack cannot be null");
        if (arguments == null) throw new IllegalArgumentException("arguments cannot be null");
        CoreBackend.StackAnswer answer = server.core().callStacks("item_modify", List.of(Items.toDto(stack)), arguments);
        if (answer == null || answer.stacks() == null || answer.stacks().isEmpty() || answer.stacks().get(0) == null) return stack;
        ItemStack modified = Items.fromDto(answer.stacks().get(0));
        if (modified != null) stack.setItemMeta(modified.getItemMeta());
        return stack;
    }
}
