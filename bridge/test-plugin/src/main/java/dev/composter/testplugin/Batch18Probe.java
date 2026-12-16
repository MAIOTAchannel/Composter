package dev.composter.testplugin;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Bukkit;
import org.bukkit.Color;
import org.bukkit.DyeColor;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.Particle;
import org.bukkit.World;
import org.bukkit.block.Sign;
import org.bukkit.block.sign.Side;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.Player;

/** The eighteenth batch on the native core: sign states, particles, client resends and the PVP rule. */
final class Batch18Probe {
    private static void check(List<String> fails, String what, boolean ok) {
        if (!ok) fails.add(what);
    }

    void run(CommandSender sender) {
        List<String> fails = new ArrayList<>();
        try {
            World w = Bukkit.getWorlds().get(0);
            Player player = Bukkit.getOnlinePlayers().iterator().next();
            w.getBlockAt(3, -60, 3).setType(Material.OAK_SIGN);
            Sign sign = (Sign) w.getBlockAt(3, -60, 3).getState();
            check(fails, "empty sign", sign.getLine(0).isEmpty() && !sign.isWaxed() && sign.getColor() == DyeColor.BLACK);
            sign.setLine(0, "native");
            sign.getSide(Side.BACK).setLine(1, "back side");
            sign.getSide(Side.BACK).setColor(DyeColor.LIME);
            sign.setGlowingText(true);
            sign.setWaxed(true);
            check(fails, "update", sign.update());
            Sign again = (Sign) w.getBlockAt(3, -60, 3).getState();
            check(fails, "front text", "native".equals(again.getLine(0)) && again.isGlowingText() && again.isWaxed());
            check(fails, "back text", "back side".equals(again.getSide(Side.BACK).getLine(1))
                    && again.getSide(Side.BACK).getColor() == DyeColor.LIME);
            check(fails, "stone is no sign", !(w.getBlockAt(3, -61, 3).getState() instanceof Sign));

            Location at = player.getLocation();
            w.spawnParticle(Particle.FLAME, at, 8, 0.2, 0.2, 0.2, 0.01);
            player.spawnParticle(Particle.DUST, at, 3, new Particle.DustOptions(Color.RED, 1.5f));
            player.spawnParticle(Particle.BLOCK, at, 3, Material.STONE.createBlockData());
            player.sendHealthUpdate(4.0, 6, 1.0f);
            player.sendExperienceChange(0.5f, 7);
            player.updateInventory();
            player.playSound(player.getLocation(), "minecraft:probe_player", org.bukkit.SoundCategory.HOSTILE,
                    0.4f, 0.75f, -0x100000002L);
            player.getWorld().playSound(player.getLocation(), "minecraft:probe_world", org.bukkit.SoundCategory.BLOCKS,
                    0.8f, 1.25f, 0x100000003L);
            player.stopSound("minecraft:probe_world", org.bukkit.SoundCategory.BLOCKS);
            player.setResourcePack("https://example.org/pack.zip");

            check(fails, "pvp default", w.getPVP());
            w.setPVP(false);
            check(fails, "pvp off", !w.getPVP());
            w.setPVP(true);
            check(fails, "pvp on", w.getPVP());
        } catch (Throwable t) {
            fails.add(t.toString());
        }
        sender.sendMessage(fails.isEmpty() ? "batch18 verified" : "batch18 FAILED " + fails);
    }
}
