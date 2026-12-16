//! `cargo xtask gen-worldgen [datagen-dir]`: packs the vanilla worldgen JSON (noise
//! settings, density functions, noises, biomes, features, ...) into one deflated JSON
//! object at `crates/composter-worldgen/data/worldgen.bin`, and the multi-noise biome parameter
//! lists (the `biome_parameters` reports: the data pack only names the presets) into
//! `crates/composter-worldgen/data/biome_parameters.bin`.
//!
//! The JSON comes from the official data generator
//! (`java -DbundlerMainClass=net.minecraft.data.Main -jar server.jar --server --reports --output <dir>`),
//! which is run automatically (using `.tools/jdk-25` and `.tools/server/server.jar`) when no
//! directory is given.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::{Result, read_json, workspace_root, write_bytes};

fn collect(dir: &Path, base: &Path, out: &mut BTreeMap<String, Value>) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok())
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, base, out)?;
        } else if path.extension().is_some_and(|e| e == "json") {
            let rel = path
                .strip_prefix(base)
                .map_err(|e| e.to_string())?
                .with_extension("");
            let key = rel.to_string_lossy().replace('\\', "/");
            out.insert(key, read_json(&path)?);
        }
    }
    Ok(())
}

pub fn generate(args: &[String]) -> Result<()> {
    let root = workspace_root();
    let dir: PathBuf = match args.first() {
        Some(d) => PathBuf::from(d),
        None => {
            let out = std::env::temp_dir().join("composter-worldgen-datagen");
            let java = root.join(".tools/jdk-25/bin/java");
            let jar = root.join(".tools/server/server.jar");
            let status = Command::new(&java)
                .arg("-DbundlerMainClass=net.minecraft.data.Main")
                .arg("-jar")
                .arg(&jar)
                .arg("--server")
                .arg("--reports")
                .arg("--output")
                .arg(&out)
                .current_dir(std::env::temp_dir())
                .status()
                .map_err(|e| format!("cannot run {}: {e}", java.display()))?;
            if !status.success() {
                return Err("data generator failed".into());
            }
            out
        }
    };
    let base = dir.join("data").join("minecraft");
    let mut map = BTreeMap::new();
    collect(&base.join("worldgen"), &base, &mut map)?;
    for tag in ["tags/block", "tags/worldgen"] {
        let p = base.join(tag);
        if p.is_dir() {
            collect(&p, &base, &mut map)?;
        }
    }
    let json = serde_json::to_vec(&Value::Object(map.into_iter().collect()))
        .map_err(|e| e.to_string())?;
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    enc.write_all(&json).map_err(|e| e.to_string())?;
    let packed = enc.finish().map_err(|e| e.to_string())?;
    let out = root.join("crates/composter-worldgen/data");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    write_bytes(&out.join("worldgen.bin"), &packed)?;
    println!(
        "worldgen.bin: {} bytes (json {} bytes)",
        packed.len(),
        json.len()
    );
    let params = pack_biome_parameters(&dir.join("reports").join("biome_parameters"))?;
    write_bytes(&out.join("biome_parameters.bin"), &params)?;
    println!("biome_parameters.bin: {} bytes", params.len());
    Ok(())
}

/// `Climate.quantizeCoord`: `(long)(coord * 10000.0F)`, in `f32`.
fn quantize(v: &Value) -> Result<i32> {
    let f = v.as_f64().ok_or_else(|| format!("expected a number, got {v}"))? as f32;
    Ok((f * 10000.0f32) as i32)
}

/// A `Climate.Parameter` encoded either as one number (`min == max`) or `[min, max]`.
fn parameter(v: &Value) -> Result<[i32; 2]> {
    match v {
        Value::Array(a) if a.len() == 2 => Ok([quantize(&a[0])?, quantize(&a[1])?]),
        other => {
            let q = quantize(other)?;
            Ok([q, q])
        }
    }
}

fn push_str(out: &mut Vec<u8>, s: &str) -> Result<()> {
    let len = u8::try_from(s.len()).map_err(|_| format!("name too long: {s}"))?;
    out.push(len);
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

/// Packs `reports/biome_parameters/minecraft/*.json` (sorted by preset name, entry order
/// kept, since the vanilla R-tree build depends on it) as deflated little-endian records:
/// `"MCSBP1"`, preset count `u8`, then per preset its name, biome name table (`u16` count),
/// `u32` entry count and per entry a `u16` biome index plus 13 quantised `i32`
/// (temperature, humidity, continentalness, erosion, depth, weirdness min/max, offset).
fn pack_biome_parameters(dir: &Path) -> Result<Vec<u8>> {
    const AXES: [&str; 6] = [
        "temperature",
        "humidity",
        "continentalness",
        "erosion",
        "depth",
        "weirdness",
    ];
    let base = dir.join("minecraft");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&base)
        .map_err(|e| {
            format!(
                "cannot read {} (run the data generator with --reports): {e}",
                base.display()
            )
        })?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    let mut raw = b"MCSBP1".to_vec();
    raw.push(u8::try_from(files.len()).map_err(|_| "too many presets")?);
    for path in files {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("bad preset file name")?
            .to_string();
        let json = read_json(&path)?;
        let entries = json["biomes"]
            .as_array()
            .ok_or_else(|| format!("{}: missing biomes", path.display()))?;
        let mut names: Vec<String> = Vec::new();
        let mut body = Vec::new();
        for e in entries {
            let biome = e["biome"].as_str().ok_or("entry without biome")?;
            let idx = match names.iter().position(|n| n == biome) {
                Some(i) => i,
                None => {
                    names.push(biome.to_string());
                    names.len() - 1
                }
            };
            body.extend_from_slice(&(idx as u16).to_le_bytes());
            let p = &e["parameters"];
            for axis in AXES {
                for q in parameter(&p[axis])? {
                    body.extend_from_slice(&q.to_le_bytes());
                }
            }
            body.extend_from_slice(&quantize(&p["offset"])?.to_le_bytes());
        }
        push_str(&mut raw, &name)?;
        raw.extend_from_slice(&(names.len() as u16).to_le_bytes());
        for n in &names {
            push_str(&mut raw, n)?;
        }
        raw.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        raw.extend_from_slice(&body);
    }
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    enc.write_all(&raw).map_err(|e| e.to_string())?;
    enc.finish().map_err(|e| e.to_string())
}
