package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;

import dev.composter.bridge.Dto.*;

/**
 * In-memory {@link CoreBackend}. Behaves like the contract of {@code CoreApi}: every call must come from the
 * "tick thread" (the thread that called {@link #tickThread}); others get {@link IllegalStateException}.
 * Setters and sent sidebars are recorded so tests can assert on them.
 */
final class FakeBackend implements CoreBackend {
    final java.util.Map<Long, int[]> enchanting = new java.util.HashMap<>();
    final java.util.Map<Long, int[]> anvils = new java.util.HashMap<>();
    @Override public int[] anvilState(long id) { int[] state = anvils.get(id); return state == null ? null : state.clone(); }
    @Override public String anvilRename(long id) { return anvils.containsKey(id) ? "Blade" : null; }
    @Override public boolean setAnvilState(long id, int[] state) {
        if (!anvils.containsKey(id) || state.length != 3) return false;
        anvils.put(id, state.clone()); return true;
    }
    @Override public int[] enchantmentOffers(long id) {
        int[] state = enchanting.get(id);
        return state == null ? null : state.clone();
    }
    @Override public boolean setEnchantmentOffers(long id, int[] values) {
        int[] state = enchanting.get(id);
        if (state == null || values.length != 9) return false;
        System.arraycopy(values, 0, state, 1, 9);
        return true;
    }
    /** The xt-style operations of the sixth API round: recorded, answered from {@link #callAnswers}. */
    final java.util.Set<String> forcedChunks = new java.util.TreeSet<>();
    final List<String> extCalls = new ArrayList<>();
    final Map<String, String[]> callAnswers = new HashMap<>();
    /** The state behind {@code mob_prop}/{@code set_mob_prop}, keyed by "id key". */
    final Map<String, String> mobProps = new HashMap<>();
    /** The entity data of the core ({@code entity_data}): "id key" -> hex network NBT of {v: value}. */
    final Map<String, String> entityData = new HashMap<>();
    /** The trial spawner configurations written with {@code trial_config_set}: "x,y,z,ominous" -> hex network NBT. */
    final Map<String, String> trialConfigs = new HashMap<>();
    /** The structure blocks' settings ({@code structblock_get}): "x,y,z" -> the 18 fields. */
    final Map<String, String[]> structBlocks = new HashMap<>();
    @Override public Dto.PlayerStatus playerStatus(UUID id) { return online(id) ? new Dto.PlayerStatus(0, 0, 300, 0, 0, 20, 0) : null; }
    /** The boolean game rules the fake knows ({@code gameRules}/{@code setGameRule}). */
    final Map<String, String> boolRules = new LinkedHashMap<>(Map.of("minecraft:pvp", "true"));
    @Override public List<String[]> gameRules() {
        List<String[]> out = new ArrayList<>();
        boolRules.forEach((k, v) -> out.add(new String[] {k, v, "1"}));
        return out;
    }
    @Override public boolean setGameRule(String name, String value) {
        if (!boolRules.containsKey(name)) return false;
        boolRules.put(name, value);
        return true;
    }
    /** The signs written through {@code sign_set}, keyed "x,y,z": 8 lines, front colour and glow, back colour and glow, waxed. */
    final Map<String, String[]> signs = new HashMap<>();
    /** Advancements a plugin loaded through {@code adv_load}. */
    final java.util.Set<String> customAdvancements = new java.util.TreeSet<>();
    /** The answers of {@link #callStacks}, by op; absent means the op failed. */
    final Map<String, StackAnswer> stackAnswers = new HashMap<>();
    /** The values of vehicles, withers and skulls ({@code "<id> <key>"} to the answer), written by the {@code *_set} operations. */
    final Map<String, String[]> vehicleState = new HashMap<>();
    @Override public int spawnMob(String type, Pos position) {
        return type.endsWith("boat") || type.endsWith("minecart") || type.endsWith("raft") ? addWorldEntity(type, false) : -1;
    }
    private static String stateKey(String op, String[] args) {
        String base = args[0] + " " + args[1];
        // wither targets are per head, the spawner of a minecart per setting
        return (op.equals("wither_get") || op.equals("wither_set")) && args[1].equals("target") ? base + " " + args[2] : base;
    }
    @Override public String[] call(String op, String... args) {
        extCalls.add(op + " " + String.join(" ", args));
        if ((op.equals("vehicle_get") || op.equals("wither_get")) && vehicleState.containsKey(stateKey(op, args))) {
            return vehicleState.get(stateKey(op, args));
        }
        if (op.equals("vehicle_set") && args[1].equals("spawner")) return new String[0]; // recorded only
        if (op.equals("vehicle_set") || op.equals("wither_set")) {
            int from = op.equals("wither_set") && args[1].equals("target") ? 3 : 2;
            vehicleState.put(stateKey(op, args), Arrays.copyOfRange(args, from, args.length));
            return new String[0];
        }
        if (op.equals("skull_get") && vehicleState.containsKey(args[0] + " skull")) return vehicleState.get(args[0] + " skull");
        if (op.equals("skull_set")) { vehicleState.put(args[0] + " skull", new String[] {args[1]}); return new String[0]; }
        if (op.equals("block_info") && !callAnswers.containsKey(op)) {
            boolean air = args[0].endsWith("air");
            return new String[] {air ? "0" : "1", air ? "0" : "1", air ? "0" : "1.5", "6", "0.6", args[0].endsWith("planks") ? "1" : "0",
                    args[0].endsWith("planks") ? "1" : "0", args[0].equals("sand") ? "1" : "0", args[0].endsWith("door") ? "1" : "0"};
        }
        if (op.equals("item_info") && !callAnswers.containsKey(op)) {
            return new String[] {args[0].equals("bread") ? "1" : "0", "0", args[0].equals("coal") ? "1" : "0",
                    args[0].equals("wheat") ? "65" : "0", args[0].equals("mushroom_stew") ? "minecraft:bowl" : ""};
        }
        if (op.equals("chunk_force") && !callAnswers.containsKey(op)) {
            String pair = args[0] + "," + args[1];
            if (args[2].equals("1")) forcedChunks.add(pair); else forcedChunks.remove(pair);
            return new String[0];
        }
        if (op.equals("chunk_forced")) return forcedChunks.contains(args[0] + "," + args[1]) ? new String[0] : null;
        if (op.equals("chunk_forced_list")) return forcedChunks.toArray(String[]::new);
        if (op.equals("sign_get") && !callAnswers.containsKey(op)) {
            return signs.getOrDefault(args[0] + "," + args[1] + "," + args[2], new String[] {"", "", "", "", "", "", "", "", "15", "0", "15", "0", "0"}).clone();
        }
        if (op.equals("sign_set") && !callAnswers.containsKey(op)) {
            signs.put(args[0] + "," + args[1] + "," + args[2], Arrays.copyOfRange(args, 3, args.length));
            return new String[0];
        }
        if (op.equals("structblock_get") && !callAnswers.containsKey(op)) {
            return structBlocks.computeIfAbsent(args[0] + "," + args[1] + "," + args[2], k -> new String[] {"", "", "", "0", "1", "0", "0", "0", "0",
                    "0", "0", "1", "1", "0", "1", "1.0", "0", "0"}).clone();
        }
        if (op.equals("structblock_set") && !callAnswers.containsKey(op)) {
            String[] f = structBlocks.computeIfAbsent(args[0] + "," + args[1] + "," + args[2], k -> new String[] {"", "", "", "0", "1", "0", "0", "0", "0",
                    "0", "0", "1", "1", "0", "1", "1.0", "0", "0"});
            int[] at = {0, 1, 2, 3, 6, 9, 10, 11, 12, 13, 14, 15, 16};
            String[] keys = {"name", "author", "metadata", "offset", "size", "rotation", "mirror", "mode", "ignore_entities", "show_air",
                    "show_bounding_box", "integrity", "seed"};
            int k = Arrays.asList(keys).indexOf(args[3]);
            if (k < 0) return null;
            for (int j = 4; j < args.length; j++) f[at[k] + j - 4] = args[j];
            return new String[0];
        }
        if (op.equals("container_create") && !callAnswers.containsKey(op)) {
            int slots = args[0].equals("hopper") ? 5 : 9;
            long id = nextContainer++;
            containers.put(id, new Stack[slots]);
            containerTitles.put(id, args[1]);
            return new String[] {Long.toString(id)};
        }
        if (op.equals("trial_config") && !callAnswers.containsKey(op)) {
            String key = args[0] + "," + args[1] + "," + args[2] + "," + args[3];
            Map<String, Object> cfg = new java.util.LinkedHashMap<>();
            cfg.put("spawn_range", 4);
            cfg.put("total_mobs", 6f);
            cfg.put("simultaneous_mobs", 2f);
            cfg.put("total_mobs_added_per_player", 2f);
            cfg.put("simultaneous_mobs_added_per_player", 1f);
            cfg.put("loot_tables_to_eject", new java.util.ArrayList<Object>());
            return new String[] {trialConfigs.getOrDefault(key, Nbt.toHex(Nbt.write(new java.util.LinkedHashMap<>(Map.of("v", cfg)))))};
        }
        if (op.equals("trial_config_set") && !callAnswers.containsKey(op)) {
            trialConfigs.put(args[0] + "," + args[1] + "," + args[2] + "," + args[3], args[4]);
            return new String[0];
        }
        if (op.equals("entity_data") && !callAnswers.containsKey(op)) {
            String v = entityData.get(args[0] + " " + args[1]);
            return v == null ? new String[0] : new String[] {v};
        }
        if (op.equals("set_entity_data") && !callAnswers.containsKey(op)) {
            if (args[2].isEmpty()) entityData.remove(args[0] + " " + args[1]); else entityData.put(args[0] + " " + args[1], args[2]);
            return new String[0];
        }
        if (op.equals("entity_data_keys") && !callAnswers.containsKey(op)) {
            return entityData.keySet().stream().filter(k -> k.startsWith(args[0] + " ")).map(k -> k.substring(args[0].length() + 1)).toArray(String[]::new);
        }
        if (op.equals("mob_prop") && !callAnswers.containsKey(op)) {
            String v = mobProps.get(args[0] + " " + args[1]);
            if (v == null) return args[1].equals("owner") || args[1].equals("love_cause") || args[1].equals("custom_name") ? new String[0] : new String[] {"0"};
            return new String[] {v};
        }
        if (op.equals("entity_prop") && !callAnswers.containsKey(op)) {
            String v = mobProps.get(args[0] + " " + args[1]);
            return v == null ? (args[1].equals("custom_name") ? new String[0] : new String[] {"0"}) : new String[] {v};
        }
        if (op.equals("set_entity_prop") && !callAnswers.containsKey(op)) { mobProps.put(args[0] + " " + args[1], args[2]); return new String[0]; }
        if (op.equals("set_mob_prop") && !callAnswers.containsKey(op)) { mobProps.put(args[0] + " " + args[1], args[2]); return new String[0]; }
        if (op.equals("adv_load") && !callAnswers.containsKey(op)) { customAdvancements.add(args[0]); return new String[0]; }
        if (op.equals("adv_remove") && !callAnswers.containsKey(op)) return customAdvancements.remove(args[0]) ? new String[0] : null;
        return callAnswers.getOrDefault(op, new String[0]);
    }
    @Override public StackAnswer callStacks(String op, List<Stack> stacks, String... args) {
        extCalls.add(op + " " + String.join(" ", args) + " stacks=" + stacks.size());
        if (op.equals("container_copy") || op.equals("container_update")) {
            long id = blockContainer(Integer.parseInt(args[0]), Integer.parseInt(args[1]), Integer.parseInt(args[2]));
            if (op.equals("container_copy")) return new StackAnswer(id < 0 ? List.of() : containerItems(id), new String[0]);
            if (id < 0) return null;
            containers.put(id, stacks.toArray(Stack[]::new));
            return new StackAnswer(List.of(), new String[0]);
        }
        return stackAnswers.get(op);
    }
    @Override public String[] callItems(String op, List<Stack> stacks, String... args) {
        extCalls.add(op + " " + String.join(" ", args) + " items=" + stacks.size());
        return callAnswers.getOrDefault(op, new String[0]);
    }
    /** One online player. */
    static final class P {
        final UUID uuid;
        final String name;
        final int entityId;
        Pos pos = new Pos(0, 64, 0);
        Rot rot = new Rot(0, 0);
        boolean onGround = true;
        int gameMode;
        float health = 20;
        int food = 20;
        float saturation = 5;
        int xpLevel;
        float xpProgress;
        int xpTotal;
        boolean dead;
        boolean sneaking;
        boolean sprinting;
        int heldSlot;
        boolean op;
        final Stack[] inv = new Stack[41];
        final Stack[] craft = new Stack[4];
        Stack cursor;
        long openContainer = -1;
        boolean craftingTable;
        String listName;
        String header = "";
        String footer = "";

