package dev.composter.bridge;

import java.io.File;
import java.io.PrintWriter;
import java.io.StringWriter;
import java.util.UUID;
import java.util.logging.Level;
import java.util.function.IntSupplier;

import org.bukkit.event.Event;
import org.bukkit.event.server.ServerLoadEvent;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.PluginLoadOrder;
import org.bukkit.plugin.java.JavaPluginLoader;

/**
 * Entry points called by the Rust side ({@code composter-bukkit}); this is the other half of the boundary
 * ({@link Natives} is the first). Every public method catches {@link Throwable}: nothing a plugin does may unwind
 * into Rust. The one exception is {@link HostPanic} (the Rust core panicked inside a native): it is always
 * rethrown, never logged-and-continued, and the Rust side re-raises the panic itself after the call.
 *
 * <h2>Event protocol</h2>
 * One static method per variant of {@code composter_core::extension::Event}. Inputs are scalar parameters; outcomes are
 * the return value (flag bits) plus, where a field can be changed, an in/out array parameter that the method
 * overwrites. Flag bits of the {@code int} return value: {@link #CANCELLED} = 1 (the event's {@code cancelled}),
 * {@link #HANDLED} = 2 ({@code Command.handled}), {@link #FLAG} = 4 (an event-specific boolean outcome, named
 * per method). All methods return -1 when an exception was thrown and logged (the event then proceeds unchanged,
 * in/out arrays untouched). {@code uuid} is the canonical lower-case hyphenated string. Strings that are
 * {@code Option<String>} in the contract are {@code null} for None (in and out). Stacks are packed
 * ({@code int[] ints, String[] strs}, see {@link Codec}) and are input only: changes a plugin makes to a stack
 * are not reported back (the contract has no such field). Enum ids: game mode 0 survival, 1 creative, 2 adventure,
 * 3 spectator; face 0 Down, 1 Up, 2 North, 3 South, 4 West, 5 East (-1 none); hand 0 main, 1 off.
 *
 * <p>Lifecycle: {@link #boot} once ({@code Extension::on_start}), {@link #tick} per tick ({@code on_tick}),
 * {@link #shutdown} ({@code on_shutdown}). Events a plugin's own {@code CoreApi} calls would cause are not fired
 * (the contract: changes through {@code CoreApi} fire no events).
 */
public final class Bridge {
    public static final int CANCELLED = Events.CANCELLED;
    public static final int HANDLED = Events.HANDLED;
    public static final int FLAG = Events.FLAG;

    /** How long the JVM shutdown hook waits for the host to stop the server. */
    private static final long EXIT_WAIT_MS = Long.getLong("mcs.exit.wait.ms", 15_000L);

    /** While a block event fires: {x, y, z, state} of the block the event is about (as the core states it), else null. */
    static volatile int[] eventBlock;
    static volatile boolean shuttingDown;

    private static McsServer server;

    private Bridge() {}

    static McsServer server() {
        McsServer s = server;
        if (s == null) throw new IllegalStateException("the bridge is not booted");
        return s;
    }

    // ================================================================== lifecycle

    /**
     * Boots the bridge on the calling (primary) thread and enables all plugins. The server directory (where
     * {@code banned-players.json}, {@code whitelist.json}, ... live) is the process working directory.
     *
     * @return null on success, otherwise a description of what went wrong
     */
    public static String boot(String pluginsPath) {
        return boot(pluginsPath, ".");
    }

    /** As {@link #boot(String)} with an explicit server directory. */
    public static String boot(String pluginsPath, String serverDirPath) {
        try {
            LogRelay.install();
            Runtime.getRuntime().addShutdownHook(new Thread(Bridge::runExitHook, "composter-exit-hook"));
            return boot(new JniBackend(), new File(pluginsPath), new File(serverDirPath).getAbsoluteFile());
        } catch (HostPanic p) {
            throw p;
        } catch (Throwable t) {
            return "bridge boot failed: " + trace(t);
        }
    }

