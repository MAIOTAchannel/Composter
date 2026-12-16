package dev.composter.bridge;

import java.net.InetAddress;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.UUID;
import java.util.logging.Level;

import org.bukkit.GameMode;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.block.BlockFace;
import org.bukkit.damage.DamageSource;
import org.bukkit.damage.DamageType;
import org.bukkit.entity.Entity;
import org.bukkit.entity.Player;
import org.bukkit.event.Event;
import org.bukkit.event.block.Action;
import org.bukkit.event.block.BlockBreakEvent;
import org.bukkit.event.block.BlockPlaceEvent;
import org.bukkit.event.entity.EntityDamageByEntityEvent;
import org.bukkit.event.entity.EntityDamageEvent;
import org.bukkit.event.entity.EntityPickupItemEvent;
import org.bukkit.event.entity.FoodLevelChangeEvent;
import org.bukkit.event.entity.ItemDespawnEvent;
import org.bukkit.event.entity.ItemSpawnEvent;
import org.bukkit.event.entity.PlayerDeathEvent;
import org.bukkit.event.inventory.ClickType;
import org.bukkit.event.inventory.CraftItemEvent;
import org.bukkit.event.inventory.InventoryAction;
import org.bukkit.event.inventory.InventoryClickEvent;
import org.bukkit.event.inventory.InventoryCloseEvent;
import org.bukkit.event.inventory.InventoryCreativeEvent;
import org.bukkit.event.inventory.InventoryOpenEvent;
import org.bukkit.event.inventory.InventoryType.SlotType;
import org.bukkit.event.player.AsyncPlayerChatEvent;
import org.bukkit.event.player.PlayerCommandPreprocessEvent;
import org.bukkit.event.player.PlayerDropItemEvent;
import org.bukkit.event.player.PlayerGameModeChangeEvent;
import org.bukkit.event.player.PlayerInteractEvent;
import org.bukkit.event.player.PlayerItemConsumeEvent;
import org.bukkit.event.player.PlayerItemHeldEvent;
import org.bukkit.event.player.PlayerJoinEvent;
import org.bukkit.event.player.PlayerLoginEvent;
import org.bukkit.event.player.PlayerMoveEvent;
import org.bukkit.event.player.PlayerPickupItemEvent;
import org.bukkit.event.player.PlayerQuitEvent;
import org.bukkit.event.player.PlayerChangedWorldEvent;
import org.bukkit.event.player.PlayerPortalEvent;
import org.bukkit.event.player.PlayerRespawnEvent;
import org.bukkit.event.player.PlayerTeleportEvent;
import org.bukkit.event.player.PlayerToggleSneakEvent;
import org.bukkit.event.player.PlayerToggleSprintEvent;
import org.bukkit.event.server.ServerCommandEvent;
import org.bukkit.inventory.EquipmentSlot;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.InventoryView;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.ShapelessRecipe;

import dev.composter.bridge.Dto.Pos;
import dev.composter.bridge.Dto.SlotRef;
import dev.composter.bridge.Dto.Stack;

/**
 * The implementation behind the {@code Bridge.onXxx} entry points: one method per core {@code Event} variant that
 * builds the Bukkit event(s), fires them and encodes the outcome. The encodings are documented on {@link Bridge}.
 */
final class Events {
    static final int CANCELLED = 1;
    static final int HANDLED = 2;
    /** Extra outcome bit: {@code BlockBreak.drop_items} / {@code PlayerDeath.keep_inventory}. */
    static final int FLAG = 4;

    private Events() {}

    static McsServer s() {
        return Bridge.server();
    }

    static CoreBackend core() {
        return s().core();
    }

    static void call(Event e) {
        s().getPluginManager().callEvent(e);
    }

    /** Fires {@code EntityTeleportEvent} for an API teleport; the destination to use, or null when a plugin cancelled it. */
    static Location entityTeleport(org.bukkit.entity.Entity entity, Location to) {
        org.bukkit.event.entity.EntityTeleportEvent event = new org.bukkit.event.entity.EntityTeleportEvent(entity, entity.getLocation(), to.clone());
        call(event);
        return event.isCancelled() ? null : event.getTo();
    }

    static McsPlayer player(String uuid) {
        McsPlayer p = s().playerFor(UUID.fromString(uuid));
        if (p == null) throw new IllegalStateException("player " + uuid + " is not online");
        return p;
    }

    private static String nullIfEmpty(String x) {
        return x == null || x.isEmpty() ? null : x;
    }

    private static Location loc(double[] d, int off) {
        return new Location(s().world(), d[off], d[off + 1], d[off + 2], (float) d[off + 3], (float) d[off + 4]);
    }

    private static Stack stack(int[] ints, String[] strs) {
        return Codec.decodeStack(ints, strs);
    }

    private static ItemStack bukkit(Stack st) {
        return st == null ? null : Items.fromDto(st);
    }

    // ---- login / join / quit / chat / move ----

    static int login(String uuid, String name, String[] io) {
        UUID id = UUID.fromString(uuid);
        McsServer s = s();
        McsPlayer p = s.loginPlayer(id, name);
        try {
            PlayerLoginEvent e = new PlayerLoginEvent(p, "", InetAddress.getLoopbackAddress());
            String preset = io[0];
            String denial = s.access().loginDenial(id, name);
            if (preset != null) {
                e.disallow(PlayerLoginEvent.Result.KICK_OTHER, preset);
            } else if (denial != null) {
                e.disallow(denial.startsWith("You are banned") ? PlayerLoginEvent.Result.KICK_BANNED : PlayerLoginEvent.Result.KICK_WHITELIST, denial);
            }
            call(e);
            if (e.getResult() != PlayerLoginEvent.Result.ALLOWED) {
                String msg = e.getKickMessage();
                io[0] = msg == null || msg.isEmpty() ? "Disconnected" : msg;
            } else {
                io[0] = null;
                s.access().remember(id, name);
            }
        } finally {
            p.dispose();
        }
        return 0;
    }

    static int join(String uuid, String[] io) {
        McsPlayer p = player(uuid);
        s().refreshOnline(); // the player is online from now on, also for async readers
        ServerMiscEvents.sendLinks(p);
        for (Player other : s().getOnlinePlayers()) {
            if (other instanceof McsPlayer viewer) viewer.hideAgain(p);
        }
        PlayerJoinEvent e = new PlayerJoinEvent(p, io[0]);
        call(e);
        s().syncCommands();
        io[0] = nullIfEmpty(e.getJoinMessage());
        return 0;
    }

