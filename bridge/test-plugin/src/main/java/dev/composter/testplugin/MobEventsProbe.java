package dev.composter.testplugin;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Item;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.entity.EnderDragonChangePhaseEvent;
import org.bukkit.event.entity.EntityCombustByBlockEvent;
import org.bukkit.event.entity.EntityInteractEvent;
import org.bukkit.event.entity.PiglinBarterEvent;
import org.bukkit.event.entity.StriderTemperatureChangeEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.plugin.java.JavaPlugin;

/**
 * Exercises the mob events of the native core through the public Bukkit API: a strider shivering on land, a pig on a
 * pressure plate and in a fire block (dragon phase and barter are covered by core and bridge unit tests). Driven by
 * {@code /mobevents}; reports "mob events verified" or "mob events FAILED ..." in the console.
 */
final class MobEventsProbe implements Listener {
    private final JavaPlugin plugin;
    private final List<String> log = new ArrayList<>();

    MobEventsProbe(JavaPlugin plugin) {
        this.plugin = plugin;
        Bukkit.getPluginManager().registerEvents(this, plugin);
    }

    @EventHandler
    public void strider(StriderTemperatureChangeEvent e) {
        log.add("strider:" + e.isShivering());
    }

    @EventHandler
    public void interact(EntityInteractEvent e) {
        log.add("interact:" + e.getEntityType() + ":" + e.getBlock().getType());
    }

    @EventHandler
    public void combust(EntityCombustByBlockEvent e) {
        log.add("combust:" + e.getEntityType() + ":" + e.getCombuster().getType());
    }

    @EventHandler
    public void phase(EnderDragonChangePhaseEvent e) {
        log.add("phase:" + e.getNewPhase());
    }

    @EventHandler
    public void barter(PiglinBarterEvent e) {
        log.add("barter:" + e.getInput().getType());
        e.getOutcome().clear();
        e.getOutcome().add(new ItemStack(Material.DIAMOND, 3));
    }

    void run(CommandSender sender) {
        World world = Bukkit.getWorlds().getFirst();
        log.clear();
        world.setDifficulty(org.bukkit.Difficulty.NORMAL);
        Location base = world.getSpawnLocation().add(8, 0, -8);
        int y = world.getHighestBlockYAt(base) + 1;
        Location at = new Location(world, base.getBlockX() + 0.5, y, base.getBlockZ() + 0.5);
        for (int cx = -1; cx <= 1; cx++) for (int cz = -1; cz <= 1; cz++) {
            int px = (at.getBlockX() >> 4) + cx, pz = (at.getBlockZ() >> 4) + cz;
            world.getChunkAt(px, pz).load(true);
            world.addPluginChunkTicket(px, pz, plugin);
        }
        world.spawn(at.clone().add(0, 0, 0), org.bukkit.entity.Strider.class);
        Location plate = at.clone().add(3, 0, 0);
        plate.getBlock().setType(Material.STONE_PRESSURE_PLATE);
        world.spawnEntity(plate.clone().add(0.5, 0, 0.5), EntityType.PIG);
        Location fire = at.clone().add(0, 0, 3);
        fire.clone().add(0, -1, 0).getBlock().setType(Material.NETHERRACK);
        fire.getBlock().setType(Material.FIRE);
        world.spawnEntity(fire.clone().add(0.5, 0, 0.5), EntityType.PIG);
        Bukkit.getScheduler().runTaskLater(plugin, () -> {
            boolean ok = log.contains("strider:true")
                    && log.contains("interact:PIG:STONE_PRESSURE_PLATE")
                    && log.stream().anyMatch(s -> s.startsWith("combust:PIG:"));
            sender.sendMessage(ok ? "mob events verified" : "mob events FAILED " + log);
        }, 260L);
    }
}
