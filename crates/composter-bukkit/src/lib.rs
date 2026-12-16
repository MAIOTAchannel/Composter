//! Runs Spigot/Bukkit plugins in an embedded JVM against the Rust core.
//!
//! [`BukkitExtension`] implements [`composter_core::extension::Extension`]. On the tick thread it
//! creates a JVM (loading `jvm.dll`/`libjvm.so` from the configured JDK at runtime, so there is
//! no link-time dependency on Java), boots the Java-side bridge (`bridge/`, our implementation
//! of the Bukkit API) and forwards ticks and events to it. The Java side reaches back into the
//! core through a handful of `native` methods; see [`scope`] for how that access is scoped.
//!
//! # Wiring
//!
//! ```no_run
//! use composter_bukkit::{BukkitConfig, BukkitExtension};
//! let config = BukkitConfig::new(
//!     "path/to/jdk-25",
//!     "bridge/target/composter-bridge.jar",
//!     "bridge/target/libs",
//!     "run/plugins",
//! );
//! if let Err(error) = config.validate() {
//!     eprintln!("plugins disabled: {error}"); // the server runs fine without plugins
//! } else {
//!     let extension = BukkitExtension::new(config);
//!     // hand `extension` to the core; it calls `on_start` on the tick thread
//!     # let _ = extension;
//! }
//! ```
//!
//! # Panics and exits
//!
//! A panic in core code reached from Java (through a native) is never swallowed by Java code: it
//! is re-raised on the Rust side at the `Extension` call boundary (see `natives.rs`), so the
//! core's catch disables the extension. If a plugin calls `System.exit`, a shutdown hook asks
//! the host to stop gracefully through [`BukkitConfig::on_jvm_exit`].
//!
//! A JVM can be created only once per process; a second [`BukkitExtension`] that starts after
//! the first one reports an error and stays disabled.

mod codec;
mod hooks;
mod jvm;
mod natives;
mod scope;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use composter_core::extension::{CoreApi, Event, Extension};

pub use scope::AccessError;

use crate::jvm::Jvm;

/// Why the plugin host is not available.
#[derive(Debug, thiserror::Error)]
pub enum BukkitError {
    #[error("Java runtime library not found at {0}")]
    JavaMissing(PathBuf),
    #[error("bridge jar not found at {0} (build it with bridge/build.ps1)")]
    BridgeJarMissing(PathBuf),
    #[error("bridge libraries directory not found at {0} (build it with bridge/build.ps1)")]
    LibsMissing(PathBuf),
    #[error("cannot read {0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("could not start the JVM: {0}")]
    JvmStart(String),
    #[error("JNI error: {0}")]
    Jni(String),
    #[error("the bridge failed to boot: {0}")]
    Boot(String),
}

/// Where to find Java, the bridge and the plugins.
#[derive(Clone)]
pub struct BukkitConfig {
    /// A JDK/JRE 25 directory (contains `bin/server/jvm.dll` on Windows).
    pub java_home: PathBuf,
    /// `composter-bridge.jar`.
    pub bridge_jar: PathBuf,
    /// Directory with the Bukkit API and its dependency jars (`bridge/target/libs`).
    pub libs_dir: PathBuf,
    /// Directory scanned for plugin jars; created if missing. Plugin data folders live here.
    pub plugins_dir: PathBuf,
    /// Extra JVM options, for example `-Xmx512m`.
    pub extra_jvm_args: Vec<String>,
    /// Called from a JVM shutdown hook when the JVM starts exiting without the host having
    /// asked for it (a plugin called `System.exit`). It should ask the server to stop and block
    /// until it has finished saving; the bridge waits for it at most 15 seconds (system property
    /// `mcs.exit.wait.ms` overrides that) and then lets the JVM, and with it the process, exit.
    ///
    /// Limits: it runs on a Java thread. If the plugin called `System.exit` on the tick thread
    /// itself, that thread is stuck inside the JVM and cannot save, so the callback can only
    /// time out. `Runtime.halt` runs no hooks and cannot be intercepted. `None` (the default)
    /// leaves a plugin's `System.exit` to end the process immediately without saving.
    pub on_jvm_exit: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl std::fmt::Debug for BukkitConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BukkitConfig")
            .field("java_home", &self.java_home)
            .field("bridge_jar", &self.bridge_jar)
            .field("libs_dir", &self.libs_dir)
            .field("plugins_dir", &self.plugins_dir)
            .field("extra_jvm_args", &self.extra_jvm_args)
            .field(
                "on_jvm_exit",
                &self.on_jvm_exit.as_ref().map(|_| "<callback>"),
            )
            .finish()
    }
}

impl BukkitConfig {
    pub fn new(
        java_home: impl Into<PathBuf>,
        bridge_jar: impl Into<PathBuf>,
        libs_dir: impl Into<PathBuf>,
        plugins_dir: impl Into<PathBuf>,
    ) -> Self {
        BukkitConfig {
            java_home: java_home.into(),
            bridge_jar: bridge_jar.into(),
            libs_dir: libs_dir.into(),
            plugins_dir: plugins_dir.into(),
            extra_jvm_args: Vec::new(),
            on_jvm_exit: None,
        }
    }

    /// Path of the JVM shared library inside `java_home`.
    pub fn jvm_library(&self) -> PathBuf {
        let (dir, file) = if cfg!(windows) {
            ("bin/server", "jvm.dll")
        } else if cfg!(target_os = "macos") {
            ("lib/server", "libjvm.dylib")
        } else {
            ("lib/server", "libjvm.so")
        };
        self.java_home.join(dir).join(file)
    }

