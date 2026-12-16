//! Converting humanoid skins between Java profile properties and Bedrock RGBA textures.
use std::{
    collections::HashMap,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use composter_core::session::{ProfileProperty, Skin};
use reqwest::Client;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

const MAX_BODY: usize = 256 * 1024;
const CACHE_LIMIT: usize = 256;
const CDN: &str = "https://textures.minecraft.net/texture/";
const SIGNER: &str = "https://api.mineskin.org/v2/generate";

pub struct SkinBridge {
    http: Client,
    signing_enabled: bool,
    signed_dir: PathBuf,
    downloads: Semaphore,
    signer: tokio::sync::Mutex<tokio::time::Instant>,
    images: Mutex<HashMap<String, Arc<Skin>>>,
}

impl std::fmt::Debug for SkinBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SkinBridge")
            .field("signing_enabled", &self.signing_enabled)
            .finish_non_exhaustive()
    }
}

fn texture(value: &str) -> Option<(String, bool)> {
    if value.len() > 32767 {
        return None;
    }
    let payload: Value = serde_json::from_slice(&STANDARD.decode(value).ok()?).ok()?;
    let skin = payload.pointer("/textures/SKIN")?;
    let url = skin.get("url")?.as_str()?;
    let id = url
        .strip_prefix(CDN)
        .or_else(|| url.strip_prefix("http://textures.minecraft.net/texture/"))?;
    if !(40..=64).contains(&id.len()) || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some((
        id.to_ascii_lowercase(),
        skin.pointer("/metadata/model").and_then(Value::as_str) == Some("slim"),
    ))
}

fn decode_png(bytes: &[u8], slim: bool) -> Option<Skin> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits { bytes: 1024 * 1024 });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = (reader.info().width, reader.info().height);
    if !matches!((width, height), (64, 32 | 64)) {
        return None;
    }
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut pixels).ok()?;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for p in pixels[..frame.buffer_size()].chunks_exact(frame.color_type.samples()) {
        let color = match frame.color_type {
            png::ColorType::Grayscale => [p[0], p[0], p[0], 255],
            png::ColorType::GrayscaleAlpha => [p[0], p[0], p[0], p[1]],
            png::ColorType::Rgb => [p[0], p[1], p[2], 255],
            png::ColorType::Rgba => [p[0], p[1], p[2], p[3]],
            _ => return None,
        };
        rgba.extend(color);
    }
    Some(Skin {
        width,
        height,
        rgba,
        slim,
    })
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut output, "{byte:02x}").expect("writing to String");
    }
    output
}

/// Hash the source pixels, dimensions and model, independent of PNG encoder version.
pub fn cache_key(skin: &Skin) -> String {
    let mut hash = Sha256::new();
    hash.update(skin.width.to_be_bytes());
    hash.update(skin.height.to_be_bytes());
    hash.update([u8::from(skin.slim)]);
    hash.update(&skin.rgba);
    hex(&hash.finalize())
}

fn java_png(skin: &Skin) -> Option<Vec<u8>> {
    let (w, h) = (skin.width, skin.height);
    if !matches!((w, h), (64, 32 | 64) | (128, 128)) || skin.rgba.len() != (w * h * 4) as usize {
        return None;
    }
    let scaled;
    let (pixels, height) = if w == 128 {
        scaled = skin
            .rgba
            .as_chunks::<{ 128 * 4 }>()
            .0
            .iter()
            .step_by(2)
            .flat_map(|row| row.as_chunks::<4>().0.iter().step_by(2))
            .flatten()
            .copied()
            .collect::<Vec<_>>();
        (scaled.as_slice(), 64)
    } else {
        (skin.rgba.as_slice(), h)
    };
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 64, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().ok()?.write_image_data(pixels).ok()?;
    Some(out)
}

