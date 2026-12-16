package dev.composter.bridge;

import java.awt.image.BufferedImage;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.util.Base64;

import javax.imageio.ImageIO;

import org.bukkit.util.CachedServerIcon;

/** A 64x64 server list icon, kept as the PNG bytes the status response carries ({@code data:image/png;base64,}). */
final class McsServerIcon implements CachedServerIcon {
    private final String data;

    private McsServerIcon(String data) {
        this.data = data;
    }

    /** {@code data:image/png;base64,...}: the form of the {@code favicon} field of the status response. */
    String data() {
        return data;
    }

    static McsServerIcon load(File file) throws IOException {
        if (file == null) throw new IllegalArgumentException("File cannot be null");
        if (!file.isFile()) throw new IllegalArgumentException(file + " is not a file");
        BufferedImage image = ImageIO.read(file);
        if (image == null) throw new IllegalArgumentException(file + " is not an image");
        return load(image);
    }

    static McsServerIcon load(BufferedImage image) throws IOException {
        if (image == null) throw new IllegalArgumentException("Image cannot be null");
        if (image.getWidth() != 64) throw new IllegalArgumentException("Must be 64 pixels wide");
        if (image.getHeight() != 64) throw new IllegalArgumentException("Must be 64 pixels high");
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        ImageIO.write(image, "PNG", out);
        return new McsServerIcon("data:image/png;base64," + Base64.getEncoder().encodeToString(out.toByteArray()));
    }
}
