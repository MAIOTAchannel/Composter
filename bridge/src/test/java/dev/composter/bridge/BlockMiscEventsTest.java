package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Material;
import org.bukkit.block.BlockFace;
import org.bukkit.event.block.BellRingEvent;
import org.bukkit.event.block.BlockCanBuildEvent;
import org.bukkit.event.block.BlockCookEvent;
import org.bukkit.event.block.BlockDispenseArmorEvent;
import org.bukkit.event.block.BlockMultiPlaceEvent;
import org.bukkit.event.block.BlockPlaceEvent;
import org.bukkit.event.block.BrewingStartEvent;
import org.bukkit.event.block.CampfireStartEvent;
import org.bukkit.event.block.CauldronLevelChangeEvent;
import org.bukkit.event.block.CrafterCraftEvent;
import org.bukkit.event.block.EntityBlockFormEvent;
import org.bukkit.event.block.FluidLevelChangeEvent;
import org.bukkit.event.block.BlockFormEvent;
import org.bukkit.event.block.MoistureChangeEvent;
import org.bukkit.event.block.SculkBloomEvent;
import org.bukkit.event.block.SpongeAbsorbEvent;
import org.bukkit.event.block.TNTPrimeEvent;
import org.bukkit.event.inventory.BrewingStandFuelEvent;
import org.bukkit.event.inventory.FurnaceStartSmeltEvent;
import org.bukkit.event.inventory.HopperInventorySearchEvent;
import org.bukkit.inventory.ItemStack;
import org.junit.jupiter.api.Test;

/** The occurrences of {@code BlockMiscEvents}: payload layouts, cancellation and the values that go back. */
class BlockMiscEventsTest extends Env {
    private static final int C = Bridge.CANCELLED;

    private int rich(String kind, String[] s, double[] n, List<Dto.Stack> stacks, Object[] out) {
        Codec.Packed packed = Codec.encodeStacks(stacks);
        return Bridge.onRich(kind, s, n, packed.ints(), packed.strs(), out);
    }

    private int rich(String kind, String[] s, double[] n) {
        return rich(kind, s, n, new ArrayList<>(), new Object[2]);
    }

    private int state(String data) {
        return McsBlockData.stateOf(McsBlockData.parse(data));
    }

    @Test
    void bellRingsNameTheDirectionAndTheRingerAndCanBeCancelled() {
        var alice = join("Alice");
        var seen = listen(BellRingEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("bell_ring", new String[] {alice.uuid.toString()}, new double[] {0, 3, 64, 0, 5}));
        assertEquals(BlockFace.EAST, seen.get(0).getDirection());
        assertSame(bukkit(alice), seen.get(0).getEntity());
        assertEquals(3, seen.get(0).getBlock().getX());
        // A redstone ring has no entity.
        assertEquals(C, rich("bell_ring", new String[] {""}, new double[] {0, 3, 64, 0, 2}));
        assertNull(seen.get(1).getEntity());
        assertEquals(BlockFace.NORTH, seen.get(1).getDirection());
    }

