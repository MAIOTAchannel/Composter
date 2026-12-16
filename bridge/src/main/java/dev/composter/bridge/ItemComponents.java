package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Objects;
import java.util.function.Function;

import org.bukkit.Bukkit;
import org.bukkit.JukeboxSong;
import org.bukkit.Keyed;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.Sound;
import org.bukkit.Tag;
import org.bukkit.configuration.serialization.ConfigurationSerializable;
import org.bukkit.damage.DamageType;
import org.bukkit.entity.EntityType;
import org.bukkit.inventory.EquipmentSlot;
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
import org.bukkit.inventory.meta.components.consumable.effects.ConsumableApplyEffects;
import org.bukkit.inventory.meta.components.consumable.effects.ConsumableClearEffects;
import org.bukkit.inventory.meta.components.consumable.effects.ConsumableEffect;
import org.bukkit.inventory.meta.components.consumable.effects.ConsumablePlaySound;
import org.bukkit.inventory.meta.components.consumable.effects.ConsumableRemoveEffect;
import org.bukkit.inventory.meta.components.consumable.effects.ConsumableTeleportRandomly;
import org.bukkit.potion.PotionEffect;
import org.bukkit.potion.PotionEffectType;

/**
 * The item components of {@code ItemMeta} (food, tool, equippable, consumable ...) as NBT-backed objects. Every
 * component object owns a map in the vanilla NBT form of its component (field names, defaults and value types of the
 * vanilla codec; a field equal to its codec default is left out as the codec does), so what
 * {@link McsItemMeta} stores round-trips to the core as an opaque preserved component. The objects handed out are
 * copies: changes apply to the meta only after {@code setX(component)}, as in CraftBukkit.
 */
final class ItemComponents {
    private ItemComponents() {}

    static final String SOUND_EAT = "minecraft:entity.generic.eat";
    static final String SOUND_EQUIP = "minecraft:item.armor.equip_generic";
    static final String SOUND_SHEARS = "minecraft:item.shears.snip";

    // ---- NBT field helpers ----

    static float f(Map<String, Object> m, String k, float def) {
        return m.get(k) instanceof Number n ? n.floatValue() : def;
    }

    static int i(Map<String, Object> m, String k, int def) {
        return m.get(k) instanceof Number n ? n.intValue() : def;
    }

    static boolean b(Map<String, Object> m, String k, boolean def) {
        return m.get(k) instanceof Number n ? n.intValue() != 0 : def;
    }

    static void putF(Map<String, Object> m, String k, float v, float def) {
        if (Float.compare(v, def) == 0) m.remove(k);
        else m.put(k, v);
    }

    static void putI(Map<String, Object> m, String k, int v, int def) {
        if (v == def) m.remove(k);
        else m.put(k, v);
    }

    static void putB(Map<String, Object> m, String k, boolean v, boolean def) {
        if (v == def) m.remove(k);
        else m.put(k, (byte) (v ? 1 : 0));
    }

    @SuppressWarnings("unchecked")
    static Map<String, Object> cast(Object m) {
        return (Map<String, Object>) m;
    }

    @SuppressWarnings("unchecked")
    static List<Object> list(Map<String, Object> m, String k) {
        if (m.get(k) instanceof List<?> l) return (List<Object>) l;
        List<Object> out = new ArrayList<>();
        m.put(k, out);
        return out;
    }

    static NamespacedKey key(Object v) {
        return v instanceof String s ? NamespacedKey.fromString(s) : null;
    }

    static Float posFloat(float v, String what) {
        if (!(v > 0) || Float.isInfinite(v)) throw new IllegalArgumentException(what + " must be positive: " + v);
        return v;
    }

    static float range(float v, float lo, float hi, String what) {
        if (Float.isNaN(v) || v < lo || v > hi) throw new IllegalArgumentException(what + " must be between " + lo + " and " + hi + ": " + v);
        return v;
    }

    static int nonNegative(int v, String what) {
        if (v < 0) throw new IllegalArgumentException(what + " must not be negative: " + v);
        return v;
    }

    // ---- sounds ----

    /** A sound event field: a resource location, or an inline {@code {sound_id, range}} compound. */
    static Sound sound(Object v) {
        if (v instanceof Map<?, ?> m) v = m.get("sound_id");
        NamespacedKey k = key(v);
        return k == null ? null : Registry.SOUNDS.get(k);
    }

    static String soundKey(Sound s) {
        return Objects.requireNonNull(s, "sound").getKey().toString();
    }

    static Sound sound(Map<String, Object> m, String k, String def) {
        Sound s = sound(m.get(k));
        return s != null || def == null ? s : sound(def);
    }

    /** Stores an optional sound (null clears). */
    static void putSound(Map<String, Object> m, String k, Sound s) {
        if (s == null) m.remove(k);
        else m.put(k, soundKey(s));
    }

    /** Stores a sound that has a codec default (the default is left out). */
    static void putSound(Map<String, Object> m, String k, Sound s, String def) {
        if (s == null || soundKey(s).equals(def)) m.remove(k);
        else m.put(k, soundKey(s));
    }

    // ---- holder sets: a tag ("#ns:name") or a list/single id ----

    static boolean isTag(Object v) {
        return v instanceof String s && s.startsWith("#");
    }

    static NamespacedKey tagKey(Object v) {
        return isTag(v) ? NamespacedKey.fromString(((String) v).substring(1)) : null;
    }

    static String encodeTag(Tag<?> t) {
        return "#" + Objects.requireNonNull(t, "tag").getKey();
    }

    /** A direct holder set: a bare id for one element, a list otherwise (vanilla's compact list codec). */
    static Object encodeKeys(Collection<? extends Keyed> values) {
        List<Object> ids = new ArrayList<>();
        for (Keyed k : Objects.requireNonNull(values, "values")) ids.add(Objects.requireNonNull(k, "value").getKey().toString());
        return ids.size() == 1 ? ids.get(0) : ids;
    }

