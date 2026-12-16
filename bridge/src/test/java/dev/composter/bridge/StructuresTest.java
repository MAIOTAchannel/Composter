package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Random;

import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.World;
import org.bukkit.block.BlockState;
import org.bukkit.block.structure.Mirror;
import org.bukkit.block.structure.StructureRotation;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;
import org.bukkit.packs.DataPack;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.structure.Structure;
import org.bukkit.structure.StructureManager;
import org.bukkit.util.BlockVector;
import org.junit.jupiter.api.Test;

/** The structure manager, the data pack manager and the {@code UnsafeValues} methods that read or load game data. */
class StructuresTest extends Env {
    private static final char SEP = '\u001f';

    private static List<Object> list(Object... values) {
        return new ArrayList<>(List.of(values));
    }

    private static Map<String, Object> map(Object... kv) {
        Map<String, Object> m = new LinkedHashMap<>();
        for (int i = 0; i < kv.length; i += 2) m.put((String) kv[i], kv[i + 1]);
        return m;
    }

    /** A 2x1x1 template: stone and a stair, with a cow. */
    private static Map<String, Object> sample() {
        return map("DataVersion", 5023, "size", list(2, 1, 1),
                "palette", list(map("id", "minecraft:stone"),
                        map("id", "minecraft:oak_stairs", "properties", map("facing", "north", "half", "top"))),
                "blocks", list(map("pos", list(0, 0, 0), "state", 0), map("pos", list(1, 0, 0), "state", 1)),
                "entities", list(map("pos", list(0.5, 0.0, 0.5), "blockPos", list(0, 0, 0),
                        "nbt", map("id", "minecraft:cow", "UUID", new int[] {1, 2, 3, 4}))));
    }

    private static String named(Map<String, Object> root) {
        return Nbt.toHex(McsStructureManager.toNamed(root));
    }

    private Location origin() {
        return new Location(server.getWorlds().get(0), 10, 64, 20);
    }

    @Test
    void placedSnapshotCapturesBeforeFirstReadAndRejectsReplacement() {
        var block = origin().getBlock();
        block.setType(Material.BARREL);
        fake.addBlockContainer(10, 64, 20, 3);
        var state = (org.bukkit.block.Barrel) block.getState();
        var live = state.getInventory();
        live.setItem(0, new org.bukkit.inventory.ItemStack(Material.STONE, 3));
        assertNull(state.getSnapshotInventory().getItem(0));
        state.getSnapshotInventory().setItem(0, new org.bukkit.inventory.ItemStack(Material.STONE, 7));
        assertEquals(3, live.getItem(0).getAmount());
        assertTrue(state.update());
        assertEquals(7, live.getItem(0).getAmount());
        state.getSnapshotInventory().clear();
        block.setType(Material.STONE);
        assertFalse(state.update(false, false));
        assertEquals(7, live.getItem(0).getAmount());
    }

    @Test
    void detachedBarrelKeepsSlotsAndCopies() {
        var root = map("size", list(1, 1, 1), "palette", list(map("id", "minecraft:barrel")),
                "blocks", list(map("pos", list(0, 0, 0), "state", 0, "nbt", map("id", "minecraft:barrel"))));
        fake.callAnswers.put("structure_fill", new String[] {named(root)});
        fake.stackAnswers.put("structure_container", new CoreBackend.StackAnswer(
                java.util.Arrays.asList(null, Env.st(Material.STONE, 5)), new String[] {"Loot"}));
        Structure s = server.getStructureManager().createStructure();
        s.fill(origin(), new BlockVector(1, 1, 1), false);
        var barrel = (org.bukkit.block.Barrel) s.getPalettes().getFirst().getBlocks().getFirst();
        assertEquals("Loot", barrel.getCustomName());
        var inventory = barrel.getSnapshotInventory();
        assertSame(barrel, inventory.getHolder());
        assertEquals(org.bukkit.event.inventory.InventoryType.BARREL, inventory.getType());
        assertNull(inventory.getItem(0));
        assertEquals(27, inventory.getSize());
        var copy = (org.bukkit.block.Barrel) barrel.copy(origin());
        copy.getInventory().getItem(1).setAmount(2);
        assertEquals(2, copy.getInventory().getItem(1).getAmount());
        assertEquals(5, inventory.getItem(1).getAmount());
    }

