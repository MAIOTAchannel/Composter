package dev.composter.testplugin;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Bukkit;
import org.bukkit.Difficulty;
import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.Player;
import org.bukkit.entity.Zombie;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockBrushEvent;
import org.bukkit.event.entity.EntityBreakDoorEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.plugin.java.JavaPlugin;

/**
 * Exercises two of the vanilla behaviours the core gained, through the public Bukkit API only: a player brushing
 * suspicious sand ({@code BlockBrushEvent}) and a zombie battering down a door on Hard
 * ({@code EntityBreakDoorEvent}). Driven by {@code /behaviours <step>}; every step reports "behaviours ... verified"
 * or "behaviours ... FAILED ..." in the console.
 */
final class BehaviourProbe implements Listener {
    private final JavaPlugin plugin;
    private final List<String> log = new ArrayList<>();
    private boolean registered;

    BehaviourProbe(JavaPlugin plugin) {
        this.plugin = plugin;
    }

    @EventHandler
    public void onBrush(BlockBrushEvent e) {
        log.add("brush " + e.getBlock().getType() + "->" + e.getNewState().getType());
    }

    @EventHandler
    public void onDoor(EntityBreakDoorEvent e) {
        log.add("door " + e.getEntityType() + " " + e.getBlock().getType());
    }

    void run(CommandSender sender, String[] args) {
        World world = Bukkit.getWorlds().getFirst();
        String step = args.length == 0 ? "" : args[0];
        switch (step) {
            case "register" -> {
                if (!registered) Bukkit.getPluginManager().registerEvents(this, plugin);
                registered = true;
                sender.sendMessage("behaviours registered");
            }
            case "brush-setup" -> {
                log.clear();
                Player p = Bukkit.getPlayerExact("brusher");
                if (p == null) {
                    sender.sendMessage("behaviours brush FAILED no player");
                    return;
                }
                p.setGameMode(GameMode.SURVIVAL);
                world.getBlockAt(6, -61, 6).setType(Material.SUSPICIOUS_SAND);
                p.teleport(new Location(world, 6.5, -60, 6.5, 0f, 90f));
                p.getInventory().setItemInMainHand(new ItemStack(Material.BRUSH));
                sender.sendMessage("behaviours brush-setup done");
            }
            case "brush-check" -> {
                boolean ok = world.getBlockAt(6, -61, 6).getType() == Material.SAND
                        && log.stream().anyMatch(s -> s.equals("brush SUSPICIOUS_SAND->SAND"));
                sender.sendMessage(ok ? "behaviours brush verified" : "behaviours brush FAILED " + log + " "
                        + world.getBlockAt(6, -61, 6).getType());
            }
            case "door-setup" -> {
                log.clear();
                world.setDifficulty(Difficulty.HARD);
                world.setTime(18000);
                for (int z = -10; z <= 30; z++) for (int y = -61; y <= -57; y++) {
                    world.getBlockAt(40, y, z).setType(Material.STONE);
                }
                world.getBlockAt(40, -60, 8).setBlockData(Bukkit.createBlockData(
                        "minecraft:oak_door[facing=east,half=lower,hinge=left,open=false,powered=false]"));
                world.getBlockAt(40, -59, 8).setBlockData(Bukkit.createBlockData(
                        "minecraft:oak_door[facing=east,half=upper,hinge=left,open=false,powered=false]"));
                Player p = Bukkit.getPlayerExact("brusher");
                if (p != null) p.teleport(new Location(world, 44.5, -60, 8.5));
                Zombie z = world.spawn(new Location(world, 36.5, -60, 8.5), Zombie.class);
                z.setCanBreakDoors(true);
                z.setRemoveWhenFarAway(false);
                sender.sendMessage("behaviours door-setup done");
            }
            case "door-check" -> {
                boolean ok = world.getBlockAt(40, -60, 8).getType() == Material.AIR
                        && log.stream().anyMatch(s -> s.startsWith("door ZOMBIE"));
                sender.sendMessage(ok ? "behaviours door verified" : "behaviours door FAILED " + log + " "
                        + world.getBlockAt(40, -60, 8).getType());
            }
            default -> sender.sendMessage("behaviours FAILED unknown step " + step);
        }
    }
}
