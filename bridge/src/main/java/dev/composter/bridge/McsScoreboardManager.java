package dev.composter.bridge;

import java.util.Objects;

import org.bukkit.entity.Player;
import org.bukkit.scoreboard.Scoreboard;

import dev.composter.bridge.stub.ScoreboardManagerStub;

/**
 * The main scoreboard and new ones, plus the once-per-tick sync of each player's {@code SIDEBAR} objective to the
 * core ({@code CoreApi::set_sidebar}): the sidebar is only re-sent to a player when its content changed since the
 * last send, and never more than once per tick however often the scoreboard changed.
 */
final class McsScoreboardManager extends ScoreboardManagerStub {
    private final McsServer server;
    private final McsScoreboard main = new McsScoreboard();

    McsScoreboardManager(McsServer server) {
        this.server = server;
    }

    @Override
    public Scoreboard getMainScoreboard() {
        return main;
    }

    @Override
    public Scoreboard getNewScoreboard() {
        return new McsScoreboard();
    }

    /** Called once per tick on the primary thread. */
    void flush() {
        for (Player pl : server.getOnlinePlayers()) {
            McsPlayer p = (McsPlayer) pl;
            Scoreboard sb = p.getScoreboard();
            Dto.Sidebar now = ((McsScoreboard) sb).sidebar();
            if (!Objects.equals(now, p.lastSidebar)) {
                if (server.core().setSidebar(p.getUniqueId(), now)) p.lastSidebar = now;
            }
        }
    }
}
