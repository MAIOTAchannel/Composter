package dev.composter.bridge;

import org.bukkit.Color;
import org.bukkit.Material;
import org.bukkit.entity.EntityType;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.ItemMeta;

import dev.composter.bridge.stub.ItemFactoryStub;

/** {@code Bukkit.getItemFactory()}: every item has a {@link McsItemMeta}; air has none. */
final class McsItemFactory extends ItemFactoryStub {
    static final McsItemFactory INSTANCE = new McsItemFactory();

    private McsItemFactory() {}

    private static McsServer server() {
        return (McsServer) org.bukkit.Bukkit.getServer();
    }

    @Override public ItemStack enchantItem(ItemStack item, int level, boolean allowTreasure) { return enchantTo(item, level, allowTreasure); }
    @Override public ItemStack enchantItem(org.bukkit.World world, ItemStack item, int level, boolean allowTreasure) { return enchantTo(item, level, allowTreasure); }
    @Override public ItemStack enchantItem(org.bukkit.entity.Entity entity, ItemStack item, int level, boolean allowTreasure) { return enchantTo(item, level, allowTreasure); }

    /** The core's enchanting rules applied to {@code item} itself (as CraftBukkit does) and returned. */
    private static ItemStack enchantTo(ItemStack item, int level, boolean allowTreasure) {
        ItemStack result = McsExtras.enchant(server(), item, level, allowTreasure);
        item.setItemMeta(result.getItemMeta());
        item.setType(result.getType());
        item.setAmount(result.getAmount());
        return item;
    }

    @Override
    public ItemStack createExplorerMap(org.bukkit.World world, org.bukkit.Location location, org.bukkit.map.MapCursor.Type type) {
        return McsExtras.explorerMap(server(), world, location, type);
    }

    @Override
    public ItemMeta getItemMeta(Material material) {
        if (material == null) throw new IllegalArgumentException("material");
        if (Items.itemId(material) < 0) return null;
        return ComponentMetas.forMaterial(material);
    }

    @Override
    public boolean isApplicable(ItemMeta meta, ItemStack stack) {
        return stack != null && isApplicable(meta, stack.getType());
    }

    @Override
    public boolean isApplicable(ItemMeta meta, Material material) {
        if (meta == null || material == null) return false;
        if (meta instanceof McsShulkerMeta box && box.hasBlockState() && !McsShulkerMeta.supports(material)) return false;
        if (meta instanceof McsSpawnEggMeta egg && !egg.appliesTo(material)) return false;
        return meta instanceof McsItemMeta && Items.itemId(material) >= 0;
    }

    @Override
    public boolean equals(ItemMeta a, ItemMeta b) {
        if (a == b) return true;
        if (a == null) return b instanceof McsItemMeta m && m.isEmpty();
        if (b == null) return a instanceof McsItemMeta m && m.isEmpty();
        return a.equals(b);
    }

    @Override
    public ItemMeta asMetaFor(ItemMeta meta, ItemStack stack) {
        return stack == null ? null : asMetaFor(meta, stack.getType());
    }

    @Override
    public ItemMeta asMetaFor(ItemMeta meta, Material material) {
        if (meta == null || material == null) throw new IllegalArgumentException("null");
        if (!(meta instanceof McsItemMeta)) throw new IllegalArgumentException("Meta of " + meta.getClass() + " not created by " + getClass());
        if (Items.itemId(material) < 0) return null;
        McsItemMeta wanted = ComponentMetas.forMaterial(material);
        McsItemMeta given = (McsItemMeta) meta;
        if (given instanceof McsSpawnEggMeta egg && !egg.appliesTo(material)) {
            throw new IllegalArgumentException("Incompatible spawn egg data");
        }
        if (given instanceof McsShulkerMeta box && box.hasBlockState() && !McsShulkerMeta.supports(material)) {
            throw new IllegalArgumentException("Cannot attach shulker inventory to " + material);
        }
        if (wanted.getClass() == given.getClass()
                && !(given instanceof McsSpawnEggMeta || given instanceof McsShulkerMeta)) return meta;
        wanted.absorb(given);
        return wanted;
    }

    /** Plain item ids only (minecraft:stone); the component syntax is not supported. */
    @Override
    public ItemStack createItemStack(String input) {
        if (input == null || input.indexOf('[') >= 0) throw new IllegalArgumentException("Cannot create an item stack from " + input);
        Material m = Material.matchMaterial(input.trim());
        if (m == null || Items.itemId(m) < 0) throw new IllegalArgumentException("Unknown item " + input);
        return new ItemStack(m);
    }

    @Override
    public Material getSpawnEgg(EntityType type) {
        if (type == null || type == EntityType.UNKNOWN) return null;
        return Material.matchMaterial(type.getKey().getKey() + "_spawn_egg");
    }

    @Override
    public Color getDefaultLeatherColor() {
        return Color.fromRGB(0xA06540);
    }
}
