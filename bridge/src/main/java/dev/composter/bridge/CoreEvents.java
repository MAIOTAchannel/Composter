package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Instrument;
import org.bukkit.Location;
import org.bukkit.Note;
import org.bukkit.block.BlockFace;
import org.bukkit.block.BlockState;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;
import org.bukkit.event.entity.EntityRegainHealthEvent.RegainReason;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.ItemStack;
import org.bukkit.util.Vector;

/**
 * Core occurrences that become Bukkit events (the fourteenth round), reached through {@code MoreEvents.rich}.
 * Layouts ({@code strs}; {@code nums}, in/out; {@code stacks}); every name is what the core sends:
 * <pre>
 * player_interact_entity    [player uuid]; [entity id, hand (1 off), has click point, x, y, z]
 * armor_stand_manipulate    [player uuid]; [stand id, stand slot (0 main, 1 off, 2 feet, 3 legs, 4 chest, 5 head), hand]; stacks: player item, stand item
 * player_swap_hand_items    [player uuid]; []; stacks: new main hand, new off hand (in/out)
 * entity_regain_health      [player uuid or "", reason]; [amount (in/out), mob id or -1]
 * entity_shoot_bow          [player uuid]; [projectile id, force, hand]; stacks: bow, ammunition
 * prepare_grindstone        [player uuid]; []; stacks: result (in/out)
 * prepare_smithing          [player uuid]; []; stacks: result (in/out)
 * vehicle_create            []; [vehicle id]
 * vehicle_damage            [attacker uuid]; [vehicle id, damage (in/out)]
 * vehicle_destroy           [attacker uuid]; [vehicle id]
 * vehicle_move              []; [vehicle id, from xyz, to xyz]
 * hanging_place             [player uuid]; [hanging id, block xyz, face, hand]; stack: the item
 * hanging_break_by_entity   [player uuid]; [hanging id]
 * portal_create             []; [reason (0 fire), count, then x, y, z, state per portal block]
 * note_play                 [instrument]; [x, y, z, note]
 * player_animation          [player uuid]
 * block_damage              [player uuid]; [x, y, z, face, insta-break]; stack: the held item
 * block_damage_abort        [player uuid]; [x, y, z]; stack: the held item
 * </pre>
 */
final class CoreEvents {
    private CoreEvents() {}

    private static final int CANCELLED = Events.CANCELLED;
    private static final EquipmentSlot[] STAND_SLOTS = {EquipmentSlot.HAND, EquipmentSlot.OFF_HAND, EquipmentSlot.FEET,
            EquipmentSlot.LEGS, EquipmentSlot.CHEST, EquipmentSlot.HEAD};

    private static McsServer s() {
        return Events.s();
    }

    private static McsBlock block(double x, double y, double z) {
        return new McsBlock(s().world(), (int) x, (int) y, (int) z);
    }

    private static EquipmentSlot hand(double h) {
        return h == 0 ? EquipmentSlot.HAND : EquipmentSlot.OFF_HAND;
    }

    private static ItemStack stack(List<Dto.Stack> stacks, int at) {
        return at < stacks.size() ? Items.fromDto(stacks.get(at)) : new ItemStack(org.bukkit.Material.AIR);
    }

    private static void put(Object[] output, ItemStack... items) {
        List<Dto.Stack> back = new ArrayList<>();
        for (ItemStack st : items) back.add(st == null || st.getType().isAir() ? null : Items.toDto(st));
        Codec.Packed packed = Codec.encodeStacks(back);
        output[0] = packed.ints();
        output[1] = packed.strs();
    }

