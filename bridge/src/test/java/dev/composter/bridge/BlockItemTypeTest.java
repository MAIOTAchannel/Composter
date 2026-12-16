package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.Material;
import org.bukkit.Registry;
import org.bukkit.block.BlockFace;
import org.bukkit.block.BlockType;
import org.bukkit.block.data.Directional;
import org.bukkit.block.data.type.Stairs;
import org.bukkit.inventory.ItemType;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.inventory.meta.PotionMeta;
import org.bukkit.potion.PotionType;
import org.junit.jupiter.api.Test;

/** BlockType and ItemType report the core's block and item facts instead of refusing. */
class BlockItemTypeTest extends Env {
    @Test
    void registryConstantsInitializeAsTypedValuesAndKeepRegistryIdentity() throws Exception {
        // The API initializes its public fields by casting entries from Registry.
        // Material alone can work even when the first direct constant use fails.
        assertSame(BlockType.OAK_STAIRS, Material.OAK_STAIRS.asBlockType());
        assertSame(BlockType.OAK_STAIRS, Registry.BLOCK.get(BlockType.OAK_STAIRS.getKey()));
        assertSame(ItemType.POTION, Material.POTION.asItemType());
        assertSame(ItemType.POTION, Registry.ITEM.get(ItemType.POTION.getKey()));
        for (var field : BlockType.class.getFields()) {
            if (!(field.getGenericType() instanceof java.lang.reflect.ParameterizedType type)) continue;
            Class<?> expected = (Class<?>) type.getActualTypeArguments()[0];
            var value = (BlockType) field.get(null);
            assertSame(expected, value.getBlockDataClass(), field.getName());
            assertTrue(expected.isInstance(value.createBlockData()), field.getName());
        }
        for (var field : ItemType.class.getFields()) {
            if (!(field.getGenericType() instanceof java.lang.reflect.ParameterizedType)) continue;
            var value = (ItemType) field.get(null);
            assertSame(value, value.asMaterial().asItemType(), field.getName());
        }
    }

    @Test
    void typedFactoriesValidateAndConfigureFreshInstances() {
        var oak = BlockType.OAK_STAIRS;
        assertSame(oak, oak.typed());
        assertSame(oak, oak.typed(Stairs.class));
        assertSame(oak, oak.typed(Directional.class));
        assertThrows(IllegalArgumentException.class, () -> oak.typed(org.bukkit.block.data.type.Chest.class));
        Stairs configured = oak.createBlockData(data -> data.setFacing(BlockFace.EAST));
        assertEquals(BlockFace.EAST, configured.getFacing());
        assertFalse(configured.isWaterlogged());
        assertTrue(oak.createBlockData("[waterlogged=true]").isWaterlogged());
        assertFalse(oak.createBlockData((String) null).isWaterlogged());

        assertSame(ItemMeta.class, ItemType.STONE.getItemMetaClass());
        assertSame(PotionMeta.class, ItemType.POTION.getItemMetaClass());
        assertSame(ItemType.POTION, ItemType.POTION.typed(PotionMeta.class));
        assertThrows(IllegalArgumentException.class, () -> ItemType.STONE.typed(PotionMeta.class));
        var potion = ItemType.POTION.createItemStack(meta -> meta.setBasePotionType(PotionType.SWIFTNESS));
        assertEquals(PotionType.SWIFTNESS, ((PotionMeta) potion.getItemMeta()).getBasePotionType());
        var stack = ItemType.STONE.createItemStack(3, meta -> meta.setDisplayName("typed"));
        assertEquals(3, stack.getAmount());
        assertEquals("typed", stack.getItemMeta().getDisplayName());
        assertFalse(ItemType.STONE.createItemStack(2, null).hasItemMeta());
        assertEquals(1, ItemType.STONE.createItemStack(null).getAmount());
    }

    @Test
    void blockTypeFactsComeFromTheCore() {
        assertTrue(Material.STONE.isSolid());
        assertFalse(Material.AIR.isSolid());
        assertEquals(1.5f, Material.STONE.getHardness());
        assertEquals(6f, Material.STONE.getBlastResistance());
        assertEquals(0.6f, Material.STONE.getSlipperiness());
        assertTrue(Material.OAK_PLANKS.isBurnable());
        assertTrue(Material.OAK_PLANKS.isFlammable());
        assertTrue(Material.SAND.hasGravity());
        assertTrue(Material.OAK_DOOR.isInteractable());
        assertTrue(Material.STONE.isOccluding());
        assertNotNull(Material.STONE.asBlockType().getBlockDataClass());
    }

    @Test
    void itemTypeFactsComeFromTheCore() {
        assertTrue(Material.BREAD.isEdible());
        assertFalse(Material.STONE.isEdible());
        assertTrue(Material.COAL.isFuel());
        assertEquals(0.65f, Material.WHEAT.getCompostChance());
        assertTrue(Material.WHEAT.isCompostable());
        assertEquals(Material.BOWL, Material.MUSHROOM_STEW.getCraftingRemainingItem());
        assertNull(Material.STONE.getCraftingRemainingItem());
        assertNotNull(Material.DIAMOND_SWORD.asItemType().getItemMetaClass());
    }

    @Test
    void standaloneInventoriesOfOtherTypesHoldItems() {
        var hopper = org.bukkit.Bukkit.createInventory(null, org.bukkit.event.inventory.InventoryType.HOPPER, "H");
        assertEquals(5, hopper.getSize());
        hopper.setItem(2, new org.bukkit.inventory.ItemStack(Material.STONE, 3));
        assertEquals(3, hopper.getItem(2).getAmount());
        assertEquals(org.bukkit.event.inventory.InventoryType.HOPPER, hopper.getType());
    }

    @Test
    void hopperAndDispenserInventoriesAreCoreContainersPlayersCanOpen() {
        var p = join("Alice");
        var player = bukkit(p);
        for (var type : java.util.List.of(org.bukkit.event.inventory.InventoryType.HOPPER, org.bukkit.event.inventory.InventoryType.DISPENSER,
                org.bukkit.event.inventory.InventoryType.DROPPER)) {
            var inv = org.bukkit.Bukkit.createInventory(null, type, "Mine " + type);
            assertEquals(type.getDefaultSize(), inv.getSize());
            assertEquals(type, inv.getType());
            inv.setItem(1, new org.bukkit.inventory.ItemStack(Material.APPLE, 2));
            var core = fake.containers.get(((McsInventory) inv).id);
            assertNotNull(core, "the container lives in the core");
            assertEquals(type.getDefaultSize(), core.length);
            assertNotNull(core[1]);
            var view = player.openInventory(inv);
            assertSame(inv, view.getTopInventory());
            assertEquals(((McsInventory) inv).id, p.openContainer, "the core opened that container for the player");
            player.closeInventory();
        }
    }
}
