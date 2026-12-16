package dev.composter.bridge;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.Map;

/**
 * Prints how many abstract API methods each implemented interface has and how many the bridge
 * really implements (the rest throw {@link UnsupportedOperationException}).
 * Run: {@code java -cp "composter-bridge.jar;libs/*" dev.composter.bridge.Coverage}.
 */
public final class Coverage {
    private static final Map<String, Class<?>> IMPLEMENTATIONS = Map.ofEntries(
            Map.entry("org.bukkit.Server", McsServer.class),
            Map.entry("org.bukkit.World", McsWorld.class),
            Map.entry("org.bukkit.entity.Player", McsPlayer.class),
            Map.entry("org.bukkit.block.Block", McsBlock.class),
            Map.entry("org.bukkit.block.BlockState", McsBlockState.class),
            Map.entry("org.bukkit.command.ConsoleCommandSender", McsConsole.class),
            Map.entry("org.bukkit.UnsafeValues", McsUnsafe.class),
            Map.entry("org.bukkit.scheduler.BukkitScheduler", McsScheduler.class),
            Map.entry("org.bukkit.scheduler.BukkitTask", McsTask.class),
            Map.entry("org.bukkit.entity.Item", McsItem.class),
            Map.entry("org.bukkit.inventory.ItemFactory", McsItemFactory.class),
            Map.entry("org.bukkit.inventory.meta.Damageable", McsItemMeta.class),
            Map.entry("org.bukkit.inventory.Inventory", McsInventory.class),
            Map.entry("org.bukkit.inventory.PlayerInventory", McsPlayerInventory.class),
            Map.entry("org.bukkit.inventory.CraftingInventory", McsCraftInventory.class),
            Map.entry("org.bukkit.inventory.InventoryView", McsInventoryView.class),
            Map.entry("org.bukkit.OfflinePlayer", McsOfflinePlayer.class),
            Map.entry("org.bukkit.scoreboard.ScoreboardManager", McsScoreboardManager.class),
            Map.entry("org.bukkit.scoreboard.Scoreboard", McsScoreboard.class),
            Map.entry("org.bukkit.scoreboard.Objective", McsObjective.class),
            Map.entry("org.bukkit.scoreboard.Score", McsScore.class),
            Map.entry("org.bukkit.scoreboard.Team", McsTeam.class));

    private Coverage() {}

    public static void main(String[] args) throws Exception {
        try (BufferedReader r = new BufferedReader(new InputStreamReader(
                Coverage.class.getResourceAsStream("/stubs.tsv"), StandardCharsets.UTF_8))) {
            String line;
            int totalAll = 0;
            int doneAll = 0;
            System.out.printf("%-48s %8s %12s%n", "interface", "methods", "implemented");
            while ((line = r.readLine()) != null) {
                String[] f = line.split("\t");
                Class<?> stub = Class.forName(f[1]);
                Class<?> impl = IMPLEMENTATIONS.get(f[0]);
                int total = Integer.parseInt(f[2]);
                int done = 0;
                for (Method m : stub.getDeclaredMethods()) {
                    if (m.isSynthetic() || m.isBridge()) continue;
                    if (overridden(impl, stub, m)) done++;
                }
                totalAll += total;
                doneAll += done;
                System.out.printf("%-48s %8d %12d%n", f[0], total, done);
            }
            System.out.printf("%-48s %8d %12d%n", "total", totalAll, doneAll);
        }
    }

    private static boolean overridden(Class<?> impl, Class<?> stub, Method m) {
        for (Class<?> c = impl; c != null && c != stub; c = c.getSuperclass()) {
            for (Method d : c.getDeclaredMethods()) {
                if (d.isSynthetic() || d.isBridge()) continue;
                if (d.getName().equals(m.getName())
                        && Arrays.equals(d.getParameterTypes(), m.getParameterTypes())) {
                    return true;
                }
            }
        }
        return false;
    }
}
