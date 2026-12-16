package dev.composter.bridge;

import java.io.File;
import java.lang.reflect.Proxy;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.List;
import java.util.function.Consumer;
import java.util.logging.Logger;

import org.bukkit.event.Event;
import org.bukkit.event.EventPriority;
import org.bukkit.event.HandlerList;
import org.bukkit.event.Listener;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.PluginDescriptionFile;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.BeforeEach;

/** Boots the bridge over a {@link FakeBackend} on the test thread (which is the tick thread). */
abstract class Env {
    FakeBackend fake;
    McsServer server;
    File dir;
    Plugin plugin;
    private final Listener listener = new Listener() {};

    @BeforeEach
    void boot() throws Exception {
        dir = Files.createTempDirectory("composter-bridge-test").toFile();
        fake = new FakeBackend();
        fake.tickThread(Thread.currentThread());
        String err = Bridge.boot(fake, new File(dir, "plugins"), new File(dir, "server"));
        if (err != null) throw new AssertionError(err);
        server = Bridge.server();
        plugin = fakePlugin();
    }

    @AfterEach
    void shutdown() {
        if (plugin != null) HandlerList.unregisterAll(plugin);
        Bridge.resetForTest();
        deleteTree(dir);
    }

    private static void deleteTree(File f) {
        if (f == null) return;
        File[] kids = f.listFiles();
        if (kids != null) for (File k : kids) deleteTree(k);
        f.delete();
    }

    private Plugin fakePlugin() {
        PluginDescriptionFile desc = new PluginDescriptionFile("EnvTest", "1", "x.Y");
        Logger log = Logger.getLogger("EnvTest");
        return (Plugin) Proxy.newProxyInstance(Env.class.getClassLoader(), new Class<?>[] {Plugin.class}, (p, m, a) -> switch (m.getName()) {
            case "isEnabled", "isNaggable" -> true;
            case "getName" -> "EnvTest";
            case "getDescription" -> desc;
            case "getLogger" -> log;
            case "getServer" -> server;
            case "hashCode" -> System.identityHashCode(p);
            case "equals" -> p == a[0];
            case "toString" -> "EnvTest";
            default -> {
                Class<?> r = m.getReturnType();
                yield r == boolean.class ? (Object) false : r.isPrimitive() ? (Object) 0 : null;
            }
        });
    }

    /** Registers a handler for {@code type} (monitor-free, NORMAL priority) and returns the list of events seen. */
    <E extends Event> List<E> listen(Class<E> type, Consumer<E> handler) {
        List<E> seen = new ArrayList<>();
        server.getPluginManager().registerEvent(type, listener, EventPriority.NORMAL, (l, e) -> {
            if (type.isInstance(e)) {
                E ev = type.cast(e);
                seen.add(ev);
                handler.accept(ev);
            }
        }, plugin);
        return seen;
    }

    /**
     * Like {@link #listen(Class, Consumer)} for an event whose API class has no static {@code getHandlerList} (so
     * {@code registerEvent} refuses it): the handler goes straight into the event's own {@link org.bukkit.event.HandlerList}.
     */
    <E extends Event> List<E> listenDirect(Class<E> type, org.bukkit.event.HandlerList handlers, Consumer<E> handler) {
        List<E> seen = new ArrayList<>();
        handlers.register(new org.bukkit.plugin.RegisteredListener(listener, (l, e) -> {
            if (type.isInstance(e)) {
                E ev = type.cast(e);
                seen.add(ev);
                handler.accept(ev);
            }
        }, EventPriority.NORMAL, plugin, false));
        return seen;
    }

    <E extends Event> List<E> listen(Class<E> type) {
        return listen(type, e -> {});
    }

    FakeBackend.P join(String name) {
        FakeBackend.P p = fake.addPlayer(name);
        server.refreshOnline();
        return p;
    }

    McsPlayer bukkit(FakeBackend.P p) {
        return server.playerFor(p.uuid);
    }

    static dev.composter.bridge.Dto.Stack st(org.bukkit.Material m, int count) {
        return dev.composter.bridge.Dto.Stack.of(Items.itemId(m), count);
    }
}