async fn bounded_body(mut r: reqwest::Response) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    if !r.status().is_success() || r.content_length().is_some_and(|n| n > MAX_BODY as u64) {
        return None;
    }
    while let Some(chunk) = r.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_BODY {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

fn property(v: &Value, expected_slim: bool) -> Option<ProfileProperty> {
    let value = v.get("value")?.as_str()?;
    let sig = v.get("signature")?.as_str()?;
    if sig.is_empty() || sig.len() > 1024 || texture(value)?.1 != expected_slim {
        return None;
    }
    Some(ProfileProperty {
        name: "textures".into(),
        value: value.into(),
        signature: Some(sig.into()),
    })
}

impl SkinBridge {
    pub fn new(signing_enabled: bool, signed_dir: PathBuf) -> Result<Self, reqwest::Error> {
        Ok(Self {
            http: Client::builder()
                .user_agent("Composter/0.1")
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            signing_enabled,
            signed_dir,
            downloads: Semaphore::new(8),
            signer: tokio::sync::Mutex::new(tokio::time::Instant::now()),
            images: Mutex::new(HashMap::new()),
        })
    }

    pub async fn for_bedrock(&self, properties: &[ProfileProperty]) -> Option<Arc<Skin>> {
        let (id, slim) = texture(&properties.iter().find(|p| p.name == "textures")?.value)?;
        self.fetch_image(&id, slim, CDN).await
    }

    async fn fetch_image(&self, id: &str, slim: bool, cdn: &str) -> Option<Arc<Skin>> {
        let key = format!("{id}-{slim}");
        if let Some(image) = self.images.lock().ok()?.get(&key).cloned() {
            return Some(image);
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let _permit = tokio::time::timeout_at(deadline, self.downloads.acquire())
            .await
            .ok()?
            .ok()?;
        if let Some(image) = self.images.lock().ok()?.get(&key).cloned() {
            return Some(image);
        }
        let response = self
            .http
            .get(format!("{cdn}{id}"))
            .timeout(deadline.saturating_duration_since(tokio::time::Instant::now()))
            .send()
            .await
            .ok()?;
        let bytes = bounded_body(response).await?;
        let digest = hex(&Sha256::digest(&bytes));
        if digest.trim_start_matches('0') != id.trim_start_matches('0') {
            return None;
        }
        let image = Arc::new(decode_png(&bytes, slim)?);
        let mut cache = self.images.lock().ok()?;
        if cache.len() >= CACHE_LIMIT
            && let Some(first) = cache.keys().next().cloned()
        {
            cache.remove(&first);
        }
        cache.insert(key, image.clone());
        Some(image)
    }

    pub async fn for_java(&self, skin: &Skin) -> Option<ProfileProperty> {
        self.resolve_signed(skin, SIGNER).await
    }

    async fn resolve_signed(&self, skin: &Skin, service: &str) -> Option<ProfileProperty> {
        let path = self.signed_dir.join(format!("{}.json", cache_key(skin)));
        if let Some(hit) = read_signed(&path, skin.slim).await {
            return Some(hit);
        }
        if !self.signing_enabled {
            return None;
        }
        // One generator request at a time. Queued sessions recheck the cache after acquiring it.
        let mut next = self.signer.lock().await;
        if let Some(hit) = read_signed(&path, skin.slim).await {
            return Some(hit);
        }
        let png = java_png(skin)?;
        let body = json!({"url":format!("data:image/png;base64,{}",STANDARD.encode(png)),
            "visibility":"unlisted","variant":if skin.slim {"slim"} else {"classic"}});
        let mut req = self
            .http
            .post(service)
            .header("content-type", "application/json")
            .timeout(Duration::from_secs(90))
            .body(body.to_string());
        if service == SIGNER
            && let Ok(token) = std::env::var("COMPOSTER_MINESKIN_API_KEY")
            && !token.is_empty()
        {
            req = req.bearer_auth(token);
        }
        let mut retry = true;
        let response = loop {
            tokio::time::sleep_until(*next).await;
            *next = tokio::time::Instant::now() + Duration::from_secs(5);
            let response = req.try_clone()?.send().await.ok()?;
            let status = response.status();
            if status.is_success() {
                break response;
            }
            let wait = response
                .headers()
                .get("retry-after")
                .and_then(|s| s.to_str().ok()?.parse::<u64>().ok())
                .unwrap_or(30);
            *next = tokio::time::Instant::now() + Duration::from_secs(wait.clamp(1, 3600));
            if status != reqwest::StatusCode::TOO_MANY_REQUESTS || !retry {
                tracing::warn!(%status, "skin signing service unavailable");
                return None;
            }
            // The service rejected the request before generation. Keep the connected
            // player's place in the queue and retry once after its advertised cooldown.
            retry = false;
        };
        let result: Value = serde_json::from_slice(&bounded_body(response).await?).ok()?;
        if let Some(ms) = result
            .pointer("/rateLimit/next/relative")
            .and_then(Value::as_u64)
        {
            *next = tokio::time::Instant::now() + Duration::from_millis(ms.min(3_600_000));
        }
        let raw = result.pointer("/skin/texture/data")?;
        let Some(signed) = property(raw, skin.slim) else {
            tracing::warn!(slim = skin.slim, "skin signer returned an invalid property or mismatched arm model");
            return None;
        };
        let bytes = serde_json::to_vec(raw).ok()?;
        let dir = self.signed_dir.clone();
        let stored = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            use std::io::Write;
            std::fs::create_dir_all(&dir)?;
            let mut temp = tempfile::NamedTempFile::new_in(dir)?;
            temp.write_all(&bytes)?;
            temp.persist(path)?;
            Ok(())
        })
        .await;
        if !matches!(stored, Ok(Ok(()))) {
            tracing::warn!("could not cache signed skin");
        }
        Some(signed)
    }
}

