package dev.composter.bridge;

/**
 * The only door from Java into the Rust core: the static native methods, registered by the
 * {@code composter-bukkit} crate with {@code RegisterNatives} on class {@code dev/composter/bridge/Natives}.
 * {@link JniBackend} adapts them to {@link CoreBackend}. This class IS the specification phase 2 writes the Rust
 * side against; signatures are stable.
 *
 * <p>All methods except {@link #log} and {@link #jvmExiting} are valid only on the server's primary (tick) thread
 * while the core is inside a call into the extension; anywhere else they throw {@link IllegalStateException}. (If
 * the Rust core panics while serving one, it throws {@link HostPanic} instead; see there.)
 *
 * <h2>Conventions</h2>
 * <ul>
 * <li>{@code uuid}: {@code String}, canonical lower-case hyphenated form. A player that is not online gives
 *     {@code false} / {@code null} / {@code -1} as stated per method (never an exception).</li>
 * <li>Positions are {@code double x, y, z}; yaw/pitch {@code float}; velocities {@code double} blocks per tick.</li>
 * <li><b>Packed stacks</b> ({@link Codec}): a list of N slots (N = 1 for a single stack) is the pair
 *     {@code int[] ints, String[] strs}:
 *     <pre>
 *   ints = [ N, then per slot: 0 (empty)  |  1, item, count, damage, flags, loreCount, enchCount, (enchId, level)*enchCount ]
 *   strs = per non-empty slot in order: [name if flags&amp;2] ++ lore lines
 *   flags: bit0 unbreakable, bit1 has custom name.   item = item registry (protocol) id.
 *     </pre>
 *     As a parameter they are two parameters {@code (int[] ints, String[] strs)}; as a return value they are one
 *     {@code Object[2] { int[] ints, String[] strs }} (a Java {@code Object[]} whose elements are an
 *     {@code int[]} and a {@code String[]}).</li>
 * <li>Slot reference: two ints {@code (kind, index)}: kind 0 cursor (index 0), 1 player inventory slot
 *     {@code 0..40} (Bukkit {@code PlayerInventory} numbering), 2 crafting grid slot, 3 crafting result (index 0),
 *     4 slot of the open generic container.</li>
 * </ul>
 */
final class Natives {
    private Natives() {}

    // ================================================================== server

    /** @return uuids of all online players (including one kicked earlier this tick; see CoreApi docs). */
    static native String[] onlinePlayerIds();

    /** Name of an online player, or null when not online. */
    static native String playerName(String uuid);

    /**
     * Snapshot numbers of an online player, or null when not online:
     * {@code double[17] = x, y, z, yaw, pitch, onGround(0/1), gameMode(0 survival,1 creative,2 adventure,3 spectator),
     * entityId, health, food, saturation, dead(0/1), sneaking(0/1), sprinting(0/1), heldSlot(0..8), op(0/1),
     * edition(0 Java,1 Bedrock)}.
     */
    static native double[] playerState(String uuid);

    static native int maxPlayers();

    static native long currentTick();

    static native void requestShutdown();

    /** {@code CoreApi::save_all}. */
    static native void saveAll();

    /** Output for the server console (the answer to a console command). */
    static native void consoleMessage(String text);

    /**
     * {@code CoreApi::set_commands}: replaces the extension's command list. {@code names[i]} (no slash, lower case)
     * pairs with {@code descriptions[i]}; both arrays have the same length (possibly 0).
     */
    static native void setCommands(String[] names, String[] descriptions);
    static native void setCommandPermissions(String uuid, String[] labels);

    /** {@code CoreApi::is_op}. */
    static native boolean isOp(String uuid);

    /** {@code CoreApi::set_op}; works for players that are not online. */
    static native void setOp(String uuid, String name, boolean op);

    /**
     * Thread-safe. Called by the JVM shutdown hook: asks the host to stop the server and blocks
     * until it has finished (the hook bounds the wait).
     */
    static native void jvmExiting();

