package dev.composter.bridge;

import java.util.List;

/**
 * Which {@code org.bukkit.block.data.type} interfaces a block's data implements: the interface whose snake case name is
 * the block's name or its last words ({@code Bell}, {@code OakDoor} as {@code Door}, {@code StoneButton} as {@code Switch}),
 * with the few CraftBukkit groupings that do not follow the name ({@code Dispenser} also for droppers,
 * {@code GlassPane} also for bars, ...). The accessors of these interfaces are read off the block's properties by
 * {@code McsBlockData}.
 */
final class BlockDataTypes {
    private BlockDataTypes() {}

    private static final String[] TYPES = {"AmethystCluster", "Bamboo", "Barrel", "Bed", "Beehive", "Bell", "BigDripleaf", "BrewingStand",
        "BubbleColumn", "Cake", "CalibratedSculkSensor", "Campfire", "Candle", "CaveVines", "CaveVinesPlant", "Chain", "Chest",
        "ChiseledBookshelf", "Cocoa", "CommandBlock", "Comparator", "CopperBulb", "CopperGolemStatue", "CoralWallFan", "Crafter",
        "CreakingHeart", "DaylightDetector", "DecoratedPot", "Dispenser", "Door", "DriedGhast", "Dripleaf", "EndPortalFrame", "EnderChest",
        "Farmland", "Fence", "Fire", "FlowerBed", "Furnace", "Gate", "GlassPane", "GlowLichen", "Grindstone", "HangingMoss", "HangingSign",
        "Hopper", "Jigsaw", "Jukebox", "Ladder", "Lantern", "LeafLitter", "Leaves", "Lectern", "Light", "LightningRod", "MangrovePropagule",
        "MossyCarpet", "NoteBlock", "Observer", "PinkPetals", "Piston", "PistonHead", "PitcherCrop", "PointedDripstone", "PotentSulfur",
        "RedstoneRail", "RedstoneWallTorch", "RedstoneWire", "Repeater", "ResinClump", "RespawnAnchor", "Sapling", "Scaffolding",
        "SculkCatalyst", "SculkSensor", "SculkShrieker", "SculkVein", "SeaPickle", "Shelf", "ShelfMushroom", "Sign", "Skull", "Slab",
        "SmallDripleaf", "Snow", "Stairs", "StructureBlock", "Switch", "TNT", "TechnicalPiston", "TestBlock", "TrapDoor", "TrialSpawner",
        "Tripwire", "TripwireHook", "TurtleEgg", "Vault", "Wall", "WallHangingSign", "WallSign", "WallSkull"};

    private static String snake(String camel) {
        return camel.replaceAll("([a-z0-9])([A-Z])", "$1_$2").toLowerCase(java.util.Locale.ROOT);
    }

    private static boolean matches(String type, String n) {
        String s = snake(type);
        return switch (type) {
            case "Sign" -> n.endsWith("_sign") && !n.contains("wall") && !n.contains("hanging");
            case "WallSign" -> n.endsWith("_wall_sign");
            case "HangingSign" -> n.endsWith("_hanging_sign") && !n.contains("wall");
            case "WallHangingSign" -> n.endsWith("_wall_hanging_sign");
            case "Skull" -> (n.endsWith("_skull") || n.equals("zombie_head") || n.equals("creeper_head") || n.equals("dragon_head")
                    || n.equals("piglin_head") || n.equals("player_head")) && !n.contains("wall");
            case "WallSkull" -> n.endsWith("_wall_skull") || n.endsWith("_wall_head");
            case "Wall" -> n.endsWith("_wall");
            case "Switch" -> n.equals("lever") || n.endsWith("_button");
            case "Dispenser" -> n.equals("dispenser") || n.equals("dropper");
            case "Furnace" -> n.equals("furnace") || n.equals("blast_furnace") || n.equals("smoker");
            case "GlassPane" -> n.endsWith("glass_pane") || n.equals("iron_bars") || n.endsWith("_bars");
            case "Chain" -> n.equals("iron_chain") || n.endsWith("_chain");
            case "Beehive" -> n.equals("beehive") || n.equals("bee_nest");
            case "Campfire" -> n.equals("campfire") || n.equals("soul_campfire");
            case "Lantern" -> n.equals("lantern") || n.equals("soul_lantern") || n.endsWith("_copper_lantern");
            case "Piston" -> n.equals("piston") || n.equals("sticky_piston");
            case "RedstoneRail" -> n.equals("powered_rail") || n.equals("detector_rail") || n.equals("activator_rail");
            case "CommandBlock" -> n.endsWith("command_block");
            case "AmethystCluster" -> n.equals("amethyst_cluster") || n.endsWith("_amethyst_bud");
            case "LightningRod" -> n.endsWith("lightning_rod");
            case "Sapling" -> n.endsWith("_sapling") && !n.startsWith("potted_") && !n.equals("bamboo_sapling");
            case "Door", "TrapDoor", "Gate", "Leaves", "Candle", "Shelf", "CopperBulb", "CopperGolemStatue", "CoralWallFan",
                    "Fence", "Slab", "Stairs" -> n.endsWith("_" + s);
            case "Dripleaf" -> n.equals("big_dripleaf") || n.equals("small_dripleaf");
            case "Fire" -> n.equals("fire");
            case "Bed" -> n.endsWith("_bed");
            case "SculkSensor" -> n.equals("sculk_sensor");
            default -> n.equals(s);
        };
    }

    /** Adds the data type interfaces of the block named {@code n} (without namespace) to {@code out}. */
    static void addTo(List<Class<?>> out, String n) {
        for (String type : TYPES) {
            if (!matches(type, n)) continue;
            try {
                out.add(Class.forName("org.bukkit.block.data.type." + type));
            } catch (ClassNotFoundException e) {
                // an interface of a newer API than the one the bridge was built against
            }
        }
    }
}