    @Test
    void startEventsReadAndWriteTheTotalTimes() {
        server.addRecipe(new org.bukkit.inventory.FurnaceRecipe(org.bukkit.NamespacedKey.fromString("minecraft:iron_ingot_from_smelting_raw_iron"),
                new ItemStack(Material.IRON_INGOT), Material.RAW_IRON, 0.7f, 200));
        server.addRecipe(new org.bukkit.inventory.CampfireRecipe(org.bukkit.NamespacedKey.fromString("minecraft:cooked_beef_from_campfire_cooking"),
                new ItemStack(Material.COOKED_BEEF), Material.BEEF, 0.35f, 600));
        var furnace = listen(FurnaceStartSmeltEvent.class, e -> {
            assertEquals(Material.RAW_IRON, e.getSource().getType());
            e.setTotalCookTime(e.getTotalCookTime() / 2);
        });
        double[] n = {0, 1, 64, 1, 200};
        assertEquals(0, rich("furnace_start_smelt", new String[] {"minecraft:iron_ingot_from_smelting_raw_iron"}, n, List.of(st(Material.RAW_IRON, 1)), new Object[2]));
        assertEquals(1, furnace.size());
        assertEquals(100, n[4]);

        var camp = listen(CampfireStartEvent.class, e -> e.setTotalCookTime(7));
        double[] c = {0, 1, 64, 1, 600};
        assertEquals(0, rich("campfire_start", new String[] {"minecraft:cooked_beef_from_campfire_cooking"}, c, List.of(st(Material.BEEF, 1)), new Object[2]));
        assertEquals(Material.BEEF, camp.get(0).getSource().getType());
        assertEquals(7, c[4]);

        var brew = listen(BrewingStartEvent.class, e -> e.setTotalBrewTime(e.getTotalBrewTime() + 1));
        double[] b = {0, 1, 64, 1, 400};
        assertEquals(0, rich("brewing_start", new String[0], b, List.of(st(Material.NETHER_WART, 1)), new Object[2]));
        assertEquals(Material.NETHER_WART, brew.get(0).getSource().getType());
        assertEquals(401, b[4]);
    }

    @Test
    void cookingAndFuelEventsCanReplaceVetoAndRechargeTheStation() {
        var cook = listen(BlockCookEvent.class, e -> e.setResult(new ItemStack(Material.COAL, 2)));
        Object[] out = new Object[2];
        assertEquals(0, rich("block_cook", new String[] {""}, new double[] {0, 1, 64, 1}, List.of(st(Material.BEEF, 1), st(Material.COOKED_BEEF, 1)), out));
        assertEquals(Material.BEEF, cook.get(0).getSource().getType());
        List<Dto.Stack> back = Codec.decodeStacks((int[]) out[0], (String[]) out[1]);
        assertEquals(Items.itemId(Material.COAL), back.get(1).item());
        assertEquals(2, back.get(1).count());
        listen(BlockCookEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("block_cook", new String[] {""}, new double[] {0, 1, 64, 1}, List.of(st(Material.BEEF, 1), st(Material.COOKED_BEEF, 1)), new Object[2]));

        var fuel = listen(BrewingStandFuelEvent.class, e -> {
            e.setFuelPower(5);
            e.setConsuming(false);
        });
        double[] n = {0, 1, 64, 1, 20, 1};
        assertEquals(0, rich("brewing_fuel", new String[0], n, List.of(st(Material.BLAZE_POWDER, 1)), new Object[2]));
        assertEquals(Material.BLAZE_POWDER, fuel.get(0).getFuel().getType());
        assertEquals(5, n[4]);
        assertEquals(0, n[5]);
        listen(BrewingStandFuelEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("brewing_fuel", new String[0], new double[] {0, 1, 64, 1, 20, 1}, List.of(st(Material.BLAZE_POWDER, 1)), new Object[2]));
    }

    @Test
    void armorDispensersAndCraftersCarryTheirItemsAndAnswers() {
        var alice = join("Alice");
        var armor = listen(BlockDispenseArmorEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("dispense_armor", new String[] {alice.uuid.toString()}, new double[] {0, 1, 64, 1, 5}, List.of(st(Material.IRON_HELMET, 1)), new Object[2]));
        assertSame(bukkit(alice), armor.get(0).getTargetEntity());
        assertEquals(Material.IRON_HELMET, armor.get(0).getItem().getType());

        server.addRecipe(new org.bukkit.inventory.ShapelessRecipe(org.bukkit.NamespacedKey.fromString("minecraft:crafting_table"),
                new ItemStack(Material.CRAFTING_TABLE)).addIngredient(Material.OAK_PLANKS));
        var craft = listen(CrafterCraftEvent.class, e -> {
            e.setResult(new ItemStack(Material.DIAMOND, 3));
            e.getRemainingItems().clear();
        });
        Object[] out = new Object[2];
        assertEquals(0, rich("crafter_craft", new String[] {"minecraft:crafting_table"}, new double[] {0, 1, 64, 1},
                List.of(st(Material.CRAFTING_TABLE, 1), st(Material.BUCKET, 1)), out));
        assertEquals(1, craft.size());
        List<Dto.Stack> back = Codec.decodeStacks((int[]) out[0], (String[]) out[1]);
        assertEquals(1, back.size(), "the remaining items a plugin cleared are gone");
        assertEquals(Items.itemId(Material.DIAMOND), back.get(0).item());
    }