    static int quit(String uuid, String[] io) {
        McsPlayer p = player(uuid);
        try {
            PlayerQuitEvent e = new PlayerQuitEvent(p, io[0]);
            call(e);
            io[0] = nullIfEmpty(e.getQuitMessage());
        } finally {
            s().forget(p.getUniqueId());
            p.dispose();
        }
        return 0;
    }

    /**
     * The core only knows "message + cancelled", so the bridge delivers chat itself: the event's format and
     * recipients are honoured, and the core is told the event is cancelled so that it does not broadcast a second
     * time. With no plugin changes the line is {@code <name> message} to every online player.
     */
    static int chat(String uuid, String[] io) {
        McsPlayer p = player(uuid);
        io[0] = deliverChat(p, io[0]);
        return CANCELLED;
    }

    /** Fires the chat event for {@code message} and delivers it; returns the final message text. */
    private static String deliverChat(McsPlayer p, String message) {
        // A player in a conversation talks to it instead of to the chat (no chat event, as in CraftBukkit).
        if (p.isConversing()) {
            p.acceptConversationInput(message);
            return message;
        }
        Set<Player> recipients = new HashSet<>(s().getOnlinePlayers().stream().map(x -> (Player) x).toList());
        // Fired synchronously on the primary thread, hence async = false.
        AsyncPlayerChatEvent e = new AsyncPlayerChatEvent(false, p, message, recipients);
        call(e);
        // The deprecated synchronous event: CraftBukkit fires it only when somebody listens, after the async one, on
        // the primary thread (already the case here), and its outcome replaces the async event's.
        if (org.bukkit.event.player.PlayerChatEvent.getHandlerList().getRegisteredListeners().length != 0) {
            org.bukkit.event.player.PlayerChatEvent legacy = new org.bukkit.event.player.PlayerChatEvent(p, e.getMessage(), e.getFormat(), e.getRecipients());
            legacy.setCancelled(e.isCancelled());
            call(legacy);
            e.setMessage(legacy.getMessage());
            e.setFormat(legacy.getFormat());
            e.setCancelled(legacy.isCancelled());
        }
        if (e.isCancelled()) return e.getMessage();
        // As in the core: nothing for an empty message or for a sender kicked meanwhile.
        if (!e.getMessage().isEmpty() && !p.kicked) {
            String line = String.format(e.getFormat(), p.getDisplayName(), e.getMessage());
            for (Player recipient : e.getRecipients()) core().sendMessage(recipient.getUniqueId(), line);
            core().consoleMessage(McsConsole.plain(line));
        }
        return e.getMessage();
    }

    /** {@code Player#chat}: a chat message (or, starting with a slash, a command) as if the player had typed it. */
    static void playerChatFromPlugin(McsPlayer p, String message) {
        if (message.startsWith("/")) {
            command(p.getUniqueId().toString(), message.substring(1));
        } else {
            deliverChat(p, message);
        }
    }

    static int move(String uuid, double[] d) {
        PlayerMoveEvent e = new PlayerMoveEvent(player(uuid), loc(d, 0), loc(d, 5));
        call(e);
        Location to = e.getTo();
        if (to != null) {
            d[5] = to.getX();
            d[6] = to.getY();
            d[7] = to.getZ();
            d[8] = to.getYaw();
            d[9] = to.getPitch();
        }
        return e.isCancelled() ? CANCELLED : 0;
    }

    static int toggleSneak(String uuid, boolean sneaking) {
        call(new PlayerToggleSneakEvent(player(uuid), sneaking));
        return 0; // the core event has no cancelled field
    }

    static int toggleSprint(String uuid, boolean sprinting) {
        call(new PlayerToggleSprintEvent(player(uuid), sprinting));
        return 0;
    }

    // ---- interaction and blocks ----

    private static final BlockFace[] FACES = {BlockFace.DOWN, BlockFace.UP, BlockFace.NORTH, BlockFace.SOUTH, BlockFace.WEST, BlockFace.EAST};

    static int interact(String uuid, int action, int hand, boolean hasPos, int x, int y, int z, int face) {
        McsPlayer p = player(uuid);
        Action a = switch (action) {
            case 0 -> Action.LEFT_CLICK_BLOCK;
            case 1 -> Action.RIGHT_CLICK_BLOCK;
            case 2 -> Action.LEFT_CLICK_AIR;
            default -> Action.RIGHT_CLICK_AIR;
        };
        EquipmentSlot slot = hand == 1 ? EquipmentSlot.OFF_HAND : EquipmentSlot.HAND;
        ItemStack held = slot == EquipmentSlot.HAND ? p.getInventory().getItemInMainHand() : p.getInventory().getItemInOffHand();
        if (held != null && held.getType().isAir()) held = null;
        McsBlock block = hasPos ? new McsBlock(s().world(), x, y, z) : null;
        BlockFace f = face >= 0 && face < 6 ? FACES[face] : BlockFace.SELF;
        PlayerInteractEvent e = new PlayerInteractEvent(p, a, held, block, f, slot);
        call(e);
        boolean cancelled = hasPos
                ? e.useInteractedBlock() == Event.Result.DENY || e.useItemInHand() == Event.Result.DENY
                : e.useItemInHand() == Event.Result.DENY;
        return cancelled ? CANCELLED : 0;
    }

    static int blockBreak(String uuid, int x, int y, int z, int state, boolean dropItems) {
        return blockBreak(uuid, x, y, z, state, dropItems, new int[1]);
    }

    static int blockBreak(String uuid, int x, int y, int z, int state, boolean dropItems, int[] io) {
        McsBlock block = new McsBlock(s().world(), x, y, z);
        // The event states what the block is; do not depend on a second read from the core.
        Bridge.eventBlock = new int[] {x, y, z, state};
        try {
            BlockBreakEvent e = new BlockBreakEvent(block, player(uuid));
            e.setDropItems(dropItems);
            e.setExpToDrop(io[0]);
            call(e);
            io[0] = e.getExpToDrop();
            if (!e.isCancelled()) TilePdc.drop(s(), block);
            return (e.isCancelled() ? CANCELLED : 0) | (e.isDropItems() ? FLAG : 0);
        } finally {
            Bridge.eventBlock = null;
        }
    }

