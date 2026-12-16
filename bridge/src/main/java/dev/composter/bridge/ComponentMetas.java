package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.UUID;

import com.google.common.base.Preconditions;
import org.bukkit.Bukkit;
import org.bukkit.Color;
import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.FireworkEffect;
import org.bukkit.DyeColor;
import org.bukkit.entity.Axolotl;
import org.bukkit.entity.TropicalFish;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.OfflinePlayer;
import org.bukkit.Registry;
import org.bukkit.inventory.meta.ArmorMeta;
import org.bukkit.inventory.meta.BannerMeta;
import org.bukkit.inventory.meta.CompassMeta;
import org.bukkit.inventory.meta.EnchantmentStorageMeta;
import org.bukkit.inventory.meta.KnowledgeBookMeta;
import org.bukkit.inventory.meta.OminousBottleMeta;
import org.bukkit.inventory.meta.MusicInstrumentMeta;
import org.bukkit.inventory.meta.SuspiciousStewMeta;
import org.bukkit.MusicInstrument;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.inventory.meta.FireworkEffectMeta;
import org.bukkit.inventory.meta.FireworkMeta;
import org.bukkit.inventory.meta.LeatherArmorMeta;
import org.bukkit.inventory.meta.MapMeta;
import org.bukkit.inventory.meta.PotionMeta;
import org.bukkit.inventory.meta.SkullMeta;
import org.bukkit.map.MapView;
import org.bukkit.potion.PotionData;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;
import org.bukkit.potion.PotionType;
import org.bukkit.profile.PlayerProfile;

/**
 * The item metas that read and write one vanilla component each (CraftBukkit's {@code CraftMetaFirework},
 * {@code CraftMetaFireworkCharge}, {@code CraftMetaPotion}, {@code CraftMetaLeatherArmor}, {@code CraftMetaMap} and
 * {@code CraftMetaSkull}). They keep no fields of their own: the component stays in the preserved components, so
 * clone, equality, the core round trip and serialisation come from {@link McsItemMeta}.
 */
final class ComponentMetas {
    private ComponentMetas() {}

    /** The meta class that belongs to a material (a plain {@link McsItemMeta} for the rest). */
    static McsItemMeta forMaterial(Material m) {
        if (McsBookMeta.isBook(m)) return new McsBookMeta(m == Material.WRITTEN_BOOK);
        return switch (m) {
            case SHIELD -> new Shield();
            case AXOLOTL_BUCKET -> new AxolotlBucket();
            case TROPICAL_FISH_BUCKET -> new FishBucket();
            case FIREWORK_ROCKET -> new Firework();
            case FIREWORK_STAR -> new Charge();
            case POTION, SPLASH_POTION, LINGERING_POTION, TIPPED_ARROW -> new Potion();
            case LEATHER_HELMET, LEATHER_CHESTPLATE, LEATHER_LEGGINGS, LEATHER_BOOTS, WOLF_ARMOR -> new ColorableArmor();
            case LEATHER_HORSE_ARMOR -> new Leather();
            case FILLED_MAP -> new MapItem();
            case COMPASS -> new Compass();
            case ENCHANTED_BOOK -> new StoredBook();
            case KNOWLEDGE_BOOK -> new Knowledge();
            case OMINOUS_BOTTLE -> new Ominous();
            case GOAT_HORN -> new Instrument();
            case SUSPICIOUS_STEW -> new Stew();
            case PLAYER_HEAD, SKELETON_SKULL, WITHER_SKELETON_SKULL, ZOMBIE_HEAD,
                    CREEPER_HEAD, DRAGON_HEAD, PIGLIN_HEAD -> new Skull();
            default -> {
                String name = m.name();
                if (McsShulkerMeta.supports(m)) yield new McsShulkerMeta(m);
                if (name.endsWith("_SPAWN_EGG")) yield new McsSpawnEggMeta(m);
                if (m == Material.BUNDLE || name.endsWith("_BUNDLE")) yield new McsBundleMeta();
                if (name.endsWith("_BANNER")) yield new Banner();
                if (name.endsWith("_HELMET") || name.endsWith("_CHESTPLATE") || name.endsWith("_LEGGINGS") || name.endsWith("_BOOTS")) yield new Armor();
                yield new McsItemMeta();
            }
        };
    }

    private static Map<String, Object> cast(Object o) {
        @SuppressWarnings("unchecked") Map<String, Object> m = (Map<String, Object>) o;
        return m;
    }

    private static Map<String, Object> compound(Map<String, Object> components, String key) {
        return components.get(key) instanceof Map<?, ?> m ? cast(m) : null;
    }

    private static boolean flag(Map<String, Object> m, String key) {
        return m.get(key) instanceof Number n && n.intValue() != 0;
    }

    // 26.3 stores these implicit entity components as names on the stack.
    // Earlier MCS saves used the packed integer inside bucket_entity_data.
    private static Integer legacyVariant(Map<String, Object> components, boolean fish) {
        var tag = compound(components, "minecraft:bucket_entity_data");
        if (tag == null) return null;
        if (tag.get("Variant") instanceof Integer n) return n;
        return fish && tag.get("BucketVariantTag") instanceof Integer n ? n : null;
    }

    private static <T extends Enum<T>> T named(Object value, T[] constants, T fallback) {
        if (value instanceof String name) {
            for (T candidate : constants) if (candidate.name().equalsIgnoreCase(name)) return candidate;
        }
        return fallback;
    }

    static final class AxolotlBucket extends McsItemMeta implements org.bukkit.inventory.meta.AxolotlBucketMeta {
        private static final String KEY = "minecraft:axolotl/variant";
        AxolotlBucket() {}
        AxolotlBucket(AxolotlBucket source) { super(source); }
        @Override public AxolotlBucket clone() { return new AxolotlBucket(this); }

