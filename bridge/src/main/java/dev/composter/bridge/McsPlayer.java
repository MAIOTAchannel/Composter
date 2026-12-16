package dev.composter.bridge;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.net.InetAddress;
import java.time.Duration;
import java.time.Instant;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Date;
import java.util.List;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ThreadLocalRandom;
import java.util.concurrent.atomic.AtomicBoolean;

import org.bukkit.BanEntry;
import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.Server;
import org.bukkit.Sound;
import org.bukkit.SoundCategory;
import org.bukkit.World;
import org.bukkit.attribute.Attribute;
import org.bukkit.attribute.AttributeInstance;
import org.bukkit.attribute.AttributeModifier;
import org.bukkit.damage.DamageSource;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.HumanEntity;
import org.bukkit.entity.Player;
import org.bukkit.event.player.PlayerTeleportEvent.TeleportCause;
import org.bukkit.inventory.EntityEquipment;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryView;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.PlayerInventory;
import org.bukkit.metadata.MetadataValue;
import org.bukkit.permissions.Permission;
import org.bukkit.permissions.PermissionAttachment;
import org.bukkit.permissions.PermissionAttachmentInfo;
import org.bukkit.plugin.Plugin;
import org.bukkit.profile.PlayerProfile;
import org.bukkit.scoreboard.Scoreboard;
import org.bukkit.util.Vector;

import dev.composter.bridge.Dto.PlayerInfo;
import dev.composter.bridge.Dto.Pos;
import dev.composter.bridge.Dto.Rot;
import dev.composter.bridge.Dto.SlotRef;
import dev.composter.bridge.Dto.Vel;
import dev.composter.bridge.stub.PlayerStub;
import net.md_5.bungee.api.ChatMessageType;
import net.md_5.bungee.api.chat.BaseComponent;

/** A player. One instance per player for as long as the player is online. */
final class McsPlayer extends PlayerStub {
    private final McsServer server;
    private final UUID uuid;
    private final String name;
    private final PermDelegate perms;
    private final MetaStore meta = new MetaStore();
    private volatile String displayName;
    private volatile String listName;
    private volatile boolean op;
    private final AtomicBoolean commandPermissionsDirty = new AtomicBoolean(true);
    private List<String> advertisedCommands;
    private String listHeader = "";
    private String listFooter = "";
    private McsPlayerInventory inventory;
    private Scoreboard scoreboard;
    private McsInventoryView.Kind openKind;
    private InventoryView eventInventoryView;
    private long eventContainer = -1;
    /** What the sidebar sync last sent for this player (see {@link McsScoreboardManager#flush}). */
    Dto.Sidebar lastSidebar;
    boolean sidebarSent;
    /** Set when a plugin kicked this player; the chat delivery then drops the player's message. */
    volatile boolean kicked;

    McsPlayer(McsServer server, UUID uuid, String name) {
        this.server = server;
        this.uuid = uuid;
        this.name = name;
        this.displayName = name;
        // Last: PermissibleBase hashes this object (by uuid) while registering itself.
        this.perms = new PermDelegate(this, () -> commandPermissionsDirty.set(true));
    }

    /** Releases what the permissible holds; called when the player object is discarded (login failed, quit). */
    void dispose() {
        // The permissible keeps no state outside this object; nothing to release. A leaving player ends their talks.
        McsConversations c = conversations;
        if (c != null) c.abandonAll();
    }

    private CoreBackend core() {
        return server.core();
    }

    private PlayerInfo requireState() {
        PlayerInfo s = core().player(uuid);
        if (s == null) throw new IllegalStateException("Player " + name + " is not online");
        return s;
    }

    int heldSlot() {
        return requireState().heldSlot();
    }

    McsInventoryView.Kind openKind() {
        return openKind;
    }

    void openKind(McsInventoryView.Kind kind) {
        this.openKind = kind;
    }

    // -- identity ------------------------------------------------------------------------------

    @Override public String getName() { return name; }
    @Override public UUID getUniqueId() { return uuid; }
    @Override public String getDisplayName() { return displayName; }
    @Override public void setDisplayName(String n) { this.displayName = n == null ? this.name : n; }
    @Override public String getPlayerListName() { return listName == null ? name : listName; }

    @Override
    public void setPlayerListName(String n) {
        core().setPlayerListName(uuid, n);
        this.listName = n;
    }

    @Override public String getPlayerListHeader() { return listHeader.isEmpty() ? null : listHeader; }
    @Override public String getPlayerListFooter() { return listFooter.isEmpty() ? null : listFooter; }

    @Override
    public void setPlayerListHeader(String header) {
        setPlayerListHeaderFooter(header, listFooter);
    }

    @Override
    public void setPlayerListFooter(String footer) {
        setPlayerListHeaderFooter(listHeader, footer);
    }

    @Override
    public void setPlayerListHeaderFooter(String header, String footer) {
        listHeader = header == null ? "" : header;
        listFooter = footer == null ? "" : footer;
        core().setPlayerListHeaderFooter(uuid, listHeader, listFooter);
    }

    @Override public Player getPlayer() { return isOnline() ? this : null; }
    @Override public EntityType getType() { return EntityType.PLAYER; }
    @Override public Server getServer() { return server; }
    @Override public int getEntityId() { return requireState().entityId(); }

    @Override
    public boolean isOnline() {
        // Off the primary thread the core is out of reach: use the thread-safe snapshot.
        return server.isPrimaryThread() ? core().player(uuid) != null : server.isOnlineSnapshot(uuid);
    }

    @Override public boolean isValid() { return isOnline(); }
    @Override public boolean isDead() { return requireState().dead(); }
    @Override public boolean hasPlayedBefore() { return server.access().hasPlayed(uuid); }
    @Override public long getFirstPlayed() { return server.access().firstPlayed(uuid); }
    @Override public long getLastPlayed() { return isOnline() ? System.currentTimeMillis() : server.access().lastPlayed(uuid); }
    @Override public boolean isBanned() { return server.access().isBanned(uuid); }
    @Override public boolean isWhitelisted() { return server.access().isWhitelisted(uuid); }
    @Override public void setWhitelisted(boolean value) { server.access().setWhitelisted(uuid, name, value); }

    @Override
    public BanEntry<PlayerProfile> ban(String reason, Date expires, String source) {
        return server.access().profileBans().addBan(new McsProfile(uuid, name), reason, expires, source);
    }

    @Override
    public BanEntry<PlayerProfile> ban(String reason, Date expires, String source, boolean kickPlayer) {
        BanEntry<PlayerProfile> e = ban(reason, expires, source);
        if (kickPlayer) kickPlayer(reason);
        return e;
    }

    @Override
    public BanEntry<PlayerProfile> ban(String reason, Instant expires, String source) {
        return ban(reason, expires == null ? null : Date.from(expires), source);
    }

    @Override
    public BanEntry<PlayerProfile> ban(String reason, Instant expires, String source, boolean kickPlayer) {
        return ban(reason, expires == null ? null : Date.from(expires), source, kickPlayer);
    }

    @Override
    public BanEntry<PlayerProfile> ban(String reason, Duration duration, String source) {
        return ban(reason, duration == null ? null : Date.from(Instant.now().plus(duration)), source);
    }

    @Override
    public BanEntry<PlayerProfile> ban(String reason, Duration duration, String source, boolean kickPlayer) {
        return ban(reason, duration == null ? null : Date.from(Instant.now().plus(duration)), source, kickPlayer);
    }

    // -- state ---------------------------------------------------------------------------------

    @Override public World getWorld() { return server.world(core().playerDimension(uuid)); }

    @Override
    public Location getLocation() {
        PlayerInfo s = requireState();
        return new Location(getWorld(), s.pos().x(), s.pos().y(), s.pos().z(), s.rot().yaw(), s.rot().pitch());
    }

    @Override
    public Location getRespawnLocation() {
        double[] p = core().respawnPoint(uuid);
        if (p == null) return null;
        return new Location(server.world((int) p[0]), p[1], p[2], p[3]);
    }

    @Override public Location getBedSpawnLocation() { return getRespawnLocation(); }

    @Override
    public void setRespawnLocation(Location location) {
        setRespawnLocation(location, false);
    }

    @Override
    public void setRespawnLocation(Location location, boolean force) {
        if (location == null) {
            core().setRespawnPoint(uuid, 0, 0, 0, 0, false, true);
            return;
        }
        if (!(location.getWorld() instanceof McsWorld w)) throw new IllegalArgumentException("Unknown world");
        core().setRespawnPoint(uuid, w.dimension(), location.getBlockX(), location.getBlockY(), location.getBlockZ(), force, false);
    }

    public void setBedSpawnLocation(Location location) { setRespawnLocation(location, false); }
    public void setBedSpawnLocation(Location location, boolean force) { setRespawnLocation(location, force); }

    @Override
    public Location getLocation(Location loc) {
        if (loc == null) return getLocation();
        Location l = getLocation();
        loc.setWorld(l.getWorld());
        loc.setX(l.getX());
        loc.setY(l.getY());
        loc.setZ(l.getZ());
        loc.setYaw(l.getYaw());
        loc.setPitch(l.getPitch());
        return loc;
    }

    @Override
    public Location getEyeLocation() {
        Location l = getLocation();
        l.setY(l.getY() + getEyeHeight());
        return l;
    }

    @Override public double getEyeHeight() { return getEyeHeight(false); }
    @Override public double getEyeHeight(boolean ignorePose) { return !ignorePose && requireState().sneaking() ? 1.27 : 1.62; }
    @Override public double getHeight() { return requireState().sneaking() ? 1.5 : 1.8; }
    @Override public double getWidth() { return 0.6; }
    @Override public boolean isOnGround() { return requireState().onGround(); }
    @Override public boolean isSneaking() { return requireState().sneaking(); }
    @Override public void setSneaking(boolean sneak) { core().setPlayerStatus(uuid, "sneak", sneak ? 1 : 0); }
    @Override public void setSprinting(boolean sprinting) { core().setPlayerStatus(uuid, "sprint", sprinting ? 1 : 0); }
    @Override public boolean isSprinting() { return requireState().sprinting(); }

    @Override
    public Vector getVelocity() {
        // The core does not track player velocity (client movement is authoritative), so this is always zero.
        requireState();
        return new Vector();
    }

    @Override
    public void setVelocity(Vector v) {
        if (v == null) throw new IllegalArgumentException("velocity cannot be null");
        core().setVelocity(uuid, new Vel(v.getX(), v.getY(), v.getZ()));
    }

    @Override
    public GameMode getGameMode() {
        return switch (requireState().gameMode()) {
            case 1 -> GameMode.CREATIVE;
            case 2 -> GameMode.ADVENTURE;
            case 3 -> GameMode.SPECTATOR;
            default -> GameMode.SURVIVAL;
        };
    }

    @Override
    public void setGameMode(GameMode mode) {
        if (mode == null) throw new IllegalArgumentException("GameMode cannot be null");
        int m = switch (mode) {
            case SURVIVAL -> 0;
            case CREATIVE -> 1;
            case ADVENTURE -> 2;
            case SPECTATOR -> 3;
        };
        GameMode old = getGameMode();
        if (old == mode) return;
        org.bukkit.event.player.PlayerGameModeChangeEvent event = new org.bukkit.event.player.PlayerGameModeChangeEvent(this, mode);
        Events.call(event);
        if (event.isCancelled()) return;
        if (core().setGameMode(uuid, m)) previousGameMode = old;
    }

    @Override
    public boolean teleport(Location location) {
        return teleport(location, TeleportCause.PLUGIN);
    }

