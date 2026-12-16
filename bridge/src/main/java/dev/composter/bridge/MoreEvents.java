package dev.composter.bridge;

import java.util.ArrayList;
import java.util.List;

import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.Statistic;
import org.bukkit.entity.AbstractVillager;
import org.bukkit.entity.Entity;
import org.bukkit.entity.EntityType;
import org.bukkit.entity.LivingEntity;
import org.bukkit.event.player.PlayerStatisticIncrementEvent;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.MerchantRecipe;
import org.bukkit.util.Vector;

import dev.composter.bridge.Dto.WorldEntityInfo;

/**
 * Core occurrences ({@code Event::Occurrence}) that become Bukkit events, reached through {@code GameplayEvents.rich}.
 * Layouts ({@code strs}; {@code nums}, in/out; {@code stacks}):
 * <pre>
 * stat_increment            [player uuid, stat type, stat key]; [previous, new (in/out)]
 * riptide                   [player uuid, trident item key]; [riptide level]
 * air_change                [player uuid]; [new air (in/out)]
 * toggle_glide              [player uuid]; [1 when gliding starts, 0 when it ends]
 * villager_acquire_trade    []; [max uses, reward exp, villager xp, price multiplier, demand, villager id]; stacks: result, cost a, cost b
 * leaves_decay              []; [x, y, z]
 * structure_grow            [feature id]; [x, y, z, 1 when bone meal, then x, y, z, state id per block]
 * block_fertilize          [player uuid, optional]; [x, y, z]
 * inventory_drag           see InventoryEvents
 * locale_change             [player uuid, new locale]
 * resource_pack_status      [player uuid, pack uuid]; [status ordinal of PlayerResourcePackStatusEvent.Status]
 * villager_replenish_trade  []; [uses, max uses, reward exp, villager xp, price multiplier, demand, villager id, bonus]; stacks: result, cost a, cost b
 * </pre>
 */
final class MoreEvents {
    private MoreEvents() {}

    private static McsServer s() {
        return Events.s();
    }

    /** {@code PlayerLocaleChangeEvent}; the player's locale is the new one once the event is through. */
    private static int localeChange(String[] strs) {
        McsPlayer p = Events.player(strs[0]);
        Events.call(new org.bukkit.event.player.PlayerLocaleChangeEvent(p, strs[1]));
        p.locale(strs[1]);
        return 0;
    }

    private static int resourcePackStatus(String[] strs, double[] n) {
        var statuses = org.bukkit.event.player.PlayerResourcePackStatusEvent.Status.values();
        int index = (int) n[0];
        if (index < 0 || index >= statuses.length) return 0;
        Events.call(new org.bukkit.event.player.PlayerResourcePackStatusEvent(
                Events.player(strs[0]), java.util.UUID.fromString(strs[1]), statuses[index]));
        return 0;
    }

