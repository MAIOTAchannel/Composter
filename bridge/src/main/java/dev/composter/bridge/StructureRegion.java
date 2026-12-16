package dev.composter.bridge;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;

import org.bukkit.HeightMap;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.block.Biome;
import org.bukkit.block.data.BlockData;
import org.bukkit.generator.LimitedRegion;

/**
 * The centre chunk only (buffer 0), minY inclusive to minY + height exclusive.
 * No call here may reach the live world. The array is a private copy containing the
 * terrain before this structure; completed block transforms and explicit writes
 * become visible in order. The last write at a coordinate wins. Only the dispatch
 * thread can use this view, and only until the event's transformers finish.
 */
final class StructureRegion implements InvocationHandler, AutoCloseable {
    private final int cx, cz, minY;
    private final Thread owner = Thread.currentThread();
    private final McsWorld world;
    private int[] terrain;
    private int[] biomes;
    private String[] biomeNames;
    private boolean edited;
    private final StructureTiles tiles;
    private final StructureAdditions additions = new StructureAdditions();

    StructureAdditions additions() {
        requireActive();
        return additions;
    }

    StructureRegion(McsWorld world, int cx, int cz, int minY, int[] terrain) {
        this(world, cx, cz, minY, terrain, null, null, null);
    }

    StructureRegion(McsWorld world, int cx, int cz, int minY, int[] terrain, String input,
                    int[] biomes, String[] biomeNames) {
        if (biomes != null && (biomeNames == null || (minY & 3) != 0
                || (terrain.length & 1023) != 0 || biomes.length != terrain.length / 64)) {
            throw new IllegalArgumentException("quart grid extent");
        }
        this.biomes = biomes;
        this.biomeNames = biomeNames;
        if (terrain.length == 0 || (terrain.length & 255) != 0) throw new IllegalArgumentException("chunk extent");
        this.world = world;
        this.cx = cx;
        this.cz = cz;
        this.minY = minY;
        this.terrain = terrain;
        this.tiles = new StructureTiles(this, input);
    }

    LimitedRegion view() {
        return (LimitedRegion) Proxy.newProxyInstance(LimitedRegion.class.getClassLoader(),
                new Class<?>[] {LimitedRegion.class}, this);
    }

    @Override public void close() { terrain = null; biomes = null; biomeNames = null; tiles.clear(); additions.clear(); }
    boolean edited() { return edited; }

    int index(int x, int y, int z) {
        if ((x >> 4) != cx || (z >> 4) != cz || y < minY || (long) y - minY >= terrain.length / 256) return -1;
        return ((y - minY) << 8) | ((z & 15) << 4) | (x & 15);
    }

    void requireActive() {
        if (Thread.currentThread() != owner || terrain == null) {
            throw new IllegalStateException("Structure region is only valid during its transformer callback");
        }
    }

    boolean exportTiles(String[] io) { return tiles.export(io); }

    org.bukkit.block.BlockState proposed(org.bukkit.block.BlockState base, java.util.Map<String, Object> tags) {
        requireActive();
        return tiles.proposed(index(base.getX(), base.getY(), base.getZ()), base, tags);
    }

    void finishTile(int x, int y, int z, org.bukkit.block.BlockState result, java.util.Map<String, Object> tags) {
        requireActive();
        int offset = index(x, y, z);
        if (offset >= 0) tiles.finish(offset, result, tags);
    }

    org.bukkit.block.BlockState stateAt(int offset) {
        requireActive();
        if (offset < 0 || offset >= terrain.length) return null;
        var data = McsBlockData.ofState(terrain[offset]);
        return tiles.snapshot(offset, new McsStructureManager.TemplateBlockState(data,
                cx * 16 + (offset & 15), minY + (offset >> 8), cz * 16 + ((offset >> 4) & 15)));
    }

    boolean updateTile(int offset, org.bukkit.block.BlockState state, java.util.Map<String, Object> tags) {
        requireActive();
        var data = state.getBlockData();
        if (offset < 0 || offset >= terrain.length) return false;
        var current = McsBlockData.ofState(terrain[offset]);
        if (!tags.get("id").equals(StructureTiles.kind(data.getMaterial()))
                || current.getMaterial() != data.getMaterial()
                || StructureInventory.supports(current) != StructureInventory.supports(data)) return false;
        int stateId = McsBlockData.stateOf(data);
        if (terrain[offset] == stateId && tiles.same(offset, tags)) return true;
        terrain[offset] = stateId;
        tiles.put(offset, tags);
        edited = true;
        return true;
    }

