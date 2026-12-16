package dev.composter.bridge;

import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Collection;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;

import org.bukkit.Bukkit;
import org.bukkit.Color;
import org.bukkit.configuration.file.YamlConfiguration;
import org.bukkit.configuration.serialization.ConfigurationSerializable;
import org.bukkit.entity.Entity;
import org.bukkit.util.EulerAngle;
import org.bukkit.util.Transformation;
import org.joml.Quaternionf;
import org.joml.Vector3f;

/**
 * The write-through of the typed entity accessors ({@link EntityBeans}) to the core's entity data
 * ({@code entity_data}/{@code set_entity_data}, see {@code game/entity_data.rs}).
 *
 * <ul>
 *   <li><b>Native</b> accessors ({@link #NATIVE}: the armor stand flags and poses, the arrow damage, pickup status,
 *       critical flag and pierce level, the firework life, the area effect cloud radius, duration, wait time and
 *       colour, the raider wave and patrol flags, the fox type and the panda genes ...) are stored under their vanilla
 *       NBT key in the vanilla representation, so the simulation, the clients, {@code /data get entity} and the saved
 *       entity records see them. They are always read from the core.</li>
 *   <li><b>Other</b> accessors keep their value in the entity's {@code bukkit:<property>} key (tagged encoding of
 *       {@link #encode}): saved with the entity and read back from the core when the bridge has no cached copy (after a
 *       restart, or for another view of the same entity). Values that cannot be encoded (entities, registry values ...)
 *       stay in the bridge's memory only.</li>
 * </ul>
 * An entity the core does not hold (not yet spawned) or a core that refuses the operation leaves everything in memory.
 */
final class CoreBeans {
    private CoreBeans() {}

    static final Object NONE = EntityBeans.NONE;

    private static final String PREFIX = "bukkit:";

    enum Mode { AUTO, ORDINAL_BYTE, ORDINAL_INT, LOWER, RGB, ARGB, GLOW, TRANSFORM, BRIGHTNESS, BLOCKSTATE, ITEM }

    record Nat(String core, boolean invert, Mode mode) {}

    /** {@code Owner#Stem} -> the vanilla key. */
    static final Map<String, Nat> NATIVE = new HashMap<>();

    private static void n(String owner, String stem, String core) { n(owner, stem, core, false, Mode.AUTO); }

    private static void n(String owner, String stem, String core, boolean invert, Mode mode) {
        NATIVE.put(owner + "#" + stem, new Nat(core, invert, mode));
    }

    private static final String[] POSES = {"Head", "Body", "LeftArm", "RightArm", "LeftLeg", "RightLeg"};

