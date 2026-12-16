package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import java.util.UUID;

import org.bukkit.GameMode;
import org.bukkit.Material;
import org.bukkit.event.Event;
import org.bukkit.event.block.Action;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockPlaceEvent;
import org.bukkit.event.entity.EntityDamageByEntityEvent;
import org.bukkit.event.entity.EntityDamageEvent;
import org.bukkit.event.entity.EntityPickupItemEvent;
import org.bukkit.event.entity.FoodLevelChangeEvent;
import org.bukkit.event.entity.ItemSpawnEvent;
import org.bukkit.event.entity.PlayerDeathEvent;
import org.bukkit.event.inventory.*;
import org.bukkit.event.player.*;
import org.bukkit.event.server.ServerCommandEvent;
import org.junit.jupiter.api.Test;

import dev.composter.bridge.Dto.Pos;

/** Every {@code Bridge.onXxx} entry point: the Bukkit event it fires and how the outcome comes back. */
class EventsTest extends Env {
    private static final int C = Bridge.CANCELLED;

    private static int[] ints(Dto.Stack s) {
        return Codec.encodeStack(s).ints();
    }

    private static String[] strs(Dto.Stack s) {
        return Codec.encodeStack(s).strs();
    }

    @Test
    void nonChestContainersMapEverySlotAndPlayerInventory() {
        var player = bukkit(join("Alice"));
        for (int size : new int[] {2, 3, 5, 9, 27}) {
            var inv = new McsInventory(server, 1, null, size, "Station", null);
            var view = new McsInventoryView(server, player, McsInventoryView.Kind.GENERIC, inv);
            assertEquals(size + 36, view.countSlots());
            for (int slot = 0; slot < size; slot++) {
                assertEquals(Dto.SlotRef.container(slot), view.ref(slot));
                assertEquals(slot, view.raw(Dto.SlotRef.container(slot)));
                assertSame(inv, view.getInventory(slot));
            }
            assertEquals(Dto.SlotRef.inv(9), view.ref(size));
            assertEquals(Dto.SlotRef.inv(0), view.ref(size + 27));
            assertEquals(size, view.raw(Dto.SlotRef.inv(9)));
            assertEquals(size + 27, view.raw(Dto.SlotRef.inv(0)));
            assertNull(view.ref(size + 36));
        }
    }

    // ---- login / join / quit ----

    @Test
    void loginAcceptedAndRefused() {
        UUID id = UUID.randomUUID();
        var seen = listen(PlayerLoginEvent.class);
        String[] io = {null};
        assertEquals(0, Bridge.onPlayerLogin(id.toString(), "Alice", 0, io));
        assertNull(io[0]);
        assertEquals("Alice", seen.get(0).getPlayer().getName());

        listen(PlayerLoginEvent.class, e -> e.disallow(PlayerLoginEvent.Result.KICK_OTHER, "no entry"));
        io[0] = null;
        Bridge.onPlayerLogin(id.toString(), "Alice", 0, io);
        assertEquals("no entry", io[0]);
    }

    @Test
    void loginRefuseInIsVisibleToPlugins() {
        var seen = listen(PlayerLoginEvent.class);
        String[] io = {"server full"};
        Bridge.onPlayerLogin(UUID.randomUUID().toString(), "Bob", 0, io);
        assertEquals(PlayerLoginEvent.Result.KICK_OTHER, seen.get(0).getResult());
        assertEquals("server full", io[0]);
    }

    @Test
    void joinAndQuitMessagesAreWritable() {
        var p = join("Alice");
        listen(PlayerJoinEvent.class, e -> assertEquals("Alice joined", e.getJoinMessage()));
        String[] io = {"Alice joined"};
        Bridge.onPlayerJoin(p.uuid.toString(), io);
        assertEquals("Alice joined", io[0]);

        listen(PlayerJoinEvent.class, e -> e.setJoinMessage("Welcome!"));
        Bridge.onPlayerJoin(p.uuid.toString(), io);
        assertEquals("Welcome!", io[0]);

        listen(PlayerQuitEvent.class, e -> e.setQuitMessage(null));
        String[] q = {"Alice left"};
        Bridge.onPlayerQuit(p.uuid.toString(), q);
        assertNull(q[0]);
    }

    // ---- chat ----