    static <T> List<T> resolve(Object v, Function<NamespacedKey, T> lookup) {
        List<T> out = new ArrayList<>();
        if (v == null || isTag(v)) return out;
        List<?> raw = v instanceof List<?> l ? l : List.of(v);
        for (Object o : raw) {
            NamespacedKey k = key(o);
            T t = k == null ? null : lookup.apply(k);
            if (t != null) out.add(t);
        }
        return out;
    }

    static Material material(NamespacedKey k) {
        return Material.matchMaterial(k.toString());
    }

    static EntityType entityType(NamespacedKey k) {
        for (EntityType e : EntityType.values()) {
            try {
                if (e != EntityType.UNKNOWN && k.equals(e.getKey())) return e;
            } catch (RuntimeException ignored) {
                // an entity type without a key
            }
        }
        return null;
    }

    static DamageType damageType(NamespacedKey k) {
        return Registry.DAMAGE_TYPE.get(k);
    }

    static Tag<Material> materialTag(NamespacedKey k) {
        Tag<Material> t = Bukkit.getTag(Tag.REGISTRY_BLOCKS, k, Material.class);
        return t != null ? t : new McsTag<>(k, new LinkedHashSet<>());
    }

    // ---- the component base ----

    /** A component: its vanilla NBT form. */
    abstract static class Base implements ConfigurationSerializable {
        final Map<String, Object> m;

        Base(Map<String, Object> m) {
            this.m = m;
        }

        @Override
        public Map<String, Object> serialize() {
            return Nbt.copyMap(m);
        }

        @Override
        public boolean equals(Object o) {
            return o != null && o.getClass() == getClass() && Nbt.same(m, ((Base) o).m);
        }

        @Override
        public int hashCode() {
            return Objects.hash(getClass(), m.keySet());
        }

        @Override
        public String toString() {
            return getClass().getSimpleName() + m;
        }
    }

    // ---- food ----

    static final class Food extends Base implements FoodComponent {
        Food(Map<String, Object> m) {
            super(m);
            m.putIfAbsent("nutrition", 0);
            m.putIfAbsent("saturation", 0f);
        }

        @Override public int getNutrition() { return i(m, "nutrition", 0); }

        @Override
        public void setNutrition(int n) {
            m.put("nutrition", nonNegative(n, "nutrition"));
        }

        @Override public float getSaturation() { return f(m, "saturation", 0); }
        @Override public void setSaturation(float s) { m.put("saturation", s); }
        @Override public boolean canAlwaysEat() { return b(m, "can_always_eat", false); }
        @Override public void setCanAlwaysEat(boolean v) { putB(m, "can_always_eat", v, false); }
    }

    // ---- use cooldown ----

    static final class UseCooldown extends Base implements UseCooldownComponent {
        UseCooldown(Map<String, Object> m) {
            super(m);
            m.putIfAbsent("seconds", 1f);
        }

        @Override public float getCooldownSeconds() { return f(m, "seconds", 1); }
        @Override public void setCooldownSeconds(float s) { m.put("seconds", posFloat(s, "cooldown seconds")); }
        @Override public NamespacedKey getCooldownGroup() { return key(m.get("cooldown_group")); }

        @Override
        public void setCooldownGroup(NamespacedKey k) {
            if (k == null) m.remove("cooldown_group");
            else m.put("cooldown_group", k.toString());
        }
    }

    // ---- tool ----

    static final class Tool extends Base implements ToolComponent {
        Tool(Map<String, Object> m) {
            super(m);
            if (!(m.get("rules") instanceof List)) m.put("rules", new ArrayList<Object>());
        }

        @Override public float getDefaultMiningSpeed() { return f(m, "default_mining_speed", 1); }
        @Override public void setDefaultMiningSpeed(float s) { putF(m, "default_mining_speed", s, 1f); }
        @Override public int getDamagePerBlock() { return i(m, "damage_per_block", 1); }
        @Override public void setDamagePerBlock(int d) { putI(m, "damage_per_block", nonNegative(d, "damage per block"), 1); }
        @Override public boolean canDestroyBlocksInCreative() { return b(m, "can_destroy_blocks_in_creative", true); }
        @Override public void setCanDestroyBlocksInCreative(boolean v) { putB(m, "can_destroy_blocks_in_creative", v, true); }

        @Override
        public List<ToolRule> getRules() {
            List<ToolRule> out = new ArrayList<>();
            for (Object o : list(m, "rules")) out.add(new Rule(cast(o)));
            return out;
        }

        @Override
        public void setRules(List<ToolRule> rules) {
            List<Object> l = new ArrayList<>();
            for (ToolRule r : Objects.requireNonNull(rules, "rules")) l.add(Rule.copyOf(r));
            m.put("rules", l);
        }

        private ToolRule add(Object blocks, Float speed, Boolean correct) {
            Map<String, Object> r = new LinkedHashMap<>();
            r.put("blocks", blocks);
            Rule rule = new Rule(r);
            rule.setSpeed(speed);
            rule.setCorrectForDrops(correct);
            list(m, "rules").add(r);
            return rule;
        }

        @Override public ToolRule addRule(Material material, Float speed, Boolean correct) { return add(encodeKeys(List.of(material)), speed, correct); }
        @Override public ToolRule addRule(Collection<Material> materials, Float speed, Boolean correct) { return add(encodeKeys(materials), speed, correct); }
        @Override public ToolRule addRule(Tag<Material> tag, Float speed, Boolean correct) { return add(encodeTag(tag), speed, correct); }