    /** Fires {@link org.bukkit.event.player.PlayerTeleportEvent} (cancel, or change the destination), then moves the player. */
    @Override
    public boolean teleport(Location location, TeleportCause cause) {
        if (location == null) throw new IllegalArgumentException("location cannot be null");
        if (cause == null) throw new IllegalArgumentException("cause cannot be null");
        org.bukkit.event.player.PlayerTeleportEvent event = new org.bukkit.event.player.PlayerTeleportEvent(this, getLocation(), location.clone(), cause);
        Events.call(event);
        if (event.isCancelled() || event.getTo() == null) return false;
        return moveTo(event.getTo());
    }

    private boolean moveTo(Location location) {
        Pos pos = new Pos(location.getX(), location.getY(), location.getZ());
        Rot rot = new Rot(location.getYaw(), location.getPitch());
        // Another world: the player changes dimension.
        if (location.getWorld() instanceof McsWorld target && target.dimension() != core().playerDimension(uuid)) {
            return core().teleportDimension(uuid, target.dimension(), pos, rot);
        }
        return core().teleport(uuid, pos, rot);
    }

    @Override public boolean teleport(Entity destination) { return teleport(destination.getLocation()); }
    @Override public boolean teleport(Entity destination, TeleportCause cause) { return teleport(destination.getLocation(), cause); }

    @Override
    public List<Entity> getNearbyEntities(double x, double y, double z) {
        return server.nearbyEntities(getLocation(), x, y, z, this);
    }

    // -- living entity -------------------------------------------------------------------------

    @Override public double getHealth() { return requireState().health(); }

    @Override
    public void setHealth(double health) {
        if (Double.isNaN(health) || health < 0 || health > 20) {
            throw new IllegalArgumentException("Health must be between 0 and 20, but was " + health);
        }
        core().setHealth(uuid, (float) health);
    }

    @Override public double getMaxHealth() { return status().maxHealth(); }

    @Override
    public void setMaxHealth(double health) {
        if (health <= 0) throw new IllegalArgumentException("Max health must be > 0");
        if (!core().setPlayerAttributeBase(uuid, "max_health", health)) throw new IllegalArgumentException("Cannot set the max health to " + health);
    }

    @Override
    public void damage(double amount) {
        if (amount < 0) throw new IllegalArgumentException("Damage must be >= 0");
        core().damage(uuid, (float) amount);
    }

    @Override public void damage(double amount, Entity source) { damage(amount); }
    @Override public void damage(double amount, DamageSource source) { damage(amount); }

    @Override
    public AttributeInstance getAttribute(Attribute attribute) {
        if (attribute == null) throw new NullPointerException("attribute");
        return PlayerAttributes.of(core(), uuid, attribute);
    }
    private int hungerRate(int which) {
        requireState();
        int[] rates = core().hungerRates(uuid);
        if (rates == null) throw new IllegalStateException("The player is not online");
        return rates[which];
    }

    private void hungerRate(int which, int ticks) {
        if (ticks <= 0) throw new IllegalArgumentException("The rate must be positive: " + ticks);
        if (!core().setHungerRate(uuid, which, ticks)) throw new IllegalStateException("The player is not online");
    }

    @Override public int getSaturatedRegenRate() { return hungerRate(0); }
    @Override public void setSaturatedRegenRate(int ticks) { hungerRate(0, ticks); }
    @Override public int getUnsaturatedRegenRate() { return hungerRate(1); }
    @Override public void setUnsaturatedRegenRate(int ticks) { hungerRate(1, ticks); }
    @Override public int getStarvationRate() { return hungerRate(2); }
    @Override public void setStarvationRate(int ticks) { hungerRate(2, ticks); }

    @Override public int getFoodLevel() { return requireState().food(); }

    @Override
    public void setFoodLevel(int food) {
        PlayerInfo s = requireState();
        core().setFood(uuid, Math.max(0, Math.min(20, food)), s.saturation());
    }

    @Override public float getSaturation() { return requireState().saturation(); }

    @Override
    public void setSaturation(float saturation) {
        PlayerInfo s = requireState();
        core().setFood(uuid, s.food(), Math.max(0f, Math.min(saturation, s.food())));
    }

    // -- experience (level, bar progress and total points live in the core) -----------------------

    /** {@code {level, total, progressBits}}; zeros while the player is offline. */
    private int[] xp() {
        int[] x = core().experience(uuid);
        return x.length == 3 ? x : new int[] {0, 0, 0};
    }

    @Override public float getExp() { return Float.intBitsToFloat(xp()[2]); }
    @Override public int getLevel() { return xp()[0]; }
    @Override public int getTotalExperience() { return xp()[1]; }

    @Override
    public void setExp(float exp) {
        if (!(exp >= 0f && exp <= 1f)) throw new IllegalArgumentException("Experience progress must be between 0.0 and 1.0 (" + exp + ")");
        int[] x = xp();
        core().setExperience(uuid, x[0], exp, x[1]);
    }

    @Override
    public void setLevel(int level) {
        if (level < 0) throw new IllegalArgumentException("Level must not be negative (" + level + ")");
        int[] x = xp();
        core().setExperience(uuid, level, Float.intBitsToFloat(x[2]), x[1]);
    }

    @Override
    public void setTotalExperience(int exp) {
        if (exp < 0) throw new IllegalArgumentException("Total experience must not be negative (" + exp + ")");
        int[] x = xp();
        core().setExperience(uuid, x[0], Float.intBitsToFloat(x[2]), exp);
    }

    @Override
    public void giveExp(int amount) {
        core().giveExperience(uuid, amount);
    }

    @Override
    public int getExpToLevel() {
        int level = getLevel();
        if (level >= 30) return 112 + (level - 30) * 9;
        if (level >= 15) return 37 + (level - 15) * 5;
        return 7 + level * 2;
    }

    @Override
    public void giveExpLevels(int amount) {
        core().giveExperienceLevels(uuid, amount);
    }

    // -- inventories ---------------------------------------------------------------------------

    @Override
    public PlayerInventory getInventory() {
        McsPlayerInventory inv = inventory;
        if (inv == null) inventory = inv = new McsPlayerInventory(server, this);
        return inv;
    }

    @Override
    public EntityEquipment getEquipment() {
        McsPlayerInventory inv = (McsPlayerInventory) getInventory();
        InvocationHandler h = (proxy, m, a) -> {
            switch (m.getName()) {
                case "getHolder" -> {
                    return this;
                }
                case "hashCode" -> {
                    return uuid.hashCode();
                }
                case "equals" -> {
                    return proxy == a[0];
                }
                case "toString" -> {
                    return "McsEquipment{" + name + "}";
                }
                default -> { }
            }
            Method target;
            try {
                target = McsPlayerInventory.class.getMethod(m.getName(), m.getParameterTypes());
            } catch (NoSuchMethodException e) {
                return Unhandled.call(proxy, m, a);
            }
            try {
                return target.invoke(inv, a);
            } catch (InvocationTargetException e) {
                throw e.getCause();
            }
        };
        return (EntityEquipment) Proxy.newProxyInstance(McsPlayer.class.getClassLoader(), new Class<?>[] {EntityEquipment.class}, h);
    }

    @Override
    public InventoryView getOpenInventory() {
        long cid = core().openContainerOf(uuid);
        if (eventInventoryView != null && cid == eventContainer) return eventInventoryView;
        if (cid >= 0) {
            McsInventory inventory = server.containerInventory(cid);
            if (core().enchantmentOffers(cid) != null) return new McsEnchantmentView(server, this, inventory, 0, null);
            if (core().anvilState(cid) != null) return new McsAnvilView(server, this, inventory, null, null);
            String[] station = core().call("container_station", Long.toString(cid));
            if (station != null && station.length > 0 && station[0].equals("smithing")) return new McsSmithingView(server, this, inventory);
            return new McsInventoryView(server, this, McsInventoryView.Kind.GENERIC, inventory);
        }
        if (core().slot(uuid, SlotRef.craft(4)).exists()) return new McsInventoryView(server, this, McsInventoryView.Kind.TABLE, null);
        return new McsInventoryView(server, this, McsInventoryView.Kind.PLAYER, null);
    }

    // ---- API round 12 ----

    @Override
    public void sendMap(org.bukkit.map.MapView map) {
        if (map == null) throw new IllegalArgumentException("map");
        server.maps().send(this, map);
    }

    /** A player cannot be removed from the world and stay connected: this ends the session like a kick. */
    @Override
    public void remove() {
        core().call("player_remove", uuid.toString());
    }

    @Override
    public InventoryView openEnchanting(Location location, boolean force) {
        Location at = location != null ? location : getLocation();
        String[] r = core().call("open_enchanting", uuid.toString(), Integer.toString(at.getBlockX()), Integer.toString(at.getBlockY()), Integer.toString(at.getBlockZ()));
        if (r == null) throw new IllegalStateException("The core could not open an enchanting table for " + name);
        return getOpenInventory();
    }

    @Override
    public void sendPotionEffectChange(org.bukkit.entity.LivingEntity entity, org.bukkit.potion.PotionEffect effect) {
        if (entity == null) throw new IllegalArgumentException("entity");
        if (effect == null) throw new IllegalArgumentException("effect");
        core().call("fake_effect", uuid.toString(), Integer.toString(entity.getEntityId()), effect.getType().getKey().getKey(),
                Integer.toString(effect.getAmplifier()), Integer.toString(effect.getDuration()),
                effect.isAmbient() ? "1" : "0", effect.hasParticles() ? "1" : "0", effect.hasIcon() ? "1" : "0");
    }

    @Override
    public void sendPotionEffectChangeRemove(org.bukkit.entity.LivingEntity entity, org.bukkit.potion.PotionEffectType type) {
        if (entity == null) throw new IllegalArgumentException("entity");
        if (type == null) throw new IllegalArgumentException("type");
        core().call("fake_effect_remove", uuid.toString(), Integer.toString(entity.getEntityId()), type.getKey().getKey());
    }

    @Override
    public void sendLinks(org.bukkit.ServerLinks links) {
        if (!(links instanceof McsExtras.McsServerLinks l)) throw new IllegalArgumentException("links");
        String[] wire = l.wire();
        String[] args = new String[wire.length + 1];
        args[0] = uuid.toString();
        System.arraycopy(wire, 0, args, 1, wire.length);
        core().call("server_links", args);
    }

    @Override
    public void addResourcePack(UUID id, String url, byte[] hash, String prompt, boolean force) {
        if (id == null || url == null) throw new IllegalArgumentException("id and url must not be null");
        if (hash != null && hash.length != 20) throw new IllegalArgumentException("Hash is not 20 bytes long! (" + hash.length + ")");
        StringBuilder hex = new StringBuilder();
        if (hash != null) for (byte b : hash) hex.append(String.format("%02x", b));
        core().call("resource_pack", uuid.toString(), id.toString(), url, hex.toString(), force ? "1" : "0", prompt == null ? "" : prompt);
    }

    @Override
    public void showDialog(net.md_5.bungee.api.dialog.Dialog dialog) {
        if (dialog == null) throw new IllegalArgumentException("dialog");
        String json = new net.md_5.bungee.serializer.dialog.DialogSerializer(net.md_5.bungee.chat.VersionedComponentSerializer.getDefault()).toString(dialog);
        if (core().call("show_dialog_json", uuid.toString(), json) == null) throw new IllegalArgumentException("The dialog could not be shown");
    }

    void withEventInventoryView(long container, InventoryView view, Runnable action) {
        InventoryView previousView = eventInventoryView;
        long previousContainer = eventContainer;
        eventInventoryView = view;
        eventContainer = container;
        try { action.run(); }
        finally { eventInventoryView = previousView; eventContainer = previousContainer; }
    }

