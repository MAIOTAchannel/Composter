package dev.composter.bridge;

import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import java.util.UUID;

import org.bukkit.Location;
import org.bukkit.Raid;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Raider;

/** A raid as it was when an event fired (the values are copies; the raid itself is changed by the core only). */
final class McsRaid implements Raid {
    private final McsServer server;
    private final int id;
    private final double x;
    private final double y;
    private final double z;
    private final int omen;
    private final RaidStatus status;
    private final int spawned;
    private final int total;
    private final long ticks;
    private final boolean started;
    private final float health;
    private final Set<UUID> heroes;
    private final int[] raiderIds;

    McsRaid(McsServer server, int id, double[] n, Set<UUID> heroes, int[] raiderIds) {
        this.server = server;
        this.id = id;
        this.x = n[2];
        this.y = n[3];
        this.z = n[4];
        this.omen = (int) n[5];
        this.status = RaidStatus.values()[(int) n[6]];
        this.spawned = (int) n[7];
        this.total = (int) n[8];
        this.ticks = (long) n[9];
        this.started = n[10] != 0;
        this.health = (float) n[11];
        this.heroes = heroes;
        this.raiderIds = raiderIds;
    }

    /** A raid from a line of the core's {@code raid_list}: {@code id;x;y;z;omen;status;spawned;total;ticks;started;health}. */
    static McsRaid ofLine(McsServer server, String line) {
        String[] f = line.split(";");
        double[] n = new double[16];
        int id = Integer.parseInt(f[0]);
        n[1] = id;
        for (int i = 1; i <= 10; i++) n[i + 1] = Double.parseDouble(f[i]);
        return new McsRaid(server, id, n, new java.util.LinkedHashSet<>(), new int[0]);
    }

    private void raidSet(String key, int value) {
        if (server.core().call("raid_set", Integer.toString(id), key, Integer.toString(value)) == null)
            throw new IllegalStateException("The raid " + id + " no longer exists");
    }

    @Override public boolean isStarted() { return started; }
    @Override public void stopRaid(boolean cancel) { raidSet("stop", 0); }
    @Override public long getActiveTicks() { return ticks; }
    @Override public int getBadOmenLevel() { return omen; }
    @Override public void setBadOmenLevel(int badOmenLevel) {
        if (badOmenLevel < 0 || badOmenLevel > 5) throw new IllegalArgumentException("Bad omen level must be between 0 and 5");
        raidSet("omen", badOmenLevel);
    }
    @Override public Location getLocation() { return new Location(server.world(), x, y, z); }
    @Override public RaidStatus getStatus() { return status; }
    @Override public int getSpawnedGroups() { return spawned; }
    @Override public int getTotalGroups() { return total; }
    @Override public int getTotalWaves() { return total; }
    @Override public void setTotalWaves(int waves) { raidSet("waves", waves); }
    @Override public float getTotalHealth() { return health; }
    @Override public Set<UUID> getHeroes() { return new LinkedHashSet<>(heroes); }

    @Override
    public List<Raider> getRaiders() {
        return raiders(raiderIds);
    }

    static List<Raider> raiders(int[] ids) {
        List<Raider> out = new ArrayList<>();
        for (int mid : ids) {
            Dto.WorldEntityInfo info = Bridge.server().core().worldEntity(mid);
            Entity e = info == null ? null : Entities.wrap(Bridge.server(), info, 0);
            if (e instanceof Raider r) out.add(r);
        }
        return out;
    }

    @Override public boolean equals(Object o) { return o instanceof McsRaid r && r.id == id; }
    @Override public int hashCode() { return id; }
}
