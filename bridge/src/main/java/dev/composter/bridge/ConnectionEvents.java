package dev.composter.bridge;

import java.net.InetAddress;
import java.net.UnknownHostException;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.List;
import java.util.UUID;

import org.bukkit.entity.Player;
import org.bukkit.event.player.AsyncPlayerPreLoginEvent;
import org.bukkit.event.player.PlayerCommandSendEvent;
import org.bukkit.event.player.PlayerPreLoginEvent;
import org.bukkit.event.server.ServerListPingEvent;
import org.bukkit.event.server.TabCompleteEvent;

/**
 * Events of the connection life cycle, as CraftBukkit fires them: {@code AsyncPlayerPreLoginEvent} and
 * {@code ServerListPingEvent} on connection threads (never the primary thread), the rest on the primary thread.
 */
final class ConnectionEvents {
    static final int CANCELLED = 1;

    private ConnectionEvents() {}

    private static McsServer s() {
        return Bridge.server();
    }

    private static InetAddress address(String text) {
        if (text == null || text.isEmpty()) return InetAddress.getLoopbackAddress();
        try {
            return InetAddress.getByName(text); // an IP literal: no name lookup happens
        } catch (UnknownHostException e) {
            return InetAddress.getLoopbackAddress();
        }
    }

    // ---- login ----

    static int code(AsyncPlayerPreLoginEvent.Result result) {
        return switch (result) {
            case ALLOWED -> 0;
            case KICK_FULL -> 1;
            case KICK_BANNED -> 2;
            case KICK_WHITELIST -> 3;
            case KICK_OTHER -> 4;
        };
    }

    static int code(PlayerPreLoginEvent.Result result) {
        return code(AsyncPlayerPreLoginEvent.Result.valueOf(result.name()));
    }

    private static PlayerPreLoginEvent.Result legacyResult(int code) {
        return switch (code) {
            case 1 -> PlayerPreLoginEvent.Result.KICK_FULL;
            case 2 -> PlayerPreLoginEvent.Result.KICK_BANNED;
            case 3 -> PlayerPreLoginEvent.Result.KICK_WHITELIST;
            case 4 -> PlayerPreLoginEvent.Result.KICK_OTHER;
            default -> PlayerPreLoginEvent.Result.ALLOWED;
        };
    }

    /** What a refusal shows when the plugin gave no text. */
    private static String kickText(String message) {
        return message == null || message.isEmpty() ? "Disconnected" : message;
    }

    /** Runs on a connection thread. */
    static int asyncPreLogin(String uuid, String name, String address, String[] io) {
        AsyncPlayerPreLoginEvent event = new AsyncPlayerPreLoginEvent(name, address(address), UUID.fromString(uuid));
        Events.call(event);
        int result = code(event.getLoginResult());
        io[0] = result == 0 ? null : kickText(event.getKickMessage());
        return result;
    }

    /** The legacy event: only fired where plugins listen, and it sees the async verdict. Primary thread. */
    static int playerPreLogin(String uuid, String name, String address, int result, String[] io) {
        if (PlayerPreLoginEvent.getHandlerList().getRegisteredListeners().length == 0) {
            return result; // CraftBukkit does not even create the event
        }
        PlayerPreLoginEvent event = new PlayerPreLoginEvent(name, address(address), UUID.fromString(uuid));
        if (result != 0) event.disallow(legacyResult(result), io[0] == null ? "" : io[0]);
        Events.call(event);
        int out = code(event.getResult());
        io[0] = out == 0 ? null : kickText(event.getKickMessage());
        return out;
    }

    // ---- server list ----

    /** The event of a status request: players can be removed through the iterator, which also lowers the count. */
    static final class PingEvent extends ServerListPingEvent {
        private final List<Player> players;
        private final int online;

        PingEvent(String hostname, InetAddress address, String motd, int max, int online, List<Player> players) {
            super(hostname, address, motd, max);
            this.players = players;
            this.online = online;
        }

        @Override
        public int getNumPlayers() {
            // The core's count, less the players a plugin removed from the sample.
            return online - removed;
        }

        private int removed;

        @Override
        public Iterator<Player> iterator() throws UnsupportedOperationException {
            Iterator<Player> it = players.iterator();
            return new Iterator<>() {
                @Override public boolean hasNext() {
                    return it.hasNext();
                }

                @Override public Player next() {
                    return it.next();
                }

                @Override public void remove() {
                    it.remove();
                    removed++;
                }
            };
        }

        List<Player> remaining() {
            return players;
        }
    }

    /** Runs on a connection thread. */
    static int serverListPing(String hostname, String address, int[] nums, String[] io, Object[] out) {
        List<Player> players = new ArrayList<>(s().getOnlinePlayers());
        PingEvent event = new PingEvent(hostname, address(address), io[0], nums[0], nums[1], players);
        Events.call(event);
        io[0] = event.getMotd();
        nums[0] = event.getMaxPlayers();
        nums[1] = Math.max(0, event.getNumPlayers());
        String[] pairs = new String[event.remaining().size() * 2];
        int i = 0;
        for (Player p : event.remaining()) {
            pairs[i++] = p.getUniqueId().toString();
            pairs[i++] = p.getName();
        }
        out[0] = pairs;
        return 0;
    }

    // ---- commands ----

    static int commandSend(String uuid, String[] names, Object[] out) {
        McsPlayer p = Events.player(uuid);
        PlayerCommandSendEvent event = new PlayerCommandSendEvent(p, new java.util.LinkedHashSet<>(java.util.Arrays.asList(names)));
        Events.call(event);
        out[0] = event.getCommands().toArray(String[]::new);
        return 0;
    }

    static int tabComplete(String uuid, String buffer, String[] completions, Object[] out) {
        McsPlayer p = Events.player(uuid);
        TabCompleteEvent event = new TabCompleteEvent(p, buffer, new ArrayList<>(java.util.Arrays.asList(completions)));
        Events.call(event);
        if (event.isCancelled()) return CANCELLED;
        out[0] = event.getCompletions().stream().filter(java.util.Objects::nonNull).toArray(String[]::new);
        return 0;
    }
}