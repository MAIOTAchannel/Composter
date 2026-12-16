package dev.composter.bridge;

import static org.junit.jupiter.api.Assertions.*;

import java.util.ArrayList;
import java.util.Arrays;

import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.entity.Boat;
import org.bukkit.entity.ChestBoat;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Minecart;
import org.bukkit.entity.Vehicle;
import org.bukkit.entity.Wither;
import org.bukkit.entity.WitherSkull;
import org.bukkit.entity.boat.OakBoat;
import org.bukkit.entity.minecart.CommandMinecart;
import org.bukkit.entity.minecart.ExplosiveMinecart;
import org.bukkit.entity.minecart.HopperMinecart;
import org.bukkit.entity.minecart.PoweredMinecart;
import org.bukkit.entity.minecart.RideableMinecart;
import org.bukkit.entity.minecart.SpawnerMinecart;
import org.bukkit.entity.minecart.StorageMinecart;
import org.bukkit.event.entity.CreatureSpawnEvent;
import org.bukkit.event.inventory.InventoryMoveItemEvent;
import org.bukkit.event.inventory.InventoryOpenEvent;
import org.bukkit.event.inventory.InventoryPickupItemEvent;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.event.vehicle.VehicleCreateEvent;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemStack;
import org.bukkit.util.Vector;
import org.junit.jupiter.api.Test;

/** Boats, minecarts, the wither and its skulls as typed Bukkit entities, with their inventories, values and events. */
class VehiclesTest extends Env {
    private static final int CANCELLED = Bridge.CANCELLED;

    private Entity entity(int id) {
        return server.getWorlds().get(0).getEntities().stream().filter(e -> e.getEntityId() == id).findFirst().orElseThrow();
    }

    private int vehicle(String type) {
        return fake.addWorldEntity("minecraft:" + type, false);
    }

    private Object[] last = new Object[2];

    private int rich(String kind, String[] strs, double[] nums, Dto.Stack... stacks) {
        Codec.Packed packed = Codec.encodeStacks(new ArrayList<>(Arrays.asList(stacks)));
        last = new Object[2];
        return Bridge.onRich(kind, strs, nums, packed.ints(), packed.strs(), last);
    }

    @Test
    void everyVehicleKindHasItsApiInterface() {
        assertInstanceOf(OakBoat.class, entity(vehicle("oak_boat")));
        assertInstanceOf(Boat.class, entity(vehicle("bamboo_raft")));
        assertInstanceOf(ChestBoat.class, entity(vehicle("cherry_chest_boat")));
        assertInstanceOf(ChestBoat.class, entity(vehicle("bamboo_chest_raft")));
        assertInstanceOf(RideableMinecart.class, entity(vehicle("minecart")));
        assertInstanceOf(StorageMinecart.class, entity(vehicle("chest_minecart")));
        assertInstanceOf(PoweredMinecart.class, entity(vehicle("furnace_minecart")));
        assertInstanceOf(HopperMinecart.class, entity(vehicle("hopper_minecart")));
        assertInstanceOf(ExplosiveMinecart.class, entity(vehicle("tnt_minecart")));
        assertInstanceOf(CommandMinecart.class, entity(vehicle("command_block_minecart")));
        assertInstanceOf(SpawnerMinecart.class, entity(vehicle("spawner_minecart")));
        assertInstanceOf(Vehicle.class, entity(vehicle("tnt_minecart")));
        assertInstanceOf(Minecart.class, entity(vehicle("spawner_minecart")));
        assertEquals(EntityType.CHEST_MINECART, entity(vehicle("chest_minecart")).getType());
    }

    @Test
    void boatsReportTheirWoodAndStatus() {
        Boat spruce = (Boat) entity(vehicle("spruce_boat"));
        assertEquals(Boat.Type.SPRUCE, spruce.getBoatType());
        assertEquals(org.bukkit.TreeSpecies.REDWOOD, spruce.getWoodType());
        assertEquals(Boat.Type.BAMBOO, ((Boat) entity(vehicle("bamboo_chest_raft"))).getBoatType());
        assertEquals(Boat.Type.DARK_OAK, ((ChestBoat) entity(vehicle("dark_oak_chest_boat"))).getBoatType());
        int id = vehicle("oak_boat");
        fake.vehicleState.put(id + " status", new String[] {"UNDER_WATER"});
        assertEquals(Boat.Status.UNDER_WATER, ((Boat) entity(id)).getStatus());
        spruce.setMaxSpeed(1);
        assertEquals(1, spruce.getMaxSpeed(), 1e-9);
    }