    static int rich(String kind, String[] strs, double[] n, List<Dto.Stack> stacks, Object[] output) {
        return switch (kind) {
            case "player_shear_entity" -> playerShear(strs, n, stacks);
            case "block_shear_entity" -> blockShear(n, stacks);
            case "player_harvest_block" -> harvest(strs, n, stacks, output);
            case "entity_portal_enter" -> portalEnter(n);
            case "entity_portal" -> portal(n);
            case "entity_portal_exit" -> portalExit(n);
            case "entity_target" -> target(strs, n);
            case "player_item_mend" -> mend(strs, n, stacks);
            case "furnace_extract" -> furnaceExtract(strs, n);
            case "toggle_swim" -> toggleSwim(strs, n);
            case "pose_change" -> poseChange(strs, n);
            case "stat_increment" -> statIncrement(strs, n);
            case "riptide" -> riptide(strs, n);
            case "air_change" -> airChange(strs, n);
            case "toggle_glide" -> toggleGlide(strs, n);
            case "toggle_flight" -> toggleFlight(strs, n);
            case "sign_change" -> signChange(strs, n);
            case "villager_acquire_trade" -> acquireTrade(n, stacks);
            case "villager_replenish_trade" -> replenishTrade(n, stacks);
            case "locale_change" -> localeChange(strs);
            case "resource_pack_status" -> resourcePackStatus(strs, n);
            case "chunk_load" -> {
                s().world((int) n[0]).fireLoad((int) n[1], (int) n[2], n[3] != 0);
                yield 0;
            }
            case "chunk_unload" -> {
                n[3] = s().world((int) n[0]).fireUnload((int) n[1], (int) n[2], n[3] != 0) ? 1 : 0;
                yield 0;
            }
            case "inventory_drag" -> InventoryEvents.drag(strs, n, stacks, output);
            case "player_sign_open" -> InventoryEvents.signOpen(strs, n);
            case "player_take_lectern_book" -> InventoryEvents.takeLecternBook(strs, n, stacks);
            case "player_edit_book" -> InventoryEvents.editBook(strs, n, stacks, output);
            case "trade_select" -> InventoryEvents.tradeSelect(strs, n);
            case "piston", "block_redstone", "block_physics", "block_drop_items" -> BlockEvents.rich(kind, strs, n, stacks, output);
            case "bell_ring", "furnace_start_smelt", "campfire_start", "block_cook", "brewing_fuel", "brewing_start",
                 "dispense_armor", "crafter_craft", "tnt_prime", "cauldron_level", "sponge_absorb", "fluid_level",
                 "moisture_change", "entity_block_form", "sculk_bloom", "hopper_search", "block_can_build" ->
                    BlockMiscEvents.rich(kind, strs, n, stacks, output);
            case "trial_spawner_spawn", "dispense_loot", "vault_display_item" -> TrialVaultEvents.rich(kind, strs, n, stacks, output);
            case "leaves_decay" -> leavesDecay(n);
            case "structure_grow" -> structureGrow(strs, n);
            case "block_fertilize" -> blockFertilize(strs, n);
            default -> ServerMiscEvents.handles(kind) ? ServerMiscEvents.rich(kind, strs, n, stacks, output)
                    : WorldClientEvents.handles(kind) ? WorldClientEvents.rich(kind, strs, n, stacks, output)
                    : CoreEvents.rich(kind, strs, n, stacks, output);
        };
    }

    /** Any non-player entity of the core, items included. */
    static Entity anyEntity(int id) {
        WorldEntityInfo info = Events.core().worldEntity(id);
        if (info != null) return Entities.wrap(s(), info, 0);
        Dto.EntityInfo item = Events.core().entity(id);
        return item != null && item.kind() == Dto.EntityInfo.KIND_ITEM ? new McsItem(s(), item) : null;
    }

    private static org.bukkit.inventory.EquipmentSlot hand(double h) {
        return h == 0 ? org.bukkit.inventory.EquipmentSlot.HAND : org.bukkit.inventory.EquipmentSlot.OFF_HAND;
    }

