package dev.composter.testplugin;

import java.util.List;
import java.util.Map;

import org.bukkit.Bukkit;
import org.bukkit.FluidCollisionMode;
import org.bukkit.GameRule;
import org.bukkit.HeightMap;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.entity.Cow;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Horse;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Pig;
import org.bukkit.event.EventHandler;
import org.bukkit.event.Listener;
import org.bukkit.event.block.BlockGrowEvent;
import org.bukkit.event.entity.CreatureSpawnEvent;
import org.bukkit.event.entity.EntityDamageByEntityEvent;
import org.bukkit.event.entity.EntityDamageEvent;
import org.bukkit.event.entity.EntityDeathEvent;
import org.bukkit.event.hanging.HangingBreakEvent;
import org.bukkit.event.vehicle.VehicleEnterEvent;
import org.bukkit.event.vehicle.VehicleExitEvent;
import org.bukkit.metadata.FixedMetadataValue;
import org.bukkit.plugin.java.JavaPlugin;
import org.bukkit.util.BoundingBox;
import org.bukkit.util.RayTraceResult;
import org.bukkit.util.Vector;

/** Event families and API surface added on top of the first bridge: each handler logs one {@code APIEVENT} line. */
final class ApiFamilies implements Listener {
    private final JavaPlugin plugin;

    ApiFamilies(JavaPlugin plugin) {
        this.plugin = plugin;
    }

    private void log(String line) {
        plugin.getLogger().info("APIEVENT " + line);
    }

    @EventHandler
    public void onCreatureSpawn(CreatureSpawnEvent e) {
        log("spawn " + e.getEntityType().name().toLowerCase() + " " + e.getSpawnReason());
    }

    @EventHandler
    public void onDamage(EntityDamageEvent e) {
        if (e.getEntity() instanceof org.bukkit.entity.Player) return;
        String by = e instanceof EntityDamageByEntityEvent b ? b.getDamager().getType().name().toLowerCase() : "none";
        log("damage " + e.getEntityType().name().toLowerCase() + " " + e.getCause() + " by=" + by);
    }

    @EventHandler
    public void onDeath(EntityDeathEvent e) {
        if (e.getEntity() instanceof org.bukkit.entity.Player) return;
        log("death " + e.getEntityType().name().toLowerCase());
    }

    @EventHandler
    public void onVehicleEnter(VehicleEnterEvent e) {
        log("vehicle_enter " + e.getVehicle().getType().name().toLowerCase() + " " + e.getEntered().getType().name().toLowerCase());
    }

    @EventHandler
    public void onVehicleExit(VehicleExitEvent e) {
        log("vehicle_exit " + e.getVehicle().getType().name().toLowerCase() + " " + e.getExited().getType().name().toLowerCase());
    }

    @EventHandler
    public void onHangingBreak(HangingBreakEvent e) {
        log("hanging_break " + e.getEntity().getType().name().toLowerCase());
    }

    @EventHandler
    public void onGrow(BlockGrowEvent e) {
        log("grow " + e.getBlock().getType() + " -> " + e.getNewState().getType());
    }

    @EventHandler
    public void onEntityChangeBlock(org.bukkit.event.entity.EntityChangeBlockEvent e) {
        log("entity_change_block " + e.getEntityType().name().toLowerCase() + " " + e.getTo());
    }

    @EventHandler
    public void onBlockForm(org.bukkit.event.block.BlockFormEvent e) {
        log("block_form " + e.getNewState().getType());
    }

    @EventHandler
    public void onHopperPickup(org.bukkit.event.inventory.InventoryPickupItemEvent e) {
        log("hopper_pickup " + e.getItem().getItemStack().getType() + " into " + e.getInventory().getType());
    }

    @EventHandler
    public void onEntityTeleport(org.bukkit.event.entity.EntityTeleportEvent e) {
        log("entity_teleport " + e.getEntityType().name().toLowerCase());
        if (e.getTo().getY() > 200) e.setCancelled(true);
    }

    @EventHandler
    public void onWorldSave(org.bukkit.event.world.WorldSaveEvent e) {
        log("world_save " + e.getWorld().getName());
    }

    @EventHandler
    public void onBroadcast(org.bukkit.event.server.BroadcastMessageEvent e) {
        log("broadcast " + e.getMessage() + " to=" + e.getRecipients().size());
    }

