package dev.composter.bridge;

import java.util.LinkedHashMap;
import java.util.Map;

import org.bukkit.block.Block;
import org.bukkit.persistence.PersistentDataContainer;

/**
 * The persistent data container of a placed tile whose block entity the core keeps no plugin data for (signs and
 * spawners): the block state holds a copy that {@code update()} writes back to the bridge's {@link PdcStore}
 * ({@code composter-bridge-pdc.nbt}, key {@code tile:dimension:x:y:z}). The data belongs to the block it was written for
 * (its type is kept under {@code tilemark:dimension:x:y:z}): it is dropped when the block is broken, burnt or blown up
 * ({@link #drop}), and a container found next to a different block (replaced by a command, a piston or the world
 * itself) is stale and discarded on the next read or write.
 */
final class TilePdc {
    private TilePdc() {}

    private static String key(Block block) {
        return "tile:" + ((McsWorld) block.getWorld()).dimension() + ":" + block.getX() + ":" + block.getY() + ":" + block.getZ();
    }

    private static String markKey(Block block) {
        return "tilemark:" + key(block).substring(5);
    }

    private static String typeOf(Block block) {
        return block.getType().getKey().toString();
    }

    /** Removes the container of a block that is gone (the event of its destruction was not cancelled). */
    static void drop(McsServer server, Block block) {
        if (server == null || block == null) return;
        server.pdc().remove(key(block));
        server.pdc().remove(markKey(block));
    }

    /** True when the stored container was written for the block that stands there now. */
    private static boolean current(McsServer server, Block block) {
        if (!server.pdc().has(key(block))) return true;
        Object mark = server.pdc().container(markKey(block)).raw().get("t");
        return mark == null || mark.equals(typeOf(block));
    }

    /** A copy of the container of {@code block} (empty without a server, for a state that is not placed). */
    @SuppressWarnings("unchecked")
    static McsPdc snapshot(McsServer server, Block block) {
        if (server == null || block == null) return new McsPdc(new LinkedHashMap<>());
        if (!current(server, block)) drop(server, block);
        Map<String, Object> stored = server.pdc().container(key(block)).raw();
        return new McsPdc((Map<String, Object>) Nbt.copy(new LinkedHashMap<>(stored)));
    }

    /** Writes the snapshot back; an empty container is dropped when the store is saved. */
    @SuppressWarnings("unchecked")
    static void commit(McsServer server, Block block, PersistentDataContainer pdc) {
        if (server == null || block == null || !(pdc instanceof McsPdc mine)) return;
        if (!current(server, block)) drop(server, block);
        Map<String, Object> target = server.pdc().container(key(block)).raw();
        synchronized (target) {
            target.clear();
            target.putAll((Map<String, Object>) Nbt.copy(new LinkedHashMap<>(mine.raw())));
        }
        if (target.isEmpty()) {
            drop(server, block);
        } else {
            server.pdc().container(markKey(block)).raw().put("t", typeOf(block));
        }
    }
}
