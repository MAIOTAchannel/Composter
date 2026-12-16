package dev.composter.bridge;

import java.util.UUID;

import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.entity.Entity;
import org.bukkit.entity.FishHook;
import org.bukkit.event.player.PlayerBedEnterEvent;
import org.bukkit.event.player.PlayerFishEvent;
import org.bukkit.event.player.PlayerTeleportEvent.TeleportCause;
import org.bukkit.inventory.ItemStack;

import dev.composter.bridge.Dto.Pos;

/** Core events that carry strings, numbers and one stack ({@code Bridge.onRich}). */
final class RichEvents {
    private RichEvents() {}

    private static final BlockFace[] FACES = {BlockFace.DOWN, BlockFace.UP, BlockFace.NORTH, BlockFace.SOUTH, BlockFace.WEST, BlockFace.EAST};
    private static final PlayerFishEvent.State[] FISH_STATES = {PlayerFishEvent.State.FISHING, PlayerFishEvent.State.BITE,
            PlayerFishEvent.State.CAUGHT_FISH, PlayerFishEvent.State.CAUGHT_ENTITY, PlayerFishEvent.State.IN_GROUND,
            PlayerFishEvent.State.FAILED_ATTEMPT, PlayerFishEvent.State.REEL_IN};
    private static final PlayerBedEnterEvent.BedEnterResult[] BED_RESULTS = {PlayerBedEnterEvent.BedEnterResult.OK,
            PlayerBedEnterEvent.BedEnterResult.NOT_POSSIBLE_HERE, PlayerBedEnterEvent.BedEnterResult.NOT_POSSIBLE_NOW,
            PlayerBedEnterEvent.BedEnterResult.TOO_FAR_AWAY, PlayerBedEnterEvent.BedEnterResult.NOT_SAFE,
            PlayerBedEnterEvent.BedEnterResult.OTHER_PROBLEM};
    private static final TeleportCause[] CAUSES = {TeleportCause.COMMAND, TeleportCause.ENDER_PEARL, TeleportCause.END_GATEWAY,
            TeleportCause.SPECTATE, TeleportCause.PLUGIN};

    private static McsServer s() {
        return Events.s();
    }

    /**
     * Layouts ({@code strs}; {@code nums}, in/out):
     * <pre>
     * bed_enter         [uuid]; [x, y, z, result, use bed out (-1 default, 0 deny, 1 allow)]
     * fish              [uuid]; [state, hook id, exp (in/out), entity id or -1]; stack: the caught item
     * teleport          [uuid]; [cause, from dim, to dim, fx, fy, fz, tx, ty, tz (in/out)]
     * kick              [uuid, reason (in/out)]
     * world_save        []; [dimension]
     * bucket            [uuid]; [fill, x, y, z, face, bucket item, bucket count]; stack: the result (in/out)
     * advancement_done  [uuid, advancement id]
     * advancement_criterion [uuid, advancement id, criterion]
     * recipe_discover   [uuid, recipe id]
     * raid              [players csv, heroes csv]; [kind (0 trigger, 1 wave, 2 finish, 3 stop), id, cx, cy, cz, omen, status,
     *                   spawned groups, total groups, active ticks, started, health, stop reason, leader id or -1, raiders n,
     *                   wave n, raider ids..., wave ids...]
     * spawner_spawn     []; [entity id, spawner x, y, z]
     * </pre>
     */
    static int rich(String kind, String[] strs, double[] n, int[] ints, String[] stackStrs, Object[] output) {
        return switch (kind) {
            case "bed_enter" -> bedEnter(strs, n);
            case "fish" -> fish(strs, n, Codec.decodeStack(ints, stackStrs));
            case "teleport" -> teleport(strs, n);
            case "kick" -> kick(strs);
            case "world_save" -> {
                Events.call(new org.bukkit.event.world.WorldSaveEvent(s().world((int) n[0])));
                if ((int) n[0] == 0) s().savePdc();
                yield 0;
            }
            case "bucket" -> bucket(strs, n, Codec.decodeStack(ints, stackStrs), output);
            case "advancement_done" -> {
                var adv = McsAdvancement.find(s(), strs[1]);
                if (adv != null) Events.call(new org.bukkit.event.player.PlayerAdvancementDoneEvent(Events.player(strs[0]), adv));
                yield 0;
            }
            case "advancement_criterion" -> {
                var adv = McsAdvancement.find(s(), strs[1]);
                if (adv == null) yield 0;
                var e = new org.bukkit.event.player.PlayerAdvancementCriterionGrantEvent(Events.player(strs[0]), adv, strs[2]);
                Events.call(e);
                yield e.isCancelled() ? Events.CANCELLED : 0;
            }
            case "recipe_discover" -> {
                NamespacedKey key = NamespacedKey.fromString(strs[1]);
                if (key == null) yield 0;
                var e = new org.bukkit.event.player.PlayerRecipeDiscoverEvent(Events.player(strs[0]), key);
                Events.call(e);
                yield e.isCancelled() ? Events.CANCELLED : 0;
            }
            case "raid" -> raid(strs, n);
            case "spawner_spawn" -> spawnerSpawn(n);
            default -> GameplayEvents.rich(kind, strs, n, ints, stackStrs, output);
        };
    }