    @Override
    public Object invoke(Object proxy, Method method, Object[] args) {
        String op = method.getName();
        if (op.equals("equals")) return proxy == args[0];
        if (op.equals("hashCode")) return System.identityHashCode(proxy);
        if (op.equals("toString")) return "StructureRegion{" + cx + "," + cz + "}";
        requireActive();
        // Non-randomized spawns (and 2/3-arg spawn overloads for cow/chicken/pig) use the detached generation path.
        if (op.equals("spawnEntity") || op.equals("spawn")) {
            if (args.length == 2 || (args.length == 3 && args[2] instanceof java.util.function.Consumer<?>)) {
                return additions.spawn((LimitedRegion) proxy, (Location) args[0], args[1],
                        args.length == 3 ? args[2] : null);
            }
            if (args.length >= 3 && Boolean.FALSE.equals(args[2])) {
                return additions.spawn((LimitedRegion) proxy, (Location) args[0], args[1],
                        args.length == 4 ? args[3] : null);
            }
        }
        return switch (op) {
            case "createEntity" -> additions.create((LimitedRegion) proxy, (Location) args[0], (Class<?>) args[1]);
            case "addEntity" -> additions.add((org.bukkit.entity.Entity) args[0]);
            case "getEntities" -> additions.entities(org.bukkit.entity.Entity.class);
            case "getLivingEntities" -> additions.entities(org.bukkit.entity.LivingEntity.class);
            case "getEntitiesByClass" -> additions.entities((Class<?>) args[0]);
            case "getEntitiesByClasses" -> additions.entities((Class<?>[]) args[0]);
            case "getTileEntities" -> tiles.all();
            case "getBuffer" -> 0;
            case "getHighestBlockYAt" -> {
                int x, z;
                if (args[0] instanceof Location l) {
                    if (l.getWorld() != null && l.getWorld() != world) {
                        throw new IllegalArgumentException("Location belongs to another world");
                    }
                    l.checkFinite();
                    x = l.getBlockX();
                    z = l.getBlockZ();
                } else {
                    x = (int) args[0];
                    z = (int) args[1];
                }
                int base = index(x, minY, z);
                if (base < 0) throw new IllegalArgumentException("Outside structure region: " + x + "," + z);
                HeightMap map = args[args.length - 1] instanceof HeightMap h ? h : HeightMap.MOTION_BLOCKING;
                int dy = (terrain.length >> 8) - 1;
                while (dy >= 0 && !HeightmapData.matches(terrain[base + (dy << 8)], map)) dy--;
                yield minY + dy;
            }
            case "isInRegion", "getBiome", "setBiome", "getBlockState", "getType", "getBlockData", "setBlockData", "setType" -> {
                int x, y, z;
                if (args[0] instanceof Location l) {
                    if (l.getWorld() != null && l.getWorld() != world) {
                        if (op.equals("isInRegion")) yield false;
                        throw new IllegalArgumentException("Location belongs to another world");
                    }
                    l.checkFinite();
                    x = l.getBlockX();
                    y = l.getBlockY();
                    z = l.getBlockZ();
                } else {
                    x = (int) args[0];
                    y = (int) args[1];
                    z = (int) args[2];
                }
                int offset = index(x, y, z);
                if (op.equals("isInRegion")) yield offset >= 0;
                if (offset < 0) throw new IllegalArgumentException("Outside structure region: " + x + "," + y + "," + z);
                if (op.equals("getBiome") || op.equals("setBiome")) {
                    if (biomes == null) throw new UnsupportedOperationException("The snapshot was taken without biomes");
                    // Cells are 4x4x4, in raw storage order, not the fuzzy climate lookup.
                    int q = (((y - minY) >> 2) << 4) | (z & 12) | ((x & 15) >> 2);
                    if (op.equals("getBiome")) {
                        int id = biomes[q];
                        if (id < 0 || id >= biomeNames.length) {
                            throw new IllegalStateException("Unknown biome index in this cell: " + id);
                        }
                        var key = org.bukkit.NamespacedKey.fromString(biomeNames[id]);
                        Biome biome = key == null ? null : org.bukkit.Registry.BIOME.get(key);
                        yield biome == null ? Biome.CUSTOM : biome;
                    }
                    Biome biome = (Biome) java.util.Objects.requireNonNull(args[args.length - 1], "biome");
                    if (biome == Biome.CUSTOM) throw new IllegalArgumentException("Cannot set the custom biome");
                    String key = biome.getKey().toString();
                    int id = java.util.Arrays.asList(biomeNames).indexOf(key);
                    if (id < 0) throw new IllegalArgumentException("Unknown biome: " + key);
                    if (biomes[q] != id) {
                        biomes[q] = id;
                        edited = true;
                    }
                    yield null;
                }
                if (op.equals("setType") || op.equals("setBlockData")) {
                    Object value = args[args.length - 1];
                    BlockData data = op.equals("setType") ? McsBlockData.ofMaterial((Material) value) : (BlockData) value;
                    int id = McsBlockData.stateOf(data);
                    if (terrain[offset] != id) {
                        if (McsBlockData.ofState(terrain[offset]).getMaterial() != data.getMaterial()) {
                            tiles.replaced(offset);
                        }
                        terrain[offset] = id;
                        edited = true;
                    }
                    yield null;
                }
                BlockData data = McsBlockData.ofState(terrain[offset]);
                yield switch (op) {
                    case "getType" -> data.getMaterial();
                    case "getBlockData" -> data;
                    default -> stateAt(offset);
                };
            }
            default -> throw new UnsupportedOperationException("Structure region: " + op);
        };
    }
}
