package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import org.bukkit.Material;
import org.bukkit.event.Event;
import org.bukkit.event.inventory.DragType;
import org.bukkit.event.inventory.InventoryAction;
import org.bukkit.event.inventory.InventoryClickEvent;
import org.bukkit.event.inventory.InventoryDragEvent;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.event.inventory.SmithItemEvent;
import org.bukkit.event.inventory.TradeSelectEvent;
import org.bukkit.event.player.PlayerEditBookEvent;
import org.bukkit.event.player.PlayerSignOpenEvent;
import org.bukkit.event.player.PlayerTakeLecternBookEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.BookMeta;
import org.junit.jupiter.api.Test;

/** Drag, sign open, lectern, book edit, trade selection and smithing result events. */
class InventoryEventsTest extends Env {
    private static final int CANCELLED = Bridge.CANCELLED;

    private Object[] last = new Object[2];

    private int rich(String kind, String[] strs, double[] nums, Dto.Stack... stacks) {
        List<Dto.Stack> list = new ArrayList<>(Arrays.asList(stacks));
        Codec.Packed packed = Codec.encodeStacks(list);
        last = new Object[2];
        return Bridge.onRich(kind, strs, nums, packed.ints(), packed.strs(), last);
    }

    private List<Dto.Stack> out() {
        return Codec.decodeStacks((int[]) last[0], (String[]) last[1]);
    }

    // ---- InventoryDragEvent ----

    private static final double[] TWO_SLOTS = {0, 2, 1, 10, 1, 11};

    @Test
    void aDragIsOneDragEventAndNoClickEvent() {
        var alice = join("Alice");
        var clicks = listen(InventoryClickEvent.class);
        var drags = listen(InventoryDragEvent.class);
        assertEquals(0, rich("inventory_drag", new String[] {alice.uuid.toString()}, TWO_SLOTS.clone(),
                st(Material.STONE, 10), st(Material.STONE, 4), st(Material.STONE, 3), st(Material.STONE, 3)));
        assertEquals(1, drags.size());
        assertTrue(clicks.isEmpty(), "CraftBukkit fires only the drag event for a drag");
        var e = drags.get(0);
        assertEquals(DragType.EVEN, e.getType());
        assertEquals(java.util.Set.of(10, 11), e.getRawSlots());
        assertEquals(3, e.getNewItems().get(10).getAmount());
        assertEquals(10, e.getOldCursor().getAmount());
        assertEquals(4, e.getCursor().getAmount());
        // The slots in the player's own inventory follow the window numbering: 10, 11 are storage slots 10 and 11.
        assertEquals(java.util.Set.of(10, 11), e.getInventorySlots());
        // Unchanged event: the cursor comes back as it was proposed.
        assertEquals(4, out().get(1).count());
    }

    @Test
    void aSingleItemDragIsTypeSingleAndTheCursorCanBeReplaced() {
        var alice = join("Alice");
        var drags = listen(InventoryDragEvent.class, e -> e.setCursor(new ItemStack(Material.DIRT, 7)));
        double[] n = TWO_SLOTS.clone();
        n[0] = 1;
        assertEquals(0, rich("inventory_drag", new String[] {alice.uuid.toString()}, n,
                st(Material.STONE, 10), st(Material.STONE, 8), st(Material.STONE, 1), st(Material.STONE, 1)));
        assertEquals(DragType.SINGLE, drags.get(0).getType());
        var back = out();
        assertEquals(Items.itemId(Material.DIRT), back.get(1).item());
        assertEquals(7, back.get(1).count());
    }

    @Test
    void denyingADragCancelsIt() {
        var alice = join("Alice");
        listen(InventoryDragEvent.class, e -> e.setResult(Event.Result.DENY));
        assertEquals(CANCELLED, rich("inventory_drag", new String[] {alice.uuid.toString()}, TWO_SLOTS.clone(),
                st(Material.STONE, 10), st(Material.STONE, 4), st(Material.STONE, 3), st(Material.STONE, 3)));
    }

    @Test
    void aCancelledEventCountsAsDenied() {
        var alice = join("Alice");
        listen(InventoryDragEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("inventory_drag", new String[] {alice.uuid.toString()}, TWO_SLOTS.clone(),
                st(Material.STONE, 10), null, st(Material.STONE, 5), st(Material.STONE, 5)));
    }

