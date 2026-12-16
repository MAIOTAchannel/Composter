//! Reading structure templates at runtime from a configured source (nothing is redistributed):
//! a vanilla `server.jar` (a bundler jar holding the real server jar), a plain jar / zip, or an
//! extracted directory whose layout is `data/minecraft/structure/**.nbt` (or just
//! `structure/**.nbt`).

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// One archive held in memory with its central directory parsed.
struct Zip {
    data: Vec<u8>,
    /// name -> (method, compressed size, uncompressed size, local header offset)
    entries: HashMap<String, (u16, u32, u32, u32)>,
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

impl Zip {
    fn parse(data: Vec<u8>) -> Option<Zip> {
        // End of central directory record: scan backwards for the signature.
        let min = data.len().saturating_sub(22 + 65535);
        let mut eocd = None;
        let mut i = data.len().checked_sub(22)?;
        loop {
            if u32_at(&data, i)? == 0x0605_4b50 {
                eocd = Some(i);
                break;
            }
            if i == min {
                break;
            }
            i -= 1;
        }
        let eocd = eocd?;
        let count = usize::from(u16_at(&data, eocd + 10)?);
        let mut off = u32_at(&data, eocd + 16)? as usize;
        let mut entries = HashMap::with_capacity(count);
        for _ in 0..count {
            if u32_at(&data, off)? != 0x0201_4b50 {
                return None;
            }
            let method = u16_at(&data, off + 10)?;
            let csize = u32_at(&data, off + 20)?;
            let usize_ = u32_at(&data, off + 24)?;
            let nlen = usize::from(u16_at(&data, off + 28)?);
            let elen = usize::from(u16_at(&data, off + 30)?);
            let clen = usize::from(u16_at(&data, off + 32)?);
            let local = u32_at(&data, off + 42)?;
            let name = std::str::from_utf8(data.get(off + 46..off + 46 + nlen)?).ok()?;
            entries.insert(name.to_string(), (method, csize, usize_, local));
            off += 46 + nlen + elen + clen;
        }
        Some(Zip { data, entries })
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        let &(method, csize, usize_, local) = self.entries.get(name)?;
        let local = local as usize;
        if u32_at(&self.data, local)? != 0x0403_4b50 {
            return None;
        }
        let nlen = usize::from(u16_at(&self.data, local + 26)?);
        let elen = usize::from(u16_at(&self.data, local + 28)?);
        let start = local + 30 + nlen + elen;
        let raw = self.data.get(start..start + csize as usize)?;
        match method {
            0 => Some(raw.to_vec()),
            8 => {
                let mut out = Vec::with_capacity(usize_ as usize);
                flate2::read::DeflateDecoder::new(raw).read_to_end(&mut out).ok()?;
                Some(out)
            }
            _ => None,
        }
    }
}

enum Backend {
    Zip(Zip),
    Dir(PathBuf),
}

/// A source of `structure/<name>.nbt` files.
pub struct TemplateSource {
    backend: Backend,
    prefix: &'static str,
}

impl TemplateSource {
    /// Opens a jar / zip / directory. `None` when nothing usable is found there.
    pub fn open(path: &Path) -> Option<TemplateSource> {
        if path.is_dir() {
            for prefix in ["data/minecraft/structure/", "structure/", ""] {
                if path.join(prefix).join("village").exists() || path.join(prefix).join("igloo").exists() {
                    return Some(TemplateSource { backend: Backend::Dir(path.to_path_buf()), prefix });
                }
            }
            return None;
        }
        let zip = Zip::parse(std::fs::read(path).ok()?)?;
        const P: &str = "data/minecraft/structure/";
        if zip.entries.keys().any(|k| k.starts_with(P)) {
            return Some(TemplateSource { backend: Backend::Zip(zip), prefix: P });
        }
        // Bundler jar: the real server jar is nested under META-INF/versions.
        let inner = zip
            .entries
            .keys()
            .find(|k| k.starts_with("META-INF/versions/") && k.ends_with(".jar"))?
            .clone();
        let inner = Zip::parse(zip.read(&inner)?)?;
        inner
            .entries
            .keys()
            .any(|k| k.starts_with(P))
            .then_some(TemplateSource { backend: Backend::Zip(inner), prefix: P })
    }

    /// The decompressed (still gzipped NBT -> raw NBT) bytes of template `name` (`village/plains/town_centers/x`).
    pub fn read_template(&self, name: &str) -> Option<Vec<u8>> {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        let raw = match &self.backend {
            Backend::Zip(z) => z.read(&format!("{}{name}.nbt", self.prefix))?,
            Backend::Dir(d) => {
                let base = d.join(self.prefix.trim_end_matches('/'));
                std::fs::read(base.join(format!("{name}.nbt"))).ok()?
            }
        };
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut out).ok()?;
        Some(out)
    }
}

pub(super) const DEV_JAR_PATH: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../.tools/server/server.jar");

#[cfg(test)]
mod tests {
    use super::*;

    /// The absolute `.tools` jar of the development checkout, when present.
    pub fn dev_jar() -> Option<PathBuf> {
        let p = PathBuf::from(DEV_JAR_PATH);
        p.is_file().then_some(p)
    }

    #[test]
    fn reads_templates_from_the_bundler_jar() {
        let Some(jar) = dev_jar() else { return };
        let src = TemplateSource::open(&jar).expect("jar has templates");
        let data = src
            .read_template("village/plains/town_centers/plains_fountain_01")
            .expect("jigsaw structure");
        let template = super::super::template::Template::parse(&data).expect("valid template NBT");
        let connectors = template.jigsaws_at((0, 0, 0));
        assert!(!connectors.is_empty(), "jar palette must resolve jigsaw blocks");
        let default = composter_data::blocks::default_state("minecraft:jigsaw").unwrap();
        assert!(
            connectors.iter().any(|connector| u32::from(connector.state) != default.0),
            "jar palette must preserve non-default jigsaw orientations"
        );
    }
}
