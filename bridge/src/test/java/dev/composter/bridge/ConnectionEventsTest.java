package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicReference;

import org.bukkit.event.player.AsyncPlayerPreLoginEvent;
import org.bukkit.event.player.PlayerCommandSendEvent;
import org.bukkit.event.player.PlayerLocaleChangeEvent;
import org.bukkit.event.player.PlayerPreLoginEvent;
import org.bukkit.event.player.PlayerResourcePackStatusEvent;
import org.bukkit.event.server.ServerListPingEvent;
import org.bukkit.event.server.TabCompleteEvent;
import org.junit.jupiter.api.Test;

/** The connection events: what the plugins see and how their changes come back. */
class ConnectionEventsTest extends Env {
    /** Runs {@code body} on a thread that is not the primary thread. */
    private static <T> T offThread(java.util.function.Supplier<T> body) throws Exception {
        AtomicReference<T> result = new AtomicReference<>();
        AtomicReference<Throwable> failure = new AtomicReference<>();
        Thread t = new Thread(() -> {
            try {
                result.set(body.get());
            } catch (Throwable e) {
                failure.set(e);
            }
        }, "composter-prelogin-test");
        t.start();
        t.join();
        if (failure.get() != null) throw new AssertionError(failure.get());
        return result.get();
    }

    @Test
    void asyncPreLoginFiresOffThreadAndKickResultsComeBackWithTheirMessage() throws Exception {
        UUID id = UUID.randomUUID();
        var threads = new java.util.ArrayList<Boolean>();
        var seen = listen(AsyncPlayerPreLoginEvent.class, e -> {
            threads.add(server.isPrimaryThread());
            if (e.getName().equals("Banned")) e.disallow(AsyncPlayerPreLoginEvent.Result.KICK_BANNED, "go away");
            if (e.getName().equals("Silent")) e.disallow(AsyncPlayerPreLoginEvent.Result.KICK_OTHER, "");
            if (e.getName().equals("Full")) e.setLoginResult(AsyncPlayerPreLoginEvent.Result.KICK_FULL);
        });
        String[] io = {null};
        assertEquals(0, offThread(() -> Bridge.onAsyncPreLogin(id.toString(), "Alice", "203.0.113.9", io)));
        assertNull(io[0]);
        assertEquals(List.of(false), threads, "never on the primary thread");
        assertTrue(seen.get(0).isAsynchronous());
        assertEquals("203.0.113.9", seen.get(0).getAddress().getHostAddress());
        assertEquals(id, seen.get(0).getUniqueId());

        assertEquals(2, offThread(() -> Bridge.onAsyncPreLogin(id.toString(), "Banned", null, io)));
        assertEquals("go away", io[0]);
        assertEquals(4, offThread(() -> Bridge.onAsyncPreLogin(id.toString(), "Silent", null, io)));
        assertEquals("Disconnected", io[0], "an empty kick message still shows something");
        assertEquals(1, offThread(() -> Bridge.onAsyncPreLogin(id.toString(), "Full", null, io)));
        assertEquals(3, offThread(() -> {
            listen(AsyncPlayerPreLoginEvent.class, e -> {
                if (e.getName().equals("Listed")) e.disallow(PlayerPreLoginEvent.Result.KICK_WHITELIST, "whitelist");
            });
            return Bridge.onAsyncPreLogin(id.toString(), "Listed", null, io);
        }));
    }

    @Test
    void asyncEventsCannotBeFiredOnThePrimaryThread() {
        assertThrows(IllegalStateException.class,
                () -> server.getPluginManager().callEvent(new AsyncPlayerPreLoginEvent("x", java.net.InetAddress.getLoopbackAddress(), UUID.randomUUID())));
    }

    @Test
    void legacyPreLoginFiresOnlyWhereSomeoneListensAndSeesTheAsyncVerdict() {
        UUID id = UUID.randomUUID();
        String[] io = {"async says no"};
        // Nobody listens: the verdict passes through untouched and no event exists.
        assertEquals(2, Bridge.onPlayerPreLogin(id.toString(), "Alice", null, 2, io));
        assertEquals("async says no", io[0]);

        var seen = listen(PlayerPreLoginEvent.class, e -> {
            if (e.getName().equals("Alice")) e.allow();
        });
        assertEquals(0, Bridge.onPlayerPreLogin(id.toString(), "Alice", "198.51.100.4", 2, io));
        assertNull(io[0]);
        io[0] = null;
        assertEquals(0, Bridge.onPlayerPreLogin(id.toString(), "Bob", null, 0, io));
        listen(PlayerPreLoginEvent.class, e -> {
            if (e.getName().equals("Bob")) e.disallow(PlayerPreLoginEvent.Result.KICK_FULL, "legacy full");
        });
        assertEquals(1, Bridge.onPlayerPreLogin(id.toString(), "Bob", null, 0, io));
        assertEquals("legacy full", io[0]);
    }