    @Test
    void vehicleVelocityGoesThroughTheCore() {
        Vehicle cart = (Vehicle) entity(vehicle("minecart"));
        // The fake models plain entities only; the proxy must reach the bridge entity either way.
        assertEquals(0, cart.getVelocity().length(), 1e-9);
        assertDoesNotThrow(() -> cart.setVelocity(new Vector(0.1, 0, 0)));
    }

    @Test
    void chestVehiclesAreInventoryHolders() {
        int id = vehicle("chest_minecart");
        long cid = fake.createContainer(3, "Minecart with Chest");
        fake.vehicleState.put(id + " container", new String[] {Long.toString(cid)});
        StorageMinecart cart = (StorageMinecart) entity(id);
        var inv = cart.getInventory();
        assertEquals(27, inv.getSize());
        assertEquals(InventoryType.CHEST, inv.getType());
        assertEquals(cart, inv.getHolder());
        assertSame(inv, cart.getInventory());
        assertEquals(cart.getLocation().getX(), inv.getLocation().getX(), 1e-9);
        inv.setItem(3, new ItemStack(Material.STONE, 5));
        assertEquals(5, fake.containerItems(cid).get(3).count());
        assertEquals(Material.STONE, inv.getItem(3).getType());

        int boat = vehicle("oak_chest_boat");
        long bid = fake.createContainer(3, "Oak Boat with Chest");
        fake.vehicleState.put(boat + " container", new String[] {Long.toString(bid)});
        ChestBoat chestBoat = (ChestBoat) entity(boat);
        assertEquals(chestBoat, chestBoat.getInventory().getHolder());
        assertInstanceOf(InventoryHolder.class, chestBoat);

        int hopper = vehicle("hopper_minecart");
        long hid = fake.createContainer(1, "Minecart with Hopper");
        fake.vehicleState.put(hopper + " container", new String[] {Long.toString(hid)});
        HopperMinecart hopperCart = (HopperMinecart) entity(hopper);
        assertEquals(InventoryType.HOPPER, hopperCart.getInventory().getType());
        assertEquals(hopperCart, hopperCart.getInventory().getHolder());
    }

    @Test
    void openingAVehicleInventoryReportsTheEntityAsHolder() {
        var p = join("Alice");
        int id = vehicle("chest_minecart");
        long cid = fake.createContainer(3, "Minecart with Chest");
        fake.vehicleState.put(id + " container", new String[] {Long.toString(cid)});
        var open = listen(InventoryOpenEvent.class);
        // The block position is where the cart stands; the entity id names the holder.
        assertEquals(0, Bridge.onContainerOpen(p.uuid.toString(), 0, 3, 1, 64, 1, id));
        assertEquals(entity(id), open.get(0).getInventory().getHolder());
        assertEquals(27, open.get(0).getView().getTopInventory().getSize());
        assertEquals("Minecart with Chest", open.get(0).getView().getTitle());
        listen(InventoryOpenEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, Bridge.onContainerOpen(p.uuid.toString(), 0, 3, 1, 64, 1, id));
        // Without an entity the block is used as before.
        fake.addBlockContainer(5, 64, 5, 3);
        assertEquals(CANCELLED, Bridge.onContainerOpen(p.uuid.toString(), 0, 3, 5, 64, 5));
        assertNotNull(open.get(1).getInventory());
    }