    @Test
    void chatIsDeliveredByTheBridgeAndAlwaysCancelsForTheCore() {
        var a = join("Alice");
        var b = join("Bob");
        String[] io = {"hello"};
        assertEquals(C, Bridge.onPlayerChat(a.uuid.toString(), io));
        assertEquals("hello", io[0]);
        assertTrue(fake.messages.contains("Alice: <Alice> hello"));
        assertTrue(fake.messages.contains("Bob: <Alice> hello"));
        assertEquals(1, fake.console.size());
        assertNotNull(b);
    }

    @Test
    void chatPluginCanRewriteAndCancel() {
        var a = join("Alice");
        listen(AsyncPlayerChatEvent.class, e -> e.setMessage(e.getMessage().toUpperCase()));
        String[] io = {"hey"};
        Bridge.onPlayerChat(a.uuid.toString(), io);
        assertEquals("HEY", io[0]);
        assertTrue(fake.messages.contains("Alice: <Alice> HEY"));

        fake.messages.clear();
        listen(AsyncPlayerChatEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onPlayerChat(a.uuid.toString(), io));
        assertTrue(fake.messages.isEmpty());
    }

    // ---- movement ----

    @Test
    void moveCancelAndRewrite() {
        var p = join("Alice");
        listen(PlayerMoveEvent.class, e -> {
            if (e.getTo().getX() > 10) e.setCancelled(true);
            else e.setTo(e.getTo().clone().add(0, 1, 0));
        });
        double[] d = {0, 64, 0, 0, 0, 1, 64, 2, 30, 40};
        assertEquals(0, Bridge.onPlayerMove(p.uuid.toString(), d));
        assertArrayEquals(new double[] {1, 65, 2, 30, 40}, java.util.Arrays.copyOfRange(d, 5, 10), 1e-4);
        d[5] = 11;
        assertEquals(C, Bridge.onPlayerMove(p.uuid.toString(), d));
    }

    @Test
    void sneakAndSprintToggles() {
        var p = join("Alice");
        var sn = listen(PlayerToggleSneakEvent.class);
        var sp = listen(PlayerToggleSprintEvent.class);
        Bridge.onPlayerToggleSneak(p.uuid.toString(), true);
        Bridge.onPlayerToggleSprint(p.uuid.toString(), false);
        assertTrue(sn.get(0).isSneaking());
        assertFalse(sp.get(0).isSprinting());
    }

    // ---- interaction / blocks ----

    @Test
    void interactMapsActionsAndDeniedResultCancels() {
        var p = join("Alice");
        p.inv[0] = st(Material.DIAMOND_SWORD, 1);
        var seen = listen(PlayerInteractEvent.class);
        assertEquals(0, Bridge.onPlayerInteract(p.uuid.toString(), 1, 0, true, 3, 70, 5, 1));
        PlayerInteractEvent e = seen.get(0);
        assertEquals(Action.RIGHT_CLICK_BLOCK, e.getAction());
        assertEquals(Material.DIAMOND_SWORD, e.getItem().getType());
        assertEquals(70, e.getClickedBlock().getY());
        assertEquals(org.bukkit.block.BlockFace.UP, e.getBlockFace());

        listen(PlayerInteractEvent.class, ev -> ev.setUseInteractedBlock(Event.Result.DENY));
        assertEquals(C, Bridge.onPlayerInteract(p.uuid.toString(), 0, 0, true, 3, 70, 5, 2));
        assertEquals(0, Bridge.onPlayerInteract(p.uuid.toString(), 2, 0, false, 0, 0, 0, -1));
        assertEquals(Action.LEFT_CLICK_AIR, seen.get(seen.size() - 1).getAction());
        assertNull(seen.get(seen.size() - 1).getClickedBlock());
    }

    @Test
    void blockBreakDropItemsAndCancel() {
        var p = join("Alice");
        int stone = BlockIds.defaultState(Material.STONE);
        List<Material> typeDuring = new java.util.ArrayList<>();
        listen(BlockBreakEvent.class, e -> typeDuring.add(e.getBlock().getType()));
        assertEquals(Bridge.FLAG, Bridge.onBlockBreak(p.uuid.toString(), 1, 64, 1, stone, true));
        assertEquals(List.of(Material.STONE), typeDuring, "the block reports the state the event carries");
        assertEquals(0, Bridge.onBlockBreak(p.uuid.toString(), 1, 64, 1, stone, false));
        listen(BlockBreakEvent.class, e -> {
            e.setDropItems(false);
            e.setCancelled(true);
        });
        assertEquals(C, Bridge.onBlockBreak(p.uuid.toString(), 1, 64, 1, stone, true));
    }

