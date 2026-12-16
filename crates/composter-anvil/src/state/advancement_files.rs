//! 26.3 PlayerAdvancements.Data: advancement id to progress, plus DataVersion.
//! Older MCS saves used advancements/ and could write "minecraft:other:id".
use super::{AnvilStateStorage, DATA_VERSION, MAX_FILE_BYTES, atomic_file, corrupt};
use composter_world::{
    StorageError,
    persist::{AdvancementProgress, AdvancementRecords},
};
use serde_json::{Map, Value};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// Normalise once, including the extra prefix from old MCS files.
fn short(id: &str) -> &str {
    let id = id.strip_prefix("minecraft:").unwrap_or(id);
    id.strip_prefix("minecraft:").unwrap_or(id)
}

fn valid_id(id: &str) -> bool {
    let (ns, path) = id.split_once(':').unwrap_or(("minecraft", id));
    let valid =
        |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.');
    !ns.is_empty()
        && !path.is_empty()
        && ns.bytes().all(valid)
        && path.bytes().all(|b| valid(b) || b == b'/')
}

fn qualified(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

// Keep the offset and original text. The game converts it for display.
fn valid_timestamp(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() != 25
        || !value.is_ascii()
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b' '
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b' '
        || !matches!(b[20], b'+' | b'-')
    {
        return false;
    }
    let number = |part: &str| {
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse::<u32>().ok())
            .flatten()
            .unwrap_or(u32::MAX)
    };
    let year = number(&value[..4]);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let last = match number(&value[5..7]) {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return false,
    };
    let zone = number(&value[21..23]);
    let minute = number(&value[23..25]);
    year <= 9999
        && (1..=last).contains(&number(&value[8..10]))
        && number(&value[11..13]) < 24
        && number(&value[14..16]) < 60
        && number(&value[17..19]) < 60
        && minute < 60
        && (zone < 18 || (zone == 18 && minute == 0))
}

fn document(path: &Path) -> Result<Option<Map<String, Value>>, StorageError> {
    let failure = |e| StorageError::io(format!("reading {}", path.display()), e);
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failure(e)),
    };
    let mut text = String::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(failure)?;
    if text.len() > MAX_FILE_BYTES {
        return Err(corrupt("advancement file too large"));
    }
    let mut root: Map<String, Value> = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| corrupt(format!("invalid advancement file {}: {e}", path.display())))?;
    if let Some(version) = root.remove("DataVersion")
        && !super::compatible_sidecar_version(&version)
    {
        return Err(corrupt("unsupported advancement DataVersion"));
    }
    let mut entries = Map::new();
    for (original, entry) in root {
        let id = short(&original);
        // AdvancementProgress.CODEC uses an optional empty criteria map.
        if !valid_id(id)
            || !entry.is_object()
            || entry.get("done").is_some_and(|d| !d.is_boolean())
            || entry.get("criteria").is_some_and(|v| {
                v.as_object().is_none_or(|criteria| {
                    criteria
                        .values()
                        .any(|t| !t.as_str().is_some_and(valid_timestamp))
                })
            })
        {
            return Err(corrupt("invalid advancement progress"));
        }
        if entries.insert(id.to_owned(), entry).is_some() {
            return Err(corrupt("duplicate advancement ids after normalisation"));
        }
    }
    Ok(Some(entries))
}

impl AnvilStateStorage {
    pub fn advancement_file(&self, uuid: Uuid) -> PathBuf {
        self.world_dir
            .join("players/advancements")
            .join(format!("{uuid}.json"))
    }

    fn advancement_document(&self, uuid: Uuid) -> Result<Option<Map<String, Value>>, StorageError> {
        if let Some(entries) = document(&self.advancement_file(uuid))? {
            return Ok(Some(entries));
        }
        document(
            &self
                .world_dir
                .join("advancements")
                .join(format!("{uuid}.json")),
        )
    }

    pub(super) fn read_advancements(&self, uuid: Uuid) -> AdvancementRecords {
        let entries = match self.advancement_document(uuid) {
            Ok(Some(entries)) => entries,
            Ok(None) => return AdvancementRecords::new(),
            Err(error) => {
                tracing::warn!(%uuid, %error, "advancement progress unavailable; keeping the original file");
                return AdvancementRecords::new();
            }
        };
        entries
            .into_iter()
            .map(|(id, mut value)| {
                let criteria = value
                    .get_mut("criteria")
                    .map(|v| {
                        serde_json::from_value(v.take()).expect("validated advancement criteria")
                    })
                    .unwrap_or_default();
                let done = value.get("done").and_then(Value::as_bool).unwrap_or(false);
                (id, AdvancementProgress { criteria, done })
            })
            .collect()
    }

    pub(super) fn write_advancements(
        &self,
        uuid: Uuid,
        progress: &AdvancementRecords,
    ) -> Result<(), StorageError> {
        let mut entries = match self.advancement_document(uuid)? {
            Some(entries) => entries,
            None if progress.values().all(|e| e.criteria.is_empty()) => return Ok(()),
            None => Map::new(),
        };
        let mut root = Map::new();
        // Unknown advancements remain in PlayerData. A removed criterion must
        // stay revoked, so merge metadata but replace the complete criteria map.
        for (id, entry) in progress {
            let id = short(id);
            if !valid_id(id) {
                return Err(corrupt("invalid advancement identifier"));
            }
            if entry.criteria.is_empty() {
                // Preserve opaque metadata of an already-empty record, but
                // never resurrect a formerly populated record after a revoke.
                if let Some(original) = entries.remove(id)
                    && original
                        .get("criteria")
                        .is_none_or(|v| v.as_object().is_some_and(Map::is_empty))
                {
                    root.insert(qualified(id), original);
                }
                continue;
            }
            if entry.criteria.values().any(|t| !valid_timestamp(t)) {
                return Err(corrupt("invalid advancement timestamp"));
            }
            let mut value = entries
                .remove(id)
                .unwrap_or_else(|| Value::Object(Map::new()));
            value["criteria"] = serde_json::json!(entry.criteria);
            value["done"] = entry.done.into();
            if root.insert(qualified(id), value).is_some() {
                return Err(corrupt("duplicate advancement ids"));
            }
        }
        root.insert("DataVersion".into(), DATA_VERSION.into());
        let path = self.advancement_file(uuid);
        let bytes = serde_json::to_vec_pretty(&root).map_err(|e| {
            StorageError::io(format!("encoding {}", path.display()), io::Error::other(e))
        })?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(corrupt("advancement file too large"));
        }
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)
            .map_err(|e| StorageError::io(format!("creating {}", dir.display()), e))?;
        let result = match &self.hook {
            Some(hook) => atomic_file::replace_with(&path, None, &bytes, hook.as_ref()),
            None => atomic_file::replace(&path, None, &bytes),
        };
        result.map_err(|e| StorageError::io(format!("writing {}", path.display()), e))
    }
}
