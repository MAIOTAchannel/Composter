package dev.composter.testplugin;

import java.util.List;

import org.bukkit.Bukkit;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.player.AsyncPlayerPreLoginEvent;
import org.bukkit.event.player.PlayerCommandSendEvent;
import org.bukkit.event.player.PlayerLocaleChangeEvent;
import org.bukkit.event.player.PlayerPreLoginEvent;
import org.bukkit.event.player.PlayerResourcePackStatusEvent;
import org.bukkit.event.server.ServerListPingEvent;
import org.bukkit.event.server.TabCompleteEvent;

/**
 * Listeners of the connection events, active only after {@code /connprobe on} so the other scenarios are
 * unaffected. Every observation is logged as {@code conn ...} for the host test to read.
 */
final class ConnectionProbe implements Listener {
    private final TestPlugin plugin;
    volatile boolean on;

    ConnectionProbe(TestPlugin plugin) {
        this.plugin = plugin;
    }

    private void log(String line) {
        plugin.getLogger().info("conn " + line);
    }

    /** Read a restored stand through the public API. Exercise both modern and legacy
     * setters on the tick thread, outside any structure callback. */
    @SuppressWarnings("deprecation")
    void equipStand() {
        for (var e : Bukkit.getWorlds().get(0).getEntities()) {
            if (!(e instanceof org.bukkit.entity.ArmorStand stand)
                    || !stand.getUniqueId().equals(new java.util.UUID(0, 123))) continue;
            var equipment = stand.getEquipment();
            var book = new org.bukkit.inventory.ItemStack(org.bukkit.Material.BOOK, 3);
            var boots = new org.bukkit.inventory.ItemStack(org.bukkit.Material.DIAMOND_BOOTS);
            var helmet = new org.bukkit.inventory.ItemStack(org.bukkit.Material.IRON_HELMET);
            equipment.setItemInMainHand(book);
            equipment.setHelmet(helmet, true);
            equipment.clear();
            if (!stand.getItemInHand().getType().isAir() || !equipment.getHelmet().getType().isAir())
                throw new IllegalStateException("stand clear");
            equipment.setItemInOffHand(book, true);
            equipment.setArmorContents(new org.bukkit.inventory.ItemStack[] {boots});
            stand.setHelmet(helmet);
            var snapshot = equipment.getArmorContents();
            if (equipment.getHolder() != stand || snapshot[0].getType() != boots.getType()
                    || snapshot[3].getType() != helmet.getType() || equipment.getItemInOffHand().getAmount() != 3)
                throw new IllegalStateException("stand read");
            log("stand equipped");
            return;
        }
    }

    /** A two-mob named NBT fixture loaded through the public Spigot API, with
     * no resources on disk or dependencies on the implementation jar. */
    private org.bukkit.structure.Structure pasture() {
        try {
            var bytes = new java.io.ByteArrayOutputStream();
            var out = new java.io.DataOutputStream(bytes);
            out.writeByte(10); out.writeUTF("");
            out.writeByte(9); out.writeUTF("size"); out.writeByte(3); out.writeInt(3);
            out.writeInt(1); out.writeInt(1); out.writeInt(1);
            out.writeByte(9); out.writeUTF("entities"); out.writeByte(10); out.writeInt(2);
            for (String name : List.of("minecraft:cow", "minecraft:pig")) {
                out.writeByte(9); out.writeUTF("blockPos"); out.writeByte(3); out.writeInt(3);
                out.writeInt(0); out.writeInt(0); out.writeInt(0);
                out.writeByte(9); out.writeUTF("pos"); out.writeByte(6); out.writeInt(3);
                out.writeDouble(0.25); out.writeDouble(0); out.writeDouble(0.75);
                out.writeByte(10); out.writeUTF("nbt");
                out.writeByte(8); out.writeUTF("id"); out.writeUTF(name);
                out.writeByte(8); out.writeUTF("variant"); out.writeUTF("minecraft:cold");
                out.writeByte(0); out.writeByte(0);
            }
            out.writeByte(0);
            return Bukkit.getStructureManager().loadStructure(new java.io.ByteArrayInputStream(bytes.toByteArray()));
        } catch (java.io.IOException e) {
            throw new java.io.UncheckedIOException(e);
        }
    }