    static {
        n("ArmorStand", "Small", "Small");
        n("ArmorStand", "Arms", "ShowArms");
        n("ArmorStand", "BasePlate", "NoBasePlate", true, Mode.AUTO);
        n("ArmorStand", "Visible", "Invisible", true, Mode.AUTO);
        n("ArmorStand", "Marker", "Marker");
        n("AbstractArrow", "Damage", "damage");
        n("AbstractArrow", "PickupStatus", "pickup", false, Mode.ORDINAL_BYTE);
        n("AbstractArrow", "Critical", "crit");
        n("AbstractArrow", "PierceLevel", "PierceLevel");
        n("Firework", "Life", "Life");
        n("Firework", "MaxLife", "LifeTime");
        n("AreaEffectCloud", "Radius", "Radius");
        n("AreaEffectCloud", "RadiusPerTick", "RadiusPerTick");
        n("AreaEffectCloud", "Duration", "Duration");
        n("AreaEffectCloud", "WaitTime", "WaitTime");
        n("AreaEffectCloud", "Color", "Color", false, Mode.RGB);
        n("Raider", "Wave", "Wave");
        n("Raider", "CanJoinRaid", "CanJoinRaid");
        n("Raider", "PatrolLeader", "PatrolLeader");
        n("Raider", "Patrolling", "Patrolling");
        n("Fox", "FoxType", "Type", false, Mode.LOWER);
        n("Fox", "Crouching", "Crouching");
        n("Fox", "Sleeping", "Sleeping");
        n("Panda", "MainGene", "MainGene", false, Mode.LOWER);
        n("Panda", "HiddenGene", "HiddenGene", false, Mode.LOWER);
        // Tick-owned flags and computed values: not plugin data or saved NBT.
        n("Panda", "Rolling", "mcs:panda_rolling");
        n("Panda", "Sneezing", "mcs:panda_sneezing");
        n("Panda", "OnBack", "mcs:panda_on_back");
        n("Panda", "Eating", "mcs:panda_eating");
        n("Panda", "Scared", "mcs:panda_scared");
        n("Panda", "UnhappyTicks", "mcs:panda_unhappy_ticks");
        n("Axolotl", "Variant", "Variant", false, Mode.ORDINAL_INT);
        // The Display family and Interaction are core entities; their accessors are the vanilla saved keys.
        n("Display", "Transformation", "transformation", false, Mode.TRANSFORM);
        n("Display", "InterpolationDuration", "interpolation_duration");
        n("Display", "InterpolationDelay", "start_interpolation");
        n("Display", "TeleportDuration", "teleport_duration");
        n("Display", "ViewRange", "view_range");
        n("Display", "ShadowRadius", "shadow_radius");
        n("Display", "ShadowStrength", "shadow_strength");
        n("Display", "DisplayWidth", "width");
        n("Display", "DisplayHeight", "height");
        n("Display", "GlowColorOverride", "glow_color_override", false, Mode.GLOW);
        n("Display", "Brightness", "brightness", false, Mode.BRIGHTNESS);
        n("Display", "Billboard", "billboard", false, Mode.LOWER);
        n("TextDisplay", "Text", "text");
        n("TextDisplay", "LineWidth", "line_width");
        n("TextDisplay", "BackgroundColor", "background", false, Mode.ARGB);
        n("TextDisplay", "TextOpacity", "text_opacity");
        n("TextDisplay", "Shadowed", "shadow");
        n("TextDisplay", "SeeThrough", "see_through");
        n("TextDisplay", "DefaultBackground", "default_background");
        n("TextDisplay", "Alignment", "alignment", false, Mode.LOWER);
        n("ItemDisplay", "ItemStack", "item", false, Mode.ITEM);
        n("ItemDisplay", "ItemDisplayTransform", "item_display", false, Mode.LOWER);
        n("BlockDisplay", "Block", "block_state", false, Mode.BLOCKSTATE);
        n("Interaction", "InteractionWidth", "width");
        n("Interaction", "InteractionHeight", "height");
        n("Interaction", "Responsive", "response");
    }

    private static CoreBackend core() {
        return ((McsServer) Bukkit.getServer()).core();
    }

    private static String[] call(String op, String... args) {
        try {
            return core().call(op, args);
        } catch (RuntimeException e) {
            return null;
        }
    }

    // ---- the transport: a hex network-NBT compound {v: value} ----

    /** The value the core holds for {@code key}: {@code NONE} when the core has no such entity or key. */
    static Object fetch(Entity e, String key) {
        if (e.getEntityId() < 0) return NONE;
        String[] r = call("entity_data", Integer.toString(e.getEntityId()), key);
        if (r == null || r.length == 0 || r[0].isEmpty()) return NONE;
        Object v = Nbt.read(Nbt.fromHex(r[0])).get("v");
        return v == null ? NONE : v;
    }

    /** Writes {@code raw} (null removes the key); false when the core refused (no such entity, bad value). */
    static boolean store(Entity e, String key, Object raw) {
        if (e.getEntityId() < 0) return false;
        String hex = raw == null ? "" : Nbt.toHex(Nbt.write(new LinkedHashMap<>(Map.of("v", raw))));
        return call("set_entity_data", Integer.toString(e.getEntityId()), key, hex) != null;
    }

