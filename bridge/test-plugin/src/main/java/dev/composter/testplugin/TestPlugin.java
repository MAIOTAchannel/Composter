package dev.composter.testplugin;

import java.util.List;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

import org.bukkit.Bukkit;
import org.bukkit.Difficulty;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.World;
import org.bukkit.command.Command;
import org.bukkit.command.CommandSender;
import org.bukkit.command.ConsoleCommandSender;
import org.bukkit.entity.Player;
import org.bukkit.inventory.ItemStack;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockPlaceEvent;
import org.bukkit.event.player.AsyncPlayerChatEvent;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerMoveEvent;
import org.bukkit.event.player.PlayerQuitEvent;
import org.bukkit.event.server.ServerLoadEvent;
import org.bukkit.event.world.SpawnChangeEvent;
import org.bukkit.plugin.java.JavaPlugin;
import org.bukkit.scheduler.BukkitTask;

/** Test plugin: only uses the public Bukkit API. */
public final class TestPlugin extends JavaPlugin implements Listener {
    private final AtomicInteger repeatingRuns = new AtomicInteger();
    private final AtomicInteger zeroPeriodRuns = new AtomicInteger();
    private final AtomicInteger negativePeriodRuns = new AtomicInteger();
    private volatile BukkitTask zeroPeriodTask;
    private volatile CountDownLatch starveRelease = new CountDownLatch(1);
    private int serverLoadEvents;
    private BlockEventsProbe blockEvents;
    private VehicleProbe vehicleProbe;
    private WorldClientProbe worldClient;
    private ServerMiscProbe serverMisc;
    private BlockMiscProbe blockMisc;
    private TrialVaultProbe trialVault;
    private int placeEvents;
    private Location previousSpawn;
    private ApiFamilies families;
    private CompatHarnessProbe compatHarness;
    private final ConnectionProbe connectionProbe = new ConnectionProbe(this);

    /** InventoryDragEvent: gold is vetoed, copper changes the cursor, everything else is only logged. */
    @EventHandler
    public void onInventoryDrag(org.bukkit.event.inventory.InventoryDragEvent event) {
        var old = event.getOldCursor();
        getLogger().info("DRAG " + event.getType() + " slots=" + new java.util.TreeSet<>(event.getRawSlots()) + " old=" + old.getAmount()
                + " cursor=" + (event.getCursor() == null ? 0 : event.getCursor().getAmount()));
        if (old.getType() == Material.GOLD_INGOT) event.setResult(org.bukkit.event.Event.Result.DENY);
        if (old.getType() == Material.COPPER_INGOT) event.setCursor(new ItemStack(Material.EMERALD, 3));
    }

    @EventHandler
    public void onPrepareAnvil(org.bukkit.event.inventory.PrepareAnvilEvent event) {
        if ("JNI-negative".equals(event.getView().getRenameText())) event.getView().setRepairCost(-1);
        if ("JNI-test".equals(event.getView().getRenameText())) {
            event.setResult(event.getInventory().getItem(0));
            event.getView().setRepairCost(9);
            event.getView().setRepairItemCountCost(2);
            event.getView().setMaximumRepairCost(50);
        }
    }

    @EventHandler
    public void onPrepareEnchant(org.bukkit.event.enchantment.PrepareItemEnchantEvent event) {
        if (event.getEnchantBlock().getX() == 4 && event.getOffers()[0] != null) {
            if (event.getEnchanter().getOpenInventory() != event.getView()) throw new IllegalStateException("Wrong enchanting view");
            event.getOffers()[0].setCost(23);
            event.getOffers()[0].setEnchantmentLevel(3);
            event.setCancelled(false);
        }
    }

    @EventHandler
    public void onEnchant(org.bukkit.event.enchantment.EnchantItemEvent event) {
        if (event.getEnchantBlock().getX() == 6) {
            var anvil = (org.bukkit.inventory.view.AnvilView) event.getEnchanter().getOpenInventory();
            if (!"Live".equals(anvil.getRenameText())) throw new IllegalStateException("Wrong anvil name");
            anvil.setMaximumRepairCost(60);
            anvil.setRepairCost(11);
            anvil.setRepairItemCountCost(3);
        }
        if (event.getEnchantBlock().getX() == 4) {
            var view = (org.bukkit.inventory.view.EnchantmentView) event.getEnchanter().getOpenInventory();
            if (view.getEnchantmentSeed() != 123) throw new IllegalStateException("Wrong enchantment seed");
            var offers = view.getOffers();
            offers[0].setCost(19);
            view.setOffers(offers);
            event.setExpLevelCost(37);
            event.getEnchantsToAdd().replaceAll((enchant, level) -> 2);
        }
    }

    @EventHandler
    public void onSpawnChange(SpawnChangeEvent event) {
        previousSpawn = event.getPreviousLocation();
    }

