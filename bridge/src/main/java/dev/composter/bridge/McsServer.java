package dev.composter.bridge;

import java.io.File;
import java.net.InetAddress;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.function.Consumer;
import java.util.logging.Logger;

import org.bukkit.BanList;
import org.bukkit.GameMode;
import org.bukkit.Keyed;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.OfflinePlayer;
import org.bukkit.Registry;
import org.bukkit.UnsafeValues;
import org.bukkit.Warning;
import org.bukkit.World;
import org.bukkit.block.data.BlockData;
import org.bukkit.command.Command;
import org.bukkit.command.CommandException;
import org.bukkit.command.CommandSender;
import org.bukkit.command.ConsoleCommandSender;
import org.bukkit.command.PluginCommand;
import org.bukkit.command.SimpleCommandMap;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemFactory;
import org.bukkit.inventory.Inventory;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.PluginManager;
import org.bukkit.plugin.ServicesManager;
import org.bukkit.plugin.SimplePluginManager;
import org.bukkit.plugin.SimpleServicesManager;
import org.bukkit.plugin.messaging.Messenger;
import org.bukkit.plugin.messaging.StandardMessenger;
import org.bukkit.scheduler.BukkitScheduler;
import org.bukkit.scoreboard.Criteria;
import org.bukkit.scoreboard.ScoreboardManager;

import dev.composter.bridge.Dto.CommandInfo;
import dev.composter.bridge.Dto.PlayerInfo;
import dev.composter.bridge.stub.ServerStub;

/** {@link org.bukkit.Server} backed by the core (through a {@link CoreBackend}). */
final class McsServer extends ServerStub {
    static final String NAME = "Composter";
    static final String VERSION = "0.1.0 (MC: 26.3)";
    static final String BUKKIT_VERSION = "26.3-R0.1-SNAPSHOT";

    private final Logger logger = Logger.getLogger("Minecraft");
    private final CoreBackend core;
    private final Thread primary;
    private final File pluginsDir;
    private final File serverDir;
    private final AccessLists access;
    private McsCommandMap commandMap;
    private SimplePluginManager pluginManager;
    private final SimpleServicesManager servicesManager = new SimpleServicesManager();
    private final StandardMessenger messenger = new StandardMessenger();
    private final McsScheduler scheduler;
    private McsConsole console;
    private final McsUnsafe unsafe = new McsUnsafe();
    private final McsScoreboardManager scoreboards;
    private final Map<UUID, McsPlayer> players = new ConcurrentHashMap<>();
    /**
     * Immutable snapshot of the online players, replaced wholesale on the primary thread (on
     * join, quit, every tick and every primary-thread read). Other threads read only this, so
     * the "thread-safe in practice" read methods work from async tasks.
     */
    private volatile Map<UUID, McsPlayer> online = Map.of();
    /** Work issued off the primary thread that must reach the core on the primary thread. */
    private final ConcurrentLinkedQueue<Runnable> deferred = new ConcurrentLinkedQueue<>();
    private final Map<Class<?>, Registry<?>> registries = new ConcurrentHashMap<>();
    private final Map<Long, McsInventory> containers = new ConcurrentHashMap<>();
    private final Map<Long, MetaStore> blockMeta = new ConcurrentHashMap<>();
    private final McsWorld world;
    private final McsWorld[] worlds;
    /** Worlds created with createWorld, by core dimension index (3 and up), in creation order. */
    private final Map<Integer, McsWorld> created = new java.util.LinkedHashMap<>();
    /** Safe publication for workers; never resolve a retired custom dimension to the overworld. */
    private volatile Map<Integer, McsWorld> generationWorlds = Map.of();

    McsWorld generationWorld(int dimension) {
        return dimension >= 0 && dimension < worlds.length ? worlds[dimension] : generationWorlds.get(dimension);
    }
    private List<CommandInfo> sentCommands;

    /** Must run on the primary thread inside an extension call (reads the world name from the core). */
    McsServer(Thread primary, File pluginsDir, File serverDir, CoreBackend core) {
        this.core = core;
        this.primary = primary;
        this.pluginsDir = pluginsDir;
        this.serverDir = serverDir;
        this.world = new McsWorld(this, core.worldName(), 0);
        this.worlds = new McsWorld[] {world, new McsWorld(this, "minecraft:the_nether", 1), new McsWorld(this, "minecraft:the_end", 2)};
        this.scheduler = new McsScheduler(this);
        this.access = new AccessLists(serverDir, logger);
        // Bukkit.setServer must come first: the objects below call Bukkit.* statics. The order
        // afterwards matters too (PermissibleBase needs the plugin manager).
        org.bukkit.Bukkit.setServer(this);
        this.commandMap = new McsCommandMap(this);
        this.pluginManager = new SimplePluginManager(this, commandMap);
        // Everybody receives broadcasts unless a permission plugin says otherwise (CraftBukkit's default).
        pluginManager.addPermission(new org.bukkit.permissions.Permission(BROADCAST_CHANNEL_USERS,
                "Allows the user to receive server broadcasts", org.bukkit.permissions.PermissionDefault.TRUE));
        pluginManager.addPermission(new org.bukkit.permissions.Permission(BROADCAST_CHANNEL_ADMINISTRATIVE,
                "Allows the user to receive administrative broadcasts", org.bukkit.permissions.PermissionDefault.OP));
        this.console = new McsConsole(this);
        this.scoreboards = new McsScoreboardManager(this);
    }

    CoreBackend core() {
        return core;
    }

    private PdcStore pdcStore;

    /** The persistent data of worlds and chunks, loaded on first use. */
    synchronized PdcStore pdc() {
        if (pdcStore == null) pdcStore = new PdcStore(serverDir);
        return pdcStore;
    }

    /** Writes the persistent data of worlds and chunks if anything used it. */
    synchronized void savePdc() {
        if (pdcStore != null) pdcStore.save();
    }

    AccessLists access() {
        return access;
    }

    McsWorld world() {
        return world;
    }

    /** The world of the dimension with index 0 (overworld), 1 (nether) or 2 (end). */
    McsWorld world(int dimension) {
        if (dimension >= 0 && dimension < worlds.length) return worlds[dimension];
        McsWorld w = created.get(dimension);
        return w != null ? w : world;
    }

    /** Whether a plugin created a world (the core then has levels of their own besides the main one). */
    boolean hasCreatedWorlds() {
        return !created.isEmpty();
    }

    McsCommandMap commandMap() {
        return commandMap;
    }

    McsScheduler mcsScheduler() {
        return scheduler;
    }

    McsConsole console() {
        return console;
    }

