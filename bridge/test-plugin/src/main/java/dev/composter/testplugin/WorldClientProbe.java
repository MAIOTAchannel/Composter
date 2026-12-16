package dev.composter.testplugin;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Bukkit;
import org.bukkit.GameEvent;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.World;
import org.bukkit.block.Chest;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Item;
import org.bukkit.entity.Player;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.player.PlayerChangedMainHandEvent;
import org.bukkit.event.player.PlayerExpCooldownChangeEvent;
import org.bukkit.event.player.PlayerHideEntityEvent;
import org.bukkit.event.player.PlayerInputEvent;
import org.bukkit.event.player.PlayerRecipeBookClickEvent;
import org.bukkit.event.player.PlayerRecipeBookSettingsChangeEvent;
import org.bukkit.event.player.PlayerRegisterChannelEvent;
import org.bukkit.event.player.PlayerShowEntityEvent;
import org.bukkit.event.player.PlayerUnregisterChannelEvent;
import org.bukkit.event.player.PlayerVelocityEvent;
import org.bukkit.event.vehicle.VehicleUpdateEvent;
import org.bukkit.event.world.ChunkLoadEvent;
import org.bukkit.event.world.ChunkPopulateEvent;
import org.bukkit.event.world.GenericGameEvent;
import org.bukkit.event.world.LootGenerateEvent;
import org.bukkit.event.world.TimeSkipEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.ShapelessRecipe;
import org.bukkit.plugin.java.JavaPlugin;
import org.bukkit.util.Vector;

/**
 * Exercises the world and client-report events through the public Bukkit API only. Driven by
 * {@code /wcprobe <step>}; every check reports "wcprobe ... verified" or "wcprobe ... FAILED ..." in the console.
 */
final class WorldClientProbe implements Listener {
    private final JavaPlugin plugin;
    private final List<String> log = new ArrayList<>();
    private boolean registered;
    private boolean cancelTime;
    private long timeMark;
    private int vehicleUpdates;

    WorldClientProbe(JavaPlugin plugin) {
        this.plugin = plugin;
    }

    // ---- listeners ---------------------------------------------------------------------------------------

    @EventHandler
    public void onTimeSkip(TimeSkipEvent e) {
        log.add("time " + e.getSkipReason() + " " + e.getSkipAmount());
        if (cancelTime) e.setCancelled(true);
        else if (e.getSkipReason() == TimeSkipEvent.SkipReason.COMMAND && e.getSkipAmount() == 100) e.setSkipAmount(40);
    }

    @EventHandler
    public void onMainHand(PlayerChangedMainHandEvent e) {
        log.add("hand " + e.getMainHand() + " now=" + e.getPlayer().getMainHand());
    }

    @EventHandler
    public void onInput(PlayerInputEvent e) {
        var i = e.getInput();
        log.add("input forward=" + i.isForward() + " sneak=" + i.isSneak() + " jump=" + i.isJump() + " sprint=" + i.isSprint());
    }

    @EventHandler
    public void onRegister(PlayerRegisterChannelEvent e) {
        log.add("channel+ " + e.getChannel() + " listening=" + e.getPlayer().getListeningPluginChannels());
    }

    @EventHandler
    public void onUnregister(PlayerUnregisterChannelEvent e) {
        log.add("channel- " + e.getChannel() + " listening=" + e.getPlayer().getListeningPluginChannels());
    }

    @EventHandler
    public void onRecipeClick(PlayerRecipeBookClickEvent e) {
        log.add("recipe " + ((org.bukkit.Keyed) e.getRecipe()).getKey() + " shift=" + e.isShiftClick());
    }

    @EventHandler
    public void onRecipeSettings(PlayerRecipeBookSettingsChangeEvent e) {
        log.add("book " + e.getRecipeBookType() + " open=" + e.isOpen() + " filtering=" + e.isFiltering());
    }

    @EventHandler
    public void onVelocity(PlayerVelocityEvent e) {
        log.add("velocity " + e.getVelocity().getY());
        // Pushes upward are doubled, sideways ones are refused.
        if (e.getVelocity().getX() != 0) e.setCancelled(true);
        else e.setVelocity(e.getVelocity().multiply(2));
    }

