package dev.composter.bridge;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

import org.bukkit.Material;
import org.bukkit.block.BlockFace;
import org.bukkit.block.BlockState;
import org.bukkit.entity.Entity;
import org.bukkit.entity.LivingEntity;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.BrewerInventory;
import org.bukkit.inventory.ItemStack;
import org.bukkit.util.Vector;

import dev.composter.bridge.Dto.WorldEntityInfo;

/**
 * Core events about world mechanics (block changes, fire, hoppers, dispensers, furnaces, brewing stands, projectiles,
 * item wear, breeding, taming, crafting preview), reached through {@code Bridge.onRich}. Layouts ({@code strs};
 * {@code nums}, in/out; {@code stack(s)}):
 * <pre>
 * block_change         []; [kind (0 form, 1 spread, 2 fade), x, y, z, new state, has source, sx, sy, sz]
 * entity_change_block  []; [entity id, x, y, z, new state]
 * entity_combust       [player uuid or ""]; [entity id, ticks (in/out), combuster id or -1]
 * move_item            []; [source xyz, destination xyz, initiator xyz]; stack: the item (in/out)
 * pickup_item          []; [hopper xyz, item entity id]
 * dispense             []; [x, y, z, facing]; stack: the item (in/out)
 * furnace_burn         []; [x, y, z, fuel item, fuel count, burn ticks (in/out)]
 * furnace_smelt        []; [x, y, z, source item, source count]; stack: the result (in/out)
 * brew                 []; [x, y, z, ingredient item, count, fuel level]; stacks: the three results (in/out)
 * projectile_launch    [shooter player uuid or ""]; [entity id, shooter entity id or -1]
 * projectile_hit       [hit player uuid or ""]; [entity id, hit entity id or -1, has block, x, y, z, face]
 * item_damage          [player uuid]; [damage (in/out)]; stack: the item
 * item_break           [player uuid]; stack: the item
 * breed                [breeder uuid or ""]; [mother id, father id, experience (in/out), child id]
 * tame                 [owner uuid]; [entity id]
 * prepare_craft        [player uuid]; stacks: the result, then the grid (result out)
 * </pre>
 */
final class GameplayEvents {
    private GameplayEvents() {}

    private static final int CANCELLED = Events.CANCELLED;
    private static final BlockFace[] FACES = {BlockFace.DOWN, BlockFace.UP, BlockFace.NORTH, BlockFace.SOUTH, BlockFace.WEST, BlockFace.EAST};

    private static McsServer s() {
        return Events.s();
    }

    private static McsBlock block(double[] n, int at) {
        return new McsBlock(s().world(), (int) n[at], (int) n[at + 1], (int) n[at + 2]);
    }

    private static Entity entity(int id) {
        WorldEntityInfo info = Events.core().worldEntity(id);
        return info == null ? null : Entities.wrap(s(), info, 0);
    }

    private static Entity playerWithEntityId(int id) {
        for (org.bukkit.entity.Player p : s().getOnlinePlayers()) {
            if (p.getEntityId() == id) return p;
        }
        return null;
    }

    /** The player when {@code uuid} is set, else the entity {@code id} (a player or another entity). */
    private static Entity entityOrPlayer(String uuid, int id) {
        if (!uuid.isEmpty()) return Events.player(uuid);
        Entity e = entity(id);
        return e != null ? e : playerWithEntityId(id);
    }

    private static void out(Object[] output, Dto.Stack stack) {
        Codec.Packed packed = Codec.encodeStack(stack);
        output[0] = packed.ints();
        output[1] = packed.strs();
    }

    private static InventoryType typeOf(Material m) {
        return switch (m) {
            case HOPPER -> InventoryType.HOPPER;
            case DROPPER -> InventoryType.DROPPER;
            case DISPENSER -> InventoryType.DISPENSER;
            case FURNACE -> InventoryType.FURNACE;
            case BLAST_FURNACE -> InventoryType.BLAST_FURNACE;
            case SMOKER -> InventoryType.SMOKER;
            case BREWING_STAND -> InventoryType.BREWING;
            case CRAFTER -> InventoryType.CRAFTER;
            case BARREL -> InventoryType.BARREL;
            default -> m.name().endsWith("SHULKER_BOX") ? InventoryType.SHULKER_BOX : InventoryType.CHEST;
        };
    }

