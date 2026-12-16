package dev.composter.bridge;

import java.util.Locale;
import java.util.Map;
import java.util.Set;

import org.bukkit.MusicInstrument;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.Sound;
import org.bukkit.generator.structure.Structure;
import org.bukkit.generator.structure.StructureType;

/** The registry values whose API type is an abstract class rather than an interface: structures, their types, goat horns. */
final class ClassTypes {
    private ClassTypes() {}

    static final Set<String> STRUCTURES = Set.of("pillager_outpost", "mineshaft", "mineshaft_mesa", "mansion",
            "jungle_pyramid", "desert_pyramid", "igloo", "shipwreck", "shipwreck_beached", "swamp_hut", "stronghold",
            "monument", "ocean_ruin_cold", "ocean_ruin_warm", "fortress", "nether_fossil", "end_city",
            "buried_treasure", "bastion_remnant", "village_plains", "village_desert", "village_savanna",
            "village_snowy", "village_taiga", "ruined_portal", "ruined_portal_desert", "ruined_portal_jungle",
            "ruined_portal_swamp", "ruined_portal_mountain", "ruined_portal_ocean", "ruined_portal_nether",
            "ancient_city", "trail_ruins", "trial_chambers", "abandoned_camp_bamboo_jungle",
            "abandoned_camp_birch_forest", "abandoned_camp_cherry_grove", "abandoned_camp_dappled_forest",
            "abandoned_camp_flower_forest", "abandoned_camp_forest", "abandoned_camp_meadow",
            "abandoned_camp_old_growth_birch_forest", "abandoned_camp_old_growth_pine_taiga",
            "abandoned_camp_old_growth_spruce_taiga", "abandoned_camp_pale_garden", "abandoned_camp_savanna",
            "abandoned_camp_snowy_taiga", "abandoned_camp_sparse_jungle", "abandoned_camp_swamp",
            "abandoned_camp_taiga", "abandoned_camp_windswept_forest", "abandoned_camp_wooded_badlands");

    static final Set<String> STRUCTURE_TYPES = Set.of("buried_treasure", "desert_pyramid", "end_city", "fortress",
            "igloo", "jigsaw", "jungle_temple", "mineshaft", "nether_fossil", "ocean_monument", "ocean_ruin",
            "ruined_portal", "shipwreck", "stronghold", "swamp_hut", "woodland_mansion");

    static final Set<String> INSTRUMENTS = Set.of("ponder_goat_horn", "sing_goat_horn", "seek_goat_horn",
            "feel_goat_horn", "admire_goat_horn", "call_goat_horn", "yearn_goat_horn", "dream_goat_horn");

    /** The game events (`GameEvent`), by key; the core announces them under these names. */
    static final Set<String> GAME_EVENTS = Set.of("block_activate", "block_attach", "block_change", "block_close",
            "block_deactivate", "block_destroy", "block_detach", "block_open", "block_place", "bounce", "container_close",
            "container_open", "drink", "eat", "elytra_glide", "entity_damage", "entity_die", "entity_dismount",
            "entity_interact", "entity_mount", "entity_place", "entity_action", "equip", "explode", "flap",
            "fluid_pickup", "fluid_place", "hit_ground", "instrument_play", "item_interact_finish",
            "item_interact_start", "jukebox_play", "jukebox_stop_play", "lightning_strike", "note_block_play",
            "prime_fuse", "projectile_land", "projectile_shoot", "sculk_sensor_tendrils_clicking", "shear", "shriek",
            "splash", "step", "swim", "teleport", "unequip", "resonate_1", "resonate_2", "resonate_3", "resonate_4",
            "resonate_5", "resonate_6", "resonate_7", "resonate_8", "resonate_9", "resonate_10", "resonate_11",
            "resonate_12", "resonate_13", "resonate_14", "resonate_15");
    private static final Map<String, String> TYPE_OF = Map.ofEntries(
            Map.entry("mineshaft_mesa", "mineshaft"), Map.entry("mansion", "woodland_mansion"),
            Map.entry("jungle_pyramid", "jungle_temple"), Map.entry("shipwreck_beached", "shipwreck"),
            Map.entry("monument", "ocean_monument"), Map.entry("ocean_ruin_cold", "ocean_ruin"),
            Map.entry("ocean_ruin_warm", "ocean_ruin"));