        private Axolotl.Variant variant() {
            var variants = Axolotl.Variant.values();
            Integer n = legacyVariant(components, false);
            return named(components.get(KEY), variants, n != null && n >= 0 && n < variants.length ? variants[n] : null);
        }

        @Override public boolean hasVariant() { return variant() != null; }
        @Override public Axolotl.Variant getVariant() {
            var variant = variant();
            Preconditions.checkState(variant != null, "Check hasVariant() first");
            return variant;
        }
        @Override public void setVariant(Axolotl.Variant variant) {
            Preconditions.checkArgument(variant != null, "Missing axolotl variant");
            components.put(KEY, variant.name().toLowerCase(java.util.Locale.ROOT));
        }
    }

    static final class FishBucket extends McsItemMeta implements org.bukkit.inventory.meta.TropicalFishBucketMeta {
        private static final String PATTERN = "minecraft:tropical_fish/pattern";
        private static final String BASE = "minecraft:tropical_fish/base_color";
        private static final String COLOR = "minecraft:tropical_fish/pattern_color";
        FishBucket() {}
        FishBucket(FishBucket source) { super(source); }
        @Override public FishBucket clone() { return new FishBucket(this); }

        @Override public boolean hasVariant() {
            return legacyVariant(components, true) != null || components.containsKey(PATTERN)
                    || components.containsKey(BASE) || components.containsKey(COLOR);
        }

        private int packed() {
            Preconditions.checkState(hasVariant(), "Check hasVariant() first");
            Integer variant = legacyVariant(components, true);
            return variant == null ? 0 : variant;
        }

        @Override public TropicalFish.Pattern getPattern() {
            int packed = packed(), shape = packed & 255, index = (packed >>> 8) & 255;
            TropicalFish.Pattern[] patterns = TropicalFish.Pattern.values();
            return named(components.get(PATTERN), patterns,
                    shape <= 1 && index <= 5 ? patterns[shape * 6 + index] : TropicalFish.Pattern.KOB);
        }

        private DyeColor dye(String key, int shift) {
            int id = (packed() >>> shift) & 255;
            return named(components.get(key), DyeColor.values(), id < 16 ? DyeColor.getByWoolData((byte) id) : DyeColor.WHITE);
        }

        @Override public DyeColor getBodyColor() { return dye(BASE, 16); }
        @Override public DyeColor getPatternColor() { return dye(COLOR, 24); }

        private void set(String key, Enum<?> value) {
            Preconditions.checkArgument(value != null, "Missing fish variant value");
            // Bukkit initializes unspecified fields on the first mutation.
            // Snapshot the other two before editing a partial or legacy stack.
            boolean present = hasVariant();
            var pattern = present ? getPattern() : TropicalFish.Pattern.KOB;
            var body = present ? getBodyColor() : DyeColor.WHITE;
            var color = present ? getPatternColor() : DyeColor.WHITE;
            components.put(PATTERN, pattern.name().toLowerCase(java.util.Locale.ROOT));
            components.put(BASE, body.name().toLowerCase(java.util.Locale.ROOT));
            components.put(COLOR, color.name().toLowerCase(java.util.Locale.ROOT));
            components.put(key, value.name().toLowerCase(java.util.Locale.ROOT));
        }

        @Override public void setPattern(TropicalFish.Pattern pattern) { set(PATTERN, pattern); }
        @Override public void setBodyColor(DyeColor color) { set(BASE, color); }
        @Override public void setPatternColor(DyeColor color) { set(COLOR, color); }
    }

    // ---- firework ----

    private static final String[] SHAPES = {"small_ball", "large_ball", "star", "creeper", "burst"};

    static Map<String, Object> explosion(FireworkEffect e) {
        Map<String, Object> m = new java.util.LinkedHashMap<>();
        m.put("shape", SHAPES[e.getType().ordinal()]);
        m.put("colors", e.getColors().stream().mapToInt(Color::asRGB).toArray());
        m.put("fade_colors", e.getFadeColors().stream().mapToInt(Color::asRGB).toArray());
        m.put("has_trail", (byte) (e.hasTrail() ? 1 : 0));
        m.put("has_twinkle", (byte) (e.hasFlicker() ? 1 : 0));
        return m;
    }

    static FireworkEffect effect(Map<String, Object> m) {
        FireworkEffect.Type type = FireworkEffect.Type.BALL;
        for (int i = 0; i < SHAPES.length; i++) if (SHAPES[i].equals(m.get("shape"))) type = FireworkEffect.Type.values()[i];
        FireworkEffect.Builder b = FireworkEffect.builder().with(type).trail(flag(m, "has_trail")).flicker(flag(m, "has_twinkle"));
        if (m.get("colors") instanceof int[] c) for (int rgb : c) b.withColor(Color.fromRGB(rgb & 0xffffff));
        if (m.get("fade_colors") instanceof int[] c) for (int rgb : c) b.withFade(Color.fromRGB(rgb & 0xffffff));
        return b.build();
    }

    static final class Firework extends McsItemMeta implements FireworkMeta {
        static final String KEY = "minecraft:fireworks";

        Firework() {}

        Firework(Firework o) { super(o); }

        private Map<String, Object> data(boolean create) {
            Map<String, Object> m = compound(components, KEY);
            if (m == null && create) {
                m = new java.util.LinkedHashMap<>();
                components.put(KEY, m);
            }
            return m;
        }

        private List<Object> list(boolean create) {
            Map<String, Object> m = data(create);
            if (m == null) return null;
            if (m.get("explosions") instanceof List<?> l) {
                @SuppressWarnings("unchecked") List<Object> r = (List<Object>) l;
                return r;
            }
            if (!create) return null;
            List<Object> r = new ArrayList<>();
            m.put("explosions", r);
            return r;
        }

