// Run with docs/parity/native.py. No network. Keys are ephemeral; only public
// keys, certificates and signed protocol test data are written out.
import com.google.gson.*;
import com.mojang.authlib.GameProfile;
import io.netty.buffer.Unpooled;
import java.nio.ByteBuffer;
import java.nio.file.*;
import java.security.*;
import java.security.spec.X509EncodedKeySpec;
import java.time.*;
import java.util.*;
import net.minecraft.SharedConstants;
import net.minecraft.commands.arguments.ArgumentSignatures;
import net.minecraft.gametest.framework.GameTestServer;
import net.minecraft.network.*;
import net.minecraft.network.chat.*;
import net.minecraft.network.codec.StreamCodec;
import net.minecraft.network.protocol.game.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.util.Signer;
import net.minecraft.util.SignatureValidator;
import net.minecraft.world.entity.player.ProfilePublicKey;
import net.minecraft.world.level.storage.LevelStorageSource;

public class ChatRelay {
    static final UUID alice = UUID.fromString("dc1beebc-c42a-4b90-81ea-38a663b8490c");
    static final UUID bob = UUID.fromString("32e92bee-c0e6-4306-8664-3b6c2ad3329d");
    static final Map<String, Object> vectors = new LinkedHashMap<>();

    static <T> void save(String name, StreamCodec<? super FriendlyByteBuf,T> codec, T packet) {
        var buf = new FriendlyByteBuf(Unpooled.buffer());
        try {
            codec.encode(buf, packet);
            byte[] data = new byte[buf.readableBytes()];
            buf.readBytes(data);
            vectors.put(name, Base64.getEncoder().encodeToString(data));
        } finally {
            buf.release();
        }
    }

    static class User {
        final UUID id;
        final LastSeenMessagesTracker seen = new LastSeenMessagesTracker(20);
        final LastSeenMessagesValidator history = new LastSeenMessagesValidator(20);
        SignedMessageChain.Encoder encoder;
        SignedMessageChain.Decoder decoder;
        User(UUID id) { this.id = id; }
        void issue(KeyPair issuer, String field, int epoch) throws Exception {
            var keys = KeyPairGenerator.getInstance("RSA");
            keys.initialize(2048);
            var key = keys.generateKeyPair();
            var session = UUID.randomUUID();
            var expiry = Instant.parse("2100-01-01T00:00:00Z").plusMillis(epoch);
            var proof = Signature.getInstance("SHA1withRSA");
            proof.initSign(issuer.getPrivate());
            proof.update(ByteBuffer.allocate(24).putLong(id.getMostSignificantBits())
                .putLong(id.getLeastSignificantBits()).putLong(expiry.toEpochMilli()).array());
            proof.update(key.getPublic().getEncoded());
            var cert = new ProfilePublicKey.Data(expiry, key.getPublic(), proof.sign());
            var trusted = ProfilePublicKey.createValidated(
                SignatureValidator.from(issuer.getPublic(), "SHA1withRSA"), id, cert);
            encoder = new SignedMessageChain(id, session).encoder(Signer.from(key.getPrivate(), "SHA256withRSA"));
            decoder = new SignedMessageChain(id, session).decoder(trusted);
            save(field, ServerboundChatSessionUpdatePacket.STREAM_CODEC,
                new ServerboundChatSessionUpdatePacket(new RemoteChatSession.Data(session, cert)));
        }
        MessageSignature send(int n, String text, boolean command) throws Exception {
            var time = Instant.ofEpochMilli(1800000000987L + n * 1000L);
            long salt = -500000030000000L + n;
            var update = seen.generateAndApplyUpdate();
            var body = new SignedMessageBody(text, time, salt, update.lastSeen());
            var sig = Objects.requireNonNull(encoder.pack(body));
            decoder.unpack(sig, new SignedMessageBody(text, time, salt, history.applyUpdate(update.update())));
            if (command) {
                var signatures = new ArgumentSignatures(List.of(new ArgumentSignatures.Entry("action", sig)));
                save("command", ServerboundChatCommandSignedPacket.STREAM_CODEC,
                    new ServerboundChatCommandSignedPacket("me " + text, time, salt, signatures, update.update()));
            } else {
                save("line" + n, ServerboundChatPacket.STREAM_CODEC,
                    new ServerboundChatPacket(text, time, salt, Optional.of(sig), update.update()));
            }
            return sig;
        }
        void receive(MessageSignature sig, boolean visible) {
            history.addPending(sig);
            seen.addPending(sig, visible);
        }
    }

