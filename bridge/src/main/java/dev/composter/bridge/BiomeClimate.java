package dev.composter.bridge;

import java.util.HashMap;
import java.util.Map;

/** The base climate of every vanilla biome (temperature, downfall, frozen modifier), from the 26.3 biome definitions. */
final class BiomeClimate {
    private static final Map<String, double[]> CLIMATE = new HashMap<>();

    static {
        Map<String, double[]> m = CLIMATE;
        m.put("badlands", new double[] {2, 0, 0});
        m.put("bamboo_jungle", new double[] {0.95, 0.9, 0});
        m.put("basalt_deltas", new double[] {2, 0, 0});
        m.put("beach", new double[] {0.8, 0.4, 0});
        m.put("birch_forest", new double[] {0.6, 0.6, 0});
        m.put("cherry_grove", new double[] {0.5, 0.8, 0});
        m.put("cold_ocean", new double[] {0.5, 0.5, 0});
        m.put("crimson_forest", new double[] {2, 0, 0});
        m.put("dappled_forest", new double[] {0.6, 0.6, 0});
        m.put("dark_forest", new double[] {0.7, 0.8, 0});
        m.put("deep_cold_ocean", new double[] {0.5, 0.5, 0});
        m.put("deep_dark", new double[] {0.8, 0.4, 0});
        m.put("deep_frozen_ocean", new double[] {0.5, 0.5, 1});
        m.put("deep_lukewarm_ocean", new double[] {0.5, 0.5, 0});
        m.put("deep_ocean", new double[] {0.5, 0.5, 0});
        m.put("desert", new double[] {2, 0, 0});
        m.put("dripstone_caves", new double[] {0.8, 0.4, 0});
        m.put("end_barrens", new double[] {0.5, 0.5, 0});
        m.put("end_highlands", new double[] {0.5, 0.5, 0});
        m.put("end_midlands", new double[] {0.5, 0.5, 0});
        m.put("eroded_badlands", new double[] {2, 0, 0});
        m.put("flower_forest", new double[] {0.7, 0.8, 0});
        m.put("forest", new double[] {0.7, 0.8, 0});
        m.put("frozen_ocean", new double[] {0, 0.5, 1});
        m.put("frozen_peaks", new double[] {-0.7, 0.9, 0});
        m.put("frozen_river", new double[] {0, 0.5, 0});
        m.put("grove", new double[] {-0.2, 0.8, 0});
        m.put("ice_spikes", new double[] {0, 0.5, 0});
        m.put("jagged_peaks", new double[] {-0.7, 0.9, 0});
        m.put("jungle", new double[] {0.95, 0.9, 0});
        m.put("lukewarm_ocean", new double[] {0.5, 0.5, 0});
        m.put("lush_caves", new double[] {0.5, 0.5, 0});
        m.put("mangrove_swamp", new double[] {0.8, 0.9, 0});
        m.put("meadow", new double[] {0.5, 0.8, 0});
        m.put("mushroom_fields", new double[] {0.9, 1, 0});
        m.put("nether_wastes", new double[] {2, 0, 0});
        m.put("ocean", new double[] {0.5, 0.5, 0});
        m.put("old_growth_birch_forest", new double[] {0.6, 0.6, 0});
        m.put("old_growth_pine_taiga", new double[] {0.3, 0.8, 0});
        m.put("old_growth_spruce_taiga", new double[] {0.25, 0.8, 0});
        m.put("pale_garden", new double[] {0.7, 0.8, 0});
        m.put("plains", new double[] {0.8, 0.4, 0});
        m.put("river", new double[] {0.5, 0.5, 0});
        m.put("savanna_plateau", new double[] {2, 0, 0});
        m.put("savanna", new double[] {2, 0, 0});
        m.put("small_end_islands", new double[] {0.5, 0.5, 0});
        m.put("snowy_beach", new double[] {0.05, 0.3, 0});
        m.put("snowy_plains", new double[] {0, 0.5, 0});
        m.put("snowy_slopes", new double[] {-0.3, 0.9, 0});
        m.put("snowy_taiga", new double[] {-0.5, 0.4, 0});
        m.put("soul_sand_valley", new double[] {2, 0, 0});
        m.put("sparse_jungle", new double[] {0.95, 0.8, 0});
        m.put("stony_peaks", new double[] {1, 0.3, 0});
        m.put("stony_shore", new double[] {0.2, 0.3, 0});
        m.put("sulfur_caves", new double[] {0.8, 0.4, 0});
        m.put("sunflower_plains", new double[] {0.8, 0.4, 0});
        m.put("swamp", new double[] {0.8, 0.9, 0});
        m.put("taiga", new double[] {0.25, 0.8, 0});
        m.put("the_end", new double[] {0.5, 0.5, 0});
        m.put("the_void", new double[] {0.5, 0.5, 0});
        m.put("warm_ocean", new double[] {0.5, 0.5, 0});
        m.put("warped_forest", new double[] {2, 0, 0});
        m.put("windswept_forest", new double[] {0.2, 0.3, 0});
        m.put("windswept_gravelly_hills", new double[] {0.2, 0.3, 0});
        m.put("windswept_hills", new double[] {0.2, 0.3, 0});
        m.put("windswept_savanna", new double[] {2, 0, 0});
        m.put("wooded_badlands", new double[] {2, 0, 0});
    }

    private BiomeClimate() {}

    private static double[] of(String key) {
        double[] c = CLIMATE.get(key.startsWith("minecraft:") ? key.substring(10) : key);
        return c == null ? new double[] {0.8, 0.4, 0} : c;
    }

    /** Biome.getTemperature: the base value lowered above 17 blocks over sea level (the noise term is left out). */
    static double temperature(String biome, int y) {
        double t = of(biome)[0];
        int above = y - (63 + 17);
        return above > 0 ? t - above * 0.05 / 40.0 : t;
    }

    static double humidity(String biome) {
        return of(biome)[1];
    }
}
