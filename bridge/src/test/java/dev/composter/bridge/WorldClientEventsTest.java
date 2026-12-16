package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.GameEvent;
import org.bukkit.Material;
import org.bukkit.event.player.PlayerChangedMainHandEvent;
import org.bukkit.event.player.PlayerExpCooldownChangeEvent;
import org.bukkit.event.player.PlayerHideEntityEvent;
import org.bukkit.event.player.PlayerInputEvent;
import org.bukkit.event.player.PlayerRecipeBookClickEvent;
import org.bukkit.event.player.PlayerRecipeBookSettingsChangeEvent;
import org.bukkit.event.player.PlayerRegisterChannelEvent;
import org.bukkit.event.player.PlayerShowEntityEvent;
import org.bukkit.event.player.PlayerUnregisterChannelEvent;
import org.bukkit.event.player.PlayerVelocityEvent;
import org.bukkit.event.vehicle.VehicleBlockCollisionEvent;
import org.bukkit.event.vehicle.VehicleEntityCollisionEvent;
import org.bukkit.event.vehicle.VehicleUpdateEvent;
import org.bukkit.event.world.ChunkPopulateEvent;
import org.bukkit.event.world.EntitiesLoadEvent;
import org.bukkit.event.world.EntitiesUnloadEvent;
import org.bukkit.event.world.GenericGameEvent;
import org.bukkit.event.world.TimeSkipEvent;
import org.bukkit.inventory.MainHand;
import org.junit.jupiter.api.Test;

/** The world and client-report events of {@code WorldClientEvents} and the API calls that fire them. */
class WorldClientEventsTest extends Env {
    private static final int C = Bridge.CANCELLED;

    private int rich(String kind, String[] s, double[] n, List<Dto.Stack> stacks, Object[] out) {
        Codec.Packed packed = Codec.encodeStacks(stacks);
        return Bridge.onRich(kind, s, n, packed.ints(), packed.strs(), out);
    }

    private int rich(String kind, String[] s, double[] n) {
        return rich(kind, s, n, new ArrayList<>(), new Object[2]);
    }

    @Test
    void timeSkipsCarryTheReasonAndTheAmountComesBack() {
        var seen = listen(TimeSkipEvent.class, e -> e.setSkipAmount(e.getSkipAmount() / 2));
        double[] n = {0, 100};
        assertEquals(0, rich("time_skip", new String[0], n));
        assertEquals(TimeSkipEvent.SkipReason.COMMAND, seen.get(0).getSkipReason());
        assertEquals(100, seen.get(0).getSkipAmount() * 2);
        assertEquals(50, n[1], "setSkipAmount is read back");
        n = new double[] {2, 6000};
        rich("time_skip", new String[0], n);
        assertEquals(TimeSkipEvent.SkipReason.NIGHT_SKIP, seen.get(1).getSkipReason());
    }

    @Test
    void aCancelledTimeSkipIsReported() {
        listen(TimeSkipEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("time_skip", new String[0], new double[] {0, 5}));
    }

    @Test
    void settingTheWorldTimeThroughTheApiIsACustomSkipThePluginMayShorten() {
        var world = server.getWorlds().get(0);
        long start = world.getFullTime();
        var seen = listen(TimeSkipEvent.class, e -> e.setSkipAmount(10));
        world.setFullTime(start + 500);
        assertEquals(TimeSkipEvent.SkipReason.CUSTOM, seen.get(0).getSkipReason());
        assertEquals(start + 10, world.getFullTime());
        listen(TimeSkipEvent.class, e -> e.setCancelled(true));
        world.setFullTime(start + 900);
        assertEquals(start + 10, world.getFullTime(), "cancelled");
    }

