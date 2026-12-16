package dev.composter.bridge;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.Locale;
import java.util.List;
import java.util.Map;
import java.util.LinkedHashMap;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.InventoryHolder;

import org.bukkit.Material;
import org.bukkit.block.Barrel;
import org.bukkit.block.BlockState;
import org.bukkit.block.Chest;
import org.bukkit.inventory.Inventory;

/**
 * Block states (including the {@code Lootable} loot table and seed and the {@code Lidded} lid) of the chest-like blocks the core gives a container ({@code Chest}, {@code Barrel}, {@code Container}),
 * built as a proxy over {@link McsBlockState} (the {@code BlockState} part) and {@link Impl} (the container part).
 * A method neither of them has is the interface's default method or an {@link AbstractMethodError} (see {@link Unhandled}). Placed states have both a live inventory and a detached snapshot.
 */
final class ContainerStates {
    private ContainerStates() {}

    static boolean isContainer(Material m) {
        String n = m.name().toLowerCase(Locale.ROOT);
        return n.equals("chest") || n.equals("trapped_chest") || n.equals("barrel") || n.endsWith("copper_chest");
    }

    static BlockState wrap(McsServer server, McsBlock block, McsBlockState base) {
        var data = ((McsWorld) block.getWorld()).inDimension(() ->
                server.core().callStacks("container_copy", List.of(), Integer.toString(block.getX()),
                        Integer.toString(block.getY()), Integer.toString(block.getZ())));
        if (data == null) throw new IllegalStateException("Cannot capture container");
        return capture(new Impl(server, block), base, data.stacks(), data.lines().length == 0 ? null : data.lines()[0],
                data.lines().length < 2 ? Map.of() : Nbt.read(Nbt.fromHex(data.lines()[1])));
    }

    static BlockState snapshot(McsServer server, BlockState base, List<Dto.Stack> slots, String name, Map<String, Object> tags) {
        return capture(new Impl(server, null), base, slots, name, tags);
    }

    private static BlockState capture(Impl impl, BlockState base, List<Dto.Stack> slots, String name, Map<String, Object> tags) {
        BlockState proxy = wrap(impl, base);
        impl.loadLoot();
        impl.setCustomName(name);
        impl.lock = Nbt.copy(tags.get("lock"));
        if (tags.get("PublicBukkitValues") instanceof Map<?, ?> values) {
            values.forEach((key, value) -> impl.values.put((String) key, Nbt.copy(value)));
        }
        impl.local = McsInventory.detached(impl.server, (InventoryHolder) proxy,
                McsShulkerMeta.supports(base.getType()) ? InventoryType.SHULKER_BOX
                        : base.getType() == Material.BARREL ? InventoryType.BARREL : InventoryType.CHEST, slots);
        return proxy;
    }

    private static BlockState wrap(Impl impl, BlockState base) {
        Class<?> type = McsShulkerMeta.supports(base.getType()) ? org.bukkit.block.ShulkerBox.class
                : base.getType() == Material.BARREL ? Barrel.class : Chest.class;
        BlockState proxy = (BlockState) Proxy.newProxyInstance(ContainerStates.class.getClassLoader(), new Class<?>[] {type}, (p, m, a) -> {
            switch (m.getName()) {
                case "copy" -> {
                    BlockState copy = a == null ? base.copy() : base.copy((org.bukkit.Location) a[0]);
                    if (!isContainer(copy.getType()) && !McsShulkerMeta.supports(copy.getType())) return copy;
                    return snapshot(impl.server, copy, impl.local.snapshotSlots(), impl.name, impl.metadata());
                }
                case "update" -> {
                    boolean force = a != null && (boolean) a[0];
                    boolean physics = a == null || a.length == 1 || (boolean) a[1];
                    if (!base.update(force, physics)) return false;
                    McsBlock block = impl.block;
                    if (block == null || !isContainer(base.getType())) return true;
                    return ((McsWorld) block.getWorld()).inDimension(() -> {
                        boolean saved = impl.server.core().callStacks("container_update", impl.local.snapshotSlots(),
                                Integer.toString(block.getX()), Integer.toString(block.getY()),
                                Integer.toString(block.getZ()), impl.name == null ? "" : impl.name,
                                Nbt.toHex(Nbt.write(impl.metadata()))) != null;
                        // the update empties the unrolled loot table of a container that holds items: set it after
                        if (saved && impl.lootDirty) {
                            impl.lootDirty = false;
                            return impl.server.core().call("set_container_loot", Integer.toString(block.getX()),
                                    Integer.toString(block.getY()), Integer.toString(block.getZ()), impl.lootKey,
                                    Long.toString(impl.lootSeed)) != null;
                        }
                        return saved;
                    });
                }
                case "getColor" -> {
                    var material = base.getType();
                    if (!McsShulkerMeta.supports(material)) throw new IllegalStateException("Not a shulker box");
                    return material == Material.SHULKER_BOX ? null
                            : org.bukkit.DyeColor.valueOf(material.name().replace("_SHULKER_BOX", ""));
                }
                case "equals" -> {
                    return p == a[0];
                }
                case "hashCode" -> {
                    return System.identityHashCode(p);
                }
                case "toString" -> {
                    return "McsContainerState{" + base + "}";
                }
                default -> { }
            }
            for (Object target : new Object[] {impl, base}) {
                try {
                    Method t = target.getClass().getMethod(m.getName(), m.getParameterTypes());
                    return t.invoke(target, a);
                } catch (NoSuchMethodException e) {
                    // try the next delegate
                } catch (InvocationTargetException e) {
                    throw e.getCause();
                }
            }
            return Unhandled.call(p, m, a);
        });
        impl.holder = proxy;
        return proxy;
    }