    /** The inventory of the container block (its type follows the block; the holder is not reported). */
    static McsInventory inventoryAt(McsBlock block) {
        try {
            return s().blockInventory(block, null).type(typeOf(block.getType()));
        } catch (IllegalStateException e) {
            return null;
        }
    }

    static int rich(String kind, String[] strs, double[] n, int[] ints, String[] stackStrs, Object[] output) {
        return switch (kind) {
            case "block_change" -> blockChange(n);
            case "entity_change_block" -> entityChangeBlock(n);
            case "entity_combust" -> combust(strs, n);
            case "move_item" -> moveItem(n, Codec.decodeStack(ints, stackStrs), output);
            case "pickup_item" -> pickupItem(n);
            case "dispense" -> dispense(n, Codec.decodeStack(ints, stackStrs), output);
            case "furnace_burn" -> furnaceBurn(n);
            case "furnace_smelt" -> furnaceSmelt(n, Codec.decodeStack(ints, stackStrs), output);
            case "brew" -> brew(n, Codec.decodeStacks(ints, stackStrs), output);
            case "projectile_launch" -> projectileLaunch(strs, n);
            case "projectile_hit" -> projectileHit(strs, n);
            case "item_damage" -> itemDamage(strs, n, Codec.decodeStack(ints, stackStrs));
            case "item_break" -> {
                Dto.Stack item = Codec.decodeStack(ints, stackStrs);
                Events.call(new org.bukkit.event.player.PlayerItemBreakEvent(Events.player(strs[0]), Items.fromDto(item)));
                yield 0;
            }
            case "breed" -> breed(strs, n);
            case "tame" -> tame(strs, n);
            case "prepare_craft" -> prepareCraft(strs, Codec.decodeStacks(ints, stackStrs), output);
            default -> MoreEvents.rich(kind, strs, n, Codec.decodeStacks(ints, stackStrs), output);
        };
    }

