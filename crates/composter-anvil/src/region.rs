//! One `.mca` region file: header tables, sector allocation, chunk streams.
//!
//! Layout (verified against `RegionFile`, `RegionFileVersion`, `RegionBitmap`):
//! - bytes 0..4096: 1024 big-endian `u32` location entries, index `(x & 31) + (z & 31) * 32`;
//!   entry = `sector << 8 | sector_count`, 0 = chunk absent;
//! - bytes 4096..8192: 1024 big-endian `u32` timestamps (seconds since the epoch);
//! - then 4096-byte sectors. A chunk starts on a sector boundary with
//!   `u32 length` (counts the version byte plus the stream), `u8 compression`, stream.
//! - compression 1 = gzip, 2 = zlib (vanilla default), 3 = none, 4 = LZ4 (not supported
//!   here), 127 = custom (not supported); bit 0x80 means the stream lives in the sibling
//!   file `c.<chunkX>.<chunkZ>.mcc` and the region holds only a 5-byte stub.
//! - A chunk needing 256 or more sectors is stored externally.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::read::{GzDecoder, ZlibDecoder};
use flate2::write::ZlibEncoder;
use composter_world::{ChunkPos, StorageError};

pub(crate) const SECTOR_BYTES: usize = 4096;
const HEADER_BYTES: u64 = 8192;
const ENTRIES: usize = 1024;
const EXTERNAL_FLAG: u8 = 0x80;
const VERSION_GZIP: u8 = 1;
const VERSION_ZLIB: u8 = 2;
const VERSION_NONE: u8 = 3;
const VERSION_LZ4: u8 = 4;
const VERSION_CUSTOM: u8 = 127;
/// Largest sector number a location entry can hold.
const MAX_SECTOR: usize = 0xFF_FFFF;
/// Upper bound for one chunk's uncompressed NBT. Real chunks are well below 1 MiB;
/// the bound stops decompression bombs.
pub(crate) const MAX_UNCOMPRESSED: usize = 64 * 1024 * 1024;
/// Upper bound for an external `.mcc` file (compressed).
const MAX_EXTERNAL: u64 = 64 * 1024 * 1024;

pub(crate) struct RegionFile {
    file: File,
    path: PathBuf,
    dir: PathBuf,
    /// Current file length as far as this process knows.
    len: u64,
    offsets: Box<[u32; ENTRIES]>,
    timestamps: Box<[u32; ENTRIES]>,
    /// Slots whose header entry was unusable when the file was opened.
    bad: HashMap<usize, String>,
    /// Sector usage; index = sector number.
    used: Vec<bool>,
    dirty: bool,
}

fn slot(pos: ChunkPos) -> usize {
    (pos.x & 31) as usize + (pos.z & 31) as usize * 32
}

fn sector_of(entry: u32) -> usize {
    (entry >> 8) as usize
}

fn count_of(entry: u32) -> usize {
    (entry & 0xFF) as usize
}

fn now_seconds() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as u32)
}

impl RegionFile {
    /// Opens (creating when absent) a region file. Damaged header entries do not fail the
    /// open; the affected chunks report corruption when loaded and are replaced on save.
    pub(crate) fn open(path: &Path, dir: &Path) -> Result<Self, StorageError> {
        let ctx = |what: &str| format!("{what} {}", path.display());
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|e| StorageError::io(ctx("opening"), e))?;
        let len = file
            .metadata()
            .map_err(|e| StorageError::io(ctx("stat"), e))?
            .len();
        // A header cut short is zero-filled, like vanilla does.
        let mut header = vec![0u8; HEADER_BYTES as usize];
        file.seek(SeekFrom::Start(0))
            .map_err(|e| StorageError::io(ctx("seeking"), e))?;
        read_up_to(&mut file, &mut header).map_err(|e| StorageError::io(ctx("reading"), e))?;

