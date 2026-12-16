package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collection;
import java.util.List;
import java.util.Locale;
import java.util.Objects;
import java.util.UUID;
import java.util.concurrent.ThreadLocalRandom;
import java.util.function.Consumer;
import java.util.function.Predicate;

import org.bukkit.Difficulty;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Sound;
import org.bukkit.SoundCategory;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.block.BlockState;
import org.bukkit.entity.Entity;
import org.bukkit.util.Vector;
import org.bukkit.entity.Item;
import org.bukkit.entity.LivingEntity;
import org.bukkit.entity.Player;
import org.bukkit.event.world.SpawnChangeEvent;
import org.bukkit.inventory.ItemStack;

import dev.composter.bridge.Dto.Pos;
import dev.composter.bridge.Dto.Rot;
import dev.composter.bridge.Dto.Spawn;
import dev.composter.bridge.Dto.Stack;
import dev.composter.bridge.Dto.Vel;
import dev.composter.bridge.stub.WorldStub;

/** The single world of the core. */
final class McsWorld extends WorldStub {
    private static final long DAY = 24000L;
    private final McsServer server;
    private final String key; // e.g. "minecraft:overworld"
    private final String name;
    private final UUID uid;

    McsServer server() {
        return server;
    }

    private final int dimension;

    /** The dimension key, "minecraft:overworld" and so on. */
    String dimensionKey() {
        return key;
    }

    /** The dimension index: 0 overworld, 1 nether, 2 end. */
    int dimension() {
        return dimension;
    }

    /**
     * The vanilla dimension whose dimension type this world has: 0 overworld, 1 nether, 2 end. For the vanilla
     * worlds it is {@link #dimension}; a world created with {@code Server.createWorld} (index 3 and up) has the
     * type of its environment.
     */
    private final int env;

    McsWorld(McsServer server, String dimensionKey, int dimension) {
        this(server, dimensionKey, dimension, dimension, null);
    }

    /** A world created at runtime: level key, core dimension index, environment (0/1/2) and Bukkit name. */
    McsWorld(McsServer server, String dimensionKey, int dimension, int env, String createdName) {
        this.server = server;
        this.key = dimensionKey;
        this.dimension = dimension;
        this.env = env;
        String path = dimensionKey.substring(dimensionKey.indexOf(':') + 1);
        this.name = createdName != null ? createdName : switch (dimension) {
            case 1 -> "world_nether";
            case 2 -> "world_the_end";
            default -> path.equals("overworld") ? "world" : path;
        };
        this.uid = UUID.nameUUIDFromBytes(("composter-world:" + dimensionKey).getBytes(java.nio.charset.StandardCharsets.UTF_8));
    }

    /** Whether this world was created at runtime (it has a level of its own). */
    boolean created() {
        return dimension >= 3;
    }

    /** The environment index (0 overworld, 1 nether, 2 end). */
    int env() {
        return env;
    }

    /** A call about this world's level (time, weather, difficulty, rules, seed, spawn). */
    private <T> T level(java.util.function.Supplier<T> call) {
        return inDimension(call);
    }

    private CoreBackend core() {
        return server.core();
    }

    /** State ID at a position, honouring the block-place event override. */
    int stateAt(int x, int y, int z) {
        int[] o = Bridge.eventBlock;
        if (o != null && o[0] == x && o[1] == y && o[2] == z) return o[3];
        return dimension == 0 && !server.hasCreatedWorlds() ? core().block(x, y, z) : core().blockIn(dimension, x, y, z);
    }

    /**
     * Sets a block state. While a block event fires for exactly this position the change goes into the event's
     * state instead (that is how {@code BlockPlace.state} is changed); otherwise it goes to the core.
     */
    boolean setStateAt(int x, int y, int z, int state) {
        int[] o = Bridge.eventBlock;
        if (o != null && o[0] == x && o[1] == y && o[2] == z) {
            o[3] = state;
            return true;
        }
        return dimension == 0 && !server.hasCreatedWorlds() ? core().setBlock(x, y, z, state) : core().setBlockIn(dimension, x, y, z, state);
    }

    @Override public String getName() { return name; }
    @Override public UUID getUID() { return uid; }
    @Override public NamespacedKey getKey() { return NamespacedKey.fromString(key); }

    @Override
    public Environment getEnvironment() {
        return switch (env) {
            case 1 -> Environment.NETHER;
            case 2 -> Environment.THE_END;
            default -> Environment.NORMAL;
        };
    }

    @Override public int getMinHeight() { return env == 0 ? -64 : 0; }
    @Override public int getMaxHeight() { return env == 0 ? 320 : 256; }
    @Override public int getSeaLevel() { return env == 0 ? 63 : env == 1 ? 32 : 0; }
    @Override public long getSeed() { return level(() -> core().worldSeed()); }

    // -- time ----------------------------------------------------------------------------------

    @Override public long getGameTime() { return level(() -> core().time())[0]; }
    @Override public long getFullTime() { return level(() -> core().time())[1]; }
    @Override public long getTime() { return Math.floorMod(level(() -> core().time())[1], DAY); }

    @Override
    public void setFullTime(long time) {
        long now = level(() -> core().time())[1];
        // CraftWorld.setFullTime: a CUSTOM TimeSkipEvent that may be cancelled or change the amount.
        org.bukkit.event.world.TimeSkipEvent event = new org.bukkit.event.world.TimeSkipEvent(
                this, org.bukkit.event.world.TimeSkipEvent.SkipReason.CUSTOM, time - now);
        Events.call(event);
        if (event.isCancelled()) return;
        long target = Math.max(0, now + event.getSkipAmount());
        level(() -> { core().setTimeOfDay(target); return null; });
    }

    @Override
    public void setTime(long time) {
        long full = level(() -> core().time())[1];
        long advance = Math.floorMod(Math.floorMod(time, DAY) - Math.floorMod(full, DAY), DAY);
        setFullTime(full > Long.MAX_VALUE - advance ? Long.MAX_VALUE : full + advance);
    }

    // -- weather -------------------------------------------------------------------------------
    // The counters are the core's WeatherData: {clear, rain, thunder, raining, thundering}.

    private static final int CLEAR = 0, RAIN = 1, THUNDER = 2, RAINING = 3, THUNDERING = 4;

    private boolean changingRain;
    private boolean changingThunder;

    boolean allowThunderChange(boolean value) {
        if (changingThunder) return false;
        changingThunder = true;
        try {
            var event = new org.bukkit.event.weather.ThunderChangeEvent(this, value);
            Events.call(event);
            return !event.isCancelled();
        } finally {
            changingThunder = false;
        }
    }

    boolean allowRainChange(boolean value) {
        if (changingRain) return false;
        changingRain = true;
        try {
            var event = new org.bukkit.event.weather.WeatherChangeEvent(this, value);
            Events.call(event);
            return !event.isCancelled();
        } finally {
            changingRain = false;
        }
    }

    private void updateWeather(int index, int value) {
        level(() -> {
            int[] w = core().weather();
            w[index] = value;
            core().setWeather(w[CLEAR], w[RAIN], w[THUNDER], w[RAINING] != 0, w[THUNDERING] != 0);
            return null;
        });
    }

    @Override public boolean hasStorm() { return level(() -> core().weather())[RAINING] != 0; }

    @Override
    public void setStorm(boolean hasStorm) {
        if (hasStorm != hasStorm() && !allowRainChange(hasStorm)) return;
        updateWeather(RAINING, hasStorm ? 1 : 0);
        setWeatherDuration(0);
        setClearWeatherDuration(0);
    }

    @Override public int getWeatherDuration() { return level(() -> core().weather())[RAIN]; }
    @Override public void setWeatherDuration(int duration) { updateWeather(RAIN, duration); }

    @Override public boolean isThundering() { return level(() -> core().weather())[THUNDERING] != 0; }

    @Override
    public void setThundering(boolean thundering) {
        if (thundering != isThundering() && !allowThunderChange(thundering)) return;
        updateWeather(THUNDERING, thundering ? 1 : 0);
        setThunderDuration(0);
        setClearWeatherDuration(0);
    }

    @Override public int getThunderDuration() { return level(() -> core().weather())[THUNDER]; }
    @Override public void setThunderDuration(int duration) { updateWeather(THUNDER, duration); }

    @Override public boolean isClearWeather() { return !hasStorm() && !isThundering(); }
    @Override public int getClearWeatherDuration() { return level(() -> core().weather())[CLEAR]; }
    @Override public void setClearWeatherDuration(int duration) { updateWeather(CLEAR, duration); }

    @Override
    @SuppressWarnings("deprecation")
    public Difficulty getDifficulty() {
        return Difficulty.getByValue(level(() -> core().difficulty()));
    }

    @Override
    @SuppressWarnings("deprecation")
    public void setDifficulty(Difficulty difficulty) {
        int value = Objects.requireNonNull(difficulty, "difficulty").getValue();
        level(() -> { core().setDifficulty(value); return null; });
    }

    // -- blocks --------------------------------------------------------------------------------

