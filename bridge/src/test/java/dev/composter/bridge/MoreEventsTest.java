package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.Statistic;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Player;
import org.bukkit.event.entity.EntityAirChangeEvent;
import org.bukkit.event.entity.EntityToggleGlideEvent;
import org.bukkit.event.entity.VillagerAcquireTradeEvent;
import org.bukkit.event.entity.VillagerReplenishTradeEvent;
import org.bukkit.event.player.PlayerRiptideEvent;
import org.bukkit.event.player.PlayerStatisticIncrementEvent;
import org.bukkit.inventory.ItemStack;
import org.junit.jupiter.api.Test;

/** The {@code Event::Occurrence} events of {@code MoreEvents} and the core-backed statistics. */
class MoreEventsTest extends Env {
    private static final int C = Bridge.CANCELLED;

    private int rich(String kind, String[] s, double[] n, List<Dto.Stack> stacks) {
        Codec.Packed packed = Codec.encodeStacks(stacks);
        return Bridge.onRich(kind, s, n, packed.ints(), packed.strs(), new Object[2]);
    }

    private int rich(String kind, String[] s, double[] n) {
        return rich(kind, s, n, new ArrayList<>());
    }

    @Test
    void swimFurnaceAndHarvestEventsReachPlugins() {
        var alice = join("Alice");
        var swim = listen(org.bukkit.event.entity.EntityToggleSwimEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("toggle_swim", new String[] {alice.uuid.toString()}, new double[] {1}));
        assertTrue(swim.get(0).isSwimming());
        var pose = listen(org.bukkit.event.entity.EntityPoseChangeEvent.class);
        rich("pose_change", new String[] {alice.uuid.toString()}, new double[] {3});
        assertEquals(org.bukkit.entity.Pose.SWIMMING, pose.get(0).getPose());
        var furnace = listen(org.bukkit.event.inventory.FurnaceExtractEvent.class, e -> e.setExpToDrop(9));
        double[] n = {1, 2, 3, 4, 5};
        rich("furnace_extract", new String[] {alice.uuid.toString(), "minecraft:iron_ingot"}, n);
        assertEquals(Material.IRON_INGOT, furnace.get(0).getItemType());
        assertEquals(4, furnace.get(0).getItemAmount());
        assertEquals(9, n[4]);
        var harvest = listen(org.bukkit.event.player.PlayerHarvestBlockEvent.class, e -> e.getItemsHarvested().clear());
        Object[] out = new Object[2];
        Codec.Packed packed = Codec.encodeStacks(List.of(Items.toDto(new ItemStack(Material.SWEET_BERRIES, 2))));
        Bridge.onRich("player_harvest_block", new String[] {alice.uuid.toString()}, new double[] {1, 2, 3, 0},
                packed.ints(), packed.strs(), out);
        assertEquals(1, harvest.get(0).getItemsHarvested().size() + 1);
        assertNotNull(out[0], "the list the plugin left is returned");
    }

    @Test
    void statisticIncrementCarriesTheStatAndCanBeCancelled() {
        var alice = join("Alice");
        var seen = listen(PlayerStatisticIncrementEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("stat_increment", new String[] {alice.uuid.toString(), "minecraft:custom", "minecraft:jump"}, new double[] {4, 5}));
        PlayerStatisticIncrementEvent e = seen.get(0);
        assertEquals(Statistic.JUMP, e.getStatistic());
        assertEquals(4, e.getPreviousValue());
        assertEquals(5, e.getNewValue());
        rich("stat_increment", new String[] {alice.uuid.toString(), "minecraft:mined", "minecraft:stone"}, new double[] {0, 1});
        assertEquals(Material.STONE, seen.get(1).getMaterial());
        rich("stat_increment", new String[] {alice.uuid.toString(), "minecraft:killed", "minecraft:zombie"}, new double[] {0, 1});
        assertEquals(EntityType.ZOMBIE, seen.get(2).getEntityType());
    }