    /** Thread-safe. Levels: 0 trace .. 2 debug, 3 info, 4 warn, 5 error. */
    static native void log(int level, String message);

    // ================================================================== world

    /** {@code CoreApi::world_name}, e.g. {@code minecraft:overworld}. */
    static native String worldName();

    static native long worldSeed();

    /** {@code double[5] = x, y, z, yaw, pitch} of the world spawn. */
    static native double[] worldSpawn();

    static native boolean setWorldSpawn(double x, double y, double z, float yaw, float pitch);

    static native int difficulty();

    static native void setDifficulty(int difficulty);

    /** {@code long[2] = worldAge, timeOfDay} ({@code CoreApi::time}). */
    static native long[] time();

    static native void setTimeOfDay(long timeOfDay);

    /** {@code int[5] = clearWeatherTime, rainTime, thunderTime, raining, thundering} ({@code CoreApi::weather}). */
    static native int[] weather();

    static native void setWeather(int clearWeatherTime, int rainTime, int thunderTime, int raining, int thundering);

    /** Block state id; positions outside the world are air (0). */
    static native int getBlock(int x, int y, int z);

    /** {@code CoreApi::set_block}: true exactly when the position is valid and the state id is valid. */
    static native boolean setBlock(int x, int y, int z, int state);
    static native int getBlockIn(int dimension, int x, int y, int z);
    static native boolean setBlockIn(int dimension, int x, int y, int z, int state);
    static native int playerDimension(String uuid);
    static native boolean teleportDimension(String uuid, int dimension, double x, double y, double z, float yaw, float pitch);

    /** Highest non-air Y of the column, or {@code Integer.MIN_VALUE} for an empty column. */
    static native int highestBlockY(int x, int z);

    /** Makes the dimension (0, 1, 2) the one the world calls work on; returns the previous index or -1. */
    static native int enterDimension(int dimension);

    /** {@code double[5] = dimension, x, y, z, forced} of the player's respawn point; empty when there is none. */
    static native double[] respawnPoint(String uuid);

    static native boolean setRespawnPoint(String uuid, int dimension, int x, int y, int z, boolean forced, boolean clear);

    /** {@code double[9] = centre x, centre z, size, lerp target, lerp ticks, damage per block, buffer, warning blocks, warning ticks}. */
    static native double[] worldBorder(int dimension);

    /** {@code what}: 0 size (a = size, b = ticks), 1 centre (a = x, b = z), 2 damage (a = per block, b = buffer), 3 warning (a = blocks, b = ticks). */
    static native boolean setWorldBorder(int dimension, int what, double a, double b);

    /** {@code CoreApi::play_sound}: sound is a resource location such as {@code minecraft:entity.arrow.hit}. */
    static native void playSound(double x, double y, double z, String sound, float volume, float pitch,
            int source, long seed);

    // ================================================================== entities (non-players)

    /** Entity ids of every non-player entity. */
    static native int[] entityIds();

    /**
     * {@code double[8] = kind(1 = dropped item), x, y, z, vx, vy, vz, ageTicks}, or null if there is no such entity.
     */
    static native double[] entityState(int entityId);

    /** Entity uuid string, or null if there is no such entity. */
    static native String entityUuid(int entityId);

    /** The stack of a dropped item entity as a packed single stack; null for other kinds / unknown ids. */
    static native Object[] entityStack(int entityId);

    /** {@code CoreApi::spawn_item}; returns the entity id or -1 when the stack is invalid. */
    static native int spawnItem(double x, double y, double z, double vx, double vy, double vz, int[] ints,
            String[] strs);

    static native boolean removeEntity(int entityId);

    static native boolean teleportEntity(int entityId, double x, double y, double z);

    static native boolean setEntityVelocity(int entityId, double vx, double vy, double vz);

    /** Replaces the stack of an item entity (packed single, non-empty). */
    static native boolean setEntityItem(int entityId, int[] ints, String[] strs);

    // ================================================================== items, blocks, settings
    /** {@code long[6] = pickupDelay, ticksLived, despawnAge, unlimitedLifetime(0/1), gravity(0/1), onGround(0/1)}; null if not an item. */
    static native long[] itemState(int entityId);

