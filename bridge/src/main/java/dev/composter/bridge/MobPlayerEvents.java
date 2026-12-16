package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

import org.bukkit.NamespacedKey;
import org.bukkit.PortalType;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.block.BlockState;
import org.bukkit.entity.AbstractArrow;
import org.bukkit.entity.AbstractHorse;
import org.bukkit.entity.Animals;
import org.bukkit.entity.EnderDragon;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Fish;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Piglin;
import org.bukkit.entity.PigZombie;
import org.bukkit.entity.Player;
import org.bukkit.entity.Spellcaster;
import org.bukkit.entity.Strider;
import org.bukkit.entity.Villager;
import org.bukkit.event.entity.EntityEnterBlockEvent;
import org.bukkit.event.entity.EntityExhaustionEvent;
import org.bukkit.event.entity.EntityKnockbackEvent;
import org.bukkit.event.entity.EntityUnleashEvent;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;
import org.bukkit.util.Vector;

import dev.composter.bridge.Dto.Pos;
import dev.composter.bridge.Dto.Vel;
import dev.composter.bridge.Dto.WorldEntityInfo;

/**
 * Core occurrences about mobs and the player's dealings with them ({@code Event::Occurrence}), reached through
 * {@code EntityLifeEvents.rich}. Layouts ({@code strs}; {@code nums}, in/out; {@code stacks}):
 * <pre>
 * entity_exhaustion          [reason, player uuid]; [amount (in/out)]
 * entity_knockback           [cause, target player uuid or "", source player uuid or ""];
 *                            [target id, force, raw x y z, final x y z (in/out)]
 * dragon_change_phase        []; [dragon id, current phase id, new phase id (in/out)]
 * entity_love_mode           [player uuid]; [mob id, ticks (in/out)]
 * player_leash               [player uuid]; [mob id, hand]
 * player_unleash             [player uuid]; [mob id, hand]
 * entity_unleash             [reason]; [mob id]
 * piglin_barter              []; [piglin id]; stacks [input, outcome...] (in/out)
 * player_bucket_entity       [player uuid]; [mob id, hand]; stacks [original bucket, entity bucket]
 * player_pickup_arrow        [player uuid, arrow type, arrow uuid]; [x y z vx vy vz]; stacks [arrow item]
 * player_egg_throw           [player uuid, egg uuid, hatching type names...]; [hatching, hatches, type index (out),
 *                            x y z vx vy vz]
 * strider_temperature        []; [strider id, shivering]
 * villager_career_change     [reason, profession]; [villager id, profession index (out)]
 * villager_reputation_change [player uuid, reputation event, reputation type]; [villager id, old, new (in/out), max]
 * entity_spell_cast          [spell]; [illager id]
 * pig_zombie_anger           [target player uuid or ""]; [piglin id, anger ticks (in/out)]
 * horse_jump                 []; [horse id, power (in/out)]
 * entity_combust_by_block    [player uuid or ""]; [entity id, seconds (in/out), x y z]
 * entity_interact            []; [entity id, x y z]
 * entity_enter_block         []; [entity id, x y z]
 * entity_place               [player uuid]; [entity id, hand, x y z, face]
 * entity_create_portal       [portal type]; [entity id, count, (x y z state)...]
 * </pre>
 */
final class MobPlayerEvents {
    private MobPlayerEvents() {}

    private static final int CANCELLED = Events.CANCELLED;
    private static final BlockFace[] FACES = {BlockFace.DOWN, BlockFace.UP, BlockFace.NORTH, BlockFace.SOUTH, BlockFace.WEST, BlockFace.EAST};
    /** The phases in the order of the vanilla {@code EnderDragonPhase} ids. */
    private static final EnderDragon.Phase[] PHASES = {
        EnderDragon.Phase.CIRCLING, EnderDragon.Phase.STRAFING, EnderDragon.Phase.FLY_TO_PORTAL,
        EnderDragon.Phase.LAND_ON_PORTAL, EnderDragon.Phase.LEAVE_PORTAL, EnderDragon.Phase.BREATH_ATTACK,
        EnderDragon.Phase.SEARCH_FOR_BREATH_ATTACK_TARGET, EnderDragon.Phase.ROAR_BEFORE_ATTACK,
        EnderDragon.Phase.CHARGE_PLAYER, EnderDragon.Phase.DYING, EnderDragon.Phase.HOVER};
    /** The villager professions in the order of the core's {@code Profession}. */
    private static final String[] PROFESSIONS = {
        "none", "armorer", "butcher", "cartographer", "cleric", "farmer", "fisherman", "fletcher", "leatherworker",
        "librarian", "mason", "nitwit", "shepherd", "toolsmith", "weaponsmith"};

