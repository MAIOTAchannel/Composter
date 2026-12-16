//! VelocityMC modern forwarding (`velocity:player_info`).
//!
//! Reference: Velocity 3.x / Paper `VelocityProxy` modern forwarding protocol (versions 1–4).

use std::net::{IpAddr, Ipv6Addr};

use hmac::{Hmac, KeyInit, Mac};
use composter_java_protocol::codec::{
    DecodeError, GameProfileProperty, Identifier, Reader, decode_properties,
};
use sha2::Sha256;
use uuid::Uuid;

use crate::identity::is_valid_player_name;

/// Velocity modern forwarding plugin channel.
pub const CHANNEL: &str = "velocity:player_info";

/// Modern forwarding version constants.
pub const MODERN_DEFAULT: i32 = 1;
pub const MODERN_FORWARDING_WITH_KEY: i32 = 2;
pub const MODERN_FORWARDING_WITH_KEY_V2: i32 = 3;
pub const MODERN_LAZY_SESSION: i32 = 4;

/// Size of the leading HMAC-SHA256 tag in bytes.
const SIGNATURE_LEN: usize = 32;
/// Maximum accepted Velocity forwarding payload size in bytes.
const MAX_PAYLOAD_LEN: usize = 65_536;
/// Maximum UTF-16 length for the forwarded IP address string.
const MAX_ADDRESS_LEN: usize = 256;
/// Maximum byte length for v2/v3 player public key.
const MAX_KEY_BYTES: usize = 512;
/// Maximum byte length for v2/v3 player key signature.
const MAX_KEY_SIGNATURE_BYTES: usize = 4096;

/// Channel identifier `velocity:player_info`.
pub fn channel() -> Identifier {
    Identifier::new_unchecked(CHANNEL)
}

/// Request payload advertising support up to `MODERN_LAZY_SESSION` (version 4).
pub fn query_payload() -> Vec<u8> {
    vec![MODERN_LAZY_SESSION as u8]
}

/// Verified player identity forwarded by Velocity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardedPlayer {
    pub address: IpAddr,
    pub uuid: Uuid,
    pub name: String,
    pub properties: Vec<GameProfileProperty>,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum VelocityError {
    #[error("forwarding secret is empty")]
    EmptySecret,
    #[error("forwarding payload too short ({0} bytes)")]
    PayloadTooShort(usize),
    #[error("forwarding payload too large ({0} bytes)")]
    PayloadTooLarge(usize),
    #[error("invalid HMAC-SHA256 signature")]
    InvalidSignature,
    #[error("unsupported forwarding version {0}")]
    UnsupportedVersion(i32),
    #[error("invalid forwarded IP address")]
    InvalidAddress,
    #[error("invalid forwarded username")]
    InvalidUsername,
    #[error("malformed forwarding payload: {0}")]
    Decode(#[from] DecodeError),
    #[error("{0} unexpected trailing bytes in forwarding payload")]
    TrailingBytes(usize),
}

/// Verifies the HMAC-SHA256 tag on a Velocity modern forwarding payload and decodes the forwarded
/// player information.
pub fn parse_and_verify(secret: &[u8], payload: &[u8]) -> Result<ForwardedPlayer, VelocityError> {
    if secret.iter().all(u8::is_ascii_whitespace) {
        return Err(VelocityError::EmptySecret);
    }
    if payload.len() < SIGNATURE_LEN {
        return Err(VelocityError::PayloadTooShort(payload.len()));
    }
    if payload.len() > MAX_PAYLOAD_LEN {
        return Err(VelocityError::PayloadTooLarge(payload.len()));
    }

    let (signature, data) = payload.split_at(SIGNATURE_LEN);
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret).map_err(|_| VelocityError::InvalidSignature)?;
    mac.update(data);
    mac.verify_slice(signature)
        .map_err(|_| VelocityError::InvalidSignature)?;

    let mut r = Reader::new(data);
    let version = r.varint()?;
    match version {
        MODERN_DEFAULT
        | MODERN_FORWARDING_WITH_KEY
        | MODERN_FORWARDING_WITH_KEY_V2
        | MODERN_LAZY_SESSION => {}
        other => return Err(VelocityError::UnsupportedVersion(other)),
    }

    let addr_str = r.string(MAX_ADDRESS_LEN)?;
    let address = parse_forwarded_ip(&addr_str)?;
    let uuid = r.uuid()?;
    let name = r.string(16)?;
    if !is_valid_player_name(&name) {
        return Err(VelocityError::InvalidUsername);
    }
    let properties = decode_properties(&mut r)?;

    match version {
        MODERN_FORWARDING_WITH_KEY => {
            let _expiry = r.i64()?;
            let _public_key = r.byte_array(MAX_KEY_BYTES)?;
            let _key_signature = r.byte_array(MAX_KEY_SIGNATURE_BYTES)?;
        }
        MODERN_FORWARDING_WITH_KEY_V2 => {
            let _expiry = r.i64()?;
            let _public_key = r.byte_array(MAX_KEY_BYTES)?;
            let _key_signature = r.byte_array(MAX_KEY_SIGNATURE_BYTES)?;
            let _signer_uuid = r.optional(Reader::uuid)?;
        }
        MODERN_DEFAULT | MODERN_LAZY_SESSION => {}
        _ => unreachable!(),
    }

    if !r.is_empty() {
        return Err(VelocityError::TrailingBytes(r.remaining()));
    }

    Ok(ForwardedPlayer {
        address,
        uuid,
        name,
        properties,
    })
}

