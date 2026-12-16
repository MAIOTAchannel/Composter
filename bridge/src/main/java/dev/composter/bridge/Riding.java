package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.entity.Entity;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Vehicle;

/** Passengers and vehicles of the core ({@code Entity.getPassengers}, {@code startRiding}, ...). */
final class Riding {
    private Riding() {}

    /** The entity (player or any other) with this entity id, or null. */
    static Entity byId(McsServer server, int id) {
        for (Dto.PlayerInfo p : server.core().onlinePlayers()) {
            if (p.entityId() == id) return server.playerFor(p.uuid());
        }
        Dto.WorldEntityInfo info = server.core().worldEntity(id);
        return info == null ? null : Entities.wrap(server, info, 0);
    }

    static List<Entity> passengers(McsServer server, int id) {
        List<Entity> out = new ArrayList<>();
        if (id < 0) return out;
        for (int rider : server.core().ridersOf(id)) {
            Entity e = byId(server, rider);
            if (e != null) out.add(e);
        }
        return out;
    }

    static Entity vehicle(McsServer server, int id) {
        if (id < 0) return null;
        int v = server.core().vehicleOf(id);
        return v < 0 ? null : byId(server, v);
    }

    static Entity first(McsServer server, int id) {
        List<Entity> all = passengers(server, id);
        return all.isEmpty() ? null : all.get(0);
    }

    /** {@code vehicle.addPassenger(passenger)}: fires the vehicle and mount events first. */
    static boolean add(McsServer server, Entity vehicle, Entity passenger) {
        if (passenger == null) throw new IllegalArgumentException("passenger cannot be null");
        if (passenger == vehicle || passenger.getEntityId() < 0 || vehicle.getEntityId() < 0) return false;
        if (server.core().vehicleOf(passenger.getEntityId()) >= 0) return false;
        Entity typed = byId(server, vehicle.getEntityId());
        if (typed != null) vehicle = typed;
        org.bukkit.event.entity.EntityMountEvent mount = new org.bukkit.event.entity.EntityMountEvent(passenger, vehicle);
        Events.call(mount);
        if (mount.isCancelled()) return false;
        if (vehicle instanceof Vehicle v) {
            org.bukkit.event.vehicle.VehicleEnterEvent enter = new org.bukkit.event.vehicle.VehicleEnterEvent(v, passenger);
            Events.call(enter);
            if (enter.isCancelled()) return false;
        }
        return server.core().mount(passenger.getEntityId(), vehicle.getEntityId());
    }

    static boolean remove(McsServer server, Entity vehicle, Entity passenger) {
        if (passenger == null || server.core().vehicleOf(passenger.getEntityId()) != vehicle.getEntityId()) return false;
        return leave(server, passenger);
    }

    /** {@code passenger.leaveVehicle()}. */
    static boolean leave(McsServer server, Entity passenger) {
        int vid = server.core().vehicleOf(passenger.getEntityId());
        if (vid < 0) return false;
        Entity vehicle = byId(server, vid);
        if (vehicle != null) {
            org.bukkit.event.entity.EntityDismountEvent dismount = new org.bukkit.event.entity.EntityDismountEvent(passenger, vehicle);
            Events.call(dismount);
            if (dismount.isCancelled()) return false;
            if (vehicle instanceof Vehicle v && passenger instanceof LivingEntity living) {
                org.bukkit.event.vehicle.VehicleExitEvent exit = new org.bukkit.event.vehicle.VehicleExitEvent(v, living);
                Events.call(exit);
                if (exit.isCancelled()) return false;
            }
        }
        return server.core().dismount(passenger.getEntityId());
    }

    static boolean eject(McsServer server, Entity vehicle) {
        boolean any = false;
        for (Entity p : passengers(server, vehicle.getEntityId())) any |= leave(server, p);
        return any;
    }
}
