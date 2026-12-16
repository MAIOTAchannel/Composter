package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.advancement.Advancement;
import org.bukkit.event.player.*;
import org.bukkit.inventory.ItemStack;
import org.junit.jupiter.api.Test;

/** The events of {@code Bridge.onRich} and the advancement API. */
class RichEventsTest extends Env {
    private static final int C = Bridge.CANCELLED;

    private static int[] ints(ItemStack s) {
        return Codec.encodeStack(Items.toDto(s)).ints();
    }

    private static String[] strs(ItemStack s) {
        return Codec.encodeStack(Items.toDto(s)).strs();
    }

    @Test
    void bedEnterCarriesTheResultAndTheUseBedDecision() {
        var p = join("Alice");
        var seen = listen(PlayerBedEnterEvent.class, e -> e.setUseBed(org.bukkit.event.Event.Result.ALLOW));
        double[] n = {3, 64, 4, 2, -1};
        assertEquals(0, Bridge.onRich("bed_enter", new String[] {p.uuid.toString()}, n, new int[] {1, 0}, new String[0], new Object[2]));
        assertEquals(PlayerBedEnterEvent.BedEnterResult.NOT_POSSIBLE_NOW, seen.get(0).getBedEnterResult());
        assertEquals(1, n[4]);
        listen(PlayerBedEnterEvent.class, e -> e.setUseBed(org.bukkit.event.Event.Result.DENY));
        n[3] = 0;
        Bridge.onRich("bed_enter", new String[] {p.uuid.toString()}, n, new int[] {1, 0}, new String[0], new Object[2]);
        assertEquals(0, n[4]);
    }

    @Test
    void fishCarriesTheStateAndTheExperience() {
        var p = join("Alice");
        var seen = listen(PlayerFishEvent.class, e -> e.setExpToDrop(9));
        ItemStack cod = new ItemStack(Material.COD);
        double[] n = {2, 0, 3, -1};
        int flags = Bridge.onRich("fish", new String[] {p.uuid.toString()}, n, ints(cod), strs(cod), new Object[2]);
        assertEquals(0, flags);
        assertEquals(PlayerFishEvent.State.CAUGHT_FISH, seen.get(0).getState());
        assertEquals(9, n[2]);
        assertTrue(seen.get(0).getCaught() instanceof org.bukkit.entity.Item);
        assertNotNull(seen.get(0).getHook());
        listen(PlayerFishEvent.class, e -> e.setCancelled(true));
        n[0] = 0;
        assertEquals(C, Bridge.onRich("fish", new String[] {p.uuid.toString()}, n, new int[] {1, 0}, new String[0], new Object[2]));
    }

    @Test
    void coreTeleportsKicksAndSavesReachPlugins() {
        var p = join("Alice");
        var tp = listen(PlayerTeleportEvent.class, e -> e.setTo(e.getTo().clone().add(0, 5, 0)));
        double[] n = {1, 0, 0, 0, 64, 0, 10, 64, 10};
        assertEquals(0, Bridge.onRich("teleport", new String[] {p.uuid.toString()}, n, new int[] {1, 0}, new String[0], new Object[2]));
        assertEquals(PlayerTeleportEvent.TeleportCause.ENDER_PEARL, tp.get(0).getCause());
        assertEquals(69, n[7]);

        listen(PlayerKickEvent.class, e -> e.setReason("bye"));
        String[] k = {p.uuid.toString(), "Kicked by an operator."};
        assertEquals(0, Bridge.onRich("kick", k, new double[0], new int[] {1, 0}, new String[0], new Object[2]));
        assertEquals("bye", k[1]);
        listen(PlayerKickEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onRich("kick", k, new double[0], new int[] {1, 0}, new String[0], new Object[2]));

        var saves = listen(org.bukkit.event.world.WorldSaveEvent.class);
        Bridge.onRich("world_save", new String[0], new double[] {0}, new int[] {1, 0}, new String[0], new Object[2]);
        assertEquals(1, saves.size());
    }

    @Test
    void bucketEventsCarryTheResultStack() {
        var p = join("Alice");
        ItemStack water = new ItemStack(Material.WATER_BUCKET);
        ItemStack empty = new ItemStack(Material.BUCKET);
        var empties = listen(PlayerBucketEmptyEvent.class);
        Object[] out = new Object[2];
        double[] n = {0, 1, 64, 2, 1, Items.toDto(water).item(), 1};
        assertEquals(0, Bridge.onRich("bucket", new String[] {p.uuid.toString()}, n, ints(empty), strs(empty), out));
        assertEquals(Material.WATER_BUCKET, empties.get(0).getBucket());
        assertEquals(Material.BUCKET, Items.fromDto(Codec.decodeStack((int[]) out[0], (String[]) out[1])).getType());

        var fills = listen(PlayerBucketFillEvent.class, e -> e.setCancelled(true));
        n[0] = 1;
        n[5] = Items.toDto(empty).item();
        assertEquals(C, Bridge.onRich("bucket", new String[] {p.uuid.toString()}, n, ints(water), strs(water), new Object[2]));
        assertEquals(1, fills.size());
    }

    @Test
    void advancementAndRecipeEvents() {
        var p = join("Alice");
        var done = listen(PlayerAdvancementDoneEvent.class);
        Bridge.onRich("advancement_done", new String[] {p.uuid.toString(), "minecraft:test/root"}, new double[0], new int[] {1, 0}, new String[0], new Object[2]);
        assertEquals(new NamespacedKey("minecraft", "test/root"), done.get(0).getAdvancement().getKey());
        listen(PlayerRecipeDiscoverEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onRich("recipe_discover", new String[] {p.uuid.toString(), "minecraft:stick"}, new double[0], new int[] {1, 0}, new String[0], new Object[2]));
    }

