package dev.composter.testplugin;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.Item;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockDropItemEvent;
import org.bukkit.event.block.BlockPhysicsEvent;
import org.bukkit.event.block.BlockPistonExtendEvent;
import org.bukkit.event.block.BlockPistonRetractEvent;
import org.bukkit.event.block.BlockRedstoneEvent;
import org.bukkit.plugin.java.JavaPlugin;

/**
 * Exercises the hot block events (pistons, redstone, physics, block drops, break experience) through the public
 * Bukkit API only. Driven by {@code /blockevents <step>}; every step reports "blockevents ... verified" or
 * "blockevents ... FAILED ..." in the console.
 */
final class BlockEventsProbe implements Listener {
    private final JavaPlugin plugin;
    private final List<String> log = new ArrayList<>();
    private boolean vetoPistons = true;
    private int physics;
    private int redstone;
    private boolean registered;

    BlockEventsProbe(JavaPlugin plugin) {
        this.plugin = plugin;
    }

    @EventHandler
    public void onExtend(BlockPistonExtendEvent e) {
        log.add("extend " + e.getDirection() + " " + e.getBlocks().size() + " sticky=" + e.isSticky() + " first="
                + (e.getBlocks().isEmpty() ? "-" : e.getBlocks().get(0).getType()));
        if (vetoPistons) e.setCancelled(true);
    }

    @EventHandler
    public void onRetract(BlockPistonRetractEvent e) {
        log.add("retract " + e.getDirection() + " " + e.getBlocks().size());
    }

    @EventHandler
    public void onPhysics(BlockPhysicsEvent e) {
        physics++;
    }

    @EventHandler
    public void onRedstone(BlockRedstoneEvent e) {
        redstone++;
        log.add("redstone " + e.getBlock().getType() + " " + e.getOldCurrent() + "->" + e.getNewCurrent());
        // A lamp only lights when the plugin lets the current through.
        if (e.getBlock().getType() == Material.REDSTONE_LAMP && vetoPistons) e.setNewCurrent(e.getOldCurrent());
    }

    @EventHandler
    public void onBreak(BlockBreakEvent e) {
        if (e.getBlock().getType() == Material.COAL_ORE) {
            log.add("break exp " + e.getExpToDrop());
            e.setExpToDrop(13);
        }
    }

    @EventHandler
    public void onDrops(BlockDropItemEvent e) {
        log.add("drops " + e.getBlockState().getType() + " " + e.getItems().size() + " " + e.getPlayer().getName());
        // Block (x = 3) loses its drops, block (x = 4) keeps them but doubled.
        if (e.getBlock().getX() == 3) {
            e.getItems().clear();
        } else {
            for (Item item : e.getItems()) item.getItemStack().setAmount(item.getItemStack().getAmount() * 2);
        }
    }

    void run(CommandSender sender, String[] args) {
        String step = args.length == 0 ? "" : args[0];
        World world = Bukkit.getWorlds().getFirst();
        try {
            switch (step) {
                case "register" -> {
                    if (!registered) Bukkit.getPluginManager().registerEvents(this, plugin);
                    registered = true;
                    sender.sendMessage("blockevents registered");
                }
                case "piston" -> piston(sender, world);
                case "lamp-setup" -> lampSetup(sender, world);
                case "lamp-veto" -> {
                    vetoPistons = args.length > 1 && args[1].equals("on");
                    sender.sendMessage("blockevents veto " + vetoPistons);
                }
                case "lamp-dark" -> lampCheck(sender, world, false);
                case "lamp-lit" -> lampCheck(sender, world, true);
                case "break-setup" -> {
                    world.getBlockAt(3, -60, 0).setType(Material.DIRT);
                    world.getBlockAt(4, -60, 0).setType(Material.DIRT);
                    world.getBlockAt(5, -60, 0).setType(Material.COAL_ORE);
                    // A pickaxe, so the ore is mined with the right tool (it then pays experience and drops coal).
                    Bukkit.getPlayer("digger").getInventory().setItemInMainHand(new org.bukkit.inventory.ItemStack(Material.DIAMOND_PICKAXE));
                    sender.sendMessage("blockevents break-setup done");
                }
                case "break-check" -> {
                    int dirt = 0;
                    int stray = 0;
                    for (org.bukkit.entity.Entity entity : world.getEntities()) {
                        if (entity instanceof Item item) {
                            if (item.getItemStack().getType() == Material.DIRT) dirt += item.getItemStack().getAmount();
                            else stray++;
                        }
                    }
                    // x = 3 lost its drop, x = 4 dropped one dirt doubled to two; the ore reached the plugin with no experience.
                    boolean ok = dirt == 2 && log.stream().anyMatch(l -> l.startsWith("drops DIRT 1 "))
                            && log.stream().anyMatch(l -> l.startsWith("break exp ")) && log.stream().anyMatch(l -> l.startsWith("drops COAL_ORE 1 "));
                    sender.sendMessage(ok ? "blockevents drops verified"
                            : "blockevents drops FAILED dirt=" + dirt + " stray=" + stray + " " + log);
                }
                case "counts" -> sender.sendMessage((physics > 0 && redstone > 0 ? "blockevents counts verified" : "blockevents counts FAILED physics="
                        + physics + " redstone=" + redstone));
                default -> sender.sendMessage("blockevents FAILED unknown step " + step);
            }
        } catch (Throwable t) {
            plugin.getLogger().severe("blockevents FAILED: " + t);
            sender.sendMessage("blockevents FAILED " + t);
        }
    }

