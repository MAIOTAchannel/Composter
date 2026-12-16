package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Random;
import java.util.concurrent.CompletableFuture;
import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.block.Chest;
import org.bukkit.block.structure.Mirror;
import org.bukkit.block.structure.StructureRotation;
import org.bukkit.event.world.AsyncStructureGenerateEvent;
import org.bukkit.util.BlockVector;
import org.junit.jupiter.api.Test;

class GenerationTemplateTest extends Env {
    @Test
    void blockDataTransformsAndCopiesOnlyCompatibleProperties() {
        var stair = Bukkit.createBlockData("minecraft:oak_stairs[facing=north,shape=outer_left,half=top,waterlogged=true]");
        stair.mirror(Mirror.LEFT_RIGHT);
        stair.rotate(StructureRotation.CLOCKWISE_90);
        assertEquals("minecraft:oak_stairs[facing=west,half=top,shape=outer_right,waterlogged=true]", stair.getAsString());
        var target = Bukkit.createBlockData("minecraft:spruce_stairs");
        stair.copyTo(target);
        assertEquals(stair.getAsString().replace("oak_", "spruce_"), target.getAsString());
        var rail = Bukkit.createBlockData("minecraft:rail[shape=ascending_north]");
        stair.copyTo(rail);
        rail.rotate(StructureRotation.COUNTERCLOCKWISE_90);
        assertTrue(rail.getAsString().contains("shape=ascending_west"));
        var fence = Bukkit.createBlockData("minecraft:oak_fence[north=true]");
        fence.rotate(StructureRotation.CLOCKWISE_90);
        assertEquals("minecraft:oak_fence[east=true]", fence.getAsString(true));
        var sign = Bukkit.createBlockData("minecraft:oak_sign[rotation=3]");
        sign.mirror(Mirror.FRONT_BACK);
        assertTrue(sign.getAsString().contains("rotation=13"));
        var state = stair.createBlockState();
        stair.rotate(StructureRotation.CLOCKWISE_180);
        assertFalse(state.isPlaced());
        assertTrue(state.getBlockData().getAsString().contains("facing=west"));
        assertThrows(IllegalStateException.class, state::getWorld);
        var chest = assertInstanceOf(Chest.class, Material.CHEST.createBlockData().createBlockState());
        assertFalse(chest.isPlaced());
        assertEquals(27, chest.getSnapshotInventory().getSize());
    }

    private static McsStructureManager.McsStructure template(boolean nbt) {
        Map<String, Object> second = new LinkedHashMap<>();
        second.put("pos", List.of(1, 0, 0));
        second.put("state", 1);
        if (nbt) second.put("nbt", Map.of("id", "minecraft:chest"));
        return new McsStructureManager.McsStructure(new LinkedHashMap<>(Map.of(
                "size", List.of(2, 1, 1),
                "palette", List.of(Map.of("id", "minecraft:stone"),
                        Map.of("id", "minecraft:oak_stairs", "properties", Map.of("facing", "east"))),
                "blocks", List.of(Map.of("pos", List.of(0, 0, 0), "state", 0), second))), false);
    }

    @Test
    void boundedNestedPlacementTransformsCoordinatesAndStateWithoutLiveWorldAccess() {
        var template = template(false);
        int[] terrain = new int[16 * 256];
        int origin = 4 * 256 + 5 * 16 + 2;
        terrain[origin - 16] = BlockIds.defaultState(Material.WATER);
        var originPos = new BlockVector(2, 68, 5);
        listen(AsyncStructureGenerateEvent.class, event -> event.setBlockTransformer(
                NamespacedKey.minecraft("template"), (region, x, y, z, current, state) -> {
                    template.place(region, originPos, false, StructureRotation.CLOCKWISE_90, Mirror.FRONT_BACK,
                            -1, 1, new Random(7), List.of((r, wx, wy, wz, placed, snapshot) -> {
                                if (placed.getType() == Material.STONE) {
                                    assertEquals(Material.AIR, snapshot.getWorld().getType());
                                    placed.setType(Material.DIAMOND_BLOCK);
                                    assertEquals(Material.STONE, snapshot.getOriginal().getType());
                                } else {
                                    assertEquals(Material.WATER, snapshot.getWorld().getType());
                                }
                                return placed;
                            }), List.of());
                    return current;
                }));
        int[] row = {0, 66, 0, 0, BlockIds.defaultState(Material.STONE)};
        assertTrue(CompletableFuture.supplyAsync(() -> Bridge.onStructureGenerate(0, "village_plains", 0, 0,
                new int[]{0, 64, 0, 15, 79, 15}, false, row, new String[0], new int[0], 64, terrain)).join() > 0);
        assertEquals(BlockIds.defaultState(Material.DIAMOND_BLOCK), terrain[origin]);
        var rotated = McsBlockData.ofState(terrain[origin - 16]);
        assertEquals(Material.OAK_STAIRS, rotated.getMaterial());
        assertTrue(rotated.getAsString().contains("facing=north"));
        assertTrue(rotated.getAsString().contains("waterlogged=true"));
        assertTrue(fake.extCalls.stream().noneMatch(s -> s.startsWith("structure_place ")));
    }