    @Override
    public InventoryView openInventory(Inventory inventory) {
        if (inventory instanceof McsEnderInventory ender) {
            if (ender.owner() != this) throw new IllegalArgumentException("The core only opens a player's own ender chest");
            if (core().call("open_ender", uuid.toString()) == null) throw new IllegalStateException("The core could not open the ender chest of " + name);
            openKind = McsInventoryView.Kind.GENERIC;
            return getOpenInventory();
        }
        if (inventory instanceof McsCraftInventory) return openWorkbench(null, true);
        if (!(inventory instanceof McsInventory c)) {
            throw new IllegalArgumentException("The core cannot show the inventory " + inventory.getClass().getSimpleName()
                    + " as a window (container inventories, the player's ender chest and the crafting table can be opened)");
        }
        if (!core().openContainer(uuid, c.id)) {
            throw new IllegalStateException("The core could not open container " + c.id + " (player offline or container gone)");
        }
        openKind = McsInventoryView.Kind.GENERIC;
        return new McsInventoryView(server, this, McsInventoryView.Kind.GENERIC, c);
    }

    @Override
    public void openInventory(InventoryView view) {
        if (!(view instanceof McsInventoryView v)) {
            throw new IllegalArgumentException("The core only shows the views of its own windows: " + view.getClass().getSimpleName());
        }
        openInventory(v.top);
        if (!v.getTitle().equals(v.getOriginalTitle())) v.setTitle(v.getTitle());
    }

    @Override
    public InventoryView openWorkbench(Location location, boolean force) {
        if (!core().openCraftingTable(uuid)) throw new IllegalStateException("The core could not open a crafting table for " + name);
        openKind = McsInventoryView.Kind.TABLE;
        return new McsInventoryView(server, this, McsInventoryView.Kind.TABLE, null);
    }

    @Override
    public void closeInventory() {
        core().closeContainer(uuid);
        openKind = null;
    }

    @Override
    public ItemStack getItemOnCursor() {
        Dto.SlotRead r = core().slot(uuid, SlotRef.CURSOR_SLOT);
        return r.exists() && r.stack() != null ? Items.fromDto(r.stack()) : new ItemStack(org.bukkit.Material.AIR);
    }

    @Override
    public void setItemOnCursor(ItemStack item) {
        core().setSlot(uuid, SlotRef.CURSOR_SLOT, Items.toDto(item));
    }

    @Override public ItemStack getItemInHand() { return getInventory().getItemInMainHand(); }
    @Override public void setItemInHand(ItemStack item) { getInventory().setItemInMainHand(item); }

    // -- scoreboard ----------------------------------------------------------------------------

    @Override
    public Scoreboard getScoreboard() {
        return scoreboard == null ? server.getScoreboardManager().getMainScoreboard() : scoreboard;
    }

    @Override
    public void setScoreboard(Scoreboard board) {
        if (board == null) throw new IllegalArgumentException("Scoreboard cannot be null");
        if (!(board instanceof McsScoreboard)) throw new IllegalArgumentException("Cannot set a scoreboard of another server implementation");
        this.scoreboard = board;
    }

    // -- messaging -----------------------------------------------------------------------------

    @Override
    public void sendMessage(String message) {
        String text = String.valueOf(message);
        if (server.isPrimaryThread()) {
            core().sendMessage(uuid, text);
        } else {
            // Async tasks send messages all the time; deliver on the next tick.
            server.defer(() -> core().sendMessage(uuid, text));
        }
    }

    @Override
    public void sendMessage(String... messages) {
        for (String m : messages) sendMessage(m);
    }

    @Override public void sendMessage(UUID sender, String message) { sendMessage(message); }
    @Override public void sendMessage(UUID sender, String... messages) { sendMessage(messages); }
    @Override public void sendRawMessage(String message) { sendMessage(message); }
    @Override public void sendRawMessage(UUID sender, String message) { sendMessage(message); }

    @Override
    public void sendTitle(String title, String subtitle) {
        sendTitle(title, subtitle, 10, 70, 20);
    }

    @Override
    public void sendTitle(String title, String subtitle, int fadeIn, int stay, int fadeOut) {
        core().sendTitle(uuid, title == null ? "" : title, subtitle == null ? "" : subtitle, fadeIn, stay, fadeOut);
    }

    @Override
    public void resetTitle() {
        core().sendTitle(uuid, "", "", 0, 0, 0);
    }

    @Override public void playSound(Location l, Sound s, float v, float p) { playSound(l, s, SoundCategory.MASTER, v, p); }
    @Override public void playSound(Location l, String s, float v, float p) { playSound(l, s, SoundCategory.MASTER, v, p); }
    @Override public void playSound(Location l, Sound s, SoundCategory c, float v, float p) { playSound(l, s.getKey().toString(), c, v, p); }

    @Override
    public void playSound(Location l, String s, SoundCategory c, float v, float p) {
        playSound(l, s, c, v, p, ThreadLocalRandom.current().nextLong());
    }

    @Override public void playSound(Location l, Sound s, SoundCategory c, float v, float p, long seed) { playSound(l, s.getKey().toString(), c, v, p, seed); }

    @Override
    public void playSound(Location at, String sound, SoundCategory category, float volume, float pitch, long seed) {
        Location l = at == null ? getLocation() : at;
        core().playSoundTo(uuid, new Pos(l.getX(), l.getY(), l.getZ()), sound, volume, pitch,
                Animations.soundSource(category), seed);
    }

    @Override public void playSound(Entity e, Sound s, float v, float p) { playSound(e.getLocation(), s, v, p); }
    @Override public void playSound(Entity e, String s, float v, float p) { playSound(e.getLocation(), s, v, p); }
    @Override public void playSound(Entity e, Sound s, SoundCategory c, float v, float p) { playSound(e.getLocation(), s, c, v, p); }
    @Override public void playSound(Entity e, String s, SoundCategory c, float v, float p) { playSound(e.getLocation(), s, c, v, p); }
    @Override public void playSound(Entity e, Sound s, SoundCategory c, float v, float p, long seed) { playSound(e.getLocation(), s, c, v, p, seed); }
    @Override public void playSound(Entity e, String s, SoundCategory c, float v, float p, long seed) { playSound(e.getLocation(), s, c, v, p, seed); }

    private Player.Spigot spigot;

    @Override
    public Player.Spigot spigot() {
        Player.Spigot s = spigot;
        if (s == null) {
            spigot = s = new Player.Spigot() {
                private void send(ChatMessageType type, BaseComponent... parts) {
                    String text = BaseComponent.toLegacyText(parts);
                    if (type == ChatMessageType.ACTION_BAR) core().sendActionBar(uuid, text);
                    else McsPlayer.this.sendMessage(text);
                }

                @Override public void sendMessage(BaseComponent component) { send(ChatMessageType.CHAT, component); }
                @Override public void sendMessage(BaseComponent... components) { send(ChatMessageType.CHAT, components); }
                @Override public void sendMessage(ChatMessageType type, BaseComponent component) { send(type, component); }
                @Override public void sendMessage(ChatMessageType type, BaseComponent... components) { send(type, components); }
                @Override public void sendMessage(ChatMessageType type, UUID sender, BaseComponent component) { send(type, component); }
                @Override public void sendMessage(ChatMessageType type, UUID sender, BaseComponent... components) { send(type, components); }
                @Override public java.util.Set<Player> getHiddenPlayers() { return java.util.Set.of(); }
            };
        }
        return s;
    }

    @Override
    public org.bukkit.advancement.AdvancementProgress getAdvancementProgress(org.bukkit.advancement.Advancement advancement) {
        if (advancement == null) throw new IllegalArgumentException("advancement");
        if (!(advancement instanceof McsAdvancement a)) throw new IllegalArgumentException("not an advancement of this server");
        return new McsAdvancement.Progress(server, uuid, a);
    }

    @Override
    public void kickPlayer(String message) {
        org.bukkit.event.player.PlayerKickEvent event = new org.bukkit.event.player.PlayerKickEvent(this, message == null ? "" : message,
                "§e" + name + " left the game");
        Events.call(event);
        if (event.isCancelled()) return;
        kicked = true;
        core().kick(uuid, event.getReason() == null ? "" : event.getReason());
    }

    @Override
    public void chat(String message) {
        Events.playerChatFromPlugin(this, message);
    }

    @Override
    public boolean performCommand(String command) {
        return server.dispatchCommand(this, command);
    }

    // -- permissions ---------------------------------------------------------------------------

    @Override
    public boolean isOp() {
        // PermissibleBase asks from any thread, so the op flag is cached; the primary thread refreshes it.
        if (server.isPrimaryThread()) op = core().isOp(uuid);
        return op;
    }

    /** Updates the cached op flag (from a snapshot); recalculates permissions when it changed. */
    void op(boolean value) {
        if (op != value) {
            op = value;
            advertisedCommands = null;
            perms.recalculatePermissions();
        }
    }

    void advertiseCommands(List<String> labels) {
        if (!labels.equals(advertisedCommands)) {
            core().setCommandPermissions(uuid, labels);
            advertisedCommands = labels;
        }
    }

    boolean takeCommandPermissionsDirty() {
        return commandPermissionsDirty.getAndSet(false);
    }

    @Override
    public void updateCommands() {
        commandPermissionsDirty.set(true);
        if (server.isPrimaryThread()) server.syncCommands();
        else server.defer(server::syncCommands);
    }

    @Override
    public boolean canSee(Player player) {
        // The core's player list is shared by all viewers; only hiding takes a player out of it for one of them.
        return player instanceof McsPlayer other
                && other.server == server && server.isOnlineSnapshot(other.uuid)
                && !local().hiddenEntities.contains(other.uuid) && !local().hiddenPlayers.contains(other.uuid);
    }

    @Override
    public void setOp(boolean value) {
        core().setOp(uuid, name, value);
        op(value);
        server.syncCommands();
    }

    @Override public boolean isPermissionSet(String n) { return perms.isPermissionSet(n); }
    @Override public boolean isPermissionSet(Permission perm) { return perms.isPermissionSet(perm); }
    @Override public boolean hasPermission(String n) { return perms.hasPermission(n); }
    @Override public boolean hasPermission(Permission perm) { return perms.hasPermission(perm); }
    @Override public PermissionAttachment addAttachment(Plugin plugin, String n, boolean value) { return perms.addAttachment(plugin, n, value); }
    @Override public PermissionAttachment addAttachment(Plugin plugin) { return perms.addAttachment(plugin); }
    @Override public PermissionAttachment addAttachment(Plugin plugin, String n, boolean value, int ticks) { return perms.addAttachment(plugin, n, value, ticks); }
    @Override public PermissionAttachment addAttachment(Plugin plugin, int ticks) { return perms.addAttachment(plugin, ticks); }
    @Override public void removeAttachment(PermissionAttachment attachment) { perms.removeAttachment(attachment); }
    @Override public void recalculatePermissions() { perms.recalculatePermissions(); }
    @Override public Set<PermissionAttachmentInfo> getEffectivePermissions() { return perms.getEffectivePermissions(); }

    // -- metadata ------------------------------------------------------------------------------

    @Override public void setMetadata(String key, MetadataValue value) { meta.set(key, value); }
    @Override public List<MetadataValue> getMetadata(String key) { return meta.get(key); }
    @Override public boolean hasMetadata(String key) { return meta.has(key); }
    @Override public void removeMetadata(String key, Plugin plugin) { meta.remove(key, plugin); }

    // -- object identity -----------------------------------------------------------------------

    @Override
    public boolean equals(Object o) {
        return o instanceof McsPlayer p && p.uuid.equals(uuid);
    }

    @Override
    public int hashCode() {
        return uuid.hashCode();
    }

    @Override
    public String toString() {
        return "McsPlayer{name=" + name + "}";
    }

