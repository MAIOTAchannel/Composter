package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

import org.bukkit.GameEvent;
import org.bukkit.Input;
import org.bukkit.Location;
import org.bukkit.NamespacedKey;
import org.bukkit.entity.Entity;
import org.bukkit.event.player.PlayerRecipeBookSettingsChangeEvent.RecipeBookType;
import org.bukkit.event.world.TimeSkipEvent.SkipReason;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.MainHand;
import org.bukkit.loot.LootContext;
import org.bukkit.util.Vector;

import dev.composter.bridge.Dto.Stack;

/**
 * World and client-report events of the core (time skips, chunk entities, loot, game events, what a client sends
 * about itself, velocity, vehicles), reached through {@code MoreEvents.rich}. Layouts ({@code strs}; {@code nums},
 * in/out; {@code stacks}); {@code dim} is the dimension index:
 * <pre>
 * time_skip                [];                      [reason (0 COMMAND, 1 CUSTOM, 2 NIGHT_SKIP), amount (in/out)]
 * entities_load            [];                      [dim, chunk x, chunk z, entity id...]
 * entities_unload          [];                      [dim, chunk x, chunk z, entity id...]
 * loot_generate            [table key, looter uuid or ""]; [dim, x, y, z]; stacks: the loot (in/out)
 * game_event               [event key, entity uuid or ""];  [dim, x, y, z, radius (in/out)]
 * main_hand_change         [player uuid];           [1 when the left hand, 1 when this is the join state]
 * player_input             [player uuid];           [key bits: 1 forward, 2 backward, 4 left, 8 right, 16 jump, 32 sneak, 64 sprint]
 * register_channel         [player uuid, channel];  []
 * unregister_channel       [player uuid, channel];  []
 * recipe_book_click        [player uuid, recipe key]; [1 when shift]
 * recipe_book_settings     [player uuid];           [book (0 crafting, 1 furnace, 2 blast furnace, 3 smoker), open, filtering]
 * player_velocity          [player uuid];           [x, y, z (in/out)]
 * exp_cooldown             [player uuid];           [new cooldown (in/out)]
 * vehicle_update           [];                      [dim, vehicle id]
 * vehicle_block_collision  [];                      [dim, vehicle id, x, y, z]
 * vehicle_entity_collision [];                      [dim, vehicle id, entity id, pickup cancelled (out)]
 * </pre>
 */
final class WorldClientEvents {
    private WorldClientEvents() {}

    private static McsServer s() {
        return Events.s();
    }

    /** The kinds this class answers (anything else is {@code -1}). */
    static boolean handles(String kind) {
        return switch (kind) {
            case "time_skip", "entities_load", "entities_unload", "loot_generate", "game_event", "main_hand_change",
                 "player_input", "register_channel", "unregister_channel", "recipe_book_click", "recipe_book_settings",
                 "player_velocity", "exp_cooldown", "vehicle_update", "vehicle_block_collision",
                 "vehicle_entity_collision" -> true;
            default -> false;
        };
    }

    static int rich(String kind, String[] strs, double[] n, List<Stack> stacks, Object[] output) {
        return switch (kind) {
            case "time_skip" -> timeSkip(n);
            case "entities_load" -> entities(n, true);
            case "entities_unload" -> entities(n, false);
            case "loot_generate" -> lootGenerate(strs, n, stacks, output);
            case "game_event" -> gameEvent(strs, n);
            case "main_hand_change" -> mainHand(strs, n);
            case "player_input" -> playerInput(strs, n);
            case "register_channel" -> channel(strs, true);
            case "unregister_channel" -> channel(strs, false);
            case "recipe_book_click" -> recipeBookClick(strs, n);
            case "recipe_book_settings" -> recipeBookSettings(strs, n);
            case "player_velocity" -> playerVelocity(strs, n);
            case "exp_cooldown" -> expCooldown(strs, n);
            case "vehicle_update" -> vehicleUpdate(n);
            case "vehicle_block_collision" -> vehicleBlockCollision(n);
            case "vehicle_entity_collision" -> vehicleEntityCollision(n);
            default -> -1;
        };
    }

    // ---- world --------------------------------------------------------------------------------------------