    @Test
    void blockPlaceStateRoundTripsAndCanBuildCancels() {
        var p = join("Alice");
        int stone = BlockIds.defaultState(Material.STONE);
        int dirt = BlockIds.defaultState(Material.DIRT);
        int[] io = {-1};
        assertEquals(0, Bridge.onBlockPlace(p.uuid.toString(), 2, 64, 2, stone, 0, 0, io));
        assertEquals(stone, io[0]);

        listen(BlockPlaceEvent.class, e -> {
            assertEquals(Material.STONE, e.getBlockPlaced().getType());
            e.getBlockPlaced().setType(Material.DIRT);
        });
        assertEquals(0, Bridge.onBlockPlace(p.uuid.toString(), 2, 64, 2, stone, 0, 0, io));
        assertEquals(dirt, io[0]);
        assertTrue(fake.blocks.isEmpty(), "block events change only the outcome cell, not the world");

        listen(BlockPlaceEvent.class, e -> e.setBuild(false));
        assertEquals(C, Bridge.onBlockPlace(p.uuid.toString(), 2, 64, 2, stone, 0, 0, io));
    }

    // ---- commands ----

    @Test
    void commandHandledByPluginCommandOrEvent() {
        var p = join("Alice");
        assertEquals(0, Bridge.onCommand(p.uuid.toString(), "nosuch"));
        var pre = listen(PlayerCommandPreprocessEvent.class);
        listen(PlayerCommandPreprocessEvent.class, e -> {
            if (e.getMessage().startsWith("/eat")) e.setCancelled(true);
        });
        assertEquals(Bridge.HANDLED, Bridge.onCommand(p.uuid.toString(), "eat now"));
        assertEquals("/eat now", pre.get(pre.size() - 1).getMessage());

        var con = listen(ServerCommandEvent.class, e -> e.setCancelled(true));
        assertEquals(Bridge.HANDLED, Bridge.onCommand(null, "say hi"));
        assertEquals("say hi", con.get(0).getCommand());
    }

    // ---- items ----

    @Test
    void itemSpawnDropPickup() {
        var p = join("Alice");
        var spawn = listen(ItemSpawnEvent.class);
        var s = st(Material.APPLE, 3);
        assertEquals(0, Bridge.onItemSpawn(ints(s), strs(s), 1, 2, 3));
        assertEquals(Material.APPLE, spawn.get(0).getEntity().getItemStack().getType());
        assertEquals(3, spawn.get(0).getEntity().getItemStack().getAmount());
        listen(ItemSpawnEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onItemSpawn(ints(s), strs(s), 1, 2, 3));

        var drop = listen(PlayerDropItemEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onPlayerDropItem(p.uuid.toString(), ints(s), strs(s)));
        assertEquals(3, drop.get(0).getItemDrop().getItemStack().getAmount());

        int id = fake.spawnItem(new Pos(0, 64, 0), st(Material.APPLE, 5), new Dto.Vel(0, 0, 0));
        var pick = listen(EntityPickupItemEvent.class);
        assertEquals(0, Bridge.onPlayerPickupItem(p.uuid.toString(), id, ints(s), strs(s)));
        assertEquals(2, pick.get(0).getRemaining());
        listen(EntityPickupItemEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onPlayerPickupItem(p.uuid.toString(), id, ints(s), strs(s)));
        assertEquals(0, Bridge.onPlayerPickupItem(p.uuid.toString(), 424242, ints(s), strs(s)));
    }

    @Test
    void consumeCancel() {
        var p = join("Alice");
        var s = st(Material.BREAD, 1);
        var seen = listen(PlayerItemConsumeEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onPlayerItemConsume(p.uuid.toString(), ints(s), strs(s)));
        assertEquals(Material.BREAD, seen.get(0).getItem().getType());
    }

    // ---- health ----

