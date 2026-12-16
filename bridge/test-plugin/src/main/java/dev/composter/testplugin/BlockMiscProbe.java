package dev.composter.testplugin;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.command.CommandSender;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockFormEvent;
import org.bukkit.event.block.FluidLevelChangeEvent;
import org.bukkit.event.block.SpongeAbsorbEvent;
import org.bukkit.event.block.TNTPrimeEvent;
import org.bukkit.event.inventory.FurnaceStartSmeltEvent;
import org.bukkit.event.inventory.HopperInventorySearchEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.plugin.java.JavaPlugin;

/**
 * Exercises the block and station events of {@code BlockMiscEvents} (TNT priming, sponges, fluid levels, hopper
 * searches, and furnace starts) through the public Bukkit API only. Driven by
 * {@code /blockmisc <step>}; every step reports "blockmisc ... verified" or "blockmisc ... FAILED ..." in the console.
 */
final class BlockMiscProbe implements Listener {
    private final JavaPlugin plugin;
    private final List<String> log = new ArrayList<>();
    private boolean registered;
    private boolean veto = true;
    private int fluid;
    private int forms;

    BlockMiscProbe(JavaPlugin plugin) {
        this.plugin = plugin;
    }

    @EventHandler
    public void onPrime(TNTPrimeEvent e) {
        log.add("prime " + e.getCause() + " " + e.getBlock().getType());
        if (veto) e.setCancelled(true);
    }

    @EventHandler
    public void onSponge(SpongeAbsorbEvent e) {
        log.add("sponge " + e.getBlocks().size());
        if (veto) e.setCancelled(true);
    }

    @EventHandler
    public void onFluid(FluidLevelChangeEvent e) {
        fluid++;
    }

    @EventHandler
    public void onForm(BlockFormEvent e) {
        forms++;
    }

    @EventHandler
    public void onHopper(HopperInventorySearchEvent e) {
        log.add("hopper " + e.getContainerType() + " " + e.getSearchBlock().getType());
        // The container above the hopper is replaced by the chest at (22, -60, 20).
        if (veto && e.getContainerType() == HopperInventorySearchEvent.ContainerType.SOURCE) {
            Block other = e.getBlock().getWorld().getBlockAt(22, -60, 20);
            if (other.getState() instanceof org.bukkit.inventory.InventoryHolder holder) e.setInventory(holder.getInventory());
        }
    }

    @EventHandler
    public void onSmelt(FurnaceStartSmeltEvent e) {
        log.add("smelt " + e.getSource().getType() + " " + e.getRecipe().getKey() + " " + e.getTotalCookTime());
        e.setTotalCookTime(50);
    }

    void run(CommandSender sender, String[] args) {
        String step = args.length == 0 ? "" : args[0];
        World world = Bukkit.getWorlds().getFirst();
        try {
            switch (step) {
                case "register" -> {
                    if (!registered) Bukkit.getPluginManager().registerEvents(this, plugin);
                    registered = true;
                    sender.sendMessage("blockmisc registered");
                }
                case "tnt" -> tnt(sender, world);
                case "tnt-check" -> tntCheck(sender, world);
                case "sponge" -> sponge(sender, world);
                case "sponge2" -> sponge2(sender, world);
                case "fluid" -> fluid(sender, world);
                case "hopper" -> hopper(sender, world);
                case "furnace" -> furnace(sender, world);
                default -> sender.sendMessage("blockmisc FAILED unknown step " + step);
            }
        } catch (Throwable t) {
            plugin.getLogger().severe("blockmisc FAILED: " + t);
            sender.sendMessage("blockmisc FAILED " + t);
        }
    }

    /**
     * Events that the core raises while the plugin itself changes blocks are not delivered (the core does not
     * re-enter the plugin), so every step starts something that the core finishes in later ticks, or that a
     * player does.
     */
    private void tnt(CommandSender sender, World world) {
        log.clear();
        veto = true;
        world.getBlockAt(1, -60, 2).setType(Material.TNT);
        world.getBlockAt(2, -60, 2).setBlockData(Bukkit.createBlockData("minecraft:lever[face=floor,facing=north,powered=false]"));
        sender.sendMessage("blockmisc tnt-setup done");
    }