    /** Uuid of the owner ({@code which} 0: the only player who may pick the item up) or thrower (1), or null. */
    static native String itemActor(int entityId, int which);

    static native boolean setItemState(int entityId, long pickupDelay, long ticksLived, long despawnAge,
            boolean unlimitedLifetime, boolean gravity, String owner, String thrower);

    /** {@code (block light << 4) | sky light}. */
    static native int lightAt(int x, int y, int z);

    /** Biome id (for example {@code minecraft:plains}) or null outside the world. */
    static native String biomeAt(int x, int y, int z);

    /** Redstone power delivered by the neighbour in direction {@code face} (0 down, 1 up, 2 north, 3 south, 4 west, 5 east). */
    static native int powerFrom(int x, int y, int z, int face);

    /** What breaking the block with the tool (packed single; absent entry = bare hand) drops, as packed stacks. */
    static native Object[] blockDrops(int x, int y, int z, int[] ints, String[] strs);

    static native boolean breakNaturally(int x, int y, int z, int[] ints, String[] strs, boolean dropLoot);

    /** The game mode new players get (0 survival, 1 creative, 2 adventure, 3 spectator). */
    static native void setDefaultGameMode(int gameMode);

    /** {@code int[3] = maxViewDistance, simulationDistance, defaultGameMode}. */
    static native int[] serverSettings();

    /**
     * {@code double[7 + 6 * boxes] = hardness, blastResistance, lightEmission, lightOpacity, flags, pushReaction,
     * boxCount, boxes (minX, minY, minZ, maxX, maxY, maxZ)*}; null for an invalid state. flags: 1 solid, 2 full cube,
     * 4 redstone conductor, 8 replaceable, 16 signal source, 32 needs the right tool. pushReaction: 0 normal,
     * 1 push only, 2 destroy, 3 block, 4 ignore.
     */
    static native double[] blockProps(int state);

    /**
     * Crafting recipes: {@code [count, per recipe: kind (0 shaped, 1 shapeless), width, height, resultItem,
     * resultCount, cellCount, per cell: n (0 = must be empty) then n item ids]}.
     */
    static native int[] recipeData();

    static native String[] recipeNames();

    /**
     * Cooking recipes: {@code [count, per recipe: kind (0 smelting, 1 blasting, 2 smoking, 3 campfire), resultItem,
     * resultCount, cookingTime, experience (float bits), ingredientCount, ingredient ids]}.
     */
    static native int[] cookingData();

    static native String[] cookingNames();

    /** Whether the item is the right tool for the drops of the block state. */
    static native boolean isPreferredTool(int state, int item);

    /** Names (with namespace) of all tags of a registry (0 blocks, 1 items). */
    static native String[] tagNames(int registry);

    /** Registry names (with namespace) of the members of a tag, or null for an unknown tag. */
    static native String[] tagMembers(int registry, String name);

    /** Index into {@link #recipeNames()} of the recipe the grid ({@code items}: item id or -1, row-major) matches, or -1. */
    static native int matchCrafting(int[] items, int width, int height);

    // ================================================================== players

    static native boolean sendMessage(String uuid, String text);

    static native void broadcastMessage(String text);

    static native boolean sendActionBar(String uuid, String text);

    /** Times in ticks. */
    static native boolean sendTitle(String uuid, String title, String subtitle, int fadeIn, int stay, int fadeOut);

    static native boolean playSoundTo(String uuid, double x, double y, double z, String sound, float volume,
            float pitch, int source, long seed);

    static native boolean kick(String uuid, String reason);

    static native boolean teleport(String uuid, double x, double y, double z, float yaw, float pitch);

    static native boolean setVelocity(String uuid, double vx, double vy, double vz);

    /** gameMode: 0 survival, 1 creative, 2 adventure, 3 spectator. */
    static native boolean setGameMode(String uuid, int gameMode);

    static native boolean setHealth(String uuid, float health);