    /** Boot over any backend (tests). Same result convention as {@link #boot(String)}. */
    static String boot(CoreBackend backend, File pluginsDir, File serverDir) {
        try {
            File dir = pluginsDir.getAbsoluteFile();
            if (!dir.isDirectory() && !dir.mkdirs()) {
                return "cannot create plugins directory " + dir;
            }
            shuttingDown = false;
            org.bukkit.configuration.serialization.ConfigurationSerialization.registerClass(McsItemMeta.class);
            server = new McsServer(Thread.currentThread(), dir, serverDir, backend);
            var pm = server.getPluginManager();
            pm.registerInterface(JavaPluginLoader.class);
            server.commandMap().registerServerAliases();
            pm.loadPlugins(dir);
            enable(PluginLoadOrder.STARTUP);
            enable(PluginLoadOrder.POSTWORLD);
            server.refreshOnline();
            callEvent(new ServerLoadEvent(ServerLoadEvent.LoadType.STARTUP));
            server.syncCommands();
            server.getLogger().info("Bridge ready: " + pm.getPlugins().length + " plugin(s) loaded");
            return null;
        } catch (HostPanic p) {
            throw p;
        } catch (Throwable t) {
            return "bridge boot failed: " + trace(t);
        }
    }

    private static void enable(PluginLoadOrder order) {
        for (Plugin plugin : server.getPluginManager().getPlugins()) {
            if (plugin.isEnabled() || plugin.getDescription().getLoad() != order) continue;
            try {
                server.getPluginManager().enablePlugin(plugin);
            } catch (HostPanic p) {
                throw p;
            } catch (Throwable t) {
                server.getLogger().log(Level.SEVERE, "Could not enable " + plugin.getDescription().getFullName(), t);
            }
        }
    }

    /**
     * One server tick ({@code Extension::on_tick}): delivers messages queued off-thread, runs due sync tasks, then
     * sends changed sidebars and a changed command list to the core.
     */
    public static int tick() {
        try {
            server.flushDeferred();
            server.refreshOnline();
            server.mcsScheduler().tick();
            server.scoreboardManager().flush();
            server.maps().tick();
            if (server.core().currentTick() % 200 == 0) server.pruneLocals();
            // Command#setPermission has no change callback.
            server.syncCommands(server.core().currentTick() % 20 == 0);
            // Which of the hot events (Extension::interest) a plugin listens to now.
            return BlockEvents.interest();
        } catch (HostPanic p) {
            throw p;
        } catch (Throwable t) {
            log("Error while ticking the scheduler", t);
        }
        return -1;
    }

    /** {@code Extension::on_shutdown}: disables plugins and stops the scheduler. */
    public static void shutdown() {
        shuttingDown = true;
        HostPanic panic = null;
        try {
            server.flushDeferred();
            server.getPluginManager().disablePlugins();
        } catch (HostPanic p) {
            panic = p;
        } catch (Throwable t) {
            log("Error while disabling plugins", t);
        }
        try {
            server.savePdc();
        } catch (Throwable t) {
            log("Error while saving persistent data", t);
        }
        try {
            server.mcsScheduler().shutdown();
        } catch (Throwable t) {
            log("Error while stopping the scheduler", t);
        }
        if (panic != null) throw panic;
    }

