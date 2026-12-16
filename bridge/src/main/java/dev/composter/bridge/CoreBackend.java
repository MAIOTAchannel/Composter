package dev.composter.bridge;

import java.util.List;
import java.util.UUID;

import dev.composter.bridge.Dto.*;

/**
 * The game core as the bridge sees it: a method-by-method mirror of the Rust trait
 * {@code composter_core::extension::CoreApi}. {@link Natives} implements it over JNI, {@code FakeBackend}
 * (test scope) implements it in memory.
 *
 * <p>Rules (identical to the trait): all calls are on the tick thread inside an extension call, otherwise
 * implementations throw {@link IllegalStateException}. Methods naming a player return false / null when the
 * player is not online; methods naming an entity or container likewise when it does not exist. Changes made
 * through this interface take effect immediately and fire no events.
 */
interface CoreBackend {
    // ---- server ----
    int maxPlayers();

    long currentTick();

    void requestShutdown();

    void saveAll();

    void consoleMessage(String text);

    /** Replaces the extension's command list (name without slash, lower case, description). */
    void setCommands(List<CommandInfo> commands);

    /** Supplies the permission-checked command labels for this player. */
    default void setCommandPermissions(UUID player, List<String> labels) {}

    boolean isOp(UUID player);

    void setOp(UUID player, String name, boolean op);

    // ---- world ----
    String worldName();

    long worldSeed();

    Spawn worldSpawn();

    boolean setWorldSpawn(Spawn spawn);

    int difficulty();

    void setDifficulty(int difficulty);

    /** {worldAge, timeOfDay}. */
    long[] time();

    void setTimeOfDay(long timeOfDay);

    /** {clearWeatherTime, rainTime, thunderTime, raining (0/1), thundering (0/1)}. */
    int[] weather();

    void setWeather(int clearWeatherTime, int rainTime, int thunderTime, boolean raining, boolean thundering);

    int block(int x, int y, int z);

    boolean setBlock(int x, int y, int z, int state);

    /** {@link #block} in the dimension with index 0 (overworld), 1 (nether) or 2 (end). */
    default int blockIn(int dimension, int x, int y, int z) { return block(x, y, z); }

    default boolean setBlockIn(int dimension, int x, int y, int z, int state) { return setBlock(x, y, z, state); }

    /** The dimension index of an online player, or -1. */
    default int playerDimension(UUID player) { return 0; }

    /** Moves the player to a position of the given dimension. */
    default boolean teleportDimension(UUID player, int dimension, Pos position, Rot rotation) { return teleport(player, position, rotation); }

    /** Highest non-air Y of the column, or {@link Integer#MIN_VALUE} for an empty column. */
    int highestBlockY(int x, int z);

    /**
     * Makes the dimension the one the world calls ({@link #highestBlockY}, {@link #entities}, {@link #spawnItem},
     * {@link #worldSpawn}, ...) work on and returns the previous one (-1: not supported, nothing changed).
     */
    default int enterDimension(int dimension) { return -1; }

    /** {dimension, x, y, z, forced} of the player's respawn point, or null. */
    default double[] respawnPoint(UUID player) { return null; }

    /** Sets the respawn point (or forgets it when {@code clear}); false when cancelled or not possible. */
    default boolean setRespawnPoint(UUID player, int dimension, int x, int y, int z, boolean forced, boolean clear) { return false; }

    /** {centre x, centre z, size, lerp target, lerp ticks, damage per block, damage buffer, warning blocks, warning ticks}. */
    default double[] worldBorder(int dimension) {
        return new double[] {0, 0, 5.999997E7, 5.999997E7, 0, 0.2, 5, 5, 300};
    }

    /** {@code what}: 0 size (a = size, b = ticks), 1 centre (a = x, b = z), 2 damage (a, b = per block, buffer), 3 warning (a, b = blocks, ticks). */
    default boolean setWorldBorder(int dimension, int what, double a, double b) { return false; }

    void playSound(Pos position, String sound, float volume, float pitch, int source, long seed);

    /** {@code (block light << 4) | sky light} at the position. */
    default int light(int x, int y, int z) {
        return 0;
    }

    /** Biome id such as {@code minecraft:plains}; null outside the world. */
    default String biome(int x, int y, int z) {
        return null;
    }

    /** Redstone power the neighbour in direction {@code face} (0 down, 1 up, 2 north, 3 south, 4 west, 5 east) delivers. */
    default int powerFrom(int x, int y, int z, int face) {
        return 0;
    }

