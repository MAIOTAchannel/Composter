package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.concurrent.TimeUnit;

import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.WorldBorder;
import org.bukkit.event.player.PlayerBedEnterEvent;
import org.bukkit.event.player.PlayerBedLeaveEvent;
import org.bukkit.event.player.PlayerRespawnEvent;
import org.bukkit.event.player.PlayerSpawnChangeEvent;
import org.junit.jupiter.api.Test;

/** Beds, respawn points and the world border through the Bukkit API. */
class BedsRespawnBorderTest extends Env {
    private static final int C = Bridge.CANCELLED;

    // ---- bed events ----

    @Test
    void bedEnterFiresWithTheBedBlockAndCanBeCancelled() {
        var p = join("Alice");
        var seen = listen(PlayerBedEnterEvent.class);
        assertEquals(0, Bridge.onPlayerBedEnter(p.uuid.toString(), new int[] {3, 64, 4}));
        assertEquals(3, seen.get(0).getBed().getX());
        assertEquals(4, seen.get(0).getBed().getZ());
        assertEquals(PlayerBedEnterEvent.BedEnterResult.OK, seen.get(0).getBedEnterResult());

        listen(PlayerBedEnterEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onPlayerBedEnter(p.uuid.toString(), new int[] {3, 64, 4}));
    }

    @Test
    void bedEnterDeniedByUseBedResult() {
        var p = join("Alice");
        listen(PlayerBedEnterEvent.class, e -> e.setUseBed(org.bukkit.event.Event.Result.DENY));
        assertEquals(C, Bridge.onPlayerBedEnter(p.uuid.toString(), new int[] {0, 64, 0}));
    }

    @Test
    void bedLeaveFires() {
        var p = join("Alice");
        var seen = listen(PlayerBedLeaveEvent.class);
        assertEquals(0, Bridge.onPlayerBedLeave(p.uuid.toString(), new int[] {1, 65, 2}));
        assertEquals(1, seen.size());
        assertEquals(65, seen.get(0).getBed().getY());
    }

    // ---- spawn change ----

    @Test
    void spawnChangeCarriesTheCauseAndCanRedirectOrCancel() {
        var p = join("Alice");
        var seen = listen(PlayerSpawnChangeEvent.class);
        int[] io = {1, 0, 10, 64, 20};
        assertEquals(0, Bridge.onPlayerSpawnChange(p.uuid.toString(), 1, io));
        assertEquals(PlayerSpawnChangeEvent.Cause.RESPAWN_ANCHOR, seen.get(0).getCause());
        assertEquals(10, seen.get(0).getNewSpawn().getBlockX());
        assertFalse(seen.get(0).isForced());

        Bridge.onPlayerSpawnChange(p.uuid.toString(), 2, io);
        assertTrue(seen.get(1).isForced());
        assertEquals(PlayerSpawnChangeEvent.Cause.COMMAND, seen.get(1).getCause());

        listen(PlayerSpawnChangeEvent.class, e -> e.setNewSpawn(e.getNewSpawn().add(5, 0, 0)));
        assertEquals(0, Bridge.onPlayerSpawnChange(p.uuid.toString(), 0, io));
        assertEquals(15, io[2]);

        listen(PlayerSpawnChangeEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onPlayerSpawnChange(p.uuid.toString(), 3, io));
    }

    @Test
    void spawnChangeCanClearTheSpawn() {
        var p = join("Alice");
        listen(PlayerSpawnChangeEvent.class, e -> e.setNewSpawn(null));
        int[] io = {1, 0, 10, 64, 20};
        Bridge.onPlayerSpawnChange(p.uuid.toString(), 0, io);
        assertEquals(0, io[0]);
    }

    // ---- respawn event ----

    @Test
    void respawnEventKnowsTheDimensionAndTheReason() {
        var p = join("Alice");
        var seen = listen(PlayerRespawnEvent.class);
        double[] io = {5, 70, 6};
        int[] meta = {1, 1, 0};
        assertEquals(0, Bridge.onPlayerRespawn(p.uuid.toString(), meta, io));
        assertEquals(World.Environment.NETHER, seen.get(0).getRespawnLocation().getWorld().getEnvironment());
        assertTrue(seen.get(0).isBedSpawn());
        assertFalse(seen.get(0).isAnchorSpawn());
    }

    @Test
    void respawnEventCanMoveTheRespawnToAnotherWorld() {
        var p = join("Alice");
        var nether = server.getWorlds().get(1);
        listen(PlayerRespawnEvent.class, e -> e.setRespawnLocation(new Location(nether, 1, 2, 3)));
        double[] io = {0, 64, 0};
        int[] meta = {0, 0, 0};
        Bridge.onPlayerRespawn(p.uuid.toString(), meta, io);
        assertEquals(1, meta[0]);
        assertArrayEquals(new double[] {1, 2, 3}, io, 1e-9);
    }

    // ---- Player respawn location ----

