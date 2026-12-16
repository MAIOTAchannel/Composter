package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.UUID;

import org.bukkit.DyeColor;
import org.bukkit.entity.AbstractHorse;
import org.bukkit.entity.Animals;
import org.bukkit.entity.Bee;
import org.bukkit.entity.Cat;
import org.bukkit.entity.Creeper;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Pig;
import org.bukkit.entity.Slime;
import org.bukkit.entity.Villager;
import org.bukkit.entity.Wolf;
import org.bukkit.entity.Zombie;
import org.junit.jupiter.api.Test;

/** The species state of the typed entity interfaces (ageing, taming, creepers, villagers ...) through the core's mob_prop. */
class MobPropsTest extends Env {
    private Entity entity(String type) {
        int id = fake.addWorldEntity(type, true);
        return server.getWorlds().get(0).getEntities().stream().filter(e -> e.getEntityId() == id).findFirst().orElseThrow();
    }

    private String prop(Entity e, String key) {
        return fake.mobProps.get(e.getEntityId() + " " + key);
    }

    @Test
    void catAndWolfVariantsRoundTripByKeyNotByOrdinal() {
        org.bukkit.entity.Cat cat = (org.bukkit.entity.Cat) entity("minecraft:cat");
        Wolf wolf = (Wolf) entity("minecraft:wolf");
        assertEquals(11, org.bukkit.Registry.CAT_VARIANT.stream().count());
        assertEquals(9, org.bukkit.Registry.WOLF_VARIANT.stream().count());
        for (org.bukkit.entity.Cat.Type type : org.bukkit.Registry.CAT_VARIANT) {
            cat.setCatType(type);
            assertSame(type, cat.getCatType());
            assertEquals(type.getKey().toString(), prop(cat, "pet_variant"));
        }
        for (Wolf.Variant variant : org.bukkit.Registry.WOLF_VARIANT) {
            wolf.setVariant(variant);
            assertSame(variant, wolf.getVariant());
            assertEquals(variant.getKey().toString(), prop(wolf, "pet_variant"));
        }
        assertNull(org.bukkit.Registry.CAT_VARIANT.get(org.bukkit.NamespacedKey.minecraft("pale")));
        assertNull(org.bukkit.Registry.WOLF_VARIANT.get(org.bukkit.NamespacedKey.minecraft("tabby")));
        assertThrows(IllegalArgumentException.class, () -> cat.setCatType(null));
        assertThrows(IllegalArgumentException.class, () -> wolf.setVariant(null));
    }

    @Test
    void ageingFollowsCraftAgeable() {
        Wolf w = (Wolf) entity("minecraft:wolf");
        fake.mobProps.put(w.getEntityId() + " age", "0");
        assertTrue(w.isAdult());
        assertTrue(w.canBreed());
        w.setBaby();
        assertEquals("-24000", prop(w, "age"));
        assertFalse(w.isAdult());
        assertFalse(w.canBreed());
        w.setAdult();
        assertEquals("0", prop(w, "age"));
        w.setBreed(false);
        assertEquals("6000", prop(w, "age"));
        w.setBreed(true);
        assertEquals("0", prop(w, "age"));
        w.setAge(-100);
        assertEquals(-100, w.getAge());
        w.setAgeLock(true);
        assertTrue(w.getAgeLock());
        w.setAge(0);
        assertFalse(w.canBreed());
        UUID cause = UUID.randomUUID();
        ((Animals) w).setBreedCause(cause);
        assertEquals(cause, ((Animals) w).getBreedCause());
        ((Animals) w).setBreedCause(null);
        assertNull(((Animals) w).getBreedCause());
        fake.mobProps.put(w.getEntityId() + " love", "0");
        assertFalse(w.isLoveMode());
        w.setLoveModeTicks(600);
        assertTrue(w.isLoveMode());
        assertEquals(600, w.getLoveModeTicks());
        assertThrows(IllegalArgumentException.class, () -> w.setLoveModeTicks(-1));
        Zombie z = (Zombie) entity("minecraft:zombie");
        fake.mobProps.put(z.getEntityId() + " age", "0");
        z.setBaby(true);
        assertEquals("1", prop(z, "baby"));
    }