    /** What breaking the block with {@code tool} (null: bare hand) would drop. */
    default List<Stack> blockDrops(int x, int y, int z, Stack tool) {
        return List.of();
    }

    /** Breaks the block like a player does, dropping its loot when {@code dropLoot}. */
    default boolean breakNaturally(int x, int y, int z, Stack tool, boolean dropLoot) {
        return false;
    }

    /** Static data of a block state; null for an invalid state. */
    default BlockProps blockProps(int state) {
        return null;
    }

    default void setDefaultGameMode(int gameMode) {}

    default ServerSettings serverSettings() {
        return new ServerSettings(10, 10, 0);
    }

    /** Crafting recipe table, flat (see {@code Natives#recipeData}); the names are in {@link #recipeNames()}. */
    default int[] recipeData() {
        return new int[] {0};
    }

    default String[] recipeNames() {
        return new String[0];
    }

    default int[] cookingData() {
        return new int[] {0};
    }

    default String[] cookingNames() {
        return new String[0];
    }

    default boolean isPreferredTool(int state, int item) {
        return false;
    }

    default String[] tagNames(int registry) {
        return new String[0];
    }

    default String[] tagMembers(int registry, String name) {
        return null;
    }

    /** Index of the crafting recipe the grid matches (item ids, -1 for an empty cell; row-major), or -1. */
    default int matchCrafting(int[] items, int width, int height) {
        return -1;
    }

    // ---- entities (everything that is not a player) ----
    List<EntityInfo> entities();

    EntityInfo entity(int entityId);

    /** Entity id of the new item entity, or -1 when {@code stack} is invalid. */
    int spawnItem(Pos position, Stack stack, Vel velocity);

    boolean removeEntity(int entityId);

    boolean teleportEntity(int entityId, Pos position);

    boolean setEntityVelocity(int entityId, Vel velocity);

    boolean setEntityItem(int entityId, Stack stack);

    /** Pickup delay, lifetime, gravity, owner and thrower of an item entity; null for other entities. */
    default ItemState itemState(int entityId) {
        return null;
    }

    default boolean setItemState(int entityId, ItemState state) {
        return false;
    }

    // ---- players ----
    List<PlayerInfo> onlinePlayers();

    /** Null when the player is not online. */
    PlayerInfo player(UUID player);

    boolean sendMessage(UUID player, String text);

    void broadcastMessage(String text);

    boolean sendActionBar(UUID player, String text);

    boolean sendTitle(UUID player, String title, String subtitle, int fadeIn, int stay, int fadeOut);

    boolean playSoundTo(UUID player, Pos position, String sound, float volume, float pitch, int source, long seed);

    boolean kick(UUID player, String reason);

    boolean teleport(UUID player, Pos position, Rot rotation);

    boolean setVelocity(UUID player, Vel velocity);

    boolean setGameMode(UUID player, int gameMode);

    boolean setHealth(UUID player, float health);

    boolean damage(UUID player, float amount);

    boolean setFood(UUID player, int food, float saturation);

    /** {@code {level, total points, Float.floatToIntBits(progress)}}; empty when the player is offline. */
    int[] experience(UUID player);

    boolean setExperience(UUID player, int level, float progress, int total);

    /** {@code Player.giveExp}: fires the exp change event in the core. */
    boolean giveExperience(UUID player, int amount);

    boolean giveExperienceLevels(UUID player, int amount);

    /** Null resets the name. */
    boolean setPlayerListName(UUID player, String name);

    boolean setPlayerListHeaderFooter(UUID player, String header, String footer);

    /** Null hides the sidebar. */
    boolean setSidebar(UUID player, Sidebar sidebar);

    // ---- inventories ----
    /** All 41 slots in Bukkit {@code PlayerInventory} numbering; null if the player is not online. */
    List<Stack> inventory(UUID player);

    SlotRead slot(UUID player, SlotRef slot);

    boolean setSlot(UUID player, SlotRef slot, Stack item);

    /** Number of items that did not fit, or -1 (player offline / invalid stack). */
    int giveItem(UUID player, Stack stack);

    boolean setHeldSlot(UUID player, int slot);

    // ---- containers (ids are never reused during one run; -1 = none) ----
    long createContainer(int rows, String title);

    boolean removeContainer(long container);

