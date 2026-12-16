package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

import org.bukkit.Location;
import org.bukkit.entity.Allay;
import org.bukkit.entity.Entity;
import org.bukkit.entity.HumanEntity;
import org.bukkit.inventory.InventoryHolder;
import org.bukkit.inventory.ItemStack;

import dev.composter.bridge.Dto.Stack;

/** InventoryCarrier's collection slots. Not the allay filter hand or the NPC's trade window. */
final class CarrierInventory extends McsInventory {
    private final Entity carrier;

    CarrierInventory(Entity carrier) {
        super(Bridge.server(), -1, (InventoryHolder) carrier, carrier instanceof Allay ? 1 : 8, carrier.getName(), null);
        this.carrier = carrier;
        if (carrier.getEntityId() < 0) throw new IllegalStateException("Detached carrier");
    }

    private List<Stack> access(String operation, List<Stack> stacks) {
        return ((McsWorld) carrier.getWorld()).inDimension(() -> {
            var answer = server.core().callStacks("carrier_inventory", stacks,
                    Integer.toString(carrier.getEntityId()), carrier.getUniqueId().toString(), operation);
            if (answer == null) throw new IllegalStateException("The carrier is no longer available");
            return answer.stacks();
        });
    }

    @Override
    List<Stack> items() {
        List<Stack> items = access("read", List.of());
        if (items.size() != getSize()) throw new IllegalStateException("Incorrect inventory carrier type");
        return items;
    }

    private Stack checked(ItemStack item) {
        if (item == null || item.getType().isAir() || item.getAmount() == 0) return null;
        Stack value = Items.toDto(item);
        if (value == null || value.count() > Items.maxStackOf(value.item())) {
            throw new IllegalArgumentException("Invalid carried item or count");
        }
        return value;
    }

    @Override
    public void set(int index, ItemStack item) {
        java.util.Objects.checkIndex(index, getSize());
        access(Integer.toString(index), Collections.singletonList(checked(item)));
    }

    @Override
    public void setContents(ItemStack[] contents) {
        if (contents.length > getSize()) throw new IllegalArgumentException("Too many carried items");
        var slots = new ArrayList<Stack>(getSize());
        for (int i = 0; i < getSize(); i++) slots.add(i < contents.length ? checked(contents[i]) : null);
        access("replace", slots);
    }

    @Override public void setStorageContents(ItemStack[] contents) { setContents(contents); }
    @Override public void clear() { setContents(new ItemStack[0]); }
    @Override public Location getLocation() { return carrier.getLocation(); }
    @Override public List<HumanEntity> getViewers() { return List.of(); }
}