        @Override
        public boolean removeRule(ToolRule rule) {
            Map<String, Object> target = Rule.copyOf(rule);
            List<Object> l = list(m, "rules");
            for (int n = 0; n < l.size(); n++) {
                if (Nbt.same(l.get(n), target)) {
                    l.remove(n);
                    return true;
                }
            }
            return false;
        }
    }

    static final class Rule extends Base implements ToolComponent.ToolRule {
        Rule(Map<String, Object> m) {
            super(m);
            m.putIfAbsent("blocks", new ArrayList<Object>());
        }

        static Map<String, Object> copyOf(ToolComponent.ToolRule r) {
            if (r instanceof Rule rule) return Nbt.copyMap(rule.m);
            Rule out = new Rule(new LinkedHashMap<>());
            out.setBlocks(r.getBlocks());
            out.setSpeed(r.getSpeed());
            out.setCorrectForDrops(r.isCorrectForDrops());
            return out.m;
        }

        @Override
        public Collection<Material> getBlocks() {
            if (isTag(m.get("blocks"))) return new ArrayList<>(materialTag(tagKey(m.get("blocks"))).getValues());
            return resolve(m.get("blocks"), ItemComponents::material);
        }

        @Override public void setBlocks(Material material) { m.put("blocks", encodeKeys(List.of(material))); }
        @Override public void setBlocks(Collection<Material> materials) { m.put("blocks", encodeKeys(materials)); }
        @Override public void setBlocks(Tag<Material> tag) { m.put("blocks", encodeTag(tag)); }
        @Override public Float getSpeed() { return m.get("speed") instanceof Number n ? n.floatValue() : null; }

        @Override
        public void setSpeed(Float speed) {
            if (speed == null) m.remove("speed");
            else m.put("speed", posFloat(speed, "speed"));
        }

        @Override public Boolean isCorrectForDrops() { return m.get("correct_for_drops") instanceof Number n ? n.intValue() != 0 : null; }

        @Override
        public void setCorrectForDrops(Boolean v) {
            if (v == null) m.remove("correct_for_drops");
            else m.put("correct_for_drops", (byte) (v ? 1 : 0));
        }
    }

    // ---- equippable ----

    static String slotName(EquipmentSlot slot) {
        return switch (Objects.requireNonNull(slot, "slot")) {
            case HAND -> "mainhand";
            case OFF_HAND -> "offhand";
            case FEET -> "feet";
            case LEGS -> "legs";
            case CHEST -> "chest";
            case HEAD -> "head";
            case BODY -> "body";
            case SADDLE -> "saddle";
        };
    }

    static EquipmentSlot slot(Object v) {
        if (v instanceof String s) {
            for (EquipmentSlot e : EquipmentSlot.values()) {
                if (slotName(e).equals(s)) return e;
            }
        }
        return EquipmentSlot.HEAD;
    }

    static final class Equippable extends Base implements EquippableComponent {
        Equippable(Map<String, Object> m) {
            super(m);
            m.putIfAbsent("slot", "head");
        }

        @Override public EquipmentSlot getSlot() { return slot(m.get("slot")); }
        @Override public void setSlot(EquipmentSlot slot) { m.put("slot", slotName(slot)); }
        @Override public Sound getEquipSound() { return sound(m, "equip_sound", SOUND_EQUIP); }
        @Override public void setEquipSound(Sound s) { putSound(m, "equip_sound", s, SOUND_EQUIP); }
        @Override public NamespacedKey getModel() { return key(m.get("asset_id")); }

        @Override
        public void setModel(NamespacedKey k) {
            if (k == null) m.remove("asset_id");
            else m.put("asset_id", k.toString());
        }

        @Override public NamespacedKey getCameraOverlay() { return key(m.get("camera_overlay")); }

        @Override
        public void setCameraOverlay(NamespacedKey k) {
            if (k == null) m.remove("camera_overlay");
            else m.put("camera_overlay", k.toString());
        }

        @Override
        public Collection<EntityType> getAllowedEntities() {
            Object v = m.get("allowed_entities");
            return v == null ? null : resolve(v, ItemComponents::entityType);
        }

        @Override public void setAllowedEntities(EntityType type) { m.put("allowed_entities", encodeKeys(List.of(type))); }

        @Override
        public void setAllowedEntities(Collection<EntityType> types) {
            if (types == null) m.remove("allowed_entities");
            else m.put("allowed_entities", encodeKeys(types));
        }

        @Override
        public void setAllowedEntities(Tag<EntityType> tag) {
            if (tag == null) m.remove("allowed_entities");
            else m.put("allowed_entities", encodeTag(tag));
        }

        @Override public boolean isDispensable() { return b(m, "dispensable", true); }
        @Override public void setDispensable(boolean v) { putB(m, "dispensable", v, true); }
        @Override public boolean isSwappable() { return b(m, "swappable", true); }
        @Override public void setSwappable(boolean v) { putB(m, "swappable", v, true); }
        @Override public boolean isDamageOnHurt() { return b(m, "damage_on_hurt", true); }
        @Override public void setDamageOnHurt(boolean v) { putB(m, "damage_on_hurt", v, true); }
        @Override public boolean isEquipOnInteract() { return b(m, "equip_on_interact", false); }
        @Override public void setEquipOnInteract(boolean v) { putB(m, "equip_on_interact", v, false); }
        @Override public boolean isCanBeSheared() { return b(m, "can_be_sheared", false); }
        @Override public void setCanBeSheared(boolean v) { putB(m, "can_be_sheared", v, false); }
        @Override public Sound getShearingSound() { return sound(m, "shearing_sound", SOUND_SHEARS); }
        @Override public void setShearingSound(Sound s) { putSound(m, "shearing_sound", s, SOUND_SHEARS); }
    }

    // ---- consumable ----

    static final class Consumable extends Base implements ConsumableComponent {
        Consumable(Map<String, Object> m) {
            super(m);
        }

