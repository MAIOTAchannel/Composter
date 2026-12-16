package dev.composter.bridge;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.EnumSet;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Objects;
import java.util.Set;

import org.bukkit.Axis;
import org.bukkit.Material;
import org.bukkit.block.BlockFace;
import org.bukkit.block.structure.Mirror;
import org.bukkit.block.structure.StructureRotation;
import org.bukkit.block.data.Ageable;
import org.bukkit.block.data.Bisected;
import org.bukkit.block.data.BlockData;
import org.bukkit.block.data.Directional;
import org.bukkit.block.data.Hangable;
import org.bukkit.block.data.Levelled;
import org.bukkit.block.data.Lightable;
import org.bukkit.block.data.MultipleFacing;
import org.bukkit.block.data.Openable;
import org.bukkit.block.data.Orientable;
import org.bukkit.block.data.Powerable;
import org.bukkit.block.data.Rotatable;
import org.bukkit.block.data.Snowable;
import org.bukkit.block.data.Waterlogged;
import org.bukkit.block.data.type.Barrel;
import org.bukkit.block.data.type.Bed;
import org.bukkit.block.data.type.Chest;
import org.bukkit.block.data.type.Door;
import org.bukkit.block.data.type.Fence;
import org.bukkit.block.data.type.Gate;
import org.bukkit.block.data.type.Slab;
import org.bukkit.block.data.type.Snow;
import org.bukkit.block.data.type.Stairs;
import org.bukkit.block.data.type.TrapDoor;

/**
 * {@link BlockData} for every block, built as a dynamic proxy from the block's property names (see
 * {@link BlockIds}): the proxy implements exactly the typed sub-interfaces whose properties the block has
 * (for example {@code facing} gives {@link Directional}, {@code open} {@link Openable}) plus the shape interfaces
 * decided by name ({@link Stairs}, {@link Slab}, {@link Door}, ...). State-dependent queries resolve the
 * current property values, including mutations made since the data was parsed.
 */
final class McsBlockData implements InvocationHandler {
    private static final BlockFace[] ROTATION = {BlockFace.SOUTH, BlockFace.SOUTH_SOUTH_WEST, BlockFace.SOUTH_WEST,
        BlockFace.WEST_SOUTH_WEST, BlockFace.WEST, BlockFace.WEST_NORTH_WEST, BlockFace.NORTH_WEST,
        BlockFace.NORTH_NORTH_WEST, BlockFace.NORTH, BlockFace.NORTH_NORTH_EAST, BlockFace.NORTH_EAST,
        BlockFace.EAST_NORTH_EAST, BlockFace.EAST, BlockFace.EAST_SOUTH_EAST, BlockFace.SOUTH_EAST,
        BlockFace.SOUTH_SOUTH_EAST};
    private static final String[] SIDES = {"north", "east", "south", "west", "up", "down"};

    private final BlockIds.Kind kind;
    private final Map<String, String> values;
    /** Properties named explicitly when parsed from a string (for {@code getAsString(true)}/merge/matches); null = all. */
    private final Set<String> specified;

    private McsBlockData(BlockIds.Kind kind, Map<String, String> values, Set<String> specified) {
        this.kind = kind;
        this.values = values;
        this.specified = specified;
    }

    // ---- construction ----

    static BlockData ofState(int state) {
        BlockIds.Kind k = BlockIds.kindOf(state);
        if (k == null) throw new IllegalArgumentException("not a block state id: " + state);
        return create(k, BlockIds.values(k, state), null);
    }

    static BlockData ofMaterial(Material m) {
        int s = BlockIds.defaultState(m);
        if (s < 0) throw new IllegalArgumentException(m + " is not a block");
        return ofState(s);
    }

