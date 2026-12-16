//! Developer tool: writes `bridge/src/main/resources/composter-blocks.tsv` from the reference
//! `blocks.json` (git-ignored game data). The output contains only block names and state IDs.
//!
//! ```text
//! cargo run -p composter-bukkit --features gen --bin gen-blocks -- [blocks.json] [out.tsv]
//! ```
//!
//! Format: `name<TAB>first_state_id<TAB>last_state_id<TAB>default_state_id`, sorted by
//! `first_state_id`. State IDs of one block are contiguous.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut args = std::env::args().skip(1);
    let input = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".reference/java-26.3/reports/blocks.json"));
    let output = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("bridge/src/main/resources/composter-blocks.tsv"));
    match run(&input, &output) {
        Ok(count) => {
            eprintln!("wrote {count} blocks to {}", output.display());
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("gen-blocks: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(input: &std::path::Path, output: &std::path::Path) -> Result<usize, String> {
    let text = std::fs::read_to_string(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let blocks = json.as_object().ok_or("top level is not an object")?;
    let mut rows: Vec<(u64, u64, u64, &str)> = Vec::new();
    for (name, block) in blocks {
        let states = block["states"]
            .as_array()
            .ok_or_else(|| format!("{name}: no states"))?;
        let mut first = u64::MAX;
        let mut last = 0;
        let mut default = None;
        for state in states {
            let id = state["id"]
                .as_u64()
                .ok_or_else(|| format!("{name}: state without id"))?;
            first = first.min(id);
            last = last.max(id);
            if state["default"].as_bool() == Some(true) {
                default = Some(id);
            }
        }
        if last - first + 1 != states.len() as u64 {
            return Err(format!("{name}: state ids are not contiguous"));
        }
        let default = default.ok_or_else(|| format!("{name}: no default state"))?;
        rows.push((
            first,
            last,
            default,
            name.strip_prefix("minecraft:").unwrap_or(name),
        ));
    }
    rows.sort();
    let mut out = String::new();
    for (first, last, default, name) in &rows {
        writeln!(out, "{name}\t{first}\t{last}\t{default}").unwrap();
    }
    if let Some(dir) = output.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(output, out).map_err(|e| format!("{}: {e}", output.display()))?;
    Ok(rows.len())
}
