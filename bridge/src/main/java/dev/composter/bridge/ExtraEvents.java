package dev.composter.bridge;

import java.util.ArrayList;
import java.util.UUID;

import org.bukkit.damage.DamageSource;
import org.bukkit.damage.DamageType;
import org.bukkit.entity.Entity;
import org.bukkit.entity.LivingEntity;
import org.bukkit.event.entity.CreatureSpawnEvent;
import org.bukkit.event.entity.EntityDamageByEntityEvent;
import org.bukkit.event.entity.EntityDamageEvent;
import org.bukkit.event.entity.EntityDeathEvent;

import dev.composter.bridge.Dto.WorldEntityInfo;

/**
 * Events of the core that carry mobs, vehicles, hanging entities, plants and the enchanting/anvil windows
 * (the numeric layouts are listed at {@link Events#generic}). Kept apart from {@link Events} to keep that file readable.
 */
final class ExtraEvents {
    private ExtraEvents() {}

    static final int CANCELLED = 1;

    private static McsServer s() {
        return Events.s();
    }

    private static CoreBackend core() {
        return Events.core();
    }

    private static Entity entity(int id) {
        WorldEntityInfo info = core().worldEntity(id);
        return info == null ? null : Entities.wrap(s(), info, 0);
    }

    // ---- mobs ----

    static int mobSpawn(String[] strs, double[] n) {
        Entity e = entity((int) n[0]);
        if (!(e instanceof LivingEntity living)) return 0;
        CreatureSpawnEvent.SpawnReason reason = CreatureSpawnEvent.SpawnReason.DEFAULT;
        if (strs.length > 0 && !strs[0].isEmpty()) {
            try {
                reason = CreatureSpawnEvent.SpawnReason.valueOf(strs[0]);
            } catch (IllegalArgumentException ignored) {
                // an unknown reason stays DEFAULT
            }
        }
        CreatureSpawnEvent ev = new CreatureSpawnEvent(living, reason);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    static int mobDamage(String[] strs, double[] n) {
        Entity e = entity((int) n[0]);
        if (e == null) return 0;
        McsPlayer by = strs.length > 0 && !strs[0].isEmpty() ? s().playerFor(UUID.fromString(strs[0])) : null;
        DamageSource.Builder b = DamageSource.builder(DamageType.GENERIC);
        if (by != null) b.withCausingEntity(by).withDirectEntity(by);
        EntityDamageEvent ev = by == null
                ? new EntityDamageEvent(e, EntityDamageEvent.DamageCause.CUSTOM, b.build(), n[1])
                : new EntityDamageByEntityEvent(by, e, EntityDamageEvent.DamageCause.ENTITY_ATTACK, b.build(), n[1]);
        Events.call(ev);
        n[1] = ev.getDamage();
        return ev.isCancelled() ? CANCELLED : 0;
    }

    static int mobDeath(double[] n) {
        Entity e = entity((int) n[0]);
        if (!(e instanceof LivingEntity living)) return 0;
        Events.call(new EntityDeathEvent(living, DamageSource.builder(DamageType.GENERIC).build(), new ArrayList<>(), 0));
        return 0;
    }

    // ---- vehicles, hanging entities, plants ----

    private static Entity riderOf(int id) {
        for (Dto.PlayerInfo p : core().onlinePlayers()) {
            if (p.entityId() == id) return s().playerFor(p.uuid());
        }
        return entity(id);
    }

    static int vehicleEnter(double[] n) {
        Entity rider = riderOf((int) n[0]);
        Entity vehicle = entity((int) n[1]);
        if (rider == null || !(vehicle instanceof org.bukkit.entity.Vehicle v)) return 0;
        org.bukkit.event.vehicle.VehicleEnterEvent ev = new org.bukkit.event.vehicle.VehicleEnterEvent(v, rider);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    static int vehicleExit(double[] n) {
        Entity rider = riderOf((int) n[0]);
        Entity vehicle = entity((int) n[1]);
        if (!(rider instanceof LivingEntity living) || !(vehicle instanceof org.bukkit.entity.Vehicle v)) return 0;
        org.bukkit.event.vehicle.VehicleExitEvent ev = new org.bukkit.event.vehicle.VehicleExitEvent(v, living);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    static int hangingBreak(double[] n) {
        Entity e = entity((int) n[0]);
        if (!(e instanceof org.bukkit.entity.Hanging h)) return 0;
        org.bukkit.event.hanging.HangingBreakEvent ev = new org.bukkit.event.hanging.HangingBreakEvent(h,
                org.bukkit.event.hanging.HangingBreakEvent.RemoveCause.DEFAULT);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    static int blockGrow(double[] n) {
        McsBlock block = new McsBlock(s().world(), (int) n[0], (int) n[1], (int) n[2]);
        org.bukkit.event.block.BlockGrowEvent ev = new org.bukkit.event.block.BlockGrowEvent(block, new McsBlockState(block, (int) n[3]));
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }
}
