package dev.composter.bridge;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.bukkit.Material;
import org.bukkit.event.Event;
import org.bukkit.event.inventory.InventoryDragEvent;
import org.bukkit.inventory.ItemStack;

import dev.composter.bridge.Dto.SlotRef;

/**
 * Core occurrences about windows that become Bukkit inventory events, reached through {@code MoreEvents.rich}.
 * Layouts ({@code strs}; {@code nums}, in/out; {@code stacks}):
 * <pre>
 * inventory_drag   [player uuid]; [drag type (0 even, 1 one each, 2 creative clone), n, then kind, index per slot];
 *                  stacks: old cursor, new cursor (in/out), then the stack each dragged slot holds afterwards.
 *                  A veto (DENY) cancels; the cursor of the event comes back as stack 1.
 * player_sign_open  [player uuid, cause (PLACE, INTERACT), 1 for the front side, the 4 front lines, the 4 back lines, front dye id,
 *                   front glowing (0/1), back dye id, back glowing, waxed (0/1)]; [x, y, z]
 * player_take_lectern_book  [player uuid]; [x, y, z, page]; stacks: the book
 * player_edit_book  [player uuid]; [slot, 1 when the edit signs the book]; stacks: the book now, the book as the edit would make it (in/out)
 * trade_select      [player uuid]; [offer index, trader id (negative: a plugin merchant), container id, the selected offer now]
 * </pre>
 */
final class InventoryEvents {
    private InventoryEvents() {}

    private static void put(Object[] output, List<ItemStack> items) {
        List<Dto.Stack> back = new ArrayList<>();
        for (ItemStack st : items) back.add(st == null || st.getType().isAir() ? null : Items.toDto(st));
        Codec.Packed packed = Codec.encodeStacks(back);
        output[0] = packed.ints();
        output[1] = packed.strs();
    }

    private static ItemStack item(List<Dto.Stack> stacks, int at) {
        return at < stacks.size() && stacks.get(at) != null ? Items.fromDto(stacks.get(at)) : null;
    }

    /**
     * {@code AbstractContainerMenu.doClick} (QUICK_CRAFT, last stage) in CraftBukkit: one {@link InventoryDragEvent} and
     * no click events. The slot stacks are not taken back from the event (CraftBukkit applies its own copies); only the
     * result (DENY cancels) and the cursor count.
     */
    static int drag(String[] strs, double[] n, List<Dto.Stack> stacks, Object[] output) {
        McsPlayer p = Events.player(strs[0]);
        if (!(p.getOpenInventory() instanceof McsInventoryView view)) return 0;
        int mode = (int) n[0];
        int count = (int) n[1];
        Map<Integer, ItemStack> slots = new LinkedHashMap<>();
        for (int k = 0; k < count; k++) {
            int raw = view.raw(new SlotRef((int) n[2 + 2 * k], (int) n[3 + 2 * k]));
            ItemStack placed = item(stacks, 2 + k);
            if (raw < 0 || placed == null) return 0;
            slots.put(raw, placed);
        }
        ItemStack oldCursor = item(stacks, 0);
        ItemStack newCursor = item(stacks, 1);
        InventoryDragEvent e = new InventoryDragEvent(view, newCursor, oldCursor == null ? new ItemStack(Material.AIR) : oldCursor,
                mode == 1, slots);
        Events.call(e);
        if (e.getResult() == Event.Result.DENY) return Events.CANCELLED;
        List<ItemStack> back = new ArrayList<>();
        back.add(oldCursor);
        back.add(e.getCursor());
        for (int k = 0; k < count; k++) back.add(item(stacks, 2 + k));
        put(output, back);
        return 0;
    }

    private static McsBlockState stateAt(double[] n) {
        return new McsBlockState(new McsBlock(Events.s().world(), (int) n[0], (int) n[1], (int) n[2]));
    }