    private static McsServer s() {
        return Events.s();
    }

    static int rich(String kind, String[] strs, double[] n, List<Dto.Stack> stacks, Object[] output) {
        return switch (kind) {
            case "entity_exhaustion" -> exhaustion(strs, n);
            case "entity_knockback" -> knockback(strs, n);
            case "dragon_change_phase" -> dragonPhase(n);
            case "entity_love_mode" -> loveMode(strs, n);
            case "player_leash" -> leash(strs, n);
            case "player_unleash" -> unleash(strs, n);
            case "entity_unleash" -> entityUnleash(strs, n);
            case "piglin_barter" -> barter(n, stacks, output);
            case "player_bucket_entity" -> bucketEntity(strs, n, stacks);
            case "player_pickup_arrow" -> pickupArrow(strs, n, stacks);
            case "player_egg_throw" -> eggThrow(strs, n);
            case "strider_temperature" -> strider(n);
            case "villager_career_change" -> careerChange(strs, n);
            case "villager_reputation_change" -> reputationChange(strs, n);
            case "entity_spell_cast" -> spellCast(strs, n);
            case "pig_zombie_anger" -> pigZombieAnger(strs, n);
            case "horse_jump" -> horseJump(n);
            case "entity_combust_by_block" -> combustByBlock(strs, n);
            case "entity_interact" -> interact(n);
            case "entity_enter_block" -> enterBlock(n);
            case "entity_place" -> place(strs, n);
            case "entity_create_portal" -> createPortal(strs, n);
            default -> BehaviourEvents.rich(kind, strs, n);
        };
    }

    // ---- helpers ----

    /** A player (by uuid text) or any other entity of the core (by id; dropped items included). */
    private static Entity entity(String uuid, int id) {
        if (uuid != null && !uuid.isEmpty()) return Events.player(uuid);
        Dto.EntityInfo item = Events.core().entity(id);
        if (item != null && item.kind() == Dto.EntityInfo.KIND_ITEM) return new McsItem(s(), item);
        return MoreEvents.anyEntity(id);
    }

    /** An entity that is out of the core's tables while it is being ticked (a projectile), from its payload. */
    private static Entity described(int id, String type, String uuid, double[] n, int at) {
        WorldEntityInfo info = new WorldEntityInfo(id, UUID.fromString(uuid), type, new Pos(n[at], n[at + 1], n[at + 2]),
                new Vel(n[at + 3], n[at + 4], n[at + 5]), -1, -1, 0, 0.5, 0.5);
        return Entities.wrap(s(), info, 0);
    }

    private static Block block(double x, double y, double z) {
        return new McsBlock(s().world(), (int) x, (int) y, (int) z);
    }

    private static EquipmentSlot hand(double h) {
        return h == 0 ? EquipmentSlot.HAND : EquipmentSlot.OFF_HAND;
    }

    private static <E extends Enum<E>> E enumOf(Class<E> type, String name, E fallback) {
        try {
            return Enum.valueOf(type, name);
        } catch (IllegalArgumentException e) {
            return fallback;
        }
    }

    private static int result(boolean cancelled) {
        return cancelled ? CANCELLED : 0;
    }

    // ---- player ----

    private static int exhaustion(String[] strs, double[] n) {
        EntityExhaustionEvent ev = new EntityExhaustionEvent(Events.player(strs[1]),
                enumOf(EntityExhaustionEvent.ExhaustionReason.class, strs[0], EntityExhaustionEvent.ExhaustionReason.UNKNOWN), (float) n[0]);
        Events.call(ev);
        n[0] = ev.getExhaustion();
        return result(ev.isCancelled());
    }