    long blockContainer(int x, int y, int z);

    /** The slots (null items are empty); null if the container does not exist. */
    List<Stack> containerItems(long container);

    boolean setContainerSlot(long container, int slot, Stack item);

    List<UUID> containerViewers(long container);

    boolean openContainer(UUID player, long container);

    boolean openCraftingTable(UUID player);

    boolean closeContainer(UUID player);

    long openContainerOf(UUID player);
    default int[] enchantmentOffers(long container) { return null; }
    default boolean setEnchantmentOffers(long container, int[] offers) { return false; }
    default int[] anvilState(long container) { return null; }
    default String anvilRename(long container) { return null; }
    default boolean setAnvilState(long container, int[] state) { return false; }

    // ---- entities of every kind, player status, effects ----
    default List<WorldEntityInfo> worldEntities() { return List.of(); }

    default WorldEntityInfo worldEntity(int entityId) {
        for (WorldEntityInfo e : worldEntities()) if (e.entityId() == entityId) return e;
        return null;
    }

    /** Entity id of the new mob (entity type key such as {@code minecraft:zombie}), or -1. */
    default int spawnMob(String type, Pos position) { return -1; }

    default boolean damageMob(int entityId, float amount) { return false; }

    /** A statistic of an online player ({@code type} is the stat type: custom, mined, used, ...); -1 when unknown. */
    default int playerStatistic(UUID player, String type, String key) { return -1; }
    default boolean setPlayerStatistic(UUID player, String type, String key, int value) { return false; }

    /** One attribute modifier of a player (operation 0 add number, 1 add scalar, 2 multiply scalar 1). */
    record AttrMod(String id, double amount, int op) {}

    /** A player attribute's effective value; NaN when the player or attribute is unknown. */
    default double playerAttribute(UUID player, String attribute) { return Double.NaN; }
    default double playerAttributeBase(UUID player, String attribute) { return Double.NaN; }
    default boolean setPlayerAttributeBase(UUID player, String attribute, double value) { return false; }
    default List<AttrMod> playerAttributeModifiers(UUID player, String attribute) { return List.of(); }
    default boolean addPlayerAttributeModifier(UUID player, String attribute, AttrMod modifier) { return false; }
    default boolean removePlayerAttributeModifier(UUID player, String attribute, String id) { return false; }

    /** A mob's attribute value (max_health, movement_speed, attack_damage, armor); NaN if not modelled. */
    default double mobAttribute(int entityId, String attribute) { return Double.NaN; }

    default boolean setMobAttribute(int entityId, String attribute, double value) { return false; }

    /** Sets the biome of the 4x4x4 cell holding the block in the current dimension and resends the chunk. */
    default boolean setBiome(int x, int y, int z, String biomeKey) { return false; }

    /** Ticks between the saturated regeneration, unsaturated regeneration and starvation steps; null for an unknown player. */
    default int[] hungerRates(UUID player) { return null; }
    default boolean setHungerRate(UUID player, int which, int ticks) { return false; }

    /** Places a configured world generation feature at the block (as /place feature does); false when it cannot. */
    default boolean placeFeature(int x, int y, int z, String featureKey, long seed) { return false; }

    /** Entity id of the new falling block (block state id) at the exact position, or -1. */
    default int spawnFallingBlock(double x, double y, double z, int state) { return -1; }

    /** Entity id of the new arrow, or -1. */
    default int spawnArrow(double x, double y, double z, double dx, double dy, double dz, float speed, float spread, boolean spectral) { return -1; }

    /** Entity id of the bolt, or -1. */
    default int strikeLightning(Pos position) { return -1; }

    default boolean createExplosion(Pos position, float power, boolean fire, boolean breakBlocks) { return false; }

    default PlayerStatus playerStatus(UUID player) { return null; }

    /** {@code key}: fire, fall, air, exhaustion, absorption, sneak, sprint (0 or 1). */
    default boolean setPlayerStatus(UUID player, String key, double value) { return false; }

    /** The effects of a player ({@code player} set) or another living entity; null when it does not exist. */
    default List<EffectDto> effects(UUID player, int entityId) { return null; }

    default boolean addEffect(UUID player, int entityId, EffectDto effect) { return false; }

    default boolean removeEffect(UUID player, int entityId, int effect) { return false; }

    default boolean sendBlockChange(UUID player, int x, int y, int z, int state) { return false; }

