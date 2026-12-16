package dev.composter.testplugin;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Item;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockDispenseLootEvent;
import org.bukkit.event.block.VaultDisplayItemEvent;
import org.bukkit.event.entity.TrialSpawnerSpawnEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.plugin.java.JavaPlugin;

/**
 * Exercises {@code TrialSpawnerSpawnEvent}, {@code BlockDispenseLootEvent} and {@code VaultDisplayItemEvent} and the
 * {@code TrialSpawner} / {@code Vault} block states through the public Bukkit API. Driven by
 * {@code /trialvault <step>}; every step reports "trialvault ... verified" or "trialvault ... FAILED ...".
 */
final class TrialVaultProbe implements Listener {
    private final JavaPlugin plugin;
    private final List<String> log = new ArrayList<>();
    private boolean registered;
    private boolean veto = true;
    private int vetoed;
    private int displays;

    TrialVaultProbe(JavaPlugin plugin) {
        this.plugin = plugin;
    }

    @EventHandler
    public void onSpawn(TrialSpawnerSpawnEvent e) {
        var state = (org.bukkit.block.TrialSpawner) e.getTrialSpawner().getBlock().getState();
        log.add("spawn " + e.getEntityType() + " range=" + state.getRequiredPlayerRange() + " ominous=" + state.isOminous()
                + " tracking=" + state.getTrackedPlayers().size());
        if (veto) {
            vetoed++;
            e.setCancelled(true);
        }
    }

    @EventHandler
    public void onLoot(BlockDispenseLootEvent e) {
        log.add("loot " + e.getBlock().getType() + " " + (e.getPlayer() == null ? "-" : e.getPlayer().getName()) + " " + e.getDispensedLoot().size());
        if (e.getBlock().getType() == Material.VAULT) e.setDispensedLoot(List.of(new ItemStack(Material.DIAMOND, 3)));
    }

    @EventHandler
    public void onDisplay(VaultDisplayItemEvent e) {
        displays++;
    }

    void run(CommandSender sender, String[] args) {
        String step = args.length == 0 ? "" : args[0];
        World world = Bukkit.getWorlds().getFirst();
        try {
            switch (step) {
                case "register" -> {
                    if (!registered) Bukkit.getPluginManager().registerEvents(this, plugin);
                    registered = true;
                    sender.sendMessage("trialvault registered");
                }
                case "setup" -> {
                    world.getBlockAt(3, -60, 0).setType(Material.TRIAL_SPAWNER);
                    world.getBlockAt(3, -60, 2).setType(Material.VAULT);
                    var vault = (org.bukkit.block.Vault) world.getBlockAt(3, -60, 2).getState();
                    boolean ok = vault.getActivationRange() == 4.0 && vault.getDeactivationRange() == 4.5
                            && vault.getKeyItem().getType() == Material.TRIAL_KEY;
                    var trial = (org.bukkit.block.TrialSpawner) world.getBlockAt(3, -60, 0).getState();
                    ok &= trial.getRequiredPlayerRange() == 14 && trial.getCooldownLength() == 36000 && !trial.isOminous();
                    sender.sendMessage(ok ? "trialvault setup done" : "trialvault FAILED states " + vault.getKeyItem() + " " + trial.getCooldownLength());
                }
                case "spawn" -> {
                    // The egg configured a zombie spawner: the first spawns are vetoed (and tried again), then let one through.
                    Bukkit.getScheduler().runTaskLater(plugin, () -> {
                        boolean retried = vetoed >= 2 && log.stream().allMatch(l -> l.startsWith("spawn ZOMBIE range=14 ominous=false"));
                        veto = false;
                        Bukkit.getScheduler().runTaskLater(plugin, () -> {
                            boolean zombies = world.getEntities().stream().anyMatch(en -> en.getType() == EntityType.ZOMBIE);
                            sender.sendMessage(retried && zombies ? "trialvault spawn verified"
                                    : "trialvault FAILED spawn retried=" + retried + " zombies=" + zombies + " " + log);
                        }, 60L);
                    }, 80L);
                }
                case "vault" -> Bukkit.getScheduler().runTaskLater(plugin, () -> {
                    int diamonds = 0;
                    for (Item item : world.getEntitiesByClass(Item.class)) {
                        if (item.getItemStack().getType() == Material.DIAMOND) diamonds += item.getItemStack().getAmount();
                    }
                    boolean named = log.stream().anyMatch(l -> l.startsWith("loot VAULT watcher"));
                    var vault = (org.bukkit.block.Vault) world.getBlockAt(3, -60, 2).getState();
                    boolean rewarded = vault.getRewardedPlayers().size() == 1;
                    sender.sendMessage(diamonds == 3 && named && rewarded && displays > 0 ? "trialvault vault verified"
                            : "trialvault FAILED vault diamonds=" + diamonds + " named=" + named + " rewarded=" + rewarded
                            + " displays=" + displays + " " + log);
                }, 200L);
                default -> sender.sendMessage("trialvault FAILED unknown step " + step);
            }
        } catch (Throwable t) {
            plugin.getLogger().severe("trialvault FAILED: " + t);
            sender.sendMessage("trialvault FAILED " + t);
        }
    }
}