    @Test
    void damageAmountIsWritable() {
        var a = join("Alice");
        var b = join("Bob");
        var seen = listen(EntityDamageEvent.class, e -> e.setDamage(2.5));
        double[] io = {6};
        assertEquals(0, Bridge.onPlayerDamage(a.uuid.toString(), 0, null, io));
        assertEquals(2.5, io[0], 1e-9);
        assertEquals(EntityDamageEvent.DamageCause.FALL, seen.get(0).getCause());
        assertFalse(seen.get(0) instanceof EntityDamageByEntityEvent);

        io[0] = 6;
        Bridge.onPlayerDamage(a.uuid.toString(), 3, b.uuid.toString(), io);
        EntityDamageEvent last = seen.get(seen.size() - 1);
        assertInstanceOf(EntityDamageByEntityEvent.class, last);
        assertEquals("Bob", ((EntityDamageByEntityEvent) last).getDamager().getName());

        assertEquals(0, Bridge.onPlayerDamage(a.uuid.toString(), 6, null, io));
        assertEquals(EntityDamageEvent.DamageCause.DROWNING, seen.get(seen.size() - 1).getCause());

        listen(EntityDamageEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onPlayerDamage(a.uuid.toString(), 5, null, io));
    }

    @Test
    void deathMessageAndKeepInventory() {
        var p = join("Alice");
        p.inv[0] = st(Material.APPLE, 2);
        var seen = listen(PlayerDeathEvent.class);
        String[] io = {"Alice died"};
        assertEquals(0, Bridge.onPlayerDeath(p.uuid.toString(), false, io));
        assertEquals("Alice died", io[0]);
        assertEquals(1, seen.get(0).getDrops().size());
        assertEquals(Bridge.FLAG, Bridge.onPlayerDeath(p.uuid.toString(), true, io));

        listen(PlayerDeathEvent.class, e -> {
            e.setDeathMessage("");
            e.setKeepInventory(!e.getKeepInventory());
        });
        assertEquals(Bridge.FLAG, Bridge.onPlayerDeath(p.uuid.toString(), false, io));
        assertNull(io[0]);
        assertEquals(0, Bridge.onPlayerDeath(p.uuid.toString(), true, io));
    }

    @Test
    void respawnPositionIsWritable() {
        var p = join("Alice");
        listen(PlayerRespawnEvent.class, e -> e.setRespawnLocation(e.getRespawnLocation().add(1, 2, 3)));
        double[] io = {10, 64, 10};
        assertEquals(0, Bridge.onPlayerRespawn(p.uuid.toString(), new int[] {0, 0, 0}, io));
        assertArrayEquals(new double[] {11, 66, 13}, io, 1e-9);
    }

    @Test
    void theServerHasThreeWorlds() {
        var worlds = server.getWorlds();
        assertEquals(3, worlds.size());
        assertEquals(org.bukkit.World.Environment.NORMAL, worlds.get(0).getEnvironment());
        assertEquals(org.bukkit.World.Environment.NETHER, worlds.get(1).getEnvironment());
        assertEquals(org.bukkit.World.Environment.THE_END, worlds.get(2).getEnvironment());
        assertSame(worlds.get(1), server.getWorld("world_nether"));
        assertEquals(0, worlds.get(1).getMinHeight());
    }

    @Test
    void portalEventCanChangeTheDestinationOrCancel() {
        var p = join("Alice");
        listen(PlayerPortalEvent.class, e -> {
            assertEquals(org.bukkit.World.Environment.NETHER, e.getTo().getWorld().getEnvironment());
            assertEquals(PlayerTeleportEvent.TeleportCause.NETHER_PORTAL, e.getCause());
            e.setTo(e.getTo().add(1, 0, 0));
        });
        double[] io = {80, 64, 160, 10, 64, 20};
        assertEquals(0, Bridge.onPlayerPortal(p.uuid.toString(), new int[] {0, 1}, io));
        assertEquals(11, io[3], 1e-9);
        listen(PlayerPortalEvent.class, e -> e.setCancelled(true));
        assertEquals(Bridge.CANCELLED, Bridge.onPlayerPortal(p.uuid.toString(), new int[] {0, 1}, io));
    }

    @Test
    void changedWorldNamesTheOldWorld() {
        var p = join("Alice");
        var seen = new java.util.ArrayList<org.bukkit.World>();
        listen(PlayerChangedWorldEvent.class, e -> seen.add(e.getFrom()));
        assertEquals(0, Bridge.onPlayerChangedWorld(p.uuid.toString(), 1));
        assertEquals(1, seen.size());
        assertEquals(org.bukkit.World.Environment.NETHER, seen.get(0).getEnvironment());
    }