    @Test
    void primingTntNamesCauseAndPrimingBlock() {
        var alice = join("Alice");
        var seen = listen(TNTPrimeEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("tnt_prime", new String[] {"DISPENSER", ""}, new double[] {0, 1, 64, 1, 2, 64, 1, 1}));
        assertEquals(TNTPrimeEvent.PrimeCause.DISPENSER, seen.get(0).getCause());
        assertEquals(2, seen.get(0).getPrimingBlock().getX());
        assertNull(seen.get(0).getPrimingEntity());
        assertEquals(C, rich("tnt_prime", new String[] {"PLAYER", alice.uuid.toString()}, new double[] {0, 1, 64, 1, 0, 0, 0, 0}));
        assertSame(bukkit(alice), seen.get(1).getPrimingEntity());
        assertNull(seen.get(1).getPrimingBlock());
    }

    @Test
    void cauldronLevelsHaveReasonsAndTheNewLevelComesBack() {
        var alice = join("Alice");
        int empty = BlockIds.defaultState(Material.CAULDRON);
        int one = state("water_cauldron[level=1]");
        int three = state("water_cauldron[level=3]");
        var seen = listen(CauldronLevelChangeEvent.class, e -> e.setNewLevel(3));
        double[] n = {0, 1, 64, 1, empty, one};
        assertEquals(0, rich("cauldron_level", new String[] {"BOTTLE_EMPTY", alice.uuid.toString()}, n));
        var e = seen.get(0);
        assertEquals(CauldronLevelChangeEvent.ChangeReason.BOTTLE_EMPTY, e.getReason());
        assertSame(bukkit(alice), e.getEntity());
        assertEquals(3, e.getNewLevel());
        assertEquals(three, n[5], "setNewLevel is read back as a state");
        listen(CauldronLevelChangeEvent.class, ev -> ev.setCancelled(true));
        assertEquals(C, rich("cauldron_level", new String[] {"NATURAL_FILL", ""}, new double[] {0, 1, 64, 1, empty, one}));
        assertNull(seen.get(1).getEntity());
    }

    @Test
    void spongeAbsorbListsTheWaterAndTheKeptCellsComeBack() {
        int air = BlockIds.defaultState(Material.AIR);
        var seen = listen(SpongeAbsorbEvent.class, e -> e.getBlocks().remove(0));
        double[] n = {0, 5, 64, 5, 2, 4, 64, 5, air, 3, 64, 5, air};
        assertEquals(0, rich("sponge_absorb", new String[0], n));
        assertEquals(1, seen.get(0).getBlocks().size(), "the list the plugin edited");
        assertEquals(1, n[4], "one cell was dropped from the list");
        assertEquals(3, n[5], "the one that stays");
        listen(SpongeAbsorbEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("sponge_absorb", new String[0], new double[] {0, 5, 64, 5, 1, 4, 64, 5, air}));
    }

