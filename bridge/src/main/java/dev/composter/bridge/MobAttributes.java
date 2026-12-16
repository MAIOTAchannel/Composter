package dev.composter.bridge;

import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.Collection;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

import org.bukkit.attribute.Attribute;
import org.bukkit.attribute.AttributeInstance;
import org.bukkit.attribute.AttributeModifier;

/**
 * Attribute instances of core mobs. The core models four attributes ({@code max_health}, {@code movement_speed},
 * {@code attack_damage}, {@code armor}) and uses them in its AI and combat; the bridge holds the base value and the
 * modifiers and writes the effective value (vanilla formula: base + add_number, times 1 + add_scalar, times each
 * 1 + multiply_scalar_1) back to the core on every change.
 */
final class MobAttributes {
    private MobAttributes() {}

    private static final class State {
        double base;
        final double dflt;
        final List<AttributeModifier> modifiers = new ArrayList<>();

        State(double base) {
            this.base = base;
            this.dflt = base;
        }
    }

    private static final Map<String, State> STATES = new ConcurrentHashMap<>();

    static double value(State s) {
        double add = 0;
        double scalar = 1;
        double mul = 1;
        for (AttributeModifier m : s.modifiers) {
            switch (m.getOperation()) {
                case ADD_NUMBER -> add += m.getAmount();
                case ADD_SCALAR -> scalar += m.getAmount();
                case MULTIPLY_SCALAR_1 -> mul *= 1 + m.getAmount();
            }
        }
        return (s.base + add) * scalar * mul;
    }

    /** The instance for the attribute of the mob, or null when the core does not model it. */
    static AttributeInstance of(CoreBackend core, int entityId, Attribute attribute) {
        String name = attribute.getKey().getKey();
        double current = core.mobAttribute(entityId, name);
        if (Double.isNaN(current)) return null;
        State s = STATES.computeIfAbsent(entityId + ":" + name, k -> new State(current));
        return (AttributeInstance) Proxy.newProxyInstance(MobAttributes.class.getClassLoader(), new Class<?>[] {AttributeInstance.class},
                (proxy, m, a) -> switch (m.getName()) {
                    case "getAttribute" -> attribute;
                    case "getBaseValue" -> s.base;
                    case "getDefaultValue" -> s.dflt;
                    case "getValue" -> value(s);
                    case "setBaseValue" -> {
                        s.base = (Double) a[0];
                        push(core, entityId, name, s);
                        yield null;
                    }
                    case "getModifiers" -> new ArrayList<>(s.modifiers);
                    case "addModifier", "addTransientModifier" -> {
                        AttributeModifier mod = (AttributeModifier) a[0];
                        for (AttributeModifier e : s.modifiers) {
                            if (e.getKey().equals(mod.getKey())) throw new IllegalArgumentException("Modifier is already applied on this attribute!");
                        }
                        s.modifiers.add(mod);
                        push(core, entityId, name, s);
                        yield null;
                    }
                    case "removeModifier" -> {
                        Object arg = a[0];
                        boolean removed = arg instanceof AttributeModifier mod
                                ? s.modifiers.removeIf(e -> e.getKey().equals(mod.getKey()))
                                : s.modifiers.removeIf(e -> e.getKey().equals(arg));
                        if (removed) push(core, entityId, name, s);
                        yield null;
                    }
                    case "getModifier" -> {
                        Object arg = a[0];
                        for (AttributeModifier e : s.modifiers) if (e.getKey().equals(arg)) yield e;
                        yield null;
                    }
                    case "hashCode" -> System.identityHashCode(s);
                    case "equals" -> proxy == a[0];
                    case "toString" -> "MobAttribute{" + name + "=" + value(s) + "}";
                    default -> Unhandled.call(proxy, m, a);
                });
    }

    private static void push(CoreBackend core, int entityId, String name, State s) {
        double v = value(s);
        if (!core.setMobAttribute(entityId, name, v)) {
            throw new IllegalArgumentException("Attribute " + name + " cannot be " + v);
        }
    }

    static Collection<String> modelled() {
        return List.of("max_health", "movement_speed", "attack_damage", "armor");
    }
}
