package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collection;
import java.util.List;
import java.util.Objects;

import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.block.Biome;
import org.bukkit.block.BlockFace;
import org.bukkit.block.PistonMoveReaction;
import org.bukkit.entity.Entity;
import org.bukkit.inventory.ItemStack;
import org.bukkit.util.BoundingBox;
import org.bukkit.util.VoxelShape;
import org.bukkit.block.BlockState;
import org.bukkit.block.data.BlockData;
import org.bukkit.metadata.MetadataValue;
import org.bukkit.plugin.Plugin;

import dev.composter.bridge.stub.BlockStub;

/** A block position in the (single) world. Reads and writes go to the core on every call. */
final class McsBlock extends BlockStub {
    private final McsWorld world;
    private final McsServer server;
    private final int x;
    private final int y;
    private final int z;

    McsBlock(McsWorld world, int x, int y, int z) {
        this.world = world;
        this.server = world.server();
        this.x = x;
        this.y = y;
        this.z = z;
    }

    int stateId() {
        return world.stateAt(x, y, z);
    }

    @Override public int getX() { return x; }
    @Override public int getY() { return y; }
    @Override public int getZ() { return z; }
    @Override public World getWorld() { return world; }
    @Override public Location getLocation() { return new Location(world, x, y, z); }

    @Override
    public Location getLocation(Location loc) {
        if (loc != null) {
            loc.setWorld(world);
            loc.setX(x);
            loc.setY(y);
            loc.setZ(z);
            loc.setYaw(0);
            loc.setPitch(0);
        }
        return loc;
    }

    @Override public Material getType() { return BlockIds.material(stateId()); }
    @Override public void setType(Material type) { setType(type, true); }

    @Override
    public void setType(Material type, boolean applyPhysics) {
        int state = BlockIds.defaultState(Objects.requireNonNull(type, "type"));
        if (state < 0) throw new IllegalArgumentException(type + " is not a block");
        world.setStateAt(x, y, z, state);
    }

    /**
     * Bone meal on the blocks that grow by age (crops, stems, berry bushes), by the vanilla amounts. Saplings, grass and
     * the other spreading fertilizables are not done here: they return false.
     */
    @Override
    public boolean applyBoneMeal(org.bukkit.block.BlockFace face) {
        if (face == null) throw new IllegalArgumentException("face");
        BlockData data = getBlockData();
        if (!(data instanceof org.bukkit.block.data.Ageable ageable) || ageable.getAge() >= ageable.getMaximumAge()) return false;
        Material type = getType();
        java.util.concurrent.ThreadLocalRandom random = java.util.concurrent.ThreadLocalRandom.current();
        int add;
        if (type == Material.BEETROOTS) {
            if (random.nextFloat() >= 0.75f) return true;
            add = 1;
        } else if (type == Material.SWEET_BERRY_BUSH || type == Material.PITCHER_CROP || type == Material.TORCHFLOWER_CROP) {
            add = 1;
        } else if (org.bukkit.Tag.CROPS.isTagged(type)) {
            add = 2 + random.nextInt(4);
        } else {
            return false;
        }
        ageable.setAge(Math.min(ageable.getMaximumAge(), ageable.getAge() + add));
        setBlockData(ageable);
        return true;
    }

    @Override public BlockData getBlockData() { return McsBlockData.ofState(stateId()); }
    @Override public void setBlockData(BlockData data) { setBlockData(data, true); }

    @Override
    public void setBlockData(BlockData data, boolean applyPhysics) {
        Objects.requireNonNull(data, "data");
        world.setStateAt(x, y, z, McsBlockData.stateOf(data));
    }

    @Override public boolean isEmpty() { return getType().isAir(); }

    @Override
    public boolean isLiquid() {
        Material m = getType();
        return m == Material.WATER || m == Material.LAVA;
    }

    @Override public Block getRelative(int dx, int dy, int dz) { return world.getBlockAt(x + dx, y + dy, z + dz); }
    @Override public Block getRelative(BlockFace face) { return getRelative(face.getModX(), face.getModY(), face.getModZ()); }

    @Override
    public Block getRelative(BlockFace face, int distance) {
        return getRelative(face.getModX() * distance, face.getModY() * distance, face.getModZ() * distance);
    }

    @Override
    public BlockFace getFace(Block block) {
        for (BlockFace f : BlockFace.values()) {
            if (x + f.getModX() == block.getX() && y + f.getModY() == block.getY() && z + f.getModZ() == block.getZ()
                    && block.getWorld().equals(world)) {
                return f;
            }
        }
        return null;
    }

    // Light, biome

    @Override
    public String getTranslationKey() {
        return "block." + getType().getKey().getNamespace() + "." + getType().getKey().getKey();
    }

    @Override public byte getLightFromBlocks() { return (byte) ((server.core().light(x, y, z) >> 4) & 15); }
    @Override public byte getLightFromSky() { return (byte) (server.core().light(x, y, z) & 15); }

    @Override
    public byte getLightLevel() {
        int l = server.core().light(x, y, z);
        return (byte) Math.max((l >> 4) & 15, l & 15);
    }

