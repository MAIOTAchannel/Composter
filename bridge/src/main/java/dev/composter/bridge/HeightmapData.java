package dev.composter.bridge;

import java.io.IOException;
import java.io.UncheckedIOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.BitSet;
import java.util.Objects;
import org.bukkit.HeightMap;

/** The resource layouts come from composter-data/src/{tags,block_data}.rs.
 * 26.3 uses explicit heightmap tags, not collision shapes or Material.isSolid().
 * Load once without calling into the tick thread from a generator callback. */
final class HeightmapData {
    private static final int MOTION = 1, BARE = 2, FLUID = 4, SURFACE = 8;
    private record Tables(byte[] flags, byte[] properties, byte[] lights) {}
    private static final Tables DATA = load();

    static int emission(int id) { return (DATA.lights[id] & 0xff) >>> 4; }
    static boolean needsTool(int id) { return (DATA.properties[id] & 1) != 0; }
    static org.bukkit.block.PistonMoveReaction reaction(int id) {
        return switch ((DATA.properties[id] & 0xff) >>> 1) {
            case 0 -> org.bukkit.block.PistonMoveReaction.MOVE;
            case 1 -> org.bukkit.block.PistonMoveReaction.PUSH_ONLY;
            case 2 -> org.bukkit.block.PistonMoveReaction.BREAK;
            case 3 -> org.bukkit.block.PistonMoveReaction.BLOCK;
            case 4 -> org.bukkit.block.PistonMoveReaction.IGNORE;
            default -> throw new IllegalStateException("Invalid block push reaction");
        };
    }

    private HeightmapData() {}

    static boolean matches(int id, HeightMap map) {
        int mask = switch (map) {
            case WORLD_SURFACE, WORLD_SURFACE_WG -> SURFACE;
            case OCEAN_FLOOR, OCEAN_FLOOR_WG -> MOTION;
            case MOTION_BLOCKING -> MOTION | FLUID;
            case MOTION_BLOCKING_NO_LEAVES -> BARE | FLUID;
        };
        return (DATA.flags[id] & mask) != 0;
    }

    private static ByteBuffer resource(String file, String magic) {
        try (var in = Objects.requireNonNull(HeightmapData.class.getResourceAsStream("/" + file), file)) {
            var b = ByteBuffer.wrap(in.readAllBytes()).order(ByteOrder.LITTLE_ENDIAN);
            byte[] header = new byte[4];
            b.get(header);
            if (!magic.equals(new String(header, StandardCharsets.US_ASCII)) || b.getInt() != 1) {
                throw new IllegalStateException("Unexpected " + file + " layout");
            }
            return b;
        } catch (IOException e) {
            throw new UncheckedIOException(e);
        }
    }

    private static String name(ByteBuffer b) {
        byte[] bytes = new byte[Byte.toUnsignedInt(b.get())];
        b.get(bytes);
        return new String(bytes, StandardCharsets.UTF_8);
    }

    private static Tables load() {
        var tags = resource("sets.bin", "MCSE");
        BitSet[] sets = new BitSet[tags.getInt()];
        for (int i = 0; i < sets.length; i++) {
            sets[i] = new BitSet();
            for (int n = tags.getInt(); n > 0; n--) sets[i].set(Short.toUnsignedInt(tags.getShort()));
        }
        BitSet motion = null, bare = null;
        for (int n = tags.getInt(); n > 0; n--) {
            String key = name(tags);
            int index = tags.getInt();
            if (key.equals("minecraft:blocks_motion_in_heightmap")) motion = sets[index];
            if (key.equals("minecraft:blocks_motion_in_heightmap_no_leaves")) bare = sets[index];
        }
        if (motion == null || bare == null) throw new IllegalStateException("Missing heightmap tags");
        var data = resource("block_data.bin", "MCSD");
        for (int n = Byte.toUnsignedInt(data.get()); n > 0; n--) name(data);
        int blocks = data.getInt();
        int blockOffset = data.position();
        data.position(blockOffset + blocks * 12);
        for (int n = data.getInt(); n > 0; n--) {
            int boxes = Byte.toUnsignedInt(data.get());
            data.position(data.position() + boxes * 24);
        }
        int states = data.getInt();
        if (data.remaining() != states * 5) throw new IllegalStateException("Invalid MCSD states");
        byte[] flags = new byte[states];
        byte[] properties = new byte[states], lights = new byte[states];
        int state = 0;
        for (int block = 0; block < blocks; block++) {
            var kind = BlockIds.kindOf(state);
            if (kind == null || kind.first() != state) throw new IllegalStateException("Block table mismatch");
            int mask = switch (kind.name()) {
                case "air", "cave_air", "void_air" -> 0;
                default -> SURFACE;
            };
            if (motion.get(block)) mask |= MOTION;
            if (bare.get(block)) mask |= BARE;
            for (; state <= kind.last(); state++) {
                properties[state] = data.get(blockOffset + 12 * block + 8);
                data.getShort(); // shape
                data.get(); // state flags
                lights[state] = data.get();
                flags[state] = (byte) (mask | ((data.get() & 0xf0) != 0 ? FLUID : 0));
            }
        }
        if (state != states || BlockIds.kindOf(state) != null) throw new IllegalStateException("State table mismatch");
        return new Tables(flags, properties, lights);
    }
}
