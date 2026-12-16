package dev.composter.bridge;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;

/**
 * The last line of a dynamic proxy whose handler answers every method of its interfaces: the interface's own default
 * method, otherwise an {@link AbstractMethodError} (what the JVM throws for a missing implementation). The proxy tests
 * ({@code ProxyCompletenessTest}) call every method of each proxy, so reaching this line means an API interface gained a
 * method the handler does not know.
 */
final class Unhandled {
    private Unhandled() {}

    /** An accessor the handler cannot map: a bug in the mapping, reported as the JVM reports a missing method. */
    static Object unsupported(Method m) {
        throw new AbstractMethodError(m.getDeclaringClass().getSimpleName() + "#" + m.getName() + " has no implementation in the bridge");
    }

    static Object call(Object proxy, Method m, Object[] args) throws Throwable {
        if (m.isDefault()) return InvocationHandler.invokeDefault(proxy, m, args);
        throw new AbstractMethodError(m.getDeclaringClass().getSimpleName() + "#" + m.getName() + " has no implementation in the bridge");
    }
}
