package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;
import org.bukkit.event.block.BlockDispenseLootEvent;
import org.bukkit.event.entity.TrialSpawnerSpawnEvent;
import org.bukkit.event.block.VaultDisplayItemEvent;
import org.bukkit.inventory.ItemStack;

/**
 * Occurrences of trial spawners and vaults ({@code Event::Occurrence}), reached through {@code MoreEvents.rich}.
 * Every {@code nums} starts with {@code [dim, x, y, z]} of the block:
 * <pre>
 * trial_spawner_spawn [mob uuid]; [.., mob id]
 * dispense_loot       [player uuid or ""]; []; [loot... (in/out)]
 * vault_display_item  []; []; [display item (in/out)]
 * </pre>
 */
final class TrialVaultEvents {
    private TrialVaultEvents() {}

    private static final int CANCELLED = Events.CANCELLED;

    static boolean handles(String kind) {
        return kind.equals("trial_spawner_spawn") || kind.equals("dispense_loot") || kind.equals("vault_display_item");
    }

    static int rich(String kind, String[] strs, double[] n, List<Dto.Stack> stacks, Object[] output) {
        McsBlock block = new McsBlock(Events.s().world((int) n[0]), (int) n[1], (int) n[2], (int) n[3]);
        return switch (kind) {
            case "trial_spawner_spawn" -> spawn(block, n);
            case "dispense_loot" -> dispense(block, strs, stacks, output);
            case "vault_display_item" -> display(block, stacks, output);
            default -> -1;
        };
    }

    private static ItemStack item(Dto.Stack st) {
        return st == null ? new ItemStack(org.bukkit.Material.AIR) : Items.fromDto(st);
    }

    private static void put(Object[] output, List<ItemStack> items) {
        List<Dto.Stack> back = new ArrayList<>();
        for (ItemStack st : items) back.add(st == null || st.getType().isAir() ? null : Items.toDto(st));
        Codec.Packed packed = Codec.encodeStacks(back);
        output[0] = packed.ints();
        output[1] = packed.strs();
    }

    private static int spawn(McsBlock block, double[] n) {
        Entity mob = MoreEvents.anyEntity((int) n[4]);
        if (mob == null || !(block.getState() instanceof org.bukkit.block.TrialSpawner spawner)) return 0;
        TrialSpawnerSpawnEvent event = new TrialSpawnerSpawnEvent(mob, spawner);
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int dispense(McsBlock block, String[] strs, List<Dto.Stack> stacks, Object[] output) {
        Player player = strs[0].isEmpty() ? null : Events.player(strs[0]);
        List<ItemStack> loot = new ArrayList<>();
        for (Dto.Stack st : stacks) loot.add(item(st));
        BlockDispenseLootEvent event = new BlockDispenseLootEvent(player, block, loot);
        Events.call(event);
        put(output, event.getDispensedLoot() == null ? List.of() : event.getDispensedLoot());
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int display(McsBlock block, List<Dto.Stack> stacks, Object[] output) {
        VaultDisplayItemEvent event = new VaultDisplayItemEvent(block, item(stacks.isEmpty() ? null : stacks.get(0)));
        Events.call(event);
        put(output, List.of(event.getDisplayItem() == null ? new ItemStack(org.bukkit.Material.AIR) : event.getDisplayItem()));
        return event.isCancelled() ? CANCELLED : 0;
    }
}
