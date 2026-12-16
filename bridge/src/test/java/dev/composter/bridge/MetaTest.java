package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import java.util.UUID;

import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Statistic;
import org.bukkit.attribute.Attribute;
import org.bukkit.attribute.AttributeModifier;
import org.bukkit.block.BlockFace;
import org.bukkit.block.BlockState;
import org.bukkit.configuration.serialization.ConfigurationSerialization;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.inventory.EquipmentSlotGroup;
import org.bukkit.inventory.ItemFlag;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.Damageable;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.persistence.PersistentDataType;
import org.junit.jupiter.api.Test;

/** Item meta, persistent data, statistics and block queries over the fake core. */
class MetaTest extends Env {
    /** What the core would store and hand back: the stack through the packed JNI form. */
    private static ItemStack roundTrip(ItemStack in) {
        Dto.Stack dto = Items.toDto(in);
        Codec.Packed p = Codec.encodeStack(dto);
        return Items.fromDto(Codec.decodeStack(p.ints(), p.strs()));
    }

    private static NamespacedKey key(String name) {
        return new NamespacedKey("test", name);
    }

    @Test
    void plainStackHasNoMeta() {
        ItemStack s = new ItemStack(Material.STONE, 3);
        assertFalse(s.hasItemMeta());
        ItemStack back = roundTrip(s);
        assertFalse(back.hasItemMeta());
        assertEquals(s, back);
    }

    @Test
    void modelledFieldsRoundTrip() {
        ItemStack s = new ItemStack(Material.DIAMOND_SWORD);
        ItemMeta m = s.getItemMeta();
        m.setDisplayName("Blade");
        m.setLore(List.of("one", "two"));
        m.setUnbreakable(true);
        m.addEnchant(Enchantment.SHARPNESS, 3, true);
        ((Damageable) m).setDamage(12);
        s.setItemMeta(m);

        ItemMeta back = roundTrip(s).getItemMeta();
        assertEquals("Blade", back.getDisplayName());
        assertEquals(List.of("one", "two"), back.getLore());
        assertTrue(back.isUnbreakable());
        assertEquals(3, back.getEnchantLevel(Enchantment.SHARPNESS));
        assertEquals(12, ((Damageable) back).getDamage());
    }

    @Test
    void bukkitOnlyFieldsSurviveTheCore() {
        ItemStack s = new ItemStack(Material.DIAMOND_SWORD);
        ItemMeta m = s.getItemMeta();
        m.setCustomModelData(42);
        m.addItemFlags(ItemFlag.HIDE_ENCHANTS, ItemFlag.HIDE_ATTRIBUTES);
        m.addAttributeModifier(Attribute.ATTACK_DAMAGE,
                new AttributeModifier(key("boost"), 2.5, AttributeModifier.Operation.ADD_NUMBER, EquipmentSlotGroup.MAINHAND));
        m.getPersistentDataContainer().set(key("owner"), PersistentDataType.STRING, "alice");
        m.getPersistentDataContainer().set(key("level"), PersistentDataType.INTEGER, 7);
        s.setItemMeta(m);

        ItemStack back = roundTrip(s);
        ItemMeta bm = back.getItemMeta();
        assertTrue(bm.hasCustomModelData());
        assertEquals(42, bm.getCustomModelData());
        assertTrue(bm.hasItemFlag(ItemFlag.HIDE_ENCHANTS));
        assertTrue(bm.hasItemFlag(ItemFlag.HIDE_ATTRIBUTES));
        assertFalse(bm.hasItemFlag(ItemFlag.HIDE_UNBREAKABLE));
        var mods = bm.getAttributeModifiers(Attribute.ATTACK_DAMAGE);
        assertEquals(1, mods.size());
        AttributeModifier mod = mods.iterator().next();
        assertEquals(2.5, mod.getAmount());
        assertEquals(AttributeModifier.Operation.ADD_NUMBER, mod.getOperation());
        assertEquals(EquipmentSlotGroup.MAINHAND, mod.getSlotGroup());
        PersistentDataContainer pdc = bm.getPersistentDataContainer();
        assertEquals("alice", pdc.get(key("owner"), PersistentDataType.STRING));
        assertEquals(7, pdc.get(key("level"), PersistentDataType.INTEGER));
        assertEquals(s, back);
    }

