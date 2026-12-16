// Compile with the same Java 26.3 classpath as VanillaCheck. In-memory only.
import java.util.Properties;
import net.minecraft.SharedConstants;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.dedicated.DedicatedServerProperties;

public final class VanillaDifficultySetting {
    private static void expect(String difficulty, String... values) {
        for (String value : values) {
            Properties props = new Properties();
            if (value != null) props.setProperty("difficulty", value);
            String actual = new DedicatedServerProperties(props).difficulty.get().getSerializedName();
            String label = value == null ? "(absent)" : value.replace("\uff13", "U+FF13").replace("\u0662", "U+0662");
            if (!actual.equals(difficulty)) throw new AssertionError(label + " -> " + actual);
            System.out.printf("%s -> %s%n", label, actual);
        }
    }

    public static void main(String[] args) {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        expect("peaceful", "peaceful", "0", "4", "-4", "-2147483648");
        expect("easy", null, "easy", "1", "5", "-3");
        expect("normal", "normal", "2", "6", "-2", "-\u0662");
        expect("hard", "hard", "3", "7", "-1", "+3", "003", "\uff13", "2147483647");
    }
}
