// Local 26.3 oracle; only creates new fixture directories, never edits an existing world.
// write A; MCS check_forced_tickets upgrade A; rewrite A B; MCS check_forced_tickets verify B.
import com.mojang.datafixers.DataFixUtils;
import java.nio.file.Files;
import java.nio.file.Path;
import net.minecraft.SharedConstants;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtAccounter;
import net.minecraft.nbt.NbtIo;
import net.minecraft.nbt.NbtOps;
import net.minecraft.server.Bootstrap;
import net.minecraft.util.datafix.DataFixTypes;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.TicketStorage;

public final class VanillaForcedVersions {
    private static final int CURRENT = 5023;

    private static CompoundTag encode(TicketStorage tickets, int version) {
        var root = new CompoundTag();
        root.putInt("DataVersion", version);
        root.put("data", TicketStorage.CODEC.encodeStart(NbtOps.INSTANCE, tickets).getOrThrow());
        root.putString("example:note", "keep");
        return root;
    }

    private static TicketStorage check(CompoundTag root, ChunkPos... positions) {
        var fixer = DataFixers.getDataFixer();
        int version = root.getInt("DataVersion").orElseThrow();
        var fixed = DataFixTypes.SAVED_DATA_FORCED_CHUNKS.updateToCurrentVersion(fixer, root.copy(), version);
        if (!fixed.equals(root) || !root.getStringOr("example:note", "").equals("keep"))
            throw new AssertionError("changed " + root);
        var tickets = TicketStorage.CODEC.parse(NbtOps.INSTANCE,
                fixed.getCompound("data").orElseThrow()).getOrThrow();
        tickets.activateAllDeactivatedTickets();
        var chunks = tickets.getForceLoadedChunks();
        if (chunks.size() != positions.length) throw new AssertionError(root);
        for (var pos : positions) if (!chunks.contains(pos.pack())) throw new AssertionError(pos);
        System.out.println(root);
        return tickets;
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var fixer = DataFixers.getDataFixer();
        var schema = fixer.getSchema(DataFixUtils.makeKey(CURRENT));
        if (SharedConstants.getCurrentVersion().dataVersion().version() != CURRENT
                || schema.getVersionKey() != DataFixUtils.makeKey(5016)) throw new AssertionError("schema");
        var pos = new ChunkPos(-5, 8);
        var sample = new TicketStorage();
        sample.updateChunkForced(pos, true);
        for (int version = 5016; version <= CURRENT; version++) {
            if (fixer.getSchema(DataFixUtils.makeKey(version)) != schema) throw new AssertionError(version);
            var active = check(encode(sample, version), pos);
            if (!active.updateChunkForced(pos, false)) throw new AssertionError("remove failed");
            check(encode(active, version));
        }
        if (args.length == 0) return;
        boolean rewrite = args[0].equals("rewrite") && args.length == 3;
        if (!rewrite && !(args[0].equals("write") && args.length == 2)) throw new IllegalArgumentException();
        Path out = Files.createDirectory(Path.of(args[rewrite ? 2 : 1]));
        if (!rewrite) Files.createFile(out.resolve(".forced-oracle"));
        int i = 0;
        for (var dim : new String[]{"overworld", "the_nether", "the_end"}) {
            var first = new ChunkPos(-8 - i, 6);
            var second = new ChunkPos(7 + i, -5);
            var file = Path.of("dimensions/minecraft", dim, "data/minecraft/chunk_tickets.dat");
            var tickets = new TicketStorage();
            if (rewrite) {
                var root = NbtIo.readCompressed(Path.of(args[1]).resolve(file), NbtAccounter.create(1 << 20));
                if (root.getIntOr("DataVersion", -1) != CURRENT) throw new AssertionError("version");
                tickets = check(root, first, second);
                if (!tickets.updateChunkForced(first, false)) throw new AssertionError("remove");
            } else {
                tickets.updateChunkForced(first, true);
            }
            Files.createDirectories(out.resolve(file).getParent());
            NbtIo.writeCompressed(encode(tickets, rewrite ? CURRENT : 5016 + 3 * i), out.resolve(file));
            i++;
        }
    }
}
