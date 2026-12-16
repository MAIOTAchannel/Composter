package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Material;
import org.bukkit.block.BlockFace;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockDropItemEvent;
import org.bukkit.event.block.BlockPhysicsEvent;
import org.bukkit.event.block.BlockPistonExtendEvent;
import org.bukkit.event.block.BlockPistonRetractEvent;
import org.bukkit.event.block.BlockRedstoneEvent;
import org.bukkit.inventory.ItemStack;
import org.junit.jupiter.api.Test;

/** The hot block events of {@code BlockEvents}: pistons, redstone, physics, drops and the break experience. */
class BlockEventsTest extends Env {
    private static final int C = Bridge.CANCELLED;

    private int rich(String kind, String[] s, double[] n, List<Dto.Stack> stacks, Object[] out) {
        Codec.Packed packed = Codec.encodeStacks(stacks);
        return Bridge.onRich(kind, s, n, packed.ints(), packed.strs(), out);
    }

    private int rich(String kind, double[] n) {
        return rich(kind, new String[0], n, new ArrayList<>(), new Object[2]);
    }

    @Test
    void pistonEventsListTheBlocksTheDirectionAndStickiness() {
        fake.setBlock(3, 64, 0, BlockIds.defaultState(Material.STICKY_PISTON));
        var extend = listen(BlockPistonExtendEvent.class);
        var retract = listen(BlockPistonRetractEvent.class, e -> e.setCancelled(true));
        // dimension, piston, facing east (5), extending, two blocks.
        assertEquals(0, rich("piston", new double[] {0, 3, 64, 0, 5, 1, 2, 4, 64, 0, 5, 64, 0}));
        assertEquals(1, extend.size());
        var e = extend.get(0);
        assertEquals(BlockFace.EAST, e.getDirection());
        assertEquals(2, e.getBlocks().size());
        assertEquals(4, e.getBlocks().get(0).getX());
        assertEquals(5, e.getBlocks().get(1).getX());
        assertEquals(3, e.getBlock().getX());
        assertTrue(e.isSticky());
        assertThrows(UnsupportedOperationException.class, () -> e.getBlocks().clear());
        // A retraction that pulls one block is announced with the same facing; cancelling is reported.
        assertEquals(C, rich("piston", new double[] {0, 3, 64, 0, 5, 0, 1, 5, 64, 0}));
        assertEquals(BlockFace.EAST, retract.get(0).getDirection());
        assertEquals(List.of(5), retract.get(0).getBlocks().stream().map(b -> b.getX()).toList());
        assertEquals(5, retract.get(0).getRetractLocation().getBlockX());
    }

    @Test
    void redstoneEventsCarryTheCurrentsAndTheNewCurrentComesBack() {
        var seen = listen(BlockRedstoneEvent.class, e -> e.setNewCurrent(e.getNewCurrent() - 8));
        double[] n = {0, 1, 64, 2, 0, 15};
        assertEquals(0, rich("block_redstone", n));
        assertEquals(0, seen.get(0).getOldCurrent());
        assertEquals(1, seen.get(0).getBlock().getX());
        assertEquals(7, n[5], "setNewCurrent is read back");
    }

    @Test
    void physicsEventsNameTheSourceTheChangedTypeAndCanBeCancelled() {
        int lamp = BlockIds.defaultState(Material.REDSTONE_LAMP);
        fake.setBlock(1, 64, 1, lamp);
        var seen = listen(BlockPhysicsEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("block_physics", new double[] {0, 1, 64, 1, lamp, 2, 64, 1}));
        var e = seen.get(0);
        assertEquals(Material.REDSTONE_LAMP, e.getChangedType());
        assertEquals(2, e.getSourceBlock().getX());
        assertEquals(1, e.getBlock().getX());
        listen(BlockPhysicsEvent.class);
    }

    @Test
    void dropEventsLetPluginsRemoveCancelAndEditItems() {
        var alice = join("Alice");
        int dirt = BlockIds.defaultState(Material.DIRT);
        List<Dto.Stack> stacks = List.of(st(Material.DIRT, 1), st(Material.DIAMOND, 2), st(Material.COAL, 3));
        double[] n = {0, 1, 64, 1, dirt, 3, 1, 64, 1, 1.2, 64.5, 1, 1, 65, 1.1};
        var seen = listen(BlockDropItemEvent.class, e -> {
            assertEquals(3, e.getItems().size());
            assertEquals(Material.DIRT, e.getBlockState().getType());
            assertSame(bukkit(alice), e.getPlayer());
            e.getItems().remove(0);
            e.getItems().get(0).getItemStack().setAmount(7);
            e.getItems().get(1).setItemStack(new ItemStack(Material.EMERALD, 4));
        });
        Object[] out = new Object[2];
        assertEquals(0, rich("block_drop_items", new String[] {alice.uuid.toString()}, n, stacks, out));
        assertEquals(1, seen.size());
        List<Dto.Stack> back = Codec.decodeStacks((int[]) out[0], (String[]) out[1]);
        assertEquals(3, back.size());
        assertNull(back.get(0), "removed from the list");
        assertEquals(Items.itemId(Material.DIAMOND), back.get(1).item());
        assertEquals(7, back.get(1).count());
        assertEquals(Items.itemId(Material.EMERALD), back.get(2).item());
        assertEquals(4, back.get(2).count());
        // Cancelling is reported.
        listen(BlockDropItemEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("block_drop_items", new String[] {alice.uuid.toString()}, n, stacks, new Object[2]));
    }

    @Test
    void interestFollowsTheRegisteredListeners() {
        int none = BlockEvents.interest();
        assertEquals(0, none & (BlockEvents.PHYSICS | BlockEvents.REDSTONE | BlockEvents.PISTON | BlockEvents.DROP_ITEMS | BlockEvents.BREAK));
        listen(BlockPhysicsEvent.class);
        assertEquals(BlockEvents.PHYSICS, BlockEvents.interest());
        listen(BlockPistonRetractEvent.class);
        listen(BlockDropItemEvent.class);
        listen(BlockBreakEvent.class);
        assertEquals(BlockEvents.PHYSICS | BlockEvents.PISTON | BlockEvents.DROP_ITEMS | BlockEvents.BREAK, BlockEvents.interest());
        listen(BlockRedstoneEvent.class);
        assertEquals(31, BlockEvents.interest());
        // The bridge reports it at every tick.
        assertEquals(31, Bridge.tick());
    }

    @Test
    void breakExperienceIsHandedToThePluginAndChangedValuesComeBack() {
        var p = join("Alice");
        int ore = BlockIds.defaultState(Material.COAL_ORE);
        List<Integer> seen = new ArrayList<>();
        listen(BlockBreakEvent.class, e -> {
            seen.add(e.getExpToDrop());
            e.setExpToDrop(e.getExpToDrop() + 10);
        });
        int[] io = {2};
        assertEquals(Bridge.FLAG, Bridge.onBlockBreak(p.uuid.toString(), 1, 64, 1, ore, true, io));
        assertEquals(List.of(2), seen);
        assertEquals(12, io[0]);
        // The old entry point keeps working.
        assertEquals(Bridge.FLAG, Bridge.onBlockBreak(p.uuid.toString(), 1, 64, 1, ore, true));
    }
}
