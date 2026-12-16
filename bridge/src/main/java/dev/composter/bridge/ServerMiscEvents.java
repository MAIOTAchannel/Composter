package dev.composter.bridge;

import java.util.List;

import com.google.gson.JsonElement;
import com.google.gson.JsonParser;

import org.bukkit.NamespacedKey;

import dev.composter.bridge.Dto.Stack;

/**
 * Server and client-report events of the core that have no better home, reached through {@code MoreEvents.rich}.
 * Layouts ({@code strs}; {@code nums}, in/out):
 * <pre>
 * custom_click       [player uuid, id, payload as JSON or absent]; []
 * map_initialize     [];                                       [map id]
 * block_receive_game_event [game event key, entity uuid or ""]; [dim, x, y, z of the listening block]
 * remote_command    [command line];                           []   (cancelled: handled here, the core runs nothing)
 * </pre>
 */
final class ServerMiscEvents {
    private ServerMiscEvents() {}

    static boolean handles(String kind) {
        return switch (kind) {
            case "custom_click", "map_initialize", "block_receive_game_event", "remote_command" -> true;
            default -> false;
        };
    }

    static int rich(String kind, String[] strs, double[] n, List<Stack> stacks, Object[] output) {
        return switch (kind) {
            case "custom_click" -> customClick(strs);
            case "map_initialize" -> mapInitialize(n);
            case "block_receive_game_event" -> blockReceiveGameEvent(strs, n);
            case "remote_command" -> remoteCommand(strs);
            default -> -1;
        };
    }

    /** {@code PlayerCustomClickEvent}: not cancellable; {@code getData} is null when the packet had no payload. */
    private static int customClick(String[] strs) {
        NamespacedKey id = NamespacedKey.fromString(strs[1]);
        if (id == null) return 0;
        JsonElement data = strs.length > 2 ? JsonParser.parseString(strs[2]) : null;
        Events.call(new org.bukkit.event.player.PlayerCustomClickEvent(Events.player(strs[0]), id, data));
        return 0;
    }

    /** A map the core created: its first view fires {@code MapInitializeEvent}. */
    private static int mapInitialize(double[] n) {
        Events.s().maps().get((int) n[0]);
        return 0;
    }

    private static org.bukkit.command.RemoteConsoleCommandSender remote;

    /**
     * The sender of RCON commands: the console with the name {@code Rcon} (CraftBukkit). Its messages go to the
     * server console, which the core collects as the answer of the RCON command being run.
     */
    private static synchronized org.bukkit.command.RemoteConsoleCommandSender remoteSender() {
        if (remote == null) {
            McsConsole console = Events.s().console();
            remote = (org.bukkit.command.RemoteConsoleCommandSender) java.lang.reflect.Proxy.newProxyInstance(
                    ServerMiscEvents.class.getClassLoader(), new Class<?>[] {org.bukkit.command.RemoteConsoleCommandSender.class},
                    (proxy, method, args) -> {
                        if (method.getName().equals("getName") && method.getParameterCount() == 0) return "Rcon";
                        if (method.getDeclaringClass() == Object.class) {
                            return switch (method.getName()) {
                                case "equals" -> proxy == args[0];
                                case "hashCode" -> System.identityHashCode(proxy);
                                default -> "Rcon";
                            };
                        }
                        try {
                            return console.getClass().getMethod(method.getName(), method.getParameterTypes()).invoke(console, args);
                        } catch (java.lang.reflect.InvocationTargetException e) {
                            throw e.getCause();
                        }
                    });
        }
        return remote;
    }

    /**
     * {@code RemoteServerCommandEvent}: a command from a remote console connection, before the plugins' commands
     * and the core's. Cancelling it, or a plugin command that ran, answers for the command (the core runs
     * nothing).
     */
    private static int remoteCommand(String[] strs) {
        org.bukkit.command.CommandSender sender = remoteSender();
        org.bukkit.event.server.RemoteServerCommandEvent event = new org.bukkit.event.server.RemoteServerCommandEvent(sender, strs[0]);
        Events.call(event);
        if (event.isCancelled()) return Events.CANCELLED;
        try {
            return Events.s().dispatchCommand(sender, event.getCommand()) ? Events.CANCELLED : 0;
        } catch (HostPanic p) {
            throw p;
        } catch (Throwable t) {
            Events.s().getLogger().log(java.util.logging.Level.SEVERE, "Error executing command '" + event.getCommand() + "'", t);
            return Events.CANCELLED;
        }
    }

    /** {@code BlockReceiveGameEvent}: a sculk block in range of a game event; cancelled, it does not hear it. */
    private static int blockReceiveGameEvent(String[] strs, double[] n) {
        NamespacedKey key = NamespacedKey.fromString(strs[0]);
        org.bukkit.GameEvent kind = key == null ? null : org.bukkit.Registry.GAME_EVENT.get(key);
        if (kind == null) return 0;
        McsWorld world = Events.s().world((int) n[0]);
        org.bukkit.entity.Entity entity = strs[1].isEmpty() ? null : Events.s().getEntity(java.util.UUID.fromString(strs[1]));
        org.bukkit.event.block.BlockReceiveGameEvent event = new org.bukkit.event.block.BlockReceiveGameEvent(kind,
                new McsBlock(world, (int) n[1], (int) n[2], (int) n[3]), entity);
        Events.call(event);
        return event.isCancelled() ? Events.CANCELLED : 0;
    }

    /**
     * {@code PlayerLinksSendEvent}: the server's links on their way to a joining player. The plugin may add or
     * remove links on the copy; what is left is sent (nothing is sent for an empty list, as the vanilla default).
     */
    static void sendLinks(McsPlayer p) {
        McsExtras.McsServerLinks links = (McsExtras.McsServerLinks) Events.s().getServerLinks().copy();
        Events.call(new org.bukkit.event.player.PlayerLinksSendEvent(p, links));
        if (!links.getLinks().isEmpty()) p.sendLinks(links);
    }
}