    static int rich(String kind, String[] strs, double[] n, List<Dto.Stack> stacks, Object[] output) {
        return switch (kind) {
            case "player_interact_entity" -> interactEntity(strs, n);
            case "armor_stand_manipulate" -> armorStand(strs, n, stacks);
            case "player_swap_hand_items" -> swapHands(strs, stacks, output);
            case "entity_regain_health" -> regainHealth(strs, n);
            case "entity_shoot_bow" -> shootBow(strs, n, stacks);
            case "prepare_grindstone" -> prepareGrindstone(strs, stacks, output);
            case "prepare_smithing" -> prepareSmithing(strs, stacks, output);
            case "vehicle_create" -> vehicleCreate(n);
            case "vehicle_damage" -> vehicleDamage(strs, n);
            case "vehicle_destroy" -> vehicleDestroy(strs, n);
            case "vehicle_move" -> vehicleMove(n);
            case "hanging_place" -> hangingPlace(strs, n, stacks);
            case "hanging_break_by_entity" -> hangingBreakByEntity(strs, n);
            case "portal_create" -> portalCreate(n);
            case "note_play" -> notePlay(strs, n);
            case "player_animation" -> animation(strs);
            case "block_damage" -> blockDamage(strs, n, stacks);
            case "block_damage_abort" -> blockDamageAbort(strs, n, stacks);
            default -> EntityLifeEvents.rich(kind, strs, n, stacks, output);
        };
    }

