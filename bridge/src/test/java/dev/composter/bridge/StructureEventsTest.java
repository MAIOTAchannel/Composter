package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicBoolean;
import org.bukkit.HeightMap;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.generator.LimitedRegion;
import org.bukkit.NamespacedKey;
import org.bukkit.event.world.AsyncStructureGenerateEvent;
import org.bukkit.event.world.AsyncStructureSpawnEvent;
import org.bukkit.generator.structure.Structure;
import org.bukkit.util.BoundingBox;
import org.junit.jupiter.api.Test;

class StructureEventsTest extends Env {
    @Test
    void detachedBlockFactsFollowStateChangesWithoutWorldAccess() {
        var lamp = (org.bukkit.block.data.Lightable) McsBlockData.ofMaterial(Material.REDSTONE_LAMP);
        assertEquals(0, lamp.getLightEmission());
        lamp.setLit(true);
        assertEquals(15, lamp.getLightEmission());
        assertTrue(McsBlockData.ofMaterial(Material.STONE).requiresCorrectToolForDrops());
        assertFalse(McsBlockData.ofMaterial(Material.DIRT).requiresCorrectToolForDrops());
        assertEquals(org.bukkit.block.PistonMoveReaction.BLOCK,
                McsBlockData.ofMaterial(Material.OBSIDIAN).getPistonMoveReaction());
        assertEquals(org.bukkit.block.PistonMoveReaction.BREAK,
                McsBlockData.ofMaterial(Material.TORCH).getPistonMoveReaction());
        assertEquals(org.bukkit.block.PistonMoveReaction.PUSH_ONLY,
                McsBlockData.ofMaterial(Material.BLUE_GLAZED_TERRACOTTA).getPistonMoveReaction());
    }

    @Test
    @SuppressWarnings("deprecation")
    void detachedLockKeysAreCopiedAndCannotOverwriteAReplacement() {
        int[] terrain = new int[256];
        terrain[0] = BlockIds.defaultState(Material.BARREL);
        var input = Nbt.toHex(Nbt.write(java.util.Map.of("0", java.util.Map.of("id", "minecraft:barrel"))));
        var snapshot = new StructureRegion(server.world(0), 0, 0, 0, terrain, input, null, null);
        var view = snapshot.view();
        fake.extCalls.clear();
        try (snapshot) {
            var barrel = (org.bukkit.block.Barrel) view.getBlockState(0, 0, 0);
            var stale = (org.bukkit.block.Barrel) view.getBlockState(0, 0, 0);
            assertFalse(barrel.isLocked());
            barrel.setLock("Key");
            assertTrue(barrel.isLocked());
            assertEquals("Key", barrel.getLock());
            assertFalse(stale.isLocked());
            assertThrows(IllegalArgumentException.class,
                    () -> barrel.setLockItem(new org.bukkit.inventory.ItemStack(Material.AIR)));
            assertEquals("Key", barrel.getLock());
            assertTrue(barrel.update());
            stale.setLock("Wrong");
            assertFalse(stale.update(true));
            var saved = (org.bukkit.block.Barrel) view.getBlockState(0, 0, 0);
            assertEquals("Key", saved.getLock());
            saved.setLockItem(null);
            assertFalse(saved.isLocked());
            assertEquals("", saved.getLock());
            assertTrue(saved.update());
            assertFalse(((org.bukkit.block.Barrel) view.getBlockState(0, 0, 0)).isLocked());
            assertTrue(fake.extCalls.isEmpty(), fake.extCalls.toString());
        }
    }

