package dev.composter.bridge;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.Iterator;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.stream.Stream;

import org.bukkit.Keyed;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;

/**
 * A registry that knows no real entries but hands out a stand-in for any key, so that API
 * constants such as {@code Sound.ENTITY_ARROW_HIT} initialise. The stand-ins are keyed
 * ({@code getKey()}, {@code name()}, equality by key) and every other abstract method throws
 * {@link UnsupportedOperationException}.
 *
 * <p>Only interface types can be stood in for; for other types {@code get} returns null.
 */
final class McsRegistry<T extends Keyed> implements Registry<T> {
    // Legacy cat ordinals follow Bukkit's type declaration, not Java's
    // synchronized registry IDs or the Bedrock behavior-pack variants.
    private static final List<String> CATS = List.of("tabby", "black", "red", "siamese",
            "british_shorthair", "calico", "persian", "ragdoll", "white", "jellie", "all_black");
    private static final List<String> WOLVES = List.of("ashen", "black", "chestnut", "pale",
            "rusty", "snowy", "spotted", "striped", "woods");

    private List<String> petKeys() {
        if (type == org.bukkit.entity.Cat.Type.class) return CATS;
        if (type == org.bukkit.entity.Wolf.Variant.class) return WOLVES;
        return null;
    }

    private final Class<T> type;
    private final Map<NamespacedKey, T> entries = new ConcurrentHashMap<>();
    /** True for registries with a fixed content (unknown keys give null). */
    private final boolean closed;
    /** For the block and item registries: which names exist. Null for the others. */
    private final java.util.function.Predicate<String> known;

    McsRegistry(Class<T> type) {
        this(type, false);
    }

    private McsRegistry(Class<T> type, boolean closed) {
        this(type, closed, null);
    }

    private McsRegistry(Class<T> type, boolean closed, java.util.function.Predicate<String> known) {
        this.type = type;
        this.closed = closed;
        this.known = known;
    }

    /** The registry the server hands out for {@code type}: real content where the core has some, stand-ins otherwise. */
    static <T extends Keyed> Registry<T> create(Class<T> type) {
        if (type == org.bukkit.enchantments.Enchantment.class) {
            // Filled on first use: Registry.<clinit> asks for this registry while Enchantment's own static
            // initialiser may be waiting on Registry, so touching McsEnchantment (a subclass) here would be circular.
            return new McsRegistry<>(type, true);
        }
        if (type == org.bukkit.potion.PotionEffectType.class) {
            return new McsRegistry<>(type, true);
        }
        if (type == org.bukkit.block.BlockType.class) {
            return new McsRegistry<>(type, false, n -> BlockIds.kind(n) != null);
        }
        if (type == org.bukkit.inventory.ItemType.class) {
            return new McsRegistry<>(type, false, Items::hasName);
        }
        if (type == org.bukkit.generator.structure.Structure.class) {
            return new McsRegistry<>(type, false, n -> ClassTypes.STRUCTURES.contains(n));
        }
        if (type == org.bukkit.generator.structure.StructureType.class) {
            return new McsRegistry<>(type, false, n -> ClassTypes.STRUCTURE_TYPES.contains(n));
        }
        if (type == org.bukkit.GameEvent.class) {
            return new McsRegistry<>(type, false, ClassTypes.GAME_EVENTS::contains);
        }
        if (type == org.bukkit.MusicInstrument.class) {
            return new McsRegistry<>(type, false, n -> ClassTypes.INSTRUMENTS.contains(n));
        }
        return new McsRegistry<>(type);
    }

    @Override
    public T get(NamespacedKey key) {
        if (key == null) return null;
        List<String> pets = petKeys();
        if (pets != null && (!NamespacedKey.MINECRAFT.equals(key.getNamespace()) || !pets.contains(key.getKey()))) return null;
        fill();
        if (closed) return entries.get(key);
        if (known != null && (!NamespacedKey.MINECRAFT.equals(key.getNamespace()) || !known.test(key.getKey()))) return null;
        T have = entries.get(key);
        if (have != null) return have;
        // Not computeIfAbsent: creating a Structure runs its static initialiser, which asks this registry again.
        T made = create(key);
        T prior = entries.putIfAbsent(key, made);
        return prior != null ? prior : made;
    }

