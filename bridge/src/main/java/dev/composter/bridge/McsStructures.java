package dev.composter.bridge;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Random;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.zip.GZIPInputStream;
import java.util.zip.GZIPOutputStream;

import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.RegionAccessor;
import org.bukkit.World;
import org.bukkit.block.BlockState;
import org.bukkit.block.data.BlockData;
import org.bukkit.block.structure.Mirror;
import org.bukkit.block.structure.StructureRotation;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.generator.LimitedRegion;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.structure.Palette;
import org.bukkit.structure.Structure;
import org.bukkit.structure.StructureManager;
import org.bukkit.util.BlockTransformer;
import org.bukkit.util.BlockVector;
import org.bukkit.util.EntityTransformer;

import dev.composter.bridge.stub.BlockStateStub;

/**
 * {@code Server.getStructureManager()}. A structure is held in the vanilla {@code StructureTemplate} NBT layout
 * ({@code DataVersion}, {@code size}, {@code palette}/{@code palettes}, {@code blocks}, {@code entities}); the files
 * are gzip-compressed named NBT, exactly the vanilla {@code .nbt} files. Reading the area ({@code fill}) and
 * placing it ({@code place}) are done by the core ({@code structure_fill}, {@code structure_place}); the registry
 * and the files are kept here, with the lookup order of {@code StructureTemplateManager}: the world's
 * {@code generated/<namespace>/structure/<path>.nbt}, then the data pack and built-in resources.
 */
final class McsStructureManager implements StructureManager {
    private final McsServer server;
    private final Map<NamespacedKey, Structure> registered = new ConcurrentHashMap<>();

    McsStructureManager(McsServer server) {
        this.server = server;
    }

    // ---- the vanilla file format ----

    /** A named-root NBT document (gzip-compressed or not) as the compound inside it. */
    static Map<String, Object> parseNamed(byte[] raw) throws IOException {
        byte[] bytes = raw;
        if (bytes.length >= 2 && (bytes[0] & 0xff) == 0x1f && (bytes[1] & 0xff) == 0x8b) {
            try (GZIPInputStream in = new GZIPInputStream(new ByteArrayInputStream(bytes))) {
                bytes = in.readAllBytes();
            }
        }
        if (bytes.length < 3 || bytes[0] != 10) throw new IOException("not a named compound tag");
        int nameLength = (bytes[1] & 0xff) << 8 | bytes[2] & 0xff;
        int start = 3 + nameLength;
        if (start > bytes.length) throw new IOException("truncated NBT");
        byte[] network = new byte[bytes.length - start + 1];
        network[0] = 10;
        System.arraycopy(bytes, start, network, 1, bytes.length - start);
        try {
            return Nbt.read(network);
        } catch (IllegalArgumentException e) {
            throw new IOException("malformed NBT", e);
        }
    }

    /** The compound as a named root with the empty name, as vanilla writes it (not compressed). */
    static byte[] toNamed(Map<String, Object> root) {
        byte[] network = Nbt.write(root);
        byte[] out = new byte[network.length + 2];
        out[0] = 10;
        System.arraycopy(network, 1, out, 3, network.length - 1);
        return out;
    }

    private static void writeGzip(OutputStream out, Map<String, Object> root) throws IOException {
        GZIPOutputStream gz = new GZIPOutputStream(out);
        gz.write(toNamed(root));
        gz.finish();
        out.flush();
    }

    private static Structure read(byte[] raw) throws IOException {
        return new McsStructure(parseNamed(raw), false);
    }

    // ---- paths ----

    private File worldFolder() {
        String[] r = server.core().call("world_dir");
        if (r != null && r.length > 0 && !r[0].isEmpty()) return new File(r[0]);
        return new File(server.getWorldContainer(), "world");
    }

    @Override
    public File getStructureFile(NamespacedKey key) {
        if (key == null) throw new IllegalArgumentException("structureKey cannot be null");
        return new File(worldFolder(), "generated/" + key.getNamespace() + "/structure/" + key.getKey() + ".nbt");
    }

    private static void check(NamespacedKey key) {
        if (key == null) throw new IllegalArgumentException("structureKey cannot be null");
    }

    private static void check(Structure structure) {
        if (structure == null) throw new IllegalArgumentException("structure cannot be null");
        if (!(structure instanceof McsStructure)) throw new IllegalArgumentException("structure was not created by this server");
    }

    // ---- registry ----