    private Structure filled() {
        fake.callAnswers.put("structure_fill", new String[] {named(sample())});
        Structure s = server.getStructureManager().createStructure();
        s.fill(origin(), new BlockVector(2, 1, 1), true);
        return s;
    }

    @Test
    void paletteCopiesAreUnplacedAndPreserveBlockProperties() {
        BlockState source = filled().getPalettes().getFirst().getBlocks().get(1);
        Location loc = new Location(server.world(0), -0.25, 72.75, 19.8, 40, 15);
        BlockState copy = source.copy(loc);
        assertFalse(copy.isPlaced());
        assertEquals(source.getBlockData().getAsString(), copy.getBlockData().getAsString());
        assertEquals(new Location(null, -1, 72, 19), copy.getLocation());
        assertSame(server.world(0), loc.getWorld());
        assertSame(loc, copy.getLocation(loc));
        assertEquals(copy.getLocation(), loc);
        assertNull(copy.getLocation(null));
        assertThrows(IllegalStateException.class, copy::getWorld);
        assertThrows(IllegalStateException.class, copy::getBlock);
        assertThrows(IllegalStateException.class, copy::getChunk);
        assertThrows(IllegalStateException.class, copy::getLightLevel);
        assertTrue(copy.update());
        assertTrue(copy.update(false));
        assertTrue(copy.update(true, true));
        copy.setType(Material.STONE);
        assertEquals(Material.OAK_STAIRS, source.getType());
    }

    @Test
    @SuppressWarnings("deprecation")
    void paletteDataAndMetadataRemainLocalToTheSnapshot() {
        var state = filled().getPalettes().getFirst().getBlocks().getFirst();
        state.setData(new org.bukkit.material.MaterialData(Material.DIRT, (byte) 3));
        assertEquals(Material.DIRT, state.getData().getItemType());
        assertEquals(3, state.copy().getRawData());
        state.getData().setData((byte) 4);
        assertEquals(3, state.getRawData());
        assertThrows(IllegalArgumentException.class, () -> state.setData(null));
        assertFalse(state.hasMetadata("tag"));
        var value = new org.bukkit.metadata.FixedMetadataValue(plugin, "local");
        state.setMetadata("tag", value);
        assertTrue(state.hasMetadata("tag"));
        assertEquals(List.of(value), state.getMetadata("tag"));
        assertFalse(state.copy().hasMetadata("tag"));
        state.removeMetadata("tag", plugin);
        assertTrue(state.getMetadata("tag").isEmpty());
    }

    @Test
    void aNewStructureIsEmptyAndFillReadsTheCoresTemplate() {
        Structure s = server.getStructureManager().createStructure();
        assertEquals(0, s.getPaletteCount());
        assertEquals(0, s.getEntityCount());
        assertEquals(new BlockVector(0, 0, 0), s.getSize());
        fake.callAnswers.put("structure_fill", new String[] {named(sample())});
        s.fill(origin(), new BlockVector(2, 1, 1), true);
        assertTrue(fake.extCalls.contains("structure_fill 10 64 20 2 1 1 1"), fake.extCalls.toString());
        assertEquals(new BlockVector(2, 1, 1), s.getSize());
        assertEquals(1, s.getPaletteCount());
        assertEquals(1, s.getEntityCount());
        List<BlockState> blocks = s.getPalettes().get(0).getBlocks();
        assertEquals(2, blocks.size());
        assertEquals(Material.STONE, blocks.get(0).getType());
        assertEquals(Material.OAK_STAIRS, blocks.get(1).getType());
        assertTrue(blocks.get(1).getBlockData().getAsString().contains("half=top"));
        assertEquals(1, blocks.get(1).getX());
        assertFalse(blocks.get(1).isPlaced());
        Entity cow = s.getEntities().get(0);
        assertEquals(EntityType.COW, cow.getType());
        assertEquals(0.5, cow.getLocation().getX());
    }

