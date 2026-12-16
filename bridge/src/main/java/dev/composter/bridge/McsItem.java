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
import org.bukkit.inventory.ItemStack;
import org.bukkit.metadata.MetadataValue;
import org.bukkit.permissions.PermissibleBase;
import org.bukkit.permissions.Permission;
import org.bukkit.permissions.PermissionAttachment;
import org.bukkit.permissions.PermissionAttachmentInfo;
import org.bukkit.persistence.PersistentDataContainer;
import org.bukkit.plugin.Plugin;
import org.bukkit.util.BoundingBox;
import org.bukkit.util.Vector;

import dev.composter.bridge.Dto.EntityInfo;
import dev.composter.bridge.Dto.ItemState;
import dev.composter.bridge.Dto.Pos;
import dev.composter.bridge.Dto.Stack;
import dev.composter.bridge.Dto.Vel;
import dev.composter.bridge.stub.ItemStub;

/**
 * A dropped item. A view of one core entity (reads go to the core, so it always shows the current state); an
 * item that does not exist yet (the subject of {@code ItemSpawn} / {@code PlayerDropItem}, entity id -1) is
 * backed by the data of the event instead (its pickup delay, owner and so on are kept on the object and do not
 * reach the core).
 *
 * <p>Position, velocity, stack, pickup delay, owner, thrower, lifetime, gravity and age are the core's state. The
 * rest of the entity state a plugin can set (custom name, glowing, scoreboard tags, persistent data ...) lives in
 * the bridge's {@link EntityLocal} of that entity.
 */
final class McsItem extends ItemStub {
    private final McsServer server;
    private final int id;
    private final UUID uuid;
    private Stack detachedStack;
    private final Pos detachedPos;
    private ItemState detachedState;
    private final MetaStore meta = new MetaStore();

    private final int dimension;

    McsItem(McsServer server, EntityInfo info) {
        this(server, info, 0);
    }

    McsItem(McsServer server, EntityInfo info, int dimension) {
        this.dimension = dimension;
        this.server = server;
        this.id = info.entityId();
        this.uuid = info.uuid();
        this.detachedStack = null;
        this.detachedPos = null;
    }

    private McsItem(McsServer server, Stack stack, Pos pos, int dimension) {
        this.dimension = dimension;
        this.server = server;
        this.id = -1;
        this.uuid = UUID.randomUUID();
        this.detachedStack = stack;
        this.detachedPos = pos;
        // What the core gives a fresh block drop.
        this.detachedState = new ItemState(10, 0, 0, false, true, null, null, false);
    }

    /** An item entity that is about to be created. */
    static McsItem detached(McsServer server, Stack stack, Pos pos) {
        return new McsItem(server, stack, pos, 0);
    }

    static McsItem detached(McsServer server, Stack stack, Pos pos, int dimension) {
        return new McsItem(server, stack, pos, dimension);
    }

    /** The stack of an item that does not exist yet, as a plugin left it. */
    Stack detachedStack() { return detachedStack; }

    private EntityInfo info() {
        return id < 0 ? null : server.core().entity(id);
    }

    private EntityInfo require() {
        EntityInfo e = info();
        if (e == null) throw new IllegalStateException("The item entity no longer exists");
        return e;
    }

    @Override public int getEntityId() { return id; }
    @Override public UUID getUniqueId() { return uuid; }
    @Override public EntityType getType() { return EntityType.ITEM; }
    @Override public Server getServer() { return server; }
    @Override public World getWorld() { return server.world(dimension); }
    @Override public boolean isValid() { return info() != null; }
    @Override public boolean isDead() { return info() == null; }
    @Override public boolean isInWorld() { return info() != null; }
    @Override public double getHeight() { return 0.25; }
    @Override public double getWidth() { return 0.25; }
    @Override public boolean isEmpty() { return true; }
    @Override public List<Entity> getPassengers() { return List.of(); }
    @Override public boolean isInsideVehicle() { return false; }
    @Override public Entity getVehicle() { return null; }
    @Override public String getName() { return "item"; }

