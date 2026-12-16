package dev.composter.bridge;

import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.Set;

import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.entity.Entity;
import org.bukkit.inventory.ItemStack;
import org.bukkit.util.EulerAngle;
import org.bukkit.util.Transformation;
import org.bukkit.util.Vector;
import org.joml.AxisAngle4f;
import org.joml.Vector3f;

/**
 * The accessor methods of the typed entity interfaces that no core state backs ({@code ArmorStand}, the {@code Display}
 * family, {@code Interaction}, {@code AreaEffectCloud}, {@code Firework}, {@code FishHook}, {@code Raider} ...): a
 * {@code getX}/{@code isX}/{@code hasX}/{@code canX} reads and a {@code setX} writes a value the bridge keeps for the
 * entity for as long as it exists ({@link EntityLocal#beans}), like the custom name and the glow flag. The value is
 * what the plugins read back; the core and the clients do not see it. A getter that was never set answers the
 * specification default of its type ({@link #defaults}), and an {@code addX}/{@code removeX}/{@code clearX} maintains the
 * list or set a getter reads. Everything else is the business of the dedicated handlers.
 */
final class EntityBeans {
    static final Object NONE = SpeciesApi.NONE;

    private EntityBeans() {}

    /** Prefixes of a read accessor. */
    private static final String[] READ = {"get", "is", "has", "can", "should", "will", "does"};

    static EntityLocal local(Entity e) {
        return ((McsServer) Bukkit.getServer()).localOf(e.getUniqueId());
    }

    /** The property name of a method name without its accessor verb ({@code setHasArms} and {@code hasArms}: "Arms"). */
    static String stem(String name) {
        String s = name;
        for (String p : READ) {
            if (s.startsWith(p) && s.length() > p.length() && Character.isUpperCase(s.charAt(p.length()))) {
                s = s.substring(p.length());
                break;
            }
        }
        if (s == name && name.startsWith("set") && name.length() > 3) s = name.substring(3);
        if (s == name) return null;
        if (name.startsWith("set")) {
            for (String p : new String[] {"Has", "Can", "Is", "Should", "Will"}) {
                if (s.startsWith(p) && s.length() > p.length() && Character.isUpperCase(s.charAt(p.length()))) {
                    s = s.substring(p.length());
                    break;
                }
            }
        }
        return s;
    }

    static String key(Method m, String stem, Object[] a, int n) {
        StringBuilder k = new StringBuilder(stem);
        for (int i = 0; i < n; i++) k.append(':').append(a[i] instanceof Entity en ? en.getUniqueId() : a[i]);
        return k.toString();
    }

    /** True when {@code m} has the shape of a bean accessor or collection mutator this class serves. */
    static boolean serves(Method m) {
        String n = m.getName();
        Class<?> r = m.getReturnType();
        if (n.startsWith("set") && n.length() > 3 && m.getParameterCount() >= 1) return true;
        if (stem(n) != null && !n.startsWith("set") && r != void.class) return true;
        if ((n.startsWith("add") || n.startsWith("remove")) && m.getParameterCount() >= 1) return true;
        return n.startsWith("clear") && m.getParameterCount() == 0;
    }

    static Object handle(Method m, Entity e, Object[] a) {
        Object[] args = a == null ? new Object[0] : a;
        Object act = EntityActions.handle(m, e, args);
        if (act != NONE) return act;
        Object lock = CoreBeans.locks(m, e, args);
        if (lock != NONE) return lock;
        if (!serves(m)) return NONE;
        Object core = CoreBeans.read(m, e, args);
        if (core != NONE) return core;
        Map<String, Object> beans = local(e).beans;
        String n = m.getName();
        boolean getter = args.length == 0 && !n.startsWith("set") && !n.startsWith("add") && !n.startsWith("remove") && !n.startsWith("clear");
        if (getter) {
            // A cached copy first; without one the value the core holds for the entity (saved with it).
            String stem = stem(n);
            if (stem != null) {
                synchronized (beans) {
                    if (!beans.containsKey(stem)) {
                        Object raw = CoreBeans.fetch(e, "bukkit:" + stem);
                        Object v = raw == NONE ? null : CoreBeans.decode(raw, m.getReturnType());
                        if (v != null) beans.put(stem, v);
                    }
                }
            }
        }
        Object r = handleBeans(m, beans, args);
        if (n.startsWith("set") && args.length == 1) CoreBeans.write(m, e, args);
        else if (n.startsWith("add") || n.startsWith("remove") || n.startsWith("clear")) CoreBeans.writeCollections(e, beans);
        return r;
    }

