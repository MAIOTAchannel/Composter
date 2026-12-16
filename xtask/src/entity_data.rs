//! `cargo xtask gen-entity-data`: runs the real game classes through
//! `xtask/java/EntityDataDump.java` and writes
//!
//! - `crates/composter-data/data/entity_data.tsv` (facts: synched entity data accessors per entity type
//!   class chain, `EntityDataSerializers`/`Pose`/`EntityEvent`/menu/entity type ids), and
//! - `crates/composter-java-protocol/src/generated/entity_data.rs` (constants derived from the table).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::{Result, read_text, workspace_root, write_file};

fn snake(name: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = name.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev_lower = i > 0 && !chars[i - 1].is_ascii_uppercase() && chars[i - 1] != '_';
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            let prev_upper = i > 0 && chars[i - 1].is_ascii_uppercase();
            if i > 0 && (prev_lower || (prev_upper && next_lower)) {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else if *c == '$' {
            out.push('_');
        } else {
            out.push(*c);
        }
    }
    out
}

struct Accessor {
    class: String,
    field: String,
    id: i32,
    serializer: i32,
}

pub fn generate() -> Result<()> {
    let root = workspace_root();
    let tsv = root
        .join("crates")
        .join("composter-data")
        .join("data")
        .join("entity_data.tsv");
    crate::dump::run_java_tool(&root, "EntityDataDump", &[&tsv])?;
    // The JVM writes a deterministic but registry-ordered file; normalise line endings only.
    let text = read_text(&tsv)?.replace("\r\n", "\n");
    write_file(&tsv, &text)?;

    let mut serializers: Vec<(String, i32)> = Vec::new();
    let mut poses: Vec<(String, i32)> = Vec::new();
    let mut events: Vec<(String, i32)> = Vec::new();
    let mut menus: Vec<(String, i32)> = Vec::new();
    let mut types: Vec<(String, i32)> = Vec::new();
    // class -> field -> accessor (deduplicated across entity types)
    let mut classes: BTreeMap<String, BTreeMap<String, Accessor>> = BTreeMap::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        let int = |i: usize| -> Result<i32> {
            cols.get(i)
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| format!("entity_data.tsv: bad line {line:?}"))
        };
        match cols[0] {
            "serializer" => serializers.push((cols[1].to_string(), int(2)?)),
            "pose" => poses.push((cols[1].to_string(), int(2)?)),
            "event" => events.push((cols[1].to_string(), int(2)?)),
            "menu" => menus.push((cols[1].to_string(), int(2)?)),
            "data" => {
                let entry = Accessor {
                    class: cols[2].to_string(),
                    field: cols[3].to_string(),
                    id: int(4)?,
                    serializer: int(5)?,
                };
                let fields = classes.entry(entry.class.clone()).or_default();
                if let Some(old) = fields.get(&entry.field) {
                    if old.id != entry.id || old.serializer != entry.serializer {
                        return Err(format!(
                            "{}.{} has conflicting ids ({}/{} vs {}/{})",
                            entry.class,
                            entry.field,
                            old.id,
                            old.serializer,
                            entry.id,
                            entry.serializer
                        ));
                    }
                } else {
                    fields.insert(entry.field.clone(), entry);
                }
            }
            "entity_type" => types.push((cols[1].to_string(), int(2)?)),
            other => return Err(format!("entity_data.tsv: unknown row kind {other}")),
        }
    }

    let mut out = String::new();
    out.push_str(
        "//! Synched entity data ids and related enums of the reference game classes.\n//!\n\
         //! Generated from `crates/composter-data/data/entity_data.tsv` by `cargo xtask gen-entity-data`.\n\n",
    );
    let section = |out: &mut String, name: &str, doc: &str, ty: &str, rows: &[(String, i32)]| {
        writeln!(out, "/// {doc}\npub mod {name} {{").unwrap();
        for (n, v) in rows {
            writeln!(out, "    pub const {}: {ty} = {v};", n.to_uppercase()).unwrap();
        }
        out.push_str("}\n\n");
    };
    section(
        &mut out,
        "serializer",
        "`EntityDataSerializers` ids.",
        "i32",
        &serializers,
    );
    section(&mut out, "pose", "`Pose` ordinals.", "i32", &poses);
    section(&mut out, "event", "`EntityEvent` byte ids.", "i8", &events);
    section(
        &mut out,
        "menu",
        "`minecraft:menu` registry ids.",
        "i32",
        &menus,
    );
    section(
        &mut out,
        "entity_type",
        "`minecraft:entity_type` registry ids.",
        "i32",
        &types,
    );
    out.push_str(
        "/// Static `EntityDataAccessor` ids per declaring class (`<FIELD>` is the index, \
         `<FIELD>_SERIALIZER` its serializer id).\npub mod accessor {\n",
    );
    for (class, fields) in &classes {
        writeln!(out, "    pub mod {} {{", snake(class)).unwrap();
        for a in fields.values() {
            let n = a.field.to_uppercase();
            writeln!(out, "        pub const {n}: u8 = {};", a.id).unwrap();
            writeln!(
                out,
                "        pub const {n}_SERIALIZER: i32 = {};",
                a.serializer
            )
            .unwrap();
        }
        out.push_str("    }\n");
    }
    out.push_str("}\n\n");
    out.push_str(
        "/// Every accessor as `(declaring class, field, index, serializer id)`.\n\
         pub const ALL: &[(&str, &str, u8, i32)] = &[\n",
    );
    for (class, fields) in &classes {
        for a in fields.values() {
            writeln!(
                out,
                "    (\"{class}\", \"{}\", {}, {}),",
                a.field, a.id, a.serializer
            )
            .unwrap();
        }
    }
    out.push_str("];\n");
    let path = root
        .join("crates")
        .join("composter-java-protocol")
        .join("src")
        .join("generated")
        .join("entity_data.rs");
    write_file(&path, &out)?;
    println!("wrote {} and {}", tsv.display(), path.display());
    Ok(())
}
