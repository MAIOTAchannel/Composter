// 26.3 local oracle. For each fresh fixture root pass its path; place the exact
// generator_settings JSON in settings.json and run MCS with [world] generator="flat".
// Compare the saved NBT to the Java settings codec. This does not generate structures.
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Properties;
import net.minecraft.SharedConstants;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.nbt.NbtAccounter;
import net.minecraft.nbt.NbtIo;
import net.minecraft.nbt.NbtOps;
import net.minecraft.resources.RegistryOps;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.dedicated.DedicatedServerProperties;
import net.minecraft.world.level.levelgen.FlatLevelSource;
import net.minecraft.world.level.levelgen.WorldDimensions;
import net.minecraft.world.level.levelgen.flat.FlatLevelGeneratorSettings;

public final class VanillaFlatSave {
    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        if (args.length == 0 || SharedConstants.getCurrentVersion().dataVersion().version() != 5023)
            throw new IllegalArgumentException("provide fresh fixture directories for Java 26.3");
        var lookup = VanillaRegistries.createWorldLookup();
        var ops = RegistryOps.create(NbtOps.INSTANCE, lookup);
        int failures = 0;
        for (String arg : args) {
            var fixture = Path.of(arg);
            var config = new Properties();
            config.setProperty("level-type", "flat");
            config.setProperty("generator-settings", Files.readString(fixture.resolve("settings.json")));
            var dimensions = new DedicatedServerProperties(config).createDimensions(lookup);
            var generator = (FlatLevelSource) dimensions.overworld();
            var codec = FlatLevelGeneratorSettings.CODEC;
            var expected = codec.encodeStart(ops, generator.settings()).getOrThrow();
            var path = fixture.resolve("world/data/minecraft/world_gen_settings.dat");
            var saved = NbtIo.readCompressed(path, NbtAccounter.create(4 << 20));
            if (saved.getIntOr("DataVersion", -1) != 5023) throw new AssertionError("version");
            var data = saved.getCompound("data").orElseThrow();
            var read = WorldDimensions.CODEC.codec().parse(ops, data).getOrThrow();
            var settings = ((FlatLevelSource) read.overworld()).settings();
            var actual = data.getCompound("dimensions").orElseThrow().getCompound("minecraft:overworld")
                    .orElseThrow().getCompound("generator").orElseThrow().getCompound("settings").orElseThrow();
            if (!expected.equals(actual) || !expected.equals(codec.encodeStart(ops, settings).getOrThrow())) {
                System.out.printf("DIFFER %s: expected %s, got %s%n", arg, expected, actual);
                failures++;
            } else {
                System.out.printf("MATCH %s: %s%n", arg, actual);
            }
        }
        if (failures > 0) throw new AssertionError("mismatched flat settings: " + failures);
    }
}