        private void prune() {
            Map<String, Object> m = data(false);
            if (m != null && list(false) != null && list(false).isEmpty()) m.remove("explosions");
            if (m != null && m.isEmpty()) components.remove(KEY);
        }

        @Override
        public void addEffect(FireworkEffect effect) {
            Preconditions.checkArgument(effect != null, "FireworkEffect cannot be null");
            Preconditions.checkArgument(getEffectsSize() < 256, "Too many effects");
            list(true).add(explosion(effect));
        }

        @Override
        public void addEffects(FireworkEffect... effects) {
            Preconditions.checkArgument(effects != null, "effects cannot be null");
            for (FireworkEffect e : effects) addEffect(e);
        }

        @Override
        public void addEffects(Iterable<FireworkEffect> effects) {
            Preconditions.checkArgument(effects != null, "effects cannot be null");
            for (FireworkEffect e : effects) addEffect(e);
        }

        @Override
        public List<FireworkEffect> getEffects() {
            List<Object> l = list(false);
            List<FireworkEffect> out = new ArrayList<>();
            if (l != null) for (Object o : l) if (o instanceof Map<?, ?> m) out.add(effect(cast(m)));
            return java.util.Collections.unmodifiableList(out);
        }

        @Override public int getEffectsSize() { List<Object> l = list(false); return l == null ? 0 : l.size(); }

        @Override
        public void removeEffect(int index) {
            List<Object> l = list(false);
            if (l == null) throw new IndexOutOfBoundsException("Index: " + index + ", Size: 0");
            l.remove(index);
            prune();
        }

        @Override
        public void clearEffects() {
            Map<String, Object> m = data(false);
            if (m != null) m.remove("explosions");
            prune();
        }

        @Override public boolean hasEffects() { return getEffectsSize() > 0; }
        @Override public boolean hasPower() { return getPower() > 0; }

        @Override
        public int getPower() {
            Map<String, Object> m = data(false);
            return m != null && m.get("flight_duration") instanceof Number n ? n.intValue() : 1;
        }

        @Override
        public void setPower(int power) {
            Preconditions.checkArgument(power >= 0, "power cannot be less than zero: %s", power);
            Preconditions.checkArgument(power < 0x80, "power cannot be more than 127: %s", power);
            data(true).put("flight_duration", (byte) power);
        }

        @Override public Firework clone() { return new Firework(this); }
    }

    static final class Charge extends McsItemMeta implements FireworkEffectMeta {
        static final String KEY = "minecraft:firework_explosion";

        Charge() {}

        Charge(Charge o) { super(o); }

        @Override
        public void setEffect(FireworkEffect effect) {
            if (effect == null) components.remove(KEY);
            else components.put(KEY, explosion(effect));
        }

        @Override public boolean hasEffect() { return components.get(KEY) instanceof Map; }

        @Override
        public FireworkEffect getEffect() {
            Map<String, Object> m = compound(components, KEY);
            return m == null ? null : effect(m);
        }

        @Override public Charge clone() { return new Charge(this); }
    }

    // ---- potions ----

    static final class Potion extends McsItemMeta implements PotionMeta {
        static final String KEY = "minecraft:potion_contents";

        Potion() {}

        Potion(Potion o) { super(o); }

        private Map<String, Object> data(boolean create) {
            Map<String, Object> m = compound(components, KEY);
            if (m == null && create) {
                m = new java.util.LinkedHashMap<>();
                components.put(KEY, m);
            }
            return m;
        }

        private void prune() {
            Map<String, Object> m = data(false);
            if (m != null && m.isEmpty()) components.remove(KEY);
        }

        @Override
        public void setBasePotionData(PotionData data) {
            Preconditions.checkArgument(data != null, "PotionData cannot be null");
            PotionType t = data.getType();
            String key = t.getKey().getKey();
            PotionType resolved = t;
            if (data.isUpgraded() && Registry.POTION.get(NamespacedKey.minecraft("strong_" + key)) != null) {
                resolved = Registry.POTION.get(NamespacedKey.minecraft("strong_" + key));
            } else if (data.isExtended() && Registry.POTION.get(NamespacedKey.minecraft("long_" + key)) != null) {
                resolved = Registry.POTION.get(NamespacedKey.minecraft("long_" + key));
            }
            setBasePotionType(resolved);
        }

        @Override
        public PotionData getBasePotionData() {
            PotionType t = getBasePotionType();
            if (t == null) return new PotionData(PotionType.WATER);
            String key = t.getKey().getKey();
            for (String prefix : new String[] {"strong_", "long_"}) {
                if (key.startsWith(prefix)) {
                    PotionType base = Registry.POTION.get(NamespacedKey.minecraft(key.substring(prefix.length())));
                    if (base != null) return new PotionData(base, prefix.equals("long_"), prefix.equals("strong_"));
                }
            }
            return new PotionData(t);
        }

        @Override
        public void setBasePotionType(PotionType type) {
            if (type == null) {
                Map<String, Object> m = data(false);
                if (m != null) m.remove("potion");
                prune();
            } else {
                data(true).put("potion", type.getKey().toString());
            }
        }

        @Override
        public PotionType getBasePotionType() {
            Map<String, Object> m = data(false);
            if (m == null || !(m.get("potion") instanceof String s)) return null;
            NamespacedKey key = NamespacedKey.fromString(s);
            return key == null ? null : Registry.POTION.get(key);
        }

        @Override public boolean hasBasePotionType() { return getBasePotionType() != null; }

        private List<Object> effects(boolean create) {
            Map<String, Object> m = data(create);
            if (m == null) return null;
            if (m.get("custom_effects") instanceof List<?> l) {
                @SuppressWarnings("unchecked") List<Object> r = (List<Object>) l;
                return r;
            }
            if (!create) return null;
            List<Object> r = new ArrayList<>();
            m.put("custom_effects", r);
            return r;
        }

