package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collection;
import java.util.List;
import java.util.Set;
import java.util.function.Predicate;

import org.bukkit.FluidCollisionMode;
import org.bukkit.Location;
import org.bukkit.Material;
import org.bukkit.World;
import org.bukkit.block.Block;
import org.bukkit.block.BlockFace;
import org.bukkit.entity.Entity;
import org.bukkit.entity.LivingEntity;
import org.bukkit.util.BlockIterator;
import org.bukkit.util.BoundingBox;
import org.bukkit.util.RayTraceResult;
import org.bukkit.util.Vector;

/**
 * Ray casts ({@code World.rayTrace*}) and the target block helpers of {@code LivingEntity}. Blocks count as full
 * cubes (the core exposes no collision shapes through the bridge); liquids are skipped unless the fluid mode asks.
 */
final class Rays {
    private Rays() {}

    private static boolean liquid(Material m) {
        return m == Material.WATER || m == Material.LAVA || m == Material.BUBBLE_COLUMN;
    }

    private static boolean hits(Material m, FluidCollisionMode fluid, boolean ignorePassable) {
        if (m.isAir()) return false;
        if (liquid(m)) {
            return fluid == FluidCollisionMode.ALWAYS
                    || fluid == FluidCollisionMode.SOURCE_ONLY && m != Material.BUBBLE_COLUMN;
        }
        return !ignorePassable || m.isSolid();
    }

    static RayTraceResult blocks(World world, Location start, Vector direction, double max, FluidCollisionMode fluid,
            boolean ignorePassable) {
        if (direction.lengthSquared() == 0) throw new IllegalArgumentException("Direction's magnitude (" + direction.length() + ") must be greater than 0");
        if (max < 0) return null;
        Vector dir = direction.clone().normalize();
        double ox = start.getX(), oy = start.getY(), oz = start.getZ();
        int x = (int) Math.floor(ox), y = (int) Math.floor(oy), z = (int) Math.floor(oz);
        int sx = dir.getX() > 0 ? 1 : -1, sy = dir.getY() > 0 ? 1 : -1, sz = dir.getZ() > 0 ? 1 : -1;
        double tx = dir.getX() == 0 ? Double.POSITIVE_INFINITY : ((sx > 0 ? x + 1 : x) - ox) / dir.getX();
        double ty = dir.getY() == 0 ? Double.POSITIVE_INFINITY : ((sy > 0 ? y + 1 : y) - oy) / dir.getY();
        double tz = dir.getZ() == 0 ? Double.POSITIVE_INFINITY : ((sz > 0 ? z + 1 : z) - oz) / dir.getZ();
        double dx = dir.getX() == 0 ? Double.POSITIVE_INFINITY : Math.abs(1 / dir.getX());
        double dy = dir.getY() == 0 ? Double.POSITIVE_INFINITY : Math.abs(1 / dir.getY());
        double dz = dir.getZ() == 0 ? Double.POSITIVE_INFINITY : Math.abs(1 / dir.getZ());
        double travelled = 0;
        BlockFace face = BlockFace.SELF;
        int minY = world.getMinHeight(), maxY = world.getMaxHeight();
        while (travelled <= max) {
            if (y >= minY && y < maxY) {
                Block b = world.getBlockAt(x, y, z);
                if (hits(b.getType(), fluid, ignorePassable)) {
                    Vector at = start.toVector().add(dir.clone().multiply(travelled));
                    return new RayTraceResult(at, b, travelled == 0 ? BlockFace.UP : face);
                }
            } else if (y < minY - 1 && sy < 0 || y > maxY && sy > 0) {
                return null;
            }
            if (tx < ty && tx < tz) {
                travelled = tx;
                tx += dx;
                x += sx;
                face = sx > 0 ? BlockFace.WEST : BlockFace.EAST;
            } else if (ty < tz) {
                travelled = ty;
                ty += dy;
                y += sy;
                face = sy > 0 ? BlockFace.DOWN : BlockFace.UP;
            } else {
                travelled = tz;
                tz += dz;
                z += sz;
                face = sz > 0 ? BlockFace.NORTH : BlockFace.SOUTH;
            }
        }
        return null;
    }