    @Test
    void aNewChunkIsPopulatedBeforeItIsLoaded() {
        var order = new ArrayList<String>();
        listen(ChunkPopulateEvent.class, e -> order.add("populate " + e.getChunk().getX()));
        listen(org.bukkit.event.world.ChunkLoadEvent.class, e -> order.add("load " + e.getChunk().getX() + " " + e.isNewChunk()));
        var world = (McsWorld) server.getWorlds().get(0);
        world.fireLoad(7, 3, true);
        world.fireLoad(8, 3, false);
        assertEquals(List.of("populate 7", "load 7 true", "load 8 false"), order);
    }

    @Test
    void chunkEntitiesAreListedWhenTheyLoadAndUnload() {
        int pig = fake.addWorldEntity("minecraft:pig", true);
        int cow = fake.addWorldEntity("minecraft:cow", true);
        var loads = listen(EntitiesLoadEvent.class);
        var unloads = listen(EntitiesUnloadEvent.class);
        rich("entities_load", new String[0], new double[] {0, 2, 3, pig, cow});
        rich("entities_unload", new String[0], new double[] {0, 2, 3, cow, 9999});
        assertEquals(2, loads.get(0).getEntities().size());
        assertEquals(2, loads.get(0).getChunk().getX());
        assertEquals(3, loads.get(0).getChunk().getZ());
        assertEquals(1, unloads.get(0).getEntities().size(), "an entity that is gone is left out");
        // No entity, no event.
        rich("entities_load", new String[0], new double[] {0, 2, 3});
        assertEquals(1, loads.size());
    }

    @Test
    void gameEventsReachPluginsWithTheirRadiusAndCanBeCancelled() {
        var seen = listen(GenericGameEvent.class, e -> {
            e.setRadius(4);
            e.setCancelled(true);
        });
        double[] n = {0, 4.5, 64, 2.5, 16};
        assertEquals(C, rich("game_event", new String[] {"minecraft:block_place", ""}, n));
        assertSame(GameEvent.BLOCK_PLACE, seen.get(0).getEvent());
        assertEquals(4, seen.get(0).getLocation().getBlockX());
        assertNull(seen.get(0).getEntity());
        assertEquals(4, n[4], "the radius comes back");
        assertEquals(0, rich("game_event", new String[] {"minecraft:no_such_event", ""}, new double[] {0, 0, 0, 0, 16}));
    }

    @Test
    void lootRollsAreOfferedToPluginsWhichMayReplaceOrCancelThem() {
        var alice = join("Alice");
        fake.setBlock(1, 64, 1, BlockIds.defaultState(Material.CHEST));
        var seen = listen(org.bukkit.event.world.LootGenerateEvent.class, e -> {
            assertTrue(e.getLoot().size() >= 1);
            e.setLoot(List.of(new org.bukkit.inventory.ItemStack(Material.DIAMOND, 5)));
        });
        Object[] out = new Object[2];
        int flags = rich("loot_generate", new String[] {"minecraft:chests/simple_dungeon", alice.uuid.toString()},
                new double[] {0, 1, 64, 1}, List.of(st(Material.COAL, 3), st(Material.BREAD, 1)), out);
        assertEquals(0, flags);
        assertEquals("minecraft:chests/simple_dungeon", seen.get(0).getLootTable().getKey().toString());
        assertSame(bukkit(alice), seen.get(0).getEntity());
        assertFalse(seen.get(0).isPlugin());
        var back = Codec.decodeStacks((int[]) out[0], (String[]) out[1]);
        assertEquals(1, back.size());
        assertEquals(5, back.get(0).count());
        listen(org.bukkit.event.world.LootGenerateEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("loot_generate", new String[] {"minecraft:chests/simple_dungeon", ""},
                new double[] {0, 1, 64, 1}, List.of(st(Material.COAL, 3)), new Object[2]));
    }