    /** A later block transform sees the already committed container snapshots. */
    private void editGeneratedContainers(org.bukkit.generator.LimitedRegion region, int x, int y, int z) {
        var barrel = (org.bukkit.block.Barrel) region.getBlockState(x - 4, y, z);
        var chest = (org.bukkit.block.Chest) region.getBlockState(x - 2, y, z);
        var stale = (org.bukkit.block.Chest) region.getBlockState(x - 2, y, z);
        var inventory = barrel.getSnapshotInventory();
        if (inventory.getSize() != 27 || inventory.getItem(4).getAmount() != 3)
            throw new IllegalStateException("initial barrel");
        barrel.setLock("Ledger key");
        inventory.getItem(4).setAmount(5);
        inventory.setItem(26, new org.bukkit.inventory.ItemStack(org.bukkit.Material.APPLE, 2));
        var before = (org.bukkit.block.Barrel) region.getBlockState(x - 4, y, z);
        if (before.getInventory().getItem(4).getAmount() != 3 || !barrel.update())
            throw new IllegalStateException("detached barrel");
        var chestItems = chest.getSnapshotInventory();
        if (chestItems != chest.getBlockInventory() || chestItems.getItem(4).getAmount() != 3)
            throw new IllegalStateException("single chest inventory");
        chestItems.clear(4);
        var diamond = new org.bukkit.inventory.ItemStack(org.bukkit.Material.DIAMOND, 2);
        var meta = diamond.getItemMeta();
        meta.setDisplayName("Gem");
        diamond.setItemMeta(meta);
        chestItems.setItem(0, diamond);
        chest.setLockItem(diamond);
        if (!chest.isLocked() || !"Gem".equals(chest.getLock())) throw new IllegalStateException("key snapshot");
        diamond.setAmount(1);
        try {
            chestItems.setItem(27, diamond);
            throw new IllegalStateException("invalid slot accepted");
        } catch (IndexOutOfBoundsException expected) {
            // The valid edit must still commit.
        }
        if (!chest.update(false, false)) throw new IllegalStateException("chest update");
        stale.getInventory().clear();
        stale.setLockItem(null);
        if (stale.update(true)) throw new IllegalStateException("overwrote newer chest");
        var check = (org.bukkit.block.Chest) region.getBlockState(x - 2, y, z);
        if (!"Gem".equals(check.getInventory().getItem(0).getItemMeta().getDisplayName()))
            throw new IllegalStateException("chest item metadata");
        log("generation inventories committed");
    }