    @Override
    public void onEnable() {
        saveDefaultConfig();
        getLogger().info("TestPlugin enabled; greeting=" + getConfig().getString("greeting"));
        getServer().getPluginManager().registerEvents(this, this);
        families = new ApiFamilies(this);
        getServer().getPluginManager().registerEvents(families, this);
        compatHarness = new CompatHarnessProbe(this);
        getServer().getPluginManager().registerEvents(compatHarness, this);
        getServer().getPluginManager().registerEvents(connectionProbe, this);
        getCommand("adminhello").setTabCompleter((sender, command, alias, args) -> List.of("admin-result"));

        // Sync repeating task: every 2 ticks, starting after 2.
        getServer().getScheduler().runTaskTimer(this, () -> {
            int n = repeatingRuns.incrementAndGet();
            getServer().broadcastMessage("[test] repeat " + n);
        }, 2L, 2L);

        // Async task: the core must not be reachable from here.
        getServer().getScheduler().runTaskAsynchronously(this, () -> {
            String thread = Bukkit.isPrimaryThread() ? "primary" : "worker";
            try {
                // A world read needs the core: refused off the primary thread.
                Bukkit.getWorlds().get(0).getBlockAt(0, 0, 0).getType();
                getLogger().info("ASYNC core access unexpectedly worked on " + thread);
            } catch (IllegalStateException e) {
                getLogger().info("ASYNC core access refused on " + thread + ": IllegalStateException");
            } catch (Throwable t) {
                getLogger().info("ASYNC core access failed with " + t);
            }
        });
    }

    @Override
    public void onDisable() {
        if (compatHarness != null) compatHarness.onDisable();
        getLogger().info("TestPlugin disabled");
    }

    @EventHandler
    public void onServerLoad(ServerLoadEvent event) {
        serverLoadEvents++;
        getLogger().info("ServerLoadEvent " + event.getType());
    }

    @EventHandler
    public void onJoin(PlayerJoinEvent event) {
        event.setJoinMessage("§e" + event.getPlayer().getName() + " joined (test)");
    }

    @EventHandler
    public void onQuit(PlayerQuitEvent event) {
        event.setQuitMessage(event.getPlayer().getName() + " left (test)");
    }

    @EventHandler
    public void onChat(AsyncPlayerChatEvent event) {
        String message = event.getMessage();
        if (message.equals("explode")) {
            throw new IllegalStateException("boom: handler failure requested by chat message");
        }
        if (message.equals("panic-event")) {
            panicProbe(event.getPlayer(), "event");
            return;
        }
        if (message.equals("panic-task")) {
            Player player = event.getPlayer();
            getServer().getScheduler().runTask(this, () -> panicProbe(player, "task"));
            return;
        }
        if (message.equals("fmt")) {
            event.setFormat("[F] %1$s said: %2$s");
            return;
        }
        if (message.equals("hide")) {
            event.getRecipients().removeIf(p -> p.getName().equals("Bob"));
            return;
        }
        if (message.contains("blocked")) {
            event.setCancelled(true);
            return;
        }
        event.setMessage("[T] " + message);
    }

    /** The core panics when asked to kick with the reason "panic" (a mock in the host tests). */
    private void panicProbe(Player player, String where) {
        try {
            player.kickPlayer("panic");
            getLogger().info("PANIC " + where + ": kick returned");
        } catch (Throwable t) {
            // A plugin that swallows everything must not be able to hide a core panic.
            getLogger().info("PANIC swallowed in " + where + ": " + t.getClass().getSimpleName());
        }
        try {
            Bukkit.getWorlds().get(0).getBlockAt(0, 0, 0).getType();
            getLogger().info("PANIC " + where + ": follow-up call worked");
        } catch (Throwable t) {
            getLogger().info("PANIC " + where + ": follow-up refused with " + t.getClass().getSimpleName());
        }
    }

    @EventHandler
    public void onMove(PlayerMoveEvent event) {
        Location to = event.getTo();
        if (to == null) return;
        double forbiddenX = getConfig().getDouble("forbidden-x", 100);
        if (to.getX() > forbiddenX) {
            event.setCancelled(true);
        } else if (to.getZ() < -100) {
            World world = to.getWorld();
            event.setTo(new Location(world, 0.5, 65, 0.5, to.getYaw(), to.getPitch()));
        }
    }

    @EventHandler
    public void onBreak(BlockBreakEvent event) {
        if (event.getBlock().getType() == Material.BEDROCK) {
            event.setCancelled(true);
        }
    }

    @EventHandler
    public void onPlace(BlockPlaceEvent event) {
        placeEvents++;
        // The block already reports the new type while the event fires.
        if (event.getBlock().getType() == Material.TNT) {
            event.setCancelled(true);
        }
    }

