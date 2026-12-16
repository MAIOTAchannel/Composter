//! Crash-safe replacement of small files (player data, `level.dat`, `ops.json`).
//!
//! The new content is written to a temporary file in the same folder and fsynced. When a
//! backup name is given, the current file is copied there first (through a temporary file
//! and a rename, so the backup is never half written either). Only then is the temporary
//! file renamed over the target, which is atomic on every platform Rust supports. At any
//! point a failure or crash leaves the previous file in place (plus, at worst, a stray
//! `*.tmp` file that the next write of the same file replaces).
//!
//! Vanilla (`Util.safeReplaceFile`) moves the current file to the backup name and then moves
//! the new file in, which leaves a window without any file; this module has no such window.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The steps of a replacement, for failure injection in tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Before the temporary file is created.
    CreateTemp,
    /// After part of the content has been written.
    WriteTemp,
    /// Before the temporary file is flushed to disk.
    SyncTemp,
    /// Before the current file is copied to the backup name.
    Backup,
    /// Before the temporary file is renamed over the target.
    Rename,
}

/// Replaces `target` with `bytes`; see the module documentation. `hook` is called before each
/// [`Step`] and may fail it.
pub(crate) fn replace_with(
    target: &Path,
    backup: Option<&Path>,
    bytes: &[u8],
    hook: &dyn Fn(Step) -> io::Result<()>,
) -> io::Result<()> {
    let tmp = sibling(target, "tmp");
    let result = (|| {
        hook(Step::CreateTemp)?;
        let mut file = File::create(&tmp)?;
        let half = bytes.len() / 2;
        file.write_all(&bytes[..half])?;
        hook(Step::WriteTemp)?;
        file.write_all(&bytes[half..])?;
        hook(Step::SyncTemp)?;
        file.sync_all()?;
        drop(file);
        if let Some(backup) = backup
            && target.is_file()
        {
            hook(Step::Backup)?;
            let backup_tmp = sibling(backup, "tmp");
            let copied =
                fs::copy(target, &backup_tmp).and_then(|_| fs::rename(&backup_tmp, backup));
            if let Err(e) = copied {
                let _ = fs::remove_file(&backup_tmp);
                return Err(e);
            }
        }
        hook(Step::Rename)?;
        fs::rename(&tmp, target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// [`replace_with`] without failure injection.
pub(crate) fn replace(target: &Path, backup: Option<&Path>, bytes: &[u8]) -> io::Result<()> {
    replace_with(target, backup, bytes, &|_| Ok(()))
}

/// `<target>.<ext>` next to `target`.
fn sibling(target: &Path, ext: &str) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(ext);
    target.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("composter-atomic-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn failure_at_any_step_keeps_the_old_file() {
        let d = dir("fail");
        let target = d.join("a.dat");
        let backup = d.join("a.dat_old");
        fs::write(&target, b"old").unwrap();
        for step in [
            Step::CreateTemp,
            Step::WriteTemp,
            Step::SyncTemp,
            Step::Backup,
            Step::Rename,
        ] {
            let r = replace_with(&target, Some(&backup), b"new content", &|s| {
                if s == step {
                    Err(io::Error::other("injected"))
                } else {
                    Ok(())
                }
            });
            assert!(r.is_err(), "{step:?}");
            assert_eq!(fs::read(&target).unwrap(), b"old", "{step:?}");
            assert!(!sibling(&target, "tmp").exists(), "{step:?}");
        }
        replace(&target, Some(&backup), b"new content").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new content");
        assert_eq!(fs::read(&backup).unwrap(), b"old");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn creates_a_missing_file_without_backup() {
        let d = dir("create");
        let target = d.join("b.dat");
        replace(&target, Some(&d.join("b.dat_old")), b"x").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"x");
        assert!(!d.join("b.dat_old").exists());
        let _ = fs::remove_dir_all(&d);
    }
}