async fn read_signed(path: &Path, expected_slim: bool) -> Option<ProfileProperty> {
    let meta = tokio::fs::metadata(path).await.ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return None;
    }
    property(&serde_json::from_slice(&tokio::fs::read(path).await.ok()?).ok()?, expected_slim)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn sample() -> Skin {
        Skin {
            width: 128,
            height: 128,
            slim: true,
            rgba: (0..128 * 128 * 4).map(|i| (i % 251) as u8).collect(),
        }
    }
    fn payload(id: &str) -> String {
        STANDARD.encode(json!({"textures":{"SKIN":{"url":format!("http://textures.minecraft.net/texture/{id}"),"metadata":{"model":"slim"}}}}).to_string())
    }

    // Captures the successful request, including the upload body.
    async fn serve(body: Vec<u8>, limit_once: bool) -> (String, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut limited = limit_once;
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut data = Vec::new();
                let mut piece = [0; 4096];
                loop {
                    let n = stream.read(&mut piece).await.unwrap();
                    assert!(n > 0);
                    data.extend_from_slice(&piece[..n]);
                    if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&data[..end]).to_ascii_lowercase();
                        let size: usize = headers
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .map_or(0, |v| v.parse().unwrap());
                        if data.len() >= end + 4 + size {
                            break;
                        }
                    }
                }
                if limited {
                    stream.write_all(b"HTTP/1.1 429 Too Many Requests\r\nretry-after: 1\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await.unwrap();
                    limited = false;
                    continue;
                }
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                stream.write_all(&body).await.unwrap();
                break data;
            }
        });
        (endpoint, task)
    }

    #[tokio::test]
    async fn unsigned_by_default_and_reuses_signed_result_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = SkinBridge::new(false, dir.path().to_owned()).unwrap();
        let image = sample();
        let value = payload(&"a".repeat(64));
        let response = json!({"skin":{"texture":{"data":{"value":value,"signature":"fixture"}}},"rateLimit":{"next":{"relative":20000}}});
        let (endpoint, request) = serve(response.to_string().into_bytes(), true).await;
        assert!(bridge.resolve_signed(&image, &endpoint).await.is_none());
        let enabled = SkinBridge::new(true, dir.path().to_owned()).unwrap();
        let before = tokio::time::Instant::now();
        let signed = enabled.resolve_signed(&image, &endpoint).await.unwrap();
        assert!(before.elapsed() >= Duration::from_secs(1));
        assert!(*enabled.signer.lock().await >= before + Duration::from_secs(20));
        let data = request.await.unwrap();
        let offset = data.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let upload: Value = serde_json::from_slice(&data[offset..]).unwrap();
        assert_eq!(upload["visibility"], "unlisted");
        assert_eq!(upload["variant"], "slim");
        let png = STANDARD
            .decode(
                upload["url"]
                    .as_str()
                    .unwrap()
                    .strip_prefix("data:image/png;base64,")
                    .unwrap(),
            )
            .unwrap();
        let converted = decode_png(&png, true).unwrap();
        assert_eq!((converted.width, converted.height), (64, 64));
        for y in 0..64 {
            for x in 0..64 {
                let src = (2 * y * 128 + 2 * x) * 4;
                let dst = (y * 64 + x) * 4;
                assert_eq!(&converted.rgba[dst..dst + 4], &image.rgba[src..src + 4]);
            }
        }
        assert_eq!(signed.value, value);
        assert_eq!(bridge.resolve_signed(&image, &endpoint).await, Some(signed));
    }

    #[test]
    fn signed_model_must_match_the_requested_arm_width() {
        let slim = payload(&"a".repeat(64));
        let classic = STANDARD.encode(json!({"textures":{"SKIN":{
            "url": format!("{CDN}{}", "b".repeat(64))
        }}}).to_string());
        let signed_slim = json!({"value":slim,"signature":"fixture"});
        let signed_classic = json!({"value":classic,"signature":"fixture"});
        assert!(property(&signed_slim, true).is_some());
        assert!(property(&signed_slim, false).is_none());
        assert!(property(&signed_classic, false).is_some());
        assert!(property(&signed_classic, true).is_none());
    }

    #[tokio::test]
    async fn cdn_download_decodes_validates_and_caches_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = SkinBridge::new(false, dir.path().into()).unwrap();
        let png = java_png(&sample()).unwrap();
        let digest = hex(&Sha256::digest(&png));
        let (id, slim) = texture(&payload(&digest)).unwrap();
        let (cdn, request) = serve(png.clone(), false).await;
        let occupied = bridge.downloads.acquire_many(8).await.unwrap();
        let fetch = bridge.fetch_image(&id, slim, &cdn);
        tokio::pin!(fetch);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut fetch)
                .await
                .is_err()
        );
        drop(occupied);
        let image = fetch.await.unwrap();
        assert_eq!(*image, decode_png(&png, true).unwrap());
        assert!(
            request
                .await
                .unwrap()
                .starts_with(format!("GET /{id} ").as_bytes())
        );
        assert!(Arc::ptr_eq(
            &image,
            &bridge.fetch_image(&id, slim, &cdn).await.unwrap()
        ));
        let (cdn, request) = serve(png, false).await;
        assert!(
            bridge
                .fetch_image(&"1".repeat(64), false, &cdn)
                .await
                .is_none()
        );
        request.await.unwrap();
    }
}
