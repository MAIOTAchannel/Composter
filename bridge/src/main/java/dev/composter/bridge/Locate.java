package dev.composter.bridge;

import java.util.List;
import java.util.Locale;
import java.util.Map;

import org.bukkit.Location;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.block.Biome;
import org.bukkit.generator.structure.Structure;
import org.bukkit.generator.structure.StructureType;
import org.bukkit.util.BiomeSearchResult;
import org.bukkit.util.StructureSearchResult;

/**
 * {@code World.locateNearest*}: the structure and biome search of the core's world generator (the one behind
 * {@code /locate}). A structure type stands for several structures (a village is five), so the search runs over
 * each of them and keeps the nearest.
 */
final class Locate {
    private Locate() {}

    /** The structures of each {@code generator.structure.StructureType} (by its key), as the vanilla data pack defines them. */
    private static final Map<String, List<String>> TYPES = Map.ofEntries(
            Map.entry("mineshaft", List.of("mineshaft", "mineshaft_mesa")),
            Map.entry("buried_treasure", List.of("buried_treasure")),
            Map.entry("desert_pyramid", List.of("desert_pyramid")),
            Map.entry("end_city", List.of("end_city")),
            Map.entry("fortress", List.of("fortress")),
            Map.entry("igloo", List.of("igloo")),
            Map.entry("jigsaw", List.of("pillager_outpost", "village_plains", "village_desert", "village_savanna",
                    "village_snowy", "village_taiga", "ancient_city", "bastion_remnant", "trail_ruins", "trial_chambers")),
            Map.entry("jungle_temple", List.of("jungle_pyramid")),
            Map.entry("nether_fossil", List.of("nether_fossil")),
            Map.entry("ocean_monument", List.of("monument")),
            Map.entry("ocean_ruin", List.of("ocean_ruin_cold", "ocean_ruin_warm")),
            Map.entry("ruined_portal", List.of("ruined_portal", "ruined_portal_desert", "ruined_portal_jungle",
                    "ruined_portal_swamp", "ruined_portal_mountain", "ruined_portal_ocean", "ruined_portal_nether")),
            Map.entry("shipwreck", List.of("shipwreck", "shipwreck_beached")),
            Map.entry("stronghold", List.of("stronghold")),
            Map.entry("swamp_hut", List.of("swamp_hut")),
            Map.entry("woodland_mansion", List.of("mansion")));

    /** The structures of the legacy {@code org.bukkit.StructureType} (by its name). */
    private static final Map<String, List<String>> LEGACY = Map.ofEntries(
            Map.entry("mineshaft", TYPES.get("mineshaft")),
            Map.entry("village", List.of("village_plains", "village_desert", "village_savanna", "village_snowy", "village_taiga")),
            Map.entry("nether_fortress", TYPES.get("fortress")),
            Map.entry("stronghold", TYPES.get("stronghold")),
            Map.entry("jungle_pyramid", TYPES.get("jungle_temple")),
            Map.entry("ocean_ruin", TYPES.get("ocean_ruin")),
            Map.entry("desert_pyramid", TYPES.get("desert_pyramid")),
            Map.entry("igloo", TYPES.get("igloo")),
            Map.entry("swamp_hut", TYPES.get("swamp_hut")),
            Map.entry("ocean_monument", TYPES.get("ocean_monument")),
            Map.entry("end_city", TYPES.get("end_city")),
            Map.entry("woodland_mansion", TYPES.get("woodland_mansion")),
            Map.entry("buried_treasure", TYPES.get("buried_treasure")),
            Map.entry("shipwreck", TYPES.get("shipwreck")),
            Map.entry("pillager_outpost", List.of("pillager_outpost")),
            Map.entry("nether_fossil", TYPES.get("nether_fossil")),
            Map.entry("ruined_portal", TYPES.get("ruined_portal")),
            Map.entry("bastion_remnant", List.of("bastion_remnant")));

    static List<String> structuresOf(StructureType type) {
        return TYPES.getOrDefault(type.getKey().getKey(), List.of());
    }

    static List<String> structuresOf(org.bukkit.StructureType legacy) {
        return LEGACY.getOrDefault(legacy.getName().toLowerCase(Locale.ROOT), List.of());
    }

    /** The nearest of {@code names} (structure ids) to {@code origin}: {@code {name, x, z}} or null. */
    private static Object[] nearestStructure(McsWorld world, Location origin, List<String> names, int radius) {
        Object[] best = null;
        double bestD = Double.MAX_VALUE;
        for (String name : names) {
            String[] r = world.server().core().call("locate_structure", world.key(), name,
                    Integer.toString(origin.getBlockX()), Integer.toString(origin.getBlockZ()), Integer.toString(radius));
            if (r == null || r.length < 2) continue;
            int x = Integer.parseInt(r[0]);
            int z = Integer.parseInt(r[1]);
            double dx = x - origin.getBlockX();
            double dz = z - origin.getBlockZ();
            double d = dx * dx + dz * dz;
            if (d < bestD) {
                bestD = d;
                best = new Object[] {name, x, z};
            }
        }
        return best;
    }

    static StructureSearchResult structures(McsWorld world, Location origin, List<String> names, int radius) {
        if (origin == null) throw new IllegalArgumentException("origin");
        if (radius < 1) throw new IllegalArgumentException("radius must be positive");
        Object[] hit = nearestStructure(world, origin, names, radius);
        if (hit == null) return null;
        // Like vanilla's locate, the position is the structure's chunk (y 0 for the game; the search ignores height).
        Location at = new Location(world, (int) hit[1], 0, (int) hit[2]);
        Structure structure = Registry.STRUCTURE.get(NamespacedKey.minecraft((String) hit[0]));
        return new StructureSearchResult() {
            @Override public Structure getStructure() { return structure; }
            @Override public Location getLocation() { return at.clone(); }
        };
    }

    static Location legacy(McsWorld world, Location origin, org.bukkit.StructureType type, int radius) {
        StructureSearchResult r = structures(world, origin, structuresOf(type), radius);
        return r == null ? null : r.getLocation();
    }

    static BiomeSearchResult biomes(McsWorld world, Location origin, int radius, Biome... biomes) {
        if (origin == null) throw new IllegalArgumentException("origin");
        if (radius < 1) throw new IllegalArgumentException("radius must be positive");
        Biome bestBiome = null;
        Location best = null;
        double bestD = Double.MAX_VALUE;
        for (Biome biome : biomes) {
            String[] r = world.server().core().call("locate_biome", world.key(), biome.getKey().toString(),
                    Integer.toString(origin.getBlockX()), Integer.toString(origin.getBlockY()), Integer.toString(origin.getBlockZ()),
                    Integer.toString(radius));
            if (r == null || r.length < 3) continue;
            Location at = new Location(world, Integer.parseInt(r[0]), Integer.parseInt(r[1]), Integer.parseInt(r[2]));
            double d = at.distanceSquared(origin);
            if (d < bestD) {
                bestD = d;
                best = at;
                bestBiome = biome;
            }
        }
        if (best == null) return null;
        Biome found = bestBiome;
        Location at = best;
        return new BiomeSearchResult() {
            @Override public Biome getBiome() { return found; }
            @Override public Location getLocation() { return at.clone(); }
        };
    }
}