    /// Checks that everything needed to start exists. Cheap; does not start Java.
    pub fn validate(&self) -> Result<(), BukkitError> {
        let library = self.jvm_library();
        if !library.is_file() {
            return Err(BukkitError::JavaMissing(library));
        }
        if !self.bridge_jar.is_file() {
            return Err(BukkitError::BridgeJarMissing(self.bridge_jar.clone()));
        }
        if !self.libs_dir.is_dir() {
            return Err(BukkitError::LibsMissing(self.libs_dir.clone()));
        }
        Ok(())
    }

    /// The JVM class path: the bridge jar followed by every jar in `libs_dir` (sorted).
    pub(crate) fn class_path(&self) -> Result<String, BukkitError> {
        let mut jars: Vec<PathBuf> = std::fs::read_dir(&self.libs_dir)
            .map_err(|e| BukkitError::Io(self.libs_dir.clone(), e))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("jar"))
            })
            .collect();
        jars.sort();
        let separator = if cfg!(windows) { ";" } else { ":" };
        let mut parts = vec![absolute(&self.bridge_jar)];
        parts.extend(jars.iter().map(|p| absolute(p)));
        Ok(parts.join(separator))
    }
}

fn absolute(path: &Path) -> String {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let text = path.to_string_lossy().into_owned();
    // Strip the verbatim prefix that canonicalised Windows paths carry; Java does not parse it.
    text.strip_prefix(r"\\?\")
        .map(str::to_owned)
        .unwrap_or(text)
}

/// The plugin host. Create it anywhere, hand it to the core; the JVM starts in `on_start`.
pub struct BukkitExtension {
    config: BukkitConfig,
    jvm: Option<Jvm>,
    hooks: Arc<hooks::BukkitHooks>,
    /// Which hot events have a plugin listener (`Extension::interest`); the bridge reports it every
    /// tick. Everything until the first tick, so no event of the startup is lost.
    interest: u32,
}

impl BukkitExtension {
    pub fn new(config: BukkitConfig) -> Self {
        BukkitExtension {
            config,
            jvm: None,
            hooks: Arc::new(hooks::BukkitHooks::new()),
            interest: composter_core::extension::interest::ALL,
        }
    }

    /// True once the JVM is up and the bridge booted (after `on_start`).
    pub fn is_running(&self) -> bool {
        self.jvm.is_some()
    }

    fn start(&mut self, api: &mut dyn CoreApi) -> Result<(), BukkitError> {
        self.config.validate()?;
        let config = self.config.clone();
        let jvm = scope::enter(api, || Jvm::start(&config))
            .map_err(|e| BukkitError::Jni(e.to_string()))??;
        match jvm.hook_target() {
            Ok(target) => self.hooks.ready(target),
            Err(error) => {
                tracing::warn!("connection events are disabled: {error}");
                self.hooks.unavailable();
            }
        }
        self.jvm = Some(jvm);
        Ok(())
    }

    fn dispatch(&mut self, api: &mut dyn CoreApi, event: &mut Event) -> Result<(), BukkitError> {
        let Some(jvm) = &self.jvm else { return Ok(()) };
        scope::enter(api, || jvm.dispatch_event(event))
            .map_err(|e| BukkitError::Jni(e.to_string()))?
    }
}

impl Extension for BukkitExtension {
    fn on_start(&mut self, api: &mut dyn CoreApi) {
        match self.start(api) {
            Ok(()) => tracing::info!("plugin host started"),
            Err(error) => {
                tracing::warn!("plugins are disabled: {error}");
                self.hooks.unavailable();
            }
        }
    }

    fn structure_hooks(&self) -> Option<Arc<dyn composter_world::StructureHooks>> {
        self.jvm.as_ref().map(|_| self.hooks.clone() as Arc<dyn composter_world::StructureHooks>)
    }

    fn connection_hooks(&self) -> Option<Arc<dyn composter_core::extension::ConnectionHooks>> {
        Some(Arc::clone(&self.hooks) as Arc<dyn composter_core::extension::ConnectionHooks>)
    }

    fn on_tick(&mut self, api: &mut dyn CoreApi) {
        let Some(jvm) = &self.jvm else { return };
        let result = scope::enter(api, || jvm.tick());
        match result {
            Ok(Ok(mask)) if mask >= 0 => self.interest = mask as u32,
            Ok(Ok(_)) => {}
            Ok(Err(error)) => report("tick", Ok(Err(error))),
            Err(error) => report("tick", Err(error)),
        }
    }

    fn interest(&self) -> u32 {
        self.interest
    }

    fn on_event(&mut self, api: &mut dyn CoreApi, event: &mut Event) {
        let result = self.dispatch(api, event);
        if let Err(error) = result {
            tracing::error!("plugin host could not deliver an event: {error}");
        }
    }

    fn on_shutdown(&mut self, api: &mut dyn CoreApi) {
        let Some(jvm) = &self.jvm else { return };
        self.hooks.unavailable();
        let result = scope::enter(api, || jvm.call_void(jni::jni_str!("shutdown")));
        report("shutdown", result);
    }
}

fn report(what: &str, result: Result<Result<(), BukkitError>, AccessError>) {
    match result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::error!("plugin host {what} failed: {error}"),
        Err(error) => tracing::error!("plugin host {what} skipped: {error}"),
    }
}
