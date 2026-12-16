package dev.composter.bridge;

import java.io.PrintWriter;
import java.io.StringWriter;
import java.util.logging.Handler;
import java.util.logging.Level;
import java.util.logging.LogRecord;
import java.util.logging.Logger;

/** Forwards {@code java.util.logging} records to the Rust side ({@code tracing}). Thread-safe. */
final class LogRelay extends Handler {
    private static final java.util.logging.Formatter FORMATTER = new java.util.logging.SimpleFormatter();

    static void install() {
        Logger root = Logger.getLogger("");
        for (Handler h : root.getHandlers()) root.removeHandler(h);
        root.addHandler(new LogRelay());
        root.setLevel(Level.INFO);
    }

    @Override
    public void publish(LogRecord record) {
        if (record == null || !isLoggable(record)) return;
        try {
            StringBuilder text = new StringBuilder(FORMATTER.formatMessage(record));
            Throwable thrown = record.getThrown();
            if (thrown != null) {
                StringWriter sw = new StringWriter();
                thrown.printStackTrace(new PrintWriter(sw));
                text.append('\n').append(sw.toString().stripTrailing());
            }
            Natives.log(level(record.getLevel()), text.toString());
        } catch (Throwable ignored) {
            // Logging must never throw into plugin code (also covers "natives not registered").
        }
    }

    private static int level(Level l) {
        int v = l.intValue();
        if (v >= Level.SEVERE.intValue()) return 5;
        if (v >= Level.WARNING.intValue()) return 4;
        if (v >= Level.INFO.intValue()) return 3;
        if (v >= Level.FINE.intValue()) return 2;
        return 1;
    }

    @Override
    public void flush() {}

    @Override
    public void close() {}
}