    @Test
    void aCancelledCriterionGrantIsNotRecordedAndTheApiAsksFirst() {
        var p = join("Alice");
        var player = bukkit(p);
        Advancement root = server.getAdvancement(new NamespacedKey("minecraft", "test/root"));
        var block = new java.util.concurrent.atomic.AtomicBoolean(true);
        // Spigot 26.3 names the static accessor getHandlersLists, so registerEvent refuses the class.
        var grants = listenDirect(org.bukkit.event.player.PlayerAdvancementCriterionGrantEvent.class,
                new org.bukkit.event.player.PlayerAdvancementCriterionGrantEvent(player, root, "a").getHandlers(), e -> e.setCancelled(block.get()));
        assertEquals(C, Bridge.onRich("advancement_criterion", new String[] {p.uuid.toString(), "minecraft:test/root", "a"}, new double[0], new int[] {1, 0}, new String[0], new Object[2]));
        assertEquals("a", grants.get(0).getCriterion());
        assertEquals(root, grants.get(0).getAdvancement());
        var progress = player.getAdvancementProgress(root);
        assertFalse(progress.awardCriteria("a"));
        assertEquals(2, grants.size());
        assertNull(progress.getDateAwarded("a"));
        assertFalse(progress.isDone());
        block.set(false);
        assertTrue(progress.awardCriteria("a"));
        assertFalse(progress.awardCriteria("a")); // already held: not offered again
        assertEquals(3, grants.size());
    }

    @Test
    void advancementsAreReadAndChangedThroughTheCore() {
        var p = join("Alice");
        var player = bukkit(p);
        Advancement root = server.getAdvancement(new NamespacedKey("minecraft", "test/root"));
        assertNotNull(root);
        assertNull(server.getAdvancement(new NamespacedKey("minecraft", "nope")));
        assertEquals(2, root.getCriteria().size());
        assertEquals("Root", root.getDisplay().getTitle());
        assertEquals(Material.GRASS_BLOCK, root.getDisplay().getIcon().getType());
        assertEquals(1, root.getRequirements().getRequirements().size());
        int count = 0;
        for (var it = server.advancementIterator(); it.hasNext(); it.next()) count++;
        assertEquals(2, count);

        var done = listen(PlayerAdvancementDoneEvent.class);
        var progress = player.getAdvancementProgress(root);
        assertFalse(progress.isDone());
        assertTrue(progress.awardCriteria("a"));
        assertTrue(progress.isDone()); // one criterion of the only group is enough
        // CraftBukkit fires PlayerAdvancementDoneEvent once, for the criterion that completes the advancement.
        assertEquals(1, done.size());
        assertEquals(root, done.get(0).getAdvancement());
        assertEquals(player, done.get(0).getPlayer());
        assertFalse(progress.awardCriteria("a"));
        assertEquals(1, done.size());
        assertNotNull(progress.getDateAwarded("a"));
        assertNull(progress.getDateAwarded("b"));
        assertEquals(java.util.List.of("b"), java.util.List.copyOf(progress.getRemainingCriteria()));
        progress.awardCriteria("b");
        assertEquals(1, done.size()); // already done: the second criterion completes nothing
        assertTrue(progress.revokeCriteria("b"));
        assertTrue(progress.isDone());
        assertTrue(progress.revokeCriteria("a"));
        assertFalse(progress.isDone());
        assertThrows(IllegalArgumentException.class, () -> progress.awardCriteria("zzz"));
    }

    private static double[] raidNums(int kind, int reason) {
        return new double[] {kind, 7, 10, 64, 20, 2, kind == 2 ? 1 : 0, 3, 5, 400, 1, 12.5, reason, -1, 0, 0};
    }

    @Test
    void raidEventsCarryTheRaidSnapshot() {
        var p = join("Alice");
        String who = p.uuid.toString();
        var triggers = listen(org.bukkit.event.raid.RaidTriggerEvent.class, e -> e.setCancelled(true));
        assertEquals(C, Bridge.onRich("raid", new String[] {who, ""}, raidNums(0, -1), new int[] {1, 0}, new String[0], new Object[2]));
        var raid = triggers.get(0).getRaid();
        assertEquals(2, raid.getBadOmenLevel());
        assertEquals(3, raid.getSpawnedGroups());
        assertEquals(10, raid.getLocation().getBlockX());
        assertTrue(raid.isStarted());
        raid.setBadOmenLevel(1);
        assertThrows(IllegalArgumentException.class, () -> raid.setBadOmenLevel(9));
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("raid_set ") && c.endsWith(" omen 1")));

        var finished = listen(org.bukkit.event.raid.RaidFinishEvent.class);
        Bridge.onRich("raid", new String[] {who, who}, raidNums(2, -1), new int[] {1, 0}, new String[0], new Object[2]);
        assertEquals(org.bukkit.Raid.RaidStatus.VICTORY, finished.get(0).getRaid().getStatus());
        assertEquals(1, finished.get(0).getWinners().size());
        assertTrue(finished.get(0).getRaid().getHeroes().contains(p.uuid));

        var stopped = listen(org.bukkit.event.raid.RaidStopEvent.class);
        Bridge.onRich("raid", new String[] {"", ""}, raidNums(3, 1), new int[] {1, 0}, new String[0], new Object[2]);
        assertEquals(org.bukkit.event.raid.RaidStopEvent.Reason.TIMEOUT, stopped.get(0).getReason());
    }
}