    @Test
    void serverListPingChangesMotdMaxPlayersAndTheSample() throws Exception {
        join("Alice");
        join("Bob");
        join("Carol");
        var seen = listen(ServerListPingEvent.class, e -> {
            e.setMotd("Hello §aworld");
            e.setMaxPlayers(7);
            var it = e.iterator();
            while (it.hasNext()) {
                if (it.next().getName().equals("Bob")) it.remove();
            }
        });
        String[] io = {"A Rust Minecraft server"};
        int[] nums = {20, 3};
        Object[] out = new Object[1];
        assertEquals(0, offThread(() -> Bridge.onServerListPing("play.example.org", "192.0.2.1", nums, io, out)));
        assertEquals("Hello §aworld", io[0]);
        assertArrayEquals(new int[] {7, 2}, nums, "the removed player no longer counts");
        String[] pairs = (String[]) out[0];
        assertEquals(4, pairs.length);
        assertEquals(List.of("Alice", "Carol"), List.of(pairs[1], pairs[3]));
        var event = seen.get(0);
        assertTrue(event.isAsynchronous());
        assertEquals("play.example.org", event.getHostname());
        assertEquals("192.0.2.1", event.getAddress().getHostAddress());
    }

    @Test
    void serverListPingWithoutListenersKeepsTheCoreValues() throws Exception {
        join("Alice");
        String[] io = {"motd"};
        int[] nums = {20, 1};
        Object[] out = new Object[1];
        assertEquals(0, offThread(() -> Bridge.onServerListPing("h", null, nums, io, out)));
        assertEquals("motd", io[0]);
        assertArrayEquals(new int[] {20, 1}, nums);
        assertEquals(2, ((String[]) out[0]).length);
    }

    @Test
    void commandSendLetsPluginsHideCommands() {
        var p = join("Alice");
        var seen = listen(PlayerCommandSendEvent.class, e -> e.getCommands().removeIf(c -> c.startsWith("g")));
        Object[] out = new Object[1];
        assertEquals(0, Bridge.onCommandSend(p.uuid.toString(), new String[] {"give", "gamemode", "help", "list"}, out));
        assertArrayEquals(new String[] {"help", "list"}, (String[]) out[0]);
        assertEquals("Alice", seen.get(0).getPlayer().getName());
    }

    @Test
    void tabCompleteReplacesOrCancels() {
        var p = join("Alice");
        var seen = listen(TabCompleteEvent.class, e -> {
            if (e.getBuffer().equals("/cancel")) e.setCancelled(true);
            else e.setCompletions(List.of("one", "two"));
        });
        Object[] out = new Object[1];
        assertEquals(0, Bridge.onTabComplete(p.uuid.toString(), "/he", new String[] {"help"}, out));
        assertArrayEquals(new String[] {"one", "two"}, (String[]) out[0]);
        assertEquals("/he", seen.get(0).getBuffer());
        assertSame(bukkit(p), seen.get(0).getSender());
        assertEquals(Bridge.CANCELLED, Bridge.onTabComplete(p.uuid.toString(), "/cancel", new String[] {}, new Object[1]));
    }

    @Test
    void localeChangeAndResourcePackStatusReachPlugins() {
        var p = join("Alice");
        var locales = listen(PlayerLocaleChangeEvent.class);
        var packs = listen(PlayerResourcePackStatusEvent.class);
        assertEquals("en_us", bukkit(p).getLocale());
        MoreEvents.rich("locale_change", new String[] {p.uuid.toString(), "ja_jp"}, new double[0], List.of(), new Object[2]);
        assertEquals("ja_jp", locales.get(0).getLocale());
        assertEquals("ja_jp", bukkit(p).getLocale());

        UUID pack = UUID.randomUUID();
        String[] names = {"SUCCESSFULLY_LOADED", "DECLINED", "FAILED_DOWNLOAD", "ACCEPTED", "DOWNLOADED", "INVALID_URL", "FAILED_RELOAD", "DISCARDED"};
        for (int i = 0; i < names.length; i++) {
            MoreEvents.rich("resource_pack_status", new String[] {p.uuid.toString(), pack.toString()}, new double[] {i}, List.of(), new Object[2]);
        }
        assertEquals(names.length, packs.size());
        for (int i = 0; i < names.length; i++) {
            assertEquals(names[i], packs.get(i).getStatus().name());
            assertEquals(pack, packs.get(i).getID());
        }
        assertSame(bukkit(p), packs.get(0).getPlayer());
    }
}