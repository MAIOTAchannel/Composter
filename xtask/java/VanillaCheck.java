// Cross-check of the files written by `composter-anvil` against the real game code (after registry
// bootstrap, without starting a server). Compiled and run by `cargo xtask check-anvil`.
//
//   java VanillaCheck items  <items.dat>                  {items: [stack, ...]} gzip NBT
//   java VanillaCheck chunk  <r.X.Z.mca> <chunkX> <chunkZ> [overworld|the_nether|the_end]
//   java VanillaCheck entities <entities r.X.Z.mca> <chunkX> <chunkZ>
//   java VanillaCheck player <uuid.dat>
//   java VanillaCheck level  <world dir>                  level.dat + data/minecraft/*.dat
//   java VanillaCheck ops    <ops.json>
//   java VanillaCheck write  <output dir>                 fixtures written with vanilla codecs
//
// Everything is parsed with the codecs the game itself uses; the result is printed as JSON on
// stdout (problems vanilla reports while decoding are listed under "problems"). Nothing here
// is shipped and no data of the game is copied: only names and numbers are printed.

import com.google.gson.*;
import com.mojang.datafixers.util.Pair;
import com.mojang.serialization.*;
import java.io.*;
import java.nio.file.*;
import java.util.*;
import net.minecraft.ChatFormatting;
import net.minecraft.SharedConstants;
import net.minecraft.core.*;
import net.minecraft.core.component.*;
import net.minecraft.core.registries.*;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.nbt.*;
import net.minecraft.network.chat.Component;
import net.minecraft.resources.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.MultiPackResourceManager;
import net.minecraft.tags.TagLoader;
import net.minecraft.server.notifications.NotificationService;
import net.minecraft.server.players.*;
import net.minecraft.stats.ServerRecipeBook;
import net.minecraft.util.ProblemReporter;
import net.minecraft.util.Unit;
import net.minecraft.world.ItemStackWithSlot;
import net.minecraft.world.clock.*;
import net.minecraft.world.entity.EntityEquipment;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.item.*;
import net.minecraft.world.item.component.ItemLore;
import net.minecraft.world.item.enchantment.*;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.server.permissions.LevelBasedPermissionSet;
import net.minecraft.world.level.GameType;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.LevelSettings;
import net.minecraft.world.level.WorldDataConfiguration;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.*;
import net.minecraft.world.level.chunk.storage.*;
import net.minecraft.world.level.levelgen.*;
import net.minecraft.world.level.storage.*;
import net.minecraft.world.phys.Vec2;
import net.minecraft.world.phys.Vec3;
import com.mojang.serialization.Dynamic;

