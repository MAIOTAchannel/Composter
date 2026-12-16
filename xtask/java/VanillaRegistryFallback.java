import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.util.HashMap;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HexFormat;
import java.util.Optional;
import java.util.Set;
import java.security.MessageDigest;
import io.netty.buffer.Unpooled;
import net.minecraft.SharedConstants;
import net.minecraft.core.RegistrySynchronization;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.nbt.NbtOps;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.configuration.ClientboundRegistryDataPacket;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.world.level.storage.LevelStorageSource;

// Generate an administrator-local fallback from an existing, verified 26.3 installation.
// Use native.py with @world and a NEW file. Never package the generated cache.
public class VanillaRegistryFallback {
    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        try (var access = LevelStorageSource.createDefault(Path.of(args[0])).createAccess("world")) {
            var server = GameTestServer.create(Thread.currentThread(), access,
                ServerPacksSource.createPackRepository(access), Optional.empty(), false, 1);
            var init = GameTestServer.class.getDeclaredMethod("initServer");
            init.setAccessible(true);
            init.invoke(server);
            var layers = server.registries();
            var context = layers.compositeAccess().createSerializationContext(NbtOps.INSTANCE);
            var packets = new ArrayList<ClientboundRegistryDataPacket>();
            RegistrySynchronization.packRegistries(context, layers.getAccessFrom(RegistryLayer.WORLD),
                Set.of(), (key, entries) -> packets.add(new ClientboundRegistryDataPacket(key, entries)));
            packets.sort(Comparator.comparing(p -> p.registry().identifier().toString()));
            if (args.length == 3 && "verify".equals(Path.of(args[2]).getFileName().toString())) {
                // native.py resolves all non-world arguments as absolute paths.
                var remaining = new HashMap<String, ClientboundRegistryDataPacket>();
                for (var packet : packets) remaining.put(packet.registry().identifier().toString(), packet);
                try (var in = new DataInputStream(Files.newInputStream(Path.of(args[1])))) {
                    if (!"MCSREG777".equals(new String(in.readNBytes(9), java.nio.charset.StandardCharsets.US_ASCII))
                            || in.readInt() != packets.size()) throw new AssertionError("header");
                    for (int n = 0; n < packets.size(); ++n) {
                        int length = in.readInt();
                        if (length <= 0 || length > 1048576) throw new AssertionError("length");
                        var buf = new FriendlyByteBuf(Unpooled.wrappedBuffer(in.readNBytes(length)));
                        try {
                            var decoded = ClientboundRegistryDataPacket.STREAM_CODEC.decode(buf);
                            var wanted = remaining.remove(decoded.registry().identifier().toString());
                            if (buf.isReadable() || !decoded.equals(wanted)) {
                                throw new AssertionError("mismatch " + decoded.registry().identifier());
                            }
                        } finally {
                            buf.release();
                        }
                    }
                    if (in.read() != -1 || !remaining.isEmpty()) throw new AssertionError("extra or missing");
                }
                System.out.println("Verified " + packets.size() + " full registry packets against 26.3.");
            } else try (var out = new DataOutputStream(Files.newOutputStream(Path.of(args[1]),
                    StandardOpenOption.CREATE_NEW))) {
                out.writeBytes("MCSREG777");
                out.writeInt(packets.size());
                for (var packet : packets) {
                    var buf = new FriendlyByteBuf(Unpooled.buffer());
                    try {
                        ClientboundRegistryDataPacket.STREAM_CODEC.encode(buf, packet);
                        byte[] data = new byte[buf.readableBytes()];
                        buf.readBytes(data);
                        out.writeInt(data.length);
                        out.write(data);
                        System.out.println(packet.registry().identifier() + " " + data.length + " "
                            + HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(data)));
                    } finally {
                        buf.release();
                    }
                }
            }
        } catch (Throwable failure) {
            failure.printStackTrace(System.err);
            System.exit(1);
        }
        System.exit(0);
    }
}
