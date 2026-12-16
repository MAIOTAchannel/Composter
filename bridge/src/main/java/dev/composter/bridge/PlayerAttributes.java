package dev.composter.bridge;

import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.List;
import java.util.Objects;
import java.util.UUID;

import org.bukkit.NamespacedKey;
import org.bukkit.attribute.Attribute;
import org.bukkit.attribute.AttributeInstance;
import org.bukkit.attribute.AttributeModifier;
import org.bukkit.inventory.EquipmentSlotGroup;

import dev.composter.bridge.CoreBackend.AttrMod;

/**
 * Attribute instances of a player. The core keeps the base values and the modifiers
 * ({@code AttributeInstance.calculateValue}: base plus add values, times one plus the multiplied-base amounts, times
 * each multiplied-total factor), enforces the ones it models (max health, armor, toughness, knockback resistance,
 * attack damage and speed, fall damage rules, interaction ranges) and syncs the values to the client.
 */
final class PlayerAttributes {
    private PlayerAttributes() {}

    private static int operation(AttributeModifier.Operation op) {
        return switch (op) {
            case ADD_NUMBER -> 0;
            case ADD_SCALAR -> 1;
            case MULTIPLY_SCALAR_1 -> 2;
        };
    }

    private static AttributeModifier.Operation operation(int op) {
        return switch (op) {
            case 1 -> AttributeModifier.Operation.ADD_SCALAR;
            case 2 -> AttributeModifier.Operation.MULTIPLY_SCALAR_1;
            default -> AttributeModifier.Operation.ADD_NUMBER;
        };
    }

    private static AttributeModifier modifier(AttrMod m) {
        NamespacedKey key = NamespacedKey.fromString(m.id());
        if (key == null) key = new NamespacedKey("minecraft", "unknown");
        return new AttributeModifier(key, m.amount(), operation(m.op()), EquipmentSlotGroup.ANY);
    }

    /** The instance, or null when players do not have the attribute. */
    static AttributeInstance of(CoreBackend core, UUID player, Attribute attribute) {
        Objects.requireNonNull(attribute, "attribute");
        String name = attribute.getKey().getKey();
        if (Double.isNaN(core.playerAttribute(player, name))) return null;
        return (AttributeInstance) Proxy.newProxyInstance(PlayerAttributes.class.getClassLoader(), new Class<?>[] {AttributeInstance.class},
                (proxy, m, a) -> switch (m.getName()) {
                    case "getAttribute" -> attribute;
                    case "getBaseValue" -> core.playerAttributeBase(player, name);
                    case "getDefaultValue" -> defaultValue(name);
                    case "getValue" -> core.playerAttribute(player, name);
                    case "setBaseValue" -> {
                        double v = (Double) a[0];
                        if (Double.isNaN(v) || Double.isInfinite(v)) throw new IllegalArgumentException("Cannot set attribute '" + name + "' to " + v);
                        if (!core.setPlayerAttributeBase(player, name, v)) throw new IllegalArgumentException("Cannot set attribute '" + name + "' to " + v);
                        yield null;
                    }
                    case "getModifiers" -> mods(core, player, name);
                    case "addModifier", "addTransientModifier" -> {
                        AttributeModifier mod = (AttributeModifier) Objects.requireNonNull(a[0], "modifier");
                        if (!core.addPlayerAttributeModifier(player, name, new AttrMod(mod.getKey().toString(), mod.getAmount(), operation(mod.getOperation())))) {
                            throw new IllegalArgumentException("Modifier is already applied on this attribute!");
                        }
                        yield null;
                    }
                    case "removeModifier" -> {
                        Object arg = a[0];
                        String id = arg instanceof AttributeModifier mod ? mod.getKey().toString() : String.valueOf(arg);
                        yield core.removePlayerAttributeModifier(player, name, id);
                    }
                    case "getModifier" -> {
                        String id = String.valueOf(a[0]);
                        for (AttributeModifier e : mods(core, player, name)) if (e.getKey().toString().equals(id)) yield e;
                        yield null;
                    }
                    case "hashCode" -> (player + name).hashCode();
                    case "equals" -> proxy == a[0];
                    case "toString" -> "PlayerAttribute{" + name + "=" + core.playerAttribute(player, name) + "}";
                    default -> Unhandled.call(proxy, m, a);
                });
    }

    private static List<AttributeModifier> mods(CoreBackend core, UUID player, String name) {
        List<AttributeModifier> out = new ArrayList<>();
        for (AttrMod m : core.playerAttributeModifiers(player, name)) out.add(modifier(m));
        return out;
    }

    /** {@code Player.createAttributes} defaults. */
    static double defaultValue(String name) {
        return switch (name) {
            case "max_health" -> 20.0;
            case "movement_speed" -> 0.1;
            case "attack_damage" -> 1.0;
            case "attack_speed" -> 4.0;
            case "step_height" -> 0.6;
            case "jump_strength" -> 0.42;
            case "gravity" -> 0.08;
            case "safe_fall_distance" -> 3.0;
            case "fall_damage_multiplier", "scale", "burning_time", "block_break_speed" -> 1.0;
            case "block_interaction_range" -> 4.5;
            case "entity_interaction_range" -> 3.0;
            case "submerged_mining_speed" -> 0.2;
            case "sneaking_speed" -> 0.3;
            case "waypoint_transmit_range", "waypoint_receive_range" -> 60_000_000.0;
            default -> 0.0;
        };
    }
}
