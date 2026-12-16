//! `cargo xtask check-anvil <mode> <args...>`: runs `xtask/java/VanillaCheck.java` with the
//! official server jar on the class path (registries bootstrapped, **no server started**) to
//! parse files written by `composter-anvil` with the game's own codecs, or to write reference files
//! with them. Modes: `items <file>`, `chunk <region file> <x> <z>`, `entities <entity region file> <x> <z>`, `player <file>`,
//! `level <world dir>`, `ops <file>`, `write <output dir>`; see the Java file for details.
//!
//! Needs the same setup as `cargo xtask dump` (server jar at `.tools/server/server.jar`, JDK 25).

use std::path::PathBuf;
use std::process::Command;

use crate::dump::{java_tool, run as run_command};
use crate::{Result, read_text, workspace_root};

pub fn run(args: &[String]) -> Result<()> {
    if args.is_empty() {
        return Err(
            "usage: cargo xtask check-anvil <items|chunk|entities|player|level|ops|write> <args...>"
                .to_string(),
        );
    }
    run_vanilla_tool("VanillaCheck", args)
}

pub fn recipes(args: &[String]) -> Result<()> {
    if args.len() != 2 {
        return Err("usage: cargo xtask dump-recipe-book <scratch directory> <output path>".into());
    }
    run_vanilla_tool("RecipeBookDump", args)
}

fn run_vanilla_tool(main_class: &str, args: &[String]) -> Result<()> {
    let root = workspace_root();
    let ex = root.join(".tools").join("server").join("ex");
    let libraries_list = ex.join("META-INF").join("libraries.list");
    if !libraries_list.is_file() {
        return Err(format!(
            "{} not found; run `cargo xtask dump` once to unpack the server jar",
            libraries_list.display()
        ));
    }
    let mut classpath: Vec<PathBuf> = Vec::new();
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
    let classes = ex.join("check-classes").join(main_class);
    std::fs::create_dir_all(&classes).map_err(|e| e.to_string())?;
    run_command(
        Command::new(java_tool(&root, "javac"))
            .arg("-nowarn")
            .arg("-cp")
            .arg(&cp)
            .arg("-d")
            .arg(&classes)
            .arg(
                root.join("xtask")
                    .join("java")
                    .join(format!("{main_class}.java")),
            ),
    )?;
    run_command(
        Command::new(java_tool(&root, "java"))
            .arg("-cp")
            .arg(format!("{}{sep}{cp}", classes.to_string_lossy()))
            .arg(main_class)
            .args(args),
    )
}