    // ---- accessor classification ----

    private static boolean isSetter(Method m) {
        return m.getName().startsWith("set") && m.getParameterCount() == 1;
    }

    private static boolean isGetter(Method m) {
        return m.getParameterCount() == 0 && m.getReturnType() != void.class && EntityBeans.stem(m.getName()) != null && !m.getName().startsWith("set");
    }

    private static Nat nat(Method m, String stem) {
        return NATIVE.get(m.getDeclaringClass().getSimpleName() + "#" + stem);
    }

    private static int poseIndex(Method m, String stem) {
        if (!m.getDeclaringClass().getSimpleName().equals("ArmorStand") || !stem.endsWith("Pose")) return -1;
        String s = stem.substring(0, stem.length() - 4);
        for (int i = 0; i < POSES.length; i++) if (POSES[i].equals(s)) return i;
        return -1;
    }

    // ---- the armor stand's equipment locks ----

    /** {@code ArmorStand.DisabledSlots} bit of each slot's lock: {@code EquipmentSlot} order HAND, OFF_HAND, FEET, LEGS, CHEST, HEAD. */
    private static final int[] FILTER_FLAG = {0, 5, 1, 2, 3, 4};

    private static int lockBit(org.bukkit.inventory.EquipmentSlot slot, Object type) {
        if (slot == null) throw new IllegalArgumentException("Equipment slot cannot be null");
        if (type == null) throw new IllegalArgumentException("Lock type cannot be null");
        if (slot.ordinal() >= FILTER_FLAG.length) throw new IllegalArgumentException("Cannot lock the slot " + slot);
        int offset = switch (((Enum<?>) type).name()) {
            case "ADDING_OR_CHANGING" -> 0;
            case "REMOVING_OR_CHANGING" -> 8;
            default -> 16;
        };
        return 1 << (FILTER_FLAG[slot.ordinal()] + offset);
    }

    /**
     * {@code ArmorStand#addEquipmentLock/removeEquipmentLock/hasEquipmentLock}: the {@code DisabledSlots} bits of the
     * core's stand (which {@code ArmorStand.interact} obeys). {@code NONE} for any other method.
     */
    static Object locks(Method m, Entity e, Object[] a) {
        String n = m.getName();
        if (!m.getDeclaringClass().getSimpleName().equals("ArmorStand") || a == null || a.length != 2
                || !(n.equals("addEquipmentLock") || n.equals("removeEquipmentLock") || n.equals("hasEquipmentLock"))) {
            return NONE;
        }
        int bit = lockBit((org.bukkit.inventory.EquipmentSlot) a[0], a[1]);
        Object raw = fetch(e, "DisabledSlots");
        int now = raw instanceof Number num ? num.intValue() : 0;
        if (n.equals("hasEquipmentLock")) return (now & bit) != 0;
        store(e, "DisabledSlots", n.equals("addEquipmentLock") ? now | bit : now & ~bit);
        return null;
    }

    // ---- reads ----

    /** The core's value for the getter {@code m} ({@code NONE} when the core holds no value or the accessor is local). */
    static Object read(Method m, Entity e, Object[] args) {
        if (args.length != 0 || !isGetter(m) || e.getEntityId() < 0) return NONE;
        String stem = EntityBeans.stem(m.getName());
        int pose = poseIndex(m, stem);
        if (pose >= 0) {
            Object p = fetch(e, "Pose");
            if (p instanceof Map<?, ?> pm && pm.get(POSES[pose]) instanceof List<?> l && l.size() == 3) {
                return new EulerAngle(Math.toRadians(((Number) l.get(0)).doubleValue()), Math.toRadians(((Number) l.get(1)).doubleValue()),
                        Math.toRadians(((Number) l.get(2)).doubleValue()));
            }
            return NONE;
        }
        Nat nat = nat(m, stem);
        if (nat != null) {
            Object raw = fetch(e, nat.core());
            return raw == NONE ? NONE : fromNative(raw, m.getReturnType(), nat);
        }
        Object raw = fetch(e, PREFIX + stem);
        if (raw == NONE) return NONE;
        Object v = decode(raw, m.getReturnType());
        return v == null ? NONE : v;
    }

