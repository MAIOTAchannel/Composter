package dev.composter.bridge;

import java.util.ArrayList;
import java.util.EnumSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import java.util.UUID;

import org.bukkit.NamespacedKey;
import org.bukkit.boss.BarColor;
import org.bukkit.boss.BarFlag;
import org.bukkit.boss.BarStyle;
import org.bukkit.boss.KeyedBossBar;
import org.bukkit.entity.Player;

/**
 * A boss bar a plugin created. The state lives here and every change is sent to the players on the bar as the
 * client's boss-event updates (the core does the packets); the core's own {@code /bossbar} bars are separate.
 */
final class McsBossBar implements KeyedBossBar {
    private final McsServer server;
    private final NamespacedKey key;
    private final UUID id = UUID.randomUUID();
    private final Set<UUID> players = new LinkedHashSet<>();
    private final Set<BarFlag> flags = EnumSet.noneOf(BarFlag.class);
    private String title;
    private BarColor color;
    private BarStyle style;
    private double progress = 1.0;
    private boolean visible = true;

    McsBossBar(McsServer server, NamespacedKey key, String title, BarColor color, BarStyle style, BarFlag... flags) {
        this.server = server;
        this.key = key;
        this.title = title == null ? "" : title;
        this.color = color == null ? BarColor.WHITE : color;
        this.style = style == null ? BarStyle.SOLID : style;
        if (flags != null) for (BarFlag f : flags) this.flags.add(f);
    }

    @Override public NamespacedKey getKey() { return key; }

    private int flagBits() {
        int bits = 0;
        if (flags.contains(BarFlag.DARKEN_SKY)) bits |= 1;
        if (flags.contains(BarFlag.PLAY_BOSS_MUSIC)) bits |= 2;
        if (flags.contains(BarFlag.CREATE_FOG)) bits |= 4;
        return bits;
    }

    private void add(UUID player) {
        server.core().bossBar(player, id, "add", title, Double.toString(progress), Integer.toString(color.ordinal()),
                Integer.toString(style.ordinal()), Integer.toString(flagBits()));
    }

    private void forEachShown(java.util.function.Consumer<UUID> action) {
        if (!visible) return;
        for (UUID p : new ArrayList<>(players)) action.accept(p);
    }

    /** Sends the whole bar again (after a change the client has no partial update for). */
    private void resend() {
        forEachShown(p -> {
            server.core().bossBar(p, id, "remove");
            add(p);
        });
    }

    @Override public synchronized String getTitle() { return title; }

    @Override
    public synchronized void setTitle(String title) {
        this.title = title == null ? "" : title;
        forEachShown(p -> server.core().bossBar(p, id, "name", this.title));
    }

    @Override public synchronized BarColor getColor() { return color; }

    @Override
    public synchronized void setColor(BarColor color) {
        if (color == null) throw new IllegalArgumentException("color");
        this.color = color;
        resend();
    }

    @Override public synchronized BarStyle getStyle() { return style; }

    @Override
    public synchronized void setStyle(BarStyle style) {
        if (style == null) throw new IllegalArgumentException("style");
        this.style = style;
        resend();
    }

    @Override
    public synchronized void addFlag(BarFlag flag) {
        if (flag == null) throw new IllegalArgumentException("flag");
        if (flags.add(flag)) resend();
    }

    @Override
    public synchronized void removeFlag(BarFlag flag) {
        if (flag == null) throw new IllegalArgumentException("flag");
        if (flags.remove(flag)) resend();
    }

    @Override public synchronized boolean hasFlag(BarFlag flag) { return flags.contains(flag); }

    @Override
    public synchronized void setProgress(double progress) {
        if (!(progress >= 0.0 && progress <= 1.0)) throw new IllegalArgumentException("Progress must be between 0.0 and 1.0 (" + progress + ")");
        this.progress = progress;
        forEachShown(p -> server.core().bossBar(p, id, "progress", Double.toString(this.progress)));
    }

    @Override public synchronized double getProgress() { return progress; }

    @Override
    public synchronized void addPlayer(Player player) {
        if (player == null) throw new IllegalArgumentException("player");
        if (players.add(player.getUniqueId()) && visible) add(player.getUniqueId());
    }

    @Override
    public synchronized void removePlayer(Player player) {
        if (player == null) throw new IllegalArgumentException("player");
        if (players.remove(player.getUniqueId()) && visible) server.core().bossBar(player.getUniqueId(), id, "remove");
    }

    @Override
    public synchronized void removeAll() {
        for (UUID p : new ArrayList<>(players)) {
            if (visible) server.core().bossBar(p, id, "remove");
        }
        players.clear();
    }

    @Override
    public synchronized List<Player> getPlayers() {
        List<Player> out = new ArrayList<>();
        for (UUID p : players) {
            Player online = server.getPlayer(p);
            if (online != null) out.add(online);
        }
        return java.util.Collections.unmodifiableList(out);
    }

    @Override
    public synchronized void setVisible(boolean visible) {
        if (this.visible == visible) return;
        this.visible = visible;
        for (UUID p : new ArrayList<>(players)) {
            if (visible) add(p);
            else server.core().bossBar(p, id, "remove");
        }
    }

    @Override public synchronized boolean isVisible() { return visible; }
    @Override public void show() { setVisible(true); }
    @Override public void hide() { setVisible(false); }

    /** The player left the server: the client forgets every bar, and so does this one. */
    synchronized void playerLeft(UUID player) {
        players.remove(player);
    }
}