        private static Map<String, Object> encode(PotionEffect e) {
            Map<String, Object> m = new java.util.LinkedHashMap<>();
            m.put("id", e.getType().getKey().toString());
            m.put("amplifier", (byte) e.getAmplifier());
            m.put("duration", e.getDuration());
            m.put("ambient", (byte) (e.isAmbient() ? 1 : 0));
            m.put("show_particles", (byte) (e.hasParticles() ? 1 : 0));
            m.put("show_icon", (byte) (e.hasIcon() ? 1 : 0));
            return m;
        }

        private static PotionEffect decode(Map<String, Object> m) {
            NamespacedKey key = m.get("id") instanceof String s ? NamespacedKey.fromString(s) : null;
            PotionEffectType type = key == null ? null : PotionEffectType.getByKey(key);
            if (type == null) return null;
            int amp = m.get("amplifier") instanceof Number n ? n.intValue() : 0;
            int dur = m.get("duration") instanceof Number n ? n.intValue() : 0;
            return new PotionEffect(type, dur, amp, flag(m, "ambient"), !m.containsKey("show_particles") || flag(m, "show_particles"),
                    !m.containsKey("show_icon") || flag(m, "show_icon"));
        }

        @Override public boolean hasCustomEffects() { List<Object> l = effects(false); return l != null && !l.isEmpty(); }

        @Override
        public List<PotionEffect> getCustomEffects() {
            List<Object> l = effects(false);
            List<PotionEffect> out = new ArrayList<>();
            if (l != null) {
                for (Object o : l) {
                    PotionEffect e = o instanceof Map<?, ?> m ? decode(cast(m)) : null;
                    if (e != null) out.add(e);
                }
            }
            return java.util.Collections.unmodifiableList(out);
        }

        @Override
        public boolean addCustomEffect(PotionEffect effect, boolean overwrite) {
            Preconditions.checkArgument(effect != null, "PotionEffect cannot be null");
            List<Object> l = effects(true);
            for (int i = 0; i < l.size(); i++) {
                PotionEffect existing = l.get(i) instanceof Map<?, ?> m ? decode(cast(m)) : null;
                if (existing != null && existing.getType().equals(effect.getType())) {
                    if (!overwrite) return false;
                    if (existing.getAmplifier() == effect.getAmplifier() && existing.getDuration() == effect.getDuration()
                            && existing.isAmbient() == effect.isAmbient()) {
                        return false;
                    }
                    l.set(i, encode(effect));
                    return true;
                }
            }
            l.add(encode(effect));
            return true;
        }

        @Override
        public boolean removeCustomEffect(PotionEffectType type) {
            Preconditions.checkArgument(type != null, "PotionEffectType cannot be null");
            List<Object> l = effects(false);
            if (l == null) return false;
            boolean removed = l.removeIf(o -> o instanceof Map<?, ?> m && decode(cast(m)) instanceof PotionEffect e && e.getType().equals(type));
            if (l.isEmpty()) {
                data(false).remove("custom_effects");
                prune();
            }
            return removed;
        }

        @Override
        public boolean hasCustomEffect(PotionEffectType type) {
            Preconditions.checkArgument(type != null, "PotionEffectType cannot be null");
            return getCustomEffects().stream().anyMatch(e -> e.getType().equals(type));
        }

        @Override
        public boolean setMainEffect(PotionEffectType type) {
            Preconditions.checkArgument(type != null, "PotionEffectType cannot be null");
            List<Object> l = effects(false);
            if (l == null) return false;
            for (int i = 0; i < l.size(); i++) {
                PotionEffect e = l.get(i) instanceof Map<?, ?> m ? decode(cast(m)) : null;
                if (e != null && e.getType().equals(type)) {
                    Object first = l.get(0);
                    l.set(0, l.get(i));
                    l.set(i, first);
                    return true;
                }
            }
            return false;
        }

        @Override
        public boolean clearCustomEffects() {
            boolean had = hasCustomEffects();
            Map<String, Object> m = data(false);
            if (m != null) m.remove("custom_effects");
            prune();
            return had;
        }

        @Override public boolean hasColor() { Map<String, Object> m = data(false); return m != null && m.get("custom_color") instanceof Number; }

        @Override
        public Color getColor() {
            Map<String, Object> m = data(false);
            return m != null && m.get("custom_color") instanceof Number n ? Color.fromRGB(n.intValue() & 0xffffff) : null;
        }

        @Override
        public void setColor(Color color) {
            if (color == null) {
                Map<String, Object> m = data(false);
                if (m != null) m.remove("custom_color");
                prune();
            } else {
                data(true).put("custom_color", color.asRGB());
            }
        }

        @Override public boolean hasCustomName() { Map<String, Object> m = data(false); return m != null && m.get("custom_name") instanceof String; }

        @Override
        public String getCustomName() {
            Map<String, Object> m = data(false);
            return m != null && m.get("custom_name") instanceof String s ? s : null;
        }

        @Override
        public void setCustomName(String name) {
            if (name == null) {
                Map<String, Object> m = data(false);
                if (m != null) m.remove("custom_name");
                prune();
            } else {
                data(true).put("custom_name", name);
            }
        }

        @Override public boolean hasDurationScale() { return false; }
        @Override public float getDurationScale() { return 1f; }

        @Override
        public void setDurationScale(Float scale) {
            Preconditions.checkArgument(scale == null || scale >= 0f, "Duration scale cannot be negative: %s", scale);
        }

        @Override public Potion clone() { return new Potion(this); }
    }

    // ---- dyed leather ----

    static final class Leather extends McsItemMeta implements LeatherArmorMeta {
        static final String KEY = "minecraft:dyed_color";
        static final Color DEFAULT = Color.fromRGB(0xA06540);

        Leather() {}

        Leather(Leather o) { super(o); }

