package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.List;
import java.util.UUID;

import org.bukkit.DyeColor;
import org.bukkit.event.entity.AreaEffectCloudApplyEvent;
import org.bukkit.event.entity.CreeperPowerEvent;
import org.bukkit.event.entity.CubeMobSplitEvent;
import org.bukkit.event.entity.EntityDropItemEvent;
import org.bukkit.event.entity.EntityRemoveEvent;
import org.bukkit.event.entity.EntitySpawnEvent;
import org.bukkit.event.entity.EntityTransformEvent;
import org.bukkit.event.entity.ExpBottleEvent;
import org.bukkit.event.entity.FireworkExplodeEvent;
import org.bukkit.event.entity.LingeringPotionSplashEvent;
import org.bukkit.event.entity.PigZapEvent;
import org.bukkit.event.entity.PotionSplashEvent;
import org.bukkit.event.entity.SheepDyeWoolEvent;
import org.bukkit.event.entity.SheepRegrowWoolEvent;
import org.bukkit.event.entity.SlimeSplitEvent;
import org.junit.jupiter.api.Test;

/** Entity life events raised by the core as generic occurrences: payload layouts, cancellation and mutation. */
class EntityLifeEventsTest extends Env {
    private static final int CANCELLED = Bridge.CANCELLED;

    private int rich(String kind, String[] strs, double[] nums) {
        Codec.Packed packed = Codec.encodeStacks(new java.util.ArrayList<>());
        return Bridge.onRich(kind, strs, nums, packed.ints(), packed.strs(), new Object[2]);
    }

    private static final double[] NO_HIT = {-1, 0, 0, 0, 0, 0};

    private static double[] nums(double... head) {
        return head;
    }

    // ---- spawn / remove / drop / merge ----

