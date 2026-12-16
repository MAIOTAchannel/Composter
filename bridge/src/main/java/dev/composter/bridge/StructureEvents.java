package dev.composter.bridge;

import java.util.Map;
import java.util.concurrent.CompletableFuture;

import org.bukkit.Location;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.block.BlockState;
import org.bukkit.event.world.AsyncStructureGenerateEvent;
import org.bukkit.event.world.AsyncStructureSpawnEvent;
import org.bukkit.generator.LimitedRegion;
import org.bukkit.generator.structure.Structure;
import org.bukkit.util.BlockTransformer;
import org.bukkit.util.BoundingBox;

/** Worker-side events. No access to the thread-bound core, including from a synchronous /locate. */
final class StructureEvents {
    private StructureEvents() {}

    private static BoundingBox box(int[] b) {
        // The generator describes the last block inclusive, Bukkit the far face exclusive.
        return new BoundingBox(b[0], b[1], b[2], b[3] + 1.0, b[4] + 1.0, b[5] + 1.0);
    }

    private static Structure resolve(String name) {
        NamespacedKey key = NamespacedKey.fromString(name);
        return key == null ? null : Registry.STRUCTURE.get(key);
    }

    static boolean listensForGeneration() {
        return !Bridge.shuttingDown && AsyncStructureGenerateEvent.getHandlerList().getRegisteredListeners().length > 0;
    }

    static int structureGenerate(int dimension, String name, int cx, int cz, int[] bounds,
                                 boolean command, int[] io, String[] entities, int[] rejected,
                                 int minY, int[] terrain, String[] tiles, int[] biomes, String[] biomeNames) {
        if (!listensForGeneration()) return 0;
        McsServer server = Bridge.server();
        McsWorld world = server.generationWorld(dimension);
        if (world == null) return 0;
        Structure structure = resolve(name);
        if (structure == null) return 0;
        var cause = command ? AsyncStructureGenerateEvent.Cause.COMMAND
                            : AsyncStructureGenerateEvent.Cause.WORLD_GENERATION;
        var event = new AsyncStructureGenerateEvent(world, !server.isPrimaryThread(), cause,
                structure, box(bounds), cx, cz);
        Events.call(event);
        var transformers = event.getBlockTransformers().values();
        var filters = event.getEntityTransformers().values();
        if (transformers.isEmpty() && filters.isEmpty()) return 0;
        try (var column = new StructureRegion(world, cx, cz, minY, terrain, tiles[0], biomes, biomeNames)) {
            LimitedRegion region = column.view();
            // A transformer's result commits after its callback. A later callback can edit
            // that result through the region, without mutating getWorld() or getOriginal().
            for (int i = 0; i < io.length; i += 5) {
                Pos pos = new Pos(io[i], io[i + 1], io[i + 2]);
                int previous = io[i + 3], proposed = io[i + 4];
                int placed = proposed;
                if (!transformers.isEmpty()) {
                    BlockState original = column.proposed(pos.state(proposed), null);
                    var state = new BlockTransformer.TransformationState() {
                        @Override public BlockState getOriginal() { return original.copy(); }
                        @Override public BlockState getWorld() { return pos.state(previous); }
                    };
                    BlockState current = state.getOriginal();
                    for (BlockTransformer transformer : transformers) {
                        BlockState result = transformer.transform(region, pos.x, pos.y, pos.z, current, state);
                        if (result != null) current = result;
                    }
                    placed = McsBlockData.stateOf(current.getBlockData());
                    column.finishTile(pos.x, pos.y, pos.z, current, null);
                }
                int offset = column.index(pos.x, pos.y, pos.z);
                if (offset >= 0) terrain[offset] = placed;
                else if (placed != proposed) throw new IllegalArgumentException("Block outside placement chunk");
            }
            int changed = 0;
            for (int i = 0; i < entities.length && !filters.isEmpty(); i++) {
                if (entities[i].isEmpty()) continue;
                var nbt = Nbt.read(Nbt.fromHex(entities[i]));
                if (!(nbt.get("Pos") instanceof java.util.List<?> xyz) || xyz.size() < 3) continue;
                var entity = McsStructureManager.TemplateEntity.of(Map.of("nbt", nbt, "pos", xyz));
                if (entity == null) continue;
                Location at = entity.getLocation();
                if (!Double.isFinite(at.getX()) || !Double.isFinite(at.getY()) || !Double.isFinite(at.getZ())
                        || !region.isInRegion(at)) continue;
                try (var candidate = new StructureEntity(entity, nbt)) {
                    var view = candidate.view();
                    boolean keep = true;
                    for (var filter : filters) {
                        keep = filter.transform(region, at.getBlockX(), at.getBlockY(), at.getBlockZ(), view, keep);
                    }
                    if (!keep) {
                        rejected[i] = 1;
                        changed++;
                    } else {
                        String delta = candidate.changes();
                        if (delta != null) {
                            entities[i] = delta;
                            rejected[i] = 2;
                            changed++;
                        }
                    }
                }
            }
            for (int i = 0; i < io.length; i += 5) {
                int offset = column.index(io[i], io[i + 1], io[i + 2]);
                if (offset >= 0 && io[i + 4] != terrain[offset]) {
                    io[i + 4] = terrain[offset];
                    changed++;
                }
            }
            // Rust also needs the column back for edits outside the original footprint.
            boolean tileEdits = column.exportTiles(tiles);
            boolean added = column.additions().export(tiles);
            return (column.edited() || tileEdits || added) && changed == 0 ? 1 : changed;
        }
    }

    private record Pos(int x, int y, int z) {
        BlockState state(int id) {
            return new McsStructureManager.TemplateBlockState(McsBlockData.ofState(id), x, y, z);
        }
    }

    static int structureSpawn(int dimension, String name, int cx, int cz, int[] bounds) {
        if (Bridge.shuttingDown || AsyncStructureSpawnEvent.getHandlerList().getRegisteredListeners().length == 0) return 0;
        McsServer server = Bridge.server();
        McsWorld world = server.generationWorld(dimension);
        if (world == null) return 0;
        Structure structure = resolve(name);
        if (structure == null) return 0;
        AsyncStructureSpawnEvent event = new AsyncStructureSpawnEvent(world, structure, box(bounds), cx, cz);
        // /locate and API calls can synchronously compute an uncached start on the tick thread.
        // Do not submit to the tick scheduler (the caller is waiting for the verdict).
        if (server.isPrimaryThread()) {
            CompletableFuture.runAsync(() -> Events.call(event), Thread::startVirtualThread).join();
        } else {
            Events.call(event);
        }
        return event.isCancelled() ? Events.CANCELLED : 0;
    }
}
