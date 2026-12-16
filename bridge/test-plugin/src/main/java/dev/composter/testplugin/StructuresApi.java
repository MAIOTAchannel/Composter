package dev.composter.testplugin;

import java.io.File;
import java.util.Random;

import org.bukkit.Bukkit;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.World;
import org.bukkit.block.data.Directional;
import org.bukkit.block.BlockFace;
import org.bukkit.block.structure.Mirror;
import org.bukkit.block.structure.StructureRotation;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;
import org.bukkit.packs.DataPack;
import org.bukkit.plugin.java.JavaPlugin;
import org.bukkit.structure.Structure;
import org.bukkit.structure.StructureManager;
import org.bukkit.util.BlockVector;

/** Structures, data packs and the unsafe-values data of the {@code structuresapi} command (see {@code structures_api.rs}). */
final class StructuresApi {
    private final JavaPlugin plugin;

    StructuresApi(JavaPlugin plugin) {
        this.plugin = plugin;
    }

    private static void expect(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
    }

    void verify() throws Exception {
        World world = Bukkit.getWorlds().get(0);
        StructureManager manager = Bukkit.getStructureManager();

        // Fill from a stone block and a stair, read back from the core.
        world.getBlockAt(4, 100, 4).setType(Material.STONE);
        world.setBlockData(5, 100, 4, Material.OAK_STAIRS.createBlockData("[facing=north,half=bottom]"));
        Structure s = manager.createStructure();
        expect(s.getPaletteCount() == 0, "a new structure has no palette");
        s.fill(new Location(world, 4, 100, 4), new BlockVector(2, 1, 1), false);
        expect(s.getSize().equals(new BlockVector(2, 1, 1)), "size " + s.getSize());
        expect(s.getPaletteCount() == 1 && s.getPalettes().get(0).getBlockCount() == 2, "palette");
        expect(s.getPalettes().get(0).getBlocks().stream().anyMatch(b -> b.getType() == Material.OAK_STAIRS), "stair in the palette");

        var snapshot = s.getPalettes().getFirst().getBlocks().getFirst();
        var destination = new Location(world, 4, 100, 4);
        var detached = snapshot.copy(destination);
        detached.setType(Material.DIRT);
        expect(!detached.isPlaced() && detached.getLocation(destination).getWorld() == null, "unplaced copy");
        expect(detached.update(true) && world.getBlockAt(4, 100, 4).getType() == Material.STONE, "no copy write");
        detached.setMetadata("probe", new org.bukkit.metadata.FixedMetadataValue(plugin, 7));
        expect(detached.getMetadata("probe").getFirst().asInt() == 7 && !snapshot.hasMetadata("probe"), "metadata");
        detached.removeMetadata("probe", plugin);
        expect(!detached.hasMetadata("probe"), "metadata removal");
        var placedCopy = world.getBlockAt(4, 100, 4).getState().copy();
        placedCopy.setType(Material.DIRT);
        expect(!placedCopy.isPlaced() && placedCopy.update() && world.getBlockAt(4, 100, 4).getType() == Material.STONE,
                "placed snapshot copied without modifying the world");

        // Place it unrotated and rotated.
        var chestBlock = world.getBlockAt(7, 100, 4);
        chestBlock.setType(Material.CHEST);
        var chest = (org.bukkit.block.Chest) chestBlock.getState();
        chest.getBlockInventory().setItem(3, new ItemStack(Material.STONE, 5));
        var chestCopy = (org.bukkit.block.Chest) chestBlock.getState().copy();
        expect(!chestCopy.isPlaced() && chestCopy.getInventory().getItem(3).getAmount() == 5, "placed chest copy");
        chestCopy.getInventory().clear();
        Structure storage = manager.createStructure();
        storage.fill(chestBlock.getLocation(), new BlockVector(1, 1, 1), false);
        var saved = (org.bukkit.block.Chest) storage.getPalettes().getFirst().getBlocks().getFirst();
        expect(!saved.isPlaced() && saved.getBlockInventory().getItem(3).getAmount() == 5, "saved chest slot");
        var savedCopy = (org.bukkit.block.Chest) saved.copy();
        saved.getSnapshotInventory().clear();
        expect(savedCopy.getInventory().getItem(3).getAmount() == 5, "independent chest copy");
        expect(chest.getBlockInventory().getItem(3).getAmount() == 5, "live chest unchanged");
        var reread = (org.bukkit.block.Chest) storage.getPalettes().getFirst().getBlocks().getFirst();
        expect(reread.getInventory().getItem(3).getAmount() == 5, "template unchanged");

        expect(chest.getSnapshotInventory().getItem(3) == null, "capture before first snapshot read");
        var edit = (org.bukkit.block.Chest) chestBlock.getState();
        edit.setCustomName("Storage");
        var dataKey = new NamespacedKey(plugin, "stored");
        var stringType = org.bukkit.persistence.PersistentDataType.STRING;
        edit.getPersistentDataContainer().set(dataKey, stringType, "original");
        edit.setLock("Keeper");
        edit.getSnapshotInventory().getItem(3).setAmount(9);
        expect(edit.getInventory().getItem(3).getAmount() == 5, "deferred inventory update");
        expect(((org.bukkit.block.Chest) edit.copy()).getInventory().getItem(3).getAmount() == 9, "copy pending snapshot");
        expect(edit.update(false, false), "commit snapshot");
        var updated = (org.bukkit.block.Chest) chestBlock.getState();
        expect("Storage".equals(updated.getCustomName()), "stored name");
        expect(updated.isLocked() && updated.getLock().equals("Keeper"), "stored lock");
        expect("original".equals(updated.getPersistentDataContainer().get(dataKey, stringType)), "stored PDC");
        var cloned = (org.bukkit.block.Chest) updated.copy();
        cloned.getPersistentDataContainer().remove(dataKey);
        cloned.setLock(null);
        expect(updated.isLocked() && !updated.getPersistentDataContainer().isEmpty(), "independent data");
        storage.fill(chestBlock.getLocation(), new BlockVector(1, 1, 1), false);
        var paletteChest = (org.bukkit.block.Chest) storage.getPalettes().getFirst().getBlocks().getFirst();
        expect(paletteChest.isLocked() && "original".equals(paletteChest.getPersistentDataContainer().get(dataKey, stringType)),
                "template lock and PDC");
        updated.setLockItem(new ItemStack(Material.DIAMOND));
        updated.getPersistentDataContainer().remove(dataKey);
        expect(updated.update(), "item key");
        var keyed = (org.bukkit.block.Chest) chestBlock.getState();
        expect(keyed.isLocked() && keyed.getPersistentDataContainer().isEmpty(), "item key and cleared PDC");
        keyed.setLockItem(null);
        expect(keyed.update() && !((org.bukkit.block.Chest) chestBlock.getState()).isLocked(), "removed lock");
        expect(updated.getInventory().getItem(3).getAmount() == 9, "stored slot");
        chestBlock.setType(Material.STONE);
        expect(!edit.update() && chestBlock.getType() == Material.STONE, "stale snapshot");
        expect(edit.update(true) && edit.getInventory().getItem(3).getAmount() == 9, "force restore chest");

        var leftBlock = world.getBlockAt(3, 104, 3);
        var rightBlock = world.getBlockAt(4, 104, 3);
        leftBlock.setBlockData(Material.CHEST.createBlockData("[facing=north,type=left]"));
        rightBlock.setBlockData(Material.CHEST.createBlockData("[facing=north,type=right]"));
        var first = (org.bukkit.block.Chest) leftBlock.getState();
        var second = (org.bukkit.block.Chest) rightBlock.getState();
        var pair = (org.bukkit.inventory.DoubleChestInventory) first.getInventory();
        expect(pair.getSize() == 54 && second.getInventory() == pair, "same combined inventory");
        expect(first.getBlockInventory().getSize() == 27 && first.getSnapshotInventory().getSize() == 27, "half size");
        expect(pair.getHolder().getX() == 3.5 && pair.getHolder().getLeftSide() instanceof org.bukkit.block.Chest, "pair holder");
        pair.setItem(27, new ItemStack(Material.STONE, 7));
        expect(first.getBlockInventory().getItem(0).getAmount() == 7, "combined write");
        second.getBlockInventory().setItem(26, new ItemStack(Material.DIRT, 4));
        expect(pair.getItem(26).getAmount() == 4, "half write");
        expect(pair.getLeftSide() == second.getBlockInventory() && pair.getRightSide() == first.getBlockInventory(), "slot order");
        rightBlock.setType(Material.AIR);
        expect(first.getInventory().getSize() == 27, "split chest");

        s.place(new Location(world, 10, 100, 4), false, StructureRotation.NONE, Mirror.NONE, 0, 1f, new Random(1));
        expect(world.getBlockAt(10, 100, 4).getType() == Material.STONE, "stone placed");
        expect(world.getBlockAt(11, 100, 4).getType() == Material.OAK_STAIRS, "stair placed");
        expect(((Directional) world.getBlockAt(11, 100, 4).getBlockData()).getFacing() == BlockFace.NORTH, "stair facing");
        s.place(new Location(world, 10, 101, 8), false, StructureRotation.CLOCKWISE_90, Mirror.NONE, 0, 1f, new Random(1));
        boolean east = false;
        for (int x = 9; x <= 12 && !east; x++) {
            for (int z = 7; z <= 11 && !east; z++) {
                var b = world.getBlockAt(x, 101, z);
                east = b.getType() == Material.OAK_STAIRS && ((Directional) b.getBlockData()).getFacing() == BlockFace.EAST;
            }
        }
        expect(east, "the stair turned east");

        // Register, save, reload.
        NamespacedKey key = new NamespacedKey(plugin, "house/small");
        expect(manager.registerStructure(key, s) == null, "registered");
        manager.saveStructure(key);
        File file = manager.getStructureFile(key);
        expect(file.isFile(), "saved to " + file);
        expect(manager.unregisterStructure(key) == s, "unregistered");
        Structure back = manager.loadStructure(key);
        expect(back != null && back.getPaletteCount() == 1 && back.getSize().equals(s.getSize()), "reloaded");
        expect(manager.getStructures().containsKey(key), "registered by loading");
        manager.deleteStructure(key);
        expect(!file.exists() && manager.getStructure(key) == null, "deleted");

        // Data packs.
        DataPack vanilla = Bukkit.getDataPackManager().getDataPack(NamespacedKey.minecraft("vanilla"));
        expect(vanilla != null && vanilla.isEnabled() && vanilla.isRequired(), "vanilla pack");
        expect(vanilla.getSource() == DataPack.Source.BUILT_IN, "vanilla source");
        expect(Bukkit.getDataPackManager().getEnabledDataPacks(world).contains(vanilla), "vanilla enabled");
        expect(Bukkit.getDataPackManager().isEnabledByFeature(Material.DIAMOND, world), "feature enabled");

        // Item and potion data.
        var mods = Bukkit.getUnsafe().getDefaultAttributeModifiers(Material.DIAMOND_SWORD, EquipmentSlot.HAND);
        expect(mods.get(org.bukkit.attribute.Attribute.ATTACK_DAMAGE).stream().anyMatch(m -> m.getAmount() == 6.0), "sword damage " + mods);
        var potion = Bukkit.getUnsafe().getInternalPotionData(NamespacedKey.minecraft("swiftness"));
        expect(potion.isUpgradeable() && potion.isExtendable() && !potion.isInstant(), "swiftness flags");
        expect(potion.getEffectType() != null && potion.getEffectType().getKey().equals(org.bukkit.potion.PotionEffectType.SPEED.getKey()), "swiftness effect " + potion.getEffectType());
        ItemStack sword = new ItemStack(Material.DIAMOND_SWORD);
        Bukkit.getUnsafe().modifyItemStack(sword, "[custom_name='Hello']");
        expect("Hello".equals(sword.getItemMeta().getDisplayName()), "modified name " + sword.getItemMeta().getDisplayName());

        // Plugin advancements.
        NamespacedKey adv = new NamespacedKey(plugin, "first");
        expect(Bukkit.getAdvancement(adv) == null, "no advancement yet");
        var loaded = Bukkit.getUnsafe().loadAdvancement(adv, "{\"criteria\":{\"c\":{\"trigger\":\"minecraft:impossible\"}}}");
        expect(loaded != null && loaded.getKey().equals(adv), "advancement loaded");
        expect(Bukkit.getAdvancement(adv) != null, "advancement found");
        expect(Bukkit.getUnsafe().removeAdvancement(adv), "advancement removed");
        expect(Bukkit.getAdvancement(adv) == null, "advancement gone");
    }
}