        P(UUID uuid, String name, int entityId) {
            this.uuid = uuid;
            this.name = name;
            this.entityId = entityId;
        }
    }

    private volatile Thread tick;
    final Map<UUID, P> players = new LinkedHashMap<>();
    final Map<Integer, EntityInfo> entities = new LinkedHashMap<>();
    final Map<Integer, WorldEntityInfo> worldEntities = new LinkedHashMap<>();
    final Map<Long, Stack[]> containers = new HashMap<>();
    final Map<Long, String> containerTitles = new HashMap<>();
    final Map<List<Integer>, Long> blockContainers = new HashMap<>();
    final Map<List<Integer>, Integer> blocks = new HashMap<>();
    final Map<UUID, Boolean> ops = new HashMap<>();

    long worldSeed = 1234567890123L;
    Spawn spawn = new Spawn(new Pos(0, 64, 0), new Rot(0, 0));
    int difficulty = 2;
    long worldAge = 100;
    long timeOfDay = 6000;
    int[] weather = new int[5];
    long currentTick = 7;
    int maxPlayers = 20;
    boolean shutdownRequested;
    boolean saved;
    int saveCount;

    // recordings
    final List<String> console = new ArrayList<>();
    final List<String> broadcasts = new ArrayList<>();
    final List<String> messages = new ArrayList<>();
    final List<String> kicks = new ArrayList<>();
    final List<List<CommandInfo>> commandSets = new ArrayList<>();
    record PlayedSound(UUID player, Pos position, String sound, float volume, float pitch, int source, long seed) {}
    final List<PlayedSound> sounds = new ArrayList<>();
    final List<Object[]> sidebarCalls = new ArrayList<>();
    final Map<UUID, Sidebar> sidebars = new HashMap<>();
    final List<String> actionBars = new ArrayList<>();
    final List<String> titles = new ArrayList<>();
    final List<String> calls = new ArrayList<>();
    private int nextEntity = 1000;
    private long nextContainer = 1;