    private static float f(Object o) {
        return o instanceof Number n ? n.floatValue() : 0f;
    }

    private static Vector3f vec(Object o, Vector3f dflt) {
        return o instanceof List<?> l && l.size() == 3 ? new Vector3f(f(l.get(0)), f(l.get(1)), f(l.get(2))) : dflt;
    }

    private static Quaternionf quat(Object o, Quaternionf dflt) {
        return o instanceof List<?> l && l.size() == 4 ? new Quaternionf(f(l.get(0)), f(l.get(1)), f(l.get(2)), f(l.get(3))) : dflt;
    }

    private static List<Float> floats(float... v) {
        List<Float> out = new ArrayList<>();
        for (float x : v) out.add(x);
        return out;
    }

    /** A block state as {@code {Name, Properties}}. */
    static Map<String, Object> blockStateToNbt(org.bukkit.block.data.BlockData bd) {
        String full = bd.getAsString();
        int br = full.indexOf('[');
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("Name", br < 0 ? full : full.substring(0, br));
        if (br >= 0 && full.endsWith("]")) {
            Map<String, Object> props = new LinkedHashMap<>();
            for (String kv : full.substring(br + 1, full.length() - 1).split(",")) {
                int eq = kv.indexOf('=');
                if (eq > 0) props.put(kv.substring(0, eq), kv.substring(eq + 1));
            }
            if (!props.isEmpty()) m.put("Properties", props);
        }
        return m;
    }

    static org.bukkit.block.data.BlockData blockStateFromNbt(Map<?, ?> m) {
        if (!(m.get("Name") instanceof String name)) return null;
        StringBuilder sb = new StringBuilder(name);
        if (m.get("Properties") instanceof Map<?, ?> props && !props.isEmpty()) {
            sb.append('[');
            boolean first = true;
            for (Map.Entry<?, ?> en : props.entrySet()) {
                if (!first) sb.append(',');
                first = false;
                sb.append(en.getKey()).append('=').append(en.getValue());
            }
            sb.append(']');
        }
        try {
            return Bukkit.createBlockData(sb.toString());
        } catch (RuntimeException ex) {
            return null;
        }
    }

    /** An item as the saved {@code {id, count, components}} compound. */
    static Map<String, Object> itemToNbt(org.bukkit.inventory.ItemStack stack) {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("id", stack.getType().getKey().toString());
        m.put("count", stack.getAmount());
        if (stack.hasItemMeta() && stack.getItemMeta() instanceof McsItemMeta meta) {
            Map<String, Object> c = meta.allComponents();
            if (!c.isEmpty()) m.put("components", c);
        }
        return m;
    }

    static org.bukkit.inventory.ItemStack itemFromNbt(Map<?, ?> m) {
        org.bukkit.Material type = m.get("id") instanceof String s ? org.bukkit.Material.matchMaterial(s) : null;
        if (type == null || type.isAir()) return null;
        int count = m.get("count") instanceof Number n ? n.intValue() : 1;
        org.bukkit.inventory.ItemStack out = new org.bukkit.inventory.ItemStack(type, count);
        if (m.get("components") instanceof Map<?, ?> c) {
            @SuppressWarnings("unchecked")
            McsItemMeta meta = McsItemMeta.fromAllComponents(Nbt.copyMap((Map<String, Object>) c));
            if (!meta.isEmpty()) out.setItemMeta(meta);
        }
        return out;
    }