    static int blockPlace(String uuid, int x, int y, int z, int state, int replaced, int hand, int[] io) {
        McsBlock block = new McsBlock(s().world(), x, y, z);
        McsBlockState replacedState = new McsBlockState(block, replaced);
        McsPlayer p = player(uuid);
        EquipmentSlot slot = hand == 1 ? EquipmentSlot.OFF_HAND : EquipmentSlot.HAND;
        ItemStack inHand = slot == EquipmentSlot.HAND ? p.getInventory().getItemInMainHand() : p.getInventory().getItemInOffHand();
        if (inHand == null) inHand = new ItemStack(Material.AIR);
        // While the event fires the block already reports the new state, as in Bukkit; changes a plugin makes to
        // this block go into the same array and come back as the outcome.
        int[] cell = {x, y, z, state};
        Bridge.eventBlock = cell;
        try {
            BlockPlaceEvent e;
            if (io.length > 1) {
                // A placement of several blocks (bed, door, tall plant): the replaced states of all of them.
                List<org.bukkit.block.BlockState> replacedStates = new ArrayList<>();
                replacedStates.add(replacedState);
                for (int i = 1; i + 4 < io.length; i += 5) {
                    McsBlock other = new McsBlock(s().world(), io[i], io[i + 1], io[i + 2]);
                    replacedStates.add(new McsBlockState(other, io[i + 4]));
                }
                e = new org.bukkit.event.block.BlockMultiPlaceEvent(replacedStates, block, inHand, p, true);
            } else {
                e = new BlockPlaceEvent(block, replacedState, block, inHand, p, true, slot);
            }
            call(e);
            io[0] = cell[3];
            return e.isCancelled() || !e.canBuild() ? CANCELLED : 0;
        } finally {
            Bridge.eventBlock = null;
        }
    }

    static int command(String uuid, String line) {
        McsServer s = s();
        if (uuid == null) {
            if (s.console().isConversing()) {
                s.console().acceptConversationInput(line);
                return HANDLED;
            }
            ServerCommandEvent e = new ServerCommandEvent(s.console(), line);
            call(e);
            if (e.isCancelled()) return HANDLED;
            return dispatch(s.console(), e.getCommand());
        }
        McsPlayer p = player(uuid);
        PlayerCommandPreprocessEvent e = new PlayerCommandPreprocessEvent(p, "/" + line);
        call(e);
        if (e.isCancelled()) return HANDLED;
        String msg = e.getMessage();
        return dispatch(p, msg.startsWith("/") ? msg.substring(1) : msg);
    }

    private static int dispatch(org.bukkit.command.CommandSender sender, String line) {
        try {
            return s().dispatchCommand(sender, line) ? HANDLED : 0;
        } catch (HostPanic p) {
            throw p;
        } catch (Throwable t) {
            // The command exists but its executor failed; the API already wraps the cause.
            s().getLogger().log(Level.SEVERE, "Error executing command '" + line + "'", t);
            return HANDLED;
        }
    }

    // ---- items ----

    static int itemSpawn(int[] ints, String[] strs, double x, double y, double z) {
        Stack st = stack(ints, strs);
        McsItem item = McsItem.detached(s(), st, new Pos(x, y, z));
        ItemSpawnEvent e = new ItemSpawnEvent(item, new Location(s().world(), x, y, z));
        call(e);
        return e.isCancelled() ? CANCELLED : 0;
    }

    static int itemDespawn(int entityId) {
        Dto.EntityInfo info = core().entity(entityId);
        if (info == null) return 0;
        McsItem item = new McsItem(s(), info);
        ItemDespawnEvent e = new ItemDespawnEvent(item, item.getLocation());
        call(e);
        return e.isCancelled() ? CANCELLED : 0;
    }

    static int dropItem(String uuid, int[] ints, String[] strs) {
        McsPlayer p = player(uuid);
        Location l = p.getEyeLocation();
        McsItem item = McsItem.detached(s(), stack(ints, strs), new Pos(l.getX(), l.getY(), l.getZ()));
        PlayerDropItemEvent e = new PlayerDropItemEvent(p, item);
        call(e);
        return e.isCancelled() ? CANCELLED : 0;
    }

    static int pickupItem(String uuid, int entityId, int[] ints, String[] strs) {
        McsPlayer p = player(uuid);
        Dto.EntityInfo info = core().entity(entityId);
        if (info == null) return 0; // gone; nothing to veto
        McsItem item = new McsItem(s(), info);
        int picked = stack(ints, strs).count();
        int remaining = Math.max(0, (info.stack() == null ? picked : info.stack().count()) - picked);
        EntityPickupItemEvent e = new EntityPickupItemEvent(p, item, remaining);
        call(e);
        if (e.isCancelled()) return CANCELLED;
        PlayerPickupItemEvent legacy = new PlayerPickupItemEvent(p, item, remaining);
        call(legacy);
        return legacy.isCancelled() ? CANCELLED : 0;
    }

    static int consume(String uuid, int[] ints, String[] strs) {
        PlayerItemConsumeEvent e = new PlayerItemConsumeEvent(player(uuid), bukkit(stack(ints, strs)));
        call(e);
        return e.isCancelled() ? CANCELLED : 0;
    }

    // ---- health ----

    private static DamageSource source(Entity causing) {
        DamageSource.Builder b = DamageSource.builder(DamageType.GENERIC);
        if (causing != null) b.withCausingEntity(causing).withDirectEntity(causing);
        return b.build();
    }

    /** The lava or fire block that hurts the player (the block at the feet or the head), or null. */
    private static org.bukkit.block.Block damagerBlock(McsPlayer p, EntityDamageEvent.DamageCause c) {
        if (c == EntityDamageEvent.DamageCause.HOT_FLOOR) {
            Location f = p.getLocation();
            org.bukkit.block.Block b = f.getWorld().getBlockAt(f.getBlockX(), (int) Math.floor(f.getY() - 0.2), f.getBlockZ());
            return b.getType() == Material.MAGMA_BLOCK ? b : null;
        }
        if (c == EntityDamageEvent.DamageCause.CONTACT) {
            Location f = p.getLocation();
            for (int dy = -1; dy <= 1; dy++) {
                for (int dx = -1; dx <= 1; dx++) {
                    for (int dz = -1; dz <= 1; dz++) {
                        org.bukkit.block.Block b = f.getWorld().getBlockAt(f.getBlockX() + dx, (int) Math.floor(f.getY() - 0.2) + dy, f.getBlockZ() + dz);
                        Material m = b.getType();
                        if (m == Material.CACTUS || m == Material.SWEET_BERRY_BUSH || m == Material.POINTED_DRIPSTONE) return b;
                    }
                }
            }
            return null;
        }
        if (c != EntityDamageEvent.DamageCause.LAVA && c != EntityDamageEvent.DamageCause.FIRE) return null;
        Location at = p.getLocation();
        for (double dy : new double[] {0, 1}) {
            org.bukkit.block.Block b = at.getWorld().getBlockAt(at.getBlockX(), (int) Math.floor(at.getY() + dy), at.getBlockZ());
            Material m = b.getType();
            boolean lava = m == Material.LAVA;
            boolean fire = m == Material.FIRE || m == Material.SOUL_FIRE || m == Material.CAMPFIRE || m == Material.SOUL_CAMPFIRE;
            if (c == EntityDamageEvent.DamageCause.LAVA ? lava : fire) return b;
        }
        return null;
    }

