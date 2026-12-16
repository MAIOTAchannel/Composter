// Dumps the map colour of every block state and the MapColor table by running the real game code
// after registry bootstrap. Usage: java MapColors <output dir>.
// Writes `map_colors.bin` (one byte per block state id: the MapColor id) and `map_color_table.tsv`
// (`id<TAB>rgb`). Compiled and run by hand against the 26.3 server class path (see `dump.rs`).

import java.nio.file.*;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.material.MapColor;

public class MapColors {
    public static void main(String[] args) throws Exception {
        Path out = Paths.get(args[0]);
        Files.createDirectories(out);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        int count = Block.BLOCK_STATE_REGISTRY.size();
        byte[] ids = new byte[count];
        for (int i = 0; i < count; i++) {
            BlockState state = Block.BLOCK_STATE_REGISTRY.byId(i);
            ids[i] = (byte) state.getMapColor(EmptyBlockGetter.INSTANCE, BlockPos.ZERO).id;
        }
        Files.write(out.resolve("map_colors.bin"), ids);
        StringBuilder table = new StringBuilder();
        for (int id = 0; id < 64; id++) {
            MapColor color = MapColor.byId(id);
            table.append(id).append('\t').append(color.col).append('\t').append(color.id == id ? "" : "unused").append('\n');
        }
        Files.writeString(out.resolve("map_color_table.tsv"), table.toString());
        System.out.println("map colours written for " + count + " states");
    }
}
