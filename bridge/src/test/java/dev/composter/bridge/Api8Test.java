package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;

import org.bukkit.Material;
import org.bukkit.WorldBorder;
import org.bukkit.block.CreatureSpawner;
import org.bukkit.block.spawner.SpawnRule;
import org.bukkit.block.spawner.SpawnerEntry;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntitySnapshot;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Player;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.Merchant;
import org.bukkit.inventory.MerchantRecipe;
import org.junit.jupiter.api.Test;

/** Merchants, player borders, sleeping, entity snapshots and spawner potentials over the core's ext channel. */
class Api8Test extends Env {
    @Test
    void aCreatedMerchantSendsItsOffersToTheCore() {
        fake.callAnswers.put("merchant_create", new String[] {"-1"});
        Merchant m = server.createMerchant("Shop");
        MerchantRecipe r = new MerchantRecipe(new ItemStack(Material.DIAMOND), 0, 5, true, 3, 0.1f);
        r.addIngredient(new ItemStack(Material.EMERALD, 4));
        m.setRecipes(List.of(r));
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("merchant_set_offers -1 5;0;3;1;0.1;0;0 items=3")));
        assertEquals(1, m.getRecipeCount());
        fake.callAnswers.put("merchant_uses", new String[] {"2"});
        assertEquals(2, m.getRecipe(0).getUses());
        assertFalse(m.isTrading());
        Player p = bukkit(fake.addPlayer("trader"));
        p.openMerchant(m, false);
        assertTrue(fake.extCalls.contains("open_merchant " + p.getUniqueId() + " -1 Shop"));
    }

    @Test
    void aPlayerBorderIsSentToThatPlayerOnly() {
        Player p = bukkit(fake.addPlayer("watcher"));
        assertNull(p.getWorldBorder());
        WorldBorder b = server.createWorldBorder();
        assertNull(b.getWorld());
        b.setCenter(10, 20);
        b.setSize(100);
        p.setWorldBorder(b);
        assertSame(b, p.getWorldBorder());
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("player_border " + p.getUniqueId() + " 10.0 20.0 100.0 100.0 0 5 300")));
        b.setWarningDistance(9);
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.endsWith(" 9 300")));
        assertDoesNotThrow(() -> p.setWorldBorder(server.getWorlds().get(0).getWorldBorder()));
        p.setWorldBorder(null);
        assertNull(p.getWorldBorder());
        assertTrue(fake.extCalls.contains("player_border " + p.getUniqueId() + " clear"));
    }

    @Test
    void anOfflinePlayersStatisticIsWrittenToItsStatsFile() throws Exception {
        java.util.UUID id = java.util.UUID.randomUUID();
        var off = server.getOfflinePlayer(id);
        off.setStatistic(org.bukkit.Statistic.JUMP, 7);
        off.setStatistic(org.bukkit.Statistic.MINE_BLOCK, Material.STONE, 3);
        java.io.File file = new java.io.File(new java.io.File(server.getWorldContainer(), server.getWorlds().get(0).getName()), "players/stats/" + id + ".json");
        assertTrue(file.isFile(), file.toString());
        String json = java.nio.file.Files.readString(file.toPath());
        assertTrue(json.contains("\"minecraft:custom\":{\"minecraft:jump\":7}"), json);
        assertTrue(json.contains("\"minecraft:mined\":{\"minecraft:stone\":3}"), json);
        // A fresh view (no memory) reads the file back, and a zero removes the entry.
        assertEquals(7, server.getOfflinePlayer(id).getStatistic(org.bukkit.Statistic.JUMP));
        off.setStatistic(org.bukkit.Statistic.JUMP, 0);
        assertFalse(java.nio.file.Files.readString(file.toPath()).contains("jump"));
        assertEquals(0, off.getStatistic(org.bukkit.Statistic.JUMP));
    }

    @Test
    void offlineStatisticsPreferTheOfficialFileAndNeverClobberUnreadableData() throws Exception {
        var id = java.util.UUID.randomUUID();
        var world = server.getWorldContainer().toPath().resolve(server.getWorlds().get(0).getName());
        var legacy = world.resolve("stats").resolve(id + ".json");
        var official = world.resolve("players/stats").resolve(id + ".json");
        java.nio.file.Files.createDirectories(legacy.getParent());
        String old = "{\"stats\":{\"minecraft:custom\":{\"minecraft:jump\":3}},\"other\":42}";
        java.nio.file.Files.writeString(legacy, old);
        var player = server.getOfflinePlayer(id);
        assertEquals(3, player.getStatistic(org.bukkit.Statistic.JUMP));
        player.incrementStatistic(org.bukkit.Statistic.JUMP);
        assertEquals(4, player.getStatistic(org.bukkit.Statistic.JUMP));
        assertEquals(old, java.nio.file.Files.readString(legacy));
        var saved = com.google.gson.JsonParser.parseString(java.nio.file.Files.readString(official)).getAsJsonObject();
        assertEquals(42, saved.get("other").getAsInt());
        assertEquals(McsUnsafe.DATA_VERSION, saved.get("DataVersion").getAsInt());
        java.nio.file.Files.writeString(official, "{");
        assertEquals(0, player.getStatistic(org.bukkit.Statistic.JUMP));
        player.setStatistic(org.bukkit.Statistic.JUMP, 15);
        assertEquals("{", java.nio.file.Files.readString(official));
        assertEquals(old, java.nio.file.Files.readString(legacy));
    }

    @Test
    void offlineStatisticsUseOnlyTheVerifiedSidecarMigrationWindow() throws Exception {
        var world = server.getWorldContainer().toPath().resolve(server.getWorlds().get(0).getName());
        var dir = java.nio.file.Files.createDirectories(world.resolve("players/stats"));
        for (int version = 5016; version <= 5022; version++) {
            var id = java.util.UUID.randomUUID();
            var path = dir.resolve(id + ".json");
            String original = "{\"DataVersion\":" + version
                    + ",\"stats\":{\"minecraft:custom\":{\"minecraft:jump\":7}},\"example:keep\":42}";
            java.nio.file.Files.writeString(path, original);
            var player = server.getOfflinePlayer(id);
            assertEquals(7, player.getStatistic(org.bukkit.Statistic.JUMP));
            assertEquals(original, java.nio.file.Files.readString(path));
            player.incrementStatistic(org.bukkit.Statistic.JUMP);
            var saved = com.google.gson.JsonParser.parseString(java.nio.file.Files.readString(path)).getAsJsonObject();
            assertEquals(5023, saved.get("DataVersion").getAsInt());
            assertEquals(8, saved.getAsJsonObject("stats").getAsJsonObject("minecraft:custom").get("minecraft:jump").getAsInt());
            assertEquals(42, saved.get("example:keep").getAsInt());
        }
        for (String invalid : List.of("5015", "5024", "\"5016\"", "5016.2", "null", "5016/*bad*/")) {
            var id = java.util.UUID.randomUUID();
            var path = dir.resolve(id + ".json");
            String original = "{\"DataVersion\":" + invalid + ",\"stats\":{}}";
            java.nio.file.Files.writeString(path, original);
            server.getOfflinePlayer(id).setStatistic(org.bukkit.Statistic.JUMP, 14);
            assertEquals(original, java.nio.file.Files.readString(path));
        }
    }

    @Test
    void sleepAndWakeupGoThroughTheCore() {
        Player p = bukkit(fake.addPlayer("sleeper"));
        assertTrue(p.sleep(new org.bukkit.Location(server.getWorlds().get(0), 4, 64, 5), true));
        assertTrue(fake.extCalls.contains("sleep " + p.getUniqueId() + " 4 64 5 1"));
        p.wakeup(true);
        assertTrue(fake.extCalls.contains("wakeup " + p.getUniqueId() + " 1"));
    }

    @Test
    void cookiesAreStoredAndRetrievedThroughTheCore() {
        Player p = bukkit(fake.addPlayer("cookie"));
        org.bukkit.NamespacedKey key = new org.bukkit.NamespacedKey("mcs", "token");
        p.storeCookie(key, new byte[] {1, (byte) 0xab});
        assertTrue(fake.extCalls.contains("store_cookie " + p.getUniqueId() + " mcs:token 01ab"));
        java.util.concurrent.CompletableFuture<byte[]> f = p.retrieveCookie(key);
        assertFalse(f.isDone());
        McsPlayer.cookieAnswered(p.getUniqueId().toString(), "mcs:token", "01ab", true);
        assertArrayEquals(new byte[] {1, (byte) 0xab}, f.getNow(null));
    }

    @Test
    void playerStateAndClimateComeFromTheCore() {
        Player p = bukkit(fake.addPlayer("state"));
        fake.callAnswers.put("player_state", new String[] {"1", "0", "1", "65", "0.5"});
        assertTrue(p.isGliding());
        assertFalse(p.isSwimming());
        assertTrue(p.isRiptiding());
        assertEquals(0.5f, p.getAttackCooldown());
        assertTrue(p.isModelPartShown(org.bukkit.entity.model.PlayerModelPart.CAPE));
        assertFalse(p.isModelPartShown(org.bukkit.entity.model.PlayerModelPart.JACKET));
        assertTrue(p.isModelPartShown(org.bukkit.entity.model.PlayerModelPart.HAT));
        p.setSwimming(true);
        assertTrue(fake.extCalls.contains("set_player_flag " + p.getUniqueId() + " swimming 1"));
        server.setMaxPlayers(7);
        assertTrue(fake.extCalls.contains("set_max_players 7"));
        assertEquals(0.8, server.getWorlds().get(0).getTemperature(0, 0), 1e-9);
        assertEquals(0.4, server.getWorlds().get(0).getHumidity(0, 0), 1e-9);
    }

    @Test
    void aMobSnapshotCarriesItsTypeAndFlags() {
        int id = fake.addWorldEntity("minecraft:zombie", true);
        Entity z = server.getWorlds().get(0).getEntities().stream().filter(e -> e.getEntityId() == id).findFirst().orElseThrow();
        EntitySnapshot snap = z.createSnapshot();
        assertEquals(EntityType.ZOMBIE, snap.getEntityType());
        assertTrue(snap.getAsString().startsWith("{id:\"minecraft:zombie\""));
        assertTrue(z instanceof LivingEntity);
        assertNull(bukkit(fake.addPlayer("copier")).createSnapshot());
        assertThrows(UnsupportedOperationException.class, () -> bukkit(fake.addPlayer("copier2")).copy());
    }

    @Test
    void snapshotFactoryRoundTripsCapturedFieldsAndRejectsUnsupportedData() {
        var factory = server.getEntityFactory();
        var world = server.getWorlds().getFirst();
        var first = (org.bukkit.entity.Pig) factory.createEntitySnapshot("{id:'minecraft:pig'}").createEntity(world);
        first.setBaby();
        first.setAgeLock(true);
        first.setCustomName("Pip's, {id:'minecraft:cow'}");
        first.setVelocity(new org.bukkit.util.Vector(0.25, 0.5, -0.1));
        var text = first.createSnapshot().getAsString();
        var copy = factory.createEntitySnapshot(text);
        assertEquals(text, copy.getAsString());
        assertEquals(EntityType.PIG, copy.getEntityType());
        var pending = (org.bukkit.entity.Pig) copy.createEntity(world);
        assertEquals(first.getCustomName(), pending.getCustomName());
        assertEquals(first.getVelocity(), pending.getVelocity());
        assertTrue(pending.getAgeLock());
        assertFalse(pending.isAdult());
        for (String bad : java.util.List.of("{id:'minecraft:player'}", "{id:'minecraft:cow'}junk",
                "{id:'minecraft:pig',Age:1,Age:2}", "{id:'minecraft:pig',Health:NaN}",
                "{foo:{id:'minecraft:cow'}}", "{id:'minecraft:pig',Pos:[2,3]}")) {
            assertThrows(IllegalArgumentException.class, () -> factory.createEntitySnapshot(bad), bad);
        }
    }

    @Test
    void worldSnapshotOverloadConstructsDetachedIndependentEntities() {
        var target = server.getWorlds().get(1);
        var loc = new org.bukkit.Location(target, 2, 68, 3);
        var source = McsEntitySnapshot.ofType(EntityType.PIG, loc);
        int count = target.getEntities().size();
        var first = (org.bukkit.entity.Pig) source.createEntity(target);
        var second = (org.bukkit.entity.Pig) source.createEntity(target);
        assertEquals(count, target.getEntities().size());
        assertEquals(loc, first.getLocation());
        assertSame(target, first.getWorld());
        assertFalse(first.isInWorld());
        assertFalse(first.isDead());
        assertNotEquals(first.getUniqueId(), second.getUniqueId());
        first.setCustomName("one");
        first.setBaby();
        var motion = new org.bukkit.util.Vector(0.1, 0.2, 0.3);
        first.setVelocity(motion);
        var captured = first.createSnapshot();
        first.setCustomName("changed");
        motion.setX(8);
        assertEquals(0.1, first.getVelocity().getX());
        assertTrue(captured.getAsString().contains("CustomName:'one'"));
        assertFalse(first.isAdult());
        assertTrue(second.isAdult());
        assertNull(second.getCustomName());
        assertFalse(source.getAsString().contains("CustomName"));
        assertThrows(IllegalArgumentException.class, () -> source.createEntity((org.bukkit.World) null));
    }

    @Test
    void spawnerPotentialsReadAndWriteBack() {
        fake.callAnswers.put("spawner_get", new String[] {"20", "200", "800", "4", "6", "16", "4", "minecraft:zombie"});
        fake.callAnswers.put("spawner_potentials", new String[] {"3;minecraft:zombie;-1;-1;-1;-1", "1;minecraft:skeleton;0;7;2;15"});
        server.getWorlds().get(0).getBlockAt(3, 64, 3).setType(Material.SPAWNER);
        CreatureSpawner s = (CreatureSpawner) server.getWorlds().get(0).getBlockAt(3, 64, 3).getState();
        List<SpawnerEntry> list = s.getPotentialSpawns();
        assertEquals(2, list.size());
        assertEquals(3, list.get(0).getSpawnWeight());
        assertNull(list.get(0).getSpawnRule());
        assertEquals(EntityType.SKELETON, list.get(1).getSnapshot().getEntityType());
        assertEquals(7, list.get(1).getSpawnRule().getMaxBlockLight());
        s.addPotentialSpawn(list.get(1).getSnapshot(), 2, new SpawnRule(0, 3, 0, 15));
        s.update();
        assertTrue(fake.extCalls.contains("set_spawner_potentials 3 64 3 3;minecraft:zombie;-1;-1;-1;-1 1;minecraft:skeleton;0;7;2;15 2;minecraft:skeleton;0;3;0;15"));
    }
}