    @Test
    void hopperMovesAndPickupsNameTheCartInventory() {
        int cart = vehicle("chest_minecart");
        long cid = fake.createContainer(3, "Minecart with Chest");
        fake.vehicleState.put(cart + " container", new String[] {Long.toString(cid)});
        fake.setBlock(0, 63, 0, BlockIds.defaultState(Material.HOPPER));
        fake.addBlockContainer(0, 63, 0, 1);
        var moves = listen(InventoryMoveItemEvent.class);
        ItemStack cobble = new ItemStack(Material.COBBLESTONE);
        // The hopper below pulls out of the cart standing above it.
        assertEquals(0, rich("move_item", new String[0], new double[] {1, 64, 1, 0, 63, 0, 0, 63, 0, cart, -1}, Items.toDto(cobble)));
        assertEquals(entity(cart), moves.get(0).getSource().getHolder());
        assertEquals(InventoryType.HOPPER, moves.get(0).getDestination().getType());
        assertFalse(moves.get(0).getInitiator() == moves.get(0).getSource());
        // The hopper pushes into the cart below it.
        assertEquals(0, rich("move_item", new String[0], new double[] {0, 63, 0, 1, 64, 1, 0, 63, 0, -1, cart}, Items.toDto(cobble)));
        assertEquals(entity(cart), moves.get(1).getDestination().getHolder());
        assertTrue(moves.get(1).getInitiator() == moves.get(1).getSource());
        listen(InventoryMoveItemEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("move_item", new String[0], new double[] {0, 63, 0, 1, 64, 1, 0, 63, 0, -1, cart}, Items.toDto(cobble)));

        // A hopper minecart picks up an item: the minecart is the hopper of the event.
        int hopper = vehicle("hopper_minecart");
        long hid = fake.createContainer(1, "Minecart with Hopper");
        fake.vehicleState.put(hopper + " container", new String[] {Long.toString(hid)});
        int item = fake.spawnItem(new Dto.Pos(0.5, 64, 0.5), Items.toDto(new ItemStack(Material.STONE, 1)), new Dto.Vel(0, 0, 0));
        var pickups = listen(InventoryPickupItemEvent.class);
        assertEquals(0, rich("pickup_item", new String[0], new double[] {1, 64, 1, item, hopper}));
        assertEquals(entity(hopper), pickups.get(0).getInventory().getHolder());
    }

    @Test
    void minecartTuningGoesThroughTheCore() {
        RideableMinecart cart = (RideableMinecart) entity(vehicle("minecart"));
        int id = cart.getEntityId();
        fake.vehicleState.put(id + " damage", new String[] {"3.5"});
        fake.vehicleState.put(id + " max_speed", new String[] {"0.4"});
        fake.vehicleState.put(id + " slow_when_empty", new String[] {"1"});
        fake.vehicleState.put(id + " flying_mod", new String[] {"0.95", "0.95", "0.95"});
        fake.vehicleState.put(id + " rail_accel", new String[] {"1.0"});
        assertEquals(3.5, cart.getDamage(), 1e-9);
        assertEquals(0.4, cart.getMaxSpeed(), 1e-9);
        assertTrue(cart.isSlowWhenEmpty());
        assertEquals(0.95, cart.getFlyingVelocityMod().getY(), 1e-9);
        assertEquals(1.0, cart.getPoweredRailAccelerationMultiplier(), 1e-9);
        cart.setDamage(8);
        cart.setMaxSpeed(0.8);
        cart.setSlowWhenEmpty(false);
        cart.setFlyingVelocityMod(new Vector(1, 0.5, 1));
        cart.setDerailedVelocityMod(new Vector(0.1, 0.2, 0.3));
        cart.setPoweredRailAccelerationMultiplier(2);
        assertEquals(8, cart.getDamage(), 1e-9);
        assertEquals(0.8, cart.getMaxSpeed(), 1e-9);
        assertFalse(cart.isSlowWhenEmpty());
        assertEquals(0.5, cart.getFlyingVelocityMod().getY(), 1e-9);
        assertEquals(0.3, cart.getDerailedVelocityMod().getZ(), 1e-9);
        assertEquals(2, cart.getPoweredRailAccelerationMultiplier(), 1e-9);
        assertThrows(IllegalArgumentException.class, () -> cart.setMaxSpeed(-1));
        cart.setDisplayBlockOffset(3);
        assertEquals(3, cart.getDisplayBlockOffset());
    }