    @Test
    void expChangeAmountWritable() {
        var p = join("Alice");
        var seen = listen(PlayerExpChangeEvent.class);
        int[] io = {5};
        assertEquals(0, Bridge.onPlayerExpChange(p.uuid.toString(), io));
        assertEquals(5, io[0]);
        assertEquals(5, seen.get(0).getAmount());
        listen(PlayerExpChangeEvent.class, e -> e.setAmount(e.getAmount() * 3));
        Bridge.onPlayerExpChange(p.uuid.toString(), io);
        assertEquals(15, io[0]);
    }

    @Test
    void levelChangeCarriesOldAndNew() {
        var p = join("Alice");
        var seen = listen(PlayerLevelChangeEvent.class);
        assertEquals(0, Bridge.onPlayerLevelChange(p.uuid.toString(), 4, 7));
        assertEquals(4, seen.get(0).getOldLevel());
        assertEquals(7, seen.get(0).getNewLevel());
    }

    @Test
    void playerExperienceMethodsUseTheCore() {
        var p = join("Alice");
        var player = bukkit(p);
        assertEquals(0, player.getLevel());
        assertEquals(0f, player.getExp());
        assertEquals(0, player.getTotalExperience());
        player.setLevel(12);
        assertEquals(12, player.getLevel());
        player.setExp(0.5f);
        assertEquals(0.5f, player.getExp());
        player.setTotalExperience(300);
        assertEquals(300, player.getTotalExperience());
        assertEquals(12, player.getLevel());
        assertEquals(0.5f, player.getExp());
        assertEquals(31, player.getExpToLevel());
        player.setLevel(20);
        assertEquals(62, player.getExpToLevel());
        player.setLevel(40);
        assertEquals(202, player.getExpToLevel());
        player.giveExp(7);
        player.giveExpLevels(2);
        assertTrue(fake.calls.contains("giveExp 7"));
        assertTrue(fake.calls.contains("giveExpLevels 2"));
        assertThrows(IllegalArgumentException.class, () -> player.setExp(1.5f));
        assertThrows(IllegalArgumentException.class, () -> player.setLevel(-1));
    }

    @Test
    void foodLevelWritableAndClamped() {
        var p = join("Alice");
        listen(FoodLevelChangeEvent.class, e -> e.setFoodLevel(e.getFoodLevel() + 100));
        int[] io = {5};
        assertEquals(0, Bridge.onFoodLevelChange(p.uuid.toString(), io));
        assertEquals(20, io[0]);
        listen(FoodLevelChangeEvent.class, e -> e.setFoodLevel(-9));
        Bridge.onFoodLevelChange(p.uuid.toString(), io);
        assertEquals(0, io[0]);
        listen(FoodLevelChangeEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onFoodLevelChange(p.uuid.toString(), io));
    }

    @Test
    void heldSlotAndGameMode() {
        var p = join("Alice");
        var held = listen(PlayerItemHeldEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onPlayerHeldSlot(p.uuid.toString(), 0, 4));
        assertEquals(4, held.get(0).getNewSlot());
        var gm = listen(PlayerGameModeChangeEvent.class);
        assertEquals(0, Bridge.onPlayerGameMode(p.uuid.toString(), 3));
        assertEquals(GameMode.SPECTATOR, gm.get(0).getNewGameMode());
        listen(PlayerGameModeChangeEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onPlayerGameMode(p.uuid.toString(), 1));
    }

    @Test
    void openAnvilViewReadsAndWritesLiveState() {
        var fp = join("Alice");
        var p = bukkit(fp);
        long id = fake.createContainer(1, "Anvil");
        assertTrue(fake.openContainer(fp.uuid, id));
        fake.anvils.put(id, new int[] {3, 1, 40});
        var view = (org.bukkit.inventory.view.AnvilView) p.getOpenInventory();
        assertEquals("Blade", view.getRenameText());
        view.setMaximumRepairCost(50);
        view.setRepairCost(12);
        view.getTopInventory().setRepairCostAmount(2);
        assertArrayEquals(new int[] {12, 2, 50}, fake.anvils.get(id));
        fake.anvils.remove(id);
        assertThrows(IllegalStateException.class, view::getRepairCost);
    }

