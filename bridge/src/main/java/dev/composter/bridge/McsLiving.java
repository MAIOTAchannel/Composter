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
import dev.composter.bridge.stub.LivingEntityStub;

/**
 * A living entity of the core (a mob).
 * A view of one core entity (reads go to the core, so it always shows the current state); an entity that does
 * not exist yet (the subject of an event, entity id -1) is backed by the data it was created from. The rest of
 * the state a plugin can set (custom name, glowing, scoreboard tags, persistent data ...) lives in the bridge's
 * {@link EntityLocal} of that entity. GENERATED from the shared template of {@code McsEntity}/{@code McsLiving}.
 */
final class McsLiving extends LivingEntityStub {
    private final McsServer server;
    private final int id;
    private final UUID uuid;
    private final String typeKey;
    private final int dimension;
    private final Pos detachedPos;
    private final MetaStore meta = new MetaStore();

    McsLiving(McsServer server, WorldEntityInfo info, int dimension) {
        this.server = server;
        this.id = info.entityId();
        this.uuid = info.uuid();
        this.typeKey = info.type();
        this.dimension = dimension;
        this.detachedPos = null;
    }

    private McsLiving(McsServer server, String typeKey, Pos pos, int dimension) {
        this.server = server;
        this.id = -1;
        this.uuid = UUID.randomUUID();
        this.typeKey = typeKey;
        this.dimension = dimension;
        this.detachedPos = pos;
    }

    /** An entity that is about to be created or whose creation is being announced. */
    static McsLiving detached(McsServer server, String typeKey, Pos pos) {
        return detached(server, typeKey, pos, 0);
    }

