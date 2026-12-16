package dev.composter.bridge;

import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;

import org.bukkit.Bukkit;
import org.bukkit.entity.Entity;

/** Per-entity numbers of {@code LivingEntity} that the core does not track (kept for the run of the server). */
final class LivingExtras {
    private LivingExtras() {}

    static final class State {
        double lastDamage;
        int noDamage;
        int maxNoDamage = 20;
        int arrows;
        int arrowCooldown;
        int noAction;
        double absorption;
        final Set<UUID> collidableExemptions = ConcurrentHashMap.newKeySet();
    }

    private static final Map<UUID, State> STATES = new ConcurrentHashMap<>();

    static State of(Entity e) {
        return STATES.computeIfAbsent(e.getUniqueId(), k -> new State());
    }

    private static CoreBackend core() {
        return ((McsServer) Bukkit.getServer()).core();
    }

    /** The absorption hearts: the core's for a player, the bridge's for a mob. */
    static double absorption(Entity e) {
        if (e instanceof McsPlayer) {
            Dto.PlayerStatus status = core().playerStatus(e.getUniqueId());
            return status == null ? 0 : status.absorption();
        }
        return of(e).absorption;
    }

    static void absorption(Entity e, double amount) {
        if (Double.isNaN(amount) || amount < 0 || Double.isInfinite(amount)) {
            throw new IllegalArgumentException("Absorption cannot be negative, infinite or NaN, but was " + amount);
        }
        if (e instanceof McsPlayer) {
            core().setPlayerStatus(e.getUniqueId(), "absorption", amount);
        } else {
            of(e).absorption = amount;
        }
    }

    private static final Set<String> WATER_BREATHERS = Set.of("cod", "salmon", "pufferfish", "tropical_fish", "squid", "glow_squid",
            "dolphin", "turtle", "drowned", "guardian", "elder_guardian", "axolotl", "tadpole", "frog", "nautilus", "zombie_nautilus");

    static boolean breathesUnderwater(Entity e) {
        String key = e.getType().getKey().getKey();
        return WATER_BREATHERS.contains(key);
    }
}
