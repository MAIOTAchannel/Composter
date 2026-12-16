package dev.composter.bridge;

import org.bukkit.Keyed;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.entity.EntityType;
import org.bukkit.inventory.ItemStack;
import org.bukkit.block.Biome;
import org.bukkit.Location;
import org.bukkit.damage.DamageEffect;
import org.bukkit.damage.DamageSource;
import org.bukkit.damage.DamageType;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Villager;
import org.bukkit.plugin.PluginDescriptionFile;

import dev.composter.bridge.stub.UnsafeValuesStub;

/** {@code Bukkit.getUnsafe()}: only what plugin loading needs; the rest throws. */
final class McsUnsafe extends UnsafeValuesStub {
    /** World data version of Java Edition 26.3. */
    static final int DATA_VERSION = 5023;

    @Override
    public int getDataVersion() {
        return DATA_VERSION;
    }

    @Override
    public void checkSupported(PluginDescriptionFile pdf) {
        // Every api-version is accepted; plugins are not remapped.
    }

    @Override
    public byte[] processClass(PluginDescriptionFile pdf, String path, byte[] clazz) {
        return clazz;
    }

    // There is no legacy material table: names and kinds are the modern ones.

    @Override public Material toLegacy(Material material) { return material; }
    @Override public Material fromLegacy(Material material) { return material; }

    // Legacy data values do not exist for the current blocks: the material alone decides.
    @Override public org.bukkit.block.data.BlockData fromLegacy(Material material, byte data) { return java.util.Objects.requireNonNull(material, "material").createBlockData(); }
    @Override public Material fromLegacy(org.bukkit.material.MaterialData material) { return java.util.Objects.requireNonNull(material, "material").getItemType(); }
    @Override public Material fromLegacy(org.bukkit.material.MaterialData material, boolean itemPriority) { return fromLegacy(material); }

    @Override
    public Material getMaterial(String material, int version) {
        return material == null ? null : Material.matchMaterial(material);
    }

    @Override
    public <B extends Keyed> B get(Registry<B> registry, NamespacedKey key) {
        return registry.get(key);
    }

    // Translation keys follow the vanilla pattern kind.namespace.path

    private static String translationKey(String kind, NamespacedKey key) {
        return kind + "." + key.getNamespace() + "." + key.getKey().replace('/', '.');
    }

    @Override public String getItemTranslationKey(Material m) { return m.isItem() ? translationKey("item", m.getKey()) : null; }
    @Override public String getBlockTranslationKey(Material m) { return m.isBlock() ? translationKey("block", m.getKey()) : null; }
    @Override public String getTranslationKey(EntityType t) { return t == EntityType.UNKNOWN ? null : translationKey("entity", t.getKey()); }

    @Override
    public String getTranslationKey(ItemStack stack) {
        Material m = stack.getType();
        return m.isBlock() && !m.isItem() ? getBlockTranslationKey(m) : getItemTranslationKey(m);
    }

    // The API's static initialisers ask for these; stand-ins keep the constants usable as keys.

    @Override
    public Biome getCustomBiome() {
        return McsRegistry.standIn(Biome.class, NamespacedKey.minecraft("custom"));
    }

    @Override
    public Villager.ReputationType createReputationType(String key) {
        return VillagerReputations.valueOf(key.toUpperCase(java.util.Locale.ROOT));
    }

    @Override
    public Villager.ReputationEvent createReputationEvent(String key) {
        return McsRegistry.standIn(Villager.ReputationEvent.class, NamespacedKey.minecraft(key.toLowerCase()));
    }

    @Override
    public DamageEffect getDamageEffect(String key) {
        return McsRegistry.standIn(DamageEffect.class, NamespacedKey.minecraft(key.toLowerCase()));
    }