    void tickThread(Thread t) {
        this.tick = t;
    }

    private void check() {
        Thread t = tick;
        if (t != null && Thread.currentThread() != t) {
            throw new IllegalStateException("core call off the tick thread");
        }
    }

    // ---- model helpers (tests; no thread check) ----

    P addPlayer(String name) {
        UUID id = UUID.nameUUIDFromBytes(("OfflinePlayer:" + name).getBytes(java.nio.charset.StandardCharsets.UTF_8));
        return addPlayer(id, name);
    }

    P addPlayer(UUID id, String name) {
        P p = new P(id, name, nextEntity++);
        players.put(id, p);
        return p;
    }

    P player(String name) {
        for (P p : players.values()) if (p.name.equals(name)) return p;
        throw new IllegalArgumentException(name);
    }

    long addBlockContainer(int x, int y, int z, int rows) {
        long id = createContainer(rows, "Chest");
        blockContainers.put(List.of(x, y, z), id);
        return id;
    }

    private static List<Integer> key(int x, int y, int z) {
        return List.of(x, y, z);
    }

    private static Stack[] copy(Stack[] a) {
        return Arrays.copyOf(a, a.length);
    }

    private PlayerInfo info(P p) {
        return new PlayerInfo(p.uuid, p.name, 0, p.entityId, p.pos, p.rot, p.onGround, p.gameMode, p.health,
                p.food, p.saturation, p.dead, p.sneaking, p.sprinting, p.heldSlot, p.op);
    }

