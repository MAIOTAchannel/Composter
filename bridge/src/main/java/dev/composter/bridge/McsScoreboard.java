package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collections;
import java.util.Comparator;
import java.util.EnumMap;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Set;

import org.bukkit.ChatColor;
import org.bukkit.OfflinePlayer;
import org.bukkit.scoreboard.Criteria;
import org.bukkit.scoreboard.DisplaySlot;
import org.bukkit.scoreboard.Objective;
import org.bukkit.scoreboard.RenderType;
import org.bukkit.scoreboard.Score;
import org.bukkit.scoreboard.Scoreboard;
import org.bukkit.scoreboard.Team;

import dev.composter.bridge.stub.ObjectiveStub;
import dev.composter.bridge.stub.ScoreStub;
import dev.composter.bridge.stub.ScoreboardStub;
import dev.composter.bridge.stub.TeamStub;

/**
 * A scoreboard: its state lives here (objectives, scores, teams). Only the {@link DisplaySlot#SIDEBAR} objective is
 * visible to clients, through {@link McsScoreboardManager#flush} and {@code CoreApi::set_sidebar}.
 */
final class McsScoreboard extends ScoreboardStub {
    final Map<String, McsObjective> objectives = new LinkedHashMap<>();
    final Map<DisplaySlot, McsObjective> slots = new EnumMap<>(DisplaySlot.class);
    final Map<String, McsTeam> teams = new LinkedHashMap<>();

    static void unregistered() {
        throw new IllegalStateException("Unregistered scoreboard component");
    }

    @Override
    public Objective registerNewObjective(String name, String criteria) {
        return registerNewObjective(name, McsCriteria.of(criteria), name, RenderType.INTEGER);
    }

    @Override
    public Objective registerNewObjective(String name, String criteria, String displayName) {
        return registerNewObjective(name, McsCriteria.of(criteria), displayName, RenderType.INTEGER);
    }

    @Override
    public Objective registerNewObjective(String name, String criteria, String displayName, RenderType type) {
        return registerNewObjective(name, McsCriteria.of(criteria), displayName, type);
    }

    @Override
    public Objective registerNewObjective(String name, Criteria criteria, String displayName) {
        return registerNewObjective(name, criteria, displayName, RenderType.INTEGER);
    }

    @Override
    public Objective registerNewObjective(String name, Criteria criteria, String displayName, RenderType type) {
        Objects.requireNonNull(name, "Objective name cannot be null");
        Objects.requireNonNull(criteria, "Criteria cannot be null");
        Objects.requireNonNull(displayName, "Display name cannot be null");
        if (name.length() > 32767) throw new IllegalArgumentException("The name '" + name + "' is longer than the limit");
        if (objectives.containsKey(name)) throw new IllegalArgumentException("An objective of name '" + name + "' already exists");
        McsObjective o = new McsObjective(this, name, criteria, displayName, type == null ? RenderType.INTEGER : type);
        objectives.put(name, o);
        return o;
    }

    @Override public Objective getObjective(String name) { return objectives.get(Objects.requireNonNull(name, "Name cannot be null")); }
    @Override public Objective getObjective(DisplaySlot slot) { return slots.get(Objects.requireNonNull(slot, "Display slot cannot be null")); }
    @Override public Set<Objective> getObjectives() { return Collections.unmodifiableSet(new LinkedHashSet<>(objectives.values())); }

    @Override
    public Set<Objective> getObjectivesByCriteria(String criteria) {
        Set<Objective> out = new LinkedHashSet<>();
        for (McsObjective o : objectives.values()) if (o.criteria.getName().equals(criteria)) out.add(o);
        return out;
    }

    @Override
    public Set<Objective> getObjectivesByCriteria(Criteria criteria) {
        return getObjectivesByCriteria(criteria.getName());
    }

