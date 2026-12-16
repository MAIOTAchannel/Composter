import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.function.Predicate;

import net.minecraft.SharedConstants;
import net.minecraft.commands.arguments.blocks.BlockStateParser;
import net.minecraft.core.*;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.CloseableResourceManager;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.flag.FeatureFlags;
import net.minecraft.world.level.WorldGenLevel;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.Property;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.WorldgenRandom;
import net.minecraft.world.level.levelgen.XoroshiroRandomSource;
import net.minecraft.world.level.levelgen.feature.Feature;
import net.minecraft.world.level.levelgen.placement.PlacedFeature;
import net.minecraft.util.RandomSource;

/**
 * Replays feature placements dumped by composter-worldgen (COMPOSTER_DUMP_PLACED / COMPOSTER_DUMP_FEATURE) on the
 * official server code and writes the vanilla writes next to each dump as dump.txt.vanilla.
 * Usage: FeatReplay batch seed dump.txt... (see chunkcheck.sh). Classpath: the 26.3 server jar
 * and its bundled libraries. The dump holds the random state, the origin, the blocks of a box,
 * the biomes and the frozen WG heightmaps; blocks outside the box read as air, so features
 * that reach outside it (underground ones for a surface box) differ for that reason alone.
 */
public class FeatReplay {
    static int x0, y0, z0, x1, y1, z1, minY, height;
    static BlockState[] blocks;
    static String[] biomeNames;
    static int[] biomeGrid;
    static final Map<String, int[]> frozenHeights = new HashMap<>();
    static final Map<Long, Object> chunks = new HashMap<>();
    static final Map<Long, BlockState> outside = new HashMap<>();
    static final StringBuilder out = new StringBuilder();
    /** The Marsaglia polar value pending in the dumped random (WorldgenRandom keeps it across features). */
    static double pendingGauss; static boolean hasPendingGauss;
    /** Every next(bits) call as its result lines when -Drlog is set (compare with the .rlog of COMPOSTER_TRACE_RANDOM). */
    static StringBuilder RLOG = System.getProperty("rlog") != null ? new StringBuilder() : null;
    static final List<Object[]> sectionWrites = new ArrayList<>();
    static WorldgenRandom random;
    static final Map<Long, Object> blockEntities = new HashMap<>();

    /**
     * A ServerLevel shell whose only working path is getChunkSource().getGenerator() (PaleMossDecorator
     * places pale_moss_patch with level.getLevel().getChunkSource().getGenerator()). Built with Unsafe,
     * no constructor runs.
     */
    static Object serverLevel(net.minecraft.world.level.chunk.ChunkGenerator generator) throws Throwable {
        Field uf = Class.forName("sun.misc.Unsafe").getDeclaredField("theUnsafe");
        uf.setAccessible(true);
        sun.misc.Unsafe u = (sun.misc.Unsafe) uf.get(null);
        Object level = u.allocateInstance(net.minecraft.server.level.ServerLevel.class);
        Object cache = u.allocateInstance(net.minecraft.server.level.ServerChunkCache.class);
        Object map = u.allocateInstance(net.minecraft.server.level.ChunkMap.class);
        Object ctx = new net.minecraft.world.level.chunk.status.WorldGenContext(null, generator, null, null, null, null);
        u.putObject(map, u.objectFieldOffset(net.minecraft.server.level.ChunkMap.class.getDeclaredField("worldGenContext")), ctx);
        u.putObject(cache, u.objectFieldOffset(net.minecraft.server.level.ServerChunkCache.class.getDeclaredField("chunkMap")), map);
        u.putObject(level, u.objectFieldOffset(net.minecraft.server.level.ServerLevel.class.getDeclaredField("chunkSource")), cache);
        // TemplateFeature (desert wells, sulfur springs) reads getServer().getStructureTemplateManager().
        Object server = u.allocateInstance(net.minecraft.server.dedicated.DedicatedServer.class);
        Object templates = u.allocateInstance(Templates.class);
        u.putObject(server, u.objectFieldOffset(net.minecraft.server.MinecraftServer.class.getDeclaredField("structureTemplateManager")), templates);
        u.putObject(level, u.objectFieldOffset(net.minecraft.server.level.ServerLevel.class.getDeclaredField("server")), server);
        return level;
    }

