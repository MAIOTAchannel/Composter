// Usage after `cargo xtask dump`:
// java -cp <unpacked server and libraries> xtask/java/RecipeBookDump.java <scratch dir> <output>
// Run with the pinned 26.3 jar. The private server does not bind a network listener.
import java.io.DataOutputStream;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Optional;
import java.util.Set;
import java.util.TreeMap;
import java.util.stream.Collectors;
import io.netty.buffer.Unpooled;
import net.minecraft.SharedConstants;
import net.minecraft.core.Holder;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.resources.ResourceKey;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.RegistryFriendlyByteBuf;
import net.minecraft.network.protocol.game.ClientboundUpdateRecipesPacket;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.item.crafting.display.RecipeDisplayEntry;
import net.minecraft.world.item.Item;
import net.minecraft.world.item.crafting.RecipePropertySet;
import net.minecraft.world.level.storage.LevelStorageSource;

public class RecipeBookDump {
    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        if (!SharedConstants.getCurrentVersion().name().equals("26.3")) throw new IllegalArgumentException("Expected 26.3");
        Bootstrap.bootStrap();
        try (var access = LevelStorageSource.createDefault(Path.of(args[0])).createAccess("world");
             var out = new DataOutputStream(Files.newOutputStream(Path.of(args[1])))) {
            var server = GameTestServer.create(Thread.currentThread(), access,
                ServerPacksSource.createPackRepository(access), Optional.empty(), false, 1);
            var init = GameTestServer.class.getDeclaredMethod("initServer");
            init.setAccessible(true);
            if (!Boolean.TRUE.equals(init.invoke(server))) throw new IllegalStateException("test server init");
            var manager = server.getRecipeManager();
            var registries = server.registryAccess();
            var buf = new RegistryFriendlyByteBuf(Unpooled.buffer(), registries);
            var properties = new TreeMap<ResourceKey<RecipePropertySet>, RecipePropertySet>(
                Comparator.comparing(key -> key.identifier().toString()));
            var itemsField = RecipePropertySet.class.getDeclaredField("items");
            itemsField.setAccessible(true);
            var constructor = RecipePropertySet.class.getDeclaredConstructor(Set.class);
            constructor.setAccessible(true);
            for (var property : manager.getSynchronizedItemProperties().entrySet()) {
                @SuppressWarnings("unchecked")
                var items = (Set<Holder<Item>>) itemsField.get(property.getValue());
                var sortedItems = items.stream()
                    .sorted(Comparator.comparingInt(holder -> BuiltInRegistries.ITEM.getId(holder.value())))
                    .collect(Collectors.toCollection(LinkedHashSet::new));
                properties.put(property.getKey(), constructor.newInstance(sortedItems));
            }
            ClientboundUpdateRecipesPacket.STREAM_CODEC.encode(buf,
                new ClientboundUpdateRecipesPacket(properties, manager.getSynchronizedStonecutterRecipes()));
            out.writeBytes("MCSB");
            out.writeByte(1);
            writeBuffer(out, buf);
            var entries = new TreeMap<String, List<RecipeDisplayEntry>>();
            for (var recipe : manager.getLearnableRecipes()) {
                var displays = new ArrayList<RecipeDisplayEntry>();
                manager.listDisplaysForRecipe(recipe.id(), displays::add);
                entries.put(recipe.id().identifier().toString(), displays);
            }
            out.writeInt(entries.size());
            int count = 0;
            for (var entry : entries.entrySet()) {
                out.writeUTF(entry.getKey());
                out.writeShort(entry.getValue().size());
                for (var display : entry.getValue()) {
                    out.writeInt(display.id().index());
                    RecipeDisplayEntry.STREAM_CODEC.encode(buf, display);
                    writeBuffer(out, buf);
                    count++;
                }
            }
            System.out.println(entries.size() + " learnable recipes, " + count + " displays");
            buf.release();
        }
        System.exit(0);
    }

    static void writeBuffer(DataOutputStream out, RegistryFriendlyByteBuf buf) throws IOException {
        out.writeInt(buf.readableBytes());
        buf.readBytes(out, buf.readableBytes());
        buf.clear();
    }
}