    /**
     * Damage sources exist for the events that carry them. Neutral answers (the core knows no such data):
     * {@code getFoodExhaustion} 0 and {@code scalesWithDifficulty} false, as for the generic damage type.
     */
    @Override
    public DamageSource.Builder createDamageSourceBuilder(DamageType type) {
        return new DamageSource.Builder() {
            private Entity causing;
            private Entity direct;
            private Location location;

            @Override
            public DamageSource.Builder withCausingEntity(Entity entity) {
                this.causing = entity;
                return this;
            }

            @Override
            public DamageSource.Builder withDirectEntity(Entity entity) {
                this.direct = entity;
                return this;
            }

            @Override
            public DamageSource.Builder withDamageLocation(Location l) {
                this.location = l == null ? null : l.clone();
                return this;
            }

            @Override
            public DamageSource build() {
                Entity c = causing;
                Entity d = direct;
                Location l = location;
                return new DamageSource() {
                    @Override public DamageType getDamageType() { return type; }
                    @Override public Entity getCausingEntity() { return c; }
                    @Override public Entity getDirectEntity() { return d; }
                    @Override public Location getDamageLocation() { return l == null ? null : l.clone(); }
                    @Override public Location getSourceLocation() { return l != null ? l.clone() : d != null ? d.getLocation() : null; }
                    @Override public boolean isIndirect() { return c != d; }
                    @Override public float getFoodExhaustion() { return 0f; }
                    @Override public boolean scalesWithDifficulty() { return false; }
                };
            }
        };
    }

    // ---- API round 9 ----

    @Override public String getTranslationKey(org.bukkit.attribute.Attribute attribute) { return "attribute.name." + attribute.getKey().getKey(); }

    /** Creative tabs are no longer a property of a material; CraftBukkit answers building blocks for everything. */
    @Override public org.bukkit.inventory.CreativeCategory getCreativeCategory(Material material) { return org.bukkit.inventory.CreativeCategory.BUILDING_BLOCKS; }

    private static final java.util.Set<String> FEATURE_FLAGS = java.util.Set.of("vanilla", "bundle", "update_1_20", "trade_rebalance",
            "update_1_21", "winter_drop", "redstone_experiments", "minecart_improvements");

    /** The feature flags of the vanilla data pack; the server runs with only {@code vanilla} enabled. */
    @Override
    public org.bukkit.FeatureFlag getFeatureFlag(NamespacedKey key) {
        if (key == null) throw new IllegalArgumentException("key");
        if (!NamespacedKey.MINECRAFT.equals(key.getNamespace()) || !FEATURE_FLAGS.contains(key.getKey())) return null;
        return McsRegistry.standIn(org.bukkit.FeatureFlag.class, key);
    }

    // ---- structures, data packs and plugin advancements ----

    private static McsServer server() {
        return (McsServer) org.bukkit.Bukkit.getServer();
    }

    /** No class has been renamed since the API's {@code @RegistryKey}-free strings: the input is already current. */
    @Override public String get(Class<?> aClass, String string) { return string; }

    @Override
    public com.google.common.collect.Multimap<org.bukkit.attribute.Attribute, org.bukkit.attribute.AttributeModifier> getDefaultAttributeModifiers(
            Material material, org.bukkit.inventory.EquipmentSlot slot) {
        return McsUnsafeExtras.defaultAttributeModifiers(server(), material, slot);
    }

    @Override
    public org.bukkit.potion.PotionType.InternalPotionData getInternalPotionData(NamespacedKey key) {
        return McsUnsafeExtras.potionData(server(), key);
    }

    @Override
    public org.bukkit.advancement.Advancement loadAdvancement(NamespacedKey key, String advancement) {
        return McsUnsafeExtras.loadAdvancement(server(), key, advancement);
    }

    @Override public boolean removeAdvancement(NamespacedKey key) { return McsUnsafeExtras.removeAdvancement(server(), key); }

    @Override public ItemStack modifyItemStack(ItemStack stack, String arguments) { return McsUnsafeExtras.modifyItemStack(server(), stack, arguments); }
}