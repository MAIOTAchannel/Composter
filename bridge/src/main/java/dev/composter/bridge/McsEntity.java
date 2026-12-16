package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import java.util.UUID;

import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.Server;
import org.bukkit.World;
import org.bukkit.block.BlockFace;
import org.bukkit.block.PistonMoveReaction;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Player;
import org.bukkit.entity.Pose;
import org.bukkit.entity.SpawnCategory;
import org.bukkit.event.entity.EntityDamageEvent;
import org.bukkit.event.player.PlayerTeleportEvent.TeleportCause;
import org.bukkit.metadata.MetadataValue;
import org.bukkit.permissions.PermissibleBase;
import org.bukkit.permissions.Permission;
import org.bukkit.permissions.PermissionAttachment;
import org.bukkit.permissions.PermissionAttachmentInfo;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.plugin.Plugin;
import org.bukkit.util.BoundingBox;
import org.bukkit.util.Vector;

import dev.composter.bridge.Dto.Pos;
import dev.composter.bridge.Dto.Vel;
import dev.composter.bridge.Dto.WorldEntityInfo;
import dev.composter.bridge.stub.EntityStub;

/**
 * A non-living entity of the core: primed TNT, lightning, an experience orb, a projectile, a crystal, a cloud.
 * A view of one core entity (reads go to the core, so it always shows the current state); an entity that does
 * not exist yet (the subject of an event, entity id -1) is backed by the data it was created from. The rest of
 * the state a plugin can set (custom name, glowing, scoreboard tags, persistent data ...) lives in the bridge's
 * {@link EntityLocal} of that entity. GENERATED from the shared template of {@code McsEntity}/{@code McsLiving}.
 */
final class McsEntity extends EntityStub {
    private final McsServer server;
    private final int id;
    private final UUID uuid;
    private final String typeKey;
    private final int dimension;
    private final Pos detachedPos;
    private final MetaStore meta = new MetaStore();

    McsEntity(McsServer server, WorldEntityInfo info, int dimension) {
        this.server = server;
        this.id = info.entityId();
        this.uuid = info.uuid();
        this.typeKey = info.type();
        this.dimension = dimension;
        this.detachedPos = null;
    }

    private McsEntity(McsServer server, String typeKey, Pos pos, int dimension) {
        this.server = server;
        this.id = -1;
        this.uuid = UUID.randomUUID();
        this.typeKey = typeKey;
        this.dimension = dimension;
        this.detachedPos = pos;
    }

    /** An entity that is about to be created or whose creation is being announced. */
    static McsEntity detached(McsServer server, String typeKey, Pos pos) {
        return detached(server, typeKey, pos, 0);
    }

    static McsEntity detached(McsServer server, String typeKey, Pos pos, int dimension) {
        return new McsEntity(server, typeKey, pos, dimension);
    }

    String typeKey() { return typeKey; }

    WorldEntityInfo info() {
        return id < 0 ? null : server.core().worldEntity(id);
    }

    private WorldEntityInfo require() {
        WorldEntityInfo e = info();
        if (e == null) throw new IllegalStateException("The entity no longer exists");
        return e;
    }

    private double dim(boolean width) {
        WorldEntityInfo e = info();
        if (e != null) return width ? e.width() : e.height();
        return width ? 0.6 : 1.8;
    }

    @Override public int getEntityId() { return id; }
    @Override public UUID getUniqueId() { return uuid; }
    @Override public EntityType getType() { return Entities.entityType(typeKey); }
    @Override public Server getServer() { return server; }
    @Override public World getWorld() { return server.world(dimension); }
    @Override public boolean isValid() { return info() != null; }
    @Override public boolean isDead() { return info() == null; }
    @Override public boolean isInWorld() { return info() != null; }
    @Override public double getHeight() { return dim(false); }
    @Override public double getWidth() { return dim(true); }
    @Override public boolean isEmpty() { return true; }
    @Override public List<Entity> getPassengers() { return Riding.passengers(server, id); }
    @Override public boolean isInsideVehicle() { return Riding.vehicle(server, id) != null; }
    @Override public Entity getVehicle() { return Riding.vehicle(server, id); }
    @Override public String getName() { return typeKey.substring(typeKey.indexOf(':') + 1); }