    @Override public Block getBlockAt(int x, int y, int z) { return new McsBlock(this, x, y, z); }
    @Override public Block getBlockAt(Location l) { return getBlockAt(l.getBlockX(), l.getBlockY(), l.getBlockZ()); }
    @Override public BlockState getBlockState(int x, int y, int z) { return getBlockAt(x, y, z).getState(); }
    @Override public BlockState getBlockState(Location l) { return getBlockAt(l).getState(); }
    @Override public Material getType(int x, int y, int z) { return BlockIds.material(stateAt(x, y, z)); }
    @Override public Material getType(Location l) { return getType(l.getBlockX(), l.getBlockY(), l.getBlockZ()); }
    @Override public void setType(int x, int y, int z, Material type) { getBlockAt(x, y, z).setType(type); }
    @Override public void setType(Location l, Material type) { getBlockAt(l).setType(type); }

    /** Runs the call with the core's active dimension set to this world's, restoring the previous one after. */
    <T> T inDimension(java.util.function.Supplier<T> call) {
        // The core is in the overworld outside of world ticks; with created worlds an event may come from any.
        int previous = dimension == 0 && !server.hasCreatedWorlds() ? -1 : core().enterDimension(dimension);
        try {
            return call.get();
        } finally {
            if (previous >= 0 && previous != dimension) core().enterDimension(previous);
        }
    }

    private McsExtras.McsDragonBattle dragonBattle;

    @Override
    public org.bukkit.boss.DragonBattle getEnderDragonBattle() {
        if (dimension() != 2) return null;
        if (dragonBattle == null) dragonBattle = new McsExtras.McsDragonBattle(server(), this);
        return dragonBattle;
    }

    @Override
    public java.util.Collection<org.bukkit.generator.structure.GeneratedStructure> getStructures(int x, int z) {
        return McsExtras.structures(server(), this, x, z, null);
    }

    @Override
    public java.util.Collection<org.bukkit.generator.structure.GeneratedStructure> getStructures(int x, int z, org.bukkit.generator.structure.Structure structure) {
        if (structure == null) throw new IllegalArgumentException("structure");
        return McsExtras.structures(server(), this, x, z, structure);
    }

    private McsWorldBorder border;

    @Override
    public org.bukkit.WorldBorder getWorldBorder() {
        if (border == null) border = new McsWorldBorder(this);
        return border;
    }

    @Override
    public int getHighestBlockYAt(int x, int z) {
        int y = inDimension(() -> core().highestBlockY(x, z));
        return y == Integer.MIN_VALUE ? getMinHeight() - 1 : y;
    }

    @Override public int getHighestBlockYAt(Location l) { return getHighestBlockYAt(l.getBlockX(), l.getBlockZ()); }
    @Override public Block getHighestBlockAt(int x, int z) { return getBlockAt(x, getHighestBlockYAt(x, z), z); }
    @Override public Block getHighestBlockAt(Location l) { return getHighestBlockAt(l.getBlockX(), l.getBlockZ()); }

    @Override
    public Location getSpawnLocation() {
        Spawn spawn = inDimension(() -> core().worldSpawn());
        Pos p = spawn.position();
        Rot r = spawn.rotation();
        return new Location(this, Math.floor(p.x()), Math.floor(p.y()), Math.floor(p.z()), r.yaw(), r.pitch());
    }

    @Override
    public boolean setSpawnLocation(Location l) {
        if (l == null) throw new IllegalArgumentException("location");
        return equals(l.getWorld())
                && setSpawnLocation(l.getBlockX(), l.getBlockY(), l.getBlockZ(), l.getYaw(), l.getPitch());
    }

    @Override
    public boolean setSpawnLocation(int x, int y, int z) {
        return setSpawnLocation(x, y, z, 0.0f);
    }

    @Override
    public boolean setSpawnLocation(int x, int y, int z, float yaw) {
        return setSpawnLocation(x, y, z, yaw, 0.0f);
    }

    private boolean setSpawnLocation(int x, int y, int z, float yaw, float pitch) {
        Location previous = getSpawnLocation();
        if (dimension != 0 && !created()) return false;
        if (!level(() -> core().setWorldSpawn(new Spawn(new Pos(x + 0.5, y, z + 0.5), new Rot(yaw, pitch))))) return false;
        server.getPluginManager().callEvent(new SpawnChangeEvent(this, previous));
        return true;
    }

    @Override
    public void save() {
        core().saveAll();
        server.getPluginManager().callEvent(new org.bukkit.event.world.WorldSaveEvent(this));
        server.savePdc();
    }

    @Override
    public org.bukkit.persistence.PersistentDataContainer getPersistentDataContainer() {
        // A created world's index depends on the creation order: its data is filed under its key.
        return server.pdc().container(created() ? "world:" + key : "world:" + dimension);
    }

    // -- sounds --------------------------------------------------------------------------------

    @Override public void playSound(Location l, Sound s, float v, float p) { playSound(l, s, SoundCategory.MASTER, v, p); }
    @Override public void playSound(Location l, String s, float v, float p) { playSound(l, s, SoundCategory.MASTER, v, p); }
    @Override public void playSound(Location l, Sound s, SoundCategory c, float v, float p) { playSound(l, s.getKey().toString(), c, v, p); }

    @Override
    public void playSound(Location l, String s, SoundCategory c, float v, float p) {
        playSound(l, s, c, v, p, ThreadLocalRandom.current().nextLong());
    }

    @Override public void playSound(Location l, Sound s, SoundCategory c, float v, float p, long seed) { playSound(l, s.getKey().toString(), c, v, p, seed); }

    @Override
    public void playSound(Location l, String sound, SoundCategory category, float volume, float pitch, long seed) {
        core().playSound(new Pos(l.getX(), l.getY(), l.getZ()), sound, volume, pitch,
                Animations.soundSource(category), seed);
    }

    @Override public void playSound(Entity e, Sound s, float v, float p) { playSound(e.getLocation(), s, v, p); }
    @Override public void playSound(Entity e, String s, float v, float p) { playSound(e.getLocation(), s, v, p); }
    @Override public void playSound(Entity e, Sound s, SoundCategory c, float v, float p) { playSound(e.getLocation(), s, c, v, p); }
    @Override public void playSound(Entity e, String s, SoundCategory c, float v, float p) { playSound(e.getLocation(), s, c, v, p); }
    @Override public void playSound(Entity e, Sound s, SoundCategory c, float v, float p, long seed) { playSound(e.getLocation(), s, c, v, p, seed); }
    @Override public void playSound(Entity e, String s, SoundCategory c, float v, float p, long seed) { playSound(e.getLocation(), s, c, v, p, seed); }

    // -- entities ------------------------------------------------------------------------------

    @Override
    public List<Player> getPlayers() {
        List<Player> out = new ArrayList<>();
        // With created worlds a world lists its own players (CraftWorld.getPlayers); without, every player.
        for (Player p : server.getOnlinePlayers()) if (!server.hasCreatedWorlds() || equals(p.getWorld())) out.add(p);
        return out;
    }
    @Override public List<Entity> getEntities() { return inDimension(() -> server.entities(dimension)); }

