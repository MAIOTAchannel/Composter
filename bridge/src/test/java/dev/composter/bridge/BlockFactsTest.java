package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.HexFormat;

import org.bukkit.Axis;
import org.bukkit.Material;
import org.bukkit.Sound;
import org.bukkit.block.BlockFace;
import org.bukkit.block.BlockSupport;
import org.bukkit.block.data.Orientable;
import org.bukkit.block.data.type.Slab;
import org.junit.jupiter.api.Test;

class BlockFactsTest extends Env {
    @Test
    void soundGroupIsResolvedFromTheExactStateAndUsesTheBukkitRegistry() {
        var normal = McsBlockData.parse("decorated_pot[cracked=false]").getSoundGroup();
        var cracked = McsBlockData.parse("decorated_pot[cracked=true]").getSoundGroup();
        assertSame(Sound.BLOCK_DECORATED_POT_BREAK, normal.getBreakSound());
        assertSame(Sound.BLOCK_DECORATED_POT_SHATTER, cracked.getBreakSound());
        assertSame(normal.getStepSound(), cracked.getStepSound());
        assertSame(normal.getHitSound(), cracked.getHitSound());
        var lily = McsBlockData.ofMaterial(Material.LILY_PAD).getSoundGroup();
        assertSame(Sound.BLOCK_LILY_PAD_PLACE, lily.getPlaceSound());
        assertSame(Sound.BLOCK_BIG_DRIPLEAF_FALL, lily.getFallSound());
        assertEquals(0.3f, McsBlockData.ofMaterial(Material.ANVIL).getSoundGroup().getVolume());
    }

    @Test
    void axisAndSlabEditsRecomputePropertiesWithoutChangingClones() {
        var log = (Orientable) McsBlockData.parse("oak_log[axis=y]");
        assertEquals(9402184, log.getMapColor().asRGB());
        log.setAxis(Axis.Z);
        assertEquals(8476209, log.getMapColor().asRGB());
        var slab = (Slab) McsBlockData.parse("oak_slab[type=bottom]");
        var original = slab.clone();
        slab.setType(Slab.Type.TOP);
        for (var support : BlockSupport.values()) {
            assertTrue(slab.isFaceSturdy(BlockFace.UP, support));
            assertFalse(slab.isFaceSturdy(BlockFace.DOWN, support));
            assertFalse(original.isFaceSturdy(BlockFace.UP, support));
            assertTrue(original.isFaceSturdy(BlockFace.DOWN, support));
        }
        assertThrows(IllegalArgumentException.class, () -> slab.isFaceSturdy(BlockFace.SELF, BlockSupport.FULL));
        var glass = McsBlockData.ofMaterial(Material.GLASS);
        assertFalse(glass.isOccluding());
        assertTrue(glass.isFaceSturdy(BlockFace.UP, BlockSupport.FULL));
    }

    /** Independent TSV-free observation through the public API, in the exact order of
     * the 26.3 DumpBlockData probe. Covers 35,723 states and all 18 support tests per state. */
    @Test
    @SuppressWarnings("deprecation")
    void allStateAnswersMatchTheRegistryProbe() throws Exception {
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        var faces = new BlockFace[] {BlockFace.DOWN, BlockFace.UP, BlockFace.NORTH,
                BlockFace.SOUTH, BlockFace.WEST, BlockFace.EAST};
        var supports = new BlockSupport[] {BlockSupport.FULL, BlockSupport.CENTER, BlockSupport.RIGID};
        int id = 0;
        while (BlockIds.kindOf(id) != null) {
            var data = McsBlockData.ofState(id);
            var group = data.getSoundGroup();
            int mask = 0;
            for (var face : faces) {
                for (var support : supports) {
                    mask = (mask << 1) | (data.isFaceSturdy(face, support) ? 1 : 0);
                }
            }
            String row = id + "\t" + group.getVolume() + "\t" + group.getPitch() + "\t"
                    + group.getBreakSound().getKey() + "\t" + group.getStepSound().getKey() + "\t"
                    + group.getPlaceSound().getKey() + "\t" + group.getHitSound().getKey() + "\t"
                    + group.getFallSound().getKey() + "\t" + data.getMapColor().asRGB() + "\t"
                    + (data.isOccluding() ? 1 : 0) + "\t" + mask + "\n";
            digest.update(row.getBytes(StandardCharsets.UTF_8));
            id++;
        }
        assertEquals(35723, id);
        assertEquals("7d53ceb3759bf4cbb76e039c8114a2555d1ca597f311a4404bab85569bb544a0",
                HexFormat.of().formatHex(digest.digest()));
    }
}
