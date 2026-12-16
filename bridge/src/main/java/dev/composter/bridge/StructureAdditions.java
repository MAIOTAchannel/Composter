package dev.composter.bridge;

import java.util.ArrayList;
import java.util.Collection;
import java.util.IdentityHashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import org.bukkit.Location;
import org.bukkit.block.structure.Mirror;
import org.bukkit.block.structure.StructureRotation;
import org.bukkit.entity.Entity;
import org.bukkit.generator.LimitedRegion;
import org.bukkit.util.BlockVector;
import org.bukkit.util.EntityTransformer;

/** A bounded, append-only outbox. No world access, no incoming entity identity or passengers. */
final class StructureAdditions {
    private static final int LIMIT = 64;
    private record Added(StructureEntity state, Entity view, Map<String, Object> fields) {}
    private final List<Added> accepted = new ArrayList<>();
    private final Map<Entity, Added> pendingCreated = new IdentityHashMap<>();

    // The JNI input has spawn candidates, not a snapshot of live world entities.
    List<Entity> entities(Class<?>... types) {
        var result = new ArrayList<Entity>();
        for (var entry : accepted) {
            for (var type : types) {
                if (type.isInstance(entry.view)) {
                    result.add(entry.view);
                    break;
                }
            }
        }
        return result;
    }

    @SuppressWarnings("unchecked")
    Entity spawn(LimitedRegion region, Location at, Object requested, Object callback) {
        if (accepted.size() >= LIMIT) throw new IllegalArgumentException("Too many generation entities");
        var entry = createEntry(region, at, requested);
        try {
            if (callback != null) ((java.util.function.Consumer<Entity>) callback).accept(entry.view);
            // A callback may itself spawn more entities.
            if (accepted.size() >= LIMIT) throw new IllegalArgumentException("Too many generation entities");
            accepted.add(entry);
            return entry.view;
        } catch (RuntimeException | Error failure) {
            entry.state.close();
            throw failure;
        }
    }

    Entity create(LimitedRegion region, Location at, Class<?> requested) {
        if (pendingCreated.size() + accepted.size() >= LIMIT) {
            throw new IllegalArgumentException("Too many generation entities");
        }
        var entry = createEntry(region, at, requested);
        pendingCreated.put(entry.view, entry);
        return entry.view;
    }

    Entity add(Entity entity) {
        if (entity == null) throw new IllegalArgumentException("Entity cannot be null");
        var entry = pendingCreated.remove(entity);
        if (entry == null) {
            throw new IllegalArgumentException("Entity was not created for this generation region or was already added");
        }
        if (accepted.size() >= LIMIT) {
            entry.state.close();
            throw new IllegalArgumentException("Too many generation entities");
        }
        accepted.add(entry);
        return entry.view;
    }

    private Added createEntry(LimitedRegion region, Location at, Object requested) {
        if (at == null || !region.isInRegion(at) || Math.abs(at.getX()) >= 30_000_000 || Math.abs(at.getZ()) >= 30_000_000
                || Math.abs(at.getPitch()) > 90) throw new IllegalArgumentException("Invalid generation location");
        for (var type : List.of(org.bukkit.entity.EntityType.COW, org.bukkit.entity.EntityType.CHICKEN,
                org.bukkit.entity.EntityType.PIG)) {
            if (requested != type && requested != type.getEntityClass()) continue;
            var fields = new LinkedHashMap<String, Object>();
            fields.put("id", type.getKey().toString());
            fields.put("Pos", List.of(at.getX(), at.getY(), at.getZ()));
            fields.put("Rotation", List.of(at.getYaw(), at.getPitch()));
            fields.put("variant", "minecraft:temperate");
            var original = McsStructureManager.TemplateEntity.of(Map.of("pos", fields.get("Pos"), "nbt", fields));
            var state = StructureEntity.addition(original, fields);
            return new Added(state, state.view(), fields);
        }
        throw new IllegalArgumentException("Unsupported generation entity: " + requested);
    }

    record Candidate(Entity entity, Map<String, Object> fields) {}

    static String variant(String value) {
        return switch (value) {
            case "cold", "minecraft:cold" -> "minecraft:cold";
            case "warm", "minecraft:warm" -> "minecraft:warm";
            case "temperate", "minecraft:temperate" -> "minecraft:temperate";
            default -> throw new IllegalArgumentException("Unknown climate variant: " + value);
        };
    }

