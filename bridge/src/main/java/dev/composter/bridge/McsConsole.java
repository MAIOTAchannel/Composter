package dev.composter.bridge;

import java.util.Set;

import org.bukkit.Server;
import org.bukkit.permissions.Permission;
import org.bukkit.permissions.PermissionAttachment;
import org.bukkit.permissions.PermissionAttachmentInfo;
import org.bukkit.plugin.Plugin;

import dev.composter.bridge.stub.ConsoleCommandSenderStub;

/** The server console: always op, output goes to the server log. */
final class McsConsole extends ConsoleCommandSenderStub {
    private final McsServer server;
    private final PermDelegate perms = new PermDelegate(this);

    private final McsConversations conversations;

    McsConsole(McsServer server) {
        this.server = server;
        this.conversations = new McsConversations(server);
    }

    @Override public boolean beginConversation(org.bukkit.conversations.Conversation conversation) { return conversations.begin(conversation); }

    @Override
    public void abandonConversation(org.bukkit.conversations.Conversation conversation) {
        conversations.abandon(conversation, new org.bukkit.conversations.ConversationAbandonedEvent(conversation, new org.bukkit.conversations.ManuallyAbandonedConversationCanceller()));
    }

    @Override
    public void abandonConversation(org.bukkit.conversations.Conversation conversation, org.bukkit.conversations.ConversationAbandonedEvent details) {
        conversations.abandon(conversation, details);
    }

    @Override public void acceptConversationInput(String input) { conversations.accept(input); }
    @Override public boolean isConversing() { return conversations.isConversing(); }

    /** Removes legacy colour codes, which mean nothing in a log. */
    static String plain(String text) {
        StringBuilder sb = new StringBuilder(text.length());
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            if (c == '§' && i + 1 < text.length()) {
                i++;
            } else {
                sb.append(c);
            }
        }
        return sb.toString();
    }

    @Override
    public void sendMessage(String message) {
        String text = plain(String.valueOf(message));
        if (!server.isPrimaryThread()) {
            // For example an async task: the core is out of reach, deliver on the next tick.
            server.defer(() -> server.core().consoleMessage(text));
            return;
        }
        try {
            server.core().consoleMessage(text);
        } catch (IllegalStateException outsideServerCall) {
            Natives.log(3, text); // the log is thread-safe
        }
    }

    @Override
    public void sendMessage(String... messages) {
        for (String m : messages) sendMessage(m);
    }

    @Override
    public void sendMessage(java.util.UUID sender, String message) {
        sendMessage(message);
    }

    @Override
    public void sendMessage(java.util.UUID sender, String... messages) {
        sendMessage(messages);
    }

    @Override
    public void sendRawMessage(String message) {
        sendMessage(message);
    }

    @Override
    public void sendRawMessage(java.util.UUID sender, String message) {
        sendMessage(message);
    }

    @Override
    public String getName() {
        return "CONSOLE";
    }

    @Override
    public Server getServer() {
        return server;
    }

    @Override
    public boolean isOp() {
        return true;
    }

    @Override
    public void setOp(boolean value) {
        throw new UnsupportedOperationException("Cannot change operator status of server console");
    }

    @Override
    public boolean isPermissionSet(String name) {
        return perms.isPermissionSet(name);
    }

    @Override
    public boolean isPermissionSet(Permission perm) {
        return perms.isPermissionSet(perm);
    }

    @Override
    public boolean hasPermission(String name) {
        return perms.hasPermission(name);
    }

    @Override
    public boolean hasPermission(Permission perm) {
        return perms.hasPermission(perm);
    }

    @Override
    public PermissionAttachment addAttachment(Plugin plugin, String name, boolean value) {
        return perms.addAttachment(plugin, name, value);
    }

    @Override
    public PermissionAttachment addAttachment(Plugin plugin) {
        return perms.addAttachment(plugin);
    }

    @Override
    public PermissionAttachment addAttachment(Plugin plugin, String name, boolean value, int ticks) {
        return perms.addAttachment(plugin, name, value, ticks);
    }

    @Override
    public PermissionAttachment addAttachment(Plugin plugin, int ticks) {
        return perms.addAttachment(plugin, ticks);
    }

    @Override
    public void removeAttachment(PermissionAttachment attachment) {
        perms.removeAttachment(attachment);
    }

    @Override
    public void recalculatePermissions() {
        perms.recalculatePermissions();
    }

    @Override
    public Set<PermissionAttachmentInfo> getEffectivePermissions() {
        return perms.getEffectivePermissions();
    }

    private org.bukkit.command.CommandSender.Spigot spigot;

    @Override
    public org.bukkit.command.CommandSender.Spigot spigot() {
        if (spigot == null) {
            spigot = new org.bukkit.command.CommandSender.Spigot() {
                @Override public void sendMessage(net.md_5.bungee.api.chat.BaseComponent component) { McsConsole.this.sendMessage(component.toLegacyText()); }
                @Override public void sendMessage(net.md_5.bungee.api.chat.BaseComponent... components) { McsConsole.this.sendMessage(net.md_5.bungee.api.chat.BaseComponent.toLegacyText(components)); }
                @Override public void sendMessage(java.util.UUID sender, net.md_5.bungee.api.chat.BaseComponent component) { sendMessage(component); }
                @Override public void sendMessage(java.util.UUID sender, net.md_5.bungee.api.chat.BaseComponent... components) { sendMessage(components); }
            };
        }
        return spigot;
    }
}
