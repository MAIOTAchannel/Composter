package dev.composter.bridge;

import java.util.Map;

import org.bukkit.Material;
import org.bukkit.Statistic;
import org.bukkit.entity.EntityType;

/** Maps Bukkit statistics to the core's stat types and keys ({@code minecraft:custom}, {@code minecraft:mined}, ...). */
final class StatMap {
    private StatMap() {}

    /** The Bukkit untyped statistics whose custom stat id is not their lower-case name. */
    private static final Map<String, String> RENAMED = Map.ofEntries(
            Map.entry("DROP_COUNT", "drop"),
            Map.entry("PLAY_ONE_MINUTE", "play_time"),
            Map.entry("CAKE_SLICES_EATEN", "eat_cake_slice"),
            Map.entry("CAULDRON_FILLED", "fill_cauldron"),
            Map.entry("CAULDRON_USED", "use_cauldron"),
            Map.entry("ARMOR_CLEANED", "clean_armor"),
            Map.entry("BANNER_CLEANED", "clean_banner"),
            Map.entry("BREWINGSTAND_INTERACTION", "interact_with_brewingstand"),
            Map.entry("BEACON_INTERACTION", "interact_with_beacon"),
            Map.entry("DROPPER_INSPECTED", "inspect_dropper"),
            Map.entry("HOPPER_INSPECTED", "inspect_hopper"),
            Map.entry("DISPENSER_INSPECTED", "inspect_dispenser"),
            Map.entry("NOTEBLOCK_PLAYED", "play_noteblock"),
            Map.entry("NOTEBLOCK_TUNED", "tune_noteblock"),
            Map.entry("FLOWER_POTTED", "pot_flower"),
            Map.entry("TRAPPED_CHEST_TRIGGERED", "trigger_trapped_chest"),
            Map.entry("ENDERCHEST_OPENED", "open_enderchest"),
            Map.entry("ITEM_ENCHANTED", "enchant_item"),
            Map.entry("RECORD_PLAYED", "play_record"),
            Map.entry("FURNACE_INTERACTION", "interact_with_furnace"),
            Map.entry("CRAFTING_TABLE_INTERACTION", "interact_with_crafting_table"),
            Map.entry("CHEST_OPENED", "open_chest"),
            Map.entry("SHULKER_BOX_OPENED", "open_shulker_box"));

    /** {type, key} of a statistic; {@code null} when the core has no such stat. */
    static String[] core(Statistic s, Material m, EntityType e) {
        return switch (s.getType()) {
            case UNTYPED -> new String[] {"custom", RENAMED.getOrDefault(s.name(), s.name().toLowerCase(java.util.Locale.ROOT))};
            case ITEM, BLOCK -> {
                if (m == null) yield null;
                String type = switch (s) {
                    case MINE_BLOCK -> "mined";
                    case USE_ITEM -> "used";
                    case BREAK_ITEM -> "broken";
                    case CRAFT_ITEM -> "crafted";
                    case PICKUP -> "picked_up";
                    case DROP -> "dropped";
                    default -> null;
                };
                yield type == null ? null : new String[] {type, m.getKey().toString()};
            }
            case ENTITY -> {
                if (e == null || e.getKey() == null) yield null;
                yield new String[] {s == Statistic.ENTITY_KILLED_BY ? "killed_by" : "killed", e.getKey().toString()};
            }
        };
    }

    /** The Bukkit statistic of a core stat; {@code null} when there is none. */
    static Statistic bukkit(String type, String key) {
        String bare = key.startsWith("minecraft:") ? key.substring(10) : key;
        switch (type.startsWith("minecraft:") ? type.substring(10) : type) {
            case "custom" -> {
                for (Map.Entry<String, String> r : RENAMED.entrySet()) if (r.getValue().equals(bare)) return Statistic.valueOf(r.getKey());
                try {
                    Statistic s = Statistic.valueOf(bare.toUpperCase(java.util.Locale.ROOT));
                    return s.getType() == Statistic.Type.UNTYPED ? s : null;
                } catch (IllegalArgumentException ex) {
                    return null;
                }
            }
            case "mined" -> { return Statistic.MINE_BLOCK; }
            case "used" -> { return Statistic.USE_ITEM; }
            case "broken" -> { return Statistic.BREAK_ITEM; }
            case "crafted" -> { return Statistic.CRAFT_ITEM; }
            case "picked_up" -> { return Statistic.PICKUP; }
            case "dropped" -> { return Statistic.DROP; }
            case "killed" -> { return Statistic.KILL_ENTITY; }
            case "killed_by" -> { return Statistic.ENTITY_KILLED_BY; }
            default -> { return null; }
        }
    }
}