    @Override
    public T getOrThrow(NamespacedKey key) {
        T value = get(key);
        if (value == null) {
            throw new IllegalArgumentException("Registry of " + type.getName() + " cannot provide " + key
                    + " (not an interface type; unsupported by Composter)");
        }
        return value;
    }

    @Override
    public Stream<T> stream() {
        List<String> pets = petKeys();
        if (pets != null) return pets.stream().map(NamespacedKey::minecraft).map(this::getOrThrow);
        fill();
        return entries.values().stream();
    }

    @Override
    public Iterator<T> iterator() {
        if (petKeys() != null) return stream().iterator();
        fill();
        return List.copyOf(entries.values()).iterator();
    }

    private volatile boolean filled;

    @SuppressWarnings("unchecked")
    private void fill() {
        if (!closed || filled) return;
        // Loading an implementation initializes its Bukkit superclass, whose constants
        // re-enter this registry. Keep the instances returned to those constants, and do
        // not hold a registry monitor while another thread may own the class initializer.
        if (type == org.bukkit.potion.PotionEffectType.class) {
            for (McsPotionEffectType e : McsPotionEffectType.all()) entries.putIfAbsent(e.getKey(), (T) e);
        } else {
            for (McsEnchantment e : McsEnchantment.all()) entries.putIfAbsent(e.getKey(), (T) e);
        }
        filled = true;
    }

    private T create(NamespacedKey key) {
        if (known != null) {
            Object special = ClassTypes.create(type, key);
            if (special != null) return type.cast(special);
            return type.cast(McsTypes.create(type, key));
        }
        if (!type.isInterface()) return StandIn.forClass(type, key);
        return standIn(type, key);
    }

    /** A keyed stand-in for an interface type (also used for values the API asks UnsafeValues for). */
    static <V> V standIn(Class<V> type, NamespacedKey key) {
        InvocationHandler handler = (proxy, method, args) -> StandIn.invoke(type, key, proxy, method, args);
        // API constants cast to a nested "Typed" sub-interface (MenuType.Typed, BlockType.Typed, ...): implement those too.
        List<Class<?>> ifaces = new java.util.ArrayList<>();
        ifaces.add(type);
        for (Class<?> nested : type.getDeclaredClasses()) {
            if (nested.isInterface() && type.isAssignableFrom(nested)) ifaces.add(nested);
        }
        return type.cast(Proxy.newProxyInstance(type.getClassLoader(), ifaces.toArray(new Class<?>[0]), handler));
    }

    /** Behaviour shared by the stand-in objects. */
    static final class StandIn {
        private StandIn() {}

        private static final Object NO_FACT = new Object();
        private static final Map<String, Integer> NEXT_ORDINAL = new ConcurrentHashMap<>();
        private static final Map<NamespacedKey, Integer> ASSIGNED = new ConcurrentHashMap<>();