    private static int knockback(String[] strs, double[] n) {
        if (!(entity(strs[1], (int) n[0]) instanceof LivingEntity target)) return 0;
        EntityKnockbackEvent.KnockbackCause cause = enumOf(EntityKnockbackEvent.KnockbackCause.class, strs[0],
                EntityKnockbackEvent.KnockbackCause.UNKNOWN);
        Vector raw = new Vector(n[2], n[3], n[4]);
        Vector result = new Vector(n[5], n[6], n[7]);
        EntityKnockbackEvent ev = strs[2].isEmpty()
                ? new EntityKnockbackEvent(target, cause, n[1], raw, result)
                : new org.bukkit.event.entity.EntityKnockbackByEntityEvent(target, Events.player(strs[2]), cause, n[1], raw, result);
        Events.call(ev);
        Vector out = ev.getFinalKnockback();
        n[5] = out.getX();
        n[6] = out.getY();
        n[7] = out.getZ();
        return result(ev.isCancelled());
    }

    private static int dragonPhase(double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof EnderDragon dragon)) return 0;
        int current = (int) n[1], next = (int) n[2];
        if (current < 0 || current >= PHASES.length || next < 0 || next >= PHASES.length) return 0;
        org.bukkit.event.entity.EnderDragonChangePhaseEvent ev =
                new org.bukkit.event.entity.EnderDragonChangePhaseEvent(dragon, PHASES[current], PHASES[next]);
        Events.call(ev);
        EnderDragon.Phase chosen = ev.getNewPhase();
        for (int i = 0; i < PHASES.length; i++) {
            if (PHASES[i] == chosen) n[2] = i;
        }
        return result(ev.isCancelled());
    }

    private static int loveMode(String[] strs, double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof Animals animal)) return 0;
        org.bukkit.event.entity.EntityEnterLoveModeEvent ev =
                new org.bukkit.event.entity.EntityEnterLoveModeEvent(animal, Events.player(strs[0]), (int) n[1]);
        Events.call(ev);
        n[1] = ev.getTicksInLove();
        return result(ev.isCancelled());
    }

    private static int leash(String[] strs, double[] n) {
        Entity mob = MoreEvents.anyEntity((int) n[0]);
        if (mob == null) return 0;
        Player player = Events.player(strs[0]);
        org.bukkit.event.entity.PlayerLeashEntityEvent ev = new org.bukkit.event.entity.PlayerLeashEntityEvent(mob, player, player, hand(n[1]));
        Events.call(ev);
        return result(ev.isCancelled());
    }

    private static int unleash(String[] strs, double[] n) {
        Entity mob = MoreEvents.anyEntity((int) n[0]);
        if (mob == null) return 0;
        org.bukkit.event.player.PlayerUnleashEntityEvent ev =
                new org.bukkit.event.player.PlayerUnleashEntityEvent(mob, Events.player(strs[0]), hand(n[1]));
        Events.call(ev);
        return result(ev.isCancelled());
    }

    private static int entityUnleash(String[] strs, double[] n) {
        Entity mob = MoreEvents.anyEntity((int) n[0]);
        if (mob == null) return 0;
        Events.call(new EntityUnleashEvent(mob, enumOf(EntityUnleashEvent.UnleashReason.class, strs[0], EntityUnleashEvent.UnleashReason.UNKNOWN)));
        return 0;
    }

    private static int barter(double[] n, List<Dto.Stack> stacks, Object[] output) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof Piglin piglin) || stacks.isEmpty()) return 0;
        List<ItemStack> outcome = new ArrayList<>();
        for (int i = 1; i < stacks.size(); i++) outcome.add(Items.fromDto(stacks.get(i)));
        org.bukkit.event.entity.PiglinBarterEvent ev =
                new org.bukkit.event.entity.PiglinBarterEvent(piglin, Items.fromDto(stacks.get(0)), outcome);
        Events.call(ev);
        List<Dto.Stack> back = new ArrayList<>();
        back.add(stacks.get(0));
        for (ItemStack item : ev.getOutcome()) {
            if (item != null && item.getAmount() > 0 && !item.getType().isAir()) back.add(Items.toDto(item));
        }
        Codec.Packed packed = Codec.encodeStacks(back);
        output[0] = packed.ints();
        output[1] = packed.strs();
        return result(ev.isCancelled());
    }

    private static int bucketEntity(String[] strs, double[] n, List<Dto.Stack> stacks) {
        Entity mob = MoreEvents.anyEntity((int) n[0]);
        if (mob == null || stacks.size() < 2) return 0;
        Player player = Events.player(strs[0]);
        ItemStack original = Items.fromDto(stacks.get(0)), bucket = Items.fromDto(stacks.get(1));
        org.bukkit.event.player.PlayerBucketEntityEvent ev = mob instanceof Fish fish
                ? new org.bukkit.event.player.PlayerBucketFishEvent(player, fish, original, bucket, hand(n[1]))
                : new org.bukkit.event.player.PlayerBucketEntityEvent(player, mob, original, bucket, hand(n[1]));
        Events.call(ev);
        return result(ev.isCancelled());
    }

    private static int pickupArrow(String[] strs, double[] n, List<Dto.Stack> stacks) {
        if (!(described(-1, strs[1], strs[2], n, 0) instanceof AbstractArrow arrow) || stacks.isEmpty()) return 0;
        Entity item = McsItem.detached(s(), stacks.get(0), new Pos(n[0], n[1], n[2]), 0);
        @SuppressWarnings("deprecation")
        org.bukkit.event.player.PlayerPickupArrowEvent ev =
                new org.bukkit.event.player.PlayerPickupArrowEvent(Events.player(strs[0]), (org.bukkit.entity.Item) item, arrow);
        Events.call(ev);
        return result(ev.isCancelled());
    }

    private static int eggThrow(String[] strs, double[] n) {
        if (!(described(-1, "minecraft:egg", strs[1], n, 3) instanceof org.bukkit.entity.Egg egg)) return 0;
        EntityType chicken = EntityType.CHICKEN;
        org.bukkit.event.player.PlayerEggThrowEvent ev = new org.bukkit.event.player.PlayerEggThrowEvent(
                Events.player(strs[0]), egg, n[0] != 0, (byte) n[1], chicken);
        Events.call(ev);
        n[0] = ev.isHatching() ? 1 : 0;
        n[1] = ev.getNumHatches();
        String chosen = ev.getHatchingType().getKey().toString();
        for (int i = 2; i < strs.length; i++) {
            if (strs[i].equals(chosen)) n[2] = i - 2;
        }
        return 0;
    }

    // ---- mobs ----

    private static int strider(double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof Strider strider)) return 0;
        org.bukkit.event.entity.StriderTemperatureChangeEvent ev =
                new org.bukkit.event.entity.StriderTemperatureChangeEvent(strider, n[1] != 0);
        Events.call(ev);
        return result(ev.isCancelled());
    }

    private static int careerChange(String[] strs, double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof Villager villager)) return 0;
        Villager.Profession profession = profession(strs[1]);
        if (profession == null) return 0;
        org.bukkit.event.entity.VillagerCareerChangeEvent ev = new org.bukkit.event.entity.VillagerCareerChangeEvent(villager, profession,
                enumOf(org.bukkit.event.entity.VillagerCareerChangeEvent.ChangeReason.class, strs[0],
                        org.bukkit.event.entity.VillagerCareerChangeEvent.ChangeReason.EMPLOYED));
        Events.call(ev);
        String chosen = ev.getProfession().getKey().getKey();
        for (int i = 0; i < PROFESSIONS.length; i++) {
            if (PROFESSIONS[i].equals(chosen)) n[1] = i;
        }
        return result(ev.isCancelled());
    }

    private static Villager.Profession profession(String name) {
        return org.bukkit.Registry.VILLAGER_PROFESSION.get(NamespacedKey.minecraft(name));
    }

    private static int reputationChange(String[] strs, double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof Villager villager)) return 0;
        org.bukkit.event.entity.VillagerReputationChangeEvent ev = new org.bukkit.event.entity.VillagerReputationChangeEvent(villager,
                UUID.fromString(strs[0]), reputationEvent(strs[1]),
                reputationType(strs[2]), (int) n[1], (int) n[2], (int) n[3]);
        Events.call(ev);
        n[2] = ev.getNewValue();
        return result(ev.isCancelled());
    }

    private static Villager.ReputationEvent reputationEvent(String name) {
        return switch (name) {
            case "TRADE" -> Villager.ReputationEvent.TRADE;
            case "DECAY" -> Villager.ReputationEvent.DECAY;
            case "GOSSIP" -> Villager.ReputationEvent.GOSSIP;
            case "GOLEM_KILLED" -> Villager.ReputationEvent.GOLEM_KILLED;
            case "VILLAGER_HURT" -> Villager.ReputationEvent.VILLAGER_HURT;
            case "VILLAGER_KILLED" -> Villager.ReputationEvent.VILLAGER_KILLED;
            case "ZOMBIE_VILLAGER_CURED" -> Villager.ReputationEvent.ZOMBIE_VILLAGER_CURED;
            default -> Villager.ReputationEvent.UNSPECIFIED;
        };
    }

    private static Villager.ReputationType reputationType(String name) {
        return switch (name) {
            case "MAJOR_NEGATIVE" -> Villager.ReputationType.MAJOR_NEGATIVE;
            case "MINOR_NEGATIVE" -> Villager.ReputationType.MINOR_NEGATIVE;
            case "MINOR_POSITIVE" -> Villager.ReputationType.MINOR_POSITIVE;
            case "MAJOR_POSITIVE" -> Villager.ReputationType.MAJOR_POSITIVE;
            default -> Villager.ReputationType.TRADING;
        };
    }

    private static int spellCast(String[] strs, double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof Spellcaster caster)) return 0;
        org.bukkit.event.entity.EntitySpellCastEvent ev = new org.bukkit.event.entity.EntitySpellCastEvent(caster,
                enumOf(Spellcaster.Spell.class, strs[0], Spellcaster.Spell.NONE));
        Events.call(ev);
        return result(ev.isCancelled());
    }

    private static int pigZombieAnger(String[] strs, double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof PigZombie piglin)) return 0;
        Entity target = strs[0].isEmpty() ? null : Events.player(strs[0]);
        org.bukkit.event.entity.PigZombieAngerEvent ev = new org.bukkit.event.entity.PigZombieAngerEvent(piglin, target, (int) n[1]);
        Events.call(ev);
        n[1] = ev.getNewAnger();
        return result(ev.isCancelled());
    }

    private static int horseJump(double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof AbstractHorse horse)) return 0;
        org.bukkit.event.entity.HorseJumpEvent ev = new org.bukkit.event.entity.HorseJumpEvent(horse, (float) n[1]);
        Events.call(ev);
        n[1] = ev.getPower();
        return result(ev.isCancelled());
    }

    private static int combustByBlock(String[] strs, double[] n) {
        Entity e = entity(strs[0], (int) n[0]);
        if (e == null) return 0;
        org.bukkit.event.entity.EntityCombustByBlockEvent ev =
                new org.bukkit.event.entity.EntityCombustByBlockEvent(block(n[2], n[3], n[4]), e, (float) n[1]);
        Events.call(ev);
        n[1] = ev.getDuration();
        return result(ev.isCancelled());
    }

    private static int interact(double[] n) {
        Entity e = entity("", (int) n[0]);
        if (e == null) return 0;
        org.bukkit.event.entity.EntityInteractEvent ev = new org.bukkit.event.entity.EntityInteractEvent(e, block(n[1], n[2], n[3]));
        Events.call(ev);
        return result(ev.isCancelled());
    }

    private static int enterBlock(double[] n) {
        Entity e = entity("", (int) n[0]);
        if (e == null) return 0;
        EntityEnterBlockEvent ev = new EntityEnterBlockEvent(e, block(n[1], n[2], n[3]));
        Events.call(ev);
        return result(ev.isCancelled());
    }

    private static int place(String[] strs, double[] n) {
        Entity e = MoreEvents.anyEntity((int) n[0]);
        if (e == null) return 0;
        org.bukkit.event.entity.EntityPlaceEvent ev = new org.bukkit.event.entity.EntityPlaceEvent(e, Events.player(strs[0]),
                block(n[2], n[3], n[4]), FACES[Math.max(0, Math.min(5, (int) n[5]))], hand(n[1]));
        Events.call(ev);
        return result(ev.isCancelled());
    }

    private static int createPortal(String[] strs, double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof LivingEntity living)) return 0;
        List<BlockState> states = new ArrayList<>();
        int count = (int) n[1];
        for (int i = 0; i < count; i++) {
            int at = 2 + i * 4;
            states.add(new McsBlockState((McsBlock) block(n[at], n[at + 1], n[at + 2]), (int) n[at + 3]));
        }
        org.bukkit.event.entity.EntityCreatePortalEvent ev = new org.bukkit.event.entity.EntityCreatePortalEvent(living, states,
                enumOf(PortalType.class, strs[0], PortalType.CUSTOM));
        Events.call(ev);
        return result(ev.isCancelled());
    }
}
