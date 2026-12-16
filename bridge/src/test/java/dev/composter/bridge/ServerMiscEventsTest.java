package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.net.URI;
import java.util.ArrayList;
import java.util.List;

import org.bukkit.GameEvent;
import org.bukkit.ServerLinks;
import org.bukkit.command.Command;
import org.bukkit.command.CommandSender;
import org.bukkit.event.block.BlockReceiveGameEvent;
import org.bukkit.event.player.AsyncPlayerChatEvent;
import org.bukkit.event.player.PlayerChatEvent;
import org.bukkit.event.player.PlayerCustomClickEvent;
import org.bukkit.event.player.PlayerLinksSendEvent;
import org.bukkit.event.server.MapInitializeEvent;
import org.bukkit.event.server.RemoteServerCommandEvent;
import org.junit.jupiter.api.Test;

/** The chat, client-report, map, game-event and remote-console events of {@code ServerMiscEvents}, and hiding. */
class ServerMiscEventsTest extends Env {
    private static final int C = Bridge.CANCELLED;

    private int rich(String kind, String[] s, double[] n) {
        Codec.Packed packed = Codec.encodeStacks(new ArrayList<>());
        return Bridge.onRich(kind, s, n, packed.ints(), packed.strs(), new Object[2]);
    }

    // ---- chat ----

    @Test
    @SuppressWarnings("deprecation")
    void theLegacyChatEventFollowsTheAsyncOneAndItsResultGoverns() {
        var order = new ArrayList<String>();
        listen(AsyncPlayerChatEvent.class, e -> order.add("async " + e.getMessage()));
        var legacy = listen(PlayerChatEvent.class, e -> {
            order.add("legacy " + e.getMessage());
            e.setMessage("changed");
            e.setFormat("<%s> %s");
        });
        var alice = join("Alice");
        join("Bob");
        String[] io = {"hello"};
        assertEquals(C, Bridge.onPlayerChat(alice.uuid.toString(), io), "the bridge delivered the line itself");
        assertEquals(List.of("async hello", "legacy hello"), order);
        assertEquals("changed", io[0]);
        assertEquals(1, legacy.size());
        assertTrue(fake.messages.stream().anyMatch(m -> m.endsWith("<Alice> changed")), fake.messages.toString());
    }

    @Test
    @SuppressWarnings("deprecation")
    void theLegacyChatEventSeesAndMayChangeTheCancellationOfTheAsyncOne() {
        listen(AsyncPlayerChatEvent.class, e -> e.setCancelled(true));
        var seen = listen(PlayerChatEvent.class);
        var alice = join("Alice");
        Bridge.onPlayerChat(alice.uuid.toString(), new String[] {"x"});
        assertTrue(seen.get(0).isCancelled(), "it starts with the async event's state");
        assertTrue(fake.messages.isEmpty());
        listen(PlayerChatEvent.class, e -> e.setCancelled(false));
        Bridge.onPlayerChat(alice.uuid.toString(), new String[] {"y"});
        assertFalse(fake.messages.isEmpty(), "the legacy event uncancelled the message");
    }

    @Test
    void withoutALegacyListenerNoLegacyEventIsBuilt() {
        var alice = join("Alice");
        var async = listen(AsyncPlayerChatEvent.class);
        Bridge.onPlayerChat(alice.uuid.toString(), new String[] {"hi"});
        assertEquals(1, async.size());
        assertEquals(0, PlayerChatEvent.getHandlerList().getRegisteredListeners().length);
    }

    // ---- client reports and server links ----

    @Test
    void aCustomClickCarriesItsIdAndJsonPayload() {
        var alice = join("Alice");
        var seen = listen(PlayerCustomClickEvent.class);
        assertEquals(0, rich("custom_click", new String[] {alice.uuid.toString(), "mcs:button", "{\"a\":1,\"b\":[true]}"}, new double[0]));
        assertEquals("mcs:button", seen.get(0).getId().toString());
        assertEquals(1, seen.get(0).getData().getAsJsonObject().get("a").getAsInt());
        assertSame(bukkit(alice), seen.get(0).getPlayer());
        rich("custom_click", new String[] {alice.uuid.toString(), "mcs:none"}, new double[0]);
        assertNull(seen.get(1).getData(), "a packet without a payload has no data");
    }

    @Test
    void joiningPlayersGetTheServerLinksAPluginMayChange() {
        server.getServerLinks().addLink(ServerLinks.Type.WEBSITE, URI.create("https://example.org"));
        var seen = listen(PlayerLinksSendEvent.class, e -> {
            e.getLinks().addLink("Docs", URI.create("https://docs.example.org"));
            e.getLinks().removeLink(e.getLinks().getLink(ServerLinks.Type.WEBSITE));
        });
        var alice = join("Alice");
        fake.extCalls.clear();
        Bridge.onPlayerJoin(alice.uuid.toString(), new String[] {"joined"});
        assertEquals(1, seen.size());
        assertEquals(1, server.getServerLinks().getLinks().size(), "the server's own links are not changed");
        String call = fake.extCalls.stream().filter(c -> c.startsWith("server_links ")).findFirst().orElseThrow();
        assertTrue(call.contains("Docs") && call.contains("https://docs.example.org") && !call.contains("example.org\u0000"), call);
        assertFalse(call.contains("https://example.org"), "the removed link is not sent");
    }