    // ---- server ----

    @Override public int maxPlayers() { check(); return maxPlayers; }
    @Override public long currentTick() { check(); return currentTick; }
    @Override public void requestShutdown() { check(); shutdownRequested = true; }
    @Override public void saveAll() { check(); saved = true; saveCount++; }
    @Override public void consoleMessage(String text) { check(); console.add(text); }

    @Override
    public void setCommands(List<CommandInfo> commands) {
        check();
        commandSets.add(List.copyOf(commands));
    }

    @Override
    public boolean isOp(UUID player) {
        check();
        P p = players.get(player);
        return p != null ? p.op : ops.getOrDefault(player, false);
    }

    @Override
    public void setOp(UUID player, String name, boolean op) {
        check();
        ops.put(player, op);
        P p = players.get(player);
        if (p != null) p.op = op;
    }

    // ---- world ----

    @Override public String worldName() { check(); return "minecraft:overworld"; }
    @Override public long worldSeed() { check(); return worldSeed; }
    @Override public Spawn worldSpawn() { check(); return spawn; }
    @Override public boolean setWorldSpawn(Spawn value) { check(); spawn = value; return true; }
    @Override public int difficulty() { check(); return difficulty; }
    @Override public void setDifficulty(int value) { check(); difficulty = value; }
    @Override public long[] time() { check(); return new long[] {worldAge, timeOfDay}; }
    @Override public void setTimeOfDay(long t) { check(); timeOfDay = t; }
    @Override public int[] weather() { check(); return weather.clone(); }
    @Override public void setWeather(int clear, int rain, int thunder, boolean raining, boolean thundering) {
        check();
        weather = new int[] {clear, rain, thunder, raining ? 1 : 0, thundering ? 1 : 0};
    }
    @Override public int block(int x, int y, int z) { check(); return blocks.getOrDefault(key(x, y, z), 0); }

    @Override
    public boolean setBlock(int x, int y, int z, int state) {
        check();
        calls.add("setBlock " + x + "," + y + "," + z + "=" + state);
        blocks.put(key(x, y, z), state);
        return true;
    }

    @Override
    public int highestBlockY(int x, int z) {
        check();
        int best = Integer.MIN_VALUE;
        for (var e : blocks.entrySet()) {
            List<Integer> k = e.getKey();
            if (k.get(0) == x && k.get(2) == z && e.getValue() != 0) best = Math.max(best, k.get(1));
        }
        return best;
    }

    /** The dimension {@link #enterDimension} made active. */
    int activeDimension;
    final java.util.Map<UUID, Integer> playerDimension = new java.util.HashMap<>();

    @Override
    public int playerDimension(UUID player) {
        check();
        return playerDimension.getOrDefault(player, 0);
    }
    final java.util.Map<UUID, double[]> respawnPoints = new java.util.HashMap<>();
    private final double[][] borders = new double[3][];

    @Override
    public int enterDimension(int dimension) {
        check();
        int previous = activeDimension;
        activeDimension = dimension;
        return previous;
    }

    @Override
    public double[] respawnPoint(UUID player) {
        check();
        double[] p = respawnPoints.get(player);
        return p == null ? null : p.clone();
    }

    @Override
    public boolean setRespawnPoint(UUID player, int dimension, int x, int y, int z, boolean forced, boolean clear) {
        check();
        if (clear) {
            respawnPoints.remove(player);
        } else {
            respawnPoints.put(player, new double[] {dimension, x, y, z, forced ? 1 : 0});
        }
        return true;
    }

    @Override
    public double[] worldBorder(int dimension) {
        check();
        if (borders[dimension] == null) borders[dimension] = CoreBackend.super.worldBorder(dimension);
        return borders[dimension].clone();
    }

    @Override
    public boolean setWorldBorder(int dimension, int what, double a, double b) {
        check();
        double[] w = worldBorder(dimension);
        switch (what) {
            case 0 -> {
                if (a < 1 || a > 5.999997E7) return false;
                if (b > 0) {
                    w[3] = a;
                    w[4] = b;
                } else {
                    w[2] = a;
                    w[3] = a;
                    w[4] = 0;
                }
            }
            case 1 -> { w[0] = a; w[1] = b; }
            case 2 -> { w[5] = a; w[6] = b; }
            case 3 -> { w[7] = a; w[8] = b; }
            default -> { return false; }
        }
        borders[dimension] = w;
        return true;
    }

    @Override
    public void playSound(Pos position, String sound, float volume, float pitch, int source, long seed) {
        check();
        sounds.add(new PlayedSound(null, position, sound, volume, pitch, source, seed));
    }

