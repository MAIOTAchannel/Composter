// 26.3 offline WorldBorder fixtures. "write DIR" creates a NEW synthetic world root.
// In that root, boot MCS and run 'execute in <dim> run worldborder warning distance N'
// (overworld 31, the_nether 32, the_end 33); save and restart, then use "read DIR".
import com.mojang.datafixers.DataFixUtils;
import java.nio.file.Files;
import java.nio.file.Path;
import net.minecraft.SharedConstants;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtAccounter;
import net.minecraft.nbt.NbtIo;
import net.minecraft.nbt.NbtOps;
import net.minecraft.server.Bootstrap;
import net.minecraft.util.datafix.DataFixTypes;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.level.border.WorldBorder;

public final class VanillaBorderVersions {
    private static final int CURRENT = 5023;
    private static final String[] NAMES = {"overworld", "the_nether", "the_end"};

    private static WorldBorder.Settings settings(int i, int warning, long time) {
        return new WorldBorder.Settings(12.5 + i, -7 - i, 1.5, 2, warning, 100, 200 + i, time,
                time == 0 ? 200 + i : 50);
    }

    private static CompoundTag encode(WorldBorder.Settings settings, int version) {
        var data = (CompoundTag) WorldBorder.Settings.CODEC.encodeStart(NbtOps.INSTANCE, settings).getOrThrow();
        data.putString("example:inside", "keep");
        var root = new CompoundTag();
        root.put("data", data);
        root.putInt("DataVersion", version);
        root.putString("example:outside", "keep");
        return root;
    }

    private static void check(CompoundTag root, WorldBorder.Settings settings) {
        var version = root.getInt("DataVersion").orElseThrow();
        var fixed = DataFixTypes.SAVED_DATA_WORLD_BORDER.updateToCurrentVersion(
                DataFixers.getDataFixer(), root.copy(), version);
        if (!fixed.equals(root) || !fixed.getStringOr("example:outside", "").equals("keep"))
            throw new AssertionError(root);
        var data = fixed.getCompound("data").orElseThrow();
        if (!data.getStringOr("example:inside", "").equals("keep")) throw new AssertionError(root);
        if (!settings.equals(WorldBorder.Settings.CODEC.parse(NbtOps.INSTANCE, data).getOrThrow()))
            throw new AssertionError("settings " + data);
        var live = WorldBorder.CODEC.parse(NbtOps.INSTANCE, data).getOrThrow();
        live.applyInitialSettings(0L);
        if (!new WorldBorder.Settings(live).equals(settings)) throw new AssertionError("live " + data);
        System.out.printf("MATCH version=%d %s%n", version, settings);
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var fixer = DataFixers.getDataFixer();
        var schema = fixer.getSchema(DataFixUtils.makeKey(CURRENT));
        if (SharedConstants.getCurrentVersion().dataVersion().version() != CURRENT
                || schema.getVersionKey() != DataFixUtils.makeKey(5016)) throw new AssertionError("schema");
        for (int v = 5016; v <= CURRENT; v++) {
            if (fixer.getSchema(DataFixUtils.makeKey(v)) != schema) throw new AssertionError(v);
            for (long time : new long[]{0L, 40L}) {
                var s = settings(0, 9, time);
                check(encode(s, v), s);
            }
        }
        for (String field : new String[]{"center_x", "center_z", "damage_per_block", "safe_zone",
                "warning_blocks", "warning_time", "size", "lerp_time", "lerp_target"}) {
            var d = encode(settings(0, 9, 0), CURRENT).getCompound("data").orElseThrow();
            d.remove(field);
            if (WorldBorder.Settings.CODEC.parse(NbtOps.INSTANCE, d).result().isPresent())
                throw new AssertionError("missing " + field);
            d.putString(field, "wrong type");
            if (WorldBorder.Settings.CODEC.parse(NbtOps.INSTANCE, d).result().isPresent())
                throw new AssertionError("wrong type " + field);
        }
        if (args.length == 0) return;
        var dir = Path.of(args[1]);
        boolean write = args[0].equals("write");
        if (write) Files.createDirectory(dir);
        else if (!args[0].equals("read")) throw new IllegalArgumentException("write/read DIR");
        for (int i = 0; i < NAMES.length; i++) {
            var file = dir.resolve("world/dimensions/minecraft").resolve(NAMES[i])
                    .resolve("data/minecraft/world_border.dat");
            if (write) {
                Files.createDirectories(file.getParent());
                NbtIo.writeCompressed(encode(settings(i, 9, 0), 5016 + 3 * i), file);
            } else {
                var root = NbtIo.readCompressed(file, NbtAccounter.create(1 << 20));
                if (root.getIntOr("DataVersion", -1) != CURRENT) throw new AssertionError(root);
                check(root, settings(i, 31 + i, 0));
            }
        }
    }
}