    /** The bean accessors of {@code m} over a plain store (what an object without an entity keeps its state in). */
    static Object handleBeans(Method m, Map<String, Object> beans, Object[] args) {
        String n = m.getName();
        synchronized (beans) {
            if (n.startsWith("set") && args.length >= 1) {
                String st = stem(n);
                beans.put(key(m, st, args, args.length - 1), copy(args[args.length - 1]));
                return m.getReturnType() == void.class ? null : defaults(m.getReturnType());
            }
            if (n.startsWith("add") && args.length >= 1) return mutate(beans, m, args, true);
            if (n.startsWith("remove") && args.length >= 1) return mutate(beans, m, args, false);
            if (n.startsWith("clear")) {
                beans.keySet().removeIf(k -> k.startsWith(plural(n.substring(5))));
                return null;
            }
            String st = stem(n);
            String k = key(m, st, args, args.length);
            if (beans.containsKey(k)) return copy(beans.get(k));
            Object d = initial(m);
            if (d != null && !m.getReturnType().isPrimitive()) beans.put(k, d); // mutable results stay attached
            return copy(d);
        }
    }

    private static String plural(String s) {
        return s;
    }

    /** {@code addX(v)}/{@code removeX(v)}: the collection a getter named {@code getXs}/{@code getX} reads. */
    private static Object mutate(Map<String, Object> beans, Method m, Object[] args, boolean add) {
        String n = m.getName();
        String base = n.substring(add ? 3 : 6);
        String found = null;
        for (String cand : new String[] {base + "s", base, base + "es", base.endsWith("y") ? base.substring(0, base.length() - 1) + "ies" : base}) {
            if (beans.get(cand) instanceof java.util.Collection) {
                found = cand;
                break;
            }
        }
        if (found == null) found = base + "s";
        @SuppressWarnings("unchecked")
        java.util.Collection<Object> c = (java.util.Collection<Object>) beans.computeIfAbsent(found, k -> new ArrayList<>());
        Object v = args[0];
        boolean changed = add ? c.add(v) : c.remove(v);
        return m.getReturnType() == boolean.class ? (Object) changed : m.getReturnType() == void.class ? null : defaults(m.getReturnType());
    }

    private static Object copy(Object v) {
        if (v instanceof ItemStack s) return s.clone();
        if (v instanceof Vector x) return x.clone();
        return v;
    }

    /** The value of a getter that nothing set yet. */
    private static Object initial(Method m) {
        String owner = m.getDeclaringClass().getSimpleName() + "#" + m.getName();
        Object special = SPECIAL.get(owner);
        if (special == null) special = SPECIAL.get("*#" + m.getName());
        if (special != null) return special instanceof java.util.function.Supplier<?> s ? s.get() : special;
        return defaults(m.getReturnType());
    }

    private static final Map<String, Object> SPECIAL = new LinkedHashMap<>();

