package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.event.block.BellResonateEvent;
import org.bukkit.event.block.BlockBrushEvent;
import org.bukkit.event.block.BlockExpEvent;
import org.bukkit.event.entity.ArrowBodyCountChangeEvent;
import org.bukkit.event.entity.BatToggleSleepEvent;
import org.bukkit.event.entity.EntityBreakDoorEvent;
import org.junit.jupiter.api.Test;

/** Occurrences of the behaviours added from the vanilla source: layouts, cancellation and mutation of {@code BehaviourEvents}. */
class BehaviourEventsTest extends Env {
    private static final int CANCELLED = Bridge.CANCELLED;

    private int rich(String kind, String[] strs, double[] nums) {
        Codec.Packed packed = Codec.encodeStacks(new ArrayList<>());
        return Bridge.onRich(kind, strs, nums, packed.ints(), packed.strs(), new Object[2]);
    }

    @Test
    void brushingCarriesThePlayerTheBlockAndTheNewState() {
        FakeBackend.P p = join("digger");
        var seen = listen(BlockBrushEvent.class, e -> {});
        assertEquals(0, rich("block_brush", new String[] {p.uuid.toString()}, new double[] {3, 64, -2, 0}));
        BlockBrushEvent ev = seen.get(0);
        assertEquals(p.uuid, ev.getPlayer().getUniqueId());
        assertEquals(3, ev.getBlock().getX());
        assertEquals(-2, ev.getBlock().getZ());
        assertNotNull(ev.getNewState());
        listen(BlockBrushEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("block_brush", new String[] {p.uuid.toString()}, new double[] {3, 64, -2, 0}));
    }

    @Test
    void aBatTellsWhetherItWakesUpAndCanBeKeptAsleep() {
        int bat = fake.addWorldEntity("minecraft:bat", true);
        var seen = listen(BatToggleSleepEvent.class, e -> {});
        assertEquals(0, rich("bat_toggle_sleep", new String[0], new double[] {bat, 1}));
        assertTrue(seen.get(0).isAwake());
        assertEquals(0, rich("bat_toggle_sleep", new String[0], new double[] {bat, 0}));
        assertFalse(seen.get(1).isAwake());
        listen(BatToggleSleepEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("bat_toggle_sleep", new String[0], new double[] {bat, 1}));
    }

    @Test
    void aDoorBreakingZombieNamesTheDoorAndCanBeStopped() {
        int zombie = fake.addWorldEntity("minecraft:zombie", true);
        var seen = listen(EntityBreakDoorEvent.class, e -> {});
        assertEquals(0, rich("entity_break_door", new String[0], new double[] {zombie, 5, 70, 9}));
        assertEquals(5, seen.get(0).getBlock().getX());
        assertEquals(9, seen.get(0).getBlock().getZ());
        assertEquals(zombie, seen.get(0).getEntity().getEntityId());
        listen(EntityBreakDoorEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_break_door", new String[0], new double[] {zombie, 5, 70, 9}));
    }

    @Test
    void anAllayHearingANoteBlockCanBeRefusedOrPointedElsewhere() {
        int allay = fake.addWorldEntity("minecraft:allay", true);
        var seen = listen(org.bukkit.event.entity.EntityTargetBlockEvent.class, e -> e.setTarget(e.getTarget().getRelative(1, 0, 0)));
        double[] n = {allay, 5, 70, 9};
        assertEquals(0, rich("entity_target_block", new String[0], n));
        assertEquals(5, seen.get(0).getTarget().getX() - 1);
        assertEquals(6, n[1]);
        assertEquals(9, n[3]);
        listen(org.bukkit.event.entity.EntityTargetBlockEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_target_block", new String[0], new double[] {allay, 5, 70, 9}));
    }

    @Test
    void arrowCountsCarryOldAndNewAmountsAndAcceptChanges() {
        int zombie = fake.addWorldEntity("minecraft:zombie", true);
        var seen = listen(ArrowBodyCountChangeEvent.class, e -> e.setNewAmount(e.getNewAmount() + 5));
        double[] nums = {zombie, 2, 3, 0};
        assertEquals(0, rich("arrow_body_count", new String[] {""}, nums));
        assertEquals(2, seen.get(0).getOldAmount());
        assertFalse(seen.get(0).isReset());
        assertEquals(8, nums[2]);
        FakeBackend.P p = join("target");
        assertEquals(0, rich("arrow_body_count", new String[] {p.uuid.toString()}, new double[] {p.entityId, 0, 1, 1}));
        assertTrue(seen.get(1).isReset());
        assertEquals(p.uuid, seen.get(1).getEntity().getUniqueId());
        listen(ArrowBodyCountChangeEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("arrow_body_count", new String[] {""}, new double[] {zombie, 0, 1, 0}));
    }

    @Test
    void bellResonationListsTheRaidersAndAPluginMayDropSome() {
        int a = fake.addWorldEntity("minecraft:pillager", true);
        int b = fake.addWorldEntity("minecraft:vindicator", true);
        List<List<Integer>> sizes = new ArrayList<>();
        listen(BellResonateEvent.class, e -> {
            sizes.add(e.getResonatedEntities().stream().map(l -> l.getEntityId()).toList());
            e.getResonatedEntities().remove(0);
        });
        double[] nums = {1, 64, 2, 2, a, b};
        assertEquals(0, rich("bell_resonate", new String[0], nums));
        assertEquals(List.of(a, b), sizes.get(0));
        assertEquals(1, nums[3]);
        assertEquals(b, nums[4]);
    }

    @Test
    void blockExperienceCanBeChanged() {
        var seen = listen(BlockExpEvent.class, e -> e.setExpToDrop(e.getExpToDrop() * 2));
        double[] nums = {0, 40, 0, 7};
        assertEquals(0, rich("block_exp", new String[0], nums));
        assertEquals(7, seen.get(0).getExpToDrop() / 2);
        assertEquals(14, nums[3]);
    }
}
