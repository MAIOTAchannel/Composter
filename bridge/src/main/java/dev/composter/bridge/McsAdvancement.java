package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collection;
import java.util.Date;
import java.util.List;
import java.util.Map;
import java.util.UUID;

import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.advancement.Advancement;
import org.bukkit.advancement.AdvancementDisplay;
import org.bukkit.advancement.AdvancementDisplayType;
import org.bukkit.advancement.AdvancementProgress;
import org.bukkit.advancement.AdvancementRequirement;
import org.bukkit.advancement.AdvancementRequirements;
import org.bukkit.inventory.ItemStack;

/** An advancement of the core's data pack; its progress per player lives in the core. */
final class McsAdvancement implements Advancement {
    private final McsServer server;
    private final NamespacedKey key;
    private final CoreBackend.AdvInfo info;

    private McsAdvancement(McsServer server, NamespacedKey key, CoreBackend.AdvInfo info) {
        this.server = server;
        this.key = key;
        this.info = info;
    }

    /** The advancement with this id ({@code minecraft:story/root}), or null when the data pack has none. */
    static McsAdvancement find(McsServer server, String id) {
        NamespacedKey key = NamespacedKey.fromString(id);
        if (key == null) return null;
        CoreBackend.AdvInfo info = server.core().advancementInfo(key.toString());
        return info == null ? null : new McsAdvancement(server, key, info);
    }

    @Override
    public NamespacedKey getKey() {
        return key;
    }

    @Override
    public Collection<String> getCriteria() {
        return List.copyOf(info.criteria());
    }

    @Override
    public AdvancementRequirements getRequirements() {
        List<AdvancementRequirement> groups = new ArrayList<>();
        for (List<String> group : info.requirements()) {
            groups.add(new AdvancementRequirement() {
                @Override public List<String> getRequiredCriteria() { return group; }
                @Override public boolean isStrict() { return group.size() == 1; }
            });
        }
        return () -> groups;
    }

    @Override
    public AdvancementDisplay getDisplay() {
        CoreBackend.AdvDisplay d = info.display();
        if (d == null) return null;
        AdvancementDisplayType type = switch (d.frame()) {
            case "challenge" -> AdvancementDisplayType.CHALLENGE;
            case "goal" -> AdvancementDisplayType.GOAL;
            default -> AdvancementDisplayType.TASK;
        };
        return new AdvancementDisplay() {
            @Override public String getTitle() { return d.title(); }
            @Override public String getDescription() { return d.description(); }
            @Override public ItemStack getIcon() {
                Material m = Material.matchMaterial(d.icon());
                return new ItemStack(m == null ? Material.AIR : m);
            }
            @Override public boolean shouldShowToast() { return d.toast(); }
            @Override public boolean shouldAnnounceChat() { return d.announce(); }
            @Override public boolean isHidden() { return d.hidden(); }
            @Override public float getX() { return d.x(); }
            @Override public float getY() { return d.y(); }
            @Override public AdvancementDisplayType getType() { return type; }
        };
    }

    @Override
    public boolean equals(Object o) {
        return o instanceof McsAdvancement a && a.key.equals(key);
    }

    @Override
    public int hashCode() {
        return key.hashCode();
    }

    @Override
    public String toString() {
        return "Advancement{" + key + "}";
    }

    /** One player's progress, read from the core on every call. */
    static final class Progress implements AdvancementProgress {
        private final McsServer server;
        private final UUID player;
        private final McsAdvancement advancement;

        Progress(McsServer server, UUID player, McsAdvancement advancement) {
            this.server = server;
            this.player = player;
            this.advancement = advancement;
        }

        private Map<String, Long> awarded() {
            Map<String, Long> m = server.core().advancementProgress(player, advancement.key.toString());
            if (m == null) throw new IllegalStateException("the player is offline");
            return m;
        }

        @Override public Advancement getAdvancement() { return advancement; }

        @Override
        public boolean isDone() {
            Map<String, Long> got = awarded();
            if (advancement.info.requirements().isEmpty()) return false;
            for (List<String> group : advancement.info.requirements()) {
                if (group.stream().noneMatch(got::containsKey)) return false;
            }
            return true;
        }

        private void checkCriterion(String criterion) {
            if (!advancement.info.criteria().contains(criterion)) {
                throw new IllegalArgumentException("unknown criterion " + criterion);
            }
        }

        @Override
        public boolean awardCriteria(String criteria) {
            checkCriterion(criteria);
            // The core stays silent while a plugin runs, so the grant event is fired here.
            if (awarded().containsKey(criteria)) return false;
            var who = server.getPlayer(player);
            if (who != null) {
                var event = new org.bukkit.event.player.PlayerAdvancementCriterionGrantEvent(who, advancement, criteria);
                Events.call(event);
                if (event.isCancelled()) return false;
            }
            boolean wasDone = isDone();
            boolean changed = server.core().changeCriterion(player, advancement.key.toString(), criteria, true) == 1;
            // Likewise the core fires no AdvancementDone while a plugin runs (CraftBukkit's PlayerAdvancements.award
            // fires PlayerAdvancementDoneEvent when the criterion completes the advancement); the rewards and the
            // announcement were already handled by the core.
            if (changed && who != null && !wasDone && isDone()) {
                Events.call(new org.bukkit.event.player.PlayerAdvancementDoneEvent(who, advancement));
            }
            return changed;
        }

        @Override
        public boolean revokeCriteria(String criteria) {
            checkCriterion(criteria);
            return server.core().changeCriterion(player, advancement.key.toString(), criteria, false) == 1;
        }

        @Override
        public Date getDateAwarded(String criteria) {
            Long when = awarded().get(criteria);
            return when == null ? null : new Date(when);
        }

        @Override
        public Collection<String> getRemainingCriteria() {
            Map<String, Long> got = awarded();
            List<String> out = new ArrayList<>();
            for (String c : advancement.info.criteria()) if (!got.containsKey(c)) out.add(c);
            return out;
        }

        @Override
        public Collection<String> getAwardedCriteria() {
            return List.copyOf(awarded().keySet());
        }
    }
}