    @Override
    public Map<NamespacedKey, Structure> getStructures() {
        return Collections.unmodifiableMap(new LinkedHashMap<>(registered));
    }

    @Override
    public Structure getStructure(NamespacedKey key) {
        check(key);
        Structure known = registered.get(key);
        return known != null ? known : loadStructure(key, true);
    }

    @Override
    public Structure registerStructure(NamespacedKey key, Structure structure) {
        check(key);
        check(structure);
        return registered.put(key, structure);
    }

    @Override
    public Structure unregisterStructure(NamespacedKey key) {
        check(key);
        return registered.remove(key);
    }

    @Override
    public Structure loadStructure(NamespacedKey key, boolean register) {
        check(key);
        Structure found = null;
        File file = getStructureFile(key);
        if (file.isFile()) {
            try {
                found = read(Files.readAllBytes(file.toPath()));
            } catch (IOException e) {
                Bukkit.getLogger().warning("Could not load structure " + key + ": " + e.getMessage());
            }
        }
        if (found == null) {
            String[] r = server.core().call("structure_resource", key.toString());
            if (r != null && r.length > 0) {
                try {
                    found = read(Nbt.fromHex(r[0]));
                } catch (IOException | IllegalArgumentException e) {
                    Bukkit.getLogger().warning("Could not load structure " + key + ": " + e.getMessage());
                }
            }
        }
        if (found != null && register) registered.put(key, found);
        return found;
    }

    @Override
    public Structure loadStructure(NamespacedKey key) {
        return loadStructure(key, true);
    }

    // ---- files ----

    @Override
    public void saveStructure(NamespacedKey key) {
        check(key);
        Structure structure = registered.get(key);
        if (structure == null) return;
        try {
            saveStructure(key, structure);
        } catch (IOException e) {
            throw new java.io.UncheckedIOException(e);
        }
    }

    @Override
    public void saveStructure(NamespacedKey key, Structure structure) throws IOException {
        check(key);
        check(structure);
        File file = getStructureFile(key);
        File parent = file.getParentFile();
        if (parent != null) Files.createDirectories(parent.toPath());
        saveStructure(file, structure);
    }

    @Override
    public void deleteStructure(NamespacedKey key) throws IOException {
        deleteStructure(key, true);
    }

    @Override
    public void deleteStructure(NamespacedKey key, boolean deleteFile) throws IOException {
        check(key);
        registered.remove(key);
        if (deleteFile) Files.deleteIfExists(getStructureFile(key).toPath());
    }

    @Override
    public Structure loadStructure(File file) throws IOException {
        if (file == null) throw new IllegalArgumentException("file cannot be null");
        if (!file.exists()) throw new IllegalArgumentException("File does not exist: " + file);
        if (file.isDirectory()) throw new IllegalArgumentException("File is a directory: " + file);
        return read(Files.readAllBytes(file.toPath()));
    }

    @Override
    public Structure loadStructure(InputStream in) throws IOException {
        if (in == null) throw new IllegalArgumentException("inputStream cannot be null");
        return read(in.readAllBytes());
    }

    @Override
    public void saveStructure(File file, Structure structure) throws IOException {
        if (file == null) throw new IllegalArgumentException("file cannot be null");
        check(structure);
        if (file.isDirectory()) throw new IllegalArgumentException("File is a directory: " + file);
        File parent = file.getAbsoluteFile().getParentFile();
        if (parent != null) Files.createDirectories(parent.toPath());
        try (OutputStream out = Files.newOutputStream(file.toPath())) {
            writeGzip(out, ((McsStructure) structure).export());
        }
    }

    @Override
    public void saveStructure(OutputStream out, Structure structure) throws IOException {
        if (out == null) throw new IllegalArgumentException("outputStream cannot be null");
        check(structure);
        writeGzip(out, ((McsStructure) structure).export());
    }

    @Override
    public Structure createStructure() {
        return new McsStructure(new LinkedHashMap<>(), true);
    }

    @Override
    public Structure copy(Structure structure) {
        check(structure);
        McsStructure source = (McsStructure) structure;
        return new McsStructure(Nbt.copyMap(source.export()), source.fresh);
    }

    // ---- the structure ----

    static final class McsStructure implements Structure {
        /** The vanilla template compound; {@code BukkitValues} is kept apart in {@link #pdc}. */
        private Map<String, Object> root;
        /** A structure from {@code createStructure()}: no palette until it is filled. */
        private boolean fresh;
        private final Map<String, Object> pdcValues;
        private final McsPdc pdc;

