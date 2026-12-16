// Use with the classpath of VanillaCheck: write/read <fixture world> <uuid>.
// PlayerAdvancements.Data maps Identifier to AdvancementProgress, wrapped
// in DataFixTypes.ADVANCEMENTS with the old-level default of 1343.
import com.mojang.serialization.Codec;
import com.mojang.serialization.JsonOps;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.advancements.AdvancementProgress;
import net.minecraft.advancements.AdvancementRequirements;
import net.minecraft.resources.Identifier;
import net.minecraft.server.Bootstrap;
import net.minecraft.util.StrictJsonParser;
import net.minecraft.util.datafix.DataFixTypes;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.level.storage.LevelResource;

public final class VanillaAdvancementCheck {
    private static AdvancementProgress granted(String criterion) {
        AdvancementProgress progress = new AdvancementProgress();
        progress.update(AdvancementRequirements.allOf(List.of(criterion)));
        if (!progress.grantProgress(criterion)) throw new AssertionError(criterion);
        return progress;
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var codec = DataFixTypes.ADVANCEMENTS.wrapCodec(
                Codec.unboundedMap(Identifier.CODEC, AdvancementProgress.CODEC),
                DataFixers.getDataFixer(), 1343);
        Path file = Path.of(args[1]).resolve(LevelResource.PLAYER_ADVANCEMENTS_DIR.id())
                .resolve(UUID.fromString(args[2]) + ".json");
        if ("write".equals(args[0])) {
            Files.createDirectories(file.getParent());
            var entries = Map.of(
                    Identifier.parse("minecraft:story/root"), granted("crafting_table"),
                    Identifier.parse("example:story/start"), granted("example_step"));
            var encoded = codec.encodeStart(JsonOps.INSTANCE, entries).getOrThrow();
            Files.writeString(file, encoded.toString(), StandardOpenOption.CREATE_NEW);
        } else if (!"read".equals(args[0])) {
            throw new IllegalArgumentException("expected write/read");
        }
        try (var in = Files.newBufferedReader(file)) {
            var entries = codec.parse(JsonOps.INSTANCE, StrictJsonParser.parse(in)).getOrThrow();
            for (String key : List.of("minecraft:story/root", "minecraft:story/mine_stone", "example:story/start")) {
                var value = entries.get(Identifier.parse(key));
                System.out.printf("%s=%s%n", key, value == null ? "absent" : value.getFirstProgressDate());
            }
        }
    }
}