    @Override
    public Location getLocation() {
        Pos p = id < 0 ? detachedPos : require().pos();
        return new Location(server.world(dimension), p.x(), p.y(), p.z());
    }

    @Override
    public Location getLocation(Location loc) {
        Location l = getLocation();
        if (loc == null) return l;
        loc.setWorld(l.getWorld());
        loc.setX(l.getX());
        loc.setY(l.getY());
        loc.setZ(l.getZ());
        loc.setYaw(0);
        loc.setPitch(0);
        return loc;
    }

    @Override
    public Vector getVelocity() {
        if (id < 0) return new Vector();
        Vel v = require().vel();
        return new Vector(v.x(), v.y(), v.z());
    }

    @Override
    public void setVelocity(Vector velocity) {
        if (velocity == null) throw new IllegalArgumentException("velocity cannot be null");
        server.core().setEntityVelocity(id, new Vel(velocity.getX(), velocity.getY(), velocity.getZ()));
    }

    @Override
    public boolean teleport(Location location) {
        if (location == null) throw new IllegalArgumentException("location cannot be null");
        Location to = Events.entityTeleport(this, location);
        return to != null && server.core().teleportEntity(id, new Pos(to.getX(), to.getY(), to.getZ()));
    }

    @Override public boolean teleport(Location location, TeleportCause cause) { return teleport(location); }
    @Override public void playEffect(org.bukkit.EntityEffect type) { server.core().animate(id, Animations.of(type)); }
    @Override public boolean teleport(Entity destination) { return teleport(destination.getLocation()); }
    @Override public boolean teleport(Entity destination, TeleportCause cause) { return teleport(destination.getLocation()); }

    @Override
    public void remove() {
        EntityLifeEvents.pluginRemove(this, id);
        server.core().removeEntity(id);
        server.forgetLocal(uuid);
    }

    @Override public int getTicksLived() { return id < 0 ? 0 : require().age(); }
    @Override public void setTicksLived(int value) {
        if (value <= 0) throw new IllegalArgumentException("Age must be at least 1 tick");
    }

    @Override
    public List<Entity> getNearbyEntities(double x, double y, double z) {
        return server.nearbyEntities(getLocation(), x, y, z, this);
    }

    // ---- Entity state kept by the bridge ----

    private EntityLocal local() {
        return server.localOf(uuid);
    }

    /** The custom name lives in the core (every entity has it: it is saved and synced to the clients). */
    @Override
    public String getCustomName() {
        String[] r = id < 0 ? null : server.core().call("entity_prop", Integer.toString(id), "custom_name");
        if (r == null) return local().customName;
        return r.length == 0 || r[0].isEmpty() ? null : r[0];
    }

    @Override
    public void setCustomName(String name) {
        String clipped = name != null && name.length() > 256 ? name.substring(0, 256) : name;
        String[] r = id < 0 ? null : server.core().call("set_entity_prop", Integer.toString(id), "custom_name", clipped == null ? "" : clipped);
        if (r == null) local().customName = clipped;
    }

    @Override
    public boolean isCustomNameVisible() {
        String[] r = id < 0 ? null : server.core().call("entity_prop", Integer.toString(id), "custom_name_visible");
        return r == null ? local().customNameVisible : r.length > 0 && r[0].equals("1");
    }

    @Override
    public void setCustomNameVisible(boolean visible) {
        String[] r = id < 0 ? null : server.core().call("set_entity_prop", Integer.toString(id), "custom_name_visible", visible ? "1" : "0");
        if (r == null) local().customNameVisible = visible;
    }
    @Override public boolean isGlowing() { return local().glowing; }
    @Override public void setGlowing(boolean glowing) { local().glowing = glowing; }
    @Override public boolean isInvulnerable() { return local().invulnerable; }
    @Override public void setInvulnerable(boolean invulnerable) { local().invulnerable = invulnerable; }
    @Override public boolean isSilent() { return local().silent; }
    @Override public void setSilent(boolean silent) { local().silent = silent; }
    @Override public boolean isPersistent() { return local().persistent; }

