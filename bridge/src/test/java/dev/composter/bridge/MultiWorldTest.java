package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;

import org.bukkit.World;
import org.bukkit.WorldCreator;
import org.bukkit.WorldType;
import org.bukkit.event.world.WorldInitEvent;
import org.bukkit.event.world.WorldLoadEvent;
import org.bukkit.event.world.WorldUnloadEvent;
import org.junit.jupiter.api.Test;

/** {@code Server.createWorld} / {@code unloadWorld} / {@code getWorlds} over the core's world operations. */
class MultiWorldTest extends Env {
    @Test
    void unloadListenerCanOverrideSavingAndCannotRecursivelyUnload() {
        World world = server.world(0);
        fake.callAnswers.put("chunk_take_load", new String[] {"0"});
        var loads = listen(org.bukkit.event.world.ChunkLoadEvent.class);
        var unloads = listen(org.bukkit.event.world.ChunkUnloadEvent.class, event -> {
            event.setSaveChunk(false);
            if (event.getChunk().unload()) throw new AssertionError("nested unload succeeded");
        });
        assertTrue(world.unloadChunk(4, -6, true));
        assertEquals(1, loads.size());
        assertFalse(loads.getFirst().isNewChunk());
        assertEquals(1, unloads.size());
        assertTrue(fake.extCalls.contains("chunk_finish_unload 4 -6 0"));
    }

    @Test
    void forceAndPluginTicketsHaveIndependentCoreReferences() {
        World world = server.world(0);
        var chunk = world.getChunkAt(-5, 7);
        fake.extCalls.clear();
        chunk.setForceLoaded(true);
        assertTrue(world.isChunkForceLoaded(-5, 7));
        assertEquals(-5, world.getForceLoadedChunks().iterator().next().getX());
        assertTrue(chunk.addPluginChunkTicket(plugin));
        assertFalse(chunk.addPluginChunkTicket(plugin));
        world.setChunkForceLoaded(-5, 7, false);
        assertFalse(chunk.isForceLoaded());
        assertEquals(1, java.util.Collections.frequency(fake.extCalls, "chunk_pin -5 7 1"));
        assertFalse(fake.extCalls.contains("chunk_pin -5 7 0"));
        assertTrue(world.getForceLoadedChunks().isEmpty());
        world.removePluginChunkTickets(plugin);
        assertTrue(chunk.getPluginChunkTickets().isEmpty());
        assertEquals(1, java.util.Collections.frequency(fake.extCalls, "chunk_pin -5 7 0"));
    }

    @Test
    void failedPinDoesNotLeavePhantomTickets() {
        World world = server.world(0);
        fake.callAnswers.put("chunk_pin", null);
        fake.callAnswers.put("chunk_force", null);
        assertFalse(world.addPluginChunkTicket(12, 34, plugin));
        assertThrows(IllegalStateException.class, () -> world.setChunkForceLoaded(12, 34, true));
        assertTrue(world.getPluginChunkTickets(12, 34).isEmpty());
        assertFalse(world.isChunkForceLoaded(12, 34));
    }

    @Test
    void createWorldAsksTheCoreAndAddsAWorldOfItsEnvironment() {
        List<WorldInitEvent> init = listen(WorldInitEvent.class);
        List<WorldLoadEvent> load = listen(WorldLoadEvent.class);
        fake.callAnswers.put("world_create", new String[] {"3"});
        World w = server.createWorld(new WorldCreator("Caves").environment(World.Environment.NETHER).seed(42).type(WorldType.FLAT));
        assertNotNull(w);
        assertTrue(fake.extCalls.contains("world_create Caves minecraft:caves 1 42 FLAT 1"), fake.extCalls.toString());
        assertEquals("Caves", w.getName());
        assertEquals("minecraft:caves", w.getKey().toString());
        assertEquals(World.Environment.NETHER, w.getEnvironment());
        assertTrue(w.hasCeiling());
        assertEquals(0, w.getMinHeight());
        assertEquals(128, w.getLogicalHeight());
        assertEquals(4, server.getWorlds().size());
        assertSame(w, server.getWorlds().get(3));
        assertSame(w, server.getWorld("caves"));
        assertSame(w, server.getWorld(w.getUID()));
        assertSame(w, server.world(3));
        assertEquals(1, init.size());
        assertEquals(1, load.size());
        assertSame(w, load.get(0).getWorld());
        // Created again: the loaded world, no second call.
        fake.extCalls.clear();
        assertSame(w, server.createWorld(new WorldCreator("caves")));
        assertTrue(fake.extCalls.isEmpty());
        // Calls about its level run with the core in its dimension.
        fake.activeDimension = 0;
        w.getFullTime();
        assertEquals(0, fake.activeDimension, "the previous dimension is restored");
    }

    @Test
    void aFailedCreationReturnsNull() {
        fake.callAnswers.put("world_create", new String[] {"-1", "disk full"});
        assertNull(server.createWorld(new WorldCreator("nope")));
        assertEquals(3, server.getWorlds().size());
    }

    @Test
    void unloadWorldRemovesOnlyCreatedWorldsAndHonoursTheEvent() {
        fake.callAnswers.put("world_create", new String[] {"4"});
        World w = server.createWorld(new WorldCreator("extra"));
        assertFalse(server.unloadWorld(server.getWorlds().get(0), true), "the main world stays");
        assertFalse(server.unloadWorld(server.getWorlds().get(1), true), "the Nether stays");
        List<WorldUnloadEvent> seen = listen(WorldUnloadEvent.class, e -> e.setCancelled(true));
        assertFalse(server.unloadWorld(w, false));
        assertEquals(1, seen.size());
        assertEquals(4, server.getWorlds().size());
        org.bukkit.event.HandlerList.unregisterAll(plugin);
        fake.extCalls.clear();
        assertTrue(server.unloadWorld("EXTRA", true));
        assertTrue(fake.extCalls.contains("world_unload 4 1"), fake.extCalls.toString());
        assertEquals(3, server.getWorlds().size());
        assertNull(server.getWorld("extra"));
        assertFalse(server.unloadWorld(w, true), "already unloaded");
    }

    @Test
    void aWorldWithPlayersIsNotUnloaded() {
        fake.callAnswers.put("world_create", new String[] {"3"});
        World w = server.createWorld(new WorldCreator("busy"));
        FakeBackend.P p = join("Steve");
        fake.playerDimension.put(p.uuid, 3);
        assertSame(w, bukkit(p).getWorld());
        assertEquals(List.of(bukkit(p)), w.getPlayers());
        assertTrue(server.getWorlds().get(0).getPlayers().isEmpty());
        assertFalse(server.unloadWorld(w, false));
    }
}
