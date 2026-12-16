import java.lang.reflect.Field;
import java.lang.reflect.Modifier;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import net.minecraft.SharedConstants;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.network.syncher.EntityDataAccessor;
import net.minecraft.network.syncher.EntityDataSerializers;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.entity.EntityEvent;
import net.minecraft.world.entity.Pose;

/**
 * Dumps synched entity data accessors (declaring class, field, id, serializer id) for every
 * entity type's class hierarchy, plus serializer, pose, entity event, menu and entity type ids.
 * Output: one TSV with rows `kind \t ...` (see xtask/src/entity_data.rs).
 */
class EntityDataDump {
    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        if (!SharedConstants.getCurrentVersion().name().equals("26.3")) {
            throw new IllegalStateException("Expected Java 26.3");
        }
        List<String> out = new ArrayList<>();
        for (Field f : EntityDataSerializers.class.getDeclaredFields()) {
            if (Modifier.isStatic(f.getModifiers()) && Modifier.isPublic(f.getModifiers())
                && net.minecraft.network.syncher.EntityDataSerializer.class.isAssignableFrom(f.getType())) {
                var s = (net.minecraft.network.syncher.EntityDataSerializer<?>) f.get(null);
                out.add("serializer\t" + f.getName() + "\t" + EntityDataSerializers.getSerializedId(s));
            }
        }
        for (Pose p : Pose.values()) {
            out.add("pose\t" + p.name() + "\t" + p.ordinal());
        }
        for (Field f : EntityEvent.class.getDeclaredFields()) {
            if (Modifier.isStatic(f.getModifiers()) && f.getType() == byte.class) {
                out.add("event\t" + f.getName() + "\t" + f.getByte(null));
            }
        }
        for (var m : BuiltInRegistries.MENU) {
            var key = BuiltInRegistries.MENU.getKey(m);
            out.add("menu\t" + key.getPath() + "\t" + BuiltInRegistries.MENU.getId(m));
        }
        var fields = new java.util.HashMap<net.minecraft.world.entity.EntityType<?>, Field>();
        for (Field f : net.minecraft.world.entity.EntityTypes.class.getDeclaredFields()) {
            if (Modifier.isStatic(f.getModifiers()) && f.getType() == net.minecraft.world.entity.EntityType.class) {
                fields.put((net.minecraft.world.entity.EntityType<?>) f.get(null), f);
            }
        }
        for (var t : BuiltInRegistries.ENTITY_TYPE) {
            var key = BuiltInRegistries.ENTITY_TYPE.getKey(t);
            out.add("entity_type\t" + key.getPath() + "\t" + BuiltInRegistries.ENTITY_TYPE.getId(t));
            Class<?> c = null;
            try {
                var field = fields.get(t);
                var arg = ((java.lang.reflect.ParameterizedType) field.getGenericType()).getActualTypeArguments()[0];
                c = arg instanceof Class<?> k0 ? k0 : (Class<?>) ((java.lang.reflect.ParameterizedType) arg).getRawType();
            } catch (Throwable e) {
                System.err.println("NOCLASS " + key + " " + e);
                continue;
            }
            var chain = new ArrayList<Class<?>>();
            for (; c != null && c != Object.class; c = c.getSuperclass()) {
                chain.add(0, c);
            }
            for (Class<?> k : chain) {
                var rows = new ArrayList<String>();
                for (Field f : k.getDeclaredFields()) {
                    if (Modifier.isStatic(f.getModifiers()) && f.getType() == EntityDataAccessor.class) {
                        f.setAccessible(true);
                        var a = (EntityDataAccessor<?>) f.get(null);
                        rows.add("data\t" + key.getPath() + "\t" + k.getSimpleName() + "\t" + f.getName()
                            + "\t" + a.id() + "\t" + EntityDataSerializers.getSerializedId(a.serializer()));
                    }
                }
                rows.sort((x, y) -> Integer.compare(Integer.parseInt(x.split("\t")[4]), Integer.parseInt(y.split("\t")[4])));
                out.addAll(rows);
            }
        }
        Files.write(Path.of(args[0]), out);
    }
}