    static void generate(Path out) throws Exception {
        var keys = KeyPairGenerator.getInstance("RSA");
        keys.initialize(4096);
        var issuer = keys.generateKeyPair();
        vectors.put("playerCertificateKeys", List.of(Map.of("publicKey",
            Base64.getEncoder().encodeToString(issuer.getPublic().getEncoded()))));
        var a = new User(alice);
        var b = new User(bob);
        a.issue(issuer, "alice", 0);
        b.issue(issuer, "bob", 0);
        var first = a.send(0, "alpha", false);
        a.receive(first, true);
        b.receive(first, true);
        var second = b.send(1, "beta", false);
        a.receive(second, true);
        b.receive(second, false);
        int offset = a.seen.getAndClearOffset();
        a.history.applyOffset(offset);
        save("ack", ServerboundChatAckPacket.STREAM_CODEC, new ServerboundChatAckPacket(offset));
        a.send(2, "waves", true); // consumes one link, but not published as a signed body
        var third = a.send(3, "gamma \u2603", false);
        a.receive(third, true);
        b.receive(third, true);
        b.issue(issuer, "bob2", 1); // renewal keeps Bob's recipient-local history
        b.send(4, "delta", false);
        Files.writeString(out, new GsonBuilder().disableHtmlEscaping().setPrettyPrinting().create().toJson(vectors) + "\n");
        System.out.println("Verified 3 certificates, 4 chat links and 1 command link, with distinct histories.");
    }

    // Decode and verify the actual clientbound packet bodies captured by the Rust
    // three-client loopback after frame decryption. World is always an isolated @world.
    static void verify(Path vectors, Path world, Path log) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var key = JsonParser.parseString(Files.readString(vectors)).getAsJsonObject()
            .getAsJsonArray("playerCertificateKeys").get(0).getAsJsonObject().get("publicKey").getAsString();
        var issuer = KeyFactory.getInstance("RSA").generatePublic(new X509EncodedKeySpec(Base64.getDecoder().decode(key)));
        var root = SignatureValidator.from(issuer, "SHA1withRSA");
        try (var access = LevelStorageSource.createDefault(world).createAccess("world")) {
            var server = GameTestServer.create(Thread.currentThread(), access,
                ServerPacksSource.createPackRepository(access), Optional.empty(), false, 1);
            var init = GameTestServer.class.getDeclaredMethod("initServer");
            init.setAccessible(true);
            init.invoke(server);
            int total = 0;
            for (String receiver : List.of("Alice", "Bob", "Late")) {
                Map<UUID, RemoteChatSession> sessions = new HashMap<>();
                Map<UUID, SignedMessageValidator> trust = new HashMap<>();
                var cache = MessageSignatureCache.createDefault();
                int index = 0, updates = 0;
                for (var line : Files.readAllLines(log)) {
                    var fields = line.split("\t");
                    if (!fields[0].equals(receiver)) continue;
                    var buf = new RegistryFriendlyByteBuf(Unpooled.wrappedBuffer(Base64.getDecoder().decode(fields[2])),
                        server.registryAccess());
                    try {
                        if (fields[1].equals("session")) {
                            var info = ClientboundPlayerInfoUpdatePacket.STREAM_CODEC.decode(buf);
                            var entry = info.entries().getFirst();
                            var uuid = entry.profileId();
                            var profile = new GameProfile(uuid, uuid.equals(alice) ? "Alice" : "Bob");
                            var session = entry.chatSession().validate(profile, root);
                            trust.put(uuid, session.createMessageValidator(Duration.ZERO));
                            sessions.put(uuid, session);
                            updates++;
                        } else {
                            var p = ClientboundPlayerChatPacket.STREAM_CODEC.decode(buf);
                            var id = p.sender();
                            var link = new SignedMessageLink(p.index(), id, sessions.get(id).sessionId());
                            var body = p.body().unpack(cache).orElseThrow();
                            var sig = p.signature().orElseThrow();
                            var msg = new PlayerChatMessage(link, sig, body, p.unsignedContent().orElse(null), p.filterMask());
                            if (p.globalIndex() != index++
                                || !msg.verify(sessions.get(id).profilePublicKey().createSignatureValidator())
                                || trust.get(id).updateAndValidate(msg) == null)
                                throw new AssertionError("bad signed chat");
                            cache.push(body, sig);
                            total++;
                        }
                        if (buf.isReadable()) throw new AssertionError("packet trailing bytes");
                    } finally { buf.release(); }
                }
                if (index != (receiver.equals("Late") ? 3 : 4) || updates != 3) throw new AssertionError("incomplete capture");
            }
            System.out.println("26.3: decoded and verified " + total + " chat packets and 9 session registrations.");
        }
    }

    public static void main(String[] args) {
        try {
            if (args.length == 1) generate(Path.of(args[0]));
            else verify(Path.of(args[0]), Path.of(args[1]), Path.of(args[2]));
        } catch (Throwable failure) {
            failure.printStackTrace(System.err);
            System.exit(1);
        }
        System.exit(0);
    }
}
