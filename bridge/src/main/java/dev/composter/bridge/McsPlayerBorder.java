package dev.composter.bridge;

import java.util.UUID;
import java.util.concurrent.TimeUnit;

import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.WorldBorder;

/**
 * A border that belongs to no world ({@code Bukkit.createWorldBorder()}). Set on a player
 * ({@code Player.setWorldBorder}) it is what only that player sees: every change is sent to the core, which tells the
 * player's client (Java; Bedrock has no world border). It never moves anything or hurts anyone.
 */
final class McsPlayerBorder implements WorldBorder {
    private static final double MAX_SIZE = McsWorldBorder.MAX_SIZE;
    private static final double MAX_CENTER = McsWorldBorder.MAX_CENTER;

    private final McsServer server;
    private double centerX;
    private double centerZ;
    private double fromSize = MAX_SIZE;
    private double toSize = MAX_SIZE;
    private long lerpTicks;
    private long lerpStart;
    private double damageBuffer = 5.0;
    private double damageAmount = 0.2;
    private int warningTime = 15;
    private int warningDistance = 5;
    /** The player this border is shown to, or null. */
    private UUID viewer;

    McsPlayerBorder(McsServer server) {
        this.server = server;
    }

    /** Shows this border to {@code player} (null: to nobody); a border has one viewer at a time. */
    void attach(UUID player) {
        this.viewer = player;
        if (player != null) push();
    }

    UUID viewer() { return viewer; }

    private void push() {
        if (viewer == null) return;
        double now = getSize();
        long left = lerpTicks == 0 ? 0 : Math.max(0, lerpTicks - (System.currentTimeMillis() - lerpStart) / 50);
        server.core().call("player_border", viewer.toString(), Double.toString(centerX), Double.toString(centerZ),
                Double.toString(now), Double.toString(toSize), Long.toString(left), Integer.toString(warningDistance),
                Integer.toString(warningTime * 20));
    }

    /** The size now: the moving border is at the share of the way its time has gone. */
    @Override
    public double getSize() {
        if (lerpTicks <= 0) return toSize;
        double elapsed = (System.currentTimeMillis() - lerpStart) / 50.0;
        if (elapsed >= lerpTicks) return toSize;
        return fromSize + (toSize - fromSize) * (elapsed / lerpTicks);
    }

    @Override public World getWorld() { return null; }

    @Override
    public void reset() {
        centerX = 0;
        centerZ = 0;
        fromSize = toSize = MAX_SIZE;
        lerpTicks = 0;
        damageBuffer = 5.0;
        damageAmount = 0.2;
        warningTime = 15;
        warningDistance = 5;
        push();
    }

    @Override public void setSize(double newSize) { setSizeTicks(newSize, 0); }

    @Override
    public void setSize(double newSize, long seconds) {
        setSizeTicks(newSize, Math.min(Math.max(seconds, 0L), Long.MAX_VALUE / 20) * 20);
    }

    @Override
    public void setSize(double newSize, TimeUnit unit, long time) {
        if (unit == null) throw new IllegalArgumentException("unit cannot be null");
        setSizeTicks(newSize, Math.max(unit.toMillis(time), 0L) / 50);
    }

    private void setSizeTicks(double newSize, long ticks) {
        if (Double.isNaN(newSize)) throw new IllegalArgumentException("newSize cannot be NaN");
        double target = Math.min(Math.max(newSize, 1.0), MAX_SIZE);
        fromSize = getSize();
        toSize = target;
        lerpTicks = ticks;
        lerpStart = System.currentTimeMillis();
        push();
    }

    @Override public Location getCenter() { return new Location(null, centerX, 0, centerZ); }

    @Override
    public void setCenter(double x, double z) {
        if (Double.isNaN(x) || Double.isNaN(z)) throw new IllegalArgumentException("x and z cannot be NaN");
        centerX = Math.min(Math.max(x, -MAX_CENTER), MAX_CENTER);
        centerZ = Math.min(Math.max(z, -MAX_CENTER), MAX_CENTER);
        push();
    }

    @Override
    public void setCenter(Location location) {
        if (location == null) throw new IllegalArgumentException("location cannot be null");
        setCenter(location.getX(), location.getZ());
    }

    @Override public double getDamageBuffer() { return damageBuffer; }

    @Override
    public void setDamageBuffer(double blocks) {
        if (blocks < 0 || Double.isNaN(blocks)) throw new IllegalArgumentException("blocks cannot be negative");
        damageBuffer = blocks;
    }

    @Override public double getDamageAmount() { return damageAmount; }

    @Override
    public void setDamageAmount(double damage) {
        if (damage < 0 || Double.isNaN(damage)) throw new IllegalArgumentException("damage cannot be negative");
        damageAmount = damage;
    }

    @Override public int getWarningTime() { return warningTime; }

    @Override
    public void setWarningTime(int seconds) {
        warningTime = Math.max(seconds, 0);
        push();
    }

    @Override public int getWarningDistance() { return warningDistance; }

    @Override
    public void setWarningDistance(int distance) {
        warningDistance = Math.max(distance, 0);
        push();
    }

    @Override
    public boolean isInside(Location location) {
        if (location == null) throw new IllegalArgumentException("location cannot be null");
        double half = getSize() / 2;
        double x = location.getX();
        double z = location.getZ();
        return x >= centerX - half && x < centerX + half && z >= centerZ - half && z < centerZ + half;
    }

    @Override public double getMaxSize() { return MAX_SIZE; }
    @Override public double getMaxCenterCoordinate() { return MAX_CENTER; }
}