    // ---- PlayerSignOpenEvent ----

    private static String[] signStrings(String uuid, String cause, boolean front) {
        return new String[] {uuid, cause, front ? "1" : "0", "a", "b", "c", "d", "e", "f", "g", "h", "15", "0", "11", "1", "0"};
    }

    @Test
    void signOpenCarriesTheCauseSideAndText() {
        var alice = join("Alice");
        var seen = listen(PlayerSignOpenEvent.class);
        assertEquals(0, rich("player_sign_open", signStrings(alice.uuid.toString(), "PLACE", true), new double[] {3, 64, 4}));
        var e = seen.get(0);
        assertEquals(PlayerSignOpenEvent.Cause.PLACE, e.getCause());
        assertEquals(org.bukkit.block.sign.Side.FRONT, e.getSide());
        assertEquals("a", e.getSign().getLine(0));
        assertEquals("h", e.getSign().getSide(org.bukkit.block.sign.Side.BACK).getLine(3));
        assertEquals(org.bukkit.DyeColor.BLUE, e.getSign().getSide(org.bukkit.block.sign.Side.BACK).getColor());
        assertTrue(e.getSign().getSide(org.bukkit.block.sign.Side.BACK).isGlowingText());
        assertEquals(3, e.getSign().getX());
        assertFalse(e.getSign().isWaxed());
        e.getSign().setLine(0, "x"); // a state is a snapshot a plugin may edit
        assertEquals("x", e.getSign().getLine(0));
        assertNotNull(e.getSign().getPersistentDataContainer());
        assertEquals(0, rich("player_sign_open", signStrings(alice.uuid.toString(), "INTERACT", false), new double[] {3, 64, 4}));
        assertEquals(PlayerSignOpenEvent.Cause.INTERACT, seen.get(1).getCause());
        assertEquals(org.bukkit.block.sign.Side.BACK, seen.get(1).getSide());
    }

    @Test
    void cancellingSignOpenIsReportedToTheCore() {
        var alice = join("Alice");
        listen(PlayerSignOpenEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("player_sign_open", signStrings(alice.uuid.toString(), "INTERACT", true), new double[] {3, 64, 4}));
    }

    @Test
    void aPluginOpenedSignFiresTheEventWithTheirCause() {
        var alice = join("Alice");
        var seen = listen(PlayerSignOpenEvent.class, e -> e.setCancelled(true));
        var sign = TileStates.sign(new McsBlockState(new McsBlock(server.world(), 3, 64, 4)), new String[8], new int[] {15, 15},
                new boolean[2], false);
        bukkit(alice).openSign(sign);
        assertEquals(PlayerSignOpenEvent.Cause.PLUGIN, seen.get(0).getCause());
        assertFalse(fake.extCalls.stream().anyMatch(c -> c.startsWith("open_sign")), "a veto opens no editor");
    }

    // ---- PlayerTakeLecternBookEvent ----

    @Test
    void takingTheLecternBookIsCancellable() {
        var alice = join("Alice");
        var seen = listen(PlayerTakeLecternBookEvent.class);
        assertEquals(0, rich("player_take_lectern_book", new String[] {alice.uuid.toString()}, new double[] {1, 64, 2, 3},
                st(Material.WRITTEN_BOOK, 1)));
        var e = seen.get(0);
        assertEquals(Material.WRITTEN_BOOK, e.getBook().getType());
        assertEquals(3, e.getLectern().getPage());
        assertEquals(2, e.getLectern().getZ());
        listen(PlayerTakeLecternBookEvent.class, x -> x.setCancelled(true));
        assertEquals(CANCELLED, rich("player_take_lectern_book", new String[] {alice.uuid.toString()}, new double[] {1, 64, 2, 0},
                st(Material.WRITTEN_BOOK, 1)));
    }

    // ---- PlayerEditBookEvent ----

    private static Dto.Stack book(Material type, String title, String author, String... pages) {
        ItemStack stack = new ItemStack(type);
        BookMeta meta = (BookMeta) Bukkit_meta(type);
        if (title != null) meta.setTitle(title);
        if (author != null) meta.setAuthor(author);
        meta.setPages(pages);
        stack.setItemMeta(meta);
        return Items.toDto(stack);
    }