    @Test
    void specialMinecartsReadAndWriteTheirState() {
        HopperMinecart hopper = (HopperMinecart) entity(vehicle("hopper_minecart"));
        fake.vehicleState.put(hopper.getEntityId() + " enabled", new String[] {"1"});
        assertTrue(hopper.isEnabled());
        hopper.setEnabled(false);
        assertFalse(hopper.isEnabled());
        assertTrue(fake.extCalls.contains("vehicle_set " + hopper.getEntityId() + " enabled 0"));

        PoweredMinecart furnace = (PoweredMinecart) entity(vehicle("furnace_minecart"));
        fake.vehicleState.put(furnace.getEntityId() + " fuel", new String[] {"0"});
        furnace.setFuel(1200);
        assertEquals(1200, furnace.getFuel());
        assertThrows(IllegalArgumentException.class, () -> furnace.setFuel(-1));

        ExplosiveMinecart tnt = (ExplosiveMinecart) entity(vehicle("tnt_minecart"));
        String t = Integer.toString(tnt.getEntityId());
        fake.vehicleState.put(t + " fuse", new String[] {"-1"});
        assertFalse(tnt.isIgnited());
        assertEquals(-1, tnt.getFuseTicks());
        tnt.ignite();
        assertTrue(fake.extCalls.contains("vehicle_ignite " + t));
        tnt.setFuseTicks(30);
        assertEquals(30, tnt.getFuseTicks());
        assertTrue(tnt.isIgnited());
        tnt.setExplosionSpeedFactor(2.5f);
        assertEquals(2.5f, tnt.getExplosionSpeedFactor());
        tnt.setYield(6f);
        assertEquals(6f, tnt.getYield());
        assertFalse(tnt.isIncendiary());
        tnt.explode(3);
        assertTrue(fake.extCalls.contains("vehicle_explode " + t + " 3.0"));
        tnt.explode();
        assertTrue(fake.extCalls.contains("vehicle_explode " + t + " 0.0"));
        assertThrows(IllegalArgumentException.class, () -> tnt.explode(6));

        CommandMinecart command = (CommandMinecart) entity(vehicle("command_block_minecart"));
        fake.vehicleState.put(command.getEntityId() + " command", new String[] {""});
        command.setCommand("say hi");
        assertEquals("say hi", command.getCommand());
        command.setName("Announcer");
        assertEquals("Announcer", command.getCustomName());

        SpawnerMinecart spawner = (SpawnerMinecart) entity(vehicle("spawner_minecart"));
        fake.vehicleState.put(spawner.getEntityId() + " spawner",
                new String[] {"20", "200", "800", "4", "6", "16", "4", "minecraft:zombie"});
        assertEquals(EntityType.ZOMBIE, spawner.getSpawnedType());
        assertEquals(800, spawner.getMaxSpawnDelay());
        spawner.setSpawnCount(9);
        assertTrue(fake.extCalls.contains("vehicle_set " + spawner.getEntityId() + " spawner count 9"));
        spawner.setSpawnedType(EntityType.SKELETON);
        assertTrue(fake.extCalls.contains("vehicle_set " + spawner.getEntityId() + " spawner entity minecraft:skeleton"));
        assertThrows(IllegalArgumentException.class, () -> spawner.setMinSpawnDelay(900));
    }

    @Test
    void vehicleEventsFireForTheNewTypes() {
        var alice = join("Alice");
        int cart = vehicle("chest_minecart");
        var create = listen(VehicleCreateEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, rich("vehicle_create", new String[0], new double[] {cart}));
        assertInstanceOf(StorageMinecart.class, create.get(0).getVehicle());
        var move = listen(org.bukkit.event.vehicle.VehicleMoveEvent.class);
        rich("vehicle_move", new String[0], new double[] {cart, 1, 64, 1, 2, 64, 1});
        assertEquals(entity(cart), move.get(0).getVehicle());
        var damage = listen(org.bukkit.event.vehicle.VehicleDamageEvent.class);
        rich("vehicle_damage", new String[] {alice.uuid.toString()}, new double[] {cart, 2});
        assertEquals(alice.uuid, damage.get(0).getAttacker().getUniqueId());
        var destroy = listen(org.bukkit.event.vehicle.VehicleDestroyEvent.class);
        rich("vehicle_destroy", new String[] {alice.uuid.toString()}, new double[] {cart});
        assertEquals(1, destroy.size());
        var enter = listen(org.bukkit.event.vehicle.VehicleEnterEvent.class);
        var exit = listen(org.bukkit.event.vehicle.VehicleExitEvent.class);
        int pig = fake.addWorldEntity("minecraft:pig", true);
        int boat = vehicle("birch_boat");
        assertEquals(0, Bridge.onEvent("vehicle_enter", new String[0], new double[] {pig, boat}));
        assertEquals(entity(boat), enter.get(0).getVehicle());
        assertEquals(0, Bridge.onEvent("vehicle_exit", new String[0], new double[] {pig, boat}));
        assertEquals(entity(pig), exit.get(0).getExited());
    }