    @Test
    void nestedBarrelRetainsItemsAndCommitsOnlyExplicitSnapshotUpdates() {
        var tags = Map.of("id", "minecraft:barrel", "CustomName", "Library",
                "Items", List.of(Map.of("id", "minecraft:book", "Slot", (byte) 4, "count", 3)));
        var template = new McsStructureManager.McsStructure(new LinkedHashMap<>(Map.of(
                "size", List.of(1, 1, 1),
                "palette", List.of(Map.of("id", "minecraft:barrel")),
                "blocks", List.of(Map.of("pos", List.of(0, 0, 0), "state", 0, "nbt", tags)))), false);
        var key = NamespacedKey.minecraft("test");
        var type = org.bukkit.persistence.PersistentDataType.STRING;
        var saved = new java.util.concurrent.atomic.AtomicReference<org.bukkit.block.Barrel>();
        var tiles = new String[2];
        int[] terrain = new int[16 * 256];
        listen(AsyncStructureGenerateEvent.class, event -> event.setBlockTransformer(
                NamespacedKey.minecraft("template"), (region, x, y, z, current, state) -> {
                    template.place(region, new BlockVector(-15, 67, 34), false, StructureRotation.NONE,
                            Mirror.NONE, 0, 1, new Random(5), List.of((r, tx, ty, tz, proposed, source) -> {
                                var container = assertInstanceOf(org.bukkit.block.Barrel.class, proposed);
                                container.setCustomName("First");
                                assertEquals("Library", ((org.bukkit.block.Barrel) source.getOriginal()).getCustomName());
                                return container;
                            }), List.of());
                    var barrel = assertInstanceOf(org.bukkit.block.Barrel.class, region.getTileEntities().getFirst());
                    saved.set(barrel);
                    assertEquals("First", barrel.getCustomName());
                    barrel.setCustomName("Books");
                    barrel.getPersistentDataContainer().set(key, type, "shelf");
                    barrel.setSeed(92);
                    assertEquals("First", ((org.bukkit.block.Barrel) region.getBlockState(-15, 67, 34)).getCustomName());
                    assertTrue(barrel.update());
                    var changed = (org.bukkit.block.Barrel) region.getBlockState(-15, 67, 34);
                    assertEquals("Books", changed.getCustomName());
                    assertEquals("shelf", changed.getPersistentDataContainer().get(key, type));
                    assertEquals(92, changed.getSeed());
                    template.place(region, new BlockVector(-14, 67, 34), false, StructureRotation.NONE,
                            Mirror.NONE, 0, 1, new Random(5));
                    var stale = region.getBlockState(-14, 67, 34);
                    region.setType(-14, 67, 34, Material.STONE);
                    assertFalse(stale.update(true));
                    assertEquals(1, region.getTileEntities().size());
                    return current;
                }));
        int[] row = {-16, 66, 32, 0, BlockIds.defaultState(Material.STONE)};
        assertTrue(CompletableFuture.supplyAsync(() -> Bridge.onStructureGenerate(0, "village_plains", -1, 2,
                new int[]{-16, 64, 32, -1, 79, 47}, false, row, new String[0], new int[0], 64, terrain, tiles)).join() > 0);
        assertThrows(IllegalStateException.class, () -> saved.get().update());
        var delta = Nbt.read(Nbt.fromHex(tiles[1]));
        assertEquals(1, delta.size());
        var nbt = (Map<?, ?>) delta.get(Integer.toString(3 * 256 + 33));
        assertEquals(tags.get("Items"), nbt.get("Items"));
        assertEquals("Books", nbt.get("CustomName"));
        assertEquals(-15, nbt.get("x"));
        assertEquals(67, nbt.get("y"));
        assertEquals(34, nbt.get("z"));
        assertEquals(92L, nbt.get("LootTableSeed"));
        assertEquals("shelf", ((Map<?, ?>) nbt.get("PublicBukkitValues")).get(key.toString()));
        assertTrue(fake.extCalls.stream().noneMatch(s -> s.startsWith("structure_place ")));
    }