    /** Unused import guards. */
    @SuppressWarnings("unused")
    private static final Class<?>[] KEEP = {Collection.class, ArrayList.class, InetAddress.class, HumanEntity.class};

    // ======================================================================================
    // Entity / LivingEntity / HumanEntity / Player state beyond the basics above. What the core models
    // (fire, fall distance, air, exhaustion, absorption, effects, per-player blocks) goes through it; the rest is
    // Bukkit-side state kept for the run of the server (flight and speed abilities, compass target, cooldowns,
    // hidden players ...), because the core has no packets for it.
    // ======================================================================================

    private EntityLocal local() {
        return server.localOf(uuid);
    }

    private Dto.PlayerStatus status() {
        Dto.PlayerStatus s = core().playerStatus(uuid);
        if (s == null) throw new IllegalStateException("Player " + name + " is not online");
        return s;
    }

    @Override public String getCustomName() { return local().customName; }
    @Override public void setCustomName(String n) { local().customName = n != null && n.length() > 256 ? n.substring(0, 256) : n; }
    @Override public boolean isCustomNameVisible() { return local().customNameVisible; }
    @Override public void setCustomNameVisible(boolean v) { local().customNameVisible = v; }
    @Override public boolean isGlowing() { return local().glowing; }
    @Override public void setGlowing(boolean v) { local().glowing = v; }
    @Override public boolean isInvulnerable() { return local().invulnerable; }
    @Override public void setInvulnerable(boolean v) { local().invulnerable = v; }
    @Override public boolean isSilent() { return local().silent; }
    @Override public void setSilent(boolean v) { local().silent = v; }
    @Override public boolean isPersistent() { return local().persistent; }

    @Override public org.bukkit.entity.EntitySnapshot createSnapshot() { return null; }
    @Override public String getAsString() { return null; }
    @Override public Entity copy() { throw new UnsupportedOperationException("Cannot copy players."); }
    @Override public Entity copy(Location to) { throw new UnsupportedOperationException("Cannot copy players."); }
    @Override public void setPersistent(boolean v) { local().persistent = v; }
    @Override public boolean isVisualFire() { return local().visualFire; }
    @Override public void setVisualFire(boolean v) { local().visualFire = v; }
    @Override public boolean isVisibleByDefault() { return local().visibleByDefault; }
    @Override public void setVisibleByDefault(boolean v) { local().visibleByDefault = v; }
    @Override public int getFreezeTicks() { return local().freezeTicks; }

    @Override
    public void setFreezeTicks(int ticks) {
        if (ticks < 0) throw new IllegalArgumentException("Freeze ticks cannot be less than 0");
        local().freezeTicks = ticks;
    }

    @Override public int getMaxFreezeTicks() { return 140; }
    @Override public boolean isFrozen() { return local().freezeTicks >= 140; }
    @Override public int getPortalCooldown() { return local().portalCooldown; }
    @Override public void setPortalCooldown(int c) { local().portalCooldown = c; }
    @Override public org.bukkit.event.entity.EntityDamageEvent getLastDamageCause() { return local().lastDamageCause; }
    @Override public void setLastDamageCause(org.bukkit.event.entity.EntityDamageEvent e) { local().lastDamageCause = e; }
    @Override public org.bukkit.persistence.PersistentDataContainer getPersistentDataContainer() { return new McsPdc(local().pdc); }
    @Override public double getLastDamage() { return local().lastDamage; }
    @Override public void setLastDamage(double d) { local().lastDamage = d; }

    @Override
    public boolean addScoreboardTag(String tag) {
        EntityLocal l = local();
        return l.tags.size() < 1024 && l.tags.add(tag);
    }

    @Override public boolean removeScoreboardTag(String tag) { return local().tags.remove(tag); }
    @Override public Set<String> getScoreboardTags() { return java.util.Collections.unmodifiableSet(new java.util.LinkedHashSet<>(local().tags)); }
    @Override public boolean hasGravity() { return local().gravity; }
    @Override public void setGravity(boolean g) { local().gravity = g; }
    @Override public boolean isCollidable() { return local().collidable; }
    @Override public void setCollidable(boolean c) { local().collidable = c; }
    @Override public boolean isSleepingIgnored() { return local().sleepingIgnored; }
    @Override public void setSleepingIgnored(boolean i) { local().sleepingIgnored = i; }
    @Override public boolean getCanPickupItems() { return local().canPickupItems; }
    @Override public void setCanPickupItems(boolean p) { local().canPickupItems = p; }
    @Override public org.bukkit.entity.SpawnCategory getSpawnCategory() { return org.bukkit.entity.SpawnCategory.MISC; }
    @Override public org.bukkit.block.PistonMoveReaction getPistonMoveReaction() { return org.bukkit.block.PistonMoveReaction.IGNORE; }
    @Override public org.bukkit.inventory.MainHand getMainHand() { return local().leftHanded ? org.bukkit.inventory.MainHand.LEFT : org.bukkit.inventory.MainHand.RIGHT; }
    @Override public org.bukkit.entity.Pose getPose() { return requireState().sneaking() ? org.bukkit.entity.Pose.SNEAKING : org.bukkit.entity.Pose.STANDING; }
    @Override public org.bukkit.block.BlockFace getFacing() { return org.bukkit.block.BlockFace.SOUTH; }
    @Override public boolean isInWorld() { return core().player(uuid) != null; }
    @Override public boolean isEmpty() { return true; }
    @Override public List<Entity> getPassengers() { return Riding.passengers(server, getEntityId()); }
    @Override public Entity getPassenger() { return Riding.first(server, getEntityId()); }
    @Override public boolean setPassenger(Entity e) { Riding.eject(server, this); return Riding.add(server, this, e); }
    @Override public boolean addPassenger(Entity e) { return Riding.add(server, this, e); }
    @Override public boolean removePassenger(Entity e) { return Riding.remove(server, this, e); }
    @Override public boolean eject() { return Riding.eject(server, this); }
    @Override public boolean leaveVehicle() { return Riding.leave(server, this); }
    @Override public boolean isInsideVehicle() { return Riding.vehicle(server, getEntityId()) != null; }
    @Override public Entity getVehicle() { return Riding.vehicle(server, getEntityId()); }
    @Override public boolean isClimbing() { return false; }
    private String[] state() {
        String[] s = core().call("player_state", uuid.toString());
        return s == null || s.length < 5 ? new String[] {"0", "0", "0", "127", "1", "0"} : s;
    }

    @Override public boolean isGliding() { return "1".equals(state()[0]); }
    @Override public void setGliding(boolean g) { core().call("set_player_flag", uuid.toString(), "gliding", g ? "1" : "0"); }
    @Override public boolean isSwimming() { return "1".equals(state()[1]); }
    @Override public void setSwimming(boolean s) { core().call("set_player_flag", uuid.toString(), "swimming", s ? "1" : "0"); }
    @Override public boolean isRiptiding() { return "1".equals(state()[2]); }
    @Override public void setRiptiding(boolean r) { core().call("set_player_flag", uuid.toString(), "riptiding", r ? "1" : "0"); }
    @Override public float getAttackCooldown() { return Float.parseFloat(state()[4]); }
    @Override
    public boolean isModelPartShown(org.bukkit.entity.model.PlayerModelPart part) {
        int bit = switch (part.name()) {
            case "CAPE" -> 0;
            case "JACKET" -> 1;
            case "LEFT_SLEEVE" -> 2;
            case "RIGHT_SLEEVE" -> 3;
            case "LEFT_PANTS_LEG" -> 4;
            case "RIGHT_PANTS_LEG" -> 5;
            default -> 6;
        };
        return (Integer.parseInt(state()[3]) & (1 << bit)) != 0;
    }    @Override public boolean isBlocking() { return false; }
    @Override public boolean isHandRaised() { return false; }
    @Override public boolean isLeashed() { return false; }
    @Override public boolean isInvisible() { return hasPotionEffect(Effects.type(13)) || (state().length > 5 && "1".equals(state()[5])); }
    @Override public void setInvisible(boolean invisible) { core().call("set_invisible", uuid.toString(), invisible ? "1" : "0"); }
    @Override public boolean getRemoveWhenFarAway() { return false; }
    @Override public void setRemoveWhenFarAway(boolean r) { }
    @Override public boolean hasAI() { return true; }
    @Override public void setAI(boolean ai) { }
    @Override public boolean isSleeping() { return false; }
    @Override public int getSleepTicks() { return 0; }

    @Override
    public boolean isInWater() {
        Location l = getLocation();
        org.bukkit.Material m = getWorld().getBlockAt(l.getBlockX(), (int) Math.floor(l.getY() + 0.1), l.getBlockZ()).getType();
        return m == org.bukkit.Material.WATER || m == org.bukkit.Material.BUBBLE_COLUMN;
    }

    @Override
    public org.bukkit.util.BoundingBox getBoundingBox() {
        Location l = getLocation();
        double w = getWidth() / 2;
        return new org.bukkit.util.BoundingBox(l.getX() - w, l.getY(), l.getZ() - w, l.getX() + w, l.getY() + getHeight(), l.getZ() + w);
    }

    @Override
    public Set<Player> getTrackedBy() {
        Set<Player> out = new java.util.LinkedHashSet<>();
        Location l = getLocation();
        double range = core().serverSettings().maxViewDistance() * 16.0;
        for (Player p : server.getOnlinePlayers()) {
            if (p == this) continue;
            Location pl = p.getLocation();
            if (Math.abs(pl.getX() - l.getX()) <= range && Math.abs(pl.getZ() - l.getZ()) <= range) out.add(p);
        }
        return out;
    }

    @Override
    public int getTicksLived() {
        EntityLocal l = local();
        long now = core().currentTick();
        if (l.joinTick < 0) l.joinTick = now;
        return (int) Math.max(1, now - l.joinTick);
    }

    @Override
    public void setTicksLived(int value) {
        if (value <= 0) throw new IllegalArgumentException("Age must be at least 1 tick");
        local().joinTick = core().currentTick() - value;
    }

    @Override public int getNoDamageTicks() { return status().invulnerableTicks(); }
    @Override public void setNoDamageTicks(int ticks) { }
    @Override public int getMaximumNoDamageTicks() { return 20; }
    @Override public void setMaximumNoDamageTicks(int ticks) { }
    @Override public int getNoActionTicks() { return 0; }
    @Override public void setNoActionTicks(int ticks) { }
    @Override public int getArrowsInBody() { return local().arrowsInBody; }
    @Override public void setArrowsInBody(int n) { local().arrowsInBody = Math.max(0, n); }
    @Override public int getArrowCooldown() { return local().arrowCooldown; }
    @Override public void setArrowCooldown(int ticks) { local().arrowCooldown = ticks; }
    @Override public int getExpCooldown() { return local().expCooldown; }
    @Override
    public void setExpCooldown(int ticks) {
        org.bukkit.event.player.PlayerExpCooldownChangeEvent event = new org.bukkit.event.player.PlayerExpCooldownChangeEvent(
                this, Math.max(0, ticks), org.bukkit.event.player.PlayerExpCooldownChangeEvent.ChangeReason.PLUGIN);
        Events.call(event);
        local().expCooldown = Math.max(0, event.getNewCooldown());
    }
    @Override public int getEnchantmentSeed() { EntityLocal l = local(); if (l.enchantmentSeed == 0) l.enchantmentSeed = uuid.hashCode() | 1; return l.enchantmentSeed; }
    @Override public void setEnchantmentSeed(int seed) { local().enchantmentSeed = seed; }
    @Override public org.bukkit.entity.Player getKiller() { return null; }

    // -- core state: fire, fall distance, air, exhaustion, absorption ---------------------------

