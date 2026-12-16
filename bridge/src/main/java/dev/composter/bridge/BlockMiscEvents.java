package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.NamespacedKey;
import org.bukkit.block.BlockFace;
import org.bukkit.block.BlockState;
import org.bukkit.entity.Entity;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Player;
import org.bukkit.event.block.BellRingEvent;
import org.bukkit.event.block.BlockCanBuildEvent;
import org.bukkit.event.block.BlockCookEvent;
import org.bukkit.event.block.BlockDispenseArmorEvent;
import org.bukkit.event.block.BrewingStartEvent;
import org.bukkit.event.block.CampfireStartEvent;
import org.bukkit.event.block.CauldronLevelChangeEvent;
import org.bukkit.event.block.CrafterCraftEvent;
import org.bukkit.event.block.EntityBlockFormEvent;
import org.bukkit.event.block.FluidLevelChangeEvent;
import org.bukkit.event.block.MoistureChangeEvent;
import org.bukkit.event.block.SculkBloomEvent;
import org.bukkit.event.block.SpongeAbsorbEvent;
import org.bukkit.event.block.TNTPrimeEvent;
import org.bukkit.event.inventory.BrewingStandFuelEvent;
import org.bukkit.event.inventory.FurnaceStartSmeltEvent;
import org.bukkit.event.inventory.HopperInventorySearchEvent;
import org.bukkit.inventory.CampfireRecipe;
import org.bukkit.inventory.CookingRecipe;
import org.bukkit.inventory.CraftingRecipe;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.Recipe;

/**
 * Occurrences about blocks and stations ({@code Event::Occurrence}), reached through {@code MoreEvents.rich}.
 * Layouts ({@code strs}; {@code nums}, in/out; {@code stacks}); every {@code nums} starts with
 * {@code [dim, x, y, z]} of the block, {@code face} is the index of the core's {@code Face}:
 * <pre>
 * bell_ring           [player uuid or ""]; [.., face]
 * furnace_start_smelt [recipe]; [.., total cook time (in/out)]; [source]
 * campfire_start      [recipe]; [.., total cook time (in/out)]; [source]
 * block_cook          [recipe]; []; [source, result (in/out)]
 * brewing_fuel        []; [.., fuel power (in/out), consuming (in/out)]; [fuel]
 * brewing_start       []; [.., total brew time (in/out)]; [ingredient]
 * dispense_armor      [player uuid]; [.., facing]; [armor]
 * crafter_craft       [recipe]; []; [result, remaining items... (in/out)]
 * tnt_prime           [cause, player uuid or ""]; [.., priming block x, y, z, 1 when there is one]
 * cauldron_level      [reason, player uuid or ""]; [.., old state id, new state id (in/out)]
 * sponge_absorb       []; [.., n, (x, y, z, state id left behind) * n (in/out: the cells kept)]
 * fluid_level         []; [.., new state id (in/out)]
 * moisture_change     []; [.., new state id]
 * entity_block_form   [player uuid or ""]; [.., new state id, mob id]
 * sculk_bloom         []; [.., charge (in/out)]
 * hopper_search       []; [.., search x, y, z, 1 for the destination, replaced (out), x, y, z (out)]
 * block_can_build     [player uuid]; [.., state id, buildable (in/out)]
 * </pre>
 */
final class BlockMiscEvents {
    private BlockMiscEvents() {}

    private static final int CANCELLED = Events.CANCELLED;

    private static McsServer s() {
        return Events.s();
    }

    private static McsBlock block(double[] n, int at) {
        return new McsBlock(s().world((int) n[0]), (int) n[at], (int) n[at + 1], (int) n[at + 2]);
    }

    private static McsBlock block(double[] n) {
        return block(n, 1);
    }

    private static Player player(String uuid) {
        return uuid == null || uuid.isEmpty() ? null : Events.player(uuid);
    }

    private static ItemStack stack(List<Dto.Stack> stacks, int at) {
        Dto.Stack st = at < stacks.size() ? stacks.get(at) : null;
        return st == null ? new ItemStack(org.bukkit.Material.AIR) : Items.fromDto(st);
    }

    private static void put(Object[] output, List<ItemStack> items) {
        List<Dto.Stack> back = new ArrayList<>();
        for (ItemStack st : items) back.add(st == null || st.getType().isAir() ? null : Items.toDto(st));
        Codec.Packed packed = Codec.encodeStacks(back);
        output[0] = packed.ints();
        output[1] = packed.strs();
    }