    @Test
    void fillWithTwoCornersUsesTheMinimumAndInclusiveSize() {
        fake.callAnswers.put("structure_fill", new String[] {named(sample())});
        World w = server.getWorlds().get(0);
        server.getStructureManager().createStructure().fill(new Location(w, 5, 70, -3), new Location(w, 2, 64, -1), false);
        assertTrue(fake.extCalls.contains("structure_fill 2 64 -3 4 7 3 0"), fake.extCalls.toString());
    }

    @Test
    void fillRejectsBadArguments() {
        Structure s = server.getStructureManager().createStructure();
        World w = server.getWorlds().get(0);
        assertThrows(IllegalArgumentException.class, () -> s.fill((Location) null, new BlockVector(1, 1, 1), false));
        assertThrows(IllegalArgumentException.class, () -> s.fill(origin(), (BlockVector) null, false));
        assertThrows(IllegalArgumentException.class, () -> s.fill(origin(), new BlockVector(0, 1, 1), false));
        assertThrows(IllegalArgumentException.class, () -> s.fill(new Location(null, 0, 0, 0), new Location(w, 1, 1, 1), false));
        fake.callAnswers.put("structure_fill", null);
        assertThrows(IllegalStateException.class, () -> s.fill(origin(), new BlockVector(1, 1, 1), false));
    }

    @Test
    void placeSendsTheTemplateAndTheOptionsToTheCore() {
        Structure s = filled();
        s.place(origin(), true, StructureRotation.CLOCKWISE_90, Mirror.LEFT_RIGHT, -1, 0.5f, new Random(7));
        String call = fake.extCalls.stream().filter(c -> c.startsWith("structure_place ")).findFirst().orElseThrow();
        String[] f = call.split(" ");
        assertEquals(named(sample()), f[1]);
        assertEquals(List.of("10", "64", "20", "CLOCKWISE_90", "LEFT_RIGHT", "-1", "0.5"), List.of(f).subList(2, 9));
        assertEquals(Long.toString(new Random(7).nextLong()), f[9]);
        assertEquals("1", f[10]);
    }

    @Test
    void placeValidatesItsArguments() {
        Structure s = filled();
        Location at = origin();
        Random r = new Random();
        assertThrows(IllegalArgumentException.class, () -> s.place((Location) null, false, StructureRotation.NONE, Mirror.NONE, 0, 1f, r));
        assertThrows(IllegalArgumentException.class, () -> s.place(at, false, null, Mirror.NONE, 0, 1f, r));
        assertThrows(IllegalArgumentException.class, () -> s.place(at, false, StructureRotation.NONE, null, 0, 1f, r));
        assertThrows(IllegalArgumentException.class, () -> s.place(at, false, StructureRotation.NONE, Mirror.NONE, 0, 1.5f, r));
        assertThrows(IllegalArgumentException.class, () -> s.place(at, false, StructureRotation.NONE, Mirror.NONE, 0, -0.1f, r));
        assertThrows(IllegalArgumentException.class, () -> s.place(at, false, StructureRotation.NONE, Mirror.NONE, -2, 1f, r));
        assertThrows(IllegalArgumentException.class, () -> s.place(at, false, StructureRotation.NONE, Mirror.NONE, 1, 1f, r));
        assertThrows(IllegalArgumentException.class, () -> s.place(at, false, StructureRotation.NONE, Mirror.NONE, 0, 1f, null));
    }