    static {
        SPECIAL.put("Minecart#getDisplayBlockOffset", 6);
        SPECIAL.put("Minecart#getDisplayBlockData", (java.util.function.Supplier<Object>) () -> org.bukkit.Bukkit.createBlockData(org.bukkit.Material.AIR));
        SPECIAL.put("ArmorStand#hasBasePlate", true);
        SPECIAL.put("ArmorStand#isVisible", true);
        SPECIAL.put("ArmorStand#canMove", true);
        SPECIAL.put("ArmorStand#canTick", true);
        SPECIAL.put("Display#getViewRange", 1.0f);
        SPECIAL.put("Display#getShadowStrength", 1.0f);
        SPECIAL.put("Display#getDisplayWidth", 0.0f);
        SPECIAL.put("Display#getDisplayHeight", 0.0f);
        SPECIAL.put("Display#getTransformation", (java.util.function.Supplier<Object>) () -> new Transformation(
                new Vector3f(), new AxisAngle4f(), new Vector3f(1, 1, 1), new AxisAngle4f()));
        SPECIAL.put("TextDisplay#getLineWidth", 200);
        SPECIAL.put("TextDisplay#getTextOpacity", (byte) -1);
        SPECIAL.put("Interaction#getInteractionWidth", 1.0f);
        SPECIAL.put("Interaction#getInteractionHeight", 1.0f);
        SPECIAL.put("AreaEffectCloud#getRadius", 3.0f);
        SPECIAL.put("AreaEffectCloud#getDuration", 600);
        SPECIAL.put("AreaEffectCloud#getWaitTime", 20);
        SPECIAL.put("AreaEffectCloud#getReapplicationDelay", 20);
        SPECIAL.put("AreaEffectCloud#getParticle", org.bukkit.Particle.ENTITY_EFFECT);
        SPECIAL.put("AbstractArrow#getDamage", 2.0);
        SPECIAL.put("AbstractArrow#getPickupStatus", org.bukkit.entity.AbstractArrow.PickupStatus.DISALLOWED);
        SPECIAL.put("Allay#canDuplicate", true);
        SPECIAL.put("Firework#getFireworkMeta", (java.util.function.Supplier<Object>) () ->
                Bukkit.getItemFactory().getItemMeta(Material.FIREWORK_ROCKET));
        SPECIAL.put("Firework#isDetonated", false);
        SPECIAL.put("FishHook#getBiteChance", 0.0);
        SPECIAL.put("FishHook#getMinWaitTime", 100);
        SPECIAL.put("FishHook#getMaxWaitTime", 600);
        SPECIAL.put("FishHook#getMinLureTime", 20);
        SPECIAL.put("FishHook#getMaxLureTime", 80);
        SPECIAL.put("FishHook#getLureAngle", 0.0f);
        SPECIAL.put("FishHook#isSkyInfluenced", true);
        SPECIAL.put("FishHook#isRainInfluenced", true);
    }

    /** The value of a type nothing was stored for: zero, false, empty, or the first constant of an enum. */
    static Object defaults(Class<?> t) {
        if (t == void.class) return null;
        if (t == boolean.class) return false;
        if (t == int.class) return 0;
        if (t == long.class) return 0L;
        if (t == short.class) return (short) 0;
        if (t == byte.class) return (byte) 0;
        if (t == float.class) return 0.0f;
        if (t == double.class) return 0.0;
        if (t == char.class) return '\0';
        if (t == String.class) return null;
        if (t == List.class || t == java.util.Collection.class) return new ArrayList<>();
        if (t == Set.class) return new LinkedHashSet<>();
        if (t == Map.class) return new LinkedHashMap<>();
        if (t == Optional.class) return Optional.empty();
        if (t == Vector.class) return new Vector();
        if (t == EulerAngle.class) return EulerAngle.ZERO;
        if (t == ItemStack.class) return new ItemStack(Material.AIR);
        if (t == Transformation.class) {
            return new Transformation(new Vector3f(), new AxisAngle4f(), new Vector3f(1, 1, 1), new AxisAngle4f());
        }
        if (t.isEnum()) {
            Object[] c = t.getEnumConstants();
            return c.length == 0 ? null : c[0];
        }
        return null;
    }

    @SuppressWarnings("unused")
    private static String describe(Object[] a) {
        return Arrays.toString(a);
    }
}