    @Override
    public boolean onCommand(CommandSender sender, Command command, String label, String[] args) {
        switch (command.getName()) {
            case "hello" -> {
                sender.sendMessage(getConfig().getString("greeting") + " " + sender.getName());
                return true;
            }
            case "adminhello" -> {
                if (!(sender instanceof ConsoleCommandSender) || args.length != 1) return false;
                var player = getServer().getPlayerExact("Alice");
                if (player == null) return false;
                player.addAttachment(this, "mcstest.adminhello", Boolean.parseBoolean(args[0]));
                return true;
            }
            case "setstone" -> {
                if (!(sender instanceof Player player)) {
                    sender.sendMessage("players only");
                    return true;
                }
                if (args.length != 3) return false;
                int x = Integer.parseInt(args[0]);
                int y = Integer.parseInt(args[1]);
                int z = Integer.parseInt(args[2]);
                World world = player.getWorld();
                world.getBlockAt(x, y, z).setType(Material.STONE);
                player.teleport(new Location(world, x + 0.5, y + 1, z + 0.5));
                return true;
            }
            case "status" -> {
                sender.sendMessage("status: repeats=" + repeatingRuns.get() + " serverLoad=" + serverLoadEvents
                        + " places=" + placeEvents + " players=" + Bukkit.getOnlinePlayers().size());
                return true;
            }
            case "worldstate" -> {
                World world = Bukkit.getWorlds().getFirst();
                long gameTime = world.getGameTime();
                world.setFullTime(47000);
                world.setTime(6000);
                if (world.getFullTime() != 54000 || world.getTime() != 6000 || world.getGameTime() != gameTime) {
                    throw new AssertionError("setTime must advance to the next matching time without changing game time");
                }
                world.setFullTime(1200);
                world.setTime(-1);
                if (world.getFullTime() != 23999) throw new AssertionError("negative relative time did not wrap");
                world.setFullTime(321);

                for (Difficulty difficulty : Difficulty.values()) {
                    world.setDifficulty(difficulty);
                    if (world.getDifficulty() != difficulty) throw new AssertionError("difficulty " + difficulty);
                }
                world.setDifficulty(Difficulty.HARD);

                Location original = world.getSpawnLocation();
                if (world.setSpawnLocation(new Location(null, 1, 2, 3))) throw new AssertionError("worldless spawn");
                if (world.setSpawnLocation(1, 2, 3, Float.NaN)) throw new AssertionError("non-finite angle");
                if (previousSpawn != null) throw new AssertionError("spawn event for rejected location");
                if (!world.setSpawnLocation(1, 70, 2) || !original.equals(previousSpawn)) {
                    throw new AssertionError("missing event with old spawn");
                }
                if (!world.getSpawnLocation().equals(new Location(world, 1, 70, 2))) {
                    throw new AssertionError("integer spawn");
                }
                if (!world.setSpawnLocation(3, 71, 4, 45) || world.getSpawnLocation().getYaw() != 45) {
                    throw new AssertionError("angled spawn");
                }
                if (!world.setSpawnLocation(new Location(world, -7.25, 83.75, 19.5, 125, -35))
                        || !world.getSpawnLocation().equals(new Location(world, -8, 83, 19, 125, -35))) {
                    throw new AssertionError("oriented block spawn");
                }
                world.save();
                sender.sendMessage("worldstate verified");
                return true;
            }
            case "connprobe" -> {
                if (connectionProbe.on && args.length == 1 && args[0].equals("stand")) {
                    connectionProbe.equipStand();
                    return true;
                }
                connectionProbe.on = args.length == 1 && args[0].equals("on");
                sender.sendMessage("connection probe " + (connectionProbe.on ? "on" : "off"));
                getLogger().info("conn probe " + (connectionProbe.on ? "on" : "off"));
                return true;
            }
            case "wcprobe" -> {
                if (worldClient == null) worldClient = new WorldClientProbe(this);
                worldClient.run(sender, args);
                return true;
            }
            case "smprobe" -> {
                if (serverMisc == null) serverMisc = new ServerMiscProbe(this);
                serverMisc.run(sender, args);
                return true;
            }
            case "blockevents" -> {
                if (blockEvents == null) blockEvents = new BlockEventsProbe(this);
                blockEvents.run(sender, args);
                return true;
            }
            case "trialvault" -> {
                if (trialVault == null) trialVault = new TrialVaultProbe(this);
                trialVault.run(sender, args);
                return true;
            }
            case "blockmisc" -> {
                if (blockMisc == null) blockMisc = new BlockMiscProbe(this);
                blockMisc.run(sender, args);
                return true;
            }
            case "behaviours" -> {
                if (behaviours == null) behaviours = new BehaviourProbe(this);
                behaviours.run(sender, args);
                return true;
            }
            case "vehprobe" -> {
                if (vehicleProbe == null) vehicleProbe = new VehicleProbe(this);
                vehicleProbe.run(sender, args);
                return true;
            }
            case "decorationprobe" -> {
                new DecorationProbe().run(sender);
                return true;
            }
            case "specprobe" -> {
                new SpeciesProbe().run(sender, this);
                return true;
            }
            case "batch18" -> {
                new Batch18Probe().run(sender);
                return true;
            }
            case "advprobe" -> {
                if (advancements == null) advancements = new AdvancementProbe(this);
                advancements.run(sender, args);
                return true;
            }
            case "mobevents" -> {
                if (mobEvents == null) mobEvents = new MobEventsProbe(this);
                mobEvents.run(sender);
                return true;
            }
            case "entityevents" -> {
                runEntityEvents(sender);
                return true;
            }
            case "multiworld" -> {
                if (args.length == 1 && args[0].equals("weather-events")) {
                    Bukkit.getScheduler().runTask(this, () -> {
                        weatherLog.clear();
                        weatherProbe = Bukkit.createWorld(new org.bukkit.WorldCreator("mw_weather").type(org.bukkit.WorldType.FLAT));
                        weatherProbe.setStorm(true);
                        weatherProbe.setStorm(true);
                        weatherProbe.setThundering(true);
                        weatherProbe.setWeatherDuration(1);
                        weatherProbe.setThunderDuration(1);
                        Bukkit.getScheduler().runTaskLater(this, () -> {
                            boolean ok = weatherLog.equals(java.util.List.of("rain:true:false", "thunder:true:false",
                                    "rain:false:true", "thunder:false:true")) && weatherProbe.hasStorm()
                                    && !weatherProbe.isThundering() && !Bukkit.getWorlds().getFirst().hasStorm();
                            String detail = weatherLog + " rain=" + weatherProbe.getWeatherDuration() + " thunder=" + weatherProbe.getThunderDuration();
                            World finished = weatherProbe;
                            weatherProbe = null;
                            Bukkit.unloadWorld(finished, false);
                            sender.sendMessage(ok ? "world weather verified" : "world weather FAILED " + detail);
                        }, 1L);
                    });
                    return true;
                }
                if (args.length == 1 && args[0].equals("automatic-events")) {
                    chunkProbe = sender;
                    probeLoads = 0;
                    Bukkit.getWorlds().getFirst().getBlockAt(2080, 80, -2112).getType();
                    return true;
                }
                try {
                    verifyMultiWorld();
                    if (args.length == 1 && args[0].equals("disable-test")) {
                        World flat = Bukkit.getWorld("mw_flat");
                        World main = Bukkit.getWorlds().getFirst();
                        if (!flat.addPluginChunkTicket(120, 121, this) || !main.addPluginChunkTicket(120, 121, this)) {
                            throw new AssertionError("could not install tickets");
                        }
                        flat.setChunkForceLoaded(120, 121, true);
                        Bukkit.getPluginManager().disablePlugin(this);
                        if (isEnabled() || !flat.getPluginChunkTickets(120, 121).isEmpty()
                                || !main.getPluginChunkTickets(120, 121).isEmpty()
                                || !flat.isChunkForceLoaded(120, 121) || flat.unloadChunkRequest(120, 121)
                                || !main.unloadChunkRequest(120, 121)) {
                            throw new AssertionError("disabling a plugin must release only its own tickets");
                        }
                        flat.setChunkForceLoaded(120, 121, false);
                        sender.sendMessage("ticket cleanup verified");
                    }
                } catch (Throwable t) {
                    getLogger().severe("multiworld FAILED: " + t);
                    throw t;
                }
                sender.sendMessage("multiworld verified");
                return true;
            }
            case "serverstate" -> {
                try {
                    verifyServerState();
                } catch (Throwable t) {
                    getLogger().severe("serverstate FAILED: " + t);
                    throw t;
                }
                sender.sendMessage("serverstate verified");
                return true;
            }
            case "apifamilies" -> {
                try {
                    families.verify();
                } catch (Throwable t) {
                    getLogger().severe("apifamilies FAILED: " + t);
                    throw t;
                }
                sender.sendMessage("apifamilies verified");
                return true;
            }
            case "structuresapi" -> {
                try {
                    new StructuresApi(this).verify();
                } catch (Throwable t) {
                    getLogger().severe("structuresapi FAILED: " + t);
                    throw new AssertionError(t);
                }
                sender.sendMessage("structuresapi verified");
                return true;
            }            case "registry" -> {
                // Registry-backed constants must initialise.
                sender.sendMessage("registry " + org.bukkit.Sound.ENTITY_ARROW_HIT.getKey()
                        + " " + org.bukkit.block.Biome.PLAINS.getKey()
                        + " " + org.bukkit.attribute.Attribute.MAX_HEALTH.getKey()
                        + " " + Material.STONE.getKey()
                        + " " + org.bukkit.entity.EntityType.PLAYER.getKey()
                        + " " + org.bukkit.ChatColor.RED.name());
                return true;
            }
            case "identity" -> {
                if (!(sender instanceof Player player)) {
                    sender.sendMessage("players only");
                    return true;
                }
                World world = player.getWorld();
                boolean same = Bukkit.getPlayer(player.getUniqueId()) == player
                        && Bukkit.getPlayerExact(player.getName()) == player
                        && Bukkit.getOnlinePlayers().contains(player)
                        && world == Bukkit.getWorlds().get(0)
                        && world == Bukkit.getWorld(world.getName())
                        && world.getPlayers().contains(player);
                sender.sendMessage("identity " + (same ? "ok" : "BROKEN"));
                return true;
            }
            case "starve" -> {
                // More long-running async tasks than any fixed pool size, then one more.
                starveRelease = new CountDownLatch(1);
                CountDownLatch release = starveRelease;
                for (int i = 0; i < 6; i++) {
                    int n = i;
                    getServer().getScheduler().runTaskAsynchronously(this, () -> {
                        getLogger().info("STARVE blocker " + n + " started on " + Thread.currentThread().getName());
                        try {
                            release.await(60, TimeUnit.SECONDS);
                        } catch (InterruptedException e) {
                            Thread.currentThread().interrupt();
                        }
                    });
                }
                getServer().getScheduler().runTaskAsynchronously(this, () ->
                        getLogger().info("STARVE probe ran on " + Thread.currentThread().getName()));
                return true;
            }
            case "starve-release" -> {
                starveRelease.countDown();
                return true;
            }
            case "periods" -> {
                String what = args.length > 0 ? args[0] : "";
                if (what.equals("start")) {
                    zeroPeriodRuns.set(0);
                    negativePeriodRuns.set(0);
                    // CraftBukkit: period 0 = every tick; negative period = run once.
                    zeroPeriodTask = getServer().getScheduler().runTaskTimer(this, zeroPeriodRuns::incrementAndGet, 0L, 0L);
                    getServer().getScheduler().runTaskTimer(this, negativePeriodRuns::incrementAndGet, 0L, -5L);
                } else if (what.equals("stop")) {
                    zeroPeriodTask.cancel();
                } else {
                    sender.sendMessage("periods zero=" + zeroPeriodRuns.get() + " negative=" + negativePeriodRuns.get());
                }
                return true;
            }
            case "asyncapi" -> {
                if (!(sender instanceof Player player)) return true;
                UUID id = player.getUniqueId();
                String name = player.getName();
                getServer().getScheduler().runTaskAsynchronously(this, () -> {
                    try {
                        Player byId = Bukkit.getPlayer(id);
                        Player byName = Bukkit.getPlayer(name);
                        Player exact = Bukkit.getPlayerExact(name);
                        int online = Bukkit.getOnlinePlayers().size();
                        boolean broadcastRefused = false;
                        try {
                            Bukkit.broadcastMessage("x");
                        } catch (IllegalStateException e) {
                            broadcastRefused = true;
                        }
                        byId.sendMessage("async hello");
                        Bukkit.getConsoleSender().sendMessage("ASYNC console message");
                        getLogger().info("ASYNC api ok: primary=" + Bukkit.isPrimaryThread()
                                + " online=" + online
                                + " same=" + (byId == player && byName == player && exact == player)
                                + " isOnline=" + byId.isOnline()
                                + " name=" + byId.getName()
                                + " uuid=" + byId.getUniqueId().equals(id)
                                + " broadcastRefused=" + broadcastRefused);
                    } catch (Throwable t) {
                        getLogger().info("ASYNC api failed: " + t);
                    }
                });
                return true;
            }
            case "exithook" -> {
                // Runs the shutdown hook's logic off the tick thread, without exiting the JVM.
                Thread t = new Thread(() -> {
                    long start = System.nanoTime();
                    try {
                        Class.forName("dev.composter.bridge.Bridge").getMethod("runExitHook").invoke(null);
                    } catch (ReflectiveOperationException e) {
                        getLogger().info("EXITHOOK failed: " + e);
                        return;
                    }
                    getLogger().info("EXITHOOK returned after " + (System.nanoTime() - start) / 1_000_000 + " ms");
                }, "exithook-test");
                t.setDaemon(true);
                t.start();
                return true;
            }
            case "compatharness" -> {
                compatHarness.handleCommand(args);
                return true;
            }
            default -> {
                return false;
            }
        }
    }
    private static void expect(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
    }

