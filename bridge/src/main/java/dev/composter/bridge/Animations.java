package dev.composter.bridge;

import java.util.Locale;

import org.bukkit.EntityEffect;
import org.bukkit.SoundCategory;
import org.bukkit.inventory.EquipmentSlot;

/** Mappings from Bukkit's animation, sound-category and equipment-slot enums to what the core's views understand. */
final class Animations {
    static final int SWING_MAIN = 0;
    static final int SWING_OFF = 1;
    static final int HURT = 2;
    static final int DEATH = 3;
    static final int LOVE_HEARTS = 4;
    static final int FIREWORK_EXPLODE = 5;

    /** Animation codes from this value up are raw Java entity events (code minus this value). */
    static final int RAW_EVENT_BASE = 100;

    private Animations() {}

    /** The core animation of an entity effect (the well known ones, otherwise the raw entity event of the effect). */
    static int of(EntityEffect effect) {
        if (effect == null) throw new IllegalArgumentException("Entity effect cannot be null");
        return switch (effect) {
            case HURT -> HURT;
            case DEATH -> DEATH;
            case LOVE_HEARTS -> LOVE_HEARTS;
            case FIREWORK_EXPLODE -> FIREWORK_EXPLODE;
            // every other effect is a raw Java entity event of the effect's own byte, shown as is
            default -> RAW_EVENT_BASE + (effect.getData() & 0xFF);
        };
    }

    /** The lower case category name the sound packets use. */
    static String category(SoundCategory category) {
        if (category == null) throw new IllegalArgumentException("category");
        return switch (category) {
            case RECORDS -> "record";
            case BLOCKS -> "block";
            case PLAYERS -> "player";
            default -> category.name().toLowerCase(Locale.ROOT);
        };
    }

    /** Java 26.3 SoundSource IDs used by the sound packets. */
    static int soundSource(SoundCategory category) {
        return switch (category) {
            case null -> 0;
            case MASTER -> 0;
            case MUSIC -> 1;
            case RECORDS -> 2;
            case WEATHER -> 3;
            case BLOCKS -> 4;
            case HOSTILE -> 5;
            case NEUTRAL -> 6;
            case PLAYERS -> 7;
            case AMBIENT -> 8;
            case VOICE -> 9;
            case UI -> 10;
        };
    }

    /** The core's equipment slot index of a Bukkit slot (0 main hand, 1 off hand, 2 feet, 3 legs, 4 chest, 5 head, 6 body, 7 saddle). */
    static int slot(EquipmentSlot slot) {
        if (slot == null) throw new IllegalArgumentException("slot");
        return switch (slot) {
            case HAND -> 0;
            case OFF_HAND -> 1;
            case FEET -> 2;
            case LEGS -> 3;
            case CHEST -> 4;
            case HEAD -> 5;
            case BODY -> 6;
            case SADDLE -> 7;
        };
    }

    static String key(String sound) {
        return sound.indexOf(':') >= 0 ? sound : "minecraft:" + sound;
    }
}