        @Override public float getConsumeSeconds() { return f(m, "consume_seconds", 1.6f); }

        @Override
        public void setConsumeSeconds(float s) {
            if (!(s >= 0) || Float.isInfinite(s)) throw new IllegalArgumentException("consume seconds must not be negative: " + s);
            putF(m, "consume_seconds", s, 1.6f);
        }

        @Override
        public Animation getAnimation() {
            if (m.get("animation") instanceof String s) {
                try {
                    return Animation.valueOf(s.toUpperCase(Locale.ROOT));
                } catch (IllegalArgumentException ignored) {
                    // unknown: the default
                }
            }
            return Animation.EAT;
        }

        @Override
        public void setAnimation(Animation a) {
            Objects.requireNonNull(a, "animation");
            if (a == Animation.EAT) m.remove("animation");
            else m.put("animation", a.name().toLowerCase(Locale.ROOT));
        }

        @Override public Sound getSound() { return sound(m, "sound", SOUND_EAT); }
        @Override public void setSound(Sound s) { putSound(m, "sound", s, SOUND_EAT); }
        @Override public boolean hasConsumeParticles() { return b(m, "has_consume_particles", true); }
        @Override public void setConsumeParticles(boolean v) { putB(m, "has_consume_particles", v, true); }

        @Override
        public List<ConsumableEffect> getEffects() {
            List<ConsumableEffect> out = new ArrayList<>();
            if (m.get("on_consume_effects") instanceof List<?> l) {
                for (Object o : l) {
                    ConsumableEffect e = effect(cast(o));
                    if (e != null) out.add(e);
                }
            }
            return out;
        }

        @Override
        public void setEffects(List<ConsumableEffect> effects) {
            List<Object> l = new ArrayList<>();
            if (effects != null) {
                for (ConsumableEffect e : effects) l.add(effectNbt(e));
            }
            if (l.isEmpty()) m.remove("on_consume_effects");
            else m.put("on_consume_effects", l);
        }

        @Override
        public ConsumableEffect addEffect(ConsumableEffect effect) {
            Map<String, Object> nbt = effectNbt(effect);
            list(m, "on_consume_effects").add(nbt);
            return effect(nbt);
        }
    }

    /** A view of an effect compound (null for an unknown {@code type}). */
    static ConsumableEffect effect(Map<String, Object> m) {
        if (!(m.get("type") instanceof String t)) return null;
        return switch (t) {
            case "minecraft:apply_effects" -> new ApplyEffects(m);
            case "minecraft:remove_effects" -> new RemoveEffects(m);
            case "minecraft:clear_all_effects" -> new ClearEffects(m);
            case "minecraft:teleport_randomly" -> new Teleport(m);
            case "minecraft:play_sound" -> new PlaySound(m);
            default -> null;
        };
    }

    /** The NBT of any effect object, also one that is not ours (read through its interface). */
    static Map<String, Object> effectNbt(ConsumableEffect e) {
        Objects.requireNonNull(e, "effect");
        if (e instanceof Base b) return Nbt.copyMap(b.m);
        if (e instanceof ConsumableApplyEffects a) {
            ApplyEffects out = new ApplyEffects(new LinkedHashMap<>());
            out.setEffects(a.getEffects());
            out.setProbability(a.getProbability());
            return out.m;
        }
        if (e instanceof ConsumableRemoveEffect r) {
            RemoveEffects out = new RemoveEffects(new LinkedHashMap<>());
            out.setEffectTypes(r.getEffectTypes());
            return out.m;
        }
        if (e instanceof ConsumableClearEffects) return new ClearEffects(new LinkedHashMap<>()).m;
        if (e instanceof ConsumableTeleportRandomly t) {
            Teleport out = new Teleport(new LinkedHashMap<>());
            out.setDiameter(t.getDiameter());
            out.setDirectionalParticles(t.isDirectionalParticles());
            return out.m;
        }
        if (e instanceof ConsumablePlaySound p) {
            PlaySound out = new PlaySound(new LinkedHashMap<>());
            out.setSound(p.getSound());
            return out.m;
        }
        throw new IllegalArgumentException("unknown consume effect " + e);
    }

    static final class ApplyEffects extends Base implements ConsumableApplyEffects {
        ApplyEffects(Map<String, Object> m) {
            super(m);
            m.put("type", "minecraft:apply_effects");
            m.putIfAbsent("effects", new ArrayList<Object>());
        }

        static Map<String, Object> encode(PotionEffect e) {
            Map<String, Object> out = new LinkedHashMap<>();
            out.put("id", e.getType().getKey().toString());
            putI(out, "amplifier", e.getAmplifier(), 0);
            putI(out, "duration", e.getDuration(), 0);
            putB(out, "ambient", e.isAmbient(), false);
            putB(out, "show_particles", e.hasParticles(), true);
            out.put("show_icon", (byte) (e.hasIcon() ? 1 : 0));
            return out;
        }

        @Override
        public List<PotionEffect> getEffects() {
            List<PotionEffect> out = new ArrayList<>();
            for (Object o : list(m, "effects")) {
                Map<String, Object> e = cast(o);
                NamespacedKey k = key(e.get("id"));
                PotionEffectType type = k == null ? null : Registry.EFFECT.get(k);
                if (type == null) continue;
                out.add(new PotionEffect(type, i(e, "duration", 0), i(e, "amplifier", 0), b(e, "ambient", false),
                        b(e, "show_particles", true), b(e, "show_icon", true)));
            }
            return out;
        }

        @Override
        public void setEffects(List<PotionEffect> effects) {
            List<Object> l = new ArrayList<>();
            if (effects != null) {
                for (PotionEffect e : effects) l.add(encode(Objects.requireNonNull(e, "effect")));
            }
            m.put("effects", l);
        }