    @Override public void setBiome(Biome biome) { world.setBiome(x, y, z, biome); }

    @Override public double getTemperature() { return BiomeClimate.temperature(String.valueOf(server.core().biome(x, y, z)), y); }
    @Override public double getHumidity() { return BiomeClimate.humidity(String.valueOf(server.core().biome(x, y, z))); }

    @Override
    public Biome getBiome() {
        String id = server.core().biome(x, y, z);
        Biome biome = id == null ? null : Registry.BIOME.get(NamespacedKey.fromString(id));
        return biome != null ? biome : Biome.PLAINS;
    }

    // Redstone: power the neighbour in the given direction delivers to this block

    private static int faceIndex(BlockFace f) {
        return switch (f) {
            case DOWN -> 0;
            case UP -> 1;
            case NORTH -> 2;
            case SOUTH -> 3;
            case WEST -> 4;
            case EAST -> 5;
            default -> -1;
        };
    }

    @Override
    public int getBlockPower(BlockFace face) {
        if (face == BlockFace.SELF) return getBlockPower();
        int i = faceIndex(Objects.requireNonNull(face, "face"));
        return i < 0 ? 0 : server.core().powerFrom(x, y, z, i);
    }

    @Override
    public int getBlockPower() {
        int max = 0;
        for (int i = 0; i < 6; i++) max = Math.max(max, server.core().powerFrom(x, y, z, i));
        return max;
    }

    @Override public boolean isBlockPowered() { return getBlockPower() > 0; }
    @Override public boolean isBlockIndirectlyPowered() { return getBlockPower() > 0; }
    @Override public boolean isBlockFacePowered(BlockFace face) { return getBlockPower(face) > 0; }
    @Override public boolean isBlockFaceIndirectlyPowered(BlockFace face) { return getBlockPower(face) > 0; }

    // Static block data

    private Dto.BlockProps props() {
        return server.core().blockProps(stateId());
    }

    @Override
    public boolean isPassable() {
        Dto.BlockProps p = props();
        return p == null || p.boxes().isEmpty();
    }

    @Override
    public PistonMoveReaction getPistonMoveReaction() {
        Dto.BlockProps p = props();
        if (p == null) return PistonMoveReaction.MOVE;
        return switch (p.pushReaction()) {
            case 1 -> PistonMoveReaction.PUSH_ONLY;
            case 2 -> PistonMoveReaction.BREAK;
            case 3 -> PistonMoveReaction.BLOCK;
            case 4 -> PistonMoveReaction.IGNORE;
            default -> PistonMoveReaction.MOVE;
        };
    }

    @Override
    public BoundingBox getBoundingBox() {
        Dto.BlockProps p = props();
        if (p == null || p.boxes().isEmpty()) return new BoundingBox(x, y, z, x, y, z);
        double[] u = null;
        for (double[] b : p.boxes()) {
            if (u == null) {
                u = b.clone();
            } else {
                for (int i = 0; i < 3; i++) u[i] = Math.min(u[i], b[i]);
                for (int i = 3; i < 6; i++) u[i] = Math.max(u[i], b[i]);
            }
        }
        return new BoundingBox(x + u[0], y + u[1], z + u[2], x + u[3], y + u[4], z + u[5]);
    }

    @Override
    public VoxelShape getCollisionShape() {
        Dto.BlockProps p = props();
        List<BoundingBox> boxes = new ArrayList<>();
        if (p != null) {
            for (double[] b : p.boxes()) boxes.add(new BoundingBox(b[0], b[1], b[2], b[3], b[4], b[5]));
        }
        return new VoxelShape() {
            @Override public Collection<BoundingBox> getBoundingBoxes() { return boxes.stream().map(BoundingBox::clone).toList(); }

            @Override
            public boolean overlaps(BoundingBox box) {
                return boxes.stream().anyMatch(b -> b.overlaps(box));
            }
        };
    }

    @Override
    public boolean isPreferredTool(ItemStack tool) {
        Dto.BlockProps p = props();
        if (p == null || !p.has(Dto.BlockProps.NEEDS_TOOL)) return true;
        if (tool == null || tool.getType().isAir()) return false;
        int item = Items.itemId(tool.getType());
        return item >= 0 && server.core().isPreferredTool(stateId(), item);
    }

    // Drops

    private static Dto.Stack toolDto(ItemStack tool) {
        return tool == null || tool.getType().isAir() ? null : Items.toDto(tool);
    }

    @Override public Collection<ItemStack> getDrops() { return getDrops(null); }

    @Override
    public Collection<ItemStack> getDrops(ItemStack tool) {
        List<ItemStack> out = new ArrayList<>();
        // Like CraftBlock: a given tool has to be the right one for the block.
        if (tool != null && !isPreferredTool(tool)) return out;
        Dto.Stack input = toolDto(tool);
        for (Dto.Stack s : world.inDimension(() -> server.core().blockDrops(x, y, z, input))) out.add(Items.fromDto(s));
        return out;
    }

