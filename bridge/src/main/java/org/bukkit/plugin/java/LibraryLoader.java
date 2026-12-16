package org.bukkit.plugin.java;

import java.net.MalformedURLException;
import java.net.URL;
import java.net.URLClassLoader;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.logging.Logger;
import org.bukkit.plugin.PluginDescriptionFile;
import org.eclipse.aether.artifact.DefaultArtifact;
import org.eclipse.aether.collection.CollectRequest;
import org.eclipse.aether.graph.Dependency;
import org.eclipse.aether.repository.RemoteRepository;
import org.eclipse.aether.repository.RepositoryPolicy;
import org.eclipse.aether.resolution.DependencyRequest;
import org.eclipse.aether.resolution.DependencyResolutionException;
import org.apache.maven.repository.supplier.RepositorySystemSupplier;
import org.apache.maven.repository.supplier.SessionBuilderSupplier;
import org.eclipse.aether.util.artifact.JavaScopes;

/**
 * Spigot 26.3 calls this package-private class from JavaPluginLoader. The bridge
 * precedes spigot-api on the JVM class path, replacing its Resolver 1 bootstrap.
 */
final class LibraryLoader {
    private final Logger logger;
    private final Path cache;
    private final RemoteRepository central;

    public LibraryLoader(Logger logger) {
        this(logger, Path.of("libraries"), System.getProperty(
                "org.bukkit.plugin.java.LibraryLoader.centralURL", "https://repo.maven.apache.org/maven2"));
    }

    LibraryLoader(Logger logger, Path cache, String url) {
        this.logger = logger;
        this.cache = cache;
        this.central = new RemoteRepository.Builder("central", "default", url).build();
    }

    public ClassLoader createLoader(PluginDescriptionFile plugin) {
        if (plugin.getLibraries().isEmpty()) {
            return null;
        }
        logger.info(() -> "Loading libraries for " + plugin.getName());
        var urls = new ArrayList<URL>();
        try (var system = new RepositorySystemSupplier().get();
             var session = new SessionBuilderSupplier(system).get()
                     .setSystemProperties(System.getProperties())
                     .setChecksumPolicy(RepositoryPolicy.CHECKSUM_POLICY_FAIL)
                     .withLocalRepositoryBaseDirectories(cache)
                     .build()) {
            var request = new CollectRequest();
            request.setRepositories(system.newResolutionRepositories(session, List.of(central)));
            for (String coordinate : plugin.getLibraries()) {
                request.addDependency(new Dependency(new DefaultArtifact(coordinate), JavaScopes.RUNTIME));
            }
            var result = system.resolveDependencies(session, new DependencyRequest(request, null));
            for (var artifact : result.getArtifactResults()) {
                urls.add(artifact.getArtifact().getPath().toUri().toURL());
            }
        } catch (DependencyResolutionException | MalformedURLException failure) {
            throw new IllegalStateException("Cannot load libraries for " + plugin.getName(), failure);
        }
        return new URLClassLoader(urls.toArray(URL[]::new), LibraryLoader.class.getClassLoader());
    }
}
