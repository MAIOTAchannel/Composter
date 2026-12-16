//! Java 26.3 LevelResource.PLAYER_STATS_DIR. An older MCS world used stats/
//! directly. Prefer the official file even if it is unreadable; never replace
//! damaged data by an empty counter or silently fall back to an older snapshot.
use super::{AnvilStateStorage, DATA_VERSION, MAX_FILE_BYTES, atomic_file, corrupt};
use composter_world::{StorageError, persist::Statistics};
use serde_json::{Map, Value};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use uuid::Uuid;

fn document(path: &Path) -> Result<Option<Value>, StorageError> {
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
        return Err(corrupt("statistics file too large"));
    }
    let root: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| corrupt(format!("invalid statistics file {}: {e}", path.display())))?;
    // Older MCS Bukkit writes could omit DataVersion.
    if let Some(version) = root.get("DataVersion")
        && !super::compatible_sidecar_version(version)
    {
        return Err(corrupt("unsupported statistics DataVersion"));
    }
    let groups = root
        .get("stats")
        .and_then(Value::as_object)
        .ok_or_else(|| corrupt("invalid statistics: expected stats object"))?;
    for group in groups.values() {
        let counts = group
            .as_object()
            .ok_or_else(|| corrupt("invalid statistic group"))?;
        for count in counts.values() {
            if count.as_i64().and_then(|n| i32::try_from(n).ok()).is_none() {
                return Err(corrupt("invalid statistic count"));
            }
        }
    }
    Ok(Some(root))
}

impl AnvilStateStorage {
    /// Official destination. The old path is read only when this file is absent.
    pub fn stats_file(&self, uuid: Uuid) -> PathBuf {
        self.world_dir
            .join("players/stats")
            .join(format!("{uuid}.json"))
    }

    fn stats_document(&self, uuid: Uuid) -> Result<Option<Value>, StorageError> {
        if let Some(root) = document(&self.stats_file(uuid))? {
            return Ok(Some(root));
        }
        document(&self.world_dir.join("stats").join(format!("{uuid}.json")))
    }

    pub(super) fn read_stats(&self, uuid: Uuid) -> Statistics {
        let mut root = match self.stats_document(uuid) {
            Ok(Some(root)) => root,
            Ok(None) => return Statistics::new(),
            Err(error) => {
                // Stats are independent of the player's inventory, position etc.
                tracing::warn!(%uuid, %error, "statistics unavailable; keeping the original file");
                return Statistics::new();
            }
        };
        serde_json::from_value(root["stats"].take()).expect("validated statistic groups")
    }

    pub(super) fn write_stats(&self, uuid: Uuid, stats: &Statistics) -> Result<(), StorageError> {
        let path = self.stats_file(uuid);
        let mut root = match self.stats_document(uuid)? {
            Some(root) => root,
            None if stats.values().all(|s| s.is_empty()) => return Ok(()),
            None => serde_json::json!({"stats": {}}),
        };
        // ServerStatsCounter resets have explicit zeroes. Entries unknown to
        // the live registry never reach StatsCounter: overlay, don't replace.
        let groups = root["stats"].as_object_mut().unwrap();
        for (kind, values) in stats {
            if values.is_empty() {
                continue;
            }
            let group = groups
                .entry(kind)
                .or_insert_with(|| Value::Object(Map::new()));
            let counts = group.as_object_mut().unwrap();
            for (key, value) in values {
                counts.insert(key.clone(), (*value).into());
            }
        }
        root["DataVersion"] = DATA_VERSION.into();
        let bytes = serde_json::to_vec_pretty(&root).map_err(|e| {
            StorageError::io(format!("encoding {}", path.display()), io::Error::other(e))
        })?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(corrupt("statistics file too large"));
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