    /**
     * Body of the JVM shutdown hook, which runs when the JVM starts exiting ({@code System.exit}
     * by a plugin; a normal host shutdown never exits the JVM). Asks the host to stop the server
     * and waits for it, at most {@code mcs.exit.wait.ms} (15 s by default). Public so tests can
     * run it without exiting the JVM. Does nothing once the host is shutting down by itself.
     *
     * <p>Limit: if the exiting thread is the tick thread, it is stuck inside the JVM and cannot
     * save, so this only times out.
     */
    public static void runExitHook() {
        if (shuttingDown) return;
        Thread waiter = new Thread(Natives::jvmExiting, "composter-exit-wait");
        waiter.setDaemon(true);
        waiter.start();
        try {
            waiter.join(EXIT_WAIT_MS);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    static void callEvent(Event event) {
        server.getPluginManager().callEvent(event);
    }

    private static void log(String message, Throwable t) {
        try {
            if (server != null) {
                server.getLogger().log(Level.SEVERE, message, t);
                return;
            }
        } catch (Throwable ignored) {
            // fall through
        }
        System.err.println(message + ": " + trace(t));
    }

    private static String trace(Throwable t) {
        StringWriter sw = new StringWriter();
        t.printStackTrace(new PrintWriter(sw));
        return sw.toString();
    }

    /** Runs one event handler; logs and answers -1 when it throws (never swallowing {@link HostPanic}). */
    private static int run(String name, IntSupplier body) {
        try {
            return body.getAsInt();
        } catch (HostPanic p) {
            throw p;
        } catch (Throwable t) {
            log("Error while dispatching " + name + " event", t);
            return -1;
        }
    }

    // ================================================================== events

    /**
     * {@code Event::PlayerLogin}. {@code io[0]} in: {@code refuse} (null normally); out: null to accept, otherwise
     * the refusal text. {@code edition}: 0 Java, 1 Bedrock. Return 0. Bans and the whitelist are enforced here
     * (they pre-set the event result before plugins run).
     */
    public static int onPlayerLogin(String uuid, String name, int edition, String[] io) {
        return run("PlayerLogin", () -> Events.login(uuid, name, io));
    }

    /** {@code Event::PlayerJoin}. {@code io[0]}: join message in/out (null suppresses). Return 0. */
    public static int onPlayerJoin(String uuid, String[] io) {
        return run("PlayerJoin", () -> Events.join(uuid, io));
    }

    /** {@code Event::PlayerQuit}. {@code io[0]}: quit message in/out (null suppresses). Return 0. */
    public static int onPlayerQuit(String uuid, String[] io) {
        return run("PlayerQuit", () -> Events.quit(uuid, io));
    }

    /**
     * {@code Event::PlayerChat}. {@code io[0]}: message in, the plugins' final message out. The bridge delivers the
     * chat line itself (format and recipients of the Bukkit event) and always returns {@link #CANCELLED} so the core
     * does not broadcast again; after an exception the return is -1 and the core's own broadcast happens.
     */
    public static int onPlayerChat(String uuid, String[] io) {
        return run("PlayerChat", () -> Events.chat(uuid, io));
    }

    /**
     * {@code Event::PlayerMove}. {@code d[0..4]} = from {x, y, z, yaw, pitch} (input only), {@code d[5..9]} = to
     * (in/out). Return {@link #CANCELLED} or 0.
     */
    public static int onPlayerMove(String uuid, double[] d) {
        return run("PlayerMove", () -> Events.move(uuid, d));
    }

    /** {@code Event::PlayerToggleSneak}. Return 0 (the contract event cannot be cancelled). */
    public static int onPlayerToggleSneak(String uuid, boolean sneaking) {
        return run("PlayerToggleSneak", () -> Events.toggleSneak(uuid, sneaking));
    }

    /** {@code Event::PlayerToggleSprint}. Return 0. */
    public static int onPlayerToggleSprint(String uuid, boolean sprinting) {
        return run("PlayerToggleSprint", () -> Events.toggleSprint(uuid, sprinting));
    }

    /**
     * {@code Event::PlayerInteract}. {@code action}: 0 LeftClickBlock, 1 RightClickBlock, 2 LeftClickAir,
     * 3 RightClickAir. {@code hasPos} false: {@code x, y, z} are ignored (pass 0). Return {@link #CANCELLED} when a
     * plugin denied the interaction: for block clicks if the Bukkit event's {@code useInteractedBlock} or
     * {@code useItemInHand} is DENY, for air clicks if {@code useItemInHand} is DENY.
     */
    public static int onPlayerInteract(String uuid, int action, int hand, boolean hasPos, int x, int y, int z, int face) {
        return run("PlayerInteract", () -> Events.interact(uuid, action, hand, hasPos, x, y, z, face));
    }

    /**
     * {@code Event::BlockBreak}: {@code state} is the block state id at the position, {@code dropItems} the
     * incoming {@code drop_items}. Return {@link #CANCELLED} and the {@link #FLAG} bit = outcome of
     * {@code drop_items} (set means true; it is also set when nothing changed it).
     */
    public static int onBlockBreak(String uuid, int x, int y, int z, int state, boolean dropItems) {
        return onBlockBreak(uuid, x, y, z, state, dropItems, new int[1]);
    }

    /** As above; {@code io[0]} is the experience the block pays (in: what the core rolled, out: what a plugin left). */
    public static int onBlockBreak(String uuid, int x, int y, int z, int state, boolean dropItems, int[] io) {
        return run("BlockBreak", () -> Events.blockBreak(uuid, x, y, z, state, dropItems, io));
    }

    /**
     * {@code Event::BlockPlace}: {@code state} = the state about to be placed, {@code replaced} = what it replaces.
     * {@code io[0]} out: the resulting state id (a plugin changes it through {@code Block#setType/setBlockData} on
     * the placed block while the event fires; it equals {@code state} when nothing changed it). Return
     * {@link #CANCELLED} (also when {@code BlockPlaceEvent#canBuild()} is false).
     */
    public static int onBlockPlace(String uuid, int x, int y, int z, int state, int replaced, int hand, int[] io) {
        return run("BlockPlace", () -> Events.blockPlace(uuid, x, y, z, state, replaced, hand, io));
    }

    /**
     * {@code Event::Command}. {@code uuid == null}: the console. {@code line} is without the leading slash.
     * Return {@link #HANDLED} when a plugin command ran or an event consumed the line.
     */
    public static int onCommand(String uuid, String line) {
        return run("Command", () -> Events.command(uuid, line));
    }

    /** The command map checks the sender's current permission before calling the plugin's completer. */
    public static String[] onCommandSuggestions(String uuid, String line) {
        try {
            var completions = server.commandMap().tabComplete(server.playerFor(UUID.fromString(uuid)), line);
            if (completions == null) return new String[0];
            return completions.stream().filter(java.util.Objects::nonNull).limit(100).toArray(String[]::new);
        } catch (HostPanic p) {
            throw p;
        } catch (Throwable t) {
            log("Error completing command", t);
            return new String[0];
        }
    }

    /**
     * {@code ConnectionHooks::async_pre_login}, on a connection thread (never the primary thread): fires
     * {@code AsyncPlayerPreLoginEvent}. {@code address} is the client's IP text (null: unknown), {@code io[0]} out:
     * the kick message. Returns the result: 0 allowed, 1 kick full, 2 kick banned, 3 kick whitelist, 4 kick other;
     * -1 after an error (the login goes on).
     */
    public static int onAsyncPreLogin(String uuid, String name, String address, String[] io) {
        return run("AsyncPlayerPreLogin", () -> ConnectionEvents.asyncPreLogin(uuid, name, address, io));
    }

    public static boolean hasStructureGenerationListeners() {
        return StructureEvents.listensForGeneration();
    }

    /** Each row of io contains x, y, z, previous state, proposed state. Only column five is writable. */
    public static int onStructureGenerate(int dimension, String name, int cx, int cz, int[] bounds,
                                          boolean command, int[] io, String[] entities, int[] rejected,
                                          int minY, int[] terrain) {
        return onStructureGenerate(dimension, name, cx, cz, bounds, command, io, entities, rejected,
                minY, terrain, new String[2]);
    }

    public static int onStructureGenerate(int dimension, String name, int cx, int cz, int[] bounds,
                                           boolean command, int[] io, String[] entities, int[] rejected,
                                           int minY, int[] terrain, String[] tiles) {
        return onStructureGenerate(dimension, name, cx, cz, bounds, command, io, entities, rejected,
                minY, terrain, tiles, null, null);
    }

    public static int onStructureGenerate(int dimension, String name, int cx, int cz, int[] bounds,
                                           boolean command, int[] io, String[] entities, int[] rejected,
                                           int minY, int[] terrain, String[] tiles, int[] biomes, String[] biomeNames) {
        return run("AsyncStructureGenerate", () -> StructureEvents.structureGenerate(
                dimension, name, cx, cz, bounds, command, io, entities, rejected, minY, terrain, tiles,
                biomes, biomeNames));
    }

    /** Zero permits the start; cancellation suppresses every chunk of the same structure. */
    public static int onStructureSpawn(int dimension, String name, int cx, int cz, int[] bounds) {
        return run("AsyncStructureSpawn", () -> StructureEvents.structureSpawn(dimension, name, cx, cz, bounds));
    }

    /**
     * {@code Event::PlayerPreLogin}: the legacy {@code PlayerPreLoginEvent}, fired only when a plugin listens for it.
     * {@code result} (codes as {@link #onAsyncPreLogin}) and {@code io[0]} (the message) carry the async verdict in and the
     * final verdict out. Returns the final result, -1 after an error.
     */
    public static int onPlayerPreLogin(String uuid, String name, String address, int result, String[] io) {
        return run("PlayerPreLogin", () -> ConnectionEvents.playerPreLogin(uuid, name, address, result, io));
    }

    /**
     * {@code ConnectionHooks::server_list_ping}, on a connection thread: fires {@code ServerListPingEvent}.
     * {@code nums}: {max players, online players} in/out; {@code io[0]}: the motd in/out; {@code out[0]} receives a
     * {@code String[]} of {uuid, name} pairs of the players that stay in the sample. Returns 0, -1 after an error.
     */
    public static int onServerListPing(String hostname, String address, int[] nums, String[] io, Object[] out) {
        return run("ServerListPing", () -> ConnectionEvents.serverListPing(hostname, address, nums, io, out));
    }

    /**
     * {@code Event::PlayerCommandSend}: {@code names} are the commands the player sees; {@code out[0]} receives the
     * {@code String[]} left after the plugins. Returns 0, -1 after an error.
     */
    public static int onCommandSend(String uuid, String[] names, Object[] out) {
        return run("PlayerCommandSend", () -> ConnectionEvents.commandSend(uuid, names, out));
    }

    /**
     * {@code Event::TabComplete}: {@code buffer} as typed, {@code completions} the core's; {@code out[0]} receives the
     * {@code String[]} the plugins left. Returns {@link #CANCELLED} when a plugin cancelled it, -1 after an error.
     */
    public static int onTabComplete(String uuid, String buffer, String[] completions, Object[] out) {
        return run("TabComplete", () -> ConnectionEvents.tabComplete(uuid, buffer, completions, out));
    }

    /** {@code Event::ItemDespawn}: the item entity is still in the core. Return {@link #CANCELLED} or 0. */
    public static int onItemDespawn(int entityId) {
        return run("ItemDespawn", () -> Events.itemDespawn(entityId));
    }

    /** {@code Event::ItemSpawn}: packed stack + position. Return {@link #CANCELLED} or 0. */
    public static int onItemSpawn(int[] ints, String[] strs, double x, double y, double z) {
        return run("ItemSpawn", () -> Events.itemSpawn(ints, strs, x, y, z));
    }

    /** {@code Event::PlayerDropItem}: packed stack. Return {@link #CANCELLED} or 0. */
    public static int onPlayerDropItem(String uuid, int[] ints, String[] strs) {
        return run("PlayerDropItem", () -> Events.dropItem(uuid, ints, strs));
    }

    /**
     * {@code Event::PlayerPickupItem}: {@code entityId} of the item entity, packed stack = the part about to be
     * picked up. Fires {@code EntityPickupItemEvent} then (when not cancelled) {@code PlayerPickupItemEvent}.
     * Return {@link #CANCELLED} or 0.
     */
    public static int onPlayerPickupItem(String uuid, int entityId, int[] ints, String[] strs) {
        return run("PlayerPickupItem", () -> Events.pickupItem(uuid, entityId, ints, strs));
    }

    /**
     * {@code Event::PlayerDamage}. {@code cause}: 0 Fall, 1 Void, 2 Starvation, 3 Attack (then {@code attacker} is
     * the attacker's uuid), 4 Kill, 5 Custom; {@code attacker} is null otherwise. {@code io[0]}: amount in/out (the
     * event's final damage). Return {@link #CANCELLED} or 0.
     */
    public static int onPlayerDamage(String uuid, int cause, String attacker, double[] io) {
        return run("PlayerDamage", () -> Events.damage(uuid, cause, attacker, io));
    }

    /**
     * {@code Event::PlayerDeath}. {@code io[0]}: death message in/out (null suppresses). {@code keepInventory}: incoming
     * flag; the outcome is the {@link #FLAG} bit of the return value. (Changes to the event's drop list are ignored.)
     */
    public static int onPlayerDeath(String uuid, boolean keepInventory, String[] io) {
        return run("PlayerDeath", () -> Events.death(uuid, keepInventory, io));
    }

    /**
     * {@code Event::PlayerRespawn}. {@code meta}: {dimension (in/out), bed spawn, anchor spawn}; {@code io[0..2]}:
     * respawn position {x, y, z} in/out. Return 0.
     */
    public static int onPlayerRespawn(String uuid, int[] meta, double[] io) {
        return run("PlayerRespawn", () -> Events.respawn(uuid, meta, io));
    }

    /** {@code Event::PlayerBedEnter}: the bed head's block position. Return {@link #CANCELLED} or 0. */
    public static int onPlayerBedEnter(String uuid, int[] bed) {
        return run("PlayerBedEnter", () -> Events.bedEnter(uuid, bed));
    }

    /** {@code Event::PlayerBedLeave}. Return 0. */
    public static int onPlayerBedLeave(String uuid, int[] bed) {
        return run("PlayerBedLeave", () -> Events.bedLeave(uuid, bed));
    }

    /**
     * {@code Event::PlayerSpawnChange}. {@code cause}: 0 bed, 1 respawn anchor, 2 command, 3 plugin; {@code io}:
     * {present, dimension, x, y, z} in/out. Return {@link #CANCELLED} or 0.
     */
    public static int onPlayerSpawnChange(String uuid, int cause, int[] io) {
        return run("PlayerSpawnChange", () -> Events.spawnChange(uuid, cause, io));
    }

    /**
     * {@code Event::PlayerPortal}. {@code dims}: {from, to} dimension indexes; {@code io}: {from x, y, z, to x, y, z}
     * (the destination is in/out). Return {@link #CANCELLED} or 0.
     */
    public static int onPlayerPortal(String uuid, int[] dims, double[] io) {
        return run("PlayerPortal", () -> Events.portal(uuid, dims, io));
    }

    /** {@code Event::PlayerChangedWorld}: the dimension index the player came from. Return 0. */
    public static int onPlayerChangedWorld(String uuid, int fromDimension) {
        return run("PlayerChangedWorld", () -> Events.changedWorld(uuid, fromDimension));
    }

    /** {@code Event::FoodLevelChange}. {@code io[0]}: new food level in/out (clamped to 0..20). Return {@link #CANCELLED} or 0. */
    public static int onFoodLevelChange(String uuid, int[] io) {
        return run("FoodLevelChange", () -> Events.foodLevel(uuid, io));
    }

    /** {@code Event::PlayerExpChange}. {@code io[0]}: the amount in/out. Return 0. */
    public static int onPlayerExpChange(String uuid, int[] io) {
        return run("PlayerExpChange", () -> Events.expChange(uuid, io));
    }

    /** {@code Event::PlayerLevelChange}. Return 0. */
    public static int onPlayerLevelChange(String uuid, int oldLevel, int newLevel) {
        return run("PlayerLevelChange", () -> Events.levelChange(uuid, oldLevel, newLevel));
    }

    /** {@code Event::PlayerItemConsume}: packed stack. Return {@link #CANCELLED} or 0. */
    public static int onPlayerItemConsume(String uuid, int[] ints, String[] strs) {
        return run("PlayerItemConsume", () -> Events.consume(uuid, ints, strs));
    }

    /** {@code Event::PlayerHeldSlot}. Return {@link #CANCELLED} or 0. */
    public static int onPlayerHeldSlot(String uuid, int from, int to) {
        return run("PlayerHeldSlot", () -> Events.heldSlot(uuid, from, to));
    }

    /** {@code Event::PlayerGameMode}. Return {@link #CANCELLED} or 0. */
    public static int onPlayerGameMode(String uuid, int gameMode) {
        return run("PlayerGameMode", () -> Events.gameMode(uuid, gameMode));
    }

    /**
     * {@code Event::InventoryAction}. {@code op} encodes {@code InventoryOp}; a slot is two ints
     * {@code (kind, index)} as in {@link Natives}:
     * <pre>
     * Move        [0, fromKind, fromIdx, toKind, toIdx, count]
     * Swap        [1, aKind, aIdx, bKind, bIdx]
     * Drop        [2, kind, idx, count]
     * Craft       [3, times, hasTo(0/1), toKind, toIdx]     (packed stack = the recipe result)
     * CreativeSet [4, kind, idx, hasItem(0/1)]              (packed stack = the item, absent = clear)
     * </pre>
     * The packed stack ({@code ints, strs}) is only used by Craft and CreativeSet (pass a single absent stack
     * otherwise). The mapping to Bukkit's click events is documented in README.md. Return {@link #CANCELLED}
     * when the event's result is DENY.
     */
    public static int onInventoryAction(String uuid, int[] op, int[] ints, String[] strs) {
        return run("InventoryAction", () -> Events.inventoryAction(uuid, op, ints, strs));
    }

    /**
     * {@code Event::ContainerOpen}. {@code kind}: 0 Generic (then {@code rows}), 1 CraftingTable ({@code rows} 0).
     * {@code x, y, z}: the block that was used. Return {@link #CANCELLED} or 0.
     */
    public static int onContainerOpen(String uuid, int kind, int rows, int x, int y, int z) {
        return onContainerOpen(uuid, kind, rows, x, y, z, -1);
    }

    /**
     * {@link #onContainerOpen(String, int, int, int, int, int)} for the inventory of an entity: {@code entity} is the entity id
     * of the chest boat or container minecart (the holder of the inventory), -1 for a block.
     */
    public static int onContainerOpen(String uuid, int kind, int rows, int x, int y, int z, int entity) {
        return run("ContainerOpen", () -> Events.containerOpen(uuid, kind, rows, x, y, z, entity));
    }

    /** {@code Event::ContainerClose}: {@code hasContainer} false = no generic container ({@code container} ignored). Return 0. */
    public static int onContainerClose(String uuid, boolean hasContainer, long container) {
        return run("ContainerClose", () -> Events.containerClose(uuid, hasContainer, container));
    }

    /**
     * The events that carry plain numbers ({@code explosion}, {@code weather}, {@code thunder}, {@code lightning},
     * {@code burn}, {@code ignite}, {@code fromto}, {@code effect}); the layout of {@code strs} and {@code nums}
     * per kind is documented at {@link Events#generic}. {@code nums} is in/out. Return {@link #CANCELLED} /
     * {@link #FLAG} bits (-1 when the event is unknown).
     */
    public static int onEvent(String kind, String[] strs, double[] nums) {
        return run("Event:" + kind, () -> Events.generic(kind, strs, nums));
    }

    /**
     * Events with strings, numbers and one stack: {@code strs} and {@code nums} are in/out, the stack comes in as
     * {@code ints}/{@code stackStrs}, a replacement stack goes out through {@code output}. Layouts at
     * {@link RichEvents#rich}. Returns {@link #CANCELLED} bits, -1 for an unknown kind.
     */
    public static int onRich(String kind, String[] strs, double[] nums, int[] ints, String[] stackStrs, Object[] output) {
        return run("Rich:" + kind, () -> RichEvents.rich(kind, strs, nums, ints, stackStrs, output));
    }

    public static int onPrepareAnvil(String uuid, String rename, int[] costs, int[] ints, String[] strs, Object[] output) {
        return run("PrepareAnvil", () -> Events.prepareAnvil(uuid, rename, costs, ints, strs, output));
    }

    // ================================================================== test support

    /** Tears the booted server down so another can boot in the same JVM (tests only). */
    static void resetForTest() {
        try {
            if (server != null) server.mcsScheduler().shutdown();
        } catch (Throwable ignored) {
            // best effort
        }
        server = null;
        eventBlock = null;
        try {
            java.lang.reflect.Field f = org.bukkit.Bukkit.class.getDeclaredField("server");
            f.setAccessible(true);
            f.set(null, null);
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(e);
        }
    }

    @SuppressWarnings("unused")
    private static UUID unused() {
        return null;
    }
}
