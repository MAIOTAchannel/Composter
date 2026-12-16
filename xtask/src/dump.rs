//! `cargo xtask dump`: runs the real game code (after registry bootstrap) through
//! `xtask/java/Dump.java` and writes `.reference/java-26.3/dump/*.json`.
//!
//! Needs the official `server.jar` (bundler jar) at `.tools/server/server.jar`, or at the
//! path in the `COMPOSTER_SERVER_JAR` environment variable, and JDK 25 (`.tools/jdk-25` or
//! `JAVA_HOME`). The jar is unpacked to `.tools/server/ex` (git-ignored).

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{Result, read_text, workspace_root};

pub(crate) fn java_tool(root: &Path, name: &str) -> PathBuf {
    let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let local = root.join(".tools").join("jdk-25").join("bin").join(&exe);
    if local.is_file() {
        return local;
    }
    match std::env::var_os("JAVA_HOME") {
        Some(home) => Path::new(&home).join("bin").join(exe),
        None => PathBuf::from(name),
    }
}

pub(crate) fn run(cmd: &mut Command) -> Result<()> {
    let status = cmd
        .status()
        .map_err(|e| format!("cannot run {cmd:?}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "{} failed with {status}",
            cmd.get_program().to_string_lossy()
        ))
    }
}

/// Unpacks the bundler jar if needed and returns the JVM class path of the 26.3 server (path
/// separator included) plus the directory compiled xtask classes go to.
pub(crate) fn server_classpath(root: &Path) -> Result<(String, String, PathBuf)> {
    let jar = std::env::var_os("COMPOSTER_SERVER_JAR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".tools").join("server").join("server.jar"));
    if !jar.is_file() {
        return Err(format!(
            "server.jar not found at {}; download the official 26.3 server jar (see README)",
            jar.display()
        ));
    }
    let ex = root.join(".tools").join("server").join("ex");
    let libraries_list = ex.join("META-INF").join("libraries.list");
    if !libraries_list.is_file() {
        std::fs::create_dir_all(&ex).map_err(|e| e.to_string())?;
        run(Command::new(java_tool(root, "jar"))
            .current_dir(&ex)
            .arg("xf")
            .arg(&jar)
            .arg("META-INF"))?;
    }
    let mut classpath = Vec::new();
    // Format: `<sha256>\t<name>\t<path>`; the paths are relative to META-INF/libraries.
    for line in read_text(&ex.join("META-INF").join("versions.list"))?.lines() {
        if let Some(path) = line.split('\t').nth(2) {
            classpath.push(ex.join("META-INF").join("versions").join(path));
        }
    }
    for line in read_text(&libraries_list)?.lines() {
        if let Some(path) = line.split('\t').nth(2) {
            classpath.push(ex.join("META-INF").join("libraries").join(path));
        }
    }
    let sep = if cfg!(windows) { ";" } else { ":" };
    let cp = classpath
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(sep);
    let classes = ex.join("classes");
    std::fs::create_dir_all(&classes).map_err(|e| e.to_string())?;
    Ok((sep.to_string(), cp, classes))
}

/// Compiles `xtask/java/<class>.java` and runs it with `args` against the server class path.
pub(crate) fn run_java_tool(root: &Path, class: &str, args: &[&Path]) -> Result<()> {
    let (sep, cp, classes) = server_classpath(root)?;
    run(Command::new(java_tool(root, "javac"))
        .arg("-nowarn")
        .arg("-cp")
        .arg(&cp)
        .arg("-d")
        .arg(&classes)
        .arg(
            root.join("xtask")
                .join("java")
                .join(format!("{class}.java")),
        ))?;
    run(Command::new(java_tool(root, "java"))
        .arg("-cp")
        .arg(format!("{}{sep}{cp}", classes.to_string_lossy()))
        .arg(class)
        .args(args))
}

pub fn dump() -> Result<()> {
    let root = workspace_root();
    let out = root.join(".reference").join("java-26.3").join("dump");
    run_java_tool(&root, "Dump", &[&out])
}