        @Override
        public Color getColor() {
            Object v = components.get(KEY);
            if (v instanceof Map<?, ?> m) v = m.get("rgb");
            return v instanceof Number n ? Color.fromRGB(n.intValue() & 0xffffff) : DEFAULT;
        }

        @Override
        public void setColor(Color color) {
            if (color == null) components.remove(KEY);
            else components.put(KEY, color.asRGB());
        }

        @Override public Leather clone() { return new Leather(this); }
    }

    /** Dyed leather helmets, chestplates, leggings and boots: the colour and the trim ({@code CraftMetaColorableArmor}). */
    static final class ColorableArmor extends McsItemMeta implements org.bukkit.inventory.meta.ColorableArmorMeta {
        ColorableArmor() {}

        ColorableArmor(ColorableArmor o) { super(o); }

        @Override
        public Color getColor() {
            Object v = components.get(Leather.KEY);
            if (v instanceof Map<?, ?> m) v = m.get("rgb");
            return v instanceof Number n ? Color.fromRGB(n.intValue() & 0xffffff) : Leather.DEFAULT;
        }

        @Override
        public void setColor(Color color) {
            if (color == null) components.remove(Leather.KEY);
            else components.put(Leather.KEY, color.asRGB());
        }

        @Override public boolean hasTrim() { return ArmorTrims.has(components); }
        @Override public org.bukkit.inventory.meta.trim.ArmorTrim getTrim() { return ArmorTrims.get(components); }
        @Override public void setTrim(org.bukkit.inventory.meta.trim.ArmorTrim trim) { ArmorTrims.set(components, trim); }

        @Override public ColorableArmor clone() { return new ColorableArmor(this); }
    }

    // ---- armor trims ----

    /** The {@code minecraft:trim} component: {@code {material, pattern}} as registry keys. */
    static final class ArmorTrims {
        static final String KEY = "minecraft:trim";

        private ArmorTrims() {}

        static boolean has(Map<String, Object> components) {
            return components.get(KEY) instanceof Map<?, ?> m && m.get("material") instanceof String && m.get("pattern") instanceof String;
        }

        static org.bukkit.inventory.meta.trim.ArmorTrim get(Map<String, Object> components) {
            if (!has(components)) return null;
            Map<String, Object> m = cast(components.get(KEY));
            org.bukkit.inventory.meta.trim.TrimMaterial material = Registry.TRIM_MATERIAL.get(NamespacedKey.fromString((String) m.get("material")));
            org.bukkit.inventory.meta.trim.TrimPattern pattern = Registry.TRIM_PATTERN.get(NamespacedKey.fromString((String) m.get("pattern")));
            return material == null || pattern == null ? null : new org.bukkit.inventory.meta.trim.ArmorTrim(material, pattern);
        }

        static void set(Map<String, Object> components, org.bukkit.inventory.meta.trim.ArmorTrim trim) {
            if (trim == null) {
                components.remove(KEY);
                return;
            }
            Map<String, Object> m = new java.util.LinkedHashMap<>();
            m.put("material", trim.getMaterial().getKey().toString());
            m.put("pattern", trim.getPattern().getKey().toString());
            components.put(KEY, m);
        }
    }

    /** Helmets, chestplates, leggings and boots (leather ones are {@link Leather}): the trim. */
    static final class Armor extends McsItemMeta implements ArmorMeta {
        Armor() {}

        Armor(Armor o) { super(o); }

        @Override public boolean hasTrim() { return ArmorTrims.has(components); }
        @Override public org.bukkit.inventory.meta.trim.ArmorTrim getTrim() { return ArmorTrims.get(components); }
        @Override public void setTrim(org.bukkit.inventory.meta.trim.ArmorTrim trim) { ArmorTrims.set(components, trim); }

        @Override public Armor clone() { return new Armor(this); }
    }

    // ---- banners ----

    /** The patterns of a banner item: {@code minecraft:banner_patterns}, a list of {@code {pattern, color}}. */
    static class Banner extends McsItemMeta implements BannerMeta {
        static final String KEY = "minecraft:banner_patterns";

        Banner() {}

        Banner(Banner o) { super(o); }

        private List<Object> raw() {
            return components.get(KEY) instanceof List<?> l ? new ArrayList<>(l) : new ArrayList<>();
        }

        private void store(List<Object> list) {
            if (list.isEmpty()) components.remove(KEY);
            else components.put(KEY, list);
        }

        private static Map<String, Object> encode(org.bukkit.block.banner.Pattern p) {
            Preconditions.checkArgument(p != null, "Pattern cannot be null");
            Map<String, Object> m = new java.util.LinkedHashMap<>();
            m.put("pattern", p.getPattern().getKey().toString());
            m.put("color", p.getColor().name().toLowerCase(java.util.Locale.ROOT));
            return m;
        }

        private static org.bukkit.block.banner.Pattern decode(Object o) {
            Map<String, Object> m = cast(o);
            org.bukkit.block.banner.PatternType type = Registry.BANNER_PATTERN.get(NamespacedKey.fromString((String) m.get("pattern")));
            org.bukkit.DyeColor color = org.bukkit.DyeColor.valueOf(((String) m.get("color")).toUpperCase(java.util.Locale.ROOT));
            return new org.bukkit.block.banner.Pattern(color, type);
        }

        @Override
        public List<org.bukkit.block.banner.Pattern> getPatterns() {
            List<org.bukkit.block.banner.Pattern> out = new ArrayList<>();
            for (Object o : raw()) {
                try {
                    out.add(decode(o));
                } catch (RuntimeException e) {
                    // a pattern of a data pack this server does not know: skipped
                }
            }
            return out;
        }

        @Override
        public void setPatterns(List<org.bukkit.block.banner.Pattern> patterns) {
            Preconditions.checkArgument(patterns != null, "Patterns cannot be null");
            List<Object> list = new ArrayList<>();
            for (org.bukkit.block.banner.Pattern p : patterns) list.add(encode(p));
            store(list);
        }

