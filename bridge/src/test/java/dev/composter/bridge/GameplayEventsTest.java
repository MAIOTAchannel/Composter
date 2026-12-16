package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import org.bukkit.Material;
import org.bukkit.block.BlockFace;
import org.bukkit.event.block.BlockDispenseEvent;
import org.bukkit.event.block.BlockFadeEvent;
import org.bukkit.event.block.BlockFormEvent;
import org.bukkit.event.block.BlockSpreadEvent;
import org.bukkit.event.entity.EntityBreedEvent;
import org.bukkit.event.entity.EntityChangeBlockEvent;
import org.bukkit.event.entity.EntityCombustByEntityEvent;
import org.bukkit.event.entity.EntityCombustEvent;
import org.bukkit.event.entity.EntityTameEvent;
import org.bukkit.event.entity.ProjectileHitEvent;
import org.bukkit.event.entity.ProjectileLaunchEvent;
import org.bukkit.event.inventory.BrewEvent;
import org.bukkit.event.inventory.FurnaceBurnEvent;
import org.bukkit.event.inventory.FurnaceSmeltEvent;
import org.bukkit.event.inventory.InventoryMoveItemEvent;
import org.bukkit.event.inventory.InventoryPickupItemEvent;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.event.inventory.PrepareItemCraftEvent;
import org.bukkit.event.player.PlayerItemBreakEvent;
import org.bukkit.event.player.PlayerItemDamageEvent;
import org.bukkit.inventory.ItemStack;
import org.junit.jupiter.api.Test;

/** The world mechanic events of {@code GameplayEvents} (through {@code Bridge.onRich}). */
class GameplayEventsTest extends Env {
    private static final int C = Bridge.CANCELLED;

    private static int[] ints(ItemStack s) {
        return Codec.encodeStack(Items.toDto(s)).ints();
    }

    private static String[] strs(ItemStack s) {
        return Codec.encodeStack(Items.toDto(s)).strs();
    }

    private int rich(String kind, String[] s, double[] n, ItemStack stack, Object[] out) {
        return Bridge.onRich(kind, s, n, ints(stack), strs(stack), out);
    }

    private int rich(String kind, String[] s, double[] n) {
        return Bridge.onRich(kind, s, n, new int[] {1, 0}, new String[0], new Object[2]);
    }

    private static ItemStack decodedOut(Object[] out) {
        return Items.fromDto(Codec.decodeStack((int[]) out[0], (String[]) out[1]));
    }

    private int stateOf(Material m) {
        return BlockIds.defaultState(m);
    }

    @Test
    void blockFormSpreadAndFadeAreSeparateEvents() {
        join("Alice");
        var form = listen(BlockFormEvent.class);
        var spread = listen(BlockSpreadEvent.class);
        var fade = listen(BlockFadeEvent.class, e -> e.setCancelled(true));
        int obsidian = stateOf(Material.OBSIDIAN);
        // Form: the new state is reported, the old block stays until the core applies it.
        assertEquals(0, rich("block_change", new String[0], new double[] {0, 1, 64, 2, obsidian, 0, 0, 0, 0}));
        assertEquals(Material.OBSIDIAN, form.get(0).getNewState().getType());
        assertEquals(2, form.get(0).getBlock().getZ());
        // Spread: the source block is passed.
        assertEquals(0, rich("block_change", new String[0], new double[] {1, 5, 64, 5, stateOf(Material.GRASS_BLOCK), 1, 6, 64, 5}));
        assertEquals(6, spread.get(0).getSource().getX());
        // Fade can be cancelled.
        assertEquals(C, rich("block_change", new String[0], new double[] {2, 1, 64, 2, stateOf(Material.AIR), 0, 0, 0, 0}));
        assertEquals(Material.AIR, fade.get(0).getNewState().getType());
    }

    @Test
    void entityChangeBlockNeedsTheEntityAndHonoursCancel() {
        int falling = fake.addWorldEntity("minecraft:falling_block", false);
        var seen = listen(EntityChangeBlockEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("entity_change_block", new String[0], new double[] {falling, 3, 64, 3, stateOf(Material.SAND)}));
        assertEquals(Material.SAND, seen.get(0).getBlockData().getMaterial());
        assertEquals(org.bukkit.entity.EntityType.FALLING_BLOCK, seen.get(0).getEntityType());
    }