    static Object create(Class<?> type, NamespacedKey key) {
        String n = key.getKey();
        if (type == Structure.class) return new McsStructure(key, typeOf(n));
        if (type == StructureType.class) return new McsStructureType(key);
        if (type == MusicInstrument.class) return new McsInstrument(key);
        if (type == org.bukkit.GameEvent.class) return new McsGameEvent(key);
        return null;
    }

    private static NamespacedKey typeOf(String structure) {
        String t = TYPE_OF.get(structure);
        if (t == null) {
            if (STRUCTURE_TYPES.contains(structure)) t = structure;
            else if (structure.startsWith("ruined_portal")) t = "ruined_portal";
            else t = "jigsaw";
        }
        return NamespacedKey.minecraft(t);
    }

    static final class McsGameEvent extends org.bukkit.GameEvent {
        private final NamespacedKey key;

        McsGameEvent(NamespacedKey key) { this.key = key; }

        @Override public NamespacedKey getKey() { return key; }
        @Override public boolean isRegistered() { return true; }
        @Override public NamespacedKey getKeyOrNull() { return key; }
        @Override public NamespacedKey getKeyOrThrow() { return key; }
        @Override public String toString() { return "GameEvent[" + key + "]"; }
    }
    static final class McsStructure extends Structure {
        private final NamespacedKey key;
        private final NamespacedKey type;

        McsStructure(NamespacedKey key, NamespacedKey type) {
            this.key = key;
            this.type = type;
        }

        @Override public StructureType getStructureType() { return Registry.STRUCTURE_TYPE.getOrThrow(type); }
        @Override public NamespacedKey getKey() { return key; }
        @Override public boolean isRegistered() { return true; }
        @Override public NamespacedKey getKeyOrNull() { return key; }
        @Override public NamespacedKey getKeyOrThrow() { return key; }
        @Override public String toString() { return "Structure[" + key + "]"; }
    }

    static final class McsStructureType extends StructureType {
        private final NamespacedKey key;

        McsStructureType(NamespacedKey key) { this.key = key; }

        @Override public NamespacedKey getKey() { return key; }
        @Override public boolean isRegistered() { return true; }
        @Override public NamespacedKey getKeyOrNull() { return key; }
        @Override public NamespacedKey getKeyOrThrow() { return key; }
        @Override public String toString() { return "StructureType[" + key + "]"; }
    }

    static final class McsInstrument extends MusicInstrument {
        private final NamespacedKey key;

        McsInstrument(NamespacedKey key) { this.key = key; }

        // Vanilla: every goat horn lasts 7 seconds and is heard up to 256 blocks away.
        @Override public float getDuration() { return 7.0f; }
        @Override public float getRange() { return 256.0f; }
        @Override public String getDescription() { return "item.minecraft.goat_horn.sound." + variant(); }
        @Override public Sound getSoundEvent() {
            return Registry.SOUNDS.get(NamespacedKey.minecraft("item.goat_horn.sound." + index()));
        }
        @Override public NamespacedKey getKey() { return key; }
        @Override public boolean isRegistered() { return true; }
        @Override public NamespacedKey getKeyOrNull() { return key; }
        @Override public NamespacedKey getKeyOrThrow() { return key; }

        private String variant() { return key.getKey().replace("_goat_horn", ""); }

        private int index() {
            return java.util.List.of("ponder", "sing", "seek", "feel", "admire", "call", "yearn", "dream").indexOf(variant());
        }
        @Override public String toString() { return "MusicInstrument[" + key + "]"; }
    }
}