    static int damage(String uuid, int cause, String attacker, double[] io) {
        McsPlayer p = player(uuid);
        EntityDamageEvent.DamageCause c = switch (cause) {
            case 0 -> EntityDamageEvent.DamageCause.FALL;
            case 1 -> EntityDamageEvent.DamageCause.VOID;
            case 2 -> EntityDamageEvent.DamageCause.STARVATION;
            case 3 -> EntityDamageEvent.DamageCause.ENTITY_ATTACK;
            case 4 -> EntityDamageEvent.DamageCause.KILL;
            case 6 -> EntityDamageEvent.DamageCause.DROWNING;
            case 7 -> EntityDamageEvent.DamageCause.FIRE;
            case 8 -> EntityDamageEvent.DamageCause.FIRE_TICK;
            case 9 -> EntityDamageEvent.DamageCause.ENTITY_EXPLOSION;
            case 10 -> EntityDamageEvent.DamageCause.LIGHTNING;
            case 11 -> EntityDamageEvent.DamageCause.WORLD_BORDER;
            case 12 -> EntityDamageEvent.DamageCause.LAVA;
            case 13 -> EntityDamageEvent.DamageCause.MAGIC;
            case 14 -> EntityDamageEvent.DamageCause.WITHER;
            case 15 -> EntityDamageEvent.DamageCause.PROJECTILE;
            case 16 -> EntityDamageEvent.DamageCause.FALLING_BLOCK;
            case 17 -> EntityDamageEvent.DamageCause.CRAMMING;
            case 19 -> EntityDamageEvent.DamageCause.SONIC_BOOM;
            case 20 -> EntityDamageEvent.DamageCause.CONTACT;
            case 21 -> EntityDamageEvent.DamageCause.HOT_FLOOR;
            default -> EntityDamageEvent.DamageCause.CUSTOM;
        };
        McsPlayer by = attacker == null ? null : s().playerFor(UUID.fromString(attacker));
        org.bukkit.block.Block block = by == null ? damagerBlock(p, c) : null;
        EntityDamageEvent e = by != null
                ? new EntityDamageByEntityEvent(by, p, c, source(by), io[0])
                : block != null
                        ? new org.bukkit.event.entity.EntityDamageByBlockEvent(block, block.getState(), p, c, source(null), io[0])
                        : new EntityDamageEvent(p, c, source(null), io[0]);
        call(e);
        io[0] = e.getFinalDamage();
        return e.isCancelled() ? CANCELLED : 0;
    }

    static int death(String uuid, boolean keepInventory, String[] io) {
        McsPlayer p = player(uuid);
        List<ItemStack> drops = new ArrayList<>();
        for (ItemStack i : p.getInventory().getContents()) if (i != null) drops.add(new ItemStack(i));
        PlayerDeathEvent e = new PlayerDeathEvent(p, source(null), drops, 0, io[0]);
        e.setKeepInventory(keepInventory);
        call(e);
        io[0] = nullIfEmpty(e.getDeathMessage());
        return e.getKeepInventory() ? FLAG : 0;
    }

    /** {@code meta}: {dimension, bed spawn, anchor spawn}; the dimension is in/out together with {@code io}. */
    static int respawn(String uuid, int[] meta, double[] io) {
        McsPlayer p = player(uuid);
        PlayerRespawnEvent e = new PlayerRespawnEvent(p, new Location(s().world(meta[0]), io[0], io[1], io[2]),
                meta[1] != 0, meta[2] != 0, PlayerRespawnEvent.RespawnReason.DEATH);
        call(e);
        Location l = e.getRespawnLocation();
        io[0] = l.getX();
        io[1] = l.getY();
        io[2] = l.getZ();
        if (l.getWorld() instanceof McsWorld w) meta[0] = w.dimension();
        return 0;
    }

    private static org.bukkit.block.Block bedBlock(int[] pos) {
        return s().world().getBlockAt(pos[0], pos[1], pos[2]);
    }

    /** {@code bed}: the head of the bed. A cancelled event (or one that denies the bed) keeps the player standing. */
    static int bedEnter(String uuid, int[] bed) {
        org.bukkit.event.player.PlayerBedEnterEvent e = new org.bukkit.event.player.PlayerBedEnterEvent(
                player(uuid), bedBlock(bed), org.bukkit.event.player.PlayerBedEnterEvent.BedEnterResult.OK);
        call(e);
        return e.isCancelled() || e.useBed() == org.bukkit.event.Event.Result.DENY ? CANCELLED : 0;
    }

    static int bedLeave(String uuid, int[] bed) {
        call(new org.bukkit.event.player.PlayerBedLeaveEvent(player(uuid), bedBlock(bed), false));
        return 0;
    }

    /**
     * {@code cause}: 0 bed, 1 respawn anchor, 2 command, 3 plugin. {@code io}: {present, dimension, x, y, z} in/out
     * (a plugin may change the new spawn). Return {@link #CANCELLED} or 0.
     */
    static int spawnChange(String uuid, int cause, int[] io) {
        Location now = io[0] == 0 ? null : new Location(s().world(io[1]), io[2], io[3], io[4]);
        org.bukkit.event.player.PlayerSpawnChangeEvent.Cause c = switch (cause) {
            case 0 -> org.bukkit.event.player.PlayerSpawnChangeEvent.Cause.BED;
            case 1 -> org.bukkit.event.player.PlayerSpawnChangeEvent.Cause.RESPAWN_ANCHOR;
            case 2 -> org.bukkit.event.player.PlayerSpawnChangeEvent.Cause.COMMAND;
            case 3 -> org.bukkit.event.player.PlayerSpawnChangeEvent.Cause.PLUGIN;
            default -> org.bukkit.event.player.PlayerSpawnChangeEvent.Cause.UNKNOWN;
        };
        org.bukkit.event.player.PlayerSpawnChangeEvent e =
                new org.bukkit.event.player.PlayerSpawnChangeEvent(player(uuid), now, cause == 2, c);
        call(e);
        Location l = e.getNewSpawn();
        if (l == null) {
            io[0] = 0;
        } else if (l.getWorld() instanceof McsWorld w) {
            io[0] = 1;
            io[1] = w.dimension();
            io[2] = l.getBlockX();
            io[3] = l.getBlockY();
            io[4] = l.getBlockZ();
        }
        return e.isCancelled() ? CANCELLED : 0;
    }

