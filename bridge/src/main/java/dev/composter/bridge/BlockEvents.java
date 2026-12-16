package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.entity.Item;
import org.bukkit.event.HandlerList;
import org.bukkit.event.block.BlockDropItemEvent;
import org.bukkit.event.block.BlockPhysicsEvent;
import org.bukkit.event.block.BlockPistonEvent;
import org.bukkit.event.block.BlockPistonExtendEvent;
import org.bukkit.event.block.BlockPistonRetractEvent;
import org.bukkit.event.block.BlockRedstoneEvent;

import dev.composter.bridge.Dto.Pos;
import dev.composter.bridge.Dto.Stack;

/**
 * The block events the core only produces while a plugin listens ({@code Extension::interest}): pistons,
 * redstone, physics and the drops of a broken block. Reached through {@code MoreEvents.rich}.
 *
 * <p>Layouts ({@code strs}; {@code nums}, in/out; {@code stacks}); {@code dim} is the dimension index:
 * <pre>
 * piston           []; [dim, x, y, z, facing, extending, n, (x, y, z) * n]   the piston, the blocks it moves or breaks
 * block_redstone   []; [dim, x, y, z, old current, new current (in/out)]
 * block_physics    []; [dim, x, y, z, state id, source x, source y, source z]
 * block_drop_items [player uuid]; [dim, x, y, z, state id, n, (x, y, z) * n]; stacks: the n drops (out: the ones left,
 *                  an empty slot for an item a plugin removed)
 * </pre>
 */
final class BlockEvents {
    private BlockEvents() {}

    /** The faces in the order of the core's {@code Face}. */
    static final BlockFace[] FACES = {BlockFace.DOWN, BlockFace.UP, BlockFace.NORTH, BlockFace.SOUTH, BlockFace.WEST, BlockFace.EAST};

    /** The bits of {@code Extension::interest}. */
    static final int PHYSICS = 1, REDSTONE = 2, PISTON = 4, DROP_ITEMS = 8, BREAK = 16, GAME_EVENT = 32, VEHICLE_UPDATE = 64,
            VELOCITY = 128, FLUID_LEVEL = 256, MOISTURE = 512, HOPPER_SEARCH = 1024,
            EXHAUSTION = 2048, ENTITY_INTERACT = 4096, KNOCKBACK = 8192, COMBUST_BLOCK = 16384,
            BLOCK_RECEIVE_GAME_EVENT = 65536;

    private static McsServer s() {
        return Events.s();
    }

    /** Which hot events have a listener now (see {@code Extension::interest}). */
    static int interest() {
        int mask = 0;
        if (has(BlockPhysicsEvent.getHandlerList())) mask |= PHYSICS;
        if (has(BlockRedstoneEvent.getHandlerList())) mask |= REDSTONE;
        if (has(BlockPistonExtendEvent.getHandlerList()) || has(BlockPistonRetractEvent.getHandlerList())) mask |= PISTON;
        if (has(BlockDropItemEvent.getHandlerList())) mask |= DROP_ITEMS;
        if (has(org.bukkit.event.block.BlockBreakEvent.getHandlerList())) mask |= BREAK;
        if (has(org.bukkit.event.world.GenericGameEvent.getHandlerList())) mask |= GAME_EVENT;
        if (has(org.bukkit.event.vehicle.VehicleUpdateEvent.getHandlerList())) mask |= VEHICLE_UPDATE;
        if (has(org.bukkit.event.player.PlayerVelocityEvent.getHandlerList())) mask |= VELOCITY;
        if (has(org.bukkit.event.block.FluidLevelChangeEvent.getHandlerList())) mask |= FLUID_LEVEL;
        if (has(org.bukkit.event.block.MoistureChangeEvent.getHandlerList())) mask |= MOISTURE;
        if (has(org.bukkit.event.inventory.HopperInventorySearchEvent.getHandlerList())) mask |= HOPPER_SEARCH;
        if (has(org.bukkit.event.entity.EntityExhaustionEvent.getHandlerList())) mask |= EXHAUSTION;
        if (has(org.bukkit.event.entity.EntityInteractEvent.getHandlerList())) mask |= ENTITY_INTERACT;
        if (has(org.bukkit.event.entity.EntityKnockbackEvent.getHandlerList())
                || has(org.bukkit.event.entity.EntityKnockbackByEntityEvent.getHandlerList())) mask |= KNOCKBACK;
        if (has(org.bukkit.event.entity.EntityCombustByBlockEvent.getHandlerList())) mask |= COMBUST_BLOCK;
        if (has(org.bukkit.event.block.BlockReceiveGameEvent.getHandlerList())) mask |= BLOCK_RECEIVE_GAME_EVENT;
        return mask;
    }

    private static boolean has(HandlerList list) {
        return list.getRegisteredListeners().length > 0;
    }

    private static McsBlock block(double[] n, int at) {
        return new McsBlock(s().world((int) n[0]), (int) n[at], (int) n[at + 1], (int) n[at + 2]);
    }

    static int rich(String kind, String[] strs, double[] n, List<Stack> stacks, Object[] output) {
        return switch (kind) {
            case "piston" -> piston(n);
            case "block_redstone" -> redstone(n);
            case "block_physics" -> physics(n);
            case "block_drop_items" -> dropItems(strs, n, stacks, output);
            default -> -1;
        };
    }

    private static int piston(double[] n) {
        Block piston = block(n, 1);
        BlockFace facing = FACES[(int) n[4]];
        int count = (int) n[6];
        List<Block> blocks = new ArrayList<>(count);
        for (int i = 0; i < count; i++) blocks.add(block(n, 7 + 3 * i));
        List<Block> view = Collections.unmodifiableList(blocks);
        BlockPistonEvent event = n[5] != 0 ? new BlockPistonExtendEvent(piston, view, facing)
                : new BlockPistonRetractEvent(piston, view, facing);
        Events.call(event);
        return event.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int redstone(double[] n) {
        BlockRedstoneEvent event = new BlockRedstoneEvent(block(n, 1), (int) n[4], (int) n[5]);
        Events.call(event);
        n[5] = event.getNewCurrent();
        return 0;
    }

    private static int physics(double[] n) {
        McsBlock block = block(n, 1);
        BlockPhysicsEvent event = new BlockPhysicsEvent(block, McsBlockData.ofState((int) n[4]), block(n, 5));
        Events.call(event);
        return event.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int dropItems(String[] strs, double[] n, List<Stack> stacks, Object[] output) {
        int dimension = (int) n[0];
        McsBlock block = block(n, 1);
        int count = (int) n[5];
        List<McsItem> items = new ArrayList<>(count);
        for (int i = 0; i < count; i++) {
            items.add(McsItem.detached(s(), stacks.get(i), new Pos(n[6 + 3 * i], n[7 + 3 * i], n[8 + 3 * i]), dimension));
        }
        List<Item> list = new ArrayList<>(items);
        BlockDropItemEvent event = new BlockDropItemEvent(block, new McsBlockState(block, (int) n[4]), Events.player(strs[0]), list);
        Events.call(event);
        List<Stack> back = new ArrayList<>(count);
        for (McsItem item : items) back.add(event.getItems().contains(item) ? item.detachedStack() : null);
        Codec.Packed packed = Codec.encodeStacks(back);
        output[0] = packed.ints();
        output[1] = packed.strs();
        return event.isCancelled() ? Events.CANCELLED : 0;
    }
}
