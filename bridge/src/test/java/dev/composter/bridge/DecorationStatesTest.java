package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.net.URI;
import java.util.List;
import java.util.Map;
import java.util.UUID;

import org.bukkit.Bukkit;
import org.bukkit.DyeColor;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.SkullType;
import org.bukkit.block.Banner;
import org.bukkit.block.BlockFace;
import org.bukkit.block.Skull;
import org.bukkit.block.banner.Pattern;
import org.bukkit.block.banner.PatternType;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.profile.PlayerTextures;
import org.junit.jupiter.api.Test;

@SuppressWarnings("deprecation")
class DecorationStatesTest extends Env {
    @Test
    void bannerUsesMaterialAndIndependentPatternLists() {
        Banner banner = assertInstanceOf(Banner.class, Material.LIGHT_BLUE_WALL_BANNER.createBlockData().createBlockState());
        assertEquals(DyeColor.LIGHT_BLUE, banner.getBaseColor());
        assertThrows(UnsupportedOperationException.class, () -> banner.setBaseColor(DyeColor.PINK));
        var bottom = new Pattern(DyeColor.RED, PatternType.STRIPE_BOTTOM);
        var creeper = new Pattern(DyeColor.BLACK, PatternType.CREEPER);
        banner.setPatterns(List.of(bottom));
        banner.getPatterns().clear();
        banner.addPattern(creeper);
        assertEquals(2, banner.numberOfPatterns());
        assertEquals(creeper, banner.getPattern(1));
        Banner copy = (Banner) banner.copy();
        assertFalse(copy.isPlaced());
        copy.setPattern(1, bottom);
        assertEquals(bottom, copy.removePattern(0));
        assertEquals(List.of(bottom), copy.getPatterns());
        assertEquals(List.of(bottom, creeper), banner.getPatterns());
        assertThrows(IndexOutOfBoundsException.class, () -> banner.setPattern(2, creeper));
        assertThrows(IllegalArgumentException.class, () -> banner.setType(Material.PLAYER_HEAD));
        assertTrue(copy.update());
    }

    @Test
    void standingAndWallHeadsFollowTheirOwnBlockData() {
        assertFalse(Material.PISTON_HEAD.createBlockData().createBlockState() instanceof Skull);
        for (var pair : Map.of(Material.SKELETON_SKULL, SkullType.SKELETON,
                Material.WITHER_SKELETON_WALL_SKULL, SkullType.WITHER, Material.ZOMBIE_HEAD, SkullType.ZOMBIE,
                Material.PLAYER_HEAD, SkullType.PLAYER, Material.CREEPER_HEAD, SkullType.CREEPER,
                Material.DRAGON_WALL_HEAD, SkullType.DRAGON, Material.PIGLIN_HEAD, SkullType.PIGLIN).entrySet()) {
            Skull skull = (Skull) pair.getKey().createBlockData().createBlockState();
            assertEquals(pair.getValue(), skull.getSkullType());
            assertThrows(UnsupportedOperationException.class, () -> skull.setSkullType(SkullType.DRAGON));
            boolean wall = pair.getKey().name().contains("_WALL_");
            BlockFace face = wall ? BlockFace.WEST : BlockFace.NORTH_NORTH_EAST;
            skull.setRotation(face);
            assertEquals(face, skull.getRotation());
            assertThrows(IllegalArgumentException.class, () -> skull.setRotation(BlockFace.UP));
        }
    }

    @Test
    void ownerValidationAndProfileCopiesPreserveSkinAndPatchWithoutNetwork() throws Exception {
        Skull head = (Skull) Material.PLAYER_HEAD.createBlockData().createBlockState();
        assertFalse(head.hasOwner());
        assertFalse(head.setOwner(null));
        assertFalse(head.setOwner("name-longer-than-16"));
        assertTrue(head.setOwner("Alex"));
        assertEquals("Alex", head.getOwner());
        var id = UUID.fromString("10203040-5060-7080-90a0-b0c0d0e0f001");
        var profile = Bukkit.createPlayerProfile(id);
        assertThrows(IllegalArgumentException.class, () -> head.setOwnerProfile(profile));
        assertEquals("Alex", head.getOwner());
        String texture = "https://textures.minecraft.net/texture/1234";
        profile.getTextures().setSkin(URI.create(texture).toURL(), PlayerTextures.SkinModel.SLIM);
        var key = NamespacedKey.minecraft("example");
        profile.getSkinPatch().setCapeTexturePatch(key);
        profile.getSkinPatch().setModelPatch(PlayerTextures.SkinModel.CLASSIC);
        head.setOwnerProfile(profile);
        head.setNoteBlockSound(key);
        head.getPersistentDataContainer().set(key, PersistentDataType.INTEGER, 47);
        profile.getTextures().clear();
        Skull copy = (Skull) head.copy();
        copy.getPersistentDataContainer().remove(key);
        assertEquals(47, head.getPersistentDataContainer().get(key, PersistentDataType.INTEGER));
        assertEquals(id, copy.getOwnerProfile().getUniqueId());
        assertEquals(texture, copy.getOwnerProfile().getTextures().getSkin().toExternalForm());
        assertEquals(PlayerTextures.SkinModel.SLIM, copy.getOwnerProfile().getTextures().getSkinModel());
        assertEquals(key, copy.getOwnerProfile().getSkinPatch().getCapeTexturePatch());
        assertEquals(PlayerTextures.SkinModel.CLASSIC, copy.getOwnerProfile().getSkinPatch().getModelPatch());
        copy.setOwnerProfile(null);
        copy.setNoteBlockSound(null);
        assertFalse(copy.hasOwner());
        assertNull(copy.getNoteBlockSound());
        assertTrue(head.hasOwner());
        assertEquals(key, head.getNoteBlockSound());
    }

    @Test
    void privateDeltaDoesNotRewriteSignedProfileOrUnknownData() {
        var block = server.world().getBlockAt(1, 19, 2);
        block.setType(Material.PLAYER_HEAD);
        var fields = Map.<String, Object>of("profile", Map.of("name", "Alex", "properties",
                List.of(Map.of("name", "textures", "value", "opaque", "signature", "kept"))));
        fake.callAnswers.put("decoration_get", new String[] {Nbt.toHex(Nbt.write(fields))});
        Skull skull = (Skull) block.getState();
        assertEquals("Alex", skull.getOwner());
        skull.setNoteBlockSound(NamespacedKey.minecraft("test"));
        fake.callAnswers.put("decoration_set", null);
        assertFalse(skull.update()); // native refusal must not acknowledge or discard the pending changes
        fake.callAnswers.put("decoration_set", new String[0]);
        assertTrue(skull.update());
        String last = fake.extCalls.getLast();
        assertEquals(Map.of("note_block_sound", "minecraft:test"), Nbt.read(Nbt.fromHex(last.substring(last.lastIndexOf(' ') + 1))));
    }
}
