package dev.composter.testplugin;

import java.util.Arrays;
import java.util.List;
import java.util.UUID;

import org.bukkit.Bukkit;
import org.bukkit.DyeColor;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.SkullType;
import org.bukkit.World;
import org.bukkit.block.Banner;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.block.Skull;
import org.bukkit.block.banner.Pattern;
import org.bukkit.block.banner.PatternType;
import org.bukkit.command.CommandSender;
import org.bukkit.inventory.meta.BannerMeta;
import org.bukkit.inventory.meta.SkullMeta;
import org.bukkit.persistence.PersistentDataType;
import org.bukkit.profile.PlayerTextures;

/** The only input is a fresh isolated test world. No profile downloads. */
@SuppressWarnings("deprecation")
final class DecorationProbe {
    private static void require(boolean value, String step) {
        if (!value) throw new AssertionError(step);
    }

    void run(CommandSender sender) {
        try {
            World world = Bukkit.getWorlds().getFirst();
            Block bannerBlock = world.getBlockAt(3, -60, 3);
            Block skullBlock = world.getBlockAt(5, -60, 3);
            Block wall = world.getBlockAt(7, -60, 3);
            NamespacedKey key = NamespacedKey.fromString("probe:decoration");
            var first = new Pattern(DyeColor.RED, PatternType.STRIPE_BOTTOM);
            var second = new Pattern(DyeColor.BLACK, PatternType.CREEPER);
            bannerBlock.setType(Material.LIGHT_BLUE_BANNER);
            Banner banner = (Banner) bannerBlock.getState();
            require(banner.getBaseColor() == DyeColor.LIGHT_BLUE, "block-derived dye");
            banner.setPatterns(List.of(second));
            banner.setPattern(0, first);
            banner.addPattern(second);
            banner.getPersistentDataContainer().set(key, PersistentDataType.INTEGER, 37);
            require(((Banner) bannerBlock.getState()).numberOfPatterns() == 0, "banner snapshot leaked");
            require(banner.update(), "banner commit");
            Banner read = (Banner) bannerBlock.getState();
            require(read.getPatterns().equals(List.of(first, second)), "banner order");
            require(read.getPersistentDataContainer().get(key, PersistentDataType.INTEGER) == 37, "banner pdc");
            require(read.removePattern(1).equals(second) && read.removePattern(0).equals(first)
                    && read.update(false, false), "clear banner");
            require(((Banner) bannerBlock.getState()).numberOfPatterns() == 0, "clear banner retained");
            read.setPatterns(List.of(first, second));
            require(read.update(), "restore banner");

            skullBlock.setType(Material.PLAYER_HEAD);
            Skull skull = (Skull) skullBlock.getState();
            UUID id = UUID.fromString("10203040-5060-7080-90a0-b0c0d0e0f001");
            var profile = Bukkit.createPlayerProfile(id, "TileProbe");
            profile.getSkinPatch().setTexturePatch(NamespacedKey.minecraft("entity/player/wide/steve"));
            profile.getSkinPatch().setModelPatch(PlayerTextures.SkinModel.CLASSIC);
            require(!skull.hasOwner() && skull.getSkullType() == SkullType.PLAYER, "empty head");
            require(!skull.setOwner(null), "null legacy owner");
            skull.setOwnerProfile(profile);
            skull.setRotation(BlockFace.NORTH_NORTH_EAST);
            skull.getPersistentDataContainer().set(key, PersistentDataType.STRING, "head-value");
            require(!((Skull) skullBlock.getState()).hasOwner(), "owner snapshot leaked");
            require(skull.update(false, false), "profile update");
            Skull now = (Skull) skullBlock.getState();
            require(id.equals(now.getOwningPlayer().getUniqueId()) && "TileProbe".equals(now.getOwner())
                    && now.getRotation() == BlockFace.NORTH_NORTH_EAST, "owner or orientation");
            require(profile.getSkinPatch().getTexturePatch().equals(now.getOwnerProfile().getSkinPatch().getTexturePatch()),
                    "skin patch");
            NamespacedKey sound = NamespacedKey.fromString("probe:note_block.custom");
            now.setNoteBlockSound(sound);
            require(now.update(), "sound update");
            Skull cleared = (Skull) skullBlock.getState();
            require(sound.equals(cleared.getNoteBlockSound()), "sound");
            cleared.setNoteBlockSound(null);
            cleared.setOwnerProfile(null);
            require(cleared.update(), "clear head");
            Skull reset = (Skull) skullBlock.getState();
            require(!reset.hasOwner() && reset.getNoteBlockSound() == null, "clear head retained");
            Skull independent = (Skull) skullBlock.getState();
            reset.setOwnerProfile(profile);
            require(reset.update(), "profile restore");
            independent.setNoteBlockSound(sound);
            require(independent.update(), "independent sound");
            Skull merged = (Skull) skullBlock.getState();
            require(merged.hasOwner() && sound.equals(merged.getNoteBlockSound())
                    && "head-value".equals(merged.getPersistentDataContainer().get(key, PersistentDataType.STRING)),
                    "unrelated fields overwritten");

            var flags = bannerBlock.getDrops();
            require(flags.size() == 1 && flags.iterator().next().getType() == Material.LIGHT_BLUE_BANNER,
                    "banner drop count and dye");
            BannerMeta flagDrop = (BannerMeta) flags.iterator().next().getItemMeta();
            require(flagDrop.getPatterns().equals(List.of(first, second))
                    && !flagDrop.getPersistentDataContainer().has(key), "banner drops copy only item fields");
            var skulls = skullBlock.getDrops();
            require(skulls.size() == 1 && skulls.iterator().next().getType() == Material.PLAYER_HEAD,
                    "head drop count and type");
            SkullMeta headDrop = (SkullMeta) skulls.iterator().next().getItemMeta();
            require(id.equals(headDrop.getOwnerProfile().getUniqueId()) && sound.equals(headDrop.getNoteBlockSound())
                    && !headDrop.getPersistentDataContainer().has(key), "head drop owner and sound");
            require(skullBlock.getState() instanceof Skull && bannerBlock.getState() instanceof Banner, "non-destructive drops");

            world.getBlockAt(7, -60, 4).setType(Material.STONE);
            wall.setType(Material.WITHER_SKELETON_WALL_SKULL);
            Skull stale = (Skull) wall.getState();
            require(stale.getSkullType() == SkullType.WITHER && stale.getRotation() == BlockFace.NORTH, "wall skull");
            wall.setType(Material.STONE);
            require(!stale.update() && wall.getType() == Material.STONE, "stale snapshot wrote to stone");
            var tiles = Arrays.asList(skullBlock.getChunk().getTileEntities());
            require(tiles.stream().anyMatch(t -> t instanceof Banner b && b.numberOfPatterns() == 2)
                    && tiles.stream().anyMatch(t -> t instanceof Skull s && s.hasOwner()), "chunk tile states");
            // Same coordinates, different world. Reading and breaking the second
            // decoration must never read or destroy the primary world's head.
            var secondWorld = Bukkit.createWorld(new org.bukkit.WorldCreator("decoration_other")
                    .type(org.bukkit.WorldType.FLAT).seed(7));
            require(secondWorld != null && secondWorld != world, "isolated second world");
            Block other = secondWorld.getBlockAt(5, -60, 3);
            other.setType(Material.RED_BANNER);
            Banner different = (Banner) other.getState();
            different.addPattern(first);
            require(different.update(), "different banner commit");
            var drops = other.getDrops();
            require(drops.size() == 1 && drops.iterator().next().getType() == Material.RED_BANNER
                    && ((BannerMeta) drops.iterator().next().getItemMeta()).getPatterns().equals(List.of(first)),
                    "different world drop");
            require(other.breakNaturally() && other.getType().isAir()
                    && ((Skull) skullBlock.getState()).hasOwner(), "different world break");
            require(Bukkit.unloadWorld(secondWorld, false), "unload test world");
            sender.sendMessage("decorationprobe verified");
        } catch (Throwable failure) {
            sender.sendMessage("decorationprobe FAILED " + failure + " " + failure.getStackTrace()[0]);
        }
    }
}