    @Test
    void entityTransformersRunOverThePlacedEntitiesAndCanRejectThem() {
        Structure s = filled();
        int keep = fake.addWorldEntity("minecraft:cow", true);
        int drop = fake.addWorldEntity("minecraft:pig", true);
        fake.callAnswers.put("structure_place", new String[] {Integer.toString(keep), Integer.toString(drop)});
        List<String> seen = new java.util.ArrayList<>();
        org.bukkit.util.EntityTransformer et = (region, x, y, z, entity, isNew) -> {
            seen.add(entity.getType() + ":" + isNew);
            return entity.getType() != org.bukkit.entity.EntityType.PIG;
        };
        s.place(origin(), true, StructureRotation.NONE, Mirror.NONE, 0, 1f, new Random(1), List.of(), List.of(et));
        assertEquals(List.of("COW:true", "PIG:true"), seen);
        assertTrue(fake.worldEntities.containsKey(keep));
        assertFalse(fake.worldEntities.containsKey(drop), "a rejected entity is removed");
        // Without entities the transformers have nothing to see.
        seen.clear();
        s.place(origin(), false, StructureRotation.NONE, Mirror.NONE, 0, 1f, new Random(1), List.of(), List.of(et));
        assertEquals(List.of(), seen);
    }

    @Test
    void filesRoundTripAsGzippedVanillaNbt() throws Exception {
        StructureManager manager = server.getStructureManager();
        Structure s = filled();
        s.getPersistentDataContainer().set(new NamespacedKey("zzz", "tag"), PersistentDataType.STRING, "kept");
        File file = new File(dir, "out/sample.nbt");
        manager.saveStructure(file, s);
        byte[] raw = java.nio.file.Files.readAllBytes(file.toPath());
        assertEquals(0x1f, raw[0] & 0xff);
        assertEquals(0x8b, raw[1] & 0xff);
        Structure back = manager.loadStructure(file);
        assertEquals(new BlockVector(2, 1, 1), back.getSize());
        assertEquals(1, back.getEntityCount());
        assertEquals(Material.OAK_STAIRS, back.getPalettes().get(0).getBlocks().get(1).getType());
        assertEquals("kept", back.getPersistentDataContainer().get(new NamespacedKey("zzz", "tag"), PersistentDataType.STRING));
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        manager.saveStructure(out, s);
        assertEquals(2, manager.loadStructure(new ByteArrayInputStream(out.toByteArray())).getPalettes().get(0).getBlockCount());
        Map<String, Object> inside = McsStructureManager.parseNamed(raw);
        assertEquals(5023, inside.get("DataVersion"));
        assertTrue(inside.containsKey("BukkitValues"));
        assertThrows(IllegalArgumentException.class, () -> manager.loadStructure(new File(dir, "missing.nbt")));
        assertThrows(IllegalArgumentException.class, () -> manager.saveStructure(dir, s));
        assertThrows(IllegalArgumentException.class, () -> manager.saveStructure(file, null));
        assertThrows(java.io.IOException.class, () -> manager.loadStructure(new ByteArrayInputStream(new byte[] {1, 2, 3})));
    }

    @Test
    void theRegistryLoadsGeneratedFilesThenResourcesAndDeletes() throws Exception {
        File world = new File(dir, "world");
        fake.callAnswers.put("world_dir", new String[] {world.getPath()});
        StructureManager manager = server.getStructureManager();
        NamespacedKey key = new NamespacedKey("zzz", "house/small");
        File expected = new File(world, "generated/zzz/structure/house/small.nbt");
        assertEquals(expected, manager.getStructureFile(key));
        assertNull(manager.getStructure(key));
        assertTrue(manager.getStructures().isEmpty());

        fake.callAnswers.put("structure_resource", new String[] {named(sample())});
        Structure fromResource = manager.getStructure(key);
        assertNotNull(fromResource);
        assertSame(fromResource, manager.getStructures().get(key));
        assertSame(fromResource, manager.getStructure(key));
        assertThrows(UnsupportedOperationException.class, () -> manager.getStructures().clear());

        manager.saveStructure(key);
        assertTrue(expected.isFile());
        assertSame(fromResource, manager.unregisterStructure(key));
        assertNull(manager.unregisterStructure(key));
        fake.callAnswers.put("structure_resource", null);
        Structure fromFile = manager.loadStructure(key, false);
        assertNotNull(fromFile);
        assertNotSame(fromResource, fromFile);
        assertTrue(manager.getStructures().isEmpty());
        assertNull(manager.registerStructure(key, fromFile));
        assertSame(fromFile, manager.registerStructure(key, fromResource));
        manager.deleteStructure(key, false);
        assertTrue(expected.isFile());
        assertTrue(manager.getStructures().isEmpty());
        manager.deleteStructure(key);
        assertFalse(expected.exists());
        assertNull(manager.getStructure(key));
        assertThrows(IllegalArgumentException.class, () -> manager.getStructure(null));
        assertThrows(IllegalArgumentException.class, () -> manager.registerStructure(key, null));
    }

