package dev.composter.bridge;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import org.bukkit.DyeColor;
import org.bukkit.block.BlockState;
import org.bukkit.block.Lectern;
import org.bukkit.block.Sign;
import org.bukkit.block.sign.Side;
import org.bukkit.block.sign.SignSide;
import org.bukkit.event.inventory.InventoryType;
import org.bukkit.inventory.Inventory;
import org.bukkit.inventory.InventoryHolder;

import dev.composter.bridge.Dto.Stack;

/**
 * Block states of signs and lecterns, built as proxies over {@link McsBlockState} (the {@code BlockState} part) and an
 * implementation of the tile part. A sign state is a snapshot of the text, colour, glow and wax of both sides that
 * {@code update()} writes back to the core ({@code sign_get}, {@code sign_set}); a lectern state commits its
 * {@link TilePdc} on {@code update()} (the core has no API to write its book or page from a state). A method neither part has is the interface's default or an {@link AbstractMethodError} (see {@link Unhandled}).
 */
final class TileStates {
    private TileStates() {}

    private static Object delegate(Object proxy, Method m, Object[] a, Object tile, BlockState base) throws Throwable {
        switch (m.getName()) {
            case "equals" -> {
                return proxy == a[0];
            }
            case "hashCode" -> {
                return System.identityHashCode(proxy);
            }
            case "toString" -> {
                return "McsTileState{" + base + "}";
            }
            default -> { }
        }
        for (Object target : new Object[] {tile, base}) {
            try {
                Method t = target.getClass().getMethod(m.getName(), m.getParameterTypes());
                return t.invoke(target, a);
            } catch (NoSuchMethodException e) {
                // try the next delegate
            } catch (InvocationTargetException e) {
                throw e.getCause();
            }
        }
        return Unhandled.call(proxy, m, a);
    }

    // ---- signs ----

    /** One side of a sign: a snapshot of its text, colour and glow that {@code update()} writes back. */
    private static final class SideData implements SignSide {
        private final String[] lines;
        private DyeColor color;
        private boolean glowing;

        SideData(String[] lines, int color, boolean glowing) {
            this.lines = lines;
            this.color = DyeColor.values()[Math.max(0, Math.min(15, color))];
            this.glowing = glowing;
        }

        @Override public String[] getLines() { return lines.clone(); }

        @Override
        public String getLine(int index) throws IndexOutOfBoundsException {
            return lines[index];
        }

        @Override
        public void setLine(int index, String line) throws IndexOutOfBoundsException {
            lines[index] = line == null ? "" : line;
        }

        @Override public boolean isGlowingText() { return glowing; }

        @Override public void setGlowingText(boolean glowing) { this.glowing = glowing; }

        @Override public DyeColor getColor() { return color; }

        @Override
        public void setColor(DyeColor color) {
            if (color == null) throw new IllegalArgumentException("color");
            this.color = color;
        }
    }

    /** The tile part of a sign state ({@code CraftSign}). */
    public static final class SignTile {
        private final McsServer server;
        private final McsBlockState base;
        private final SideData front;
        private final SideData back;
        private boolean waxed;

        SignTile(McsServer server, McsBlockState base, SideData front, SideData back, boolean waxed) {
            this.server = server;
            this.base = base;
            this.front = front;
            this.back = back;
            this.waxed = waxed;
        }

        public String[] getLines() { return front.getLines(); }
        public String getLine(int index) { return front.getLine(index); }
        public void setLine(int index, String line) { front.setLine(index, line); }
        public boolean isEditable() { return !waxed; }
        public void setEditable(boolean editable) { waxed = !editable; }
        public boolean isWaxed() { return waxed; }
        public void setWaxed(boolean waxed) { this.waxed = waxed; }
        public boolean isGlowingText() { return front.isGlowingText(); }
        public void setGlowingText(boolean glowing) { front.setGlowingText(glowing); }
        public DyeColor getColor() { return front.getColor(); }
        public void setColor(DyeColor color) { front.setColor(color); }
        public SignSide getSide(Side side) {
            if (side == null) throw new IllegalArgumentException("side");
            return side == Side.BACK ? back : front;
        }

        /** {@code SignBlock.getSlotPlayerIsFacing}: the side of the sign that faces the player. */
        public SignSide getTargetSide(org.bukkit.entity.Player player) {
            if (player == null) throw new IllegalArgumentException("player");
            return getSide(facesFront(player.getLocation()) ? Side.FRONT : Side.BACK);
        }

        private boolean facesFront(org.bukkit.Location at) {
            org.bukkit.block.data.BlockData data = base.getBlockData();
            double cx = 0.5, cz = 0.5;
            float yaw = 0;
            if (data instanceof org.bukkit.block.data.Rotatable r) {
                yaw = yawOf(r.getRotation());
            } else if (data instanceof org.bukkit.block.data.Directional d) {
                yaw = yawOf(d.getFacing());
                if (base.getType().name().endsWith("_WALL_SIGN")) {
                    switch (d.getFacing()) {
                        case NORTH -> cz = 0.9375;
                        case SOUTH -> cz = 0.0625;
                        case WEST -> cx = 0.9375;
                        case EAST -> cx = 0.0625;
                        default -> { }
                    }
                }
            }
            double xd = at.getX() - (base.getX() + cx);
            double zd = at.getZ() - (base.getZ() + cz);
            float playerYaw = (float) (Math.atan2(zd, xd) * 180.0 / Math.PI) - 90.0f;
            float diff = (playerYaw - yaw) % 360.0f;
            if (diff < 0) diff += 360.0f;
            if (diff > 180.0f) diff = 360.0f - diff;
            return diff <= 90.0f;
        }