        let mut offsets = Box::new([0u32; ENTRIES]);
        let mut timestamps = Box::new([0u32; ENTRIES]);
        for i in 0..ENTRIES {
            offsets[i] = be_u32(&header, i * 4);
            timestamps[i] = be_u32(&header, SECTOR_BYTES + i * 4);
        }
        let mut region = Self {
            file,
            path: path.to_path_buf(),
            dir: dir.to_path_buf(),
            len,
            offsets,
            timestamps,
            bad: HashMap::new(),
            used: vec![true, true],
            dirty: false,
        };
        for i in 0..ENTRIES {
            let entry = region.offsets[i];
            if entry == 0 {
                continue;
            }
            let (sector, count) = (sector_of(entry), count_of(entry));
            let problem = if sector < 2 {
                Some(format!("sector {sector} overlaps the header"))
            } else if count == 0 {
                Some("zero sector count".to_string())
            } else if (sector as u64) * SECTOR_BYTES as u64 >= len {
                Some(format!("sector {sector} is beyond the end of the file"))
            } else if region.used.iter().skip(sector).take(count).any(|&u| u) {
                // `used` can be shorter than `sector + count`; only the part that exists is
                // checked, the rest is free by definition.
                Some(format!("sectors {sector}+{count} overlap another chunk"))
            } else {
                None
            };
            match problem {
                Some(p) => {
                    region.bad.insert(i, p);
                    region.offsets[i] = 0;
                }
                None => region.mark(sector, count, true),
            }
        }
        Ok(region)
    }

    fn mark(&mut self, sector: usize, count: usize, value: bool) {
        if self.used.len() < sector + count {
            self.used.resize(sector + count, false);
        }
        self.used[sector..sector + count].fill(value);
    }

    /// First-fit run of `count` free sectors at or after sector 2 (as `RegionBitmap`).
    fn allocate(&mut self, count: usize) -> Result<usize, StorageError> {
        let mut start = 2;
        let mut run = 0;
        let mut i = 2;
        while i < self.used.len() {
            if self.used[i] {
                run = 0;
                start = i + 1;
            } else {
                run += 1;
                if run == count {
                    break;
                }
            }
            i += 1;
        }
        if start + count - 1 > MAX_SECTOR {
            return Err(StorageError::unsupported(None, "region file is full"));
        }
        self.mark(start, count, true);
        Ok(start)
    }

    fn external_path(&self, pos: ChunkPos) -> PathBuf {
        self.dir.join(format!("c.{}.{}.mcc", pos.x, pos.z))
    }

    /// Uncompressed NBT bytes of the chunk; `Ok(None)` when absent.
    pub(crate) fn read(&mut self, pos: ChunkPos) -> Result<Option<Vec<u8>>, StorageError> {
        let index = slot(pos);
        if let Some(why) = self.bad.get(&index) {
            return Err(StorageError::corrupt(
                Some(pos),
                format!("bad region header entry: {why}"),
            ));
        }
        let entry = self.offsets[index];
        if entry == 0 {
            return Ok(None);
        }
        let (sector, count) = (sector_of(entry), count_of(entry));
        let start = sector as u64 * SECTOR_BYTES as u64;
        let available = self.len.saturating_sub(start);
        let to_read = (count * SECTOR_BYTES).min(usize::try_from(available).unwrap_or(usize::MAX));
        let mut buf = vec![0u8; to_read];
        self.file
            .seek(SeekFrom::Start(start))
            .and_then(|_| self.file.read_exact(&mut buf))
            .map_err(|e| {
                StorageError::io(format!("reading chunk from {}", self.path.display()), e)
            })?;
        if buf.len() < 5 {
            return Err(StorageError::corrupt(
                Some(pos),
                "chunk header is truncated",
            ));
        }
        let length = be_u32(&buf, 0) as usize;
        let version = buf[4];
        if length == 0 {
            return Err(StorageError::corrupt(
                Some(pos),
                "chunk is allocated but its stream is missing",
            ));
        }
        if version & EXTERNAL_FLAG != 0 {
            let path = self.external_path(pos);
            let size = std::fs::metadata(&path)
                .map_err(|e| StorageError::io(format!("stat {}", path.display()), e))?
                .len();
            if size > MAX_EXTERNAL {
                return Err(StorageError::corrupt(
                    Some(pos),
                    format!("external chunk file is {size} bytes"),
                ));
            }
            let data = std::fs::read(&path)
                .map_err(|e| StorageError::io(format!("reading {}", path.display()), e))?;
            return decompress(pos, version & !EXTERNAL_FLAG, &data).map(Some);
        }
        let stream = &buf[5..];
        if length - 1 > stream.len() {
            return Err(StorageError::corrupt(
                Some(pos),
                format!(
                    "stream is truncated: declared {} bytes, {} present",
                    length - 1,
                    stream.len()
                ),
            ));
        }
        decompress(pos, version, &stream[..length - 1]).map(Some)
    }

    /// Stores `nbt` (uncompressed NBT bytes) as the chunk's data. The previous version
    /// stays intact until the new one is completely written and referenced.
    pub(crate) fn write(
        &mut self,
        pos: ChunkPos,
        nbt: &[u8],
        sync: bool,
    ) -> Result<(), StorageError> {
        if nbt.len() > MAX_UNCOMPRESSED {
            return Err(StorageError::corrupt(
                Some(pos),
                format!("chunk data exceeds {MAX_UNCOMPRESSED} bytes"),
            ));
        }
        let index = slot(pos);
        let compressed = compress(pos, nbt)?;
        let total = 5 + compressed.len();
        let sectors = total.div_ceil(SECTOR_BYTES);
        let external = sectors >= 256;
        if external && compressed.len() as u64 > MAX_EXTERNAL {
            return Err(StorageError::corrupt(
                Some(pos),
                format!("external chunk data exceeds {MAX_EXTERNAL} bytes"),
            ));
        }
        let old = self.offsets[index];
        let ctx = {
            let path = self.path.display().to_string();
            move |what: &str| format!("{what} {path}")
        };

        if self.len < HEADER_BYTES {
            self.file
                .set_len(HEADER_BYTES)
                .map_err(|e| StorageError::io(ctx("extending"), e))?;
            self.len = HEADER_BYTES;
        }

        let mut block;
        if external {
            // Publish the external file first: nothing references the new content until
            // the header entry is rewritten, and an old stub keeps pointing at this name.
            let tmp = self.dir.join(format!("c.{}.{}.mcc.tmp", pos.x, pos.z));
            let target = self.external_path(pos);
            std::fs::write(&tmp, &compressed)
                .and_then(|()| {
                    if sync {
                        File::open(&tmp)?.sync_all()?;
                    }
                    std::fs::rename(&tmp, &target)
                })
                .map_err(|e| StorageError::io(format!("writing {}", target.display()), e))?;
            block = vec![0u8; SECTOR_BYTES];
            block[..4].copy_from_slice(&1u32.to_be_bytes());
            block[4] = VERSION_ZLIB | EXTERNAL_FLAG;
        } else {
            block = vec![0u8; sectors * SECTOR_BYTES];
            block[..4].copy_from_slice(&((compressed.len() + 1) as u32).to_be_bytes());
            block[4] = VERSION_ZLIB;
            block[5..total].copy_from_slice(&compressed);
        }
        let count = block.len() / SECTOR_BYTES;
        let sector = self.allocate(count)?;
        let at = sector as u64 * SECTOR_BYTES as u64;
        let result = self.write_all_at(at, &block).and_then(|()| {
            if sync {
                self.file.sync_data()?;
            }
            // Header entry and timestamp: 4-byte writes, so each is a single sector write.
            let entry = ((sector as u32) << 8) | count as u32;
            self.write_all_at(index as u64 * 4, &entry.to_be_bytes())?;
            self.write_all_at(
                SECTOR_BYTES as u64 + index as u64 * 4,
                &now_seconds().to_be_bytes(),
            )
        });
        if let Err(e) = result {
            // The header still references the old data; give the new sectors back.
            self.mark(sector, count, false);
            return Err(StorageError::io(ctx("writing"), e));
        }
        self.len = self.len.max(at + block.len() as u64);
        self.offsets[index] = ((sector as u32) << 8) | count as u32;
        self.timestamps[index] = now_seconds();
        self.bad.remove(&index);
        self.dirty = true;
        if old != 0 {
            self.mark(sector_of(old), count_of(old), false);
        }
        if !external {
            // Drop an orphaned external file of an earlier, larger version. Failure only
            // leaves an unreferenced file behind.
            let _ = std::fs::remove_file(self.external_path(pos));
        }
        Ok(())
    }

    fn write_all_at(&mut self, at: u64, data: &[u8]) -> std::io::Result<()> {
        self.file.seek(SeekFrom::Start(at))?;
        self.file.write_all(data)
    }

    /// Forces file contents to disk (a no-op when nothing was written since the last call).
    pub(crate) fn flush(&mut self) -> Result<(), StorageError> {
        if self.dirty {
            self.file
                .sync_all()
                .map_err(|e| StorageError::io(format!("syncing {}", self.path.display()), e))?;
            self.dirty = false;
        }
        Ok(())
    }
}