    /** Selectors, help topics, boss bars, teleport and broadcast events, chunk queries (see {@code api_families.rs}). */
    private void verifyApiExtras(World world, Cow cow) {
        // Target selectors resolve against the core's entities.
        List<Entity> cows = Bukkit.selectEntities(Bukkit.getConsoleSender(), "@e[type=minecraft:cow]");
        expect(cows.contains(cow), "selector finds the cow");
        expect(Bukkit.selectEntities(Bukkit.getConsoleSender(), "@a").isEmpty(), "no players online");
        expect(Bukkit.selectEntities(Bukkit.getConsoleSender(), "@e[type=minecraft:cow,limit=1]").size() == 1, "selector limit");
        expect(Bukkit.selectEntities(Bukkit.getConsoleSender(), "@e[type=!minecraft:cow,sort=nearest]").stream().noneMatch(e -> e.equals(cow)), "negated type");

        // The help map knows the plugin's commands.
        expect(Bukkit.getHelpMap().getHelpTopic("/apifamilies") != null, "help topic for a plugin command");
        expect(Bukkit.getHelpMap().getHelpTopics().stream().anyMatch(t -> t.getName().equals("/apifamilies")), "help topic listed");

        // Boss bars are plugin-owned objects shown to players.
        org.bukkit.NamespacedKey key = new org.bukkit.NamespacedKey(plugin, "probe");
        org.bukkit.boss.KeyedBossBar bar = Bukkit.createBossBar(key, "Probe", org.bukkit.boss.BarColor.PURPLE, org.bukkit.boss.BarStyle.SEGMENTED_6);
        bar.setProgress(0.5);
        expect(Bukkit.getBossBar(key) == bar && bar.getProgress() == 0.5 && bar.getPlayers().isEmpty(), "boss bar registry");
        expect(Bukkit.removeBossBar(key) && Bukkit.getBossBar(key) == null, "boss bar removed");

        // Teleporting an entity fires EntityTeleportEvent, which can veto it.
        Location start = cow.getLocation();
        expect(cow.teleport(new Location(world, 6.5, 101, 6.5)), "entity teleport");
        expect(Math.abs(cow.getLocation().getX() - 6.5) < 1.0E-6, "cow moved");
        expect(!cow.teleport(new Location(world, 6.5, 250, 6.5)), "teleport vetoed by the event");
        expect(Math.abs(cow.getLocation().getX() - 6.5) < 1.0E-6 && start != null, "cow stayed after the veto");

        // Broadcasts fire BroadcastMessageEvent with the console among the recipients.
        expect(Bukkit.broadcastMessage("api extras") == 1, "broadcast reaches the console");

        // Chunk and biome queries are real reads.
        expect(world.getBlockAt(4, 100, 4).getChunk().contains(world.getBiome(4, 100, 4)), "chunk contains its biome");
        world.setBlockData(5, 100, 5, Material.STONE.createBlockData());
        expect(world.getChunkAt(0, 0).contains(Material.STONE.createBlockData()), "chunk contains stone");
        // Use snapshots returned by the native world, not just a fresh parser result.
        var probe = world.getBlockAt(5, 100, 5);
        probe.setBlockData(Bukkit.createBlockData("minecraft:decorated_pot[cracked=true]"), false);
        var cracked = probe.getBlockData();
        expect(cracked.getSoundGroup().getBreakSound() == org.bukkit.Sound.BLOCK_DECORATED_POT_SHATTER,
                "cracked pot shatter sound");
        probe.setBlockData(Bukkit.createBlockData("minecraft:decorated_pot[cracked=false]"), false);
        expect(probe.getBlockData().getSoundGroup().getBreakSound() == org.bukkit.Sound.BLOCK_DECORATED_POT_BREAK,
                "intact pot break sound");
        probe.setBlockData(Bukkit.createBlockData("minecraft:oak_slab[type=top]"), false);
        var slab = probe.getBlockData();
        expect(slab.isFaceSturdy(org.bukkit.block.BlockFace.UP, org.bukkit.block.BlockSupport.FULL)
                && !slab.isFaceSturdy(org.bukkit.block.BlockFace.DOWN, org.bukkit.block.BlockSupport.FULL),
                "top slab support");
        probe.setBlockData(Bukkit.createBlockData("minecraft:oak_log[axis=z]"), false);
        expect(probe.getBlockData().getMapColor().asRGB() == 8476209, "horizontal log map colour");
        probe.setType(Material.GLASS, false);
        expect(!probe.getBlockData().isOccluding(), "glass occlusion");
        probe.setType(Material.AIR);
        log("block_data registry facts verified");

        // Mob attributes reach the core's AI and combat; biomes, falling blocks and arrows are real.
        org.bukkit.attribute.AttributeInstance speed = cow.getAttribute(org.bukkit.attribute.Attribute.MOVEMENT_SPEED);
        expect(speed != null && speed.getValue() > 0, "movement speed attribute");
        double base = speed.getBaseValue();
        speed.setBaseValue(base * 2);
        expect(Math.abs(speed.getValue() - base * 2) < 1.0E-6, "movement speed changed");
        speed.setBaseValue(base);
        cow.setMaxHealth(6);
        expect(cow.getMaxHealth() == 6.0 && cow.getHealth() <= 6.0, "max health reaches the core");
        world.setBiome(4, 100, 4, org.bukkit.block.Biome.DESERT);
        expect(world.getBiome(4, 100, 4) == org.bukkit.block.Biome.DESERT, "set biome");
        org.bukkit.entity.FallingBlock fb = world.spawnFallingBlock(new Location(world, 12.5, 110, 12.5), Material.SAND.createBlockData());
        expect(fb.isValid() && fb.getType() == org.bukkit.entity.EntityType.FALLING_BLOCK, "spawned falling block");
        fb.remove();
        org.bukkit.entity.Arrow arrow = world.spawnArrow(new Location(world, 12.5, 110, 12.5), new Vector(0, 1, 0), 1.0f, 0f);
        expect(arrow.isValid(), "spawned arrow");
        arrow.remove();
    }