    static RayTraceResult entities(World world, Location start, Vector direction, double max, double raySize,
            Predicate<? super Entity> filter) {
        if (direction.lengthSquared() == 0) throw new IllegalArgumentException("Direction's magnitude (" + direction.length() + ") must be greater than 0");
        Vector dir = direction.clone().normalize();
        Vector end = start.toVector().add(dir.clone().multiply(max));
        BoundingBox area = BoundingBox.of(start.toVector(), end).expand(raySize);
        Entity best = null;
        RayTraceResult bestHit = null;
        double bestDist = Double.MAX_VALUE;
        Collection<Entity> near = world.getNearbyEntities(area);
        for (Entity e : near) {
            if (filter != null && !filter.test(e)) continue;
            BoundingBox box = e.getBoundingBox().expand(raySize);
            RayTraceResult hit = box.rayTrace(start.toVector(), dir, max);
            if (hit == null) continue;
            double d = start.toVector().distanceSquared(hit.getHitPosition());
            if (d < bestDist) {
                bestDist = d;
                best = e;
                bestHit = hit;
            }
        }
        return best == null ? null : new RayTraceResult(bestHit.getHitPosition(), best, bestHit.getHitBlockFace());
    }

    static RayTraceResult any(World world, Location start, Vector direction, double max, FluidCollisionMode fluid,
            boolean ignorePassable, double raySize, Predicate<? super Entity> filter) {
        RayTraceResult block = blocks(world, start, direction, max, fluid, ignorePassable);
        double limit = block == null ? max : start.toVector().distance(block.getHitPosition());
        RayTraceResult entity = entities(world, start, direction, limit, raySize, filter);
        return entity != null ? entity : block;
    }

    // ---- LivingEntity helpers (like CraftLivingEntity, on BlockIterator) ----

    static List<Block> lineOfSight(LivingEntity e, Set<Material> transparent, int maxDistance) {
        if (maxDistance > 120) maxDistance = 120;
        List<Block> blocks = new ArrayList<>();
        BlockIterator it = new BlockIterator(e, maxDistance);
        while (it.hasNext()) {
            Block b = it.next();
            blocks.add(b);
            Material m = b.getType();
            if (transparent == null ? !m.isAir() : !transparent.contains(m)) break;
        }
        return blocks;
    }

    static Block targetBlock(LivingEntity e, Set<Material> transparent, int maxDistance) {
        List<Block> line = lineOfSight(e, transparent, maxDistance);
        return line.isEmpty() ? null : line.get(line.size() - 1);
    }

    static List<Block> lastTwo(LivingEntity e, Set<Material> transparent, int maxDistance) {
        List<Block> line = lineOfSight(e, transparent, maxDistance);
        return line.size() <= 2 ? line : new ArrayList<>(line.subList(line.size() - 2, line.size()));
    }

    static Block targetExact(LivingEntity e, int maxDistance, FluidCollisionMode fluid) {
        RayTraceResult r = blocks(e.getWorld(), e.getEyeLocation(), e.getEyeLocation().getDirection(), maxDistance, fluid, false);
        return r == null ? null : r.getHitBlock();
    }

    static boolean lineOfSightTo(LivingEntity e, Entity other) {
        if (other == null || !e.getWorld().equals(other.getWorld())) return false;
        Location from = e.getEyeLocation();
        Location to = other instanceof LivingEntity l ? l.getEyeLocation() : other.getLocation();
        Vector d = to.toVector().subtract(from.toVector());
        double len = d.length();
        if (len == 0) return true;
        return blocks(e.getWorld(), from, d, len, FluidCollisionMode.NEVER, true) == null;
    }
}
