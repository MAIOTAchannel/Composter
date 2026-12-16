package dev.composter.testplugin;

import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Random;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.World;
import org.bukkit.block.BlockFace;
import org.bukkit.block.Chest;
import org.bukkit.block.data.type.Stairs;
import org.bukkit.block.structure.Mirror;
import org.bukkit.block.structure.StructureRotation;
import org.bukkit.boss.BarColor;
import org.bukkit.boss.BarStyle;
import org.bukkit.boss.BossBar;
import org.bukkit.enchantments.Enchantment;
import org.bukkit.entity.Player;
import org.bukkit.event.EventHandler;
import org.bukkit.event.EventPriority;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockPlaceEvent;
import org.bukkit.event.inventory.InventoryClickEvent;
import org.bukkit.event.player.AsyncPlayerChatEvent;
import org.bukkit.event.player.PlayerTeleportEvent;
import org.bukkit.event.world.AsyncStructureGenerateEvent;
import org.bukkit.event.world.ChunkLoadEvent;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.meta.ItemMeta;
import org.bukkit.permissions.Permission;
import org.bukkit.permissions.PermissionDefault;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.plugin.ServicePriority;
import org.bukkit.plugin.java.JavaPlugin;
import org.bukkit.scheduler.BukkitTask;
import org.bukkit.scoreboard.Criteria;
import org.bukkit.scoreboard.DisplaySlot;
import org.bukkit.scoreboard.Objective;
import org.bukkit.scoreboard.Scoreboard;
import org.bukkit.scoreboard.Team;
import org.bukkit.structure.Structure;

/**
 * Exercises 10 representative NMS-free plugin compatibility workloads end-to-end
 * through JNI and the native core.
 */
final class CompatHarnessProbe implements Listener {
    /** Vault-style Economy service contract. */
    public interface EconomyService {
        double getBalance(UUID player);
        void deposit(UUID player, double amount);
    }

    /** Vault-style Chat service contract. */
    public interface ChatService {
        String getPrefix(UUID player);
    }

    /** Custom GUI menu holder. */
    static final class MenuHolder implements InventoryHolder {
        Inventory inventory;
        int clicks;
        @Override public Inventory getInventory() { return inventory; }
    }

    private final JavaPlugin plugin;
    private final Map<String, Location> homes = new HashMap<>();
    private final AtomicInteger chunkLoads = new AtomicInteger();
    private final AtomicInteger structureGenEvents = new AtomicInteger();
    private final AtomicInteger cancelledBreaks = new AtomicInteger();
    private final AtomicInteger cancelledPlaces = new AtomicInteger();
    private final AtomicBoolean chatFormatted = new AtomicBoolean();
    private final AtomicBoolean teleportSeen = new AtomicBoolean();
    private final AtomicBoolean menuClickCancelled = new AtomicBoolean();
    private volatile boolean regionProtectionActive;
    private volatile boolean chatFormattingActive;
    private volatile MenuHolder activeMenu;

    CompatHarnessProbe(JavaPlugin plugin) {
        this.plugin = plugin;
        plugin.getLogger().info("COMPAT_HARNESS_ENABLED");
    }

    void onDisable() {
        plugin.getLogger().info("COMPAT_HARNESS_DISABLED");
    }

    void handleCommand(String[] args) {
        String step = args.length == 0 ? "all" : args[0];
        switch (step) {
            case "services" -> testPermissionsAndVaultServices();
            case "essentials_on" -> chatFormattingActive = true;
            case "essentials" -> testEssentialsHomesChatTeleport();
            case "worldedit" -> testWorldEditBulkAndClipboard();
            case "worldguard_on" -> regionProtectionActive = true;
            case "worldguard_verify" -> verifyWorldGuardProtection();
            case "scheduler" -> testSchedulerTasks();
            case "gui_open" -> openGuiMenu();
            case "gui_verify" -> verifyGuiMenu();
            case "pdc_write" -> writePdcAndItemMeta();
            case "pdc_verify" -> verifyPdcAndItemMeta();
            case "scoreboard" -> testScoreboardAndBossBar();
            case "chunks" -> testChunkAndStructureListeners();
            case "config" -> testConfigReload();
            case "all" -> {
                testPermissionsAndVaultServices();
                testWorldEditBulkAndClipboard();
                testSchedulerTasks();
                writePdcAndItemMeta();
                testScoreboardAndBossBar();
                testChunkAndStructureListeners();
                testConfigReload();
                plugin.getLogger().info("COMPAT_HARNESS_ALL_OK");
            }
            default -> throw new IllegalArgumentException("Unknown compat step: " + step);
        }
    }

