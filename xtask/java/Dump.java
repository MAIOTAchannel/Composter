// Dumps game facts that the official data generator reports do not contain, by running the
// real game code after registry bootstrap. Compiled and run by `cargo xtask dump`.
// Usage: java Dump <output dir>. Output is machine-readable JSON consumed by `cargo xtask gen-data`.
// Nothing here is shipped: only the numbers/names it writes end up in generated tables.

import com.google.gson.*;
import java.nio.file.*;
import java.util.*;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.entity.BlockEntityType;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.material.FluidState;
import net.minecraft.world.phys.AABB;

public class Dump {

    public static void main(String[] args) throws Exception {
        Path out = Paths.get(args[0]);
        Files.createDirectories(out);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        Gson gson = new GsonBuilder().disableHtmlEscaping().create();
        dumpBlocks(out, gson);
        dumpEntities(out, gson);
        dumpBlockClasses(out, gson);
        System.out.println("dump written to " + out);
    }

    static void dumpBlocks(Path out, Gson gson) throws Exception {
        List<BlockEntityType<?>> beTypes = new ArrayList<>();
        BuiltInRegistries.BLOCK_ENTITY_TYPE.forEach(beTypes::add);
        JsonArray blocks = new JsonArray();
        BuiltInRegistries.BLOCK.forEach(block -> {
            BlockState def = block.defaultBlockState();
            JsonObject b = new JsonObject();
            b.addProperty("name", BuiltInRegistries.BLOCK.getKey(block).toString());
            b.addProperty("loot_table", block.getLootTable().map(key -> key.identifier().toString()).orElse(""));
            b.addProperty("destroy", def.getDestroySpeed(EmptyBlockGetter.INSTANCE, BlockPos.ZERO));
            b.addProperty("blast", block.getExplosionResistance());
            b.addProperty("tool", def.requiresCorrectToolForDrops());
            b.addProperty("push_reaction", def.getPistonPushReaction().name());
            b.addProperty("item", BuiltInRegistries.ITEM.getKey(block.asItem()).toString());
            for (BlockEntityType<?> t : beTypes) {
                if (t.isValid(def)) {
                    b.addProperty("be", BuiltInRegistries.BLOCK_ENTITY_TYPE.getKey(t).toString());
                    break;
                }
            }
            blocks.add(b);
        });
        Files.writeString(out.resolve("blocks.json"), gson.toJson(blocks));

        int count = Block.BLOCK_STATE_REGISTRY.size();
        JsonArray states = new JsonArray();
        for (int id = 0; id < count; id++) {
            BlockState s = Block.BLOCK_STATE_REGISTRY.byId(id);
            JsonObject o = new JsonObject();
            o.addProperty("id", id);
            o.addProperty("block", BuiltInRegistries.BLOCK.getKey(s.getBlock()).toString());
            JsonObject props = new JsonObject();
            for (var p : s.getProperties()) {
                props.addProperty(p.getName(), s.getValue(p).toString().toLowerCase(Locale.ROOT));
            }
            o.add("props", props);
            JsonArray boxes = new JsonArray();
            for (AABB a : s.getCollisionShape(EmptyBlockGetter.INSTANCE, BlockPos.ZERO).toAabbs()) {
                boxes.add(a.minX);
                boxes.add(a.minY);
                boxes.add(a.minZ);
                boxes.add(a.maxX);
                boxes.add(a.maxY);
                boxes.add(a.maxZ);
            }
            o.add("boxes", boxes);
            o.addProperty("solid", s.isSolid());
            o.addProperty("full", s.isCollisionShapeFullBlock(EmptyBlockGetter.INSTANCE, BlockPos.ZERO));
            o.addProperty("replaceable", s.canBeReplaced());
            o.addProperty("redstone_conductor", s.isRedstoneConductor(EmptyBlockGetter.INSTANCE, BlockPos.ZERO));
            o.addProperty("signal_source", s.isSignalSource());
            o.addProperty("light", s.getLightEmission());
            o.addProperty("opacity", s.getLightDampening());
            o.addProperty("skylight", s.propagatesSkylightDown());
            FluidState f = s.getFluidState();
            o.addProperty("fluid", BuiltInRegistries.FLUID.getKey(f.getType()).toString());
            o.addProperty("fluid_level", f.isEmpty() ? 0 : f.getAmount());
            o.addProperty("fluid_source", !f.isEmpty() && f.isSource());
            states.add(o);
        }
        Files.writeString(out.resolve("block_states.json"), gson.toJson(states));
    }

    /** Java class chain of every block and the block-to-item links of block items (used by composter-blocks). */
    static void dumpBlockClasses(Path out, Gson gson) throws Exception {
        JsonArray blocks = new JsonArray();
        BuiltInRegistries.BLOCK.forEach(block -> {
            JsonObject b = new JsonObject();
            b.addProperty("name", BuiltInRegistries.BLOCK.getKey(block).toString());
            JsonArray chain = new JsonArray();
            // Most derived first; anonymous classes have no simple name and are skipped.
            for (Class<?> c = block.getClass(); c != null && c != Object.class; c = c.getSuperclass()) {
                if (!c.getSimpleName().isEmpty()) {
                    chain.add(c.getSimpleName());
                }
            }
            b.add("classes", chain);
            blocks.add(b);
        });
        JsonArray items = new JsonArray();
        for (net.minecraft.world.item.Item item : BuiltInRegistries.ITEM) {
            if (!(item instanceof net.minecraft.world.item.BlockItem bi)) {
                continue;
            }
            JsonObject o = new JsonObject();
            o.addProperty("item", BuiltInRegistries.ITEM.getKey(item).toString());
            o.addProperty("block", BuiltInRegistries.BLOCK.getKey(bi.getBlock()).toString());
            if (item instanceof net.minecraft.world.item.StandingAndWallBlockItem) {
                try {
                    var wall = net.minecraft.world.item.StandingAndWallBlockItem.class.getDeclaredField("wallBlock");
                    wall.setAccessible(true);
                    var att = net.minecraft.world.item.StandingAndWallBlockItem.class.getDeclaredField("attachmentDirection");
                    att.setAccessible(true);
                    o.addProperty("wall", BuiltInRegistries.BLOCK.getKey((Block) wall.get(item)).toString());
                    o.addProperty("attach", att.get(item).toString().toLowerCase(Locale.ROOT));
                } catch (ReflectiveOperationException e) {
                    throw new RuntimeException(e);
                }
            }
            items.add(o);
        }
        JsonObject root = new JsonObject();
        root.add("blocks", blocks);
        root.add("items", items);
        Files.writeString(out.resolve("block_classes.json"), gson.toJson(root));
    }

    static void dumpEntities(Path out, Gson gson) throws Exception {
        JsonArray arr = new JsonArray();
        for (EntityType<?> t : BuiltInRegistries.ENTITY_TYPE) {
            JsonObject o = new JsonObject();
            o.addProperty("name", BuiltInRegistries.ENTITY_TYPE.getKey(t).toString());
            o.addProperty("id", BuiltInRegistries.ENTITY_TYPE.getId(t));
            o.addProperty("width", t.getWidth());
            o.addProperty("height", t.getHeight());
            arr.add(o);
        }
        Files.writeString(out.resolve("entities.json"), gson.toJson(arr));
    }
}