        @SuppressWarnings("unchecked")
        McsStructure(Map<String, Object> root, boolean fresh) {
            Object values = root.remove("BukkitValues");
            this.pdcValues = values instanceof Map<?, ?> m ? (Map<String, Object>) m : new LinkedHashMap<>();
            this.pdc = new McsPdc(pdcValues);
            this.root = root;
            this.fresh = fresh;
        }

        /** The template compound as saved: {@code DataVersion} always, {@code BukkitValues} when not empty. */
        Map<String, Object> export() {
            Map<String, Object> out = new LinkedHashMap<>(root);
            out.putIfAbsent("DataVersion", McsUnsafe.DATA_VERSION);
            out.putIfAbsent("size", new ArrayList<Object>(List.of(0, 0, 0)));
            out.putIfAbsent("palette", new ArrayList<Object>());
            out.putIfAbsent("blocks", new ArrayList<Object>());
            out.putIfAbsent("entities", new ArrayList<Object>());
            if (!pdcValues.isEmpty()) out.put("BukkitValues", pdcValues);
            return out;
        }

        @SuppressWarnings("unchecked")
        private List<Object> list(String key) {
            Object v = root.get(key);
            return v instanceof List<?> l ? (List<Object>) l : List.of();
        }

        @SuppressWarnings("unchecked")
        private List<List<Object>> paletteLists() {
            List<List<Object>> out = new ArrayList<>();
            Object palettes = root.get("palettes");
            if (palettes instanceof List<?> l && !l.isEmpty()) {
                for (Object p : l) if (p instanceof List<?> pl) out.add((List<Object>) pl);
                return out;
            }
            List<Object> single = list("palette");
            if (!single.isEmpty() || !fresh) out.add(single);
            return out;
        }

        @Override
        public BlockVector getSize() {
            List<Object> size = list("size");
            if (size.size() < 3) return new BlockVector(0, 0, 0);
            return new BlockVector(((Number) size.get(0)).intValue(), ((Number) size.get(1)).intValue(),
                    ((Number) size.get(2)).intValue());
        }

        @Override
        public int getPaletteCount() {
            return fresh ? 0 : paletteLists().size();
        }

        @Override
        @SuppressWarnings("unchecked")
        public List<Palette> getPalettes() {
            List<Palette> out = new ArrayList<>();
            List<List<Object>> palettes = fresh ? List.of() : paletteLists();
            List<Object> blocks = list("blocks");
            for (List<Object> palette : palettes) {
                List<BlockState> states = new ArrayList<>();
                for (Object b : blocks) {
                    Map<String, Object> block = (Map<String, Object>) b;
                    int index = ((Number) block.get("state")).intValue();
                    if (index < 0 || index >= palette.size()) continue;
                    List<Object> pos = (List<Object>) block.get("pos");
                    BlockState state = new TemplateBlockState((Map<String, Object>) palette.get(index),
                            ((Number) pos.get(0)).intValue(), ((Number) pos.get(1)).intValue(), ((Number) pos.get(2)).intValue());
                    if (ContainerStates.isContainer(state.getType())) {
                        McsServer server = (McsServer) Bukkit.getServer();
                        CoreBackend.StackAnswer decoded = null;
                        if (block.get("nbt") instanceof Map<?, ?> nbt) {
                            decoded = server.core().callStacks("structure_container", List.of(),
                                    Integer.toString(McsBlockData.stateOf(state.getBlockData())),
                                    Nbt.toHex(toNamed((Map<String, Object>) nbt)));
                            if (decoded == null) throw new IllegalStateException("Cannot decode structure container");
                        }
                        state = ContainerStates.snapshot(server, state, decoded == null ? List.of() : decoded.stacks(),
                                decoded == null || decoded.lines().length == 0 ? null : decoded.lines()[0],
                                decoded == null ? Map.of() : (Map<String, Object>) block.get("nbt"));
                    }
                    states.add(state);
                }
                out.add(new TemplatePalette(Collections.unmodifiableList(states)));
            }
            return Collections.unmodifiableList(out);
        }

        @Override
        public int getEntityCount() {
            return list("entities").size();
        }

        @Override
        @SuppressWarnings("unchecked")
        public List<Entity> getEntities() {
            List<Entity> out = new ArrayList<>();
            for (Object e : list("entities")) {
                Entity entity = TemplateEntity.of((Map<String, Object>) e);
                if (entity != null) out.add(entity);
            }
            return Collections.unmodifiableList(out);
        }