    /** Item meta, dropped items, block queries and server data against the real core. */
    private void verifyServerState() {
        World world = Bukkit.getWorlds().getFirst();
        NamespacedKey owner = new NamespacedKey(this, "owner");

        // Item meta survives the core's item entities (custom model data, flags and PDC ride in the disk components).
        ItemStack stack = new ItemStack(Material.DIAMOND_SWORD);
        org.bukkit.inventory.meta.ItemMeta meta = stack.getItemMeta();
        meta.setDisplayName("Blade");
        meta.setCustomModelData(42);
        meta.addItemFlags(org.bukkit.inventory.ItemFlag.HIDE_ENCHANTS);
        meta.getPersistentDataContainer().set(owner, org.bukkit.persistence.PersistentDataType.STRING, "alice");
        stack.setItemMeta(meta);
        org.bukkit.entity.Item item = world.dropItem(new Location(world, 4.5, 100, 4.5), stack);
        ItemStack back = item.getItemStack();
        expect("Blade".equals(back.getItemMeta().getDisplayName()), "display name");
        expect(back.getItemMeta().getCustomModelData() == 42, "custom model data");
        expect(back.getItemMeta().hasItemFlag(org.bukkit.inventory.ItemFlag.HIDE_ENCHANTS), "item flag");
        expect("alice".equals(back.getItemMeta().getPersistentDataContainer()
                .get(owner, org.bukkit.persistence.PersistentDataType.STRING)), "persistent data");

        // Item entity state.
        UUID someone = UUID.randomUUID();
        item.setPickupDelay(77);
        item.setOwner(someone);
        item.setThrower(someone);
        item.setUnlimitedLifetime(true);
        item.setGravity(false);
        expect(item.getPickupDelay() == 77, "pickup delay");
        expect(someone.equals(item.getOwner()) && someone.equals(item.getThrower()), "owner and thrower");
        expect(item.isUnlimitedLifetime() && !item.hasGravity(), "lifetime and gravity");
        item.setItemStack(new ItemStack(Material.STICK, 5));
        expect(item.getItemStack().getType() == Material.STICK && item.getItemStack().getAmount() == 5, "set item stack");
        item.remove();

        // Block queries.
        org.bukkit.block.Block block = world.getBlockAt(4, 100, 4);
        block.setType(Material.STONE);
        expect(block.getType() == Material.STONE, "stone placed");
        expect(!block.isPassable() && !block.isLiquid(), "stone is solid");
        expect(block.getBlockPower() == 0 && !block.isBlockPowered(), "no power");
        expect(block.getBiome() != null, "biome");
        expect(block.getLightLevel() >= 0, "light");
        expect(block.getRelative(org.bukkit.block.BlockFace.UP).getY() == 101, "relative");
        expect(block.getDrops().stream().anyMatch(s -> s.getType() == Material.COBBLESTONE), "drops by hand");
        expect(block.isPreferredTool(new ItemStack(Material.WOODEN_PICKAXE)), "pickaxe is preferred");
        expect(!block.isPreferredTool(new ItemStack(Material.WOODEN_SHOVEL)), "shovel is not");
        expect(block.getDrops(new ItemStack(Material.WOODEN_SHOVEL)).isEmpty(), "no drops with the wrong tool");
        org.bukkit.block.BlockState state = block.getState();
        org.bukkit.block.BlockState copy = state.copy();
        copy.setType(Material.DIRT);
        expect(state.getType() == Material.STONE, "state copy is independent");
        expect(block.breakNaturally() && block.getType() == Material.AIR, "break naturally");

        // Server data.
        expect(Bukkit.getViewDistance() > 0 && Bukkit.getSimulationDistance() > 0, "distances");
        expect(!Bukkit.getRecipesFor(new ItemStack(Material.STICK)).isEmpty(), "recipes for sticks");
        expect(org.bukkit.Tag.LOGS.isTagged(Material.OAK_LOG) && !org.bukkit.Tag.LOGS.isTagged(Material.STONE), "log tag");
        expect(Bukkit.getItemFactory().getItemMeta(Material.STONE) != null, "item factory");
    }