        @Override
        public PotionEffect addEffect(PotionEffect effect) {
            list(m, "effects").add(encode(Objects.requireNonNull(effect, "effect")));
            return effect;
        }

        @Override public float getProbability() { return f(m, "probability", 1); }
        @Override public void setProbability(float p) { putF(m, "probability", range(p, 0, 1, "probability"), 1f); }
    }

    static final class RemoveEffects extends Base implements ConsumableRemoveEffect {
        RemoveEffects(Map<String, Object> m) {
            super(m);
            m.put("type", "minecraft:remove_effects");
            m.putIfAbsent("effects", new ArrayList<Object>());
        }

        @Override
        public List<PotionEffectType> getEffectTypes() {
            return resolve(m.get("effects"), Registry.EFFECT::get);
        }

        @Override
        public void setEffectTypes(List<PotionEffectType> types) {
            m.put("effects", encodeKeys(types == null ? List.of() : types));
        }

        @Override
        public PotionEffectType addEffectType(PotionEffectType type) {
            List<PotionEffectType> all = getEffectTypes();
            all.add(Objects.requireNonNull(type, "type"));
            setEffectTypes(all);
            return type;
        }
    }

    static final class ClearEffects extends Base implements ConsumableClearEffects {
        ClearEffects(Map<String, Object> m) {
            super(m);
            m.put("type", "minecraft:clear_all_effects");
        }
    }

    static final class Teleport extends Base implements ConsumableTeleportRandomly {
        Teleport(Map<String, Object> m) {
            super(m);
            m.put("type", "minecraft:teleport_randomly");
        }

        @Override public float getDiameter() { return f(m, "diameter", 16); }
        @Override public void setDiameter(float d) { putF(m, "diameter", posFloat(d, "diameter"), 16f); }
        @Override public boolean isDirectionalParticles() { return b(m, "directional_particles", true); }
        @Override public void setDirectionalParticles(boolean v) { putB(m, "directional_particles", v, true); }
    }

    static final class PlaySound extends Base implements ConsumablePlaySound {
        PlaySound(Map<String, Object> m) {
            super(m);
            m.put("type", "minecraft:play_sound");
            m.putIfAbsent("sound", SOUND_EAT);
        }

        @Override public Sound getSound() { return sound(m, "sound", SOUND_EAT); }
        @Override public void setSound(Sound s) { m.put("sound", soundKey(s)); }
    }

    // ---- weapon ----

    static final class Weapon extends Base implements WeaponComponent {
        Weapon(Map<String, Object> m) {
            super(m);
        }

        @Override public int getItemDamagePerAttack() { return i(m, "item_damage_per_attack", 1); }
        @Override public void setItemDamagePerAttack(int d) { putI(m, "item_damage_per_attack", nonNegative(d, "item damage per attack"), 1); }
        @Override public float getDisableBlockingForSeconds() { return f(m, "disable_blocking_for_seconds", 0); }

        @Override
        public void setDisableBlockingForSeconds(float s) {
            if (!(s >= 0) || Float.isInfinite(s)) throw new IllegalArgumentException("disable blocking seconds must not be negative: " + s);
            putF(m, "disable_blocking_for_seconds", s, 0f);
        }
    }

    static final class AttackRange extends Base implements AttackRangeComponent {
        AttackRange(Map<String, Object> m) {
            super(m);
        }

        @Override public float getMinReach() { return f(m, "min_reach", 0); }
        @Override public void setMinReach(float v) { putF(m, "min_reach", range(v, 0, 64, "min reach"), 0f); }
        @Override public float getMaxReach() { return f(m, "max_reach", 3); }
        @Override public void setMaxReach(float v) { putF(m, "max_reach", range(v, 0, 64, "max reach"), 3f); }
        @Override public float getMinCreativeReach() { return f(m, "min_creative_reach", 0); }
        @Override public void setMinCreativeReach(float v) { putF(m, "min_creative_reach", range(v, 0, 64, "min creative reach"), 0f); }
        @Override public float getMaxCreativeReach() { return f(m, "max_creative_reach", 5); }
        @Override public void setMaxCreativeReach(float v) { putF(m, "max_creative_reach", range(v, 0, 64, "max creative reach"), 5f); }
        @Override public float getHitboxMargin() { return f(m, "hitbox_margin", 0.3f); }
        @Override public void setHitboxMargin(float v) { putF(m, "hitbox_margin", range(v, 0, 1, "hitbox margin"), 0.3f); }
        @Override public float getMobFactor() { return f(m, "mob_factor", 1); }
        @Override public void setMobFactor(float v) { putF(m, "mob_factor", range(v, 0, 2, "mob factor"), 1f); }
    }

    static final class SwingAnimation extends Base implements SwingAnimationComponent {
        SwingAnimation(Map<String, Object> m) {
            super(m);
        }

        @Override
        public Type getType() {
            if (m.get("type") instanceof String s) {
                try {
                    return Type.valueOf(s.toUpperCase(Locale.ROOT));
                } catch (IllegalArgumentException ignored) {
                    // unknown: the default
                }
            }
            return Type.WHACK;
        }

        @Override
        public void setType(Type t) {
            Objects.requireNonNull(t, "type");
            if (t == Type.WHACK) m.remove("type");
            else m.put("type", t.name().toLowerCase(Locale.ROOT));
        }

        @Override public int getDuration() { return i(m, "duration", 6); }
        @Override public void setDuration(int d) { putI(m, "duration", nonNegative(d, "duration"), 6); }
    }

    static final class UseEffects extends Base implements UseEffectsComponent {
        UseEffects(Map<String, Object> m) {
            super(m);
        }

