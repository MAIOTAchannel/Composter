package dev.composter.bridge;

import java.util.Locale;

import org.bukkit.Color;
import org.bukkit.Location;
import org.bukkit.Particle;
import org.bukkit.block.data.BlockData;
import org.bukkit.inventory.ItemStack;

/**
 * {@code World.spawnParticle} and {@code Player.spawnParticle}: the particle packet the core builds for {@code /particle}
 * ({@code spawn_particle}). The data object is converted to the SNBT options of the command, with CraftBukkit's check
 * that it has the type the particle declares ({@link Particle#getDataType()}).
 */
final class Particles {
    private Particles() {}

    /** The viewer marker for "every player of this world within range". */
    static final String EVERYONE = "*";

    /**
     * Sends the particle. {@code viewer} is {@link #EVERYONE} or a player's UUID (that player sees it at any distance, as in
     * CraftBukkit). The core is told the position in the world the call runs in.
     */
    static <T> void send(McsServer server, McsWorld world, String viewer, Particle particle, double x, double y, double z,
            int count, double ox, double oy, double oz, double extra, T data, boolean force) {
        if (particle == null) throw new IllegalArgumentException("particle");
        if (data != null && !particle.getDataType().isInstance(data)) {
            throw new IllegalArgumentException("data should be " + particle.getDataType() + " got " + data.getClass());
        }
        String options = options(particle, data);
        String name = particle.getKey().getKey();
        Runnable call = () -> server.core().call("spawn_particle", viewer, name, options, Double.toString(x), Double.toString(y),
                Double.toString(z), Double.toString(ox), Double.toString(oy), Double.toString(oz), Double.toString(extra),
                Integer.toString(count), force ? "1" : "0");
        if (world == null) call.run(); else world.inDimension(() -> { call.run(); return null; });
    }

    static <T> void send(McsServer server, McsWorld world, String viewer, Particle particle, Location l, int count, double ox,
            double oy, double oz, double extra, T data, boolean force) {
        if (l == null) throw new IllegalArgumentException("location");
        send(server, world, viewer, particle, l.getX(), l.getY(), l.getZ(), count, ox, oy, oz, extra, data, force);
    }

    private static String color(Color c) {
        return Integer.toString(c.asRGB());
    }

    private static String quote(String s) {
        return '"' + s.replace("\\", "\\\\").replace("\"", "\\\"") + '"';
    }

    /** The SNBT options of the particle, or the empty string for a particle that takes none (or none were given). */
    static String options(Particle particle, Object data) {
        if (data == null) return "";
        if (data instanceof Particle.DustTransition t) {
            return "{from_color:" + color(t.getColor()) + ",to_color:" + color(t.getToColor()) + ",scale:" + t.getSize() + "f}";
        }
        if (data instanceof Particle.DustOptions d) return "{color:" + color(d.getColor()) + ",scale:" + d.getSize() + "f}";
        if (data instanceof Particle.Spell s) return "{color:" + color(s.getColor()) + ",power:" + s.getPower() + "f}";
        if (data instanceof BlockData b) return "{block_state:" + blockState(b.getAsString()) + "}";
        if (data instanceof ItemStack i) {
            return "{item:{id:" + quote(i.getType().getKey().toString()) + ",count:" + Math.max(1, i.getAmount()) + "}}";
        }
        if (data instanceof Color c) return "{color:" + c.asARGB() + "}";
        if (data instanceof Float f) return "{roll:" + f + "f}";
        if (data instanceof Integer n) return "{delay:" + n + "}";
        if (data instanceof Particle.Trail t) {
            Location at = t.getTarget();
            return "{target:[" + at.getX() + "d," + at.getY() + "d," + at.getZ() + "d],color:" + t.getColor().asRGB() + ",duration:" + t.getDuration() + "}";
        }
        if (data instanceof org.bukkit.Vibration v) {
            String destination;
            if (v.getDestination() instanceof org.bukkit.Vibration.Destination.BlockDestination b) {
                Location at = b.getLocation();
                destination = "{type:\"minecraft:block\",pos:[I;" + at.getBlockX() + "," + at.getBlockY() + "," + at.getBlockZ() + "]}";
            } else if (v.getDestination() instanceof org.bukkit.Vibration.Destination.EntityDestination e) {
                java.util.UUID id = e.getEntity().getUniqueId();
                long hi = id.getMostSignificantBits(), lo = id.getLeastSignificantBits();
                destination = "{type:\"minecraft:entity\",source:[I;" + (int) (hi >> 32) + "," + (int) hi + "," + (int) (lo >> 32) + ","
                        + (int) lo + "],y_offset:0.0f}";
            } else {
                throw new IllegalArgumentException("Unknown vibration destination " + v.getDestination());
            }
            return "{destination:" + destination + ",arrival_in_ticks:" + v.getArrivalTime() + "}";
        }
        throw new IllegalArgumentException("Particle " + particle + " takes no data of type " + data.getClass().getSimpleName());
    }

    /** {@code minecraft:oak_stairs[facing=north,half=top]} as {@code {Name:"minecraft:oak_stairs",Properties:{...}}}. */
    private static String blockState(String text) {
        int bracket = text.indexOf('[');
        String name = bracket < 0 ? text : text.substring(0, bracket);
        StringBuilder out = new StringBuilder("{Name:").append(quote(name.toLowerCase(Locale.ROOT)));
        if (bracket >= 0 && text.endsWith("]") && bracket + 1 < text.length() - 1) {
            out.append(",Properties:{");
            String[] pairs = text.substring(bracket + 1, text.length() - 1).split(",");
            for (int i = 0; i < pairs.length; i++) {
                String[] kv = pairs[i].split("=", 2);
                if (i > 0) out.append(',');
                out.append(kv[0]).append(':').append(quote(kv.length > 1 ? kv[1] : ""));
            }
            out.append('}');
        }
        return out.append('}').toString();
    }
}