    private static final org.bukkit.event.raid.RaidStopEvent.Reason[] STOP_REASONS = {
            org.bukkit.event.raid.RaidStopEvent.Reason.PEACE, org.bukkit.event.raid.RaidStopEvent.Reason.TIMEOUT,
            org.bukkit.event.raid.RaidStopEvent.Reason.FINISHED, org.bukkit.event.raid.RaidStopEvent.Reason.UNSPAWNABLE,
            org.bukkit.event.raid.RaidStopEvent.Reason.NOT_IN_VILLAGE, org.bukkit.event.raid.RaidStopEvent.Reason.PLUGIN};

    private static java.util.List<java.util.UUID> uuids(String csv) {
        java.util.List<java.util.UUID> out = new java.util.ArrayList<>();
        for (String part : csv.split(",")) if (!part.isEmpty()) out.add(java.util.UUID.fromString(part));
        return out;
    }

    private static int[] ids(double[] n, int from, int count) {
        int[] out = new int[count];
        for (int i = 0; i < count; i++) out[i] = (int) n[from + i];
        return out;
    }

    private static int raid(String[] strs, double[] n) {
        int nRaiders = (int) n[14];
        int nWave = (int) n[15];
        java.util.Set<java.util.UUID> heroes = new java.util.LinkedHashSet<>(uuids(strs[1]));
        McsRaid raid = new McsRaid(s(), (int) n[1], n, heroes, ids(n, 16, nRaiders));
        org.bukkit.World world = s().world();
        switch ((int) n[0]) {
            case 0 -> {
                java.util.List<java.util.UUID> who = uuids(strs[0]);
                McsPlayer p = who.isEmpty() ? null : s().playerFor(who.get(0));
                if (p == null) return 0;
                var e = new org.bukkit.event.raid.RaidTriggerEvent(raid, world, p);
                Events.call(e);
                return e.isCancelled() ? Events.CANCELLED : 0;
            }
            case 1 -> {
                java.util.List<org.bukkit.entity.Raider> wave = McsRaid.raiders(ids(n, 16 + nRaiders, nWave));
                org.bukkit.entity.Raider leader = null;
                if (n[13] >= 0) {
                    for (org.bukkit.entity.Raider r : McsRaid.raiders(new int[] {(int) n[13]})) leader = r;
                }
                if (leader == null && !wave.isEmpty()) leader = wave.get(0);
                if (leader != null) Events.call(new org.bukkit.event.raid.RaidSpawnWaveEvent(raid, world, leader, wave));
                return 0;
            }
            case 2 -> {
                java.util.List<org.bukkit.entity.Player> winners = new java.util.ArrayList<>();
                for (java.util.UUID id : uuids(strs[0])) {
                    McsPlayer p = s().playerFor(id);
                    if (p != null) winners.add(p);
                }
                Events.call(new org.bukkit.event.raid.RaidFinishEvent(raid, world, winners));
                return 0;
            }
            default -> {
                Events.call(new org.bukkit.event.raid.RaidStopEvent(raid, world, STOP_REASONS[Math.max(0, (int) n[12])]));
                return 0;
            }
        }
    }

    /**
     * The spawner as a {@code CreatureSpawner}: what {@code BlockState} offers comes from a snapshot of the block, the
     * spawner-specific settings are not readable through the core and throw.
     */
    private static org.bukkit.block.CreatureSpawner spawnerState(double[] n) {
        McsBlock block = new McsBlock(s().world(), (int) n[1], (int) n[2], (int) n[3]);
        return (org.bukkit.block.CreatureSpawner) block.getState();
    }

