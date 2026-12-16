package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;

import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.block.Barrel;
import org.bukkit.block.Chest;
import org.bukkit.block.Container;
import org.bukkit.block.Dispenser;
import org.bukkit.block.Dropper;
import org.bukkit.block.Hopper;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.ItemStack;
import org.junit.jupiter.api.Test;

class GenerationInventoryTest extends Env {
    private static final Map<String, Object> BOOK = Map.of("Slot", (byte) 4, "id", "minecraft:book", "count", 3,
            "components", Map.of("minecraft:custom_name", Map.of("text", "Notes", "color", "green"),
                    "minecraft:custom_data", Map.of("bytes", new byte[] {1, 2, 3})));
    private static final Map<String, Object> STICK = Map.of("Slot", (byte) 1, "id", "minecraft:stick");
    private static final Map<String, Object> PDC = Map.of("probe:marker", new long[] {3L, 5L});

    private StructureRegion column(String state, Map<String, ?> tags) {
        int[] terrain = new int[256];
        terrain[0] = terrain[1] = McsBlockData.stateOf(McsBlockData.parse(state));
        var input = Nbt.toHex(Nbt.write(Map.of("0", tags, "1", tags)));
        return new StructureRegion(server.world(), 0, 0, 64, terrain, input, null, null);
    }

    private static Map<String, Object> tags(String kind) {
        return Map.of("id", "minecraft:" + kind, "Items", List.of(BOOK, STICK), "PublicBukkitValues", PDC);
    }

    private static Map<?, ?> output(StructureRegion column) {
        var io = new String[2];
        assertTrue(column.exportTiles(io));
        return Nbt.read(Nbt.fromHex(io[1]));
    }

    @Test
    void editsStayDetachedUntilUpdateAndDoNotReencodeUnchangedItems() {
        fake.extCalls.clear();
        for (String kind : List.of("barrel", "chest", "trapped_chest")) {
            try (var column = column(kind, tags(kind))) {
                var region = column.view();
                var tile = (Container) region.getBlockState(0, 64, 0);
                var inventory = tile.getSnapshotInventory();
                assertSame(tile, inventory.getHolder());
                assertSame(inventory, tile.getInventory());
                if (tile instanceof Chest chest) assertSame(inventory, chest.getBlockInventory());
                assertEquals(tile instanceof Barrel ? InventoryType.BARREL : InventoryType.CHEST, inventory.getType());
                assertEquals(27, inventory.getSize());
                assertTrue(inventory.getViewers().isEmpty());
                assertEquals(3, inventory.getItem(4).getAmount());
                assertTrue(tile.update());
                assertFalse(column.exportTiles(new String[2]), "reading and updating unchanged data is a no-op");
                inventory.getItem(4).setAmount(7);
                inventory.setItem(26, new ItemStack(Material.DIAMOND, 2));
                assertFalse(column.exportTiles(new String[2]));
                assertEquals(3, ((Container) column.stateAt(0)).getSnapshotInventory().getItem(4).getAmount());
                var copy = (Container) tile.copy(new Location(null, 1, 64, 0));
                copy.getSnapshotInventory().clear();
                assertTrue(copy.update(true));
                assertFalse(column.exportTiles(new String[2]));
                assertTrue(tile.update());
                var current = (Container) column.stateAt(0);
                assertEquals(7, current.getSnapshotInventory().getItem(4).getAmount());
                assertEquals(2, current.getSnapshotInventory().getItem(26).getAmount());
                var delta = output(column);
                assertEquals(1, delta.size());
                var row = (Map<?, ?>) delta.get("0");
                assertTrue(Nbt.same(PDC, row.get("PublicBukkitValues")));
                var items = (List<?>) row.get("Items");
                assertEquals(3, items.size());
                assertTrue(Nbt.same(BOOK.get("components"), ((Map<?, ?>) items.getFirst()).get("components")));
                assertEquals(STICK, items.get(1)); // implicit count and list order are preserved
                assertEquals(Map.of("Slot", (byte) 26, "id", "minecraft:diamond", "count", 2), items.getLast());
                inventory.clear(26);
                inventory.getItem(4).setAmount(3);
                assertTrue(tile.update(false, false));
                assertTrue(Nbt.same(tags(kind), output(column).get("0")), "reverting restores the original compound");
                inventory.clear();
                assertTrue(tile.update());
                assertTrue(((Container) column.stateAt(0)).getInventory().isEmpty());
            }
        }
        assertTrue(fake.extCalls.isEmpty(), fake.extCalls.toString());
    }

