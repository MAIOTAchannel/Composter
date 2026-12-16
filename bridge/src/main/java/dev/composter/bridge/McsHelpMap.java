package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;

import org.bukkit.command.Command;
import org.bukkit.help.GenericCommandHelpTopic;
import org.bukkit.help.HelpMap;
import org.bukkit.help.HelpTopic;
import org.bukkit.help.HelpTopicFactory;

/**
 * The help topics: the ones plugins add, plus one for every registered command (a plugin's own topic factory wins
 * over the generic one).
 */
final class McsHelpMap implements HelpMap {
    private final McsCommandMap commands;
    private final Map<String, HelpTopic> topics = new TreeMap<>(String.CASE_INSENSITIVE_ORDER);
    private final Map<Class<?>, HelpTopicFactory<?>> factories = new LinkedHashMap<>();

    McsHelpMap(McsCommandMap commands) {
        this.commands = commands;
    }

    @Override
    public synchronized HelpTopic getHelpTopic(String name) {
        if (name == null) return null;
        HelpTopic explicit = topics.get(name);
        if (explicit != null) return explicit;
        if (name.startsWith("/")) {
            Command command = commands.getCommand(name.substring(1));
            if (command != null) return topicFor(command);
        }
        return null;
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    private HelpTopic topicFor(Command command) {
        for (Map.Entry<Class<?>, HelpTopicFactory<?>> e : factories.entrySet()) {
            if (e.getKey().isInstance(command)
                    || (command instanceof org.bukkit.command.PluginCommand pc && e.getKey().isInstance(pc.getExecutor()))) {
                HelpTopic t = ((HelpTopicFactory) e.getValue()).createTopic(command);
                if (t != null) return t;
            }
        }
        return new GenericCommandHelpTopic(command);
    }

    @Override
    public synchronized Collection<HelpTopic> getHelpTopics() {
        List<HelpTopic> out = new ArrayList<>(topics.values());
        Map<String, HelpTopic> byName = new TreeMap<>(String.CASE_INSENSITIVE_ORDER);
        for (Map.Entry<String, Command> e : commands.known().entrySet()) {
            if (e.getKey().indexOf(':') >= 0) continue;
            HelpTopic topic = topicFor(e.getValue());
            if (!topics.containsKey(topic.getName())) byName.putIfAbsent(topic.getName(), topic);
        }
        out.addAll(byName.values());
        return out;
    }

    @Override
    public synchronized void addTopic(HelpTopic topic) {
        if (topic == null) throw new IllegalArgumentException("topic");
        topics.put(topic.getName(), topic);
    }

    @Override
    public synchronized void clear() {
        topics.clear();
    }

    @Override
    public synchronized void registerHelpTopicFactory(Class<?> commandClass, HelpTopicFactory<?> factory) {
        if (!Command.class.isAssignableFrom(commandClass) && !org.bukkit.command.CommandExecutor.class.isAssignableFrom(commandClass)) {
            throw new IllegalArgumentException("commandClass must implement either Command or CommandExecutor!");
        }
        factories.put(commandClass, factory);
    }

    @Override
    public List<String> getIgnoredPlugins() {
        return new ArrayList<>();
    }
}
