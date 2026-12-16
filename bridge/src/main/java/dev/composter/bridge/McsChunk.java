package dev.composter.bridge;

import org.bukkit.Location;
import org.bukkit.World;
import org.bukkit.block.Block;

import dev.composter.bridge.stub.ChunkStub;

/** A chunk coordinate of a {@link McsWorld}; the core keeps its chunks loaded around players, so loading is a no-op. */
final class McsChunk extends ChunkStub {
    private final McsWorld world;
    private final int x;
    private final int z;

    McsChunk(McsWorld world, int x, int z) {
        this.world = world;
        this.x = x;
        this.z = z;
    }

    @Override
    public org.bukkit.persistence.PersistentDataContainer getPersistentDataContainer() {
        return world.server().pdc().container("chunk:" + world.dimension() + ":" + x + ":" + z);
    }

    @Override public java.util.Collection<org.bukkit.generator.structure.GeneratedStructure> getStructures() {
        return McsExtras.structures(world.server(), world, x, z, null);
    }

    @Override public java.util.Collection<org.bukkit.generator.structure.GeneratedStructure> getStructures(org.bukkit.generator.structure.Structure structure) {
        if (structure == null) throw new IllegalArgumentException("structure");
        return McsExtras.structures(world.server(), world, x, z, structure);
    }

    @Override public int getX() { return x; }
    @Override public int getZ() { return z; }
    @Override public World getWorld() { return world; }
    @Override public boolean isLoaded() { return world.isChunkLoaded(x, z); }
    @Override public boolean isGenerated() { return world.isChunkGenerated(x, z); }
    @Override public boolean load() { return load(true); }
    @Override public boolean load(boolean generate) { return world.loadChunk(x, z, generate); }
    @Override public boolean unload() { return unload(true); }
    @Override public boolean unload(boolean save) { return world.unloadChunk(x, z, save); }
    @Override public boolean isForceLoaded() { return world.isChunkForceLoaded(x, z); }
    @Override public void setForceLoaded(boolean forced) { world.setChunkForceLoaded(x, z, forced); }
    @Override public Block getBlock(int bx, int by, int bz) { return world.getBlockAt(x * 16 + bx, by, z * 16 + bz); }
    @Override
    public boolean contains(org.bukkit.block.data.BlockData data) {
        if (data == null) throw new IllegalArgumentException("data cannot be null");
        int wanted = McsBlockData.stateOf(data);
        for (int y = world.getMinHeight(); y < world.getMaxHeight(); y++) {
            for (int bz = 0; bz < 16; bz++) {
                for (int bx = 0; bx < 16; bx++) {
                    if (world.stateAt(x * 16 + bx, y, z * 16 + bz) == wanted) return true;
                }
            }
        }
        return false;
    }

    /** True when any 4x4x4 biome cell of the chunk has this biome (vanilla stores biomes in such cells). */
    @Override
    public boolean contains(org.bukkit.block.Biome biome) {
        if (biome == null) throw new IllegalArgumentException("biome cannot be null");
        for (int y = world.getMinHeight(); y < world.getMaxHeight(); y += 4) {
            for (int bz = 0; bz < 16; bz += 4) {
                for (int bx = 0; bx < 16; bx += 4) {
                    if (world.getBiome(x * 16 + bx, y, z * 16 + bz) == biome) return true;
                }
            }
        }
        return false;
    }
    @Override public boolean equals(Object o) { return o instanceof McsChunk c && c.x == x && c.z == z && c.world == world; }
    @Override public int hashCode() { return 31 * x + z; }
    @Override public String toString() { return "Chunk{x=" + x + ",z=" + z + "}"; }

    @Override
    public org.bukkit.entity.Entity[] getEntities() {
        java.util.List<org.bukkit.entity.Entity> out = new java.util.ArrayList<>();
        for (org.bukkit.entity.Entity e : world.getEntities()) {
            Location l = e.getLocation();
            if ((l.getBlockX() >> 4) == x && (l.getBlockZ() >> 4) == z) out.add(e);
        }
        return out.toArray(new org.bukkit.entity.Entity[0]);
    }

    @Override public boolean isEntitiesLoaded() { return isLoaded(); }

    @Override
    public boolean isSlimeChunk() {
        long seed = world.getSeed();
        return new java.util.Random(seed + (long) (x * x * 4987142) + (long) (x * 5947611) + (long) (z * z) * 4392871L + (long) (z * 389711) ^ 987234911L)
                .nextInt(10) == 0;
    }

    @Override public boolean addPluginChunkTicket(org.bukkit.plugin.Plugin plugin) { return world.addPluginChunkTicket(x, z, plugin); }
    @Override public boolean removePluginChunkTicket(org.bukkit.plugin.Plugin plugin) { return world.removePluginChunkTicket(x, z, plugin); }

    private long inhabited;

    @Override public long getInhabitedTime() { return inhabited; }
    @Override public void setInhabitedTime(long ticks) { inhabited = ticks; }
    @Override public org.bukkit.Chunk.LoadLevel getLoadLevel() { return isLoaded() ? org.bukkit.Chunk.LoadLevel.ENTITY_TICKING : org.bukkit.Chunk.LoadLevel.UNLOADED; }
    @Override public java.util.Collection<org.bukkit.entity.Player> getPlayersSeeingChunk() { return world.getPlayersSeeingChunk(x, z); }

    @Override public org.bukkit.ChunkSnapshot getChunkSnapshot() { return getChunkSnapshot(true, false, false); }

    @Override
    public org.bukkit.ChunkSnapshot getChunkSnapshot(boolean includeMaxBlockY, boolean includeBiome, boolean includeBiomeTempRain) {
        return McsChunkSnapshot.capture(world, x, z, includeBiome || includeBiomeTempRain, false);
    }

    @Override
    public org.bukkit.block.BlockState[] getTileEntities() {
        String[] tiles = world.chunkTiles(x, z);
        org.bukkit.block.BlockState[] out = new org.bukkit.block.BlockState[tiles.length];
        for (int i = 0; i < tiles.length; i++) {
            String[] p = tiles[i].split(";");
            out[i] = world.getBlockAt(Integer.parseInt(p[0]), Integer.parseInt(p[1]), Integer.parseInt(p[2])).getState();
        }
        return out;
    }

    @Override
    public java.util.Collection<org.bukkit.plugin.Plugin> getPluginChunkTickets() {
        return world.getPluginChunkTickets(x, z);
    }
}