    @Test
    void pendingLootStaysDetachedAndCannotShadowOrResurrectItems() {
        int[] terrain = new int[256];
        terrain[0] = BlockIds.defaultState(Material.BARREL);
        var input = Nbt.toHex(Nbt.write(java.util.Map.of("0", java.util.Map.of(
                "id", "minecraft:barrel", "LootTable", "minecraft:chests/simple_dungeon", "LootTableSeed", 37L))));
        var snapshot = new StructureRegion(server.world(0), 0, 0, 0, terrain, input, null, null);
        fake.extCalls.clear();
        try (snapshot) {
            var barrel = (org.bukkit.block.Barrel) snapshot.view().getBlockState(0, 0, 0);
            var table = barrel.getLootTable();
            assertEquals(NamespacedKey.minecraft("chests/simple_dungeon"), table.getKey());
            assertEquals(37L, barrel.getSeed());
            assertThrows(IllegalStateException.class, () -> table.populateLoot(new java.util.Random(), null));
            assertThrows(IllegalStateException.class, barrel::getSnapshotInventory);
            barrel.setLootTable(null);
            assertNull(barrel.getLootTable());
            var inventory = barrel.getSnapshotInventory();
            inventory.setItem(4, new org.bukkit.inventory.ItemStack(Material.STONE));
            assertThrows(IllegalStateException.class, () -> barrel.setLootTable(table));
            assertNull(barrel.getLootTable());
            inventory.clear();
            barrel.setLootTable(table);
            assertThrows(IllegalStateException.class, () -> inventory.setItem(4, null));
            barrel.setSeed(42);
            assertTrue(barrel.update());
            var saved = (org.bukkit.block.Barrel) snapshot.view().getBlockState(0, 0, 0);
            assertEquals(42, saved.getSeed());
            assertEquals(table.getKey(), saved.getLootTable().getKey());
            assertThrows(IllegalStateException.class, saved::getInventory);
            assertTrue(fake.extCalls.isEmpty(), fake.extCalls.toString());
        }
    }

    @Test
    void regionBiomesAreBoundedDetachedQuarts() {
        int[] cells = new int[384 * 4];
        String[] names = {"minecraft:plains", "minecraft:desert"};
        var desert = org.bukkit.block.Biome.DESERT;
        var plains = org.bukkit.block.Biome.PLAINS;
        var snapshot = new StructureRegion(server.world(0), -1, 2, -64, new int[256 * 384], null, cells, names);
        var view = snapshot.view();
        try (snapshot) {
            Location top = new Location(server.world(0), -0.5, 319.9, 47.5);
            assertEquals(plains, view.getBiome(top));
            view.setBiome(top, desert);
            assertTrue(snapshot.edited());
            assertEquals(1, cells[cells.length - 1]);
            assertEquals(desert, view.getBiome(-4, 316, 44));
            assertEquals(plains, view.getBiome(-5, 316, 44));
            assertEquals(plains, view.getBiome(-4, 315, 44));
            assertEquals(plains, view.getBiome(-4, 316, 43));
            view.setBiome(-16, -64, 32, desert);
            assertEquals(1, cells[0]);
            assertEquals(desert, view.getBiome(new Location(server.world(0), -12.1, -60.5, 35.9)));
            assertThrows(IllegalArgumentException.class, () -> view.setBiome(0, 319, 47, desert));
            assertThrows(IllegalArgumentException.class, () -> view.getBiome(-1, -65, 47));
            assertThrows(IllegalArgumentException.class, () -> view.setBiome(-1, 320, 47, desert));
            assertThrows(IllegalArgumentException.class, () -> view.setBiome(-1, 319, 47, org.bukkit.block.Biome.FOREST));
            assertThrows(IllegalArgumentException.class, () -> view.setBiome(-1, 319, 47, org.bukkit.block.Biome.CUSTOM));
            assertThrows(IllegalArgumentException.class, () -> view.setBiome(new Location(server.world(1), -1, 319, 47), plains));
            cells[1] = 65535;
            assertThrows(IllegalStateException.class, () -> view.getBiome(-12, -64, 32));
            CompletableFuture.runAsync(() -> assertThrows(IllegalStateException.class,
                    () -> view.setBiome(top, plains))).join();
            assertEquals(desert, view.getBiome(top));
        }
        assertThrows(IllegalStateException.class, () -> view.getBiome(-1, 319, 47));
        assertThrows(IllegalStateException.class, () -> view.setBiome(-1, 319, 47, plains));
    }