    /** {@code dims}: {from, to} dimension indexes; {@code io}: {from x, y, z, to x, y, z} (the destination in/out). */
    static int portal(String uuid, int[] dims, double[] io) {
        McsPlayer p = player(uuid);
        Location from = new Location(s().world(dims[0]), io[0], io[1], io[2]);
        Location to = new Location(s().world(dims[1]), io[3], io[4], io[5]);
        boolean end = dims[0] == 2 || dims[1] == 2;
        PlayerPortalEvent e = new PlayerPortalEvent(p, from, to,
                end ? PlayerTeleportEvent.TeleportCause.END_PORTAL : PlayerTeleportEvent.TeleportCause.NETHER_PORTAL);
        call(e);
        Location t = e.getTo();
        if (t != null) {
            io[3] = t.getX();
            io[4] = t.getY();
            io[5] = t.getZ();
        }
        return e.isCancelled() || t == null ? CANCELLED : 0;
    }

    static int changedWorld(String uuid, int fromDimension) {
        call(new PlayerChangedWorldEvent(player(uuid), s().world(fromDimension)));
        return 0;
    }

    static int foodLevel(String uuid, int[] io) {
        FoodLevelChangeEvent e = new FoodLevelChangeEvent(player(uuid), io[0]);
        call(e);
        io[0] = Math.max(0, Math.min(20, e.getFoodLevel()));
        return e.isCancelled() ? CANCELLED : 0;
    }

    static int expChange(String uuid, int[] io) {
        org.bukkit.event.player.PlayerExpChangeEvent e = new org.bukkit.event.player.PlayerExpChangeEvent(player(uuid), io[0]);
        call(e);
        io[0] = e.getAmount();
        return 0;
    }

    static int levelChange(String uuid, int oldLevel, int newLevel) {
        call(new org.bukkit.event.player.PlayerLevelChangeEvent(player(uuid), oldLevel, newLevel));
        return 0;
    }

    static int heldSlot(String uuid, int from, int to) {
        PlayerItemHeldEvent e = new PlayerItemHeldEvent(player(uuid), from, to);
        call(e);
        return e.isCancelled() ? CANCELLED : 0;
    }

    static int gameMode(String uuid, int mode) {
        GameMode g = switch (mode) {
            case 1 -> GameMode.CREATIVE;
            case 2 -> GameMode.ADVENTURE;
            case 3 -> GameMode.SPECTATOR;
            default -> GameMode.SURVIVAL;
        };
        McsPlayer p = player(uuid);
        GameMode old = p.getGameMode();
        PlayerGameModeChangeEvent e = new PlayerGameModeChangeEvent(p, g);
        call(e);
        if (!e.isCancelled() && old != g) p.previousGameMode = old;
        return e.isCancelled() ? CANCELLED : 0;
    }

    // ---- windows ----

    static int containerOpen(String uuid, int kind, int rows, int x, int y, int z, int entity) {
        McsPlayer p = player(uuid);
        McsInventoryView view;
        Entity vehicle = entity >= 0 ? MoreEvents.anyEntity(entity) : null;
        if (vehicle instanceof InventoryHolder) {
            // A chest boat or a container minecart: the holder of the inventory is the entity.
            view = new McsInventoryView(s(), p, McsInventoryView.Kind.GENERIC,
                    s().vehicleInventory(vehicle, vehicle.getType().getKey().toString()));
        } else if (kind == 1) {
            view = new McsInventoryView(s(), p, McsInventoryView.Kind.TABLE, null);
        } else {
            McsBlock block = new McsBlock(s().world(), x, y, z);
            InventoryHolder holder = block.getState() instanceof InventoryHolder h ? h : null;
            McsInventory inv = holder instanceof org.bukkit.block.Chest chest
                    ? (McsInventory) chest.getInventory() : s().blockInventory(block, holder);
            view = new McsInventoryView(s(), p, McsInventoryView.Kind.GENERIC, inv);
        }
        InventoryOpenEvent e = new InventoryOpenEvent(view);
        call(e);
        if (e.isCancelled()) return CANCELLED;
        p.openKind(view.kind);
        return 0;
    }

    static int containerClose(String uuid, boolean hasContainer, long container) {
        McsPlayer p = player(uuid);
        McsInventoryView view;
        if (hasContainer) {
            view = new McsInventoryView(s(), p, McsInventoryView.Kind.GENERIC, s().containerInventory(container));
        } else if (p.openKind() == McsInventoryView.Kind.TABLE) {
            view = new McsInventoryView(s(), p, McsInventoryView.Kind.TABLE, null);
        } else {
            view = new McsInventoryView(s(), p, McsInventoryView.Kind.PLAYER, null);
        }
        try {
            call(new InventoryCloseEvent(view));
        } finally {
            p.openKind(null);
        }
        return 0;
    }

    private static SlotRef slotAt(int[] op, int at) {
        return new SlotRef(op[at], op[at + 1]);
    }

    private static int count(ItemStack st) {
        return st == null || st.getType().isAir() ? 0 : st.getAmount();
    }