    @Test
    void playerStatisticsAreTheCoresForOnlinePlayers() {
        var alice = join("Alice");
        Player p = bukkit(alice);
        p.setStatistic(Statistic.JUMP, 7);
        assertEquals(7, fake.playerStats.get(p.getUniqueId() + ":custom:jump"));
        p.incrementStatistic(Statistic.JUMP, 3);
        assertEquals(10, p.getStatistic(Statistic.JUMP));
        p.setStatistic(Statistic.MINE_BLOCK, Material.STONE, 4);
        assertEquals(4, fake.playerStats.get(p.getUniqueId() + ":mined:minecraft:stone"));
        p.setStatistic(Statistic.KILL_ENTITY, EntityType.ZOMBIE, 2);
        assertEquals(2, p.getStatistic(Statistic.KILL_ENTITY, EntityType.ZOMBIE));
        p.setStatistic(Statistic.PLAY_ONE_MINUTE, 9);
        assertEquals(9, fake.playerStats.get(p.getUniqueId() + ":custom:play_time"));
        assertThrows(IllegalArgumentException.class, () -> p.setStatistic(Statistic.JUMP, -1));
    }

    @Test
    void everyUntypedStatisticMapsToACoreStatAndBack() {
        for (Statistic s : Statistic.values()) {
            if (s.getType() != Statistic.Type.UNTYPED) continue;
            String[] core = StatMap.core(s, null, null);
            assertNotNull(core, s.name());
            assertEquals(s, StatMap.bukkit(core[0], core[1]), s.name());
        }
    }

    @Test
    void riptideAirAndGlideEventsReachPlugins() {
        var alice = join("Alice");
        var riptide = listen(PlayerRiptideEvent.class);
        assertEquals(0, rich("riptide", new String[] {alice.uuid.toString(), "minecraft:trident"}, new double[] {2}));
        assertEquals(Material.TRIDENT, riptide.get(0).getItem().getType());
        assertEquals(2.25, riptide.get(0).getVelocity().length(), 1e-6);
        var air = listen(EntityAirChangeEvent.class, e -> e.setAmount(100));
        double[] n = {250};
        assertEquals(0, rich("air_change", new String[] {alice.uuid.toString()}, n));
        assertEquals(100, n[0]);
        var glide = listen(EntityToggleGlideEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("toggle_glide", new String[] {alice.uuid.toString()}, new double[] {1}));
        assertTrue(glide.get(0).isGliding());
        assertEquals(1, air.size());
    }

    @Test
    void generateTreeUsesTheWorldGeneratorsFeature() {
        var world = server.getWorlds().get(0);
        assertTrue(world.generateTree(new Location(world, 4, 70, 5), org.bukkit.TreeType.BIG_TREE));
        assertTrue(world.generateTree(new Location(world, 6, 70, 5), new java.util.Random(1), org.bukkit.TreeType.TALL_BIRCH));
        assertEquals(List.of("4,70,5 minecraft:fancy_oak", "6,70,5 minecraft:super_birch_bees_0002"), fake.features);
        assertFalse(world.generateTree(new Location(world, 0, 70, 0), org.bukkit.TreeType.RED_POPLAR));
    }

    @Test
    void villagerTradesBecomeMerchantRecipes() {
        int id = fake.addWorldEntity("minecraft:villager", true);
        List<Dto.Stack> stacks = new ArrayList<>();
        stacks.add(Items.toDto(new ItemStack(Material.EMERALD, 1)));
        stacks.add(Items.toDto(new ItemStack(Material.WHEAT, 20)));
        stacks.add(null);
        var acquire = listen(VillagerAcquireTradeEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("villager_acquire_trade", new String[0], new double[] {16, 1, 2, 0.05, 0, id}, stacks));
        var recipe = acquire.get(0).getRecipe();
        assertEquals(Material.EMERALD, recipe.getResult().getType());
        assertEquals(16, recipe.getMaxUses());
        assertEquals(20, recipe.getIngredients().get(0).getAmount());
        assertEquals(2, recipe.getVillagerExperience());
        var replenish = listen(VillagerReplenishTradeEvent.class);
        assertEquals(0, rich("villager_replenish_trade", new String[0], new double[] {7, 16, 1, 2, 0.05, 0, id, 0}, stacks));
        assertEquals(7, replenish.get(0).getRecipe().getUses());
        assertNotNull(new Location(null, 0, 0, 0));
    }
}