    @Test
    void regionHeightmapsFollowEditsAndDistinguishFluidsLeavesAndAir() {
        try (var snapshot = new StructureRegion(server.world(0), -1, 2, -64, new int[256 * 384])) {
            var region = snapshot.view();
            assertThrows(UnsupportedOperationException.class, () -> region.getBiome(-1, 0, 32));
            assertThrows(UnsupportedOperationException.class, () -> region.setBiome(-1, 0, 32, org.bukkit.block.Biome.PLAINS));
            Location at = new Location(server.world(0), -0.5, 29, 32.1);
            assertEquals(-65, region.getHighestBlockYAt(at));
            region.setType(-1, -64, 32, Material.STONE);
            region.setType(-1, 10, 32, Material.WATER);
            region.setType(-1, 11, 32, Material.OAK_LEAVES);
            region.setType(-1, 12, 32, Material.COBWEB);
            region.setType(-1, 13, 32, Material.CAVE_AIR);
            assertEquals(12, region.getHighestBlockYAt(at, HeightMap.WORLD_SURFACE_WG));
            assertEquals(12, region.getHighestBlockYAt(-1, 32, HeightMap.WORLD_SURFACE));
            assertEquals(11, region.getHighestBlockYAt(at));
            assertEquals(11, region.getHighestBlockYAt(-1, 32, HeightMap.OCEAN_FLOOR));
            assertEquals(10, region.getHighestBlockYAt(at, HeightMap.MOTION_BLOCKING_NO_LEAVES));
            region.setType(-1, 11, 32, Material.AIR);
            assertEquals(-64, region.getHighestBlockYAt(at, HeightMap.OCEAN_FLOOR_WG));
            assertEquals(10, region.getHighestBlockYAt(-1, 32));
            assertThrows(IllegalArgumentException.class, () -> region.getHighestBlockYAt(0, 32));
            assertThrows(IllegalArgumentException.class, () ->
                    region.getHighestBlockYAt(new Location(server.world(1), -1, 0, 32)));
        }
    }

    @Test
    void regionChangesStayInsideTheChunkAndFollowPlacementOrder() {
        int stone = BlockIds.defaultState(Material.STONE), dirt = BlockIds.defaultState(Material.DIRT);
        int[] box = {-16, -64, 32, -1, 319, 47};
        int[] io = {-16, -64, 32, dirt, stone, -15, -64, 32, dirt, stone};
        int[] terrain = new int[384 * 256];
        terrain[0] = terrain[1] = dirt;
        var saved = new java.util.concurrent.atomic.AtomicReference<LimitedRegion>();
        listen(AsyncStructureGenerateEvent.class, event -> event.setBlockTransformer(
                NamespacedKey.minecraft("edit"), (region, x, y, z, current, state) -> {
                    saved.set(region);
                    assertEquals(0, region.getBuffer());
                    assertTrue(region.isInRegion(-16, -64, 32));
                    Location edge = new Location(event.getWorld(), -0.2, 319.5, 47.7);
                    assertTrue(region.isInRegion(edge));
                    assertFalse(region.isInRegion(-17, y, z));
                    assertFalse(region.isInRegion(0, y, z));
                    assertFalse(region.isInRegion(x, -65, z));
                    assertFalse(region.isInRegion(x, 320, z));
                    assertFalse(region.isInRegion(x, y, 48));
                    assertFalse(region.isInRegion(x, y, 31));
                    assertThrows(IllegalArgumentException.class, () -> region.setType(0, y, z, Material.GOLD_BLOCK));
                    assertThrows(IllegalArgumentException.class, () -> region.getBlockState(x, -65, z));
                    Location other = new Location(server.world(1), x, y, z);
                    assertFalse(region.isInRegion(other));
                    assertThrows(IllegalArgumentException.class, () -> region.setType(other, Material.DIRT));
                    if (x == -16) {
                        CompletableFuture.runAsync(() -> assertThrows(IllegalStateException.class,
                                () -> region.getType(x, y, z))).join();
                        region.setType(edge, Material.DIAMOND_BLOCK);
                        assertEquals(Material.DIAMOND_BLOCK, region.getType(-1, 319, 47));
                        region.setBlockData(-1, 319, 47, Material.EMERALD_BLOCK.createBlockData());
                        var detached = region.getBlockState(edge);
                        detached.setType(Material.AIR);
                        assertEquals(Material.EMERALD_BLOCK, region.getBlockData(edge).getMaterial());
                        region.setType(-15, y, z, Material.COBBLESTONE);
                        current.setType(Material.GOLD_BLOCK);
                    } else {
                        assertEquals(Material.GOLD_BLOCK, region.getType(-16, y, z));
                        region.setBlockData(new Location(event.getWorld(), -16, y, z), Material.OAK_LOG.createBlockData());
                        assertEquals(Material.COBBLESTONE, region.getType(x, y, z));
                        assertEquals(Material.DIRT, state.getWorld().getType());
                        assertEquals(Material.STONE, state.getOriginal().getType());
                    }
                    return current;
                }));
        assertTrue(Bridge.onStructureGenerate(0, "village_plains", -1, 2, box, true, io,
                new String[0], new int[0], -64, terrain) > 0);
        assertEquals(BlockIds.defaultState(Material.OAK_LOG), io[4], "later edit replaces earlier result");
        assertEquals(stone, io[9], "later placement replaces earlier edit");
        assertEquals(BlockIds.defaultState(Material.EMERALD_BLOCK), terrain[terrain.length - 1]);
        assertThrows(IllegalStateException.class, () -> saved.get().getType(-16, -64, 32));
    }

