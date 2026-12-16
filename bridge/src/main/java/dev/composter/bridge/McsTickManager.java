package dev.composter.bridge;

import org.bukkit.ServerTickManager;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;

/** {@code Bukkit.getServerTickManager()}: the core's tick manager, the state {@code /tick} changes. */
final class McsTickManager implements ServerTickManager {
    private final McsServer server;

    McsTickManager(McsServer server) {
        this.server = server;
    }

    private String[] state() {
        String[] s = server.core().call("tick_state");
        return s == null || s.length < 5 ? new String[] {"20.0", "0", "0", "0", "0"} : s;
    }

    private boolean set(String key, String value) {
        String[] r = server.core().call("tick_set", key, value);
        return r != null && r.length > 0 && "1".equals(r[0]);
    }

    @Override public boolean isRunningNormally() { return !isFrozen() && !isSprinting(); }
    @Override public boolean isStepping() { return getFrozenTicksToRun() > 0; }
    @Override public boolean isSprinting() { return "1".equals(state()[3]); }
    @Override public boolean isFrozen() { return "1".equals(state()[1]); }
    @Override public float getTickRate() { return Float.parseFloat(state()[0]); }

    @Override
    public void setTickRate(float rate) {
        if (!(rate >= 1.0f && rate <= 10000.0f)) throw new IllegalArgumentException("The tick rate must be between 1 and 10000, not " + rate);
        set("rate", Float.toString(rate));
    }

    @Override public void setFrozen(boolean frozen) { set("frozen", frozen ? "1" : "0"); }

    @Override
    public boolean stepGameIfFrozen(int ticks) {
        if (ticks < 1) throw new IllegalArgumentException("The ticks to step must be positive");
        return set("step", Integer.toString(ticks));
    }

    @Override public boolean stopStepping() { return set("stop_step", "0"); }

    @Override
    public boolean requestGameToSprint(int ticks) {
        if (ticks < 1) throw new IllegalArgumentException("The ticks to sprint must be positive");
        return set("sprint", Integer.toString(ticks));
    }

    @Override public boolean stopSprinting() { return set("stop_sprint", "0"); }

    /** Players and what they ride keep ticking while the game is frozen. */
    @Override
    public boolean isFrozen(Entity entity) {
        if (entity == null) throw new IllegalArgumentException("entity");
        if (!isFrozen()) return false;
        if (entity instanceof Player) return false;
        Entity vehicle = entity.getVehicle();
        while (vehicle != null) {
            if (vehicle instanceof Player) return false;
            vehicle = vehicle.getVehicle();
        }
        return !entity.getPassengers().stream().anyMatch(p -> p instanceof Player);
    }

    @Override public int getFrozenTicksToRun() { return Integer.parseInt(state()[2]); }
}