        @Override
        public PersistentDataContainer getPersistentDataContainer() {
            return pdc;
        }

        // ---- fill ----

        @Override
        public void fill(Location corner1, Location corner2, boolean includeEntities) {
            if (corner1 == null) throw new IllegalArgumentException("Location corner1 cannot be null");
            if (corner2 == null) throw new IllegalArgumentException("Location corner2 cannot be null");
            if (corner1.getWorld() == null) throw new IllegalArgumentException("Location corner1 needs a world");
            if (!corner1.getWorld().equals(corner2.getWorld())) {
                throw new IllegalArgumentException("Location corner1 and corner2 must be in the same world");
            }
            int minX = Math.min(corner1.getBlockX(), corner2.getBlockX());
            int minY = Math.min(corner1.getBlockY(), corner2.getBlockY());
            int minZ = Math.min(corner1.getBlockZ(), corner2.getBlockZ());
            int maxX = Math.max(corner1.getBlockX(), corner2.getBlockX());
            int maxY = Math.max(corner1.getBlockY(), corner2.getBlockY());
            int maxZ = Math.max(corner1.getBlockZ(), corner2.getBlockZ());
            fill(new Location(corner1.getWorld(), minX, minY, minZ),
                    new BlockVector(maxX - minX + 1, maxY - minY + 1, maxZ - minZ + 1), includeEntities);
        }

        @Override
        public void fill(Location origin, BlockVector size, boolean includeEntities) {
            if (origin == null) throw new IllegalArgumentException("Location origin cannot be null");
            if (origin.getWorld() == null) throw new IllegalArgumentException("Location origin needs a world");
            if (size == null) throw new IllegalArgumentException("BlockVector size cannot be null");
            if (size.getBlockX() < 1 || size.getBlockY() < 1 || size.getBlockZ() < 1) {
                throw new IllegalArgumentException("Size must be at least 1 in each dimension");
            }
            if (!(origin.getWorld() instanceof McsWorld world)) {
                throw new IllegalArgumentException("origin is not in a world of this server");
            }
            String[] r = world.inDimension(() -> ((McsServer) Bukkit.getServer()).core().call("structure_fill",
                    Integer.toString(origin.getBlockX()), Integer.toString(origin.getBlockY()), Integer.toString(origin.getBlockZ()),
                    Integer.toString(size.getBlockX()), Integer.toString(size.getBlockY()), Integer.toString(size.getBlockZ()),
                    includeEntities ? "1" : "0"));
            if (r == null || r.length == 0) throw new IllegalStateException("The area to fill is not loaded");
            Map<String, Object> filled;
            try {
                filled = parseNamed(Nbt.fromHex(r[0]));
            } catch (IOException e) {
                throw new IllegalStateException("The core returned an unreadable structure", e);
            }
            filled.remove("BukkitValues");
            this.root = filled;
            this.fresh = false;
        }

        // ---- place ----

        @Override
        public void place(Location location, boolean includeEntities, StructureRotation rotation, Mirror mirror, int palette,
                float integrity, Random random) {
            place(location, includeEntities, rotation, mirror, palette, integrity, random, List.of(), List.of());
        }

        @Override
        public void place(Location location, boolean includeEntities, StructureRotation rotation, Mirror mirror, int palette,
                float integrity, Random random, Collection<BlockTransformer> blockTransformers,
                Collection<EntityTransformer> entityTransformers) {
            if (location == null) throw new IllegalArgumentException("Location cannot be null");
            if (location.getWorld() == null) throw new IllegalArgumentException("Location needs a world");
            place(location.getWorld(), new BlockVector(location.getBlockX(), location.getBlockY(), location.getBlockZ()),
                    includeEntities, rotation, mirror, palette, integrity, random, blockTransformers, entityTransformers);
        }

        @Override
        public void place(RegionAccessor region, BlockVector location, boolean includeEntities, StructureRotation rotation,
                Mirror mirror, int palette, float integrity, Random random) {
            place(region, location, includeEntities, rotation, mirror, palette, integrity, random, List.of(), List.of());
        }