    /** Chunk coordinates (x, z) of every loaded chunk of the active dimension. */
    default List<int[]> loadedChunks() { return List.of(); }

    /** The ender chest of an online player (27 slots); null when offline. */
    default List<Stack> enderItems(UUID player) { return null; }

    default boolean setEnderSlot(UUID player, int slot, Stack item) { return false; }

    /** Every game rule as {@code {name, serialized value, "1" for a boolean rule}}. */
    default List<String[]> gameRules() { return List.of(); }

    default boolean setGameRule(String name, String value) { return false; }

    /** A string-protocol operation of the sixth API round (see Game::api_op); null when the core refuses it. */
    default String[] call(String op, String... args) { return null; }

    /** [call] with item stacks (merchant offers and the like). */
    default String[] callItems(String op, java.util.List<Stack> stacks, String... args) { return null; }
    /** The answer of an operation that returns item stacks as well as lines. */
    record StackAnswer(java.util.List<Stack> stacks, String[] lines) {}
    default StackAnswer callStacks(String op, java.util.List<Stack> stacks, String... args) { return null; }

    /** The entity id the given entity (player or not) rides on, or -1. */
    default int vehicleOf(int rider) { return -1; }

    default List<Integer> ridersOf(int vehicle) { return List.of(); }

    default boolean mount(int rider, int vehicle) { return false; }

    default boolean dismount(int rider) { return false; }

    // ---- view updates sent to one player's client, and the recipe book ----
    /** Tells the client to reconnect to another server. */
    default boolean transfer(UUID player, String host, int port) { return false; }

    /**
     * One boss bar operation: {@code add} ({@code title, progress, color, style, flags}), {@code remove},
     * {@code progress} ({@code value}) or {@code name} ({@code title}); color and style are the Bukkit ordinals, flags
     * a bit set (1 darken sky, 2 boss music, 4 fog).
     */
    default boolean bossBar(UUID player, UUID bar, String op, String... args) { return false; }

    /** Stops sounds of the lower case source category (null: any) and sound key (null: any). */
    default boolean stopSound(UUID player, String category, String sound) { return false; }

    default boolean openSignEditor(UUID player, int x, int y, int z, boolean front) { return false; }

    /** The crack overlay at the block ({@code stage} 0..9, -1 clears it) as {@code breaker} (an entity id) mines it. */
    default boolean blockDamage(UUID player, int x, int y, int z, int stage, int breaker) { return false; }

    /** Opens the written book in the hand the player holds. */
    default boolean openBook(UUID player, boolean offHand) { return false; }

    /** Shows other front text on the sign at the position (false when no sign is there). */
    default boolean signChange(UUID player, int x, int y, int z, int dyeColor, boolean glowing, String[] lines) { return false; }

    /** {@code kind}: 0 swing main hand, 1 swing off hand, 2 hurt, 3 death, 4 love hearts, 5 firework burst. */
    default boolean animate(int entityId, int kind) { return false; }

    /** Shows what the player would see in {@code slot} (0 main hand, 1 off hand, 2 feet, 3 legs, 4 chest, 5 head) of an entity. */
    default boolean sendEquipment(UUID player, int entityId, int slot, Stack item) { return false; }

    /** The unlocked vanilla recipes ({@code minecraft:name}), or null when the player is offline. */
    default List<String> recipes(UUID player) { return null; }

    /** Unlocks or removes the named recipes; the number that changed, -1 when the player is offline. */
    default int changeRecipes(UUID player, List<String> names, boolean unlock) { return -1; }

    /** Definition of an advancement of the data pack. */
    record AdvDisplay(String title, String description, String frame, String icon, boolean hidden, boolean toast,
            boolean announce, float x, float y) {}

    record AdvInfo(String parent, List<String> criteria, List<List<String>> requirements, AdvDisplay display) {}

    /** Every advancement id ({@code minecraft:story/root}), sorted. */
    default List<String> advancementIds() { return List.of(); }

    /** The advancement with this id, or null. */
    default AdvInfo advancementInfo(String id) { return null; }

    /** The obtained criteria with their epoch milliseconds, or null when the player is offline or the id unknown. */
    default java.util.Map<String, Long> advancementProgress(UUID player, String id) { return null; }

    /** Obtains or takes back a criterion: -1 unknown or offline, 0 nothing changed, 1 changed. */
    default int changeCriterion(UUID player, String id, String criterion, boolean award) { return -1; }
}