    @Test
    void copyIsIndependent() {
        StructureManager manager = server.getStructureManager();
        Structure s = filled();
        s.getPersistentDataContainer().set(new NamespacedKey("zzz", "n"), PersistentDataType.INTEGER, 3);
        Structure c = manager.copy(s);
        assertEquals(s.getPaletteCount(), c.getPaletteCount());
        assertEquals(3, c.getPersistentDataContainer().get(new NamespacedKey("zzz", "n"), PersistentDataType.INTEGER));
        c.getPersistentDataContainer().remove(new NamespacedKey("zzz", "n"));
        assertTrue(s.getPersistentDataContainer().has(new NamespacedKey("zzz", "n")));
        assertThrows(IllegalArgumentException.class, () -> manager.copy(null));
    }

    // ---- data packs ----

    private static String pack(String id, String enabled, String required, String source, String title, String desc, String min, String max,
            String compat, String features) {
        String[] min2 = min.split("\\.");
        String[] max2 = max.split("\\.");
        return String.join(String.valueOf(SEP), id, enabled, required, source, title, desc, min2[0], min2[1], max2[0], max2[1], compat, features);
    }

    @Test
    void dataPacksComeFromTheCoresPackList() {
        fake.callAnswers.put("datapacks", new String[] {
                pack("vanilla", "1", "1", "built_in", "Default", "The default data for Minecraft", "121.0", "121.0", "compatible", ""),
                pack("file/My Pack", "1", "0", "world", "My Pack", "Custom", "100.0", "121.0", "compatible", "minecraft:redstone_experiments"),
                pack("file/old", "0", "0", "world", "old", "Old", "48.0", "48.0", "old", "")});
        var manager = server.getDataPackManager();
        assertEquals(3, manager.getDataPacks().size());
        DataPack vanilla = manager.getDataPack(NamespacedKey.minecraft("vanilla"));
        assertNotNull(vanilla);
        assertEquals("Default", vanilla.getTitle());
        assertTrue(vanilla.isRequired());
        assertTrue(vanilla.isEnabled());
        assertEquals(DataPack.Source.BUILT_IN, vanilla.getSource());
        assertEquals(DataPack.Compatibility.COMPATIBLE, vanilla.getCompatibility());
        assertEquals(121, vanilla.getPackFormat());
        assertEquals(1, vanilla.getRequestedFeatures().size());
        DataPack mine = manager.getDataPack(NamespacedKey.minecraft("file/my_pack"));
        assertNotNull(mine);
        assertEquals(DataPack.Source.WORLD, mine.getSource());
        assertEquals(100, mine.getMinSupportedPackFormat());
        assertEquals(121, mine.getMaxSupportedFormat().getMajor());
        assertEquals(1, mine.getRequestedFeatures().size());
        assertTrue(mine.getMinSupportedFormat().compareTo(mine.getMaxSupportedFormat()) < 0);
        World w = server.getWorlds().get(0);
        assertEquals(2, manager.getEnabledDataPacks(w).size());
        assertEquals(List.of(NamespacedKey.minecraft("file/old")), manager.getDisabledDataPacks(w).stream().map(DataPack::getKey).toList());
        assertEquals(DataPack.Compatibility.OLD, manager.getDisabledDataPacks(w).iterator().next().getCompatibility());
        assertNull(manager.getDataPack(NamespacedKey.minecraft("nothing")));
        assertThrows(IllegalArgumentException.class, () -> manager.getDataPack(null));
        assertThrows(IllegalArgumentException.class, () -> manager.getEnabledDataPacks(null));
    }

