package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.NamespacedKey;
import org.bukkit.attribute.Attribute;
import org.bukkit.attribute.AttributeInstance;
import org.bukkit.attribute.AttributeModifier;
import org.bukkit.entity.Player;
import org.bukkit.event.inventory.PrepareItemCraftEvent;
import org.bukkit.inventory.CraftingInventory;
import org.bukkit.inventory.EquipmentSlotGroup;
import org.bukkit.inventory.ItemStack;
import org.bukkit.Material;
import org.junit.jupiter.api.Test;

/** Player attributes (base, modifiers and the vanilla formula in the core) and the detached crafting inventory. */
class PlayerAttributesTest extends Env {
    private static AttributeModifier mod(String id, double amount, AttributeModifier.Operation op) {
        return new AttributeModifier(new NamespacedKey("test", id), amount, op, EquipmentSlotGroup.ANY);
    }

    @Test
    void playerAttributesAreBackedByTheCore() {
        var alice = join("Alice");
        Player p = bukkit(alice);
        AttributeInstance speed = p.getAttribute(Attribute.MOVEMENT_SPEED);
        assertNotNull(speed);
        assertEquals(0.1, speed.getValue(), 1e-9);
        assertEquals(0.1, speed.getDefaultValue(), 1e-9);
        speed.setBaseValue(0.2);
        assertEquals(0.2, fake.playerBase.get(p.getUniqueId() + ":movement_speed"));
        AttributeModifier boost = mod("boost", 0.5, AttributeModifier.Operation.ADD_SCALAR);
        speed.addModifier(boost);
        assertEquals(0.3, speed.getValue(), 1e-9);
        assertEquals(1, speed.getModifiers().size());
        assertThrows(IllegalArgumentException.class, () -> speed.addModifier(boost));
        speed.addModifier(mod("total", 1.0, AttributeModifier.Operation.MULTIPLY_SCALAR_1));
        assertEquals(0.6, speed.getValue(), 1e-9);
        speed.removeModifier(boost);
        assertEquals(0.4, speed.getValue(), 1e-9);
        assertNotNull(p.getAttribute(Attribute.ARMOR_TOUGHNESS));
        assertNotNull(p.getAttribute(Attribute.SCALE));
        assertNotNull(p.getAttribute(Attribute.BLOCK_INTERACTION_RANGE));
        assertNull(p.getAttribute(Attribute.FLYING_SPEED));
    }

    @Test
    void maxHealthGoesThroughTheAttribute() {
        var alice = join("Alice");
        Player p = bukkit(alice);
        p.setMaxHealth(30);
        assertEquals(30.0, fake.playerBase.get(p.getUniqueId() + ":max_health"));
        p.resetMaxHealth();
        assertEquals(20.0, fake.playerBase.get(p.getUniqueId() + ":max_health"));
    }

    @Test
    void hungerRatesAreTheCores() {
        Player p = bukkit(join("Alice"));
        assertEquals(10, p.getSaturatedRegenRate());
        assertEquals(80, p.getUnsaturatedRegenRate());
        assertEquals(80, p.getStarvationRate());
        p.setStarvationRate(40);
        assertEquals(40, fake.hunger.get(p.getUniqueId())[2]);
        assertEquals(40, p.getStarvationRate());
        assertThrows(IllegalArgumentException.class, () -> p.setSaturatedRegenRate(0));
    }

    @Test
    void prepareCraftInventoryAnswersEveryInventoryMethod() {
        CraftingInventory inv = new PrepareCraftInventory(null, new ItemStack[4], null);
        assertEquals(5, inv.getSize());
        assertEquals(0, inv.firstEmpty());
        assertTrue(inv.isEmpty());
        inv.setMatrix(new ItemStack[] {new ItemStack(Material.OAK_PLANKS, 2), null, new ItemStack(Material.OAK_PLANKS, 1), null});
        assertEquals(1, inv.first(Material.OAK_PLANKS));
        assertTrue(inv.contains(Material.OAK_PLANKS, 3) || inv.containsAtLeast(new ItemStack(Material.OAK_PLANKS), 3));
        assertEquals(2, inv.all(Material.OAK_PLANKS).size());
        assertFalse(inv.isEmpty());
        assertTrue(inv.addItem(new ItemStack(Material.STICK, 5)).isEmpty());
        assertEquals(Material.STICK, inv.getItem(0).getType());
        inv.removeItem(new ItemStack(Material.OAK_PLANKS, 3));
        assertFalse(inv.contains(Material.OAK_PLANKS));
        inv.setResult(new ItemStack(Material.CHEST));
        assertEquals(Material.CHEST, inv.getResult().getType());
        inv.clear();
        assertTrue(inv.isEmpty());
        assertEquals(64, inv.getMaxStackSize());
        assertThrows(IndexOutOfBoundsException.class, () -> inv.getItem(9));
        assertNotNull(inv.getStorageContents());
        assertNotNull(inv.iterator());
    }
}
