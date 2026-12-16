package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.DyeColor;
import org.bukkit.Material;
import org.bukkit.block.CreatureSpawner;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Mob;
import org.bukkit.entity.Sheep;
import org.bukkit.entity.Snowman;
import org.junit.jupiter.api.Test;

/** Mob targets, species flags, spawner settings and raid changes, all through the core's ext channel. */
class SpeciesApiTest extends Env {
    private Entity entity(int id) {
        return server.getWorlds().get(0).getEntities().stream().filter(e -> e.getEntityId() == id).findFirst().orElseThrow();
    }

    @Test
    void carrierSlotsAreBoundToTheOriginalEntityAndCannotBeUsedAfterRemoval() {
        for (String kind : java.util.List.of("allay", "villager", "wandering_trader")) {
            var e = entity(fake.addWorldEntity("minecraft:" + kind, true));
            var inv = ((org.bukkit.inventory.InventoryHolder) e).getInventory();
            int size = kind.equals("allay") ? 1 : 8;
            assertEquals(size, inv.getSize());
            assertSame(e, inv.getHolder());
            assertThrows(IllegalStateException.class, inv::getContents);
            var slots = new CoreBackend.StackAnswer(java.util.Collections.nCopies(size, null), new String[0]);
            fake.stackAnswers.put("carrier_inventory", slots);
            assertTrue(inv.isEmpty());
            assertThrows(IndexOutOfBoundsException.class, () -> inv.clear(size));
            assertThrows(IllegalArgumentException.class, () -> inv.setContents(new org.bukkit.inventory.ItemStack[size + 1]));
            inv.clear();
            assertTrue(fake.extCalls.contains("carrier_inventory " + e.getEntityId() + " " + e.getUniqueId()
                    + " replace stacks=" + size));
            fake.stackAnswers.remove("carrier_inventory");
            assertThrows(IllegalStateException.class, () -> inv.clear(0));
        }
    }

    @Test
    void bothKindsOfMerchantUseTheCoreAndRejectInvalidRecipes() {
        for (String kind : java.util.List.of("villager", "wandering_trader")) {
            var npc = (org.bukkit.entity.AbstractVillager) entity(fake.addWorldEntity("minecraft:" + kind, true));
            fake.stackAnswers.remove("npc_offers");
            assertThrows(IllegalStateException.class, npc::getRecipes);
            fake.stackAnswers.put("npc_offers", new CoreBackend.StackAnswer(java.util.List.of(), new String[0]));
            assertFalse(npc.isTrading());
            assertNull(npc.getTrader());
            assertThrows(UnsupportedOperationException.class, () -> npc.getRecipes().clear());
            assertThrows(IndexOutOfBoundsException.class, () -> npc.getRecipe(0));
            var invalid = new org.bukkit.inventory.MerchantRecipe(new org.bukkit.inventory.ItemStack(Material.STONE), 2);
            assertThrows(IllegalArgumentException.class, () -> npc.setRecipes(java.util.List.of(invalid)));
            assertThrows(IllegalArgumentException.class, () -> npc.setRecipes(null));
            npc.setRecipes(java.util.List.of());
            assertTrue(fake.extCalls.contains("npc_offers " + npc.getEntityId() + " " + npc.getUniqueId() + " set stacks=0"));
            fake.stackAnswers.put("npc_offers", new CoreBackend.StackAnswer(java.util.List.of(), new String[] {"3"}));
            assertEquals(3, npc.getRecipeCount());
            assertThrows(IndexOutOfBoundsException.class, () -> npc.setRecipe(3, invalid));
        }
    }

    @Test
    void allayUsesLiveResultsAndRejectsAbsentOrForeignJukeboxes() {
        int id = fake.addWorldEntity("minecraft:allay", true);
        var allay = (org.bukkit.entity.Allay) entity(id);
        String stem = "allay " + id + " " + allay.getUniqueId() + " ";
        fake.extCalls.clear();
        fake.callAnswers.put("allay", new String[0]);
        allay.setDuplicationCooldown(-10000000000L);
        assertTrue(fake.extCalls.contains(stem + "setDuplicationCooldown -10000000000"));
        fake.callAnswers.put("allay", new String[] {"-10"});
        assertEquals(-10L, allay.getDuplicationCooldown());
        fake.callAnswers.put("allay", new String[] {"not_jukebox"});
        var pos = new org.bukkit.Location(allay.getWorld(), -0.5, 70.1, 8.9);
        assertThrows(IllegalArgumentException.class, () -> allay.startDancing(pos));
        assertTrue(fake.extCalls.contains(stem + "startDancing -1 70 8"));
        assertThrows(IllegalArgumentException.class, () -> allay.startDancing(null));
        assertThrows(IllegalArgumentException.class, () -> allay.startDancing(new org.bukkit.Location(null, 0, 0, 0)));
        fake.callAnswers.put("allay", new String[] {"-1", "70", "8"});
        assertEquals(pos.getBlock().getLocation(), allay.getJukebox());
        fake.callAnswers.put("allay", new String[0]);
        assertNull(allay.getJukebox());
        assertThrows(IllegalStateException.class, allay::canDuplicate);
        fake.callAnswers.put("allay", null);
        assertThrows(IllegalStateException.class, allay::isDancing);
        assertThrows(IllegalStateException.class, allay::resetDuplicationCooldown);
    }