    /** Op layout and the mapping to Bukkit's events are documented on {@link Bridge#onInventoryAction}. */
    static int inventoryAction(String uuid, int[] op, int[] ints, String[] strs) {
        McsPlayer p = player(uuid);
        McsInventoryView view = (McsInventoryView) p.getOpenInventory();
        ClickType click;
        InventoryAction action;
        int raw;
        int hotbarButton = -1;
        SlotType type;
        InventoryClickEvent e;
        switch (op[0]) {
            case 0 -> { // Move
                SlotRef from = slotAt(op, 1);
                SlotRef to = slotAt(op, 3);
                int n = op[5];
                if (to.kind() == Dto.CURSOR) {
                    raw = view.raw(from);
                    int have = count(view.getItem(raw));
                    if (n >= have) {
                        click = ClickType.LEFT;
                        action = InventoryAction.PICKUP_ALL;
                    } else if (n == (have + 1) / 2 && have > 1) {
                        click = ClickType.RIGHT;
                        action = InventoryAction.PICKUP_HALF;
                    } else {
                        click = ClickType.LEFT;
                        action = InventoryAction.PICKUP_SOME;
                    }
                } else if (from.kind() == Dto.CURSOR) {
                    raw = view.raw(to);
                    int have = count(view.getCursor());
                    if (n >= have) {
                        click = ClickType.LEFT;
                        action = InventoryAction.PLACE_ALL;
                    } else if (n == 1) {
                        click = ClickType.RIGHT;
                        action = InventoryAction.PLACE_ONE;
                    } else {
                        click = ClickType.LEFT;
                        action = InventoryAction.PLACE_SOME;
                    }
                } else {
                    raw = view.raw(from);
                    click = ClickType.SHIFT_LEFT;
                    action = InventoryAction.MOVE_TO_OTHER_INVENTORY;
                }
                if (raw < 0) return 0;
                e = new InventoryClickEvent(view, view.getSlotType(raw), raw, click, action);
            }
            case 1 -> { // Swap
                SlotRef a = slotAt(op, 1);
                SlotRef b = slotAt(op, 3);
                if (a.kind() == Dto.CURSOR || b.kind() == Dto.CURSOR) {
                    raw = view.raw(a.kind() == Dto.CURSOR ? b : a);
                    click = ClickType.LEFT;
                    action = InventoryAction.SWAP_WITH_CURSOR;
                } else if (isOffhand(a) || isOffhand(b)) {
                    raw = view.raw(isOffhand(a) ? b : a);
                    click = ClickType.SWAP_OFFHAND;
                    action = InventoryAction.HOTBAR_SWAP;
                } else if (isHotbar(b) || isHotbar(a)) {
                    SlotRef bar = isHotbar(b) ? b : a;
                    SlotRef other = isHotbar(b) ? a : b;
                    raw = view.raw(other);
                    hotbarButton = bar.index();
                    click = ClickType.NUMBER_KEY;
                    action = InventoryAction.HOTBAR_SWAP;
                } else {
                    raw = view.raw(a);
                    click = ClickType.UNKNOWN;
                    action = InventoryAction.UNKNOWN;
                }
                if (raw < 0) return 0;
                e = new InventoryClickEvent(view, view.getSlotType(raw), raw, click, action, hotbarButton);
            }
            case 2 -> { // Drop
                SlotRef from = slotAt(op, 1);
                int n = op[3];
                if (from.kind() == Dto.CURSOR) {
                    boolean all = n >= count(view.getCursor());
                    e = new InventoryClickEvent(view, SlotType.OUTSIDE, InventoryView.OUTSIDE,
                            all ? ClickType.WINDOW_BORDER_LEFT : ClickType.WINDOW_BORDER_RIGHT,
                            all ? InventoryAction.DROP_ALL_CURSOR : InventoryAction.DROP_ONE_CURSOR);
                } else {
                    raw = view.raw(from);
                    if (raw < 0) return 0;
                    int have = count(view.getItem(raw));
                    boolean all = have > 1 && n >= have;
                    e = new InventoryClickEvent(view, view.getSlotType(raw), raw,
                            all ? ClickType.CONTROL_DROP : ClickType.DROP,
                            all ? InventoryAction.DROP_ALL_SLOT : InventoryAction.DROP_ONE_SLOT);
                }
            }
            case 3 -> { // Craft
                boolean hasTo = op[2] != 0;
                SlotRef to = new SlotRef(op[3], op[4]);
                boolean shift = hasTo && to.kind() != Dto.CURSOR;
                ItemStack result = bukkit(stack(ints, strs));
                ShapelessRecipe recipe = new ShapelessRecipe(new NamespacedKey("mcs", "crafted"), result == null ? new ItemStack(Material.AIR) : result);
                e = new CraftItemEvent(recipe, view, SlotType.RESULT, 0,
                        shift ? ClickType.SHIFT_LEFT : ClickType.LEFT,
                        shift ? InventoryAction.MOVE_TO_OTHER_INVENTORY : InventoryAction.PICKUP_ALL);
            }
            default -> { // CreativeSet
                SlotRef slot = slotAt(op, 1);
                raw = view.raw(slot);
                if (raw < 0) return 0;
                ItemStack item = bukkit(stack(ints, strs));
                e = new InventoryCreativeEvent(view, view.getSlotType(raw), raw, item == null ? new ItemStack(Material.AIR) : item);
            }
        }
        // CraftBukkit (handleContainerClick): a click on the smithing result is a SmithItemEvent instead.
        if (view instanceof McsSmithingView && e.getRawSlot() == 3 && e.getClass() == InventoryClickEvent.class) {
            e = new org.bukkit.event.inventory.SmithItemEvent(view, e.getSlotType(), e.getRawSlot(), e.getClick(), e.getAction(),
                    e.getHotbarButton());
        }
        call(e);
        return e.isCancelled() ? CANCELLED : 0;
    }

    private static boolean isHotbar(SlotRef r) {
        return r.kind() == Dto.INVENTORY && r.index() <= 8;
    }

    private static boolean isOffhand(SlotRef r) {
        return r.kind() == Dto.INVENTORY && r.index() == 40;
    }

    // ---- the numeric events (Bridge.onEvent) ----

