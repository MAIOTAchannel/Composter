package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.block.Block;
import org.bukkit.entity.Bat;
import org.bukkit.entity.Entity;
import org.bukkit.entity.LivingEntity;
import org.bukkit.event.block.BellResonateEvent;
import org.bukkit.event.block.BlockBrushEvent;
import org.bukkit.event.block.BlockExpEvent;
import org.bukkit.event.entity.ArrowBodyCountChangeEvent;
import org.bukkit.event.entity.BatToggleSleepEvent;
import org.bukkit.event.entity.EntityBreakDoorEvent;

/**
 * Core occurrences of the behaviours the core gained from the vanilla source (brushing, resting bats, door
 * breaking zombies, arrows in the body, bell resonance, experience of destroyed blocks), reached through
 * {@code MobPlayerEvents.rich}. Layouts ({@code strs}; {@code nums}, in/out):
 * <pre>
 * block_brush         [player uuid]; [x y z, new state id]
 * bat_toggle_sleep    []; [bat id, awake (1 wakes up, 0 goes to rest)]
 * entity_break_door   []; [entity id, x y z]
 * arrow_body_count    [player uuid or ""]; [entity id, old, new (in/out), reset]
 * bell_resonate       []; [x y z, n (in/out), n entity ids (in/out)]
 * block_exp           []; [x y z, exp (in/out)]
 * entity_target_block  []; [entity id, x y z (in/out)]
 * </pre>
 */
final class BehaviourEvents {
    private BehaviourEvents() {}

    private static Block block(double x, double y, double z) {
        return new McsBlock(Events.s().world(), (int) x, (int) y, (int) z);
    }

    static int rich(String kind, String[] strs, double[] n) {
        return switch (kind) {
            case "block_brush" -> brush(strs, n);
            case "bat_toggle_sleep" -> bat(n);
            case "entity_break_door" -> breakDoor(n);
            case "arrow_body_count" -> arrows(strs, n);
            case "bell_resonate" -> resonate(n);
            case "block_exp" -> exp(n);
            case "entity_target_block" -> targetBlock(n);
            default -> -1;
        };
    }

    private static int brush(String[] strs, double[] n) {
        McsBlock b = (McsBlock) block(n[0], n[1], n[2]);
        BlockBrushEvent ev = new BlockBrushEvent(b, new McsBlockState(b, (int) n[3]), Events.player(strs[0]));
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int bat(double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof Bat bat)) return 0;
        BatToggleSleepEvent ev = new BatToggleSleepEvent(bat, n[1] != 0);
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int breakDoor(double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof LivingEntity living)) return 0;
        EntityBreakDoorEvent ev = new EntityBreakDoorEvent(living, block(n[1], n[2], n[3]));
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int arrows(String[] strs, double[] n) {
        Entity e = strs[0].isEmpty() ? MoreEvents.anyEntity((int) n[0]) : Events.player(strs[0]);
        if (!(e instanceof LivingEntity living)) return 0;
        ArrowBodyCountChangeEvent ev = new ArrowBodyCountChangeEvent(living, (int) n[1], (int) n[2], n[3] != 0);
        Events.call(ev);
        n[2] = ev.getNewAmount();
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int resonate(double[] n) {
        int count = (int) n[3];
        List<LivingEntity> raiders = new ArrayList<>();
        for (int i = 0; i < count; i++) {
            if (MoreEvents.anyEntity((int) n[4 + i]) instanceof LivingEntity l) raiders.add(l);
        }
        BellResonateEvent ev = new BellResonateEvent(block(n[0], n[1], n[2]), raiders);
        Events.call(ev);
        int kept = 0;
        for (LivingEntity l : ev.getResonatedEntities()) {
            if (4 + kept >= n.length) break;
            n[4 + kept++] = l.getEntityId();
        }
        n[3] = kept;
        return 0;
    }

    private static int exp(double[] n) {
        BlockExpEvent ev = new BlockExpEvent(block(n[0], n[1], n[2]), (int) n[3]);
        Events.call(ev);
        n[3] = ev.getExpToDrop();
        return 0;
    }

    private static int targetBlock(double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof LivingEntity living)) return 0;
        org.bukkit.event.entity.EntityTargetBlockEvent ev = new org.bukkit.event.entity.EntityTargetBlockEvent(living, block(n[1], n[2], n[3]));
        Events.call(ev);
        Block target = ev.getTarget();
        if (target != null) {
            n[1] = target.getX();
            n[2] = target.getY();
            n[3] = target.getZ();
        }
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }
}
