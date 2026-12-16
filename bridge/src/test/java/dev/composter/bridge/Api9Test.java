package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.Color;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Sound;
import org.bukkit.World;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Player;
import org.bukkit.entity.memory.MemoryKey;
import org.bukkit.util.Vector;
import org.junit.jupiter.api.Test;

/** The ninth API round: sounds, waypoints, memories, input, shoulders, locate, projectiles, snapshots, tick manager. */
class Api9Test extends Env {
    private LivingEntity zombie() {
        int id = fake.addWorldEntity("minecraft:zombie", true);
        return (LivingEntity) server.getWorlds().get(0).getEntities().stream().filter(e -> e.getEntityId() == id).findFirst().orElseThrow();
    }

    @Test
    void entitySoundsFollowTheVanillaRegistry() {
        LivingEntity z = zombie();
        assertEquals(NamespacedKey.minecraft("entity.zombie.hurt"), z.getHurtSound().getKey());
        assertEquals(NamespacedKey.minecraft("entity.zombie.death"), z.getDeathSound().getKey());
        // The zombie has no sound of its own for these: the generic ones of LivingEntity.
        assertEquals(NamespacedKey.minecraft("entity.generic.swim"), z.getSwimSound().getKey());
        assertEquals(NamespacedKey.minecraft("entity.generic.splash"), z.getSwimSplashSound().getKey());
        assertEquals(NamespacedKey.minecraft("entity.generic.big_fall"), z.getFallDamageSound(10).getKey());
        assertEquals(NamespacedKey.minecraft("entity.generic.small_fall"), z.getFallDamageSound(2).getKey());
        assertEquals(NamespacedKey.minecraft("entity.generic.drink"),
                z.getEatingSound(new org.bukkit.inventory.ItemStack(Material.POTION)).getKey());
        assertEquals(NamespacedKey.minecraft("entity.generic.eat"),
                z.getEatingSound(new org.bukkit.inventory.ItemStack(Material.BREAD)).getKey());
        int tnt = fake.addWorldEntity("minecraft:tnt", false);
        Entity e = server.getWorlds().get(0).getEntities().stream().filter(x -> x.getEntityId() == tnt).findFirst().orElseThrow();
        assertEquals(NamespacedKey.minecraft("entity.generic.swim"), e.getSwimSound().getKey());
    }

    @Test
    void waypointIconsAreTheCoresAndMemoriesStayWithTheEntity() {
        LivingEntity z = zombie();
        fake.callAnswers.put("waypoint_get", new String[] {"16711680", "minecraft:bowtie"});
        assertEquals(Color.fromRGB(0xFF0000), z.getWaypointColor());
        assertEquals(NamespacedKey.minecraft("bowtie"), z.getWaypointStyle());
        z.setWaypointColor(Color.BLUE);
        z.setWaypointStyle(null);
        assertTrue(fake.extCalls.contains("waypoint_set " + z.getUniqueId() + " color " + Color.BLUE.asRGB()));
        assertTrue(fake.extCalls.contains("waypoint_set " + z.getUniqueId() + " style "));
        fake.callAnswers.put("waypoint_get", new String[] {"", ""});
        assertNull(z.getWaypointColor());

        MemoryKey<Boolean> key = MemoryKey.IS_PANICKING;
        fake.callAnswers.put("memory_get", new String[0]);
        assertNull(z.getMemory(key));
        z.setMemory(key, true);
        assertTrue(fake.extCalls.contains("memory_set " + z.getEntityId() + " minecraft:is_panicking true"), fake.extCalls.toString());
        fake.callAnswers.put("memory_get", new String[] {"true"});
        assertEquals(Boolean.TRUE, z.getMemory(key));
        z.setMemory(key, null);
        assertTrue(fake.extCalls.contains("memory_set " + z.getEntityId() + " minecraft:is_panicking "), fake.extCalls.toString());
        fake.callAnswers.put("memory_get", new String[0]);
        assertNull(z.getMemory(key));
    }

