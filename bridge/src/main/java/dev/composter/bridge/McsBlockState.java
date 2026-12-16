package dev.composter.bridge;

import java.util.List;

import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.block.BlockState;
import org.bukkit.block.data.BlockData;
import org.bukkit.metadata.MetadataValue;
import org.bukkit.plugin.Plugin;

import dev.composter.bridge.stub.BlockStateStub;

/** Snapshot of a block's state at the moment {@code getState()} was called. */
final class McsBlockState extends BlockStateStub {
    private final McsBlock block;
    private final int original;
    private int state;
    /** The data handed out by {@code getBlockData()}; like Bukkit's, it is the live data of the snapshot. */
    private BlockData data;

    McsBlockState(McsBlock block, int stateId) {
        this.block = block;
        this.original = stateId;
        this.state = stateId;
    }

    @Override public BlockState copy() { return copy(getLocation()); }

    @Override
    public BlockState copy(Location location) {
        if (location == null) throw new IllegalArgumentException("location");
        return new McsStructureManager.TemplateBlockState(getBlockData(),
                location.getBlockX(), location.getBlockY(), location.getBlockZ());
    }

    @Override public byte getLightLevel() { return block.getLightLevel(); }

    McsBlockState(McsBlock block) {
        this.block = block;
        this.original = block.stateId();
        this.state = original;
    }

    @Override public Block getBlock() { return block; }
    @Override public org.bukkit.Chunk getChunk() { return block.getChunk(); }
    /** The state id of the snapshot, including changes made through the data object it handed out. */
    int stateId() { return data == null ? state : McsBlockData.stateOf(data); }

    @Override public Material getType() { return BlockIds.material(stateId()); }

    @Override
    public void setType(Material type) {
        int id = BlockIds.defaultState(type);
        if (id < 0) throw new IllegalArgumentException(type + " is not a block");
        state = id;
        data = null;
    }

    @Override
    public BlockData getBlockData() {
        if (data == null) data = McsBlockData.ofState(state);
        return data;
    }

    @Override
    public void setBlockData(BlockData data) {
        state = McsBlockData.stateOf(data);
        this.data = null;
    }
    @Override public int getX() { return block.getX(); }
    @Override public int getY() { return block.getY(); }
    @Override public int getZ() { return block.getZ(); }
    @Override public World getWorld() { return block.getWorld(); }
    @Override public Location getLocation() { return block.getLocation(); }
    @Override public Location getLocation(Location loc) { return block.getLocation(loc); }
    @Override public boolean isPlaced() { return true; }
    @Override public boolean update() { return update(false); }
    @Override public boolean update(boolean force) { return update(force, true); }

    @Override
    public boolean update(boolean force, boolean applyPhysics) {
        // Like Bukkit: without force, a block that changed its kind since the snapshot is left alone.
        if (!force && BlockIds.material(block.stateId()) != BlockIds.material(original)) return false;
        return block.getWorld() instanceof McsWorld w && w.setStateAt(block.getX(), block.getY(), block.getZ(), stateId());
    }

    @Override public void setMetadata(String key, MetadataValue value) { block.setMetadata(key, value); }
    @Override public List<MetadataValue> getMetadata(String key) { return block.getMetadata(key); }
    @Override public boolean hasMetadata(String key) { return block.hasMetadata(key); }
    @Override public void removeMetadata(String key, Plugin plugin) { block.removeMetadata(key, plugin); }

    // ---- legacy data: there is no legacy material table, so the raw data of every block is 0 ----

    @Override public byte getRawData() { return 0; }
    @Override public void setRawData(byte data) { }
    @Override public org.bukkit.material.MaterialData getData() { return new org.bukkit.material.MaterialData(getType(), getRawData()); }

    @Override
    public void setData(org.bukkit.material.MaterialData data) {
        if (data == null) throw new IllegalArgumentException("data");
        setType(data.getItemType());
    }
}