    /** The container part (public methods are looked up by name by the proxy). */
    public static final class Impl {
        private final McsServer server;
        private final McsBlock block;
        BlockState holder;
        private McsInventory local;
        private String name;
        private Object lock;
        private final Map<String, Object> values = new LinkedHashMap<>();
        private final McsPdc pdc = new McsPdc(values);
        /** The loot table (and its seed) the container still has to roll, as of the snapshot. */
        private String lootKey = "";
        private long lootSeed;
        private boolean lootDirty;

        void loadLoot() {
            if (block == null) return;
            String[] r = ((McsWorld) block.getWorld()).inDimension(() -> server.core().call("container_loot",
                    Integer.toString(block.getX()), Integer.toString(block.getY()), Integer.toString(block.getZ())));
            if (r != null && r.length == 2) {
                lootKey = r[0];
                lootSeed = Long.parseLong(r[1]);
            }
        }

        public org.bukkit.loot.LootTable getLootTable() {
            return lootKey.isEmpty() ? null : server.getLootTable(org.bukkit.NamespacedKey.fromString(lootKey));
        }

        public void setLootTable(org.bukkit.loot.LootTable table) {
            lootKey = table == null ? "" : table.getKey().toString();
            lootDirty = true;
        }

        public long getSeed() {
            return lootSeed;
        }

        public void setSeed(long seed) {
            lootSeed = seed;
            lootDirty = true;
        }

        public void open() {
            lid(true);
        }

        public void close() {
            lid(false);
        }

        private void lid(boolean open) {
            if (block == null) throw new IllegalStateException("A snapshot that is not placed has no lid");
            ((McsWorld) block.getWorld()).inDimension(() -> server.core().call("container_lid", Integer.toString(block.getX()),
                    Integer.toString(block.getY()), Integer.toString(block.getZ()), open ? "1" : "0"));
        }

        private Map<String, Object> metadata() {
            Map<String, Object> data = new LinkedHashMap<>();
            if (lock != null) data.put("lock", lock);
            if (!values.isEmpty()) data.put("PublicBukkitValues", values);
            return data;
        }

        public org.bukkit.persistence.PersistentDataContainer getPersistentDataContainer() {
            return pdc;
        }

        Impl(McsServer server, McsBlock block) {
            this.server = server;
            this.block = block;
        }

        public Inventory getInventory() {
            if (block == null) return local;
            if (holder instanceof Chest) {
                return ((McsWorld) block.getWorld()).inDimension(() -> server.chestInventory(block, (Chest) holder));
            }
            return getBlockInventory();
        }

        public Inventory getBlockInventory() {
            if (block == null) return local;
            return ((McsWorld) block.getWorld()).inDimension(() -> server.blockInventory(block, (InventoryHolder) holder));
        }

        public Inventory getSnapshotInventory() {
            return local;
        }

        public boolean isLocked() {
            return lock != null && (!(lock instanceof Map<?, ?> map) || !map.isEmpty());
        }

        public String getLock() {
            if (lock instanceof String name) return name;
            if (lock instanceof Map<?, ?> predicate && predicate.get("components") instanceof Map<?, ?> components
                    && components.get("minecraft:custom_name") instanceof String key) return key;
            return "";
        }

        public void setLock(String key) {
            lock = key == null || key.isEmpty() ? null : Map.of("components", Map.of("minecraft:custom_name", key));
        }

        public void setLockItem(org.bukkit.inventory.ItemStack key) {
            if (key == null) {
                lock = null;
                return;
            }
            Dto.Stack stack = Items.toDto(key);
            if (stack == null) throw new IllegalArgumentException("Empty key item");
            var result = server.core().callStacks("container_key", List.of(stack));
            if (result == null) throw new IllegalArgumentException("Cannot encode key item");
            lock = Nbt.read(Nbt.fromHex(result.lines()[0]));
        }

        public void setCustomName(String value) {
            name = value == null || value.isEmpty() ? null : value;
        }

        public String getCustomName() {
            return name;
        }
    }
}