    @Test
    void prepareAnvilReturnsResultAndCosts() {
        var p = join("Alice");
        long id = fake.createContainer(1, "Anvil");
        assertTrue(fake.openContainer(p.uuid, id));
        var seen = listen(org.bukkit.event.inventory.PrepareAnvilEvent.class, e -> {
            assertSame(e.getView(), e.getView().getPlayer().getOpenInventory());
            assertEquals("Blade", e.getView().getRenameText());
            assertNull(e.getResult());
            e.getView().setRepairCost(7);
            e.getInventory().setRepairCostAmount(2);
            e.getView().setMaximumRepairCost(50);
            e.setResult(new org.bukkit.inventory.ItemStack(Material.DIAMOND, 1));
        });
        var packed = Codec.encodeStack(null);
        int[] costs = {1, 0, 40};
        Object[] out = new Object[2];
        assertEquals(0, Bridge.onPrepareAnvil(p.uuid.toString(), "Blade", costs, packed.ints(), packed.strs(), out));
        assertEquals(1, seen.size());
        assertArrayEquals(new int[] {7, 2, 50}, costs);
        assertEquals(Material.DIAMOND, Items.fromDto(Codec.decodeStack((int[])out[0], (String[])out[1])).getType());
    }

    @Test
    void openEnchantingViewReadsAndWritesLiveOffers() {
        var fp = join("Alice");
        var p = bukkit(fp);
        long id = fake.createContainer(1, "Enchanting");
        assertTrue(fake.openContainer(fp.uuid, id));
        var enchant = McsEnchantment.all().get(0);
        fake.enchanting.put(id, new int[] {123, 10, enchant.id(), 1, 0, -1, -1, 0, -1, -1});
        var view = (org.bukkit.inventory.view.EnchantmentView) p.getOpenInventory();
        assertEquals(123, view.getEnchantmentSeed());
        assertEquals(10, view.getOffers()[0].getCost());
        var changed = view.getOffers();
        changed[0] = new org.bukkit.enchantments.EnchantmentOffer(enchant, 2, 17);
        view.setOffers(changed);
        assertEquals(17, view.getOffers()[0].getCost());
        assertEquals(2, view.getOffers()[0].getEnchantmentLevel());
        fake.enchanting.remove(id);
        assertThrows(IllegalStateException.class, view::getOffers);
    }

    @Test
    void eventInventoryViewIsScopedAndDoesNotOutliveTheContainer() {
        var fakePlayer = join("Alice");
        var p = bukkit(fakePlayer);
        long container = fake.createContainer(1, "Enchanting");
        assertTrue(fake.openContainer(fakePlayer.uuid, container));
        var original = p.getOpenInventory();
        var outer = p.getOpenInventory();
        var inner = p.getOpenInventory();
        p.withEventInventoryView(container, outer, () -> {
            assertSame(outer, p.getOpenInventory());
            p.withEventInventoryView(container, inner, () -> assertSame(inner, p.getOpenInventory()));
            assertSame(outer, p.getOpenInventory());
            p.closeInventory();
            assertNotSame(outer, p.getOpenInventory());
        });
        assertNotSame(original, p.getOpenInventory());
        assertNotSame(outer, p.getOpenInventory());
    }

    @Test
    void prepareEnchantReturnsOffersAndCancellation() {
        var p = join("Alice");
        long container = fake.createContainer(1, "Enchanting");
        assertTrue(fake.openContainer(p.uuid, container));
        assertTrue(fake.setContainerSlot(container, 0, st(Material.STONE, 1)));
        var enchant = McsEnchantment.all().get(0);
        var seen = listen(org.bukkit.event.enchantment.PrepareItemEnchantEvent.class, e -> {
            assertTrue(e.isCancelled());
            assertEquals(15, e.getEnchantmentBonus());
            assertEquals(123, e.getView().getEnchantmentSeed());
            assertSame(e.getView(), e.getEnchanter().getOpenInventory());
            assertEquals(Material.STONE, e.getView().getTopInventory().getItem().getType());
            e.setCancelled(false);
            e.getOffers()[0] = new org.bukkit.enchantments.EnchantmentOffer(enchant, 2, 12);
        });
        double[] n = {4, 64, 5, 15, 123, 1, 0, -1, -1, 0, -1, -1, 0, -1, -1};
        assertEquals(0, Bridge.onEvent("prepare_enchant", new String[] {p.uuid.toString()}, n));
        assertEquals(1, seen.size());
        assertEquals(12, (int)n[6]);
        assertEquals(enchant.id(), (int)n[7]);
        assertEquals(2, (int)n[8]);
    }