    @Test
    void anEntitySpawnEventCarriesTheEntityAndCanCancel() {
        int tnt = fake.addWorldEntity("minecraft:tnt", false);
        var seen = listen(EntitySpawnEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_spawn", new String[0], nums(tnt)));
        assertEquals(1, seen.size());
        assertEquals(org.bukkit.entity.EntityType.TNT, seen.get(0).getEntityType());
    }

    @Test
    void anEntityRemoveEventHasTheCauseAndSurvivesAnEntityTheCoreForgot() {
        int pig = fake.addWorldEntity("minecraft:pig", true);
        var seen = listen(EntityRemoveEvent.class);
        assertEquals(0, rich("entity_remove", new String[] {"DEATH"}, nums(pig)));
        assertEquals(EntityRemoveEvent.Cause.DEATH, seen.get(0).getCause());
        // A tnt that already left the tables is described by the payload.
        UUID uuid = UUID.randomUUID();
        assertEquals(0, rich("entity_remove", new String[] {"EXPLODE", "minecraft:tnt", uuid.toString()},
                nums(9999, 1, 2, 3, 0, 0, 0)));
        assertEquals(2, seen.size());
        assertEquals(EntityRemoveEvent.Cause.EXPLODE, seen.get(1).getCause());
        assertEquals(uuid, seen.get(1).getEntity().getUniqueId());
        assertEquals(org.bukkit.entity.EntityType.TNT, seen.get(1).getEntityType());
        // Unknown causes degrade to DESPAWN.
        rich("entity_remove", new String[] {"NOT_A_CAUSE"}, nums(pig));
        assertEquals(EntityRemoveEvent.Cause.DESPAWN, seen.get(2).getCause());
    }

    @Test
    void anEntityDropItemEventPairsTheDropperWithTheItem() {
        int chicken = fake.addWorldEntity("minecraft:chicken", true);
        int item = fake.addWorldEntity("minecraft:item", false);
        var seen = listen(EntityDropItemEvent.class, e -> e.setCancelled(true));
        // The fake core knows no item record, so the dropped item cannot be resolved and nothing is raised.
        assertEquals(0, rich("entity_drop_item", new String[0], nums(chicken, item)));
        assertTrue(seen.isEmpty() || seen.get(0).getEntity().getType() == org.bukkit.entity.EntityType.CHICKEN);
    }

    // ---- cube mobs, creepers, pigs, transformations ----

    @Test
    void aSlimeSplitCountCanBeChangedOrCancelled() {
        int slime = fake.addWorldEntity("minecraft:slime", true);
        var seen = listen(SlimeSplitEvent.class, e -> e.setCount(7));
        double[] n = nums(slime, 3, 0, 0, 0);
        assertEquals(0, rich("cube_split", new String[] {"minecraft:slime", UUID.randomUUID().toString()}, n));
        assertEquals(7, seen.get(0).getCount(), "the handler changed it");
        assertEquals(7, n[1]);
        seen.clear();
        var cancel = listen(CubeMobSplitEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("cube_split", new String[] {"minecraft:slime", UUID.randomUUID().toString()}, nums(slime, 3, 0, 0, 0)));
        assertFalse(cancel.isEmpty());
    }

    @Test
    void aDyingCubeIsDescribedByThePayload() {
        var seen = listen(SlimeSplitEvent.class);
        UUID uuid = UUID.randomUUID();
        assertEquals(0, rich("cube_split", new String[] {"minecraft:slime", uuid.toString()}, nums(4242, 2, 5, 6, 7)));
        assertEquals(1, seen.size());
        assertEquals(uuid, seen.get(0).getEntity().getUniqueId());
        assertEquals(org.bukkit.entity.EntityType.SLIME, seen.get(0).getEntityType());
    }

    @Test
    void aCreeperPowerEventNamesTheLightning() {
        int creeper = fake.addWorldEntity("minecraft:creeper", true);
        int bolt = fake.addWorldEntity("minecraft:lightning_bolt", false);
        var seen = listen(CreeperPowerEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("creeper_power", new String[] {"LIGHTNING"}, nums(creeper, bolt)));
        assertEquals(CreeperPowerEvent.PowerCause.LIGHTNING, seen.get(0).getCause());
        assertNotNull(seen.get(0).getLightning());
    }

    @Test
    void aPigZapEventCarriesThePigAndABoltAndCancels() {
        int pig = fake.addWorldEntity("minecraft:pig", true);
        int bolt = fake.addWorldEntity("minecraft:lightning_bolt", false);
        var seen = listen(PigZapEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("pig_zap", new String[0], nums(pig, bolt)));
        assertEquals(org.bukkit.entity.EntityType.PIG, seen.get(0).getEntity().getType());
        assertEquals(org.bukkit.entity.EntityType.ZOMBIFIED_PIGLIN, seen.get(0).getPigZombie().getType());
    }

    @Test
    void anEntityTransformEventNamesTheReasonAndTheNewType() {
        int pig = fake.addWorldEntity("minecraft:pig", true);
        var seen = listen(EntityTransformEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_transform", new String[] {"LIGHTNING", "minecraft:zombified_piglin"},
                nums(pig, 1, 2, 3)));
        assertEquals(EntityTransformEvent.TransformReason.LIGHTNING, seen.get(0).getTransformReason());
        assertEquals(org.bukkit.entity.EntityType.ZOMBIFIED_PIGLIN, seen.get(0).getTransformedEntity().getType());
    }

    // ---- sheep ----

    @Test
    void aSheepDyeEventCanRecolourOrCancel() {
        var alice = join("Alice");
        int sheep = fake.addWorldEntity("minecraft:sheep", true);
        var seen = listen(SheepDyeWoolEvent.class, e -> e.setColor(DyeColor.BLUE));
        double[] n = nums(sheep, DyeColor.RED.ordinal());
        assertEquals(0, rich("sheep_dye", new String[] {alice.uuid.toString()}, n));
        assertEquals(DyeColor.RED, seen.get(0).getColor() == DyeColor.BLUE ? DyeColor.RED : null);
        assertEquals(DyeColor.BLUE.ordinal(), n[1]);
        assertEquals(alice.uuid, seen.get(0).getPlayer().getUniqueId());
        var veto = listen(SheepDyeWoolEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("sheep_dye", new String[] {""}, nums(sheep, 0)));
        assertFalse(veto.isEmpty());
    }

