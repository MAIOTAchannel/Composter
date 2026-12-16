// Run via docs/parity/native.py against the locally unpacked official 26.3 server.
// Writes public test vectors only. Both private keys are ephemeral and never leave this process.
import com.google.gson.GsonBuilder;
import io.netty.buffer.Unpooled;
import java.nio.ByteBuffer;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.*;
import java.time.Instant;
import java.util.*;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.chat.*;
import net.minecraft.network.codec.StreamCodec;
import net.minecraft.network.protocol.game.*;
import net.minecraft.commands.arguments.ArgumentSignatures;
import net.minecraft.util.Signer;
import net.minecraft.util.SignatureValidator;
import net.minecraft.world.entity.player.ProfilePublicKey;

public class ChatSignatures {
    static final UUID player = UUID.fromString("dc1beebc-c42a-4b90-81ea-38a663b8490c");
    static final Instant time = Instant.ofEpochMilli(1800000000987L);
    static final long salt = -6543210000045678L;
    static final LastSeenMessages history = LastSeenMessages.EMPTY;
    static final LastSeenMessages.Update ack = new LastSeenMessages.Update(0, new BitSet(), history.computeChecksum());

    static <T> String wire(StreamCodec<? super FriendlyByteBuf, T> codec, T packet) {
        var buf = new FriendlyByteBuf(Unpooled.buffer());
        try {
            codec.encode(buf, packet);
            byte[] bytes = new byte[buf.readableBytes()];
            buf.readBytes(bytes);
            return Base64.getEncoder().encodeToString(bytes);
        } finally {
            buf.release();
        }
    }

    public static void main(String[] args) throws Exception {
        var keys = KeyPairGenerator.getInstance("RSA");
        keys.initialize(4096); // MinecraftServicesKeyInfo.keyBitCount()
        var issuer = keys.generateKeyPair();
        keys.initialize(2048);
        var entries = new LinkedHashMap<String,Object>();
        entries.put("player", player.toString());
        entries.put("playerCertificateKeys", List.of(Map.of("publicKey",
            Base64.getEncoder().encodeToString(issuer.getPublic().getEncoded()))));
        for (int n = 0; n < 2; n++) {
            var key = keys.generateKeyPair();
            var session = UUID.randomUUID();
            var expiry = Instant.parse("2100-01-01T00:00:00Z").plusMillis(n);
            byte[] der = key.getPublic().getEncoded();
            var proof = Signature.getInstance("SHA1withRSA");
            proof.initSign(issuer.getPrivate());
            proof.update(ByteBuffer.allocate(24).putLong(player.getMostSignificantBits())
                .putLong(player.getLeastSignificantBits()).putLong(expiry.toEpochMilli()).array());
            proof.update(der);
            var cert = new ProfilePublicKey.Data(expiry, key.getPublic(), proof.sign());
            var trusted = ProfilePublicKey.createValidated(
                SignatureValidator.from(issuer.getPublic(), "SHA1withRSA"), player, cert);
            var encoder = new SignedMessageChain(player, session).encoder(
                Signer.from(key.getPrivate(), "SHA256withRSA"));
            var decoder = new SignedMessageChain(player, session).decoder(trusted);
            entries.put("session" + n, wire(ServerboundChatSessionUpdatePacket.STREAM_CODEC,
                new ServerboundChatSessionUpdatePacket(new RemoteChatSession.Data(session, cert))));
            int index = 0;
            for (String text : List.of("テスト🌐", "hello  everyone", "last", "private text", "test reason")) {
                var body = new SignedMessageBody(text, time, salt, history);
                var sig = Objects.requireNonNull(encoder.pack(body));
                decoder.unpack(sig, body);
                if (index == 1 || index == 3 || index == 4) {
                    String name = index == 1 ? "action" : index == 3 ? "message" : "reason";
                    String prefix = index == 1 ? "me " : index == 3 ? "msg ChatTester " : "kick ChatTester ";
                    var signed = new ArgumentSignatures(List.of(new ArgumentSignatures.Entry(name, sig)));
                    entries.put(name, wire(ServerboundChatCommandSignedPacket.STREAM_CODEC,
                        new ServerboundChatCommandSignedPacket(prefix + text, time, salt, signed, ack)));
                } else {
                    entries.put("chat" + n + "_" + index, wire(ServerboundChatPacket.STREAM_CODEC,
                        new ServerboundChatPacket(text, time, salt, Optional.of(sig), ack)));
                }
                index++;
                if (n == 1) break;
            }
        }
        Files.writeString(Path.of(args[0]), new GsonBuilder().disableHtmlEscaping().setPrettyPrinting()
            .create().toJson(entries) + "\n");
        System.out.println("Validated 2 profile certificates and 6 links with the official Java decoder.");
    }
}