    private static int blockChange(double[] n) {
        McsBlock block = block(n, 1);
        BlockState state = new McsBlockState(block, (int) n[4]);
        if ((int) n[0] == 2) {
            org.bukkit.event.block.BlockFadeEvent fade = new org.bukkit.event.block.BlockFadeEvent(block, state);
            Events.call(fade);
            return fade.isCancelled() ? CANCELLED : 0;
        }
        org.bukkit.event.block.BlockFormEvent event = (int) n[0] == 0
                ? new org.bukkit.event.block.BlockFormEvent(block, state)
                : new org.bukkit.event.block.BlockSpreadEvent(block, n[5] != 0 ? block(n, 6) : block, state);
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int entityChangeBlock(double[] n) {
        Entity entity = entity((int) n[0]);
        if (entity == null) return 0;
        org.bukkit.event.entity.EntityChangeBlockEvent event = new org.bukkit.event.entity.EntityChangeBlockEvent(entity,
                block(n, 1), McsBlockData.ofState((int) n[4]));
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int combust(String[] strs, double[] n) {
        Entity entity = entityOrPlayer(strs[0], (int) n[0]);
        if (entity == null) return 0;
        float seconds = (float) n[1] / 20.0f;
        Entity by = n[2] >= 0 ? entityOrPlayer("", (int) n[2]) : null;
        org.bukkit.event.entity.EntityCombustEvent event = by != null
                ? new org.bukkit.event.entity.EntityCombustByEntityEvent(by, entity, seconds)
                : new org.bukkit.event.entity.EntityCombustEvent(entity, seconds);
        Events.call(event);
        n[1] = Math.round(event.getDuration() * 20.0f);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int moveItem(double[] n, Dto.Stack item, Object[] output) {
        McsInventory source = n.length > 9 && n[9] >= 0 ? vehicleInventory((int) n[9]) : inventoryAt(block(n, 0));
        McsInventory destination = n.length > 10 && n[10] >= 0 ? vehicleInventory((int) n[10]) : inventoryAt(block(n, 3));
        if (source == null || destination == null) return 0;
        boolean sourceInitiated = n[0] == n[6] && n[1] == n[7] && n[2] == n[8];
        org.bukkit.event.inventory.InventoryMoveItemEvent event = new org.bukkit.event.inventory.InventoryMoveItemEvent(source,
                Items.fromDto(item), destination, sourceInitiated);
        Events.call(event);
        out(output, Items.toDto(event.getItem()));
        return event.isCancelled() ? CANCELLED : 0;
    }

    /** The inventory of a chest boat or container minecart (the holder is the entity). */
    private static McsInventory vehicleInventory(int id) {
        Entity vehicle = MoreEvents.anyEntity(id);
        if (!(vehicle instanceof org.bukkit.inventory.InventoryHolder)) return null;
        try {
            return s().vehicleInventory(vehicle, vehicle.getType().getKey().toString());
        } catch (IllegalStateException e) {
            return null;
        }
    }

    private static int pickupItem(double[] n) {
        McsInventory hopper = n.length > 4 && n[4] >= 0 ? vehicleInventory((int) n[4]) : inventoryAt(block(n, 0));
        Dto.EntityInfo info = Events.core().entity((int) n[3]);
        if (hopper == null || info == null) return 0;
        org.bukkit.event.inventory.InventoryPickupItemEvent event = new org.bukkit.event.inventory.InventoryPickupItemEvent(hopper,
                new McsItem(s(), info));
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int dispense(double[] n, Dto.Stack item, Object[] output) {
        McsBlock block = block(n, 0);
        BlockFace face = FACES[(int) n[3]];
        // CraftBukkit passes the facing vector with the upward bias of the dispenser's behaviours.
        Vector velocity = new Vector(face.getModX(), face.getModY() + 0.1, face.getModZ());
        org.bukkit.event.block.BlockDispenseEvent event = new org.bukkit.event.block.BlockDispenseEvent(block, Items.fromDto(item), velocity);
        Events.call(event);
        out(output, Items.toDto(event.getItem()));
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int furnaceBurn(double[] n) {
        org.bukkit.event.inventory.FurnaceBurnEvent event = new org.bukkit.event.inventory.FurnaceBurnEvent(block(n, 0),
                Items.fromDto(Dto.Stack.of((int) n[3], (int) n[4])), (int) n[5]);
        Events.call(event);
        n[5] = event.getBurnTime();
        return event.isCancelled() || !event.isBurning() ? CANCELLED : 0;
    }

    private static int furnaceSmelt(double[] n, Dto.Stack result, Object[] output) {
        org.bukkit.event.inventory.FurnaceSmeltEvent event = new org.bukkit.event.inventory.FurnaceSmeltEvent(block(n, 0),
                Items.fromDto(Dto.Stack.of((int) n[3], (int) n[4])), Items.fromDto(result));
        Events.call(event);
        out(output, Items.toDto(event.getResult()));
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int brew(double[] n, List<Dto.Stack> results, Object[] output) {
        McsBlock block = block(n, 0);
        McsInventory inv = inventoryAt(block);
        if (inv == null) return 0;
        List<ItemStack> list = new ArrayList<>();
        for (Dto.Stack r : results) list.add(r == null ? null : Items.fromDto(r));
        org.bukkit.event.inventory.BrewEvent event = new org.bukkit.event.inventory.BrewEvent(block, brewer(inv), list, (int) n[5]);
        Events.call(event);
        List<Dto.Stack> back = new ArrayList<>();
        List<ItemStack> now = event.getResults();
        for (int i = 0; i < 3; i++) back.add(i < now.size() && now.get(i) != null ? Items.toDto(now.get(i)) : null);
        Codec.Packed packed = Codec.encodeStacks(back);
        output[0] = packed.ints();
        output[1] = packed.strs();
        return event.isCancelled() ? CANCELLED : 0;
    }

    /** The brewing stand inventory: the generic one plus the ingredient (slot 3) and fuel (slot 4) accessors. */
    private static BrewerInventory brewer(McsInventory inv) {
        return (BrewerInventory) Proxy.newProxyInstance(GameplayEvents.class.getClassLoader(), new Class<?>[] {BrewerInventory.class},
                (proxy, m, a) -> {
                    switch (m.getName()) {
                        case "getIngredient" -> {
                            return inv.getItem(3);
                        }
                        case "getFuel" -> {
                            return inv.getItem(4);
                        }
                        case "setIngredient" -> {
                            inv.setItem(3, (ItemStack) a[0]);
                            return null;
                        }
                        case "setFuel" -> {
                            inv.setItem(4, (ItemStack) a[0]);
                            return null;
                        }
                        case "equals" -> {
                            return proxy == a[0];
                        }
                        case "hashCode" -> {
                            return System.identityHashCode(proxy);
                        }
                        default -> { }
                    }
                    try {
                        Method t = inv.getClass().getMethod(m.getName(), m.getParameterTypes());
                        return t.invoke(inv, a);
                    } catch (NoSuchMethodException e) {
                        return Unhandled.call(proxy, m, a);
                    } catch (InvocationTargetException e) {
                        throw e.getCause();
                    }
                });
    }

    private static int projectileLaunch(String[] strs, double[] n) {
        Entity projectile = entity((int) n[0]);
        if (projectile == null) return 0;
        if (projectile instanceof org.bukkit.entity.Projectile p && (n[1] >= 0 || !strs[0].isEmpty())) {
            Entity shooter = entityOrPlayer(strs[0], (int) n[1]);
            if (shooter instanceof org.bukkit.projectiles.ProjectileSource source) {
                try {
                    p.setShooter(source);
                } catch (UnsupportedOperationException ignored) {
                    // the entity type does not track a shooter
                }
            }
        }
        org.bukkit.event.entity.ProjectileLaunchEvent event = new org.bukkit.event.entity.ProjectileLaunchEvent(projectile);
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int projectileHit(String[] strs, double[] n) {
        if (!(entity((int) n[0]) instanceof org.bukkit.entity.Projectile projectile)) return 0;
        Entity hitEntity = n[1] >= 0 || !strs[0].isEmpty() ? entityOrPlayer(strs[0], (int) n[1]) : null;
        org.bukkit.block.Block hitBlock = n[2] != 0 ? block(n, 3) : null;
        BlockFace face = n[2] != 0 ? FACES[(int) n[6]] : null;
        org.bukkit.event.entity.ProjectileHitEvent event = new org.bukkit.event.entity.ProjectileHitEvent(projectile, hitEntity, hitBlock, face);
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int itemDamage(String[] strs, double[] n, Dto.Stack item) {
        org.bukkit.event.player.PlayerItemDamageEvent event = new org.bukkit.event.player.PlayerItemDamageEvent(Events.player(strs[0]),
                Items.fromDto(item), (int) n[0]);
        Events.call(event);
        n[0] = event.getDamage();
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int breed(String[] strs, double[] n) {
        Entity child = entity((int) n[3]);
        Entity mother = entity((int) n[0]);
        Entity father = entity((int) n[1]);
        if (!(child instanceof LivingEntity c) || !(mother instanceof LivingEntity m) || !(father instanceof LivingEntity f)) return 0;
        LivingEntity breeder = strs[0].isEmpty() ? null : Events.player(strs[0]);
        org.bukkit.event.entity.EntityBreedEvent event = new org.bukkit.event.entity.EntityBreedEvent(c, m, f, breeder, null, (int) n[2]);
        Events.call(event);
        n[2] = event.getExperience();
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int tame(String[] strs, double[] n) {
        if (!(entity((int) n[0]) instanceof LivingEntity animal)) return 0;
        org.bukkit.event.entity.EntityTameEvent event = new org.bukkit.event.entity.EntityTameEvent(animal, Events.player(strs[0]));
        Events.call(event);
        return event.isCancelled() ? CANCELLED : 0;
    }

    private static int prepareCraft(String[] strs, List<Dto.Stack> stacks, Object[] output) {
        McsPlayer player = Events.player(strs[0]);
        ItemStack result = stacks.get(0) == null ? null : Items.fromDto(stacks.get(0));
        ItemStack[] grid = new ItemStack[stacks.size() - 1];
        for (int i = 0; i < grid.length; i++) grid[i] = stacks.get(i + 1) == null ? null : Items.fromDto(stacks.get(i + 1));
        PrepareCraftInventory inventory = new PrepareCraftInventory(result, grid, player);
        Events.call(new org.bukkit.event.inventory.PrepareItemCraftEvent(inventory, player.getOpenInventory(), false));
        ItemStack after = inventory.getResult();
        Codec.Packed packed = Codec.encodeStacks(Collections.singletonList(after == null ? null : Items.toDto(after)));
        output[0] = packed.ints();
        output[1] = packed.strs();
        return 0;
    }
}