        @Override
        public void addPattern(org.bukkit.block.banner.Pattern pattern) {
            List<Object> list = raw();
            list.add(encode(pattern));
            store(list);
        }

        @Override
        public org.bukkit.block.banner.Pattern getPattern(int i) {
            return decode(raw().get(i));
        }

        @Override
        public org.bukkit.block.banner.Pattern removePattern(int i) {
            List<Object> list = raw();
            Object removed = list.remove(i);
            store(list);
            return decode(removed);
        }

        @Override
        public void setPattern(int i, org.bukkit.block.banner.Pattern pattern) {
            List<Object> list = raw();
            list.set(i, encode(pattern));
            store(list);
        }

        @Override public int numberOfPatterns() { return raw().size(); }

        @Override public Banner clone() { return new Banner(this); }
    }

    static final class Shield extends Banner implements org.bukkit.inventory.meta.ShieldMeta {
        private static final String BASE = "minecraft:base_color";

        Shield() {}
        Shield(Shield source) { super(source); }
        @Override public Shield clone() { return new Shield(this); }

        @Override public DyeColor getBaseColor() {
            return named(components.get(BASE), DyeColor.values(), numberOfPatterns() > 0 ? DyeColor.WHITE : null);
        }

        @Override public void setBaseColor(DyeColor color) {
            // ShieldMeta: clearing the base never clears the design.
            if (color == null && numberOfPatterns() > 0) color = DyeColor.WHITE;
            if (color == null) components.remove(BASE);
            else components.put(BASE, color.name().toLowerCase(java.util.Locale.ROOT));
        }
    }

    // ---- maps ----

    static final class MapItem extends McsItemMeta implements MapMeta {
        private static final String ID = "minecraft:map_id";
        private static final String COLOR = "minecraft:map_color";
        private static final String POST = "minecraft:map_post_processing";
        private static final String NAME = "minecraft:item_name";

        MapItem() {}

        MapItem(MapItem o) { super(o); }

        @Override public boolean hasMapId() { return components.get(ID) instanceof Number; }
        @Override public int getMapId() {
            Preconditions.checkState(hasMapId(), "No map ID; check hasMapId() first");
            return ((Number) components.get(ID)).intValue();
        }

        @Override public void setMapId(int id) { components.put(ID, id); }

        @Override public boolean hasMapView() { return hasMapId(); }
        @Override public MapView getMapView() { return hasMapId() ? Bukkit.getMap(getMapId()) : null; }

        @Override
        public void setMapView(MapView map) {
            if (map == null) components.remove(ID);
            else setMapId(map.getId());
        }

        @Override public boolean isScaling() { return components.get(POST) instanceof Number n && n.intValue() == 1; }

        @Override
        public void setScaling(boolean scaling) {
            if (scaling) components.put(POST, 1);
            else if (isScaling()) components.remove(POST);
        }

        @Override public boolean hasLocationName() { return components.get(NAME) instanceof String; }
        @Override public String getLocationName() { return components.get(NAME) instanceof String s ? s : null; }

        @Override
        public void setLocationName(String name) {
            if (name == null) components.remove(NAME);
            else components.put(NAME, name);
        }

        @Override public boolean hasColor() { return components.get(COLOR) instanceof Number; }

        @Override
        public Color getColor() {
            return components.get(COLOR) instanceof Number n ? Color.fromRGB(n.intValue() & 0xffffff) : null;
        }

        @Override
        public void setColor(Color color) {
            if (color == null) components.remove(COLOR);
            else components.put(COLOR, color.asRGB());
        }

        @Override public MapItem clone() { return new MapItem(this); }
    }

    static final class StoredBook extends McsItemMeta implements EnchantmentStorageMeta {
        private static final String KEY = "minecraft:stored_enchantments";

        StoredBook() {}
        StoredBook(StoredBook other) { super(other); }

        @Override public boolean hasStoredEnchants() { return !getStoredEnchants().isEmpty(); }
        @Override public boolean hasStoredEnchant(Enchantment e) { return getStoredEnchantLevel(e) != 0; }
        @Override public int getStoredEnchantLevel(Enchantment e) { return getStoredEnchants().getOrDefault(e, 0); }

        @Override public Map<Enchantment, Integer> getStoredEnchants() {
            Map<String, Object> values = compound(components, KEY);
            if (values == null) return Map.of();
            Map<Enchantment, Integer> out = new java.util.LinkedHashMap<>();
            values.forEach((key, value) -> {
                NamespacedKey name = NamespacedKey.fromString(key);
                Enchantment e = name == null ? null : Registry.ENCHANTMENT.get(name);
                if (e != null && value instanceof Number n) out.put(e, n.intValue());
            });
            return java.util.Collections.unmodifiableMap(out);
        }

        @Override public boolean addStoredEnchant(Enchantment e, int level, boolean ignore) {
            Preconditions.checkArgument(e instanceof McsEnchantment, "Unknown enchantment");
            if (!ignore && (level < e.getStartLevel() || level > e.getMaxLevel())) return false;
            if (level < 1 || level > 255 || level == getStoredEnchantLevel(e)) return false;
            Map<String, Object> values = compound(components, KEY);
            if (values == null) {
                values = new java.util.LinkedHashMap<>();
                components.put(KEY, values);
            }
            values.remove(e.getKey().getKey());
            values.put(e.getKey().toString(), level);
            return true;
        }

        @Override public boolean removeStoredEnchant(Enchantment e) {
            Preconditions.checkArgument(e != null, "Null enchantment");
            Map<String, Object> values = compound(components, KEY);
            if (values == null) return false;
            boolean removed = values.remove(e.getKey().toString()) != null;
            removed |= values.remove(e.getKey().getKey()) != null;
            if (values.isEmpty()) components.remove(KEY);
            return removed;
        }

