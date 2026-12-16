package dev.composter.bridge;

import java.time.Duration;
import java.time.Instant;
import java.util.Date;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.UUID;

import org.bukkit.BanEntry;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.Statistic;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Player;
import org.bukkit.profile.PlayerProfile;

import dev.composter.bridge.stub.OfflinePlayerStub;

/** A player that may or may not be online (what {@code Bukkit.getOfflinePlayer} returns). */
final class McsOfflinePlayer extends OfflinePlayerStub {
    private final McsServer server;
    private final UUID uuid;
    private final String name;

    McsOfflinePlayer(McsServer server, UUID uuid, String name) {
        this.server = server;
        this.uuid = uuid;
        this.name = name;
    }

    @Override public UUID getUniqueId() { return uuid; }

    @Override
    public String getName() {
        Player p = server.getPlayer(uuid);
        return p != null ? p.getName() : name != null ? name : server.access().nameOf(uuid);
    }

    @Override public boolean isOnline() { return server.getPlayer(uuid) != null; }
    @Override public Player getPlayer() { return server.getPlayer(uuid); }
    @Override public PlayerProfile getPlayerProfile() { return new McsProfile(uuid, getName()); }
    @Override public boolean isOp() { return server.core().isOp(uuid); }
    @Override public void setOp(boolean value) { server.core().setOp(uuid, getName() == null ? uuid.toString() : getName(), value); }
    @Override public boolean isBanned() { return server.access().isBanned(uuid); }
    @Override public boolean isWhitelisted() { return server.access().isWhitelisted(uuid); }
    @Override public void setWhitelisted(boolean value) { server.access().setWhitelisted(uuid, getName(), value); }
    @Override public boolean hasPlayedBefore() { return server.access().hasPlayed(uuid); }
    @Override public long getFirstPlayed() { return server.access().firstPlayed(uuid); }
    @Override public long getLastPlayed() { return isOnline() ? System.currentTimeMillis() : server.access().lastPlayed(uuid); }
    @Override public Location getBedSpawnLocation() { return null; }
    @Override public Location getRespawnLocation() { return null; }
    @Override public Location getLastDeathLocation() { return null; }
    @Override public Location getLocation() { return isOnline() ? getPlayer().getLocation() : null; }

    @Override public int getStatistic(Statistic s) { return server.statistics().get(uuid, s); }
    @Override public int getStatistic(Statistic s, Material m) { return server.statistics().get(uuid, s, m); }
    @Override public int getStatistic(Statistic s, EntityType e) { return server.statistics().get(uuid, s, e); }
    @Override public void setStatistic(Statistic s, int v) { server.statistics().set(uuid, s, v); }
    @Override public void setStatistic(Statistic s, Material m, int v) { server.statistics().set(uuid, s, m, v); }
    @Override public void setStatistic(Statistic s, EntityType e, int v) { server.statistics().set(uuid, s, e, v); }
    @Override public void incrementStatistic(Statistic s) { server.statistics().add(uuid, s, 1); }
    @Override public void incrementStatistic(Statistic s, int by) { server.statistics().add(uuid, s, by); }
    @Override public void incrementStatistic(Statistic s, Material m) { server.statistics().add(uuid, s, m, 1); }
    @Override public void incrementStatistic(Statistic s, Material m, int by) { server.statistics().add(uuid, s, m, by); }
    @Override public void incrementStatistic(Statistic s, EntityType e) { server.statistics().add(uuid, s, e, 1); }
    @Override public void incrementStatistic(Statistic s, EntityType e, int by) { server.statistics().add(uuid, s, e, by); }
    @Override public void decrementStatistic(Statistic s) { server.statistics().sub(uuid, s, 1); }
    @Override public void decrementStatistic(Statistic s, int by) { server.statistics().sub(uuid, s, by); }
    @Override public void decrementStatistic(Statistic s, Material m) { server.statistics().sub(uuid, s, m, 1); }
    @Override public void decrementStatistic(Statistic s, Material m, int by) { server.statistics().sub(uuid, s, m, by); }
    @Override public void decrementStatistic(Statistic s, EntityType e) { server.statistics().sub(uuid, s, e, 1); }
    @Override public void decrementStatistic(Statistic s, EntityType e, int by) { server.statistics().sub(uuid, s, e, by); }

    @Override
    public BanEntry<PlayerProfile> ban(String reason, Date expires, String source) {
        return server.access().profileBans().addBan(new McsProfile(uuid, getName()), reason, expires, source);
    }

    @Override
    public BanEntry<PlayerProfile> ban(String reason, Instant expires, String source) {
        return ban(reason, expires == null ? null : Date.from(expires), source);
    }

    @Override
    public BanEntry<PlayerProfile> ban(String reason, Duration duration, String source) {
        return ban(reason, duration == null ? null : Date.from(Instant.now().plus(duration)), source);
    }

    @Override
    public Map<String, Object> serialize() {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("UUID", uuid.toString());
        return m;
    }

    @Override
    public boolean equals(Object o) {
        return o instanceof OfflinePlayerLike p && p.uuid().equals(uuid) || o instanceof org.bukkit.OfflinePlayer q && q.getUniqueId().equals(uuid);
    }

    /** Marker so that equals works against other offline players of this class. */
    private interface OfflinePlayerLike {
        UUID uuid();
    }

    @Override
    public int hashCode() {
        return uuid.hashCode();
    }

    @Override
    public String toString() {
        return "McsOfflinePlayer{" + uuid + "," + getName() + "}";
    }
}