    @EventHandler
    public void onLoot(LootGenerateEvent e) {
        log.add("loot " + e.getLootTable().getKey() + " items=" + e.getLoot().size()
                + " plugin=" + e.isPlugin() + " by=" + (e.getEntity() == null ? "-" : e.getEntity().getName()) + " holder=" + e.getInventoryHolder().getClass().getSimpleName());
        e.setLoot(List.of(new ItemStack(Material.DIAMOND, 5)));
    }

    @EventHandler
    public void onChunkPopulate(ChunkPopulateEvent e) {
        log.add("populate " + e.getChunk().getX() + "," + e.getChunk().getZ());
    }

    @EventHandler
    public void onChunkLoad(ChunkLoadEvent e) {
        if (e.getChunk().getX() >= 50) log.add("load " + e.getChunk().getX() + "," + e.getChunk().getZ() + " new=" + e.isNewChunk());
    }

    @EventHandler
    public void onGameEvent(GenericGameEvent e) {
        if (e.getEvent() == GameEvent.BLOCK_DESTROY) log.add("game BLOCK_DESTROY " + e.getLocation().getBlockX() + " radius=" + e.getRadius()
                + " by=" + (e.getEntity() == null ? "-" : e.getEntity().getName()));
    }

    @EventHandler
    public void onExpCooldown(PlayerExpCooldownChangeEvent e) {
        log.add("exp " + e.getReason() + " " + e.getNewCooldown());
        e.setNewCooldown(6);
    }

    @EventHandler
    public void onHide(PlayerHideEntityEvent e) {
        log.add("hide " + e.getEntity().getType());
    }

    @EventHandler
    public void onShow(PlayerShowEntityEvent e) {
        log.add("show " + e.getEntity().getType());
    }

    @EventHandler
    public void onBreak(org.bukkit.event.block.BlockBreakEvent e) {
        // Coal ore pays 0 to 2 points by chance; make sure an orb appears.
        if (e.getBlock().getType() == Material.COAL_ORE) e.setExpToDrop(13);
    }

    @EventHandler
    public void onVehicleUpdate(VehicleUpdateEvent e) {
        vehicleUpdates++;
    }

    // ---- steps -------------------------------------------------------------------------------------------

    private boolean has(String prefix) {
        return log.stream().anyMatch(l -> l.startsWith(prefix));
    }

    private void report(CommandSender sender, String name, boolean ok) {
        sender.sendMessage(ok ? "wcprobe " + name + " verified" : "wcprobe " + name + " FAILED " + log);
    }