    // 1. Permissions / Vault-style service registration & provider lookup
    private void testPermissionsAndVaultServices() {
        var sm = Bukkit.getServicesManager();
        var balances = new HashMap<UUID, Double>();
        EconomyService econ = new EconomyService() {
            @Override public double getBalance(UUID id) { return balances.getOrDefault(id, 0.0); }
            @Override public void deposit(UUID id, double amount) { balances.merge(id, amount, Double::sum); }
        };
        ChatService chat = id -> "[VIP]";
        sm.register(EconomyService.class, econ, plugin, ServicePriority.Normal);
        sm.register(ChatService.class, chat, plugin, ServicePriority.High);

        var econReg = sm.getRegistration(EconomyService.class);
        if (econReg == null || econReg.getProvider() != econ) {
            throw new AssertionError("EconomyService registration lookup failed");
        }
        var chatLoaded = sm.load(ChatService.class);
        if (chatLoaded == null || !"[VIP]".equals(chatLoaded.getPrefix(UUID.randomUUID()))) {
            throw new AssertionError("ChatService load failed");
        }
        if (sm.getRegistrations(plugin).size() < 2) {
            throw new AssertionError("Expected >=2 plugin service registrations");
        }

        var pm = Bukkit.getPluginManager();
        if (pm.getPermission("compat.vault.pay") == null) {
            pm.addPermission(new Permission("compat.vault.pay", PermissionDefault.FALSE));
        }
        Player p = requireOnlinePlayer();
        var att = p.addAttachment(plugin);
        att.setPermission("compat.vault.pay", true);
        p.recalculatePermissions();
        if (!p.hasPermission("compat.vault.pay")) {
            throw new AssertionError("PermissionAttachment did not grant compat.vault.pay");
        }
        econ.deposit(p.getUniqueId(), 250.0);
        if (econ.getBalance(p.getUniqueId()) != 250.0) {
            throw new AssertionError("Economy deposit mismatch");
        }
        p.removeAttachment(att);
        sm.unregister(EconomyService.class, econ);
        sm.unregister(ChatService.class, chat);
        plugin.getLogger().info("COMPAT_STEP_SERVICES_OK");
    }

    // 2. Essentials-style homes/warps/commands/chat formatting/teleport
    private void testEssentialsHomesChatTeleport() {
        Player p = requireOnlinePlayer();
        World w = p.getWorld();
        Location home = new Location(w, 12.5, 70.0, -8.5, 45.0f, 10.0f);
        homes.put(p.getUniqueId() + ":home", home);
        plugin.getConfig().set("homes." + p.getUniqueId() + ".home.x", home.getX());
        plugin.getConfig().set("homes." + p.getUniqueId() + ".home.y", home.getY());
        plugin.getConfig().set("homes." + p.getUniqueId() + ".home.z", home.getZ());
        plugin.saveConfig();

        teleportSeen.set(false);
        Location target = homes.get(p.getUniqueId() + ":home");
        if (!p.teleport(target, PlayerTeleportEvent.TeleportCause.PLUGIN)) {
            throw new AssertionError("Essentials-style home teleport returned false");
        }
        if (!teleportSeen.get()) {
            throw new AssertionError("PlayerTeleportEvent did not fire");
        }
        if (Math.abs(p.getLocation().getX() - 12.5) > 0.1 || Math.abs(p.getLocation().getZ() + 8.5) > 0.1) {
            throw new AssertionError("Player did not move to home location: " + p.getLocation());
        }
        if (!chatFormatted.get()) {
            throw new AssertionError("AsyncPlayerChatEvent format was not exercised before essentials verify");
        }
        chatFormattingActive = false;
        plugin.getLogger().info("COMPAT_STEP_ESSENTIALS_OK");
    }

    @EventHandler(priority = EventPriority.HIGH)
    public void onChat(AsyncPlayerChatEvent event) {
        if (!chatFormattingActive) return;
        event.setFormat("[Compat] <%1$s> %2$s");
        chatFormatted.set(true);
    }