    private static int spawnerSpawn(double[] n) {
        Dto.WorldEntityInfo info = s().core().worldEntity((int) n[0]);
        Entity entity = info == null ? null : Entities.wrap(s(), info, 0);
        if (entity == null) return 0;
        var e = new org.bukkit.event.entity.SpawnerSpawnEvent(entity, spawnerState(new double[] {n[0], n[1], n[2], n[3]}));
        Events.call(e);
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int bedEnter(String[] strs, double[] n) {
        Block bed = s().world().getBlockAt((int) n[0], (int) n[1], (int) n[2]);
        PlayerBedEnterEvent e = new PlayerBedEnterEvent(Events.player(strs[0]), bed, BED_RESULTS[(int) n[3]]);
        Events.call(e);
        n[4] = switch (e.useBed()) {
            case ALLOW -> 1;
            case DENY -> 0;
            default -> -1;
        };
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int fish(String[] strs, double[] n, Dto.Stack caught) {
        McsPlayer p = Events.player(strs[0]);
        int hookId = (int) n[1];
        Entity hook = null;
        Dto.WorldEntityInfo info = hookId > 0 ? s().core().worldEntity(hookId) : null;
        if (info != null) hook = Entities.wrap(s(), info, 0);
        if (!(hook instanceof FishHook)) {
            Location l = p.getEyeLocation();
            hook = Entities.detached(s(), "minecraft:fishing_bobber", new Pos(l.getX(), l.getY(), l.getZ()), false);
        }
        Entity target = null;
        if (caught != null) {
            Location l = p.getLocation();
            target = McsItem.detached(s(), caught, new Pos(l.getX(), l.getY(), l.getZ()));
        } else if (n[3] >= 0) {
            Dto.WorldEntityInfo hit = s().core().worldEntity((int) n[3]);
            if (hit != null) target = Entities.wrap(s(), hit, 0);
        }
        PlayerFishEvent e = new PlayerFishEvent(p, target, (FishHook) hook, FISH_STATES[(int) n[0]]);
        e.setExpToDrop((int) n[2]);
        Events.call(e);
        n[2] = e.getExpToDrop();
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int teleport(String[] strs, double[] n) {
        McsPlayer p = Events.player(strs[0]);
        Location from = new Location(s().world((int) n[1]), n[3], n[4], n[5], p.getLocation().getYaw(), p.getLocation().getPitch());
        Location to = new Location(s().world((int) n[2]), n[6], n[7], n[8], from.getYaw(), from.getPitch());
        org.bukkit.event.player.PlayerTeleportEvent e = new org.bukkit.event.player.PlayerTeleportEvent(p, from, to, CAUSES[(int) n[0]]);
        Events.call(e);
        Location dest = e.getTo();
        if (dest != null) {
            n[6] = dest.getX();
            n[7] = dest.getY();
            n[8] = dest.getZ();
        }
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int kick(String[] strs) {
        McsPlayer p = Events.player(strs[0]);
        org.bukkit.event.player.PlayerKickEvent e = new org.bukkit.event.player.PlayerKickEvent(p, strs[1], "§e" + p.getName() + " left the game");
        Events.call(e);
        strs[1] = e.getReason() == null ? "" : e.getReason();
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int bucket(String[] strs, double[] n, Dto.Stack result, Object[] output) {
        McsPlayer p = Events.player(strs[0]);
        boolean fill = n[0] != 0;
        Block clicked = s().world().getBlockAt((int) n[1], (int) n[2], (int) n[3]);
        BlockFace face = FACES[(int) n[4]];
        ItemStack inHand = Items.fromDto(Dto.Stack.of((int) n[5], Math.max(1, (int) n[6])));
        ItemStack after = Items.fromDto(result);
        org.bukkit.event.player.PlayerBucketEvent e;
        if (fill) {
            e = new org.bukkit.event.player.PlayerBucketFillEvent(p, clicked, clicked, face, after.getType(), inHand);
        } else {
            e = new org.bukkit.event.player.PlayerBucketEmptyEvent(p, clicked.getRelative(face), clicked, face, inHand.getType(), inHand);
        }
        e.setItemStack(after);
        Events.call(e);
        Codec.Packed packed = Codec.encodeStack(Items.toDto(e.getItemStack()));
        output[0] = packed.ints();
        output[1] = packed.strs();
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    @SuppressWarnings("unused")
    private static UUID unused() {
        return null;
    }
}