public class VanillaCheck {
    static final Gson GSON = new GsonBuilder().setPrettyPrinting().disableHtmlEscaping().create();
    static HolderLookup.Provider registries;
    static RegistryOps<Tag> ops;
    static final ProblemReporter.Collector problems = new ProblemReporter.Collector();

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        if ("chunk".equals(args[0])) {
            // 26.3 Heightmap.Types predicates depend on block tags, not collision shapes.
            var access = RegistryAccess.fromRegistryOfRegistries(BuiltInRegistries.REGISTRY);
            try (var packs = new MultiPackResourceManager(PackType.SERVER_DATA,
                    List.of(ServerPacksSource.createVanillaPackSource().fullResources()))) {
                TagLoader.loadTagsForExistingRegistries(packs, access).forEach(Registry.PendingTags::apply);
            }
            if (!Heightmap.Types.OCEAN_FLOOR.isOpaque().test(Blocks.STONE.defaultBlockState())) {
                throw new IllegalStateException("Vanilla heightmap tags are not bound");
            }
        }
        registries = VanillaRegistries.createWorldLookup();
        // Bind the default components of items and blocks (the server does this after loading data).
        BuiltInRegistries.DATA_COMPONENT_INITIALIZERS.build(registries).forEach(DataComponentInitializers.PendingComponents::apply);
        ops = RegistryOps.create(NbtOps.INSTANCE, registries);
        JsonObject out = new JsonObject();
        switch (args[0]) {
            case "items" -> checkItems(Paths.get(args[1]), out);
            case "chunk" -> checkChunk(Paths.get(args[1]), Integer.parseInt(args[2]), Integer.parseInt(args[3]),
                    args.length > 4 ? args[4] : "overworld", out);
            case "entities" -> checkEntities(Paths.get(args[1]), Integer.parseInt(args[2]), Integer.parseInt(args[3]), out);
            case "player" -> checkPlayer(Paths.get(args[1]), out);
            case "level" -> checkLevel(Paths.get(args[1]), out);
            case "ops" -> checkOps(Paths.get(args[1]), out);
            case "write" -> {
                writeFixtures(Paths.get(args[1]));
                System.out.println("fixtures written to " + args[1]);
                return;
            }
            default -> throw new IllegalArgumentException("unknown mode " + args[0]);
        }
        JsonArray problemList = new JsonArray();
        problems.forEach((path, problem) -> problemList.add(path + ": " + problem.description()));
        out.add("problems", problemList);
        System.out.println(GSON.toJson(out));
    }

    // ---------------------------------------------------------------- items

    static JsonObject describeStack(ItemStack stack) {
        JsonObject o = new JsonObject();
        o.addProperty("item", BuiltInRegistries.ITEM.getKey(stack.getItem()).toString());
        o.addProperty("count", stack.getCount());
        if (stack.has(DataComponents.DAMAGE)) o.addProperty("damage", stack.getDamageValue());
        Component name = stack.get(DataComponents.CUSTOM_NAME);
        if (name != null) {
            o.addProperty("custom_name", name.getString());
            var color = name.getStyle().getColor();
            if (color != null) o.addProperty("custom_name_color", color.serialize());
        }
        var customData = stack.get(DataComponents.CUSTOM_DATA);
        if (customData != null) o.addProperty("custom_data", customData.copyTag().toString());
        ItemLore lore = stack.get(DataComponents.LORE);
        if (lore != null) {
            JsonArray lines = new JsonArray();
            lore.lines().forEach(l -> lines.add(l.getString()));
            o.add("lore", lines);
        }
        ItemEnchantments ench = stack.get(DataComponents.ENCHANTMENTS);
        if (ench != null && !ench.isEmpty()) {
            JsonObject e = new JsonObject();
            for (Holder<Enchantment> h : ench.keySet()) {
                e.addProperty(h.unwrapKey().get().identifier().toString(), ench.getLevel(h));
            }
            o.add("enchantments", e);
        }
        if (stack.has(DataComponents.UNBREAKABLE)) o.addProperty("unbreakable", true);
        JsonArray patch = new JsonArray();
        DataComponentPatch.SplitResult split = stack.getComponentsPatch().split();
        for (TypedDataComponent<?> added : split.added()) {
            patch.add(BuiltInRegistries.DATA_COMPONENT_TYPE.getKey(added.type()).toString());
        }
        for (DataComponentType<?> removed : split.removed()) {
            patch.add("!" + BuiltInRegistries.DATA_COMPONENT_TYPE.getKey(removed));
        }
        o.add("component_patch", patch);
        return o;
    }

    static JsonObject parseStack(Tag tag) {
        JsonObject o = new JsonObject();
        DataResult<ItemStack> r = ItemStack.OPTIONAL_CODEC.parse(ops, tag);
        if (r.error().isPresent()) {
            o.addProperty("accepted", false);
            o.addProperty("error", r.error().get().message());
            return o;
        }
        ItemStack stack = r.result().get();
        o.addProperty("accepted", true);
        o.addProperty("empty", stack.isEmpty());
        if (!stack.isEmpty()) {
            o.add("stack", describeStack(stack));
            // Does vanilla write the stack exactly as it was read (apart from the slot)?
            Tag again = ItemStack.CODEC.encodeStart(ops, stack).getOrThrow();
            Tag original = tag.copy();
            if (original instanceof CompoundTag c) c.remove("Slot");
            o.addProperty("reencodes_identically", again.equals(original));
            if (!again.equals(original)) o.addProperty("vanilla_form", again.toString());
        }
        return o;
    }

    static void checkItems(Path file, JsonObject out) throws IOException {
        CompoundTag root = NbtIo.readCompressed(file, NbtAccounter.unlimitedHeap());
        JsonArray items = new JsonArray();
        for (Tag t : root.getListOrEmpty("items")) {
            JsonObject o = parseStack(t);
            o.addProperty("nbt", t.toString());
            items.add(o);
        }
        out.add("items", items);
    }

    // ---------------------------------------------------------------- chunk

    static PalettedContainerFactory containerFactory() {
        HolderLookup.RegistryLookup<Biome> lookup = registries.lookupOrThrow(Registries.BIOME);
        List<Holder<Biome>> all = new ArrayList<>();
        lookup.listElements().forEach(all::add);
        IdMap<Holder<Biome>> idMap = new IdMap<>() {
            public int getId(Holder<Biome> h) { return all.indexOf(h); }
            public Holder<Biome> byId(int id) { return id >= 0 && id < all.size() ? all.get(id) : null; }
            public int size() { return all.size(); }
            public Iterator<Holder<Biome>> iterator() { return all.iterator(); }
        };
        Codec<Holder<Biome>> biomeCodec = Identifier.CODEC.flatXmap(
            id -> lookup.get(ResourceKey.create(Registries.BIOME, id)).<DataResult<Holder<Biome>>>map(h -> DataResult.success((Holder<Biome>) h)).orElseGet(() -> DataResult.error(() -> "Unknown biome " + id)),
            h -> h.unwrapKey().map(k -> DataResult.success(k.identifier())).orElseGet(() -> DataResult.error(() -> "Unregistered biome")));
        Strategy<BlockState> blockStrategy = Strategy.createForBlockStates(Block.BLOCK_STATE_REGISTRY);
        BlockState air = Blocks.AIR.defaultBlockState();
        Strategy<Holder<Biome>> biomeStrategy = Strategy.createForBiomes(idMap);
        Holder<Biome> plains = lookup.getOrThrow(ResourceKey.create(Registries.BIOME, Identifier.withDefaultNamespace("plains")));
        return new PalettedContainerFactory(
            blockStrategy, air, PalettedContainer.codecRW(BlockState.CODEC, blockStrategy, air),
            biomeStrategy, plains, PalettedContainer.codecRO(biomeCodec, biomeStrategy, plains));
    }

    static String stateString(BlockState s) {
        StringBuilder b = new StringBuilder(BuiltInRegistries.BLOCK.getKey(s.getBlock()).toString());
        if (!s.getProperties().isEmpty()) {
            b.append('[');
            boolean first = true;
            for (var p : s.getProperties()) {
                if (!first) b.append(',');
                first = false;
                b.append(p.getName()).append('=').append(s.getValue(p).toString().toLowerCase(Locale.ROOT));
            }
            b.append(']');
        }
        return b.toString();
    }

    static void checkChunk(Path region, int cx, int cz, String dimension, JsonObject out) throws Exception {
        var key = switch (dimension) {
            case "overworld" -> net.minecraft.world.level.Level.OVERWORLD;
            case "the_nether" -> net.minecraft.world.level.Level.NETHER;
            case "the_end" -> net.minecraft.world.level.Level.END;
            default -> throw new IllegalArgumentException("Unknown dimension " + dimension);
        };
        ChunkPos cp = new ChunkPos(cx, cz);
        CompoundTag tag;
        try (RegionFile rf = new RegionFile(new RegionStorageInfo("check", key, "chunk"),
                region, region.getParent(), false)) {
            DataInputStream in = rf.getChunkDataInputStream(cp);
            if (in == null) {
                out.addProperty("error", "vanilla's region reader finds no chunk at " + cx + "," + cz);
                return;
            }
            tag = NbtIo.read(in);
        }
        out.addProperty("region_reader", "ok");
        out.addProperty("data_version", NbtUtils.getDataVersion(tag));
        LevelHeightAccessor height = dimension.equals("overworld")
                ? LevelHeightAccessor.create(-64, 384) : LevelHeightAccessor.create(0, 256);
        PalettedContainerFactory factory = containerFactory();
        SerializableChunkData data;
        try {
            data = SerializableChunkData.parse(height, factory, tag);
        } catch (RuntimeException e) {
            out.addProperty("error", "SerializableChunkData.parse rejected the chunk: " + e);
            return;
        }
        if (data == null) {
            out.addProperty("error", "SerializableChunkData.parse returned null (no Status)");
            return;
        }
        out.addProperty("x", data.chunkPos().x());
        out.addProperty("z", data.chunkPos().z());
        out.addProperty("status", data.chunkStatus().toString());
        out.addProperty("light_correct", data.lightCorrect());
        JsonArray sections = new JsonArray();
        Map<Integer, LevelChunkSection> byY = new HashMap<>();
        for (SerializableChunkData.SectionData s : data.sectionData()) {
            JsonObject o = new JsonObject();
            o.addProperty("y", s.y());
            if (s.chunkSection() != null) {
                LevelChunkSection sec = s.chunkSection();
                byY.put(s.y(), sec);
                Map<String, Integer> counts = new TreeMap<>();
                for (int y = 0; y < 16; y++) for (int z = 0; z < 16; z++) for (int x = 0; x < 16; x++) {
                    counts.merge(stateString(sec.getBlockState(x, y, z)), 1, Integer::sum);
                }
                JsonObject c = new JsonObject();
                counts.forEach(c::addProperty);
                o.add("blocks", c);
                Map<String, Integer> biomes = new TreeMap<>();
                for (int y = 0; y < 4; y++) for (int z = 0; z < 4; z++) for (int x = 0; x < 4; x++) {
                    biomes.merge(sec.getNoiseBiome(x, y, z).unwrapKey().get().identifier().toString(), 1, Integer::sum);
                }
                JsonObject bm = new JsonObject();
                biomes.forEach(bm::addProperty);
                o.add("biomes", bm);
            } else {
                o.addProperty("outside_world_or_empty", true);
            }
            o.addProperty("has_block_light", s.blockLight() != null);
            o.addProperty("has_sky_light", s.skyLight() != null);
            sections.add(o);
        }
        out.add("sections", sections);
        JsonObject hm = new JsonObject();
        data.heightmaps().forEach((type, longs) -> {
            JsonObject h = new JsonObject();
            h.addProperty("longs", longs.length);
            try {
                var bits = new net.minecraft.util.SimpleBitStorage(9, 256, longs);
                int wrong = 0;
                for (int z = 0; z < 16; z++) for (int x = 0; x < 16; x++) {
                    int expected = 0;
                    for (int i = height.getHeight() - 1; i >= 0; i--) {
                        int y = i + height.getMinY();
                        LevelChunkSection sec = byY.get(SectionPos.blockToSectionCoord(y));
                        if (sec != null && type.isOpaque().test(sec.getBlockState(x, y & 15, z))) {
                            expected = i + 1;
                            break;
                        }
                    }
                    if (bits.get(z * 16 + x) != expected) wrong++;
                }
                h.addProperty("mismatched_columns", wrong);
                h.addProperty("valid", wrong == 0);
            } catch (RuntimeException e) {
                h.addProperty("valid", false);
                h.addProperty("error", e.toString());
            }
            hm.add(type.getSerializationKey(), h);
        });
        out.add("heightmaps", hm);
        JsonArray missing = new JsonArray();
        for (var type : Heightmap.Types.values()) {
            if (type.keepAfterWorldgen() && !hm.has(type.getSerializationKey())) {
                missing.add(type.getSerializationKey());
            }
        }
        out.add("missing_final_heightmaps", missing);

        JsonArray bes = new JsonArray();
        for (CompoundTag be : data.blockEntities()) {
            JsonObject o = new JsonObject();
            o.addProperty("nbt", be.toString());
            int x = be.getIntOr("x", 0), y = be.getIntOr("y", 0), z = be.getIntOr("z", 0);
            BlockPos pos = new BlockPos(x, y, z);
            LevelChunkSection sec = byY.get(SectionPos.blockToSectionCoord(y));
            if (sec == null) {
                o.addProperty("error", "no section at the block entity's position");
                bes.add(o);
                continue;
            }
            BlockState state = sec.getBlockState(x & 15, y & 15, z & 15);
            o.addProperty("block", stateString(state));
            BlockEntity entity = BlockEntity.loadStatic(pos, state, be, registries);
            if (entity == null) {
                o.addProperty("loaded", false);
            } else {
                o.addProperty("loaded", true);
                o.addProperty("type", BuiltInRegistries.BLOCK_ENTITY_TYPE.getKey(entity.getType()).toString());
                if (entity instanceof net.minecraft.world.level.block.entity.BaseContainerBlockEntity c) {
                    JsonArray items = new JsonArray();
                    for (int i = 0; i < c.getContainerSize(); i++) {
                        if (!c.getItem(i).isEmpty()) {
                            JsonObject it = describeStack(c.getItem(i));
                            it.addProperty("slot", i);
                            items.add(it);
                        }
                    }
                    o.addProperty("container_size", c.getContainerSize());
                    o.add("items", items);
                    Component name = c.getCustomName();
                    if (name != null) o.addProperty("custom_name", name.getString());
                }
                if (entity instanceof RandomizableContainerBlockEntity r && r.getLootTable() != null) {
                    o.addProperty("loot_table", r.getLootTable().identifier().toString());
                }
            }
            bes.add(o);
        }
        out.add("block_entities", bes);
    }

    // ---------------------------------------------------------------- entities

    /** Entity storage of one chunk (`entities/r.X.Z.mca`): every entity must name a registered type, carry a
     *  readable UUID and a three-number Pos, and every item stack inside it (equipment, inventories, offers,
     *  held blocks, passengers, ...) must be accepted by the game's own stack codec. Entities are not
     *  instantiated: that needs a running level. */
    static void checkEntities(Path region, int cx, int cz, JsonObject out) throws Exception {
        ChunkPos cp = new ChunkPos(cx, cz);
        CompoundTag tag;
        try (RegionFile rf = new RegionFile(new RegionStorageInfo("check", net.minecraft.world.level.Level.OVERWORLD, "entities"),
                region, region.getParent(), false)) {
            DataInputStream in = rf.getChunkDataInputStream(cp);
            if (in == null) {
                out.addProperty("error", "vanilla's region reader finds no entity chunk at " + cx + "," + cz);
                return;
            }
            tag = NbtIo.read(in);
        }
        out.addProperty("data_version", NbtUtils.getDataVersion(tag));
        int[] position = tag.getIntArray("Position").orElse(new int[0]);
        out.addProperty("position_matches", position.length == 2 && position[0] == cx && position[1] == cz);
        JsonArray list = new JsonArray();
        int[] stacks = {0};
        for (Tag t : tag.getListOrEmpty("Entities")) {
            JsonObject o = new JsonObject();
            CompoundTag e = (CompoundTag) t;
            String id = e.getStringOr("id", "");
            o.addProperty("id", id);
            o.addProperty("registered_type", BuiltInRegistries.ENTITY_TYPE.containsKey(Identifier.parse(id)));
            o.addProperty("uuid_readable", e.read("UUID", UUIDUtil.CODEC).isPresent());
            ListTag pos = e.getListOrEmpty("Pos");
            o.addProperty("pos_ok", pos.size() == 3 && pos.getDouble(0).isPresent() && pos.getDouble(1).isPresent());
            JsonArray errors = new JsonArray();
            checkNestedStacks(e, "", errors, stacks);
            o.add("stack_errors", errors);
            list.add(o);
        }
        out.addProperty("entity_count", list.size());
        out.addProperty("stacks_checked", stacks[0]);
        out.add("entities", list);
    }

    static void checkNestedStacks(Tag t, String path, JsonArray errors, int[] stacks) {
        if (t instanceof CompoundTag c) {
            if (c.getString("id").isPresent() && c.getInt("count").isPresent() && !c.contains("base")) {
                stacks[0]++;
                DataResult<ItemStack> r = ItemStack.OPTIONAL_CODEC.parse(ops, c);
                if (r.error().isPresent()) errors.add(path + ": " + r.error().get().message());
            }
            for (String key : c.keySet()) checkNestedStacks(c.get(key), path + "/" + key, errors, stacks);
        } else if (t instanceof ListTag l) {
            for (int i = 0; i < l.size(); i++) checkNestedStacks(l.get(i), path + "[" + i + "]", errors, stacks);
        }
    }

    // ---------------------------------------------------------------- player

    static void checkPlayer(Path file, JsonObject out) throws IOException {
        CompoundTag tag = NbtIo.readCompressed(file, NbtAccounter.unlimitedHeap());
        out.addProperty("data_version", NbtUtils.getDataVersion(tag));
        ValueInput in = TagValueInput.create(problems, registries, tag);
        in.read("Pos", Vec3.CODEC).ifPresent(v -> out.add("pos", GSON.toJsonTree(new double[] {v.x, v.y, v.z})));
        in.read("Rotation", Vec2.CODEC).ifPresent(v -> out.add("rotation", GSON.toJsonTree(new float[] {v.x, v.y})));
        in.read("UUID", net.minecraft.core.UUIDUtil.CODEC).ifPresent(u -> out.addProperty("uuid", u.toString()));
        out.addProperty("health", in.getFloatOr("Health", -1));
        out.addProperty("food_level", in.getIntOr("foodLevel", -1));
        out.addProperty("food_saturation", in.getFloatOr("foodSaturationLevel", -1));
        out.addProperty("selected_slot", in.getIntOr("SelectedItemSlot", -1));
        in.read("playerGameType", GameType.LEGACY_ID_CODEC).ifPresent(g -> out.addProperty("game_type", g.getName()));
        in.getString("Dimension").ifPresent(d -> out.addProperty("dimension", d));
        if (tag.contains("recipeBook")) {
            in.read("recipeBook", ServerRecipeBook.Packed.CODEC).ifPresent(book -> {
                JsonObject recipes = new JsonObject();
                recipes.add("known", GSON.toJsonTree(book.known().stream().map(key -> key.identifier().toString()).toList()));
                recipes.add("highlighted", GSON.toJsonTree(book.highlight().stream().map(key -> key.identifier().toString()).toList()));
                out.add("recipe_book", recipes);
            });
        }
        JsonArray inv = new JsonArray();
        for (ItemStackWithSlot item : in.listOrEmpty("Inventory", ItemStackWithSlot.CODEC)) {
            JsonObject o = describeStack(item.stack());
            o.addProperty("slot", item.slot());
            o.addProperty("valid_in_inventory", item.isValidInContainer(36));
            inv.add(o);
        }
        out.add("inventory", inv);
        EntityEquipment equipment = in.read("equipment", EntityEquipment.CODEC).orElseGet(EntityEquipment::new);
        JsonObject eq = new JsonObject();
        for (EquipmentSlot slot : EquipmentSlot.values()) {
            ItemStack s = equipment.get(slot);
            if (!s.isEmpty()) eq.add(slot.getSerializedName(), describeStack(s));
        }
        out.add("equipment", eq);
    }

    // ---------------------------------------------------------------- level

    static void checkLevel(Path world, JsonObject out) throws IOException {
        CompoundTag root = NbtIo.readCompressed(world.resolve("level.dat"), NbtAccounter.unlimitedHeap());
        CompoundTag data = root.getCompoundOrEmpty("Data");
        int dv = NbtUtils.getDataVersion(data);
        out.addProperty("data_version", dv);
        try {
            out.addProperty("requires_file_fixing", net.minecraft.util.datafix.DataFixers.getFileFixer().requiresFileFixing(dv));
        } catch (Throwable t) {
            out.addProperty("requires_file_fixing", "unchecked: " + t);
        }
        Dynamic<Tag> dyn = new Dynamic<>(NbtOps.INSTANCE, data);
        LevelVersion version = LevelVersion.parse(dyn);
        out.addProperty("level_format_version", version.levelDataVersion());
        out.addProperty("minecraft_version", version.minecraftVersionName());
        WorldDataConfiguration config = LevelStorageSource.readDataConfig(dyn);
        LevelSettings settings = LevelSettings.parse(dyn, config);
        PrimaryLevelData pld = PrimaryLevelData.parse(dyn, settings, PrimaryLevelData.SpecialWorldProperty.NONE, com.mojang.serialization.Lifecycle.stable());
        out.addProperty("level_name", pld.getLevelName());
        out.addProperty("game_time", pld.getGameTime());
        out.addProperty("initialized", pld.isInitialized());
        out.addProperty("game_type", pld.getGameType().getName());
        out.addProperty("difficulty", pld.getDifficulty().getSerializedName());
        LevelData.RespawnData spawn = pld.getRespawnData();
        JsonObject sp = new JsonObject();
        sp.addProperty("dimension", spawn.dimension().identifier().toString());
        sp.add("pos", GSON.toJsonTree(new int[] {spawn.pos().getX(), spawn.pos().getY(), spawn.pos().getZ()}));
        sp.addProperty("yaw", spawn.yaw());
        sp.addProperty("pitch", spawn.pitch());
        out.add("spawn", sp);
        out.addProperty("day_time_key_present_in_level_dat", data.contains("DayTime"));
        out.addProperty("raw_spawn_nbt", String.valueOf(data.get("spawn")));
        Path settingsFile = world.resolve("data/minecraft/world_gen_settings.dat");
        if (Files.exists(settingsFile)) {
            CompoundTag file = NbtIo.readCompressed(settingsFile, NbtAccounter.unlimitedHeap());
            DataResult<WorldGenSettings> r;
            try {
                r = WorldGenSettings.CODEC.parse(ops, file.get("data"));
            } catch (RuntimeException e) {
                // `WorldDimensions` throws (instead of returning an error) for a map without an overworld.
                r = DataResult.error(() -> "decoder threw " + e);
            }
            JsonObject o = new JsonObject();
            if (r.error().isPresent()) {
                o.addProperty("error", r.error().get().message());
            } else {
                WorldGenSettings s = r.result().get();
                o.addProperty("seed", s.options().seed());
                o.addProperty("generate_structures", s.options().generateStructures());
                o.addProperty("bonus_chest", s.options().generateBonusChest());
                o.addProperty("explicit_dimensions", s.dimensions().dimensions().size());
                var overworld = s.dimensions().overworld();
                o.addProperty("overworld_generator", overworld.getClass().getSimpleName());
                if (overworld instanceof FlatLevelSource flat) {
                    var preset = flat.settings();
                    o.addProperty("flat_biome", preset.getBiome().unwrapKey().orElseThrow().identifier().toString());
                    JsonArray layers = new JsonArray();
                    for (var layer : preset.getLayersInfo()) {
                        JsonObject value = new JsonObject();
                        value.addProperty("block", BuiltInRegistries.BLOCK.getKey(layer.getBlockState().getBlock()).toString());
                        value.addProperty("height", layer.getHeight());
                        layers.add(value);
                    }
                    o.add("flat_layers", layers);
                }
            }
            o.addProperty("file_data_version", NbtUtils.getDataVersion(file));
            out.add("world_gen_settings", o);
        } else {
            out.addProperty("world_gen_settings", "missing");
        }
        Path clockFile = world.resolve("data/minecraft/world_clocks.dat");
        if (Files.exists(clockFile)) {
            CompoundTag file = NbtIo.readCompressed(clockFile, NbtAccounter.unlimitedHeap());
            DataResult<PackedClockStates> r = PackedClockStates.CODEC.parse(ops, file.get("data"));
            JsonObject o = new JsonObject();
            if (r.error().isPresent()) {
                o.addProperty("error", r.error().get().message());
            } else {
                r.result().get().clocks().forEach((h, st) -> {
                    JsonObject c = new JsonObject();
                    c.addProperty("total_ticks", st.totalTicks());
                    c.addProperty("paused", st.paused());
                    c.addProperty("rate", st.rate());
                    o.add(h.unwrapKey().get().identifier().toString(), c);
                });
            }
            out.add("world_clocks", o);
        } else {
            out.addProperty("world_clocks", "missing");
        }
    }

    // ---------------------------------------------------------------- ops

    static NotificationService noNotifications() {
        return (NotificationService) java.lang.reflect.Proxy.newProxyInstance(
            VanillaCheck.class.getClassLoader(), new Class<?>[] {NotificationService.class}, (p, m, a) -> null);
    }

    static void checkOps(Path file, JsonObject out) throws IOException {
        ServerOpList list = new ServerOpList(file.toFile(), noNotifications());
        list.load();
        JsonArray entries = new JsonArray();
        for (ServerOpListEntry e : list.getEntries()) {
            JsonObject o = new JsonObject();
            o.addProperty("uuid", e.getUser().id().toString());
            o.addProperty("name", e.getUser().name());
            o.addProperty("level", e.permissions().level().id());
            o.addProperty("bypasses_player_limit", e.getBypassesPlayerLimit());
            entries.add(o);
        }
        out.add("ops", entries);
    }

    // ---------------------------------------------------------------- fixtures

    static ItemStack stack(net.minecraft.world.level.ItemLike item, int count) {
        return new ItemStack(item, count);
    }

    static Holder<Enchantment> ench(ResourceKey<Enchantment> key) {
        return registries.lookupOrThrow(Registries.ENCHANTMENT).getOrThrow(key);
    }

    static List<ItemStack> fixtureStacks() {
        List<ItemStack> list = new ArrayList<>();
        list.add(stack(Items.COBBLESTONE, 64));
        ItemStack damaged = stack(Items.DIAMOND_PICKAXE, 1);
        damaged.set(DataComponents.DAMAGE, 123);
        list.add(damaged);
        ItemStack named = stack(Items.STICK, 3);
        named.set(DataComponents.CUSTOM_NAME, Component.literal("Plain Name"));
        list.add(named);
        ItemStack styled = stack(Items.STICK, 4);
        styled.set(DataComponents.CUSTOM_NAME, Component.literal("Red ").withStyle(ChatFormatting.RED).append(Component.literal("and bold").withStyle(ChatFormatting.BOLD)));
        list.add(styled);
        ItemStack lore = stack(Items.PAPER, 2);
        lore.set(DataComponents.LORE, new ItemLore(List.of(Component.literal("first line"), Component.literal("second ").withStyle(ChatFormatting.GREEN).append("part"))));
        list.add(lore);
        ItemStack ench = stack(Items.DIAMOND_SWORD, 1);
        ItemEnchantments.Mutable m = new ItemEnchantments.Mutable(ItemEnchantments.EMPTY);
        m.set(ench(Enchantments.SHARPNESS), 5);
        m.set(ench(Enchantments.UNBREAKING), 3);
        ench.set(DataComponents.ENCHANTMENTS, m.toImmutable());
        list.add(ench);
        ItemStack unbreakable = stack(Items.IRON_SHOVEL, 1);
        unbreakable.set(DataComponents.UNBREAKABLE, Unit.INSTANCE);
        list.add(unbreakable);
        ItemStack all = stack(Items.NETHERITE_SWORD, 1);
        all.set(DataComponents.DAMAGE, 7);
        all.set(DataComponents.CUSTOM_NAME, Component.literal("Everything"));
        all.set(DataComponents.LORE, new ItemLore(List.of(Component.literal("lore"))));
        ItemEnchantments.Mutable m2 = new ItemEnchantments.Mutable(ItemEnchantments.EMPTY);
        m2.set(ench(Enchantments.MENDING), 1);
        all.set(DataComponents.ENCHANTMENTS, m2.toImmutable());
        all.set(DataComponents.UNBREAKABLE, Unit.INSTANCE);
        list.add(all);
        ItemStack custom = stack(Items.STICK, 1);
        custom.set(DataComponents.CUSTOM_DATA, net.minecraft.world.item.component.CustomData.of(new CompoundTag()));
        list.add(custom);
        return list;
    }

    static CompoundTag chestTag(net.minecraft.world.level.block.Block block, BlockPos pos, List<ItemStack> items, String name, boolean loot) {
        BlockEntity be = block == Blocks.BARREL
            ? new BarrelBlockEntity(pos, block.defaultBlockState())
            : block == Blocks.TRAPPED_CHEST
                ? new TrappedChestBlockEntity(pos, block.defaultBlockState())
                : new ChestBlockEntity(pos, block.defaultBlockState());
        BaseContainerBlockEntity c = (BaseContainerBlockEntity) be;
        if (name != null) {
            be.applyComponents(DataComponentMap.builder().set(DataComponents.CUSTOM_NAME, Component.literal(name)).build(), DataComponentPatch.EMPTY);
        }
        // (applyComponents resets the items, so they are set after the name.)
        for (int i = 0; i < items.size(); i++) c.setItem(i * 2, items.get(i));
        if (loot) {
            ((RandomizableContainerBlockEntity) be).setLootTable(ResourceKey.create(Registries.LOOT_TABLE, Identifier.withDefaultNamespace("chests/simple_dungeon")), 99L);
        }
        CompoundTag tag = be.saveWithFullMetadata(registries);
        tag.putBoolean("keepPacked", false);
        return tag;
    }

    static void writeFixtures(Path dir) throws Exception {
        Files.createDirectories(dir);
        // Item stacks.
        CompoundTag items = new CompoundTag();
        ListTag list = new ListTag();
        for (ItemStack s : fixtureStacks()) list.add(ItemStack.CODEC.encodeStart(ops, s).getOrThrow());
        items.put("items", list);
        NbtIo.writeCompressed(items, dir.resolve("vanilla_items.dat"));

        // Block entities.
        CompoundTag bes = new CompoundTag();
        List<ItemStack> content = List.of(stack(Items.APPLE, 5), fixtureStacks().get(5), fixtureStacks().get(4));
        bes.put("chest", chestTag(Blocks.CHEST, new BlockPos(3, 70, 4), content, "Treasure", false));
        bes.put("trapped_chest", chestTag(Blocks.TRAPPED_CHEST, new BlockPos(5, 70, 4), content.subList(0, 1), null, false));
        bes.put("barrel", chestTag(Blocks.BARREL, new BlockPos(7, 70, 4), content.subList(0, 2), "Box", false));
        bes.put("loot_chest", chestTag(Blocks.CHEST, new BlockPos(9, 70, 4), List.of(), null, true));
        NbtIo.writeCompressed(bes, dir.resolve("vanilla_block_entities.dat"));

        // Player (the parts this crate models, written with the codecs Player/Inventory use).
        CompoundTag player = new CompoundTag();
        TagValueOutput out = TagValueOutput.createWithContext(problems, registries);
        out.store("Pos", Vec3.CODEC, new Vec3(10.5, 64.0, -20.25));
        out.store("Rotation", Vec2.CODEC, new Vec2(45.5f, -10.0f));
        out.store("UUID", net.minecraft.core.UUIDUtil.CODEC, java.util.UUID.fromString("12345678-1234-5678-9abc-def012345678"));
        out.putFloat("Health", 13.5f);
        out.putInt("foodLevel", 15);
        out.putFloat("foodSaturationLevel", 3.5f);
        out.putInt("SelectedItemSlot", 2);
        out.store("playerGameType", GameType.LEGACY_ID_CODEC, GameType.CREATIVE);
        out.putString("Dimension", "minecraft:overworld");
        NbtUtils.addCurrentDataVersion(out);
        ValueOutput.TypedOutputList<ItemStackWithSlot> inv = out.list("Inventory", ItemStackWithSlot.CODEC);
        List<ItemStack> stacks = fixtureStacks();
        inv.add(new ItemStackWithSlot(0, stacks.get(5)));
        inv.add(new ItemStackWithSlot(8, stacks.get(0)));
        inv.add(new ItemStackWithSlot(35, stacks.get(7)));
        EntityEquipment eq = new EntityEquipment();
        eq.set(EquipmentSlot.FEET, stack(Items.IRON_BOOTS, 1));
        eq.set(EquipmentSlot.LEGS, stack(Items.IRON_LEGGINGS, 1));
        eq.set(EquipmentSlot.CHEST, stack(Items.IRON_CHESTPLATE, 1));
        eq.set(EquipmentSlot.HEAD, stacks.get(1));
        eq.set(EquipmentSlot.OFFHAND, stack(Items.SHIELD, 1));
        out.store("equipment", EntityEquipment.CODEC, eq);
        player = out.buildResult();
        NbtIo.writeCompressed(player, dir.resolve("vanilla_player.dat"));

        // Level data, world gen settings and clocks.
        Path world = dir.resolve("vanilla_world");
        Files.createDirectories(world.resolve("data/minecraft"));
        LevelSettings settings = new LevelSettings("Fixture", GameType.SURVIVAL, LevelSettings.DifficultySettings.DEFAULT, false, WorldDataConfiguration.DEFAULT);
        PrimaryLevelData pld = new PrimaryLevelData(settings, PrimaryLevelData.SpecialWorldProperty.NONE, com.mojang.serialization.Lifecycle.stable());
        pld.setSpawn(LevelData.RespawnData.of(net.minecraft.world.level.Level.OVERWORLD, new BlockPos(16, 65, -48), 90f, 0f));
        pld.setGameTime(123456L);
        CompoundTag level = new CompoundTag();
        level.put("Data", pld.createTag(null));
        NbtIo.writeCompressed(level, world.resolve("level.dat"));
        // The dimensions of the "normal" world preset (worldgen/world_preset/normal.json).
        JsonElement dims = JsonParser.parseString("{\"dimensions\":{"
            + "\"minecraft:overworld\":{\"type\":\"minecraft:overworld\",\"generator\":{\"type\":\"minecraft:noise\",\"biome_source\":{\"type\":\"minecraft:multi_noise\",\"preset\":\"minecraft:overworld\"},\"settings\":\"minecraft:overworld\"}},"
            + "\"minecraft:the_nether\":{\"type\":\"minecraft:the_nether\",\"generator\":{\"type\":\"minecraft:noise\",\"biome_source\":{\"type\":\"minecraft:multi_noise\",\"preset\":\"minecraft:nether\"},\"settings\":\"minecraft:nether\"}},"
            + "\"minecraft:the_end\":{\"type\":\"minecraft:the_end\",\"generator\":{\"type\":\"minecraft:noise\",\"biome_source\":{\"type\":\"minecraft:the_end\"},\"settings\":\"minecraft:end\"}}}}");
        WorldDimensions dimensions = WorldDimensions.CODEC.codec()
            .parse(RegistryOps.create(com.mojang.serialization.JsonOps.INSTANCE, registries), dims).getOrThrow();
        WorldGenSettings wgs = new WorldGenSettings(new WorldOptions(-8123456789012345678L, true, false), dimensions);
        CompoundTag seedFile = new CompoundTag();
        seedFile.put("data", WorldGenSettings.CODEC.encodeStart(ops, wgs).getOrThrow());
        NbtUtils.addCurrentDataVersion(seedFile);
        NbtIo.writeCompressed(seedFile, world.resolve("data/minecraft/world_gen_settings.dat"));
        Holder<WorldClock> overworld = registries.lookupOrThrow(Registries.WORLD_CLOCK).getOrThrow(WorldClocks.OVERWORLD);
        CompoundTag clockFile = new CompoundTag();
        clockFile.put("data", PackedClockStates.CODEC.encodeStart(ops, new PackedClockStates(Map.of(overworld, new ClockState(7890123L, 0.25f, 1.0f, false)))).getOrThrow());
        NbtUtils.addCurrentDataVersion(clockFile);
        NbtIo.writeCompressed(clockFile, world.resolve("data/minecraft/world_clocks.dat"));

        // Operators: `/op` of a player with the default level.
        Path opsFile = dir.resolve("vanilla_ops.json");
        Files.deleteIfExists(opsFile);
        ServerOpList opList = new ServerOpList(opsFile.toFile(), noNotifications());
        opList.add(new ServerOpListEntry(new NameAndId(java.util.UUID.fromString("12345678-1234-5678-9abc-def012345678"), "Alice"), LevelBasedPermissionSet.OWNER, false));
        opList.add(new ServerOpListEntry(new NameAndId(java.util.UUID.fromString("00000000-0000-0000-0000-000000000009"), "Bob"), LevelBasedPermissionSet.MODERATOR, true));
    }
}