    @Test
    void entityOnlyTransformerCanWriteBeyondTheOriginalFootprint() {
        int[] box = {-18, 65, 32, 4, 70, 41};
        int[] terrain = new int[16 * 256];
        String[] nbt = {Nbt.toHex(Nbt.write(java.util.Map.of(
                "id", "minecraft:cow", "Pos", java.util.List.of(-15.5, 65.0, 34.5))))};
        listen(AsyncStructureGenerateEvent.class, event -> event.setEntityTransformer(
                NamespacedKey.minecraft("edit"), (region, x, y, z, entity, keep) -> {
                    region.setType(x, y - 1, z, Material.GRASS_BLOCK);
                    return keep;
                }));
        assertTrue(CompletableFuture.supplyAsync(() -> Bridge.onStructureGenerate(0, "village_plains",
                -1, 2, box, false, new int[0], nbt, new int[1], 64, terrain)).join() > 0);
        assertEquals(BlockIds.defaultState(Material.GRASS_BLOCK), terrain[32]);
    }

    @Test
    void entityMutationsAreBoundedTypedAndDiscardedOnVeto() {
        int[] box = {-18, 65, 32, 4, 70, 41};
        String inside = Nbt.toHex(Nbt.write(java.util.Map.of(
                "id", "minecraft:cow", "CustomName", "Before", "Tags", java.util.List.of("old"),
                "Pos", java.util.List.of(-15.5, 65.0, 34.5))));
        String outside = Nbt.toHex(Nbt.write(java.util.Map.of(
                "id", "minecraft:cow", "Pos", java.util.List.of(0.0, 65.0, 34.5))));
        String[] nbt = {inside, inside, outside};
        int[] actions = new int[3];
        var saved = new java.util.concurrent.atomic.AtomicReference<org.bukkit.entity.Cow>();
        var calls = new java.util.concurrent.atomic.AtomicInteger();
        listen(AsyncStructureGenerateEvent.class, event -> event.setEntityTransformer(
                NamespacedKey.minecraft("edit"), (region, x, y, z, entity, keep) -> {
                    var cow = assertInstanceOf(org.bukkit.entity.Cow.class, entity);
                    saved.set(cow);
                    assertEquals("Before", cow.getCustomName());
                    assertEquals(10.0, cow.getHealth());
                    cow.setHealth(7.5);
                    assertEquals(7.5, cow.getHealth());
                    assertThrows(IllegalArgumentException.class, () -> cow.setHealth(10.1));
                    assertThrows(IllegalArgumentException.class, () -> cow.setHealth(Double.NaN));
                    cow.setBaby();
                    assertFalse(cow.isAdult());
                    assertEquals(-24000, cow.getAge());
                    cow.setAdult();
                    assertTrue(cow.canBreed());
                    cow.setBreed(false);
                    assertEquals(6000, cow.getAge());
                    assertFalse(cow.canBreed());
                    cow.setAge(-17);
                    assertThrows(IllegalArgumentException.class, () -> cow.setAge(-24001));
                    cow.setCustomName(null);
                    assertNull(cow.getCustomName());
                    cow.setSilent(true);
                    cow.setGlowing(true);
                    cow.setAI(false);
                    cow.setGravity(false);
                    cow.setRemoveWhenFarAway(false);
                    cow.setCanPickupItems(true);
                    cow.setInvulnerable(true);
                    assertTrue(cow.isSilent() && cow.isGlowing() && cow.isInvulnerable() && cow.getCanPickupItems());
                    assertFalse(cow.hasAI() || cow.hasGravity() || cow.getRemoveWhenFarAway());
                    assertTrue(cow.removeScoreboardTag("old"));
                    assertTrue(cow.addScoreboardTag("new"));
                    assertFalse(cow.addScoreboardTag("new"));
                    assertEquals(java.util.Set.of("new"), cow.getScoreboardTags());
                    assertThrows(IllegalArgumentException.class, () -> cow.addScoreboardTag("x".repeat(257)));
                    assertThrows(IllegalArgumentException.class, () -> cow.setCustomName("x".repeat(257)));
                    var other = CompletableFuture.runAsync(() -> cow.setSilent(false));
                    assertInstanceOf(IllegalStateException.class,
                            assertThrows(java.util.concurrent.CompletionException.class, other::join).getCause());
                    return calls.incrementAndGet() == 1;
                }));
        assertEquals(2, Bridge.onStructureGenerate(0, "village_plains", -1, 2, box, false,
                new int[0], nbt, actions, 64, new int[16 * 256]));
        assertArrayEquals(new int[] {2, 1, 0}, actions);
        assertEquals(2, calls.get());
        assertThrows(IllegalStateException.class, () -> saved.get().getCustomName());
        var delta = Nbt.read(Nbt.fromHex(nbt[0]));
        assertEquals("", delta.get("CustomName"));
        assertEquals(7.5f, delta.get("Health"));
        assertEquals(-17, delta.get("Age"));
        assertEquals(java.util.List.of("new"), delta.get("Tags"));
        assertEquals((byte) 1, delta.get("NoAI"));
        assertEquals((byte) 1, delta.get("PersistenceRequired"));
        assertFalse(delta.containsKey("Pos") || delta.containsKey("id"));
        assertEquals(inside, nbt[1]);
        assertEquals(outside, nbt[2]);
    }