    private static org.bukkit.inventory.meta.ItemMeta Bukkit_meta(Material type) {
        return McsItemFactory.INSTANCE.getItemMeta(type);
    }

    @Test
    void bookMetaRoundTripsThroughTheCoreComponents() {
        Dto.Stack signed = book(Material.WRITTEN_BOOK, "Title", "Alice", "one", "two");
        assertNotNull(signed.components());
        BookMeta back = (BookMeta) Items.fromDto(signed).getItemMeta();
        assertEquals("Title", back.getTitle());
        assertEquals("Alice", back.getAuthor());
        assertEquals(List.of("one", "two"), back.getPages());
        assertEquals(BookMeta.Generation.ORIGINAL, back.getGeneration());
        BookMeta writable = (BookMeta) Items.fromDto(book(Material.WRITABLE_BOOK, null, null, "x")).getItemMeta();
        assertEquals(List.of("x"), writable.getPages());
        assertFalse(writable.hasTitle());
    }

    @Test
    void editingABookLetsPluginsChangeThePages() {
        var alice = join("Alice");
        var seen = listen(PlayerEditBookEvent.class, e -> {
            BookMeta meta = e.getNewBookMeta();
            meta.setPages("changed");
            e.setNewBookMeta(meta);
        });
        assertEquals(0, rich("player_edit_book", new String[] {alice.uuid.toString()}, new double[] {2, 0},
                book(Material.WRITABLE_BOOK, null, null, "old"), book(Material.WRITABLE_BOOK, null, null, "new1", "new2")));
        var e = seen.get(0);
        assertEquals(2, e.getSlot());
        assertFalse(e.isSigning());
        assertEquals(List.of("old"), e.getPreviousBookMeta().getPages());
        var result = Items.fromDto(out().get(1));
        assertEquals(Material.WRITABLE_BOOK, result.getType());
        assertEquals(List.of("changed"), ((BookMeta) result.getItemMeta()).getPages());
    }

    @Test
    void signingABookIsAnEditThatCanBeCancelledOrUnsigned() {
        var alice = join("Alice");
        Dto.Stack old = book(Material.WRITABLE_BOOK, null, null, "page");
        Dto.Stack signed = book(Material.WRITTEN_BOOK, "T", "Alice", "page");
        var seen = listen(PlayerEditBookEvent.class);
        assertEquals(0, rich("player_edit_book", new String[] {alice.uuid.toString()}, new double[] {0, 1}, old, signed));
        assertTrue(seen.get(0).isSigning());
        assertEquals("T", seen.get(0).getNewBookMeta().getTitle());
        var result = Items.fromDto(out().get(1));
        assertEquals(Material.WRITTEN_BOOK, result.getType());
        assertEquals("Alice", ((BookMeta) result.getItemMeta()).getAuthor());
        listen(PlayerEditBookEvent.class, e -> e.setSigning(false));
        assertEquals(0, rich("player_edit_book", new String[] {alice.uuid.toString()}, new double[] {0, 1}, old, signed));
        assertEquals(Material.WRITABLE_BOOK, Items.fromDto(out().get(1)).getType());
        listen(PlayerEditBookEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("player_edit_book", new String[] {alice.uuid.toString()}, new double[] {0, 1}, old, signed));
    }

    // ---- TradeSelectEvent ----

    @Test
    void selectingATradeFiresTheEventForTheTradeWindow() {
        var alice = join("Alice");
        long container = fake.createContainer(1, "Villager");
        int villager = fake.addWorldEntity("minecraft:villager", true);
        var seen = listen(TradeSelectEvent.class);
        assertEquals(0, rich("trade_select", new String[] {alice.uuid.toString()}, new double[] {2, villager, container, 1}));
        var e = seen.get(0);
        assertEquals(2, e.getIndex());
        assertEquals(1, e.getInventory().getSelectedRecipeIndex());
        assertEquals(InventoryType.MERCHANT, e.getView().getType());
        assertSame(bukkit(alice), e.getView().getPlayer());
        assertTrue(e.getMerchant() instanceof org.bukkit.entity.Villager);
        listen(TradeSelectEvent.class, x -> x.setCancelled(true));
        assertEquals(CANCELLED, rich("trade_select", new String[] {alice.uuid.toString()}, new double[] {0, -3, container, 0}));
        // A plugin merchant has no entity: the event still names who trades.
        assertSame(bukkit(alice), seen.get(1).getMerchant().getTrader());
    }