    private void piston(CommandSender sender, World world) {
        log.clear();
        vetoPistons = true;
        Block base = world.getBlockAt(8, -60, 8);
        base.setBlockData(Bukkit.createBlockData("minecraft:piston[facing=east]"));
        world.getBlockAt(9, -60, 8).setType(Material.STONE);
        Block power = world.getBlockAt(7, -60, 8);
        power.setType(Material.REDSTONE_BLOCK);
        Bukkit.getScheduler().runTaskLater(plugin, () -> {
            try {
                boolean extended = base.getBlockData().getAsString().contains("extended=true");
                boolean vetoed = !extended && world.getBlockAt(9, -60, 8).getType() == Material.STONE
                        && log.stream().anyMatch(l -> l.equals("extend EAST 1 sticky=false first=STONE"));
                if (!vetoed) {
                    sender.sendMessage("blockevents piston FAILED veto " + log + " extended=" + extended);
                    return;
                }
                vetoPistons = false;
                power.setType(Material.AIR);
                Bukkit.getScheduler().runTaskLater(plugin, () -> power.setType(Material.REDSTONE_BLOCK), 2L);
                Bukkit.getScheduler().runTaskLater(plugin, () -> {
                    boolean done = base.getBlockData().getAsString().contains("extended=true");
                    boolean moved = done && world.getBlockAt(10, -60, 8).getType() == Material.STONE
                            && world.getBlockAt(9, -60, 8).getType() == Material.PISTON_HEAD;
                    sender.sendMessage(moved ? "blockevents piston verified"
                            : "blockevents piston FAILED move " + log + " extended=" + done + " at10="
                                    + world.getBlockAt(10, -60, 8).getType());
                }, 12L);
            } catch (Throwable t) {
                sender.sendMessage("blockevents piston FAILED " + t);
            }
        }, 6L);
    }

    /** A lever next to a lamp; the test then pulls the lever as a player (events fire for player-driven changes). */
    private void lampSetup(CommandSender sender, World world) {
        log.clear();
        vetoPistons = true;
        world.getBlockAt(3, -60, 2).setType(Material.REDSTONE_LAMP);
        world.getBlockAt(2, -60, 2).setBlockData(Bukkit.createBlockData("minecraft:lever[face=floor,facing=north,powered=false]"));
        sender.sendMessage("blockevents lamp-setup done");
    }

    private void lampCheck(CommandSender sender, World world, boolean lit) {
        boolean now = world.getBlockAt(3, -60, 2).getBlockData().getAsString().contains("lit=true");
        boolean lever = world.getBlockAt(2, -60, 2).getBlockData().getAsString().contains("powered=true");
        boolean seen = log.contains("redstone LEVER 0->15") && log.contains("redstone REDSTONE_LAMP 0->15");
        sender.sendMessage(now == lit && seen && lever ? "blockevents lamp " + (lit ? "lit" : "dark") + " verified"
                : "blockevents lamp FAILED lit=" + now + " lever=" + lever + " " + log);
    }
}