    @Override
    public Location getLocation() {
        if (id < 0) return new Location(server.world(dimension), detachedPos.x(), detachedPos.y(), detachedPos.z());
        Pos p = require().pos();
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

    @Override
    public ItemStack getItemStack() {
        if (id < 0) return Items.live(detachedStack, st -> detachedStack = Items.toDto(st));
        Stack s = require().stack();
        return Items.live(s, st -> server.core().setEntityItem(id, Items.toDto(st)));
    }

    @Override
    public void setItemStack(ItemStack stack) {
        Stack s = Items.toDto(stack);
        if (s == null) throw new IllegalArgumentException("Cannot set the item of an item entity to air");
        if (id < 0) {
            detachedStack = s;
            return;
        }
        if (!server.core().setEntityItem(id, s)) throw new IllegalStateException("The core refused the stack (entity gone or stack invalid)");
    }

    @Override
    public int getTicksLived() {
        return id < 0 ? 0 : require().age();
    }

    @Override
    public List<Entity> getNearbyEntities(double x, double y, double z) {
        return server.nearbyEntities(getLocation(), x, y, z, this);
    }

    // ---- Item: the core's item state ----

    private ItemState state() {
        if (id < 0) return detachedState;
        ItemState s = server.core().itemState(id);
        if (s == null) throw new IllegalStateException("The item entity no longer exists");
        return s;
    }

    private void put(ItemState s) {
        if (id < 0) {
            detachedState = s;
        } else if (!server.core().setItemState(id, s)) {
            throw new IllegalStateException("The item entity no longer exists");
        }
    }

    @Override public int getPickupDelay() { return state().pickupDelay(); }

    @Override
    public void setPickupDelay(int delay) {
        put(state().withPickupDelay(Math.max(0, Math.min(delay, Short.MAX_VALUE))));
    }

    @Override public UUID getOwner() { return state().owner(); }
    @Override public void setOwner(UUID owner) { put(state().withOwner(owner)); }
    @Override public UUID getThrower() { return state().thrower(); }
    @Override public void setThrower(UUID thrower) { put(state().withThrower(thrower)); }
    @Override public boolean isUnlimitedLifetime() { return state().unlimitedLifetime(); }
    @Override public void setUnlimitedLifetime(boolean unlimited) { put(state().withUnlimitedLifetime(unlimited)); }
    @Override public boolean hasGravity() { return state().gravity(); }
    @Override public void setGravity(boolean gravity) { put(state().withGravity(gravity)); }
    @Override public boolean isOnGround() { return state().onGround(); }

    @Override
    public void setTicksLived(int value) {
        if (value <= 0) throw new IllegalArgumentException("Age must be at least 1 tick");
        put(state().withTicksAndAge(value));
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

    @Override public org.bukkit.entity.EntitySnapshot createSnapshot() { return McsEntitySnapshot.of(this); }
    @Override public String getAsString() { return createSnapshot().getAsString(); }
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
        // A dropped item has no heading that gameplay can see; the core keeps its own spin angle.
    }

    @Override public Pose getPose() { return Pose.STANDING; }
    @Override public BlockFace getFacing() { return BlockFace.SOUTH; }
    @Override public SpawnCategory getSpawnCategory() { return SpawnCategory.MISC; }
    @Override public PistonMoveReaction getPistonMoveReaction() { return PistonMoveReaction.MOVE; }

    @Override
    public BoundingBox getBoundingBox() {
        Location l = getLocation();
        return new BoundingBox(l.getX() - 0.125, l.getY(), l.getZ() - 0.125, l.getX() + 0.125, l.getY() + 0.25, l.getZ() + 0.125);
    }

    @Override
    public boolean isInWater() {
        Location l = getLocation();
        Material m = server.world().getBlockAt(l.getBlockX(), (int) Math.floor(l.getY() + 0.125), l.getBlockZ()).getType();
        return m == Material.WATER || m == Material.BUBBLE_COLUMN;
    }

    /** The players within the view distance (a player tracks every entity in the chunks it can see). */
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

    // Passengers and vehicles: an item entity can neither carry nor ride.
    @Override public Entity getPassenger() { return null; }
    @Override public boolean setPassenger(Entity passenger) { return false; }
    @Override public boolean addPassenger(Entity passenger) { return false; }
    @Override public boolean removePassenger(Entity passenger) { return false; }
    @Override public boolean eject() { return false; }
    @Override public boolean leaveVehicle() { return false; }

    @Override
    public Entity copy() {
        return copy(getLocation());
    }

    @Override
    public Entity copy(Location to) {
        if (to == null) throw new IllegalArgumentException("location cannot be null");
        Stack s = id < 0 ? detachedStack : require().stack();
        int copyId = server.core().spawnItem(new Pos(to.getX(), to.getY(), to.getZ()), s, new Vel(0, 0, 0));
        if (copyId < 0) throw new IllegalStateException("The core could not create the item");
        EntityInfo info = server.core().entity(copyId);
        server.localOf(info.uuid()).copyFrom(local());
        return new McsItem(server, info);
    }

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
    @Override public void setOp(boolean value) { throw new UnsupportedOperationException("An item entity cannot be an operator"); }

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
        return o instanceof McsItem i && i.uuid.equals(uuid);
    }

    @Override
    public int hashCode() {
        return uuid.hashCode();
    }

    @Override
    public String toString() {
        return "McsItem{id=" + id + "}";
    }

    // ---- sounds: an item entity uses the generic ones of Entity ----

    @Override public org.bukkit.Sound getSwimSound() { return Sounds.sound("entity.generic.swim"); }
    @Override public org.bukkit.Sound getSwimSplashSound() { return Sounds.sound("entity.generic.splash"); }
    @Override public org.bukkit.Sound getSwimHighSpeedSplashSound() { return Sounds.sound("entity.generic.splash"); }
}