    McsScoreboardManager scoreboardManager() {
        return scoreboards;
    }

    File serverDir() {
        return serverDir;
    }

    // -- players -------------------------------------------------------------------------------

    /** The player object for an online player (same object on every call); null if not online. */
    McsPlayer playerFor(UUID id) {
        McsPlayer cached = players.get(id);
        if (cached != null) return cached;
        PlayerInfo info = core.player(id);
        if (info == null) return null;
        return players.computeIfAbsent(id, k -> new McsPlayer(this, k, info.name()));
    }

    /** A player object for someone who is not online yet (the subject of the login event). */
    McsPlayer loginPlayer(UUID id, String name) {
        return new McsPlayer(this, id, name);
    }

    /** Forgets the player (after the quit event). Primary thread. */
    void forget(UUID id) {
        players.remove(id);
        bossBarsForget(id);
        Map<UUID, McsPlayer> next = new LinkedHashMap<>(online);
        next.remove(id);
        online = Collections.unmodifiableMap(next);
    }

    /** Re-reads the online players from the core into the snapshot. Primary thread only. */
    void refreshOnline() {
        Map<UUID, McsPlayer> next = new LinkedHashMap<>();
        for (PlayerInfo info : core.onlinePlayers()) {
            McsPlayer p = players.computeIfAbsent(info.uuid(), k -> new McsPlayer(this, k, info.name()));
            p.op(info.op());
            next.put(info.uuid(), p);
        }
        players.keySet().removeIf(u -> !next.containsKey(u));
        online = Collections.unmodifiableMap(next);
    }

    /** True if the snapshot lists the player; safe on any thread. */
    boolean isOnlineSnapshot(UUID id) {
        return online.containsKey(id);
    }

    /** Runs {@code r} on the primary thread at the start of the next tick. Any thread. */
    void defer(Runnable r) {
        deferred.add(r);
    }

    /** Runs the deferred work. Primary thread only. */
    void flushDeferred() {
        Runnable r;
        while ((r = deferred.poll()) != null) {
            try {
                r.run();
            } catch (HostPanic p) {
                throw p;
            } catch (Throwable t) {
                logger.log(java.util.logging.Level.SEVERE, "Error delivering a deferred message", t);
            }
        }
    }

    @Override
    public Collection<? extends Player> getOnlinePlayers() {
        if (isPrimaryThread()) refreshOnline();
        return online.values();
    }

    @Override
    public Player getPlayer(UUID id) {
        return isPrimaryThread() ? playerFor(id) : online.get(id);
    }

    @Override
    public Player getPlayerExact(String name) {
        for (Player p : getOnlinePlayers()) {
            if (p.getName().equalsIgnoreCase(name)) return p;
        }
        return null;
    }

    @Override
    public Player getPlayer(String name) {
        Player exact = getPlayerExact(name);
        if (exact != null) return exact;
        String lower = name.toLowerCase(Locale.ROOT);
        Player best = null;
        int bestDelta = Integer.MAX_VALUE;
        for (Player p : getOnlinePlayers()) {
            if (p.getName().toLowerCase(Locale.ROOT).startsWith(lower)) {
                int delta = p.getName().length() - lower.length();
                if (delta < bestDelta) {
                    best = p;
                    bestDelta = delta;
                }
            }
        }
        return best;
    }

    @Override
    public List<Player> matchPlayer(String name) {
        List<Player> out = new ArrayList<>();
        String lower = name.toLowerCase(Locale.ROOT);
        for (Player p : getOnlinePlayers()) {
            if (p.getName().equalsIgnoreCase(name)) return new ArrayList<>(List.of(p));
            if (p.getName().toLowerCase(Locale.ROOT).contains(lower)) out.add(p);
        }
        return out;
    }

    @Override
    public void setMaxPlayers(int maxPlayers) {
        if (maxPlayers < 0) throw new IllegalArgumentException("maxPlayers must not be negative");
        core.call("set_max_players", Integer.toString(maxPlayers));
    }

    @Override
    public int getMaxPlayers() {
        return core.maxPlayers();
    }

    @Override
    public void savePlayers() {
        core.saveAll();
    }

    // -- offline players, ops, bans, whitelist -------------------------------------------------

    @Override
    public OfflinePlayer getOfflinePlayer(UUID id) {
        return new McsOfflinePlayer(this, id, access.nameOf(id));
    }

    @Override
    public OfflinePlayer getOfflinePlayer(String name) {
        Player online = getPlayerExact(name);
        if (online != null) return online;
        UUID id = access.uuidOf(name);
        // Unknown: the uuid an offline-mode login of that name would get (vanilla's rule).
        if (id == null) id = UUID.nameUUIDFromBytes(("OfflinePlayer:" + name).getBytes(java.nio.charset.StandardCharsets.UTF_8));
        return new McsOfflinePlayer(this, id, name);
    }

    @Override
    public OfflinePlayer[] getOfflinePlayers() {
        Set<UUID> ids = access.knownPlayers();
        for (Player p : getOnlinePlayers()) ids.add(p.getUniqueId());
        return ids.stream().map(this::getOfflinePlayer).toArray(OfflinePlayer[]::new);
    }