    @Override public int getFireTicks() { return Math.max(0, status().fireTicks()); }
    @Override public void setFireTicks(int ticks) { core().setPlayerStatus(uuid, "fire", ticks); }
    @Override public int getMaxFireTicks() { return 20; }
    @Override public float getFallDistance() { return (float) status().fallDistance(); }
    @Override public void setFallDistance(float d) { core().setPlayerStatus(uuid, "fall", d); }
    @Override public int getRemainingAir() { return status().air(); }
    @Override public void setRemainingAir(int air) { core().setPlayerStatus(uuid, "air", air); }
    @Override public int getMaximumAir() { return 300; }
    @Override public void setMaximumAir(int air) { }
    @Override public float getExhaustion() { return status().exhaustion(); }
    @Override public void setExhaustion(float e) { core().setPlayerStatus(uuid, "exhaustion", e); }
    @Override public double getAbsorptionAmount() { return status().absorption(); }

    @Override
    public void setAbsorptionAmount(double amount) {
        if (Double.isNaN(amount) || amount < 0 || Double.isInfinite(amount)) throw new IllegalArgumentException("Absorption cannot be negative, NaN or infinite: " + amount);
        core().setPlayerStatus(uuid, "absorption", amount);
    }

    @Override public boolean isHealthScaled() { return local().healthScaled; }
    @Override public void setHealthScaled(boolean scaled) { local().healthScaled = scaled; }
    @Override public double getHealthScale() { return local().healthScale; }

    @Override
    public void setHealthScale(double scale) {
        if (scale <= 0 || Double.isNaN(scale) || Double.isInfinite(scale)) throw new IllegalArgumentException("Health scale must be positive and finite: " + scale);
        local().healthScale = scale;
        local().healthScaled = true;
    }

    @Override public void resetMaxHealth() { core().setPlayerAttributeBase(uuid, "max_health", 20.0); }

    // -- potion effects ---------------------------------------------------------------------------

    @Override
    public boolean addPotionEffect(org.bukkit.potion.PotionEffect effect) {
        return core().addEffect(uuid, -1, Effects.toDto(effect));
    }

    @Override public boolean addPotionEffect(org.bukkit.potion.PotionEffect effect, boolean force) { return addPotionEffect(effect); }

    @Override
    public boolean addPotionEffects(java.util.Collection<org.bukkit.potion.PotionEffect> effects) {
        boolean all = true;
        for (org.bukkit.potion.PotionEffect e : effects) all &= addPotionEffect(e);
        return all;
    }

    @Override public boolean hasPotionEffect(org.bukkit.potion.PotionEffectType type) { return getPotionEffect(type) != null; }

    @Override
    public org.bukkit.potion.PotionEffect getPotionEffect(org.bukkit.potion.PotionEffectType type) {
        for (org.bukkit.potion.PotionEffect e : getActivePotionEffects()) if (e.getType().equals(type)) return e;
        return null;
    }

    @Override
    public void removePotionEffect(org.bukkit.potion.PotionEffectType type) {
        int id = Effects.id(type);
        if (id >= 0) core().removeEffect(uuid, -1, id);
    }

    @Override
    public java.util.Collection<org.bukkit.potion.PotionEffect> getActivePotionEffects() {
        List<Dto.EffectDto> list = core().effects(uuid, -1);
        List<org.bukkit.potion.PotionEffect> out = new ArrayList<>();
        if (list != null) for (Dto.EffectDto e : list) out.add(Effects.fromDto(e));
        return out;
    }

    // -- abilities the core does not model (kept per player; the client is not told) -----------------

    @Override public boolean getAllowFlight() { return local().allowFlight || getGameMode() == GameMode.CREATIVE || getGameMode() == GameMode.SPECTATOR; }

    @Override
    public void setAllowFlight(boolean flight) {
        local().allowFlight = flight;
        if (!flight) local().flying = false;
    }

    @Override public boolean isFlying() { return local().flying; }

    @Override
    public void setFlying(boolean value) {
        if (value && !getAllowFlight()) throw new IllegalArgumentException("Cannot make player fly if getAllowFlight() is false");
        local().flying = value;
    }

    @Override public float getFlySpeed() { return local().flySpeed * 2; }

    @Override
    public void setFlySpeed(float value) {
        if (value < -1f || value > 1f) throw new IllegalArgumentException("flySpeed must be between -1 and 1: " + value);
        local().flySpeed = value / 2;
    }

    @Override public float getWalkSpeed() { return local().walkSpeed * 2.5f * 0.5f / 0.5f * 0.4f / 0.4f; }

    @Override
    public void setWalkSpeed(float value) {
        if (value < -1f || value > 1f) throw new IllegalArgumentException("walkSpeed must be between -1 and 1: " + value);
        local().walkSpeed = value / 2.5f * 0.5f;
    }

    @Override public Location getCompassTarget() { Location c = local().compassTarget; return c == null ? getWorld().getSpawnLocation() : c.clone(); }
    @Override public void setCompassTarget(Location l) { local().compassTarget = l == null ? null : l.clone(); }
    @Override public Location getLastDeathLocation() { Location l = local().lastDeath; return l == null ? null : l.clone(); }
    @Override public void setLastDeathLocation(Location l) { local().lastDeath = l == null ? null : l.clone(); }
    @Override public String getLocale() { return local().locale; }

    /** The client language the core reports (after {@code PlayerLocaleChangeEvent}). */
    void locale(String locale) { local().locale = locale; }

    /** The client (un)registered a plugin message channel (Player.getListeningPluginChannels). */
    void pluginChannel(String channel, boolean add) {
        if (add) local().pluginChannels.add(channel);
        else local().pluginChannels.remove(channel);
    }
    @Override public int getPing() { return 0; }
    @Override public int getClientViewDistance() { return core().serverSettings().maxViewDistance(); }
    @Override public boolean isTransferred() { return false; }
    @Override public boolean isAllowingServerListings() { return true; }
    @Override public int getPlayerListOrder() { return local().playerListOrder; }
    @Override public void setPlayerListOrder(int order) { local().playerListOrder = order; }
    private void chatCompletions(String action, java.util.Collection<String> entries) {
        if (entries == null) throw new IllegalArgumentException("completions");
        List<String> args = new ArrayList<>();
        args.add(uuid.toString());
        args.add(action);
        args.addAll(entries);
        core().call("chat_completions", args.toArray(new String[0]));
    }

    @Override public void addCustomChatCompletions(java.util.Collection<String> completions) { chatCompletions("add", completions); }
    @Override public void removeCustomChatCompletions(java.util.Collection<String> completions) { chatCompletions("remove", completions); }
    @Override public void setCustomChatCompletions(java.util.Collection<String> completions) { chatCompletions("set", completions); }

    @Override public void showDemoScreen() { core().call("demo_screen", uuid.toString()); }

    @Override
    public java.net.InetSocketAddress getAddress() {
        String[] r = core().call("player_address", uuid.toString());
        if (r == null || r.length == 0 || r[0].isEmpty()) return null;
        try {
            return new java.net.InetSocketAddress(java.net.InetAddress.getByName(r[0]), 0);
        } catch (java.net.UnknownHostException e) {
            return null;
        }
    }

    @Override
    public BanEntry<java.net.InetAddress> banIp(String reason, Date expires, String source, boolean kickPlayer) {
        java.net.InetSocketAddress address = getAddress();
        if (address == null) throw new IllegalStateException("Cannot ban the address of an offline player");
        BanEntry<java.net.InetAddress> e = server.access().ipBans().addBan(address.getAddress(), reason, expires, source);
        if (kickPlayer) kickPlayer(reason);
        return e;
    }

    @Override
    public BanEntry<java.net.InetAddress> banIp(String reason, Instant expires, String source, boolean kickPlayer) {
        return banIp(reason, expires == null ? null : Date.from(expires), source, kickPlayer);
    }

    @Override
    public BanEntry<java.net.InetAddress> banIp(String reason, Duration duration, String source, boolean kickPlayer) {
        return banIp(reason, duration == null ? null : Date.from(Instant.now().plus(duration)), source, kickPlayer);
    }
    @Override public Set<String> getListeningPluginChannels() { return java.util.Collections.unmodifiableSet(local().pluginChannels); }

    @Override
    public void sendPluginMessage(Plugin source, String channel, byte[] message) {
        org.bukkit.plugin.messaging.StandardMessenger.validatePluginMessage(server.getMessenger(), source, channel, message);
        if (!local().pluginChannels.contains(channel)) return; // the client has not registered the channel (CraftPlayer)
        StringBuilder hex = new StringBuilder();
        for (byte b : message) hex.append(String.format("%02x", b));
        core().call("plugin_message", uuid.toString(), channel, hex.toString());
    }

    // -- the player's own clock, weather and cooldowns -----------------------------------------------

    @Override
    public void setPlayerTime(long time, boolean relative) {
        EntityLocal l = local();
        l.playerTimeFixed = true;
        l.playerTimeRelative = relative;
        l.playerTimeOffset = time;
    }

    @Override
    public long getPlayerTime() {
        EntityLocal l = local();
        long world = getWorld().getFullTime();
        if (!l.playerTimeFixed) return world;
        return l.playerTimeRelative ? world + l.playerTimeOffset : l.playerTimeOffset;
    }

    @Override public long getPlayerTimeOffset() { EntityLocal l = local(); return !l.playerTimeFixed ? 0 : l.playerTimeRelative ? l.playerTimeOffset : l.playerTimeOffset - getWorld().getFullTime(); }
    @Override public boolean isPlayerTimeRelative() { return local().playerTimeRelative || !local().playerTimeFixed; }
    @Override public void resetPlayerTime() { local().playerTimeFixed = false; local().playerTimeOffset = 0; local().playerTimeRelative = true; }
    @Override public void setPlayerWeather(org.bukkit.WeatherType type) { local().playerWeather = type; }
    @Override public org.bukkit.WeatherType getPlayerWeather() { return local().playerWeather; }
    @Override public void resetPlayerWeather() { local().playerWeather = null; }

    private String coolKey(org.bukkit.Material m) { return m.getKey().toString(); }

    @Override
    public boolean hasCooldown(org.bukkit.Material m) { return getCooldown(m) > 0; }

    @Override
    public int getCooldown(org.bukkit.Material m) {
        Long until = local().cooldowns.get(coolKey(m));
        if (until == null) return 0;
        long left = until - core().currentTick();
        if (left <= 0) {
            local().cooldowns.remove(coolKey(m));
            return 0;
        }
        return (int) left;
    }

    @Override
    public void setCooldown(org.bukkit.Material m, int ticks) {
        if (ticks <= 0) local().cooldowns.remove(coolKey(m));
        else local().cooldowns.put(coolKey(m), core().currentTick() + ticks);
    }

    @Override public boolean hasCooldown(ItemStack item) { return item != null && hasCooldown(item.getType()); }
    @Override public int getCooldown(ItemStack item) { return item == null ? 0 : getCooldown(item.getType()); }
    @Override public void setCooldown(ItemStack item, int ticks) { if (item != null) setCooldown(item.getType(), ticks); }

    // -- visibility ----------------------------------------------------------------------------------
    // Hiding is recorded (canSee, getHiddenPlayers) and the core is told: the entity is despawned for this viewer
    // (a player also leaves its tab list) and is not spawned for it again until it is shown.

    private void tellVisibility(Entity entity, boolean hide) {
        core().call("hide_entity", uuid.toString(), Integer.toString(entity.getEntityId()), hide ? "1" : "0",
                entity instanceof Player ? entity.getUniqueId().toString() : "");
    }

    /** A player who was hidden before they left came back with a new entity: hide that one too. */
    void hideAgain(Player joined) {
        if (joined != this && !canSee(joined)) tellVisibility(joined, true);
    }

