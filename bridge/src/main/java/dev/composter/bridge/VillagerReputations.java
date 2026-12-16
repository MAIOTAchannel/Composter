package dev.composter.bridge;

import java.util.Locale;
import java.util.UUID;

import org.bukkit.Bukkit;
import org.bukkit.entity.Villager;
import org.bukkit.event.entity.VillagerReputationChangeEvent;

/** Java 26.3 GossipType. The bridge also needs these values before a world or villager exists. */
enum VillagerReputations implements Villager.ReputationType {
    MAJOR_NEGATIVE(-5, 100),
    MINOR_NEGATIVE(-1, 200),
    MINOR_POSITIVE(1, 25),
    MAJOR_POSITIVE(5, 20),
    TRADING(1, 25);

    private final int weight;
    private final int max;
    private final String key;

    VillagerReputations(int weight, int max) {
        this.weight = weight;
        this.max = max;
        this.key = name().toLowerCase(Locale.ROOT);
    }

    @Override public int getWeight() { return weight; }
    @Override public int getMaxValue() { return max; }

    private static String[] call(int count, String... args) {
        String[] result = ((McsServer) Bukkit.getServer()).core().call("villager_gossip", args);
        if (result == null || result.length != count) throw new IllegalStateException("No live villager gossip");
        return result;
    }

    static Object handle(Villager villager, String method, Object[] args) {
        return switch (method) {
            case "getGossipDecayTime", "setGossipDecayTime", "getReputation", "getWeightedReputation",
                    "setReputation", "addReputation", "removeReputation" -> {
                if (villager.getEntityId() < 0) throw new IllegalStateException("Villager is not spawned");
                yield ((McsWorld) villager.getWorld()).inDimension(() -> operate(villager, method, args));
            }
            default -> SpeciesApi.NONE;
        };
    }

    private static Object operate(Villager villager, String method, Object[] args) {
        String id = Integer.toString(villager.getEntityId());
        String uuid = villager.getUniqueId().toString();
        if (method.equals("getGossipDecayTime")) return Long.valueOf(call(1, id, uuid, "interval")[0]);
        if (method.equals("setGossipDecayTime")) {
            long interval = (Long) args[0];
            if (interval < 0) throw new IllegalArgumentException("Negative decay interval");
            call(0, id, uuid, "interval", Long.toString(interval));
            return null;
        }
        if (!(args[0] instanceof UUID target)) throw new IllegalArgumentException("Missing reputation target");
        String subject = target.toString();
        if (args.length == 1) return Integer.valueOf(call(1, id, uuid, "sum", subject)[0]);
        if (!(args[1] instanceof VillagerReputations kind)) {
            throw new IllegalArgumentException("Unknown reputation type");
        }
        String[] data = call(3, id, uuid, "get", subject, kind.key);
        int old = Integer.parseInt(data[0]);
        if (kind.weight != Integer.parseInt(data[1]) || kind.max != Integer.parseInt(data[2])) {
            throw new IllegalStateException("Gossip type mismatch: " + kind);
        }
        if (method.equals("getReputation")) return old;
        if (method.equals("getWeightedReputation")) return old * kind.weight;

        Villager.ReputationEvent reason = args.length == 3 ? Villager.ReputationEvent.UNSPECIFIED
                : (Villager.ReputationEvent) args[3];
        if (reason == null) throw new IllegalArgumentException("Missing reputation reason");
        long amount = (Integer) args[2];
        long proposed = switch (method) {
            case "addReputation" -> old + amount;
            case "removeReputation" -> old - amount;
            default -> amount;
        };
        // Fire from Java: a plugin already holds the core extension, so a nested Rust
        // dispatch would be suppressed. Below-threshold values are discarded on commit.
        int value = (int) Math.clamp(proposed, 0L, kind.max);
        var event = new VillagerReputationChangeEvent(villager, target, reason, kind, old, value, kind.max);
        Events.call(event);
        if (!event.isCancelled()) {
            call(0, id, uuid, "commit", subject, kind.key, data[0], Integer.toString(event.getNewValue()));
        }
        return null;
    }
}
