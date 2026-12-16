package dev.composter.bridge;

import java.util.List;

import org.bukkit.Server;
import org.bukkit.command.Command;
import org.bukkit.command.SimpleCommandMap;

/** The API's command map, plus a "changed" flag so the bridge can tell the core when the command list changed. */
final class McsCommandMap extends SimpleCommandMap {
    private volatile boolean dirty = true;

    McsCommandMap(Server server) {
        super(server);
    }

    java.util.Map<String, Command> known() {
        return knownCommands;
    }

    boolean takeDirty() {
        boolean d = dirty;
        dirty = false;
        return d;
    }

    @Override
    public boolean register(String label, String fallbackPrefix, Command command) {
        dirty = true;
        return super.register(label, fallbackPrefix, command);
    }

    @Override
    public boolean register(String fallbackPrefix, Command command) {
        dirty = true;
        return super.register(fallbackPrefix, command);
    }

    @Override
    public void registerAll(String fallbackPrefix, List<Command> commands) {
        dirty = true;
        super.registerAll(fallbackPrefix, commands);
    }

    @Override
    public void clearCommands() {
        dirty = true;
        super.clearCommands();
    }
}
