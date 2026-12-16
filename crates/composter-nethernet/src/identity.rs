//! §5. Validate the signed DTLS key binding before passing any SDP to WebRTC.
//! Neither the domain nor a submitted token header is a source of trust.
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as URL},
};
use composter_bedrock_protocol::auth::{VerifiedIdentity, token_key_id, verify_token};
use p384::{
    ecdsa::{
        Signature, SigningKey, VerifyingKey,
        signature::{Signer, Verifier},
    },
    pkcs8::{DecodePrivateKey, DecodePublicKey},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::net::Ipv4Addr;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{BindMode, Trust, frame::MAX_MESSAGE};

#[derive(Deserialize, Serialize)]
struct Envelope {
    idp: Idp,
    assertion: String,
}
#[derive(Deserialize, Serialize)]
struct Idp {
    domain: String,
    protocol: String,
}
#[derive(Deserialize, Serialize)]
struct Assertion {
    token: String,
    fingerprints: String,
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    // This profile uses a base64url payload and no critical extensions.
    #[serde(default)]
    b64: Option<bool>,
    #[serde(default)]
    crit: Vec<String>,
}

pub struct Operator {
    domain: String,
    key: SigningKey,
}
impl Operator {
    /// A long-lived P-384 key provisioned by the operator (not an Xbox or Mojang credential).
    pub fn from_pkcs8_der(domain: String, der: &[u8]) -> Option<Self> {
        if domain.is_empty()
            || domain.len() > 253
            || domain.split('.').any(|part| {
                part.is_empty()
                    || part.len() > 63
                    || part.starts_with('-')
                    || part.ends_with('-')
                    || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return None;
        }
        let key = SigningKey::from_pkcs8_der(der).ok()?;
        Some(Self { domain, key })
    }

    fn sign(&self, payload: &[u8], detached: bool) -> String {
        let header = URL.encode(br#"{"alg":"ES384"}"#);
        let input = format!("{header}.{}", URL.encode(payload));
        let signature: Signature = self.key.sign(input.as_bytes());
        let part = if detached {
            format!("{header}.")
        } else {
            input
        };
        format!("{part}.{}", URL.encode(signature.to_bytes()))
    }

    pub(crate) fn sign_answer(&self, sdp: &str) -> Option<String> {
        let now = unix_time()?;
        let key = self.key.verifying_key().to_sec1_point(false);
        let cpk =
            json!({"kty":"EC","crv":"P-384","x":URL.encode(key.x()?),"y":URL.encode(key.y()?)});
        let jwt = json!({"cpk":cpk,"iss":self.domain,"iat":now,"exp":now.checked_add(300)?});
        // str0m emits a media fingerprint. With one data m-line its scope is
        // identical at session level, where section 5.2 places it before the assertion.
        let fp_line = sdp
            .lines()
            .find(|line| line.starts_with("a=fingerprint:"))?;
        let mut normalized = sdp.replace(&format!("{fp_line}\r\n"), "").replacen(
            "\r\nm=",
            &format!("\r\n{fp_line}\r\nm="),
            1,
        );
        if !normalized.contains("a=end-of-candidates") {
            if !normalized.ends_with("\r\n") {
                normalized.push_str("\r\n");
            }
            normalized.push_str("a=end-of-candidates\r\n");
        }
        let sdp = &normalized;
        let fp = fingerprints(sdp)?;
        inject(
            sdp,
            &self.domain,
            self.sign(jwt.to_string().as_bytes(), false),
            self.sign(&fp, true),
        )
    }
}

fn unix_time() -> Option<i64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs()
        .try_into()
        .ok()
}

fn inject(sdp: &str, domain: &str, token: String, fingerprints: String) -> Option<String> {
    let envelope = Envelope {
        idp: Idp {
            domain: domain.to_owned(),
            protocol: "default".into(),
        },
        assertion: serde_json::to_string(&Assertion {
            token,
            fingerprints,
        })
        .ok()?,
    };
    let wire = STANDARD.encode(serde_json::to_vec(&envelope).ok()?);
    let (head, body) = sdp.split_once("\r\nm=")?;
    Some(format!("{head}\r\na=identity:{wire}\r\nm={body}"))
}

fn parse_sha256_fingerprint_line(line: &str) -> Option<&str> {
    let value = line.strip_prefix("a=fingerprint:")?;
    let (alg, digest) = value.split_once(' ')?;
    if !alg.eq_ignore_ascii_case("sha-256")
        || digest.len() != 95
        || digest
            .split(':')
            .any(|x| x.len() != 2 || !x.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    Some(digest)
}

/// Validates that the SDP has at least one `sha-256` fingerprint and all of them match.
pub(crate) fn fingerprint_digest(sdp: &str) -> Option<&str> {
    let mut first: Option<&str> = None;
    for line in sdp.lines() {
        if line.contains('\r') || line.contains('\0') || line.trim_start() != line {
            return None;
        }
        if !line.starts_with("a=fingerprint:") {
            continue;
        }
        let digest = parse_sha256_fingerprint_line(line)?;
        if first.is_some_and(|prev| !prev.eq_ignore_ascii_case(digest)) {
            return None;
        }
        first = Some(digest);
    }
    first
}

// A single bundled data association uses one DTLS fingerprint. Allow the same value
// repeated on the media line but never let two different interpretations negotiate.
pub(crate) fn fingerprints(sdp: &str) -> Option<Vec<u8>> {
    let mut first = None;
    let mut entries = Vec::new();
    for line in sdp.lines() {
        if line.contains('\r') || line.contains('\0') || line.trim_start() != line {
            return None;
        }
        if !line.starts_with("a=fingerprint:") {
            continue;
        }
        let digest = parse_sha256_fingerprint_line(line)?;
        if first.is_some_and(|prev| prev != digest) {
            return None;
        }
        first = Some(digest);
        entries.push(json!({"algorithm":"sha-256","digest":digest}));
    }
    first?;
    serde_json::to_vec(&json!({"fingerprint":entries})).ok()
}

fn verify_proof(key: &VerifyingKey, proof: &str, payload: &[u8]) -> Option<()> {
    let (h, s) = proof.split_once("..")?;
    let header: Header = serde_json::from_slice(&URL.decode(h).ok()?).ok()?;
    if header.alg != "ES384" || header.b64 == Some(false) || !header.crit.is_empty() {
        return None;
    }
    let sig = Signature::from_slice(&URL.decode(s).ok()?).ok()?;
    key.verify(format!("{h}.{}", URL.encode(payload)).as_bytes(), &sig)
        .ok()
}

fn normalize_standard_candidate(value: &str) -> Option<String> {
    let parts: Vec<_> = value.split_ascii_whitespace().collect();
    if parts.len() < 8
        || parts[0].is_empty()
        || !parts[2].eq_ignore_ascii_case("udp")
        || parts[6] != "typ"
        || !matches!(parts[7], "host" | "srflx" | "prflx" | "relay")
    {
        return None;
    }
    let comp = parts[1].parse::<u16>().ok().filter(|&c| c != 0)?;
    let prio = parts[3].parse::<u32>().ok()?;
    let ip = parts[4].parse::<Ipv4Addr>().ok()?;
    if ip.is_unspecified() {
        return None;
    }
    let port = parts[5].parse::<u16>().ok().filter(|&p| p != 0)?;
    let mut raddr: Option<Ipv4Addr> = None;
    let mut rport: Option<u16> = None;
    let mut rest = parts[8..].iter().copied();
    while let Some(key) = rest.next() {
        let Some(val) = rest.next() else {
            break;
        };
        match key {
            "raddr" => raddr = val.parse::<Ipv4Addr>().ok(),
            "rport" => rport = val.parse::<u16>().ok(),
            _ => {}
        }
    }
    let mut normalized = format!(
        "a=candidate:{} {comp} udp {prio} {ip} {port} typ {}",
        parts[0], parts[7]
    );
    if let (Some(ra), Some(rp)) = (raddr, rport) {
        normalized.push_str(&format!(" raddr {ra} rport {rp}"));
    }
    Some(normalized)
}

pub(crate) struct Authenticated {
    pub sdp: String,
    pub message_limit: usize,
    pub identity: Option<VerifiedIdentity>,
}

fn extract(
    sdp: &str,
    mode: BindMode,
    domain: &str,
    strict_idp: bool,
    require_identity: bool,
) -> Option<(String, Option<Assertion>, usize)> {
    let mut plain = String::new();
    let mut identity = None;
    let mut media = false;
    let mut candidate = false;
    let mut fp = false;
    let mut size = None;
    for line in sdp.lines() {
        if let Some(data) = line.strip_prefix("a=identity:") {
            let order_ok = match mode {
                BindMode::LoopbackStrict => !media && fp,
                BindMode::Standard => !media,
            };
            if !order_ok || identity.replace(data).is_some() {
                return None;
            }
            continue;
        }
        if line.starts_with("m=") {
            if media {
                return None;
            }
            let mut parts = line.split_ascii_whitespace();
            if parts.next()? != "m=application"
                || parts.next()?.parse::<u16>().ok()? == 0
                || parts.next()? != "UDP/DTLS/SCTP"
                || parts.next()? != "webrtc-datachannel"
                || parts.next().is_some()
            {
                return None;
            }
            media = true;
        }
        if line.starts_with("a=fingerprint:") {
            fp = true;
        }
        if let Some(value) = line.strip_prefix("a=max-message-size:")
            && (!media || size.replace(value.parse::<u64>().ok()?).is_some())
        {
            return None;
        }
        if let Some(value) = line.strip_prefix("a=candidate:") {
            match mode {
                BindMode::LoopbackStrict => {
                    let parts: Vec<_> = value.split_ascii_whitespace().collect();
                    if parts.len() < 8
                        || !parts[2].eq_ignore_ascii_case("udp")
                        || parts[4] != "127.0.0.1"
                        || parts[5].parse::<u16>().ok()? == 0
                        || parts[6] != "typ"
                        || parts[7] != "host"
                    {
                        return None;
                    }
                    candidate = true;
                }
                BindMode::Standard => {
                    let Some(normalized) = normalize_standard_candidate(value) else {
                        continue;
                    };
                    candidate = true;
                    plain.push_str(&normalized);
                    plain.push_str("\r\n");
                    continue;
                }
            }
        }
        plain.push_str(line);
        plain.push_str("\r\n");
    }
    if !media || !candidate || !fp {
        return None;
    }
    // RFC 8841 §6: absent = 64 KiB, zero = unlimited subject to our local cap.
    let size = match size {
        Some(1) => return None,
        None | Some(0) => MAX_MESSAGE,
        Some(n) => n.min(MAX_MESSAGE as u64) as usize,
    };
    if !require_identity {
        return Some((plain, None, size));
    }
    let env: Envelope = serde_json::from_slice(&STANDARD.decode(identity?).ok()?).ok()?;
    let idp_ok = if strict_idp {
        !domain.is_empty() && env.idp.domain == domain
    } else {
        !env.idp.domain.is_empty()
    };
    if !idp_ok || env.idp.protocol != "default" {
        return None;
    }
    let assertion = serde_json::from_str(&env.assertion).ok()?;
    Some((plain, Some(assertion), size))
}

pub(crate) async fn authenticate(
    raw: &str,
    trust: Option<&dyn Trust>,
    mode: BindMode,
) -> Option<Authenticated> {
    let Some(trust) = trust else {
        let (sdp, _, message_limit) = extract(raw, mode, "", false, false)?;
        if fingerprint_digest(&sdp).is_none() {
            tracing::warn!("nethernet offline offer has invalid DTLS fingerprint");
            return None;
        }
        return Some(Authenticated {
            sdp,
            message_limit,
            identity: None,
        });
    };
    if trust.audience().is_empty() {
        tracing::warn!("nethernet online offer rejected: empty audience");
        return None;
    }
    let Some((sdp, Some(assertion), message_limit)) =
        extract(raw, mode, trust.idp_domain(), trust.strict_idp_domain(), true)
    else {
        tracing::warn!("nethernet offer missing or malformed SDP/identity envelope");
        return None;
    };
    let Some(payload) = fingerprints(&sdp) else {
        tracing::warn!("nethernet offer has invalid DTLS fingerprint");
        return None;
    };
    let Ok(kid) = token_key_id(&assertion.token) else {
        tracing::warn!("nethernet offer token missing kid");
        return None;
    };
    let Some((key, issuer)) = trust.key(&kid).await else {
        tracing::warn!(%kid, "nethernet token key lookup failed");
        return None;
    };
    let now = unix_time()?;
    let identity = match verify_token(&assertion.token, &key, &issuer, trust.audience(), now) {
        Ok(id) => id,
        Err(error) => {
            tracing::warn!(%error, "nethernet offer token verification failed");
            return None;
        }
    };
    let Ok(der) = STANDARD.decode(identity.client_key.to_base64_der()) else {
        tracing::warn!("nethernet offer client_key base64 decode failed");
        return None;
    };
    let Ok(cpk) = VerifyingKey::from_public_key_der(&der) else {
        tracing::warn!("nethernet offer client_key SPKI parse failed");
        return None;
    };
    if verify_proof(&cpk, &assertion.fingerprints, &payload).is_none() {
        tracing::warn!(xuid = identity.xuid, "nethernet offer fingerprint signature mismatch");
        return None;
    }
    if !trust.authorize(&identity) {
        tracing::warn!(xuid = identity.xuid, "nethernet offer rejected by authorize policy");
        return None;
    }
    Some(Authenticated {
        sdp,
        message_limit,
        identity: Some(identity),
    })
}