        @Override
        public void place(RegionAccessor region, BlockVector location, boolean includeEntities, StructureRotation rotation,
                Mirror mirror, int palette, float integrity, Random random, Collection<BlockTransformer> blockTransformers,
                Collection<EntityTransformer> entityTransformers) {
            if (region == null) throw new IllegalArgumentException("RegionAccessor cannot be null");
            if (location == null) throw new IllegalArgumentException("Location cannot be null");
            if (rotation == null) throw new IllegalArgumentException("StructureRotation cannot be null");
            if (mirror == null) throw new IllegalArgumentException("Mirror cannot be null");
            if (random == null) throw new IllegalArgumentException("Random cannot be null");
            if (blockTransformers == null) throw new IllegalArgumentException("BlockTransformers cannot be null");
            if (entityTransformers == null) throw new IllegalArgumentException("EntityTransformers cannot be null");
            if (!Float.isFinite(integrity) || integrity < 0f || integrity > 1f) throw new IllegalArgumentException("Integrity must be between 0 and 1 inclusive");
            if (palette < -1) throw new IllegalArgumentException("Palette index must be at least -1");
            if (palette >= 0 && palette >= getPaletteCount()) {
                throw new IllegalArgumentException("Palette index must be smaller than the palette count " + getPaletteCount());
            }
            if (region instanceof LimitedRegion limited && java.lang.reflect.Proxy.isProxyClass(region.getClass())
                    && java.lang.reflect.Proxy.getInvocationHandler(region) instanceof StructureRegion column) {
                if (fresh && getPaletteCount() == 0) return;
                var additions = column.additions();
                var pending = additions.prepare(limited, includeEntities ? list("entities") : List.of(), location, rotation, mirror);
                placeInRegion(limited, column, location, rotation, mirror, palette, integrity, random, blockTransformers);
                additions.commit(limited, pending, entityTransformers);
                return;
            }
            if (!(region instanceof McsWorld world)) {
                throw new IllegalArgumentException("Structures can only be placed into a world of this server, not " + region.getClass().getName());
            }
            if (fresh && getPaletteCount() == 0) return;
            String hex = Nbt.toHex(toNamed(export()));
            String[] r = world.inDimension(() -> ((McsServer) Bukkit.getServer()).core().call("structure_place", hex,
                    Integer.toString(location.getBlockX()), Integer.toString(location.getBlockY()), Integer.toString(location.getBlockZ()),
                    rotation.name(), mirror.name(), Integer.toString(palette), Float.toString(integrity),
                    Long.toString(random.nextLong()), includeEntities ? "1" : "0"));
            if (r == null) throw new IllegalStateException("The area to place the structure in is not loaded");
            if (!entityTransformers.isEmpty() && includeEntities) applyEntityTransformers(world, r, entityTransformers);
            if (!blockTransformers.isEmpty()) applyBlockTransformers(world, location, rotation, mirror, palette, blockTransformers);
        }