    @Test
    void nestedTemplateCanFillAnEmptySingleChestThroughTheReturnedProposal() {
        var template = new McsStructureManager.McsStructure(new java.util.LinkedHashMap<>(Map.of(
                "size", List.of(1, 1, 1),
                "palette", List.of(Map.of("id", "minecraft:chest")),
                "blocks", List.of(Map.of("pos", List.of(0, 0, 0), "state", 0,
                        "nbt", Map.of("id", "minecraft:chest"))))), false);
        try (var column = new StructureRegion(server.world(), 0, 0, 64, new int[256])) {
            template.place(column.view(), new org.bukkit.util.BlockVector(3, 64, 0), false,
                    org.bukkit.block.structure.StructureRotation.NONE, org.bukkit.block.structure.Mirror.NONE,
                    0, 1, new java.util.Random(1), List.of((r, x, y, z, proposed, state) -> {
                        var chest = (Chest) proposed;
                        chest.getBlockInventory().setItem(7, new ItemStack(Material.BOOK, 2));
                        assertTrue(((Chest) state.getOriginal()).getSnapshotInventory().isEmpty());
                        return chest;
                    }), List.of());
            var placed = (Chest) column.stateAt(3);
            assertEquals(2, placed.getSnapshotInventory().getItem(7).getAmount());
            assertEquals(List.of(Map.of("Slot", (byte) 7, "id", "minecraft:book", "count", 2)),
                    ((Map<?, ?>) output(column).get("3")).get("Items"));
        }
    }

    @Test
    void replacementOrAnotherSnapshotCannotBeOverwrittenEvenByForce() {
        try (var column = column("barrel", tags("barrel"))) {
            var first = (Barrel) column.stateAt(0);
            var other = (Barrel) column.stateAt(0);
            first.getSnapshotInventory().clear();
            other.getSnapshotInventory().setItem(0, new ItemStack(Material.APPLE));
            assertTrue(other.update());
            assertFalse(first.update(true));
            column.finishTile(0, 64, 0, first, null); // a stale transformer result cannot bypass update()
            assertNotNull(((Barrel) column.stateAt(0)).getInventory().getItem(0));
            // Returning another tile, even a copy moved onto the target, cannot transplant its inventory.
            column.finishTile(1, 64, 0, first.copy(new Location(null, 1, 64, 0)), null);
            assertEquals(1, output(column).size());
            assertFalse(((Barrel) column.stateAt(1)).getInventory().isEmpty());
            var view = column.view();
            view.setType(0, 64, 0, Material.STONE);
            assertFalse(other.update(true));
            view.setType(0, 64, 0, Material.BARREL);
            assertFalse(other.update(true));
            assertFalse(column.exportTiles(new String[2]));
        }
    }

    @Test
    void unsupportedShapesPendingLootAndInvalidInputFailWithoutMaterializingOrDroppingItems() {
        var loot = Map.of("id", "minecraft:chest", "LootTable", "minecraft:chests/simple_dungeon",
                "LootTableSeed", 42L, "Items", List.of(BOOK));
        try (var column = column("chest", loot)) {
            var chest = (Chest) column.stateAt(0);
            assertThrows(IllegalStateException.class, chest::getSnapshotInventory);
            assertThrows(IllegalStateException.class, chest::open);
            assertThrows(IllegalStateException.class, chest::close);
            assertFalse(column.exportTiles(new String[2]));
            chest.setCustomName("Sealed");
            assertTrue(chest.update());
            var actual = (Map<?, ?>) output(column).get("0");
            loot.forEach((key, value) -> assertTrue(Nbt.same(value, actual.get(key))));
        }
        for (String variant : List.of("left", "right")) {
            try (var column = column("chest[type=" + variant + "]", tags("chest"))) {
                assertThrows(IllegalStateException.class, ((Chest) column.stateAt(0))::getBlockInventory);
            }
        }
        for (var items : List.of(List.of(BOOK, BOOK), List.of(Map.of("Slot", (byte) 27, "id", "minecraft:book")),
                List.of(Map.of("Slot", (byte) 2, "id", "nonexistent:item")))) {
            try (var column = column("chest", Map.of("id", "minecraft:chest", "Items", items))) {
                assertThrows(IllegalStateException.class, ((Chest) column.stateAt(0))::getInventory);
                assertFalse(column.exportTiles(new String[2]));
            }
        }
    }