    private static McsStructureManager.McsStructure pasture(Map<String, Object> fields, double x, int anchor) {
        return new McsStructureManager.McsStructure(new LinkedHashMap<>(Map.of(
                "size", List.of(2, 1, 1), "palette", List.of(Map.of("id", "minecraft:stone")),
                "blocks", List.of(Map.of("pos", List.of(0, 0, 0), "state", 0)),
                "entities", List.of(Map.of("pos", List.of(x, 0.0, 0.75),
                        "blockPos", List.of(anchor, 0, 0), "nbt", fields)))), false);
    }

    @Test
    void regionSpawnsAreScopedFilteredAndExported() {
        var column = new StructureRegion(server.world(), -1, 2, 64, new int[256 * 16]);
        var view = column.view();
        var at = new org.bukkit.Location(server.world(), -1.25, 67, 34, 30, -5);
        org.bukkit.entity.Cow cow;
        try (column) {
            cow = view.spawn(at, org.bukkit.entity.Cow.class, false, c -> {
                assertTrue(view.getEntities().isEmpty());
                c.setCustomName("Milky");
            });
            var pig = view.spawnEntity(at, org.bukkit.entity.EntityType.PIG, false);
            assertEquals(List.of(cow, pig), view.getLivingEntities());
            assertEquals(List.of(cow), List.copyOf(view.getEntitiesByClass(org.bukkit.entity.Cow.class)));
            assertEquals(List.of(cow, pig), List.copyOf(view.getEntitiesByClasses(
                    org.bukkit.entity.Animals.class, org.bukkit.entity.Cow.class)));
            view.getEntities().clear();
            view.getEntities().getFirst().setSilent(true);
            assertThrows(IllegalArgumentException.class, () -> view.spawnEntity(at.clone().add(2, 0, 0),
                    org.bukkit.entity.EntityType.PIG, false));
            assertThrows(IllegalArgumentException.class, () -> view.spawnEntity(at, org.bukkit.entity.EntityType.ZOMBIE, false));
            assertThrows(IllegalStateException.class, () -> view.spawn(at, org.bukkit.entity.Chicken.class, false,
                    bird -> { throw new IllegalStateException("cancel"); }));
            String[] output = new String[3];
            assertTrue(column.additions().export(output));
            var rows = (List<?>) Nbt.read(Nbt.fromHex(output[2])).get("mobs");
            assertEquals(2, rows.size());
            var row = (Map<?, ?>) rows.getFirst();
            assertEquals("minecraft:cow", row.get("id"));
            assertEquals("Milky", row.get("CustomName"));
            assertEquals((byte) 1, row.get("Silent"));
            assertEquals(List.of(-1.25, 67.0, 34.0), row.get("Pos"));
            assertEquals(List.of(30f, -5f), row.get("Rotation"));
        }
        assertThrows(IllegalStateException.class, cow::getType);
        assertThrows(IllegalStateException.class, view::getEntities);
    }

