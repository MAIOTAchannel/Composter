package dev.composter.bridge;

import java.lang.reflect.Method;
import java.lang.reflect.Proxy;

import org.bukkit.Bukkit;
import org.bukkit.NamespacedKey;
import org.bukkit.entity.HumanEntity;
import org.bukkit.inventory.InventoryView;
import org.bukkit.inventory.MenuType;
import org.bukkit.inventory.view.builder.InventoryViewBuilder;

/**
 * The methods of a {@link MenuType} value: the view class of the menu, its typed form and the views it creates. The
 * core only has window-only containers of 1 to 6 rows ({@code generic_9x1} ... {@code generic_9x6}) and the player's
 * crafting windows, so those menus create views; creating the view of any other menu is refused with an
 * {@link IllegalStateException} that names the menu.
 */
final class McsMenus {
    private McsMenus() {}

    private static final Object NONE = new Object();

    static Object handle(NamespacedKey key, Object proxy, Method m, Object[] a) {
        String name = key.getKey();
        switch (m.getName()) {
            case "typed" -> {
                if (a != null && a.length == 1) {
                    Class<?> view = (Class<?>) a[0];
                    if (view == null) throw new NullPointerException("viewClass");
                    if (!view.isAssignableFrom(viewClass(name))) {
                        throw new IllegalArgumentException("Cannot type " + key + " as " + view.getName() + " (it is a " + viewClass(name).getName() + ")");
                    }
                }
                return proxy;
            }
            case "getInventoryViewClass" -> { return viewClass(name); }
            case "create" -> { return create(name, (HumanEntity) a[0], (String) a[1]); }
            case "builder" -> {
                return Proxy.newProxyInstance(McsMenus.class.getClassLoader(), new Class<?>[] {InventoryViewBuilder.class},
                        new Builder(name, null)::invoke);
            }
            default -> { return NONE; }
        }
    }

    /** True when {@code handle} gave no answer for the method. */
    static boolean none(Object o) {
        return o == NONE;
    }

    private static Class<? extends InventoryView> viewClass(String name) {
        return switch (name) {
            case "anvil" -> org.bukkit.inventory.view.AnvilView.class;
            case "beacon" -> org.bukkit.inventory.view.BeaconView.class;
            case "brewing_stand" -> org.bukkit.inventory.view.BrewingStandView.class;
            case "crafter" -> org.bukkit.inventory.view.CrafterView.class;
            case "lectern" -> org.bukkit.inventory.view.LecternView.class;
            case "enchantment" -> org.bukkit.inventory.view.EnchantmentView.class;
            case "furnace", "blast_furnace", "smoker" -> org.bukkit.inventory.view.FurnaceView.class;
            case "loom" -> org.bukkit.inventory.view.LoomView.class;
            case "merchant" -> org.bukkit.inventory.view.MerchantView.class;
            case "stonecutter" -> org.bukkit.inventory.view.StonecutterView.class;
            default -> InventoryView.class;
        };
    }

    private static InventoryView create(String name, HumanEntity human, String title) {
        if (!(human instanceof McsPlayer player)) throw new IllegalArgumentException("Only players have menus: " + human);
        McsServer server = (McsServer) Bukkit.getServer();
        if (name.matches("generic_9x[1-6]")) {
            int rows = name.charAt(name.length() - 1) - '0';
            McsInventory container = (McsInventory) server.createInventory(null, rows * 9, title == null ? "Chest" : title);
            return new McsInventoryView(server, player, McsInventoryView.Kind.GENERIC, container);
        }
        if (name.equals("crafting")) return new McsInventoryView(server, player, McsInventoryView.Kind.TABLE, null);
        throw new IllegalStateException("The core cannot create the view of the menu " + name + " (it only has chest-like windows and the crafting table)");
    }

    /** {@code MenuType.Typed#builder}: a title and the human a view is built for. */
    private static final class Builder {
        private final String menu;
        private String title;

        Builder(String menu, String title) {
            this.menu = menu;
            this.title = title;
        }

        Object invoke(Object proxy, Method m, Object[] a) {
            return switch (m.getName()) {
                case "title" -> {
                    title = (String) a[0];
                    yield proxy;
                }
                case "copy" -> Proxy.newProxyInstance(McsMenus.class.getClassLoader(), new Class<?>[] {InventoryViewBuilder.class},
                        new Builder(menu, title)::invoke);
                case "build" -> create(menu, (HumanEntity) a[0], title);
                case "hashCode" -> System.identityHashCode(proxy);
                case "equals" -> proxy == a[0];
                case "toString" -> "MenuBuilder{" + menu + "}";
                default -> throw new IllegalStateException(m.getName() + " does not exist on a menu builder");
            };
        }
    }
}