    // ---- SmithItemEvent ----

    @Test
    void takingTheSmithingResultIsASmithItemEventNotAPlainClick() {
        var alice = join("Alice");
        long container = fake.createContainer(1, "Smithing");
        alice.openContainer = container;
        fake.callAnswers.put("container_station", new String[] {"smithing"});
        var clicks = listen(InventoryClickEvent.class, e -> e.setCancelled(true));
        // Move result -> cursor.
        assertEquals(CANCELLED, Bridge.onInventoryAction(alice.uuid.toString(), new int[] {0, 4, 3, 0, 0, 1}, Codec.encodeStack(null).ints(), Codec.encodeStack(null).strs()));
        assertEquals(1, clicks.size(), "one event, not a click and a smith event");
        var e = (SmithItemEvent) clicks.get(0);
        assertEquals(InventoryType.SlotType.RESULT, e.getSlotType());
        assertEquals(3, e.getRawSlot());
        assertEquals(InventoryType.SMITHING, e.getInventory().getType());
        // The input slots stay plain clicks.
        assertEquals(CANCELLED, Bridge.onInventoryAction(alice.uuid.toString(), new int[] {0, 4, 1, 0, 0, 1}, Codec.encodeStack(null).ints(), Codec.encodeStack(null).strs()));
        assertFalse(clicks.get(1) instanceof SmithItemEvent);
        assertEquals(InventoryAction.PICKUP_ALL, e.getAction());
    }

