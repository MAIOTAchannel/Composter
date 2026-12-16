package dev.composter.bridge;

/**
 * Thrown by a native method when the Rust core panicked while serving it. It is an {@link Error}
 * so ordinary {@code catch (Exception)} blocks let it through; bridge code that catches
 * {@link Throwable} rethrows it. Plugins (or Bukkit API code) may still swallow it, which does not
 * help: the Rust side keeps the panic and re-raises it once the outermost call returns, and every
 * further native call on that thread throws this error again until then.
 */
final class HostPanic extends Error {
    private static final long serialVersionUID = 1L;

    HostPanic(String message) {
        super(message, null, false, false);
    }
}
