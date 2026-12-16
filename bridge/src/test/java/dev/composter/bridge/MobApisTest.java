package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.attribute.Attribute;
import org.bukkit.attribute.AttributeInstance;
import org.bukkit.attribute.AttributeModifier;
import org.bukkit.block.Biome;
import org.bukkit.entity.Arrow;
import org.bukkit.entity.Entity;
import org.bukkit.entity.FallingBlock;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.SpectralArrow;
import org.bukkit.util.Vector;
import org.junit.jupiter.api.Test;

/** Mob attributes, World.setBiome, falling blocks and arrows (backed by the core through the backend). */
class MobApisTest extends Env {
    @Test
    void mobAttributesApplyModifiersAndReachTheCore() {
        
        int id = fake.addWorldEntity("minecraft:zombie", true);
        LivingEntity z = (LivingEntity) server.getWorlds().get(0).getEntities().stream().filter(e -> e.getEntityId() == id).findFirst().orElseThrow();
        AttributeInstance speed = z.getAttribute(Attribute.MOVEMENT_SPEED);
        assertNotNull(speed);
        assertEquals(1.0, speed.getValue());
        speed.setBaseValue(2.0);
        assertEquals(2.0, fake.attributes.get(id + ":movement_speed"));
        AttributeModifier mod = new AttributeModifier(new NamespacedKey("test", "boost"), 0.5, AttributeModifier.Operation.ADD_SCALAR, org.bukkit.inventory.EquipmentSlotGroup.ANY);
        speed.addModifier(mod);
        assertEquals(3.0, speed.getValue(), 1e-9);
        assertEquals(3.0, fake.attributes.get(id + ":movement_speed"), 1e-9);
        assertThrows(IllegalArgumentException.class, () -> speed.addModifier(mod));
        speed.removeModifier(mod);
        assertEquals(2.0, fake.attributes.get(id + ":movement_speed"), 1e-9);
        z.setMaxHealth(40);
        assertEquals(40.0, fake.attributes.get(id + ":max_health"));
        assertNull(z.getAttribute(Attribute.FLYING_SPEED));
    }

    @Test
    void worldSetBiomeAndFallingBlocksAndArrows() {
        
        server.getWorlds().get(0).setBiome(4, 70, 8, Biome.DESERT);
        assertEquals("minecraft:desert", fake.biomes.get("4,70,8"));
        FallingBlock fb = server.getWorlds().get(0).spawnFallingBlock(new Location(server.getWorlds().get(0), 1.5, 80, 2.5), Material.SAND.createBlockData());
        assertEquals("minecraft:falling_block", fb.getType().getKey().toString());
        Arrow a = server.getWorlds().get(0).spawnArrow(new Location(server.getWorlds().get(0), 0, 70, 0), new Vector(0, 1, 0), 2f, 0f);
        assertNotNull(a);
        SpectralArrow sa = server.getWorlds().get(0).spawnArrow(new Location(server.getWorlds().get(0), 0, 70, 0), new Vector(0, 1, 0), 2f, 0f, SpectralArrow.class);
        assertNotNull(sa);
    }
}