    @Test
    void metaEqualityAndClone() {
        ItemMeta a = new ItemStack(Material.STONE).getItemMeta();
        ItemMeta b = a.clone();
        assertEquals(a, b);
        b.setDisplayName("x");
        assertNotEquals(a, b);
        assertTrue(McsItemFactory.INSTANCE.equals(a, null));
        assertFalse(McsItemFactory.INSTANCE.equals(b, null));
    }

    @Test
    void metaSerializesThroughConfiguration() {
        ItemMeta m = new ItemStack(Material.STONE).getItemMeta();
        m.setDisplayName("Rock");
        m.setCustomModelData(5);
        m.getPersistentDataContainer().set(key("n"), PersistentDataType.LONG, 99L);
        ItemMeta back = (ItemMeta) ConfigurationSerialization.deserializeObject(m.serialize(), McsItemMeta.class);
        assertNotNull(back);
        assertEquals("Rock", back.getDisplayName());
        assertEquals(5, back.getCustomModelData());
        assertEquals(99L, back.getPersistentDataContainer().get(key("n"), PersistentDataType.LONG));
    }

    @Test
    void itemStackSerializationUsesTheMetaAlias() {
        ItemStack s = new ItemStack(Material.DIAMOND, 3);
        ItemMeta m = s.getItemMeta();
        m.setDisplayName("Gem");
        m.setLore(List.of("shiny"));
        s.setItemMeta(m);
        ItemStack back = ItemStack.deserialize(s.serialize());
        assertEquals(s, back);
        assertEquals("Gem", back.getItemMeta().getDisplayName());
    }

    @Test
    void unsafeAndFactoryHelpers() {
        assertEquals(Material.STONE, Bukkit_unsafe().getMaterial("minecraft:stone", 0));
        assertEquals("item.minecraft.stone", Bukkit_unsafe().getItemTranslationKey(Material.STONE));
        assertEquals("block.minecraft.stone", Bukkit_unsafe().getBlockTranslationKey(Material.STONE));
        assertEquals(Material.STONE, McsItemFactory.INSTANCE.createItemStack("minecraft:stone").getType());
        assertThrows(IllegalArgumentException.class, () -> McsItemFactory.INSTANCE.createItemStack("minecraft:stone[damage=1]"));
        assertEquals(Material.COW_SPAWN_EGG, McsItemFactory.INSTANCE.getSpawnEgg(org.bukkit.entity.EntityType.COW));
    }

    private static org.bukkit.UnsafeValues Bukkit_unsafe() {
        return org.bukkit.Bukkit.getUnsafe();
    }

    @Test
    void persistentDataContainerTypes() {
        PersistentDataContainer pdc = new ItemStack(Material.STONE).getItemMeta().getPersistentDataContainer();
        assertTrue(pdc.isEmpty());
        pdc.set(key("b"), PersistentDataType.BYTE, (byte) 1);
        pdc.set(key("d"), PersistentDataType.DOUBLE, 1.5);
        pdc.set(key("ia"), PersistentDataType.INTEGER_ARRAY, new int[] {1, 2, 3});
        PersistentDataContainer inner = pdc.getAdapterContext().newPersistentDataContainer();
        inner.set(key("s"), PersistentDataType.STRING, "in");
        pdc.set(key("c"), PersistentDataType.TAG_CONTAINER, inner);
        assertFalse(pdc.isEmpty());
        assertTrue(pdc.has(key("b")));
        assertFalse(pdc.has(key("b"), PersistentDataType.STRING));
        assertEquals(1.5, pdc.get(key("d"), PersistentDataType.DOUBLE));
        assertArrayEquals(new int[] {1, 2, 3}, pdc.get(key("ia"), PersistentDataType.INTEGER_ARRAY));
        assertEquals("in", pdc.get(key("c"), PersistentDataType.TAG_CONTAINER).get(key("s"), PersistentDataType.STRING));
        assertEquals(4, pdc.getKeys().size());
        pdc.remove(key("b"));
        assertEquals(3, pdc.getKeys().size());
        assertThrows(IllegalArgumentException.class, () -> pdc.get(key("d"), PersistentDataType.STRING));
    }