    private static Object fromNative(Object raw, Class<?> t, Nat nat) {
        switch (nat.mode()) {
            case TRANSFORM:
                if (raw instanceof Map<?, ?> m) {
                    return new Transformation(vec(m.get("translation"), new Vector3f()), quat(m.get("left_rotation"), new Quaternionf()),
                            vec(m.get("scale"), new Vector3f(1, 1, 1)), quat(m.get("right_rotation"), new Quaternionf()));
                }
                return NONE;
            case BRIGHTNESS:
                if (raw instanceof Map<?, ?> m) {
                    return new org.bukkit.entity.Display.Brightness(m.get("block") instanceof Number b ? b.intValue() : 0,
                            m.get("sky") instanceof Number sk ? sk.intValue() : 0);
                }
                return NONE;
            case BLOCKSTATE: {
                Object bd = raw instanceof Map<?, ?> m ? blockStateFromNbt(m) : null;
                return bd == null ? NONE : bd;
            }
            case ITEM: {
                Object it = raw instanceof Map<?, ?> m ? itemFromNbt(m) : null;
                return it == null ? NONE : it;
            }
            case ARGB:
                return raw instanceof Number n ? Color.fromARGB(n.intValue()) : NONE;
            case GLOW:
                return raw instanceof Number n && n.intValue() != -1 ? Color.fromRGB(n.intValue() & 0xFFFFFF) : NONE;
            default:
                break;
        }
        if (t == String.class) return raw instanceof String ? raw : NONE;
        if (t == boolean.class) return ((Number) raw).intValue() != 0 != nat.invert();
        if (t == int.class) return ((Number) raw).intValue();
        if (t == long.class) return ((Number) raw).longValue();
        if (t == float.class) return ((Number) raw).floatValue();
        if (t == double.class) return ((Number) raw).doubleValue();
        if (t == short.class) return ((Number) raw).shortValue();
        if (t == byte.class) return ((Number) raw).byteValue();
        if (t == Color.class) return Color.fromRGB(((Number) raw).intValue() & 0xFFFFFF);
        if (t.isEnum()) {
            Object[] c = t.getEnumConstants();
            if (raw instanceof Number num) {
                int i = num.intValue();
                return i >= 0 && i < c.length ? c[i] : NONE;
            }
            for (Object k : c) if (((Enum<?>) k).name().equalsIgnoreCase(String.valueOf(raw))) return k;
            return NONE;
        }
        return NONE;
    }

    // ---- writes ----

    /** Mirrors the setter {@code m} (already applied to the bridge's cache) to the core. */
    static void write(Method m, Entity e, Object[] args) {
        if (args.length != 1 || e.getEntityId() < 0) return;
        String stem = EntityBeans.stem(m.getName());
        if (stem == null) return;
        Object v = args[0];
        int pose = poseIndex(m, stem);
        if (pose >= 0 && v instanceof EulerAngle a) {
            Object p = fetch(e, "Pose");
            Map<String, Object> out = new LinkedHashMap<>();
            for (int i = 0; i < POSES.length; i++) {
                List<Float> d = List.of(0f, 0f, 0f);
                if (p instanceof Map<?, ?> pm && pm.get(POSES[i]) instanceof List<?> l && l.size() == 3) {
                    d = List.of(((Number) l.get(0)).floatValue(), ((Number) l.get(1)).floatValue(), ((Number) l.get(2)).floatValue());
                } else {
                    d = DEFAULT_POSE.get(i);
                }
                out.put(POSES[i], new ArrayList<>(d));
            }
            out.put(POSES[pose], new ArrayList<>(List.of((float) Math.toDegrees(a.getX()), (float) Math.toDegrees(a.getY()), (float) Math.toDegrees(a.getZ()))));
            store(e, "Pose", out);
            return;
        }
        Nat nat = nat(m, stem);
        if (nat != null) {
            Object raw = toNative(m.getParameterTypes()[0], v, nat);
            if (raw != null || v == null) store(e, nat.core(), raw);
            return;
        }
        Object raw = v == null ? null : encode(v);
        if (v != null && raw == null) return; // not encodable: bridge memory only
        store(e, PREFIX + stem, raw);
    }