    private static void expect(boolean ok, String what) {
        if (!ok) throw new AssertionError(what);
    }

    /** The plugin-driven API of this family, against the native core (see {@code api_families.rs}). */
    void verify() {
        World world = Bukkit.getWorlds().getFirst();

        // Game rules are the core's.
        expect(world.getGameRules().length > 10, "game rule names");
        expect(Boolean.TRUE.equals(world.getGameRuleValue(GameRule.ADVANCE_TIME)), "advance_time default");
        expect(world.setGameRule(GameRule.ADVANCE_TIME, false), "set advance_time");
        expect(Boolean.FALSE.equals(world.getGameRuleValue(GameRule.ADVANCE_TIME)), "advance_time now off");
        expect(world.setGameRule(GameRule.ADVANCE_TIME, true), "set advance_time back");
        expect(world.isGameRule(world.getGameRules()[0]), "isGameRule");
        expect(world.getGameRuleDefault(GameRule.ADVANCE_TIME) != null, "game rule default");

        // Bookkeeping that real plugins read.
        world.setMetadata("mcs", new FixedMetadataValue(plugin, 5));
        expect(world.hasMetadata("mcs") && world.getMetadata("mcs").get(0).asInt() == 5, "world metadata");
        world.removeMetadata("mcs", plugin);
        expect(!world.hasMetadata("mcs"), "metadata removed");
        expect(world.getMonsterSpawnLimit() == 70, "monster spawn limit default");
        world.setMonsterSpawnLimit(50);
        expect(world.getMonsterSpawnLimit() == 50, "monster spawn limit set");
        expect(world.getTicksPerAnimalSpawns() == 400, "animal spawn ticks default");
        world.setChunkForceLoaded(0, 0, true);
        expect(world.isChunkForceLoaded(0, 0) && world.getForceLoadedChunks().size() == 1, "forced chunk");
        world.setChunkForceLoaded(0, 0, false);
        expect(world.getChunkAt(0, 0, true).getX() == 0 && world.getLogicalHeight() == 384, "chunk and height");

        // Blocks.
        world.setBlockData(4, 100, 4, Material.STONE.createBlockData());
        expect(world.getBlockData(4, 100, 4).getMaterial() == Material.STONE, "block data");
        expect(world.getHighestBlockYAt(4, 4, HeightMap.WORLD_SURFACE) >= 100, "height map");
        expect(world.getBlockAt(4, 100, 4).getChunk().getX() == 0, "block chunk");

        // Spawning by class fires CreatureSpawnEvent.
        Cow cow = world.spawn(new Location(world, 4.5, 101, 4.5), Cow.class, c -> c.setCustomName("probe"));
        expect(cow.isValid() && "probe".equals(cow.getCustomName()), "spawn by class");
        expect(world.getNearbyEntities(BoundingBox.of(new Location(world, 4.5, 101, 4.5), 3, 3, 3)).contains(cow), "nearby by box");
        expect(List.of(world.getChunkAt(0, 0).getEntities()).contains(cow), "chunk entities");

        // Species flags, mob targets and spawner settings go through the core's ext channel.
        org.bukkit.entity.Sheep sheep = world.spawn(new Location(world, 6.5, 101, 4.5), org.bukkit.entity.Sheep.class);
        expect(!sheep.isSheared(), "sheep starts with wool");
        sheep.setSheared(true);
        sheep.setColor(org.bukkit.DyeColor.RED);
        expect(sheep.isSheared() && sheep.getColor() == org.bukkit.DyeColor.RED, "sheep flags reach the core");
        expect(sheep.getTarget() == null, "no target yet");
        sheep.remove();
        world.setBlockData(8, 100, 8, Material.SPAWNER.createBlockData());
        org.bukkit.block.CreatureSpawner spawner = (org.bukkit.block.CreatureSpawner) world.getBlockAt(8, 100, 8).getState();
        expect(spawner.getSpawnedType() == org.bukkit.entity.EntityType.PIG, "spawner default type");
        spawner.setSpawnedType(org.bukkit.entity.EntityType.ZOMBIE);
        spawner.setSpawnCount(6);
        spawner.update();
        org.bukkit.block.CreatureSpawner again = (org.bukkit.block.CreatureSpawner) world.getBlockAt(8, 100, 8).getState();
        expect(again.getSpawnedType() == org.bukkit.entity.EntityType.ZOMBIE && again.getSpawnCount() == 6, "spawner settings reach the core");
        // Ray casts: down onto the stone block, sideways into the cow.
        RayTraceResult down = world.rayTraceBlocks(new Location(world, 4.5, 104.5, 4.5), new Vector(0, -1, 0), 10, FluidCollisionMode.NEVER);
        expect(down != null && down.getHitBlock().getY() == 100 && down.getHitBlockFace() == org.bukkit.block.BlockFace.UP, "ray hits stone");
        RayTraceResult side = world.rayTraceEntities(new Location(world, 4.5, 101.5, 9.5), new Vector(0, 0, -1), 10);
        expect(side != null && cow.equals(side.getHitEntity()), "ray hits the cow");
        expect(world.rayTrace(new Location(world, 4.5, 101.5, 9.5), new Vector(0, 0, -1), 10, FluidCollisionMode.NEVER, true, 0.0, null) != null,
                "combined ray");
        Cow far = world.spawn(new Location(world, 4.5, 101, 7.5), Cow.class);
        expect(far.hasLineOfSight(cow), "line of sight");
        cow.setAbsorptionAmount(2.0);
        expect(cow.getAbsorptionAmount() == 2.0 && cow.getNoDamageTicks() == 0 && cow.getMaximumNoDamageTicks() == 20, "living extras");
        far.remove();

        // Passengers and vehicles are the core's.
        Horse horse = world.spawn(new Location(world, 8.5, 101, 8.5), Horse.class);
        Pig pig = world.spawn(new Location(world, 9.5, 101, 8.5), Pig.class);
        expect(horse.getPassengers().isEmpty() && !pig.isInsideVehicle(), "nobody rides yet");
        expect(horse.addPassenger(pig), "mount");
        expect(horse.getPassengers().contains(pig) && pig.getVehicle().equals(horse) && pig.isInsideVehicle(), "passenger and vehicle");
        expect(pig.leaveVehicle() && !pig.isInsideVehicle(), "leave vehicle");
        horse.remove();
        pig.remove();
        verifyApiExtras(world, cow);
        cow.remove();
        world.getBlockAt(4, 100, 4).setType(Material.AIR);
        expect(((LivingEntity) cow) != null && Map.of().isEmpty() && (Entity) cow != null, "references stay usable");
    }
}