    @Override public org.bukkit.entity.EntitySnapshot createSnapshot() { return McsEntitySnapshot.of(Entities.typed(this, typeKey)); }
    @Override public String getAsString() { return createSnapshot().getAsString(); }
    @Override public Entity copy() { return ((McsEntitySnapshot) createSnapshot()).pending(server, dimension); }
    @Override public Entity copy(Location to) {
        if (to == null) throw new IllegalArgumentException("location cannot be null");
        return createSnapshot().createEntity(to);
    }
    @Override public void setPersistent(boolean persistent) { local().persistent = persistent; }
    @Override public boolean isVisualFire() { return local().visualFire; }
    @Override public void setVisualFire(boolean fire) { local().visualFire = fire; }
    @Override public boolean isVisibleByDefault() { return local().visibleByDefault; }
    @Override public void setVisibleByDefault(boolean visible) { local().visibleByDefault = visible; }
    @Override public int getFireTicks() { return local().fireTicks; }
    @Override public void setFireTicks(int ticks) { local().fireTicks = ticks; }
    @Override public int getMaxFireTicks() { return 20; }
    @Override public int getFreezeTicks() { return local().freezeTicks; }

    @Override
    public void setFreezeTicks(int ticks) {
        if (ticks < 0) throw new IllegalArgumentException("Freeze ticks cannot be less than 0");
        local().freezeTicks = ticks;
    }

    @Override public int getMaxFreezeTicks() { return 140; }
    @Override public boolean isFrozen() { return local().freezeTicks >= 140; }
    @Override public int getPortalCooldown() { return local().portalCooldown; }
    @Override public void setPortalCooldown(int cooldown) { local().portalCooldown = cooldown; }
    @Override public float getFallDistance() { return local().fallDistance; }
    @Override public void setFallDistance(float distance) { local().fallDistance = distance; }
    @Override public EntityDamageEvent getLastDamageCause() { return local().lastDamageCause; }
    @Override public void setLastDamageCause(EntityDamageEvent event) { local().lastDamageCause = event; }
    @Override public PersistentDataContainer getPersistentDataContainer() { return new McsPdc(local().pdc); }
    @Override public boolean hasGravity() { return true; }
    @Override public void setGravity(boolean gravity) { }
    @Override public boolean isOnGround() { WorldEntityInfo e = info(); return e != null && Math.abs(e.vel().y()) < 1.0e-3; }

    @Override
    public boolean addScoreboardTag(String tag) {
        EntityLocal l = local();
        return l.tags.size() < 1024 && l.tags.add(tag);
    }

    @Override public boolean removeScoreboardTag(String tag) { return local().tags.remove(tag); }
    @Override public Set<String> getScoreboardTags() { return Collections.unmodifiableSet(new LinkedHashSet<>(local().tags)); }

    @Override
    public void setRotation(float yaw, float pitch) {
        if (!Float.isFinite(yaw) || !Float.isFinite(pitch)) throw new IllegalArgumentException("rotation must be finite");
    }

    @Override public Pose getPose() { return Pose.STANDING; }
    @Override public BlockFace getFacing() { return BlockFace.SOUTH; }
    @Override public SpawnCategory getSpawnCategory() { return Entities.spawnCategory(typeKey); }
    @Override public PistonMoveReaction getPistonMoveReaction() { return PistonMoveReaction.MOVE; }

    @Override
    public BoundingBox getBoundingBox() {
        Location l = getLocation();
        double w = getWidth() / 2;
        return new BoundingBox(l.getX() - w, l.getY(), l.getZ() - w, l.getX() + w, l.getY() + getHeight(), l.getZ() + w);
    }

    @Override
    public boolean isInWater() {
        Location l = getLocation();
        Material m = server.world().getBlockAt(l.getBlockX(), (int) Math.floor(l.getY() + 0.1), l.getBlockZ()).getType();
        return m == Material.WATER || m == Material.BUBBLE_COLUMN;
    }