    static net.minecraft.server.packs.resources.ResourceManager resources;
    static HolderGetter<net.minecraft.world.level.block.Block> blockLookup;

    /** A template manager reading the vanilla data pack only (allocated with Unsafe, no constructor runs). */
    static class Templates extends net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplateManager {
        Templates() { super(null, null, null, null); }

        @Override
        public net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplate getOrCreate(Identifier id) {
            Identifier file = id.withPath(p -> "structure/" + p + ".nbt");
            try (InputStream in = resources.getResourceOrThrow(file).open()) {
                net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplate t = new net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplate();
                t.load(blockLookup, net.minecraft.nbt.NbtIo.readCompressed(in, net.minecraft.nbt.NbtAccounter.unlimitedHeap()));
                return t;
            } catch (IOException e) {
                throw new UncheckedIOException(e);
            }
        }
    }

    static int idx(int x, int y, int z) {
        return ((y - y0) * (z1 - z0 + 1) + (z - z0)) * (x1 - x0 + 1) + (x - x0);
    }

    static boolean inBox(int x, int y, int z) {
        return x >= x0 && x <= x1 && y >= y0 && y <= y1 && z >= z0 && z <= z1;
    }

    static BlockState get(BlockPos p) {
        if (inBox(p.getX(), p.getY(), p.getZ())) return blocks[idx(p.getX(), p.getY(), p.getZ())];
        return outside.getOrDefault(p.asLong(), Blocks.AIR.defaultBlockState());
    }

    /** Mirrors a block into the section of an already created ProtoChunk (BlockScanUtils reads sections). */
    static void mirror(int x, int y, int z, BlockState s) {
        Object c = chunks.get(((long) (x >> 4) << 32) ^ ((z >> 4) & 0xffffffffL));
        if (c == null || y < minY || y >= minY + height) return;
        net.minecraft.world.level.chunk.ProtoChunk pc = (net.minecraft.world.level.chunk.ProtoChunk) c;
        pc.getSection(pc.getSectionIndex(y)).setBlockState(x & 15, y & 15, z & 15, s, false);
    }

    static void fill(net.minecraft.world.level.chunk.ProtoChunk pc, int cx, int cz) {
        for (int y = y0; y <= y1; y++)
            for (int z = Math.max(z0, cz << 4); z <= Math.min(z1, (cz << 4) + 15); z++)
                for (int x = Math.max(x0, cx << 4); x <= Math.min(x1, (cx << 4) + 15); x++) {
                    BlockState s = blocks[idx(x, y, z)];
                    if (!s.isAir()) pc.getSection(pc.getSectionIndex(y)).setBlockState(x & 15, y & 15, z & 15, s, false);
                }
    }

    static String describe(BlockState s) {
        StringBuilder b = new StringBuilder(BuiltInRegistries.BLOCK.getKey(s.getBlock()).toString());
        List<String> props = new ArrayList<>();
        for (Property<?> p : s.getProperties()) props.add(p.getName() + "=" + name(s, p));
        Collections.sort(props);
        if (!props.isEmpty()) b.append('[').append(String.join(",", props)).append(']');
        return b.toString();
    }

    static <T extends Comparable<T>> String name(BlockState s, Property<T> p) {
        return p.getName(s.getValue(p));
    }

    public static void main(String[] a) throws Throwable {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        PackRepository repo = ServerPacksSource.createVanillaTrustedRepository();
        repo.reload();
        repo.setSelected(List.of("vanilla"));
        CloseableResourceManager rm = new MultiPackResourceManager(PackType.SERVER_DATA, repo.openAllSelected());
        LayeredRegistryAccess<RegistryLayer> layers = RegistryLayer.createRegistryAccess();
        List<Registry.PendingTags<?>> tags = TagLoader.loadTagsForExistingRegistries(rm, layers.getLayer(RegistryLayer.STATIC));
        List<HolderLookup.RegistryLookup<?>> ctx = TagLoader.buildUpdatedLookups(layers.getAccessForLoading(RegistryLayer.WORLD), tags);
        RegistryAccess.Frozen world = RegistryDataLoader.load(rm, ctx, RegistryDataLoader.WORLD_REGISTRIES, Runnable::run).join();
        tags.forEach(Registry.PendingTags::apply);
        resources = rm;
        blockLookup = BuiltInRegistries.BLOCK;
        if (a[0].equals("batch")) {
            long seed = Long.parseLong(a[1]);
            for (int i = 2; i < a.length; i++) {
                String res;
                try {
                    res = runOne(world, a[i], "placed", null, seed);
                } catch (Throwable e) {
                    StringWriter sw = new StringWriter();
                    e.printStackTrace(new PrintWriter(sw));
                    res = "vanilla error " + sw.toString().replace('\n', ' ') + "\n";
                }
                Files.writeString(Path.of(a[i] + ".vanilla"), res);
            }
            return;
        }
        System.out.print(runOne(world, a[0], a[1], a[2], Long.parseLong(a[3])));
    }