    @Override
    public Set<Score> getScores(String entry) {
        Objects.requireNonNull(entry, "Entry cannot be null");
        Set<Score> out = new LinkedHashSet<>();
        for (McsObjective o : objectives.values()) if (o.scores.containsKey(entry)) out.add(new McsScore(o, entry));
        return out;
    }

    @Override public Set<Score> getScores(OfflinePlayer player) { return getScores(player.getName()); }

    @Override
    public void resetScores(String entry) {
        Objects.requireNonNull(entry, "Entry cannot be null");
        for (McsObjective o : objectives.values()) o.scores.remove(entry);
    }

    @Override public void resetScores(OfflinePlayer player) { resetScores(player.getName()); }

    @Override
    public Set<String> getEntries() {
        Set<String> out = new LinkedHashSet<>();
        for (McsObjective o : objectives.values()) out.addAll(o.scores.keySet());
        return Collections.unmodifiableSet(out);
    }

    /** The entries as offline players, as {@code CraftScoreboard.getPlayers} does. */
    static Set<OfflinePlayer> offline(Set<String> entries) {
        Set<OfflinePlayer> out = new LinkedHashSet<>();
        for (String entry : entries) out.add(org.bukkit.Bukkit.getOfflinePlayer(entry));
        return Collections.unmodifiableSet(out);
    }

    @Override
    public Set<OfflinePlayer> getPlayers() {
        return offline(getEntries());
    }

    @Override
    public void clearSlot(DisplaySlot slot) {
        slots.remove(Objects.requireNonNull(slot, "Slot cannot be null"));
    }

    @Override public Team getTeam(String name) { return teams.get(Objects.requireNonNull(name, "Name cannot be null")); }
    @Override public Set<Team> getTeams() { return Collections.unmodifiableSet(new LinkedHashSet<>(teams.values())); }

    @Override
    public Team registerNewTeam(String name) {
        Objects.requireNonNull(name, "Team name cannot be null");
        if (teams.containsKey(name)) throw new IllegalArgumentException("Team name '" + name + "' is already in use");
        McsTeam t = new McsTeam(this, name);
        teams.put(name, t);
        return t;
    }

    @Override
    public Team getEntryTeam(String entry) {
        Objects.requireNonNull(entry, "Entry cannot be null");
        for (McsTeam t : teams.values()) if (t.entries.contains(entry)) return t;
        return null;
    }

    @Override public Team getPlayerTeam(OfflinePlayer player) { return getEntryTeam(player.getName()); }

    /** The sidebar this scoreboard shows, or null when no objective is in the SIDEBAR slot. */
    Dto.Sidebar sidebar() {
        McsObjective o = slots.get(DisplaySlot.SIDEBAR);
        if (o == null) return null;
        List<Map.Entry<String, Integer>> rows = new ArrayList<>(o.scores.entrySet());
        rows.sort(Comparator.<Map.Entry<String, Integer>>comparingInt(Map.Entry::getValue).reversed()
                .thenComparing(Map.Entry::getKey));
        List<Dto.SidebarLine> lines = new ArrayList<>();
        for (Map.Entry<String, Integer> e : rows) {
            if (lines.size() == 15) break;
            McsTeam t = (McsTeam) getEntryTeam(e.getKey());
            String text = t == null ? e.getKey() : t.prefix + e.getKey() + t.suffix;
            lines.add(new Dto.SidebarLine(text, e.getValue()));
        }
        return new Dto.Sidebar(o.displayName, lines);
    }
}

/** An objective. */
final class McsObjective extends ObjectiveStub {
    final McsScoreboard board;
    final String name;
    final Criteria criteria;
    String displayName;
    RenderType renderType;
    final Map<String, Integer> scores = new HashMap<>();
    boolean registered = true;

    McsObjective(McsScoreboard board, String name, Criteria criteria, String displayName, RenderType renderType) {
        this.board = board;
        this.name = name;
        this.criteria = criteria;
        this.displayName = displayName;
        this.renderType = renderType;
    }

    private void check() {
        if (!registered) McsScoreboard.unregistered();
    }