    @Test
    void aPluginSpawnedVehicleAnnouncesItself() {
        var create = listen(VehicleCreateEvent.class);
        Entity boat = server.getWorlds().get(0).spawnEntity(new Location(server.getWorlds().get(0), 1, 64, 1), EntityType.OAK_BOAT);
        assertInstanceOf(Boat.class, boat);
        assertEquals(1, create.size());
        assertEquals(boat, create.get(0).getVehicle());
        var cancelling = listen(VehicleCreateEvent.class, e -> e.setCancelled(true));
        server.getWorlds().get(0).spawnEntity(new Location(server.getWorlds().get(0), 1, 64, 1), EntityType.CHEST_MINECART);
        assertEquals(1, cancelling.size());
        assertInstanceOf(StorageMinecart.class, cancelling.get(0).getVehicle());
    }

    @Test
    void theWitherReadsAndWritesItsInvulnerabilityAndHeadTargets() {
        int id = fake.addWorldEntity("minecraft:wither", true);
        int pig = fake.addWorldEntity("minecraft:pig", true);
        Wither wither = (Wither) entity(id);
        fake.vehicleState.put(id + " invul", new String[] {"220"});
        assertEquals(220, wither.getInvulnerabilityTicks());
        wither.setInvulnerabilityTicks(40);
        assertEquals(40, wither.getInvulnerabilityTicks());
        assertThrows(IllegalArgumentException.class, () -> wither.setInvulnerabilityTicks(-1));
        fake.vehicleState.put(id + " target 1", new String[] {"0"});
        assertNull(wither.getTarget(Wither.Head.LEFT));
        wither.setTarget(Wither.Head.LEFT, (LivingEntity) entity(pig));
        assertTrue(fake.extCalls.contains("wither_set " + id + " target 1 " + pig));
        assertEquals(entity(pig), wither.getTarget(Wither.Head.LEFT));
        wither.setTarget(Wither.Head.RIGHT, null);
        assertTrue(fake.extCalls.contains("wither_set " + id + " target 2 0"));
        assertNull(wither.getTarget(Wither.Head.RIGHT));
        // The plain target goes through the mob operations.
        fake.callAnswers.put("mob_target", new String[0]);
        assertNull(wither.getTarget());
        wither.setTarget((LivingEntity) entity(pig));
        assertTrue(fake.extCalls.stream().anyMatch(c -> c.startsWith("set_mob_target " + id)));
    }

    @Test
    void aWitherSkullCanBeCharged() {
        int id = fake.addWorldEntity("minecraft:wither_skull", false);
        WitherSkull skull = (WitherSkull) entity(id);
        fake.vehicleState.put(id + " skull", new String[] {"0"});
        assertFalse(skull.isCharged());
        skull.setCharged(true);
        assertTrue(skull.isCharged());
        assertTrue(fake.extCalls.contains("skull_set " + id + " 1"));
    }

    @Test
    void aBuiltWitherCarriesTheBuildWitherSpawnReason() {
        int id = fake.addWorldEntity("minecraft:wither", true);
        var spawns = listen(CreatureSpawnEvent.class, e -> e.setCancelled(true));
        assertEquals(CANCELLED, Bridge.onEvent("mob_spawn", new String[] {"BUILD_WITHER"}, new double[] {id, 1, 64, 1}));
        assertEquals(CreatureSpawnEvent.SpawnReason.BUILD_WITHER, spawns.get(0).getSpawnReason());
        assertInstanceOf(Wither.class, spawns.get(0).getEntity());
        int zombie = fake.addWorldEntity("minecraft:zombie", true);
        assertEquals(CANCELLED, Bridge.onEvent("mob_spawn", new String[] {""}, new double[] {zombie, 1, 64, 1}));
        assertEquals(CreatureSpawnEvent.SpawnReason.DEFAULT, spawns.get(1).getSpawnReason());
        assertEquals(2, spawns.size());
    }
}
