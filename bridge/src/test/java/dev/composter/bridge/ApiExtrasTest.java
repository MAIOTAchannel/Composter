package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import java.util.Map;
import java.util.Set;

import org.bukkit.DyeColor;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.boss.BarColor;
import org.bukkit.boss.BarFlag;
import org.bukkit.boss.BarStyle;
import org.bukkit.boss.BossBar;
import org.bukkit.conversations.Conversation;
import org.bukkit.conversations.ConversationContext;
import org.bukkit.conversations.ConversationFactory;
import org.bukkit.conversations.Prompt;
import org.bukkit.conversations.StringPrompt;
import org.bukkit.entity.Entity;
import org.bukkit.event.player.AsyncPlayerChatEvent;
import org.bukkit.event.player.PlayerKickEvent;
import org.bukkit.event.player.PlayerTeleportEvent;
import org.bukkit.event.server.BroadcastMessageEvent;
import org.bukkit.event.world.WorldSaveEvent;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;
import org.junit.jupiter.api.Test;

/** The API added on top of the first bridge: boss bars, client views, recipe book, conversations, selectors, events. */
class ApiExtrasTest extends Env {
    private static String last(List<String> l) {
        return l.get(l.size() - 1);
    }

    // ---- boss bars ----

    @Test
    void bossBarSendsEveryChangeToItsPlayers() {
        var alice = join("Alice");
        var bob = join("Bob");
        BossBar bar = server.createBossBar("Raid", BarColor.RED, BarStyle.SEGMENTED_10, BarFlag.DARKEN_SKY);
        bar.addPlayer(bukkit(alice));
        assertEquals("bossbar add Raid|1.0|2|2|1", last(fake.views));
        bar.setProgress(0.25);
        assertEquals("bossbar progress 0.25", last(fake.views));
        bar.setTitle("Wave 2");
        assertEquals("bossbar name Wave 2", last(fake.views));
        int before = fake.views.size();
        bar.setColor(BarColor.GREEN); // no partial update exists: the bar is sent again
        assertEquals(before + 2, fake.views.size());
        assertEquals("bossbar add Wave 2|0.25|3|2|1", last(fake.views));
        bar.addFlag(BarFlag.CREATE_FOG);
        assertEquals("bossbar add Wave 2|0.25|3|2|5", last(fake.views));
        assertTrue(bar.hasFlag(BarFlag.CREATE_FOG) && bar.hasFlag(BarFlag.DARKEN_SKY));
        assertThrows(IllegalArgumentException.class, () -> bar.setProgress(1.5));
        assertEquals(List.of(bukkit(alice)), bar.getPlayers());
        bar.addPlayer(bukkit(bob));
        assertEquals(2, bar.getPlayers().size());
        bar.setVisible(false);
        assertEquals("bossbar remove ", last(fake.views));
        assertFalse(bar.isVisible());
        bar.setVisible(true);
        assertTrue(last(fake.views).startsWith("bossbar add Wave 2"));
        bar.removeAll();
        assertTrue(bar.getPlayers().isEmpty());
    }

    @Test
    void keyedBossBarsFormARegistryAndLeavingPlayersDropOff() {
        var alice = join("Alice");
        NamespacedKey key = new NamespacedKey("test", "bar");
        var bar = server.createBossBar(key, "T", BarColor.BLUE, BarStyle.SOLID);
        assertSame(bar, server.getBossBar(key));
        assertThrows(IllegalArgumentException.class, () -> server.createBossBar(key, "again", BarColor.BLUE, BarStyle.SOLID));
        assertTrue(server.getBossBars().hasNext());
        bar.addPlayer(bukkit(alice));
        String[] io = {null};
        Bridge.onPlayerQuit(alice.uuid.toString(), io);
        assertTrue(bar.getPlayers().isEmpty());
        assertTrue(server.removeBossBar(key));
        assertNull(server.getBossBar(key));
        assertFalse(server.removeBossBar(key));
    }

    // ---- what the client is shown ----

