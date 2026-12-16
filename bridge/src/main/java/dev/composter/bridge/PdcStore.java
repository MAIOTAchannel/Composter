package dev.composter.bridge;

import java.io.File;
import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.logging.Level;

/**
 * The persistent data containers of worlds and chunks, kept in {@code composter-bridge-pdc.nbt} in the server directory
 * (one compound per container, written atomically on every world save and at shutdown; empty ones are dropped).
 */
final class PdcStore {
    private final File file;
    private final Map<String, Object> root;

    @SuppressWarnings("unchecked")
    PdcStore(File serverDir) {
        this.file = new File(serverDir, "composter-bridge-pdc.nbt").exists() || !new File(serverDir, "mcs-bridge-pdc.nbt").exists()
                ? new File(serverDir, "composter-bridge-pdc.nbt") : new File(serverDir, "mcs-bridge-pdc.nbt");
        Map<String, Object> loaded = new LinkedHashMap<>();
        if (file.isFile()) {
            try {
                loaded = new LinkedHashMap<>(Nbt.read(Files.readAllBytes(file.toPath())));
            } catch (IOException | RuntimeException e) {
                Bridge.server().getLogger().log(Level.WARNING, "Could not read " + file + ": " + e.getMessage());
            }
        }
        for (Map.Entry<String, Object> e : loaded.entrySet()) {
            if (e.getValue() instanceof Map<?, ?> m) e.setValue(new LinkedHashMap<>((Map<String, Object>) m));
        }
        this.root = loaded;
    }

    /** The container for {@code key} ({@code world:0}, {@code chunk:0:3:-2}); edits show up in the next save. */
    @SuppressWarnings("unchecked")
    synchronized McsPdc container(String key) {
        return new McsPdc((Map<String, Object>) root.computeIfAbsent(key, k -> new LinkedHashMap<String, Object>()));
    }

    /** Drops the container of {@code key} (it is not written again); false when there was none. */
    synchronized boolean remove(String key) {
        return root.remove(key) != null;
    }

    /** True when a non-empty container is kept for {@code key}. */
    synchronized boolean has(String key) {
        return root.get(key) instanceof Map<?, ?> m && !m.isEmpty();
    }

    synchronized void save() {
        root.values().removeIf(v -> v instanceof Map<?, ?> m && m.isEmpty());
        try {
            file.getParentFile().mkdirs();
            File tmp = new File(file.getParentFile(), file.getName() + ".tmp");
            if (root.isEmpty() && !file.exists()) return;
            Files.write(tmp.toPath(), Nbt.write(root));
            Files.move(tmp.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING);
        } catch (IOException e) {
            Bridge.server().getLogger().log(Level.WARNING, "Could not write " + file + ": " + e.getMessage());
        }
    }
}