    @Test
    void entityFiltersCanDropOneSpawnWithoutAnyBlockTransformers() {
        int[] box = {-18, 65, 32, 4, 70, 41};
        int[] rejected = new int[2];
        var xyz = java.util.List.of(-15.5, 65.0, 34.5);
        String[] nbt = {
            Nbt.toHex(Nbt.write(java.util.Map.of("id", "minecraft:villager", "Pos", xyz))),
            Nbt.toHex(Nbt.write(java.util.Map.of("id", "minecraft:cow", "Pos", xyz)))
        };
        listen(AsyncStructureGenerateEvent.class, event -> event.setEntityTransformer(
                NamespacedKey.minecraft("exclude"), (region, x, y, z, entity, keep) -> {
                    assertEquals(-16, x);
                    assertEquals(65, y);
                    assertEquals(34, z);
                    return keep && entity.getType() != org.bukkit.entity.EntityType.VILLAGER;
                }));
        assertEquals(1, Bridge.onStructureGenerate(0, "village_plains", -1, 2, box, false, new int[0], nbt, rejected, 64, new int[16 * 256]));
        assertArrayEquals(new int[] {1, 0}, rejected);
    }

    @Test
    void generatedStatesTransformInOrderWithoutCallingTheCore() {
        int[] box = {-18, 65, 32, 4, 70, 41};
        int[] io = {-16, 67, 34, BlockIds.defaultState(Material.DIRT), BlockIds.defaultState(Material.STONE)};
        int[] terrain = new int[16 * 256];
        terrain[3 * 256 + 2 * 16] = io[3];
        var seen = listen(AsyncStructureGenerateEvent.class, event -> {
            event.setBlockTransformer(NamespacedKey.minecraft("first"), (region, x, y, z, current, state) -> {
                assertTrue(region.isInRegion(x, y, z));
                assertFalse(region.isInRegion(100, y, z));
                assertEquals(Material.DIRT, region.getType(x, y, z));
                assertEquals(Material.DIRT, state.getWorld().getType());
                assertEquals(Material.STONE, current.getType());
                current.setType(Material.IRON_BLOCK);
                return current;
            });
            event.setBlockTransformer(NamespacedKey.minecraft("second"), (region, x, y, z, current, state) -> {
                assertEquals(Material.STONE, state.getOriginal().getType());
                assertEquals(Material.IRON_BLOCK, current.getType());
                current.setType(Material.GOLD_BLOCK);
                return current;
            });
        });
        assertTrue(Bridge.hasStructureGenerationListeners());
        assertEquals(1, CompletableFuture.supplyAsync(() ->
                Bridge.onStructureGenerate(0, "minecraft:village_plains", -1, 2, box, false, io, new String[0], new int[0], 64, terrain)).join());
        assertEquals(BlockIds.defaultState(Material.GOLD_BLOCK), io[4]);
        var event = seen.getFirst();
        assertTrue(event.isAsynchronous());
        assertEquals(AsyncStructureGenerateEvent.Cause.WORLD_GENERATION, event.getCause());
        assertSame(Structure.VILLAGE_PLAINS, event.getStructure());
        assertEquals(-1, event.getChunkX());
        assertEquals(2, event.getChunkZ());
        io[4] = BlockIds.defaultState(Material.STONE);
        terrain[3 * 256 + 2 * 16] = io[3];
        assertEquals(1, Bridge.onStructureGenerate(0, "village_plains", -1, 2, box, true, io, new String[0], new int[0], 64, terrain));
        assertFalse(seen.getLast().isAsynchronous());
        assertEquals(AsyncStructureGenerateEvent.Cause.COMMAND, seen.getLast().getCause());
        assertEquals(BlockIds.defaultState(Material.GOLD_BLOCK), io[4]);
    }