    static native boolean damage(String uuid, float amount);

    static native boolean setFood(String uuid, int food, float saturation);

    /** {@code int[3] = level, total points, Float.floatToIntBits(progress)}; empty when the player is offline. */
    static native int[] experience(String uuid);

    static native boolean setExperience(String uuid, int level, float progress, int total);

    static native boolean giveExperience(String uuid, int amount);

    static native boolean giveExperienceLevels(String uuid, int amount);

    /** {@code name == null} resets the list name. */
    static native boolean setPlayerListName(String uuid, String name);

    static native boolean setPlayerListHeaderFooter(String uuid, String header, String footer);

    /**
     * {@code CoreApi::set_sidebar}. {@code title == null} hides the sidebar (then {@code texts} and {@code scores}
     * are empty arrays). Otherwise {@code texts[i]}/{@code scores[i]} is line i from the top (same length, at most 15).
     */
    static native boolean setSidebar(String uuid, String title, String[] texts, int[] scores);

    // ================================================================== inventories

    /** 41 slots (Bukkit PlayerInventory numbering) as packed stacks; null if the player is not online. */
    static native Object[] inventory(String uuid);

    /** One slot as a packed single stack (entry absent when empty); null when the slot does not exist right now. */
    static native Object[] slot(String uuid, int kind, int index);

    /** {@code CoreApi::set_slot}; {@code ints/strs} is a packed single stack (entry absent = clear the slot). */
    static native boolean setSlot(String uuid, int kind, int index, int[] ints, String[] strs);

    /** {@code CoreApi::give_item}: items that did not fit (0..255), or -1 if offline or the stack is invalid. */
    static native int giveItem(String uuid, int[] ints, String[] strs);

    static native boolean setHeldSlot(String uuid, int slot);

    // ================================================================== containers

    /** {@code rows} 1..6; returns the container id or -1. */
    static native long createContainer(int rows, String title);

    static native boolean removeContainer(long container);

    /** Container of the chest-like block at the position, or -1. */
    static native long blockContainer(int x, int y, int z);

    /** The container's slots as packed stacks; null if it does not exist. */
    static native Object[] containerItems(long container);

    /** The 27 slots of a player's ender chest as packed stacks; null when the player is not online. */
    static native Object[] enderItems(String player);

    static native boolean setEnderSlot(String player, int slot, int[] ints, String[] strs);

    /** What the player sees in an equipment slot of an entity (packed stack, entry absent = empty). */
    static native boolean sendEquipment(String player, int entityId, int slot, int[] ints, String[] strs);

    /** Packed single stack, entry absent = clear. */
    static native boolean setContainerSlot(long container, int slot, int[] ints, String[] strs);

    /** Uuids of the players that have the container open. */
    static native String[] containerViewers(long container);

    static native boolean openContainer(String uuid, long container);

    static native boolean openCraftingTable(String uuid);

    static native boolean closeContainer(String uuid);

    /** Id of the generic container the player has open, or -1. */
    static native long openContainerOf(String uuid);
    static native int[] enchantmentOffers(long id);
    static native boolean setEnchantmentOffers(long id, int[] values);
    static native int[] anvilState(long id);
    static native String anvilRename(long id);
    static native boolean setAnvilState(long id, int[] values);

    // ================================================================== generic extension operations

    /**
     * One of the {@code ext_call} operations of the Rust side (entities of every kind, player status, effects,
     * per-player block changes, explosions ...): string arguments in, string lines out; null is the failure answer,
     * an empty array the plain success. See {@code natives.rs}.
     */
    static native String[] extCall(String op, String[] args);

    /** {@code CoreApi::ext_op_items}: {@link #extCall} with packed item stacks. */
    static native String[] extCallItems(String op, String[] args, int[] ints, String[] strs);

    /** {@code CoreApi::ext_op_stacks}: {@code Object[3] { int[] ints, String[] strs, String[] lines }} (packed stacks, then the answer's lines), or null. */
    static native Object[] extCallStacks(String op, String[] args, int[] ints, String[] strs);
}