    static String runOne(RegistryAccess.Frozen world, String file, String mode, String idArg, long seed) throws Throwable {
        outside.clear();
        out.setLength(0);
        sectionWrites.clear();
        hasPendingGauss = false;
        biomeGrid = null;
        frozenHeights.clear();
        chunks.clear();
        blockEntities.clear();
        String featureId = idArg;
        BlockPos origin = null;
        try (BufferedReader r = Files.newBufferedReader(Path.of(file))) {
            String line;
            List<BlockState> palette = new ArrayList<>();
            while ((line = r.readLine()) != null) {
                String[] t = line.split(" ");
                switch (t[0]) {
                    case "rng" -> random = new WorldgenRandom(new XoroshiroRandomSource(Long.parseLong(t[1]), Long.parseLong(t[2]))) {
                    @Override public double nextGaussian() { if (hasPendingGauss) { hasPendingGauss = false; return pendingGauss; } return super.nextGaussian(); }
                    @Override public int next(int bits) { int v = super.next(bits); if (RLOG != null) RLOG.append(bits).append(' ').append(v).append('\n'); return v; }
                };
                    case "gauss" -> { if (!t[1].equals("none")) { pendingGauss = Double.longBitsToDouble(Long.parseUnsignedLong(t[1])); hasPendingGauss = true; } }
            case "origin" -> origin = new BlockPos(Integer.parseInt(t[1]), Integer.parseInt(t[2]), Integer.parseInt(t[3]));
                    case "world" -> { minY = Integer.parseInt(t[1]); height = Integer.parseInt(t[2]); }
                    case "box" -> {
                        x0 = Integer.parseInt(t[1]); y0 = Integer.parseInt(t[2]); z0 = Integer.parseInt(t[3]);
                        x1 = Integer.parseInt(t[4]); y1 = Integer.parseInt(t[5]); z1 = Integer.parseInt(t[6]);
                        blocks = new BlockState[(x1 - x0 + 1) * (y1 - y0 + 1) * (z1 - z0 + 1)];
                    }
                    case "palette" -> {
                        int n = Integer.parseInt(t[1]);
                        for (int i = 0; i < n; i++) {
                            palette.add(BlockStateParser.parseForBlock(BuiltInRegistries.BLOCK, r.readLine(), false).blockState());
                        }
                    }
                    case "data" -> {
                        for (int y = y0; y <= y1; y++) {
                            String[] v = r.readLine().trim().split(" ");
                            int k = 0;
                            for (int z = z0; z <= z1; z++)
                                for (int x = x0; x <= x1; x++) blocks[idx(x, y, z)] = palette.get(Integer.parseInt(v[k++]));
                        }
                    }
                    case "biomes" -> {
                        int n = Integer.parseInt(t[1]);
                        biomeNames = new String[n];
                        for (int i = 0; i < n; i++) biomeNames[i] = r.readLine();
                    }
                    case "bdata" -> {
                        biomeGrid = new int[blocks.length];
                        for (int y = y0; y <= y1; y++) {
                            String[] v = r.readLine().trim().split(" ");
                            int k = 0;
                            for (int z = z0; z <= z1; z++)
                                for (int x = x0; x <= x1; x++) biomeGrid[idx(x, y, z)] = Integer.parseInt(v[k++]);
                        }
                    }
                    case "hm" -> {
                        String[] v = r.readLine().trim().split(" ");
                        int[] hs = new int[v.length];
                        for (int i = 0; i < v.length; i++) hs[i] = Integer.parseInt(v[i]);
                        frozenHeights.put(t[1], hs);
                    }
                    case "feature" -> { if (featureId == null) featureId = t[1]; }
                    default -> {}
                }
                if (t[0].equals("ours")) break;
            }
        }

        RandomSource levelRandom = RandomSource.create(0);
        Holder<net.minecraft.world.level.biome.Biome> biome = world.lookupOrThrow(Registries.BIOME)
            .getOrThrow(net.minecraft.resources.ResourceKey.create(Registries.BIOME, Identifier.parse(System.getProperty("biome", "minecraft:plains"))));
        net.minecraft.world.level.chunk.ChunkGenerator generator = new net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator(
            new net.minecraft.world.level.biome.FixedBiomeSource(biome),
            world.lookupOrThrow(Registries.NOISE_SETTINGS).getOrThrow(net.minecraft.world.level.levelgen.NoiseGeneratorSettings.OVERWORLD));
        InvocationHandler h = (proxy, m, args) -> {
            switch (m.getName()) {
                case "getBlockState": return get((BlockPos) args[0]);
                case "getFluidState": return get((BlockPos) args[0]).getFluidState();
                case "isStateAtPosition": return ((Predicate<BlockState>) args[1]).test(get((BlockPos) args[0]));
                case "isFluidAtPosition": return ((Predicate<Object>) args[1]).test(get((BlockPos) args[0]).getFluidState());
                case "setBlock": {
                    BlockPos p = ((BlockPos) args[0]).immutable();
                    BlockState s = (BlockState) args[1];
                    if (p.getY() < minY || p.getY() >= minY + height) return false;
                    blockEntities.remove(p.asLong());
                    if (inBox(p.getX(), p.getY(), p.getZ())) blocks[idx(p.getX(), p.getY(), p.getZ())] = s;
                    else outside.put(p.asLong(), s);
                    mirror(p.getX(), p.getY(), p.getZ(), s);
                    out.append("w ").append(p.getX()).append(' ').append(p.getY()).append(' ').append(p.getZ()).append(' ').append(describe(s)).append('\n');
                    return true;
                }
                case "removeBlock": {
                    BlockPos p = (BlockPos) args[0];
                    return proxyInvoke(proxy, "setBlock", p, Blocks.AIR.defaultBlockState(), 3);
                }
                case "getMinY": return minY;
                case "getHeight":
                    if (args == null || args.length == 0) return height;
                    if (args.length == 3) {
                        Heightmap.Types type = (Heightmap.Types) args[0];
                        int x = (Integer) args[1], z = (Integer) args[2];
                        int[] frozen = frozenHeights.get(type.name());
                        if (frozen != null && x >= x0 && x <= x1 && z >= z0 && z <= z1) return frozen[(z - z0) * (x1 - x0 + 1) + (x - x0)];
                        for (int y = y1; y >= y0; y--) {
                            if (type.isOpaque().test(get(new BlockPos(x, y, z)))) return y + 1;
                        }
                        return minY;
                    }
                    break;
                case "getSeed": return seed;
                case "getSeaLevel": return 63;
                case "getChunk":
                    if (args.length == 4) {
                        return chunks.computeIfAbsent(((long) (Integer) args[0] << 32) ^ ((Integer) args[1] & 0xffffffffL), k -> new net.minecraft.world.level.chunk.ProtoChunk(
                            new net.minecraft.world.level.ChunkPos((Integer) args[0], (Integer) args[1]), net.minecraft.world.level.chunk.UpgradeData.EMPTY,
                            (net.minecraft.world.level.LevelHeightAccessor) proxy, net.minecraft.world.level.chunk.PalettedContainerFactory.create(world), null) {{
                                fill(this, (Integer) args[0], (Integer) args[1]);
                            }});
                    }
                    break;
                case "getBiome": {
                    BlockPos p = (BlockPos) args[0];
                    if (biomeGrid == null) return biome;
                    int x = Math.max(x0, Math.min(x1, p.getX())), y = Math.max(y0, Math.min(y1, p.getY())), z = Math.max(z0, Math.min(z1, p.getZ()));
                    return world.lookupOrThrow(Registries.BIOME).getOrThrow(net.minecraft.resources.ResourceKey.create(Registries.BIOME, Identifier.parse(biomeNames[biomeGrid[idx(x, y, z)]])));
                }
                case "getRandom": return levelRandom;
                case "registryAccess": return world;
                case "enabledFeatures": return FeatureFlags.DEFAULT_FLAGS;
                case "getBlockEntity": {
                    // A fresh block entity for blocks that carry one: RandomizableContainer.setBlockEntityLootTable
                    // (monster_room chests, ...) draws its loot seed only when the chest has one.
                    BlockPos p = ((BlockPos) args[0]).immutable();
                    BlockState s = get(p);
                    if (!(s.getBlock() instanceof net.minecraft.world.level.block.EntityBlock eb)) return null;
                    return blockEntities.computeIfAbsent(p.asLong(), k -> eb.newBlockEntity(p, s));
                }
                case "getEntities": case "getEntitiesOfClass": return new ArrayList<>();
                case "getLevel": return serverLevel(generator);
                case "scheduleTick": return null;
                case "playSound": case "levelEvent": case "gameEvent": case "addParticle": case "playLocalSound": return null;
                case "getBrightness": case "getRawBrightness": case "getMaxLocalRawBrightness": return 0;
                case "isClientSide": return false;
                case "hashCode": return System.identityHashCode(proxy);
                case "equals": return proxy == args[0];
                case "toString": return "ReplayLevel";
                default: break;
            }
            if (m.isDefault()) return InvocationHandler.invokeDefault(proxy, m, args);
            throw new UnsupportedOperationException(m.toString());
        };
        WorldGenLevel level = (WorldGenLevel) Proxy.newProxyInstance(FeatReplay.class.getClassLoader(), new Class<?>[]{WorldGenLevel.class}, h);
        Identifier id = Identifier.parse(featureId);
        boolean placed;
        if (mode.equals("placed")) {
            PlacedFeature pf = world.lookupOrThrow(Registries.PLACED_FEATURE).getValue(id);
            placed = new net.minecraft.world.level.levelgen.placement.FeaturePlacer(level, generator).placeWithBiomeCheck(pf, random, origin);
        } else {
            Feature f = world.lookupOrThrow(Registries.FEATURE).getValue(id);
            placed = f.place(level, generator, random, origin);
        }
        // Writes made straight into chunk sections (OreFeature via BulkSectionAccess, ...) never reach
        // setBlock: report every block whose section state differs from the box state, sorted by y, z, x.
        for (Object o : chunks.values()) {
            net.minecraft.world.level.chunk.ProtoChunk pc = (net.minecraft.world.level.chunk.ProtoChunk) o;
            int cx = pc.getPos().x(), cz = pc.getPos().z();
            for (int y = y0; y <= y1; y++)
                for (int z = Math.max(z0, cz << 4); z <= Math.min(z1, (cz << 4) + 15); z++)
                    for (int x = Math.max(x0, cx << 4); x <= Math.min(x1, (cx << 4) + 15); x++) {
                        BlockState s = pc.getSection(pc.getSectionIndex(y)).getBlockState(x & 15, y & 15, z & 15);
                        BlockState b = blocks[idx(x, y, z)];
                        if (s != b && !(s.isAir() && b.isAir())) {
                            blocks[idx(x, y, z)] = s;
                            sectionWrites.add(new Object[]{y, z, x, s});
                        }
                    }
        }
        sectionWrites.sort((p, q) -> { for (int i = 0; i < 3; i++) { int c = Integer.compare((Integer) p[i], (Integer) q[i]); if (c != 0) return c; } return 0; });
        Set<List<Integer>> seen = new HashSet<>();
        for (Object[] w : sectionWrites) if (seen.add(List.of((Integer) w[0], (Integer) w[1], (Integer) w[2]))) out.append("w ").append(w[2]).append(' ').append(w[0]).append(' ').append(w[1]).append(' ').append(describe((BlockState) w[3])).append('\n');
        if (RLOG != null) { Files.writeString(Path.of(file + ".vrlog"), RLOG.toString()); RLOG.setLength(0); }
        return "vanilla placed " + placed + " randomcalls " + random.getCount() + "\n" + out;
    }

    static Object proxyInvoke(Object proxy, String name, Object... args) throws Throwable {
        for (Method m : WorldGenLevel.class.getMethods()) {
            if (m.getName().equals(name) && m.getParameterCount() == args.length) return m.invoke(proxy, args);
        }
        throw new NoSuchMethodException(name);
    }
}