        @Override public boolean hasConflictingStoredEnchant(Enchantment e) {
            return getStoredEnchants().keySet().stream().anyMatch(existing -> existing.conflictsWith(e));
        }
        @Override public StoredBook clone() { return new StoredBook(this); }
    }

    static final class Knowledge extends McsItemMeta implements KnowledgeBookMeta {
        private static final String KEY = "minecraft:recipes";
        Knowledge() {}
        Knowledge(Knowledge other) { super(other); }

        @Override public boolean hasRecipes() { return !getRecipes().isEmpty(); }

        @Override public List<NamespacedKey> getRecipes() {
            if (!(components.get(KEY) instanceof List<?> values)) return List.of();
            return values.stream().filter(String.class::isInstance)
                    .map(v -> NamespacedKey.fromString((String) v)).filter(java.util.Objects::nonNull).toList();
        }

        @Override public void setRecipes(List<NamespacedKey> recipes) {
            if (recipes == null || recipes.isEmpty()) components.remove(KEY);
            else components.put(KEY, recipes.stream().map(NamespacedKey::toString).toList());
        }

        @Override public void addRecipe(NamespacedKey... recipes) {
            List<NamespacedKey> all = new ArrayList<>(getRecipes());
            all.addAll(List.of(recipes));
            setRecipes(all);
        }

        @Override public Knowledge clone() { return new Knowledge(this); }
    }

    static final class Instrument extends McsItemMeta implements MusicInstrumentMeta {
        private static final String KEY = "minecraft:instrument";
        Instrument() {}
        Instrument(Instrument other) { super(other); }

        @Override public MusicInstrument getInstrument() {
            if (!(components.get(KEY) instanceof String name)) return null;
            NamespacedKey key = NamespacedKey.fromString(name);
            return key == null ? null : Registry.INSTRUMENT.get(key);
        }

        @Override public void setInstrument(MusicInstrument instrument) {
            if (instrument == null) components.remove(KEY);
            else components.put(KEY, instrument.getKeyOrThrow().toString());
        }

        @Override public Instrument clone() { return new Instrument(this); }
    }

    // Unlike potion contents, the vanilla stew entry consists of id and duration only.
    static final class Stew extends McsItemMeta implements SuspiciousStewMeta {
        private static final String KEY = "minecraft:suspicious_stew_effects";
        Stew() {}
        Stew(Stew other) { super(other); }

        private List<?> entries() {
            return components.get(KEY) instanceof List<?> list ? list : List.of();
        }

        private static PotionEffect decode(Object entry) {
            if (!(entry instanceof Map<?, ?> data) || !(data.get("id") instanceof String id)) return null;
            NamespacedKey key = NamespacedKey.fromString(id);
            PotionEffectType type = key == null ? null : PotionEffectType.getByKey(key);
            int ticks = data.get("duration") instanceof Number n ? n.intValue() : 160;
            return type == null ? null : new PotionEffect(type, ticks, 0);
        }

        @Override public List<PotionEffect> getCustomEffects() {
            return entries().stream().map(Stew::decode).filter(java.util.Objects::nonNull).toList();
        }

        @Override public boolean hasCustomEffects() { return !getCustomEffects().isEmpty(); }
        @Override public boolean hasCustomEffect(PotionEffectType type) {
            Preconditions.checkArgument(type != null, "PotionEffectType cannot be null");
            return getCustomEffects().stream().anyMatch(e -> e.getType().equals(type));
        }

        @Override public boolean addCustomEffect(PotionEffect effect, boolean overwrite) {
            Preconditions.checkArgument(effect != null, "PotionEffect cannot be null");
            List<Object> list = new ArrayList<>(entries());
            Map<String, Object> entry = new java.util.LinkedHashMap<>();
            entry.put("id", effect.getType().getKey().toString());
            entry.put("duration", effect.getDuration());
            for (int i = 0; i < list.size(); i++) {
                PotionEffect existing = decode(list.get(i));
                if (existing == null || !existing.getType().equals(effect.getType())) continue;
                if (!overwrite || existing.getDuration() == effect.getDuration()) return false;
                list.set(i, entry);
                components.put(KEY, list);
                return true;
            }
            list.add(entry);
            components.put(KEY, list);
            return true;
        }

        @Override public boolean removeCustomEffect(PotionEffectType type) {
            Preconditions.checkArgument(type != null, "PotionEffectType cannot be null");
            List<Object> list = new ArrayList<>(entries());
            if (!list.removeIf(o -> {
                PotionEffect e = decode(o);
                return e != null && e.getType().equals(type);
            })) return false;
            if (list.isEmpty()) components.remove(KEY);
            else components.put(KEY, list);
            return true;
        }

        @Override public boolean clearCustomEffects() {
            boolean changed = !entries().isEmpty();
            components.remove(KEY);
            return changed;
        }

        @Override public Stew clone() { return new Stew(this); }
    }

    static final class Ominous extends McsItemMeta implements OminousBottleMeta {
        private static final String KEY = "minecraft:ominous_bottle_amplifier";
        Ominous() {}
        Ominous(Ominous other) { super(other); }

        @Override public boolean hasAmplifier() { return components.get(KEY) instanceof Number; }
        @Override public int getAmplifier() {
            Preconditions.checkState(hasAmplifier(), "Check hasAmplifier() first");
            return ((Number) components.get(KEY)).intValue();
        }
        @Override public void setAmplifier(int amplifier) {
            Preconditions.checkArgument(amplifier >= 0 && amplifier <= 4, "Amplifier outside 0..4");
            components.put(KEY, amplifier);
        }
        @Override public Ominous clone() { return new Ominous(this); }
    }

    // ---- lodestone compasses ----

    static final class Compass extends McsItemMeta implements CompassMeta {
        private static final String KEY = "minecraft:lodestone_tracker";

        Compass() {}
        Compass(Compass o) { super(o); }

