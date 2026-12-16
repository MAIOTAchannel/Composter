package dev.composter.bridge;

import org.bukkit.entity.HumanEntity;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.event.inventory.InventoryType.SlotType;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.ItemStack;
import org.bukkit.inventory.InventoryView;

import dev.composter.bridge.Dto.SlotRef;
import dev.composter.bridge.stub.InventoryViewStub;

/**
 * The window a player currently sees. Raw slot numbers follow the vanilla window layouts:
 * <ul>
 * <li>PLAYER (no window open; top = the 2x2 crafting grid): 0 result, 1..4 grid, 5..8 head, chest, legs, feet,
 *     9..35 storage, 36..44 hotbar, 45 off hand (46 slots)</li>
 * <li>GENERIC (a container of size {@code n}): 0..n-1 container, then 27 storage (inventory 9..35), 9 hotbar (0..8)</li>
 * <li>TABLE (crafting table): 0 result, 1..9 grid, 10..36 storage, 37..45 hotbar (46 slots)</li>
 * </ul>
 * {@link #convertSlot} gives the index inside the inventory the raw slot belongs to (for the player's inventory the
 * Bukkit {@code PlayerInventory} index, for armor 36..39 and the off hand 40).
 */
class McsInventoryView extends InventoryViewStub {
    enum Kind { PLAYER, GENERIC, TABLE }

    final McsServer server;
    final McsPlayer player;
    final Kind kind;
    final Inventory top;
    final Inventory bottom;
    final int containerSize;
    private String title;

    McsInventoryView(McsServer server, McsPlayer player, Kind kind, McsInventory container) {
        this.server = server;
        this.player = player;
        this.kind = kind;
        this.containerSize = container == null ? 0 : container.getSize();
        this.bottom = player.getInventory();
        this.top = switch (kind) {
            case PLAYER -> new McsCraftInventory(server, player, 4);
            case TABLE -> new McsCraftInventory(server, player, 9);
            case GENERIC -> container;
        };
        this.title = switch (kind) {
            case PLAYER -> "Crafting";
            case TABLE -> "Crafting";
            case GENERIC -> container.title();
        };
    }

    private int topSize() {
        return switch (kind) {
            case PLAYER -> 5;
            case TABLE -> 10;
            case GENERIC -> containerSize;
        };
    }

    @Override
    public int countSlots() {
        return kind == Kind.GENERIC ? containerSize + 36 : 46;
    }

    /** The core slot for a raw slot number, or null when out of range. */
    SlotRef ref(int raw) {
        if (raw < 0 || raw >= countSlots()) return null;
        switch (kind) {
            case PLAYER:
                if (raw == 0) return SlotRef.RESULT;
                if (raw <= 4) return SlotRef.craft(raw - 1);
                if (raw <= 8) return SlotRef.inv(44 - raw);
                if (raw <= 35) return SlotRef.inv(raw);
                if (raw <= 44) return SlotRef.inv(raw - 36);
                return SlotRef.inv(40);
            case TABLE:
                if (raw == 0) return SlotRef.RESULT;
                if (raw <= 9) return SlotRef.craft(raw - 1);
                if (raw <= 36) return SlotRef.inv(raw - 1);
                return SlotRef.inv(raw - 37);
            default:
                int n = containerSize;
                if (raw < n) return SlotRef.container(raw);
                int rest = raw - n;
                return rest < 27 ? SlotRef.inv(9 + rest) : SlotRef.inv(rest - 27);
        }
    }

    /** The raw slot of a core slot in this view, or -1 when it is not part of the window (also for the cursor). */
    int raw(SlotRef s) {
        switch (s.kind()) {
            case Dto.CRAFT_RESULT:
                return kind == Kind.GENERIC ? -1 : 0;
            case Dto.CRAFT:
                if (kind == Kind.GENERIC) return -1;
                return s.index() < topSize() - 1 ? s.index() + 1 : -1;
            case Dto.CONTAINER:
                return kind == Kind.GENERIC && s.index() < containerSize ? s.index() : -1;
            case Dto.INVENTORY:
                int i = s.index();
                switch (kind) {
                    case PLAYER:
                        if (i <= 8) return 36 + i;
                        if (i <= 35) return i;
                        if (i <= 39) return 44 - i;
                        return 45;
                    case TABLE:
                        if (i <= 8) return 37 + i;
                        if (i <= 35) return i + 1;
                        return -1;
                    default:
                        if (i <= 8) return containerSize + 27 + i;
                        if (i <= 35) return containerSize + (i - 9);
                        return -1;
                }
            default:
                return -1;
        }
    }