    @Override
    public void hidePlayer(Plugin plugin, Player player) {
        if (player == null) throw new IllegalArgumentException("hidden player cannot be null");
        if (player != this && local().hiddenPlayers.add(player.getUniqueId())) {
            tellVisibility(player, true);
            Events.call(new org.bukkit.event.player.PlayerHideEntityEvent(this, player));
        }
    }

    @Override public void hidePlayer(Player player) { hidePlayer(null, player); }

    @Override
    public void showPlayer(Plugin plugin, Player player) {
        if (player == null) throw new IllegalArgumentException("shown player cannot be null");
        if (local().hiddenPlayers.remove(player.getUniqueId())) {
            if (canSee(player)) tellVisibility(player, false);
            Events.call(new org.bukkit.event.player.PlayerShowEntityEvent(this, player));
        }
    }

    @Override public void showPlayer(Player player) { showPlayer(null, player); }
    @Override
    public void hideEntity(Plugin plugin, Entity entity) {
        if (entity != this && local().hiddenEntities.add(entity.getUniqueId())) {
            tellVisibility(entity, true);
            Events.call(new org.bukkit.event.player.PlayerHideEntityEvent(this, entity));
        }
    }

    @Override
    public void showEntity(Plugin plugin, Entity entity) {
        if (local().hiddenEntities.remove(entity.getUniqueId())) {
            if (canSee(entity)) tellVisibility(entity, false);
            Events.call(new org.bukkit.event.player.PlayerShowEntityEvent(this, entity));
        }
    }
    @Override public boolean canSee(Entity entity) { return !local().hiddenEntities.contains(entity.getUniqueId()) && !local().hiddenPlayers.contains(entity.getUniqueId()); }

    // -- what the client is shown (the core sends the packets) ------------------------------------------

    @Override
    public void transfer(String host, int port) {
        if (host == null || host.isEmpty()) throw new IllegalArgumentException("host cannot be empty");
        if (port < 1 || port > 65535) throw new IllegalArgumentException("port must be between 1 and 65535, was " + port);
        if (!core().transfer(uuid, host, port)) throw new IllegalStateException("Player " + name + " is not online");
    }

    @Override public void swingMainHand() { core().animate(getEntityId(), Animations.SWING_MAIN); }
    @Override public void swingOffHand() { core().animate(getEntityId(), Animations.SWING_OFF); }

    /** The hurt flash; the core's animation has no direction, so {@code yaw} is not used. */
    @Override public void playHurtAnimation(float yaw) { core().animate(getEntityId(), Animations.HURT); }
    @Override public void sendHurtAnimation(float yaw) { playHurtAnimation(yaw); }

    @Override
    public void playEffect(org.bukkit.EntityEffect type) {
        core().animate(getEntityId(), Animations.of(type));
    }

    @Override public void stopAllSounds() { core().stopSound(uuid, null, null); }
    @Override public void stopSound(org.bukkit.Sound sound) { core().stopSound(uuid, null, sound.getKey().toString()); }
    @Override public void stopSound(String sound) { core().stopSound(uuid, null, Animations.key(sound)); }
    @Override public void stopSound(org.bukkit.Sound sound, org.bukkit.SoundCategory category) { core().stopSound(uuid, Animations.category(category), sound.getKey().toString()); }
    @Override public void stopSound(String sound, org.bukkit.SoundCategory category) { core().stopSound(uuid, Animations.category(category), Animations.key(sound)); }
    @Override public void stopSound(org.bukkit.SoundCategory category) { core().stopSound(uuid, Animations.category(category), null); }

    @Override
    public void openSign(org.bukkit.block.Sign sign) {
        openSign(sign, org.bukkit.block.sign.Side.FRONT);
    }

    @Override
    public void openSign(org.bukkit.block.Sign sign, org.bukkit.block.sign.Side side) {
        if (sign == null) throw new IllegalArgumentException("sign cannot be null");
        if (side == null) throw new IllegalArgumentException("side cannot be null");
        Location l = sign.getLocation();
        if (!java.util.Objects.equals(l.getWorld(), getWorld())) throw new IllegalArgumentException("Sign must be in the same world as the player");
        // CraftBukkit (CraftSign.openSign): the event comes first, a veto opens nothing.
        var event = new org.bukkit.event.player.PlayerSignOpenEvent(this, sign, side, org.bukkit.event.player.PlayerSignOpenEvent.Cause.PLUGIN);
        Events.call(event);
        if (event.isCancelled()) return;
        core().openSignEditor(uuid, l.getBlockX(), l.getBlockY(), l.getBlockZ(), side == org.bukkit.block.sign.Side.FRONT);
    }

    @Override
    public void sendBlockDamage(Location loc, float progress) {
        sendBlockDamage(loc, progress, getEntityId());
    }

    @Override
    public void sendBlockDamage(Location loc, float progress, Entity source) {
        if (source == null) throw new IllegalArgumentException("source must not be null");
        sendBlockDamage(loc, progress, source.getEntityId());
    }

    @Override
    public void sendBlockDamage(Location loc, float progress, int sourceId) {
        if (loc == null) throw new IllegalArgumentException("loc must not be null");
        if (!(progress >= 0.0f && progress <= 1.0f)) throw new IllegalArgumentException("progress must be between 0.0 and 1.0 (inclusive)");
        int stage = progress == 0.0f ? -1 : (int) (9 * progress);
        core().blockDamage(uuid, loc.getBlockX(), loc.getBlockY(), loc.getBlockZ(), stage, sourceId);
    }

    @Override
    public void sendSignChange(Location loc, String[] lines) {
        sendSignChange(loc, lines, org.bukkit.DyeColor.BLACK);
    }

    @Override
    public void sendSignChange(Location loc, String[] lines, org.bukkit.DyeColor dyeColor) {
        sendSignChange(loc, lines, dyeColor, false);
    }

    @Override
    public void sendSignChange(Location loc, String[] lines, org.bukkit.DyeColor dyeColor, boolean hasGlowingText) {
        if (loc == null) throw new IllegalArgumentException("loc cannot be null");
        if (dyeColor == null) throw new IllegalArgumentException("dyeColor cannot be null");
        String[] text = {"", "", "", ""};
        if (lines != null) {
            if (lines.length < 4) throw new IllegalArgumentException("Must have at least 4 lines");
            for (int i = 0; i < 4; i++) text[i] = lines[i] == null ? "" : lines[i];
        }
        core().signChange(uuid, loc.getBlockX(), loc.getBlockY(), loc.getBlockZ(), dyeColor.ordinal(), hasGlowingText, text);
    }

    @Override
    public void openBook(ItemStack book) {
        if (book == null || book.getType() != org.bukkit.Material.WRITTEN_BOOK) throw new IllegalArgumentException("Book must be Material.WRITTEN_BOOK");
        // As in CraftBukkit: the book takes the main hand for the moment the client opens it.
        PlayerInventory inv = getInventory();
        ItemStack held = inv.getItemInMainHand();
        inv.setItemInMainHand(book);
        try {
            core().openBook(uuid, false);
        } finally {
            inv.setItemInMainHand(held);
        }
    }

    @Override
    public void sendEquipmentChange(org.bukkit.entity.LivingEntity entity, org.bukkit.inventory.EquipmentSlot slot, ItemStack item) {
        if (entity == null) throw new IllegalArgumentException("entity must not be null");
        core().sendEquipment(uuid, entity.getEntityId(), Animations.slot(slot), item == null || item.getType().isAir() ? null : Items.toDto(item));
    }

    @Override
    public void sendEquipmentChange(org.bukkit.entity.LivingEntity entity, java.util.Map<org.bukkit.inventory.EquipmentSlot, ItemStack> items) {
        if (entity == null) throw new IllegalArgumentException("entity must not be null");
        if (items == null) throw new IllegalArgumentException("items must not be null");
        for (java.util.Map.Entry<org.bukkit.inventory.EquipmentSlot, ItemStack> e : items.entrySet()) sendEquipmentChange(entity, e.getKey(), e.getValue());
    }

    // -- the recipe book (vanilla recipes only: a plugin's own recipes have no client-side id) ----------------------

    private static List<String> recipeNames(Collection<org.bukkit.NamespacedKey> keys) {
        List<String> names = new ArrayList<>();
        for (org.bukkit.NamespacedKey k : keys) names.add(k.toString());
        return names;
    }

    @Override public boolean discoverRecipe(org.bukkit.NamespacedKey recipe) { return discoverRecipes(List.of(recipe)) > 0; }
    @Override public int discoverRecipes(Collection<org.bukkit.NamespacedKey> recipes) { return Math.max(0, core().changeRecipes(uuid, recipeNames(recipes), true)); }
    @Override public boolean undiscoverRecipe(org.bukkit.NamespacedKey recipe) { return undiscoverRecipes(List.of(recipe)) > 0; }
    @Override public int undiscoverRecipes(Collection<org.bukkit.NamespacedKey> recipes) { return Math.max(0, core().changeRecipes(uuid, recipeNames(recipes), false)); }

    @Override
    public boolean hasDiscoveredRecipe(org.bukkit.NamespacedKey recipe) {
        List<String> known = core().recipes(uuid);
        return known != null && known.contains(recipe.toString());
    }

    @Override
    public Set<org.bukkit.NamespacedKey> getDiscoveredRecipes() {
        Set<org.bukkit.NamespacedKey> out = new java.util.LinkedHashSet<>();
        List<String> known = core().recipes(uuid);
        if (known != null) for (String k : known) out.add(org.bukkit.NamespacedKey.fromString(k));
        return out;
    }

    // -- conversations -----------------------------------------------------------------------------------

    private McsConversations conversations;

    private synchronized McsConversations conversations() {
        if (conversations == null) conversations = new McsConversations(server);
        return conversations;
    }

    @Override public boolean beginConversation(org.bukkit.conversations.Conversation conversation) { return conversations().begin(conversation); }
    @Override public void abandonConversation(org.bukkit.conversations.Conversation conversation) {
        conversations().abandon(conversation, new org.bukkit.conversations.ConversationAbandonedEvent(conversation, new org.bukkit.conversations.ManuallyAbandonedConversationCanceller()));
    }
    @Override public void abandonConversation(org.bukkit.conversations.Conversation conversation, org.bukkit.conversations.ConversationAbandonedEvent details) { conversations().abandon(conversation, details); }
    @Override public void acceptConversationInput(String input) { conversations().accept(input); }
    @Override public boolean isConversing() { return conversations != null && conversations.isConversing(); }

    @Override
    public void setRotation(float yaw, float pitch) {
        if (!Float.isFinite(yaw) || !Float.isFinite(pitch)) throw new IllegalArgumentException("yaw and pitch must be finite");
        core().teleport(uuid, requireState().pos(), new Rot(Location.normalizeYaw(yaw), Location.normalizePitch(pitch)));
    }

    @Override
    public PlayerProfile getPlayerProfile() {
        return new McsProfile(uuid, name);
    }

    // -- per-player block changes (shown to this player only) -----------------------------------------

    @Override
    public void sendBlockChange(Location loc, org.bukkit.block.data.BlockData data) {
        if (loc == null || data == null) throw new IllegalArgumentException("location and data must not be null");
        core().sendBlockChange(uuid, loc.getBlockX(), loc.getBlockY(), loc.getBlockZ(), McsBlockData.stateOf(data));
    }

    @Override
    public void sendBlockChange(Location loc, org.bukkit.Material material, byte data) {
        sendBlockChange(loc, server.createBlockData(material));
    }

    @Override
    public void sendBlockChanges(java.util.Collection<org.bukkit.block.BlockState> blocks) {
        for (org.bukkit.block.BlockState b : blocks) sendBlockChange(b.getLocation(), b.getBlockData());
    }