    @Test
    void enchantItemEventReturnsPluginChangesAndCancellation() {
        var p = join("Alice");
        long container = fake.createContainer(1, "Enchanting");
        assertTrue(fake.openContainer(p.uuid, container));
        assertTrue(fake.setContainerSlot(container, 0, st(Material.DIAMOND_SWORD, 1)));
        var available = McsEnchantment.all();
        var first = available.get(0);
        var replacement = available.get(1);
        var seen = listen(org.bukkit.event.enchantment.EnchantItemEvent.class, e -> {
            assertEquals(Material.DIAMOND_SWORD, e.getItem().getType());
            assertEquals(4, e.getEnchantBlock().getX());
            assertEquals(2, e.whichButton());
            assertEquals(30, e.getExpLevelCost());
            e.setExpLevelCost(37);
            e.getEnchantsToAdd().clear();
            e.getEnchantsToAdd().put(replacement, 2);
        });
        double[] n = new double[520];
        n[0] = 4; n[1] = 64; n[2] = 5; n[3] = 2; n[4] = 30;
        n[5] = first.id(); n[6] = 1; n[7] = 1; n[8] = first.id(); n[9] = 1;
        assertEquals(0, Bridge.onEvent("enchant_item", new String[] {p.uuid.toString()}, n));
        assertEquals(1, seen.size());
        assertEquals(37, (int)n[4]);
        assertEquals(1, (int)n[7]);
        assertEquals(replacement.id(), (int)n[8]);
        assertEquals(2, (int)n[9]);
        listen(org.bukkit.event.enchantment.EnchantItemEvent.class, e -> e.setCancelled(true));
        n[4] = 30;
        assertEquals(C, Bridge.onEvent("enchant_item", new String[] {p.uuid.toString()}, n));
    }

    // ---- windows ----

    @Test
    void containerOpenAndClose() {
        var p = join("Alice");
        long id = fake.addBlockContainer(5, 64, 5, 3);
        var open = listen(InventoryOpenEvent.class);
        assertEquals(0, Bridge.onContainerOpen(p.uuid.toString(), 0, 3, 5, 64, 5));
        assertEquals(27, open.get(0).getInventory().getSize());
        assertEquals(0, Bridge.onContainerOpen(p.uuid.toString(), 1, 0, 0, 0, 0));
        assertEquals(InventoryType.WORKBENCH, open.get(1).getView().getType());

        var close = listen(InventoryCloseEvent.class);
        assertEquals(0, Bridge.onContainerClose(p.uuid.toString(), true, id));
        assertEquals(27, close.get(0).getInventory().getSize());
        Bridge.onContainerOpen(p.uuid.toString(), 1, 0, 0, 0, 0);
        assertEquals(0, Bridge.onContainerClose(p.uuid.toString(), false, -1));
        assertEquals(InventoryType.WORKBENCH, close.get(1).getView().getType());
        Bridge.onContainerClose(p.uuid.toString(), false, -1);
        assertEquals(InventoryType.CRAFTING, close.get(2).getView().getType());

        listen(InventoryOpenEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onContainerOpen(p.uuid.toString(), 1, 0, 0, 0, 0));
    }

    private InventoryClickEvent click(FakeBackend.P p, int... op) {
        var seen = listen(InventoryClickEvent.class);
        Bridge.onInventoryAction(p.uuid.toString(), op, ints(null), strs(null));
        return seen.get(seen.size() - 1);
    }

