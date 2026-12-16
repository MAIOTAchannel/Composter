package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.io.File;

import org.bukkit.NamespacedKey;
import org.bukkit.persistence.PersistentDataType;
import org.junit.jupiter.api.Test;

/** World and chunk persistent data, and the pose setters. */
class PersistentDataTest extends Env {
    private static final NamespacedKey KEY = new NamespacedKey("plug", "mark");

    @Test
    void worldAndChunkDataSurviveASaveAndAReload() {
        var world = server.world();
        world.getPersistentDataContainer().set(KEY, PersistentDataType.STRING, "w");
        var chunk = world.getChunkAt(3, -2);
        chunk.getPersistentDataContainer().set(KEY, PersistentDataType.INTEGER, 42);
        world.save();

        PdcStore reloaded = new PdcStore(new File(dir, "server"));
        assertEquals("w", reloaded.container("world:0").get(KEY, PersistentDataType.STRING));
        assertEquals(42, reloaded.container("chunk:0:3:-2").get(KEY, PersistentDataType.INTEGER));
        assertFalse(reloaded.container("world:1").has(KEY, PersistentDataType.STRING));
        assertEquals("w", server.world().getPersistentDataContainer().get(KEY, PersistentDataType.STRING));
    }

    @Test
    void sneakingAndSprintingAreSetThroughTheCore() {
        var p = join("Alice");
        var player = bukkit(p);
        assertFalse(player.isSneaking());
        player.setSneaking(true);
        player.setSprinting(true);
        assertTrue(player.isSneaking());
        assertTrue(player.isSprinting());
        player.setSneaking(false);
        assertFalse(player.isSneaking());
    }

    @Test
    void tileDataIsRemovedWhenTheBlockIsBrokenAndDiscardedWhenTheBlockWasReplaced() {
        var p = join("Alice");
        java.util.List<Integer> at = java.util.List.of(4, 70, 5);
        var world = server.getWorlds().get(0);
        fake.blocks.put(at, BlockIds.defaultState(org.bukkit.Material.OAK_SIGN));
        var sign = (org.bukkit.block.Sign) world.getBlockAt(4, 70, 5).getState();
        sign.getPersistentDataContainer().set(KEY, PersistentDataType.STRING, "kept");
        assertTrue(sign.update());
        assertTrue(server.pdc().has("tile:0:4:70:5"));
        var other = (org.bukkit.block.Sign) world.getBlockAt(4, 70, 5).getState();
        assertEquals("kept", other.getPersistentDataContainer().get(KEY, PersistentDataType.STRING));

        // Broken: the container goes with the block, and a new sign there starts empty.
        assertEquals(Bridge.FLAG, Bridge.onBlockBreak(p.uuid.toString(), 4, 70, 5, BlockIds.defaultState(org.bukkit.Material.OAK_SIGN), true));
        assertFalse(server.pdc().has("tile:0:4:70:5"));
        var fresh = (org.bukkit.block.Sign) world.getBlockAt(4, 70, 5).getState();
        assertFalse(fresh.getPersistentDataContainer().has(KEY, PersistentDataType.STRING));

        // Replaced without an event (a command, the world): the stale data is not shown for the new block.
        fresh.getPersistentDataContainer().set(KEY, PersistentDataType.STRING, "old");
        fresh.update();
        assertTrue(server.pdc().has("tile:0:4:70:5"));
        fake.blocks.put(at, BlockIds.defaultState(org.bukkit.Material.SPRUCE_SIGN));
        var replaced = (org.bukkit.block.Sign) world.getBlockAt(4, 70, 5).getState();
        assertFalse(replaced.getPersistentDataContainer().has(KEY, PersistentDataType.STRING));
        assertFalse(server.pdc().has("tile:0:4:70:5"));
    }

    @Test
    void lecternTilePdcPersistsAcrossUpdateAndDropsWhenBroken() {
        var p = join("Alice");
        java.util.List<Integer> at = java.util.List.of(6, 70, 7);
        var world = server.getWorlds().get(0);
        int lecternState = BlockIds.defaultState(org.bukkit.Material.LECTERN);
        fake.blocks.put(at, lecternState);
        var block = (McsBlock) world.getBlockAt(6, 70, 7);
        var lectern = TileStates.lectern(server, new McsBlockState(block), null, 2);
        lectern.getPersistentDataContainer().set(KEY, PersistentDataType.STRING, "chapter-1");
        assertTrue(lectern.update());
        assertTrue(server.pdc().has("tile:0:6:70:7"));

        var reread = TileStates.lectern(server, new McsBlockState(block), null, 2);
        assertEquals("chapter-1", reread.getPersistentDataContainer().get(KEY, PersistentDataType.STRING));
        assertEquals("chapter-1", TilePdc.snapshot(server, block).get(KEY, PersistentDataType.STRING));

        assertEquals(Bridge.FLAG, Bridge.onBlockBreak(p.uuid.toString(), 6, 70, 7, lecternState, true));
        assertFalse(server.pdc().has("tile:0:6:70:7"));
        var afterBreak = TileStates.lectern(server, new McsBlockState(block), null, 0);
        assertFalse(afterBreak.getPersistentDataContainer().has(KEY, PersistentDataType.STRING));
    }
}