    @Override
    public void sendBlockChanges(java.util.Collection<org.bukkit.block.BlockState> blocks, boolean suppress) {
        sendBlockChanges(blocks);
    }

    // -- effects the core cannot send: accepted and ignored -------------------------------------------

    @Override public void spawnParticle(org.bukkit.Particle p, Location l, int count) { Particles.send(server, null, uuid.toString(), p, l, count, 0, 0, 0, 1, null, false); }
    @Override public void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count) { Particles.send(server, null, uuid.toString(), p, x, y, z, count, 0, 0, 0, 1, null, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, Location l, int count, T data) { Particles.send(server, null, uuid.toString(), p, l, count, 0, 0, 0, 1, data, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, T data) { Particles.send(server, null, uuid.toString(), p, x, y, z, count, 0, 0, 0, 1, data, false); }
    @Override public void spawnParticle(org.bukkit.Particle p, Location l, int count, double ox, double oy, double oz) { Particles.send(server, null, uuid.toString(), p, l, count, ox, oy, oz, 1, null, false); }
    @Override public void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, double ox, double oy, double oz) { Particles.send(server, null, uuid.toString(), p, x, y, z, count, ox, oy, oz, 1, null, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, Location l, int count, double ox, double oy, double oz, T data) { Particles.send(server, null, uuid.toString(), p, l, count, ox, oy, oz, 1, data, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, double ox, double oy, double oz, T data) { Particles.send(server, null, uuid.toString(), p, x, y, z, count, ox, oy, oz, 1, data, false); }
    @Override public void spawnParticle(org.bukkit.Particle p, Location l, int count, double ox, double oy, double oz, double extra) { Particles.send(server, null, uuid.toString(), p, l, count, ox, oy, oz, extra, null, false); }
    @Override public void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, double ox, double oy, double oz, double extra) { Particles.send(server, null, uuid.toString(), p, x, y, z, count, ox, oy, oz, extra, null, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, Location l, int count, double ox, double oy, double oz, double extra, T data) { Particles.send(server, null, uuid.toString(), p, l, count, ox, oy, oz, extra, data, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, double ox, double oy, double oz, double extra, T data) { Particles.send(server, null, uuid.toString(), p, x, y, z, count, ox, oy, oz, extra, data, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, Location l, int count, double ox, double oy, double oz, double extra, T data, boolean force) { Particles.send(server, null, uuid.toString(), p, l, count, ox, oy, oz, extra, data, force); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, double ox, double oy, double oz, double extra, T data, boolean force) { Particles.send(server, null, uuid.toString(), p, x, y, z, count, ox, oy, oz, extra, data, force); }
    @Override public void playNote(Location loc, byte instrument, byte note) { }
    @Override public void playNote(Location loc, org.bukkit.Instrument instrument, org.bukkit.Note note) { }
    @Override public void playEffect(Location loc, org.bukkit.Effect effect, int data) { }
    @Override public <T> void playEffect(Location loc, org.bukkit.Effect effect, T data) { }
    @Override public void sendHealthUpdate() { sendHealthUpdate(getHealth(), getFoodLevel(), getSaturation()); }
    @Override
    public void sendHealthUpdate(double health, int foodLevel, float saturation) {
        core().call("send_health", uuid.toString(), Double.toString(Math.max(0, Math.min(getMaxHealth(), health))),
                Integer.toString(foodLevel), Float.toString(saturation));
    }
    @Override public void sendExperienceChange(float progress) { sendExperienceChange(progress, getLevel()); }
    @Override
    public void sendExperienceChange(float progress, int level) {
        if (progress < 0.0f || progress > 1.0f) throw new IllegalArgumentException("Experience progress must be between 0.0 and 1.0 (" + progress + ")");
        if (level < 0) throw new IllegalArgumentException("Experience level must not be negative (" + level + ")");
        core().call("send_experience", uuid.toString(), Float.toString(progress), Integer.toString(level), Integer.toString(getTotalExperience()));
    }
    @Override public void updateInventory() { core().call("resend_inventory", uuid.toString()); }
    @Override public void setResourcePack(String url) { setResourcePack(url, (byte[]) null); }
    @Override public void setResourcePack(String url, byte[] hash) { setResourcePack(url, hash, null, false); }
    @Override public void setResourcePack(String url, byte[] hash, String prompt) { setResourcePack(url, hash, prompt, false); }
    @Override public void setResourcePack(String url, byte[] hash, boolean force) { setResourcePack(url, hash, null, force); }
    @Override public void setResourcePack(String url, byte[] hash, String prompt, boolean force) {
        if (url == null) throw new IllegalArgumentException("url cannot be null");
        setResourcePack(UUID.nameUUIDFromBytes(url.getBytes(java.nio.charset.StandardCharsets.UTF_8)), url, hash, prompt, force);
    }
    @Override public void setResourcePack(UUID uuid, String url, byte[] hash, String prompt, boolean force) { addResourcePack(uuid, url, hash, prompt, force); }
    @Override public void setTexturePack(String url) { setResourcePack(url); }
    @Override public void removeResourcePacks() { }
    @Override public void removeResourcePack(UUID id) { }

    // -- statistics (the core for an online player, see McsStatistics) ------------------------

    @Override public int getStatistic(org.bukkit.Statistic s) { return server.statistics().get(uuid, s); }
    @Override public int getStatistic(org.bukkit.Statistic s, org.bukkit.Material m) { return server.statistics().get(uuid, s, m); }
    @Override public int getStatistic(org.bukkit.Statistic s, EntityType e) { return server.statistics().get(uuid, s, e); }
    @Override public void setStatistic(org.bukkit.Statistic s, int v) { server.statistics().set(uuid, s, v); }
    @Override public void setStatistic(org.bukkit.Statistic s, org.bukkit.Material m, int v) { server.statistics().set(uuid, s, m, v); }
    @Override public void setStatistic(org.bukkit.Statistic s, EntityType e, int v) { server.statistics().set(uuid, s, e, v); }
    @Override public void incrementStatistic(org.bukkit.Statistic s) { server.statistics().add(uuid, s, 1); }
    @Override public void incrementStatistic(org.bukkit.Statistic s, int by) { server.statistics().add(uuid, s, by); }
    @Override public void incrementStatistic(org.bukkit.Statistic s, org.bukkit.Material m) { server.statistics().add(uuid, s, m, 1); }
    @Override public void incrementStatistic(org.bukkit.Statistic s, org.bukkit.Material m, int by) { server.statistics().add(uuid, s, m, by); }
    @Override public void incrementStatistic(org.bukkit.Statistic s, EntityType e) { server.statistics().add(uuid, s, e, 1); }
    @Override public void incrementStatistic(org.bukkit.Statistic s, EntityType e, int by) { server.statistics().add(uuid, s, e, by); }
    @Override public void decrementStatistic(org.bukkit.Statistic s) { server.statistics().sub(uuid, s, 1); }
    @Override public void decrementStatistic(org.bukkit.Statistic s, int by) { server.statistics().sub(uuid, s, by); }
    @Override public void decrementStatistic(org.bukkit.Statistic s, org.bukkit.Material m) { server.statistics().sub(uuid, s, m, 1); }
    @Override public void decrementStatistic(org.bukkit.Statistic s, org.bukkit.Material m, int by) { server.statistics().sub(uuid, s, m, by); }
    @Override public void decrementStatistic(org.bukkit.Statistic s, EntityType e) { server.statistics().sub(uuid, s, e, 1); }
    @Override public void decrementStatistic(org.bukkit.Statistic s, EntityType e, int by) { server.statistics().sub(uuid, s, e, by); }

    // -- the ender chest (a 27-slot inventory per player, kept for the run of the server) ---------------

    private Inventory enderChest;

    @Override
    public Inventory getEnderChest() {
        if (enderChest == null) enderChest = new McsEnderInventory(server, this);
        return enderChest;
    }

    // -- dropping and breaking ------------------------------------------------------------------------

    @Override
    public boolean dropItem(boolean dropAll) {
        ItemStack held = getInventory().getItemInMainHand();
        if (held == null || held.getType().isAir()) return false;
        ItemStack out = held.clone();
        if (!dropAll) out.setAmount(1);
        if (dropAll || held.getAmount() <= 1) {
            getInventory().setItemInMainHand(null);
        } else {
            held.setAmount(held.getAmount() - 1);
            getInventory().setItemInMainHand(held);
        }
        Location eye = getEyeLocation();
        org.bukkit.entity.Item item = eye.getWorld().dropItem(eye, out);
        item.setVelocity(eye.getDirection().multiply(0.3));
        item.setPickupDelay(40);
        item.setThrower(uuid);
        return true;
    }

    @Override
    public boolean breakBlock(org.bukkit.block.Block block) {
        if (block == null) throw new IllegalArgumentException("block cannot be null");
        ItemStack tool = getInventory().getItemInMainHand();
        return block.breakNaturally(tool == null || tool.getType().isAir() ? null : tool);
    }

    @Override public void saveData() { core().saveAll(); }
    @Override public void loadData() { }

    // ---- LivingEntity state kept by the bridge (LivingExtras) and ray casts (Rays) ----

    @Override public org.bukkit.inventory.ItemStack getItemInUse() { return null; }
    @Override public int getItemInUseTicks() { return 0; }
    @Override public void setItemInUseTicks(int ticks) { }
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

    // ---- Player extras ----

    GameMode previousGameMode;

    @Override public GameMode getPreviousGameMode() { return previousGameMode; }
    @Override public org.bukkit.entity.Entity getSpectatorTarget() {
        String[] r = core().call("get_camera", uuid.toString());
        if (r == null || r.length == 0 || r[0].isEmpty()) return null;
        int target = Integer.parseInt(r[0]);
        if (target == getEntityId()) return null;
        for (org.bukkit.World w : server.getWorlds()) {
            org.bukkit.entity.Entity e = ((McsWorld) w).entityWithId(target);
            if (e != null && e.isValid()) return e;
        }
        return null;
    }

    @Override
    public void setSpectatorTarget(org.bukkit.entity.Entity entity) {
        if (core().call("set_camera", uuid.toString(), entity == null ? "" : Integer.toString(entity.getEntityId())) == null) {
            throw new IllegalArgumentException("Cannot spectate " + entity);
        }
    }
    private McsPlayerBorder playerBorder;

    @Override public org.bukkit.WorldBorder getWorldBorder() { return playerBorder; }

    @Override
    public void setWorldBorder(org.bukkit.WorldBorder border) {
        if (border == null) {
            if (playerBorder != null) playerBorder.attach(null);
            playerBorder = null;
            core().call("player_border", uuid.toString(), "clear");
            return;
        }
        if (!(border instanceof McsPlayerBorder b)) {
            // CraftBukkit: the border of the player's own world is the world's, the border of another world is refused
            if (border instanceof McsWorldBorder w && w.getWorld().equals(getWorld())) {
                if (playerBorder != null) playerBorder.attach(null);
                playerBorder = null;
                core().call("player_border", uuid.toString(), "clear");
                return;
            }
            throw new UnsupportedOperationException("Cannot set player world border to that of another world");
        }
        if (playerBorder != null && playerBorder != b) playerBorder.attach(null);
        playerBorder = b;
        b.attach(uuid);
    }

    @Override
    public InventoryView openMerchant(org.bukkit.entity.Villager villager, boolean force) {
        if (villager == null) throw new IllegalArgumentException("villager cannot be null");
        if (core().call("open_villager_merchant", uuid.toString(), Integer.toString(villager.getEntityId())) == null) return null;
        return getOpenInventory();
    }

    private InventoryView openEntityMerchant(org.bukkit.entity.Entity trader) {
        if (core().call("open_villager_merchant", uuid.toString(), Integer.toString(trader.getEntityId())) == null) return null;
        return getOpenInventory();
    }

    @Override
    public InventoryView openMerchant(org.bukkit.inventory.Merchant merchant, boolean force) {
        if (merchant == null) throw new IllegalArgumentException("merchant cannot be null");
        if (merchant instanceof org.bukkit.entity.Villager v) return openMerchant(v, force);
        if (merchant instanceof org.bukkit.entity.Entity e) return openEntityMerchant(e);
        if (!(merchant instanceof McsMerchant m)) {
            throw new IllegalArgumentException("The merchant " + merchant.getClass().getName() + " is neither an entity nor from Bukkit.createMerchant");
        }
        m.push();
        if (core().call("open_merchant", uuid.toString(), Integer.toString(m.id()), m.title()) == null) return null;
        InventoryView view = getOpenInventory();
        server.merchantOpened(core().openContainerOf(uuid), m);
        return view;
    }

    @Override
    public boolean sleep(Location location, boolean force) {
        if (location == null) throw new IllegalArgumentException("location cannot be null");
        return core().call("sleep", uuid.toString(), Integer.toString(location.getBlockX()), Integer.toString(location.getBlockY()),
                Integer.toString(location.getBlockZ()), force ? "1" : "0") != null;
    }

    private static final java.util.Map<String, java.util.Deque<java.util.concurrent.CompletableFuture<byte[]>>> COOKIES =
            new java.util.concurrent.ConcurrentHashMap<>();

    /** The client's answer to a cookie request: completes the oldest waiting future for that key. */
    static void cookieAnswered(String player, String key, String hex, boolean present) {
        java.util.Deque<java.util.concurrent.CompletableFuture<byte[]>> waiting = COOKIES.get(player + "|" + key);
        java.util.concurrent.CompletableFuture<byte[]> f = waiting == null ? null : waiting.pollFirst();
        if (f == null) return;
        if (!present) {
            f.complete(null);
            return;
        }
        byte[] data = new byte[hex.length() / 2];
        for (int i = 0; i < data.length; i++) data[i] = (byte) Integer.parseInt(hex.substring(i * 2, i * 2 + 2), 16);
        f.complete(data);
    }

    @Override
    public void storeCookie(org.bukkit.NamespacedKey key, byte[] value) {
        java.util.Objects.requireNonNull(key, "Cookie key cannot be null");
        java.util.Objects.requireNonNull(value, "Cookie value cannot be null");
        if (value.length > 5120) throw new IllegalArgumentException("Cookie value too large, must be smaller than 5120 bytes");
        StringBuilder hex = new StringBuilder();
        for (byte b : value) hex.append(String.format("%02x", b));
        core().call("store_cookie", uuid.toString(), key.toString(), hex.toString());
    }

    @Override
    public java.util.concurrent.CompletableFuture<byte[]> retrieveCookie(org.bukkit.NamespacedKey key) {
        java.util.Objects.requireNonNull(key, "Cookie key cannot be null");
        java.util.concurrent.CompletableFuture<byte[]> f = new java.util.concurrent.CompletableFuture<>();
        COOKIES.computeIfAbsent(uuid + "|" + key, k -> new java.util.concurrent.ConcurrentLinkedDeque<>()).addLast(f);
        if (core().call("retrieve_cookie", uuid.toString(), key.toString()) == null) {
            cookieAnswered(uuid.toString(), key.toString(), "", false);
        }
        return f;
    }

    @Override
    public void wakeup(boolean setSpawnLocation) {
        if (core().call("wakeup", uuid.toString(), setSpawnLocation ? "1" : "0") == null) {
            throw new IllegalStateException("Cannot wakeup if not sleeping");
        }
    }
    @Override public org.bukkit.Location getBedLocation() {
        Location l = getRespawnLocation();
        if (l == null) throw new IllegalStateException("Player has not slept in a bed");
        return l;
    }
    @Override public org.bukkit.Sound getHurtSound() { return org.bukkit.Sound.ENTITY_PLAYER_HURT; }
    @Override public org.bukkit.Sound getDeathSound() { return org.bukkit.Sound.ENTITY_PLAYER_DEATH; }
    @Override public org.bukkit.Sound getFallDamageSound(int fallHeight) { return fallHeight > 4 ? getFallDamageSoundBig() : getFallDamageSoundSmall(); }
    @Override public org.bukkit.Sound getFallDamageSoundSmall() { return org.bukkit.Sound.ENTITY_PLAYER_SMALL_FALL; }
    @Override public org.bukkit.Sound getFallDamageSoundBig() { return org.bukkit.Sound.ENTITY_PLAYER_BIG_FALL; }
    @Override public org.bukkit.Sound getDrinkingSound(ItemStack item) { return org.bukkit.Sound.ENTITY_GENERIC_DRINK; }
    @Override public org.bukkit.Sound getEatingSound(ItemStack item) { return org.bukkit.Sound.ENTITY_GENERIC_EAT; }
    @Override public org.bukkit.Sound getSwimSound() { return org.bukkit.Sound.ENTITY_PLAYER_SWIM; }
    @Override public org.bukkit.Sound getSwimSplashSound() { return org.bukkit.Sound.ENTITY_PLAYER_SPLASH; }
    @Override public org.bukkit.Sound getSwimHighSpeedSplashSound() { return org.bukkit.Sound.ENTITY_PLAYER_SPLASH_HIGH_SPEED; }

    // ---- API round 9 ----

    /** CraftBukkit's form: a player serialises to its name. */
    @Override
    public java.util.Map<String, Object> serialize() {
        java.util.Map<String, Object> result = new java.util.LinkedHashMap<>();
        result.put("name", getName());
        return result;
    }

    @Override public org.bukkit.Color getWaypointColor() { return Api9.waypointColor(server, uuid); }
    @Override public void setWaypointColor(org.bukkit.Color color) { Api9.setWaypointColor(server, uuid, color); }
    @Override public org.bukkit.NamespacedKey getWaypointStyle() { return Api9.waypointStyle(server, uuid); }
    @Override public void setWaypointStyle(org.bukkit.NamespacedKey style) { Api9.setWaypointStyle(server, uuid, style); }

    @Override public <T> T getMemory(org.bukkit.entity.memory.MemoryKey<T> key) { return Api9.getMemory(server, getEntityId(), key); }
    @Override public <T> void setMemory(org.bukkit.entity.memory.MemoryKey<T> key, T value) { Api9.setMemory(server, getEntityId(), key, value); }

    @Override public <T extends org.bukkit.entity.Projectile> T launchProjectile(Class<? extends T> projectile) { return launchProjectile(projectile, null); }

    @Override
    @SuppressWarnings("unchecked")
    public <T extends org.bukkit.entity.Projectile> T launchProjectile(Class<? extends T> projectile, Vector velocity) {
        return (T) Api9.launch(this, (Class<T>) projectile, velocity);
    }

    /** A melee attack as if this player had hit the target (reach and visibility rules of the core apply). */
    @Override
    public void attack(org.bukkit.entity.Entity target) {
        if (target == null) throw new IllegalArgumentException("target");
        core().call("player_attack", uuid.toString(), Integer.toString(target.getEntityId()));
    }

    @Override
    public java.util.Collection<org.bukkit.entity.EnderPearl> getEnderPearls() {
        java.util.List<org.bukkit.entity.EnderPearl> out = new java.util.ArrayList<>();
        if (getWorld() instanceof McsWorld w) {
            for (org.bukkit.entity.Entity e : w.enderPearlsOf(uuid)) out.add((org.bukkit.entity.EnderPearl) e);
        }
        return out;
    }

    private org.bukkit.entity.Entity shoulder(int side) {
        String[] r = core().call("shoulder_get", uuid.toString(), Integer.toString(side));
        if (r == null || r.length < 1) return null;
        return McsEntitySnapshot.ofType(Entities.entityType(r[0]), getLocation()).pending(server);
    }

    private void setShoulder(int side, org.bukkit.entity.Entity entity) {
        String id = "";
        if (entity != null) {
            if (entity.getType() != org.bukkit.entity.EntityType.PARROT) throw new IllegalArgumentException("Only parrots can sit on a shoulder");
            if (entity.getEntityId() < 0 || !entity.isValid()) throw new IllegalArgumentException("The parrot must exist in the world");
            id = Integer.toString(entity.getEntityId());
        }
        if (core().call("shoulder_set", uuid.toString(), Integer.toString(side), id) == null) {
            throw new IllegalArgumentException("The entity cannot sit on a shoulder");
        }
    }

    @Override public org.bukkit.entity.Entity getShoulderEntityLeft() { return shoulder(0); }
    @Override public void setShoulderEntityLeft(org.bukkit.entity.Entity entity) { setShoulder(0, entity); }
    @Override public org.bukkit.entity.Entity getShoulderEntityRight() { return shoulder(1); }
    @Override public void setShoulderEntityRight(org.bukkit.entity.Entity entity) { setShoulder(1, entity); }

    @Override
    public org.bukkit.Input getCurrentInput() {
        String[] r = core().call("player_input", uuid.toString());
        boolean[] k = new boolean[7];
        if (r != null) for (int i = 0; i < Math.min(7, r.length); i++) k[i] = "1".equals(r[i]);
        return new org.bukkit.Input() {
            @Override public boolean isForward() { return k[0]; }
            @Override public boolean isBackward() { return k[1]; }
            @Override public boolean isLeft() { return k[2]; }
            @Override public boolean isRight() { return k[3]; }
            @Override public boolean isJump() { return k[4]; }
            @Override public boolean isSneak() { return k[5]; }
            @Override public boolean isSprint() { return k[6]; }
        };
    }

    @Override
    public void showDialog(org.bukkit.NamespacedKey dialog) {
        if (dialog == null) throw new IllegalArgumentException("dialog");
        if (core().call("show_dialog", uuid.toString(), dialog.toString()) == null) {
            throw new IllegalArgumentException("There is no dialog " + dialog);
        }
    }

    @Override public void clearDialog() { core().call("clear_dialog", uuid.toString()); }

    /** Re-sends the block entity at the location to this player. */
    @Override
    public void sendBlockUpdate(Location loc, org.bukkit.block.TileState tileState) {
        if (loc == null) throw new IllegalArgumentException("loc");
        core().call("send_block_entity", uuid.toString(), Integer.toString(loc.getBlockX()), Integer.toString(loc.getBlockY()),
                Integer.toString(loc.getBlockZ()));
    }

    @Override
    public boolean setWindowProperty(InventoryView.Property prop, int value) {
        if (prop == null) throw new IllegalArgumentException("prop");
        if (core().openContainerOf(uuid) < 0) return false;
        return core().call("window_property", uuid.toString(), Integer.toString(prop.getId()), Integer.toString(value)) != null;
    }

    @Override
    public org.bukkit.entity.Firework fireworkBoost(ItemStack fireworkItemStack) {
        if (fireworkItemStack == null || fireworkItemStack.getType() != org.bukkit.Material.FIREWORK_ROCKET) {
            throw new IllegalArgumentException("The item must be a firework rocket");
        }
        if (!isGliding()) throw new IllegalStateException("The player is not gliding");
        String[] r = core().callItems("firework_boost", java.util.List.of(Items.toDto(fireworkItemStack)), uuid.toString());
        if (r == null || r.length < 1) throw new IllegalStateException("The firework could not be launched");
        return (org.bukkit.entity.Firework) ((McsWorld) getWorld()).entityWithId(Integer.parseInt(r[0]));
    }

    @Override
    public void startRiptideAttack(int duration, float attackStrength, ItemStack attackItem) {
        if (duration < 1 || duration > 255) throw new IllegalArgumentException("duration must be between 1 and 255");
        core().call("riptide", uuid.toString(), Integer.toString(duration));
    }
}
