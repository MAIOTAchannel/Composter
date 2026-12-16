package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.Color;
import org.bukkit.DyeColor;
import org.bukkit.GameRule;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.Particle;
import org.bukkit.block.Sign;
import org.bukkit.block.sign.Side;
import org.bukkit.inventory.ItemStack;
import org.junit.jupiter.api.Test;

/** The eighteenth batch: sign states, particles, client resends, plugin messages, resource packs and the PVP rule. */
class Api18Test extends Env {
    private Sign sign(int x, int y, int z, Material type) {
        fake.blocks.put(java.util.List.of(x, y, z), BlockIds.defaultState(type));
        return (Sign) server.getWorlds().get(0).getBlockAt(x, y, z).getState();
    }

    private String lastCall(String op) {
        for (int i = fake.extCalls.size() - 1; i >= 0; i--) if (fake.extCalls.get(i).startsWith(op + " ")) return fake.extCalls.get(i);
        return null;
    }

    // ---- signs ----

    @Test
    void aSignStateReadsAndWritesBothSides() {
        Sign s = sign(4, 70, 5, Material.OAK_SIGN);
        assertArrayEquals(new String[] {"", "", "", ""}, s.getLines());
        assertTrue(s.isEditable());
        assertFalse(s.isWaxed());
        assertEquals(DyeColor.BLACK, s.getColor());
        s.setLine(0, "hello");
        s.setLine(1, null);
        s.getSide(Side.BACK).setLine(2, "behind");
        s.getSide(Side.BACK).setColor(DyeColor.RED);
        s.getSide(Side.BACK).setGlowingText(true);
        s.setColor(DyeColor.BLUE);
        s.setGlowingText(true);
        s.setWaxed(true);
        assertFalse(s.isEditable());
        assertEquals("hello", s.getLine(0));
        assertEquals("", s.getLine(1));
        assertThrows(IndexOutOfBoundsException.class, () -> s.setLine(4, "x"));
        assertThrows(IndexOutOfBoundsException.class, () -> s.getLine(-1));
        assertThrows(IllegalArgumentException.class, () -> s.setColor(null));
        assertThrows(IllegalArgumentException.class, () -> s.getSide(null));
        assertNull(lastCall("sign_set"), "nothing is written before update()");
        assertTrue(s.update());
        String[] stored = fake.signs.get("4,70,5");
        assertArrayEquals(new String[] {"hello", "", "", "", "", "", "behind", "", "11", "1", String.valueOf(DyeColor.RED.ordinal()), "1", "1"}, stored);
        Sign again = (Sign) server.getWorlds().get(0).getBlockAt(4, 70, 5).getState();
        assertEquals("hello", again.getLine(0));
        assertEquals("behind", again.getSide(Side.BACK).getLine(2));
        assertEquals(DyeColor.BLUE, again.getColor());
        assertTrue(again.isWaxed() && again.isGlowingText());
        assertSame(again.getSide(Side.FRONT), again.getSide(Side.FRONT));
        assertEquals(DyeColor.RED, again.getSide(Side.BACK).getColor());
        assertNull(again.getAllowedEditor());
    }

    @Test
    void aHangingSignAndTheTargetSide() {
        Sign hanging = sign(1, 70, 1, Material.OAK_HANGING_SIGN);
        assertNotNull(hanging.getSide(Side.FRONT));
        Sign wall = sign(2, 70, 2, Material.OAK_WALL_SIGN);
        // The default wall sign faces north: a player to its north reads the front, one to the south the back.
        org.bukkit.entity.Player p = bukkit(join("Reader"));
        assertNotNull(wall.getTargetSide(p));
        assertThrows(IllegalArgumentException.class, () -> wall.getTargetSide(null));
    }

    @Test
    void aStateThatIsNotASignStaysAnOrdinaryState() {
        fake.blocks.put(java.util.List.of(0, 70, 0), BlockIds.defaultState(Material.STONE));
        assertFalse(server.getWorlds().get(0).getBlockAt(0, 70, 0).getState() instanceof Sign);
    }