    /** {@code SignBlock.openTextEdit} in CraftBukkit: cancelling opens no editor. */
    static int signOpen(String[] strs, double[] n) {
        org.bukkit.event.player.PlayerSignOpenEvent.Cause cause;
        try {
            cause = org.bukkit.event.player.PlayerSignOpenEvent.Cause.valueOf(strs[1]);
        } catch (IllegalArgumentException e) {
            cause = org.bukkit.event.player.PlayerSignOpenEvent.Cause.UNKNOWN;
        }
        String[] lines = java.util.Arrays.copyOfRange(strs, 3, 11);
        int[] colors = {Integer.parseInt(strs[11]), Integer.parseInt(strs[13])};
        boolean[] glowing = {strs[12].equals("1"), strs[14].equals("1")};
        org.bukkit.block.Sign sign = TileStates.sign(Events.s(), stateAt(n), lines, colors, glowing, strs[15].equals("1"));
        org.bukkit.block.sign.Side side = strs[2].equals("1") ? org.bukkit.block.sign.Side.FRONT : org.bukkit.block.sign.Side.BACK;
        var e = new org.bukkit.event.player.PlayerSignOpenEvent(Events.player(strs[0]), sign, side, cause);
        Events.call(e);
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    /** {@code LecternMenu.clickMenuButton} (take the book) in CraftBukkit. */
    static int takeLecternBook(String[] strs, double[] n, List<Dto.Stack> stacks) {
        org.bukkit.block.Lectern lectern = TileStates.lectern(Events.s(), stateAt(n), stacks.isEmpty() ? null : stacks.get(0), (int) n[3]);
        var e = new org.bukkit.event.player.PlayerTakeLecternBookEvent(Events.player(strs[0]), lectern);
        Events.call(e);
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    /**
     * {@code CraftEventFactory.handleEditBookEvent}: the event gets the book as it is and as the edit would make it; the
     * meta the listener leaves (and whether it signs) decides the stack that comes back.
     */
    static int editBook(String[] strs, double[] n, List<Dto.Stack> stacks, Object[] output) {
        ItemStack old = item(stacks, 0);
        ItemStack proposed = item(stacks, 1);
        if (old == null || proposed == null || !(old.getItemMeta() instanceof org.bukkit.inventory.meta.BookMeta before)
                || !(proposed.getItemMeta() instanceof McsBookMeta after)) {
            return 0;
        }
        var e = new org.bukkit.event.player.PlayerEditBookEvent(Events.player(strs[0]), (int) n[0], before, after, n[1] != 0);
        Events.call(e);
        if (e.isCancelled()) return Events.CANCELLED;
        // The slot keeps being the writable book it was; signing turns it into a written book (CraftBukkit setItem + setItemMeta).
        McsBookMeta meta = (McsBookMeta) e.getNewBookMeta();
        ItemStack result = new ItemStack(e.isSigning() ? Material.WRITTEN_BOOK : Material.WRITABLE_BOOK, old.getAmount());
        McsBookMeta applied = meta.clone();
        applied.written = e.isSigning();
        result.setItemMeta(applied);
        put(output, List.of(old, result));
        return 0;
    }

    /** {@code ServerGamePacketListenerImpl.handleSelectTrade}: cancelling keeps the old selection and the payment. */
    static int tradeSelect(String[] strs, double[] n) {
        McsPlayer p = Events.player(strs[0]);
        long container = (long) n[2];
        McsInventory inventory = Events.s().containerInventory(container);
        org.bukkit.inventory.Merchant merchant = MoreEvents.anyEntity((int) n[1]) instanceof org.bukkit.inventory.Merchant m
                ? m : Events.s().merchantOfContainer(container) != null ? Events.s().merchantOfContainer(container) : new PluginMerchant(p);
        McsMerchantView view = new McsMerchantView(Events.s(), p, inventory, merchant, (int) n[3]);
        var e = new org.bukkit.event.inventory.TradeSelectEvent(view, (int) n[0]);
        p.withEventInventoryView(container, view, () -> Events.call(e));
        return e.isCancelled() ? Events.CANCELLED : 0;
    }

    /** The merchant of a trade window whose trader is not an entity of the bridge: only who trades is known. */
    private static final class PluginMerchant implements org.bukkit.inventory.Merchant {
        private final McsPlayer trader;

        PluginMerchant(McsPlayer trader) {
            this.trader = trader;
        }

        @Override public List<org.bukkit.inventory.MerchantRecipe> getRecipes() { return List.of(); }

        @Override
        public void setRecipes(List<org.bukkit.inventory.MerchantRecipe> recipes) {
            throw new IllegalStateException("The merchant of this trade window is not known to the bridge");
        }

        @Override
        public org.bukkit.inventory.MerchantRecipe getRecipe(int i) {
            throw new IndexOutOfBoundsException(i);
        }

        @Override
        public void setRecipe(int i, org.bukkit.inventory.MerchantRecipe recipe) {
            throw new IllegalStateException("The merchant of this trade window is not known to the bridge");
        }

        @Override public int getRecipeCount() { return 0; }
        @Override public boolean isTrading() { return true; }
        @Override public org.bukkit.entity.HumanEntity getTrader() { return trader; }
    }
}