        /** The legacy banner pattern codes of {@code PatternType#getIdentifier}. */
        private static final Map<String, String> PATTERN_CODES = Map.ofEntries(
                Map.entry("base", "b"), Map.entry("square_bottom_left", "bl"), Map.entry("square_bottom_right", "br"),
                Map.entry("square_top_left", "tl"), Map.entry("square_top_right", "tr"), Map.entry("stripe_bottom", "bs"),
                Map.entry("stripe_top", "ts"), Map.entry("stripe_left", "ls"), Map.entry("stripe_right", "rs"),
                Map.entry("stripe_center", "cs"), Map.entry("stripe_middle", "ms"), Map.entry("stripe_downright", "drs"),
                Map.entry("stripe_downleft", "dls"), Map.entry("small_stripes", "ss"), Map.entry("cross", "cr"),
                Map.entry("straight_cross", "sc"), Map.entry("triangle_bottom", "bt"), Map.entry("triangle_top", "tt"),
                Map.entry("triangles_bottom", "bts"), Map.entry("triangles_top", "tts"), Map.entry("diagonal_left", "ld"),
                Map.entry("diagonal_up_right", "rd"), Map.entry("diagonal_up_left", "lud"), Map.entry("diagonal_right", "rud"),
                Map.entry("circle", "mc"), Map.entry("rhombus", "mr"), Map.entry("half_vertical", "vh"),
                Map.entry("half_horizontal", "hh"), Map.entry("half_vertical_right", "vhr"), Map.entry("half_horizontal_bottom", "hhb"),
                Map.entry("border", "bo"), Map.entry("curly_border", "cbo"), Map.entry("gradient", "gra"),
                Map.entry("gradient_up", "gru"), Map.entry("bricks", "bri"), Map.entry("globe", "glb"), Map.entry("creeper", "cre"),
                Map.entry("skull", "sku"), Map.entry("flower", "flo"), Map.entry("mojang", "moj"), Map.entry("piglin", "pig"),
                Map.entry("flow", "flw"), Map.entry("guster", "gus"));

        private static int ordinalOf(Class<?> type, NamespacedKey key) {
            if (type == org.bukkit.entity.Cat.Type.class) return CATS.indexOf(key.getKey());
            int o = RegistryFacts.ordinal(RegistryFacts.registryOf(type), key.getKey());
            if (o >= 0) return o;
            // a name the data does not know (a plugin's own value): numbered after the known ones, in order of first use
            return 100000 + ASSIGNED.computeIfAbsent(key, k -> NEXT_ORDINAL.merge(type.getName(), 1, Integer::sum));
        }

        /** The answers a registry value gives from the key and the generated facts, or {@link #NO_FACT}. */
        private static Object facts(Class<?> type, NamespacedKey key, Object proxy, Method method, Object[] args) {
            String n = method.getName();
            String name = key.getKey();
            switch (n) {
                case "getKeyOrNull", "getKeyOrThrow" -> { return key; }
                case "ordinal" -> { return ordinalOf(type, key); }
                case "compareTo" -> { return ordinalOf(type, key) - ordinalOf(type, ((Keyed) args[0]).getKey()); }
                case "getTranslationKey" -> {
                    String lang = RegistryFacts.lang(RegistryFacts.registryOf(type), name);
                    if (lang != null) return lang;
                    if (type == org.bukkit.attribute.Attribute.class) return "attribute.name." + name;
                    if (type == org.bukkit.damage.DamageType.class) {
                        String[] d = RegistryFacts.damage(name);
                        return "death.attack." + (d == null ? name : d[2]);
                    }
                    return null;
                }
                default -> { }
            }
            if (type == org.bukkit.Art.class) {
                int[] size = RegistryFacts.painting(name);
                switch (n) {
                    case "getId" -> { return ordinalOf(type, key); }
                    case "getBlockWidth" -> { return size == null ? 1 : size[0]; }
                    case "getBlockHeight" -> { return size == null ? 1 : size[1]; }
                    default -> { }
                }
            } else if (type == org.bukkit.block.banner.PatternType.class && n.equals("getIdentifier")) {
                return PATTERN_CODES.getOrDefault(name, name);
            } else if (type == org.bukkit.map.MapCursor.Type.class && n.equals("getValue")) {
                return (byte) ordinalOf(type, key);
            } else if (type == org.bukkit.damage.DamageType.class) {
                String[] d = RegistryFacts.damage(name);
                switch (n) {
                    case "getExhaustion" -> { return d == null ? 0.1f : Float.parseFloat(d[3]); }
                    case "getDamageScaling" -> {
                        return d == null ? org.bukkit.damage.DamageScaling.WHEN_CAUSED_BY_LIVING_NON_PLAYER
                                : org.bukkit.damage.DamageScaling.valueOf(d[4].toUpperCase(Locale.ROOT));
                    }
                    case "getDamageEffect" -> {
                        return org.bukkit.Bukkit.getUnsafe().getDamageEffect(d == null || d[5].equals("-") ? "hurt" : d[5]);
                    }
                    case "getDeathMessageType" -> {
                        return d == null || d[6].equals("-") ? org.bukkit.damage.DeathMessageType.DEFAULT
                                : org.bukkit.damage.DeathMessageType.valueOf(d[6].toUpperCase(Locale.ROOT));
                    }
                    default -> { }
                }
            } else if (type == org.bukkit.damage.DamageEffect.class && n.equals("getSound")) {
                return switch (name) {
                    case "thorns" -> org.bukkit.Sound.ENCHANT_THORNS_HIT;
                    case "drowning" -> org.bukkit.Sound.ENTITY_PLAYER_HURT_DROWN;
                    case "burning" -> org.bukkit.Sound.ENTITY_PLAYER_HURT_ON_FIRE;
                    case "poking" -> org.bukkit.Sound.ENTITY_PLAYER_HURT_SWEET_BERRY_BUSH;
                    case "freezing" -> org.bukkit.Sound.ENTITY_PLAYER_HURT_FREEZE;
                    default -> org.bukkit.Sound.ENTITY_PLAYER_HURT;
                };
            } else if (type == org.bukkit.inventory.MenuType.class || type.getEnclosingClass() == org.bukkit.inventory.MenuType.class) {
                Object menu = McsMenus.handle(key, proxy, method, args);
                if (!McsMenus.none(menu)) return menu;
            }
            return NO_FACT;
        }

