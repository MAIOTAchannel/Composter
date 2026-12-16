//! Jukebox songs (`data/minecraft/jukebox_song`), in the order of the synchronised
//! `minecraft:jukebox_song` registry. Generated from the official data files.

/// `(song id, comparator output, length in seconds, sound event)`; the song id is also the
/// name of the `music_disc_*` item that plays it (`minecraft:music_disc_<id>`).
pub(super) const SONGS: [(&str, u8, f32, &str); 22] = [
    ("11", 11, 71.0, "minecraft:music_disc.11"),
    ("13", 1, 178.0, "minecraft:music_disc.13"),
    ("5", 15, 178.0, "minecraft:music_disc.5"),
    ("blocks", 3, 345.0, "minecraft:music_disc.blocks"),
    ("bounce", 8, 234.0, "minecraft:music_disc.bounce"),
    ("cat", 2, 185.0, "minecraft:music_disc.cat"),
    ("chirp", 4, 185.0, "minecraft:music_disc.chirp"),
    ("creator", 12, 176.0, "minecraft:music_disc.creator"),
    (
        "creator_music_box",
        11,
        73.0,
        "minecraft:music_disc.creator_music_box",
    ),
    ("far", 5, 174.0, "minecraft:music_disc.far"),
    (
        "lava_chicken",
        9,
        134.0,
        "minecraft:music_disc.lava_chicken",
    ),
    ("mall", 6, 197.0, "minecraft:music_disc.mall"),
    ("mellohi", 7, 96.0, "minecraft:music_disc.mellohi"),
    ("otherside", 14, 195.0, "minecraft:music_disc.otherside"),
    ("pigstep", 13, 149.0, "minecraft:music_disc.pigstep"),
    ("precipice", 13, 299.0, "minecraft:music_disc.precipice"),
    ("relic", 14, 218.0, "minecraft:music_disc.relic"),
    ("stal", 8, 150.0, "minecraft:music_disc.stal"),
    ("strad", 9, 188.0, "minecraft:music_disc.strad"),
    ("tears", 10, 175.0, "minecraft:music_disc.tears"),
    ("wait", 12, 238.0, "minecraft:music_disc.wait"),
    ("ward", 10, 251.0, "minecraft:music_disc.ward"),
];