    @Override
    public List<LivingEntity> getLivingEntities() {
        List<LivingEntity> out = new ArrayList<>();
        for (Player p : server.getOnlinePlayers()) out.add(p);
        return out;
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T extends Entity> Collection<T> getEntitiesByClass(Class<T>... classes) {
        List<T> out = new ArrayList<>();
        for (Entity e : getEntities()) {
            for (Class<T> c : classes) {
                if (c.isInstance(e)) {
                    out.add(c.cast(e));
                    break;
                }
            }
        }
        return out;
    }

    @Override
    public <T extends Entity> Collection<T> getEntitiesByClass(Class<T> cls) {
        List<T> out = new ArrayList<>();
        for (Entity e : getEntities()) if (cls.isInstance(e)) out.add(cls.cast(e));
        return out;
    }

    @Override
    public Collection<Entity> getEntitiesByClasses(Class<?>... classes) {
        List<Entity> out = new ArrayList<>();
        for (Entity e : getEntities()) {
            for (Class<?> c : classes) {
                if (c.isInstance(e)) {
                    out.add(e);
                    break;
                }
            }
        }
        return out;
    }

    @Override
    public Collection<Entity> getNearbyEntities(Location l, double x, double y, double z) {
        return server.nearbyEntities(l, x, y, z, null);
    }

    @Override
    public Collection<Entity> getNearbyEntities(Location l, double x, double y, double z, Predicate<? super Entity> filter) {
        List<Entity> out = new ArrayList<>();
        for (Entity e : server.nearbyEntities(l, x, y, z, null)) if (filter == null || filter.test(e)) out.add(e);
        return out;
    }

    // -- dropped items -------------------------------------------------------------------------

    private Item drop(Location l, ItemStack stack, Consumer<? super Item> init, boolean naturally) {
        if (l == null) throw new IllegalArgumentException("Location cannot be null");
        if (stack == null) throw new IllegalArgumentException("Cannot drop a null item");
        Stack s = Items.toDto(stack);
        if (s == null) throw new IllegalArgumentException("Cannot drop air");
        ThreadLocalRandom r = ThreadLocalRandom.current();
        double x = l.getX();
        double y = l.getY();
        double z = l.getZ();
        if (naturally) {
            x += r.nextDouble() * 0.5 + 0.25;
            y += r.nextDouble() * 0.5 + 0.25;
            z += r.nextDouble() * 0.5 + 0.25;
        }
        Vel v = new Vel(r.nextDouble() * 0.2 - 0.1, 0.2, r.nextDouble() * 0.2 - 0.1);
        Pos at = new Pos(x, y, z);
        int id = inDimension(() -> core().spawnItem(at, s, v));
        if (id < 0) throw new IllegalArgumentException("The core refused the item stack " + stack);
        Item item = new McsItem(server, inDimension(() -> core().entity(id)), dimension);
        if (init != null) init.accept(item);
        return item;
    }

    @Override public Item dropItem(Location l, ItemStack s) { return drop(l, s, null, false); }
    @Override public Item dropItem(Location l, ItemStack s, Consumer<? super Item> f) { return drop(l, s, f, false); }
    @Override public Item dropItemNaturally(Location l, ItemStack s) { return drop(l, s, null, true); }
    @Override public Item dropItemNaturally(Location l, ItemStack s, Consumer<? super Item> f) { return drop(l, s, f, true); }

    @Override
    public void removePluginChunkTickets(org.bukkit.plugin.Plugin plugin) {
        for (long k : List.copyOf(tickets.keySet())) {
            removePluginChunkTicket((int) (k >> 32), (int) k, plugin);
        }
    }

    @Override
    public String toString() {
        return "McsWorld{name=" + name.toLowerCase(Locale.ROOT) + "}";
    }

    // ---- explosions, lightning, spawning, chunks, misc (core-backed where the core has the mechanic) ----

    private boolean explode(double x, double y, double z, float power, boolean fire, boolean breakBlocks) {
        return inDimension(() -> core().createExplosion(new Pos(x, y, z), power, fire, breakBlocks));
    }

    @Override public boolean createExplosion(double x, double y, double z, float power) { return explode(x, y, z, power, false, true); }
    @Override public boolean createExplosion(double x, double y, double z, float power, boolean fire) { return explode(x, y, z, power, fire, true); }
    @Override public boolean createExplosion(double x, double y, double z, float power, boolean fire, boolean breakBlocks) { return explode(x, y, z, power, fire, breakBlocks); }
    @Override public boolean createExplosion(double x, double y, double z, float power, boolean fire, boolean breakBlocks, Entity source) { return explode(x, y, z, power, fire, breakBlocks); }
    @Override public boolean createExplosion(Location l, float power) { return explode(l.getX(), l.getY(), l.getZ(), power, false, true); }
    @Override public boolean createExplosion(Location l, float power, boolean fire) { return explode(l.getX(), l.getY(), l.getZ(), power, fire, true); }
    @Override public boolean createExplosion(Location l, float power, boolean fire, boolean breakBlocks) { return explode(l.getX(), l.getY(), l.getZ(), power, fire, breakBlocks); }
    @Override public boolean createExplosion(Location l, float power, boolean fire, boolean breakBlocks, Entity source) { return explode(l.getX(), l.getY(), l.getZ(), power, fire, breakBlocks); }

    @Override
    public org.bukkit.entity.LightningStrike strikeLightning(Location l) {
        int id = inDimension(() -> core().strikeLightning(new Pos(l.getX(), l.getY(), l.getZ())));
        if (id < 0) return null;
        for (Dto.WorldEntityInfo e : core().worldEntities()) {
            if (e.entityId() == id) {
                org.bukkit.entity.LightningStrike bolt = (org.bukkit.entity.LightningStrike) Entities.wrap(server, e, dimension);
                EntityLifeEvents.spawned(bolt);
                return bolt;
            }
        }
        return null;
    }

    @Override public org.bukkit.entity.LightningStrike strikeLightningEffect(Location l) { return strikeLightning(l); }

    @Override
    @SuppressWarnings("unchecked")
    public <T extends Entity> T createEntity(Location l, Class<T> cls) {
        if (l == null || cls == null) throw new IllegalArgumentException("location and class cannot be null");
        org.bukkit.entity.EntityType found = null;
        for (org.bukkit.entity.EntityType t : org.bukkit.entity.EntityType.values()) {
            if (t == org.bukkit.entity.EntityType.UNKNOWN || t == org.bukkit.entity.EntityType.PLAYER || t.getEntityClass() == null) continue;
            if (t.getEntityClass() == cls) { found = t; break; }
            if (found == null && cls.isAssignableFrom(t.getEntityClass())) found = t;
        }
        if (found == null) throw new IllegalArgumentException("Cannot create an entity from " + cls.getName());
        return (T) McsEntitySnapshot.ofType(found, l).pending(server, dimension);
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T extends Entity> T addEntity(T entity) {
        if (entity == null) throw new IllegalArgumentException("entity cannot be null");
        Entity spawned = McsEntitySnapshot.spawnPending(this, entity);
        if (spawned == null) throw new IllegalArgumentException("Entity has already been added to a world");
        return (T) spawned;
    }

    @Override
    public Entity spawnEntity(Location l, org.bukkit.entity.EntityType type) {
        return spawnEntity(l, type, true);
    }

    @Override
    public Entity spawnEntity(Location l, org.bukkit.entity.EntityType type, boolean randomizeData) {
        if (type == null || type == org.bukkit.entity.EntityType.UNKNOWN) throw new IllegalArgumentException("Cannot spawn an entity of type " + type);
        if (type == org.bukkit.entity.EntityType.PLAYER) throw new IllegalArgumentException("Cannot spawn a player");
        if (type == org.bukkit.entity.EntityType.ITEM) throw new IllegalArgumentException("Use dropItem to spawn items");
        int id = inDimension(() -> core().spawnMob(type.getKey().toString(), new Pos(l.getX(), l.getY(), l.getZ())));
        if (id < 0) throw new IllegalArgumentException("Cannot spawn an entity of type " + type);
        if (type == org.bukkit.entity.EntityType.AREA_EFFECT_CLOUD) {
            return inDimension(() -> {
                Dto.WorldEntityInfo info = core().worldEntity(id);
                if (info == null) throw new IllegalStateException("The cloud was removed");
                Entity cloud = Entities.wrap(server, info, dimension);
                var event = new org.bukkit.event.entity.EntitySpawnEvent(cloud);
                Events.call(event);
                if (event.isCancelled()) cloud.remove();
                return cloud;
            });
        }
        for (Dto.WorldEntityInfo e : core().worldEntities()) {
            if (e.entityId() != id) continue;
            Entity spawned = Entities.wrap(server, e, dimension);
            if (spawned instanceof LivingEntity living) {
                org.bukkit.event.entity.CreatureSpawnEvent ev = new org.bukkit.event.entity.CreatureSpawnEvent(living,
                        org.bukkit.event.entity.CreatureSpawnEvent.SpawnReason.CUSTOM);
                Events.call(ev);
                if (ev.isCancelled()) spawned.remove();
            } else if (spawned instanceof org.bukkit.entity.Vehicle vehicle) {
                // CraftBukkit announces every vehicle a plugin adds (the core is silent during plugin calls).
                org.bukkit.event.vehicle.VehicleCreateEvent ev = new org.bukkit.event.vehicle.VehicleCreateEvent(vehicle);
                Events.call(ev);
                if (ev.isCancelled()) spawned.remove();
            }
            return spawned;
        }
        throw new IllegalArgumentException("Cannot spawn an entity of type " + type);
    }

    @Override
    public void setBiome(int x, int y, int z, org.bukkit.block.Biome biome) {
        java.util.Objects.requireNonNull(biome, "biome");
        if (biome == org.bukkit.block.Biome.CUSTOM) throw new IllegalArgumentException("Cannot set the custom biome");
        String key = biome.getKey().toString();
        if (!inDimension(() -> core().setBiome(x, y, z, key))) {
            throw new IllegalArgumentException("Cannot set the biome of " + x + "," + y + "," + z + " (unloaded chunk or unknown biome " + key + ")");
        }
    }

    /** The configured feature the tree type grows (the data pack's {@code worldgen/configured_feature}). */
    private static String feature(org.bukkit.TreeType type) {
        String name = switch (type) {
            case TREE -> "oak";
            case BIG_TREE -> "fancy_oak";
            case REDWOOD -> "spruce";
            case TALL_REDWOOD -> "pine";
            case BIRCH -> "birch";
            case JUNGLE -> "mega_jungle_tree";
            case SMALL_JUNGLE -> "jungle_tree_no_vine";
            case COCOA_TREE -> "jungle_tree";
            case JUNGLE_BUSH -> "jungle_bush";
            case RED_MUSHROOM -> "huge_red_mushroom";
            case BROWN_MUSHROOM -> "huge_brown_mushroom";
            case SWAMP -> "swamp_oak";
            case ACACIA -> "acacia";
            case DARK_OAK -> "dark_oak";
            case MEGA_REDWOOD -> "mega_spruce";
            case MEGA_PINE -> "mega_pine";
            case TALL_BIRCH -> "super_birch_bees_0002";
            case CHORUS_PLANT -> "chorus_plant";
            case CRIMSON_FUNGUS -> "crimson_fungus";
            case WARPED_FUNGUS -> "warped_fungus";
            case AZALEA -> "azalea_tree";
            case MANGROVE -> "mangrove";
            case TALL_MANGROVE -> "tall_mangrove";
            case CHERRY -> "cherry";
            case PALE_OAK -> "pale_oak";
            case PALE_OAK_CREAKING -> "pale_oak_creaking";
            // the poplars exist in the API only; the game has no feature for them
            case RED_POPLAR, ORANGE_POPLAR, YELLOW_POPLAR -> null;
        };
        return name == null ? null : "minecraft:" + name;
    }

    /** Grows the tree with the world generator's own feature placement (blocks, light and clients follow). */
    @Override
    public boolean generateTree(Location location, org.bukkit.TreeType type) {
        return generateTree(location, new java.util.Random(), type);
    }

    @Override
    public boolean generateTree(Location location, java.util.Random random, org.bukkit.TreeType type) {
        java.util.Objects.requireNonNull(location, "location");
        java.util.Objects.requireNonNull(type, "type");
        String feature = feature(type);
        long seed = java.util.Objects.requireNonNull(random, "random").nextLong();
        if (feature == null) return false;
        return inDimension(() -> core().placeFeature(location.getBlockX(), location.getBlockY(), location.getBlockZ(), feature, seed));
    }

    @Override
    public boolean generateTree(Location location, java.util.Random random, org.bukkit.TreeType type,
            java.util.function.Consumer<? super org.bukkit.block.BlockState> consumer) {
        return generateTree(location, random, type, consumer, null);
    }

    @Override
    public boolean generateTree(Location location, java.util.Random random, org.bukkit.TreeType type,
            java.util.function.Predicate<? super org.bukkit.block.BlockState> predicate) {
        return generateTree(location, random, type, null, predicate);
    }

    /**
     * Grows the tree, then offers every block it changed (within 14 blocks and from 2 below to 48 above the origin) as a
     * {@code BlockState} to the consumer, or keeps it only when the predicate accepts it (a refused block is put back).
     */
    private boolean generateTree(Location location, java.util.Random random, org.bukkit.TreeType type,
            java.util.function.Consumer<? super org.bukkit.block.BlockState> consumer,
            java.util.function.Predicate<? super org.bukkit.block.BlockState> predicate) {
        java.util.Objects.requireNonNull(location, "location");
        final int r = 14;
        int bx = location.getBlockX();
        int by = location.getBlockY();
        int bz = location.getBlockZ();
        int y0 = Math.max(getMinHeight(), by - 2);
        int y1 = Math.min(getMaxHeight() - 1, by + 48);
        int w = 2 * r + 1;
        int h = y1 - y0 + 1;
        int[] before = new int[w * w * h];
        for (int i = 0; i < before.length; i++) {
            before[i] = new McsBlock(this, bx - r + i % w, y0 + i / (w * w), bz - r + i / w % w).stateId();
        }
        if (!generateTree(location, random, type)) return false;
        for (int i = 0; i < before.length; i++) {
            McsBlock b = new McsBlock(this, bx - r + i % w, y0 + i / (w * w), bz - r + i / w % w);
            if (b.stateId() == before[i]) continue;
            McsBlockState state = new McsBlockState(b);
            if (predicate != null && !predicate.test(state)) {
                b.setBlockData(McsBlockData.ofState(before[i]), false);
            } else if (consumer != null) {
                consumer.accept(state);
                state.update(true, false);
            }
        }
        return true;
    }
    @Override public void setBiome(int x, int z, org.bukkit.block.Biome biome) { setBiome(x, getSeaLevel(), z, biome); }
    @Override public void setBiome(Location l, org.bukkit.block.Biome biome) { setBiome(l.getBlockX(), l.getBlockY(), l.getBlockZ(), biome); }

    @Override
    public org.bukkit.entity.FallingBlock spawnFallingBlock(Location l, org.bukkit.block.data.BlockData data) {
        java.util.Objects.requireNonNull(l, "location");
        java.util.Objects.requireNonNull(data, "data");
        int state = McsBlockData.stateOf(data);
        int id = inDimension(() -> core().spawnFallingBlock(l.getX(), l.getY(), l.getZ(), state));
        if (id < 0) throw new IllegalArgumentException("Cannot spawn a falling block of " + data.getMaterial());
        org.bukkit.entity.FallingBlock block = (org.bukkit.entity.FallingBlock) entityById(id);
        EntityLifeEvents.spawned(block);
        return block;
    }

    @Override
    public org.bukkit.entity.FallingBlock spawnFallingBlock(Location l, org.bukkit.Material material, byte data) {
        if (material == null || !material.isBlock()) throw new IllegalArgumentException("Material must be a block");
        return spawnFallingBlock(l, material.createBlockData());
    }

    @SuppressWarnings("deprecation")
    @Override
    public org.bukkit.entity.FallingBlock spawnFallingBlock(Location l, org.bukkit.material.MaterialData data) {
        return spawnFallingBlock(l, data.getItemType(), data.getData());
    }

    @Override
    public org.bukkit.entity.Arrow spawnArrow(Location l, Vector direction, float speed, float spread) {
        return spawnArrow(l, direction, speed, spread, org.bukkit.entity.Arrow.class);
    }

    @Override
    public <T extends org.bukkit.entity.AbstractArrow> T spawnArrow(Location l, Vector direction, float speed, float spread, Class<T> clazz) {
        java.util.Objects.requireNonNull(l, "location");
        java.util.Objects.requireNonNull(direction, "direction");
        boolean spectral = org.bukkit.entity.SpectralArrow.class.isAssignableFrom(clazz);
        if (!spectral && !clazz.isAssignableFrom(org.bukkit.entity.Arrow.class)) {
            throw new IllegalArgumentException("Cannot spawn an arrow of " + clazz.getSimpleName());
        }
        int id = inDimension(() -> core().spawnArrow(l.getX(), l.getY(), l.getZ(), direction.getX(), direction.getY(), direction.getZ(), speed, spread, spectral));
        if (id < 0) throw new IllegalArgumentException("Cannot spawn an arrow");
        return clazz.cast(entityById(id));
    }

    private Entity entityById(int id) {
        for (Dto.WorldEntityInfo e : core().worldEntities()) {
            if (e.entityId() == id) return Entities.wrap(server, e, dimension);
        }
        throw new IllegalStateException("Spawned entity " + id + " vanished");
    }

    @Override
    public org.bukkit.block.Biome getBiome(int x, int y, int z) {
        String key = inDimension(() -> core().biome(x, y, z));
        if (key == null) return org.bukkit.block.Biome.PLAINS;
        org.bukkit.block.Biome b = org.bukkit.Registry.BIOME.get(org.bukkit.NamespacedKey.fromString(key));
        return b == null ? org.bukkit.block.Biome.PLAINS : b;
    }

    private String biomeKey(int x, int y, int z) {
        String key = inDimension(() -> core().biome(x, y, z));
        return key == null ? "minecraft:plains" : key;
    }

    @Override public double getTemperature(int x, int z) { return getTemperature(x, getSeaLevel(), z); }
    @Override public double getTemperature(int x, int y, int z) { return BiomeClimate.temperature(biomeKey(x, y, z), y); }
    @Override public double getHumidity(int x, int z) { return getHumidity(x, getSeaLevel(), z); }
    @Override public double getHumidity(int x, int y, int z) { return BiomeClimate.humidity(biomeKey(x, y, z)); }

    @Override public org.bukkit.block.Biome getBiome(Location l) { return getBiome(l.getBlockX(), l.getBlockY(), l.getBlockZ()); }
    @Override public boolean isAutoSave() { return true; }
    @Override public void setAutoSave(boolean v) { }
    @Override
    public boolean getPVP() {
        Boolean pvp = getGameRuleValue(org.bukkit.GameRule.PVP);
        return pvp == null || pvp;
    }
    @Override public void setPVP(boolean pvp) { setGameRule(org.bukkit.GameRule.PVP, pvp); }
    @Override public int getViewDistance() { return core().serverSettings().maxViewDistance(); }
    @Override public int getSimulationDistance() { return core().serverSettings().maxViewDistance(); }
    @Override public boolean isHardcore() { return hardcore; }
    @Override public boolean isNatural() { return env == 0; }
    @Override public boolean isUltraWarm() { return env == 1; }
    @Override public boolean hasCeiling() { return env != 0; }
    @Override public boolean hasSkyLight() { return env != 1; }
    @Override public boolean isBedWorks() { return env == 0; }
    @Override public boolean isRespawnAnchorWorks() { return env != 0; }
    @Override public boolean isPiglinSafe() { return env == 1; }
    @Override public boolean hasRaids() { return env == 0; }


    @Override
    public org.bukkit.Chunk getChunkAt(int cx, int cz) {
        return new McsChunk(this, cx, cz);
    }

    @Override public org.bukkit.Chunk getChunkAt(Location l) { return getChunkAt(l.getBlockX() >> 4, l.getBlockZ() >> 4); }
    @Override public org.bukkit.Chunk getChunkAt(org.bukkit.block.Block b) { return getChunkAt(b.getX() >> 4, b.getZ() >> 4); }

    @Override
    public boolean isChunkLoaded(int cx, int cz) {
        for (int[] c : inDimension(() -> core().loadedChunks())) if (c[0] == cx && c[1] == cz) return true;
        return false;
    }

    @Override public boolean isChunkLoaded(org.bukkit.Chunk c) { return isChunkLoaded(c.getX(), c.getZ()); }

    @Override
    public org.bukkit.Chunk[] getLoadedChunks() {
        List<int[]> l = inDimension(() -> core().loadedChunks());
        org.bukkit.Chunk[] out = new org.bukkit.Chunk[l.size()];
        for (int i = 0; i < out.length; i++) out[i] = getChunkAt(l.get(i)[0], l.get(i)[1]);
        return out;
    }

    private final java.util.Set<Long> unloading = new java.util.HashSet<>();

    private void deliverLoad(int x, int z) {
        String[] notice = inDimension(() -> core().call("chunk_take_load", Integer.toString(x), Integer.toString(z)));
        if (notice != null && notice.length > 0) fireLoad(x, z, notice[0].equals("1"));
    }

    void fireLoad(int x, int z, boolean fresh) {
        // A chunk the core generated for this visit has been decorated by now (CraftBukkit: ChunkPopulateEvent
        // comes first, then ChunkLoadEvent with isNewChunk).
        if (fresh) Events.call(new org.bukkit.event.world.ChunkPopulateEvent(getChunkAt(x, z)));
        Events.call(new org.bukkit.event.world.ChunkLoadEvent(getChunkAt(x, z), fresh));
    }

    boolean fireUnload(int x, int z, boolean save) {
        long key = chunkKey(x, z);
        if (!unloading.add(key)) return save;
        try {
            var event = new org.bukkit.event.world.ChunkUnloadEvent(getChunkAt(x, z), save);
            Events.call(event);
            return event.isSaveChunk();
        } finally {
            unloading.remove(key);
        }
    }

    @Override
    public boolean loadChunk(int cx, int cz, boolean generate) {
        boolean loaded = inDimension(() -> core().call("chunk_load", Integer.toString(cx), Integer.toString(cz),
                generate ? "1" : "0") != null);
        if (loaded) deliverLoad(cx, cz);
        return loaded;
    }
    @Override public void loadChunk(int cx, int cz) { loadChunk(cx, cz, true); }
    @Override public void loadChunk(org.bukkit.Chunk c) { loadChunk(c.getX(), c.getZ()); }
    @Override public boolean unloadChunk(int cx, int cz) { return unloadChunk(cx, cz, true); }
    @Override
    public boolean unloadChunk(int cx, int cz, boolean save) {
        if (unloading.contains(chunkKey(cx, cz))) return false;
        deliverLoad(cx, cz);
        if (!unloadChunkRequest(cx, cz)) return false;
        boolean write = fireUnload(cx, cz, save);
        return inDimension(() -> core().call("chunk_finish_unload", Integer.toString(cx), Integer.toString(cz),
                write ? "1" : "0") != null);
    }
    @Override public boolean unloadChunk(org.bukkit.Chunk c) { return unloadChunk(c.getX(), c.getZ()); }
    @Override
    public boolean unloadChunkRequest(int cx, int cz) {
        return inDimension(() -> core().call("chunk_unload_request", Integer.toString(cx), Integer.toString(cz)) != null);
    }
    @Override public boolean refreshChunk(int cx, int cz) { return isChunkLoaded(cx, cz); }
    @Override
    public boolean isChunkGenerated(int cx, int cz) {
        return inDimension(() -> core().call("chunk_generated", Integer.toString(cx), Integer.toString(cz)) != null);
    }

    // no packets for these: accepted and ignored
    @Override public void playEffect(Location l, org.bukkit.Effect e, int data) { }
    @Override public void playEffect(Location l, org.bukkit.Effect e, int data, int radius) { }
    @Override public <T> void playEffect(Location l, org.bukkit.Effect e, T data) { }
    @Override public <T> void playEffect(Location l, org.bukkit.Effect e, T data, int radius) { }
    @Override public void spawnParticle(org.bukkit.Particle p, Location l, int count) { Particles.send(server, this, Particles.EVERYONE, p, l, count, 0, 0, 0, 1, null, false); }
    @Override public void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count) { Particles.send(server, this, Particles.EVERYONE, p, x, y, z, count, 0, 0, 0, 1, null, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, Location l, int count, T data) { Particles.send(server, this, Particles.EVERYONE, p, l, count, 0, 0, 0, 1, data, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, T data) { Particles.send(server, this, Particles.EVERYONE, p, x, y, z, count, 0, 0, 0, 1, data, false); }
    @Override public void spawnParticle(org.bukkit.Particle p, Location l, int count, double ox, double oy, double oz) { Particles.send(server, this, Particles.EVERYONE, p, l, count, ox, oy, oz, 1, null, false); }
    @Override public void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, double ox, double oy, double oz) { Particles.send(server, this, Particles.EVERYONE, p, x, y, z, count, ox, oy, oz, 1, null, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, Location l, int count, double ox, double oy, double oz, T data) { Particles.send(server, this, Particles.EVERYONE, p, l, count, ox, oy, oz, 1, data, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, double ox, double oy, double oz, T data) { Particles.send(server, this, Particles.EVERYONE, p, x, y, z, count, ox, oy, oz, 1, data, false); }
    @Override public void spawnParticle(org.bukkit.Particle p, Location l, int count, double ox, double oy, double oz, double extra) { Particles.send(server, this, Particles.EVERYONE, p, l, count, ox, oy, oz, extra, null, false); }
    @Override public void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, double ox, double oy, double oz, double extra) { Particles.send(server, this, Particles.EVERYONE, p, x, y, z, count, ox, oy, oz, extra, null, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, Location l, int count, double ox, double oy, double oz, double extra, T data) { Particles.send(server, this, Particles.EVERYONE, p, l, count, ox, oy, oz, extra, data, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, double ox, double oy, double oz, double extra, T data) { Particles.send(server, this, Particles.EVERYONE, p, x, y, z, count, ox, oy, oz, extra, data, false); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, Location l, int count, double ox, double oy, double oz, double extra, T data, boolean force) { Particles.send(server, this, Particles.EVERYONE, p, l, count, ox, oy, oz, extra, data, force); }
    @Override public <T> void spawnParticle(org.bukkit.Particle p, double x, double y, double z, int count, double ox, double oy, double oz, double extra, T data, boolean force) { Particles.send(server, this, Particles.EVERYONE, p, x, y, z, count, ox, oy, oz, extra, data, force); }

    // ---- game rules (the core's) ----

    private String[] ruleRow(String name) {
        String shortName = name.startsWith("minecraft:") ? name.substring(10) : name;
        for (String[] row : level(() -> core().gameRules())) {
            String n = row[0].startsWith("minecraft:") ? row[0].substring(10) : row[0];
            if (n.equalsIgnoreCase(shortName)) return row;
        }
        return null;
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T> T getGameRuleValue(org.bukkit.GameRule<T> rule) {
        if (rule == null) throw new IllegalArgumentException("GameRule cannot be null");
        String[] row = ruleRow(rule.getKey().toString());
        if (row == null) return null;
        return (T) ruleValue(row, row[1]);
    }

    private static Object ruleValue(String[] row, String text) {
        return row[2].equals("1") ? (Object) Boolean.parseBoolean(text) : (Object) Integer.valueOf(text);
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T> T getGameRuleDefault(org.bukkit.GameRule<T> rule) {
        String[] row = ruleRow(rule.getKey().toString());
        return row == null ? null : (T) ruleValue(row, row[3]);
    }

    @Override
    public <T> boolean setGameRule(org.bukkit.GameRule<T> rule, T value) {
        if (rule == null) throw new IllegalArgumentException("GameRule cannot be null");
        if (value == null) throw new IllegalArgumentException("Value cannot be null");
        String[] row = ruleRow(rule.getKey().toString());
        String text = value.toString();
        return row != null && level(() -> core().setGameRule(row[0], text));
    }

    @Override
    public String[] getGameRules() {
        List<String> out = new ArrayList<>();
        for (String[] row : level(() -> core().gameRules())) out.add(row[0]);
        return out.toArray(new String[0]);
    }

    @Override public boolean isGameRule(String rule) { return rule != null && ruleRow(rule) != null; }

    // ---- block data, height maps, chunks ----

    @Override public org.bukkit.block.data.BlockData getBlockData(int x, int y, int z) { return getBlockAt(x, y, z).getBlockData(); }
    @Override public org.bukkit.block.data.BlockData getBlockData(Location l) { return getBlockAt(l).getBlockData(); }
    @Override public void setBlockData(int x, int y, int z, org.bukkit.block.data.BlockData data) { getBlockAt(x, y, z).setBlockData(data); }
    @Override public void setBlockData(Location l, org.bukkit.block.data.BlockData data) { getBlockAt(l).setBlockData(data); }
    @Override public int getHighestBlockYAt(int x, int z, org.bukkit.HeightMap map) { return getHighestBlockYAt(x, z); }
    @Override public int getHighestBlockYAt(Location l, org.bukkit.HeightMap map) { return getHighestBlockYAt(l.getBlockX(), l.getBlockZ()); }
    @Override public Block getHighestBlockAt(int x, int z, org.bukkit.HeightMap map) { return getHighestBlockAt(x, z); }
    @Override public Block getHighestBlockAt(Location l, org.bukkit.HeightMap map) { return getHighestBlockAt(l); }
    @Override public org.bukkit.Chunk getChunkAt(int cx, int cz, boolean generate) { return getChunkAt(cx, cz); }
    @Override public org.bukkit.block.Biome getBiome(int x, int z) { return getBiome(x, getSeaLevel(), z); }
    @Override public int getLogicalHeight() { return env == 0 ? 384 : env == 1 ? 128 : 256; }
    @Override public boolean canGenerateStructures() { return true; }
    @Override public java.io.File getWorldFolder() { return created() ? new java.io.File(server.getWorldContainer(), name) : new java.io.File(name); }
    @Override @SuppressWarnings("deprecation") public org.bukkit.WorldType getWorldType() { return org.bukkit.WorldType.NORMAL; }
    @Override public org.bukkit.generator.ChunkGenerator getGenerator() { return null; }
    @Override public org.bukkit.generator.BiomeProvider getBiomeProvider() { return null; }
    @Override public List<org.bukkit.generator.BlockPopulator> getPopulators() { return new ArrayList<>(); }
    @Override
    public List<org.bukkit.Raid> getRaids() {
        List<org.bukkit.Raid> out = new ArrayList<>();
        if (dimension != 0) return out;
        String[] lines = core().call("raid_list");
        if (lines != null) for (String line : lines) out.add(McsRaid.ofLine(server, line));
        return out;
    }

    @Override
    public org.bukkit.Raid locateNearestRaid(Location location, int radius) {
        Objects.requireNonNull(location, "location");
        if (dimension != 0) return null;
        String[] id = core().call("locate_raid", Integer.toString(location.getBlockX()), Integer.toString(location.getBlockY()),
                Integer.toString(location.getBlockZ()), Integer.toString(radius));
        if (id == null || id.length < 1) return null;
        String[] line = core().call("raid_get", id[0]);
        return line == null || line.length < 1 ? null : McsRaid.ofLine(server, line[0]);
    }

    @Override
    public org.bukkit.util.StructureSearchResult locateNearestStructure(Location origin, org.bukkit.generator.structure.Structure structure, int radius, boolean findUnexplored) {
        Objects.requireNonNull(structure, "structure");
        return Locate.structures(this, origin, List.of(structure.getKey().getKey()), radius);
    }

    @Override
    public org.bukkit.util.StructureSearchResult locateNearestStructure(Location origin, org.bukkit.generator.structure.StructureType type, int radius, boolean findUnexplored) {
        Objects.requireNonNull(type, "structureType");
        return Locate.structures(this, origin, Locate.structuresOf(type), radius);
    }

    @Override
    public Location locateNearestStructure(Location origin, org.bukkit.StructureType type, int radius, boolean findUnexplored) {
        Objects.requireNonNull(type, "structureType");
        return Locate.legacy(this, origin, type, radius);
    }

    @Override
    public org.bukkit.util.BiomeSearchResult locateNearestBiome(Location origin, int radius, org.bukkit.block.Biome... biomes) {
        return locateNearestBiome(origin, radius, 32, 64, biomes);
    }

    @Override
    public org.bukkit.util.BiomeSearchResult locateNearestBiome(Location origin, int radius, int horizontalStep, int verticalStep, org.bukkit.block.Biome... biomes) {
        return Locate.biomes(this, origin, radius, biomes);
    }

    String key() { return key; }
    @Override public java.util.Set<org.bukkit.FeatureFlag> getFeatureFlags() { return java.util.Set.of(); }
    @Override public java.util.Set<String> getListeningPluginChannels() { return java.util.Set.of(); }

    @Override
    public void sendPluginMessage(org.bukkit.plugin.Plugin source, String channel, byte[] message) {
        org.bukkit.plugin.messaging.StandardMessenger.validatePluginMessage(server.getMessenger(), source, channel, message);
    }

    @Override
    public Collection<org.bukkit.Chunk> getIntersectingChunks(org.bukkit.util.BoundingBox box) {
        List<org.bukkit.Chunk> out = new ArrayList<>();
        for (int cx = (int) Math.floor(box.getMinX()) >> 4; cx <= (int) Math.floor(box.getMaxX()) >> 4; cx++) {
            for (int cz = (int) Math.floor(box.getMinZ()) >> 4; cz <= (int) Math.floor(box.getMaxZ()) >> 4; cz++) {
                out.add(getChunkAt(cx, cz));
            }
        }
        return out;
    }

    @Override
    public Collection<Entity> getNearbyEntities(org.bukkit.util.BoundingBox box) {
        return getNearbyEntities(box, null);
    }

    @Override
    public Collection<Entity> getNearbyEntities(org.bukkit.util.BoundingBox box, Predicate<? super Entity> filter) {
        Location centre = new Location(this, box.getCenterX(), box.getCenterY(), box.getCenterZ());
        List<Entity> out = new ArrayList<>();
        for (Entity e : server.nearbyEntities(centre, box.getWidthX() / 2 + 1, box.getHeight() / 2 + 1, box.getWidthZ() / 2 + 1, null)) {
            if (!e.getBoundingBox().overlaps(box)) continue;
            if (filter == null || filter.test(e)) out.add(e);
        }
        return out;
    }

    @Override
    public Collection<Player> getPlayersSeeingChunk(int cx, int cz) {
        int range = core().serverSettings().maxViewDistance();
        List<Player> out = new ArrayList<>();
        for (Player p : getPlayers()) {
            Location l = p.getLocation();
            if (Math.abs((l.getBlockX() >> 4) - cx) <= range && Math.abs((l.getBlockZ() >> 4) - cz) <= range) out.add(p);
        }
        return out;
    }

    @Override public Collection<Player> getPlayersSeeingChunk(org.bukkit.Chunk chunk) { return getPlayersSeeingChunk(chunk.getX(), chunk.getZ()); }

    // ---- forced chunks and plugin tickets ----

    private final java.util.Map<Long, java.util.Set<org.bukkit.plugin.Plugin>> tickets = new java.util.concurrent.ConcurrentHashMap<>();

    private static long chunkKey(int x, int z) { return ((long) x << 32) | (z & 0xFFFFFFFFL); }

    private boolean pinChunk(int x, int z, boolean pin) {
        return inDimension(() -> core().call("chunk_pin", Integer.toString(x), Integer.toString(z),
                pin ? "1" : "0") != null);
    }

    @Override
    public boolean isChunkForceLoaded(int x, int z) {
        return inDimension(() -> core().call("chunk_forced", Integer.toString(x), Integer.toString(z)) != null);
    }

    @Override
    public void setChunkForceLoaded(int x, int z, boolean force) {
        if (inDimension(() -> core().call("chunk_force", Integer.toString(x), Integer.toString(z),
                force ? "1" : "0")) == null) {
            throw new IllegalStateException("Could not change forced chunk " + x + ", " + z);
        }
        if (force) deliverLoad(x, z);
    }

    @Override
    public Collection<org.bukkit.Chunk> getForceLoadedChunks() {
        List<org.bukkit.Chunk> out = new ArrayList<>();
        String[] rows = inDimension(() -> core().call("chunk_forced_list"));
        if (rows != null) for (String row : rows) {
            String[] pair = row.split(",", 2);
            out.add(getChunkAt(Integer.parseInt(pair[0]), Integer.parseInt(pair[1])));
        }
        return List.copyOf(out);
    }

    @Override public boolean isChunkInUse(int x, int z) { return isChunkLoaded(x, z); }

    @Override
    public boolean addPluginChunkTicket(int x, int z, org.bukkit.plugin.Plugin plugin) {
        if (plugin == null) throw new IllegalArgumentException("Plugin is required");
        if (!plugin.isEnabled()) throw new IllegalStateException("Plugin is disabled");
        long key = chunkKey(x, z);
        boolean first = !tickets.containsKey(key);
        if (first && !pinChunk(x, z, true)) return false;
        boolean added = tickets.computeIfAbsent(key, k -> java.util.concurrent.ConcurrentHashMap.newKeySet()).add(plugin);
        if (first) deliverLoad(x, z);
        return added;
    }

    @Override
    public boolean removePluginChunkTicket(int x, int z, org.bukkit.plugin.Plugin plugin) {
        java.util.Set<org.bukkit.plugin.Plugin> set = tickets.get(chunkKey(x, z));
        if (set == null || !set.contains(plugin)) return false;
        long key = chunkKey(x, z);
        if (set.size() == 1 && !pinChunk(x, z, false)) return false;
        set.remove(plugin);
        if (set.isEmpty()) tickets.remove(key);
        return true;
    }

    @Override
    public Collection<org.bukkit.plugin.Plugin> getPluginChunkTickets(int x, int z) {
        java.util.Set<org.bukkit.plugin.Plugin> set = tickets.get(chunkKey(x, z));
        return set == null ? List.of() : new ArrayList<>(set);
    }

    @Override
    public java.util.Map<org.bukkit.plugin.Plugin, Collection<org.bukkit.Chunk>> getPluginChunkTickets() {
        java.util.Map<org.bukkit.plugin.Plugin, Collection<org.bukkit.Chunk>> out = new java.util.HashMap<>();
        tickets.forEach((k, plugins) -> {
            for (org.bukkit.plugin.Plugin p : plugins) {
                out.computeIfAbsent(p, x -> new ArrayList<>()).add(getChunkAt((int) (k >> 32), (int) k.longValue()));
            }
        });
        return out;
    }

    // ---- metadata, spawn settings, hardcore ----

    private final java.util.Map<String, java.util.Map<org.bukkit.plugin.Plugin, org.bukkit.metadata.MetadataValue>> metadata =
            new java.util.concurrent.ConcurrentHashMap<>();

    @Override
    public void setMetadata(String key, org.bukkit.metadata.MetadataValue value) {
        if (value == null || value.getOwningPlugin() == null) throw new IllegalArgumentException("Plugin cannot be null");
        metadata.computeIfAbsent(key, k -> new java.util.concurrent.ConcurrentHashMap<>()).put(value.getOwningPlugin(), value);
    }

    @Override
    public List<org.bukkit.metadata.MetadataValue> getMetadata(String key) {
        java.util.Map<org.bukkit.plugin.Plugin, org.bukkit.metadata.MetadataValue> m = metadata.get(key);
        return m == null ? new ArrayList<>() : new ArrayList<>(m.values());
    }

    @Override public boolean hasMetadata(String key) { java.util.Map<?, ?> m = metadata.get(key); return m != null && !m.isEmpty(); }

    @Override
    public void removeMetadata(String key, org.bukkit.plugin.Plugin plugin) {
        if (plugin == null) throw new IllegalArgumentException("Plugin cannot be null");
        java.util.Map<org.bukkit.plugin.Plugin, ?> m = metadata.get(key);
        if (m != null) m.remove(plugin);
    }

    private final java.util.EnumMap<org.bukkit.entity.SpawnCategory, Integer> spawnLimits = new java.util.EnumMap<>(org.bukkit.entity.SpawnCategory.class);
    private final java.util.EnumMap<org.bukkit.entity.SpawnCategory, Long> spawnTicks = new java.util.EnumMap<>(org.bukkit.entity.SpawnCategory.class);

    {
        spawnLimits.put(org.bukkit.entity.SpawnCategory.MONSTER, 70);
        spawnLimits.put(org.bukkit.entity.SpawnCategory.ANIMAL, 10);
        spawnLimits.put(org.bukkit.entity.SpawnCategory.WATER_ANIMAL, 5);
        spawnLimits.put(org.bukkit.entity.SpawnCategory.WATER_AMBIENT, 20);
        spawnLimits.put(org.bukkit.entity.SpawnCategory.WATER_UNDERGROUND_CREATURE, 5);
        spawnLimits.put(org.bukkit.entity.SpawnCategory.AMBIENT, 15);
        spawnTicks.put(org.bukkit.entity.SpawnCategory.ANIMAL, 400L);
    }

    private static void checkCategory(org.bukkit.entity.SpawnCategory c) {
        if (c == null) throw new IllegalArgumentException("SpawnCategory cannot be null");
        if (c == org.bukkit.entity.SpawnCategory.MISC) throw new IllegalArgumentException("SpawnCategory." + c + " are not supported.");
    }

    @Override public int getSpawnLimit(org.bukkit.entity.SpawnCategory c) { checkCategory(c); return spawnLimits.getOrDefault(c, 0); }
    @Override public void setSpawnLimit(org.bukkit.entity.SpawnCategory c, int limit) { checkCategory(c); spawnLimits.put(c, limit); }
    @Override public long getTicksPerSpawns(org.bukkit.entity.SpawnCategory c) { checkCategory(c); return spawnTicks.getOrDefault(c, 1L); }
    @Override public void setTicksPerSpawns(org.bukkit.entity.SpawnCategory c, int ticks) { checkCategory(c); spawnTicks.put(c, (long) ticks); }
    @Override public int getAnimalSpawnLimit() { return getSpawnLimit(org.bukkit.entity.SpawnCategory.ANIMAL); }
    @Override public void setAnimalSpawnLimit(int n) { setSpawnLimit(org.bukkit.entity.SpawnCategory.ANIMAL, n); }
    @Override public int getMonsterSpawnLimit() { return getSpawnLimit(org.bukkit.entity.SpawnCategory.MONSTER); }
    @Override public void setMonsterSpawnLimit(int n) { setSpawnLimit(org.bukkit.entity.SpawnCategory.MONSTER, n); }
    @Override public int getAmbientSpawnLimit() { return getSpawnLimit(org.bukkit.entity.SpawnCategory.AMBIENT); }
    @Override public void setAmbientSpawnLimit(int n) { setSpawnLimit(org.bukkit.entity.SpawnCategory.AMBIENT, n); }
    @Override public int getWaterAnimalSpawnLimit() { return getSpawnLimit(org.bukkit.entity.SpawnCategory.WATER_ANIMAL); }
    @Override public void setWaterAnimalSpawnLimit(int n) { setSpawnLimit(org.bukkit.entity.SpawnCategory.WATER_ANIMAL, n); }
    @Override public int getWaterAmbientSpawnLimit() { return getSpawnLimit(org.bukkit.entity.SpawnCategory.WATER_AMBIENT); }
    @Override public void setWaterAmbientSpawnLimit(int n) { setSpawnLimit(org.bukkit.entity.SpawnCategory.WATER_AMBIENT, n); }
    @Override public int getWaterUndergroundCreatureSpawnLimit() { return getSpawnLimit(org.bukkit.entity.SpawnCategory.WATER_UNDERGROUND_CREATURE); }
    @Override public void setWaterUndergroundCreatureSpawnLimit(int n) { setSpawnLimit(org.bukkit.entity.SpawnCategory.WATER_UNDERGROUND_CREATURE, n); }
    @Override public long getTicksPerAnimalSpawns() { return getTicksPerSpawns(org.bukkit.entity.SpawnCategory.ANIMAL); }
    @Override public void setTicksPerAnimalSpawns(int n) { setTicksPerSpawns(org.bukkit.entity.SpawnCategory.ANIMAL, n); }
    @Override public long getTicksPerMonsterSpawns() { return getTicksPerSpawns(org.bukkit.entity.SpawnCategory.MONSTER); }
    @Override public void setTicksPerMonsterSpawns(int n) { setTicksPerSpawns(org.bukkit.entity.SpawnCategory.MONSTER, n); }
    @Override public long getTicksPerAmbientSpawns() { return getTicksPerSpawns(org.bukkit.entity.SpawnCategory.AMBIENT); }
    @Override public void setTicksPerAmbientSpawns(int n) { setTicksPerSpawns(org.bukkit.entity.SpawnCategory.AMBIENT, n); }
    @Override public long getTicksPerWaterSpawns() { return getTicksPerSpawns(org.bukkit.entity.SpawnCategory.WATER_ANIMAL); }
    @Override public void setTicksPerWaterSpawns(int n) { setTicksPerSpawns(org.bukkit.entity.SpawnCategory.WATER_ANIMAL, n); }
    @Override public long getTicksPerWaterAmbientSpawns() { return getTicksPerSpawns(org.bukkit.entity.SpawnCategory.WATER_AMBIENT); }
    @Override public void setTicksPerWaterAmbientSpawns(int n) { setTicksPerSpawns(org.bukkit.entity.SpawnCategory.WATER_AMBIENT, n); }
    @Override public long getTicksPerWaterUndergroundCreatureSpawns() { return getTicksPerSpawns(org.bukkit.entity.SpawnCategory.WATER_UNDERGROUND_CREATURE); }
    @Override public void setTicksPerWaterUndergroundCreatureSpawns(int n) { setTicksPerSpawns(org.bukkit.entity.SpawnCategory.WATER_UNDERGROUND_CREATURE, n); }

    private boolean allowMonsters = true;
    private boolean allowAnimals = true;
    private boolean keepSpawnInMemory;
    private boolean hardcore;

    @Override public boolean getAllowAnimals() { return allowAnimals; }
    @Override public boolean getAllowMonsters() { return allowMonsters; }
    @Override public void setSpawnFlags(boolean monsters, boolean animals) { allowMonsters = monsters; allowAnimals = animals; }
    @Override public boolean getKeepSpawnInMemory() { return keepSpawnInMemory; }
    @Override public void setKeepSpawnInMemory(boolean keep) { keepSpawnInMemory = keep; }
    @Override public void setHardcore(boolean value) { hardcore = value; }

    // ---- spawning by class ----

    private static org.bukkit.entity.EntityType typeFor(Class<? extends Entity> cls) {
        if (cls == null) throw new IllegalArgumentException("Cannot spawn null class");
        for (org.bukkit.entity.EntityType t : org.bukkit.entity.EntityType.values()) {
            if (t != org.bukkit.entity.EntityType.UNKNOWN && t.getEntityClass() == cls) return t;
        }
        throw new IllegalArgumentException("Cannot spawn an entity for " + cls.getName());
    }

    @Override public <T extends Entity> T spawn(Location l, Class<T> cls) { return spawn(l, cls, (Consumer<? super T>) null); }

    @Override
    public <T extends Entity> T spawn(Location l, Class<T> cls, boolean randomizeData, Consumer<? super T> init) {
        return spawn(l, cls, init);
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T extends Entity> T spawn(Location l, Class<T> cls, Consumer<? super T> init) {
        T e = (T) spawnEntity(l, typeFor(cls));
        if (init != null) init.accept(e);
        return e;
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T extends LivingEntity> T spawn(Location l, Class<T> cls, org.bukkit.event.entity.CreatureSpawnEvent.SpawnReason reason,
            boolean randomizeData, Consumer<? super T> init) {
        T e = (T) spawnEntity(l, typeFor(cls));
        if (init != null) init.accept(e);
        return e;
    }

    // ---- notes, particles (no packets: nothing is shown), ray casts ----

    @Override
    public void playNote(Location l, org.bukkit.Instrument instrument, org.bukkit.Note note) {
        String sound = switch (instrument) {
            case PIANO -> "harp";
            case BASS_DRUM -> "basedrum";
            case SNARE_DRUM -> "snare";
            case STICKS -> "hat";
            case BASS_GUITAR -> "bass";
            case FLUTE -> "flute";
            case BELL -> "bell";
            case GUITAR -> "guitar";
            case CHIME -> "chime";
            case XYLOPHONE -> "xylophone";
            case IRON_XYLOPHONE -> "iron_xylophone";
            case COW_BELL -> "cow_bell";
            case DIDGERIDOO -> "didgeridoo";
            case BIT -> "bit";
            case BANJO -> "banjo";
            case PLING -> "pling";
            default -> "harp";
        };
        float pitch = (float) Math.pow(2.0, (note.getId() - 12) / 12.0);
        playSound(l, "minecraft:block.note_block." + sound, 3.0f, pitch);
    }


    @Override
    public org.bukkit.util.RayTraceResult rayTraceBlocks(Location start, org.bukkit.util.Vector direction, double max) {
        return Rays.blocks(this, start, direction, max, org.bukkit.FluidCollisionMode.NEVER, false);
    }

    @Override
    public org.bukkit.util.RayTraceResult rayTraceBlocks(Location start, org.bukkit.util.Vector direction, double max, org.bukkit.FluidCollisionMode mode) {
        return Rays.blocks(this, start, direction, max, mode, false);
    }

    @Override
    public org.bukkit.util.RayTraceResult rayTraceBlocks(Location start, org.bukkit.util.Vector direction, double max,
            org.bukkit.FluidCollisionMode mode, boolean ignorePassable) {
        return Rays.blocks(this, start, direction, max, mode, ignorePassable);
    }

    @Override
    public org.bukkit.util.RayTraceResult rayTraceEntities(Location start, org.bukkit.util.Vector direction, double max) {
        return Rays.entities(this, start, direction, max, 0.0, null);
    }

    @Override
    public org.bukkit.util.RayTraceResult rayTraceEntities(Location start, org.bukkit.util.Vector direction, double max, double raySize) {
        return Rays.entities(this, start, direction, max, raySize, null);
    }

    @Override
    public org.bukkit.util.RayTraceResult rayTraceEntities(Location start, org.bukkit.util.Vector direction, double max, double raySize,
            Predicate<? super Entity> filter) {
        return Rays.entities(this, start, direction, max, raySize, filter);
    }

    @Override
    public org.bukkit.util.RayTraceResult rayTraceEntities(Location start, org.bukkit.util.Vector direction, double max,
            Predicate<? super Entity> filter) {
        return Rays.entities(this, start, direction, max, 0.0, filter);
    }

    @Override
    public org.bukkit.util.RayTraceResult rayTrace(Location start, org.bukkit.util.Vector direction, double max,
            org.bukkit.FluidCollisionMode mode, boolean ignorePassable, double raySize, Predicate<? super Entity> filter) {
        return Rays.any(this, start, direction, max, mode, ignorePassable, raySize, filter);
    }

    // ---- API round 9 ----

    @Override
    public boolean regenerateChunk(int x, int z) {
        // CraftBukkit's answer too: regenerating a loaded chunk in place is not supported.
        throw new UnsupportedOperationException("Not supported in this Minecraft version! Unless you can fix it, this is not a bug :)");
    }

    /** Grows the tree, then hands every block it changed to the delegate instead of keeping it in the world. */
    @Override
    public boolean generateTree(Location location, org.bukkit.TreeType type, org.bukkit.BlockChangeDelegate delegate) {
        java.util.Objects.requireNonNull(delegate, "delegate");
        java.util.List<org.bukkit.block.BlockState> changed = new ArrayList<>();
        boolean grown = generateTree(location, new java.util.Random(), type, null, state -> {
            changed.add(state);
            return false;
        });
        if (!grown) return false;
        for (org.bukkit.block.BlockState s : changed) delegate.setBlockData(s.getX(), s.getY(), s.getZ(), s.getBlockData());
        return true;
    }

    private World.Spigot spigot;

    @Override
    public World.Spigot spigot() {
        if (spigot == null) {
            spigot = new World.Spigot() {
                @Override
                public org.bukkit.entity.LightningStrike strikeLightning(Location loc, boolean isSilent) {
                    return McsWorld.this.strikeLightning(loc);
                }

                @Override
                public org.bukkit.entity.LightningStrike strikeLightningEffect(Location loc, boolean isSilent) {
                    return McsWorld.this.strikeLightningEffect(loc);
                }
            };
        }
        return spigot;
    }

    /** {@code LivingEntity.launchProjectile}: the projectile leaves the shooter's eye along its look direction (or with {@code velocity}). */
    @SuppressWarnings("unchecked")
    <T extends org.bukkit.entity.Projectile> T launch(LivingEntity shooter, Class<T> cls, Vector velocity) {
        Location eye = shooter.getEyeLocation();
        Vector direction = eye.getDirection();
        if (org.bukkit.entity.AbstractArrow.class.isAssignableFrom(cls)) {
            Vector v = velocity == null ? direction : velocity.clone().normalize();
            float speed = velocity == null ? 3.0f : (float) velocity.length();
            return (T) spawnArrow(eye, v, speed, 0f, (Class<? extends org.bukkit.entity.AbstractArrow>) cls);
        }
        String kind = Api9.projectileKind(cls);
        if (kind == null) throw new IllegalArgumentException("Projectile " + cls.getSimpleName() + " is not supported by Composter");
        Vector v = velocity != null ? velocity.clone() : direction.clone().multiply(Api9.speed(kind));
        double dy = kind.endsWith("fireball") ? 0 : -0.1;
        String[] r = inDimension(() -> core().call("launch_projectile", Integer.toString(shooter.getEntityId()), kind,
                Double.toString(eye.getX()), Double.toString(eye.getY() + dy), Double.toString(eye.getZ()),
                Double.toString(v.getX()), Double.toString(v.getY()), Double.toString(v.getZ())));
        if (r == null || r.length < 1) throw new IllegalArgumentException("The projectile launch was refused");
        return (T) entityById(Integer.parseInt(r[0]));
    }

    /** The entities of ender pearls in flight that {@code owner} threw. */
    java.util.List<Entity> enderPearlsOf(UUID owner) {
        java.util.List<Entity> out = new ArrayList<>();
        String[] ids = inDimension(() -> core().call("ender_pearls", owner.toString()));
        if (ids != null) for (String id : ids) out.add(entityById(Integer.parseInt(id)));
        return out;
    }

    String biomeKeyAt(int x, int y, int z) { return biomeKey(x, y, z); }

    /** The block state ids of a chunk, one row of 256 comma-separated ids per y from {@code minY} to {@code maxY}. */
    String[] chunkStates(int cx, int cz, int minY, int maxY) {
        String[] rows = inDimension(() -> core().call("chunk_states", Integer.toString(cx), Integer.toString(cz),
                Integer.toString(minY), Integer.toString(maxY)));
        if (rows == null) throw new IllegalStateException("The chunk " + cx + "," + cz + " is not loaded");
        return rows;
    }

    /** The positions ({@code x;y;z}) of the block entities of a loaded chunk. */
    String[] chunkTiles(int cx, int cz) {
        String[] tiles = inDimension(() -> core().call("chunk_tiles", Integer.toString(cx), Integer.toString(cz)));
        return tiles == null ? new String[0] : tiles;
    }

    @Override
    public org.bukkit.ChunkSnapshot getEmptyChunkSnapshot(int x, int z, boolean includeBiome, boolean includeBiomeTemperature) {
        return McsChunkSnapshot.capture(this, x, z, includeBiome || includeBiomeTemperature, true);
    }

    /** The entity of the core with this id (a projectile, a mob ...); throws when it has vanished. */
    Entity entityWithId(int id) { return entityById(id); }
}
