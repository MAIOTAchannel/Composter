// Offline 26.3 probe. "write DIR" creates weather.dat under a fresh fixture path.
// Supply only synthetic level.dat and world_gen_settings.dat; run MCS with
// "weather thunder 2d", save, restart, stop, then "read DIR".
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
import net.minecraft.world.level.saveddata.WeatherData;

public final class VanillaWeatherVersions {
    private static final int CURRENT = 5023;

    private static CompoundTag encode(int version) {
        var w = new WeatherData();
        w.setRainTime(14000);
        w.setThunderTime(9000);
        w.setRaining(true);
        var data = (CompoundTag) WeatherData.CODEC.encodeStart(NbtOps.INSTANCE, w).getOrThrow();
        data.putString("example:inside", "keep");
        var root = new CompoundTag();
        root.put("data", data);
        root.putInt("DataVersion", version);
        root.putString("example:outside", "keep");
        return root;
    }

    private static void check(CompoundTag root, boolean edited) {
        int v = root.getInt("DataVersion").orElseThrow();
        var fixed = DataFixTypes.SAVED_DATA_WEATHER.updateToCurrentVersion(
                DataFixers.getDataFixer(), root.copy(), v);
        var data = fixed.getCompound("data").orElseThrow();
        if (!fixed.equals(root) || !fixed.getStringOr("example:outside", "").equals("keep")
                || !data.getStringOr("example:inside", "").equals("keep")) throw new AssertionError(root);
        var w = WeatherData.CODEC.parse(NbtOps.INSTANCE, data).getOrThrow();
        if (!w.isRaining() || w.isThundering() != edited || w.getClearWeatherTime() != 0)
            throw new AssertionError(data);
        if (edited) {
            if (v != CURRENT || w.getRainTime() <= 0 || w.getRainTime() > 48000
                    || w.getRainTime() != w.getThunderTime()) throw new AssertionError(data);
        } else if (w.getRainTime() != 14000 || w.getThunderTime() != 9000)
            throw new AssertionError(data);
        System.out.println("MATCH " + root);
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
            check(encode(v), false);
        }
        for (String key : new String[]{"rain_time", "thunder_time", "clear_weather_time", "raining", "thundering"}) {
            var d = encode(CURRENT).getCompound("data").orElseThrow();
            d.remove(key);
            if (WeatherData.CODEC.parse(NbtOps.INSTANCE, d).result().isPresent())
                throw new AssertionError("missing " + key);
            d.putString(key, "wrong type");
            if (WeatherData.CODEC.parse(NbtOps.INSTANCE, d).result().isPresent())
                throw new AssertionError("wrong type " + key);
        }
        if (args.length == 0) return;
        var dir = Path.of(args[1]);
        var file = dir.resolve("world/data/minecraft/weather.dat");
        if (args[0].equals("write")) {
            Files.createDirectory(dir);
            Files.createDirectories(file.getParent());
            NbtIo.writeCompressed(encode(5016), file);
        } else if (args[0].equals("read")) {
            check(NbtIo.readCompressed(file, NbtAccounter.create(1 << 20)), true);
        } else throw new IllegalArgumentException("write/read DIR");
    }
}