    @Test
    void invalidSlotStackAndLateOrCrossThreadUpdatesHaveNoWriteTarget() {
        Chest chest;
        try (var column = column("chest", tags("chest"))) {
            chest = (Chest) column.stateAt(0);
            var inventory = chest.getSnapshotInventory();
            assertThrows(IndexOutOfBoundsException.class, () -> inventory.setItem(27, new ItemStack(Material.STICK)));
            assertThrows(IllegalArgumentException.class, () -> inventory.setItem(4, new ItemStack(Material.BOOK, 65)));
            assertThrows(IllegalArgumentException.class, () -> inventory.setContents(new ItemStack[]{
                new ItemStack(Material.APPLE), null, new ItemStack(Material.BOOK, 65)}));
            assertNull(inventory.getItem(0));
            assertEquals(3, inventory.getItem(4).getAmount());
            inventory.clear(4);
            var error = assertThrows(CompletionException.class, () -> CompletableFuture.supplyAsync(() -> chest.update()).join());
            assertInstanceOf(IllegalStateException.class, error.getCause());
            column.view().setBlockData(0, 64, 0, McsBlockData.parse("chest[type=right]"));
            assertFalse(chest.update(true));
            assertFalse(column.exportTiles(new String[2]));
        }
        assertThrows(IllegalStateException.class, () -> chest.update(true));
    }

    @Test
    void dispenserDropperAndHopperUseTheirNativeInventorySizesAndTypes() {
        try (var column = column("dispenser", tags("dispenser"))) {
            var dispenser = (Dispenser) column.stateAt(0);
            var inv = dispenser.getSnapshotInventory();
            assertEquals(InventoryType.DISPENSER, inv.getType());
            assertEquals(9, inv.getSize());
            assertEquals(3, inv.getItem(4).getAmount());
            inv.setItem(8, new ItemStack(Material.ARROW, 4));
            assertThrows(IndexOutOfBoundsException.class, () -> inv.setItem(9, new ItemStack(Material.ARROW)));
            assertThrows(IllegalStateException.class, dispenser::dispense);
            assertNull(dispenser.getBlockProjectileSource());
            dispenser.setCustomName("Trap");
            assertTrue(dispenser.update());
            var exported = (Map<?, ?>) output(column).get("0");
            assertEquals("minecraft:dispenser", exported.get("id"));
            assertEquals("Trap", exported.get("CustomName"));
            assertEquals(4, ((Dispenser) column.stateAt(0)).getSnapshotInventory().getItem(8).getAmount());
        }
        try (var column = column("dropper", tags("dropper"))) {
            var dropper = (Dropper) column.stateAt(0);
            var inv = dropper.getSnapshotInventory();
            assertEquals(InventoryType.DROPPER, inv.getType());
            assertEquals(9, inv.getSize());
            inv.setItem(8, new ItemStack(Material.APPLE, 2));
            assertThrows(IndexOutOfBoundsException.class, () -> inv.setItem(9, new ItemStack(Material.APPLE)));
            assertThrows(IllegalStateException.class, dropper::drop);
            assertTrue(dropper.update());
            assertEquals("minecraft:dropper", ((Map<?, ?>) output(column).get("0")).get("id"));
        }
        try (var column = column("hopper", tags("hopper"))) {
            var hopper = (Hopper) column.stateAt(0);
            var inv = hopper.getSnapshotInventory();
            assertEquals(InventoryType.HOPPER, inv.getType());
            assertEquals(5, inv.getSize());
            assertEquals(3, inv.getItem(4).getAmount());
            inv.setItem(0, new ItemStack(Material.APPLE, 1));
            assertThrows(IndexOutOfBoundsException.class, () -> inv.setItem(5, new ItemStack(Material.APPLE)));
            assertTrue(hopper.update());
            assertEquals("minecraft:hopper", ((Map<?, ?>) output(column).get("0")).get("id"));
        }
        try (var column = column("dispenser", Map.of("id", "minecraft:dispenser",
                "Items", List.of(Map.of("Slot", (byte) 9, "id", "minecraft:book"))))) {
            assertThrows(IllegalStateException.class, ((Dispenser) column.stateAt(0))::getInventory);
        }
        try (var column = column("hopper", Map.of("id", "minecraft:hopper",
                "Items", List.of(Map.of("Slot", (byte) 5, "id", "minecraft:book"))))) {
            assertThrows(IllegalStateException.class, ((Hopper) column.stateAt(0))::getInventory);
        }
    }
}