    @EventHandler
    public void onStructureGenerate(org.bukkit.event.world.AsyncStructureGenerateEvent e) {
        if (!on) return;
        log("generate " + e.getCause() + " async=" + e.isAsynchronous() + " primary=" + Bukkit.isPrimaryThread());
        e.setEntityTransformer(new org.bukkit.NamespacedKey(plugin, "structure_filter"),
                (region, x, y, z, entity, keep) -> {
                    if (entity instanceof org.bukkit.entity.Cow cow) {
                        cow.setAge(-900);
                        cow.setHealth(5.5);
                        cow.setCustomName("Pasture");
                        cow.setCustomNameVisible(true);
                        cow.setRemoveWhenFarAway(false);
                        cow.setAI(false);
                        cow.addScoreboardTag("generated");
                    }
                    return keep && entity.getType() != org.bukkit.entity.EntityType.VILLAGER;
                });
        e.setBlockTransformer(new org.bukkit.NamespacedKey(plugin, "structure_test"),
                (region, x, y, z, current, state) -> {
                    if (current instanceof org.bukkit.block.Barrel pending && "Pending".equals(pending.getCustomName())) {
                        var table = pending.getLootTable();
                        if (table == null || !"minecraft:chests/simple_dungeon".equals(table.getKey().toString())
                                || pending.getSeed() != 71L) throw new IllegalStateException("stored generated loot");
                        try {
                            pending.getSnapshotInventory();
                            throw new IllegalStateException("premature inventory access");
                        } catch (IllegalStateException expected) {
                            if (!"Cannot resolve pending loot during generation".equals(expected.getMessage())) throw expected;
                        }
                        pending.setLootTable(null);
                        if (pending.getLootTable() != null) throw new IllegalStateException("loot not cleared");
                        var slots = pending.getSnapshotInventory();
                        slots.setItem(0, new org.bukkit.inventory.ItemStack(org.bukkit.Material.BOOK));
                        try {
                            pending.setLootTable(table);
                            throw new AssertionError("overwrote a fixed item");
                        } catch (IllegalStateException expected) {
                            if (pending.getLootTable() != null) throw new AssertionError("non-atomic table change");
                        }
                        slots.clear();
                        pending.setLootTable(table);
                        pending.setSeed(0x100000002L);
                    }
                    if (current instanceof org.bukkit.block.Barrel generated && "Generated".equals(generated.getCustomName())) {
                        generated.setCustomName("Treasure");
                        pasture().place(region, new org.bukkit.util.BlockVector(x, y + 1, z), true,
                                org.bukkit.block.structure.StructureRotation.CLOCKWISE_90, org.bukkit.block.structure.Mirror.NONE,
                                0, 1, new java.util.Random(13), List.of(), List.of((r, ex, ey, ez, entity, keep) -> {
                                    if (!(entity instanceof org.bukkit.entity.Cow cow)) return false;
                                    if (!cow.getVariant().getKey().getKey().equals("cold")) throw new IllegalStateException("initial variant");
                                    cow.setVariant(org.bukkit.entity.Cow.Variant.WARM);
                                    cow.setBaby();
                                    cow.setHealth(6.5);
                                    cow.setCustomName("Garden");
                                    cow.setAI(false);
                                    cow.setRemoveWhenFarAway(false);
                                    cow.addScoreboardTag("pasture");
                                    return keep;
                                }));
                        var bird = region.spawn(new org.bukkit.Location(null, x + 0.5, y + 1, z + 0.5),
                                org.bukkit.entity.Chicken.class, false, chicken -> chicken.setAI(false));
                        if (!region.getEntitiesByClass(org.bukkit.entity.Chicken.class).contains(bird)) {
                            throw new IllegalStateException("generated chicken missing");
                        }
                        bird.setAge(-12000);
                        bird.setCustomName("Meadow");
                        if (e.getCause() == org.bukkit.event.world.AsyncStructureGenerateEvent.Cause.COMMAND) {
                            generated.getPersistentDataContainer().set(new org.bukkit.NamespacedKey("mcstest", "source"),
                                    org.bukkit.persistence.PersistentDataType.STRING, "command");
                        }
                    }
                    if (current.getType() == org.bukkit.Material.COBBLESTONE
                            && e.getCause() == org.bukkit.event.world.AsyncStructureGenerateEvent.Cause.COMMAND
                            && x == 6 && y == 70 && z == 2) {
                        editGeneratedContainers(region, x, y, z);
                    }
                    if (current.getType() == org.bukkit.Material.DIRT) {
                        if (region.getBiome(x, y, z) == org.bukkit.block.Biome.PLAINS) {
                            region.setBiome(new org.bukkit.Location(e.getWorld(), x, y, z), org.bukkit.block.Biome.DESERT);
                        }
                        for (var tile : region.getTileEntities()) {
                            if (tile instanceof org.bukkit.block.Barrel barrel && "Library".equals(barrel.getCustomName())) {
                                barrel.setCustomName("Books");
                                barrel.setLock("Archive");
                                barrel.setSeed(92L);
                                barrel.getSnapshotInventory().getItem(4).setAmount(5);
                                if (!barrel.update()) throw new IllegalStateException("Cannot update generated barrel");
                            } else if (tile instanceof org.bukkit.block.Barrel retired && "ReplaceMe".equals(retired.getCustomName())) {
                                retired.getSnapshotInventory().clear();
                                region.setType(retired.getX(), retired.getY(), retired.getZ(), org.bukkit.Material.STONE);
                                if (retired.update(true)) throw new IllegalStateException("overwrote replacement");
                                log("replaced generation container rejected");
                            }
                        }
                    }
                    if (current.getType() == org.bukkit.Material.STONE) {
                        var stone = current.getBlockData();
                        if (!stone.requiresCorrectToolForDrops()
                                || !stone.isPreferredTool(new org.bukkit.inventory.ItemStack(org.bukkit.Material.IRON_PICKAXE))
                                || stone.isPreferredTool(new org.bukkit.inventory.ItemStack(org.bukkit.Material.STICK))) {
                            throw new IllegalStateException("Detached BlockData mining rules differ from stone");
                        }
                        current = org.bukkit.Material.GOLD_BLOCK.createBlockData().createBlockState();
                        if (region.isInRegion(x - 1, y, z)) region.setType(x - 1, y, z, org.bukkit.Material.EMERALD_BLOCK);
                        if (region.isInRegion(x + 2, y, z)) {
                            var log = Bukkit.createBlockData("minecraft:oak_log[axis=x]");
                            log.rotate(org.bukkit.block.structure.StructureRotation.CLOCKWISE_90);
                            var target = org.bukkit.Material.SPRUCE_LOG.createBlockData();
                            log.copyTo(target);
                            region.setBlockData(new org.bukkit.Location(e.getWorld(), x + 2, y, z), target);
                        }
                    }
                    return current;
                });
    }