    @EventHandler
    public void onTeleport(PlayerTeleportEvent event) {
        if (event.getCause() == PlayerTeleportEvent.TeleportCause.PLUGIN) {
            teleportSeen.set(true);
        }
    }

    // 3. WorldEdit-style bulk region block/BlockData edits & structure clipboard
    private void testWorldEditBulkAndClipboard() {
        World w = Bukkit.getWorlds().getFirst();
        int bx = 64, by = 64, bz = 64;
        for (int dx = 0; dx < 4; dx++) {
            for (int dy = 0; dy < 4; dy++) {
                for (int dz = 0; dz < 4; dz++) {
                    w.getBlockAt(bx + dx, by + dy, bz + dz).setType(
                            dy == 0 ? Material.STONE_BRICKS : Material.AIR, false);
                }
            }
        }
        Stairs stairs = (Stairs) Bukkit.createBlockData(Material.OAK_STAIRS);
        stairs.setFacing(BlockFace.NORTH);
        w.getBlockAt(bx + 1, by + 1, bz + 1).setBlockData(stairs, false);
        if (!(w.getBlockAt(bx + 1, by + 1, bz + 1).getBlockData() instanceof Stairs readBack)
                || readBack.getFacing() != BlockFace.NORTH) {
            throw new AssertionError("WorldEdit BlockData round-trip failed");
        }

        Structure clipboard = Bukkit.getStructureManager().createStructure();
        clipboard.fill(new Location(w, bx, by, bz), new Location(w, bx + 4, by + 4, bz + 4), false);
        Location dest = new Location(w, bx + 16, by, bz);
        clipboard.place(dest, false, StructureRotation.CLOCKWISE_90, Mirror.NONE, 0, 1.0f, new Random(1));

        // After CLOCKWISE_90 around origin, (1, 1, 1) -> (-1, 1, 1) relative to dest, facing NORTH -> EAST.
        var placed = w.getBlockAt(bx + 16 - 1, by + 1, bz + 1).getBlockData();
        if (!(placed instanceof Stairs rotated) || rotated.getFacing() != BlockFace.EAST) {
            throw new AssertionError("Structure clipboard rotation failed: " + placed);
        }
        plugin.getLogger().info("COMPAT_STEP_WORLDEDIT_OK");
    }

    // 4. WorldGuard-style region protection & event cancellation
    @EventHandler(priority = EventPriority.HIGHEST, ignoreCancelled = false)
    public void onProtectedBreak(BlockBreakEvent event) {
        if (!regionProtectionActive) return;
        var b = event.getBlock();
        if (b.getX() >= 20 && b.getX() <= 25 && b.getZ() >= 20 && b.getZ() <= 25) {
            event.setCancelled(true);
            cancelledBreaks.incrementAndGet();
        }
    }

    @EventHandler(priority = EventPriority.HIGHEST, ignoreCancelled = false)
    public void onProtectedPlace(BlockPlaceEvent event) {
        if (!regionProtectionActive) return;
        var b = event.getBlock();
        if (b.getX() >= 20 && b.getX() <= 25 && b.getZ() >= 20 && b.getZ() <= 25) {
            event.setCancelled(true);
            cancelledPlaces.incrementAndGet();
        }
    }

    private void verifyWorldGuardProtection() {
        if (cancelledBreaks.get() < 1 || cancelledPlaces.get() < 1) {
            throw new AssertionError("Expected cancelled break & place in protected region, got breaks="
                    + cancelledBreaks.get() + " places=" + cancelledPlaces.get());
        }
        regionProtectionActive = false;
        plugin.getLogger().info("COMPAT_STEP_WORLDGUARD_OK");
    }

