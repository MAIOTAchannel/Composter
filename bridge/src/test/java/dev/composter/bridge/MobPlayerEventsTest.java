package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

import org.bukkit.Material;
import org.bukkit.entity.EnderDragon;
import org.bukkit.event.entity.*;
import org.bukkit.event.player.PlayerBucketEntityEvent;
import org.bukkit.event.player.PlayerBucketFishEvent;
import org.bukkit.event.player.PlayerEggThrowEvent;
import org.bukkit.event.player.PlayerPickupArrowEvent;
import org.bukkit.event.player.PlayerUnleashEntityEvent;
import org.junit.jupiter.api.Test;

/** Mob and player occurrences of the core: payload layouts, cancellation and mutation of {@code MobPlayerEvents}. */
class MobPlayerEventsTest extends Env {
    private static final int CANCELLED = Bridge.CANCELLED;

    private int rich(String kind, String[] strs, double[] nums) {
        return rich(kind, strs, nums, new ArrayList<>(), new Object[2]);
    }

    private int rich(String kind, String[] strs, double[] nums, List<Dto.Stack> stacks, Object[] out) {
        Codec.Packed packed = Codec.encodeStacks(stacks);
        return Bridge.onRich(kind, strs, nums, packed.ints(), packed.strs(), out);
    }

    private static double[] n(double... v) {
        return v;
    }