    private static int timeSkip(double[] n) {
        SkipReason reason = switch ((int) n[0]) {
            case 0 -> SkipReason.COMMAND;
            case 2 -> SkipReason.NIGHT_SKIP;
            default -> SkipReason.CUSTOM;
        };
        org.bukkit.event.world.TimeSkipEvent event = new org.bukkit.event.world.TimeSkipEvent(s().world(0), reason, (long) n[1]);
        Events.call(event);
        n[1] = event.getSkipAmount();
        return event.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int entities(double[] n, boolean load) {
        McsWorld world = s().world((int) n[0]);
        List<Entity> list = new ArrayList<>();
        for (int i = 3; i < n.length; i++) {
            Entity e = MoreEvents.anyEntity((int) n[i]);
            if (e != null) list.add(e);
        }
        if (list.isEmpty()) return 0;
        org.bukkit.Chunk chunk = world.getChunkAt((int) n[1], (int) n[2]);
        Events.call(load ? new org.bukkit.event.world.EntitiesLoadEvent(chunk, list)
                : new org.bukkit.event.world.EntitiesUnloadEvent(chunk, list));
        return 0;
    }

    private static int lootGenerate(String[] strs, double[] n, List<Stack> stacks, Object[] output) {
        McsWorld world = s().world((int) n[0]);
        int x = (int) n[1], y = (int) n[2], z = (int) n[3];
        McsBlock block = new McsBlock(world, x, y, z);
        Entity looter = strs[1].isEmpty() ? null : Events.player(strs[1]);
        NamespacedKey key = NamespacedKey.fromString(strs[0]);
        if (key == null) return 0;
        LootContext.Builder builder = new LootContext.Builder(new Location(world, x + 0.5, y + 0.5, z + 0.5));
        if (looter instanceof org.bukkit.entity.HumanEntity human) builder.killer(human);
        List<ItemStack> items = new ArrayList<>();
        for (Stack st : stacks) {
            if (st != null) items.add(Items.fromDto(st));
        }
        InventoryHolder holder = block.getState() instanceof InventoryHolder h ? h : null;
        if (holder == null) return 0;
        org.bukkit.event.world.LootGenerateEvent event = new org.bukkit.event.world.LootGenerateEvent(world, looter, holder,
                new McsExtras.McsLootTable(s(), key), builder.build(), items, false);
        Events.call(event);
        List<Stack> back = new ArrayList<>();
        for (ItemStack item : event.getLoot()) {
            if (item != null && !item.getType().isAir()) back.add(Items.toDto(item));
        }
        Codec.Packed packed = Codec.encodeStacks(back);
        output[0] = packed.ints();
        output[1] = packed.strs();
        return event.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int gameEvent(String[] strs, double[] n) {
        NamespacedKey key = NamespacedKey.fromString(strs[0]);
        GameEvent kind = key == null ? null : org.bukkit.Registry.GAME_EVENT.get(key);
        if (kind == null) return 0;
        McsWorld world = s().world((int) n[0]);
        Entity entity = strs[1].isEmpty() ? null : s().getEntity(UUID.fromString(strs[1]));
        org.bukkit.event.world.GenericGameEvent event = new org.bukkit.event.world.GenericGameEvent(kind,
                new Location(world, n[1], n[2], n[3]), entity, (int) n[4], false);
        Events.call(event);
        n[4] = event.getRadius();
        return event.isCancelled() ? Events.CANCELLED : 0;
    }

    // ---- client reports -----------------------------------------------------------------------------------

    private static int mainHand(String[] strs, double[] n) {
        UUID uuid = UUID.fromString(strs[0]);
        boolean left = n[0] != 0;
        s().localOf(uuid).leftHanded = left;
        // The join state is only recorded; a later difference is a change.
        if (n.length > 1 && n[1] != 0) return 0;
        Events.call(new org.bukkit.event.player.PlayerChangedMainHandEvent(Events.player(strs[0]), left ? MainHand.LEFT : MainHand.RIGHT));
        return 0;
    }

    /** The key bits of a {@code player_input} packet. */
    record Keys(int bits) implements Input {
        @Override public boolean isForward() { return (bits & 1) != 0; }
        @Override public boolean isBackward() { return (bits & 2) != 0; }
        @Override public boolean isLeft() { return (bits & 4) != 0; }
        @Override public boolean isRight() { return (bits & 8) != 0; }
        @Override public boolean isJump() { return (bits & 16) != 0; }
        @Override public boolean isSneak() { return (bits & 32) != 0; }
        @Override public boolean isSprint() { return (bits & 64) != 0; }
    }

    private static int playerInput(String[] strs, double[] n) {
        Events.call(new org.bukkit.event.player.PlayerInputEvent(Events.player(strs[0]), new Keys((int) n[0])));
        return 0;
    }

    private static int channel(String[] strs, boolean register) {
        McsPlayer player = Events.player(strs[0]);
        player.pluginChannel(strs[1], register);
        Events.call(register ? new org.bukkit.event.player.PlayerRegisterChannelEvent(player, strs[1])
                : new org.bukkit.event.player.PlayerUnregisterChannelEvent(player, strs[1]));
        return 0;
    }

    private static int recipeBookClick(String[] strs, double[] n) {
        NamespacedKey key = NamespacedKey.fromString(strs[1]);
        org.bukkit.inventory.Recipe recipe = key == null ? null : s().getRecipe(key);
        if (recipe == null) return 0;
        Events.call(new org.bukkit.event.player.PlayerRecipeBookClickEvent(Events.player(strs[0]), recipe, n[0] != 0));
        return 0;
    }

    private static int recipeBookSettings(String[] strs, double[] n) {
        RecipeBookType[] books = RecipeBookType.values();
        int book = (int) n[0];
        if (book < 0 || book >= books.length) return 0;
        Events.call(new org.bukkit.event.player.PlayerRecipeBookSettingsChangeEvent(
                Events.player(strs[0]), books[book], n[1] != 0, n[2] != 0));
        return 0;
    }

    private static int playerVelocity(String[] strs, double[] n) {
        org.bukkit.event.player.PlayerVelocityEvent event = new org.bukkit.event.player.PlayerVelocityEvent(
                Events.player(strs[0]), new Vector(n[0], n[1], n[2]));
        Events.call(event);
        Vector v = event.getVelocity();
        n[0] = v.getX();
        n[1] = v.getY();
        n[2] = v.getZ();
        return event.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int expCooldown(String[] strs, double[] n) {
        org.bukkit.event.player.PlayerExpCooldownChangeEvent event = new org.bukkit.event.player.PlayerExpCooldownChangeEvent(
                Events.player(strs[0]), (int) n[0], org.bukkit.event.player.PlayerExpCooldownChangeEvent.ChangeReason.PICKUP_ORB);
        Events.call(event);
        n[0] = event.getNewCooldown();
        return 0;
    }

    // ---- vehicles -----------------------------------------------------------------------------------------

    private static org.bukkit.entity.Vehicle vehicle(double id) {
        return MoreEvents.anyEntity((int) id) instanceof org.bukkit.entity.Vehicle v ? v : null;
    }

    private static int vehicleUpdate(double[] n) {
        var v = vehicle(n[1]);
        if (v != null) Events.call(new org.bukkit.event.vehicle.VehicleUpdateEvent(v));
        return 0;
    }

    private static int vehicleBlockCollision(double[] n) {
        var v = vehicle(n[1]);
        if (v == null) return 0;
        McsBlock block = new McsBlock(s().world((int) n[0]), (int) n[2], (int) n[3], (int) n[4]);
        Events.call(new org.bukkit.event.vehicle.VehicleBlockCollisionEvent(v, block));
        return 0;
    }

    private static int vehicleEntityCollision(double[] n) {
        var v = vehicle(n[1]);
        Entity e = MoreEvents.anyEntity((int) n[2]);
        if (v == null || e == null) return 0;
        org.bukkit.event.vehicle.VehicleEntityCollisionEvent event = new org.bukkit.event.vehicle.VehicleEntityCollisionEvent(v, e);
        Events.call(event);
        boolean collision = event.isCancelled() || event.isCollisionCancelled();
        n[3] = event.isCancelled() || event.isPickupCancelled() ? 1 : 0;
        return collision ? Events.CANCELLED : 0;
    }
}