    @Test
    void spawnIsAsynchronousAndACancellationPropagatesEvenForPrimaryThreadLocate() {
        int[] box = {-18, 65, 32, 4, 70, 41};
        AtomicBoolean primary = new AtomicBoolean();
        var seen = listen(AsyncStructureSpawnEvent.class, e -> {
            primary.set(server.isPrimaryThread());
            if (e.getChunkX() == -1) e.setCancelled(true);
        });
        assertEquals(1, Bridge.onStructureSpawn(0, "minecraft:village_plains", -1, 2, box));
        assertEquals(1, seen.size());
        var event = seen.getFirst();
        assertTrue(event.isAsynchronous());
        assertFalse(primary.get());
        assertSame(Structure.VILLAGE_PLAINS, event.getStructure());
        assertSame(server.world(), event.getWorld());
        assertEquals(-1, event.getChunkX());
        assertEquals(2, event.getChunkZ());
        assertEquals(new BoundingBox(-18, 65, 32, 5, 71, 42), event.getBoundingBox());
        assertEquals(0, CompletableFuture.supplyAsync(() ->
                Bridge.onStructureSpawn(1, "fortress", 7, 2, box)).join());
        assertSame(server.world(1), seen.getLast().getWorld());
        assertSame(Structure.FORTRESS, seen.getLast().getStructure());
        assertFalse(primary.get());
        assertEquals(0, Bridge.onStructureSpawn(77, "fortress", 7, 2, box));
        assertEquals(0, Bridge.onStructureSpawn(0, "unknown", 7, 2, box));
        assertEquals(2, seen.size(), "do not route unloaded worlds or unknown keys to something else");
    }