    @Test
    void combustChangesTheDurationAndNamesTheCombuster() {
        var alice = join("Alice");
        var bob = join("Bob");
        var plain = listen(EntityCombustEvent.class, e -> e.setDuration(2));
        double[] n = {-1, 100, -1};
        assertEquals(0, rich("entity_combust", new String[] {alice.uuid.toString()}, n));
        assertEquals(1, plain.size());
        assertEquals(40, n[1], "2 seconds");
        var by = listen(EntityCombustByEntityEvent.class, e -> e.setCancelled(true));
        n = new double[] {-1, 60, bob.entityId};
        assertEquals(C, rich("entity_combust", new String[] {alice.uuid.toString()}, n));
        assertEquals(bob.uuid, by.get(0).getCombuster().getUniqueId());
    }

    @Test
    void hopperMovesReportBothInventoriesAndCarryTheItem() {
        fake.setBlock(0, 64, 0, stateOf(Material.CHEST));
        fake.setBlock(0, 63, 0, stateOf(Material.HOPPER));
        fake.addBlockContainer(0, 64, 0, 3);
        fake.addBlockContainer(0, 63, 0, 1);
        var seen = listen(InventoryMoveItemEvent.class, e -> e.setItem(new ItemStack(Material.STICK)));
        ItemStack cobble = new ItemStack(Material.COBBLESTONE);
        Object[] out = new Object[2];
        // The hopper at y 63 pulls from the chest above: the hopper initiated, not the source.
        assertEquals(0, rich("move_item", new String[0], new double[] {0, 64, 0, 0, 63, 0, 0, 63, 0}, cobble, out));
        InventoryMoveItemEvent e = seen.get(0);
        assertFalse(e.getInitiator() == e.getSource());
        assertEquals(InventoryType.HOPPER, e.getDestination().getType());
        assertEquals(Material.STICK, decodedOut(out).getType());
        listen(InventoryMoveItemEvent.class, ev -> ev.setCancelled(true));
        assertEquals(C, rich("move_item", new String[0], new double[] {0, 64, 0, 0, 63, 0, 0, 63, 0}, cobble, new Object[2]));
    }

    @Test
    void hopperPickupNamesTheItemEntity() {
        fake.setBlock(0, 63, 0, stateOf(Material.HOPPER));
        fake.addBlockContainer(0, 63, 0, 1);
        int item = fake.spawnItem(new Dto.Pos(0.5, 64, 0.5), Items.toDto(new ItemStack(Material.STICK, 3)), new Dto.Vel(0, 0, 0));
        var seen = listen(InventoryPickupItemEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("pickup_item", new String[0], new double[] {0, 63, 0, item}));
        assertEquals(3, seen.get(0).getItem().getItemStack().getAmount());
    }

    @Test
    void dispenseCarriesTheItemAndTheFacingVector() {
        var seen = listen(BlockDispenseEvent.class, e -> e.setItem(new ItemStack(Material.APPLE)));
        Object[] out = new Object[2];
        assertEquals(0, rich("dispense", new String[0], new double[] {2, 64, 2, 2}, new ItemStack(Material.STICK), out));
        assertEquals(-1.0, seen.get(0).getVelocity().getZ(), "north");
        assertEquals(Material.APPLE, decodedOut(out).getType());
        listen(BlockDispenseEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("dispense", new String[0], new double[] {2, 64, 2, 2}, new ItemStack(Material.STICK), new Object[2]));
    }

    @Test
    void furnaceBurnAndSmeltCarryTimeAndResult() {
        var burn = listen(FurnaceBurnEvent.class, e -> e.setBurnTime(123));
        int coal = Items.toDto(new ItemStack(Material.COAL)).item();
        double[] n = {1, 64, 1, coal, 1, 1600};
        assertEquals(0, rich("furnace_burn", new String[0], n));
        assertEquals(1, burn.size());
        assertEquals(123, n[5]);
        listen(FurnaceBurnEvent.class, e -> e.setBurning(false));
        assertEquals(C, rich("furnace_burn", new String[0], new double[] {1, 64, 1, coal, 1, 1600}));

        var smelt = listen(FurnaceSmeltEvent.class, e -> e.setResult(new ItemStack(Material.GOLD_INGOT)));
        Object[] out = new Object[2];
        int raw = Items.toDto(new ItemStack(Material.RAW_IRON)).item();
        assertEquals(0, rich("furnace_smelt", new String[0], new double[] {1, 64, 1, raw, 1}, new ItemStack(Material.IRON_INGOT), out));
        assertEquals(Material.RAW_IRON, smelt.get(0).getSource().getType());
        assertEquals(Material.GOLD_INGOT, decodedOut(out).getType());
    }

