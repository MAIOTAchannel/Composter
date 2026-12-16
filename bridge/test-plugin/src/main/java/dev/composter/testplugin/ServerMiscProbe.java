package dev.composter.testplugin;

import java.net.URI;
import java.util.ArrayList;
import java.util.List;

import org.bukkit.Bukkit;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.Player;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockReceiveGameEvent;
import org.bukkit.event.player.AsyncPlayerChatEvent;
import org.bukkit.event.player.PlayerCustomClickEvent;
import org.bukkit.event.player.PlayerLinksSendEvent;
import org.bukkit.event.server.MapInitializeEvent;
import org.bukkit.event.server.RemoteServerCommandEvent;
import org.bukkit.plugin.java.JavaPlugin;

/**
 * Exercises the chat, custom click, server link, map, sculk game event, remote console and hide events through the
 * public Bukkit API. Driven by {@code /smprobe <step>}; every check reports "smprobe ... verified" or
 * "smprobe ... FAILED ..." in the console. The listeners are registered when the probe is created, so the first
 * {@code /smprobe register} must come before the players join.
 */
final class ServerMiscProbe implements Listener {
    private final JavaPlugin plugin;
    private final List<String> log = new ArrayList<>();

    ServerMiscProbe(JavaPlugin plugin) {
        this.plugin = plugin;
        Bukkit.getPluginManager().registerEvents(this, plugin);
    }

    @EventHandler
    public void onAsyncChat(AsyncPlayerChatEvent e) {
        log.add("async " + e.getMessage());
    }

    @SuppressWarnings("deprecation")
    @EventHandler
    public void onLegacyChat(org.bukkit.event.player.PlayerChatEvent e) {
        log.add("legacy " + e.getMessage());
        e.setFormat("[legacy] %s: %s");
        e.setMessage(e.getMessage() + "!");
    }

    @EventHandler
    public void onClick(PlayerCustomClickEvent e) {
        log.add("click " + e.getId() + " " + (e.getData() == null ? "-" : e.getData()));
    }

    @EventHandler
    public void onLinks(PlayerLinksSendEvent e) {
        log.add("links " + e.getPlayer().getName());
        e.getLinks().addLink("Probe", URI.create("https://example.org/probe"));
    }

    @EventHandler
    public void onMap(MapInitializeEvent e) {
        log.add("map " + e.getMap().getId());
    }

    @EventHandler
    public void onSculk(BlockReceiveGameEvent e) {
        log.add("sculk " + e.getBlock().getType() + " " + e.getEvent().getKey().getKey());
    }

    @EventHandler
    public void onRemote(RemoteServerCommandEvent e) {
        log.add("remote " + e.getSender().getName() + " " + e.getCommand());
    }

    private boolean has(String prefix) {
        return log.stream().anyMatch(l -> l.startsWith(prefix));
    }

    private void report(CommandSender sender, String name, boolean ok) {
        sender.sendMessage(ok ? "smprobe " + name + " verified" : "smprobe " + name + " FAILED " + log);
    }

    void run(CommandSender sender, String[] args) {
        String step = args.length == 0 ? "" : args[0];
        World world = Bukkit.getWorlds().getFirst();
        try {
            switch (step) {
                case "register" -> sender.sendMessage("smprobe registered");
                case "links-check" -> report(sender, "links", has("links walker"));
                case "chat" -> {
                    log.clear();
                    Bukkit.getPlayer("walker").chat("hello");
                    report(sender, "chat", log.size() == 2 && log.get(0).startsWith("async ") && log.get(1).equals("legacy " + log.get(0).substring(6)));
                }
                case "click-check" -> report(sender, "click", log.contains("click mcs:probe {\"n\":4}") && log.contains("click mcs:bare -"));
                case "map" -> {
                    log.clear();
                    var map = Bukkit.createMap(world);
                    report(sender, "map", log.equals(List.of("map " + map.getId())));
                }
                case "sensor-setup" -> {
                    log.clear();
                    world.getBlockAt(6, -60, 6).setType(Material.SCULK_SENSOR);
                    sender.sendMessage("smprobe sensor-setup done");
                }
                case "sensor-check" -> report(sender, "sensor", has("sculk SCULK_SENSOR "));
                case "rcon" -> {
                    // Run by a remote console: the sender is the "Rcon" sender and what it is sent is the answer.
                    sender.sendMessage("rcon says hi to " + sender.getName());
                    if (!has("remote Rcon smprobe rcon")) sender.sendMessage("smprobe rcon FAILED " + log);
                }
                case "hide" -> {
                    log.clear();
                    Player walker = Bukkit.getPlayer("walker");
                    Player peer = Bukkit.getPlayer("peer");
                    walker.hidePlayer(plugin, peer);
                    boolean hidden = !walker.canSee(peer);
                    sender.sendMessage("smprobe hide done " + hidden);
                }
                case "show" -> {
                    Player walker = Bukkit.getPlayer("walker");
                    walker.showPlayer(plugin, Bukkit.getPlayer("peer"));
                    sender.sendMessage("smprobe show done " + walker.canSee(Bukkit.getPlayer("peer")));
                }
                default -> sender.sendMessage("smprobe FAILED unknown step " + step);
            }
        } catch (Throwable t) {
            plugin.getLogger().severe("smprobe FAILED: " + t);
            sender.sendMessage("smprobe FAILED " + t);
        }
    }
}