    @Test
    void tamingSittingAndCollars() {
        Wolf w = (Wolf) entity("minecraft:wolf");
        fake.mobProps.put(w.getEntityId() + " tamed", "0");
        assertFalse(w.isTamed());
        assertNull(w.getOwner());
        UUID owner = UUID.fromString("5d1f3a52-77c4-4b0e-9a1d-0c2e4f6a8b10");
        w.setOwner(server.getOfflinePlayer(owner));
        assertEquals(owner.toString(), prop(w, "owner"));
        assertEquals(owner, w.getOwner().getUniqueId());
        w.setOwner(null);
        assertEquals("", prop(w, "owner"));
        w.setTamed(true);
        assertTrue(w.isTamed());
        w.setSitting(true);
        assertTrue(w.isSitting());
        w.setCollarColor(DyeColor.BLUE);
        assertEquals(DyeColor.BLUE, w.getCollarColor());
        Cat c = (Cat) entity("minecraft:cat");
        c.setCollarColor(DyeColor.LIME);
        assertEquals(DyeColor.LIME, c.getCollarColor());
        assertThrows(NullPointerException.class, () -> c.setCollarColor(null));
        Pig p = (Pig) entity("minecraft:pig");
        p.setSaddle(true);
        assertTrue(p.hasSaddle());
        AbstractHorse h = (AbstractHorse) entity("minecraft:horse");
        h.setDomestication(40);
        assertEquals(40, h.getDomestication());
        assertEquals(100, h.getMaxDomestication());
        assertThrows(IllegalArgumentException.class, () -> h.setDomestication(101));
    }

    @Test
    void creeperVillagerSlimeAndBee() {
        Creeper c = (Creeper) entity("minecraft:creeper");
        c.setPowered(true);
        c.setMaxFuseTicks(45);
        c.setExplosionRadius(5);
        c.setFuseTicks(7);
        c.ignite();
        assertTrue(c.isPowered());
        assertEquals(45, c.getMaxFuseTicks());
        assertEquals(5, c.getExplosionRadius());
        assertEquals(7, c.getFuseTicks());
        assertEquals("1", prop(c, "ignited"));
        Villager v = (Villager) entity("minecraft:villager");
        fake.mobProps.put(v.getEntityId() + " profession", "none");
        assertEquals(Villager.Profession.NONE, v.getProfession());
        v.setProfession(Villager.Profession.LIBRARIAN);
        assertEquals("librarian", prop(v, "profession"));
        assertEquals(Villager.Profession.LIBRARIAN, v.getProfession());
        v.setVillagerType(Villager.Type.SNOW);
        assertEquals(Villager.Type.SNOW, v.getVillagerType());
        v.setVillagerLevel(4);
        v.setVillagerExperience(12);
        assertEquals(4, v.getVillagerLevel());
        assertEquals(12, v.getVillagerExperience());
        assertThrows(IllegalArgumentException.class, () -> v.setVillagerLevel(0));
        assertThrows(IllegalArgumentException.class, () -> v.setVillagerExperience(-1));
        Slime s = (Slime) entity("minecraft:slime");
        s.setSize(4);
        assertEquals(4, s.getSize());
        assertThrows(IllegalArgumentException.class, () -> s.setSize(0));
        Bee b = (Bee) entity("minecraft:bee");
        b.setHasNectar(true);
        b.setHasStung(true);
        assertTrue(b.hasNectar() && b.hasStung());
    }

    @Test
    void customNamesLiveInTheCore() {
        Entity pig = entity("minecraft:pig");
        assertNull(pig.getCustomName());
        assertFalse(pig.isCustomNameVisible());
        pig.setCustomName("Dinnerbone");
        pig.setCustomNameVisible(true);
        assertEquals("Dinnerbone", prop(pig, "custom_name"));
        assertEquals("1", prop(pig, "custom_name_visible"));
        assertEquals("Dinnerbone", pig.getCustomName());
        assertTrue(pig.isCustomNameVisible());
        pig.setCustomName(null);
        pig.setCustomNameVisible(false);
        assertEquals("", prop(pig, "custom_name"));
        assertNull(pig.getCustomName());
        assertFalse(pig.isCustomNameVisible());
    }

    @Test
    void nonLivingEntitiesKeepTheirNameInTheCoreToo() {
        for (String type : new String[] {"minecraft:minecart", "minecraft:oak_boat", "minecraft:tnt", "minecraft:falling_block", "minecraft:end_crystal", "minecraft:experience_orb"}) {
            Entity e = entity(type);
            assertNull(e.getCustomName(), type);
            assertFalse(e.isCustomNameVisible(), type);
            e.setCustomName("Cart");
            e.setCustomNameVisible(true);
            assertEquals("Cart", fake.mobProps.get(e.getEntityId() + " custom_name"), type);
            assertEquals("1", fake.mobProps.get(e.getEntityId() + " custom_name_visible"), type);
            assertEquals("Cart", e.getCustomName(), type);
            assertTrue(e.isCustomNameVisible(), type);
            e.setCustomName(null);
            e.setCustomNameVisible(false);
            assertNull(e.getCustomName(), type);
            assertFalse(e.isCustomNameVisible(), type);
        }
    }
}