    @Override
    public int convertSlot(int raw) {
        SlotRef r = ref(raw);
        if (r == null) return raw;
        return r.kind() == Dto.CURSOR ? raw : r.index();
    }

    @Override
    public Inventory getInventory(int raw) {
        SlotRef r = ref(raw);
        if (r == null) return null;
        return r.kind() == Dto.INVENTORY ? bottom : top;
    }

    @Override
    public SlotType getSlotType(int raw) {
        if (raw == InventoryView.OUTSIDE) return SlotType.OUTSIDE;
        SlotRef r = ref(raw);
        if (r == null) return SlotType.OUTSIDE;
        return switch (r.kind()) {
            case Dto.CRAFT_RESULT -> SlotType.RESULT;
            case Dto.CRAFT -> SlotType.CRAFTING;
            case Dto.CONTAINER -> SlotType.CONTAINER;
            default -> {
                int i = r.index();
                yield i <= 8 || i == 40 ? SlotType.QUICKBAR : i <= 35 ? SlotType.CONTAINER : SlotType.ARMOR;
            }
        };
    }

    @Override
    public ItemStack getItem(int raw) {
        SlotRef r = ref(raw);
        if (r == null) return null;
        Dto.SlotRead read = server.core().slot(player.getUniqueId(), r);
        if (!read.exists()) return null;
        if (r.kind() == Dto.CRAFT_RESULT) return top.getItem(0);
        return Items.live(read.stack(), st -> server.core().setSlot(player.getUniqueId(), r, Items.toDto(st)));
    }

    @Override
    public void setItem(int raw, ItemStack stack) {
        SlotRef r = ref(raw);
        if (r == null) return; // outside: Bukkit drops the item; the core cannot do that from here
        if (r.kind() == Dto.CRAFT_RESULT) {
            top.setItem(0, stack);
            return;
        }
        if (!server.core().setSlot(player.getUniqueId(), r, Items.toDto(stack))) {
            throw new IllegalArgumentException("The core refused the stack for raw slot " + raw);
        }
    }

    @Override
    public ItemStack getCursor() {
        Dto.SlotRead read = server.core().slot(player.getUniqueId(), SlotRef.CURSOR_SLOT);
        return read.exists() && read.stack() != null ? Items.fromDto(read.stack()) : null;
    }

    @Override
    public void setCursor(ItemStack stack) {
        server.core().setSlot(player.getUniqueId(), SlotRef.CURSOR_SLOT, Items.toDto(stack));
    }

    @Override public Inventory getTopInventory() { return top; }
    @Override public Inventory getBottomInventory() { return bottom; }
    @Override public HumanEntity getPlayer() { return player; }

    @Override
    public InventoryType getType() {
        return switch (kind) {
            case PLAYER -> InventoryType.CRAFTING;
            case TABLE -> InventoryType.WORKBENCH;
            case GENERIC -> InventoryType.CHEST;
        };
    }

    @Override
    public void close() {
        server.core().closeContainer(player.getUniqueId());
        player.openKind(null);
    }

    @Override public boolean setProperty(InventoryView.Property prop, int value) { return false; }
    @Override public String getTitle() { return title; }
    @Override public String getOriginalTitle() { return title; }

    @Override
    public void setTitle(String title) {
        if (title == null) throw new IllegalArgumentException("title");
        // A container window is shown again with the new title; the crafting windows have no server-side title.
        if (kind == Kind.GENERIC && top instanceof McsInventory c && c.id >= 0
                && server.core().call("container_title", Long.toString(c.id), title) == null) {
            throw new IllegalStateException("The container no longer exists");
        }
        this.title = title;
    }
}