    /**
     * Layouts ({@code strs}; {@code nums}, in/out):
     * <pre>
     * explosion  [entity id or "", entity source 0/1]; [radius, fire, cx, cy, cz, n, (x, y, z)*n]  (the kept blocks come back)
     * weather    []; [raining, dimension]    thunder  []; [thundering, dimension]
     * lightning  []; [x, y, z]
     * burn       []; [x, y, z, hasIgniter, ix, iy, iz]
     * ignite     []; [x, y, z, hasSource, sx, sy, sz, cause (0 spread, 1 lava, 2 lightning, 3 explosion), state]
     * fromto     []; [fx, fy, fz, tx, ty, tz, face]
     * effect     [player uuid or ""]; [entity id, effect, amplifier, duration, removed]   (amplifier, duration come back)
     * mob_spawn  []; [entity id, x, y, z]       mob_damage  [attacker uuid or ""]; [entity id, amount]   (amount comes back)
     * mob_death  []; [entity id, x, y, z, by player]
     * vehicle_enter / vehicle_exit  []; [rider id, vehicle id]       hanging_break  []; [entity id, x, y, z]
     * block_grow []; [x, y, z, new state]
     * cookie_response [player uuid, key, payload as hex]; [present]
     * </pre>
     */
    static int generic(String kind, String[] strs, double[] n) {
        return switch (kind) {
            case "explosion" -> explosion(strs, n);
            case "cookie_response" -> {
                McsPlayer.cookieAnswered(strs[0], strs[1], strs[2], n[0] != 0);
                yield 0;
            }
            case "weather" -> s().world((int) n[1]).allowRainChange(n[0] != 0) ? 0 : CANCELLED;
            case "thunder" -> s().world((int) n[1]).allowThunderChange(n[0] != 0) ? 0 : CANCELLED;
            case "lightning" -> {
                int dimension = (int) n[3];
                String type = "minecraft:lightning_bolt";
                Entity bolt = Entities.typed(McsEntity.detached(s(), type, new Pos(n[0], n[1], n[2]), dimension), type);
                org.bukkit.event.weather.LightningStrikeEvent e = new org.bukkit.event.weather.LightningStrikeEvent(s().world(dimension),
                        (org.bukkit.entity.LightningStrike) bolt, org.bukkit.event.weather.LightningStrikeEvent.Cause.WEATHER);
                call(e);
                yield e.isCancelled() ? CANCELLED : 0;
            }
            case "burn" -> {
                org.bukkit.block.Block igniter = n[3] != 0 ? blockAt(n[4], n[5], n[6]) : null;
                org.bukkit.event.block.BlockBurnEvent e = new org.bukkit.event.block.BlockBurnEvent(blockAt(n[0], n[1], n[2]), igniter);
                call(e);
                if (!e.isCancelled()) TilePdc.drop(s(), e.getBlock());
                yield e.isCancelled() ? CANCELLED : 0;
            }
            case "ignite" -> ignite(n);
            case "fromto" -> {
                org.bukkit.event.block.BlockFromToEvent e = new org.bukkit.event.block.BlockFromToEvent(blockAt(n[0], n[1], n[2]),
                        blockAt(n[3], n[4], n[5]));
                call(e);
                yield e.isCancelled() ? CANCELLED : 0;
            }
            case "effect" -> effectChange(strs, n);
            case "resurrect" -> resurrect(strs, n);
            case "mob_spawn" -> ExtraEvents.mobSpawn(strs, n);
            case "mob_damage" -> ExtraEvents.mobDamage(strs, n);
            case "mob_death" -> ExtraEvents.mobDeath(n);
            case "vehicle_enter" -> ExtraEvents.vehicleEnter(n);
            case "vehicle_exit" -> ExtraEvents.vehicleExit(n);
            case "hanging_break" -> ExtraEvents.hangingBreak(n);
            case "block_grow" -> ExtraEvents.blockGrow(n);
            case "enchant_item" -> enchantItem(strs, n);
            case "prepare_enchant" -> prepareEnchant(strs, n);
            default -> -1;
        };
    }

    static int prepareAnvil(String uuid, String rename, int[] costs, int[] ints, String[] strs, Object[] output) {
        McsPlayer p = player(uuid);
        long id = s().core().openContainerOf(p.getUniqueId());
        if (id < 0) return -1;
        var view = new McsAnvilView(s(), p, s().containerInventory(id), rename, costs);
        Dto.Stack stack = Codec.decodeStack(ints, strs);
        var event = new org.bukkit.event.inventory.PrepareAnvilEvent(view, stack == null ? null : Items.fromDto(stack));
        p.withEventInventoryView(id, view, () -> call(event));
        Codec.Packed packed = Codec.encodeStack(Items.toDto(event.getResult()));
        output[0] = packed.ints();
        output[1] = packed.strs();
        return 0;
    }