    /** Server.createWorld / unloadWorld / getWorlds on the native core: per-world level data and blocks. */
    private World weatherProbe;
    private final java.util.List<String> weatherLog = new java.util.ArrayList<>();

    @EventHandler
    public void weatherChange(org.bukkit.event.weather.WeatherChangeEvent event) {
        if (event.getWorld() != weatherProbe) return;
        weatherLog.add("rain:" + event.toWeatherState() + ":" + weatherProbe.hasStorm());
        if (!event.toWeatherState()) event.setCancelled(true);
    }

    @EventHandler
    public void thunderChange(org.bukkit.event.weather.ThunderChangeEvent event) {
        if (event.getWorld() == weatherProbe) {
            weatherLog.add("thunder:" + event.toThunderState() + ":" + weatherProbe.isThundering());
        }
    }

    // ---- entity life events (EntitySpawn/Remove, ItemMerge, SlimeSplit, CreeperPower, PigZap, EntityTransform) ----

    private MobEventsProbe mobEvents;
    private BehaviourProbe behaviours;
    private AdvancementProbe advancements;
    private boolean lifeProbe;
    private final java.util.List<String> lifeLog = new java.util.ArrayList<>();

    @EventHandler
    public void lifeSpawn(org.bukkit.event.entity.EntitySpawnEvent e) {
        if (lifeProbe && e.getEntityType() == org.bukkit.entity.EntityType.LIGHTNING_BOLT) {
            lifeLog.add("spawn:" + e.getEntityType() + ":" + e.getClass().getSimpleName());
        }
    }