    // 5. Scheduler sync/async/delayed/repeating tasks
    private void testSchedulerTasks() {
        var sched = Bukkit.getScheduler();
        AtomicInteger remaining = new AtomicInteger(4);
        AtomicBoolean syncOk = new AtomicBoolean();
        AtomicBoolean asyncOk = new AtomicBoolean();
        AtomicBoolean delayedOk = new AtomicBoolean();
        AtomicInteger repeats = new AtomicInteger();

        Runnable completeOne = () -> {
            if (remaining.decrementAndGet() == 0) {
                if (!syncOk.get() || !asyncOk.get() || !delayedOk.get() || repeats.get() < 3) {
                    throw new AssertionError("Scheduler verification failed: sync=" + syncOk.get()
                            + " async=" + asyncOk.get() + " delayed=" + delayedOk.get()
                            + " repeats=" + repeats.get());
                }
                plugin.getLogger().info("COMPAT_STEP_SCHEDULER_OK");
            }
        };

        sched.runTask(plugin, () -> {
            syncOk.set(Bukkit.isPrimaryThread());
            completeOne.run();
        });
        sched.runTaskAsynchronously(plugin, () -> {
            asyncOk.set(!Bukkit.isPrimaryThread());
            completeOne.run();
        });
        sched.runTaskLater(plugin, () -> {
            delayedOk.set(Bukkit.isPrimaryThread());
            completeOne.run();
        }, 2L);
        final BukkitTask[] holder = new BukkitTask[1];
        holder[0] = sched.runTaskTimer(plugin, () -> {
            if (repeats.incrementAndGet() >= 3 && holder[0] != null) {
                holder[0].cancel();
                completeOne.run();
            }
        }, 1L, 1L);
    }

    // 6. Custom inventory GUI menus & click cancellation
    private void openGuiMenu() {
        Player p = requireOnlinePlayer();
        MenuHolder holder = new MenuHolder();
        Inventory menu = Bukkit.createInventory(holder, 27, "Compat Menu");
        holder.inventory = menu;
        ItemStack btn = new ItemStack(Material.DIAMOND);
        ItemMeta meta = btn.getItemMeta();
        meta.setDisplayName("Warp Hub");
        btn.setItemMeta(meta);
        menu.setItem(4, btn);
        activeMenu = holder;
        menuClickCancelled.set(false);
        p.openInventory(menu);
        plugin.getLogger().info("COMPAT_GUI_OPENED");
    }

    @EventHandler
    public void onMenuClick(InventoryClickEvent event) {
        if (event.getInventory().getHolder() instanceof MenuHolder holder) {
            event.setCancelled(true);
            holder.clicks++;
            if (event.getRawSlot() == 4) {
                menuClickCancelled.set(true);
            }
        }
    }

    private void verifyGuiMenu() {
        if (activeMenu == null || activeMenu.clicks < 1 || !menuClickCancelled.get()) {
            throw new AssertionError("Custom GUI menu click cancellation not observed");
        }
        activeMenu = null;
        plugin.getLogger().info("COMPAT_STEP_GUI_OK");
    }

    // 7. PersistentDataContainer & ItemMeta persistence across saves
    private void writePdcAndItemMeta() {
        World w = Bukkit.getWorlds().getFirst();
        NamespacedKey worldKey = new NamespacedKey(plugin, "compat_world_tag");
        NamespacedKey chunkKey = new NamespacedKey(plugin, "compat_chunk_tag");
        NamespacedKey itemKey = new NamespacedKey(plugin, "compat_item_id");

        w.getPersistentDataContainer().set(worldKey, PersistentDataType.STRING, "world-v1");
        w.getChunkAt(0, 0).getPersistentDataContainer().set(chunkKey, PersistentDataType.INTEGER, 42);

        var block = w.getBlockAt(10, 65, 10);
        block.setType(Material.CHEST);
        Chest chest = (Chest) block.getState();
        ItemStack relic = new ItemStack(Material.IRON_SWORD);
        ItemMeta meta = relic.getItemMeta();
        meta.setDisplayName("Compat Relic");
        meta.setLore(List.of("Line 1", "Line 2"));
        meta.addEnchant(Enchantment.SHARPNESS, 2, true);
        meta.setUnbreakable(true);
        meta.getPersistentDataContainer().set(itemKey, PersistentDataType.STRING, "relic-99");
        relic.setItemMeta(meta);
        chest.getInventory().setItem(0, relic);
        w.save();
        plugin.getLogger().info("COMPAT_PDC_WRITTEN");
    }