    @Override public String getName() { check(); return name; }
    @Override public String getDisplayName() { check(); return displayName; }

    @Override
    public void setDisplayName(String name) {
        check();
        this.displayName = Objects.requireNonNull(name, "Display name cannot be null");
    }

    @Override public String getCriteria() { check(); return criteria.getName(); }
    @Override public Criteria getTrackedCriteria() { check(); return criteria; }
    @Override public boolean isModifiable() { check(); return !criteria.isReadOnly(); }
    @Override public Scoreboard getScoreboard() { check(); return board; }
    @Override public RenderType getRenderType() { check(); return renderType; }
    @Override public void setRenderType(RenderType type) { check(); this.renderType = Objects.requireNonNull(type, "RenderType cannot be null"); }

    @Override
    public void setDisplaySlot(DisplaySlot slot) {
        check();
        board.slots.values().removeIf(o -> o == this);
        if (slot != null) board.slots.put(slot, this);
    }

    @Override
    public DisplaySlot getDisplaySlot() {
        check();
        for (Map.Entry<DisplaySlot, McsObjective> e : board.slots.entrySet()) if (e.getValue() == this) return e.getKey();
        return null;
    }

    @Override
    public Score getScore(String entry) {
        check();
        return new McsScore(this, Objects.requireNonNull(entry, "Entry cannot be null"));
    }

    @Override public Score getScore(OfflinePlayer player) { return getScore(player.getName()); }

    @Override
    public void unregister() {
        check();
        board.objectives.remove(name);
        board.slots.values().removeIf(o -> o == this);
        registered = false;
    }
}

/** One entry's score in one objective. */
final class McsScore extends ScoreStub {
    private final McsObjective objective;
    private final String entry;

    McsScore(McsObjective objective, String entry) {
        this.objective = objective;
        this.entry = entry;
    }

    @Override public String getEntry() { return entry; }
    @Override public Objective getObjective() { return objective; }
    @Override public Scoreboard getScoreboard() { return objective.board; }
    @Override public OfflinePlayer getPlayer() { return org.bukkit.Bukkit.getOfflinePlayer(entry); }

    @Override
    public int getScore() {
        if (!objective.registered) McsScoreboard.unregistered();
        return objective.scores.getOrDefault(entry, 0);
    }

    @Override
    public void setScore(int score) {
        if (!objective.registered) McsScoreboard.unregistered();
        if (objective.criteria.isReadOnly()) throw new IllegalStateException("Cannot modify read-only score");
        objective.scores.put(entry, score);
    }

    @Override
    public boolean isScoreSet() {
        if (!objective.registered) McsScoreboard.unregistered();
        return objective.scores.containsKey(entry);
    }
}

/** A team (state only; clients never see teams). */
final class McsTeam extends TeamStub {
    final McsScoreboard board;
    final String name;
    String displayName;
    String prefix = "";
    String suffix = "";
    ChatColor color = ChatColor.RESET;
    boolean friendlyFire;
    boolean seeInvisible = true;
    org.bukkit.scoreboard.NameTagVisibility nameTags = org.bukkit.scoreboard.NameTagVisibility.ALWAYS;
    final Map<Option, OptionStatus> options = new EnumMap<>(Option.class);
    final Set<String> entries = new LinkedHashSet<>();
    boolean registered = true;

    McsTeam(McsScoreboard board, String name) {
        this.board = board;
        this.name = name;
        this.displayName = name;
    }

    private void check() {
        if (!registered) McsScoreboard.unregistered();
    }