    @Test
    void goatFlagsAlwaysReadTheCoreAndDoNotMaskRemovedEntities() {
        int id = fake.addWorldEntity("minecraft:goat", true);
        var goat = (org.bukkit.entity.Goat) entity(id);
        String uuid = goat.getUniqueId().toString();
        fake.extCalls.clear();
        goat.setLeftHorn(false);
        goat.setRightHorn(true);
        goat.setScreaming(true);
        assertTrue(fake.extCalls.contains("set_mob_flag " + id + " HasLeftHorn 0 " + uuid));
        assertTrue(fake.extCalls.contains("set_mob_flag " + id + " HasRightHorn 1 " + uuid));
        assertTrue(fake.extCalls.contains("set_mob_flag " + id + " IsScreamingGoat 1 " + uuid));
        fake.callAnswers.put("mob_flag", new String[] {"1"});
        assertTrue(goat.hasLeftHorn());
        fake.callAnswers.put("mob_flag", new String[] {"0"});
        assertFalse(goat.hasRightHorn());
        assertFalse(goat.isScreaming());
        for (String key : new String[] {"HasLeftHorn", "HasRightHorn", "IsScreamingGoat"}) {
            assertTrue(fake.extCalls.contains("mob_flag " + id + " " + key + " " + uuid));
        }
        assertTrue(fake.extCalls.stream().noneMatch(s -> s.contains("entity_data")));
        fake.callAnswers.put("mob_flag", new String[0]);
        fake.callAnswers.put("set_mob_flag", null);
        assertThrows(IllegalStateException.class, goat::hasLeftHorn);
        assertThrows(IllegalStateException.class, () -> goat.setLeftHorn(true));
    }

    @Test
    void anUnspawnedGoatUsesVanillaDefaultsWithoutCallingTheCore() {
        var goat = (org.bukkit.entity.Goat) Entities.detached(server, "minecraft:goat", new Dto.Pos(0, 64, 0), true);
        fake.extCalls.clear();
        assertTrue(goat.hasLeftHorn() && goat.hasRightHorn());
        assertFalse(goat.isScreaming());
        goat.setRightHorn(false);
        goat.setScreaming(true);
        assertTrue(goat.hasLeftHorn() && !goat.hasRightHorn() && goat.isScreaming());
        assertTrue(fake.extCalls.isEmpty());
    }

    @Test
    void sheepFlagsAndMobTargetGoThroughTheCore() {
        int id = fake.addWorldEntity("minecraft:sheep", true);
        Sheep sheep = (Sheep) entity(id);
        fake.callAnswers.put("mob_flag", new String[] {"1"});
        assertTrue(sheep.isSheared());
        sheep.setSheared(false);
        sheep.setColor(DyeColor.RED);
        assertTrue(fake.extCalls.contains("set_mob_flag " + id + " sheared 0"));
        assertTrue(fake.extCalls.contains("set_mob_flag " + id + " color 14"));
        fake.callAnswers.put("mob_target", new String[0]);
        assertNull(((Mob) sheep).getTarget());
        int sid = fake.addWorldEntity("minecraft:snow_golem", true);
        fake.callAnswers.put("mob_flag", new String[] {"0"});
        assertTrue(((Snowman) entity(sid)).isDerp());
    }

    @Test
    void spawnerStateReadsAndWritesBack() {
        fake.callAnswers.put("spawner_get", new String[] {"20", "200", "800", "4", "6", "16", "4", "minecraft:zombie"});
        server.getWorlds().get(0).getBlockAt(3, 64, 3).setType(Material.SPAWNER);
        CreatureSpawner s = (CreatureSpawner) server.getWorlds().get(0).getBlockAt(3, 64, 3).getState();
        assertEquals(EntityType.ZOMBIE, s.getSpawnedType());
        assertEquals(800, s.getMaxSpawnDelay());
        s.setSpawnCount(7);
        s.setSpawnedType(EntityType.SKELETON);
        assertThrows(IllegalArgumentException.class, () -> s.setMinSpawnDelay(900));
        s.update();
        assertTrue(fake.extCalls.contains("spawner_set 3 64 3 count 7"));
        assertTrue(fake.extCalls.contains("spawner_set 3 64 3 entity minecraft:skeleton"));
    }
}