    @Override public Collection<ItemStack> getDrops(ItemStack tool, Entity entity) { return getDrops(tool); }

    @Override public boolean breakNaturally() { return breakNaturally((ItemStack) null); }

    @Override
    public boolean breakNaturally(ItemStack tool) {
        Dto.Stack input = toolDto(tool);
        return world.inDimension(() -> server.core().breakNaturally(x, y, z, input, true));
    }

    @Override
    public BlockState getState() {
        McsBlockState base = new McsBlockState(this);
        if (DecorationStates.supports(base.getType())) return DecorationStates.placed(server, base);
        if (base.getType() == org.bukkit.Material.SPAWNER) return SpawnerStates.wrap(server, this, base);
        if (base.getType() == org.bukkit.Material.TRIAL_SPAWNER) return TrialVaultStates.trialSpawner(server, this, base);
        if (base.getType() == org.bukkit.Material.VAULT) return TrialVaultStates.vault(server, this, base);
        if (base.getType() == org.bukkit.Material.STRUCTURE_BLOCK) return StructureStates.wrap(server, this, base);
        if (base.getType().name().endsWith("_SIGN")) return TileStates.signAt(server, this, base);
        return ContainerStates.isContainer(base.getType()) ? ContainerStates.wrap(server, this, base) : base;
    }

    // Metadatable (kept in memory, per position)
    @Override public void setMetadata(String key, MetadataValue value) { server.blockMeta(x, y, z).set(key, value); }
    @Override public List<MetadataValue> getMetadata(String key) { return server.blockMeta(x, y, z).get(key); }
    @Override public boolean hasMetadata(String key) { return server.blockMeta(x, y, z).has(key); }
    @Override public void removeMetadata(String key, Plugin plugin) { server.blockMeta(x, y, z).remove(key, plugin); }

    @Override
    public boolean equals(Object o) {
        return o instanceof McsBlock b && b.x == x && b.y == y && b.z == z && b.world == world;
    }

    @Override
    public int hashCode() {
        return Objects.hash(x, y, z);
    }

    @Override
    public String toString() {
        return "McsBlock{" + world.getName() + "," + x + "," + y + "," + z + "}";
    }

    @Override public org.bukkit.Chunk getChunk() { return getWorld().getChunkAt(getX() >> 4, getZ() >> 4); }
    @Override public byte getData() { return 0; }

    @Override
    public boolean canPlace(org.bukkit.block.data.BlockData data) {
        Material m = getType();
        return m.isAir() || m == Material.WATER || m == Material.LAVA || m == Material.SHORT_GRASS || m == Material.TALL_GRASS
                || m == Material.SNOW || m == Material.FIRE || m == Material.VINE;
    }

    /** A ray against this block's own shape (liquids count as full cubes unless the mode ignores them). */
    @Override
    public float getBreakSpeed(org.bukkit.entity.Player player) {
        if (player == null) throw new IllegalArgumentException("player");
        String[] r = world.inDimension(() -> server.core().call("break_speed", player.getUniqueId().toString(),
                Integer.toString(x), Integer.toString(y), Integer.toString(z)));
        return r == null || r.length == 0 ? 1.0f : Float.parseFloat(r[0]);
    }

    @Override
    public org.bukkit.util.RayTraceResult rayTrace(Location start, org.bukkit.util.Vector direction, double maxDistance,
            org.bukkit.FluidCollisionMode fluidCollisionMode) {
        if (start == null || direction == null) throw new IllegalArgumentException("start and direction");
        if (direction.lengthSquared() == 0) throw new IllegalArgumentException("Direction's magnitude (" + direction.length() + ") must be greater than 0");
        if (maxDistance < 0) return null;
        Material m = getType();
        List<BoundingBox> boxes = new ArrayList<>();
        boolean liquid = m == Material.WATER || m == Material.LAVA || m == Material.BUBBLE_COLUMN;
        if (liquid) {
            boolean counts = fluidCollisionMode == org.bukkit.FluidCollisionMode.ALWAYS
                    || fluidCollisionMode == org.bukkit.FluidCollisionMode.SOURCE_ONLY && m != Material.BUBBLE_COLUMN;
            if (counts) boxes.add(new BoundingBox(x, y, z, x + 1, y + 1, z + 1));
        } else {
            Dto.BlockProps p = props();
            if (p != null) for (double[] b : p.boxes()) boxes.add(new BoundingBox(x + b[0], y + b[1], z + b[2], x + b[3], y + b[4], z + b[5]));
        }
        org.bukkit.util.RayTraceResult best = null;
        double bestD = Double.MAX_VALUE;
        for (BoundingBox box : boxes) {
            org.bukkit.util.RayTraceResult r = box.rayTrace(start.toVector(), direction, maxDistance);
            if (r == null) continue;
            double d = r.getHitPosition().distanceSquared(start.toVector());
            if (d < bestD) {
                bestD = d;
                best = new org.bukkit.util.RayTraceResult(r.getHitPosition(), this, r.getHitBlockFace());
            }
        }
        return best;
    }
}