    /** Prepare every target first. StructureTemplate transforms the block anchor about
     * zero, but mirrors a fractional entity about the centre of its origin block. */
    List<Candidate> prepare(LimitedRegion region, List<Object> rows, BlockVector origin,
                            StructureRotation rotation, Mirror mirror) {
        if (rows.size() > LIMIT - accepted.size()) throw new IllegalArgumentException("Too many template entities");
        var pending = new ArrayList<Candidate>();
        for (Object row : rows) {
            if (!(row instanceof Map<?, ?> entry) || !(entry.get("nbt") instanceof Map<?, ?> source)
                    || !(entry.get("pos") instanceof List<?> pos) || pos.size() != 3
                    || !(entry.get("blockPos") instanceof List<?> block) || block.size() != 3) {
                throw new IllegalArgumentException("Malformed template entity");
            }
            String id = String.valueOf(source.get("id"));
            if (!List.of("minecraft:cow", "minecraft:chicken", "minecraft:pig").contains(id)
                    || source.containsKey("Passengers") || source.containsKey("Leash") || source.containsKey("leash")) {
                throw new UnsupportedOperationException("Unsupported generation entity or riders: " + id);
            }
            int turns = BlockTransforms.turns(rotation);
            double x = ((Number) pos.get(0)).doubleValue(), z = ((Number) pos.get(2)).doubleValue();
            double y = origin.getBlockY() + ((Number) pos.get(1)).doubleValue();
            long bx = (int) block.get(0), bz = (int) block.get(2);
            int by = Math.addExact(origin.getBlockY(), (int) block.get(1));
            if (mirror == Mirror.LEFT_RIGHT) { z = 1 - z; bz = -bz; }
            if (mirror == Mirror.FRONT_BACK) { x = 1 - x; bx = -bx; }
            for (int i = 0; i < turns; i++) {
                double oldX = x;
                x = 1 - z;
                z = oldX;
                long oldBlock = bx;
                bx = -bz;
                bz = oldBlock;
            }
            x += origin.getBlockX();
            z += origin.getBlockZ();
            if (!Double.isFinite(x) || !Double.isFinite(y) || !Double.isFinite(z)
                    || Math.abs(x) >= 30_000_000 || Math.abs(z) >= 30_000_000
                    || !region.isInRegion(new Location(null, x, y, z))
                    || !region.isInRegion(Math.toIntExact(origin.getBlockX() + bx), by, Math.toIntExact(origin.getBlockZ() + bz))) {
                throw new IllegalArgumentException("Template entity outside generation region");
            }
            float yaw = 0, pitch = 0;
            if (source.get("Rotation") instanceof List<?> angles && angles.size() == 2) {
                yaw = ((Number) angles.get(0)).floatValue();
                pitch = ((Number) angles.get(1)).floatValue();
            }
            if (!Float.isFinite(yaw) || !Float.isFinite(pitch) || Math.abs(pitch) > 90) {
                throw new IllegalArgumentException("Invalid template rotation");
            }
            float wrapped = yaw % 360;
            if (wrapped >= 180) wrapped -= 360;
            if (wrapped < -180) wrapped += 360;
            float mirrored = switch (mirror) {
                case LEFT_RIGHT -> 180 - wrapped;
                case FRONT_BACK -> -wrapped;
                default -> wrapped;
            };
            float rotated = turns == 0 ? yaw : wrapped + 90 * turns;
            var fields = new LinkedHashMap<String, Object>();
            fields.put("id", id);
            fields.put("Pos", List.of(x, y, z));
            fields.put("Rotation", List.of(rotated + (mirrored - yaw), pitch));
            fields.put("variant", variant(source.get("variant") instanceof String v ? v : "temperate"));
            if (source.get("Health") instanceof Number health) {
                float value = health.floatValue();
                if (!(value > 0 && value <= (id.endsWith(":chicken") ? 4 : 10))) {
                    throw new IllegalArgumentException("Invalid template health");
                }
                fields.put("Health", value);
            }
            if (source.get("Age") instanceof Integer age) {
                StructureEntity.validateAge(age);
                fields.put("Age", age);
            }
            for (String key : List.of("CustomNameVisible", "Silent", "Invulnerable", "NoAI",
                    "Glowing", "NoGravity", "PersistenceRequired", "CanPickUpLoot")) {
                if (source.get(key) instanceof Byte value) fields.put(key, (byte) (value == 0 ? 0 : 1));
            }
            Object name = source.get("CustomName");
            if (name instanceof Map<?, ?> component) name = component.get("text");
            if (name instanceof String text) {
                if (text.length() > 256) throw new IllegalArgumentException("Invalid template name");
                fields.put("CustomName", text);
            }
            if (source.get("Tags") instanceof List<?> tags) {
                if (tags.size() > 1024 || tags.stream().anyMatch(t -> !(t instanceof String s) || s.length() > 256)) {
                    throw new IllegalArgumentException("Invalid template tags");
                }
                fields.put("Tags", List.copyOf(tags));
            }
            var entity = McsStructureManager.TemplateEntity.of(Map.of("pos", fields.get("Pos"), "nbt", fields));
            if (entity == null) throw new IllegalArgumentException("Unregistered entity: " + id);
            pending.add(new Candidate(entity, fields));
        }
        return pending;
    }

    void commit(LimitedRegion region, List<Candidate> pending, Collection<EntityTransformer> filters) {
        for (var row : pending) {
            try (var candidate = StructureEntity.addition(row.entity, row.fields)) {
                var view = candidate.view();
                Location at = view.getLocation();
                boolean keep = true;
                for (var filter : filters) {
                    keep = filter.transform(region, at.getBlockX(), at.getBlockY(), at.getBlockZ(), view, keep);
                }
                if (!keep) continue;
                if (accepted.size() >= LIMIT) throw new IllegalArgumentException("Too many template entities");
                candidate.applyTo(row.fields);
                var state = StructureEntity.addition(row.entity, row.fields);
                accepted.add(new Added(state, state.view(), row.fields));
            }
        }
    }

    boolean export(String[] io) {
        if (accepted.isEmpty()) return false;
        var mobs = new ArrayList<Map<String, Object>>();
        for (var entry : accepted) {
            entry.state.applyTo(entry.fields);
            mobs.add(entry.fields);
        }
        byte[] raw = Nbt.write(Map.of("mobs", mobs));
        if (io.length < 3 || raw.length > 2 * 1024 * 1024) throw new IllegalArgumentException("Invalid entity output");
        io[2] = Nbt.toHex(raw);
        return true;
    }

    void clear() {
        for (var entry : accepted) entry.state.close();
        accepted.clear();
        for (var entry : pendingCreated.values()) entry.state.close();
        pendingCreated.clear();
    }
}
