// Use with the 26.3 VanillaCheck classpath. The optional directory argument
// writes two fresh synthetic fixtures or verifies a copy resaved by MCS.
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
import net.minecraft.world.level.Level;
import net.minecraft.world.level.saveddata.maps.MapIndex;
import net.minecraft.world.level.saveddata.maps.MapItemSavedData;

public final class VanillaMapVersions {
    private static final int CURRENT = 5023;

    private static CompoundTag root(CompoundTag data, int version) {
        var tag = new CompoundTag();
        tag.putInt("DataVersion", version);
        tag.put("data", data);
        tag.putString("example:note", "retain");
        return tag;
    }

    private static CompoundTag checked(CompoundTag root, DataFixTypes type) {
        var fixer = DataFixers.getDataFixer();
        int from = root.getInt("DataVersion").orElseThrow();
        var fixed = type.updateToCurrentVersion(fixer, root.copy(), from);
        if (!root.equals(fixed)) throw new AssertionError("changed " + type + " from " + from);
        if (!root.getString("example:note").orElseThrow().equals("retain")) {
            throw new AssertionError("unknown field lost");
        }
        return fixed.getCompound("data").orElseThrow();
    }

    private static void verify(CompoundTag page, CompoundTag index, int color, int next) {
        var map = MapItemSavedData.CODEC.parse(NbtOps.INSTANCE, checked(page,
                DataFixTypes.SAVED_DATA_MAP_DATA)).getOrThrow();
        var ids = MapIndex.CODEC.parse(NbtOps.INSTANCE, checked(index,
                DataFixTypes.SAVED_DATA_MAP_INDEX)).getOrThrow();
        if (map.colors.length != 16384 || map.colors[0] != color || map.colors[16383] != 23
                || ids.getNextMapId().id() != next) throw new AssertionError("unexpected contents");
        System.out.printf("page=%d index=%d first=%d last=23 next=%d%n",
                page.getIntOr("DataVersion", -1), index.getIntOr("DataVersion", -1), color, next);
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var fixer = DataFixers.getDataFixer();
        var schema = fixer.getSchema(DataFixUtils.makeKey(CURRENT));
        if (SharedConstants.getCurrentVersion().dataVersion().version() != CURRENT
                || schema.getVersionKey() != DataFixUtils.makeKey(5016)) throw new AssertionError("schema");
        var map = MapItemSavedData.createFresh(64, -192, (byte) 2, true, false, Level.OVERWORLD);
        map.setColor(0, 0, (byte) 7);
        map.setColor(127, 127, (byte) 23);
        var page = (CompoundTag) MapItemSavedData.CODEC.encodeStart(NbtOps.INSTANCE, map).getOrThrow();
        var index = (CompoundTag) MapIndex.CODEC.encodeStart(NbtOps.INSTANCE, new MapIndex(17)).getOrThrow();
        for (int from = 5016; from <= CURRENT; from++) {
            if (fixer.getSchema(DataFixUtils.makeKey(from)) != schema) throw new AssertionError(from);
            verify(root(page, from), root(index, from), 7, 18);
        }
        if (args.length == 0) return;
        Path directory = Path.of(args[1]);
        Path data = directory.resolve("17.dat");
        Path ids = directory.resolve("last_id.dat");
        if ("write".equals(args[0])) {
            Files.createDirectory(directory);
            NbtIo.writeCompressed(root(page, 5016), data);
            NbtIo.writeCompressed(root(index, 5022), ids);
        } else if ("read".equals(args[0])) {
            var result = NbtIo.readCompressed(data, NbtAccounter.create(1 << 20));
            var counter = NbtIo.readCompressed(ids, NbtAccounter.create(1 << 20));
            if (result.getIntOr("DataVersion", -1) != CURRENT
                    || counter.getIntOr("DataVersion", -1) != CURRENT) throw new AssertionError("not upgraded");
            verify(result, counter, 19, 24);
        } else {
            throw new IllegalArgumentException("expected write/read and a fixture directory");
        }
    }
}