    /** The operators among the players this server has seen (the core can only be asked about a given uuid). */
    @Override
    public Set<OfflinePlayer> getOperators() {
        Set<OfflinePlayer> out = new LinkedHashSet<>();
        for (OfflinePlayer p : getOfflinePlayers()) if (core.isOp(p.getUniqueId())) out.add(p);
        return out;
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T extends BanList<?>> T getBanList(BanList.Type type) {
        return (T) (type == BanList.Type.IP ? access.ipBans() : access.profileBans());
    }

    @Override
    public Set<OfflinePlayer> getBannedPlayers() {
        Set<OfflinePlayer> out = new LinkedHashSet<>();
        for (UUID id : access.bannedIds()) out.add(getOfflinePlayer(id));
        return out;
    }

    @Override public Set<String> getIPBans() { return access.bannedIps(); }
    @Override public void banIP(String address) { access.ipBans().addBan(address, null, null, null); }
    @Override public void banIP(InetAddress address) { banIP(address.getHostAddress()); }
    @Override public void unbanIP(String address) { access.ipBans().pardon(address); }
    @Override public void unbanIP(InetAddress address) { unbanIP(address.getHostAddress()); }

    @Override
    public Set<OfflinePlayer> getWhitelistedPlayers() {
        Set<OfflinePlayer> out = new LinkedHashSet<>();
        for (Map.Entry<UUID, String> e : access.whitelisted().entrySet()) out.add(new McsOfflinePlayer(this, e.getKey(), e.getValue()));
        return out;
    }

    @Override public boolean hasWhitelist() { return access.whitelistEnabled(); }
    @Override public void setWhitelist(boolean value) { access.whitelistEnabled(value); }
    @Override public boolean isWhitelistEnforced() { return access.whitelistEnforced(); }
    @Override public void setWhitelistEnforced(boolean value) { access.whitelistEnforced(value); }
    @Override public void reloadWhitelist() { access.reload(); }

    // -- worlds and entities -------------------------------------------------------------------

    @Override
    public List<World> getWorlds() {
        List<World> out = new ArrayList<>(List.of(worlds));
        out.addAll(created.values());
        return out;
    }

    @Override
    public World getWorld(String name) {
        for (World w : getWorlds()) if (w.getName().equalsIgnoreCase(name)) return w;
        return null;
    }

    @Override
    public World getWorld(UUID uid) {
        for (World w : getWorlds()) if (w.getUID().equals(uid)) return w;
        return null;
    }

    /**
     * {@code CraftServer.createWorld}: loads the world folder {@code <world container>/<name>} (creating it), with
     * the creator's environment, seed and world type; an existing level keeps its stored seed. The level key is
     * {@code minecraft:<lowercase name>}. Fires {@code WorldInitEvent} and {@code WorldLoadEvent}. A plugin
     * {@code ChunkGenerator} or {@code BiomeProvider} cannot drive the native generator and is ignored with a warning.
     */
    @Override
    @SuppressWarnings("deprecation")
    public World createWorld(org.bukkit.WorldCreator creator) {
        java.util.Objects.requireNonNull(creator, "WorldCreator cannot be null");
        if (!isPrimaryThread()) throw new IllegalStateException("Cannot create a world asynchronously");
        String name = creator.name();
        World existing = getWorld(name);
        if (existing != null) return existing;
        String key = "minecraft:" + name.toLowerCase(java.util.Locale.ROOT);
        if (org.bukkit.NamespacedKey.fromString(key) == null) throw new IllegalArgumentException("Invalid world name " + name);
        if (creator.generator() != null || creator.biomeProvider() != null) {
            logger.warning("World " + name + ": plugin chunk generators and biome providers are not supported; using the built-in generator");
        }
        int env = switch (creator.environment()) {
            case NETHER -> 1;
            case THE_END -> 2;
            default -> 0;
        };
        String[] r = core.call("world_create", name, key, Integer.toString(env), Long.toString(creator.seed()),
                creator.type().getName(), creator.generateStructures() ? "1" : "0");
        if (r == null || r.length == 0 || r[0].equals("-1")) {
            logger.severe("Cannot create world " + name + (r != null && r.length > 1 ? ": " + r[1] : ""));
            return null;
        }
        int index = Integer.parseInt(r[0]);
        McsWorld w = new McsWorld(this, key, index, env, name);
        created.put(index, w);
        generationWorlds = Map.copyOf(created);
        pluginManager.callEvent(new org.bukkit.event.world.WorldInitEvent(w));
        pluginManager.callEvent(new org.bukkit.event.world.WorldLoadEvent(w));
        return w;
    }

    /** All entities: the online players, then the dropped items. */
    List<Entity> entities() {
        List<Entity> out = new ArrayList<>(getOnlinePlayers());
        for (Dto.EntityInfo e : core.entities()) {
            if (e.kind() == Dto.EntityInfo.KIND_ITEM) out.add(new McsItem(this, e));
        }
        addOtherEntities(out, 0);
        return out;
    }

    /** The core's entities that are not dropped items (mobs, TNT, projectiles ...). */
    private void addOtherEntities(List<Entity> out, int dimension) {
        for (Dto.WorldEntityInfo e : core.worldEntities()) {
            if ("minecraft:item".equals(e.type())) continue;
            Entity wrapped = Entities.wrap(this, e, dimension);
            if (wrapped != null) out.add(wrapped);
        }
    }

    /** The entities of one dimension: its players and the dropped items of the core's active dimension. */
    List<Entity> entities(int dimension) {
        List<Entity> out = new ArrayList<>();
        for (Player p : getOnlinePlayers()) {
            if (core.playerDimension(p.getUniqueId()) == dimension) out.add(p);
        }
        for (Dto.EntityInfo e : core.entities()) {
            if (e.kind() == Dto.EntityInfo.KIND_ITEM) out.add(new McsItem(this, e, dimension));
        }
        addOtherEntities(out, dimension);
        return out;
    }

    @Override
    public Entity getEntity(UUID id) {
        Player p = getPlayer(id);
        if (p != null) return p;
        for (Dto.EntityInfo e : core.entities()) {
            if (e.uuid().equals(id) && e.kind() == Dto.EntityInfo.KIND_ITEM) return new McsItem(this, e);
        }
        for (Dto.WorldEntityInfo e : core.worldEntities()) {
            if (e.uuid().equals(id) && !"minecraft:item".equals(e.type())) return Entities.wrap(this, e, 0);
        }
        return null;
    }

    /** Entities within the box {@code center +- (x, y, z)}, except {@code except}. */
    List<Entity> nearbyEntities(Location center, double x, double y, double z, Entity except) {
        List<Entity> out = new ArrayList<>();
        for (Entity e : entities()) {
            if (e.equals(except)) continue;
            Location l = e.getLocation();
            if (Math.abs(l.getX() - center.getX()) <= x && Math.abs(l.getY() - center.getY()) <= y
                    && Math.abs(l.getZ() - center.getZ()) <= z) {
                out.add(e);
            }
        }
        return out;
    }

    MetaStore blockMeta(int x, int y, int z) {
        long key = ((long) (x & 0x3FFFFFF) << 38) | ((long) (z & 0x3FFFFFF) << 12) | (y & 0xFFF);
        return blockMeta.computeIfAbsent(key, k -> new MetaStore());
    }

    // -- inventories and block data ------------------------------------------------------------

    /** The inventory object of a container id (created on first use; {@code holder} may be null). */
    McsInventory containerInventory(long id) {
        McsInventory known = containers.get(id);
        if (known != null) return known;
        List<Dto.Stack> items = core.containerItems(id);
        if (items == null) throw new IllegalStateException("The container " + id + " does not exist");
        return containers.computeIfAbsent(id, k -> new McsInventory(this, k, null, items.size(),
                items.size() > 27 ? "Large Chest" : "Chest", null));
    }

    /**
     * The inventory of a chest boat or a container minecart: the window container the core keeps with the vehicle,
     * reported with the vehicle as its holder (CraftBukkit's {@code CraftInventory} of the entity).
     */
    McsInventory vehicleInventory(Entity vehicle, String typeKey) {
        String[] r = core.call("vehicle_get", Integer.toString(vehicle.getEntityId()), "container");
        if (r == null || r.length == 0) throw new IllegalStateException("The entity " + typeKey + " has no inventory");
        long id = Long.parseLong(r[0]);
        McsInventory known = containers.get(id);
        if (known instanceof McsVehicleInventory) {
            known.holder((InventoryHolder) vehicle);
            return known;
        }
        List<Dto.Stack> items = core.containerItems(id);
        if (items == null) throw new IllegalStateException("The container " + id + " does not exist");
        McsInventory inv = new McsVehicleInventory(this, id, (InventoryHolder) vehicle, items.size(), McsVehicleInventory.title(typeKey));
        inv.type(typeKey.equals("minecraft:hopper_minecart") ? org.bukkit.event.inventory.InventoryType.HOPPER : org.bukkit.event.inventory.InventoryType.CHEST);
        McsInventory raced = containers.putIfAbsent(id, inv);
        return raced != null ? raced : inv;
    }

    /** The inventory of the chest-like block; {@code holder} is the block state to report as its holder. */
    McsInventory chestInventory(McsBlock block, org.bukkit.block.Chest holder) {
        String[] pair = core.call("double_chest", Integer.toString(block.getX()),
                Integer.toString(block.getY()), Integer.toString(block.getZ()));
        if (pair == null || pair.length == 0) return blockInventory(block, holder);
        long id = Long.parseLong(pair[0]);
        McsInventory known = containers.get(id);
        if (known instanceof McsDoubleChestInventory) return known;
        McsWorld world = (McsWorld) block.getWorld();
        McsInventory[] sides = new McsInventory[2];
        for (int i = 0; i < sides.length; i++) {
            int j = 1 + i * 3;
            McsBlock side = new McsBlock(world, Integer.parseInt(pair[j]), Integer.parseInt(pair[j + 1]),
                    Integer.parseInt(pair[j + 2]));
            sides[i] = blockInventory(side, side.equals(block) ? holder : (InventoryHolder) side.getState());
        }
        McsInventory combined = new McsDoubleChestInventory(this, id, sides[0], sides[1]);
        return containers.compute(id, (key, old) -> old instanceof McsDoubleChestInventory ? old : combined);
    }

    McsInventory blockInventory(McsBlock block, InventoryHolder holder) {
        long id = core.blockContainer(block.getX(), block.getY(), block.getZ());
        if (id < 0) throw new IllegalStateException("The block at " + block + " has no container");
        McsInventory inv = containers.get(id);
        if (inv == null) {
            List<Dto.Stack> items = core.containerItems(id);
            String title = block.getType() == Material.BARREL ? "Barrel" : items.size() > 27 ? "Large Chest" : "Chest";
            inv = new McsInventory(this, id, holder, items.size(), title, block.getLocation());
            McsInventory raced = containers.putIfAbsent(id, inv);
            if (raced != null) inv = raced;
        } else if (holder != null) {
            inv.holder(holder);
        }
        return inv;
    }

    @Override
    public org.bukkit.WorldBorder createWorldBorder() { return new McsPlayerBorder(this); }

    @Override
    public org.bukkit.inventory.Merchant createMerchant() { return new McsMerchant(this, null); }

    @Override
    public org.bukkit.inventory.Merchant createMerchant(String title) { return new McsMerchant(this, title); }

    @Override
    public Inventory createInventory(InventoryHolder holder, int size) {
        return createInventory(holder, size, "Chest");
    }

    @Override
    public Inventory createInventory(InventoryHolder holder, int size, String title) {
        if (size <= 0 || size > 54 || size % 9 != 0) {
            throw new IllegalArgumentException("Chest does not have the right size: " + size + " (a multiple of 9 from 9 to 54)");
        }
        String t = title == null ? "Chest" : title;
        long id = core.createContainer(size / 9, t);
        if (id < 0) throw new IllegalStateException("The core could not create a container");
        McsInventory inv = new McsInventory(this, id, holder, size, t, null);
        containers.put(id, inv);
        return inv;
    }

    @Override
    public Inventory createInventory(InventoryHolder holder, InventoryType type) {
        return createInventory(holder, type, type.getDefaultTitle());
    }

    @Override
    public Inventory createInventory(InventoryHolder holder, InventoryType type, String title) {
        if (type == InventoryType.CHEST) return createInventory(holder, 27, title);
        String t = title == null ? type.getDefaultTitle() : title;
        String shape = switch (type) {
            case HOPPER -> "hopper";
            case DISPENSER -> "dispenser";
            case DROPPER -> "dropper";
            default -> null;
        };
        if (shape != null) {
            // These three have window shapes of their own in the core: a player can be shown the container.
            String[] made = core.call("container_create", shape, t);
            if (made != null && made.length == 1) {
                long id = Long.parseLong(made[0]);
                McsInventory inv = new McsInventory(this, id, holder, type.getDefaultSize(), t, null).type(type);
                containers.put(id, inv);
                return inv;
            }
        }
        return McsInventory.standalone(this, holder, type, t);
    }

    private final Map<Long, McsMerchant> openMerchants = new ConcurrentHashMap<>();

    void merchantOpened(long container, McsMerchant merchant) {
        if (container >= 0) openMerchants.put(container, merchant);
    }

    /** The merchant of a plugin ({@code createMerchant}) whose trade window is the container, or null. */
    McsMerchant merchantOfContainer(long container) {
        return openMerchants.get(container);
    }

    /** Forgets a container the core removed (called when the bridge removes it). */
    void containerRemoved(long id) {
        openMerchants.remove(id);
        containers.remove(id);
    }

    @Override
    public BlockData createBlockData(Material material) {
        return McsBlockData.ofMaterial(java.util.Objects.requireNonNull(material, "material"));
    }

    @Override
    public BlockData createBlockData(Material material, Consumer<? super BlockData> consumer) {
        BlockData d = createBlockData(material);
        if (consumer != null) consumer.accept(d);
        return d;
    }

    @Override
    public BlockData createBlockData(String data) {
        return McsBlockData.parse(data);
    }

    @Override
    public BlockData createBlockData(Material material, String data) {
        if (data == null) return createBlockData(material);
        BlockData parsed = McsBlockData.parse(data.startsWith("[") ? "minecraft:" + material.name().toLowerCase(Locale.ROOT) + data : data);
        if (material != null && parsed.getMaterial() != material) throw new IllegalArgumentException("Data " + data + " is not of " + material);
        return parsed;
    }

    @Override
    public ItemFactory getItemFactory() {
        return McsItemFactory.INSTANCE;
    }

    @Override
    public ScoreboardManager getScoreboardManager() {
        return scoreboards;
    }

    @Override
    public Criteria getScoreboardCriteria(String name) {
        return McsCriteria.of(name);
    }

    // -- messaging and commands ----------------------------------------------------------------

    @Override
    public int broadcastMessage(String message) {
        return broadcast(message, BROADCAST_CHANNEL_USERS);
    }

    @Override
    public int broadcast(String message, String permission) {
        if (message == null) throw new IllegalArgumentException("message cannot be null");
        if (permission == null) throw new IllegalArgumentException("permission cannot be null");
        // Recipients' permissions and the core's delivery are main-thread state (see the thread rules in the README).
        if (!isPrimaryThread()) throw new IllegalStateException("Server.broadcast must be called on the primary thread");
        Set<CommandSender> recipients = new LinkedHashSet<>();
        for (Player p : getOnlinePlayers()) {
            if (p.hasPermission(permission)) recipients.add(p);
        }
        if (console.hasPermission(permission)) recipients.add(console);
        org.bukkit.event.server.BroadcastMessageEvent event = new org.bukkit.event.server.BroadcastMessageEvent(false, message, recipients);
        getPluginManager().callEvent(event);
        if (event.isCancelled()) return 0;
        String text = event.getMessage();
        Set<CommandSender> everyone = new LinkedHashSet<>(getOnlinePlayers());
        everyone.add(console);
        if (event.getRecipients().equals(everyone)) {
            core.broadcastMessage(text); // the core's own delivery to every player and the log
        } else {
            for (CommandSender recipient : event.getRecipients()) recipient.sendMessage(text);
        }
        return event.getRecipients().size();
    }

    @Override
    public boolean dispatchCommand(CommandSender sender, String commandLine) throws CommandException {
        if (sender == null) throw new IllegalArgumentException("Sender cannot be null");
        if (commandLine == null) throw new IllegalArgumentException("CommandLine cannot be null");
        return commandMap.dispatch(sender, commandLine);
    }

    @Override
    public PluginCommand getPluginCommand(String name) {
        return commandMap.getCommand(name) instanceof PluginCommand pc ? pc : null;
    }

    @Override
    public ConsoleCommandSender getConsoleSender() {
        return console;
    }

    @Override
    public Map<String, String[]> getCommandAliases() {
        return Map.of();
    }

    /** Sends the plugins' command list to the core when it changed since the last send. Primary thread. */
    void syncCommands() {
        syncCommands(false);
    }

    void syncCommands(boolean recheckPermissions) {
        boolean commandsChanged = commandMap.takeDirty();
        if (commandsChanged) {
            List<CommandInfo> now = new ArrayList<>();
            for (Map.Entry<String, Command> e : commandMap.known().entrySet()) {
                String label = e.getKey();
                if (label.indexOf(':') >= 0) continue;
                String desc = e.getValue().getDescription();
                now.add(new CommandInfo(label.toLowerCase(Locale.ROOT), desc == null ? "" : desc));
            }
            now.sort(java.util.Comparator.comparing(CommandInfo::name));
            if (!now.equals(sentCommands)) {
                core.setCommands(now);
                sentCommands = now;
            }
        }
        for (McsPlayer player : online.values()) {
            if (player.takeCommandPermissionsDirty() || commandsChanged || recheckPermissions) {
                syncCommandPermissions(player);
            }
        }
    }

    private void syncCommandPermissions(McsPlayer player) {
        if (sentCommands == null) return;
        List<String> allowed = new ArrayList<>();
        for (CommandInfo info : sentCommands) {
            Command command = commandMap.getCommand(info.name());
            if (command != null && command.testPermissionSilent(player)) allowed.add(info.name());
        }
        player.advertiseCommands(allowed);
    }

    @Override
    public void sendPluginMessage(Plugin source, String channel, byte[] message) {
        // Registrations are accepted (so plugins that use channels do not fail), but there is no client
        // channel behind them: messages are validated and then dropped.
        StandardMessenger.validatePluginMessage(getMessenger(), source, channel, message);
    }

    @Override
    public Set<String> getListeningPluginChannels() {
        return messenger.getIncomingChannels();
    }

    // -- infrastructure ------------------------------------------------------------------------

    @Override public String getName() { return NAME; }
    @Override public String getVersion() { return NAME + " " + VERSION; }
    @Override public String getBukkitVersion() { return BUKKIT_VERSION; }
    @Override public Logger getLogger() { return logger; }
    @Override public PluginManager getPluginManager() { return pluginManager; }
    @Override public BukkitScheduler getScheduler() { return scheduler; }
    @Override public ServicesManager getServicesManager() { return servicesManager; }
    @Override public Messenger getMessenger() { return messenger; }
    @Override public UnsafeValues getUnsafe() { return unsafe; }

    @Override
    @SuppressWarnings("unchecked")
    public <T extends Keyed> Registry<T> getRegistry(Class<T> type) {
        return (Registry<T>) registries.computeIfAbsent(type, k -> McsRegistry.create((Class<T>) k));
    }

    @Override public boolean isPrimaryThread() { return Thread.currentThread() == primary; }

    // -- settings ------------------------------------------------------------------------------
    // The core knows its view and simulation distances and the default game mode. The listen address, the message
    // of the day, the authentication mode and the kind of world come from the host as the system properties
    // mcs.server.*; everything else has the default of a freshly installed Spigot (there is no bukkit.yml).

    private static String property(String name, String fallback) {
        String v = System.getProperty("mcs.server." + name);
        return v == null ? fallback : v;
    }

    private volatile String motd = property("motd", NAME);
    private volatile int spawnRadius = 10;
    private volatile int idleTimeout;
    private volatile int pauseWhenEmptyTime = 60;

    @Override public boolean getOnlineMode() { return Boolean.parseBoolean(property("online-mode", "false")); }
    @Override public String getMotd() { return motd; }
    @Override public void setMotd(String motd) { this.motd = motd == null ? "" : motd; }
    @Override public String getIp() { return property("ip", ""); }

    @Override
    public int getPort() {
        try {
            return Integer.parseInt(property("port", "25565"));
        } catch (NumberFormatException e) {
            return 25565;
        }
    }

    @Override public int getViewDistance() { return core.serverSettings().maxViewDistance(); }
    @Override public int getSimulationDistance() { return core.serverSettings().simulationDistance(); }
    @Override public int getSpawnRadius() { return spawnRadius; }
    @Override public void setSpawnRadius(int value) { spawnRadius = value; }
    @Override public int getIdleTimeout() { return idleTimeout; }
    @Override public void setIdleTimeout(int threshold) { idleTimeout = threshold; }
    @Override public int getPauseWhenEmptyTime() { return pauseWhenEmptyTime; }
    @Override public void setPauseWhenEmptyTime(int ticks) { pauseWhenEmptyTime = ticks; }
    @Override public boolean getAllowFlight() { return false; }
    @Override public boolean getAllowNether() { return false; }
    @Override public boolean getAllowEnd() { return false; }
    @Override public boolean getGenerateStructures() { return false; }
    @Override public String getWorldType() { return property("world-type", "FLAT"); }
    @Override public int getMaxWorldSize() { return 29999984; }
    @Override public int getMaxChainedNeighborUpdates() { return 1000000; }
    @Override public long getConnectionThrottle() { return 4000; }
    @Override public String getShutdownMessage() { return "Server closed"; }
    @Override public boolean isAcceptingTransfers() { return false; }
    @Override public boolean isEnforcingSecureProfiles() { return false; }
    @Override public boolean shouldSendChatPreviews() { return false; }
    @Override public String getResourcePack() { return ""; }
    @Override public String getResourcePackHash() { return ""; }
    @Override public String getResourcePackPrompt() { return ""; }
    @Override public boolean isResourcePackRequired() { return false; }
    @Override public org.bukkit.packs.ResourcePack getServerResourcePack() { return null; }
    @Override public org.bukkit.util.CachedServerIcon getServerIcon() { return null; }

    @Override
    public org.bukkit.util.CachedServerIcon loadServerIcon(java.io.File file) {
        try {
            return McsServerIcon.load(file);
        } catch (java.io.IOException e) {
            throw new IllegalArgumentException(e);
        }
    }

    @Override
    public org.bukkit.util.CachedServerIcon loadServerIcon(java.awt.image.BufferedImage image) {
        try {
            return McsServerIcon.load(image);
        } catch (java.io.IOException e) {
            throw new IllegalArgumentException(e);
        }
    }
    @Override public List<String> getInitialEnabledPacks() { return List.of("vanilla"); }
    @Override public List<String> getInitialDisabledPacks() { return List.of(); }
    @Override public Map<String, String> getCodeOfConducts() { return Map.of(); }

    // The mobs and their spawning are not in the core; these are Spigot's bukkit.yml defaults.
    @Override public int getMonsterSpawnLimit() { return 70; }
    @Override public int getAnimalSpawnLimit() { return 10; }
    @Override public int getWaterAnimalSpawnLimit() { return 5; }
    @Override public int getWaterAmbientSpawnLimit() { return 20; }
    @Override public int getWaterUndergroundCreatureSpawnLimit() { return 5; }
    @Override public int getAmbientSpawnLimit() { return 15; }
    @Override public int getTicksPerAnimalSpawns() { return 400; }
    @Override public int getTicksPerMonsterSpawns() { return 1; }
    @Override public int getTicksPerWaterSpawns() { return 1; }
    @Override public int getTicksPerWaterAmbientSpawns() { return 1; }
    @Override public int getTicksPerWaterUndergroundCreatureSpawns() { return 1; }
    @Override public int getTicksPerAmbientSpawns() { return 1; }

    @Override
    public int getSpawnLimit(org.bukkit.entity.SpawnCategory category) {
        if (category == null) throw new IllegalArgumentException("SpawnCategory cannot be null");
        return switch (category) {
            case MONSTER -> 70;
            case ANIMAL -> 10;
            case WATER_ANIMAL, WATER_UNDERGROUND_CREATURE, AXOLOTL -> 5;
            case WATER_AMBIENT -> 20;
            case AMBIENT -> 15;
            case MISC -> 0;
        };
    }

    @Override
    public int getTicksPerSpawns(org.bukkit.entity.SpawnCategory category) {
        if (category == null) throw new IllegalArgumentException("SpawnCategory cannot be null");
        return category == org.bukkit.entity.SpawnCategory.ANIMAL ? 400 : category == org.bukkit.entity.SpawnCategory.MISC ? 0 : 1;
    }

    @Override
    public void setDefaultGameMode(GameMode mode) {
        if (mode == null) throw new IllegalArgumentException("Mode cannot be null");
        core.setDefaultGameMode(mode.getValue());
    }

    @Override
    public boolean unloadWorld(String name, boolean save) {
        return unloadWorld(getWorld(name), save);
    }

    /**
     * {@code CraftServer.unloadWorld}: only a created world without players, after a {@code WorldUnloadEvent} that
     * nobody cancelled. The main world, the Nether and the End stay loaded.
     */
    @Override
    public boolean unloadWorld(World world, boolean save) {
        if (!(world instanceof McsWorld w) || !w.created() || created.get(w.dimension()) != w) return false;
        if (!isPrimaryThread()) throw new IllegalStateException("Cannot unload a world asynchronously");
        if (!w.getPlayers().isEmpty()) return false;
        org.bukkit.event.world.WorldUnloadEvent event = new org.bukkit.event.world.WorldUnloadEvent(w);
        pluginManager.callEvent(event);
        if (event.isCancelled()) return false;
        if (save) pluginManager.callEvent(new org.bukkit.event.world.WorldSaveEvent(w));
        if (core.call("world_unload", Integer.toString(w.dimension()), save ? "1" : "0") == null) return false;
        created.remove(w.dimension());
        generationWorlds = Map.copyOf(created);
        return true;
    }

    /** Reloads what the bridge owns: the ban lists and the whitelist. Plugins are not reloaded. */
    @Override
    public void reload() {
        access.reload();
        logger.info("Reloaded the ban lists and the whitelist (plugins are not reloaded)");
    }

    /** The core has no advancements or loot tables to reload. */
    @Override public void reloadData() {}

    @Override
    public org.bukkit.Server.Spigot spigot() {
        return new org.bukkit.Server.Spigot() {
            private final org.bukkit.configuration.file.YamlConfiguration config = new org.bukkit.configuration.file.YamlConfiguration();

            @Override public org.bukkit.configuration.file.YamlConfiguration getConfig() { return config; }
            /** Spigot without a restart script just stops the server; so does this one (the supervisor starts it again). */
            @Override public void restart() { shutdown(); }
        };
    }

    // -- profiles, advancements, boss bars ------------------------------------------------------

    @Override public org.bukkit.profile.PlayerProfile createPlayerProfile(UUID id) { return new McsProfile(java.util.Objects.requireNonNull(id, "uuid"), null); }
    @Override public org.bukkit.profile.PlayerProfile createPlayerProfile(String name) { return new McsProfile(null, java.util.Objects.requireNonNull(name, "name")); }

    @Override
    public org.bukkit.profile.PlayerProfile createPlayerProfile(UUID id, String name) {
        if (id == null && name == null) throw new IllegalArgumentException("Either the unique id or the name has to be specified");
        return new McsProfile(id, name);
    }

    private volatile McsStructureManager structureManager;
    private volatile McsDataPackManager dataPackManager;

    @Override
    public synchronized org.bukkit.structure.StructureManager getStructureManager() {
        if (structureManager == null) structureManager = new McsStructureManager(this);
        return structureManager;
    }

    @Override
    public synchronized org.bukkit.packs.DataPackManager getDataPackManager() {
        if (dataPackManager == null) dataPackManager = new McsDataPackManager(this);
        return dataPackManager;
    }
    /** The core has no advancements. */
    @Override public org.bukkit.advancement.Advancement getAdvancement(org.bukkit.NamespacedKey key) {
        if (key == null) throw new IllegalArgumentException("key");
        return McsAdvancement.find(this, key.toString());
    }
    @Override public java.util.Iterator<org.bukkit.advancement.Advancement> advancementIterator() {
        java.util.List<org.bukkit.advancement.Advancement> all = new java.util.ArrayList<>();
        for (String id : core().advancementIds()) {
            org.bukkit.advancement.Advancement a = McsAdvancement.find(this, id);
            if (a != null) all.add(a);
        }
        return all.iterator();
    }

    /** Boss bars created with a key; the core's own {@code /bossbar} bars are not part of this registry. */
    private final Map<org.bukkit.NamespacedKey, McsBossBar> keyedBars = new java.util.concurrent.ConcurrentHashMap<>();
    /** Every plugin boss bar, keyed or not, so that a leaving player can be taken off all of them. */
    private final Set<McsBossBar> allBars = java.util.Collections.newSetFromMap(new java.util.WeakHashMap<>());

    private McsBossBar track(McsBossBar bar) {
        synchronized (allBars) {
            allBars.add(bar);
        }
        return bar;
    }

    /** A player left: every plugin boss bar forgets them. */
    void bossBarsForget(UUID player) {
        List<McsBossBar> bars;
        synchronized (allBars) {
            bars = new ArrayList<>(allBars);
        }
        for (McsBossBar bar : bars) bar.playerLeft(player);
    }

    @Override
    public org.bukkit.boss.BossBar createBossBar(String title, org.bukkit.boss.BarColor color, org.bukkit.boss.BarStyle style, org.bukkit.boss.BarFlag... flags) {
        return track(new McsBossBar(this, null, title, color, style, flags));
    }

    @Override
    public org.bukkit.boss.KeyedBossBar createBossBar(org.bukkit.NamespacedKey key, String title, org.bukkit.boss.BarColor color, org.bukkit.boss.BarStyle style, org.bukkit.boss.BarFlag... flags) {
        if (key == null) throw new IllegalArgumentException("A bossbar key must not be null");
        McsBossBar bar = track(new McsBossBar(this, key, title, color, style, flags));
        if (keyedBars.putIfAbsent(key, bar) != null) throw new IllegalArgumentException("A bossbar with the key " + key + " already exists");
        return bar;
    }

    @Override public java.util.Iterator<org.bukkit.boss.KeyedBossBar> getBossBars() { return List.<org.bukkit.boss.KeyedBossBar>copyOf(keyedBars.values()).iterator(); }

    @Override
    public org.bukkit.boss.KeyedBossBar getBossBar(org.bukkit.NamespacedKey key) {
        return key == null ? null : keyedBars.get(key);
    }

    @Override
    public boolean removeBossBar(org.bukkit.NamespacedKey key) {
        McsBossBar bar = key == null ? null : keyedBars.remove(key);
        if (bar == null) return false;
        bar.removeAll();
        return true;
    }

    private McsHelpMap helpMap;

    @Override
    public synchronized org.bukkit.help.HelpMap getHelpMap() {
        if (helpMap == null) helpMap = new McsHelpMap(commandMap);
        return helpMap;
    }

    @Override
    public List<Entity> selectEntities(CommandSender sender, String selector) {
        return Selectors.select(this, sender, selector);
    }

    // -- recipes -------------------------------------------------------------------------------

    private McsRecipes recipes;

    private synchronized McsRecipes recipes() {
        if (recipes == null) recipes = new McsRecipes(core);
        return recipes;
    }

    @Override public org.bukkit.inventory.Recipe getRecipe(org.bukkit.NamespacedKey key) { return recipes().get(java.util.Objects.requireNonNull(key, "key")); }
    @Override public List<org.bukkit.inventory.Recipe> getRecipesFor(org.bukkit.inventory.ItemStack result) { return recipes().forResult(java.util.Objects.requireNonNull(result, "result")); }
    @Override public java.util.Iterator<org.bukkit.inventory.Recipe> recipeIterator() { return recipes().iterator(); }

    @Override
    public org.bukkit.inventory.Recipe getCraftingRecipe(org.bukkit.inventory.ItemStack[] craftingMatrix, World world) {
        java.util.Objects.requireNonNull(craftingMatrix, "craftingMatrix");
        return recipes().match(craftingMatrix);
    }

    @Override public boolean addRecipe(org.bukkit.inventory.Recipe recipe) { return recipes().add(java.util.Objects.requireNonNull(recipe, "recipe")); }
    @Override public boolean removeRecipe(org.bukkit.NamespacedKey key) { return recipes().remove(java.util.Objects.requireNonNull(key, "key")); }
    @Override public void clearRecipes() { recipes().clear(); }
    @Override public void resetRecipes() { recipes().reset(); }

    private McsMaps maps;

    synchronized McsMaps maps() {
        if (maps == null) maps = new McsMaps(this);
        return maps;
    }

    @Override public org.bukkit.map.MapView createMap(World world) { return maps().create(java.util.Objects.requireNonNull(world, "world")); }
    @Override @SuppressWarnings("deprecation") public org.bukkit.map.MapView getMap(int id) { return maps().get(id); }

    @Override
    public org.bukkit.inventory.ItemStack createExplorerMap(World world, org.bukkit.Location location, org.bukkit.StructureType structureType) {
        return createExplorerMap(world, location, structureType, 100, true);
    }

    @Override
    public org.bukkit.inventory.ItemStack createExplorerMap(World world, org.bukkit.Location location, org.bukkit.StructureType structureType, int radius, boolean findUnexplored) {
        return McsExtras.explorerMap(this, world, location, structureType, radius, findUnexplored);
    }

    @Override
    public org.bukkit.loot.LootTable getLootTable(org.bukkit.NamespacedKey key) {
        return McsExtras.McsLootTable.of(this, java.util.Objects.requireNonNull(key, "key"));
    }

    private final McsExtras.McsServerLinks serverLinks = new McsExtras.McsServerLinks();

    @Override public org.bukkit.ServerLinks getServerLinks() { return serverLinks; }

    @Override public org.bukkit.entity.EntityFactory getEntityFactory() { return McsExtras.ENTITY_FACTORY; }

    @Override public org.bukkit.generator.ChunkGenerator.ChunkData createChunkData(World world) { return new McsExtras.McsChunkData(world); }

    @Override
    public org.bukkit.inventory.ItemCraftResult craftItemResult(org.bukkit.inventory.ItemStack[] craftingMatrix, World world) {
        java.util.Objects.requireNonNull(craftingMatrix, "craftingMatrix");
        return recipes().craft(craftingMatrix);
    }

    @Override
    public org.bukkit.inventory.ItemCraftResult craftItemResult(org.bukkit.inventory.ItemStack[] craftingMatrix, World world, Player player) {
        return craftItemResult(craftingMatrix, world);
    }

    @Override
    public org.bukkit.inventory.ItemStack craftItem(org.bukkit.inventory.ItemStack[] craftingMatrix, World world) {
        org.bukkit.inventory.Recipe r = getCraftingRecipe(craftingMatrix, world);
        return r == null ? new org.bukkit.inventory.ItemStack(Material.AIR) : r.getResult();
    }

    @Override
    public org.bukkit.inventory.ItemStack craftItem(org.bukkit.inventory.ItemStack[] craftingMatrix, World world, Player player) {
        return craftItem(craftingMatrix, world);
    }

    // -- tags ----------------------------------------------------------------------------------

    private final Map<String, org.bukkit.Tag<?>> tags = new ConcurrentHashMap<>();

    private static int tagRegistry(String registry) {
        return switch (registry) {
            case org.bukkit.Tag.REGISTRY_BLOCKS -> 0;
            case org.bukkit.Tag.REGISTRY_ITEMS -> 1;
            case org.bukkit.Tag.REGISTRY_FLUIDS -> 2;
            default -> -1;
        };
    }

    @SuppressWarnings("unchecked")
    private <T extends Keyed> org.bukkit.Tag<T> buildTag(int registry, org.bukkit.NamespacedKey key) {
        java.util.Set<Object> values = new LinkedHashSet<>();
        if (registry == 2) {
            // The only fluid tags: water and lava with their flowing variants.
            String k = key.getKey();
            if (!org.bukkit.NamespacedKey.MINECRAFT.equals(key.getNamespace()) || !(k.equals("water") || k.equals("lava"))) return null;
            for (String n : List.of(k, "flowing_" + k)) {
                values.add(Registry.FLUID.get(org.bukkit.NamespacedKey.minecraft(n)));
            }
            return new McsTag<>(key, (java.util.Set<T>) (java.util.Set<?>) values);
        }
        String[] members = core.tagMembers(registry, key.toString());
        if (members == null) return null;
        java.util.Set<Material> materials = java.util.EnumSet.noneOf(Material.class);
        for (String name : members) {
            Material m = BlockIds.materialOf(name.startsWith("minecraft:") ? name.substring(10) : name);
            if (m != null) materials.add(m);
        }
        return new McsTag<>(key, (java.util.Set<T>) (java.util.Set<?>) materials);
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T extends Keyed> org.bukkit.Tag<T> getTag(String registry, org.bukkit.NamespacedKey tag, Class<T> clazz) {
        java.util.Objects.requireNonNull(registry, "registry");
        java.util.Objects.requireNonNull(tag, "tag");
        int r = tagRegistry(registry);
        if (r < 0) return null;
        if (r < 2 && clazz != Material.class) throw new IllegalArgumentException("Block and item tags hold Materials, not " + clazz);
        return (org.bukkit.Tag<T>) tags.computeIfAbsent(registry + "/" + tag, k -> buildTag(r, tag));
    }

    @Override
    public <T extends Keyed> Iterable<org.bukkit.Tag<T>> getTags(String registry, Class<T> clazz) {
        int r = tagRegistry(java.util.Objects.requireNonNull(registry, "registry"));
        List<org.bukkit.Tag<T>> out = new ArrayList<>();
        if (r < 0) return out;
        if (r == 2) {
            for (String n : List.of("water", "lava")) {
                org.bukkit.Tag<T> t = getTag(registry, org.bukkit.NamespacedKey.minecraft(n), clazz);
                if (t != null) out.add(t);
            }
            return out;
        }
        for (String name : core.tagNames(r)) {
            org.bukkit.NamespacedKey key = org.bukkit.NamespacedKey.fromString(name);
            org.bukkit.Tag<T> t = key == null ? null : getTag(registry, key, clazz);
            if (t != null) out.add(t);
        }
        return out;
    }

    // -- statistics and entity state kept by the bridge ------------------------------------------

    private final McsStatistics statistics = new McsStatistics(this);
    private final Map<UUID, EntityLocal> entityLocals = new ConcurrentHashMap<>();

    McsStatistics statistics() {
        return statistics;
    }

    /** The bridge-side state of an entity (created on first use). */
    EntityLocal localOf(UUID entity) {
        return entityLocals.computeIfAbsent(entity, k -> new EntityLocal());
    }

    void forgetLocal(UUID entity) {
        entityLocals.remove(entity);
    }

    /** Drops the state of entities that no longer exist. Primary thread. */
    void pruneLocals() {
        if (entityLocals.isEmpty()) return;
        Set<UUID> alive = new java.util.HashSet<>();
        for (Dto.EntityInfo e : core.entities()) alive.add(e.uuid());
        entityLocals.keySet().removeIf(id -> !alive.contains(id));
    }
    @Override public String getUpdateFolder() { return "update"; }
    @Override public File getUpdateFolderFile() { return new File(pluginsDir, "update"); }
    @Override public File getWorldContainer() { return serverDir; }
    @Override public Warning.WarningState getWarningState() { return Warning.WarningState.DEFAULT; }
    @Override public boolean isHardcore() { return false; }
    @Override public boolean getHideOnlinePlayers() { return false; }
    @Override public boolean isLoggingIPs() { return false; }

    @Override
    public GameMode getDefaultGameMode() {
        return GameMode.getByValue(core.serverSettings().defaultGameMode());
    }

    @Override
    public void shutdown() {
        core.requestShutdown();
    }

    private McsTickManager tickManager;

    @Override
    public org.bukkit.ServerTickManager getServerTickManager() {
        if (tickManager == null) tickManager = new McsTickManager(this);
        return tickManager;
    }
}
