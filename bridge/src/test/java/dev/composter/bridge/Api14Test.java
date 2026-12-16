package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import org.bukkit.Instrument;
import org.bukkit.Material;
import org.bukkit.event.entity.EntityRegainHealthEvent;
import org.bukkit.inventory.EquipmentSlot;
import org.junit.jupiter.api.Test;

/** The fourteenth round: events the core announces as occurrences (interactions, vehicles, hangings, stations, blocks). */
class Api14Test extends Env {
    private static final int CANCELLED = Bridge.CANCELLED;

    private Object[] last = new Object[2];

    private int rich(String kind, String[] strs, double[] nums, Dto.Stack... stacks) {
        List<Dto.Stack> list = new ArrayList<>(Arrays.asList(stacks));
        Codec.Packed packed = Codec.encodeStacks(list);
        last = new Object[2];
        return Bridge.onRich(kind, strs, nums, packed.ints(), packed.strs(), last);
    }

    private List<Dto.Stack> out() {
        return Codec.decodeStacks((int[]) last[0], (String[]) last[1]);
    }

    @Test
    void entityInteractionsAreCancellable() {
        var alice = join("Alice");
        int pig = fake.addWorldEntity("minecraft:pig", true);
        var at = listen(org.bukkit.event.player.PlayerInteractAtEntityEvent.class, e -> e.setCancelled(true));
        var plain = listen(org.bukkit.event.player.PlayerInteractEntityEvent.class);
        assertEquals(CANCELLED, rich("player_interact_entity", new String[] {alice.uuid.toString()}, new double[] {pig, 1, 1, 0.1, 0.2, 0.3}));
        assertEquals(EquipmentSlot.OFF_HAND, at.get(0).getHand());
        assertEquals(0.2, at.get(0).getClickedPosition().getY(), 1e-9);
        assertEquals(1, plain.size(), "an at-entity event is also an interact event");
        // Without a click point it is a plain interact event.
        assertEquals(0, rich("player_interact_entity", new String[] {alice.uuid.toString()}, new double[] {pig, 0, 0, 0, 0, 0}));
        assertEquals(1, at.size());
        assertEquals(2, plain.size());
        assertEquals(EquipmentSlot.HAND, plain.get(1).getHand());
    }

    @Test
    void armorStandManipulationCarriesTheSlotAndItems() {
        var alice = join("Alice");
        int stand = fake.addWorldEntity("minecraft:armor_stand", true);
        var seen = listen(org.bukkit.event.player.PlayerArmorStandManipulateEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("armor_stand_manipulate", new String[] {alice.uuid.toString()}, new double[] {stand, 5, 0},
                st(Material.DIAMOND_HELMET, 1), null));
        var e = seen.get(0);
        assertEquals(EquipmentSlot.HEAD, e.getSlot());
        assertEquals(Material.DIAMOND_HELMET, e.getPlayerItem().getType());
        assertTrue(e.getArmorStandItem().getType().isAir());
    }

    @Test
    void swappingHandsLetsAPluginChangeBothItems() {
        var alice = join("Alice");
        listen(org.bukkit.event.player.PlayerSwapHandItemsEvent.class, e -> {
            e.setMainHandItem(new org.bukkit.inventory.ItemStack(Material.APPLE, 2));
            e.setOffHandItem(null);
        });
        assertEquals(0, rich("player_swap_hand_items", new String[] {alice.uuid.toString()}, new double[0],
                st(Material.STONE, 1), st(Material.DIRT, 3)));
        var back = out();
        assertEquals(2, back.size());
        assertEquals(Items.itemId(Material.APPLE), back.get(0).item());
        assertEquals(2, back.get(0).count());
        assertNull(back.get(1));
    }

    @Test
    void regainingHealthCanBeScaledOrCancelled() {
        var alice = join("Alice");
        var scale = listen(EntityRegainHealthEvent.class, e -> e.setAmount(e.getAmount() * 2));
        double[] n = {1.5, -1};
        assertEquals(0, rich("entity_regain_health", new String[] {alice.uuid.toString(), "SATIATED"}, n));
        assertEquals(3.0, n[0], 1e-9);
        assertEquals(EntityRegainHealthEvent.RegainReason.SATIATED, scale.get(0).getRegainReason());
        listen(EntityRegainHealthEvent.class, e -> e.setCancelled(true));
        int pig = fake.addWorldEntity("minecraft:pig", true);
        assertEquals(CANCELLED, rich("entity_regain_health", new String[] {"", "MAGIC"}, new double[] {1, pig}));
        assertEquals("pig", scale.get(1).getEntity().getType().getKey().getKey());
    }

    @Test
    void shootingABowIsAnEventWithForceAndHand() {
        var alice = join("Alice");
        int arrow = fake.addWorldEntity("minecraft:arrow", false);
        var seen = listen(org.bukkit.event.entity.EntityShootBowEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("entity_shoot_bow", new String[] {alice.uuid.toString()}, new double[] {arrow, 0.75, 1},
                st(Material.BOW, 1), st(Material.ARROW, 1)));
        assertEquals(0.75f, seen.get(0).getForce(), 1e-6);
        assertEquals(EquipmentSlot.OFF_HAND, seen.get(0).getHand());
        assertEquals(Material.ARROW, seen.get(0).getConsumable().getType());
    }

