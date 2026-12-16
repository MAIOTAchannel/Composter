package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;

import org.bukkit.Material;
import org.bukkit.event.block.BlockDispenseLootEvent;
import org.bukkit.event.block.VaultDisplayItemEvent;
import org.bukkit.inventory.ItemStack;
import org.junit.jupiter.api.Test;

/** The occurrences and block states of {@link TrialVaultEvents} and {@link TrialVaultStates}. */
class TrialVaultEventsTest extends Env {
    private static final int C = Bridge.CANCELLED;

    private int rich(String kind, String[] s, double[] n, List<Dto.Stack> stacks, Object[] out) {
        Codec.Packed packed = Codec.encodeStacks(stacks);
        return Bridge.onRich(kind, s, n, packed.ints(), packed.strs(), out);
    }

    private int state(String data) {
        return McsBlockData.stateOf(McsBlockData.parse(data));
    }

    @Test
    void dispensedLootNamesThePlayerAndCanBeChangedOrCancelled() {
        var alice = join("Alice");
        var seen = listen(BlockDispenseLootEvent.class, e -> {
            e.setDispensedLoot(List.of(new ItemStack(Material.DIAMOND, 2)));
            e.setCancelled(e.getDispensedLoot().size() == 1);
        });
        Object[] out = new Object[2];
        int r = rich("dispense_loot", new String[] {alice.uuid.toString()}, new double[] {0, 3, 64, 0},
                List.of(st(Material.EMERALD, 3)), out);
        assertEquals(C, r);
        assertSame(bukkit(alice), seen.get(0).getPlayer());
        assertEquals(3, seen.get(0).getBlock().getX());
        assertNotNull(out[0]);
        // A trial spawner has no player.
        rich("dispense_loot", new String[] {""}, new double[] {0, 3, 64, 0}, List.of(st(Material.EMERALD, 3)), new Object[2]);
        assertNull(seen.get(1).getPlayer());
    }

    @Test
    void theVaultDisplayItemCanBeReplacedAndVetoed() {
        var seen = listen(VaultDisplayItemEvent.class, e -> {
            assertEquals(Material.EMERALD, e.getDisplayItem().getType());
            e.setDisplayItem(new ItemStack(Material.DIAMOND));
        });
        Object[] out = new Object[2];
        assertEquals(0, rich("vault_display_item", new String[0], new double[] {0, 3, 64, 0}, List.of(st(Material.EMERALD, 1)), out));
        assertEquals(1, seen.size());
        assertNotNull(out[0]);
        listen(VaultDisplayItemEvent.class, e -> e.setCancelled(true));
        assertEquals(C, rich("vault_display_item", new String[0], new double[] {0, 3, 64, 0}, List.of(st(Material.EMERALD, 1)), new Object[2]));
    }

    @Test
    void theTrialSpawnerAndVaultStatesWriteTheirChangesBack() {
        fake.setBlock(3, 64, 0, state("trial_spawner"));
        fake.setBlock(5, 64, 0, state("vault"));
        fake.callAnswers.put("trial_get", new String[] {"36000", "14", "0", "inactive"});
        fake.callAnswers.put("vault_get", new String[] {"4.0", "4.5", "minecraft:chests/trial_chambers/reward", ""});
        var world = server.world(0);
        var trial = (org.bukkit.block.TrialSpawner) world.getBlockAt(3, 64, 0).getState();
        assertEquals(36000, trial.getCooldownLength());
        assertEquals(14, trial.getRequiredPlayerRange());
        assertFalse(trial.isOminous());
        trial.setCooldownLength(100);
        trial.setOminous(true);
        trial.update();
        assertTrue(fake.extCalls.contains("trial_set 3 64 0 cooldown 100"));
        assertTrue(fake.extCalls.contains("trial_set 3 64 0 ominous 1"));
        trial.getNormalConfiguration().setBaseSpawnsBeforeCooldown(3f);
        assertEquals(3f, trial.getNormalConfiguration().getBaseSpawnsBeforeCooldown());
        // The configuration is the core's: written back by update(), and a new snapshot reads it from there.
        assertNull(fake.trialConfigs.get("3,64,0,0"));
        trial.getNormalConfiguration().setAdditionalSimultaneousEntities(2.5f);
        trial.getNormalConfiguration().setSpawnRange(9);
        fake.stackAnswers.put("loot_exists", new CoreBackend.StackAnswer(List.of(), new String[0]));
        var reward = McsExtras.McsLootTable.of(server, org.bukkit.NamespacedKey.fromString("minecraft:chests/trial_chambers/reward"));
        trial.getOminousConfiguration().addPossibleReward(reward, 3);
        assertThrows(IllegalArgumentException.class, () -> trial.getOminousConfiguration().addPossibleReward(reward, 0));
        trial.update();
        var written = (Map<?, ?>) Nbt.read(Nbt.fromHex(fake.trialConfigs.get("3,64,0,0"))).get("v");
        assertEquals(3f, written.get("total_mobs"));
        assertEquals(2.5f, written.get("simultaneous_mobs_added_per_player"));
        assertEquals(9, written.get("spawn_range"));
        var ominousWritten = (Map<?, ?>) Nbt.read(Nbt.fromHex(fake.trialConfigs.get("3,64,0,1"))).get("v");
        assertEquals(List.of(Map.of("weight", 3, "data", "minecraft:chests/trial_chambers/reward")), ominousWritten.get("loot_tables_to_eject"));
        var again = (org.bukkit.block.TrialSpawner) world.getBlockAt(3, 64, 0).getState();
        assertEquals(3f, again.getNormalConfiguration().getBaseSpawnsBeforeCooldown());
        assertEquals(9, again.getNormalConfiguration().getSpawnRange());
        var rewards = again.getOminousConfiguration().getPossibleRewards();
        assertEquals(1, rewards.size());
        assertEquals(reward.getKey(), rewards.keySet().iterator().next().getKey());
        assertEquals(3, rewards.values().iterator().next());

        var vault = (org.bukkit.block.Vault) world.getBlockAt(5, 64, 0).getState();
        assertEquals(4.5, vault.getDeactivationRange());
        assertThrows(IllegalArgumentException.class, () -> vault.setActivationRange(9));
        vault.setActivationRange(2);
        vault.update();
        assertTrue(fake.extCalls.contains("vault_set 5 64 0 activation 2.0"));
        assertTrue(vault.getRewardedPlayers().isEmpty());
    }
}
