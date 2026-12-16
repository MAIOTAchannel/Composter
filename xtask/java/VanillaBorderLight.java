// Local 26.3 block-light oracle. Rebuild the same two flat columns before
// and after a temporary boundary lamp is discarded; no server or on-disk world.
import java.util.function.BiConsumer;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.BlockGetter;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.LightChunk;
import net.minecraft.world.level.chunk.LightChunkGetter;
import net.minecraft.world.level.lighting.ChunkSkyLightSources;
import net.minecraft.world.level.lighting.LevelLightEngine;
import net.minecraft.world.level.material.FluidState;

public final class VanillaBorderLight {
    private static final BlockPos BORDER = new BlockPos(47, -60, 8);
    private static final BlockPos LAMP = new BlockPos(48, -60, 8);
    private static final BlockPos SECOND = new BlockPos(44, -60, 8);

    private record Column(BlockPos source) implements LightChunk {
        public int getMinY() { return -64; }
        public int getHeight() { return 384; }
        public BlockEntity getBlockEntity(BlockPos at) { return null; }
        public FluidState getFluidState(BlockPos at) { return getBlockState(at).getFluidState(); }
        public BlockState getBlockState(BlockPos at) {
            if (at.equals(source)) return Blocks.GLOWSTONE.defaultBlockState();
            return (at.getY() < -60 ? Blocks.STONE : Blocks.AIR).defaultBlockState();
        }
        public void findBlockLightSources(BiConsumer<BlockPos, BlockState> sink) {
            if (source != null) sink.accept(source, getBlockState(source));
        }
        public ChunkSkyLightSources getSkyLightSources() { throw new AssertionError("block light only"); }
    }

    private static void check(boolean lamp, boolean second, int expected) {
        var world = new LightChunkGetter() {
            final Column a = new Column(second ? SECOND : null);
            final Column b = new Column(lamp ? LAMP : null);
            public LightChunk getChunkForLighting(int x, int z) {
                if (z != 0) return null;
                return x == 2 ? a : x == 3 ? b : null;
            }
            public BlockGetter getLevel() { return a; }
        };
        var engine = new LevelLightEngine(world, true, false);
        for (int x = 2; x <= 3; x++) {
            engine.updateSectionStatus(SectionPos.of(x, -4, 0), false);
            engine.propagateLightSources(new ChunkPos(x, 0));
        }
        while (engine.hasLightWork()) engine.runLightUpdates();
        int actual = engine.getLayerListener(LightLayer.BLOCK).getLightValue(BORDER);
        System.out.printf("lamp=%s second=%s border=%d%n", lamp, second, actual);
        if (actual != expected) throw new AssertionError(actual);
    }

    public static void main(String[] args) {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        check(true, false, 14);
        check(false, false, 0);
        check(true, true, 14);
        check(false, true, 12);
    }
}