    @EventHandler
    public void lifeRemove(org.bukkit.event.entity.EntityRemoveEvent e) {
        if (lifeProbe) lifeLog.add("remove:" + e.getEntityType() + ":" + e.getCause());
    }

    @EventHandler
    public void lifeMerge(org.bukkit.event.entity.ItemMergeEvent e) {
        if (lifeProbe) lifeLog.add("merge:" + e.getEntity().getItemStack().getAmount() + ">" + e.getTarget().getItemStack().getAmount());
    }

    @EventHandler
    public void lifeSplit(org.bukkit.event.entity.SlimeSplitEvent e) {
        if (!lifeProbe) return;
        lifeLog.add("split:" + e.getCount());
        e.setCount(3);
    }

    @EventHandler
    public void lifePower(org.bukkit.event.entity.CreeperPowerEvent e) {
        if (!lifeProbe) return;
        lifeLog.add("power:" + e.getCause() + ":" + (e.getLightning() != null));
        e.setCancelled(true);
    }

    @EventHandler
    public void lifeZap(org.bukkit.event.entity.PigZapEvent e) {
        if (lifeProbe) lifeLog.add("zap:" + e.getPigZombie().getType() + ":" + (e.getLightning() != null));
    }

    @EventHandler
    public void lifeTransform(org.bukkit.event.entity.EntityTransformEvent e) {
        if (lifeProbe) lifeLog.add("transform:" + e.getTransformReason() + ":" + e.getTransformedEntity().getType());
    }

