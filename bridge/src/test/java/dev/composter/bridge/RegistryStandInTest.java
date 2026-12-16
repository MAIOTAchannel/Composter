package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.lang.reflect.Field;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.util.ArrayList;
import java.util.List;

import org.bukkit.Keyed;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.junit.jupiter.api.Test;

/** No method of a registry value (or of a stand-in object) reaches an unimplemented fallback. */
class RegistryStandInTest extends Env {
    @Test
    void everyRegistryValueMethodIsAnswered() throws Exception {
        List<String> missing = new ArrayList<>();
        for (Field f : Registry.class.getFields()) {
            if (!Modifier.isStatic(f.getModifiers()) || !Registry.class.isAssignableFrom(f.getType())) continue;
            Registry<?> r = (Registry<?>) f.get(null);
            Keyed value;
            try {
                value = r.get(NamespacedKey.minecraft(sample(f.getName())));
            } catch (RuntimeException | LinkageError e) {
                continue;
            }
            if (value == null) continue;
            for (Method m : value.getClass().getMethods()) {
                if (m.getDeclaringClass() == Object.class || Modifier.isStatic(m.getModifiers())) continue;
                if (m.getParameterCount() > 0 && m.getName().equals("compareTo")) continue;
                Object[] args = new Object[m.getParameterCount()];
                for (int i = 0; i < args.length; i++) args[i] = zero(m.getParameterTypes()[i]);
                try {
                    m.invoke(value, args);
                } catch (InvocationTargetException ex) {
                    Throwable c = ex.getCause();
                    if (c instanceof UnsupportedOperationException) {
                        missing.add(f.getName() + " " + m.getDeclaringClass().getSimpleName() + "#" + m.getName());
                    }
                } catch (IllegalArgumentException ex) {
                    // a proxy method of another interface
                }
            }
        }
        assertEquals(List.of(), missing);
    }

    private static String sample(String field) {
        return switch (field) {
            case "BLOCK", "ITEM" -> "stone";
            case "GAME_RULE" -> "do_daylight_cycle";
            default -> field.toLowerCase();
        };
    }

    private static Object zero(Class<?> t) {
        if (t == boolean.class) return false;
        if (t == int.class) return 0;
        if (t == long.class) return 0L;
        if (t == short.class) return (short) 0;
        if (t == byte.class) return (byte) 0;
        if (t == float.class) return 0f;
        if (t == double.class) return 0d;
        if (t == String.class) return "";
        return null;
    }
}