        static <T> T forClass(Class<T> type, NamespacedKey key) {
            return null;
        }

        static Object invoke(Class<?> type, NamespacedKey key, Object proxy, Method method, Object[] args)
                throws Throwable {
            switch (method.getName()) {
                case "getKey" -> {
                    if (method.getParameterCount() == 0) return key;
                }
                case "name" -> {
                    if (method.getParameterCount() == 0) return key.getKey().toUpperCase(Locale.ROOT);
                }
                case "toString" -> {
                    if (method.getParameterCount() == 0) return type.getSimpleName() + "[" + key + "]";
                }
                case "hashCode" -> {
                    if (method.getParameterCount() == 0) return key.hashCode();
                }
                case "equals" -> {
                    if (method.getParameterCount() == 1) return proxy == args[0];
                }
                case "isRegistered" -> {
                    if (method.getParameterCount() == 0) return true;
                }
                default -> { }
            }
            if (type == org.bukkit.GameRule.class && method.getParameterCount() == 0) {
                String name = key.getKey();
                for (String[] row : ((McsServer) org.bukkit.Bukkit.getServer()).core().gameRules()) {
                    String n = row[0].startsWith("minecraft:") ? row[0].substring(10) : row[0];
                    if (!n.equals(name)) continue;
                    switch (method.getName()) {
                        case "getType" -> { return row[2].equals("1") ? Boolean.class : Integer.class; }
                        case "getName" -> { return n; }
                        case "getDefaultValue" -> { return row[2].equals("1") ? (Object) Boolean.parseBoolean(row[3]) : (Object) Integer.valueOf(row[3]); }
                        default -> { }
                    }
                }
            }
            Object fact = facts(type, key, proxy, method, args);
            if (fact != NO_FACT) return fact;
            if (method.isDefault()) return InvocationHandler.invokeDefault(proxy, method, args);
            // Every method of the registry value interfaces is covered by facts() (RegistryStandInTest walks them all).
            throw new AbstractMethodError(type.getSimpleName() + "#" + method.getName() + " has no implementation for " + key);
        }
    }
}
