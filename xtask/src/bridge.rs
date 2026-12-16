//! `cargo xtask build-bridge [--out <dir>]`: builds the Bukkit bridge with `bridge/build.ps1`
//! and copies `composter-bridge.jar` and `libs/` into `<dir>/bridge/` (default `run/`), so that
//! `cargo run -p composter-server` from `<dir>` finds them with the default `server.toml`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{Result, workspace_root};

pub fn build(args: &[String]) -> Result<()> {
    let root = workspace_root();
    let out = parse_out(args, &root)?;

    let status = if cfg!(windows) {
        let jdk = root.join(".tools").join("jdk-25");
        if !jdk.join("bin").is_dir() {
            return Err(format!(
                "JDK 25 not found at {} (the bridge is built with the repository-local JDK; see bridge/README.md)",
                jdk.display()
            ));
        }
        let script = root.join("bridge").join("build.ps1");
        if !script.is_file() {
            return Err(format!("{} not found", script.display()));
        }
        Command::new("pwsh")
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(&script)
            .arg("-SkipTestPlugin")
            .status()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    "`pwsh` (PowerShell 7) was not found on PATH; it is needed to run bridge/build.ps1"
                        .to_string()
                } else {
                    format!("cannot run pwsh: {e}")
                }
            })?
    } else {
        let script = root.join("bridge").join("build.sh");
        if !script.is_file() {
            return Err(format!("{} not found", script.display()));
        }
        Command::new("sh")
            .arg(&script)
            .arg("--skip-test-plugin")
            .status()
            .map_err(|e| format!("cannot run sh {}: {e}", script.display()))?
    };
    if !status.success() {
        return Err(format!("bridge build script failed ({status})"));
    }

    let target = root.join("bridge").join("target");
    let jar = target.join("composter-bridge.jar");
    let libs = target.join("libs");
    if !jar.is_file() || !libs.is_dir() {
        return Err(format!(
            "the build did not produce {} and {}",
            jar.display(),
            libs.display()
        ));
    }

    let dest = out.join("bridge");
    let dest_libs = dest.join("libs");
    fs::create_dir_all(&dest).map_err(|e| format!("cannot create {}: {e}", dest.display()))?;
    // Replace libs wholesale so jars of an older API version do not linger on the class path.
    if dest_libs.exists() {
        fs::remove_dir_all(&dest_libs)
            .map_err(|e| format!("cannot clear {}: {e}", dest_libs.display()))?;
    }
    fs::create_dir_all(&dest_libs)
        .map_err(|e| format!("cannot create {}: {e}", dest_libs.display()))?;
    copy(&jar, &dest.join("composter-bridge.jar"))?;
    let mut count = 0;
    for entry in fs::read_dir(&libs).map_err(|e| format!("cannot read {}: {e}", libs.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_file() {
            let name = path.file_name().expect("a file has a name");
            copy(&path, &dest_libs.join(name))?;
            count += 1;
        }
    }
    println!(
        "copied composter-bridge.jar and {count} libraries to {}",
        dest.display()
    );
    println!(
        "next: put plugin jars into {} and run the server from {}",
        out.join("plugins").display(),
        out.display()
    );
    Ok(())
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("cannot copy {} to {}: {e}", from.display(), to.display()))
}

/// The `--out` directory (relative paths are relative to the workspace root; default `run`).
fn parse_out(args: &[String], root: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::from("run");
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => match args.next() {
                Some(dir) => out = PathBuf::from(dir),
                None => return Err("--out needs a directory".to_string()),
            },
            other => {
                return Err(format!(
                    "unknown argument `{other}`; usage: cargo xtask build-bridge [--out <dir>]"
                ));
            }
        }
    }
    Ok(if out.is_absolute() {
        out
    } else {
        root.join(out)
    })
}