    @Test
    void featureChecksValidateTheirArguments() {
        var manager = server.getDataPackManager();
        World w = server.getWorlds().get(0);
        assertTrue(manager.isEnabledByFeature(Material.DIAMOND, w));
        assertTrue(manager.isEnabledByFeature(EntityType.COW, w));
        assertTrue(manager.isEnabledByFeature(Material.STONE.asItemType(), w));
        assertTrue(manager.isEnabledByFeature(Material.STONE.asBlockType(), w));
        assertThrows(IllegalArgumentException.class, () -> manager.isEnabledByFeature((Material) null, w));
        assertThrows(IllegalArgumentException.class, () -> manager.isEnabledByFeature(Material.DIAMOND, null));
        assertThrows(IllegalArgumentException.class, () -> manager.isEnabledByFeature(EntityType.UNKNOWN, w));
    }

    // ---- unsafe values ----

    @Test
    void defaultAttributeModifiersFollowTheItemAndSlot() {
        fake.callAnswers.put("item_modifiers", new String[] {
                String.join(String.valueOf(SEP), "minecraft:attack_damage", "7.0", "add_value", "mainhand", "minecraft:base_attack_damage"),
                String.join(String.valueOf(SEP), "minecraft:attack_speed", "-2.4", "add_value", "mainhand", "minecraft:base_attack_speed")});
        var hand = Bukkit.getUnsafe().getDefaultAttributeModifiers(Material.DIAMOND_SWORD, EquipmentSlot.HAND);
        assertEquals(2, hand.size());
        var damage = hand.get(org.bukkit.attribute.Attribute.ATTACK_DAMAGE).iterator().next();
        assertEquals(7.0, damage.getAmount());
        assertEquals(org.bukkit.attribute.AttributeModifier.Operation.ADD_NUMBER, damage.getOperation());
        assertEquals(NamespacedKey.minecraft("base_attack_damage"), damage.getKey());
        assertTrue(Bukkit.getUnsafe().getDefaultAttributeModifiers(Material.DIAMOND_SWORD, EquipmentSlot.FEET).isEmpty());
        assertTrue(Bukkit.getUnsafe().getDefaultAttributeModifiers(Material.WATER, EquipmentSlot.HAND).isEmpty());
        assertThrows(IllegalArgumentException.class, () -> Bukkit.getUnsafe().getDefaultAttributeModifiers(null, EquipmentSlot.HAND));
    }

    @Test
    void potionDataComesFromTheCore() {
        fake.callAnswers.put("potion_data", new String[] {"1,1,0", "speed,3600,0"});
        var data = Bukkit.getUnsafe().getInternalPotionData(NamespacedKey.minecraft("swiftness"));
        assertTrue(data.isUpgradeable());
        assertTrue(data.isExtendable());
        assertFalse(data.isInstant());
        assertEquals(2, data.getMaxLevel());
        assertEquals(org.bukkit.potion.PotionEffectType.SPEED, data.getEffectType());
        assertEquals(3600, data.getPotionEffects().get(0).getDuration());
        fake.callAnswers.put("potion_data", null);
        assertThrows(IllegalArgumentException.class, () -> Bukkit.getUnsafe().getInternalPotionData(NamespacedKey.minecraft("nope")));
    }

    @Test
    void pluginAdvancementsAreLoadedAndRemoved() {
        NamespacedKey key = new NamespacedKey("zzz", "plugin/first");
        String json = "{\"criteria\":{\"x\":{\"trigger\":\"minecraft:impossible\"}}}";
        assertNull(server.getAdvancement(key));
        var loaded = Bukkit.getUnsafe().loadAdvancement(key, json);
        assertNotNull(loaded);
        assertEquals(key, loaded.getKey());
        assertTrue(fake.extCalls.contains("adv_load zzz:plugin/first " + json));
        assertNotNull(server.getAdvancement(key));
        assertThrows(IllegalArgumentException.class, () -> Bukkit.getUnsafe().loadAdvancement(key, json));
        assertTrue(Bukkit.getUnsafe().removeAdvancement(key));
        assertFalse(Bukkit.getUnsafe().removeAdvancement(key));
        assertNull(server.getAdvancement(key));
    }