    @Test
    void noLinksMeansNothingIsSent() {
        var alice = join("Alice");
        fake.extCalls.clear();
        var seen = listen(PlayerLinksSendEvent.class);
        Bridge.onPlayerJoin(alice.uuid.toString(), new String[] {"joined"});
        assertEquals(1, seen.size(), "the event fires even for an empty list");
        assertTrue(fake.extCalls.stream().noneMatch(c -> c.startsWith("server_links ")));
    }

    // ---- maps ----

    @Test
    void theFirstViewOfAMapFiresTheInitializeEventOnce() {
        var seen = listen(MapInitializeEvent.class);
        rich("map_initialize", new String[0], new double[] {5});
        rich("map_initialize", new String[0], new double[] {5});
        assertEquals(1, seen.size());
        assertEquals(5, seen.get(0).getMap().getId());
        server.getMap(6);
        assertEquals(2, seen.size(), "a map met for the first time through the API too");
        fake.callAnswers.put("map_create", new String[] {"7"});
        server.createMap(server.getWorlds().get(0));
        assertEquals(3, seen.size());
    }

    // ---- game events ----

    @Test
    void aSculkBlockReceivingAGameEventCanBeCancelled() {
        var seen = listen(BlockReceiveGameEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("block_receive_game_event", new String[] {"minecraft:step", ""}, new double[] {0, 3, 64, -4}));
        assertSame(GameEvent.STEP, seen.get(0).getEvent());
        assertEquals(3, seen.get(0).getBlock().getX());
        assertNull(seen.get(0).getEntity());
        assertEquals(0, rich("block_receive_game_event", new String[] {"minecraft:no_such", ""}, new double[] {0, 0, 0, 0}));
    }

    @Test
    void theBlockReceiveInterestBitFollowsTheListeners() {
        assertEquals(0, BlockEvents.interest() & BlockEvents.BLOCK_RECEIVE_GAME_EVENT);
        listen(BlockReceiveGameEvent.class);
        assertNotEquals(0, BlockEvents.interest() & BlockEvents.BLOCK_RECEIVE_GAME_EVENT);
        assertEquals(65536, BlockEvents.BLOCK_RECEIVE_GAME_EVENT);
    }

    // ---- remote console ----

    @Test
    void aRemoteCommandIsAnEventFromTheRconSender() {
        var seen = listen(RemoteServerCommandEvent.class);
        assertEquals(0, rich("remote_command", new String[] {"list"}, new double[0]));
        assertEquals("list", seen.get(0).getCommand());
        assertEquals("Rcon", seen.get(0).getSender().getName());
        assertTrue(seen.get(0).getSender() instanceof org.bukkit.command.RemoteConsoleCommandSender);
        assertTrue(seen.get(0).getSender().isOp());
        listen(RemoteServerCommandEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("remote_command", new String[] {"list"}, new double[0]));
    }

    @Test
    void aPluginCommandRunByRconAnswersAndWritesToTheConsole() {
        var who = new ArrayList<String>();
        server.commandMap().register("t", new Command("rconprobe") {
            @Override public boolean execute(CommandSender sender, String label, String[] args) {
                who.add(sender.getName());
                sender.sendMessage("probe ok");
                return true;
            }
        });
        assertEquals(C, rich("remote_command", new String[] {"rconprobe now"}, new double[0]));
        assertEquals(List.of("Rcon"), who);
        assertTrue(fake.console.contains("probe ok"), fake.console.toString());
    }

    // ---- hiding ----

    @Test
    void hidingTellsTheCoreAndShowingUndoesIt() {
        var alice = join("Alice");
        var bob = join("Bob");
        var a = bukkit(alice);
        var b = bukkit(bob);
        fake.extCalls.clear();
        a.hidePlayer(plugin, b);
        a.hidePlayer(plugin, b);
        String hide = "hide_entity " + alice.uuid + " " + bob.entityId + " 1 " + bob.uuid;
        assertEquals(List.of(hide), fake.extCalls.stream().filter(c -> c.startsWith("hide_entity")).toList());
        assertFalse(a.canSee(b));
        a.showPlayer(plugin, b);
        assertTrue(a.canSee(b));
        assertTrue(fake.extCalls.contains("hide_entity " + alice.uuid + " " + bob.entityId + " 0 " + bob.uuid));
        fake.extCalls.clear();
        a.hideEntity(plugin, b);
        a.hidePlayer(plugin, b);
        a.showPlayer(plugin, b);
        assertTrue(fake.extCalls.stream().noneMatch(c -> c.contains(bob.entityId + " 0 ")), "still hidden as an entity: no show yet");
        a.showEntity(plugin, b);
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.endsWith(" 0 " + bob.uuid)));
    }

    @Test
    void aHiddenPlayerWhoRejoinsIsHiddenAgain() {
        var alice = join("Alice");
        var bob = join("Bob");
        bukkit(alice).hidePlayer(plugin, bukkit(bob));
        fake.extCalls.clear();
        Bridge.onPlayerJoin(bob.uuid.toString(), new String[] {"joined"});
        assertTrue(fake.extCalls.contains("hide_entity " + alice.uuid + " " + bob.entityId + " 1 " + bob.uuid), fake.extCalls.toString());
    }
}
