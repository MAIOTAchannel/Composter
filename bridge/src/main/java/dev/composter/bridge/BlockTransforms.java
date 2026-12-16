package dev.composter.bridge;

import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import org.bukkit.block.structure.Mirror;
import org.bukkit.block.structure.StructureRotation;

/** Pure state transforms, matching composter-worldgen's template mirror_state and rotate_state. */
final class BlockTransforms {
    private static final List<String> COMPASS = List.of("north", "east", "south", "west");
    private BlockTransforms() {}

    static int turns(StructureRotation rotation) {
        return switch (rotation) {
            case NONE -> 0;
            case CLOCKWISE_90 -> 1;
            case CLOCKWISE_180 -> 2;
            case COUNTERCLOCKWISE_90 -> 3;
        };
    }

    private static String direction(String word, Mirror mirror, int turns) {
        int index = COMPASS.indexOf(word);
        if (index < 0) return word;
        index = switch (mirror) {
            case NONE -> index;
            case LEFT_RIGHT -> 2 - index;
            case FRONT_BACK -> -index;
        };
        return COMPASS.get((index + turns) & 3);
    }

    private static String pair(String value, Mirror mirror, int turns) {
        int split = value.indexOf('_');
        if (split < 0) return value;
        return direction(value.substring(0, split), mirror, turns) + "_"
                + direction(value.substring(split + 1), mirror, turns);
    }

    private static String shape(String value, String facing, Mirror mirror, int turns) {
        if (value.startsWith("inner_") || value.startsWith("outer_")) {
            if (facing == null || facing.equals(direction(facing, mirror, 0))) return value;
            return value.endsWith("_left") ? value.replace("_left", "_right") : value.replace("_right", "_left");
        }
        // Rails have canonical names: north_east, not east_north.
        return switch (pair(value, mirror, turns)) {
            case "west_east" -> "east_west";
            case "south_north" -> "north_south";
            case "west_north" -> "north_west";
            case "east_north" -> "north_east";
            case "west_south" -> "south_west";
            case "east_south" -> "south_east";
            default -> pair(value, mirror, turns);
        };
    }

    static void apply(BlockIds.Kind kind, Map<String, String> values, Set<String> specified,
                      StructureRotation rotation, Mirror mirror) {
        if (rotation == null || mirror == null) throw new IllegalArgumentException("Missing transform");
        int turns = turns(rotation);
        if (turns == 0 && mirror == Mirror.NONE) return;
        // Do not overwrite the next side while permuting e.g. four fence connections.
        Map<String, String> next = new LinkedHashMap<>(values);
        for (var entry : values.entrySet()) {
            String name = entry.getKey(), value = entry.getValue();
            String target = direction(name, mirror, turns);
            int index = kind.propIndex(target);
            if (index < 0) return;
            String result = switch (name) {
                case "facing" -> direction(value, mirror, turns);
                case "axis" -> (turns & 1) == 0 ? value : switch (value) {
                    case "x" -> "z";
                    case "z" -> "x";
                    default -> value;
                };
                case "rotation" -> {
                    int r = Integer.parseInt(value);
                    if (mirror == Mirror.FRONT_BACK) r = -r;
                    if (mirror == Mirror.LEFT_RIGHT) r = 8 - r;
                    yield Integer.toString((r + 4 * turns) & 15);
                }
                case "orientation" -> pair(value, mirror, turns);
                case "shape" -> shape(value, values.get("facing"), mirror, turns);
                case "hinge", "type" -> mirror == Mirror.NONE
                        || (name.equals("type") && !values.containsKey("waterlogged")) ? value : switch (value) {
                    case "left" -> "right";
                    case "right" -> "left";
                    default -> value;
                };
                default -> value;
            };
            if (!Arrays.asList(kind.values()[index]).contains(result)) return;
            next.put(target, result);
        }
        values.putAll(next);
        if (specified != null) {
            Set<String> moved = new LinkedHashSet<>();
            for (String name : specified) moved.add(direction(name, mirror, turns));
            specified.clear();
            specified.addAll(moved);
        }
    }
}
