//! A small reader for the `.zip` data packs of the world's `datapacks/` folder
//! (`FilePackResources`): stored and deflated entries, no encryption, no zip64.

use std::io::Read;
use std::path::Path;

use flate2::Crc;
use flate2::read::DeflateDecoder;

const END_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
/// No entry of a data pack is larger than this once unpacked.
const MAX_ENTRY: u64 = 64 * 1024 * 1024;
/// The unpacked entries of one archive together stay below this (a zip bomb stops here).
const MAX_TOTAL: u64 = 256 * 1024 * 1024;
/// An archive with more entries than this is refused.
const MAX_ENTRIES: usize = 20_000;
/// A `.zip` file larger than this is not read.
const MAX_FILE: u64 = 512 * 1024 * 1024;

fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?)))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// What reading an archive gave: the entries that read well, and a message for each entry that
/// did not (it alone is left out, like a broken file in a folder pack).
#[derive(Default, Debug)]
pub(super) struct Entries {
    pub files: Vec<(String, Vec<u8>)>,
    pub problems: Vec<String>,
}

/// The files of the archive at `path` whose name `wanted` accepts. Folders are left out. An
/// archive that cannot be read as a zip, or that is built to blow up (too many entries, too much
/// unpacked data, entries sharing or overlapping their data, repeated names), is an error as a
/// whole. With `first_only` the walk stops at the first accepted entry.
pub(super) fn read_entries(
    path: &Path,
    wanted: impl Fn(&str) -> bool,
    first_only: bool,
) -> Result<Entries, String> {
    let length = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if length > MAX_FILE {
        return Err(format!("the archive is larger than {MAX_FILE} bytes"));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    entries_of(&bytes, wanted, first_only)
}

pub(super) fn entries_of(
    bytes: &[u8],
    wanted: impl Fn(&str) -> bool,
    first_only: bool,
) -> Result<Entries, String> {
    const BAD: &str = "not a zip archive";
    // The end of central directory record sits in the last 64 KiB.
    let last = bytes.len().checked_sub(22).ok_or(BAD)?;
    let end = (last.saturating_sub(65_535)..=last)
        .rev()
        .find(|&at| u32_at(bytes, at) == Some(END_SIGNATURE))
        .ok_or(BAD)?;
    let count = u16_at(bytes, end + 10).ok_or(BAD)?;
    if count > MAX_ENTRIES {
        return Err(format!("more than {MAX_ENTRIES} entries"));
    }
    let mut at = u32_at(bytes, end + 16).ok_or(BAD)? as usize;
    let mut out = Entries::default();
    let mut names = std::collections::HashSet::new();
    let mut locals = std::collections::HashSet::new();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut total = 0u64;
    for _ in 0..count {
        if u32_at(bytes, at) != Some(CENTRAL_SIGNATURE) {
            return Err(BAD.into());
        }
        let flags = u16_at(bytes, at + 8).ok_or(BAD)?;
        let method = u16_at(bytes, at + 10).ok_or(BAD)?;
        let crc = u32_at(bytes, at + 16).ok_or(BAD)?;
        let packed = u32_at(bytes, at + 20).ok_or(BAD)? as usize;
        let size = u64::from(u32_at(bytes, at + 24).ok_or(BAD)?);
        let name_len = u16_at(bytes, at + 28).ok_or(BAD)?;
        let extra_len = u16_at(bytes, at + 30).ok_or(BAD)?;
        let comment_len = u16_at(bytes, at + 32).ok_or(BAD)?;
        let local = u32_at(bytes, at + 42).ok_or(BAD)? as usize;
        let name_start = at.checked_add(46).ok_or(BAD)?;
        let name_end = name_start.checked_add(name_len).ok_or(BAD)?;
        let name = bytes.get(name_start..name_end).ok_or(BAD)?;
        at = name_end
            .checked_add(extra_len)
            .and_then(|v| v.checked_add(comment_len))
            .ok_or(BAD)?;
        let name = String::from_utf8_lossy(name).replace('\\', "/");
        if !names.insert(name.clone()) {
            return Err(format!("{name} appears twice"));
        }
        if !locals.insert(local) {
            return Err(format!("{name} shares its data with another entry"));
        }
        if name.ends_with('/') || !wanted(&name) {
            continue;
        }
        let mut read = || -> Result<Vec<u8>, String> {
            if flags & 1 != 0 {
                return Err("it is encrypted".into());
            }
            if size > MAX_ENTRY {
                return Err("it is too large".into());
            }
            if u32_at(bytes, local) != Some(LOCAL_SIGNATURE) {
                return Err(BAD.into());
            }
            let start = local
                .checked_add(30)
                .and_then(|v| v.checked_add(u16_at(bytes, local + 26)?))
                .and_then(|v| v.checked_add(u16_at(bytes, local + 28)?))
                .ok_or(BAD)?;
            let stop = start.checked_add(packed).ok_or(BAD)?;
            let data = bytes.get(start..stop).ok_or(BAD)?;
            spans.push((local, stop));
            total = total.saturating_add(size);
            if total > MAX_TOTAL {
                return Err("TOTAL".into());
            }
            let content = match method {
                0 => data.to_vec(),
                8 => {
                    let mut content = Vec::with_capacity(size.min(1 << 20) as usize);
                    DeflateDecoder::new(data)
                        .take(size + 1)
                        .read_to_end(&mut content)
                        .map_err(|e| e.to_string())?;
                    content
                }
                other => return Err(format!("it uses the unsupported compression method {other}")),
            };
            let mut check = Crc::new();
            check.update(&content);
            if check.sum() != crc || content.len() as u64 != size {
                return Err("it is damaged".into());
            }
            Ok(content)
        };
        match read() {
            Ok(content) => out.files.push((name, content)),
            Err(e) if e == "TOTAL" => {
                return Err(format!("more than {MAX_TOTAL} bytes unpacked"));
            }
            Err(e) => out.problems.push(format!("{name}: {e}")),
        }
        if first_only {
            break;
        }
    }
    // No two entries may own the same bytes.
    spans.sort_unstable();
    if spans.windows(2).any(|w| w[1].0 < w[0].1) {
        return Err("entries overlap".into());
    }
    Ok(out)
}

/// A zip archive of stored or deflated `files` (tests).
#[cfg(test)]
pub(in crate::game) fn build(files: &[(&str, &str)], deflate: bool) -> Vec<u8> {
    use std::io::Write;
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, text) in files {
        let mut crc = Crc::new();
        crc.update(text.as_bytes());
        let (method, data) = if deflate {
            let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(text.as_bytes()).unwrap();
            (8u16, encoder.finish().unwrap())
        } else {
            (0u16, text.as_bytes().to_vec())
        };
        let offset = out.len() as u32;
        let mut local = Vec::new();
        local.extend(LOCAL_SIGNATURE.to_le_bytes());
        local.extend([20, 0, 0, 0]);
        local.extend(method.to_le_bytes());
        local.extend([0, 0, 0, 0]);
        local.extend(crc.sum().to_le_bytes());
        local.extend((data.len() as u32).to_le_bytes());
        local.extend((text.len() as u32).to_le_bytes());
        local.extend((name.len() as u16).to_le_bytes());
        local.extend([0, 0]);
        local.extend(name.as_bytes());
        out.extend(&local);
        out.extend(&data);
        central.extend(CENTRAL_SIGNATURE.to_le_bytes());
        central.extend([20, 0, 20, 0, 0, 0]);
        central.extend(method.to_le_bytes());
        central.extend([0, 0, 0, 0]);
        central.extend(crc.sum().to_le_bytes());
        central.extend((data.len() as u32).to_le_bytes());
        central.extend((text.len() as u32).to_le_bytes());
        central.extend((name.len() as u16).to_le_bytes());
        central.extend([0u8; 12]);
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let start = out.len() as u32;
    out.extend(&central);
    out.extend(END_SIGNATURE.to_le_bytes());
    out.extend([0, 0, 0, 0]);
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0, 0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_and_deflated_entries_are_read_back() {
        let files = [("pack.mcmeta", "{}"), ("data/a/function/b.mcfunction", "say hi\nsay hi\nsay hi\n")];
        for deflate in [false, true] {
            let zip = build(&files, deflate);
            let found = entries_of(&zip, |_| true, false).unwrap().files;
            assert_eq!(found.len(), 2);
            assert_eq!(found[1].0, "data/a/function/b.mcfunction");
            assert_eq!(found[1].1, files[1].1.as_bytes());
            let only = entries_of(&zip, |name| name == "pack.mcmeta", false).unwrap().files;
            assert_eq!(only.len(), 1);
            assert_eq!(entries_of(&zip, |_| true, true).unwrap().files.len(), 1);
        }
    }

    #[test]
    fn a_damaged_or_foreign_file_is_refused() {
        assert!(entries_of(b"not a zip at all, just some text here", |_| true, false).is_err());
        // A damaged entry is left out and reported; the others stay.
        let mut zip = build(&[("a.txt", "hello"), ("b.txt", "world")], false);
        zip[36] ^= 0xff; // a byte of the first content
        let found = entries_of(&zip, |_| true, false).unwrap();
        assert_eq!(found.files.len(), 1);
        assert_eq!(found.problems.len(), 1);
    }

    /// Rewrites the central directory of `zip` so that `copies` entries point at its first entry.
    fn repeated(zip: &[u8], copies: usize, distinct_names: bool) -> Vec<u8> {
        let end = zip.len() - 22;
        let start = u32_at(zip, end + 16).unwrap() as usize;
        let entry = &zip[start..end];
        let mut out = zip[..start].to_vec();
        for n in 0..copies {
            let mut e = entry.to_vec();
            if distinct_names {
                // Same length name, different bytes.
                let at = e.len() - 1;
                e[at] = b'a' + (n % 26) as u8;
                let at = e.len() - 2;
                e[at] = b'a' + ((n / 26) % 26) as u8;
            }
            out.extend(e);
        }
        let size = (out.len() - start) as u32;
        out.extend(&zip[end..end + 8]);
        out.extend((copies as u16).to_le_bytes());
        out.extend((copies as u16).to_le_bytes());
        out.extend(size.to_le_bytes());
        out.extend((start as u32).to_le_bytes());
        out.extend([0, 0]);
        out
    }

    #[test]
    fn a_zip_bomb_is_refused_before_anything_large_is_unpacked() {
        let one = build(&[("data/a/function/aa.mcfunction", "x")], true);
        // Many entries over one stream: shared data and repeated names.
        assert!(entries_of(&repeated(&one, 3, false), |_| true, false).is_err());
        let err = entries_of(&repeated(&one, 3, true), |_| true, false).unwrap_err();
        assert!(err.contains("shares its data"), "{err}");
        // More entries than any pack has.
        let err = entries_of(&repeated(&one, 30_000, true), |_| true, false).unwrap_err();
        assert!(err.contains("entries"), "{err}");
    }

    #[test]
    fn the_unpacked_size_of_an_archive_is_capped() {
        let big = "a".repeat(60 * 1024 * 1024);
        let names: Vec<String> = (0..5).map(|n| format!("data/a/function/f{n}.mcfunction")).collect();
        let files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), big.as_str())).collect();
        let zip = build(&files, true);
        let err = entries_of(&zip, |_| true, false).unwrap_err();
        assert!(err.contains("unpacked"), "{err}");
        // One entry over its own limit is only that entry's problem.
        let huge = "a".repeat(65 * 1024 * 1024);
        let zip = build(&[("data/a/function/h.mcfunction", huge.as_str()), ("pack.mcmeta", "{}")], true);
        let found = entries_of(&zip, |_| true, false).unwrap();
        assert_eq!(found.files.len(), 1);
        assert_eq!(found.problems.len(), 1);
    }
}