    private static int playerShear(String[] strs, double[] n, List<Dto.Stack> stacks) {
        Entity e = anyEntity((int) n[0]);
        if (e == null) return 0;
        org.bukkit.event.player.PlayerShearEntityEvent ev = new org.bukkit.event.player.PlayerShearEntityEvent(
                Events.player(strs[0]), e, Items.fromDto(stacks.get(0)), hand(n[1]));
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int blockShear(double[] n, List<Dto.Stack> stacks) {
        Entity e = anyEntity((int) n[3]);
        if (e == null) return 0;
        org.bukkit.event.block.BlockShearEntityEvent ev = new org.bukkit.event.block.BlockShearEntityEvent(
                new McsBlock(s().world(), (int) n[0], (int) n[1], (int) n[2]), e, Items.fromDto(stacks.get(0)));
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int harvest(String[] strs, double[] n, List<Dto.Stack> stacks, Object[] output) {
        List<ItemStack> items = new ArrayList<>();
        for (Dto.Stack st : stacks) if (st != null) items.add(Items.fromDto(st));
        org.bukkit.event.player.PlayerHarvestBlockEvent ev = new org.bukkit.event.player.PlayerHarvestBlockEvent(
                Events.player(strs[0]), new McsBlock(s().world(), (int) n[0], (int) n[1], (int) n[2]), hand(n[3]), items);
        Events.call(ev);
        List<Dto.Stack> back = new ArrayList<>();
        for (ItemStack st : ev.getItemsHarvested()) if (st != null && !st.getType().isAir()) back.add(Items.toDto(st));
        Codec.Packed packed = Codec.encodeStacks(back);
        output[0] = packed.ints();
        output[1] = packed.strs();
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int portalEnter(double[] n) {
        Entity e = anyEntity((int) n[0]);
        if (e == null) return 0;
        Events.call(new org.bukkit.event.entity.EntityPortalEnterEvent(e, new org.bukkit.Location(s().world(), n[1], n[2], n[3])));
        return 0;
    }

    private static int portal(double[] n) {
        Entity e = anyEntity((int) n[0]);
        if (e == null) return 0;
        org.bukkit.Location from = new org.bukkit.Location(s().world((int) n[7]), n[1], n[2], n[3]);
        org.bukkit.Location to = new org.bukkit.Location(s().world((int) n[8]), n[4], n[5], n[6]);
        org.bukkit.event.entity.EntityPortalEvent ev = new org.bukkit.event.entity.EntityPortalEvent(e, from, to);
        Events.call(ev);
        org.bukkit.Location t = ev.getTo();
        if (t != null) {
            n[4] = t.getX();
            n[5] = t.getY();
            n[6] = t.getZ();
        }
        return ev.isCancelled() || t == null ? Events.CANCELLED : 0;
    }

    private static int portalExit(double[] n) {
        Entity e = anyEntity((int) n[0]);
        if (e == null) return 0;
        org.bukkit.Location at = new org.bukkit.Location(s().world(), n[1], n[2], n[3]);
        org.bukkit.event.entity.EntityPortalExitEvent ev = new org.bukkit.event.entity.EntityPortalExitEvent(e, at, at,
                new Vector(n[4], n[5], n[6]), new Vector(n[7], n[8], n[9]));
        Events.call(ev);
        Vector a = ev.getAfter();
        if (a != null) {
            n[7] = a.getX();
            n[8] = a.getY();
            n[9] = a.getZ();
        }
        return 0;
    }

    private static Entity byUuid(String uuid) {
        if (uuid.isEmpty()) return null;
        java.util.UUID u = java.util.UUID.fromString(uuid);
        org.bukkit.entity.Player p = s().getPlayer(u);
        if (p != null) return p;
        for (WorldEntityInfo info : Events.core().worldEntities()) {
            if (info.uuid().equals(u)) return Entities.wrap(s(), info, 0);
        }
        return null;
    }

    private static int target(String[] strs, double[] n) {
        Entity e = anyEntity((int) n[0]);
        if (e == null) return 0;
        org.bukkit.event.entity.EntityTargetEvent.TargetReason reason;
        try {
            reason = org.bukkit.event.entity.EntityTargetEvent.TargetReason.valueOf(strs[1].toUpperCase(java.util.Locale.ROOT));
        } catch (IllegalArgumentException x) {
            reason = org.bukkit.event.entity.EntityTargetEvent.TargetReason.CUSTOM;
        }
        Entity t = byUuid(strs[0]);
        org.bukkit.event.entity.EntityTargetEvent ev = t instanceof LivingEntity le
                ? new org.bukkit.event.entity.EntityTargetLivingEntityEvent(e, le, reason)
                : new org.bukkit.event.entity.EntityTargetEvent(e, t, reason);
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int mend(String[] strs, double[] n, List<Dto.Stack> stacks) {
        Entity orb = anyEntity((int) n[0]);
        if (!(orb instanceof org.bukkit.entity.ExperienceOrb o)) return 0;
        int slot = (int) n[1];
        org.bukkit.inventory.EquipmentSlot es = switch (slot) {
            case 40 -> org.bukkit.inventory.EquipmentSlot.OFF_HAND;
            case 36 -> org.bukkit.inventory.EquipmentSlot.FEET;
            case 37 -> org.bukkit.inventory.EquipmentSlot.LEGS;
            case 38 -> org.bukkit.inventory.EquipmentSlot.CHEST;
            case 39 -> org.bukkit.inventory.EquipmentSlot.HEAD;
            default -> org.bukkit.inventory.EquipmentSlot.HAND;
        };
        org.bukkit.event.player.PlayerItemMendEvent ev = new org.bukkit.event.player.PlayerItemMendEvent(
                Events.player(strs[0]), Items.fromDto(stacks.get(0)), es, o, (int) n[2]);
        Events.call(ev);
        n[2] = ev.getRepairAmount();
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int furnaceExtract(String[] strs, double[] n) {
        Material m = Material.matchMaterial(strs[1]);
        org.bukkit.event.inventory.FurnaceExtractEvent ev = new org.bukkit.event.inventory.FurnaceExtractEvent(
                Events.player(strs[0]), new McsBlock(s().world(), (int) n[0], (int) n[1], (int) n[2]),
                m == null ? Material.AIR : m, (int) n[3], (int) n[4]);
        Events.call(ev);
        n[4] = ev.getExpToDrop();
        return 0;
    }

    private static int toggleFlight(String[] strs, double[] n) {
        org.bukkit.event.player.PlayerToggleFlightEvent ev = new org.bukkit.event.player.PlayerToggleFlightEvent(Events.player(strs[0]), n[0] != 0);
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    /** {@code [player uuid, side (1 front), line 1..4]; [x, y, z]}. Lines a listener rewrites are not carried back to the core. */
    private static int signChange(String[] strs, double[] n) {
        McsBlock block = new McsBlock(s().world(), (int) n[0], (int) n[1], (int) n[2]);
        org.bukkit.event.block.SignChangeEvent ev = new org.bukkit.event.block.SignChangeEvent(block, Events.player(strs[0]),
                java.util.Arrays.copyOfRange(strs, 2, 6), strs[1].equals("1") ? org.bukkit.block.sign.Side.FRONT : org.bukkit.block.sign.Side.BACK);
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int toggleSwim(String[] strs, double[] n) {
        McsPlayer p = Events.player(strs[0]);
        org.bukkit.event.entity.EntityToggleSwimEvent ev = new org.bukkit.event.entity.EntityToggleSwimEvent(p, n[0] != 0);
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int poseChange(String[] strs, double[] n) {
        Events.call(new org.bukkit.event.entity.EntityPoseChangeEvent(Events.player(strs[0]),
                n[0] == 3 ? org.bukkit.entity.Pose.SWIMMING : org.bukkit.entity.Pose.STANDING));
        return 0;
    }

    private static int statIncrement(String[] strs, double[] n) {
        Statistic stat = StatMap.bukkit(strs[1], strs[2]);
        if (stat == null) return 0;
        McsPlayer player = Events.player(strs[0]);
        int previous = (int) n[0];
        int now = (int) n[1];
        PlayerStatisticIncrementEvent e;
        switch (stat.getType()) {
            case UNTYPED -> e = new PlayerStatisticIncrementEvent(player, stat, previous, now);
            case ENTITY -> {
                NamespacedKey key = NamespacedKey.fromString(strs[2]);
                EntityType type = key == null ? null : Registry.ENTITY_TYPE.get(key);
                if (type == null) return 0;
                e = new PlayerStatisticIncrementEvent(player, stat, previous, now, type);
            }
            default -> {
                Material m = Material.matchMaterial(strs[2]);
                if (m == null) return 0;
                e = new PlayerStatisticIncrementEvent(player, stat, previous, now, m);
            }
        }
        Events.call(e);
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int riptide(String[] strs, double[] n) {
        McsPlayer player = Events.player(strs[0]);
        Material m = Material.matchMaterial(strs[1]);
        ItemStack item = new ItemStack(m == null ? Material.TRIDENT : m);
        double strength = 1.5 + 0.75 * (n[0] - 1);
        Vector velocity = player.getLocation().getDirection().normalize().multiply(strength);
        Events.call(new org.bukkit.event.player.PlayerRiptideEvent(player, item, velocity));
        return 0;
    }

    private static int airChange(String[] strs, double[] n) {
        McsPlayer player = Events.player(strs[0]);
        org.bukkit.event.entity.EntityAirChangeEvent e = new org.bukkit.event.entity.EntityAirChangeEvent(player, (int) n[0]);
        Events.call(e);
        n[0] = e.getAmount();
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int toggleGlide(String[] strs, double[] n) {
        McsPlayer player = Events.player(strs[0]);
        org.bukkit.event.entity.EntityToggleGlideEvent e = new org.bukkit.event.entity.EntityToggleGlideEvent((LivingEntity) player, n[0] != 0);
        Events.call(e);
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    private static AbstractVillager villager(int id) {
        WorldEntityInfo info = Events.core().worldEntity(id);
        Entity e = info == null ? null : Entities.wrap(s(), info, 0);
        return e instanceof AbstractVillager v ? v : null;
    }

    private static MerchantRecipe recipe(List<Dto.Stack> stacks, int uses, int maxUses, boolean rewardExp, int xp, float multiplier, int demand) {
        ItemStack result = stacks.get(0) == null ? new ItemStack(Material.AIR) : Items.fromDto(stacks.get(0));
        MerchantRecipe r = new MerchantRecipe(result, uses, maxUses, rewardExp, xp, multiplier, demand, 0);
        List<ItemStack> ingredients = new ArrayList<>();
        for (int i = 1; i < stacks.size(); i++) if (stacks.get(i) != null) ingredients.add(Items.fromDto(stacks.get(i)));
        r.setIngredients(ingredients);
        return r;
    }

    private static int acquireTrade(double[] n, List<Dto.Stack> stacks) {
        AbstractVillager v = villager((int) n[5]);
        if (v == null) return 0;
        MerchantRecipe r = recipe(stacks, 0, (int) n[0], n[1] != 0, (int) n[2], (float) n[3], (int) n[4]);
        org.bukkit.event.entity.VillagerAcquireTradeEvent e = new org.bukkit.event.entity.VillagerAcquireTradeEvent(v, r);
        Events.call(e);
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int replenishTrade(double[] n, List<Dto.Stack> stacks) {
        AbstractVillager v = villager((int) n[6]);
        if (v == null) return 0;
        MerchantRecipe r = recipe(stacks, (int) n[0], (int) n[1], n[2] != 0, (int) n[3], (float) n[4], (int) n[5]);
        org.bukkit.event.entity.VillagerReplenishTradeEvent e = new org.bukkit.event.entity.VillagerReplenishTradeEvent(v, r);
        e.setBonus((int) n[7]);
        Events.call(e);
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int leavesDecay(double[] n) {
        var ev = new org.bukkit.event.block.LeavesDecayEvent(new McsBlock(s().world(), (int) n[0], (int) n[1], (int) n[2]));
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static org.bukkit.TreeType treeType(String feature) {
        String id = feature.startsWith("minecraft:") ? feature.substring(10) : feature;
        if (id.startsWith("fancy_oak")) return org.bukkit.TreeType.BIG_TREE;
        if (id.startsWith("oak")) return org.bukkit.TreeType.TREE;
        if (id.startsWith("birch")) return org.bukkit.TreeType.BIRCH;
        if (id.equals("mega_spruce") || id.equals("mega_pine")) return org.bukkit.TreeType.MEGA_REDWOOD;
        if (id.startsWith("spruce")) return org.bukkit.TreeType.REDWOOD;
        if (id.equals("mega_jungle_tree")) return org.bukkit.TreeType.JUNGLE;
        if (id.startsWith("jungle")) return org.bukkit.TreeType.SMALL_JUNGLE;
        if (id.startsWith("acacia")) return org.bukkit.TreeType.ACACIA;
        if (id.startsWith("dark_oak")) return org.bukkit.TreeType.DARK_OAK;
        if (id.contains("mangrove")) return org.bukkit.TreeType.MANGROVE;
        if (id.startsWith("cherry")) return org.bukkit.TreeType.CHERRY;
        if (id.startsWith("azalea")) return org.bukkit.TreeType.AZALEA;
        if (id.equals("huge_brown_mushroom")) return org.bukkit.TreeType.BROWN_MUSHROOM;
        if (id.equals("huge_red_mushroom")) return org.bukkit.TreeType.RED_MUSHROOM;
        if (id.startsWith("crimson")) return org.bukkit.TreeType.CRIMSON_FUNGUS;
        if (id.startsWith("warped")) return org.bukkit.TreeType.WARPED_FUNGUS;
        return org.bukkit.TreeType.TREE;
    }

    private static int structureGrow(String[] strs, double[] n) {
        List<org.bukkit.block.BlockState> states = new ArrayList<>();
        for (int at = 4; at + 3 < n.length; at += 4) {
            states.add(new McsBlockState(new McsBlock(s().world(), (int) n[at], (int) n[at + 1], (int) n[at + 2]), (int) n[at + 3]));
        }
        var ev = new org.bukkit.event.world.StructureGrowEvent(
                new org.bukkit.Location(s().world(), n[0], n[1], n[2]), treeType(strs[0]), n[3] != 0, null, states);
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }

    private static int blockFertilize(String[] strs, double[] n) {
        var ev = new org.bukkit.event.block.BlockFertilizeEvent(
                new McsBlock(s().world(), (int) n[0], (int) n[1], (int) n[2]),
                strs.length > 0 ? Events.player(strs[0]) : null, new ArrayList<>());
        Events.call(ev);
        return ev.isCancelled() ? Events.CANCELLED : 0;
    }}