    private void tntCheck(CommandSender sender, World world) {
        boolean kept = world.getBlockAt(1, -60, 2).getType() == Material.TNT && log.contains("prime REDSTONE TNT");
        sender.sendMessage(kept ? "blockmisc tnt verified" : "blockmisc tnt FAILED " + log + " " + world.getBlockAt(1, -60, 2).getType());
    }

    /** A sponge by a line of flowing water: the core's fluid ticks bring water next to it. */
    private void sponge(CommandSender sender, World world) {
        log.clear();
        veto = true;
        Block sponge = world.getBlockAt(23, -60, 14);
        sponge.setType(Material.SPONGE);
        world.getBlockAt(27, -60, 14).setType(Material.WATER);
        Bukkit.getScheduler().runTaskLater(plugin, () -> {
            boolean listed = log.stream().anyMatch(l -> l.startsWith("sponge ") && !l.equals("sponge 0"));
            sender.sendMessage(sponge.getType() == Material.SPONGE && listed ? "blockmisc sponge vetoed verified"
                    : "blockmisc sponge FAILED veto " + log + " " + sponge.getType());
        }, 80L);
    }

    private void sponge2(CommandSender sender, World world) {
        veto = false;
        Block sponge = world.getBlockAt(23, -60, 14);
        world.getBlockAt(23, -60, 18).setType(Material.WATER);
        Bukkit.getScheduler().runTaskLater(plugin, () -> sender.sendMessage(sponge.getType() == Material.WET_SPONGE
                ? "blockmisc sponge absorbed verified" : "blockmisc sponge FAILED absorb " + sponge.getType() + " " + log), 80L);
    }

    private void fluid(CommandSender sender, World world) {
        fluid = 0;
        Block source = world.getBlockAt(10, -60, 20);
        source.setType(Material.WATER);
        Bukkit.getScheduler().runTaskLater(plugin, () -> {
            source.setType(Material.AIR);
            Bukkit.getScheduler().runTaskLater(plugin, () -> sender.sendMessage(fluid > 0 ? "blockmisc fluid verified"
                    : "blockmisc fluid FAILED no level change was reported"), 40L);
        }, 40L);
    }

    private void hopper(CommandSender sender, World world) {
        log.clear();
        veto = true;
        Block hopper = world.getBlockAt(20, -60, 20);
        Block empty = world.getBlockAt(20, -59, 20);
        Block other = world.getBlockAt(22, -60, 20);
        hopper.setBlockData(Bukkit.createBlockData("minecraft:hopper[facing=down]"));
        empty.setType(Material.CHEST);
        other.setType(Material.CHEST);
        ((org.bukkit.inventory.InventoryHolder) other.getState()).getInventory().setItem(0, new ItemStack(Material.COBBLESTONE, 5));
        Bukkit.getScheduler().runTaskLater(plugin, () -> {
            int left = ((org.bukkit.inventory.InventoryHolder) other.getState()).getInventory().getItem(0) == null ? 0
                    : ((org.bukkit.inventory.InventoryHolder) other.getState()).getInventory().getItem(0).getAmount();
            boolean named = log.contains("hopper SOURCE CHEST");
            sender.sendMessage(left < 5 && named ? "blockmisc hopper verified" : "blockmisc hopper FAILED left=" + left + " " + log);
        }, 30L);
    }

    /** A chest feeds raw iron through a hopper into a furnace: the core puts it into the slot, which starts the smelting time. */
    private void furnace(CommandSender sender, World world) {
        log.clear();
        veto = false;
        world.getBlockAt(10, -60, 26).setType(Material.FURNACE);
        world.getBlockAt(10, -59, 26).setBlockData(Bukkit.createBlockData("minecraft:hopper[facing=down]"));
        Block chest = world.getBlockAt(10, -58, 26);
        chest.setType(Material.CHEST);
        ((org.bukkit.inventory.InventoryHolder) chest.getState()).getInventory().setItem(0, new ItemStack(Material.RAW_IRON, 2));
        Bukkit.getScheduler().runTaskLater(plugin, () -> sender.sendMessage(
                log.contains("smelt RAW_IRON minecraft:iron_ingot_from_smelting_raw_iron 200")
                        ? "blockmisc furnace verified" : "blockmisc furnace FAILED " + log), 30L);
    }
}