    @Test
    void fluidMoistureFormAndBloomEventsReadAndWriteTheirValues() {
        int water = state("water[level=0]");
        int flowing = state("water[level=3]");
        var fluid = listen(FluidLevelChangeEvent.class, e -> e.setNewData(McsBlockData.ofState(water)));
        double[] f = {0, 1, 64, 1, flowing};
        assertEquals(0, rich("fluid_level", new String[0], f));
        assertEquals(water, f[4]);
        listen(FluidLevelChangeEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("fluid_level", new String[0], new double[] {0, 1, 64, 1, flowing}));
        assertEquals(Material.WATER, fluid.get(0).getNewData().getMaterial());

        int farmland = state("farmland[moisture=2]");
        var moisture = listen(MoistureChangeEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("moisture_change", new String[0], new double[] {0, 1, 64, 1, farmland}));
        assertEquals(Material.FARMLAND, moisture.get(0).getNewState().getType());

        var alice = join("Alice");
        int ice = BlockIds.defaultState(Material.FROSTED_ICE);
        var form = listen(EntityBlockFormEvent.class, e -> e.setCancelled(true));
        var plain = listen(BlockFormEvent.class);
        assertEquals(C, rich("entity_block_form", new String[] {alice.uuid.toString()}, new double[] {0, 1, 64, 1, ice, -1}));
        assertSame(bukkit(alice), form.get(0).getEntity());
        assertEquals(Material.FROSTED_ICE, form.get(0).getNewState().getType());
        assertEquals(1, plain.size(), "a BlockFormEvent listener hears the entity form too");

        var bloom = listen(SculkBloomEvent.class, e -> e.setCharge(e.getCharge() * 2));
        double[] b = {0, 1, 64, 1, 20};
        assertEquals(0, rich("sculk_bloom", new String[0], b));
        assertEquals(40, b[4]);
        assertEquals(20, bloom.get(0).getCharge() / 2);
    }

    @Test
    void hopperSearchesNameTheSideAndAnotherBlockCanBeChosen() {
        var seen = listen(HopperInventorySearchEvent.class);
        double[] n = {0, 1, 64, 1, 1, 65, 1, 0, 0, 0, 0, 0};
        assertEquals(0, rich("hopper_search", new String[0], n));
        var e = seen.get(0);
        assertEquals(HopperInventorySearchEvent.ContainerType.SOURCE, e.getContainerType());
        assertEquals(65, e.getSearchBlock().getY());
        assertEquals(64, e.getBlock().getY());
        assertEquals(0, n[8], "unchanged");
        double[] d = {0, 1, 64, 1, 2, 64, 1, 1, 0, 0, 0, 0};
        assertEquals(0, rich("hopper_search", new String[0], d));
        assertEquals(HopperInventorySearchEvent.ContainerType.DESTINATION, seen.get(1).getContainerType());
    }

    @Test
    void canBuildAnswersAreReadBackAndMultiPlacementsCarryTheirBlocks() {
        var alice = join("Alice");
        int stone = BlockIds.defaultState(Material.STONE);
        var build = listen(BlockCanBuildEvent.class, e -> e.setBuildable(!e.isBuildable()));
        double[] n = {0, 2, 64, 2, stone, 0};
        assertEquals(0, rich("block_can_build", new String[] {alice.uuid.toString()}, n));
        assertEquals(1, n[5], "the plugin allowed it");
        assertEquals(Material.STONE, build.get(0).getMaterial());
        assertSame(bukkit(alice), build.get(0).getPlayer());

        int door = BlockIds.defaultState(Material.OAK_DOOR);
        int air = BlockIds.defaultState(Material.AIR);
        var multi = listen(BlockMultiPlaceEvent.class);
        var single = listen(BlockPlaceEvent.class);
        int[] io = {door, 2, 65, 2, door, air};
        assertEquals(0, Bridge.onBlockPlace(alice.uuid.toString(), 2, 64, 2, door, air, 0, io));
        assertEquals(1, multi.size());
        assertEquals(2, multi.get(0).getReplacedBlockStates().size());
        assertEquals(65, multi.get(0).getReplacedBlockStates().get(1).getY());
        assertEquals(1, single.size(), "a BlockPlaceEvent listener hears the multi placement too");
        assertSame(multi.get(0), single.get(0));
    }
}
