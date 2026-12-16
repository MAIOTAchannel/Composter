package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.World;
import org.junit.jupiter.api.Test;

/** {@code World} weather methods over the core's weather counters. */
class WorldWeatherTest extends Env {
    private World world() {
        return server.getWorlds().get(0);
    }

    @Test
    void cancelledChangesKeepCountersAndReentrantSettersDoNotRepeatTheEvent() {
        World w = world();
        var rain = listen(org.bukkit.event.weather.WeatherChangeEvent.class, e -> {
            e.getWorld().setStorm(e.toWeatherState());
            e.setCancelled(true);
        });
        var thunder = listen(org.bukkit.event.weather.ThunderChangeEvent.class, e -> e.setCancelled(true));
        w.setWeatherDuration(12);
        w.setThunderDuration(34);
        w.setClearWeatherDuration(56);
        w.setStorm(true);
        w.setThundering(true);
        assertEquals(1, rain.size());
        assertEquals(1, thunder.size());
        assertArrayEquals(new int[] {56, 12, 34, 0, 0}, fake.weather);
        w.setStorm(false);
        w.setThundering(false);
        assertEquals(1, rain.size());
        assertEquals(1, thunder.size());
    }

    @Test
    void lightningAndBoltLocationUseTheNotifiedDimension() {
        var seen = listen(org.bukkit.event.weather.LightningStrikeEvent.class);
        Events.generic("lightning", new String[0], new double[] {12, 80, -2, 1});
        assertEquals(1, seen.size());
        var event = seen.getFirst();
        assertSame(server.world(1), event.getWorld());
        assertSame(event.getWorld(), event.getLightning().getWorld());
        assertSame(event.getWorld(), event.getLightning().getLocation().getWorld());
    }

    @Test
    void stormAndThunderMapToTheCoreFlagsAndResetTheirDurations() {
        World w = world();
        assertFalse(w.hasStorm());
        assertTrue(w.isClearWeather());

        w.setWeatherDuration(500);
        w.setClearWeatherDuration(70);
        w.setStorm(true);
        assertTrue(w.hasStorm());
        assertEquals(0, w.getWeatherDuration(), "legacy behaviour: setStorm resets the duration");
        assertEquals(0, w.getClearWeatherDuration());
        assertFalse(w.isClearWeather());
        assertArrayEquals(new int[] {0, 0, 0, 1, 0}, fake.weather);

        w.setThunderDuration(900);
        assertEquals(900, w.getThunderDuration());
        w.setThundering(true);
        assertTrue(w.isThundering());
        assertEquals(0, w.getThunderDuration());
        assertArrayEquals(new int[] {0, 0, 0, 1, 1}, fake.weather);

        w.setStorm(false);
        w.setThundering(false);
        assertTrue(w.isClearWeather());
    }
}
