package dev.composter.bridge;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Proxy;
import java.util.Locale;

import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.block.BlockType;
import org.bukkit.block.data.BlockData;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.ItemType;
import org.bukkit.inventory.meta.ItemMeta;

/**
 * {@link BlockType} and {@link ItemType} objects. {@link Material#isAir()}, {@code isBlock()}, {@code isItem()},
 * {@code getMaxStackSize()} and {@code getMaxDurability()} are answered through these, so they must tell the truth
 * from the core's tables. Solidity, hardness, blast resistance, slipperiness, burnability, gravity and interactability of
 * a block and the food, record, fuel and compost facts of an item come from the core's {@code block_info} and
 * {@code item_info} operations (its block data, fire, falling-block, composter and item tables).
 */
final class McsTypes {
    private McsTypes() {}

    static Object create(Class<?> type, NamespacedKey key) {
        InvocationHandler h = type == BlockType.class
                ? (proxy, m, a) -> block(key, proxy, m, a)
                : (proxy, m, a) -> item(key, proxy, m, a);
        // The API constants downcast the registry value itself during <clinit>.
        // Keep the identity returned by Registry and Material, including typed views.
        Class<?>[] interfaces = type == BlockType.class ? new Class<?>[] {BlockType.Typed.class}
                : type == ItemType.class ? new Class<?>[] {ItemType.Typed.class} : new Class<?>[] {type};
        return Proxy.newProxyInstance(type.getClassLoader(), interfaces, h);
    }

    private static Material material(NamespacedKey key) {
        return Material.valueOf(key.getKey().toUpperCase(Locale.ROOT));
    }

    private static boolean isAirName(String n) {
        return n.equals("air") || n.equals("cave_air") || n.equals("void_air");
    }

    private static String[] info(String op, NamespacedKey key) {
        String[] r = ((McsServer) org.bukkit.Bukkit.getServer()).core().call(op, key.getKey());
        if (r == null) throw new IllegalStateException("The core knows no " + op.substring(0, op.indexOf('_')) + " " + key);
        return r;
    }

    private static Object typed(Object proxy, Object[] args, Class<?> base, Class<?> actual) {
        if (args != null && args.length > 0 && (!(args[0] instanceof Class<?> requested)
                || !base.isAssignableFrom(requested) || actual == null || !requested.isAssignableFrom(actual))) {
            throw new IllegalArgumentException("Incompatible registry type: " + args[0]);
        }
        return proxy;
    }

    private static Class<?> blockDataClass(NamespacedKey key) {
        Class<?> declared = material(key).data;
        return BlockData.class.isAssignableFrom(declared) ? declared : BlockData.class;
    }

    @SuppressWarnings("unchecked")
    private static Object block(NamespacedKey key, Object proxy, java.lang.reflect.Method m, Object[] a) throws Throwable {
        String name = key.getKey();
        switch (m.getName()) {
            case "isAir": return isAirName(name);
            case "getKeyOrNull":
            case "getKeyOrThrow": return key;
            case "asMaterial": return material(key);
            case "hasItemType": return Items.hasName(name);
            case "getItemType":
                return Items.hasName(name) ? org.bukkit.Registry.ITEM.get(key) : null;
            case "typed": return typed(proxy, a, BlockData.class, blockDataClass(key));
            case "createBlockData": {
                if (a != null && a[0] instanceof String props) return parseWith(name, props);
                BlockData data = McsBlockData.ofMaterial(material(key));
                if (a != null && a[0] != null) ((java.util.function.Consumer<BlockData>) a[0]).accept(data);
                return data;
            }
            case "getTranslationKey": return "block.minecraft." + name;
            case "isSolid": return info("block_info", key)[0].equals("1");
            case "isOccluding": return info("block_info", key)[1].equals("1");
            case "getHardness": return Float.parseFloat(info("block_info", key)[2]);
            case "getBlastResistance": return Float.parseFloat(info("block_info", key)[3]);
            case "getSlipperiness": return Float.parseFloat(info("block_info", key)[4]);
            case "isFlammable": return info("block_info", key)[5].equals("1");
            case "isBurnable": return info("block_info", key)[6].equals("1");
            case "hasGravity": return info("block_info", key)[7].equals("1");
            case "isInteractable": return info("block_info", key)[8].equals("1");
            case "isEnabledByFeature": return true; // only the vanilla feature flag is enabled
            case "getBlockDataClass": return blockDataClass(key);
            default: return McsRegistry.StandIn.invoke(BlockType.class, key, proxy, m, a);
        }
    }

