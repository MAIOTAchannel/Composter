package dev.composter.testplugin;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Bukkit;
import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.command.CommandSender;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.Item;
import org.bukkit.entity.Player;
import org.bukkit.entity.Wither;
import org.bukkit.entity.minecart.HopperMinecart;
import org.bukkit.entity.minecart.StorageMinecart;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.entity.CreatureSpawnEvent;
import org.bukkit.event.entity.EntityExplodeEvent;
import org.bukkit.event.entity.ExplosionPrimeEvent;
import org.bukkit.event.inventory.InventoryMoveItemEvent;
import org.bukkit.event.inventory.InventoryOpenEvent;
import org.bukkit.event.inventory.InventoryPickupItemEvent;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.event.vehicle.VehicleCreateEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.plugin.java.JavaPlugin;

/**
 * Exercises boats, minecarts and the wither through the public Bukkit API on the native core: a chest minecart whose
 * inventory a player opens (the holder is the entity), a hopper block pulling out of it, a hopper minecart that is
 * switched off and on, and a wither the player builds from the pattern (BUILD_WITHER) that explodes after its charge.
 * Driven by {@code /vehprobe <step>}; every step reports "vehprobe ... verified" or "vehprobe ... FAILED ...".
 */
final class VehicleProbe implements Listener {
    private final JavaPlugin plugin;
    private final List<String> log = new ArrayList<>();
    private boolean registered;
    private StorageMinecart chest;
    private HopperMinecart hopperCart;
    private Wither wither;

    VehicleProbe(JavaPlugin plugin) {
        this.plugin = plugin;
    }

    @EventHandler
    public void onOpen(InventoryOpenEvent e) {
        if (e.getInventory().getHolder() instanceof Entity entity) {
            log.add("open " + entity.getType() + " " + entity.getEntityId() + " size=" + e.getInventory().getSize());
        }
    }

    @EventHandler
    public void onMove(InventoryMoveItemEvent e) {
        if (e.getSource().getHolder() instanceof StorageMinecart cart) {
            log.add("move-from " + cart.getEntityId() + " to " + e.getDestination().getType());
        }
    }

    @EventHandler
    public void onPickup(InventoryPickupItemEvent e) {
        if (e.getInventory().getHolder() instanceof HopperMinecart cart) log.add("pickup " + cart.getEntityId());
    }

    @EventHandler
    public void onCreate(VehicleCreateEvent e) {
        log.add("create " + e.getVehicle().getType());
    }

    @EventHandler
    public void onSpawn(CreatureSpawnEvent e) {
        if (e.getEntity() instanceof Wither) log.add("spawn " + e.getSpawnReason());
    }

    @EventHandler
    public void onPrime(ExplosionPrimeEvent e) {
        if (e.getEntity() instanceof Wither) log.add("prime Wither " + e.getRadius());
    }

    @EventHandler
    public void onExplode(EntityExplodeEvent e) {
        if (e.getEntity() instanceof Wither) log.add("explode Wither");
    }

    void run(CommandSender sender, String[] args) {
        String step = args.length == 0 ? "" : args[0];
        World world = Bukkit.getWorlds().getFirst();
        try {
            switch (step) {
                case "register" -> {
                    if (!registered) Bukkit.getPluginManager().registerEvents(this, plugin);
                    registered = true;
                    log.clear();
                    sender.sendMessage("vehprobe registered");
                }
                case "chest" -> chest(sender, world);
                case "chest-check" -> chestCheck(sender);
                case "move" -> move(sender, world);
                case "move-check" -> moveCheck(sender);
                case "hopper" -> hopper(sender, world);
                case "wither-setup" -> witherSetup(sender, world);
                case "wither-check" -> witherCheck(sender);
                case "wither-explode" -> witherExplode(sender);
                case "wither-explode-check" -> witherExplodeCheck(sender);
                default -> sender.sendMessage("vehprobe FAILED unknown step " + step);
            }
        } catch (Throwable t) {
            plugin.getLogger().severe("vehprobe FAILED: " + t);
            sender.sendMessage("vehprobe FAILED " + t);
        }
    }

    private void chest(CommandSender sender, World world) {
        Entity e = world.spawnEntity(new Location(world, 1.5, -60, 0.5), EntityType.CHEST_MINECART);
        if (!(e instanceof StorageMinecart cart) || cart.getInventory().getSize() != 27
                || !cart.getInventory().getHolder().equals(cart)) {
            sender.sendMessage("vehprobe chest FAILED wrong wrapper " + e);
            return;
        }
        cart.getInventory().setItem(2, new ItemStack(Material.STONE, 7));
        chest = cart;
        sender.sendMessage("vehprobe chest id=" + cart.getEntityId() + " created=" + log.contains("create CHEST_MINECART"));
    }

    private void chestCheck(CommandSender sender) {
        boolean opened = log.contains("open CHEST_MINECART " + chest.getEntityId() + " size=27");
        boolean viewer = !chest.getInventory().getViewers().isEmpty();
        boolean item = chest.getInventory().getItem(2) != null && chest.getInventory().getItem(2).getAmount() == 7;
        sender.sendMessage(opened && viewer && item
                ? "vehprobe chest verified"
                : "vehprobe chest FAILED opened=" + opened + " viewers=" + viewer + " item=" + item + " " + log);
    }