    @Test
    void inventoryOpMappingToClickEvents() {
        var p = join("Alice");
        p.inv[9] = st(Material.STONE, 8);
        p.cursor = st(Material.STONE, 4);
        // Move slot -> cursor
        var e = click(p, 0, 1, 9, 0, 0, 8);
        assertEquals(InventoryAction.PICKUP_ALL, e.getAction());
        assertEquals(ClickType.LEFT, e.getClick());
        assertEquals(9, e.getSlot());
        e = click(p, 0, 1, 9, 0, 0, 4);
        assertEquals(InventoryAction.PICKUP_HALF, e.getAction());
        assertEquals(ClickType.RIGHT, e.getClick());
        e = click(p, 0, 1, 9, 0, 0, 3);
        assertEquals(InventoryAction.PICKUP_SOME, e.getAction());
        // Move cursor -> slot
        e = click(p, 0, 0, 0, 1, 9, 4);
        assertEquals(InventoryAction.PLACE_ALL, e.getAction());
        e = click(p, 0, 0, 0, 1, 9, 1);
        assertEquals(InventoryAction.PLACE_ONE, e.getAction());
        assertEquals(ClickType.RIGHT, e.getClick());
        e = click(p, 0, 0, 0, 1, 9, 3);
        assertEquals(InventoryAction.PLACE_SOME, e.getAction());
        // Move slot -> slot is shift click
        e = click(p, 0, 1, 9, 1, 20, 8);
        assertEquals(InventoryAction.MOVE_TO_OTHER_INVENTORY, e.getAction());
        assertEquals(ClickType.SHIFT_LEFT, e.getClick());
        // Swap
        e = click(p, 1, 0, 0, 1, 9);
        assertEquals(InventoryAction.SWAP_WITH_CURSOR, e.getAction());
        e = click(p, 1, 1, 9, 1, 2);
        assertEquals(InventoryAction.HOTBAR_SWAP, e.getAction());
        assertEquals(ClickType.NUMBER_KEY, e.getClick());
        assertEquals(2, e.getHotbarButton());
        e = click(p, 1, 1, 9, 1, 40);
        assertEquals(ClickType.SWAP_OFFHAND, e.getClick());
        e = click(p, 1, 1, 10, 1, 20);
        assertEquals(InventoryAction.UNKNOWN, e.getAction());
        // Drop
        e = click(p, 2, 1, 9, 1);
        assertEquals(InventoryAction.DROP_ONE_SLOT, e.getAction());
        assertEquals(ClickType.DROP, e.getClick());
        e = click(p, 2, 1, 9, 8);
        assertEquals(InventoryAction.DROP_ALL_SLOT, e.getAction());
        assertEquals(ClickType.CONTROL_DROP, e.getClick());
        e = click(p, 2, 0, 0, 4);
        assertEquals(InventoryAction.DROP_ALL_CURSOR, e.getAction());
        assertEquals(org.bukkit.inventory.InventoryView.OUTSIDE, e.getRawSlot());
        e = click(p, 2, 0, 0, 1);
        assertEquals(InventoryAction.DROP_ONE_CURSOR, e.getAction());
    }

    @Test
    void inventoryCraftAndCreativeAndCancel() {
        var p = join("Alice");
        var result = st(Material.CRAFTING_TABLE, 1);
        var craft = listen(CraftItemEvent.class);
        assertEquals(0, Bridge.onInventoryAction(p.uuid.toString(), new int[] {3, 1, 0, 0, 0}, ints(result), strs(result)));
        assertEquals(Material.CRAFTING_TABLE, craft.get(0).getRecipe().getResult().getType());
        assertEquals(ClickType.LEFT, craft.get(0).getClick());
        Bridge.onInventoryAction(p.uuid.toString(), new int[] {3, 1, 1, 1, 4}, ints(result), strs(result));
        assertEquals(ClickType.SHIFT_LEFT, craft.get(1).getClick());

        var creative = listen(InventoryCreativeEvent.class, e -> e.setCancelled(true));
        var item = st(Material.DIAMOND, 64);
        assertEquals(C, Bridge.onInventoryAction(p.uuid.toString(), new int[] {4, 1, 12, 1}, ints(item), strs(item)));
        assertEquals(Material.DIAMOND, creative.get(0).getCursor().getType());
        assertEquals(12, creative.get(0).getSlot());
        Bridge.onInventoryAction(p.uuid.toString(), new int[] {4, 1, 12, 0}, ints(null), strs(null));
        assertTrue(creative.get(1).getCursor().getType().isAir());
    }

    @Test
    void handlerExceptionYieldsNegativeOneAndLeavesOutputsUntouched() {
        var p = join("Alice");
        listen(FoodLevelChangeEvent.class, e -> {
            e.setFoodLevel(3);
            throw new RuntimeException("boom");
        });
        int[] io = {7};
        // Bukkit's plugin manager logs the handler failure and carries on with the event
        Bridge.onFoodLevelChange(p.uuid.toString(), io);
        assertEquals(3, io[0]);
        // an unknown player is the bridge's own failure: logged, -1, untouched
        assertEquals(-1, Bridge.onFoodLevelChange(UUID.randomUUID().toString(), io));
        assertEquals(3, io[0]);
        assertEquals(-1, Bridge.onBlockBreak(UUID.randomUUID().toString(), 0, 64, 0, 1, true));
        String[] deathIo = {"fell"};
        assertEquals(-1, Bridge.onPlayerDeath(UUID.randomUUID().toString(), true, deathIo));
        assertEquals("fell", deathIo[0]);
    }
}
