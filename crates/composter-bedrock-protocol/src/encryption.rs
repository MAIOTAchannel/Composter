//! Protocol encryption (online mode): the handshake and the batch cipher.
//!
//! ```text
//! S -> C  ServerToClientHandshake   JWT, ES384, header x5u = server key (base64 DER),
//!                                   claim {"salt": base64(16 random bytes)}      (plaintext frame)
//! both    key = SHA-256(salt || ECDH(server secret, client key) x-coordinate)    (32 bytes)
//! C -> S  ClientToServerHandshake   first frame of the encrypted stream
//! ```
//!
//! Sources: gophertunnel `minecraft/conn.go` (`enableEncryption`, `encryptionKey`,
//! `handleServerToClientHandshake`) and `protocol/packet/{encryption,encoder,decoder}.go`;
//! CloudburstMC/Protocol `EncryptionUtils` (`getSecretKey`, `createHandshakeJwt`, `createCipher`)
//! and `BedrockEncryption{En,De}coder`.
//!
//! # The encrypted frame
//!
//! Encryption wraps everything after the `0xFE` byte, i.e. the compression marker and the
//! (compressed) packet body. For each frame the sender computes
//! `checksum = SHA-256(counter_le64 || payload || key)[..8]` over that payload, appends it and
//! encrypts payload and checksum together. The cipher is AES-256 in CTR mode (a 128-bit big-endian
//! counter), one continuous stream per direction. The IV is `key[..12] || 00 00 00 02`
//! (protocols from 428 on; older ones used CFB8). The counter starts at 0 for each direction and
//! counts frames, so a replayed, dropped, reordered or tampered frame fails the check.
//!
//! The server enables the cipher right after sending the handshake; the client enables its send
//! side after receiving it, so its first encrypted frame is `ClientToServerHandshake`.
//!
//! No per-version difference between 2225 and 2259 exists here.

use crate::auth::ClientKey;
use crate::batch::BatchCipher;
use crate::error::{ProtocolError, Result};
use crate::forge::SigningIdentity;
use aes::Aes256;
use aes::cipher::{KeyIvInit, StreamCipher};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ctr::Ctr128BE;
use p384::PublicKey;
use p384::SecretKey;
use p384::ecdsa::signature::Signer as _;
use p384::ecdsa::signature::Verifier as _;
use p384::ecdsa::{Signature, SigningKey, VerifyingKey};
use p384::elliptic_curve::Generate as _;
use p384::pkcs8::{DecodePublicKey, EncodePublicKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Bytes of salt in the handshake token.
pub const SALT_LEN: usize = 16;
/// Bytes of checksum appended to every encrypted frame.
pub const CHECKSUM_LEN: usize = 8;
/// A handshake token larger than this is refused (the vanilla client allows 16 KiB, see
/// `developer_notes/r26u4/bug_1630369.md` of bedrock-protocol-docs).
const MAX_HANDSHAKE_JWT: usize = 16 * 1024;

type Stream = Ctr128BE<Aes256>;

/// `SHA-256(salt || shared secret)`.
pub fn derive_key(salt: &[u8], shared_secret: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(salt);
    hash.update(shared_secret);
    hash.finalize().into()
}

/// The CTR IV: the first 12 key bytes followed by `00 00 00 02`.
fn iv(key: &[u8; 32]) -> [u8; 16] {
    let mut iv = [0u8; 16];
    iv[..12].copy_from_slice(&key[..12]);
    iv[15] = 2;
    iv
}

/// `SHA-256(counter_le64 || payload || key)[..8]`.
pub fn checksum(counter: u64, payload: &[u8], key: &[u8; 32]) -> [u8; CHECKSUM_LEN] {
    let mut hash = Sha256::new();
    hash.update(counter.to_le_bytes());
    hash.update(payload);
    hash.update(key);
    let digest = hash.finalize();
    let mut out = [0u8; CHECKSUM_LEN];
    out.copy_from_slice(&digest[..CHECKSUM_LEN]);
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Both directions of one encrypted connection: stream ciphers and frame counters.
pub struct SessionCipher {
    key: [u8; 32],
    send: Stream,
    receive: Stream,
    send_counter: u64,
    receive_counter: u64,
    /// Set by the first frame that fails verification; the stream is out of step after that, so
    /// nothing is accepted any more.
    failed: bool,
}

impl SessionCipher {
    pub fn new(key: [u8; 32]) -> Self {
        let iv = iv(&key);
        Self {
            key,
            send: Stream::new(&key.into(), &iv.into()),
            receive: Stream::new(&key.into(), &iv.into()),
            send_counter: 0,
            receive_counter: 0,
            failed: false,
        }
    }
}

impl std::fmt::Debug for SessionCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The key never goes into logs.
        f.debug_struct("SessionCipher")
            .field("send_counter", &self.send_counter)
            .field("receive_counter", &self.receive_counter)
            .finish_non_exhaustive()
    }
}