    private static final List<List<Float>> DEFAULT_POSE = List.of(
            List.of(0f, 0f, 0f), List.of(0f, 0f, 0f), List.of(-10f, 0f, -10f), List.of(-15f, 0f, 10f), List.of(-1f, 0f, -1f), List.of(1f, 0f, 1f));

    /** After a collection mutator: mirrors every collection property of the cache. */
    static void writeCollections(Entity e, Map<String, Object> beans) {
        if (e.getEntityId() < 0) return;
        Map<String, Object> copy;
        synchronized (beans) { copy = new LinkedHashMap<>(beans); }
        for (Map.Entry<String, Object> en : copy.entrySet()) {
            if (!(en.getValue() instanceof Collection<?>) || en.getKey().indexOf(':') >= 0) continue;
            Object raw = encode(en.getValue());
            if (raw != null) store(e, PREFIX + en.getKey(), raw);
        }
    }

    private static Object toNative(Class<?> t, Object v, Nat nat) {
        if (v == null) return null;
        switch (nat.mode()) {
            case TRANSFORM:
                if (v instanceof Transformation tr) {
                    Vector3f a = tr.getTranslation();
                    Vector3f sc = tr.getScale();
                    Quaternionf l = tr.getLeftRotation();
                    Quaternionf r = tr.getRightRotation();
                    Map<String, Object> m = new LinkedHashMap<>();
                    m.put("translation", floats(a.x, a.y, a.z));
                    m.put("left_rotation", floats(l.x, l.y, l.z, l.w));
                    m.put("scale", floats(sc.x, sc.y, sc.z));
                    m.put("right_rotation", floats(r.x, r.y, r.z, r.w));
                    return m;
                }
                return null;
            case BRIGHTNESS:
                if (v instanceof org.bukkit.entity.Display.Brightness b) {
                    Map<String, Object> m = new LinkedHashMap<>();
                    m.put("block", b.getBlockLight());
                    m.put("sky", b.getSkyLight());
                    return m;
                }
                return null;
            case BLOCKSTATE:
                return v instanceof org.bukkit.block.data.BlockData bd ? blockStateToNbt(bd) : null;
            case ITEM:
                return v instanceof org.bukkit.inventory.ItemStack is && !is.getType().isAir() ? itemToNbt(is) : null;
            case ARGB:
                return v instanceof Color c ? c.asARGB() : null;
            case GLOW:
                return v instanceof Color c ? c.asRGB() : null;
            default:
                break;
        }
        if (v instanceof String) return v;
        if (t == boolean.class) return (byte) ((Boolean) v ^ nat.invert() ? 1 : 0);
        if (t == int.class) return v;
        if (t == long.class) return v;
        if (t == float.class) return v;
        if (t == double.class) return v;
        if (t == short.class) return v;
        if (t == byte.class) return v;
        if (v instanceof Color c) return c.asRGB();
        if (v instanceof Enum<?> en) {
            return switch (nat.mode()) {
                case ORDINAL_BYTE -> (byte) en.ordinal();
                case ORDINAL_INT -> en.ordinal();
                default -> en.name().toLowerCase(java.util.Locale.ROOT);
            };
        }
        return null;
    }

    // ---- tagged encoding of the other values ----

    private static Map<String, Object> tagged(String type, Object v) {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("t", type);
        m.put("v", v);
        return m;
    }