    @EventHandler
    public void onStructureSpawn(org.bukkit.event.world.AsyncStructureSpawnEvent e) {
        if (!on) return;
        log("structure " + e.getStructure().getKey() + " async=" + e.isAsynchronous()
                + " primary=" + Bukkit.isPrimaryThread() + " chunk=" + e.getChunkX() + "," + e.getChunkZ());
        if (e.getChunkX() == -1) e.setCancelled(true);
    }

    @EventHandler
    public void onAsyncPreLogin(AsyncPlayerPreLoginEvent e) {
        if (!on) return;
        log("async-prelogin " + e.getName() + " async=" + e.isAsynchronous() + " primary=" + Bukkit.isPrimaryThread()
                + " address=" + e.getAddress().getHostAddress());
        if (e.getName().equals("Mallory")) {
            e.disallow(AsyncPlayerPreLoginEvent.Result.KICK_BANNED, "Mallory is not welcome");
        }
    }

    @EventHandler
    public void onLegacyPreLogin(PlayerPreLoginEvent e) {
        if (!on) return;
        log("legacy-prelogin " + e.getName() + " primary=" + Bukkit.isPrimaryThread() + " result=" + e.getResult());
        if (e.getName().equals("Trudy")) {
            e.disallow(PlayerPreLoginEvent.Result.KICK_OTHER, "legacy says no");
        }
    }

    @EventHandler
    public void onPing(ServerListPingEvent e) {
        if (!on) return;
        log("ping primary=" + Bukkit.isPrimaryThread() + " host=" + e.getHostname());
        e.setMotd("Probe MOTD");
        e.setMaxPlayers(42);
        var players = e.iterator();
        while (players.hasNext()) {
            if (players.next().getName().equals("Hidden")) players.remove();
        }
    }

    @EventHandler
    public void onCommandSend(PlayerCommandSendEvent e) {
        if (!on) return;
        log("command-send " + e.getPlayer().getName());
        e.getCommands().remove("hello");
    }

    @EventHandler
    public void onTabComplete(TabCompleteEvent e) {
        if (!on) return;
        log("tab " + e.getBuffer());
        if (e.getBuffer().startsWith("/cancel")) e.setCancelled(true);
        else if (e.getBuffer().startsWith("/zz")) e.setCompletions(List.of("probe-b", "probe-a"));
    }

    @EventHandler
    public void onLocale(PlayerLocaleChangeEvent e) {
        if (!on) return;
        log("locale " + e.getPlayer().getName() + " " + e.getLocale());
    }

    @EventHandler
    public void onPack(PlayerResourcePackStatusEvent e) {
        if (!on) return;
        log("pack " + e.getPlayer().getName() + " " + e.getStatus() + " " + e.getID());
    }
}