    @Test
    void networkNbtRoundTrip() {
        java.util.Map<String, Object> in = new java.util.LinkedHashMap<>();
        in.put("s", "héllo");
        in.put("i", 5);
        in.put("l", List.of(1L, 2L));
        byte[] bytes = Nbt.write(in);
        assertEquals(in.get("s"), Nbt.read(bytes).get("s"));
        assertEquals(in.get("i"), Nbt.read(bytes).get("i"));
    }

    @Test
    void statisticsFollowBukkitRules() {
        var p = fake.addPlayer("Stat");
        var off = server.getOfflinePlayer(p.uuid);
        assertEquals(0, off.getStatistic(Statistic.JUMP));
        off.incrementStatistic(Statistic.JUMP, 3);
        off.decrementStatistic(Statistic.JUMP);
        assertEquals(2, off.getStatistic(Statistic.JUMP));
        off.setStatistic(Statistic.MINE_BLOCK, Material.STONE, 9);
        assertEquals(9, off.getStatistic(Statistic.MINE_BLOCK, Material.STONE));
        assertThrows(IllegalArgumentException.class, () -> off.getStatistic(Statistic.JUMP, Material.STONE));
        assertThrows(IllegalArgumentException.class, () -> off.getStatistic(Statistic.MINE_BLOCK));
        assertThrows(IllegalArgumentException.class, () -> off.setStatistic(Statistic.JUMP, -1));
    }

    @Test
    void blockQueriesGoToTheCore() {
        fake.blocks.put(List.of(1, 64, 1), BlockIds.defaultState(Material.STONE));
        var block = server.getWorlds().get(0).getBlockAt(1, 64, 1);
        assertEquals(Material.STONE, block.getType());
        assertEquals(0, block.getBlockPower());
        assertFalse(block.isBlockPowered());
        assertEquals(0, block.getBlockPower(BlockFace.NORTH));
        assertNotNull(block.getBiome());
        assertTrue(block.getDrops().isEmpty());
        assertNotNull(block.getBoundingBox());
        assertEquals(block.getRelative(BlockFace.UP), block.getRelative(0, 1, 0));
        assertEquals(BlockFace.UP, block.getFace(block.getRelative(BlockFace.UP)));
    }

    @Test
    void blockStateCopyIsIndependent() {
        fake.blocks.put(List.of(2, 64, 2), BlockIds.defaultState(Material.STONE));
        var block = server.getWorlds().get(0).getBlockAt(2, 64, 2);
        BlockState state = block.getState();
        BlockState copy = state.copy();
        copy.setType(Material.DIRT);
        assertEquals(Material.STONE, state.getType());
        assertEquals(Material.DIRT, copy.getType());
        assertFalse(copy.isPlaced());
        assertNull(copy.getLocation().getWorld());
        assertTrue(copy.update(true));
        assertEquals(Material.STONE, block.getType());
        BlockState moved = state.copy(block.getRelative(BlockFace.UP).getLocation());
        assertFalse(moved.isPlaced());
        assertEquals(65, moved.getY());
        assertTrue(moved.update(true, true));
        assertEquals(Material.AIR, block.getRelative(BlockFace.UP).getType());
        state.setType(Material.DIRT);
        assertTrue(state.update());
        assertEquals(Material.DIRT, block.getType());
    }

    @Test
    void localEntityStateIsKeptPerUuid() {
        UUID id = UUID.randomUUID();
        EntityLocal a = server.localOf(id);
        assertSame(a, server.localOf(id));
        assertNotSame(a, server.localOf(UUID.randomUUID()));
    }
}