    @Override public String getName() { check(); return name; }
    @Override public String getDisplayName() { check(); return displayName; }
    @Override public void setDisplayName(String n) { check(); displayName = Objects.requireNonNull(n, "Display name cannot be null"); }
    @Override public String getPrefix() { check(); return prefix; }
    @Override public void setPrefix(String p) { check(); prefix = Objects.requireNonNull(p, "Prefix cannot be null"); }
    @Override public String getSuffix() { check(); return suffix; }
    @Override public void setSuffix(String s) { check(); suffix = Objects.requireNonNull(s, "Suffix cannot be null"); }
    @Override public ChatColor getColor() { check(); return color; }
    @Override public void setColor(ChatColor c) { check(); color = Objects.requireNonNull(c, "Color cannot be null"); }
    @Override public boolean allowFriendlyFire() { check(); return friendlyFire; }
    @Override public void setAllowFriendlyFire(boolean v) { check(); friendlyFire = v; }
    @Override public boolean canSeeFriendlyInvisibles() { check(); return seeInvisible; }
    @Override public void setCanSeeFriendlyInvisibles(boolean v) { check(); seeInvisible = v; }
    @Override public org.bukkit.scoreboard.NameTagVisibility getNameTagVisibility() { check(); return nameTags; }
    @Override public void setNameTagVisibility(org.bukkit.scoreboard.NameTagVisibility v) { check(); nameTags = Objects.requireNonNull(v, "Visibility cannot be null"); }
    @Override public Scoreboard getScoreboard() { check(); return board; }

    @Override
    public OptionStatus getOption(Option option) {
        check();
        return options.getOrDefault(Objects.requireNonNull(option, "Option cannot be null"), OptionStatus.ALWAYS);
    }

    @Override
    public void setOption(Option option, OptionStatus status) {
        check();
        options.put(Objects.requireNonNull(option, "Option cannot be null"), Objects.requireNonNull(status, "Status cannot be null"));
    }

    @Override public Set<String> getEntries() { check(); return Collections.unmodifiableSet(new LinkedHashSet<>(entries)); }
    @Override public int getSize() { check(); return entries.size(); }
    @Override public boolean hasEntry(String e) { check(); return entries.contains(Objects.requireNonNull(e, "Entry cannot be null")); }

    @Override
    public void addEntry(String entry) {
        check();
        Objects.requireNonNull(entry, "Entry cannot be null");
        for (McsTeam t : board.teams.values()) t.entries.remove(entry);
        entries.add(entry);
    }

    @Override
    public boolean removeEntry(String entry) {
        check();
        return entries.remove(Objects.requireNonNull(entry, "Entry cannot be null"));
    }

    @Override public void addPlayer(OfflinePlayer p) { addEntry(p.getName()); }
    @Override public boolean removePlayer(OfflinePlayer p) { return removeEntry(p.getName()); }
    @Override public boolean hasPlayer(OfflinePlayer p) { return hasEntry(p.getName()); }

    @Override
    public Set<OfflinePlayer> getPlayers() {
        return McsScoreboard.offline(getEntries());
    }

    @Override
    public void unregister() {
        check();
        board.teams.remove(name);
        registered = false;
    }

    /** Unused marker so the HashSet import stays honest. */
    @SuppressWarnings("unused")
    private static final Set<String> NONE = new HashSet<>();
}

/** {@link Criteria}: only the name is meaningful; the vanilla-computed ones are never updated by the core. */
final class McsCriteria {
    private static final Map<String, Criteria> ALL = new java.util.concurrent.ConcurrentHashMap<>();

    private McsCriteria() {}

    static Criteria of(String name) {
        Objects.requireNonNull(name, "Criteria name cannot be null");
        return ALL.computeIfAbsent(name, n -> (Criteria) java.lang.reflect.Proxy.newProxyInstance(
                McsCriteria.class.getClassLoader(), new Class<?>[] {Criteria.class}, (p, m, a) -> switch (m.getName()) {
                    case "getName" -> n;
                    case "isReadOnly" -> n.equals("health") || n.startsWith("minecraft.") && false;
                    case "getDefaultRenderType" -> n.equals("health") ? RenderType.HEARTS : RenderType.INTEGER;
                    case "hashCode" -> n.hashCode();
                    case "equals" -> p == a[0];
                    case "toString" -> "Criteria[" + n + "]";
                    default -> Unhandled.call(p, m, a);
                }));
    }
}
