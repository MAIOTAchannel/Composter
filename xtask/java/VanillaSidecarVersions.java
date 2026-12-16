// Run on the same 26.3 classpath as VanillaCheck. No world files are opened.
// These are the payloads passed to DFU after the wrapper removes DataVersion.
import com.google.gson.JsonParser;
import com.mojang.datafixers.DataFixUtils;
import com.mojang.serialization.Dynamic;
import com.mojang.serialization.JsonOps;
import net.minecraft.SharedConstants;
import net.minecraft.server.Bootstrap;
import net.minecraft.util.datafix.DataFixTypes;
import net.minecraft.util.datafix.DataFixers;

public final class VanillaSidecarVersions {
    private static void check(DataFixTypes type, String json, int version) {
        var original = JsonParser.parseString(json);
        var updated = type.updateToCurrentVersion(DataFixers.getDataFixer(),
                new Dynamic<>(JsonOps.INSTANCE, original.deepCopy()), version);
        if (!original.equals(updated.getValue())) {
            throw new AssertionError(type + " from " + version + ": " + updated.getValue());
        }
    }

    public static void main(String[] args) {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        var fixer = DataFixers.getDataFixer();
        int current = SharedConstants.getCurrentVersion().dataVersion().version();
        if (current != 5023) throw new AssertionError("not Java 26.3");
        var schema = fixer.getSchema(DataFixUtils.makeKey(current));
        if (schema.getVersionKey() != DataFixUtils.makeKey(5016)) {
            throw new AssertionError("recheck the migration window");
        }
        for (int from = 5016; from < current; from++) {
            if (fixer.getSchema(DataFixUtils.makeKey(from)) != schema) {
                throw new AssertionError("different schema " + from);
            }
            check(DataFixTypes.STATS, """
                    {"stats":{"minecraft:custom":{"minecraft:jump":7},"minecraft:mined":{"minecraft:stone":13},
                    "example:quests":{"example:completed":3}},"example:metadata":{"keep":[1,2]}}
                    """, from);
            check(DataFixTypes.ADVANCEMENTS, """
                    {"minecraft:story/root":{"criteria":{"crafting_table":"2026-12-14 04:50:18 +0900"},"done":true},
                    "example:story/start":{"criteria":{"example_step":"2026-12-14 04:50:18 +0900"},
                    "done":true,"example:metadata":{"keep":[1,2]}}}
                    """, from);
            System.out.printf("%d -> %d: same DFU schema, STATS and ADVANCEMENTS unchanged%n", from, current);
        }
    }
}
