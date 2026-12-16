package dev.composter.bridge;

import java.util.ArrayList;
import java.util.LinkedList;
import java.util.logging.Level;

import org.bukkit.conversations.Conversation;
import org.bukkit.conversations.ConversationAbandonedEvent;
import org.bukkit.conversations.ManuallyAbandonedConversationCanceller;

/**
 * The queue of conversations of one {@code Conversable} (a player or the console), with the semantics of
 * CraftBukkit's {@code ConversationTracker}: the first conversation is active, later ones wait, and input goes to the
 * active one.
 */
final class McsConversations {
    private final LinkedList<Conversation> queue = new LinkedList<>();
    private final McsServer server;

    McsConversations(McsServer server) {
        this.server = server;
    }

    synchronized boolean begin(Conversation conversation) {
        if (!queue.contains(conversation)) {
            queue.addLast(conversation);
            if (queue.getFirst() == conversation) {
                conversation.begin();
                conversation.outputNextPrompt();
            }
        }
        return true;
    }

    synchronized void abandon(Conversation conversation, ConversationAbandonedEvent details) {
        if (queue.isEmpty()) return;
        if (queue.getFirst() == conversation) conversation.abandon(details);
        queue.remove(conversation);
        if (!queue.isEmpty()) queue.getFirst().outputNextPrompt();
    }

    /** Abandons everything, for example when the player leaves. */
    synchronized void abandonAll() {
        for (Conversation c : new ArrayList<>(queue)) abandon(c, new ConversationAbandonedEvent(c, new ManuallyAbandonedConversationCanceller()));
    }

    synchronized void accept(String input) {
        if (queue.isEmpty()) return;
        try {
            queue.getFirst().acceptInput(input);
        } catch (HostPanic p) {
            throw p;
        } catch (Throwable t) {
            server.getLogger().log(Level.WARNING, String.format("Error handling conversation prompt%nInput: %s", input), t);
        }
    }

    synchronized boolean isConversing() {
        return !queue.isEmpty();
    }
}