    private static BlockData parseWith(String name, String props) {
        if (props == null || props.isEmpty()) return McsBlockData.parse(name);
        return McsBlockData.parse(name + (props.startsWith("[") ? props : "[" + props + "]"));
    }

    private static Class<?> itemMetaClass(NamespacedKey key) {
        var meta = org.bukkit.Bukkit.getItemFactory().getItemMeta(material(key));
        // Damageable and Repairable on the shared base implementation are not
        // the declared metadata type of every ordinary ItemType.
        if (meta == null || meta.getClass() == McsItemMeta.class) return ItemMeta.class;
        for (Class<?> iface : meta.getClass().getInterfaces()) {
            if (ItemMeta.class.isAssignableFrom(iface)) return iface;
        }
        return ItemMeta.class;
    }

    @SuppressWarnings("unchecked")
    private static Object item(NamespacedKey key, Object proxy, java.lang.reflect.Method m, Object[] a) throws Throwable {
        String name = key.getKey();
        int id = Items.idOf(name);
        switch (m.getName()) {
            case "getKeyOrNull":
            case "getKeyOrThrow": return key;
            case "asMaterial": return material(key);
            case "getMaxStackSize": return id < 0 && !isAirName(name) ? 64 : Items.maxStackOf(id);
            case "getMaxDurability": return (short) Items.maxDamageOf(id);
            case "hasBlockType": return BlockIds.kind(name) != null;
            case "getBlockType": return BlockIds.kind(name) != null ? org.bukkit.Registry.BLOCK.get(key) : null;
            case "typed": return typed(proxy, a, ItemMeta.class, itemMetaClass(key));
            case "createItemStack": {
                boolean amount = a != null && a[0] instanceof Integer;
                var stack = new ItemStack(material(key), amount ? (int) a[0] : 1);
                int config = amount ? 1 : 0;
                if (a != null && a.length > config && a[config] != null) {
                    var meta = stack.getItemMeta();
                    if (meta == null) throw new IllegalArgumentException("This item has no metadata");
                    ((java.util.function.Consumer<ItemMeta>) a[config]).accept(meta);
                    if (!stack.setItemMeta(meta)) throw new IllegalArgumentException("Invalid item metadata");
                }
                return stack;
            }
            case "getTranslationKey": return (BlockIds.kind(name) != null ? "block.minecraft." : "item.minecraft.") + name;
            case "isEdible": return info("item_info", key)[0].equals("1");
            case "isRecord": return info("item_info", key)[1].equals("1");
            case "isFuel": return info("item_info", key)[2].equals("1");
            case "isCompostable": return Integer.parseInt(info("item_info", key)[3]) > 0;
            case "getCompostChance": return Integer.parseInt(info("item_info", key)[3]) / 100f;
            case "getCraftingRemainingItem": {
                String rest = info("item_info", key)[4];
                return rest.isEmpty() ? null : org.bukkit.Registry.ITEM.get(NamespacedKey.fromString(rest));
            }
            case "getItemMetaClass": return itemMetaClass(key);
            case "getDefaultAttributeModifiers": {
                org.bukkit.inventory.EquipmentSlot slot = (org.bukkit.inventory.EquipmentSlot) a[0];
                return org.bukkit.Bukkit.getUnsafe().getDefaultAttributeModifiers(material(key), slot);
            }
            case "getCreativeCategory": return org.bukkit.Bukkit.getUnsafe().getCreativeCategory(material(key));
            case "isEnabledByFeature": return true;
            default: return McsRegistry.StandIn.invoke(ItemType.class, key, proxy, m, a);
        }
    }
}
