import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import net.minecraft.SharedConstants;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.FireBlock;
import net.minecraft.world.level.block.state.BlockState;

/** Extract static placement facts from the unpacked Java server. */
class PlacementFacts {
    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        if (!SharedConstants.getCurrentVersion().name().equals("26.3")) {
            throw new IllegalStateException("Expected Java 26.3");
        }
        var igniteOdds = FireBlock.class.getDeclaredMethod("getIgniteOdds", BlockState.class);
        igniteOdds.setAccessible(true);
        var facts = new ArrayList<String>();
        for (var block : BuiltInRegistries.BLOCK) {
            var state = block.defaultBlockState();
            var instrument = state.instrument().getSerializedName();
            // FireBlock returns zero when a state is waterlogged. Test the dry variant.
            var dry = state.trySetValue(
                net.minecraft.world.level.block.state.properties.BlockStateProperties.WATERLOGGED,
                false
            );
            boolean flammable = (int) igniteOdds.invoke(Blocks.FIRE, dry) > 0;
            if (!instrument.equals("harp") || flammable) {
                facts.add(BuiltInRegistries.BLOCK.getKey(block).getPath() + "\t"
                    + instrument + "\t" + (flammable ? "1" : "0"));
            }
        }
        facts.sort(String::compareTo);
        Files.write(Path.of(args[0]), facts);
    }
}
