package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.util.List;

import org.bukkit.Location;
import org.bukkit.Sound;
import org.bukkit.SoundCategory;
import org.bukkit.World;
import org.bukkit.entity.Player;
import org.junit.jupiter.api.Test;

import dev.composter.bridge.Dto.Pos;
import dev.composter.bridge.FakeBackend.PlayedSound;

class SoundTest extends Env {
    @Test
    void worldSoundsForwardEveryCategoryAndTheSuppliedSeed() {
        World world = server.world(0);
        Location at = new Location(world, -4.5, 66.25, 8.5);
        var categories = List.of(SoundCategory.MASTER, SoundCategory.MUSIC, SoundCategory.RECORDS,
                SoundCategory.WEATHER, SoundCategory.BLOCKS, SoundCategory.HOSTILE, SoundCategory.NEUTRAL,
                SoundCategory.PLAYERS, SoundCategory.AMBIENT, SoundCategory.VOICE, SoundCategory.UI);
        for (int source = 0; source < categories.size(); source++) {
            long seed = Long.MIN_VALUE + source;
            world.playSound(at, Sound.ENTITY_ARROW_HIT, categories.get(source), 0.75f, 1.25f, seed);
            assertEquals(new PlayedSound(null, new Pos(-4.5, 66.25, 8.5), "minecraft:entity.arrow.hit",
                    0.75f, 1.25f, source, seed), fake.sounds.getLast());
        }
        assertEquals(categories.size(), fake.sounds.size());
    }

    @Test
    void entityOverloadsForwardTheirPositionCategoryAndSeed() {
        Player listener = bukkit(join("listener"));
        Player emitter = bukkit(join("emitter"));
        World world = emitter.getWorld();
        Location at = new Location(world, 10.5, 85, -12.75);
        assertTrue(emitter.teleport(at));

        listener.playSound(emitter, Sound.ENTITY_ARROW_HIT, SoundCategory.PLAYERS, 1f, 0.5f, -123L);
        world.playSound(emitter, "test:chime", SoundCategory.UI, 2f, 1.5f, Long.MAX_VALUE);

        Pos position = new Pos(10.5, 85, -12.75);
        assertEquals(List.of(
                new PlayedSound(listener.getUniqueId(), position, "minecraft:entity.arrow.hit", 1f, 0.5f, 7, -123L),
                new PlayedSound(null, position, "test:chime", 2f, 1.5f, 10, Long.MAX_VALUE)), fake.sounds);
    }

    @Test
    void unseededOverloadsGenerateSeedsAndDefaultToMaster() {
        Player listener = bukkit(join("listener"));
        Location at = listener.getLocation();
        World world = at.getWorld();
        for (int i = 0; i < 4; i++) {
            listener.playSound(at, "test:chime", 1f, 1f);
            world.playSound(at, "test:chime", 1f, 1f);
        }
        assertEquals(8, fake.sounds.size());
        for (PlayedSound sound : fake.sounds) {
            assertEquals(0, sound.source());
        }
        assertTrue(fake.sounds.stream().filter(sound -> sound.player() != null)
                .mapToLong(PlayedSound::seed).distinct().count() > 1);
        assertTrue(fake.sounds.stream().filter(sound -> sound.player() == null)
                .mapToLong(PlayedSound::seed).distinct().count() > 1);
    }
}