fn be_u32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

/// Reads until `buf` is full or the file ends; returns the bytes read.
fn read_up_to(file: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..])? {
            0 => break,
            n => filled += n,
        }
    }
    Ok(filled)
}

fn compress(pos: ChunkPos, nbt: &[u8]) -> Result<Vec<u8>, StorageError> {
    let mut encoder = ZlibEncoder::new(
        Vec::with_capacity(nbt.len() / 4 + 64),
        Compression::default(),
    );
    encoder
        .write_all(nbt)
        .and_then(|()| encoder.finish())
        .map_err(|e| StorageError::io(format!("compressing chunk ({}, {})", pos.x, pos.z), e))
}

fn decompress(pos: ChunkPos, version: u8, stream: &[u8]) -> Result<Vec<u8>, StorageError> {
    let bounded = |reader: &mut dyn Read| -> Result<Vec<u8>, StorageError> {
        let mut out = Vec::new();
        reader
            .take(MAX_UNCOMPRESSED as u64 + 1)
            .read_to_end(&mut out)
            .map_err(|e| StorageError::corrupt(Some(pos), format!("cannot decompress: {e}")))?;
        if out.len() > MAX_UNCOMPRESSED {
            return Err(StorageError::corrupt(
                Some(pos),
                format!("chunk data exceeds {MAX_UNCOMPRESSED} bytes"),
            ));
        }
        Ok(out)
    };
    match version {
        VERSION_ZLIB => bounded(&mut ZlibDecoder::new(stream)),
        VERSION_GZIP => bounded(&mut GzDecoder::new(stream)),
        VERSION_NONE => bounded(&mut &*stream),
        VERSION_LZ4 => Err(StorageError::unsupported(Some(pos), "LZ4 compressed chunk")),
        VERSION_CUSTOM => Err(StorageError::unsupported(
            Some(pos),
            "custom compression scheme",
        )),
        other => Err(StorageError::corrupt(
            Some(pos),
            format!("invalid compression type {other}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("composter-anvil-region-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Incompressible bytes (xorshift), so the compressed size is predictable.
    fn noise(len: usize, mut seed: u64) -> Vec<u8> {
        (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 24) as u8
            })
            .collect()
    }

    fn open(dir: &TempDir) -> RegionFile {
        RegionFile::open(&dir.0.join("r.0.0.mca"), &dir.0).unwrap()
    }

    fn at(x: i32, z: i32) -> ChunkPos {
        ChunkPos { x, z }
    }

    #[test]
    fn oversized_chunks_use_an_external_file() {
        let dir = TempDir::new("mcc");
        let mut region = open(&dir);
        let big = noise(1_300_000, 1);
        region.write(at(3, 4), &big, false).unwrap();
        let mcc = dir.0.join("c.3.4.mcc");
        assert!(mcc.is_file());
        // The region itself only holds the stub sector.
        assert_eq!(
            std::fs::metadata(dir.0.join("r.0.0.mca")).unwrap().len(),
            3 * 4096
        );
        assert_eq!(region.read(at(3, 4)).unwrap().unwrap(), big);
        drop(region);
        assert_eq!(open(&dir).read(at(3, 4)).unwrap().unwrap(), big);

        // Replacing it with a small chunk removes the external file.
        let mut region = open(&dir);
        region.write(at(3, 4), b"small", false).unwrap();
        assert!(!mcc.exists());
        assert_eq!(region.read(at(3, 4)).unwrap().unwrap(), b"small");
        // And the other way round.
        region.write(at(3, 4), &big, false).unwrap();
        assert!(mcc.is_file());
        assert_eq!(region.read(at(3, 4)).unwrap().unwrap(), big);
    }

    #[test]
    fn missing_external_file_is_an_error() {
        let dir = TempDir::new("mcc-missing");
        let mut region = open(&dir);
        region.write(at(0, 0), &noise(1_300_000, 2), false).unwrap();
        std::fs::remove_file(dir.0.join("c.0.0.mcc")).unwrap();
        assert!(matches!(
            region.read(at(0, 0)),
            Err(StorageError::Io { .. })
        ));
    }

    #[test]
    fn sectors_are_reused_after_a_rewrite() {
        let dir = TempDir::new("reuse");
        let mut region = open(&dir);
        let a = noise(10_000, 3); // 3 sectors with the header
        for _ in 0..10 {
            region.write(at(0, 0), &a, false).unwrap();
        }
        // Copy-on-write alternates between two places, so the file stays small.
        assert!(std::fs::metadata(dir.0.join("r.0.0.mca")).unwrap().len() <= (2 + 2 * 3) * 4096);
        assert_eq!(region.read(at(0, 0)).unwrap().unwrap(), a);
        // A smaller chunk fits into the freed hole instead of growing the file.
        let before = std::fs::metadata(dir.0.join("r.0.0.mca")).unwrap().len();
        region.write(at(1, 0), &noise(3000, 4), false).unwrap();
        assert_eq!(
            std::fs::metadata(dir.0.join("r.0.0.mca")).unwrap().len(),
            before
        );
    }

    #[test]
    fn invalid_header_entries_are_reported_per_chunk() {
        let dir = TempDir::new("header");
        let path = dir.0.join("r.0.0.mca");
        let mut region = open(&dir);
        for x in 0..6 {
            region
                .write(at(x, 0), &noise(2000, 10 + x as u64), false)
                .unwrap();
        }
        drop(region);
        let mut bytes = std::fs::read(&path).unwrap();
        let entry = |bytes: &[u8], i: usize| {
            u32::from_be_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
        };
        let put = |bytes: &mut Vec<u8>, i: usize, v: u32| {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes())
        };
        put(&mut bytes, 0, 1 << 8 | 1); // inside the header
        let e1 = entry(&bytes, 1);
        put(&mut bytes, 1, e1 & !0xFF); // zero sector count
        put(&mut bytes, 2, 9_000 << 8 | 1); // beyond the end of the file
        let overlap = entry(&bytes, 3);
        put(&mut bytes, 4, overlap); // chunk 4 claims chunk 3's sectors
        std::fs::write(&path, &bytes).unwrap();
        let mut region = open(&dir);
        for x in [0, 1, 2, 4] {
            assert!(
                matches!(region.read(at(x, 0)), Err(StorageError::Corrupt { .. })),
                "chunk {x}"
            );
        }
        assert!(region.read(at(3, 0)).unwrap().is_some());
        assert!(region.read(at(5, 0)).unwrap().is_some());
        assert!(region.read(at(6, 0)).unwrap().is_none());
        // Writing replaces a damaged slot.
        region.write(at(0, 0), b"fixed", false).unwrap();
        assert_eq!(region.read(at(0, 0)).unwrap().unwrap(), b"fixed");
        // The healthy neighbours stay readable and are not overwritten by the new data.
        assert!(region.read(at(5, 0)).unwrap().is_some());
        assert!(region.read(at(3, 0)).unwrap().is_some());
    }

    #[test]
    fn overlap_with_the_tail_of_another_chunk_is_detected() {
        let dir = TempDir::new("tail-overlap");
        let path = dir.0.join("r.0.0.mca");
        // Hand-built file: chunk 0 owns sectors 2..4 (2 sectors), chunk 1 claims sectors 3..6,
        // which overlaps the last sector of chunk 0 and extends past `used`.
        let mut bytes = vec![0u8; 6 * 4096];
        let put = |bytes: &mut Vec<u8>, i: usize, v: u32| {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes())
        };
        put(&mut bytes, 0, 2 << 8 | 2);
        put(&mut bytes, 1, 3 << 8 | 3);
        for (sector, payload) in [(2usize, b"first".as_slice()), (3, b"second")] {
            let at = sector * 4096;
            bytes[at..at + 4].copy_from_slice(&((payload.len() + 1) as u32).to_be_bytes());
            bytes[at + 4] = VERSION_NONE;
            bytes[at + 5..at + 5 + payload.len()].copy_from_slice(payload);
        }
        std::fs::write(&path, &bytes).unwrap();
        let mut region = open(&dir);
        assert_eq!(region.read(at(0, 0)).unwrap().unwrap(), b"first");
        assert!(matches!(
            region.read(at(1, 0)),
            Err(StorageError::Corrupt { .. })
        ));
        // Writing the damaged slot must not touch the first chunk.
        region.write(at(1, 0), b"replacement", false).unwrap();
        assert_eq!(region.read(at(0, 0)).unwrap().unwrap(), b"first");
        assert_eq!(region.read(at(1, 0)).unwrap().unwrap(), b"replacement");
    }

    #[test]
    fn short_header_is_tolerated() {
        let dir = TempDir::new("short");
        std::fs::write(dir.0.join("r.0.0.mca"), [0u8; 3]).unwrap();
        let mut region = open(&dir);
        assert!(region.read(at(0, 0)).unwrap().is_none());
        region.write(at(0, 0), b"x", false).unwrap();
        assert_eq!(region.read(at(0, 0)).unwrap().unwrap(), b"x");
    }
}