impl BatchCipher for SessionCipher {
    fn encrypt(&mut self, mut payload: Vec<u8>) -> Vec<u8> {
        let sum = checksum(self.send_counter, &payload, &self.key);
        self.send_counter = self.send_counter.wrapping_add(1);
        payload.extend_from_slice(&sum);
        self.send.apply_keystream(&mut payload);
        payload
    }

    fn decrypt(&mut self, mut payload: Vec<u8>) -> Result<Vec<u8>> {
        if self.failed {
            return Err(ProtocolError::Encryption("stream already failed"));
        }
        if payload.len() < CHECKSUM_LEN {
            self.failed = true;
            return Err(ProtocolError::Encryption("frame shorter than its checksum"));
        }
        self.receive.apply_keystream(&mut payload);
        let split = payload.len() - CHECKSUM_LEN;
        let expected = checksum(self.receive_counter, &payload[..split], &self.key);
        self.receive_counter = self.receive_counter.wrapping_add(1);
        if !constant_time_eq(&expected, &payload[split..]) {
            self.failed = true;
            return Err(ProtocolError::Encryption("invalid checksum"));
        }
        payload.truncate(split);
        Ok(payload)
    }
}

/// What the server sends and keeps for one handshake.
#[derive(Debug)]
pub struct ServerHandshake {
    /// The `ServerToClientHandshake` token (send it in a plaintext frame).
    pub jwt: String,
    /// The cipher to install right after that frame went out.
    pub cipher: SessionCipher,
}

fn jwt_part(value: &Value) -> String {
    URL_SAFE_NO_PAD.encode(value.to_string())
}

/// Server side: a fresh P-384 key and salt, the signed handshake token and the derived cipher.
/// Costs one signature and one ECDH, so call it only for an authenticated client.
pub fn server_handshake(client_key: &ClientKey) -> Result<ServerHandshake> {
    let secret = SecretKey::generate();
    let salt: [u8; SALT_LEN] = rand::random();
    let public = secret.public_key();
    let x5u = STANDARD.encode(
        public
            .to_public_key_der()
            .map_err(|_| ProtocolError::Encryption("cannot encode the server key"))?
            .as_bytes(),
    );
    let input = format!(
        "{}.{}",
        jwt_part(&json!({ "alg": "ES384", "x5u": x5u })),
        jwt_part(&json!({ "salt": STANDARD.encode(salt) }))
    );
    let signature: Signature = SigningKey::from(&secret).sign(input.as_bytes());
    let jwt = format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()));
    let shared = secret.diffie_hellman(&client_key.0);
    let key = derive_key(&salt, shared.raw_secret_bytes().as_slice());
    Ok(ServerHandshake {
        jwt,
        cipher: SessionCipher::new(key),
    })
}

/// Client side (tests and bots): verify the handshake token, derive the same cipher.
pub fn client_handshake(jwt: &[u8], identity: &SigningIdentity) -> Result<SessionCipher> {
    const BAD: ProtocolError = ProtocolError::Encryption("invalid handshake token");
    if jwt.len() > MAX_HANDSHAKE_JWT {
        return Err(BAD);
    }
    let jwt = std::str::from_utf8(jwt).map_err(|_| BAD)?;
    let mut parts = jwt.split('.');
    let (Some(h), Some(p), Some(s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(BAD);
    };
    let decode = |part: &str| -> Result<Value> {
        let bytes = URL_SAFE_NO_PAD
            .decode(part.trim_end_matches('='))
            .map_err(|_| BAD)?;
        serde_json::from_slice(&bytes).map_err(|_| BAD)
    };
    let header = decode(h)?;
    if header.get("alg").and_then(Value::as_str) != Some("ES384") {
        return Err(BAD);
    }
    let x5u = header.get("x5u").and_then(Value::as_str).ok_or(BAD)?;
    let der = STANDARD.decode(x5u).map_err(|_| BAD)?;
    let server_key = PublicKey::from_public_key_der(&der).map_err(|_| BAD)?;
    let signature = Signature::from_slice(
        &URL_SAFE_NO_PAD
            .decode(s.trim_end_matches('='))
            .map_err(|_| BAD)?,
    )
    .map_err(|_| BAD)?;
    VerifyingKey::from(&server_key)
        .verify(format!("{h}.{p}").as_bytes(), &signature)
        .map_err(|_| BAD)?;
    let salt = decode(p)?;
    let salt = salt.get("salt").and_then(Value::as_str).ok_or(BAD)?;
    // Servers send the salt with or without padding.
    let salt = STANDARD
        .decode(format!(
            "{}{}",
            salt.trim_end_matches('='),
            "=".repeat((4 - salt.trim_end_matches('=').len() % 4) % 4)
        ))
        .map_err(|_| BAD)?;
    let shared = identity.secret().diffie_hellman(&server_key);
    Ok(SessionCipher::new(derive_key(
        &salt,
        shared.raw_secret_bytes().as_slice(),
    )))
}