    @Test
    @SuppressWarnings("deprecation")
    void baseEventsHaveSeparateHandlerListsFromConcreteSubclassesAndObsoleteEventsAreDeprecated() {
        var baseInv = listen(org.bukkit.event.inventory.InventoryEvent.class, e -> {});
        var opens = listen(org.bukkit.event.inventory.InventoryOpenEvent.class, e -> {});
        var closes = listen(org.bukkit.event.inventory.InventoryCloseEvent.class, e -> {});
        var clicks = listen(InventoryClickEvent.class, e -> {});
        var drags = listen(InventoryDragEvent.class, e -> {});

        var alice = join("Alice");
        alice.inv[9] = st(Material.STONE, 8);
        long id = fake.addBlockContainer(5, 64, 5, 3);
        Bridge.onContainerOpen(alice.uuid.toString(), 0, 3, 5, 64, 5);
        Bridge.onInventoryAction(alice.uuid.toString(), new int[] {0, 1, 9, 0, 0, 8},
                Codec.encodeStack(null).ints(), Codec.encodeStack(null).strs());
        rich("inventory_drag", new String[] {alice.uuid.toString()}, TWO_SLOTS.clone(),
                st(Material.STONE, 10), st(Material.STONE, 4), st(Material.STONE, 3), st(Material.STONE, 3));
        Bridge.onContainerClose(alice.uuid.toString(), true, id);

        assertEquals(1, opens.size());
        assertEquals(1, closes.size());
        assertEquals(1, clicks.size());
        assertEquals(1, drags.size());
        assertEquals(0, baseInv.size(), "InventoryEvent has its own HandlerList; subclasses dispatch to their own");

        server.addRecipe(new org.bukkit.inventory.FurnaceRecipe(org.bukkit.NamespacedKey.fromString("minecraft:iron_ingot_from_smelting_raw_iron"),
                new ItemStack(Material.IRON_INGOT), Material.RAW_IRON, 0.7f, 200));
        server.addRecipe(new org.bukkit.inventory.CampfireRecipe(org.bukkit.NamespacedKey.fromString("minecraft:cooked_beef_from_campfire_cooking"),
                new ItemStack(Material.COOKED_BEEF), Material.BEEF, 0.35f, 600));
        var baseStart = listen(org.bukkit.event.block.InventoryBlockStartEvent.class, e -> {});
        var furnace = listen(org.bukkit.event.inventory.FurnaceStartSmeltEvent.class, e -> {});
        var brewing = listen(org.bukkit.event.block.BrewingStartEvent.class, e -> {});
        var campfire = listen(org.bukkit.event.block.CampfireStartEvent.class, e -> {});
        rich("furnace_start_smelt", new String[] {"minecraft:iron_ingot_from_smelting_raw_iron"}, new double[] {0, 0, 64, 0, 200}, st(Material.RAW_IRON, 1));
        rich("brewing_start", new String[0], new double[] {0, 1, 64, 0, 400}, st(Material.NETHER_WART, 1));
        rich("campfire_start", new String[] {"minecraft:cooked_beef_from_campfire_cooking"}, new double[] {0, 2, 64, 0, 600}, st(Material.BEEF, 1));
        assertEquals(1, furnace.size());
        assertEquals(1, brewing.size());
        assertEquals(1, campfire.size());
        assertEquals(0, baseStart.size(), "InventoryBlockStartEvent has its own HandlerList");

        var basePrepare = listen(org.bukkit.event.inventory.PrepareInventoryResultEvent.class, e -> {});
        var anvil = listen(org.bukkit.event.inventory.PrepareAnvilEvent.class, e -> {});
        var grind = listen(org.bukkit.event.inventory.PrepareGrindstoneEvent.class, e -> {});
        var smith = listen(org.bukkit.event.inventory.PrepareSmithingEvent.class, e -> {});
        var view = new McsInventoryView(server, bukkit(alice), McsInventoryView.Kind.GENERIC,
                new McsInventory(server, -1, null, 3, "Prep", null));
        Events.call(new org.bukkit.event.inventory.PrepareAnvilEvent((org.bukkit.inventory.view.AnvilView)
                java.lang.reflect.Proxy.newProxyInstance(InventoryEventsTest.class.getClassLoader(),
                        new Class<?>[] {org.bukkit.inventory.view.AnvilView.class},
                        (p, m, a) -> m.getDeclaringClass().isInstance(view) ? m.invoke(view, a) : 0),
                new ItemStack(Material.IRON_SWORD)));
        Events.call(new org.bukkit.event.inventory.PrepareGrindstoneEvent(view, new ItemStack(Material.IRON_SWORD)));
        Events.call(new org.bukkit.event.inventory.PrepareSmithingEvent(view, new ItemStack(Material.NETHERITE_SWORD)));
        assertEquals(1, anvil.size());
        assertEquals(1, grind.size());
        assertEquals(1, smith.size());
        assertEquals(0, basePrepare.size(), "PrepareInventoryResultEvent has its own HandlerList");

        assertTrue(org.bukkit.event.player.AsyncPlayerChatPreviewEvent.class.isAnnotationPresent(Deprecated.class));
        assertTrue(org.bukkit.event.player.PlayerChatTabCompleteEvent.class.isAnnotationPresent(Deprecated.class));
    }

    @Test
    void inventoryClickCanModifyCursorAndCurrentItemOrCancel() {
        var alice = join("Alice");
        long id = fake.addBlockContainer(6, 64, 6, 3);
        Bridge.onContainerOpen(alice.uuid.toString(), 0, 3, 6, 64, 6);
        var seen = listen(InventoryClickEvent.class, e -> {
            assertEquals(org.bukkit.event.inventory.ClickType.LEFT, e.getClick());
            assertEquals(InventoryAction.PICKUP_ALL, e.getAction());
            e.setCursor(new ItemStack(Material.DIAMOND, 3));
            e.setCurrentItem(new ItemStack(Material.EMERALD, 2));
        });
        assertEquals(0, Bridge.onInventoryAction(alice.uuid.toString(), new int[] {0, 1, 0, 0, 0, 1},
                Codec.encodeStack(st(Material.STONE, 1)).ints(), Codec.encodeStack(st(Material.STONE, 1)).strs()));
        assertEquals(1, seen.size());
        assertEquals(Material.DIAMOND, seen.get(0).getCursor().getType());
        assertEquals(Material.EMERALD, seen.get(0).getCurrentItem().getType());
        Bridge.onContainerClose(alice.uuid.toString(), true, id);
    }
}