    private void runEntityEvents(CommandSender sender) {
        World world = Bukkit.getWorlds().getFirst();
        lifeLog.clear();
        lifeProbe = true;
        world.setDifficulty(org.bukkit.Difficulty.NORMAL);
        Location base = world.getSpawnLocation().add(6, 0, 6);
        int y = world.getHighestBlockYAt(base) + 1;
        Location at = new Location(world, base.getX() + 0.5, y, base.getZ() + 0.5);
        for (int cx = -1; cx <= 1; cx++) for (int cz = -1; cz <= 1; cz++) {
            int px = (at.getBlockX() >> 4) + cx, pz = (at.getBlockZ() >> 4) + cz;
            world.getChunkAt(px, pz).load(true);
            world.addPluginChunkTicket(px, pz, this);
        }
        // Two stacks of one item on the same spot merge (ItemMergeEvent, then the MERGE removal).
        for (int i = 0; i < 2; i++) {
            world.dropItem(at, new ItemStack(Material.COBBLESTONE, 1)).setVelocity(new org.bukkit.util.Vector(0, 0, 0));
        }
        // Lightning on a pig and a creeper: PigZapEvent + EntityTransformEvent, and a vetoed CreeperPowerEvent.
        Location far = at.clone().add(5, 0, 0);
        world.spawn(far, org.bukkit.entity.Pig.class);
        world.spawn(far.clone().add(0, 0, 8), org.bukkit.entity.Creeper.class);
        Bukkit.getScheduler().runTaskLater(this, () -> {
            world.strikeLightning(far);
            world.strikeLightning(far.clone().add(0, 0, 8));
            Location s = at.clone().add(-5, 0, 0);
            // Slimes spawn at a random size (1, 2 or 4); a dozen of them make a splittable one certain enough.
            for (int i = 0; i < 12; i++) world.spawn(s, org.bukkit.entity.Slime.class);
            Bukkit.getScheduler().runTaskLater(this, () -> {
                lifeLog.add("slimes:" + world.getEntitiesByClass(org.bukkit.entity.Slime.class).size());
                for (org.bukkit.entity.Slime slime : world.getEntitiesByClass(org.bukkit.entity.Slime.class)) slime.setHealth(0);
            }, 2L);
        }, 1L);
        Bukkit.getScheduler().runTaskLater(this, () -> {
            lifeProbe = false;
            long slimes = world.getEntitiesByClass(org.bukkit.entity.Slime.class).size();
            boolean ok = lifeLog.contains("spawn:LIGHTNING_BOLT:EntitySpawnEvent")
                    && lifeLog.contains("merge:1>1")
                    && lifeLog.contains("remove:ITEM:MERGE")
                    && lifeLog.contains("zap:ZOMBIFIED_PIGLIN:true")
                    && lifeLog.contains("transform:LIGHTNING:ZOMBIFIED_PIGLIN")
                    && lifeLog.contains("remove:PIG:TRANSFORMATION")
                    && lifeLog.contains("power:LIGHTNING:true")
                    && lifeLog.stream().anyMatch(s -> s.startsWith("split:"))
                    && lifeLog.contains("remove:SLIME:DEATH")
                    && slimes >= 3;
            sender.sendMessage(ok ? "entity events verified" : "entity events FAILED " + lifeLog + " smallSlimes=" + slimes + " items=" + world.getEntitiesByClass(org.bukkit.entity.Item.class).stream().map(i -> i.getLocation() + "x" + i.getItemStack().getAmount() + "t" + i.getTicksLived()).toList() + " slimesAll=" + world.getEntitiesByClass(org.bukkit.entity.Slime.class).size());
        }, 100L);
    }

    private CommandSender chunkProbe;
    private int probeLoads;
    private final java.util.List<String> chunkEvents = new java.util.ArrayList<>();

    @EventHandler
    public void onChunkLoad(org.bukkit.event.world.ChunkLoadEvent event) {
        var c = event.getChunk();
        if (chunkProbe != null && c.getX() == 130 && c.getZ() == -132) {
            if (event.getWorld() == Bukkit.getWorlds().getFirst() && event.isNewChunk() && c.isLoaded()) {
                probeLoads++;
            } else {
                chunkProbe.sendMessage("automatic chunk load FAILED");
            }
        }
        if (c.getX() == 119 && c.getZ() == -125) {
            chunkEvents.add(event.getWorld().getName() + ":load:" + event.isNewChunk() + ":" + c.isLoaded());
        }
    }

