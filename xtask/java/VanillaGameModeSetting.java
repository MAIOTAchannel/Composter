// Compile with the same Java 26.3 classpath as VanillaCheck. In-memory only.
import java.util.Properties;
import net.minecraft.SharedConstants;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.dedicated.DedicatedServerProperties;

public final class VanillaGameModeSetting {
    private static void expect(String gamemode, String... values) {
        for (String value : values) {
            Properties props = new Properties();
            if (value != null) props.setProperty("gamemode", value);
            String actual = new DedicatedServerProperties(props).gameMode.get().getSerializedName();
            String label = value == null ? "(absent)" : value.replace("\uff13", "U+FF13").replace("\u0662", "U+0662");
            if (!actual.equals(gamemode)) throw new AssertionError(label + " -> " + actual);
            System.out.printf("%s -> %s%n", label, actual);
        }
    }

    public static void main(String[] args) {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        expect("survival", null, "survival", "0", "-1", "4", "5", "6", "7", "-2147483648", "2147483647");
        expect("creative", "creative", "1", "+1", "001");
        expect("adventure", "adventure", "2", "\u0662");
        expect("spectator", "spectator", "3", "\uff13");
    }
}
