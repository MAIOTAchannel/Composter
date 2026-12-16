// Local 26.3 level-type probe, no networking, filesystem settings or server boot.
import java.util.Properties;
import net.minecraft.SharedConstants;
import net.minecraft.data.registries.VanillaRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.dedicated.DedicatedServerProperties;
import net.minecraft.world.level.levelgen.FlatLevelSource;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;

public final class VanillaGeneratorSetting {
    public static void main(String[] args) {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        if (SharedConstants.getCurrentVersion().dataVersion().version() != 5023)
            throw new AssertionError("requires 26.3");
        var lookup = VanillaRegistries.createWorldLookup();
        for (var id : new String[]{"normal", "NORMAL", "minecraft:normal", "MINECRAFT:NoRmAl",
                "flat", "FLAT", "minecraft:flat", "Minecraft:FlAt"}) {
            var props = new Properties();
            props.setProperty("level-type", id);
            props.setProperty("generator-settings",
                    "{\"biome\":\"desert\",\"layers\":[{\"block\":\"sandstone\",\"height\":1}]}");
            var generator = new DedicatedServerProperties(props).createDimensions(lookup).overworld();
            if (id.toLowerCase(java.util.Locale.ROOT).endsWith("flat")) {
                if (!(generator instanceof FlatLevelSource f)
                        || !f.settings().getBiome().unwrapKey().orElseThrow().identifier()
                                .toString().equals("minecraft:desert")
                        || !f.settings().getLayersInfo().toString().equals("[minecraft:sandstone]"))
                    throw new AssertionError(id);
            } else if (!(generator instanceof NoiseBasedChunkGenerator n)
                    || !n.stable(NoiseGeneratorSettings.OVERWORLD)) {
                throw new AssertionError(id);
            }
            System.out.printf("%s => %s%n", id, generator.getClass().getSimpleName());
        }
    }
}