        @Override public boolean canSprint() { return b(m, "can_sprint", false); }
        @Override public void setCanSprint(boolean v) { putB(m, "can_sprint", v, false); }
        @Override public boolean isInteractVibrations() { return b(m, "interact_vibrations", true); }
        @Override public void setInteractVibrations(boolean v) { putB(m, "interact_vibrations", v, true); }
        @Override public float getSpeedMultiplier() { return f(m, "speed_multiplier", 0.2f); }
        @Override public void setSpeedMultiplier(float v) { putF(m, "speed_multiplier", range(v, 0, 1, "speed multiplier"), 0.2f); }
    }

    static final class PiercingWeapon extends Base implements PiercingWeaponComponent {
        PiercingWeapon(Map<String, Object> m) {
            super(m);
        }

        @Override public boolean isDealsKnockback() { return b(m, "deals_knockback", true); }
        @Override public void setDealsKnockback(boolean v) { putB(m, "deals_knockback", v, true); }
        @Override public boolean isDismounts() { return b(m, "dismounts", false); }
        @Override public void setDismounts(boolean v) { putB(m, "dismounts", v, false); }
        @Override public Sound getSound() { return sound(m, "sound", null); }
        @Override public void setSound(Sound s) { putSound(m, "sound", s); }
        @Override public Sound getHitSound() { return sound(m, "hit_sound", null); }
        @Override public void setHitSound(Sound s) { putSound(m, "hit_sound", s); }
    }

    // ---- kinetic weapon ----

    static final class KCondition extends Base implements KineticWeaponComponent.Condition {
        KCondition(Map<String, Object> m) {
            super(m);
            m.putIfAbsent("max_duration_ticks", 0);
        }

        @Override public int getMaxDurationTicks() { return i(m, "max_duration_ticks", 0); }
        @Override public void setMaxDurationTicks(int t) { m.put("max_duration_ticks", nonNegative(t, "max duration ticks")); }
        @Override public float getMinSpeed() { return f(m, "min_speed", 0); }
        @Override public void setMinSpeed(float v) { putF(m, "min_speed", v, 0f); }
        @Override public float getMinRelativeSpeed() { return f(m, "min_relative_speed", 0); }
        @Override public void setMinRelativeSpeed(float v) { putF(m, "min_relative_speed", v, 0f); }

        static Map<String, Object> copyOf(KineticWeaponComponent.Condition c) {
            if (c instanceof KCondition x) return Nbt.copyMap(x.m);
            KCondition out = new KCondition(new LinkedHashMap<>());
            out.setMaxDurationTicks(c.getMaxDurationTicks());
            out.setMinSpeed(c.getMinSpeed());
            out.setMinRelativeSpeed(c.getMinRelativeSpeed());
            return out.m;
        }
    }

    static final class Kinetic extends Base implements KineticWeaponComponent {
        Kinetic(Map<String, Object> m) {
            super(m);
        }

        @Override public int getContactCooldownTicks() { return i(m, "contact_cooldown_ticks", 10); }
        @Override public void setContactCooldownTicks(int t) { putI(m, "contact_cooldown_ticks", nonNegative(t, "contact cooldown ticks"), 10); }
        @Override public int getDelayTicks() { return i(m, "delay_ticks", 0); }
        @Override public void setDelayTicks(int t) { putI(m, "delay_ticks", nonNegative(t, "delay ticks"), 0); }

        private KineticWeaponComponent.Condition cond(String k) {
            return m.get(k) instanceof Map<?, ?> c ? new KCondition(Nbt.copyMap(cast(c))) : null;
        }

        private void putCond(String k, KineticWeaponComponent.Condition c) {
            if (c == null) m.remove(k);
            else m.put(k, KCondition.copyOf(c));
        }

        @Override public KineticWeaponComponent.Condition getDismountConditions() { return cond("dismount_conditions"); }
        @Override public void setDismountConditions(KineticWeaponComponent.Condition c) { putCond("dismount_conditions", c); }
        @Override public KineticWeaponComponent.Condition getKnockbackConditions() { return cond("knockback_conditions"); }
        @Override public void setKnockbackConditions(KineticWeaponComponent.Condition c) { putCond("knockback_conditions", c); }
        @Override public KineticWeaponComponent.Condition getDamageConditions() { return cond("damage_conditions"); }
        @Override public void setDamageConditions(KineticWeaponComponent.Condition c) { putCond("damage_conditions", c); }
        @Override public float getForwardMovement() { return f(m, "forward_movement", 0); }
        @Override public void setForwardMovement(float v) { putF(m, "forward_movement", v, 0f); }
        @Override public float getDamageMultiplier() { return f(m, "damage_multiplier", 1); }
        @Override public void setDamageMultipler(float v) { putF(m, "damage_multiplier", v, 1f); }
        @Override public Sound getSound() { return sound(m, "sound", null); }
        @Override public void setSound(Sound s) { putSound(m, "sound", s); }
        @Override public Sound getHitSound() { return sound(m, "hit_sound", null); }
        @Override public void setHitSound(Sound s) { putSound(m, "hit_sound", s); }
    }

    // ---- blocks attacks ----

    static final class Reduction extends Base implements BlocksAttacksComponent.DamageReduction {
        Reduction(Map<String, Object> m) {
            super(m);
            m.putIfAbsent("base", 0f);
            m.putIfAbsent("factor", 1f);
        }

        static Map<String, Object> copyOf(BlocksAttacksComponent.DamageReduction r) {
            if (r instanceof Reduction x) return Nbt.copyMap(x.m);
            Reduction out = new Reduction(new LinkedHashMap<>());
            out.setBase(r.getBase());
            out.setFactor(r.getFactor());
            out.setHorizontalBlockingAngle(r.getHorizontalBlockingAngle());
            Collection<DamageType> types = r.getTypes();
            if (types != null && !types.isEmpty()) out.setTypes(types);
            return out.m;
        }