    @Test
    void regionAddedAnimalsReadAndExportAgeChanges() {
        try (var column = new StructureRegion(server.world(), 0, 0, 64, new int[256])) {
            var view = column.view();
            var at = new org.bukkit.Location(null, 1, 64, 1);
            var cow = view.spawn(at, org.bukkit.entity.Cow.class, false, c -> {
                assertEquals(0, c.getAge());
                assertTrue(c.isAdult());
                assertTrue(c.canBreed());
                c.setBaby();
                assertEquals(-24000, c.getAge());
                assertFalse(c.isAdult());
                c.setAge(-42);
                c.setBaby();
                c.setBreed(false);
                assertEquals(-42, c.getAge());
                assertFalse(c.canBreed());
                c.setAdult();
                assertTrue(c.canBreed());
                c.setAge(-24);
                c.setBreed(true);
                assertTrue(c.isAdult());
                assertTrue(c.canBreed());
            });
            var pig = assertInstanceOf(org.bukkit.entity.Pig.class,
                    view.spawnEntity(at, org.bukkit.entity.EntityType.PIG, false));
            pig.setBreed(false);
            assertFalse(pig.canBreed());
            assertTrue(pig.isAdult());
            pig.setAdult();
            assertEquals(6000, pig.getAge());
            assertThrows(IllegalArgumentException.class, () -> pig.setAge(6001));
            assertThrows(IllegalArgumentException.class, () -> pig.setAge(-24001));
            assertEquals(6000, pig.getAge());
            cow.setBaby();

            String[] output = new String[3];
            assertTrue(column.additions().export(output));
            var rows = (List<?>) Nbt.read(Nbt.fromHex(output[2])).get("mobs");
            assertEquals(-24000, ((Map<?, ?>) rows.get(0)).get("Age"));
            assertEquals(6000, ((Map<?, ?>) rows.get(1)).get("Age"));
        }
    }

    @Test
    void existingCandidateDoesNotSendUnsupportedAgeDelta() {
        Map<String, Object> fields = Map.of("id", "minecraft:sheep", "Age", -42);
        var original = McsStructureManager.TemplateEntity.of(Map.of("pos", List.of(0, 64, 0), "nbt", fields));
        try (var candidate = new StructureEntity(original, fields)) {
            var sheep = assertInstanceOf(org.bukkit.entity.Sheep.class, candidate.view());
            assertThrows(AbstractMethodError.class, sheep::setAdult);
            sheep.setSilent(true);
            assertEquals(Map.of("Silent", (byte) 1), Nbt.read(Nbt.fromHex(candidate.changes())));
        }
    }

    @Test
    void regionSpawnLimitIncludesNestedCallbacks() {
        try (var column = new StructureRegion(server.world(), 0, 0, 64, new int[256])) {
            var view = column.view();
            var at = new org.bukkit.Location(null, 1, 64, 1);
            var pig = org.bukkit.entity.EntityType.PIG;
            for (int i = 0; i < 63; i++) view.spawnEntity(at, pig, false);
            var rejected = new java.util.concurrent.atomic.AtomicReference<org.bukkit.entity.Chicken>();
            assertThrows(IllegalArgumentException.class, () -> view.spawn(at, org.bukkit.entity.Chicken.class,
                    false, chicken -> {
                        rejected.set(chicken);
                        view.spawnEntity(at, pig, false);
                    }));
            assertThrows(IllegalStateException.class, () -> rejected.get().getType());
            assertEquals(64, view.getEntitiesByClass(org.bukkit.entity.Pig.class).size());
            assertTrue(view.getEntitiesByClass(org.bukkit.entity.Chicken.class).isEmpty());
            assertThrows(IllegalArgumentException.class, () -> view.spawnEntity(at, pig, false));
        }
    }