    /** A hopper block under a chest minecart standing on a rail pulls out of it. */
    private void move(CommandSender sender, World world) {
        log.clear();
        world.getBlockAt(6, -60, 7).setType(Material.RAIL);
        world.getBlockAt(6, -61, 7).setBlockData(Bukkit.createBlockData("minecraft:hopper[facing=down]"));
        Entity e = world.spawnEntity(new Location(world, 6.5, -60, 7.5), EntityType.CHEST_MINECART);
        StorageMinecart cart = (StorageMinecart) e;
        cart.getInventory().setItem(0, new ItemStack(Material.STONE, 3));
        chest = cart;
        sender.sendMessage("vehprobe move-setup done");
    }

    private void moveCheck(CommandSender sender) {
        boolean seen = log.stream().anyMatch(l -> l.equals("move-from " + chest.getEntityId() + " to " + InventoryType.HOPPER));
        int left = chest.getInventory().getItem(0) == null ? 0 : chest.getInventory().getItem(0).getAmount();
        sender.sendMessage(seen && left < 3 ? "vehprobe move verified" : "vehprobe move FAILED left=" + left + " " + log);
    }

    /** A disabled hopper minecart leaves the item lying; enabling it lets it collect the item. */
    private void hopper(CommandSender sender, World world) {
        log.clear();
        Entity e = world.spawnEntity(new Location(world, 10.5, -60, 2.5), EntityType.HOPPER_MINECART);
        HopperMinecart cart = (HopperMinecart) e;
        hopperCart = cart;
        cart.setEnabled(false);
        if (cart.isEnabled() || cart.getInventory().getType() != InventoryType.HOPPER || cart.getInventory().getSize() != 5) {
            sender.sendMessage("vehprobe hopper FAILED enabled=" + cart.isEnabled() + " " + cart.getInventory().getType());
            return;
        }
        Item item = world.dropItem(new Location(world, 10.5, -59.5, 2.5), new ItemStack(Material.DIRT, 2));
        item.setVelocity(new org.bukkit.util.Vector(0, 0, 0));
        Bukkit.getScheduler().runTaskLater(plugin, () -> {
            boolean idle = cart.getInventory().isEmpty() && !item.isDead();
            cart.setEnabled(true);
            Bukkit.getScheduler().runTaskLater(plugin, () -> {
                boolean took = cart.getInventory().contains(Material.DIRT) && cart.isEnabled();
                boolean event = log.contains("pickup " + cart.getEntityId());
                sender.sendMessage(idle && took && event
                        ? "vehprobe hopper verified"
                        : "vehprobe hopper FAILED idle=" + idle + " took=" + took + " event=" + event + " " + log);
            }, 100L);
        }, 20L);
    }

    /** The pattern for the player to complete: soul sand T and two skulls; the middle skull is placed by the player. */
    private void witherSetup(CommandSender sender, World world) {
        log.clear();
        Player p = Bukkit.getPlayerExact("watcher");
        if (p == null) {
            sender.sendMessage("vehprobe wither FAILED no player");
            return;
        }
        p.setGameMode(GameMode.CREATIVE);
        p.teleport(new Location(world, 20.5, -60, 25.5));
        world.getBlockAt(20, -60, 20).setType(Material.SOUL_SAND);
        for (int d = -1; d <= 1; d++) world.getBlockAt(20 + d, -59, 20).setType(Material.SOUL_SAND);
        world.getBlockAt(19, -58, 20).setType(Material.WITHER_SKELETON_SKULL);
        world.getBlockAt(21, -58, 20).setType(Material.WITHER_SKELETON_SKULL);
        p.getInventory().setItemInMainHand(new ItemStack(Material.WITHER_SKELETON_SKULL, 1));
        sender.sendMessage("vehprobe wither-setup done");
    }

    private void witherCheck(CommandSender sender) {
        World world = Bukkit.getWorlds().getFirst();
        for (Entity e : world.getEntities()) {
            if (e instanceof Wither w) wither = w;
        }
        if (wither == null) {
            sender.sendMessage("vehprobe wither FAILED no wither " + log);
            return;
        }
        boolean reason = log.contains("spawn BUILD_WITHER");
        int charge = wither.getInvulnerabilityTicks();
        boolean targets = wither.getTarget(Wither.Head.LEFT) == null && wither.getTarget(Wither.Head.RIGHT) == null;
        Player p = Bukkit.getPlayerExact("watcher");
        wither.setTarget(Wither.Head.LEFT, p);
        boolean set = p.equals(wither.getTarget(Wither.Head.LEFT));
        wither.setTarget(Wither.Head.LEFT, null);
        sender.sendMessage(reason && charge > 0 && charge <= 220 && targets && set
                ? "vehprobe wither verified charge=" + charge
                : "vehprobe wither FAILED reason=" + reason + " charge=" + charge + " targets=" + targets + " set=" + set + " " + log);
    }

    private void witherExplode(CommandSender sender) {
        wither.setInvulnerabilityTicks(3);
        sender.sendMessage("vehprobe wither-explode armed " + wither.getInvulnerabilityTicks());
    }

    private void witherExplodeCheck(CommandSender sender) {
        boolean prime = log.stream().anyMatch(l -> l.startsWith("prime Wither"));
        boolean explode = log.contains("explode Wither");
        if (prime && explode) {
            wither.remove();
            sender.sendMessage("vehprobe wither-explode verified");
        } else {
            sender.sendMessage("vehprobe wither-explode FAILED prime=" + prime + " explode=" + explode + " " + log);
        }
    }
}
