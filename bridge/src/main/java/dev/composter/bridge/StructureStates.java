package dev.composter.bridge;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.Arrays;

import org.bukkit.block.BlockState;
import org.bukkit.block.structure.Mirror;
import org.bukkit.block.structure.StructureRotation;
import org.bukkit.block.structure.UsageMode;
import org.bukkit.entity.LivingEntity;
import org.bukkit.util.BlockVector;

/**
 * The block state of a structure block ({@code org.bukkit.block.Structure}): a snapshot of the block entity that the
 * core keeps ({@code structblock_get}) whose changes {@code update()} writes back ({@code structblock_set}), so the
 * clients, the structure block screen and the world save see them.
 */
final class StructureStates {
    private StructureStates() {}

    private static String[] pos(McsBlock b, String... more) {
        String[] a = new String[3 + more.length];
        a[0] = Integer.toString(b.getX());
        a[1] = Integer.toString(b.getY());
        a[2] = Integer.toString(b.getZ());
        System.arraycopy(more, 0, a, 3, more.length);
        return a;
    }

    static BlockState wrap(McsServer server, McsBlock block, McsBlockState base) {
        String[] r = server.core().call("structblock_get", pos(block));
        if (r == null || r.length < 18) return base;
        String[] now = Arrays.copyOf(r, r.length);
        String[] was = Arrays.copyOf(r, r.length);
        Object impl = new Object() {
            private org.bukkit.persistence.PersistentDataContainer pdc;

            private int i(int k) { return Integer.parseInt(now[k]); }

            @SuppressWarnings("unused") public String getStructureName() { return now[0]; }
            @SuppressWarnings("unused") public void setStructureName(String name) {
                if (name == null) throw new IllegalArgumentException("Structure Name cannot be null");
                now[0] = name;
            }
            @SuppressWarnings("unused") public String getAuthor() { return now[1]; }
            @SuppressWarnings("unused") public void setAuthor(String author) {
                if (author == null) throw new IllegalArgumentException("Author cannot be null");
                if (author.isEmpty()) throw new IllegalArgumentException("Author name must be at least 1 character");
                now[1] = author;
            }
            @SuppressWarnings("unused") public void setAuthor(LivingEntity entity) {
                if (entity == null) throw new IllegalArgumentException("Structure Block author entity cannot be null");
                now[1] = entity.getName();
            }
            @SuppressWarnings("unused") public BlockVector getRelativePosition() { return new BlockVector(i(3), i(4), i(5)); }
            @SuppressWarnings("unused") public void setRelativePosition(BlockVector v) {
                if (v == null) throw new IllegalArgumentException("Vector cannot be null");
                if (v.getBlockX() < -48 || v.getBlockX() > 48 || v.getBlockY() < -48 || v.getBlockY() > 48 || v.getBlockZ() < -48 || v.getBlockZ() > 48) {
                    throw new IllegalArgumentException("Structure Size must be within the bounds [-48, 48]");
                }
                now[3] = Integer.toString(v.getBlockX());
                now[4] = Integer.toString(v.getBlockY());
                now[5] = Integer.toString(v.getBlockZ());
            }
            @SuppressWarnings("unused") public BlockVector getStructureSize() { return new BlockVector(i(6), i(7), i(8)); }
            @SuppressWarnings("unused") public void setStructureSize(BlockVector v) {
                if (v == null) throw new IllegalArgumentException("Vector cannot be null");
                if (v.getBlockX() < 0 || v.getBlockX() > 48 || v.getBlockY() < 0 || v.getBlockY() > 48 || v.getBlockZ() < 0 || v.getBlockZ() > 48) {
                    throw new IllegalArgumentException("Structure Size must be within the bounds [0, 48]");
                }
                now[6] = Integer.toString(v.getBlockX());
                now[7] = Integer.toString(v.getBlockY());
                now[8] = Integer.toString(v.getBlockZ());
            }
            @SuppressWarnings("unused") public StructureRotation getRotation() { return StructureRotation.values()[i(9)]; }
            @SuppressWarnings("unused") public void setRotation(StructureRotation rotation) {
                if (rotation == null) throw new IllegalArgumentException("Rotation cannot be null");
                now[9] = Integer.toString(rotation.ordinal());
            }
            @SuppressWarnings("unused") public Mirror getMirror() { return Mirror.values()[i(10)]; }
            @SuppressWarnings("unused") public void setMirror(Mirror mirror) {
                if (mirror == null) throw new IllegalArgumentException("Mirror cannot be null");
                now[10] = Integer.toString(mirror.ordinal());
            }
            @SuppressWarnings("unused") public UsageMode getUsageMode() { return UsageMode.values()[i(11)]; }
            @SuppressWarnings("unused") public void setUsageMode(UsageMode mode) {
                if (mode == null) throw new IllegalArgumentException("Mode cannot be null");
                now[11] = Integer.toString(mode.ordinal());
            }
            @SuppressWarnings("unused") public boolean isIgnoreEntities() { return now[12].equals("1"); }
            @SuppressWarnings("unused") public void setIgnoreEntities(boolean b) { now[12] = b ? "1" : "0"; }
            @SuppressWarnings("unused") public boolean isShowAir() { return now[13].equals("1"); }
            @SuppressWarnings("unused") public void setShowAir(boolean b) { now[13] = b ? "1" : "0"; }
            @SuppressWarnings("unused") public boolean isBoundingBoxVisible() { return now[14].equals("1"); }
            @SuppressWarnings("unused") public void setBoundingBoxVisible(boolean b) { now[14] = b ? "1" : "0"; }
            @SuppressWarnings("unused") public float getIntegrity() { return Float.parseFloat(now[15]); }
            @SuppressWarnings("unused") public void setIntegrity(float f) {
                if (!(f >= 0f && f <= 1f)) throw new IllegalArgumentException("Integrity must be between 0 and 1 inclusive");
                now[15] = Float.toString(f);
            }
            @SuppressWarnings("unused") public long getSeed() { return Long.parseLong(now[16]); }
            @SuppressWarnings("unused") public void setSeed(long seed) { now[16] = Long.toString(seed); }
            @SuppressWarnings("unused") public String getMetadata() { return now[2]; }
            @SuppressWarnings("unused") public void setMetadata(String metadata) {
                if (metadata == null) throw new IllegalArgumentException("Metadata cannot be null");
                now[2] = metadata;
            }
            @SuppressWarnings("unused") public org.bukkit.persistence.PersistentDataContainer getPersistentDataContainer() {
                if (pdc == null) pdc = TilePdc.snapshot(server, block);
                return pdc;
            }

            @SuppressWarnings("unused") public boolean update() { return update(false, true); }
            @SuppressWarnings("unused") public boolean update(boolean force) { return update(force, true); }
            @SuppressWarnings("unused") public boolean update(boolean force, boolean applyPhysics) {
                if (!base.update(force, applyPhysics)) return false;
                // The mode first: it changes the block state the other settings are shown with.
                String[] keys = {"mode", "name", "author", "metadata", "offset", "size", "rotation", "mirror", "ignore_entities", "show_air",
                        "show_bounding_box", "integrity", "seed"};
                int[] at = {11, 0, 1, 2, 3, 6, 9, 10, 12, 13, 14, 15, 16};
                for (int k = 0; k < keys.length; k++) {
                    int from = at[k];
                    int len = keys[k].equals("offset") || keys[k].equals("size") ? 3 : 1;
                    String[] value = Arrays.copyOfRange(now, from, from + len);
                    if (Arrays.equals(value, Arrays.copyOfRange(was, from, from + len))) continue;
                    String[] head = pos(block, keys[k]);
                    String[] all = Arrays.copyOf(head, head.length + len);
                    System.arraycopy(value, 0, all, head.length, len);
                    ((McsWorld) block.getWorld()).inDimension(() -> server.core().call("structblock_set", all));
                }
                System.arraycopy(now, 0, was, 0, now.length);
                if (pdc != null) TilePdc.commit(server, block, pdc);
                return true;
            }
        };
        return (BlockState) Proxy.newProxyInstance(StructureStates.class.getClassLoader(), new Class<?>[] {org.bukkit.block.Structure.class},
                (p, m, a) -> {
                    switch (m.getName()) {
                        case "equals" -> { return p == a[0]; }
                        case "hashCode" -> { return System.identityHashCode(p); }
                        case "toString" -> { return "McsStructureState{" + block + "}"; }
                        default -> { }
                    }
                    for (Object target : new Object[] {impl, base}) {
                        try {
                            Method t = target.getClass().getMethod(m.getName(), m.getParameterTypes());
                            t.setAccessible(true);
                            return t.invoke(target, a);
                        } catch (NoSuchMethodException e) {
                            // try the next delegate
                        } catch (InvocationTargetException e) {
                            throw e.getCause();
                        }
                    }
                    return Unhandled.call(p, m, a);
                });
    }
}