        private Map<String, Object> tracker() { return compound(components, KEY); }

        private Map<String, Object> target() {
            Map<String, Object> tracker = tracker();
            if (tracker == null) return null;
            Map<String, Object> value = compound(tracker, "target");
            return value != null && value.get("dimension") instanceof String
                    && value.get("pos") instanceof int[] p && p.length == 3 ? value : null;
        }

        private Map<String, Object> editTracker() {
            Map<String, Object> tracker = tracker();
            if (tracker == null) {
                tracker = new java.util.LinkedHashMap<>();
                components.put(KEY, tracker);
            }
            return tracker;
        }

        @Override public boolean hasLodestone() { return target() != null; }

        @Override public Location getLodestone() {
            Map<String, Object> t = target();
            if (t == null) return null;
            int[] p = (int[]) t.get("pos");
            World world = null;
            for (World w : Bukkit.getWorlds()) {
                if (w.getKey().toString().equals(t.get("dimension"))) {
                    world = w;
                    break;
                }
            }
            return new Location(world, p[0], p[1], p[2]);
        }

        @Override public void setLodestone(Location location) {
            if (location == null) {
                if (tracker() != null) tracker().remove("target");
                return;
            }
            World world = location.getWorld();
            Preconditions.checkArgument(world != null, "Lodestone location requires a world");
            Map<String, Object> target = new java.util.LinkedHashMap<>();
            target.put("dimension", world.getKey().toString());
            target.put("pos", new int[] { location.getBlockX(), location.getBlockY(), location.getBlockZ() });
            editTracker().put("target", target);
        }

        @Override public boolean isLodestoneTracked() {
            Map<String, Object> t = tracker();
            return t != null && (!t.containsKey("tracked") || flag(t, "tracked"));
        }

        @Override public void setLodestoneTracked(boolean tracked) {
            if (tracked) editTracker().remove("tracked"); // default in the disk codec
            else editTracker().put("tracked", (byte) 0);
        }

        @Override public Compass clone() { return new Compass(this); }
    }

    // ---- player heads ----

    static final class Skull extends McsItemMeta implements SkullMeta {
        static final String KEY = "minecraft:profile";
        static final String SOUND = "minecraft:note_block_sound";

        Skull() {}

        Skull(Skull o) { super(o); }

        private Map<String, Object> profile() { return compound(components, KEY); }

        private static UUID uuid(Object o) {
            if (o instanceof int[] u && u.length == 4) {
                return new UUID((long) u[0] << 32 | u[1] & 0xffffffffL, (long) u[2] << 32 | u[3] & 0xffffffffL);
            }
            return null;
        }

        private static int[] ints(UUID id) {
            long m = id.getMostSignificantBits();
            long l = id.getLeastSignificantBits();
            return new int[] {(int) (m >> 32), (int) m, (int) (l >> 32), (int) l};
        }

        @Override public String getOwner() { Map<String, Object> p = profile(); return p != null && p.get("name") instanceof String s ? s : null; }
        @Override public boolean hasOwner() { return profile() != null; }

        @Override
        public boolean setOwner(String name) {
            if (name != null && name.length() > 16) return false;
            if (name == null) {
                components.remove(KEY);
            } else {
                Map<String, Object> p = new java.util.LinkedHashMap<>();
                p.put("name", name);
                components.put(KEY, p);
            }
            return true;
        }

        @Override
        public OfflinePlayer getOwningPlayer() {
            Map<String, Object> p = profile();
            if (p == null) return null;
            UUID id = uuid(p.get("id"));
            if (id != null) return Bukkit.getOfflinePlayer(id);
            return p.get("name") instanceof String s ? Bukkit.getOfflinePlayer(s) : null;
        }

        @Override
        public boolean setOwningPlayer(OfflinePlayer owner) {
            if (owner == null) {
                components.remove(KEY);
                return true;
            }
            Map<String, Object> p = new java.util.LinkedHashMap<>();
            if (owner.getName() != null) p.put("name", owner.getName());
            p.put("id", ints(owner.getUniqueId()));
            components.put(KEY, p);
            return true;
        }

        @Override
        public PlayerProfile getOwnerProfile() {
            Map<String, Object> p = profile();
            if (p == null) return null;
            McsProfile out = new McsProfile(uuid(p.get("id")), p.get("name") instanceof String s ? s : null);
            if (p.get("properties") instanceof List<?> props) {
                for (Object o : props) {
                    if (o instanceof Map<?, ?> prop && "textures".equals(prop.get("name")) && prop.get("value") instanceof String v) {
                        out.readTexturesProperty(v);
                    }
                }
            }
            return out;
        }

        @Override
        public void setOwnerProfile(PlayerProfile profile) {
            if (profile == null) {
                components.remove(KEY);
                return;
            }
            Map<String, Object> p = new java.util.LinkedHashMap<>();
            if (profile.getName() != null) p.put("name", profile.getName());
            if (profile.getUniqueId() != null) p.put("id", ints(profile.getUniqueId()));
            String textures = profile instanceof McsProfile mine ? mine.texturesProperty() : McsProfile.texturesProperty(profile.getTextures());
            if (textures != null) {
                Map<String, Object> prop = new java.util.LinkedHashMap<>();
                prop.put("name", "textures");
                prop.put("value", textures);
                List<Object> props = new ArrayList<>();
                props.add(prop);
                p.put("properties", props);
            }
            components.put(KEY, p);
        }

        @Override
        public void setNoteBlockSound(NamespacedKey key) {
            if (key == null) components.remove(SOUND);
            else components.put(SOUND, key.toString());
        }

        @Override
        public NamespacedKey getNoteBlockSound() {
            return components.get(SOUND) instanceof String s ? NamespacedKey.fromString(s) : null;
        }

        @Override public Skull clone() { return new Skull(this); }
    }
}
