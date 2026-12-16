package dev.composter.bridge;

import java.util.Locale;

import org.bukkit.Location;
import org.bukkit.entity.Entity;
import org.bukkit.inventory.InventoryHolder;

/**
 * The inventory of a chest boat, chest raft or a chest or hopper minecart. Its location follows the vehicle (the
 * core keeps the slots in a window container that lives and dies with the entity).
 */
final class McsVehicleInventory extends McsInventory {
    private InventoryHolder owner;

    McsVehicleInventory(McsServer server, long id, InventoryHolder holder, int size, String title) {
        super(server, id, holder, size, title, null);
        this.owner = holder;
    }

    @Override
    void holder(InventoryHolder h) {
        super.holder(h);
        this.owner = h;
    }

    @Override
    public Location getLocation() {
        return owner instanceof Entity e ? e.getLocation() : null;
    }

    /** The container name of the entity (its display name, {@code Entity.getDisplayName}). */
    static String title(String typeKey) {
        String n = typeKey.substring(typeKey.indexOf(':') + 1);
        switch (n) {
            case "chest_minecart": return "Minecart with Chest";
            case "hopper_minecart": return "Minecart with Hopper";
            default: break;
        }
        String wood = n.endsWith("_chest_raft") ? n.substring(0, n.length() - "_chest_raft".length())
                : n.endsWith("_chest_boat") ? n.substring(0, n.length() - "_chest_boat".length()) : n;
        StringBuilder words = new StringBuilder();
        for (String w : wood.split("_")) {
            if (words.length() > 0) words.append(' ');
            words.append(w.substring(0, 1).toUpperCase(Locale.ROOT)).append(w.substring(1));
        }
        return words + (n.endsWith("raft") ? " Raft with Chest" : " Boat with Chest");
    }
}
