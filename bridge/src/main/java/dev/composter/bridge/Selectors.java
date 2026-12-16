package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.List;
import java.util.Locale;
import java.util.UUID;

import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Player;

/**
 * {@code Server#selectEntities}: the vanilla target selectors {@code @a @e @p @r @s} with the arguments
 * {@code type name distance limit sort x y z gamemode} (a leading {@code !} negates {@code type} and {@code name}),
 * or a player name / UUID.
 */
final class Selectors {
    private Selectors() {}

    static List<Entity> select(McsServer server, CommandSender sender, String selector) {
        if (sender == null) throw new IllegalArgumentException("Sender cannot be null");
        if (selector == null) throw new IllegalArgumentException("Selector cannot be null");
        String text = selector.trim();
        if (text.isEmpty()) throw new IllegalArgumentException("Invalid selector: empty");
        if (text.charAt(0) != '@') return byNameOrUuid(server, text);
        if (text.length() < 2 || "aeprs".indexOf(text.charAt(1)) < 0) throw new IllegalArgumentException("Unknown selector type '" + text + "'");
        char kind = text.charAt(1);
        String args = "";
        if (text.length() > 2) {
            if (text.charAt(2) != '[' || !text.endsWith("]")) throw new IllegalArgumentException("Malformed selector '" + text + "'");
            args = text.substring(3, text.length() - 1);
        }
        Location origin = origin(server, sender);
        String type = null, name = null;
        boolean typeNot = false, nameNot = false;
        double min = 0, max = Double.POSITIVE_INFINITY;
        int limit = kind == 'a' || kind == 'e' ? Integer.MAX_VALUE : 1;
        String sort = kind == 'p' ? "nearest" : kind == 'r' ? "random" : "arbitrary";
        GameMode mode = null;
        double[] at = {origin.getX(), origin.getY(), origin.getZ()};
        for (String part : split(args)) {
            int eq = part.indexOf('=');
            if (eq < 0) throw new IllegalArgumentException("Expected value for option '" + part + "'");
            String key = part.substring(0, eq).trim();
            String value = part.substring(eq + 1).trim();
            switch (key) {
                case "type" -> {
                    typeNot = value.startsWith("!");
                    type = (typeNot ? value.substring(1) : value).toLowerCase(Locale.ROOT);
                    if (!type.contains(":")) type = "minecraft:" + type;
                }
                case "name" -> {
                    nameNot = value.startsWith("!");
                    name = unquote(nameNot ? value.substring(1) : value);
                }
                case "distance" -> {
                    int dots = value.indexOf("..");
                    if (dots < 0) min = max = number(value);
                    else {
                        if (dots > 0) min = number(value.substring(0, dots));
                        if (dots + 2 < value.length()) max = number(value.substring(dots + 2));
                    }
                }
                case "limit" -> {
                    limit = (int) number(value);
                    if (limit < 1) throw new IllegalArgumentException("Limit must be at least 1");
                }
                case "sort" -> {
                    if (!List.of("nearest", "furthest", "random", "arbitrary").contains(value)) throw new IllegalArgumentException("Invalid or unknown sort type '" + value + "'");
                    sort = value;
                }
                case "x" -> at[0] = number(value);
                case "y" -> at[1] = number(value);
                case "z" -> at[2] = number(value);
                case "gamemode" -> {
                    try {
                        mode = GameMode.valueOf(value.toUpperCase(Locale.ROOT));
                    } catch (IllegalArgumentException e) {
                        throw new IllegalArgumentException("Invalid game mode '" + value + "'");
                    }
                }
                default -> throw new IllegalArgumentException("Unknown option '" + key + "'");
            }
        }
        List<Entity> pool = new ArrayList<>();
        if (kind == 's') {
            if (sender instanceof Entity self) pool.add(self);
        } else if (kind == 'e') {
            pool.addAll(server.entities());
        } else {
            pool.addAll(server.getOnlinePlayers());
        }
        List<Entity> out = new ArrayList<>();
        for (Entity e : pool) {
            if (kind == 'a' || kind == 'p' || kind == 'r') {
                if (!(e instanceof Player)) continue;
            } else if (kind == 'e' && e instanceof Player p && !p.isOnline()) {
                continue;
            }
            if (type != null && e.getType().getKey().toString().equals(type) == typeNot) continue;
            if (name != null && name.equals(e.getName()) == nameNot) continue;
            if (mode != null && !(e instanceof Player p && p.getGameMode() == mode)) continue;
            double d = distance(e.getLocation(), at);
            if (d < min || d > max) continue;
            out.add(e);
        }
        Comparator<Entity> byDistance = Comparator.comparingDouble(e -> distance(e.getLocation(), at));
        switch (sort) {
            case "nearest" -> out.sort(byDistance);
            case "furthest" -> out.sort(byDistance.reversed());
            case "random" -> Collections.shuffle(out);
            default -> { }
        }
        return out.size() > limit ? new ArrayList<>(out.subList(0, limit)) : out;
    }

    private static List<Entity> byNameOrUuid(McsServer server, String text) {
        Player player = server.getPlayerExact(text);
        if (player == null) {
            try {
                player = server.getPlayer(UUID.fromString(text));
            } catch (IllegalArgumentException ignored) {
                // not a UUID either
            }
        }
        if (player == null) {
            try {
                Entity e = server.getEntity(UUID.fromString(text));
                return e == null ? new ArrayList<>() : new ArrayList<>(List.of(e));
            } catch (IllegalArgumentException ignored) {
                // not a UUID
            }
        }
        return player == null ? new ArrayList<>() : new ArrayList<>(List.of(player));
    }

    private static Location origin(McsServer server, CommandSender sender) {
        if (sender instanceof Entity e) return e.getLocation();
        return server.getWorlds().getFirst().getSpawnLocation();
    }

    private static double distance(Location l, double[] at) {
        double dx = l.getX() - at[0], dy = l.getY() - at[1], dz = l.getZ() - at[2];
        return Math.sqrt(dx * dx + dy * dy + dz * dz);
    }

    private static double number(String s) {
        try {
            return Double.parseDouble(s);
        } catch (NumberFormatException e) {
            throw new IllegalArgumentException("Expected a number but found '" + s + "'");
        }
    }

    private static String unquote(String s) {
        return s.length() >= 2 && s.startsWith("\"") && s.endsWith("\"") ? s.substring(1, s.length() - 1) : s;
    }

    /** Splits on commas outside double quotes. */
    private static List<String> split(String args) {
        List<String> out = new ArrayList<>();
        if (args.isBlank()) return out;
        StringBuilder cur = new StringBuilder();
        boolean quoted = false;
        for (char c : args.toCharArray()) {
            if (c == '"') quoted = !quoted;
            if (c == ',' && !quoted) {
                out.add(cur.toString());
                cur.setLength(0);
            } else {
                cur.append(c);
            }
        }
        out.add(cur.toString());
        return out;
    }
}
