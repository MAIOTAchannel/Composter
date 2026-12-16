package dev.composter.bridge;

import org.bukkit.ChunkSnapshot;
import org.bukkit.Material;
import org.bukkit.block.Biome;
import org.bukkit.block.data.BlockData;

/**
 * A frozen copy of one chunk: the block states (one core call for the whole chunk), the biome of each 4x4x4 cell and
 * the world time at the capture. Light comes from the live world (the core keeps no frozen light), and the legacy
 * block data is always 0.
 */
final class McsChunkSnapshot implements ChunkSnapshot {
    private final McsWorld world;
    private final int x;
    private final int z;
    private final int minY;
    private final int[] states; // [(y - minY) * 256 + zz * 16 + xx]
    private final String[] biomes; // [((y - minY) >> 2) * 16 + (zz >> 2) * 4 + (xx >> 2)], null when not captured
    private final long captured;

    private McsChunkSnapshot(McsWorld world, int x, int z, int minY, int[] states, String[] biomes, long captured) {
        this.world = world;
        this.x = x;
        this.z = z;
        this.minY = minY;
        this.states = states;
        this.biomes = biomes;
        this.captured = captured;
    }

    static McsChunkSnapshot capture(McsWorld world, int x, int z, boolean includeBiome, boolean empty) {
        int minY = world.getMinHeight();
        int maxY = world.getMaxHeight() - 1;
        int[] states = new int[(maxY - minY + 1) * 256];
        if (!empty) {
            String[] rows = world.chunkStates(x, z, minY, maxY);
            for (int i = 0; i < rows.length; i++) {
                String[] cells = rows[i].split(",");
                for (int c = 0; c < 256; c++) states[i * 256 + c] = Integer.parseInt(cells[c]);
            }
        }
        String[] biomes = null;
        if (includeBiome) {
            int cells = ((maxY - minY) >> 2) + 1;
            biomes = new String[cells * 16];
            for (int cy = 0; cy < cells; cy++) {
                for (int cz = 0; cz < 4; cz++) {
                    for (int cx = 0; cx < 4; cx++) {
                        biomes[cy * 16 + cz * 4 + cx] = world.biomeKeyAt(x * 16 + cx * 4, minY + cy * 4, z * 16 + cz * 4);
                    }
                }
            }
        }
        return new McsChunkSnapshot(world, x, z, minY, states, biomes, world.getFullTime());
    }

    private int index(int xx, int y, int zz) {
        if (xx < 0 || xx > 15 || zz < 0 || zz > 15) throw new IllegalArgumentException("x and z must be in 0..15: " + xx + ", " + zz);
        if (y < minY || y >= world.getMaxHeight()) throw new IllegalArgumentException("y is outside the world: " + y);
        return (y - minY) * 256 + zz * 16 + xx;
    }

    @Override public int getX() { return x; }
    @Override public int getZ() { return z; }
    @Override public String getWorldName() { return world.getName(); }
    @Override public Material getBlockType(int xx, int y, int zz) { return BlockIds.material(states[index(xx, y, zz)]); }
    @Override public BlockData getBlockData(int xx, int y, int zz) { return McsBlockData.ofState(states[index(xx, y, zz)]); }
    @Override public int getData(int xx, int y, int zz) { index(xx, y, zz); return 0; }
    @Override public int getBlockSkyLight(int xx, int y, int zz) { index(xx, y, zz); return world.getBlockAt(x * 16 + xx, y, z * 16 + zz).getLightFromSky(); }
    @Override public int getBlockEmittedLight(int xx, int y, int zz) { index(xx, y, zz); return world.getBlockAt(x * 16 + xx, y, z * 16 + zz).getLightFromBlocks(); }

    @Override
    public int getHighestBlockYAt(int xx, int zz) {
        for (int y = world.getMaxHeight() - 1; y >= minY; y--) {
            if (!BlockIds.material(states[index(xx, y, zz)]).isAir()) return y;
        }
        return minY - 1;
    }

    private Biome biome(int xx, int y, int zz) {
        index(xx, y, zz);
        if (biomes == null) throw new UnsupportedOperationException("The snapshot was taken without biomes");
        String key = biomes[((y - minY) >> 2) * 16 + (zz >> 2) * 4 + (xx >> 2)];
        Biome b = key == null ? null : org.bukkit.Registry.BIOME.get(org.bukkit.NamespacedKey.fromString(key));
        return b == null ? Biome.PLAINS : b;
    }

    @Override public Biome getBiome(int xx, int zz) { return biome(xx, world.getSeaLevel(), zz); }
    @Override public Biome getBiome(int xx, int y, int zz) { return biome(xx, y, zz); }
    @Override public double getRawBiomeTemperature(int xx, int zz) { return getRawBiomeTemperature(xx, world.getSeaLevel(), zz); }

    @Override
    public double getRawBiomeTemperature(int xx, int y, int zz) {
        index(xx, y, zz);
        if (biomes == null) throw new UnsupportedOperationException("The snapshot was taken without biomes");
        return BiomeClimate.temperature(biomes[((y - minY) >> 2) * 16 + (zz >> 2) * 4 + (xx >> 2)], y);
    }

    @Override public long getCaptureFullTime() { return captured; }

    @Override
    public boolean isSectionEmpty(int section) {
        int from = (section * 16) * 256;
        if (section < 0 || from + 4096 > states.length) throw new IllegalArgumentException("section " + section);
        int air = BlockIds.defaultState(Material.AIR);
        for (int i = from; i < from + 4096; i++) if (states[i] != air) return false;
        return true;
    }

    @Override
    public boolean contains(BlockData block) {
        int wanted = McsBlockData.stateOf(block);
        for (int s : states) if (s == wanted) return true;
        return false;
    }

    @Override
    public boolean contains(Biome biome) {
        if (biomes == null) throw new UnsupportedOperationException("The snapshot was taken without biomes");
        String key = biome.getKey().toString();
        for (String b : biomes) if (key.equals(b)) return true;
        return false;
    }
}