    /** Parses {@code [minecraft:]name[prop=value,...]} or just a name. */
    static BlockData parse(String text) {
        Objects.requireNonNull(text, "data");
        String s = text.trim();
        String props = null;
        int br = s.indexOf('[');
        if (br >= 0) {
            if (!s.endsWith("]")) throw new IllegalArgumentException("Could not parse data: " + text);
            props = s.substring(br + 1, s.length() - 1);
            s = s.substring(0, br);
        }
        if (s.startsWith("minecraft:")) s = s.substring("minecraft:".length());
        else if (s.contains(":")) throw new IllegalArgumentException("Unknown block namespace in " + text);
        BlockIds.Kind k = BlockIds.kind(s.toLowerCase(Locale.ROOT));
        if (k == null) throw new IllegalArgumentException("Could not parse data: " + text + " (unknown block)");
        Map<String, String> v = BlockIds.values(k, k.defaultState());
        Set<String> spec = new LinkedHashSet<>();
        if (props != null && !props.isBlank()) {
            for (String part : props.split(",")) {
                int eq = part.indexOf('=');
                if (eq <= 0) throw new IllegalArgumentException("Could not parse data: " + text);
                String name = part.substring(0, eq).trim();
                String val = part.substring(eq + 1).trim();
                int pi = k.propIndex(name);
                if (pi < 0) throw new IllegalArgumentException("Unknown property " + name + " for " + k.name());
                if (!Arrays.asList(k.values()[pi]).contains(val)) {
                    throw new IllegalArgumentException("Invalid value " + val + " for property " + name + " of " + k.name());
                }
                v.put(name, val);
                spec.add(name);
            }
        }
        return create(k, v, props == null ? null : spec);
    }

    private static BlockData create(BlockIds.Kind k, Map<String, String> v, Set<String> specified) {
        McsBlockData h = new McsBlockData(k, new LinkedHashMap<>(v), specified == null ? null : new LinkedHashSet<>(specified));
        return (BlockData) Proxy.newProxyInstance(McsBlockData.class.getClassLoader(), h.interfaces(), h);
    }

    private boolean has(String p) {
        return values.containsKey(p);
    }

    private boolean boolProp(String p) {
        return has(p) && Arrays.asList(kind.values()[kind.propIndex(p)]).equals(List.of("true", "false"));
    }

    private Class<?>[] interfaces() {
        String n = kind.name();
        List<Class<?>> c = new ArrayList<>();
        c.add(BlockData.class);
        // Material carries the declared Bukkit data interface. Name heuristics
        // alone miss members such as uncoloured candles and flower beds.
        Material material = BlockIds.materialOf(n);
        if (material != null && BlockData.class.isAssignableFrom(material.data)) c.add(material.data);
        if (has("facing")) c.add(Directional.class);
        if (has("axis")) c.add(Orientable.class);
        if (has("open")) c.add(Openable.class);
        if (has("powered")) c.add(Powerable.class);
        if (has("waterlogged")) c.add(Waterlogged.class);
        if (has("half")) c.add(Bisected.class);
        if (has("age")) c.add(Ageable.class);
        if (has("level")) c.add(Levelled.class);
        if (has("lit")) c.add(Lightable.class);
        if (has("rotation")) c.add(Rotatable.class);
        if (has("snowy")) c.add(Snowable.class);
        if (has("hanging")) c.add(Hangable.class);
        if (!has("facing") && boolProp("north") && boolProp("east") && boolProp("south") && boolProp("west")) {
            c.add(MultipleFacing.class);
            if (n.endsWith("_fence") || n.equals("nether_brick_fence")) c.add(Fence.class);
        }
        if (n.endsWith("_stairs") && has("shape")) c.add(Stairs.class);
        if (n.endsWith("_slab") && has("type")) c.add(Slab.class);
        if (n.endsWith("_door") && has("hinge")) c.add(Door.class);
        if (n.endsWith("_bed") && has("part")) c.add(Bed.class);
        if (n.endsWith("_trapdoor")) c.add(TrapDoor.class);
        if (n.endsWith("_fence_gate")) c.add(Gate.class);
        if (n.equals("snow") && has("layers")) c.add(Snow.class);
        if ((n.equals("chest") || n.equals("trapped_chest")) && has("type")) c.add(Chest.class);
        if (n.equals("barrel")) c.add(Barrel.class);
        if (has("power") && !n.equals("redstone_wire")) c.add(org.bukkit.block.data.AnaloguePowerable.class);
        if (has("attached") && !n.equals("tripwire_hook") && !n.equals("tripwire")) c.add(org.bukkit.block.data.Attachable.class);
        if (has("dusted")) c.add(org.bukkit.block.data.Brushable.class);
        if (has("hatch")) c.add(org.bukkit.block.data.Hatchable.class);
        if (has("face") && (n.equals("lever") || n.endsWith("_button") || n.equals("grindstone"))) c.add(org.bukkit.block.data.FaceAttachable.class);
        if (has("shape") && (n.equals("rail") || n.endsWith("_rail"))) c.add(org.bukkit.block.data.Rail.class);
        BlockDataTypes.addTo(c, n);
        return c.stream().distinct().toArray(Class<?>[]::new);
    }

