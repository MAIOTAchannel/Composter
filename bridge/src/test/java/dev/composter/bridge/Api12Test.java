package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.net.URI;

import org.bukkit.Material;
import org.bukkit.ServerLinks;
import org.bukkit.block.BlockFace;
import org.bukkit.entity.LivingEntity;
import org.bukkit.generator.ChunkGenerator.ChunkData;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;
import org.junit.jupiter.api.Test;

/** The twelfth API round: recipes, maps, server links, chunk data, mob equipment and the player extras. */
class Api12Test extends Env {
    @Test
    void serverLinksKeepTheirOrderAndGoToThePlayerOnTheWire() {
        ServerLinks links = server.getServerLinks();
        links.addLink(ServerLinks.Type.WEBSITE, URI.create("https://example.org"));
        links.addLink("Rules", URI.create("https://example.org/rules"));
        assertEquals(2, links.getLinks().size());
        assertEquals(ServerLinks.Type.WEBSITE, links.getLink(ServerLinks.Type.WEBSITE).getType());
        FakeBackend.P p = join("linked");
        bukkit(p).sendLinks(links);
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("server_links " + p.uuid + " 6  https://example.org ")),
                fake.extCalls.toString());
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.contains(" Rules https://example.org/rules")));
        links.removeLink(links.getLinks().get(0));
        assertEquals(1, links.getLinks().size());
    }

    @Test
    void chunkDataHoldsTheBlocksAPluginPlaces() {
        ChunkData data = server.createChunkData(server.getWorlds().get(0));
        data.setBlock(1, 5, 2, Material.STONE);
        data.setRegion(0, 10, 0, 2, 12, 2, Material.DIRT);
        assertEquals(Material.STONE, data.getType(1, 5, 2));
        assertEquals(Material.DIRT, data.getType(1, 11, 1));
        assertEquals(Material.AIR, data.getType(15, 0, 15));
        assertEquals(Material.AIR, data.getType(16, 0, 0));
    }

    @Test
    void mobEquipmentIsKeptAndReachesThePlayers() {
        FakeBackend.P p = join("watcher");
        int id = fake.addWorldEntity("minecraft:zombie", true);
        LivingEntity z = (LivingEntity) server.getWorlds().get(0).getEntities().stream().filter(e -> e.getEntityId() == id).findFirst().orElseThrow();
        z.getEquipment().setHelmet(new ItemStack(Material.IRON_HELMET));
        assertEquals(Material.IRON_HELMET, z.getEquipment().getHelmet().getType());
        assertEquals(Material.AIR, z.getEquipment().getBoots().getType());
        assertEquals(0.085f, z.getEquipment().getHelmetDropChance());
        z.getEquipment().setHelmetDropChance(1f);
        assertEquals(1f, z.getEquipment().getItem(EquipmentSlot.HEAD) == null ? 0f : z.getEquipment().getHelmetDropChance());
        z.getEquipment().clear();
        assertEquals(Material.AIR, z.getEquipment().getHelmet().getType());
    }

    @Test
    void theExtraPlayerCallsReachTheCore() {
        FakeBackend.P p = join("extras");
        McsPlayer player = bukkit(p);
        player.remove();
        assertTrue(fake.extCalls.contains("player_remove " + p.uuid));
        player.sendPotionEffectChangeRemove(player, org.bukkit.potion.PotionEffectType.SPEED);
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("fake_effect_remove " + p.uuid) && c.endsWith(" speed")));
        player.addResourcePack(java.util.UUID.randomUUID(), "https://example.org/pack.zip", new byte[20], "Hello", true);
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("resource_pack " + p.uuid) && c.contains(" 1 Hello")));
        assertThrows(IllegalArgumentException.class, () -> player.addResourcePack(java.util.UUID.randomUUID(), "u", new byte[3], null, false));
    }

    @Test
    void boneMealGrowsOnlyAgeBasedCrops() {
        assertFalse(server.getWorlds().get(0).getBlockAt(0, 64, 0).applyBoneMeal(BlockFace.UP));
    }

    @Test
    void recipesAreSentToTheCoreAndPluginOnesJoinTheOverlay() {
        org.bukkit.NamespacedKey key = new org.bukkit.NamespacedKey("zzz", "bridge_test");
        org.bukkit.inventory.ShapelessRecipe recipe = new org.bukkit.inventory.ShapelessRecipe(key, new ItemStack(Material.DIAMOND, 2));
        recipe.addIngredient(Material.DIRT);
        fake.callAnswers.put("recipe_add_shapeless", new String[0]);
        assertTrue(server.addRecipe(recipe));
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("recipe_add_shapeless zzz:bridge_test ")), fake.extCalls.toString());
        assertTrue(server.removeRecipe(key));
        assertTrue(fake.extCalls.contains("recipe_remove zzz:bridge_test"));
    }

    @Test
    void flightAndSignEditsAreEventsAPluginCanCancel() {
        var alice = join("Alice");
        var flight = listen(org.bukkit.event.player.PlayerToggleFlightEvent.class, e -> e.setCancelled(true));
        assertEquals(Bridge.CANCELLED, Bridge.onRich("toggle_flight", new String[] {alice.uuid.toString()}, new double[] {1},
                Codec.encodeStacks(new java.util.ArrayList<>()).ints(), Codec.encodeStacks(new java.util.ArrayList<>()).strs(), new Object[2]));
        assertTrue(flight.get(0).isFlying());
        var sign = listen(org.bukkit.event.block.SignChangeEvent.class);
        assertEquals(0, Bridge.onRich("sign_change", new String[] {alice.uuid.toString(), "1", "a", "b", "", "d"}, new double[] {1, 64, 2},
                Codec.encodeStacks(new java.util.ArrayList<>()).ints(), Codec.encodeStacks(new java.util.ArrayList<>()).strs(), new Object[2]));
        assertEquals("b", sign.get(0).getLine(1));
        assertEquals(org.bukkit.block.sign.Side.FRONT, sign.get(0).getSide());
    }
}