    @Test
    void clientViewsReachTheCore() {
        var alice = join("Alice");
        var p = bukkit(alice);
        p.transfer("play.example.org", 25570);
        assertEquals("transfer play.example.org:25570", last(fake.views));
        assertThrows(IllegalArgumentException.class, () -> p.transfer("x", 0));
        assertThrows(IllegalArgumentException.class, () -> p.transfer("", 25565));

        p.stopSound(org.bukkit.SoundCategory.MUSIC);
        assertEquals("stopSound music null", last(fake.views));
        p.stopSound(org.bukkit.SoundCategory.RECORDS);
        assertEquals("stopSound record null", last(fake.views));
        p.stopSound("block.note_block.harp", org.bukkit.SoundCategory.BLOCKS);
        assertEquals("stopSound block minecraft:block.note_block.harp", last(fake.views));
        p.stopSound(org.bukkit.Sound.ENTITY_PLAYER_LEVELUP, org.bukkit.SoundCategory.PLAYERS);
        assertEquals("stopSound player minecraft:entity.player.levelup", last(fake.views));
        p.stopSound("entity.cow.moo");
        assertEquals("stopSound null minecraft:entity.cow.moo", last(fake.views));
        p.stopAllSounds();
        assertEquals("stopSound null null", last(fake.views));

        p.sendBlockDamage(new Location(null, 3, 70, 4), 0.55f);
        assertEquals("blockDamage 3,70,4 4 by " + alice.entityId, last(fake.views));
        p.sendBlockDamage(new Location(null, 3, 70, 4), 0f, 77);
        assertEquals("blockDamage 3,70,4 -1 by 77", last(fake.views));
        assertThrows(IllegalArgumentException.class, () -> p.sendBlockDamage(new Location(null, 0, 0, 0), 2f));

        p.sendSignChange(new Location(null, 1, 65, 1), new String[] {"a", null, "c", "d"}, DyeColor.RED, true);
        assertEquals("signChange 1,65,1 14 true a//c/d", last(fake.views));
        assertThrows(IllegalArgumentException.class, () -> p.sendSignChange(new Location(null, 0, 0, 0), new String[] {"only"}));

        p.swingMainHand();
        assertEquals("animate " + alice.entityId + " 0", last(fake.views));
        p.swingOffHand();
        assertEquals("animate " + alice.entityId + " 1", last(fake.views));
        p.playEffect(org.bukkit.EntityEffect.HURT);
        assertEquals("animate " + alice.entityId + " 2", last(fake.views));
        p.playEffect(org.bukkit.EntityEffect.WOLF_SHAKE);
        assertEquals("animate " + alice.entityId + " " + (100 + org.bukkit.EntityEffect.WOLF_SHAKE.getData()), last(fake.views));

        p.sendEquipmentChange(p, EquipmentSlot.HEAD, new ItemStack(Material.DIAMOND_HELMET));
        assertEquals("equipment " + alice.entityId + " 5 item", last(fake.views));
        p.sendEquipmentChange(p, Map.of(EquipmentSlot.OFF_HAND, new ItemStack(Material.AIR)));
        assertEquals("equipment " + alice.entityId + " 1 empty", last(fake.views));
    }

    @Test
    void openBookPutsTheBookInHandOnlyForTheClient() {
        var alice = join("Alice");
        var p = bukkit(alice);
        ItemStack sword = new ItemStack(Material.IRON_SWORD);
        p.getInventory().setItemInMainHand(sword);
        assertThrows(IllegalArgumentException.class, () -> p.openBook(new ItemStack(Material.BOOK)));
        p.openBook(new ItemStack(Material.WRITTEN_BOOK));
        assertEquals("openBook book off=false", last(fake.views));
        assertEquals(Material.IRON_SWORD, p.getInventory().getItemInMainHand().getType());
    }

    // ---- recipe book ----

