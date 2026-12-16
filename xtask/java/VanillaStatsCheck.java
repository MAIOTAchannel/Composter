// With the same classpath as VanillaCheck: write/read <fixture world> <uuid>.
// Uses the 26.3 counter itself; no server startup, account or network is needed.
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.UUID;
import net.minecraft.SharedConstants;
import net.minecraft.server.Bootstrap;
import net.minecraft.stats.ServerStatsCounter;
import net.minecraft.stats.Stats;
import net.minecraft.util.StrictJsonParser;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.storage.LevelResource;

public final class VanillaStatsCheck {
    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        Path file = Path.of(args[1]).resolve(LevelResource.PLAYER_STATS_DIR.id())
                .resolve(UUID.fromString(args[2]) + ".json");
        // The constructor only needs a server when it opens an existing file.
        // To read, call its public parser directly with the real data fixer.
        if ("write".equals(args[0])) {
            if (!Files.notExists(file)) throw new IllegalStateException("fixture already exists");
            ServerStatsCounter stats = new ServerStatsCounter(null, file);
            stats.setValue(null, Stats.CUSTOM.get(Stats.JUMP), 7);
            stats.setValue(null, Stats.BLOCK_MINED.get(Blocks.STONE), 13);
            stats.save();
        } else if (!"read".equals(args[0])) {
            throw new IllegalArgumentException("expected write/read");
        }
        Path scratch = Files.createTempDirectory("stats-reader-");
        try (var in = Files.newBufferedReader(file)) {
            ServerStatsCounter stats = new ServerStatsCounter(null, scratch.resolve("unused.json"));
            stats.parse(DataFixers.getDataFixer(), StrictJsonParser.parse(in));
            System.out.printf("%s jump=%d stone=%d play_time=%d%n", file,
                    stats.getValue(Stats.CUSTOM, Stats.JUMP),
                    stats.getValue(Stats.BLOCK_MINED, Blocks.STONE),
                    stats.getValue(Stats.CUSTOM, Stats.PLAY_TIME));
        } finally {
            Files.delete(scratch);
        }
    }
}