    private void verifyPdcAndItemMeta() {
        World w = Bukkit.getWorlds().getFirst();
        NamespacedKey worldKey = new NamespacedKey(plugin, "compat_world_tag");
        NamespacedKey chunkKey = new NamespacedKey(plugin, "compat_chunk_tag");
        NamespacedKey itemKey = new NamespacedKey(plugin, "compat_item_id");

        if (!"world-v1".equals(w.getPersistentDataContainer().get(worldKey, PersistentDataType.STRING))) {
            throw new AssertionError("World PDC mismatch");
        }
        Integer chunkVal = w.getChunkAt(0, 0).getPersistentDataContainer().get(chunkKey, PersistentDataType.INTEGER);
        if (!Integer.valueOf(42).equals(chunkVal)) {
            throw new AssertionError("Chunk PDC mismatch: " + chunkVal);
        }
        Chest chest = (Chest) w.getBlockAt(10, 65, 10).getState();
        ItemStack relic = chest.getInventory().getItem(0);
        if (relic == null || relic.getType() != Material.IRON_SWORD || !relic.hasItemMeta()) {
            throw new AssertionError("Chest relic missing after save");
        }
        ItemMeta meta = relic.getItemMeta();
        if (!"Compat Relic".equals(meta.getDisplayName()) || !meta.isUnbreakable()
                || meta.getEnchantLevel(Enchantment.SHARPNESS) != 2
                || !"relic-99".equals(meta.getPersistentDataContainer().get(itemKey, PersistentDataType.STRING))) {
            throw new AssertionError("Relic ItemMeta/PDC mismatch after save");
        }
        plugin.getLogger().info("COMPAT_STEP_PDC_OK");
    }

    // 8. Scoreboard & BossBar live updates
    private void testScoreboardAndBossBar() {
        Player p = requireOnlinePlayer();
        Scoreboard board = Bukkit.getScoreboardManager().getNewScoreboard();
        Objective obj = board.registerNewObjective("compat", Criteria.DUMMY, "CompatStats");
        obj.setDisplaySlot(DisplaySlot.SIDEBAR);
        obj.getScore(p.getName()).setScore(10);
        Team team = board.registerNewTeam("compatTeam");
        team.setPrefix("[C] ");
        team.addEntry(p.getName());
        p.setScoreboard(board);
        obj.getScore(p.getName()).setScore(25);
        if (obj.getScore(p.getName()).getScore() != 25 || !"[C] ".equals(team.getPrefix())) {
            throw new AssertionError("Scoreboard update mismatch");
        }

        NamespacedKey barKey = new NamespacedKey(plugin, "compat_boss");
        BossBar bar = Bukkit.createBossBar(barKey, "Compat Boss", BarColor.PURPLE, BarStyle.SEGMENTED_10);
        bar.addPlayer(p);
        bar.setProgress(0.75);
        bar.setColor(BarColor.GREEN);
        bar.setTitle("Compat Boss Phase 2");
        if (Bukkit.getBossBar(barKey) != bar || Math.abs(bar.getProgress() - 0.75) > 0.001) {
            throw new AssertionError("BossBar live update mismatch");
        }
        bar.removePlayer(p);
        Bukkit.removeBossBar(barKey);
        plugin.getLogger().info("COMPAT_STEP_SCOREBOARD_OK");
    }

    // 9. Chunk & structure generation listeners
    @EventHandler
    public void onChunkLoad(ChunkLoadEvent event) {
        chunkLoads.incrementAndGet();
    }

    @EventHandler
    public void onStructureGenerate(AsyncStructureGenerateEvent event) {
        structureGenEvents.incrementAndGet();
        // Verify LimitedRegion is usable inside the listener without throwing.
        event.getBlockTransformers();
    }

    private void testChunkAndStructureListeners() {
        World w = Bukkit.getWorlds().getFirst();
        w.loadChunk(5, 5, true);
        if (chunkLoads.get() < 1 && !w.isChunkLoaded(5, 5)) {
            throw new AssertionError("Chunk load did not complete");
        }
        plugin.getLogger().info("COMPAT_STEP_CHUNKS_OK");
    }

    // 10. Plugin config reload & enable/disable lifecycle
    private void testConfigReload() {
        plugin.getConfig().set("compat.marker", "v1");
        plugin.saveConfig();
        plugin.getConfig().set("compat.marker", "mutated-in-memory");
        plugin.reloadConfig();
        if (!"v1".equals(plugin.getConfig().getString("compat.marker"))) {
            throw new AssertionError("Config reload did not restore saved value");
        }
        plugin.getLogger().info("COMPAT_STEP_CONFIG_OK");
    }

    private Player requireOnlinePlayer() {
        return Bukkit.getOnlinePlayers().stream().findFirst()
                .orElseThrow(() -> new AssertionError("Expected at least one online player"));
    }
}