    @Test
    void recipeBookDiscoversVanillaRecipes() {
        var p = bukkit(join("Alice"));
        NamespacedKey planks = NamespacedKey.minecraft("oak_planks");
        assertFalse(p.hasDiscoveredRecipe(planks));
        assertTrue(p.discoverRecipe(planks));
        assertFalse(p.discoverRecipe(planks), "already known");
        assertTrue(p.hasDiscoveredRecipe(planks));
        assertEquals(Set.of(planks), p.getDiscoveredRecipes());
        assertFalse(p.discoverRecipe(new NamespacedKey("someplugin", "thing")), "a plugin recipe has no client-side id");
        assertEquals(1, p.undiscoverRecipes(List.of(planks, NamespacedKey.minecraft("stick"))));
        assertTrue(p.getDiscoveredRecipes().isEmpty());
    }

    // ---- teleport, kick, broadcast and save events ----

    @Test
    void playerTeleportEventCanChangeOrCancelTheMove() {
        var alice = join("Alice");
        var p = bukkit(alice);
        var seen = listen(PlayerTeleportEvent.class);
        assertTrue(p.teleport(new Location(server.world(), 10, 70, 20)));
        assertEquals(PlayerTeleportEvent.TeleportCause.PLUGIN, seen.get(0).getCause());
        assertEquals(10, alice.pos.x());
        listen(PlayerTeleportEvent.class, e -> e.setTo(new Location(e.getTo().getWorld(), 1, 2, 3)));
        assertTrue(p.teleport(new Location(server.world(), 50, 60, 70), PlayerTeleportEvent.TeleportCause.COMMAND));
        assertEquals(3, alice.pos.z());
        assertEquals(PlayerTeleportEvent.TeleportCause.COMMAND, seen.get(1).getCause());
        listen(PlayerTeleportEvent.class, e -> e.setCancelled(true));
        assertFalse(p.teleport(new Location(server.world(), 9, 9, 9)));
        assertEquals(1, alice.pos.x());
    }

    @Test
    void kickEventCanChangeTheReasonOrCancel() {
        var alice = join("Alice");
        var p = bukkit(alice);
        var seen = listen(PlayerKickEvent.class, e -> e.setReason("changed"));
        p.kickPlayer("original");
        assertEquals(1, seen.size());
        assertEquals("Alice: changed", last(fake.kicks));

        var bob = join("Bob");
        listen(PlayerKickEvent.class, e -> e.setCancelled(true));
        bukkit(bob).kickPlayer("nope");
        assertTrue(fake.players.containsKey(bob.uuid));
        assertFalse(bukkit(bob).kicked);
    }

    @Test
    void broadcastEventCarriesRecipientsAndCanCancelOrEditTheText() {
        var alice = join("Alice");
        var seen = listen(BroadcastMessageEvent.class);
        assertEquals(2, server.broadcastMessage("hello"));
        assertEquals(Set.of(bukkit(alice), server.getConsoleSender()), seen.get(0).getRecipients());
        assertEquals(List.of("hello"), fake.broadcasts, "unchanged recipients use the core's broadcast");
        listen(BroadcastMessageEvent.class, e -> e.setMessage("edited"));
        server.broadcastMessage("raw");
        assertEquals("edited", last(fake.broadcasts));
        var narrowed = listen(BroadcastMessageEvent.class, e -> e.getRecipients().remove(server.getConsoleSender()));
        assertEquals(1, server.broadcastMessage("only players"));
        assertEquals(1, narrowed.size());
        assertTrue(fake.messages.contains("Alice: edited"), "a narrowed recipient set is delivered one by one");
        listen(BroadcastMessageEvent.class, e -> e.setCancelled(true));
        fake.messages.clear();
        fake.broadcasts.clear();
        assertEquals(0, server.broadcastMessage("muted"));
        assertTrue(fake.messages.isEmpty() && fake.broadcasts.isEmpty());
    }

    @Test
    void worldSaveFiresTheSaveEvent() {
        var seen = listen(WorldSaveEvent.class);
        server.world().save();
        assertEquals(1, seen.size());
        assertTrue(fake.saved);
    }

    // ---- conversations ----