    @Test
    void createEntityAndAddEntityFollowDetachedRegionLifecycle() {
        org.bukkit.entity.Pig unadded;
        String[] output = new String[3];
        try (var column = new StructureRegion(server.world(), -1, 2, 64, new int[16 * 16 * 8])) {
            var region = column.view();
            var at = new Location(server.world(), -12.5, 66.0, 36.5, 45f, 0f);
            var chicken = region.createEntity(at, org.bukkit.entity.Chicken.class);
            unadded = region.createEntity(at, org.bukkit.entity.Pig.class);
            assertTrue(region.getEntities().isEmpty());
            chicken.setCustomName("Pip");
            chicken.setBaby();
            chicken.setAI(false);
            assertSame(chicken, region.addEntity(chicken));
            assertEquals(1, region.getEntities().size());
            assertEquals(1, region.getLivingEntities().size());
            assertSame(chicken, region.getEntitiesByClass(org.bukkit.entity.Chicken.class).iterator().next());
            assertThrows(IllegalArgumentException.class, () -> region.addEntity(chicken));
            assertThrows(IllegalArgumentException.class, () -> region.addEntity(null));
            assertThrows(IllegalArgumentException.class,
                    () -> region.createEntity(new Location(server.world(), 100, 66, 36), org.bukkit.entity.Cow.class));
            assertTrue(column.additions().export(output));
        }
        assertNotNull(output[2]);
        var mobs = (java.util.List<?>) Nbt.read(Nbt.fromHex(output[2])).get("mobs");
        assertEquals(1, mobs.size(), "unadded created entity must not be exported");
        var exported = (java.util.Map<?, ?>) mobs.getFirst();
        assertEquals("minecraft:chicken", exported.get("id"));
        assertEquals("Pip", exported.get("CustomName"));
        assertEquals(-24000, exported.get("Age"));
        assertEquals((byte) 1, exported.get("NoAI"));
        assertThrows(IllegalStateException.class, () -> unadded.setCustomName("late"));
    }

    @Test
    void unregisteredBiomeReturnsCustomAndTwoArgSpawnsAndContainerGetBlockWork() {
        int[] cells = new int[384 * 256 / 64];
        String[] names = {"minecraft:plains", "not a valid key!"};
        cells[0] = 1;
        int[] terrain = new int[256 * 384];
        terrain[0] = BlockIds.defaultState(Material.CHEST);
        String tileHex = Nbt.toHex(Nbt.write(java.util.Map.of("0", java.util.Map.of("id", "minecraft:chest"))));
        try (var snapshot = new StructureRegion(server.world(0), 0, 0, -64, terrain, tileHex, cells, names)) {
            var view = snapshot.view();
            assertEquals(org.bukkit.block.Biome.CUSTOM, view.getBiome(0, -64, 0));
            var loc = new Location(server.world(0), 2.5, 64, 2.5);
            var cow = view.spawnEntity(loc, org.bukkit.entity.EntityType.COW);
            assertEquals(org.bukkit.entity.EntityType.COW, cow.getType());
            var pig = view.spawn(loc, org.bukkit.entity.Pig.class);
            assertEquals(org.bukkit.entity.EntityType.PIG, pig.getType());
            var chicken = view.spawn(loc, org.bukkit.entity.Chicken.class, c -> c.setCustomName("GenHen"));
            assertEquals("GenHen", chicken.getCustomName());
            var chest = (org.bukkit.block.Chest) snapshot.stateAt(0);
            assertThrows(IllegalStateException.class, () -> ((org.bukkit.inventory.BlockInventoryHolder) chest).getBlock());
        }
    }
}