    static McsLiving detached(McsServer server, String typeKey, Pos pos, int dimension) {
        return new McsLiving(server, typeKey, pos, dimension);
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
    @Override public void swingMainHand() { server.core().animate(id, Animations.SWING_MAIN); }
    @Override public void swingOffHand() { server.core().animate(id, Animations.SWING_OFF); }
    /** The hurt flash; the core's animation has no direction, so {@code yaw} is not used. */
    @Override public void playHurtAnimation(float yaw) { server.core().animate(id, Animations.HURT); }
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

    /** Mobs keep their custom name in the core (it is saved, synced to the clients and set by a name tag). */
    @Override
    public String getCustomName() {
        String[] r = server.core().call("mob_prop", Integer.toString(id), "custom_name");
        if (r == null) return local().customName;
        return r.length == 0 || r[0].isEmpty() ? null : r[0];
    }

    @Override
    public void setCustomName(String name) {
        String clipped = name != null && name.length() > 256 ? name.substring(0, 256) : name;
        String[] r = server.core().call("set_mob_prop", Integer.toString(id), "custom_name", clipped == null ? "" : clipped);
        if (r == null) local().customName = clipped;
    }

    @Override
    public boolean isCustomNameVisible() {
        String[] r = server.core().call("mob_prop", Integer.toString(id), "custom_name_visible");
        return r == null ? local().customNameVisible : r.length > 0 && r[0].equals("1");
    }

    @Override
    public void setCustomNameVisible(boolean visible) {
        String[] r = server.core().call("set_mob_prop", Integer.toString(id), "custom_name_visible", visible ? "1" : "0");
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
        return "McsLiving{type=" + typeKey + ", id=" + id + "}";
    }

    // ---- LivingEntity ----

    @Override public double getHealth() { return require().health(); }

    @Override
    public void setHealth(double health) {
        if (Double.isNaN(health) || health < 0 || health > getMaxHealth()) {
            throw new IllegalArgumentException("Health must be between 0 and " + getMaxHealth() + ", but was " + health);
        }
        double current = getHealth();
        if (health < current) server.core().damageMob(id, (float) (current - health));
    }

    @Override public double getMaxHealth() { return require().maxHealth(); }

    @Override
    public org.bukkit.attribute.AttributeInstance getAttribute(org.bukkit.attribute.Attribute attribute) {
        if (attribute == null) throw new NullPointerException("attribute");
        return MobAttributes.of(server.core(), id, attribute);
    }

    @Override
    public void setMaxHealth(double health) {
        if (health <= 0) throw new IllegalArgumentException("Max health must be > 0");
        if (!server.core().setMobAttribute(id, "max_health", health)) throw new IllegalArgumentException("Cannot set the max health to " + health);
    }

    @Override
    public void resetMaxHealth() {
        org.bukkit.attribute.AttributeInstance a = getAttribute(org.bukkit.attribute.Attribute.MAX_HEALTH);
        if (a != null) a.setBaseValue(a.getDefaultValue());
    }

    @Override
    public void damage(double amount) {
        if (amount < 0) throw new IllegalArgumentException("Damage must be >= 0");
        server.core().damageMob(id, (float) amount);
    }

    @Override public void damage(double amount, Entity source) { damage(amount); }
    @Override public void damage(double amount, org.bukkit.damage.DamageSource source) { damage(amount); }
    @Override public double getEyeHeight() { return getHeight() * 0.85; }
    @Override public double getEyeHeight(boolean ignorePose) { return getEyeHeight(); }

    @Override
    public Location getEyeLocation() {
        Location l = getLocation();
        l.setY(l.getY() + getEyeHeight());
        return l;
    }

    @Override public int getRemainingAir() { return 300; }
    @Override public void setRemainingAir(int air) { }
    @Override public int getMaximumAir() { return 300; }
    @Override public void setMaximumAir(int air) { }
    @Override public boolean hasAI() { return !local().noAi; }
    @Override public void setAI(boolean ai) { local().noAi = !ai; }
    @Override public boolean isCollidable() { return true; }
    @Override public void setCollidable(boolean collidable) { }
    @Override public boolean isLeashed() { return false; }
    @Override public boolean getRemoveWhenFarAway() { return !local().persistent; }
    @Override public void setRemoveWhenFarAway(boolean remove) { local().persistent = !remove; }
    @Override public boolean getCanPickupItems() { return false; }
    @Override public void setCanPickupItems(boolean pickup) { }
    @Override public boolean isGliding() { return local().gliding; }
    @Override public void setGliding(boolean gliding) { local().gliding = gliding; }
    @Override public boolean isSwimming() { return local().swimming; }
    @Override public void setSwimming(boolean swimming) { local().swimming = swimming; }
    @Override public void setRiptiding(boolean riptiding) { local().riptiding = riptiding; }
    @Override public boolean isClimbing() { return false; }
    @Override public boolean isInvisible() { return hasPotionEffect(Effects.type(13)); }
    @Override public void setInvisible(boolean invisible) { }
    @Override public boolean isSleeping() { return false; }

    // ---- potion effects (the core's effects) ----

    @Override
    public boolean addPotionEffect(org.bukkit.potion.PotionEffect effect) {
        return server.core().addEffect(null, id, Effects.toDto(effect));
    }

    @Override
    public boolean addPotionEffect(org.bukkit.potion.PotionEffect effect, boolean force) {
        return addPotionEffect(effect);
    }

    @Override
    public boolean addPotionEffects(java.util.Collection<org.bukkit.potion.PotionEffect> effects) {
        boolean all = true;
        for (org.bukkit.potion.PotionEffect e : effects) all &= addPotionEffect(e);
        return all;
    }

    @Override
    public boolean hasPotionEffect(org.bukkit.potion.PotionEffectType type) {
        return getPotionEffect(type) != null;
    }

    @Override
    public org.bukkit.potion.PotionEffect getPotionEffect(org.bukkit.potion.PotionEffectType type) {
        for (org.bukkit.potion.PotionEffect e : getActivePotionEffects()) if (e.getType().equals(type)) return e;
        return null;
    }

    @Override
    public void removePotionEffect(org.bukkit.potion.PotionEffectType type) {
        int effect = Effects.id(type);
        if (effect >= 0) server.core().removeEffect(null, id, effect);
    }

    @Override
    public java.util.Collection<org.bukkit.potion.PotionEffect> getActivePotionEffects() {
        List<Dto.EffectDto> list = server.core().effects(null, id);
        List<org.bukkit.potion.PotionEffect> out = new ArrayList<>();
        if (list != null) for (Dto.EffectDto e : list) out.add(Effects.fromDto(e));
        return out;
    }

    // ---- LivingEntity state kept by the bridge (LivingExtras) and ray casts (Rays) ----

    @Override public double getAbsorptionAmount() { return LivingExtras.absorption(this); }
    @Override public void setAbsorptionAmount(double amount) { LivingExtras.absorption(this, amount); }
    @Override public int getArrowCooldown() { return LivingExtras.of(this).arrowCooldown; }
    @Override public void setArrowCooldown(int ticks) { LivingExtras.of(this).arrowCooldown = ticks; }
    @Override public int getArrowsInBody() { return LivingExtras.of(this).arrows; }
    @Override public void setArrowsInBody(int count) { LivingExtras.of(this).arrows = Math.max(0, count); }
    @Override public org.bukkit.entity.Player getKiller() { return null; }
    @Override public double getLastDamage() { return LivingExtras.of(this).lastDamage; }
    @Override public void setLastDamage(double damage) { LivingExtras.of(this).lastDamage = damage; }
    @Override public int getMaximumNoDamageTicks() { return LivingExtras.of(this).maxNoDamage; }
    @Override public void setMaximumNoDamageTicks(int ticks) { LivingExtras.of(this).maxNoDamage = ticks; }
    @Override public int getNoActionTicks() { return LivingExtras.of(this).noAction; }
    @Override public void setNoActionTicks(int ticks) { LivingExtras.of(this).noAction = ticks; }
    @Override public int getNoDamageTicks() { return LivingExtras.of(this).noDamage; }
    @Override public void setNoDamageTicks(int ticks) { LivingExtras.of(this).noDamage = ticks; }
    @Override public org.bukkit.inventory.ItemStack getItemInUse() { return null; }
    @Override public int getItemInUseTicks() { return 0; }
    @Override public void setItemInUseTicks(int ticks) { }
    @Override public boolean isRiptiding() { return local().riptiding; }
    @Override public boolean canBreatheUnderwater() { return LivingExtras.breathesUnderwater(this); }
    @Override public org.bukkit.entity.EntityCategory getCategory() { return org.bukkit.entity.EntityCategory.NONE; }
    @Override public org.bukkit.entity.Entity getLeashHolder() { throw new IllegalStateException("Entity not leashed"); }
    @Override public boolean setLeashHolder(org.bukkit.entity.Entity holder) { return false; }
    @Override public java.util.Set<java.util.UUID> getCollidableExemptions() { return LivingExtras.of(this).collidableExemptions; }
    @Override public org.bukkit.block.Block getTargetBlock(java.util.Set<org.bukkit.Material> transparent, int maxDistance) { return Rays.targetBlock(this, transparent, maxDistance); }
    @Override public java.util.List<org.bukkit.block.Block> getLineOfSight(java.util.Set<org.bukkit.Material> transparent, int maxDistance) { return Rays.lineOfSight(this, transparent, maxDistance); }
    @Override public java.util.List<org.bukkit.block.Block> getLastTwoTargetBlocks(java.util.Set<org.bukkit.Material> transparent, int maxDistance) { return Rays.lastTwo(this, transparent, maxDistance); }
    @Override public org.bukkit.block.Block getTargetBlockExact(int maxDistance) { return Rays.targetExact(this, maxDistance, org.bukkit.FluidCollisionMode.NEVER); }
    @Override public org.bukkit.block.Block getTargetBlockExact(int maxDistance, org.bukkit.FluidCollisionMode mode) { return Rays.targetExact(this, maxDistance, mode); }
    @Override public boolean hasLineOfSight(org.bukkit.entity.Entity other) { return Rays.lineOfSightTo(this, other); }
    @Override public org.bukkit.util.RayTraceResult rayTraceBlocks(double maxDistance) { return rayTraceBlocks(maxDistance, org.bukkit.FluidCollisionMode.NEVER); }
    @Override public org.bukkit.util.RayTraceResult rayTraceBlocks(double maxDistance, org.bukkit.FluidCollisionMode mode) {
        Location eye = getEyeLocation();
        return Rays.blocks(getWorld(), eye, eye.getDirection(), maxDistance, mode, false);
    }

    // ---- sounds (the type's own when the vanilla registry has it, else the generic ones of LivingEntity) ----

    @Override public org.bukkit.Sound getHurtSound() { return Sounds.hurt(typeKey); }
    @Override public org.bukkit.Sound getDeathSound() { return Sounds.death(typeKey); }
    @Override public org.bukkit.Sound getSwimSound() { return Sounds.swim(typeKey); }
    @Override public org.bukkit.Sound getSwimSplashSound() { return Sounds.splash(typeKey); }
    @Override public org.bukkit.Sound getSwimHighSpeedSplashSound() { return Sounds.highSpeedSplash(typeKey); }
    @Override public org.bukkit.Sound getFallDamageSoundSmall() { return Sounds.smallFall(typeKey); }
    @Override public org.bukkit.Sound getFallDamageSoundBig() { return Sounds.bigFall(typeKey); }
    @Override public org.bukkit.Sound getFallDamageSound(int fallHeight) { return fallHeight > 4 ? getFallDamageSoundBig() : getFallDamageSoundSmall(); }

    @Override
    public org.bukkit.Sound getEatingSound(org.bukkit.inventory.ItemStack item) {
        if (item == null) throw new IllegalArgumentException("item");
        return Sounds.sound(Sounds.drinkable(item.getType()) ? "entity.generic.drink" : "entity.generic.eat");
    }

    @Override
    public org.bukkit.Sound getDrinkingSound(org.bukkit.inventory.ItemStack item) {
        if (item == null) throw new IllegalArgumentException("item");
        return Sounds.sound("entity.generic.drink");
    }

    // ---- API round 9 ----

    @Override public org.bukkit.Color getWaypointColor() { return Api9.waypointColor(server, uuid); }
    @Override public void setWaypointColor(org.bukkit.Color color) { Api9.setWaypointColor(server, uuid, color); }
    @Override public org.bukkit.NamespacedKey getWaypointStyle() { return Api9.waypointStyle(server, uuid); }
    @Override public void setWaypointStyle(org.bukkit.NamespacedKey style) { Api9.setWaypointStyle(server, uuid, style); }

    @Override
    public org.bukkit.inventory.EntityEquipment getEquipment() {
        return new McsExtras.McsMobEquipment(server, this, local());
    }

    @Override public <T> T getMemory(org.bukkit.entity.memory.MemoryKey<T> key) { return Api9.getMemory(server, id, key); }
    @Override public <T> void setMemory(org.bukkit.entity.memory.MemoryKey<T> key, T value) { Api9.setMemory(server, id, key, value); }

    @Override public <T extends org.bukkit.entity.Projectile> T launchProjectile(Class<? extends T> projectile) { return launchProjectile(projectile, null); }

    @Override
    @SuppressWarnings("unchecked")
    public <T extends org.bukkit.entity.Projectile> T launchProjectile(Class<? extends T> projectile, Vector velocity) {
        return (T) Api9.launch(this, (Class<T>) projectile, velocity);
    }

    /** A melee attack: the target takes this mob's attack damage. */
    @Override
    public void attack(Entity target) {
        if (target == null) throw new IllegalArgumentException("target");
        org.bukkit.attribute.AttributeInstance damage = getAttribute(org.bukkit.attribute.Attribute.ATTACK_DAMAGE);
        if (damage == null) throw new IllegalStateException(getName() + " has no attack damage");
        if (!(target instanceof org.bukkit.entity.Damageable d)) throw new IllegalArgumentException("The target cannot be hurt");
        d.damage(damage.getValue(), this);
    }
}