    /** The NBT form of {@code v}, or null when it cannot be stored (entities, registry values, ...). */
    static Object encode(Object v) {
        if (v instanceof Boolean b) return tagged("z", (byte) (b ? 1 : 0));
        if (v instanceof Byte || v instanceof Short || v instanceof Integer || v instanceof Long || v instanceof Float || v instanceof Double) {
            String t = v instanceof Byte ? "b" : v instanceof Short ? "s" : v instanceof Integer ? "i" : v instanceof Long ? "l" : v instanceof Float ? "f" : "d";
            return tagged(t, v);
        }
        if (v instanceof String s) return tagged("str", s);
        if (v instanceof UUID u) return tagged("uuid", u.toString());
        if (v instanceof Enum<?> en) {
            Map<String, Object> m = tagged("e", en.name());
            m.put("c", en.getDeclaringClass().getName());
            return m;
        }
        if (v instanceof Transformation t) {
            Vector3f tr = t.getTranslation();
            Vector3f sc = t.getScale();
            Quaternionf l = t.getLeftRotation();
            Quaternionf r = t.getRightRotation();
            return tagged("tr", new ArrayList<>(List.of(tr.x, tr.y, tr.z, l.x, l.y, l.z, l.w, sc.x, sc.y, sc.z, r.x, r.y, r.z, r.w)));
        }
        if (v instanceof org.bukkit.block.data.BlockData bd) return tagged("bd", bd.getAsString());
        if (yamlable(v)) {
            try {
                YamlConfiguration y = new YamlConfiguration();
                y.set("v", v);
                return tagged("yaml", y.saveToString());
            } catch (RuntimeException ex) {
                return null;
            }
        }
        return null;
    }

    private static boolean yamlable(Object v) {
        if (v == null || v instanceof String || v instanceof Number || v instanceof Boolean || v instanceof Character) return true;
        if (v instanceof ConfigurationSerializable) return true;
        if (v instanceof Collection<?> c) return c.stream().allMatch(CoreBeans::yamlable);
        if (v instanceof Map<?, ?> m) return m.entrySet().stream().allMatch(en -> en.getKey() instanceof String && yamlable(en.getValue()));
        return false;
    }

    /** The value {@link #encode} stored, as an object of {@code want} (null when it cannot be restored). */
    @SuppressWarnings({"unchecked", "rawtypes"})
    static Object decode(Object raw, Class<?> want) {
        if (!(raw instanceof Map<?, ?> m) || !(m.get("t") instanceof String t)) return null;
        Object v = m.get("v");
        try {
            switch (t) {
                case "z": return ((Number) v).intValue() != 0;
                case "b": return ((Number) v).byteValue();
                case "s": return ((Number) v).shortValue();
                case "i": return ((Number) v).intValue();
                case "l": return ((Number) v).longValue();
                case "f": return ((Number) v).floatValue();
                case "d": return ((Number) v).doubleValue();
                case "str": return v;
                case "uuid": return UUID.fromString((String) v);
                case "e": {
                    Class<?> c = Class.forName((String) m.get("c"), true, CoreBeans.class.getClassLoader());
                    return Enum.valueOf((Class<? extends Enum>) c, (String) v);
                }
                case "bd": return Bukkit.createBlockData((String) v);
                case "tr": {
                    List<?> l = (List<?>) v;
                    float[] f = new float[14];
                    for (int i = 0; i < 14; i++) f[i] = ((Number) l.get(i)).floatValue();
                    return new Transformation(new Vector3f(f[0], f[1], f[2]), new Quaternionf(f[3], f[4], f[5], f[6]),
                            new Vector3f(f[7], f[8], f[9]), new Quaternionf(f[10], f[11], f[12], f[13]));
                }
                case "yaml": {
                    YamlConfiguration y = new YamlConfiguration();
                    y.loadFromString((String) v);
                    Object o = y.get("v");
                    if (o instanceof Collection<?> c) {
                        if (want == Set.class) return new LinkedHashSet<>(c);
                        if (want == List.class || want == Collection.class) return new ArrayList<>(c);
                    }
                    return o;
                }
                default: return null;
            }
        } catch (ReflectiveOperationException | RuntimeException | org.bukkit.configuration.InvalidConfigurationException ex) {
            return null;
        }
    }
}