    @Override
    public Set<Player> getTrackedBy() {
        Location l = getLocation();
        double range = server.core().serverSettings().maxViewDistance() * 16.0;
        Set<Player> out = new LinkedHashSet<>();
        for (Player p : server.getOnlinePlayers()) {
            Location pl = p.getLocation();
            if (Math.abs(pl.getX() - l.getX()) <= range && Math.abs(pl.getZ() - l.getZ()) <= range) out.add(p);
        }
        return out;
    }

    @Override public Entity getPassenger() { return Riding.first(server, id); }
    @Override public boolean setPassenger(Entity passenger) { Riding.eject(server, this); return Riding.add(server, this, passenger); }
    @Override public boolean addPassenger(Entity passenger) { return Riding.add(server, this, passenger); }
    @Override public boolean removePassenger(Entity passenger) { return Riding.remove(server, this, passenger); }
    @Override public boolean eject() { return Riding.eject(server, this); }
    @Override public boolean leaveVehicle() { return Riding.leave(server, this); }

    @Override
    public Entity.Spigot spigot() {
        return new Entity.Spigot() {
        };
    }

    // ---- CommandSender / Permissible ----

    @Override public void sendMessage(String message) {}
    @Override public void sendMessage(String... messages) {}
    @Override public void sendMessage(UUID sender, String message) {}
    @Override public void sendMessage(UUID sender, String... messages) {}
    @Override public boolean isOp() { return false; }
    @Override public void setOp(boolean value) { throw new UnsupportedOperationException("An entity cannot be an operator"); }

    private PermissibleBase perms() {
        return local().permissions(this);
    }

    @Override public boolean hasPermission(String name) { return perms().hasPermission(name); }
    @Override public boolean hasPermission(Permission perm) { return perms().hasPermission(perm); }
    @Override public boolean isPermissionSet(String name) { return perms().isPermissionSet(name); }
    @Override public boolean isPermissionSet(Permission perm) { return perms().isPermissionSet(perm); }
    @Override public PermissionAttachment addAttachment(Plugin plugin) { return perms().addAttachment(plugin); }
    @Override public PermissionAttachment addAttachment(Plugin plugin, int ticks) { return perms().addAttachment(plugin, ticks); }
    @Override public PermissionAttachment addAttachment(Plugin plugin, String name, boolean value) { return perms().addAttachment(plugin, name, value); }
    @Override public PermissionAttachment addAttachment(Plugin plugin, String name, boolean value, int ticks) { return perms().addAttachment(plugin, name, value, ticks); }
    @Override public void removeAttachment(PermissionAttachment attachment) { perms().removeAttachment(attachment); }
    @Override public void recalculatePermissions() { perms().recalculatePermissions(); }
    @Override public Set<PermissionAttachmentInfo> getEffectivePermissions() { return perms().getEffectivePermissions(); }

    // Metadatable
    @Override public void setMetadata(String key, MetadataValue value) { meta.set(key, value); }
    @Override public List<MetadataValue> getMetadata(String key) { return new ArrayList<>(meta.get(key)); }
    @Override public boolean hasMetadata(String key) { return meta.has(key); }
    @Override public void removeMetadata(String key, Plugin plugin) { meta.remove(key, plugin); }

    @Override
    public boolean equals(Object o) {
        return o instanceof Entity e && e.getUniqueId().equals(uuid);
    }

    @Override
    public int hashCode() {
        return uuid.hashCode();
    }

    @Override
    public String toString() {
        return "McsEntity{type=" + typeKey + ", id=" + id + "}";
    }

    // ---- sounds (the generic ones unless the vanilla registry has the type's own) ----

    @Override public org.bukkit.Sound getSwimSound() { return Sounds.swim(typeKey); }
    @Override public org.bukkit.Sound getSwimSplashSound() { return Sounds.splash(typeKey); }
    @Override public org.bukkit.Sound getSwimHighSpeedSplashSound() { return Sounds.highSpeedSplash(typeKey); }
}