    @Test
    void nestedMobsTransformAnchorsAndVetoBeforeExport() {
        var mob = pasture(Map.of("id", "minecraft:chicken", "UUID", new int[]{1, 2, 3, 4},
                "variant", "warm", "Age", -100, "Rotation", List.of(30f, -4f)), 1.25, 1);
        try (var column = new StructureRegion(server.world(), -1, 2, 64, new int[256 * 16])) {
            var view = column.view();
            var origin = new BlockVector(-4, 68, 37);
            var saved = new java.util.concurrent.atomic.AtomicReference<org.bukkit.entity.Chicken>();
            mob.place(view, origin, true, StructureRotation.CLOCKWISE_90, Mirror.FRONT_BACK, 0, 1, new Random(19),
                    List.of(), List.of((r, x, y, z, candidate, keep) -> {
                        var bird = assertInstanceOf(org.bukkit.entity.Chicken.class, candidate);
                        saved.set(bird);
                        assertEquals(-4, x);
                        assertEquals(68, y);
                        assertEquals(36, z);
                        assertEquals(-3.75, bird.getLocation().getX());
                        assertEquals(36.75, bird.getLocation().getZ());
                        assertEquals(60f, bird.getLocation().getYaw());
                        assertEquals(-4f, bird.getLocation().getPitch());
                        assertEquals("warm", bird.getVariant().getKey().getKey());
                        assertEquals(-100, bird.getAge());
                        bird.setAge(-200);
                        bird.setVariant(org.bukkit.entity.Chicken.Variant.COLD);
                        bird.setGravity(false);
                        bird.setCustomName("Hatchling");
                        assertEquals(Material.STONE, r.getType(-4, 68, 37));
                        return keep;
                    }));
            assertThrows(IllegalStateException.class, () -> saved.get().getType());
            mob.place(view, origin, false, StructureRotation.NONE, Mirror.NONE, 0, 1, new Random(3),
                    List.of(), List.of((r, x, y, z, candidate, keep) -> fail("excluded entity")));
            mob.place(view, origin, true, StructureRotation.NONE, Mirror.NONE, 0, 1, new Random(3),
                    List.of(), List.of((r, x, y, z, candidate, keep) -> false));
            String[] output = new String[3];
            assertTrue(column.additions().export(output));
            var rows = (List<?>) Nbt.read(Nbt.fromHex(output[2])).get("mobs");
            assertEquals(1, rows.size());
            var row = (Map<?, ?>) rows.getFirst();
            assertFalse(row.containsKey("UUID"));
            assertEquals("minecraft:cold", row.get("variant"));
            assertEquals(-200, row.get("Age"));
            assertEquals((byte) 1, row.get("NoGravity"));
            assertEquals("Hatchling", row.get("CustomName"));
            assertEquals(1, view.getEntities().size());
            assertEquals("Hatchling", view.getEntities().getFirst().getCustomName());
        }
    }

    @Test
    void invalidNestedEntitiesFailBeforeTemplateBlocksAreWritten() {
        int[] terrain = new int[256 * 16];
        try (var column = new StructureRegion(server.world(), 0, 0, 64, terrain)) {
            var view = column.view();
            var target = new BlockVector(15, 68, 0);
            for (var template : List.of(
                    pasture(Map.of("id", "minecraft:cow"), 1.0, 0),
                    pasture(Map.of("id", "minecraft:cow"), 0.0, 1),
                    pasture(Map.of("id", "minecraft:cow"), Double.NaN, 0),
                    pasture(Map.of("id", "minecraft:pig", "variant", "unknown"), 0.25, 0),
                    pasture(Map.of("id", "minecraft:cow", "Health", 200f), 0.25, 0))) {
                assertThrows(IllegalArgumentException.class, () -> template.place(view, target, true,
                        StructureRotation.NONE, Mirror.NONE, 0, 1, new Random(2)));
            }
            for (var template : List.of(
                    pasture(Map.of("id", "minecraft:player"), 0.25, 0),
                    pasture(Map.of("id", "minecraft:cow", "Passengers", List.of()), 0.25, 0))) {
                assertThrows(UnsupportedOperationException.class, () -> template.place(view, target, true,
                        StructureRotation.NONE, Mirror.NONE, 0, 1, new Random(2)));
            }
            assertArrayEquals(new int[terrain.length], terrain);
            assertFalse(column.additions().export(new String[3]));
        }
    }

    @Test
    void invalidDestinationsAndTileNbtAreRejectedBeforeTheFirstWrite() {
        int[] terrain = new int[16 * 256];
        try (var column = new StructureRegion(server.world(), 0, 0, 64, terrain)) {
            var region = column.view();
            assertThrows(IllegalArgumentException.class, () -> template(false).place(region,
                    new BlockVector(15, 69, 0), false, StructureRotation.NONE, Mirror.NONE, 0, 1, new Random(5)));
            assertThrows(UnsupportedOperationException.class, () -> template(true).place(region,
                    new BlockVector(0, 69, 0), false, StructureRotation.NONE, Mirror.NONE, 0, 1, new Random(5)));
            template(false).place(region, new BlockVector(0, 69, 0), false, StructureRotation.NONE,
                    Mirror.NONE, 0, 0, new Random(2));
            assertArrayEquals(new int[terrain.length], terrain);
        }
    }
}
