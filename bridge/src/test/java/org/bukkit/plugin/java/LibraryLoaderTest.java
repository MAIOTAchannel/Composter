package org.bukkit.plugin.java;

import static org.junit.jupiter.api.Assertions.*;

import java.io.StringReader;
import java.net.URLClassLoader;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.MessageDigest;
import java.util.HexFormat;
import java.util.jar.JarEntry;
import java.util.jar.JarOutputStream;
import java.util.logging.Logger;
import org.bukkit.plugin.PluginDescriptionFile;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

class LibraryLoaderTest {
    private static PluginDescriptionFile descriptor(String extra) throws Exception {
        return new PluginDescriptionFile(new StringReader(
                "name: Fixture\nmain: test.Example\nversion: 1.0\n" + extra));
    }

    private static void checksum(Path path) throws Exception {
        byte[] digest = MessageDigest.getInstance("SHA-1").digest(Files.readAllBytes(path));
        Files.writeString(path.resolveSibling(path.getFileName() + ".sha1"), HexFormat.of().formatHex(digest));
    }

    @Test
    void noLibrariesNeedsNoResolver() throws Exception {
        assertNull(new LibraryLoader(Logger.getAnonymousLogger()).createLoader(descriptor("")));
    }

    @Test
    void resolvesFromEmptyCacheAndRejectsCorruptDownload(@TempDir Path temp) throws Exception {
        Path repo = temp.resolve("repo");
        Path dir = Files.createDirectories(repo.resolve("example/demo/1.0"));
        Path pom = dir.resolve("demo-1.0.pom");
        Files.writeString(pom, "<project><modelVersion>4.0.0</modelVersion><groupId>example</groupId>"
                + "<artifactId>demo</artifactId><version>1.0</version></project>");
        checksum(pom);
        Path jar = dir.resolve("demo-1.0.jar");
        try (var stream = new JarOutputStream(Files.newOutputStream(jar))) {
            stream.putNextEntry(new JarEntry("composter-fixture.txt"));
            stream.write(42);
        }
        checksum(jar);
        var plugin = descriptor("libraries:\n  - example:demo:1.0\n");
        String url = repo.toUri().toString();
        var logger = Logger.getAnonymousLogger();
        var loader = new LibraryLoader(logger, temp.resolve("empty"), url);
        try (var child = (URLClassLoader) loader.createLoader(plugin);
             var resource = child.getResourceAsStream("composter-fixture.txt")) {
            assertNotNull(resource);
            assertEquals(42, resource.read());
        }

        Files.writeString(jar, "invalid replacement");
        var fresh = new LibraryLoader(logger, temp.resolve("fresh"), url);
        assertThrows(IllegalStateException.class, () -> fresh.createLoader(plugin));
    }
}