    @Test
    void stationResultsCanBeReplacedByPlugins() {
        var alice = join("Alice");
        listen(org.bukkit.event.inventory.PrepareGrindstoneEvent.class,
                e -> e.setResult(new org.bukkit.inventory.ItemStack(Material.EMERALD, 4)));
        assertEquals(0, rich("prepare_grindstone", new String[] {alice.uuid.toString()}, new double[0], st(Material.DIAMOND, 1)));
        assertEquals(Items.itemId(Material.EMERALD), out().get(0).item());
        listen(org.bukkit.event.inventory.PrepareSmithingEvent.class, e -> e.setResult(null));
        assertEquals(0, rich("prepare_smithing", new String[] {alice.uuid.toString()}, new double[0], st(Material.DIAMOND, 1)));
        assertNull(out().get(0));
    }

    @Test
    void vehicleEventsFollowTheLifecycle() {
        var alice = join("Alice");
        int boat = fake.addWorldEntity("minecraft:oak_boat", false);
        var create = listen(org.bukkit.event.vehicle.VehicleCreateEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("vehicle_create", new String[0], new double[] {boat}));
        assertEquals(1, create.size());
        var damage = listen(org.bukkit.event.vehicle.VehicleDamageEvent.class, e -> e.setDamage(5));
        double[] n = {boat, 2};
        assertEquals(0, rich("vehicle_damage", new String[] {alice.uuid.toString()}, n));
        assertEquals(5, n[1], 1e-9);
        assertEquals(alice.uuid, damage.get(0).getAttacker().getUniqueId());
        var destroy = listen(org.bukkit.event.vehicle.VehicleDestroyEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("vehicle_destroy", new String[] {alice.uuid.toString()}, new double[] {boat}));
        assertEquals(1, destroy.size());
        var move = listen(org.bukkit.event.vehicle.VehicleMoveEvent.class);
        assertEquals(0, rich("vehicle_move", new String[0], new double[] {boat, 1, 64, 1, 2, 64, 1}));
        assertEquals(2, move.get(0).getTo().getX(), 1e-9);
        assertEquals(1, move.get(0).getFrom().getX(), 1e-9);
    }

    @Test
    void hangingEventsNameThePlayerAndTheBlock() {
        var alice = join("Alice");
        int frame = fake.addWorldEntity("minecraft:item_frame", false);
        var place = listen(org.bukkit.event.hanging.HangingPlaceEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("hanging_place", new String[] {alice.uuid.toString()}, new double[] {frame, 3, 64, 4, 2, 0},
                st(Material.ITEM_FRAME, 1)));
        assertEquals(org.bukkit.block.BlockFace.NORTH, place.get(0).getBlockFace());
        assertEquals(64, place.get(0).getBlock().getY());
        assertEquals(Material.ITEM_FRAME, place.get(0).getItemStack().getType());
        var plain = listen(org.bukkit.event.hanging.HangingBreakEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("hanging_break_by_entity", new String[] {alice.uuid.toString()}, new double[] {frame}));
        assertTrue(plain.get(0) instanceof org.bukkit.event.hanging.HangingBreakByEntityEvent);
        assertEquals(alice.uuid, ((org.bukkit.event.hanging.HangingBreakByEntityEvent) plain.get(0)).getRemover().getUniqueId());
    }

    @Test
    void lightingAPortalAnnouncesItsBlocks() {
        var seen = listen(org.bukkit.event.world.PortalCreateEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("portal_create", new String[0], new double[] {0, 2, 1, 70, 1, 0, 1, 71, 1, 0}));
        assertEquals(2, seen.get(0).getBlocks().size());
        assertEquals(org.bukkit.event.world.PortalCreateEvent.CreateReason.FIRE, seen.get(0).getReason());
        assertEquals(71, seen.get(0).getBlocks().get(1).getY());
    }

    @Test
    void blockAndPlayerEventsFromTheCore() {
        var alice = join("Alice");
        var note = listen(org.bukkit.event.block.NotePlayEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("note_play", new String[] {"bass"}, new double[] {1, 64, 1, 7}));
        assertEquals(Instrument.BASS_GUITAR, note.get(0).getInstrument());
        assertEquals(7, note.get(0).getNote().getId());
        var swing = listen(org.bukkit.event.player.PlayerAnimationEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("player_animation", new String[] {alice.uuid.toString()}, new double[0]));
        assertEquals(org.bukkit.event.player.PlayerAnimationType.ARM_SWING, swing.get(0).getAnimationType());
        var damage = listen(org.bukkit.event.block.BlockDamageEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("block_damage", new String[] {alice.uuid.toString()}, new double[] {1, 64, 1, 1, 1}, st(Material.DIAMOND_PICKAXE, 1)));
        assertTrue(damage.get(0).getInstaBreak());
        assertEquals(Material.DIAMOND_PICKAXE, damage.get(0).getItemInHand().getType());
        var abort = listen(org.bukkit.event.block.BlockDamageAbortEvent.class);
        assertEquals(0, rich("block_damage_abort", new String[] {alice.uuid.toString()}, new double[] {1, 64, 1}, st(Material.DIAMOND_PICKAXE, 1)));
        assertEquals(1, abort.size());
    }
}