    // ---- particles ----

    @Test
    void worldParticlesGoToEveryoneInRangeAndPlayerParticlesToThePlayer() {
        var world = server.getWorlds().get(0);
        world.spawnParticle(Particle.FLAME, new Location(world, 1, 65, 2), 5);
        assertEquals("spawn_particle * flame  1.0 65.0 2.0 0.0 0.0 0.0 1.0 5 0", lastCall("spawn_particle"));
        world.spawnParticle(Particle.SMOKE, 1, 2, 3, 4, 0.1, 0.2, 0.3, 0.5);
        assertEquals("spawn_particle * smoke  1.0 2.0 3.0 0.1 0.2 0.3 0.5 4 0", lastCall("spawn_particle"));
        world.spawnParticle(Particle.DUST, 0, 0, 0, 1, 0, 0, 0, 1, new Particle.DustOptions(Color.fromRGB(255, 0, 0), 1.5f), true);
        assertEquals("spawn_particle * dust {color:16711680,scale:1.5f} 0.0 0.0 0.0 0.0 0.0 0.0 1.0 1 1", lastCall("spawn_particle"));
        world.spawnParticle(Particle.DUST_COLOR_TRANSITION, new Location(world, 0, 0, 0), 1,
                new Particle.DustTransition(Color.RED, Color.BLUE, 2f));
        assertTrue(lastCall("spawn_particle").contains("{from_color:16711680,to_color:255,scale:2.0f}"));
        world.spawnParticle(Particle.BLOCK, new Location(world, 0, 0, 0), 3, Material.OAK_STAIRS.createBlockData("[facing=north,half=top]"));
        assertTrue(lastCall("spawn_particle").contains("{block_state:{Name:\"minecraft:oak_stairs\",Properties:{"), lastCall("spawn_particle"));
        world.spawnParticle(Particle.ITEM, new Location(world, 0, 0, 0), 3, new ItemStack(Material.APPLE, 2));
        assertTrue(lastCall("spawn_particle").contains("{item:{id:\"minecraft:apple\",count:2}}"));
        world.spawnParticle(Particle.ENTITY_EFFECT, new Location(world, 0, 0, 0), 3, Color.fromARGB(255, 1, 2, 3));
        assertTrue(lastCall("spawn_particle").contains("{color:" + Color.fromARGB(255, 1, 2, 3).asARGB() + "}"));
        // The data must have the type the particle declares.
        assertThrows(IllegalArgumentException.class, () -> world.spawnParticle(Particle.FLAME, new Location(world, 0, 0, 0), 1, "no"));
        assertThrows(IllegalArgumentException.class, () -> world.spawnParticle(Particle.FLAME, (Location) null, 1));
        assertThrows(IllegalArgumentException.class, () -> world.spawnParticle(null, 0, 0, 0, 1));

        var alice = join("Alice");
        var p = bukkit(alice);
        p.spawnParticle(Particle.HEART, new Location(world, 5, 66, 5), 2, 0.5, 0.5, 0.5);
        assertEquals("spawn_particle " + alice.uuid + " heart  5.0 66.0 5.0 0.5 0.5 0.5 1.0 2 0", lastCall("spawn_particle"));
        p.spawnParticle(Particle.HEART, 5, 66, 5, 2, 0, 0, 0, 0, null, true);
        assertTrue(lastCall("spawn_particle").endsWith(" 0.0 2 1"));
    }

    // ---- client resends, plugin messages and resource packs ----