    @Test
    void playerRespawnLocationRoundTrips() {
        var p = join("Alice");
        var player = bukkit(p);
        assertNull(player.getRespawnLocation());
        var nether = server.getWorlds().get(1);
        player.setRespawnLocation(new Location(nether, 7.9, 70, -3.2), true);
        Location l = player.getRespawnLocation();
        assertEquals(World.Environment.NETHER, l.getWorld().getEnvironment());
        assertEquals(7, l.getBlockX());
        assertEquals(-4, l.getBlockZ());
        assertEquals(1.0, fake.respawnPoints.get(p.uuid)[4]);
        assertEquals(l, player.getBedSpawnLocation());

        player.setRespawnLocation(null);
        assertNull(player.getRespawnLocation());
    }

    // ---- world border ----

    @Test
    void borderDefaultsMatchVanilla() {
        WorldBorder b = server.getWorlds().get(0).getWorldBorder();
        assertEquals(5.999997E7, b.getSize());
        assertEquals(0.2, b.getDamageAmount(), 1e-9);
        assertEquals(5.0, b.getDamageBuffer(), 1e-9);
        assertEquals(5, b.getWarningDistance());
        assertEquals(15, b.getWarningTime());
        assertEquals(0, b.getCenter().getX());
        assertEquals(5.999997E7, b.getMaxSize());
        assertEquals(2.9999984E7, b.getMaxCenterCoordinate());
        assertSame(server.getWorlds().get(0), b.getWorld());
    }

    @Test
    void borderSettersReachTheCore() {
        WorldBorder b = server.getWorlds().get(0).getWorldBorder();
        b.setSize(100);
        assertEquals(100, b.getSize(), 1e-9);
        b.setCenter(10, -20);
        assertEquals(10, b.getCenter().getX(), 1e-9);
        assertEquals(-20, b.getCenter().getZ(), 1e-9);
        b.setCenter(new Location(server.getWorlds().get(0), 4, 0, 6));
        assertEquals(6, b.getCenter().getZ(), 1e-9);
        b.setDamageAmount(2.5);
        b.setDamageBuffer(1);
        b.setWarningDistance(9);
        b.setWarningTime(20);
        assertEquals(2.5, b.getDamageAmount(), 1e-9);
        assertEquals(1, b.getDamageBuffer(), 1e-9);
        assertEquals(9, b.getWarningDistance());
        assertEquals(20, b.getWarningTime());
        assertEquals(20 * 20, fake.worldBorder(0)[8], 1e-9);
    }

    @Test
    void borderLerpTakesSecondsOrAUnit() {
        WorldBorder b = server.getWorlds().get(0).getWorldBorder();
        b.setSize(50, 10);
        double[] s = fake.worldBorder(0);
        assertEquals(50, s[3], 1e-9);
        assertEquals(200, s[4], 1e-9);
        b.setSize(60, TimeUnit.MILLISECONDS, 1000);
        assertEquals(20, fake.worldBorder(0)[4], 1e-9);
    }

    @Test
    void borderIsPerDimension() {
        server.getWorlds().get(1).getWorldBorder().setSize(40);
        assertEquals(5.999997E7, server.getWorlds().get(0).getWorldBorder().getSize());
        assertEquals(40, server.getWorlds().get(1).getWorldBorder().getSize(), 1e-9);
    }

    @Test
    void borderInsideAndValidation() {
        World w = server.getWorlds().get(0);
        WorldBorder b = w.getWorldBorder();
        b.setSize(10);
        assertTrue(b.isInside(new Location(w, 4.9, 0, -5)));
        assertFalse(b.isInside(new Location(w, 5, 0, 0)));
        assertFalse(b.isInside(new Location(server.getWorlds().get(1), 0, 0, 0)));
        assertThrows(IllegalArgumentException.class, () -> b.setDamageAmount(-1));
        assertThrows(IllegalArgumentException.class, () -> b.setDamageBuffer(-1));
        assertThrows(IllegalArgumentException.class, () -> b.setSize(Double.NaN));
        b.setSize(1e12);
        assertEquals(5.999997E7, b.getSize());
        b.setSize(0);
        assertEquals(1, b.getSize());
        b.reset();
        assertEquals(5.999997E7, b.getSize());
        assertEquals(0.2, b.getDamageAmount(), 1e-9);
    }

    // ---- dimension routing ----

    @Test
    void worldCallsSwitchTheCoreDimensionAndRestoreIt() {
        World nether = server.getWorlds().get(1);
        fake.activeDimension = 0;
        nether.getHighestBlockYAt(0, 0);
        assertEquals(0, fake.activeDimension, "the previous dimension is restored");
        nether.getEntities();
        nether.getSpawnLocation();
        assertEquals(0, fake.activeDimension);
    }

    @Test
    void netherSpawnCannotBeSet() {
        World nether = server.getWorlds().get(1);
        assertFalse(nether.setSpawnLocation(1, 2, 3));
    }

    @Test
    void entitiesOfAWorldOnlyHaveItsPlayers() {
        var p = join("Alice");
        fake.playerDimension.put(p.uuid, 1);
        assertTrue(server.getWorlds().get(1).getEntities().contains(bukkit(p)));
        assertFalse(server.getWorlds().get(0).getEntities().contains(bukkit(p)));
    }
}