    // ---- helpers ----

    private String get(String p) {
        String v = values.get(p);
        if (v == null) throw new UnsupportedOperationException("block " + kind.name() + " has no property " + p);
        return v;
    }

    private String[] allowed(String p) {
        return kind.values()[kind.propIndex(p)];
    }

    private void set(String p, String v) {
        if (!has(p)) throw new UnsupportedOperationException("block " + kind.name() + " has no property " + p);
        if (!Arrays.asList(allowed(p)).contains(v)) {
            throw new IllegalArgumentException("Cannot set property " + p + " of " + kind.name() + " to " + v
                    + ", allowed: " + String.join(",", allowed(p)));
        }
        values.put(p, v);
    }

    private static String lower(Enum<?> e) {
        return e.name().toLowerCase(Locale.ROOT);
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    private static Object enumOf(Class<?> type, String value) {
        return Enum.valueOf((Class) type, value.toUpperCase(Locale.ROOT));
    }

    private int ordinalValue(String p) {
        return Integer.parseInt(get(p));
    }

    private void setInt(String p, int v) {
        set(p, Integer.toString(v));
    }

    private int minOf(String p) {
        return Integer.parseInt(allowed(p)[0]);
    }

    private int maxOf(String p) {
        return Integer.parseInt(allowed(p)[allowed(p).length - 1]);
    }

    private String halfValue(Bisected.Half h) {
        boolean upper = Arrays.asList(allowed("half")).contains("upper");
        return h == Bisected.Half.TOP ? (upper ? "upper" : "top") : (upper ? "lower" : "bottom");
    }

    private Bisected.Half halfOf(String v) {
        return v.equals("top") || v.equals("upper") ? Bisected.Half.TOP : Bisected.Half.BOTTOM;
    }

    // ---- the handler ----

    @Override
    public Object invoke(Object proxy, Method m, Object[] a) throws Throwable {
        String name = m.getName();
        int argc = a == null ? 0 : a.length;
        switch (name) {
            case "getMaterial", "getPlacementMaterial" -> {
                Material mat = BlockIds.materialOf(kind.name());
                if (mat == null) throw new IllegalStateException("no Material constant for " + kind.name());
                return mat;
            }
            case "getSoundGroup" -> {
                return BlockFacts.of(BlockIds.state(kind, values)).soundGroup();
            }
            case "getMapColor" -> {
                return BlockFacts.of(BlockIds.state(kind, values)).mapColor();
            }
            case "isOccluding" -> {
                return BlockFacts.of(BlockIds.state(kind, values)).occluding();
            }
            case "isFaceSturdy" -> {
                return BlockFacts.of(BlockIds.state(kind, values)).isFaceSturdy(
                        (BlockFace) a[0], (org.bukkit.block.BlockSupport) a[1]);
            }
            case "getLightEmission" -> {
                return HeightmapData.emission(BlockIds.state(kind, values));
            }
            case "requiresCorrectToolForDrops" -> {
                return HeightmapData.needsTool(BlockIds.state(kind, values));
            }
            case "getPistonMoveReaction" -> {
                return HeightmapData.reaction(BlockIds.state(kind, values));
            }
            case "isPreferredTool" -> {
                int state = BlockIds.state(kind, values);
                if (!HeightmapData.needsTool(state)) return true;
                var tool = (org.bukkit.inventory.ItemStack) a[0];
                if (tool == null || tool.getType().isAir()) return false;
                int item = Items.itemId(tool.getType());
                // This native query only reads the immutable mining-rule table.
                return item >= 0 && Bridge.server().core().isPreferredTool(state, item);
            }
            case "getAsString" -> {
                return asString(argc == 1 && (Boolean) a[0]);
            }
            case "clone" -> {
                return create(kind, values, specified);
            }
            case "equals" -> {
                return proxy == a[0] || (a[0] != null && Proxy.isProxyClass(a[0].getClass())
                        && Proxy.getInvocationHandler(a[0]) instanceof McsBlockData o && o.kind == kind && o.values.equals(values));
            }
            case "hashCode" -> {
                return kind.name().hashCode() * 31 + values.hashCode();
            }
            case "toString" -> {
                return "McsBlockData{" + asString(false) + "}";
            }
            case "matches" -> {
                return matches((BlockData) a[0]);
            }
            case "merge" -> {
                return merge((BlockData) a[0]);
            }
            case "rotate" -> {
                BlockTransforms.apply(kind, values, specified, (StructureRotation) a[0], Mirror.NONE);
                return null;
            }
            case "mirror" -> {
                BlockTransforms.apply(kind, values, specified, StructureRotation.NONE, (Mirror) a[0]);
                return null;
            }
            case "copyTo" -> {
                McsBlockData target = handler((BlockData) a[0]);
                for (String key : kind.props()) {
                    // Names alone are ambiguous: half, age, shape and type have several value domains.
                    if (target.has(key) && Arrays.equals(allowed(key), target.allowed(key))) {
                        target.set(key, get(key));
                    }
                }
                return null;
            }
            case "createBlockState" -> {
                var state = new McsStructureManager.TemplateBlockState(((BlockData) proxy).clone(), 0, 0, 0);
                if (DecorationStates.supports(state.getType())) return DecorationStates.snapshot(state, Map.of());
                if (ContainerStates.isContainer(state.getType()) || McsShulkerMeta.supports(state.getType())) {
                    return ContainerStates.snapshot(Bridge.server(), state, List.of(), null, Map.of());
                }
                return state;
            }
            // typed properties
            case "getFacing" -> {
                return BlockFace.valueOf(get("facing").toUpperCase(Locale.ROOT));
            }
            case "setFacing" -> {
                set("facing", lower((BlockFace) a[0]));
                return null;
            }
            case "getFaces" -> {
                Set<BlockFace> out = EnumSet.noneOf(BlockFace.class);
                if (has("facing")) {
                    for (String v : allowed("facing")) out.add(BlockFace.valueOf(v.toUpperCase(Locale.ROOT)));
                } else {
                    for (String s : SIDES) if (has(s) && get(s).equals("true")) out.add(BlockFace.valueOf(s.toUpperCase(Locale.ROOT)));
                }
                return out;
            }
            case "getAllowedFaces" -> {
                Set<BlockFace> out = EnumSet.noneOf(BlockFace.class);
                for (String s : SIDES) if (has(s)) out.add(BlockFace.valueOf(s.toUpperCase(Locale.ROOT)));
                return out;
            }
            case "hasFace" -> {
                String s = lower((BlockFace) a[0]);
                if (!has(s)) throw new IllegalArgumentException("Invalid face, only " + String.join(",", SIDES) + " allowed");
                return get(s).equals("true");
            }
            case "setFace" -> {
                String s = lower((BlockFace) a[0]);
                if (!has(s)) throw new IllegalArgumentException("Invalid face, only " + String.join(",", SIDES) + " allowed");
                set(s, Boolean.toString((Boolean) a[1]));
                return null;
            }
            case "getAxis" -> {
                return Axis.valueOf(get("axis").toUpperCase(Locale.ROOT));
            }
            case "setAxis" -> {
                set("axis", lower((Axis) a[0]));
                return null;
            }
            case "getAxes" -> {
                Set<Axis> out = EnumSet.noneOf(Axis.class);
                for (String v : allowed("axis")) out.add(Axis.valueOf(v.toUpperCase(Locale.ROOT)));
                return out;
            }
            case "isOpen" -> {
                return get("open").equals("true");
            }
            case "setOpen" -> {
                set("open", a[0].toString());
                return null;
            }
            case "isPowered" -> {
                return get("powered").equals("true");
            }
            case "setPowered" -> {
                set("powered", a[0].toString());
                return null;
            }
            case "isWaterlogged" -> {
                return get("waterlogged").equals("true");
            }
            case "setWaterlogged" -> {
                set("waterlogged", a[0].toString());
                return null;
            }
            case "isLit" -> {
                return get("lit").equals("true");
            }
            case "setLit" -> {
                set("lit", a[0].toString());
                return null;
            }
            case "isSnowy" -> {
                return get("snowy").equals("true");
            }
            case "setSnowy" -> {
                set("snowy", a[0].toString());
                return null;
            }
            case "isHanging" -> {
                return get("hanging").equals("true");
            }
            case "setHanging" -> {
                set("hanging", a[0].toString());
                return null;
            }
            case "isInWall" -> {
                return get("in_wall").equals("true");
            }
            case "setInWall" -> {
                set("in_wall", a[0].toString());
                return null;
            }
            case "isOccupied" -> {
                return get("occupied").equals("true");
            }
            case "getHalf" -> {
                return halfOf(get("half"));
            }
            case "setHalf" -> {
                set("half", halfValue((Bisected.Half) a[0]));
                return null;
            }
            case "getAge" -> {
                return ordinalValue("age");
            }
            case "setAge" -> {
                setInt("age", (Integer) a[0]);
                return null;
            }
            case "getMaximumAge" -> {
                return maxOf("age");
            }
            case "getLevel" -> {
                return ordinalValue("level");
            }
            case "setLevel" -> {
                setInt("level", (Integer) a[0]);
                return null;
            }
            case "getMaximumLevel" -> {
                return maxOf("level");
            }
            case "getLayers" -> {
                return ordinalValue("layers");
            }
            case "setLayers" -> {
                setInt("layers", (Integer) a[0]);
                return null;
            }
            case "getMinimumLayers" -> {
                return minOf("layers");
            }
            case "getMaximumLayers" -> {
                return maxOf("layers");
            }
            case "getRotation" -> {
                return ROTATION[ordinalValue("rotation")];
            }
            case "setRotation" -> {
                int i = Arrays.asList(ROTATION).indexOf((BlockFace) a[0]);
                if (i < 0) throw new IllegalArgumentException("Invalid rotation " + a[0]);
                setInt("rotation", i);
                return null;
            }
            case "getType" -> {
                return enumOf(m.getReturnType(), get("type"));
            }
            case "setType" -> {
                set("type", lower((Enum<?>) a[0]));
                return null;
            }
            case "getShape" -> {
                return enumOf(m.getReturnType(), get("shape"));
            }
            case "setShape" -> {
                set("shape", lower((Enum<?>) a[0]));
                return null;
            }
            case "getHinge" -> {
                return enumOf(m.getReturnType(), get("hinge"));
            }
            case "setHinge" -> {
                set("hinge", lower((Enum<?>) a[0]));
                return null;
            }
            case "getPart" -> {
                return enumOf(m.getReturnType(), get("part"));
            }
            case "setPart" -> {
                set("part", lower((Enum<?>) a[0]));
                return null;
            }
            default -> {
                return property(m, a);
            }
        }
    }

    // ---- the typed accessors of the block data types, read off the block's properties ----

    private static String snake(String camel) {
        return camel.replaceAll("([a-z0-9])([A-Z])", "$1_$2").toLowerCase(Locale.ROOT);
    }

    /** The property an accessor named {@code verb + Name} reads, trying {@code name} and {@code verb_name}. */
    private String propertyOf(String verb, String stem, String[] more) {
        String base = snake(stem);
        if (more != null) {
            // hasBottle(int) / isSlotOccupied(int): the index is part of the property name
            for (String cand : new String[] {"has_" + base + "_" + more[0], base + "_" + more[0], "slot_" + more[0] + "_occupied"}) {
                if (has(cand)) return cand;
            }
            return null;
        }
        String alias = switch (base) {
            case "attached_face" -> "face";
            case "phase" -> "sculk_sensor_phase";
            case "trial_spawner_state" -> has("vault_state") ? "vault_state" : "trial_spawner_state";
            default -> base;
        };
        for (String cand : new String[] {alias, verb + "_" + base, "is_" + base, "has_" + base}) {
            if (has(cand)) return cand;
        }
        return null;
    }

    private static final java.util.Map<String, String> INSTRUMENTS = java.util.Map.ofEntries(
            java.util.Map.entry("harp", "PIANO"), java.util.Map.entry("basedrum", "BASS_DRUM"), java.util.Map.entry("snare", "SNARE_DRUM"),
            java.util.Map.entry("hat", "STICKS"), java.util.Map.entry("bass", "BASS_GUITAR"));

    private Object convert(Class<?> type, String value) {
        if (type == boolean.class || type == Boolean.class) return value.equals("true");
        if (type == int.class || type == Integer.class) return Integer.parseInt(value);
        if (type == org.bukkit.Instrument.class) return org.bukkit.Instrument.valueOf(INSTRUMENTS.getOrDefault(value, value.toUpperCase(Locale.ROOT)));
        if (type == org.bukkit.Note.class) return new org.bukkit.Note(Integer.parseInt(value));
        if (type.isEnum()) return enumOf(type, value);
        if (type == String.class) return value;
        throw new IllegalStateException("A property of " + kind.name() + " cannot be read as " + type.getSimpleName());
    }

    private String render(Object v) {
        if (v instanceof Boolean || v instanceof Integer) return v.toString();
        if (v instanceof org.bukkit.Instrument i) {
            for (var e : INSTRUMENTS.entrySet()) if (e.getValue().equals(i.name())) return e.getKey();
            return lower(i);
        }
        if (v instanceof org.bukkit.Note n) return Integer.toString(n.getId());
        if (v instanceof Enum<?> e) return lower(e);
        return String.valueOf(v);
    }

    /** {@code getX}/{@code isX}/{@code hasX}/{@code setX}/{@code getMaximumX}/{@code getMinimumX}/{@code getXs} by the name of the property X. */
    private Object property(Method m, Object[] a) {
        String name = m.getName();
        int argc = a == null ? 0 : a.length;
        String verb = null;
        for (String v : new String[] {"getMaximum", "getMinimum", "get", "set", "is", "has", "can"}) {
            if (name.startsWith(v) && name.length() > v.length() && Character.isUpperCase(name.charAt(v.length()))) {
                verb = v;
                break;
            }
        }
        if (verb == null) return Unhandled.unsupported(m);
        String stem = name.substring(verb.length());
        boolean write = verb.equals("set");
        boolean indexed = argc >= (write ? 2 : 1) && a[0] instanceof Integer;
        boolean sided = argc >= (write ? 2 : 1) && a[0] instanceof BlockFace;
        String prop;
        if (sided) prop = lower((BlockFace) a[0]);
        else prop = propertyOf(verb, stem, indexed ? new String[] {a[0].toString()} : null);
        if (prop == null && !write && (stem.equals("Bottles") || stem.equals("OccupiedSlots"))) {
            // the indexed boolean properties has_bottle_N / slot_N_occupied, as the set of the indexes that are true
            String pattern = stem.equals("Bottles") ? "has_bottle_%d" : "slot_%d_occupied";
            Set<Integer> on = new LinkedHashSet<>();
            int total = 0;
            for (int i = 0; has(pattern.formatted(i)); i++) {
                total++;
                if (get(pattern.formatted(i)).equals("true")) on.add(i);
            }
            return verb.equals("getMaximum") ? (Object) total : on;
        }
        if (prop == null && stem.equals("Active") && has("creaking_heart_state")) {
            if (write) {
                set("creaking_heart_state", (Boolean) a[0] ? "awake" : "dormant");
                return null;
            }
            return get("creaking_heart_state").equals("awake");
        }
        if (prop == null && !write && stem.endsWith("s") && (verb.equals("get"))) {
            // getShapes() and the like: the values a property allows
            String single = propertyOf("get", stem.substring(0, stem.length() - 1), null);
            if (single != null) {
                Class<?> elem = m.getGenericReturnType() instanceof java.lang.reflect.ParameterizedType t
                        && t.getActualTypeArguments()[0] instanceof Class<?> c ? c : null;
                Set<Object> out = new LinkedHashSet<>();
                for (String v : allowed(single)) out.add(convert(elem, v));
                return out;
            }
        }
        if (prop == null) throw new AbstractMethodError(m.getDeclaringClass().getSimpleName() + "#" + name + " maps to no property of " + kind.name());
        return switch (verb) {
            case "getMaximum" -> maxOf(prop);
            case "getMinimum" -> minOf(prop);
            case "set" -> {
                Object v = a[argc - 1];
                if (v == null) throw new IllegalArgumentException("value");
                set(prop, render(v));
                yield null;
            }
            default -> convert(m.getReturnType(), get(prop));
        };
    }

    private static McsBlockData handler(BlockData d) {
        if (d != null && Proxy.isProxyClass(d.getClass()) && Proxy.getInvocationHandler(d) instanceof McsBlockData h) return h;
        throw new IllegalArgumentException("not a block data of this server: " + d);
    }

    private String asString(boolean onlySpecified) {
        StringBuilder sb = new StringBuilder("minecraft:").append(kind.name());
        boolean first = true;
        for (Map.Entry<String, String> e : values.entrySet()) {
            if (onlySpecified && specified != null && !specified.contains(e.getKey())) continue;
            if (onlySpecified && specified == null && false) continue;
            sb.append(first ? '[' : ',').append(e.getKey()).append('=').append(e.getValue());
            first = false;
        }
        if (!first) sb.append(']');
        return sb.toString();
    }

    private boolean matches(BlockData other) {
        McsBlockData o = handler(other);
        if (o.kind != kind) return false;
        for (Map.Entry<String, String> e : o.values.entrySet()) {
            if (o.specified != null && !o.specified.contains(e.getKey())) continue;
            if (!e.getValue().equals(values.get(e.getKey()))) return false;
        }
        return true;
    }

    private BlockData merge(BlockData other) {
        McsBlockData o = handler(other);
        if (o.kind != kind) throw new IllegalArgumentException("Cannot merge " + kind.name() + " with " + o.kind.name());
        Map<String, String> v = new LinkedHashMap<>(values);
        for (Map.Entry<String, String> e : o.values.entrySet()) {
            if (o.specified != null && !o.specified.contains(e.getKey())) continue;
            v.put(e.getKey(), e.getValue());
        }
        return create(kind, v, null);
    }

    /** The block state id of the given data. */
    static int stateOf(BlockData data) {
        McsBlockData h = handler(data);
        return BlockIds.state(h.kind, h.values);
    }
}