        @Override
        public Collection<DamageType> getTypes() {
            return m.get("type") == null ? null : resolve(m.get("type"), ItemComponents::damageType);
        }

        @Override public void setTypes(DamageType type) { m.put("type", encodeKeys(List.of(type))); }

        @Override
        public void setTypes(Collection<DamageType> types) {
            if (types == null) m.remove("type");
            else m.put("type", encodeKeys(types));
        }

        @Override
        public void setTypes(Tag<DamageType> tag) {
            if (tag == null) m.remove("type");
            else m.put("type", encodeTag(tag));
        }

        @Override public float getBase() { return f(m, "base", 0); }
        @Override public void setBase(float v) { m.put("base", v); }
        @Override public float getFactor() { return f(m, "factor", 1); }
        @Override public void setFactor(float v) { m.put("factor", v); }
        @Override public float getHorizontalBlockingAngle() { return f(m, "horizontal_blocking_angle", 90); }
        @Override public void setHorizontalBlockingAngle(float v) { putF(m, "horizontal_blocking_angle", posFloat(v, "horizontal blocking angle"), 90f); }
    }

    static final class BlocksAttacks extends Base implements BlocksAttacksComponent {
        BlocksAttacks(Map<String, Object> m) {
            super(m);
        }

        @Override public float getBlockDelaySeconds() { return f(m, "block_delay_seconds", 0); }

        @Override
        public void setBlockDelaySeconds(float s) {
            if (!(s >= 0) || Float.isInfinite(s)) throw new IllegalArgumentException("block delay seconds must not be negative: " + s);
            putF(m, "block_delay_seconds", s, 0f);
        }

        @Override public float getDisableCooldownScale() { return f(m, "disable_cooldown_scale", 1); }

        @Override
        public void setDisableCooldownScale(float s) {
            if (!(s >= 0) || Float.isInfinite(s)) throw new IllegalArgumentException("disable cooldown scale must not be negative: " + s);
            putF(m, "disable_cooldown_scale", s, 1f);
        }

        /** The codec default: one reduction of 90 degrees that blocks everything. */
        private static Map<String, Object> defaultReduction() {
            return new Reduction(new LinkedHashMap<>()).m;
        }

        private List<Object> reductionList() {
            if (m.get("damage_reductions") instanceof List<?>) return list(m, "damage_reductions");
            List<Object> l = new ArrayList<>();
            l.add(defaultReduction());
            m.put("damage_reductions", l);
            return l;
        }

        @Override
        public List<DamageReduction> getDamageReductions() {
            List<DamageReduction> out = new ArrayList<>();
            if (m.get("damage_reductions") instanceof List<?> l) {
                for (Object o : l) out.add(new Reduction(cast(o)));
            } else {
                out.add(new Reduction(defaultReduction()));
            }
            return out;
        }

        @Override
        public void setDamageReductions(List<DamageReduction> reductions) {
            List<Object> l = new ArrayList<>();
            for (DamageReduction r : Objects.requireNonNull(reductions, "reductions")) l.add(Reduction.copyOf(r));
            m.put("damage_reductions", l);
        }

        private DamageReduction add(Object types, float base, float factor, float angle) {
            Map<String, Object> r = new LinkedHashMap<>();
            if (types != null) r.put("type", types);
            Reduction red = new Reduction(r);
            red.setBase(base);
            red.setFactor(factor);
            red.setHorizontalBlockingAngle(angle);
            reductionList().add(r);
            return red;
        }

        @Override public DamageReduction addDamageReduction(DamageType type, float base, float factor, float angle) { return add(encodeKeys(List.of(type)), base, factor, angle); }
        @Override public DamageReduction addDamageReduction(Collection<DamageType> types, float base, float factor, float angle) { return add(types == null ? null : encodeKeys(types), base, factor, angle); }
        @Override public DamageReduction addDamageReduction(Tag<DamageType> tag, float base, float factor, float angle) { return add(tag == null ? null : encodeTag(tag), base, factor, angle); }

        @Override
        public boolean removeDamageReduction(DamageReduction reduction) {
            Map<String, Object> target = Reduction.copyOf(reduction);
            List<Object> l = reductionList();
            for (int n = 0; n < l.size(); n++) {
                if (Nbt.same(l.get(n), target)) {
                    l.remove(n);
                    return true;
                }
            }
            return false;
        }

        private Map<String, Object> itemDamage() {
            if (!(m.get("item_damage") instanceof Map<?, ?>)) {
                Map<String, Object> d = new LinkedHashMap<>();
                d.put("threshold", 1f);
                d.put("base", 0f);
                d.put("factor", 1f);
                m.put("item_damage", d);
            }
            return cast(m.get("item_damage"));
        }

        @Override public float getItemDamageThreshold() { return f(itemDamage(), "threshold", 1); }

        @Override
        public void setItemDamageThreshold(float v) {
            if (!(v >= 0) || Float.isInfinite(v)) throw new IllegalArgumentException("item damage threshold must not be negative: " + v);
            itemDamage().put("threshold", v);
        }

        @Override public float getItemDamageBase() { return f(itemDamage(), "base", 0); }
        @Override public void setItemDamageBase(float v) { itemDamage().put("base", v); }
        @Override public float getItemDamageFactor() { return f(itemDamage(), "factor", 1); }
        @Override public void setItemDamageFactor(float v) { itemDamage().put("factor", v); }
        @Override public Sound getBlockSound() { return sound(m, "block_sound", null); }
        @Override public void setBlockSound(Sound s) { putSound(m, "block_sound", s); }
        @Override public Sound getDisableSound() { return sound(m, "disabled_sound", null); }
        @Override public void setDisableSound(Sound s) { putSound(m, "disabled_sound", s); }