    @Test
    void exhaustionCarriesTheReasonAndCanBeChangedOrCancelled() {
        FakeBackend.P p = join("runner");
        var seen = listen(EntityExhaustionEvent.class, e -> e.setExhaustion(e.getExhaustion() * 2));
        double[] nums = n(0.25);
        assertEquals(0, rich("entity_exhaustion", new String[] {"SPRINT", p.uuid.toString()}, nums));
        assertEquals(EntityExhaustionEvent.ExhaustionReason.SPRINT, seen.get(0).getExhaustionReason());
        assertEquals(0.5, nums[0], 1e-6);
        seen.get(0).setCancelled(true);
        listen(EntityExhaustionEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_exhaustion", new String[] {"JUMP", p.uuid.toString()}, n(0.1)));
    }

    @Test
    void knockbackHasASourceOnlyWhenAnEntityCausedIt() {
        FakeBackend.P victim = join("victim");
        FakeBackend.P hitter = join("hitter");
        var plain = listen(EntityKnockbackEvent.class, e -> e.setFinalKnockback(new org.bukkit.util.Vector(9, 8, 7)));
        double[] nums = n(0, 0.4, 1, 0, 0, 0.5, 0.4, 0.5);
        assertEquals(0, rich("entity_knockback", new String[] {"ENTITY_ATTACK", victim.uuid.toString(), ""}, nums));
        assertFalse(plain.get(0) instanceof EntityKnockbackByEntityEvent);
        assertEquals(9, nums[5]);
        assertEquals(8, nums[6]);
        assertEquals(0.4, plain.get(0).getForce(), 1e-9);
        nums = n(0, 0.4, 1, 0, 0, 0.5, 0.4, 0.5);
        rich("entity_knockback", new String[] {"ENTITY_ATTACK", victim.uuid.toString(), hitter.uuid.toString()}, nums);
        assertTrue(plain.get(1) instanceof EntityKnockbackByEntityEvent by && by.getSourceEntity().getUniqueId().equals(hitter.uuid));
        listen(EntityKnockbackEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_knockback", new String[] {"UNKNOWN", victim.uuid.toString(), ""}, n(0, 1, 0, 0, 0, 0, 0, 0)));
    }

    @Test
    void theDragonPhaseCanBeRedirectedOrVetoed() {
        int dragon = fake.addWorldEntity("minecraft:ender_dragon", true);
        var seen = listen(EnderDragonChangePhaseEvent.class, e -> e.setNewPhase(EnderDragon.Phase.HOVER));
        double[] nums = n(dragon, 0, 3);
        assertEquals(0, rich("dragon_change_phase", new String[0], nums));
        assertEquals(EnderDragon.Phase.CIRCLING, seen.get(0).getCurrentPhase());
        assertEquals(EnderDragon.Phase.LAND_ON_PORTAL, seen.get(0).getNewPhase() == EnderDragon.Phase.HOVER ? EnderDragon.Phase.LAND_ON_PORTAL : null);
        assertEquals(10, nums[2]);
        listen(EnderDragonChangePhaseEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("dragon_change_phase", new String[0], n(dragon, 0, 1)));
    }

    @Test
    void loveModeTicksCanBeChanged() {
        FakeBackend.P p = join("feeder");
        int cow = fake.addWorldEntity("minecraft:cow", true);
        var seen = listen(EntityEnterLoveModeEvent.class, e -> e.setTicksInLove(42));
        double[] nums = n(cow, 600);
        assertEquals(0, rich("entity_love_mode", new String[] {p.uuid.toString()}, nums));
        assertEquals(600, seen.get(0).getTicksInLove() == 42 ? 600 : 0);
        assertEquals(42, nums[1]);
        assertEquals(p.uuid, seen.get(0).getHumanEntity().getUniqueId());
    }

    @Test
    void leadsFireLeashAndUnleashEvents() {
        FakeBackend.P p = join("leader");
        int horse = fake.addWorldEntity("minecraft:horse", true);
        var leash = listen(PlayerLeashEntityEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("player_leash", new String[] {p.uuid.toString()}, n(horse, 1)));
        assertEquals(org.bukkit.inventory.EquipmentSlot.OFF_HAND, leash.get(0).getHand());
        assertEquals(p.uuid, leash.get(0).getLeashHolder().getUniqueId());
        var unleash = listen(PlayerUnleashEntityEvent.class);
        assertEquals(0, rich("player_unleash", new String[] {p.uuid.toString()}, n(horse, 0)));
        assertEquals(EntityUnleashEvent.UnleashReason.PLAYER_UNLEASH, unleash.get(0).getReason());
        var plain = listen(EntityUnleashEvent.class);
        rich("entity_unleash", new String[] {"DISTANCE"}, n(horse));
        assertEquals(EntityUnleashEvent.UnleashReason.DISTANCE, plain.get(plain.size() - 1).getReason());
    }

    @Test
    void aBarterOutcomeCanBeReplacedOrVetoed() {
        int piglin = fake.addWorldEntity("minecraft:piglin", true);
        listen(PiglinBarterEvent.class, e -> {
            e.getOutcome().clear();
            e.getOutcome().add(new org.bukkit.inventory.ItemStack(Material.DIAMOND, 2));
        });
        Object[] out = new Object[2];
        List<Dto.Stack> stacks = new ArrayList<>(List.of(st(Material.GOLD_INGOT, 1), st(Material.GRAVEL, 5)));
        assertEquals(0, rich("piglin_barter", new String[0], n(piglin), stacks, out));
        List<Dto.Stack> back = Codec.decodeStacks((int[]) out[0], (String[]) out[1]);
        assertEquals(2, back.size());
        assertEquals(Items.itemId(Material.DIAMOND), back.get(1).item());
        assertEquals(2, back.get(1).count());
        listen(PiglinBarterEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("piglin_barter", new String[0], n(piglin), stacks, new Object[2]));
    }

    @Test
    void aBucketedFishRaisesTheFishEvent() {
        FakeBackend.P p = join("angler");
        int cod = fake.addWorldEntity("minecraft:cod", true);
        int axolotl = fake.addWorldEntity("minecraft:axolotl", true);
        var seen = listen(PlayerBucketEntityEvent.class);
        List<Dto.Stack> stacks = List.of(st(Material.WATER_BUCKET, 1), st(Material.COD_BUCKET, 1));
        assertEquals(0, rich("player_bucket_entity", new String[] {p.uuid.toString()}, n(cod, 0), stacks, new Object[2]));
        assertTrue(seen.get(0) instanceof PlayerBucketFishEvent);
        assertEquals(Material.COD_BUCKET, seen.get(0).getEntityBucket().getType());
        rich("player_bucket_entity", new String[] {p.uuid.toString()}, n(axolotl, 1), stacks, new Object[2]);
        assertFalse(seen.get(1) instanceof PlayerBucketFishEvent);
        listen(PlayerBucketEntityEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("player_bucket_entity", new String[] {p.uuid.toString()}, n(axolotl, 0), stacks, new Object[2]));
    }

    @Test
    void anArrowPickupCanBeCancelled() {
        FakeBackend.P p = join("collector");
        var seen = listen(PlayerPickupArrowEvent.class, e -> e.setCancelled(true));
        List<Dto.Stack> stacks = List.of(st(Material.ARROW, 1));
        assertEquals(CANCELLED, rich("player_pickup_arrow",
                new String[] {p.uuid.toString(), "minecraft:arrow", UUID.randomUUID().toString()}, n(1, 2, 3, 0, 0, 0), stacks, new Object[2]));
        assertEquals(org.bukkit.entity.EntityType.ARROW, seen.get(0).getArrow().getType());
        assertEquals(Material.ARROW, seen.get(0).getItem().getItemStack().getType());
    }

    @Test
    void anEggThrowCanChangeHatchingCountAndType() {
        FakeBackend.P p = join("thrower");
        listen(PlayerEggThrowEvent.class, e -> {
            e.setHatching(true);
            e.setNumHatches((byte) 4);
            e.setHatchingType(org.bukkit.entity.EntityType.COW);
        });
        double[] nums = n(0, 1, 0, 1, 2, 3, 0, 0, 0);
        rich("player_egg_throw", new String[] {p.uuid.toString(), UUID.randomUUID().toString(),
                "minecraft:chicken", "minecraft:cow", "minecraft:pig"}, nums);
        assertEquals(1, nums[0]);
        assertEquals(4, nums[1]);
        assertEquals(1, nums[2], "the index of the cow");
    }

    @Test
    void mobBehavioursAreCancellable() {
        int strider = fake.addWorldEntity("minecraft:strider", true);
        int evoker = fake.addWorldEntity("minecraft:evoker", true);
        int piglin = fake.addWorldEntity("minecraft:zombified_piglin", true);
        int horse = fake.addWorldEntity("minecraft:horse", true);
        var temperature = listen(StriderTemperatureChangeEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("strider_temperature", new String[0], n(strider, 1)));
        assertTrue(temperature.get(0).isShivering());
        var spell = listen(EntitySpellCastEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_spell_cast", new String[] {"SUMMON_VEX"}, n(evoker)));
        assertEquals(org.bukkit.entity.Spellcaster.Spell.SUMMON_VEX, spell.get(0).getSpell());
        var anger = listen(PigZombieAngerEvent.class, e -> e.setNewAnger(77));
        double[] nums = n(piglin, 400);
        assertEquals(0, rich("pig_zombie_anger", new String[] {""}, nums));
        assertNull(anger.get(0).getTarget());
        assertEquals(77, nums[1]);
        var jump = listen(HorseJumpEvent.class, e -> e.setPower(0.5f));
        nums = n(horse, 1.0);
        assertEquals(0, rich("horse_jump", new String[0], nums));
        assertEquals(1, jump.size());
        assertEquals(0.5, nums[1], 1e-6);
    }

    @Test
    void villagerGossipUsesTheLiveVillagerAndRealWeights() {
        int id = fake.addWorldEntity("minecraft:villager", true);
        var villager = (org.bukkit.entity.Villager) MoreEvents.anyEntity(id);
        UUID player = UUID.randomUUID();
        var type = org.bukkit.entity.Villager.ReputationType.MAJOR_NEGATIVE;
        assertEquals(-5, type.getWeight());
        assertEquals(100, type.getMaxValue());
        fake.callAnswers.put("villager_gossip", new String[] {"20", "-5", "100"});
        assertEquals(-100, villager.getWeightedReputation(player, type));
        assertTrue(fake.extCalls.contains("villager_gossip " + id + " " + villager.getUniqueId()
                + " get " + player + " major_negative"));
        fake.callAnswers.put("villager_gossip", new String[] {"14", "-5", "100"});
        assertEquals(14, villager.getReputation(player, type));
        assertThrows(IllegalArgumentException.class, () -> villager.getReputation(null, type));
        assertThrows(IllegalArgumentException.class, () -> villager.setReputation(player, null, 4));
        var seen = listen(VillagerReputationChangeEvent.class, event -> event.setCancelled(true));
        villager.addReputation(player, type, Integer.MAX_VALUE);
        assertEquals(100, seen.getFirst().getNewValue());
        assertEquals(14, seen.getFirst().getOldValue());
        assertSame(org.bukkit.entity.Villager.ReputationEvent.UNSPECIFIED, seen.getFirst().getReason());
        assertTrue(fake.extCalls.stream().noneMatch(s -> s.contains(" commit ")));
        fake.callAnswers.put("villager_gossip", null);
        assertThrows(IllegalStateException.class, () -> villager.getReputation(player, type));
    }

    @Test
    void villagerCareerAndReputationEventsCarryTheirValues() {
        int villager = fake.addWorldEntity("minecraft:villager", true);
        FakeBackend.P p = join("trader");
        var career = listen(VillagerCareerChangeEvent.class, e -> e.setProfession(org.bukkit.entity.Villager.Profession.FARMER));
        double[] nums = n(villager, -1);
        assertEquals(0, rich("villager_career_change", new String[] {"EMPLOYED", "librarian"}, nums));
        assertEquals(VillagerCareerChangeEvent.ChangeReason.EMPLOYED, career.get(0).getReason());
        assertEquals(5, nums[1], "farmer is the sixth profession");
        var reputation = listen(VillagerReputationChangeEvent.class, e -> e.setNewValue(3));
        nums = n(villager, 0, 25, 200);
        assertEquals(0, rich("villager_reputation_change", new String[] {p.uuid.toString(), "VILLAGER_HURT", "MINOR_NEGATIVE"}, nums));
        assertEquals(org.bukkit.entity.Villager.ReputationType.MINOR_NEGATIVE, reputation.get(0).getReputationType());
        assertEquals(org.bukkit.entity.Villager.ReputationEvent.VILLAGER_HURT, reputation.get(0).getReason());
        assertEquals(200, reputation.get(0).getMaxValue());
        assertEquals(3, nums[2]);
        for (String reason : new String[]{"DECAY", "GOSSIP"}) {
            rich("villager_reputation_change", new String[]{p.uuid.toString(), reason, "TRADING"}, n(villager, 10, 8, 25));
            assertSame(reason.equals("DECAY") ? org.bukkit.entity.Villager.ReputationEvent.DECAY
                    : org.bukkit.entity.Villager.ReputationEvent.GOSSIP, reputation.getLast().getReason());
        }
    }

    @Test
    void blockInteractionsOfEntities() {
        int pig = fake.addWorldEntity("minecraft:pig", true);
        int dragon = fake.addWorldEntity("minecraft:ender_dragon", true);
        FakeBackend.P p = join("builder");
        var combust = listen(EntityCombustByBlockEvent.class, e -> e.setDuration(3));
        double[] nums = n(pig, 8, 1, 2, 3);
        assertEquals(0, rich("entity_combust_by_block", new String[] {""}, nums));
        assertEquals(3, nums[1]);
        assertEquals(2, combust.get(0).getCombuster().getY());
        var interact = listen(EntityInteractEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_interact", new String[0], n(pig, 4, 5, 6)));
        assertEquals(5, interact.get(0).getBlock().getY());
        var enter = listen(EntityEnterBlockEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_enter_block", new String[0], n(pig, 4, 5, 6)));
        assertEquals(6, enter.get(0).getBlock().getZ());
        var place = listen(EntityPlaceEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_place", new String[] {p.uuid.toString()}, n(pig, 1, 1, 2, 3, 1)));
        assertEquals(org.bukkit.block.BlockFace.UP, place.get(0).getBlockFace());
        assertEquals(org.bukkit.inventory.EquipmentSlot.OFF_HAND, place.get(0).getHand());
        var portal = listen(EntityCreatePortalEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_create_portal", new String[] {"ENDER"}, n(dragon, 1, 0, 64, 0, 0)));
        assertEquals(org.bukkit.PortalType.ENDER, portal.get(0).getPortalType());
        assertEquals(1, portal.get(0).getBlocks().size());
    }

    @Test
    void hotEventsAreAskedForOnlyWhileAListenerExists() {
        assertEquals(0, BlockEvents.interest() & (BlockEvents.EXHAUSTION | BlockEvents.KNOCKBACK | BlockEvents.ENTITY_INTERACT | BlockEvents.COMBUST_BLOCK));
        listen(EntityExhaustionEvent.class);
        listen(EntityKnockbackByEntityEvent.class);
        listen(EntityInteractEvent.class);
        listen(EntityCombustByBlockEvent.class);
        int mask = BlockEvents.interest();
        assertNotEquals(0, mask & BlockEvents.EXHAUSTION);
        assertNotEquals(0, mask & BlockEvents.KNOCKBACK);
        assertNotEquals(0, mask & BlockEvents.ENTITY_INTERACT);
        assertNotEquals(0, mask & BlockEvents.COMBUST_BLOCK);
    }
}