    void run(CommandSender sender, String[] args) {
        String step = args.length == 0 ? "" : args[0];
        World world = Bukkit.getWorlds().getFirst();
        try {
            switch (step) {
                case "register" -> {
                    if (!registered) Bukkit.getPluginManager().registerEvents(this, plugin);
                    registered = true;
                    // The recipe the recipe book click names.
                    Bukkit.addRecipe(new ShapelessRecipe(new NamespacedKey(plugin, "probe"), new ItemStack(Material.STICK)).addIngredient(Material.OAK_PLANKS));
                    sender.sendMessage("wcprobe registered");
                }
                case "client-check" -> report(sender, "client",
                        has("hand LEFT now=LEFT") && has("input forward=true sneak=true jump=false sprint=true")
                                && has("channel+ mcs:probe listening=[mcs:probe]") && has("channel- mcs:probe listening=[]")
                                && has("recipe mcstestplugin:probe shift=true")
                                && has("book CRAFTING open=true filtering=false"));
                case "time-mark" -> {
                    timeMark = world.getFullTime();
                    log.clear();
                    sender.sendMessage("wcprobe time-mark done");
                }
                case "time-check" -> {
                    long delta = world.getFullTime() - timeMark;
                    // /time add 100 was shortened to 40 (plus the few ticks that passed), the cancelled one did nothing.
                    report(sender, "time", has("time COMMAND 100") && has("time COMMAND 500") && delta >= 40 && delta < 100);
                }
                case "time-cancel" -> {
                    cancelTime = true;
                    sender.sendMessage("wcprobe time-cancel done");
                }
                case "velocity" -> {
                    log.clear();
                    Player p = Bukkit.getPlayer("walker");
                    p.setVelocity(new Vector(0, 1, 0));
                    p.setVelocity(new Vector(1, 0, 0));
                    sender.sendMessage("wcprobe velocity sent");
                }
                case "velocity-check" -> report(sender, "velocity", has("velocity 1.0") && has("velocity 0.0"));
                case "chunk" -> {
                    log.clear();
                    world.loadChunk(60, 60, true);
                    boolean ok = log.indexOf("populate 60,60") >= 0 && log.indexOf("load 60,60 new=true") > log.indexOf("populate 60,60");
                    report(sender, "chunk", ok);
                }
                case "loot-setup" -> {
                    log.clear();
                    world.getBlockAt(2, -60, 3).setType(Material.CHEST);
                    sender.sendMessage("wcprobe loot-setup done");
                }
                case "loot-fill" -> {
                    // LootTable.fillInventory announces a LootGenerateEvent (isPlugin).
                    Chest chest = (Chest) world.getBlockAt(2, -60, 3).getState();
                    var table = Bukkit.getLootTable(NamespacedKey.minecraft("chests/simple_dungeon"));
                    table.fillInventory(chest.getBlockInventory(), new java.util.Random(1),
                            new org.bukkit.loot.LootContext.Builder(chest.getLocation()).build());
                    sender.sendMessage("wcprobe loot-fill done");
                }
                case "loot-check" -> {
                    Chest chest = (Chest) world.getBlockAt(2, -60, 3).getState();
                    int diamonds = 0;
                    int others = 0;
                    for (ItemStack item : chest.getBlockInventory().getContents()) {
                        if (item == null) continue;
                        if (item.getType() == Material.DIAMOND) diamonds += item.getAmount();
                        else others++;
                    }
                    report(sender, "loot", has("loot minecraft:chests/simple_dungeon items=") && log.stream().anyMatch(l -> l.contains(" plugin=true ")) && diamonds == 5 && others == 0);
                }
                case "dig-setup" -> {
                    log.clear();
                    world.getBlockAt(3, -60, 0).setType(Material.DIRT);
                    sender.sendMessage("wcprobe dig-setup done");
                }
                case "dig-check" -> report(sender, "game-event", has("game BLOCK_DESTROY 3 radius=16 by=walker"));
                case "hide" -> {
                    log.clear();
                    Player p = Bukkit.getPlayer("walker");
                    Item item = world.dropItem(p.getLocation().add(2, 0, 2), new ItemStack(Material.STICK));
                    p.hideEntity(plugin, item);
                    p.hideEntity(plugin, item);
                    boolean hidden = !p.canSee((Entity) item);
                    p.showEntity(plugin, item);
                    report(sender, "hide", hidden && p.canSee((Entity) item) && log.equals(List.of("hide ITEM", "show ITEM")));
                }
                case "vehicle-mark" -> {
                    vehicleUpdates = 0;
                    sender.sendMessage("wcprobe vehicle-mark done");
                }
                case "vehicle-check" -> report(sender, "vehicle", vehicleUpdates >= 2);
                case "coal-setup" -> {
                    // Mining the ore pays experience: its orb is collected by the player (the cooldown event).
                    log.clear();
                    world.getBlockAt(5, -60, 0).setType(Material.COAL_ORE);
                    Bukkit.getPlayer("walker").getInventory().setItemInMainHand(new ItemStack(Material.DIAMOND_PICKAXE));
                    sender.sendMessage("wcprobe coal-setup done");
                }
                case "exp-check" -> report(sender, "exp", has("exp PICKUP_ORB 2"));
                case "exp-plugin" -> {
                    log.clear();
                    Bukkit.getPlayer("walker").setExpCooldown(1);
                    report(sender, "exp-plugin", has("exp PLUGIN 1") && Bukkit.getPlayer("walker").getExpCooldown() == 6);
                }
                default -> sender.sendMessage("wcprobe FAILED unknown step " + step);
            }
        } catch (Throwable t) {
            plugin.getLogger().severe("wcprobe FAILED: " + t);
            sender.sendMessage("wcprobe FAILED " + t);
        }
    }
}