    @Test
    void theMainHandIsRecordedAndOnlyALaterChangeIsAnEvent() {
        var alice = join("Alice");
        var seen = listen(PlayerChangedMainHandEvent.class);
        String[] who = {alice.uuid.toString()};
        assertEquals(MainHand.RIGHT, bukkit(alice).getMainHand());
        rich("main_hand_change", who, new double[] {1, 1});
        assertTrue(seen.isEmpty(), "the join state is no change");
        assertEquals(MainHand.LEFT, bukkit(alice).getMainHand());
        rich("main_hand_change", who, new double[] {0});
        assertEquals(MainHand.RIGHT, seen.get(0).getMainHand());
        assertEquals(MainHand.RIGHT, bukkit(alice).getMainHand());
    }

    @Test
    void inputBitsBecomeTheInputOfThePlayer() {
        var alice = join("Alice");
        var seen = listen(PlayerInputEvent.class);
        rich("player_input", new String[] {alice.uuid.toString()}, new double[] {1 | 4 | 32});
        var input = seen.get(0).getInput();
        assertTrue(input.isForward() && input.isLeft() && input.isSneak());
        assertFalse(input.isBackward() || input.isRight() || input.isJump() || input.isSprint());
    }

    @Test
    void channelRegistrationsFireEventsAndShowUpInTheListeningChannels() {
        var alice = join("Alice");
        var registered = listen(PlayerRegisterChannelEvent.class);
        var unregistered = listen(PlayerUnregisterChannelEvent.class);
        String[] args = {alice.uuid.toString(), "mcs:test"};
        rich("register_channel", args, new double[0]);
        assertEquals("mcs:test", registered.get(0).getChannel());
        assertTrue(bukkit(alice).getListeningPluginChannels().contains("mcs:test"));
        rich("unregister_channel", args, new double[0]);
        assertEquals("mcs:test", unregistered.get(0).getChannel());
        assertFalse(bukkit(alice).getListeningPluginChannels().contains("mcs:test"));
    }

    @Test
    void recipeBookReportsAreEvents() {
        var alice = join("Alice");
        server.addRecipe(new org.bukkit.inventory.ShapelessRecipe(new org.bukkit.NamespacedKey("mcs", "pearls"),
                new org.bukkit.inventory.ItemStack(Material.ENDER_PEARL)).addIngredient(Material.DIAMOND));
        var clicks = listen(PlayerRecipeBookClickEvent.class);
        rich("recipe_book_click", new String[] {alice.uuid.toString(), "mcs:pearls"}, new double[] {1});
        assertTrue(clicks.get(0).isShiftClick());
        assertEquals("mcs:pearls", ((org.bukkit.Keyed) clicks.get(0).getRecipe()).getKey().toString());
        // A recipe the server does not know is no event.
        rich("recipe_book_click", new String[] {alice.uuid.toString(), "mcs:unknown"}, new double[] {0});
        assertEquals(1, clicks.size());
        var settings = listen(PlayerRecipeBookSettingsChangeEvent.class);
        rich("recipe_book_settings", new String[] {alice.uuid.toString()}, new double[] {2, 1, 0});
        assertEquals(PlayerRecipeBookSettingsChangeEvent.RecipeBookType.BLAST_FURNACE, settings.get(0).getRecipeBookType());
        assertTrue(settings.get(0).isOpen());
        assertFalse(settings.get(0).isFiltering());
    }

    @Test
    void aVelocityIsAnEventTheCoreHonours() {
        var alice = join("Alice");
        var seen = listen(PlayerVelocityEvent.class, e -> e.setVelocity(e.getVelocity().multiply(2)));
        double[] n = {0.1, 0.5, 0.0};
        assertEquals(0, rich("player_velocity", new String[] {alice.uuid.toString()}, n));
        assertEquals(0.5, seen.get(0).getVelocity().getY() / 2, 1e-9);
        assertEquals(1.0, n[1], 1e-9);
        listen(PlayerVelocityEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("player_velocity", new String[] {alice.uuid.toString()}, new double[] {0, 1, 0}));
    }