/// Parses a forwarded IP address string, stripping an optional IPv6 `%<zone>` scope ID.
fn parse_forwarded_ip(addr: &str) -> Result<IpAddr, VelocityError> {
    if let Some((base, zone)) = addr.split_once('%') {
        if zone.is_empty()
            || !zone
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(VelocityError::InvalidAddress);
        }
        let v6: Ipv6Addr = base.parse().map_err(|_| VelocityError::InvalidAddress)?;
        Ok(IpAddr::V6(v6))
    } else {
        addr.parse().map_err(|_| VelocityError::InvalidAddress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::VelocitySecret;
    use composter_java_protocol::codec::{WriteExt, encode_properties};

    const SECRET: &[u8] = b"super-secret-velocity-key";

    fn sign(secret: &[u8], body: &[u8]) -> Vec<u8> {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret).unwrap();
        mac.update(body);
        let tag = mac.finalize().into_bytes();
        let mut out = Vec::with_capacity(tag.len() + body.len());
        out.extend_from_slice(&tag);
        out.extend_from_slice(body);
        out
    }

    fn base_body(
        version: i32,
        addr: &str,
        uuid: Uuid,
        name: &str,
        props: &[GameProfileProperty],
    ) -> Vec<u8> {
        let mut body = Vec::new();
        body.put_varint(version);
        body.put_string(addr, MAX_ADDRESS_LEN).unwrap();
        body.put_uuid(&uuid);
        body.put_string(name, 16).unwrap();
        encode_properties(props, &mut body).unwrap();
        body
    }

    fn sample_props() -> Vec<GameProfileProperty> {
        vec![GameProfileProperty {
            name: "textures".into(),
            value: "eyJ0ZXh0dXJlcyI6e319".into(),
            signature: Some("c2lnbmF0dXJl".into()),
        }]
    }

    #[test]
    fn valid_v1_and_v4() {
        let uuid = Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef);
        let props = sample_props();
        for (version, addr) in [
            (MODERN_DEFAULT, "203.0.113.42"),
            (MODERN_LAZY_SESSION, "2001:db8::1"),
        ] {
            let body = base_body(version, addr, uuid, "Notch", &props);
            let payload = sign(SECRET, &body);
            let player = parse_and_verify(SECRET, &payload).unwrap();
            assert_eq!(player.address, addr.parse::<IpAddr>().unwrap());
            assert_eq!(player.uuid, uuid);
            assert_eq!(player.name, "Notch");
            assert_eq!(player.properties, props);
        }
    }

    #[test]
    fn valid_v2_with_key() {
        let uuid = Uuid::from_u128(2);
        let mut body = base_body(
            MODERN_FORWARDING_WITH_KEY,
            "198.51.100.7",
            uuid,
            "Alex",
            &[],
        );
        body.put_i64(1_700_000_000_000);
        body.put_byte_array(&[1u8; 294], MAX_KEY_BYTES).unwrap();
        body.put_byte_array(&[2u8; 256], MAX_KEY_SIGNATURE_BYTES)
            .unwrap();
        let payload = sign(SECRET, &body);
        let player = parse_and_verify(SECRET, &payload).unwrap();
        assert_eq!(player.name, "Alex");
        assert_eq!(player.uuid, uuid);
        assert!(player.properties.is_empty());
    }

    #[test]
    fn valid_v3_with_key_v2_some_and_none_signer() {
        let uuid = Uuid::from_u128(3);
        let signer = Uuid::from_u128(99);
        for maybe_signer in [None, Some(signer)] {
            let mut body = base_body(
                MODERN_FORWARDING_WITH_KEY_V2,
                "192.0.2.9",
                uuid,
                "Steve",
                &sample_props(),
            );
            body.put_i64(1_700_000_000_000);
            body.put_byte_array(&[3u8; 162], MAX_KEY_BYTES).unwrap();
            body.put_byte_array(&[4u8; 256], MAX_KEY_SIGNATURE_BYTES)
                .unwrap();
            match maybe_signer {
                Some(u) => {
                    body.put_bool(true);
                    body.put_uuid(&u);
                }
                None => body.put_bool(false),
            }
            let payload = sign(SECRET, &body);
            let player = parse_and_verify(SECRET, &payload).unwrap();
            assert_eq!(player.name, "Steve");
            assert_eq!(player.uuid, uuid);
        }
    }

    #[test]
    fn rejects_bad_signature_and_wrong_secret() {
        let body = base_body(MODERN_LAZY_SESSION, "127.0.0.1", Uuid::nil(), "Steve", &[]);
        let mut payload = sign(SECRET, &body);
        assert_eq!(
            parse_and_verify(b"wrong-secret", &payload),
            Err(VelocityError::InvalidSignature)
        );
        payload[0] ^= 0x01;
        assert_eq!(
            parse_and_verify(SECRET, &payload),
            Err(VelocityError::InvalidSignature)
        );
    }

    #[test]
    fn rejects_truncated_and_oversized_payloads() {
        assert_eq!(
            parse_and_verify(SECRET, &[0u8; 31]),
            Err(VelocityError::PayloadTooShort(31))
        );
        assert_eq!(
            parse_and_verify(SECRET, &[0u8; MAX_PAYLOAD_LEN + 1]),
            Err(VelocityError::PayloadTooLarge(MAX_PAYLOAD_LEN + 1))
        );
        // Valid signature over empty body -> EOF when reading version.
        let payload = sign(SECRET, &[]);
        assert_eq!(
            parse_and_verify(SECRET, &payload),
            Err(VelocityError::Decode(DecodeError::Eof))
        );
    }

    #[test]
    fn rejects_unsupported_versions() {
        for version in [0, 5, -1] {
            let body = base_body(version, "127.0.0.1", Uuid::nil(), "Steve", &[]);
            let payload = sign(SECRET, &body);
            assert_eq!(
                parse_and_verify(SECRET, &payload),
                Err(VelocityError::UnsupportedVersion(version))
            );
        }
    }

    #[test]
    fn rejects_invalid_ip_and_username() {
        let bad_ip = sign(
            SECRET,
            &base_body(MODERN_DEFAULT, "not-an-ip", Uuid::nil(), "Steve", &[]),
        );
        assert_eq!(
            parse_and_verify(SECRET, &bad_ip),
            Err(VelocityError::InvalidAddress)
        );

        let bad_name = sign(
            SECRET,
            &base_body(MODERN_DEFAULT, "127.0.0.1", Uuid::nil(), "bad name", &[]),
        );
        assert_eq!(
            parse_and_verify(SECRET, &bad_name),
            Err(VelocityError::InvalidUsername)
        );

        let empty_name = sign(
            SECRET,
            &base_body(MODERN_DEFAULT, "127.0.0.1", Uuid::nil(), "", &[]),
        );
        assert_eq!(
            parse_and_verify(SECRET, &empty_name),
            Err(VelocityError::InvalidUsername)
        );
    }

    #[test]
    fn rejects_trailing_bytes() {
        let mut body = base_body(MODERN_LAZY_SESSION, "127.0.0.1", Uuid::nil(), "Steve", &[]);
        body.push(0x42);
        let payload = sign(SECRET, &body);
        assert_eq!(
            parse_and_verify(SECRET, &payload),
            Err(VelocityError::TrailingBytes(1))
        );
    }

    #[test]
    fn ipv6_zone_id_handling() {
        let uuid = Uuid::from_u128(7);
        let ok_payload = sign(
            SECRET,
            &base_body(MODERN_LAZY_SESSION, "fe80::1%eth0", uuid, "ZoneOk", &[]),
        );
        let player = parse_and_verify(SECRET, &ok_payload).unwrap();
        assert_eq!(player.address, "fe80::1".parse::<IpAddr>().unwrap());

        for bad_addr in [
            "fe80::1%",
            "127.0.0.1%eth0",
            "fe80::1%eth0/1",
            "fe80::1%a%b",
        ] {
            let payload = sign(
                SECRET,
                &base_body(MODERN_LAZY_SESSION, bad_addr, uuid, "ZoneBad", &[]),
            );
            assert_eq!(
                parse_and_verify(SECRET, &payload),
                Err(VelocityError::InvalidAddress),
                "expected InvalidAddress for {bad_addr}"
            );
        }
    }

    #[test]
    fn rejects_empty_and_whitespace_secret() {
        let payload = sign(
            SECRET,
            &base_body(MODERN_DEFAULT, "127.0.0.1", Uuid::nil(), "Steve", &[]),
        );
        assert_eq!(
            parse_and_verify(b"", &payload),
            Err(VelocityError::EmptySecret)
        );
        assert_eq!(
            parse_and_verify(b"   \t\r\n", &payload),
            Err(VelocityError::EmptySecret)
        );
    }

    #[test]
    fn velocity_secret_debug_is_redacted() {
        let secret = VelocitySecret::from("my-top-secret-token");
        let rendered = format!("{secret:?}");
        assert_eq!(rendered, "[REDACTED]");
        assert!(!rendered.contains("my-top-secret-token"));
        assert_eq!(secret, VelocitySecret::new(b"my-top-secret-token".to_vec()));
        assert_ne!(secret, VelocitySecret::from("other"));
    }
}