    // ---- entities ----

    @Override public List<EntityInfo> entities() { check(); return List.copyOf(entities.values()); }
    @Override public List<WorldEntityInfo> worldEntities() { check(); return List.copyOf(worldEntities.values()); }

    /** A mob or other non-item entity of the world (tests). */
    int addWorldEntity(String type, boolean living) {
        int id = nextEntity++;
        worldEntities.put(id, new WorldEntityInfo(id, UUID.randomUUID(), type, new Pos(1, 64, 1), new Vel(0, 0, 0), living ? 10 : -1, living ? 20 : -1, 0, 0.6, 1.8));
        return id;
    }
    /** Attribute values per "id:name" (the fake models the four attributes the core does). */
    final Map<String, Double> attributes = new java.util.HashMap<>();
    final Map<String, String> biomes = new java.util.HashMap<>();

    @Override
    public double mobAttribute(int id, String attribute) {
        check();
        if (!worldEntities.containsKey(id) || !java.util.List.of("max_health", "movement_speed", "attack_damage", "armor").contains(attribute)) return Double.NaN;
        return attributes.getOrDefault(id + ":" + attribute, attribute.equals("max_health") ? 20.0 : 1.0);
    }

    @Override
    public boolean setMobAttribute(int id, String attribute, double value) {
        check();
        if (Double.isNaN(mobAttribute(id, attribute)) || value < 0) return false;
        attributes.put(id + ":" + attribute, value);
        return true;
    }

    final Map<UUID, int[]> hunger = new java.util.HashMap<>();

    @Override
    public int[] hungerRates(UUID player) {
        check();
        return players.containsKey(player) ? hunger.getOrDefault(player, new int[] {10, 80, 80}).clone() : null;
    }

    @Override
    public boolean setHungerRate(UUID player, int which, int ticks) {
        int[] r = hungerRates(player);
        if (r == null || which < 0 || which > 2 || ticks <= 0) return false;
        r[which] = ticks;
        hunger.put(player, r);
        return true;
    }

    /** Features placed through {@link #placeFeature}: "x,y,z feature". */
    final List<String> features = new java.util.ArrayList<>();

    @Override
    public boolean placeFeature(int x, int y, int z, String feature, long seed) {
        check();
        features.add(x + "," + y + "," + z + " " + feature);
        return !feature.endsWith("_none");
    }

    /** Statistics of online players as the core keeps them, per "uuid:type:key". */
    final Map<String, Integer> playerStats = new java.util.HashMap<>();

    @Override
    public int playerStatistic(UUID player, String type, String key) {
        check();
        if (!players.containsKey(player) || !List.of("custom", "mined", "used", "broken", "crafted", "picked_up", "dropped", "killed", "killed_by").contains(type)) return -1;
        return playerStats.getOrDefault(player + ":" + type + ":" + key, 0);
    }

    @Override
    public boolean setPlayerStatistic(UUID player, String type, String key, int value) {
        if (playerStatistic(player, type, key) < 0) return false;
        playerStats.put(player + ":" + type + ":" + key, value);
        return true;
    }

    /** Player attributes as the core keeps them: base values and modifiers per "uuid:name". */
    final Map<String, Double> playerBase = new java.util.HashMap<>();
    final Map<String, List<AttrMod>> playerMods = new java.util.HashMap<>();

    private static final List<String> PLAYER_ATTRIBUTES = List.of("max_health", "movement_speed", "attack_damage", "attack_speed", "armor", "armor_toughness",
            "knockback_resistance", "luck", "scale", "step_height", "gravity", "block_interaction_range", "entity_interaction_range", "safe_fall_distance",
            "fall_damage_multiplier", "jump_strength", "max_absorption");

    @Override
    public double playerAttributeBase(UUID player, String attribute) {
        check();
        if (!PLAYER_ATTRIBUTES.contains(attribute) || !players.containsKey(player)) return Double.NaN;
        return playerBase.getOrDefault(player + ":" + attribute, PlayerAttributes.defaultValue(attribute));
    }

    @Override
    public double playerAttribute(UUID player, String attribute) {
        double base = playerAttributeBase(player, attribute);
        if (Double.isNaN(base)) return base;
        double add = 0, scalar = 1, mul = 1;
        for (AttrMod m : playerAttributeModifiers(player, attribute)) {
            switch (m.op()) {
                case 1 -> scalar += m.amount();
                case 2 -> mul *= 1 + m.amount();
                default -> add += m.amount();
            }
        }
        return (base + add) * scalar * mul;
    }

    @Override
    public boolean setPlayerAttributeBase(UUID player, String attribute, double value) {
        if (Double.isNaN(playerAttributeBase(player, attribute))) return false;
        playerBase.put(player + ":" + attribute, value);
        return true;
    }

    @Override
    public List<AttrMod> playerAttributeModifiers(UUID player, String attribute) {
        check();
        return List.copyOf(playerMods.getOrDefault(player + ":" + attribute, List.of()));
    }

    @Override
    public boolean addPlayerAttributeModifier(UUID player, String attribute, AttrMod m) {
        if (Double.isNaN(playerAttributeBase(player, attribute))) return false;
        List<AttrMod> l = playerMods.computeIfAbsent(player + ":" + attribute, k -> new java.util.ArrayList<>());
        if (l.stream().anyMatch(e -> e.id().equals(m.id()))) return false;
        l.add(m);
        return true;
    }