    @Test
    void modifyItemStackAppliesTheComponentsTheCoreReturns() {
        ItemStack stack = new ItemStack(Material.DIAMOND_SWORD);
        ItemStack renamed = new ItemStack(Material.DIAMOND_SWORD);
        var meta = renamed.getItemMeta();
        meta.setDisplayName("Named");
        renamed.setItemMeta(meta);
        fake.stackAnswers.put("item_modify", new CoreBackend.StackAnswer(List.of(Items.toDto(renamed)), new String[0]));
        ItemStack result = Bukkit.getUnsafe().modifyItemStack(stack, "[custom_name='Named']");
        assertSame(stack, result);
        assertEquals("Named", stack.getItemMeta().getDisplayName());
        assertTrue(fake.extCalls.contains("item_modify [custom_name='Named'] stacks=1"), fake.extCalls.toString());
        fake.stackAnswers.clear();
        ItemStack other = new ItemStack(Material.STONE);
        assertSame(other, Bukkit.getUnsafe().modifyItemStack(other, "[bogus]"));
        assertFalse(other.hasItemMeta() && other.getItemMeta().hasDisplayName());
        assertThrows(IllegalArgumentException.class, () -> Bukkit.getUnsafe().modifyItemStack(null, ""));
        assertEquals("x", Bukkit.getUnsafe().get(Material.class, "x"));
    }

    @Test
    void aStructureBlockStateWritesItsSettingsBackToTheCore() {
        fake.setBlock(3, 64, 0, BlockIds.defaultState(Material.STRUCTURE_BLOCK));
        var state = (org.bukkit.block.Structure) server.getWorlds().get(0).getBlockAt(3, 64, 0).getState();
        assertEquals("", state.getStructureName());
        assertEquals(new BlockVector(0, 1, 0), state.getRelativePosition());
        assertEquals(org.bukkit.block.structure.UsageMode.LOAD, state.getUsageMode());
        state.setStructureName("mine:house");
        state.setAuthor("bob");
        state.setRelativePosition(new BlockVector(2, 3, -4));
        state.setStructureSize(new BlockVector(5, 6, 7));
        state.setRotation(StructureRotation.CLOCKWISE_180);
        state.setMirror(Mirror.LEFT_RIGHT);
        state.setUsageMode(org.bukkit.block.structure.UsageMode.SAVE);
        state.setIgnoreEntities(false);
        state.setShowAir(true);
        state.setIntegrity(0.5f);
        state.setSeed(77L);
        state.setMetadata("chest");
        assertThrows(IllegalArgumentException.class, () -> state.setIntegrity(2f));
        assertThrows(IllegalArgumentException.class, () -> state.setStructureSize(new BlockVector(49, 1, 1)));
        // Nothing is written before update().
        assertEquals("", fake.structBlocks.get("3,64,0")[0]);
        assertTrue(state.update());
        String[] core = fake.structBlocks.get("3,64,0");
        assertEquals(List.of("mine:house", "bob", "chest", "2", "3", "-4", "5", "6", "7", "2", "1", "0", "0", "1", "1", "0.5", "77", "0"), List.of(core));
        // A new snapshot reads it back from the core.
        var again = (org.bukkit.block.Structure) server.getWorlds().get(0).getBlockAt(3, 64, 0).getState();
        assertEquals("mine:house", again.getStructureName());
        assertEquals(new BlockVector(5, 6, 7), again.getStructureSize());
        assertEquals(StructureRotation.CLOCKWISE_180, again.getRotation());
        assertEquals(org.bukkit.block.structure.UsageMode.SAVE, again.getUsageMode());
        assertEquals(77L, again.getSeed());
    }
}