    private static Recipe recipe(String name) {
        if (name == null || name.isEmpty()) return null;
        NamespacedKey key = NamespacedKey.fromString(name);
        return key == null ? null : s().getRecipe(key);
    }

    static boolean handles(String kind) {
        return switch (kind) {
            case "bell_ring", "furnace_start_smelt", "campfire_start", "block_cook", "brewing_fuel", "brewing_start",
                 "dispense_armor", "crafter_craft", "tnt_prime", "cauldron_level", "sponge_absorb", "fluid_level",
                 "moisture_change", "entity_block_form", "sculk_bloom", "hopper_search", "block_can_build" -> true;
            default -> false;
        };
    }

    static int rich(String kind, String[] strs, double[] n, List<Dto.Stack> stacks, Object[] output) {
        return switch (kind) {
            case "bell_ring" -> bell(strs, n);
            case "furnace_start_smelt" -> furnaceStart(strs, n, stacks);
            case "campfire_start" -> campfireStart(strs, n, stacks);
            case "block_cook" -> cook(strs, n, stacks, output);
            case "brewing_fuel" -> brewingFuel(n, stacks);
            case "brewing_start" -> brewingStart(n, stacks);
            case "dispense_armor" -> dispenseArmor(strs, n, stacks);
            case "crafter_craft" -> crafterCraft(strs, n, stacks, output);
            case "tnt_prime" -> tntPrime(strs, n);
            case "cauldron_level" -> cauldron(strs, n);
            case "sponge_absorb" -> sponge(n);
            case "fluid_level" -> fluidLevel(n);
            case "moisture_change" -> moisture(n);
            case "entity_block_form" -> entityForm(strs, n);
            case "sculk_bloom" -> sculkBloom(n);
            case "hopper_search" -> hopperSearch(n);
            case "block_can_build" -> canBuild(strs, n);
            default -> -1;
        };
    }