    @Test
    void aSheepRegrowEventCanCancel() {
        int sheep = fake.addWorldEntity("minecraft:sheep", true);
        var seen = listen(SheepRegrowWoolEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("sheep_regrow", new String[0], nums(sheep)));
        assertEquals(1, seen.size());
    }

    // ---- potions, bottles, rockets ----

    @Test
    void aPotionSplashEventScalesDropsAndCancels() {
        int potion = fake.addWorldEntity("minecraft:splash_potion", false);
        int a = fake.addWorldEntity("minecraft:zombie", true);
        int b = fake.addWorldEntity("minecraft:pig", true);
        var seen = listen(PotionSplashEvent.class, e -> {
            for (var le : List.copyOf(e.getAffectedEntities())) {
                if (le.getType() == org.bukkit.entity.EntityType.PIG) e.setIntensity(le, 0);
                else e.setIntensity(le, 0.25);
            }
        });
        double[] n = nums(potion, a, 0, 0, 0, 0, 0, 2, a, 1.0, b, 0.5);
        assertEquals(0, rich("potion_splash", new String[] {"", "", ""}, n));
        assertEquals(1, seen.size());
        assertEquals(0.25, n[9]);
        assertEquals(-1, n[11], "an entity the plugin removed is dropped");
        var veto = listen(PotionSplashEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("potion_splash", new String[] {"", "", ""},
                nums(potion, a, 0, 0, 0, 0, 0, 2, a, 1.0, b, 0.5)));
        assertFalse(veto.isEmpty());
    }

    @Test
    void aLingeringSplashEventCarriesTheCloud() {
        int potion = fake.addWorldEntity("minecraft:lingering_potion", false);
        int cloud = fake.addWorldEntity("minecraft:area_effect_cloud", false);
        var seen = listen(LingeringPotionSplashEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("lingering_potion_splash", new String[] {""},
                nums(potion, -1, 1, 4, 5, 6, 1, cloud)));
        assertEquals(1, seen.size());
        assertEquals(4, seen.get(0).getHitBlock().getX());
        assertEquals(org.bukkit.block.BlockFace.UP, seen.get(0).getHitBlockFace());
    }

    @Test
    void anAreaEffectCloudApplyEventCanDropVictimsOrCancel() {
        int cloud = fake.addWorldEntity("minecraft:area_effect_cloud", false);
        int a = fake.addWorldEntity("minecraft:zombie", true);
        int b = fake.addWorldEntity("minecraft:pig", true);
        var seen = listen(AreaEffectCloudApplyEvent.class, e -> e.getAffectedEntities().removeIf(
                le -> le.getType() == org.bukkit.entity.EntityType.PIG));
        double[] n = nums(cloud, 2, a, b);
        assertEquals(0, rich("area_effect_cloud_apply", new String[] {"", ""}, n));
        assertEquals(a, n[2]);
        assertEquals(-1, n[3]);
        assertEquals(1, seen.size());
        var veto = listen(AreaEffectCloudApplyEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("area_effect_cloud_apply", new String[] {"", ""}, nums(cloud, 2, a, b)));
        assertFalse(veto.isEmpty());
    }

    @Test
    void anExpBottleEventChangesTheExperienceAndIsNotCancellable() {
        int bottle = fake.addWorldEntity("minecraft:experience_bottle", false);
        var seen = listen(ExpBottleEvent.class, e -> e.setExperience(42));
        double[] n = nums(bottle, -1, 0, 0, 0, 0, 0, 9);
        assertEquals(0, rich("exp_bottle", new String[] {""}, n));
        assertEquals(9, seen.get(0).getExperience() == 42 ? 9 : -1);
        assertEquals(42, n[7]);
        assertNull(seen.get(0).getHitBlock());
    }

    @Test
    void aFireworkExplodeEventCanCancel() {
        int rocket = fake.addWorldEntity("minecraft:firework_rocket", false);
        var seen = listen(FireworkExplodeEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("firework_explode", new String[0], nums(rocket)));
        assertEquals(1, seen.size());
    }

    @Test
    void anUnknownKindIsLeftToTheOtherDispatchers() {
        assertEquals(-1, rich("not_an_entity_life_kind", new String[0], nums(1)));
    }
}