package dev.composter.testplugin;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Bukkit;
import org.bukkit.NamespacedKey;
import org.bukkit.advancement.Advancement;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.Player;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.player.PlayerAdvancementCriterionGrantEvent;
import org.bukkit.event.player.PlayerAdvancementDoneEvent;
import org.bukkit.plugin.java.JavaPlugin;

/**
 * Exercises {@code PlayerAdvancementCriterionGrantEvent} through the public Bukkit API: a listener cancels the grant
 * of {@code minecraft:story/root}, which the console command {@code /advancement grant} (fired by the core) and
 * {@code AdvancementProgress.awardCriteria} (fired by the bridge) must both respect; once it lets the grant through,
 * the advancement completes and {@code PlayerAdvancementDoneEvent} follows. Driven by {@code /advprobe <step>}.
 */
final class AdvancementProbe implements Listener {
    private final JavaPlugin plugin;
    private final List<String> log = new ArrayList<>();
    private boolean registered;
    private boolean cancel = true;

    AdvancementProbe(JavaPlugin plugin) {
        this.plugin = plugin;
    }

    // No @EventHandler: Spigot 26.3 names the event's static accessor getHandlersLists, so registerEvents refuses the
    // class. The handler is put straight into the event's own HandlerList instead (see run, step "register").
    void grant(PlayerAdvancementCriterionGrantEvent e) {
        if (!e.getAdvancement().getKey().toString().equals("minecraft:story/root")) return;
        log.add("grant " + e.getPlayer().getName() + " " + e.getCriterion());
        e.setCancelled(cancel);
    }

    @EventHandler
    public void done(PlayerAdvancementDoneEvent e) {
        if (e.getAdvancement().getKey().toString().equals("minecraft:story/root")) log.add("done");
    }

    void run(CommandSender sender, String[] args) {
        String step = args.length == 0 ? "" : args[0];
        Player p = Bukkit.getPlayerExact("advancer");
        Advancement root = Bukkit.getAdvancement(NamespacedKey.minecraft("story/root"));
        switch (step) {
            case "register" -> {
                if (!registered && p != null && root != null) {
                    Bukkit.getPluginManager().registerEvents(this, plugin);
                    new PlayerAdvancementCriterionGrantEvent(p, root, "probe").getHandlers().register(
                            new org.bukkit.plugin.RegisteredListener(this, (l, e) -> {
                                if (e instanceof PlayerAdvancementCriterionGrantEvent g) grant(g);
                            }, org.bukkit.event.EventPriority.NORMAL, plugin, false));
                    registered = true;
                }
                if (!registered) {
                    sender.sendMessage("advprobe FAILED missing player or advancement");
                    return;
                }
                cancel = true;
                log.clear();
                sender.sendMessage("advprobe registered");
            }
            case "check-cancelled" -> {
                if (p == null || root == null) {
                    sender.sendMessage("advprobe cancelled FAILED missing player or advancement");
                    return;
                }
                var progress = p.getAdvancementProgress(root);
                String criterion = root.getCriteria().iterator().next();
                // The console command already tried once from the core: the event fired and nothing was recorded.
                boolean command = log.size() == 1 && log.get(0).equals("grant advancer " + criterion);
                boolean api = !progress.awardCriteria(criterion) && log.size() == 2;
                if (command && api && !progress.isDone() && !log.contains("done")) {
                    sender.sendMessage("advprobe cancelled verified");
                } else {
                    sender.sendMessage("advprobe cancelled FAILED " + log + " done=" + progress.isDone());
                }
            }
            case "allow" -> {
                cancel = false;
                log.clear();
                sender.sendMessage("advprobe allowed");
            }
            case "check-granted" -> {
                if (p == null || root == null) {
                    sender.sendMessage("advprobe granted FAILED missing player or advancement");
                    return;
                }
                String criterion = root.getCriteria().iterator().next();
                var progress = p.getAdvancementProgress(root);
                if (log.equals(List.of("grant advancer " + criterion, "done")) && progress.isDone()) {
                    sender.sendMessage("advprobe granted verified");
                } else {
                    sender.sendMessage("advprobe granted FAILED " + log + " done=" + progress.isDone());
                }
            }
            case "api-grant" -> {
                if (p == null || root == null) {
                    sender.sendMessage("advprobe api FAILED missing player or advancement");
                    return;
                }
                String criterion = root.getCriteria().iterator().next();
                var progress = p.getAdvancementProgress(root);
                boolean revoked = progress.revokeCriteria(criterion) && !progress.isDone();
                cancel = false;
                log.clear();
                boolean awarded = progress.awardCriteria(criterion);
                if (revoked && awarded && progress.isDone() && log.equals(List.of("grant advancer " + criterion, "done"))) {
                    sender.sendMessage("advprobe api verified");
                } else {
                    sender.sendMessage("advprobe api FAILED revoked=" + revoked + " awarded=" + awarded + " " + log
                            + " done=" + progress.isDone());
                }
            }
            default -> sender.sendMessage("advprobe FAILED unknown step " + step);
        }
    }
}