    @Test
    void healthExperienceAndInventoryAreResent() {
        var alice = join("Alice");
        var p = bukkit(alice);
        p.sendHealthUpdate(5.5, 7, 2.5f);
        assertEquals("send_health " + alice.uuid + " 5.5 7 2.5", lastCall("send_health"));
        p.sendHealthUpdate(500, 7, 2.5f);
        assertTrue(lastCall("send_health").contains(" " + p.getMaxHealth() + " 7 "), "clamped to the maximum health");
        p.sendHealthUpdate();
        assertTrue(lastCall("send_health").startsWith("send_health " + alice.uuid + " " + p.getHealth()));
        p.sendExperienceChange(0.25f, 12);
        assertTrue(lastCall("send_experience").startsWith("send_experience " + alice.uuid + " 0.25 12 "));
        p.sendExperienceChange(0.5f);
        assertTrue(lastCall("send_experience").startsWith("send_experience " + alice.uuid + " 0.5 "));
        assertThrows(IllegalArgumentException.class, () -> p.sendExperienceChange(1.5f));
        assertThrows(IllegalArgumentException.class, () -> p.sendExperienceChange(0.5f, -1));
        p.updateInventory();
        assertEquals("resend_inventory " + alice.uuid, lastCall("resend_inventory"));
    }

    @Test
    void pluginMessagesNeedTheClientsRegistration() {
        var alice = join("Alice");
        var p = bukkit(alice);
        server.getMessenger().registerOutgoingPluginChannel(plugin, "mcs:test");
        p.sendPluginMessage(plugin, "mcs:test", new byte[] {1, (byte) 0xAB});
        assertNull(lastCall("plugin_message"), "the client has not registered the channel");
        p.pluginChannel("mcs:test", true);
        p.sendPluginMessage(plugin, "mcs:test", new byte[] {1, (byte) 0xAB});
        assertEquals("plugin_message " + alice.uuid + " mcs:test 01ab", lastCall("plugin_message"));
        assertThrows(org.bukkit.plugin.messaging.ChannelNotRegisteredException.class, () -> p.sendPluginMessage(plugin, "mcs:other", new byte[0]));
    }

    @Test
    void legacyResourcePacksAreTheSameAsAddedOnes() {
        var alice = join("Alice");
        var p = bukkit(alice);
        p.setResourcePack("https://example.org/pack.zip", new byte[20], "Please", true);
        String call = lastCall("resource_pack");
        assertTrue(call.contains(" https://example.org/pack.zip ") && call.endsWith(" 1 Please"), call);
        p.setResourcePack("https://example.org/pack.zip");
        assertTrue(lastCall("resource_pack").endsWith(" 0 "));
        assertThrows(IllegalArgumentException.class, () -> p.setResourcePack((String) null));
        assertThrows(IllegalArgumentException.class, () -> p.setResourcePack("https://example.org/pack.zip", new byte[3]));
    }

    // ---- the deprecated player views of scoreboards ----

    @Test
    void scoreboardEntriesAreAlsoOfflinePlayers() {
        var board = server.getScoreboardManager().getNewScoreboard();
        var objective = board.registerNewObjective("kills", org.bukkit.scoreboard.Criteria.DUMMY, "Kills");
        objective.getScore("Steve").setScore(3);
        var team = board.registerNewTeam("red");
        team.addEntry("Alex");
        assertEquals(java.util.Set.of("Steve"), names(board.getPlayers()));
        assertEquals(java.util.Set.of("Alex"), names(team.getPlayers()));
        assertEquals("Steve", objective.getScore("Steve").getPlayer().getName());
    }

    private static java.util.Set<String> names(java.util.Set<org.bukkit.OfflinePlayer> players) {
        var out = new java.util.HashSet<String>();
        for (var p : players) out.add(p.getName());
        return out;
    }

    // ---- the PVP rule ----

    @Test
    void pvpFollowsTheGameRule() {
        var world = server.getWorlds().get(0);
        assertTrue(world.getPVP());
        world.setPVP(false);
        assertEquals("false", fake.boolRules.get("minecraft:pvp"));
        assertFalse(world.getPVP());
        assertTrue(world.getGameRuleValue(GameRule.PVP) == Boolean.FALSE);
    }
}