        /**
         * A detached template placement (blocks and supported container NBT) inside a generation callback. Match the
         * core's zero pivot, mirror-before-rotation, palette and integrity RNG. Resolve all
         * destinations before writing: an invalid template must not partially escape its chunk.
         */
        @SuppressWarnings("unchecked")
        private void placeInRegion(LimitedRegion region, StructureRegion column, BlockVector origin, StructureRotation rotation,
                Mirror mirror, int palette, float integrity, Random source, Collection<BlockTransformer> transformers) {
            record Pending(int x, int y, int z, BlockData proposed, BlockState before, Map<String, Object> tile) {}
            List<Pending> pending = new ArrayList<>();
            Random random = new Random(source.nextLong());
            var choices = paletteLists();
            var chosen = choices.get(palette < 0 ? random.nextInt(choices.size()) : palette);
            for (Object entry : list("blocks")) {
                Map<String, Object> row = (Map<String, Object>) entry;
                if (random.nextFloat() > integrity || integrity == 0) continue;
                List<?> coords = (List<?>) row.get("pos");
                long dx = ((Number) coords.get(0)).intValue(), dz = ((Number) coords.get(2)).intValue();
                if (mirror == Mirror.LEFT_RIGHT) dz = -dz;
                if (mirror == Mirror.FRONT_BACK) dx = -dx;
                for (int n = BlockTransforms.turns(rotation); n > 0; n--) {
                    long oldX = dx;
                    dx = -dz;
                    dz = oldX;
                }
                int x = Math.toIntExact(origin.getBlockX() + dx);
                int y = Math.addExact(origin.getBlockY(), ((Number) coords.get(1)).intValue());
                int z = Math.toIntExact(origin.getBlockZ() + dz);
                if (!region.isInRegion(x, y, z)) throw new IllegalArgumentException("Template exceeds generation region");
                var data = (Map<String, Object>) chosen.get(((Number) row.get("state")).intValue());
                BlockData proposed = new TemplateBlockState(data, x, y, z).getBlockData();
                proposed.mirror(mirror);
                proposed.rotate(rotation);
                BlockState previous = region.getBlockState(x, y, z);
                if (previous.getType() == Material.WATER && proposed instanceof org.bukkit.block.data.Waterlogged water) {
                    water.setWaterlogged(true);
                }
                Map<String, Object> tile = null;
                if (row.get("nbt") instanceof Map<?, ?> tags && !tags.isEmpty()) {
                    tile = StructureTiles.template(proposed, (Map<String, Object>) tags, x, y, z);
                    tile.put("LootTableSeed", random.nextLong());
                }
                pending.add(new Pending(x, y, z, proposed, previous, tile));
            }
            for (Pending block : pending) {
                var state = new BlockTransformer.TransformationState() {
                    @Override public BlockState getOriginal() {
                        var base = new TemplateBlockState(block.proposed.clone(), block.x, block.y, block.z);
                        return block.tile == null ? base : column.proposed(base, block.tile);
                    }
                    @Override public BlockState getWorld() { return block.before.copy(); }
                };
                BlockState current = state.getOriginal();
                for (BlockTransformer transformer : transformers) {
                    BlockState result = transformer.transform(region, block.x, block.y, block.z, current, state);
                    if (result != null) current = result;
                }
                region.setBlockData(block.x, block.y, block.z, current.getBlockData());
                if (block.tile != null && block.proposed.getMaterial() == current.getType()) {
                    column.finishTile(block.x, block.y, block.z, current, block.tile);
                }
            }
        }

        /**
         * Runs the entity transformers over the entities the core placed ({@code placed}: their ids, in the answer of
         * {@code structure_place}): the first transformer that answers false removes the entity, as CraftBukkit does not
         * add an entity a transformer rejects. The transformers run before the tick ends, so no client sees a removed one.
         */
        private void applyEntityTransformers(McsWorld world, String[] placed, Collection<EntityTransformer> transformers) {
            org.bukkit.generator.LimitedRegion limited = limitedRegion(world, new BlockVector(0, 0, 0));
            for (String id : placed) {
                Dto.WorldEntityInfo info = ((McsServer) Bukkit.getServer()).core().worldEntity(Integer.parseInt(id));
                if (info == null) continue;
                org.bukkit.entity.Entity entity = Entities.wrap((McsServer) Bukkit.getServer(), info, world.dimension());
                if (entity == null) continue;
                for (EntityTransformer t : transformers) {
                    if (!t.transform(limited, (int) Math.floor(info.pos().x()), (int) Math.floor(info.pos().y()),
                            (int) Math.floor(info.pos().z()), entity, true)) {
                        entity.remove();
                        break;
                    }
                }
            }
        }

        /**
         * Runs the block transformers over the placed blocks: the template's blocks are mapped through the mirror and
         * rotation to world positions and each transformer may replace the placed state (a null result keeps it).
         */
        private void applyBlockTransformers(McsWorld world, BlockVector origin, StructureRotation rotation, Mirror mirror,
                int palette, Collection<BlockTransformer> transformers) {
            List<Palette> palettes = getPalettes();
            if (palettes.isEmpty()) return;
            Palette chosen = palettes.get(palette >= 0 ? palette : 0);
            BlockVector size = getSize();
            int sx = size.getBlockX();
            int sz = size.getBlockZ();
            org.bukkit.generator.LimitedRegion limited = limitedRegion(world, origin);
            for (BlockState original : chosen.getBlocks()) {
                int x = original.getX();
                int z = original.getZ();
                if (mirror == Mirror.LEFT_RIGHT) z = sz - 1 - z;
                else if (mirror == Mirror.FRONT_BACK) x = sx - 1 - x;
                int rx = x;
                int rz = z;
                switch (rotation) {
                    case CLOCKWISE_90 -> { rx = sz - 1 - z; rz = x; }
                    case CLOCKWISE_180 -> { rx = sx - 1 - x; rz = sz - 1 - z; }
                    case COUNTERCLOCKWISE_90 -> { rx = z; rz = sx - 1 - x; }
                    default -> { }
                }
                int wx = origin.getBlockX() + rx;
                int wy = origin.getBlockY() + original.getY();
                int wz = origin.getBlockZ() + rz;
                org.bukkit.block.Block block = world.getBlockAt(wx, wy, wz);
                BlockState current = block.getState();
                BlockTransformer.TransformationState state = new BlockTransformer.TransformationState() {
                    @Override public BlockState getOriginal() { return original; }
                    @Override public BlockState getWorld() { return block.getState(); }
                };
                for (BlockTransformer t : transformers) {
                    BlockState out = t.transform(limited, wx, wy, wz, current, state);
                    if (out != null) current = out;
                }
                if (!current.getBlockData().equals(block.getBlockData())) block.setBlockData(current.getBlockData(), false);
            }
        }