    @Test
    void theExperienceCooldownIsAnEventForPickupsAndForThePlugin() {
        var alice = join("Alice");
        var seen = listen(PlayerExpCooldownChangeEvent.class, e -> e.setNewCooldown(e.getNewCooldown() + 3));
        double[] n = {2};
        rich("exp_cooldown", new String[] {alice.uuid.toString()}, n);
        assertEquals(PlayerExpCooldownChangeEvent.ChangeReason.PICKUP_ORB, seen.get(0).getReason());
        assertEquals(5, n[0], "the new cooldown comes back");
        bukkit(alice).setExpCooldown(4);
        assertEquals(PlayerExpCooldownChangeEvent.ChangeReason.PLUGIN, seen.get(1).getReason());
        assertEquals(7, bukkit(alice).getExpCooldown());
    }

    @Test
    void hidingAndShowingAnEntityAreEventsOnlyWhenTheStateChanges() {
        var alice = join("Alice");
        var bob = join("Bob");
        var hidden = listen(PlayerHideEntityEvent.class);
        var shown = listen(PlayerShowEntityEvent.class);
        var a = bukkit(alice);
        var b = bukkit(bob);
        a.hidePlayer(plugin, b);
        a.hidePlayer(plugin, b);
        assertEquals(1, hidden.size());
        assertSame(b, hidden.get(0).getEntity());
        assertSame(a, hidden.get(0).getPlayer());
        assertFalse(a.canSee((org.bukkit.entity.Entity) b));
        a.showPlayer(plugin, b);
        a.showPlayer(plugin, b);
        assertEquals(1, shown.size());
        a.hideEntity(plugin, b);
        a.hideEntity(plugin, a);
        assertEquals(2, hidden.size(), "an entity cannot hide from itself");
        a.showEntity(plugin, b);
        assertEquals(2, shown.size());
    }

    @Test
    void vehicleOccurrencesBecomeVehicleEvents() {
        int boat = fake.addWorldEntity("minecraft:oak_boat", false);
        int pig = fake.addWorldEntity("minecraft:pig", true);
        var updates = listen(VehicleUpdateEvent.class);
        rich("vehicle_update", new String[0], new double[] {0, boat});
        assertEquals(1, updates.size());
        var blocks = listen(VehicleBlockCollisionEvent.class);
        rich("vehicle_block_collision", new String[0], new double[] {0, boat, 4, 64, -2});
        assertEquals(4, blocks.get(0).getBlock().getX());
        assertEquals(-2, blocks.get(0).getBlock().getZ());
        var hits = listen(VehicleEntityCollisionEvent.class, e -> {
            e.setPickupCancelled(true);
        });
        double[] n = {0, boat, pig, 0};
        assertEquals(0, rich("vehicle_entity_collision", new String[0], n));
        assertEquals(1, n[3], "pickup cancelled comes back");
        listen(VehicleEntityCollisionEvent.class, e -> e.setCollisionCancelled(true));
        n = new double[] {0, boat, pig, 0};
        assertEquals(C, rich("vehicle_entity_collision", new String[0], n));
        assertEquals(2, hits.size());
    }

    @Test
    void theInterestMaskAsksForTheHotEventsOnlyWhileTheyHaveListeners() {
        int none = BlockEvents.interest();
        assertEquals(0, none & (BlockEvents.GAME_EVENT | BlockEvents.VEHICLE_UPDATE | BlockEvents.VELOCITY));
        listen(GenericGameEvent.class);
        listen(VehicleUpdateEvent.class);
        listen(PlayerVelocityEvent.class);
        int all = BlockEvents.interest();
        assertEquals(BlockEvents.GAME_EVENT | BlockEvents.VEHICLE_UPDATE | BlockEvents.VELOCITY,
                all & (BlockEvents.GAME_EVENT | BlockEvents.VEHICLE_UPDATE | BlockEvents.VELOCITY));
    }
}