    @Override
    public boolean removePlayerAttributeModifier(UUID player, String attribute, String id) {
        List<AttrMod> l = playerMods.get(player + ":" + attribute);
        return l != null && l.removeIf(e -> e.id().equals(id));
    }

    @Override
    public boolean setBiome(int x, int y, int z, String key) {
        check();
        biomes.put(x + "," + y + "," + z, key);
        return true;
    }

    @Override
    public int spawnFallingBlock(double x, double y, double z, int state) {
        check();
        int id = addWorldEntity("minecraft:falling_block", false);
        worldEntities.put(id, new WorldEntityInfo(id, UUID.randomUUID(), "minecraft:falling_block", new Pos(x, y, z), new Vel(0, 0, 0), -1, -1, 0, 0.98, 0.98));
        return id;
    }

    @Override
    public int spawnArrow(double x, double y, double z, double dx, double dy, double dz, float speed, float spread, boolean spectral) {
        check();
        String type = spectral ? "minecraft:spectral_arrow" : "minecraft:arrow";
        int id = addWorldEntity(type, false);
        worldEntities.put(id, new WorldEntityInfo(id, UUID.randomUUID(), type, new Pos(x, y, z), new Vel(dx * speed, dy * speed, dz * speed), -1, -1, 0, 0.5, 0.5));
        return id;
    }

    @Override public EntityInfo entity(int id) { check(); return entities.get(id); }

    @Override
    public int spawnItem(Pos position, Stack stack, Vel velocity) {
        check();
        if (stack == null || stack.count() < 1) return -1;
        int id = nextEntity++;
        entities.put(id, new EntityInfo(id, UUID.randomUUID(), EntityInfo.KIND_ITEM, stack, position, velocity, 0));
        return id;
    }

    @Override public boolean removeEntity(int id) { check(); boolean a = entities.remove(id) != null; boolean b = worldEntities.remove(id) != null; return a || b; }

    @Override
    public boolean teleportEntity(int id, Pos position) {
        check();
        EntityInfo e = entities.get(id);
        if (e == null) return false;
        entities.put(id, new EntityInfo(id, e.uuid(), e.kind(), e.stack(), position, e.vel(), e.age()));
        return true;
    }

    @Override
    public boolean setEntityVelocity(int id, Vel v) {
        check();
        EntityInfo e = entities.get(id);
        if (e == null) return false;
        entities.put(id, new EntityInfo(id, e.uuid(), e.kind(), e.stack(), e.pos(), v, e.age()));
        return true;
    }

    @Override
    public boolean setEntityItem(int id, Stack stack) {
        check();
        EntityInfo e = entities.get(id);
        if (e == null || stack == null) return false;
        entities.put(id, new EntityInfo(id, e.uuid(), e.kind(), stack, e.pos(), e.vel(), e.age()));
        return true;
    }

    // ---- players ----

    @Override
    public List<PlayerInfo> onlinePlayers() {
        check();
        List<PlayerInfo> out = new ArrayList<>();
        for (P p : players.values()) out.add(info(p));
        return out;
    }

    @Override
    public PlayerInfo player(UUID id) {
        check();
        P p = players.get(id);
        return p == null ? null : info(p);
    }