    @Test
    void aPlayerReportsItsKeysInvisibilityAndShoulders() {
        Player p = bukkit(fake.addPlayer("keys"));
        fake.callAnswers.put("player_input", new String[] {"1", "0", "0", "1", "1", "0", "1"});
        org.bukkit.Input in = p.getCurrentInput();
        assertTrue(in.isForward());
        assertFalse(in.isBackward());
        assertTrue(in.isRight());
        assertTrue(in.isJump());
        assertTrue(in.isSprint());
        assertFalse(in.isSneak());

        assertFalse(p.isInvisible());
        p.setInvisible(true);
        assertTrue(fake.extCalls.contains("set_invisible " + p.getUniqueId() + " 1"));
        fake.callAnswers.put("player_state", new String[] {"0", "0", "0", "127", "1", "1"});
        assertTrue(p.isInvisible());

        assertNull(p.getAddress());
        fake.callAnswers.put("player_address", new String[] {"203.0.113.9"});
        assertEquals("203.0.113.9", p.getAddress().getAddress().getHostAddress());
        assertNotNull(p.banIp("spam", (java.util.Date) null, "test", false));
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("ban_ip_sync 203.0.113.9 spam test")), fake.extCalls.toString());
        assertNull(p.getShoulderEntityLeft());
        fake.callAnswers.put("shoulder_get", new String[] {"minecraft:parrot", "2"});
        assertEquals(EntityType.PARROT, p.getShoulderEntityRight().getType());
        assertThrows(IllegalArgumentException.class, () -> p.setShoulderEntityLeft(zombie()));
        p.setShoulderEntityLeft(null);
        assertTrue(fake.extCalls.contains("shoulder_set " + p.getUniqueId() + " 0 "));

        p.showDialog(NamespacedKey.minecraft("quick_actions"));
        assertTrue(fake.extCalls.contains("show_dialog " + p.getUniqueId() + " minecraft:quick_actions"));
        p.clearDialog();
        assertTrue(fake.extCalls.contains("clear_dialog " + p.getUniqueId()));
        p.setSpectatorTarget(zombie());
        fake.callAnswers.put("get_camera", new String[] {""});
        assertNull(p.getSpectatorTarget());
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("set_camera " + p.getUniqueId() + " ")));
        p.attack(zombie());
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("player_attack " + p.getUniqueId() + " ")));
        assertEquals(java.util.Map.of("name", "keys"), p.serialize());
    }

    @Test
    void structuresBiomesAndRaidsAreFoundByTheCore() {
        World w = server.getWorlds().get(0);
        Location origin = new Location(w, 0, 64, 0);
        fake.callAnswers.put("locate_structure", new String[] {"160", "-96"});
        Location r = w.locateNearestStructure(origin, org.bukkit.StructureType.VILLAGE, 50, false);
        assertEquals(160, r.getBlockX());
        assertEquals(-96, r.getBlockZ());
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("locate_structure")));
        fake.callAnswers.put("locate_structure", new String[0]);
        assertNull(w.locateNearestStructure(origin, org.bukkit.StructureType.VILLAGE, 50, false));

        fake.callAnswers.put("locate_biome", new String[] {"32", "70", "-48"});
        org.bukkit.util.BiomeSearchResult b = w.locateNearestBiome(origin, 500, org.bukkit.block.Biome.DESERT);
        assertEquals(org.bukkit.block.Biome.DESERT, b.getBiome());
        assertEquals(-48, b.getLocation().getBlockZ());

        fake.callAnswers.put("raid_list", new String[] {"3;10;64;20;2;0;1;5;400;1;12.5"});
        assertEquals(1, w.getRaids().size());
        assertEquals(2, w.getRaids().get(0).getBadOmenLevel());
        fake.callAnswers.put("locate_raid", new String[] {"3"});
        fake.callAnswers.put("raid_get", new String[] {"3;10;64;20;2;0;1;5;400;1;12.5"});
        assertEquals(20, w.locateNearestRaid(origin, 128).getLocation().getBlockZ());
        assertThrows(UnsupportedOperationException.class, () -> w.regenerateChunk(0, 0));
    }

    @Test
    void launchedProjectilesStartAtTheEyeWithTheKindsSpeed() {
        Player p = bukkit(fake.addPlayer("thrower"));
        int pearl = fake.addWorldEntity("minecraft:ender_pearl", false);
        fake.callAnswers.put("launch_projectile", new String[] {Integer.toString(pearl)});
        org.bukkit.entity.EnderPearl e = p.launchProjectile(org.bukkit.entity.EnderPearl.class, new Vector(0, 1, 0));
        assertNotNull(e);
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("launch_projectile " + p.getEntityId() + " ender_pearl ") && c.endsWith(" 0.0 1.0 0.0")), fake.extCalls.toString());
        assertThrows(IllegalArgumentException.class, () -> p.launchProjectile(org.bukkit.entity.WitherSkull.class));
        fake.callAnswers.put("ender_pearls", new String[] {Integer.toString(pearl)});
        assertEquals(1, p.getEnderPearls().size());
    }

    @Test
    void theTickManagerIsTheCores() {
        org.bukkit.ServerTickManager t = server.getServerTickManager();
        fake.callAnswers.put("tick_state", new String[] {"40.0", "1", "3", "0", "0"});
        assertEquals(40f, t.getTickRate());
        assertTrue(t.isFrozen());
        assertTrue(t.isStepping());
        assertEquals(3, t.getFrozenTicksToRun());
        assertFalse(t.isRunningNormally());
        assertFalse(t.isFrozen(bukkit(fake.addPlayer("tickplayer"))));
        assertTrue(t.isFrozen(zombie()));
        assertThrows(IllegalArgumentException.class, () -> t.setTickRate(0.5f));
        t.setTickRate(10);
        assertTrue(fake.extCalls.contains("tick_set rate 10.0"));
        fake.callAnswers.put("tick_set", new String[] {"1"});
        assertTrue(t.stepGameIfFrozen(5));
        assertTrue(fake.extCalls.contains("tick_set step 5"));
    }

    @Test
    void aChunkSnapshotFreezesTheCoresBlocks() {
        World w = server.getWorlds().get(0);
        int stone = BlockIds.defaultState(Material.STONE);
        int air = BlockIds.defaultState(Material.AIR);
        int rows = w.getMaxHeight() - w.getMinHeight();
        String[] states = new String[rows];
        StringBuilder air256 = new StringBuilder();
        for (int i = 0; i < 256; i++) air256.append(i == 0 ? "" : ",").append(air);
        for (int i = 0; i < rows; i++) states[i] = air256.toString();
        // y = 0 is the row at index -minY; its first cell (x 0, z 0) is stone.
        states[-w.getMinHeight()] = stone + air256.substring(Integer.toString(air).length());
        fake.callAnswers.put("chunk_states", states);
        org.bukkit.ChunkSnapshot s = w.getChunkAt(0, 0).getChunkSnapshot();
        assertEquals(Material.STONE, s.getBlockType(0, 0, 0));
        assertEquals(Material.AIR, s.getBlockType(1, 0, 0));
        assertEquals(0, s.getHighestBlockYAt(0, 0));
        assertTrue(s.contains(Material.STONE.createBlockData()));
        assertThrows(IllegalArgumentException.class, () -> s.getBlockType(16, 0, 0));
        fake.callAnswers.put("chunk_tiles", new String[] {"1;64;2"});
        assertEquals(1, w.getChunkAt(0, 0).getTileEntities().length);
        assertNotNull(w.getEmptyChunkSnapshot(0, 0, false, false));
        assertEquals(Material.AIR, w.getEmptyChunkSnapshot(0, 0, false, false).getBlockType(0, 0, 0));
    }

    @Test
    void miscApisHaveCraftBukkitAnswers() throws Exception {
        assertThrows(IllegalArgumentException.class, () -> server.loadServerIcon(new java.awt.image.BufferedImage(32, 32, java.awt.image.BufferedImage.TYPE_INT_ARGB)));
        assertNotNull(server.loadServerIcon(new java.awt.image.BufferedImage(64, 64, java.awt.image.BufferedImage.TYPE_INT_ARGB)));
        assertEquals("attribute.name.max_health", org.bukkit.Bukkit.getUnsafe().getTranslationKey(org.bukkit.attribute.Attribute.MAX_HEALTH));
        assertNotNull(org.bukkit.FeatureFlag.VANILLA);
        org.bukkit.block.Block b = server.getWorlds().get(0).getBlockAt(0, 64, 0);
        assertEquals(0, b.getState().getRawData());
        assertEquals(Material.AIR, b.getState().getData().getItemType());
        // Block.rayTrace against a liquid only counts when the mode says so.
        b.setType(Material.WATER);
        assertNull(b.rayTrace(new Location(b.getWorld(), 0.5, 66, 0.5), new Vector(0, -1, 0), 5, org.bukkit.FluidCollisionMode.NEVER));
        assertNotNull(b.rayTrace(new Location(b.getWorld(), 0.5, 66, 0.5), new Vector(0, -1, 0), 5, org.bukkit.FluidCollisionMode.ALWAYS));
    }

    @Test
    void classBackedRegistryConstantsLoad() {
        assertEquals(NamespacedKey.minecraft("village_plains"), org.bukkit.generator.structure.Structure.VILLAGE_PLAINS.getKey());
        assertEquals(NamespacedKey.minecraft("jigsaw"), org.bukkit.generator.structure.Structure.VILLAGE_PLAINS.getStructureType().getKey());
        assertEquals(org.bukkit.generator.structure.StructureType.OCEAN_RUIN,
                org.bukkit.generator.structure.Structure.OCEAN_RUIN_COLD.getStructureType());
        assertSame(org.bukkit.generator.structure.Structure.MANSION, org.bukkit.Registry.STRUCTURE.get(NamespacedKey.minecraft("mansion")));
        assertNull(org.bukkit.Registry.STRUCTURE.get(NamespacedKey.minecraft("nonsense")));
        assertEquals(7.0f, org.bukkit.MusicInstrument.PONDER_GOAT_HORN.getDuration());
        assertNotNull(org.bukkit.MusicInstrument.SEEK_GOAT_HORN.getSoundEvent());
        assertNotNull(org.bukkit.inventory.meta.trim.TrimMaterial.QUARTZ);
        assertNotNull(org.bukkit.inventory.meta.trim.TrimPattern.SENTRY);
        fake.callAnswers.put("locate_structure", new String[] {"16", "16"});
        org.bukkit.util.StructureSearchResult r = server.getWorlds().get(0).locateNearestStructure(
                new Location(server.getWorlds().get(0), 0, 64, 0), org.bukkit.generator.structure.Structure.VILLAGE_PLAINS, 50, false);
        assertNotNull(r);
        assertSame(org.bukkit.generator.structure.Structure.VILLAGE_PLAINS, r.getStructure());
    }

    @Test
    void chatCompletionsDemoScreenAndBreakSpeedGoToTheCore() {
        Player p = bukkit(fake.addPlayer("typist"));
        p.addCustomChatCompletions(java.util.List.of("alpha", "beta"));
        p.removeCustomChatCompletions(java.util.List.of("alpha"));
        p.setCustomChatCompletions(java.util.List.of());
        assertTrue(fake.extCalls.contains("chat_completions " + p.getUniqueId() + " add alpha beta"), fake.extCalls.toString());
        assertTrue(fake.extCalls.contains("chat_completions " + p.getUniqueId() + " remove alpha"));
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("chat_completions " + p.getUniqueId() + " set")));
        p.showDemoScreen();
        assertTrue(fake.extCalls.contains("demo_screen " + p.getUniqueId()));
        fake.callAnswers.put("break_speed", new String[] {"4.5"});
        assertEquals(4.5f, server.getWorlds().get(0).getBlockAt(0, 64, 0).getBreakSpeed(p));
    }
}