        @Override
        public Tag<DamageType> getBypassedBy() {
            NamespacedKey k = tagKey(m.get("bypassed_by"));
            return k == null ? null : new McsTag<>(k, new LinkedHashSet<>());
        }

        @Override
        public Collection<DamageType> getBypassedBys() {
            return m.get("bypassed_by") == null ? null : resolve(m.get("bypassed_by"), ItemComponents::damageType);
        }

        @Override
        public void setBypassedBy(Tag<DamageType> tag) {
            if (tag == null) m.remove("bypassed_by");
            else m.put("bypassed_by", encodeTag(tag));
        }

        @Override
        public void setBypassedBy(Collection<DamageType> types) {
            if (types == null) m.remove("bypassed_by");
            else m.put("bypassed_by", encodeKeys(types));
        }
    }

    // ---- jukebox ----

    static final class Jukebox implements JukeboxPlayableComponent {
        private NamespacedKey song;

        Jukebox(NamespacedKey song) {
            this.song = song;
        }

        @Override public JukeboxSong getSong() { return Registry.JUKEBOX_SONG.get(song); }
        @Override public NamespacedKey getSongKey() { return song; }
        @Override public void setSong(JukeboxSong s) { song = Objects.requireNonNull(s, "song").getKey(); }
        @Override public void setSongKey(NamespacedKey k) { song = Objects.requireNonNull(k, "song"); }

        @Override
        public Map<String, Object> serialize() {
            Map<String, Object> out = new LinkedHashMap<>();
            out.put("song", song.toString());
            return out;
        }

        @Override
        public boolean equals(Object o) {
            return o instanceof Jukebox j && song.equals(j.song);
        }

        @Override
        public int hashCode() {
            return song.hashCode();
        }
    }

    // ---- SNBT ----

    private static final java.util.regex.Pattern UNQUOTED_KEY = java.util.regex.Pattern.compile("[A-Za-z._]+[A-Za-z0-9._+-]*");

    /** Vanilla's string quoting: double quotes unless the string holds one (then single quotes). */
    static String quote(String s) {
        StringBuilder out = new StringBuilder(" ");
        char quote = 0;
        for (int n = 0; n < s.length(); n++) {
            char c = s.charAt(n);
            if (c == '\\') {
                out.append("\\\\");
            } else if (c != '"' && c != '\'') {
                String esc = switch (c) {
                    case '\b' -> "b";
                    case '\f' -> "f";
                    case '\n' -> "n";
                    case '\r' -> "r";
                    case '\t' -> "t";
                    default -> null;
                };
                if (esc != null) out.append('\\').append(esc);
                else out.append(c);
            } else {
                if (quote == 0) quote = c == '"' ? '\'' : '"';
                if (quote == c) out.append('\\');
                out.append(c);
            }
        }
        if (quote == 0) quote = '"';
        out.setCharAt(0, quote);
        return out.append(quote).toString();
    }

    /** The SNBT of an NBT value, as vanilla's {@code StringTagVisitor} prints it (compound keys sorted). */
    static String snbt(Object v) {
        StringBuilder sb = new StringBuilder();
        snbt(v, sb);
        return sb.toString();
    }

    private static void snbt(Object v, StringBuilder sb) {
        if (v instanceof Byte x) sb.append(x).append('b');
        else if (v instanceof Short x) sb.append(x).append('s');
        else if (v instanceof Integer x) sb.append(x);
        else if (v instanceof Long x) sb.append(x).append('L');
        else if (v instanceof Float x) sb.append(x).append('f');
        else if (v instanceof Double x) sb.append(x).append('d');
        else if (v instanceof String x) sb.append(quote(x));
        else if (v instanceof byte[] a) {
            sb.append("[B;");
            for (int n = 0; n < a.length; n++) sb.append(n == 0 ? "" : ",").append(a[n]).append('B');
            sb.append(']');
        } else if (v instanceof int[] a) {
            sb.append("[I;");
            for (int n = 0; n < a.length; n++) sb.append(n == 0 ? "" : ",").append(a[n]);
            sb.append(']');
        } else if (v instanceof long[] a) {
            sb.append("[L;");
            for (int n = 0; n < a.length; n++) sb.append(n == 0 ? "" : ",").append(a[n]).append('L');
            sb.append(']');
        } else if (v instanceof List<?> l) {
            sb.append('[');
            for (int n = 0; n < l.size(); n++) {
                if (n != 0) sb.append(',');
                snbt(l.get(n), sb);
            }
            sb.append(']');
        } else if (v instanceof Map<?, ?> m) {
            List<String> keys = new ArrayList<>();
            for (Object k : m.keySet()) keys.add((String) k);
            java.util.Collections.sort(keys);
            sb.append('{');
            for (int n = 0; n < keys.size(); n++) {
                String k = keys.get(n);
                if (n != 0) sb.append(',');
                if (!k.equalsIgnoreCase("true") && !k.equalsIgnoreCase("false") && UNQUOTED_KEY.matcher(k).matches()) sb.append(k);
                else sb.append(quote(k));
                sb.append(':');
                snbt(m.get(k), sb);
            }
            sb.append('}');
        } else {
            throw new IllegalArgumentException("not an NBT value: " + v);
        }
    }

    /** {@code [food={...},tool={...}]}: the components the way vanilla prints an item's component patch. */
    static String componentString(Map<String, Object> components) {
        List<String> keys = new ArrayList<>(components.keySet());
        java.util.Collections.sort(keys);
        StringBuilder sb = new StringBuilder("[");
        for (int n = 0; n < keys.size(); n++) {
            String k = keys.get(n);
            if (n != 0) sb.append(',');
            sb.append(k.startsWith("minecraft:") ? k.substring("minecraft:".length()) : k).append('=');
            snbt(components.get(k), sb);
        }
        return sb.append(']').toString();
    }
}