    private static int prepareEnchant(String[] strs, double[] n) {
        McsPlayer p = player(strs[0]);
        long id = s().core().openContainerOf(p.getUniqueId());
        if (id < 0) return CANCELLED;
        McsInventory inventory = s().containerInventory(id);
        ItemStack item = inventory.getItem(0);
        if (item == null) return CANCELLED;
        var offers = new org.bukkit.enchantments.EnchantmentOffer[3];
        for (int i = 0; i < 3; i++) {
            int offset = 6 + i * 3;
            var enchant = McsEnchantment.byId((int)n[offset + 1]);
            if (enchant != null) offers[i] = new org.bukkit.enchantments.EnchantmentOffer(enchant, (int)n[offset + 2], (int)n[offset]);
        }
        var view = new McsEnchantmentView(s(), p, inventory, (int)n[4], offers);
        var block = new McsBlock((McsWorld)p.getWorld(), (int)n[0], (int)n[1], (int)n[2]);
        var event = new org.bukkit.event.enchantment.PrepareItemEnchantEvent(p, view, block, item, offers, (int)n[3]);
        event.setCancelled(n[5] != 0);
        p.withEventInventoryView(id, view, () -> call(event));
        for (int i = 0; i < 3; i++) {
            int offset = 6 + i * 3;
            var offer = event.getOffers()[i];
            if (offer != null && offer.getEnchantment() instanceof McsEnchantment enchant) {
                n[offset] = offer.getCost(); n[offset + 1] = enchant.id(); n[offset + 2] = offer.getEnchantmentLevel();
            } else {
                if (n[offset + 1] >= 0) n[offset] = 0;
                n[offset + 1] = -1; n[offset + 2] = -1;
            }
        }
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int enchantItem(String[] strs, double[] n) {
        McsPlayer p = player(strs[0]);
        Dto.SlotRead slot = s().core().slot(p.getUniqueId(), Dto.SlotRef.container(0));
        if (slot == null || !slot.exists() || slot.stack() == null) return CANCELLED;
        java.util.Map<org.bukkit.enchantments.Enchantment, Integer> enchants = new java.util.LinkedHashMap<>();
        int count = Math.min((int)n[7], (n.length - 8) / 2);
        for (int i = 0; i < count; i++) {
            McsEnchantment enchant = McsEnchantment.byId((int)n[8 + 2*i]);
            if (enchant != null) enchants.put(enchant, (int)n[9 + 2*i]);
        }
        McsEnchantment hint = McsEnchantment.byId((int)n[5]);
        if (hint == null) return CANCELLED;
        var block = new McsBlock((McsWorld)p.getWorld(), (int)n[0], (int)n[1], (int)n[2]);
        var event = new org.bukkit.event.enchantment.EnchantItemEvent(p, p.getOpenInventory(), block,
                Items.fromDto(slot.stack()), (int)n[4], enchants, hint, (int)n[6], (int)n[3]);
        call(event);
        int written = 0;
        for (var entry : event.getEnchantsToAdd().entrySet()) {
            if (!(entry.getKey() instanceof McsEnchantment enchant) || written >= (n.length - 8) / 2) continue;
            n[8 + 2*written] = enchant.id();
            n[9 + 2*written] = entry.getValue();
            written++;
        }
        n[7] = written;
        n[4] = event.getExpLevelCost();
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static McsBlock blockAt(double x, double y, double z) {
        return new McsBlock(s().world(), (int) Math.floor(x), (int) Math.floor(y), (int) Math.floor(z));
    }

    private static int explosion(String[] strs, double[] n) {
        float radius = (float) n[0];
        boolean fire = n[1] != 0;
        Location at = new Location(s().world(), n[2], n[3], n[4]);
        int count = (int) n[5];
        List<org.bukkit.block.Block> blocks = new ArrayList<>(count);
        for (int i = 0; i < count; i++) blocks.add(blockAt(n[6 + 3 * i], n[7 + 3 * i], n[8 + 3 * i]));
        Entity entity = null;
        if (!strs[0].isEmpty()) {
            Dto.WorldEntityInfo info = core().worldEntity(Integer.parseInt(strs[0]));
            if (info != null) entity = Entities.wrap(s(), info, 0);
        }
        if (entity == null && strs[1].equals("1")) {
            entity = Entities.detached(s(), "minecraft:tnt", new Pos(n[2], n[3], n[4]), false);
        }
        float yield = radius > 0 ? 1.0f / radius : 1.0f;
        boolean keep;
        if (entity != null) {
            org.bukkit.event.entity.ExplosionPrimeEvent prime = new org.bukkit.event.entity.ExplosionPrimeEvent(entity, radius, fire);
            call(prime);
            if (prime.isCancelled()) return CANCELLED;
            org.bukkit.event.entity.EntityExplodeEvent e = new org.bukkit.event.entity.EntityExplodeEvent(entity, at, blocks, yield,
                    org.bukkit.ExplosionResult.DESTROY);
            call(e);
            keep = e.isCancelled();
        } else {
            org.bukkit.block.Block center = blockAt(n[2], n[3], n[4]);
            org.bukkit.event.block.BlockExplodeEvent e = new org.bukkit.event.block.BlockExplodeEvent(center, center.getState(), blocks,
                    yield, org.bukkit.ExplosionResult.DESTROY);
            call(e);
            keep = e.isCancelled();
        }
        n[5] = blocks.size();
        if (!keep) for (org.bukkit.block.Block b : blocks) TilePdc.drop(s(), b);
        for (int i = 0; i < blocks.size(); i++) {
            org.bukkit.block.Block b = blocks.get(i);
            n[6 + 3 * i] = b.getX();
            n[7 + 3 * i] = b.getY();
            n[8 + 3 * i] = b.getZ();
        }
        return keep ? FLAG : 0;
    }

    private static int ignite(double[] n) {
        McsBlock block = blockAt(n[0], n[1], n[2]);
        org.bukkit.block.Block source = n[3] != 0 ? blockAt(n[4], n[5], n[6]) : null;
        int cause = (int) n[7];
        org.bukkit.event.block.BlockIgniteEvent.IgniteCause c = switch (cause) {
            case 1 -> org.bukkit.event.block.BlockIgniteEvent.IgniteCause.LAVA;
            case 2 -> org.bukkit.event.block.BlockIgniteEvent.IgniteCause.LIGHTNING;
            case 3 -> org.bukkit.event.block.BlockIgniteEvent.IgniteCause.EXPLOSION;
            default -> org.bukkit.event.block.BlockIgniteEvent.IgniteCause.SPREAD;
        };
        org.bukkit.event.block.BlockIgniteEvent e = new org.bukkit.event.block.BlockIgniteEvent(block, c, source);
        call(e);
        if (e.isCancelled()) return CANCELLED;
        if (cause == 0 && source != null) {
            org.bukkit.event.block.BlockSpreadEvent spread = new org.bukkit.event.block.BlockSpreadEvent(block, source,
                    new McsBlockState(block, (int) n[8]));
            call(spread);
            if (spread.isCancelled()) return CANCELLED;
        }
        return 0;
    }

    private static int resurrect(String[] strs, double[] n) {
        org.bukkit.entity.LivingEntity entity;
        if (!strs[0].isEmpty()) {
            entity = player(strs[0]);
        } else {
            Dto.WorldEntityInfo info = core().worldEntity((int) n[0]);
            if (info == null || !info.living()) return 0;
            entity = (org.bukkit.entity.LivingEntity) Entities.wrap(s(), info, 0);
        }
        org.bukkit.event.entity.EntityResurrectEvent e = new org.bukkit.event.entity.EntityResurrectEvent(entity);
        call(e);
        return e.isCancelled() ? CANCELLED : 0;
    }

    private static int effectChange(String[] strs, double[] n) {
        org.bukkit.entity.LivingEntity entity;
        if (!strs[0].isEmpty()) {
            entity = player(strs[0]);
        } else {
            Dto.WorldEntityInfo info = core().worldEntity((int) n[0]);
            if (info == null || !info.living()) return 0;
            entity = (org.bukkit.entity.LivingEntity) Entities.wrap(s(), info, 0);
        }
        int effect = (int) n[1];
        boolean removed = n[4] != 0;
        org.bukkit.potion.PotionEffectType type = Effects.type(effect);
        if (type == null) return 0;
        org.bukkit.potion.PotionEffect old = entity.getPotionEffect(type);
        org.bukkit.potion.PotionEffect added = removed ? null
                : Effects.fromDto(new Dto.EffectDto(effect, (int) n[2], (int) n[3], false, true, true));
        org.bukkit.event.entity.EntityPotionEffectEvent.Action action = removed
                ? org.bukkit.event.entity.EntityPotionEffectEvent.Action.REMOVED
                : old == null ? org.bukkit.event.entity.EntityPotionEffectEvent.Action.ADDED
                        : org.bukkit.event.entity.EntityPotionEffectEvent.Action.CHANGED;
        org.bukkit.event.entity.EntityPotionEffectEvent e = new org.bukkit.event.entity.EntityPotionEffectEvent(entity, old, added,
                org.bukkit.event.entity.EntityPotionEffectEvent.Cause.UNKNOWN, action, false);
        call(e);
        if (e.isCancelled()) return CANCELLED;
        org.bukkit.potion.PotionEffect now = e.getNewEffect();
        if (!removed && now != null) {
            n[2] = now.getAmplifier();
            n[3] = now.isInfinite() ? -1 : now.getDuration();
        }
        return 0;
    }}