    @EventHandler
    public void onChunkUnload(org.bukkit.event.world.ChunkUnloadEvent event) {
        var c = event.getChunk();
        if (chunkProbe != null && c.getX() == 130 && c.getZ() == -132) {
            boolean ok = event.getWorld() == Bukkit.getWorlds().getFirst() && c.isLoaded()
                    && event.isSaveChunk() && probeLoads == 1;
            event.setSaveChunk(false);
            chunkProbe.sendMessage(ok ? "automatic chunk events verified" : "automatic chunk unload FAILED");
            chunkProbe = null;
        }
        if (c.getX() == 119 && c.getZ() == -125) {
            chunkEvents.add(event.getWorld().getName() + ":unload:" + event.isSaveChunk() + ":" + c.isLoaded());
            if (c.unload()) chunkEvents.add("recursive unload");
            event.setSaveChunk(false);
        }
    }

    private void verifyMultiWorld() {
        World main = Bukkit.getWorlds().getFirst();
        int before = Bukkit.getWorlds().size();
        World flat = Bukkit.createWorld(new org.bukkit.WorldCreator("mw_flat").type(org.bukkit.WorldType.FLAT).seed(5));
        if (flat == null || Bukkit.getWorlds().size() != before + 1 || Bukkit.getWorld("MW_FLAT") != flat) {
            throw new AssertionError("created world listed: " + Bukkit.getWorlds());
        }
        if (flat.getSeed() != 5 || flat.getEnvironment() != World.Environment.NORMAL || !flat.getKey().toString().equals("minecraft:mw_flat")) {
            throw new AssertionError("created world facts " + flat.getSeed() + " " + flat.getEnvironment() + " " + flat.getKey());
        }
        chunkEvents.clear();
        var manual = flat.getChunkAt(119, -125);
        if (manual.isGenerated() || manual.load(false) || manual.isLoaded()) {
            throw new AssertionError("a storage miss must not generate a chunk");
        }
        if (!manual.load() || !manual.isGenerated() || !manual.isLoaded() || main.isChunkLoaded(119, -125)
                || !flat.unloadChunkRequest(119, -125)) {
            throw new AssertionError("manual chunk load and release");
        }
        if (!manual.load(false) || !manual.unload(false) || manual.isLoaded() || !manual.load() || !manual.unload() || manual.isLoaded()) {
            throw new AssertionError("immediate chunk unload");
        }
        if (!chunkEvents.equals(java.util.List.of("mw_flat:load:true:true", "mw_flat:unload:false:true",
                "mw_flat:load:true:true", "mw_flat:unload:true:true"))) {
            throw new AssertionError("chunk lifecycle " + chunkEvents);
        }
        var pinned = flat.getChunkAt(-101, 103);
        pinned.setForceLoaded(true);
        if (!flat.isChunkForceLoaded(-101, 103) || !pinned.isLoaded() || main.isChunkLoaded(-101, 103)
                || main.isChunkForceLoaded(-101, 103)
                || flat.getForceLoadedChunks().stream().noneMatch(c -> c.getX() == -101 && c.getZ() == 103)) {
            throw new AssertionError("forced chunk must load in the selected world only");
        }
        if (!pinned.addPluginChunkTicket(this)) throw new AssertionError("plugin ticket");
        flat.setChunkForceLoaded(-101, 103, false);
        if (pinned.isForceLoaded() || !pinned.isLoaded() || !pinned.removePluginChunkTicket(this)) {
            throw new AssertionError("independent force and plugin ownership");
        }
        main.setFullTime(20000);
        flat.setFullTime(1000);
        if (flat.getFullTime() != 1000 || main.getFullTime() != 20000) {
            throw new AssertionError("per-world time " + flat.getFullTime() + " / " + main.getFullTime());
        }
        main.setGameRule(org.bukkit.GameRule.KEEP_INVENTORY, false);
        flat.setGameRule(org.bukkit.GameRule.KEEP_INVENTORY, true);
        // The clock of the created world stands still; the main world's keeps running.
        flat.setGameRule(org.bukkit.GameRule.ADVANCE_TIME, false);
        if (!flat.getGameRuleValue(org.bukkit.GameRule.KEEP_INVENTORY) || main.getGameRuleValue(org.bukkit.GameRule.KEEP_INVENTORY)) {
            throw new AssertionError("per-world game rules");
        }
        flat.setStorm(true);
        if (!flat.hasStorm() || main.hasStorm()) throw new AssertionError("per-world weather");
        flat.getChunkAt(0, 0);
        main.getChunkAt(0, 0);
        flat.getBlockAt(1, 100, 1).setType(Material.GOLD_BLOCK);
        if (flat.getBlockAt(1, 100, 1).getType() != Material.GOLD_BLOCK || main.getBlockAt(1, 100, 1).getType() == Material.GOLD_BLOCK) {
            throw new AssertionError("per-world blocks");
        }
        World end = new org.bukkit.WorldCreator("mw_end").environment(World.Environment.THE_END).createWorld();
        if (end == null || end.getMinHeight() != 0 || end.getEnvironment() != World.Environment.THE_END || end.hasSkyLight() != true) {
            throw new AssertionError("end-type world");
        }
        if (Bukkit.unloadWorld(Bukkit.getWorlds().get(1), false)) throw new AssertionError("the Nether unloaded");
        if (!Bukkit.unloadWorld(end, true) || Bukkit.getWorld("mw_end") != null || Bukkit.getWorlds().size() != before + 1) {
            throw new AssertionError("unload");
        }
    }
}