        private static float yawOf(org.bukkit.block.BlockFace face) {
            org.bukkit.util.Vector v = face.getDirection();
            return (float) Math.toDegrees(Math.atan2(-v.getX(), v.getZ()));
        }

        private McsPdc pdc;

        public org.bukkit.persistence.PersistentDataContainer getPersistentDataContainer() {
            if (pdc == null) pdc = TilePdc.snapshot(server, base.getBlock());
            return pdc;
        }

        /** Nobody edits a sign through this state; the core keeps the editor to itself. */
        public org.bukkit.entity.Player getAllowedEditor() { return null; }

        public boolean update() { return update(false); }
        public boolean update(boolean force) { return update(force, true); }

        public boolean update(boolean force, boolean applyPhysics) {
            if (!base.update(force, applyPhysics)) return false;
            if (server == null) return true;
            String[] a = new String[16];
            a[0] = Integer.toString(base.getX());
            a[1] = Integer.toString(base.getY());
            a[2] = Integer.toString(base.getZ());
            System.arraycopy(front.lines, 0, a, 3, 4);
            System.arraycopy(back.lines, 0, a, 7, 4);
            a[11] = Integer.toString(front.color.ordinal());
            a[12] = front.glowing ? "1" : "0";
            a[13] = Integer.toString(back.color.ordinal());
            a[14] = back.glowing ? "1" : "0";
            a[15] = waxed ? "1" : "0";
            ((McsWorld) base.getWorld()).inDimension(() -> server.core().call("sign_set", a));
            if (pdc != null) TilePdc.commit(server, base.getBlock(), pdc);
            return true;
        }
    }

    /**
     * A sign state from {@code lines} (front 0..3, back 4..7), {@code colors} (front, back dye ids), {@code glowing}
     * (front, back) and {@code waxed}. With a {@code server}, {@code update()} writes the sign back to the core.
     */
    static Sign sign(McsServer server, McsBlockState base, String[] lines, int[] colors, boolean[] glowing, boolean waxed) {
        SignTile tile = new SignTile(server, base,
                new SideData(java.util.Arrays.copyOfRange(lines, 0, 4), colors[0], glowing[0]),
                new SideData(java.util.Arrays.copyOfRange(lines, 4, 8), colors[1], glowing[1]), waxed);
        return (Sign) Proxy.newProxyInstance(TileStates.class.getClassLoader(), new Class<?>[] {Sign.class},
                (p, m, a) -> delegate(p, m, a, tile, base));
    }

    /** A sign state that only lives in memory ({@code update()} re-places the block but writes no text). */
    static Sign sign(McsBlockState base, String[] lines, int[] colors, boolean[] glowing, boolean waxed) {
        return sign(null, base, lines, colors, glowing, waxed);
    }

    /** The state of the sign block {@code block}, read from the core; {@code base} when the core has no sign there. */
    static BlockState signAt(McsServer server, McsBlock block, McsBlockState base) {
        String[] r = ((McsWorld) block.getWorld()).inDimension(() -> server.core().call("sign_get",
                Integer.toString(block.getX()), Integer.toString(block.getY()), Integer.toString(block.getZ())));
        if (r == null || r.length < 13) return base;
        return sign(server, base, java.util.Arrays.copyOfRange(r, 0, 8),
                new int[] {Integer.parseInt(r[8]), Integer.parseInt(r[10])},
                new boolean[] {r[9].equals("1"), r[11].equals("1")}, r[12].equals("1"));
    }

    // ---- lecterns ----

    /** The tile part of a lectern state. */
    public static final class LecternTile {
        private final McsServer server;
        private final McsBlockState base;
        private int page;
        private final Inventory inventory;
        private McsPdc pdc;

        LecternTile(McsServer server, McsBlockState base, int page, Inventory inventory) {
            this.server = server;
            this.base = base;
            this.page = page;
            this.inventory = inventory;
        }

        public int getPage() { return page; }
        public void setPage(int page) { this.page = Math.max(0, page); }
        public Inventory getInventory() { return inventory; }
        public Inventory getSnapshotInventory() { return inventory; }
        public org.bukkit.persistence.PersistentDataContainer getPersistentDataContainer() {
            if (pdc == null) pdc = TilePdc.snapshot(server, base.getBlock());
            return pdc;
        }

        public boolean update() { return update(false); }
        public boolean update(boolean force) { return update(force, true); }

        public boolean update(boolean force, boolean applyPhysics) {
            if (!base.update(force, applyPhysics)) return false;
            if (server != null && pdc != null) TilePdc.commit(server, base.getBlock(), pdc);
            return true;
        }
    }

    static Lectern lectern(McsServer server, McsBlockState base, Stack book, int page) {
        Lectern[] self = new Lectern[1];
        Inventory inventory = McsInventory.detached(server, (InventoryHolder) null, InventoryType.LECTERN, java.util.Collections.singletonList(book));
        LecternTile tile = new LecternTile(server, base, page, inventory);
        self[0] = (Lectern) Proxy.newProxyInstance(TileStates.class.getClassLoader(), new Class<?>[] {Lectern.class},
                (p, m, a) -> delegate(p, m, a, tile, base));
        return self[0];
    }
}