    @Test
    void brewCarriesTheThreeResultsAndABrewerInventory() {
        fake.setBlock(0, 64, 0, stateOf(Material.BREWING_STAND));
        long id = fake.addBlockContainer(0, 64, 0, 1);
        var seen = listen(BrewEvent.class, e -> e.getResults().set(1, new ItemStack(Material.GLASS_BOTTLE)));
        java.util.List<Dto.Stack> in = new java.util.ArrayList<>();
        in.add(Items.toDto(new ItemStack(Material.POTION)));
        in.add(null);
        in.add(null);
        Codec.Packed packed = Codec.encodeStacks(in);
        Object[] out = new Object[2];
        int wart = Items.toDto(new ItemStack(Material.NETHER_WART)).item();
        assertEquals(0, Bridge.onRich("brew", new String[0], new double[] {0, 64, 0, wart, 1, 20}, packed.ints(), packed.strs(), out));
        BrewEvent e = seen.get(0);
        assertEquals(20, e.getFuelLevel());
        assertNotNull(e.getContents());
        assertTrue(id >= 0);
        java.util.List<Dto.Stack> back = Codec.decodeStacks((int[]) out[0], (String[]) out[1]);
        assertEquals(3, back.size());
        assertNotNull(back.get(1), "the plugin filled the second result");
    }

    @Test
    void projectileLaunchAndHitUseTheProjectileEntity() {
        int arrow = fake.addWorldEntity("minecraft:arrow", false);
        var launch = listen(ProjectileLaunchEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("projectile_launch", new String[] {""}, new double[] {arrow, -1}));
        assertEquals(arrow, launch.get(0).getEntity().getEntityId());
        var hit = listen(ProjectileHitEvent.class);
        assertEquals(0, rich("projectile_hit", new String[] {""}, new double[] {arrow, -1, 1, 3, 64, 3, 1}));
        assertEquals(BlockFace.UP, hit.get(0).getHitBlockFace());
        assertEquals(3, hit.get(0).getHitBlock().getX());
        assertNull(hit.get(0).getHitEntity());
    }

    @Test
    void itemWearCanBeChangedAndTheBreakIsReported() {
        var p = join("Alice");
        var dmg = listen(PlayerItemDamageEvent.class, e -> e.setDamage(5));
        ItemStack sword = new ItemStack(Material.WOODEN_SWORD);
        double[] n = {1};
        assertEquals(0, Bridge.onRich("item_damage", new String[] {p.uuid.toString()}, n, ints(sword), strs(sword), new Object[2]));
        assertEquals(5, n[0]);
        assertEquals(Material.WOODEN_SWORD, dmg.get(0).getItem().getType());
        var broke = listen(PlayerItemBreakEvent.class);
        Bridge.onRich("item_break", new String[] {p.uuid.toString()}, new double[0], ints(sword), strs(sword), new Object[2]);
        assertEquals(Material.WOODEN_SWORD, broke.get(0).getBrokenItem().getType());
    }

    @Test
    void breedingAndTamingNeedLivingEntities() {
        var p = join("Alice");
        int mother = fake.addWorldEntity("minecraft:cow", true);
        int father = fake.addWorldEntity("minecraft:cow", true);
        int child = fake.addWorldEntity("minecraft:cow", true);
        var breed = listen(EntityBreedEvent.class, e -> e.setExperience(7));
        double[] n = {mother, father, 3, child};
        assertEquals(0, rich("breed", new String[] {p.uuid.toString()}, n));
        assertEquals(7, n[2]);
        assertEquals(p.uuid, breed.get(0).getBreeder().getUniqueId());
        listen(EntityBreedEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("breed", new String[] {""}, n));

        int wolf = fake.addWorldEntity("minecraft:wolf", true);
        var tame = listen(EntityTameEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("tame", new String[] {p.uuid.toString()}, new double[] {wolf}));
        assertEquals(p.uuid, ((org.bukkit.entity.Player) tame.get(0).getOwner()).getUniqueId());
    }

    @Test
    void prepareCraftBlanksTheResult() {
        var p = join("Alice");
        var seen = listen(PrepareItemCraftEvent.class, e -> e.getInventory().setResult(null));
        java.util.List<Dto.Stack> stacks = new java.util.ArrayList<>();
        stacks.add(Items.toDto(new ItemStack(Material.OAK_PLANKS, 4)));
        stacks.add(Items.toDto(new ItemStack(Material.OAK_LOG)));
        stacks.add(null);
        stacks.add(null);
        stacks.add(null);
        Codec.Packed packed = Codec.encodeStacks(stacks);
        Object[] out = new Object[2];
        assertEquals(0, Bridge.onRich("prepare_craft", new String[] {p.uuid.toString()}, new double[0], packed.ints(), packed.strs(), out));
        assertEquals(Material.OAK_LOG, seen.get(0).getInventory().getMatrix()[0].getType());
        java.util.List<Dto.Stack> back = Codec.decodeStacks((int[]) out[0], (String[]) out[1]);
        assertNull(back.get(0), "the blanked result goes back to the core");
    }
}