    @Test
    void conversationConsumesChatInsteadOfTheChatEvent() {
        var alice = join("Alice");
        var p = bukkit(alice);
        var chat = listen(AsyncPlayerChatEvent.class);
        var answers = new java.util.ArrayList<String>();
        Prompt ask = new StringPrompt() {
            @Override public String getPromptText(ConversationContext c) { return "name?"; }
            @Override public Prompt acceptInput(ConversationContext c, String input) { answers.add(input); return Prompt.END_OF_CONVERSATION; }
        };
        Conversation conversation = new ConversationFactory(plugin).withFirstPrompt(ask).withLocalEcho(false).buildConversation(p);
        conversation.begin();
        assertTrue(p.isConversing());
        assertTrue(fake.messages.contains("Alice: name?"));
        String[] io = {"Zed"};
        assertEquals(Bridge.CANCELLED, Bridge.onPlayerChat(alice.uuid.toString(), io));
        assertEquals(List.of("Zed"), answers);
        assertTrue(chat.isEmpty(), "no chat event for a conversation answer");
        assertFalse(p.isConversing());
        io[0] = "after";
        Bridge.onPlayerChat(alice.uuid.toString(), io);
        assertEquals(1, chat.size());
    }

    @Test
    void consoleConversationTakesTheNextCommandLine() {
        var console = server.getConsoleSender();
        var answers = new java.util.ArrayList<String>();
        Prompt ask = new StringPrompt() {
            @Override public String getPromptText(ConversationContext c) { return "?"; }
            @Override public Prompt acceptInput(ConversationContext c, String input) { answers.add(input); return Prompt.END_OF_CONVERSATION; }
        };
        new ConversationFactory(plugin).withFirstPrompt(ask).buildConversation(console).begin();
        assertTrue(console.isConversing());
        assertEquals(Bridge.HANDLED, Bridge.onCommand(null, "typed text"));
        assertEquals(List.of("typed text"), answers);
        assertFalse(console.isConversing());
    }

    // ---- selectors, help, chunk and block state ----

    @Test
    void selectEntitiesParsesVanillaSelectors() {
        var alice = join("Alice");
        var bob = join("Bob");
        alice.pos = new Dto.Pos(0, 64, 0);
        bob.pos = new Dto.Pos(10, 64, 0);
        var console = server.getConsoleSender();
        assertEquals(2, server.selectEntities(console, "@a").size());
        assertEquals(List.of("Bob"), names(server.selectEntities(console, "@a[name=Bob]")));
        assertEquals(List.of("Alice"), names(server.selectEntities(console, "@a[name=!Bob]")));
        assertEquals(List.of("Bob"), names(server.selectEntities(bukkit(bob), "@s")));
        // @p is the nearest one to the sender, @a[sort=furthest,limit=1] the furthest
        assertEquals(List.of("Alice"), names(server.selectEntities(bukkit(alice), "@p")));
        assertEquals(List.of("Bob"), names(server.selectEntities(bukkit(alice), "@a[sort=furthest,limit=1]")));
        assertEquals(List.of("Alice"), names(server.selectEntities(bukkit(alice), "@a[distance=..5]")));
        assertEquals(List.of("Bob"), names(server.selectEntities(console, "Bob")));
        assertThrows(IllegalArgumentException.class, () -> server.selectEntities(console, "@a[bogus=1]"));
        assertThrows(IllegalArgumentException.class, () -> server.selectEntities(console, "@x"));
    }

    private static List<String> names(List<Entity> entities) {
        return entities.stream().map(Entity::getName).toList();
    }

    @Test
    void helpMapListsCommandsAndKeepsPluginTopics() {
        var help = server.getHelpMap();
        assertNull(help.getHelpTopic("/nosuchcommand"));
        var custom = new org.bukkit.help.HelpTopic() {
            { name = "Custom"; shortText = "short"; fullText = "full"; }
            @Override public boolean canSee(org.bukkit.command.CommandSender sender) { return true; }
        };
        help.addTopic(custom);
        assertSame(custom, help.getHelpTopic("Custom"));
        assertTrue(help.getHelpTopics().contains(custom));
        help.clear();
        assertNull(help.getHelpTopic("Custom"));
    }

    @Test
    void blockStateKnowsItsChunk() {
        var block = server.world().getBlockAt(35, 70, -20);
        assertEquals(2, block.getState().getChunk().getX());
        assertEquals(-2, block.getState().getChunk().getZ());
    }
}