    private static int bell(String[] strs, double[] n) {
        BellRingEvent event = new BellRingEvent(block(n), BlockEvents.FACES[(int) n[4]], player(strs[0]));
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int furnaceStart(String[] strs, double[] n, List<Dto.Stack> stacks) {
        // Without the recipe of the core the event cannot be built (a recipe is never null in Bukkit).
        if (!(recipe(strs[0]) instanceof CookingRecipe<?> recipe)) return 0;
        FurnaceStartSmeltEvent event = new FurnaceStartSmeltEvent(block(n), stack(stacks, 0), recipe);
        event.setTotalCookTime((int) n[4]);
        Events.call(event);
        n[4] = event.getTotalCookTime();
        return 0;
    }

    private static int campfireStart(String[] strs, double[] n, List<Dto.Stack> stacks) {
        if (!(recipe(strs[0]) instanceof CampfireRecipe recipe)) return 0;
        CampfireStartEvent event = new CampfireStartEvent(block(n), stack(stacks, 0), recipe);
        event.setTotalCookTime((int) n[4]);
        Events.call(event);
        n[4] = event.getTotalCookTime();
        return 0;
    }

    private static int cook(String[] strs, double[] n, List<Dto.Stack> stacks, Object[] output) {
        ItemStack source = stack(stacks, 0);
        BlockCookEvent event = new BlockCookEvent(block(n), source, stack(stacks, 1));
        Events.call(event);
        put(output, List.of(source, event.getResult() == null ? new ItemStack(org.bukkit.Material.AIR) : event.getResult()));
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int brewingFuel(double[] n, List<Dto.Stack> stacks) {
        BrewingStandFuelEvent event = new BrewingStandFuelEvent(block(n), stack(stacks, 0), (int) n[4]);
        event.setConsuming(n[5] != 0);
        Events.call(event);
        n[4] = event.getFuelPower();
        n[5] = event.isConsuming() ? 1 : 0;
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int brewingStart(double[] n, List<Dto.Stack> stacks) {
        BrewingStartEvent event = new BrewingStartEvent(block(n), stack(stacks, 0), (int) n[4]);
        Events.call(event);
        n[4] = event.getTotalBrewTime();
        return 0;
    }

    private static int dispenseArmor(String[] strs, double[] n, List<Dto.Stack> stacks) {
        Player target = player(strs[0]);
        if (!(target instanceof LivingEntity living)) return 0;
        BlockDispenseArmorEvent event = new BlockDispenseArmorEvent(block(n), stack(stacks, 0), living);
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int crafterCraft(String[] strs, double[] n, List<Dto.Stack> stacks, Object[] output) {
        if (!(recipe(strs[0]) instanceof CraftingRecipe recipe)) return 0;
        List<ItemStack> remaining = new ArrayList<>();
        for (int i = 1; i < stacks.size(); i++) remaining.add(stack(stacks, i));
        CrafterCraftEvent event = new CrafterCraftEvent(block(n), recipe, stack(stacks, 0), remaining);
        Events.call(event);
        List<ItemStack> back = new ArrayList<>();
        back.add(event.getResult());
        if (event.getRemainingItems() != null) back.addAll(event.getRemainingItems());
        put(output, back);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int tntPrime(String[] strs, double[] n) {
        TNTPrimeEvent.PrimeCause cause = TNTPrimeEvent.PrimeCause.valueOf(strs[0]);
        Entity by = player(strs[1]);
        org.bukkit.block.Block priming = n[7] != 0 ? block(n, 4) : null;
        TNTPrimeEvent event = new TNTPrimeEvent(block(n), cause, by, priming);
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int cauldron(String[] strs, double[] n) {
        McsBlock block = block(n);
        CauldronLevelChangeEvent event = new CauldronLevelChangeEvent(block, player(strs[1]),
                CauldronLevelChangeEvent.ChangeReason.valueOf(strs[0]), new McsBlockState(block, (int) n[5]));
        Events.call(event);
        n[5] = McsBlockData.stateOf(event.getNewState().getBlockData());
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int sponge(double[] n) {
        McsBlock sponge = block(n);
        int count = (int) n[4];
        List<BlockState> states = new ArrayList<>(count);
        for (int i = 0; i < count; i++) {
            McsBlock at = new McsBlock(s().world((int) n[0]), (int) n[5 + 4 * i], (int) n[6 + 4 * i], (int) n[7 + 4 * i]);
            states.add(new McsBlockState(at, (int) n[8 + 4 * i]));
        }
        SpongeAbsorbEvent event = new SpongeAbsorbEvent(sponge, states);
        Events.call(event);
        // The cells a plugin left in the list; the core removes only those.
        List<BlockState> kept = event.getBlocks();
        int at = 5;
        int left = 0;
        for (BlockState state : kept) {
            if (left >= count) break;
            n[at] = state.getX();
            n[at + 1] = state.getY();
            n[at + 2] = state.getZ();
            at += 4;
            left++;
        }
        n[4] = left;
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int fluidLevel(double[] n) {
        FluidLevelChangeEvent event = new FluidLevelChangeEvent(block(n), McsBlockData.ofState((int) n[4]));
        Events.call(event);
        n[4] = McsBlockData.stateOf(event.getNewData());
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int moisture(double[] n) {
        McsBlock block = block(n);
        MoistureChangeEvent event = new MoistureChangeEvent(block, new McsBlockState(block, (int) n[4]));
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int entityForm(String[] strs, double[] n) {
        Entity entity = strs[0].isEmpty() ? MoreEvents.anyEntity((int) n[5]) : player(strs[0]);
        if (entity == null) return 0;
        McsBlock block = block(n);
        EntityBlockFormEvent event = new EntityBlockFormEvent(entity, block, new McsBlockState(block, (int) n[4]));
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int sculkBloom(double[] n) {
        SculkBloomEvent event = new SculkBloomEvent(block(n), (int) n[4]);
        Events.call(event);
        n[4] = event.getCharge();
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int hopperSearch(double[] n) {
        McsBlock hopper = block(n);
        McsBlock search = block(n, 4);
        Inventory found = GameplayEvents.inventoryAt(search);
        HopperInventorySearchEvent event = new HopperInventorySearchEvent(found, n[7] != 0
                ? HopperInventorySearchEvent.ContainerType.DESTINATION : HopperInventorySearchEvent.ContainerType.SOURCE, hopper, search);
        Events.call(event);
        Inventory now = event.getInventory();
        if (now != found && now != null && now.getLocation() != null) {
            n[8] = 1;
            n[9] = now.getLocation().getBlockX();
            n[10] = now.getLocation().getBlockY();
            n[11] = now.getLocation().getBlockZ();
        }
        return 0;
    }

    private static int canBuild(String[] strs, double[] n) {
        BlockCanBuildEvent event = new BlockCanBuildEvent(block(n), player(strs[0]), McsBlockData.ofState((int) n[4]), n[5] != 0);
        Events.call(event);
        n[5] = event.isBuildable() ? 1 : 0;
        return 0;
    }
}