    private static int interactEntity(String[] strs, double[] n) {
        Entity e = MoreEvents.anyEntity((int) n[0]);
        if (e == null) return 0;
        Player player = Events.player(strs[0]);
        org.bukkit.event.player.PlayerInteractEntityEvent ev = n[2] != 0
                ? new org.bukkit.event.player.PlayerInteractAtEntityEvent(player, e, new Vector(n[3], n[4], n[5]), hand(n[1]))
                : new org.bukkit.event.player.PlayerInteractEntityEvent(player, e, hand(n[1]));
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int armorStand(String[] strs, double[] n, List<Dto.Stack> stacks) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof org.bukkit.entity.ArmorStand stand)) return 0;
        int slot = Math.max(0, Math.min(5, (int) n[1]));
        var ev = new org.bukkit.event.player.PlayerArmorStandManipulateEvent(Events.player(strs[0]), stand, stack(stacks, 0),
                stack(stacks, 1), STAND_SLOTS[slot], hand(n[2]));
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int swapHands(String[] strs, List<Dto.Stack> stacks, Object[] output) {
        var ev = new org.bukkit.event.player.PlayerSwapHandItemsEvent(Events.player(strs[0]), stack(stacks, 0), stack(stacks, 1));
        Events.call(ev);
        put(output, ev.getMainHandItem(), ev.getOffHandItem());
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static RegainReason reason(String name) {
        try {
            return RegainReason.valueOf(name);
        } catch (IllegalArgumentException e) {
            return RegainReason.CUSTOM;
        }
    }

    private static int regainHealth(String[] strs, double[] n) {
        Entity e = strs[0].isEmpty() ? MoreEvents.anyEntity((int) n[1]) : Events.player(strs[0]);
        if (e == null) return 0;
        var ev = new org.bukkit.event.entity.EntityRegainHealthEvent(e, n[0], reason(strs[1]));
        Events.call(ev);
        n[0] = ev.getAmount();
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int shootBow(String[] strs, double[] n, List<Dto.Stack> stacks) {
        Entity projectile = MoreEvents.anyEntity((int) n[0]);
        if (projectile == null) return 0;
        var ev = new org.bukkit.event.entity.EntityShootBowEvent(Events.player(strs[0]), stack(stacks, 0), stack(stacks, 1),
                projectile, hand(n[2]), (float) n[1], true);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int prepareGrindstone(String[] strs, List<Dto.Stack> stacks, Object[] output) {
        McsPlayer p = Events.player(strs[0]);
        var ev = new org.bukkit.event.inventory.PrepareGrindstoneEvent(p.getOpenInventory(), stacks.get(0) == null ? null : stack(stacks, 0));
        Events.call(ev);
        put(output, ev.getResult());
        return 0;
    }

    private static int prepareSmithing(String[] strs, List<Dto.Stack> stacks, Object[] output) {
        McsPlayer p = Events.player(strs[0]);
        var ev = new org.bukkit.event.inventory.PrepareSmithingEvent(p.getOpenInventory(), stacks.get(0) == null ? null : stack(stacks, 0));
        Events.call(ev);
        put(output, ev.getResult());
        return 0;
    }

    private static org.bukkit.entity.Vehicle vehicle(double id) {
        return MoreEvents.anyEntity((int) id) instanceof org.bukkit.entity.Vehicle v ? v : null;
    }

    private static int vehicleCreate(double[] n) {
        var v = vehicle(n[0]);
        if (v == null) return 0;
        var ev = new org.bukkit.event.vehicle.VehicleCreateEvent(v);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int vehicleDamage(String[] strs, double[] n) {
        var v = vehicle(n[0]);
        if (v == null) return 0;
        var ev = new org.bukkit.event.vehicle.VehicleDamageEvent(v, Events.player(strs[0]), n[1]);
        Events.call(ev);
        n[1] = ev.getDamage();
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int vehicleDestroy(String[] strs, double[] n) {
        var v = vehicle(n[0]);
        if (v == null) return 0;
        var ev = new org.bukkit.event.vehicle.VehicleDestroyEvent(v, Events.player(strs[0]));
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int vehicleMove(double[] n) {
        var v = vehicle(n[0]);
        if (v == null) return 0;
        var w = s().world();
        Events.call(new org.bukkit.event.vehicle.VehicleMoveEvent(v, new Location(w, n[1], n[2], n[3]), new Location(w, n[4], n[5], n[6])));
        return 0;
    }

    private static final BlockFace[] FACES = {BlockFace.DOWN, BlockFace.UP, BlockFace.NORTH, BlockFace.SOUTH, BlockFace.WEST, BlockFace.EAST};

    private static int hangingPlace(String[] strs, double[] n, List<Dto.Stack> stacks) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof org.bukkit.entity.Hanging h)) return 0;
        var ev = new org.bukkit.event.hanging.HangingPlaceEvent(h, Events.player(strs[0]), block(n[1], n[2], n[3]),
                FACES[Math.max(0, Math.min(5, (int) n[4]))], hand(n[5]), stack(stacks, 0));
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int hangingBreakByEntity(String[] strs, double[] n) {
        if (!(MoreEvents.anyEntity((int) n[0]) instanceof org.bukkit.entity.Hanging h)) return 0;
        var ev = new org.bukkit.event.hanging.HangingBreakByEntityEvent(h, Events.player(strs[0]),
                org.bukkit.event.hanging.HangingBreakEvent.RemoveCause.ENTITY);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int portalCreate(double[] n) {
        List<BlockState> states = new ArrayList<>();
        int count = (int) n[1];
        for (int i = 0; i < count; i++) {
            int at = 2 + i * 4;
            states.add(new McsBlockState(block(n[at], n[at + 1], n[at + 2]), (int) n[at + 3]));
        }
        var ev = new org.bukkit.event.world.PortalCreateEvent(states, s().world(), org.bukkit.event.world.PortalCreateEvent.CreateReason.FIRE);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static Instrument instrument(String name) {
        return switch (name) {
            case "harp" -> Instrument.PIANO;
            case "basedrum" -> Instrument.BASS_DRUM;
            case "snare" -> Instrument.SNARE_DRUM;
            case "hat" -> Instrument.STICKS;
            case "bass" -> Instrument.BASS_GUITAR;
            default -> {
                try {
                    yield Instrument.valueOf(name.toUpperCase(java.util.Locale.ROOT));
                } catch (IllegalArgumentException e) {
                    yield Instrument.PIANO;
                }
            }
        };
    }

    private static int notePlay(String[] strs, double[] n) {
        var ev = new org.bukkit.event.block.NotePlayEvent(block(n[0], n[1], n[2]), instrument(strs[0]),
                new Note(Math.max(0, Math.min(24, (int) n[3]))));
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int animation(String[] strs) {
        var ev = new org.bukkit.event.player.PlayerAnimationEvent(Events.player(strs[0]),
                org.bukkit.event.player.PlayerAnimationType.ARM_SWING);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int blockDamage(String[] strs, double[] n, List<Dto.Stack> stacks) {
        var ev = new org.bukkit.event.block.BlockDamageEvent(Events.player(strs[0]), block(n[0], n[1], n[2]), stack(stacks, 0), n[4] != 0);
        Events.call(ev);
        return ev.isCancelled() ? CANCELLED : 0;
    }

    private static int blockDamageAbort(String[] strs, double[] n, List<Dto.Stack> stacks) {
        Events.call(new org.bukkit.event.block.BlockDamageAbortEvent(Events.player(strs[0]), block(n[0], n[1], n[2]), stack(stacks, 0)));
        return 0;
    }
}
