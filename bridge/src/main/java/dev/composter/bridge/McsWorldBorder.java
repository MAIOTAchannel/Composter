package dev.composter.bridge;

import java.util.concurrent.TimeUnit;

import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.WorldBorder;

/** The border of one dimension, over {@link CoreBackend#worldBorder}. Times are in seconds, the core counts ticks. */
final class McsWorldBorder implements WorldBorder {
    static final double MAX_SIZE = 5.999997E7;
    static final double MAX_CENTER = 2.9999984E7;
    private static final int SIZE = 0;
    private static final int CENTER = 1;
    private static final int DAMAGE = 2;
    private static final int WARNING = 3;

    private final McsWorld world;

    McsWorldBorder(McsWorld world) {
        this.world = world;
    }

    private CoreBackend core() {
        return world.server().core();
    }

    private double[] state() {
        return core().worldBorder(world.dimension());
    }

    private void set(int what, double a, double b) {
        core().setWorldBorder(world.dimension(), what, a, b);
    }

    @Override public World getWorld() { return world; }

    @Override
    public void reset() {
        set(SIZE, MAX_SIZE, 0);
        set(CENTER, 0, 0);
        set(DAMAGE, 0.2, 5.0);
        set(WARNING, 5, 15 * 20);
    }

    @Override public double getSize() { return state()[2]; }
    @Override public void setSize(double newSize) { setSize(newSize, 0L); }

    @Override
    public void setSize(double newSize, long seconds) {
        setSizeTicks(newSize, Math.min(Math.max(seconds, 0L), 9_223_372_036_854_775_807L / 20) * 20);
    }

    @Override
    public void setSize(double newSize, TimeUnit unit, long time) {
        if (unit == null) throw new IllegalArgumentException("unit cannot be null");
        setSizeTicks(newSize, Math.max(unit.toMillis(time), 0L) / 50);
    }

    private void setSizeTicks(double newSize, long ticks) {
        if (Double.isNaN(newSize)) throw new IllegalArgumentException("newSize cannot be NaN");
        set(SIZE, Math.min(Math.max(newSize, 1.0), MAX_SIZE), ticks);
    }

    @Override
    public Location getCenter() {
        double[] s = state();
        return new Location(world, s[0], 0, s[1]);
    }

    @Override
    public void setCenter(double x, double z) {
        if (Double.isNaN(x) || Double.isNaN(z)) throw new IllegalArgumentException("x and z cannot be NaN");
        set(CENTER, Math.min(Math.max(x, -MAX_CENTER), MAX_CENTER), Math.min(Math.max(z, -MAX_CENTER), MAX_CENTER));
    }

    @Override
    public void setCenter(Location location) {
        if (location == null) throw new IllegalArgumentException("location cannot be null");
        setCenter(location.getX(), location.getZ());
    }

    @Override public double getDamageBuffer() { return state()[6]; }

    @Override
    public void setDamageBuffer(double blocks) {
        if (blocks < 0 || Double.isNaN(blocks)) throw new IllegalArgumentException("blocks cannot be negative");
        set(DAMAGE, state()[5], blocks);
    }

    @Override public double getDamageAmount() { return state()[5]; }

    @Override
    public void setDamageAmount(double damage) {
        if (damage < 0 || Double.isNaN(damage)) throw new IllegalArgumentException("damage cannot be negative");
        set(DAMAGE, damage, state()[6]);
    }

    @Override public int getWarningTime() { return (int) (state()[8] / 20); }

    @Override
    public void setWarningTime(int seconds) {
        set(WARNING, state()[7], (double) Math.max(seconds, 0) * 20);
    }

    @Override public int getWarningDistance() { return (int) state()[7]; }

    @Override
    public void setWarningDistance(int distance) {
        set(WARNING, Math.max(distance, 0), state()[8]);
    }

    @Override
    public boolean isInside(Location location) {
        if (location == null) throw new IllegalArgumentException("location cannot be null");
        if (!world.equals(location.getWorld())) return false;
        double[] s = state();
        double half = s[2] / 2;
        double x = location.getX();
        double z = location.getZ();
        return x >= s[0] - half && x < s[0] + half && z >= s[1] - half && z < s[1] + half;
    }

    @Override public double getMaxSize() { return MAX_SIZE; }
    @Override public double getMaxCenterCoordinate() { return MAX_CENTER; }
}