        /** A limited region over the world: every region accessor call goes to the world, the buffer is empty. */
        private static org.bukkit.generator.LimitedRegion limitedRegion(McsWorld world, BlockVector origin) {
            return (org.bukkit.generator.LimitedRegion) java.lang.reflect.Proxy.newProxyInstance(
                    org.bukkit.generator.LimitedRegion.class.getClassLoader(),
                    new Class<?>[] {org.bukkit.generator.LimitedRegion.class},
                    (proxy, m, a) -> switch (m.getName()) {
                        case "getBuffer" -> 0;
                        case "isInRegion" -> true;
                        case "getTileEntities" -> new ArrayList<BlockState>();
                        case "toString" -> "LimitedRegion{" + world.getName() + "}";
                        case "hashCode" -> System.identityHashCode(proxy);
                        case "equals" -> proxy == a[0];
                        default -> {
                            try {
                                yield m.invoke(world, a);
                            } catch (java.lang.reflect.InvocationTargetException e) {
                                throw e.getCause();
                            }
                        }
                    });
        }

        @Override
        public boolean equals(Object o) {
            return o instanceof McsStructure s && s.export().equals(export());
        }

        @Override
        public int hashCode() {
            return export().hashCode();
        }
    }

    private record TemplatePalette(List<BlockState> blocks) implements Palette {
        @Override public List<BlockState> getBlocks() { return blocks; }
        @Override public int getBlockCount() { return blocks.size(); }
    }

    /** A block of a template: a state at a position relative to the structure, in no world. */
    static final class TemplateBlockState extends BlockStateStub {
        private MetaStore metadata;
        private byte raw;
        private BlockData data;
        private final int x;
        private final int y;
        private final int z;

        @SuppressWarnings("unchecked")
        TemplateBlockState(Map<String, Object> entry, int x, int y, int z) {
            this.x = x;
            this.y = y;
            this.z = z;
            Object id = entry.getOrDefault("id", entry.get("Name"));
            Object props = entry.getOrDefault("properties", entry.get("Properties"));
            StringBuilder text = new StringBuilder(String.valueOf(id));
            if (props instanceof Map<?, ?> m && !m.isEmpty()) {
                text.append('[');
                boolean first = true;
                for (Map.Entry<String, Object> e : ((Map<String, Object>) props).entrySet()) {
                    if (!first) text.append(',');
                    first = false;
                    text.append(e.getKey()).append('=').append(e.getValue());
                }
                text.append(']');
            }
            this.data = Bukkit.createBlockData(text.toString());
        }

        TemplateBlockState(BlockData data, int x, int y, int z) {
            this.data = data;
            this.x = x;
            this.y = y;
            this.z = z;
        }

        @Override public BlockState copy() { return copy(getLocation()); }

        @Override
        public BlockState copy(Location location) {
            if (location == null) throw new IllegalArgumentException("location");
            TemplateBlockState result = new TemplateBlockState(data.clone(),
                    location.getBlockX(), location.getBlockY(), location.getBlockZ());
            result.raw = raw;
            return result;
        }

        @Override public Material getType() { return data.getMaterial(); }
        @Override public void setType(Material type) { setBlockData(type.createBlockData()); }
        @Override public BlockData getBlockData() { return data.clone(); }
        @Override public void setBlockData(BlockData data) { this.data = data.clone(); raw = 0; }
        @Override public int getX() { return x; }
        @Override public int getY() { return y; }
        @Override public int getZ() { return z; }
        @Override public boolean isPlaced() { return false; }
        @Override public World getWorld() { throw unplaced(); }
        @Override public org.bukkit.block.Block getBlock() { throw unplaced(); }
        @Override public org.bukkit.Chunk getChunk() { throw unplaced(); }
        @Override public byte getLightLevel() { throw unplaced(); }