    @Override
    public boolean sendMessage(UUID id, String text) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        messages.add(p.name + ": " + text);
        return true;
    }

    @Override public void broadcastMessage(String text) { check(); broadcasts.add(text); }

    @Override
    public boolean sendActionBar(UUID id, String text) {
        check();
        if (!players.containsKey(id)) return false;
        actionBars.add(text);
        return true;
    }

    @Override
    public boolean sendTitle(UUID id, String title, String subtitle, int a, int b, int c) {
        check();
        if (!players.containsKey(id)) return false;
        titles.add(title + "|" + subtitle + "|" + a + "," + b + "," + c);
        return true;
    }

    @Override
    public boolean playSoundTo(UUID id, Pos position, String sound, float volume, float pitch, int source, long seed) {
        check();
        if (!players.containsKey(id)) return false;
        sounds.add(new PlayedSound(id, position, sound, volume, pitch, source, seed));
        return true;
    }

    @Override
    public boolean kick(UUID id, String reason) {
        check();
        P p = players.remove(id);
        if (p == null) return false;
        kicks.add(p.name + ": " + reason);
        return true;
    }

    @Override
    public boolean teleport(UUID id, Pos position, Rot rotation) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        p.pos = position;
        p.rot = rotation;
        return true;
    }

    @Override
    public boolean setVelocity(UUID id, Vel v) {
        check();
        calls.add("setVelocity " + v);
        return players.containsKey(id);
    }

    @Override
    public boolean setGameMode(UUID id, int gameMode) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        p.gameMode = gameMode;
        return true;
    }

    @Override
    public boolean setHealth(UUID id, float health) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        p.health = health;
        return true;
    }

    @Override
    public boolean damage(UUID id, float amount) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        p.health = Math.max(0, p.health - amount);
        calls.add("damage " + amount);
        return true;
    }

    @Override
    public int[] experience(UUID id) {
        check();
        P p = players.get(id);
        if (p == null) return new int[0];
        return new int[] {p.xpLevel, p.xpTotal, Float.floatToIntBits(p.xpProgress)};
    }

    @Override
    public boolean setExperience(UUID id, int level, float progress, int total) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        p.xpLevel = level;
        p.xpProgress = progress;
        p.xpTotal = total;
        return true;
    }

    @Override
    public boolean giveExperience(UUID id, int amount) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        calls.add("giveExp " + amount);
        p.xpTotal += amount;
        return true;
    }

    @Override
    public boolean giveExperienceLevels(UUID id, int amount) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        calls.add("giveExpLevels " + amount);
        p.xpLevel += amount;
        return true;
    }

    @Override
    public boolean setFood(UUID id, int food, float saturation) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        p.food = food;
        p.saturation = saturation;
        return true;
    }

    @Override
    public boolean setPlayerListName(UUID id, String name) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        p.listName = name;
        return true;
    }

    @Override
    public boolean setPlayerListHeaderFooter(UUID id, String header, String footer) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        p.header = header;
        p.footer = footer;
        return true;
    }

    @Override
    public boolean setSidebar(UUID id, Sidebar sidebar) {
        check();
        if (!players.containsKey(id)) return false;
        sidebarCalls.add(new Object[] {id, sidebar});
        if (sidebar == null) sidebars.remove(id);
        else sidebars.put(id, sidebar);
        return true;
    }

    // ---- inventories ----

    @Override
    public List<Stack> inventory(UUID id) {
        check();
        P p = players.get(id);
        return p == null ? null : new ArrayList<>(Arrays.asList(p.inv));
    }

    private Stack[] array(P p, SlotRef r) {
        return switch (r.kind()) {
            case Dto.INVENTORY -> p.inv;
            case Dto.CRAFT -> p.craft;
            case Dto.CONTAINER -> p.openContainer >= 0 ? containers.get(p.openContainer) : null;
            default -> null;
        };
    }

    @Override
    public SlotRead slot(UUID id, SlotRef r) {
        check();
        P p = players.get(id);
        if (p == null) return null;
        if (r.kind() == Dto.CURSOR) return new SlotRead(true, p.cursor);
        if (r.kind() == Dto.CRAFT_RESULT) return new SlotRead(true, null);
        Stack[] a = array(p, r);
        if (a == null || r.index() < 0 || r.index() >= a.length) return new SlotRead(false, null);
        return new SlotRead(true, a[r.index()]);
    }

    @Override
    public boolean setSlot(UUID id, SlotRef r, Stack item) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        if (r.kind() == Dto.CURSOR) {
            p.cursor = item;
            return true;
        }
        Stack[] a = array(p, r);
        if (a == null || r.index() < 0 || r.index() >= a.length) return false;
        a[r.index()] = item;
        return true;
    }

    @Override
    public int giveItem(UUID id, Stack stack) {
        check();
        P p = players.get(id);
        if (p == null || stack == null) return -1;
        int left = stack.count();
        int max = 64;
        // top up existing, hotbar first then main (indices 0..35)
        for (int i = 0; i < 36 && left > 0; i++) {
            Stack s = p.inv[i];
            if (s != null && s.stacksWith(stack) && s.count() < max) {
                int add = Math.min(left, max - s.count());
                p.inv[i] = s.withCount(s.count() + add);
                left -= add;
            }
        }
        for (int i = 0; i < 36 && left > 0; i++) {
            if (p.inv[i] == null) {
                int add = Math.min(left, max);
                p.inv[i] = stack.withCount(add);
                left -= add;
            }
        }
        return left;
    }

    @Override
    public boolean setHeldSlot(UUID id, int slot) {
        check();
        P p = players.get(id);
        if (p == null || slot < 0 || slot > 8) return false;
        p.heldSlot = slot;
        return true;
    }

    // ---- containers ----

    @Override
    public long createContainer(int rows, String title) {
        check();
        if (rows < 1 || rows > 6) return -1;
        long id = nextContainer++;
        containers.put(id, new Stack[rows * 9]);
        containerTitles.put(id, title);
        return id;
    }

    @Override
    public boolean removeContainer(long id) {
        check();
        return containers.remove(id) != null;
    }

    @Override
    public long blockContainer(int x, int y, int z) {
        check();
        return blockContainers.getOrDefault(key(x, y, z), -1L);
    }

    @Override
    public List<Stack> containerItems(long id) {
        check();
        Stack[] a = containers.get(id);
        return a == null ? null : new ArrayList<>(Arrays.asList(copy(a)));
    }

    @Override
    public boolean setContainerSlot(long id, int slot, Stack item) {
        check();
        Stack[] a = containers.get(id);
        if (a == null || slot < 0 || slot >= a.length) return false;
        a[slot] = item;
        return true;
    }

    @Override
    public List<UUID> containerViewers(long id) {
        check();
        List<UUID> out = new ArrayList<>();
        for (P p : players.values()) if (p.openContainer == id) out.add(p.uuid);
        return out;
    }

    @Override
    public boolean openContainer(UUID id, long container) {
        check();
        P p = players.get(id);
        if (p == null || !containers.containsKey(container)) return false;
        p.openContainer = container;
        p.craftingTable = false;
        return true;
    }

    @Override
    public boolean openCraftingTable(UUID id) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        p.openContainer = -1;
        p.craftingTable = true;
        return true;
    }

    @Override
    public boolean closeContainer(UUID id) {
        check();
        P p = players.get(id);
        if (p == null) return false;
        p.openContainer = -1;
        p.craftingTable = false;
        return true;
    }

    @Override
    public long openContainerOf(UUID id) {
        check();
        P p = players.get(id);
        return p == null ? -1 : p.openContainer;
    }

    // ---- view updates (recorded as text lines in `views`) and the recipe book ----
    final List<String> views = new ArrayList<>();
    final Map<UUID, java.util.TreeSet<String>> recipeBooks = new HashMap<>();

    private boolean online(UUID id) {
        check();
        return players.containsKey(id);
    }

    @Override public boolean transfer(UUID id, String host, int port) { if (!online(id)) return false; views.add("transfer " + host + ":" + port); return true; }
    @Override public boolean bossBar(UUID id, UUID bar, String op, String... args) { if (!online(id)) return false; views.add("bossbar " + op + " " + String.join("|", args)); return true; }
    @Override public boolean stopSound(UUID id, String category, String sound) { if (!online(id)) return false; views.add("stopSound " + category + " " + sound); return true; }
    @Override public boolean openSignEditor(UUID id, int x, int y, int z, boolean front) { if (!online(id)) return false; views.add("openSign " + x + "," + y + "," + z + " front=" + front); return true; }
    @Override public boolean blockDamage(UUID id, int x, int y, int z, int stage, int breaker) { if (!online(id)) return false; views.add("blockDamage " + x + "," + y + "," + z + " " + stage + " by " + breaker); return true; }
    @Override public boolean openBook(UUID id, boolean off) { if (!online(id)) return false; P p = players.get(id); views.add("openBook " + (p.inv[p.heldSlot] == null ? "empty" : "book") + " off=" + off); return true; }
    @Override public boolean signChange(UUID id, int x, int y, int z, int color, boolean glow, String[] lines) { if (!online(id)) return false; views.add("signChange " + x + "," + y + "," + z + " " + color + " " + glow + " " + String.join("/", lines)); return true; }
    @Override public boolean animate(int entityId, int kind) { check(); views.add("animate " + entityId + " " + kind); return true; }
    @Override public boolean sendEquipment(UUID id, int entityId, int slot, Stack item) { if (!online(id)) return false; views.add("equipment " + entityId + " " + slot + " " + (item == null ? "empty" : "item")); return true; }

    @Override
    public List<String> recipes(UUID id) {
        check();
        return players.containsKey(id) ? List.copyOf(recipeBooks.getOrDefault(id, new java.util.TreeSet<>())) : null;
    }

    @Override
    public int changeRecipes(UUID id, List<String> names, boolean unlock) {
        if (!online(id)) return -1;
        var book = recipeBooks.computeIfAbsent(id, k -> new java.util.TreeSet<>());
        int changed = 0;
        for (String n : names) {
            if (!n.startsWith("minecraft:")) continue; // only the vanilla catalogue is known
            if (unlock ? book.add(n) : book.remove(n)) changed++;
        }
        return changed;
    }

    @Override
    public boolean setPlayerStatus(UUID id, String key, double value) {
        P p = players.get(id);
        if (p == null) return false;
        switch (key) {
            case "sneak" -> p.sneaking = value != 0;
            case "sprint" -> p.sprinting = value != 0;
            default -> { return false; }
        }
        return true;
    }

    // ---- advancements: one root with two criteria, either of which completes it, and a child needing both ----
    final Map<UUID, Map<String, Map<String, Long>>> advancementProgress = new HashMap<>();
    private static final AdvInfo ROOT = new AdvInfo(null, List.of("a", "b"), List.of(List.of("a", "b")),
            new AdvDisplay("Root", "The root", "task", "minecraft:grass_block", false, true, true, 0f, 0f));
    private static final AdvInfo CHILD = new AdvInfo("minecraft:test/root", List.of("x", "y"), List.of(List.of("x"), List.of("y")), null);

    @Override public List<String> advancementIds() { return List.of("minecraft:test/child", "minecraft:test/root"); }

    @Override
    public AdvInfo advancementInfo(String id) {
        return switch (id) {
            case "minecraft:test/root" -> ROOT;
            case "minecraft:test/child" -> CHILD;
            default -> customAdvancements.contains(id) ? CHILD : null;
        };
    }

    @Override
    public Map<String, Long> advancementProgress(UUID id, String adv) {
        if (!players.containsKey(id) || advancementInfo(adv) == null) return null;
        return new java.util.TreeMap<>(advancementProgress.getOrDefault(id, Map.of()).getOrDefault(adv, Map.of()));
    }

    @Override
    public int changeCriterion(UUID id, String adv, String criterion, boolean award) {
        AdvInfo info = advancementInfo(adv);
        if (!players.containsKey(id) || info == null || !info.criteria().contains(criterion)) return -1;
        var got = advancementProgress.computeIfAbsent(id, k -> new HashMap<>()).computeIfAbsent(adv, k -> new HashMap<>());
        return award ? (got.putIfAbsent(criterion, 1_700_000_000_000L) == null ? 1 : 0) : (got.remove(criterion) != null ? 1 : 0);
    }
}