        private IllegalStateException unplaced() {
            return new IllegalStateException("This block state is not placed in a world");
        }

        @Override public Location getLocation() { return new Location(null, x, y, z); }

        @Override
        public Location getLocation(Location target) {
            if (target == null) return null;
            target.setWorld(null);
            target.setX(x);
            target.setY(y);
            target.setZ(z);
            target.setYaw(0);
            target.setPitch(0);
            return target;
        }

        @Override public byte getRawData() { return raw; }
        @Override public void setRawData(byte value) { raw = value; }

        @Override
        public org.bukkit.material.MaterialData getData() {
            return new org.bukkit.material.MaterialData(getType(), raw);
        }

        @Override
        public void setData(org.bukkit.material.MaterialData value) {
            if (value == null) throw new IllegalArgumentException("data");
            if (value.getItemType() != getType()) setType(value.getItemType());
            raw = value.getData();
        }

        @Override
        public void setMetadata(String key, org.bukkit.metadata.MetadataValue value) {
            if (metadata == null) metadata = new MetaStore();
            metadata.set(key, value);
        }

        @Override
        public List<org.bukkit.metadata.MetadataValue> getMetadata(String key) {
            return metadata == null ? List.of() : metadata.get(key);
        }

        @Override public boolean hasMetadata(String key) { return metadata != null && metadata.has(key); }

        @Override
        public void removeMetadata(String key, org.bukkit.plugin.Plugin plugin) {
            if (metadata != null) metadata.remove(key, plugin);
        }

        @Override public boolean update() { return true; }
        @Override public boolean update(boolean force) { return true; }
        @Override public boolean update(boolean force, boolean applyPhysics) { return true; }
    }

    /** An entity of a template: only its type, position and unique id are known without a world. */
    static final class TemplateEntity {
        private TemplateEntity() {}

        @SuppressWarnings("unchecked")
        static Entity of(Map<String, Object> entry) {
            Object nbtObject = entry.get("nbt");
            if (!(nbtObject instanceof Map<?, ?>)) return null;
            Map<String, Object> nbt = (Map<String, Object>) nbtObject;
            NamespacedKey id = nbt.get("id") instanceof String s ? NamespacedKey.fromString(s) : null;
            EntityType type = id == null ? null : Registry.ENTITY_TYPE.get(id);
            if (type == null) return null;
            List<Object> pos = entry.get("pos") instanceof List<?> l ? (List<Object>) l : List.of(0.0, 0.0, 0.0);
            double x = ((Number) pos.get(0)).doubleValue();
            double y = ((Number) pos.get(1)).doubleValue();
            double z = ((Number) pos.get(2)).doubleValue();
            float yaw = 0f;
            float pitch = 0f;
            if (nbt.get("Rotation") instanceof List<?> rot && rot.size() >= 2) {
                yaw = ((Number) rot.get(0)).floatValue();
                pitch = ((Number) rot.get(1)).floatValue();
            }
            UUID uuid = nbt.get("UUID") instanceof int[] u && u.length == 4
                    ? new UUID((long) u[0] << 32 | u[1] & 0xffffffffL, (long) u[2] << 32 | u[3] & 0xffffffffL) : UUID.randomUUID();
            Location at = new Location(null, x, y, z, yaw, pitch);
            return (Entity) java.lang.reflect.Proxy.newProxyInstance(Entity.class.getClassLoader(), new Class<?>[] {Entity.class},
                    (proxy, method, args) -> switch (method.getName()) {
                        case "getType" -> type;
                        case "getUniqueId" -> uuid;
                        case "getLocation" -> args == null || args.length == 0 ? at.clone() : copyInto((Location) args[0], at);
                        case "getWorld" -> null;
                        case "isValid" -> false;
                        case "isDead" -> false;
                        case "toString" -> "TemplateEntity{" + type.getKey() + " at " + x + "," + y + "," + z + "}";
                        case "hashCode" -> uuid.hashCode();
                        case "equals" -> proxy == args[0];
                        default -> Unhandled.call(proxy, method, args);
                    });
        }

        private static Location copyInto(Location target, Location source) {
            if (target == null) return source.clone();
            target.setWorld(source.getWorld());
            target.setX(source.getX());
            target.setY(source.getY());
            target.setZ(source.getZ());
            target.setYaw(source.getYaw());
            target.setPitch(source.getPitch());
            return target;
        }
    }
}
