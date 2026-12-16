//! Opt-in verification and signed relay of Java chat. No client-provided trust anchors.
//! The 26.3 service signs ProfilePublicKey.Data using SHA1withRSA; the player's
//! separate RSA-2048 key signs PlayerChatMessage using SHA256withRSA.
mod cache;
mod history;
mod relay;
pub(crate) use relay::Publication;

use composter_core::session::ChatProof;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use composter_java_protocol::codec::Reader;
use composter_java_protocol::packets::play::serverbound::{Chat, ChatCommandSigned, ChatSessionUpdate};
use rsa::PublicKey;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::pkcs8::DecodePublicKey;
use rsa::signature::Verifier as _;
use rsa::traits::PublicKeyParts;
use sha1::Sha1;
use sha2::Sha256;
use uuid::Uuid;

use crate::{JavaConfig, StartError};

pub(crate) type Keys = Arc<[VerifyingKey<Sha1>]>;

pub(crate) async fn load_keys(config: &JavaConfig) -> Result<Option<Keys>, StartError> {
    let Some(path) = config.player_certificate_keys_file.clone() else {
        if config.relay_signed_chat {
            return Err(StartError::InvalidConfig(
                "relay_signed_chat requires player_certificate_keys_file",
            ));
        }
        if config.online_mode && config.enforce_secure_profile {
            tracing::warn!(
                "player_certificate_keys_file not configured: enforce_secure_profile checks \
                 signature presence only; chat signatures are NOT authenticated"
            );
        }
        return Ok(None);
    };
    if !config.online_mode || !config.enforce_secure_profile {
        return Err(StartError::InvalidConfig(
            "player_certificate_keys_file requires online_mode and enforce_secure_profile",
        ));
    }
    tokio::task::spawn_blocking(move || read_keys(&path))
        .await
        .ok()
        .flatten()
        .map(Some)
        .ok_or(StartError::InvalidConfig(
            "cannot read valid playerCertificateKeys from player_certificate_keys_file",
        ))
}

fn read_keys(path: &Path) -> Option<Keys> {
    const MAX_BYTES: u64 = 65536;
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut data = Vec::new();
    if file.take(MAX_BYTES + 1).read_to_end(&mut data).ok()? > MAX_BYTES as usize {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&data).ok()?;
    // profilePropertyKeys are NOT issuers of chat certificates.
    let entries = json.get("playerCertificateKeys")?.as_array()?;
    if !(1..=16).contains(&entries.len()) {
        return None;
    }
    let mut keys = Vec::new();
    for entry in entries {
        let der = STANDARD.decode(entry.get("publicKey")?.as_str()?).ok()?;
        let key = PublicKey::from_public_key_der(&der).ok()?;
        // authlib 10.0.77: MinecraftServicesKeyInfo.keyBitCount().
        if key.n().bit_width() != 4096 {
            return None;
        }
        keys.push(VerifyingKey::new(key));
    }
    Some(keys.into())
}

const INVALID_CERT: &str = "Invalid signature for profile public key.";
const EXPIRED_CERT: &str = "Expired profile public key.";
const INVALID_COMMAND: &str = "Invalid command signature.";
const INVALID_SIGNATURE: &str = "Invalid chat message signature.";
const MISSING_KEY: &str = "Chat disabled due to missing profile public key.";
const BROKEN_CHAIN: &str = "Chat disabled due to broken message chain.";

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Failure {
    Validation,
    Feedback(&'static str),
}

use Failure::{Feedback, Validation};

pub(crate) struct Verifier {
    player: Uuid,
    roots: Keys,
    active: Option<Session>,
    pub(crate) relay: bool,
    history: history::History,
    cache: cache::SignatureCache,
    announced: std::collections::HashMap<Uuid, Uuid>,
}

struct Session {
    certificate: ChatSessionUpdate,
    key: VerifyingKey<Sha256>,
    index: Option<i32>,
    last_timestamp: i64,
}

impl Verifier {
    pub(crate) fn new(player: Uuid, roots: Keys) -> Self {
        Self {
            player,
            roots,
            active: None,
            relay: false,
            history: history::History::default(),
            cache: Default::default(),
            announced: Default::default(),
        }
    }

    pub(crate) fn update(&mut self, cert: ChatSessionUpdate, now: i64) -> Result<(), &'static str> {
        if cert.expires_at < now {
            return Err(EXPIRED_CERT);
        }
        if let Some(active) = &self.active {
            let prior = &active.certificate;
            // Same ProfilePublicKey.Data: ignore even a changed session UUID.
            // A duplicate must never reset an index or mend a broken chain.
            if cert.expires_at == prior.expires_at
                && cert.key == prior.key
                && cert.key_signature == prior.key_signature
            {
                return Ok(());
            }
            if cert.expires_at < prior.expires_at {
                return Err(EXPIRED_CERT);
            }
            // The session UUID isn't signed by the issuer. Don't restart a link
            // under an old identity if a client presents a renewed certificate.
            if cert.session_id == prior.session_id || cert.expires_at == prior.expires_at {
                return Err(INVALID_CERT);
            }
        }

        let mut signed = Vec::with_capacity(24 + cert.key.len());
        signed.extend_from_slice(self.player.as_bytes());
        signed.extend_from_slice(&cert.expires_at.to_be_bytes());
        signed.extend_from_slice(&cert.key);
        if cert.key_signature.len() != 512 {
            return Err(INVALID_CERT);
        }
        let signature =
            Signature::try_from(cert.key_signature.as_slice()).map_err(|_| INVALID_CERT)?;
        if !self.roots.iter().any(|root| {
            root.as_ref().size() == cert.key_signature.len()
                && root.verify(&signed, &signature).is_ok()
        }) {
            return Err(INVALID_CERT);
        }
        let key = PublicKey::from_public_key_der(&cert.key).map_err(|_| INVALID_CERT)?;
        if key.n().bit_width() != 2048 {
            return Err(INVALID_CERT);
        }
        self.active = Some(Session {
            certificate: cert,
            key: VerifyingKey::new(key),
            index: Some(0),
            last_timestamp: 0, // SignedMessageChain starts at Instant.EPOCH.
        });
        Ok(())
    }

    // Vanilla acknowledges receiver history even for hidden chat. A hidden
    // message never reaches SignedMessageChain.decode or the application.
    pub(crate) fn hidden_chat(&mut self, packet: &Chat) -> Result<(), Failure> {
        self.history.update(
            packet.last_seen_offset,
            &packet.last_seen_acknowledged,
            packet.last_seen_checksum,
        )?;
        Ok(())
    }

    pub(crate) fn chat(&mut self, packet: &Chat, now: i64) -> Result<Option<ChatProof>, Failure> {
        let seen = self.history.update(
            packet.last_seen_offset,
            &packet.last_seen_acknowledged,
            packet.last_seen_checksum,
        )?;
        let index = self.verify(
            &packet.message,
            packet.timestamp,
            packet.salt,
            packet.signature.as_deref(),
            now,
            &seen,
        )?;
        Ok(self.relay.then(|| self.proof(packet, index, seen)))
    }

    pub(crate) fn command(&mut self, packet: &ChatCommandSigned, now: i64) -> Result<(), Failure> {
        let mut reader = Reader::new(&packet.signature_data);
        let timestamp = reader.i64().map_err(|_| Validation)?;
        let salt = reader.i64().map_err(|_| Validation)?;
        let count = reader.count(8).map_err(|_| Validation)?;
        // The supported 26.3 commands each take at most one MessageArgument.
        // Never trust the client's argument name or search the command for a signed suffix.
        if count > 1 {
            return Err(Validation);
        }
        let argument = if count == 1 {
            Some((
                reader.string(16).map_err(|_| Validation)?,
                reader.take(256).map_err(|_| Validation)?,
            ))
        } else {
            None
        };
        let offset = reader.varint().map_err(|_| Validation)?;
        let bits = reader.take(3).map_err(|_| Validation)?;
        let checksum = reader.i8().map_err(|_| Validation)?;
        if !reader.is_empty() {
            return Err(Validation);
        }
        let seen = self.history.update(offset, bits, checksum)?;
        match (signable(&packet.command)?, argument) {
            (None, None) => Ok(()),
            (Some((expected, content)), Some((name, signature))) if name == expected => self
                .verify(content, timestamp, salt, Some(signature), now, &seen)
                .map(|_| ()),
            (_, Some(_)) => {
                // Signed an argument the parsed command does not have. Vanilla's
                // collectSignedArguments breaks the chain rather than guessing its index.
                if let Some(active) = &mut self.active {
                    active.index = None;
                }
                Err(Feedback(INVALID_COMMAND))
            }
            (_, None) => Err(Feedback(INVALID_COMMAND)),
        }
    }

    pub(crate) fn unsigned_command(&self, command: &str) -> Result<(), Failure> {
        if signable(command)?.is_some() {
            return Err(Feedback(INVALID_COMMAND));
        }
        Ok(())
    }

    fn verify(
        &mut self,
        content: &str,
        timestamp: i64,
        salt: i64,
        signature: Option<&[u8]>,
        now: i64,
        seen: &[Arc<[u8]>],
    ) -> Result<i32, Failure> {
        let raw = signature.ok_or(Feedback(MISSING_KEY))?;
        let active = self.active.as_mut().ok_or(Feedback(MISSING_KEY))?;
        if active.certificate.expires_at < now {
            return Err(Feedback(EXPIRED_CERT));
        }
        let index = active.index.ok_or(Feedback(BROKEN_CHAIN))?;
        if timestamp < active.last_timestamp {
            active.index = None;
            return Err(Feedback("Out-of-order chat message."));
        }
        // PlayerChatMessage.updateSignature, SignedMessageLink, SignedMessageBody.
        let mut signed = Vec::with_capacity(64 + content.len());
        signed.extend_from_slice(&1i32.to_be_bytes());
        signed.extend_from_slice(self.player.as_bytes());
        signed.extend_from_slice(active.certificate.session_id.as_bytes());
        signed.extend_from_slice(&index.to_be_bytes());
        signed.extend_from_slice(&salt.to_be_bytes());
        signed.extend_from_slice(&timestamp.div_euclid(1000).to_be_bytes());
        signed.extend_from_slice(&(content.len() as i32).to_be_bytes());
        signed.extend_from_slice(content.as_bytes());
        signed.extend_from_slice(&(seen.len() as i32).to_be_bytes());
        for signature in seen {
            signed.extend_from_slice(signature);
        }
        if raw.len() != 256
            || !Signature::try_from(raw).is_ok_and(|sig| active.key.verify(&signed, &sig).is_ok())
        {
            active.index = None;
            return Err(Feedback(INVALID_SIGNATURE));
        }
        active.last_timestamp = timestamp;
        active.index = index.checked_add(1);
        Ok(index)
    }

    pub(crate) fn acknowledge(&mut self, offset: i32) -> Result<(), Failure> {
        self.history.offset(offset)
    }
}

fn split(input: &str) -> (&str, &str) {
    input.split_once(char::is_whitespace).unwrap_or((input, ""))
}

// Direct built-ins whose 26.3 tree contains minecraft:message. The bool
// distinguishes a leading recipient/target token from a message-only command.
fn message_argument(root: &str) -> Option<(&'static str, bool)> {
    match root {
        "say" | "teammsg" | "tm" => Some(("message", false)),
        "me" => Some(("action", false)),
        "msg" | "tell" | "w" => Some(("message", true)),
        "kick" | "ban" | "ban-ip" => Some(("reason", true)),
        _ => None,
    }
}

fn builtin(root: &str) -> &str {
    let root = root.trim_start_matches('/');
    root.strip_prefix("minecraft:").unwrap_or(root)
}

fn signable(input: &str) -> Result<Option<(&'static str, &str)>, Failure> {
    let input = input.trim_start().trim_start_matches('/').trim_start();
    let (root, rest) = split(input);
    let normalized = root.to_ascii_lowercase();
    let root = builtin(&normalized);
    if matches!(root, "execute" | "return") {
        // No nested signable nodes are advertised. Reject indirect messages
        // rather than inferring a signed substring without the full parse tree.
        let mut after_run = false;
        for word in rest.split_whitespace() {
            if after_run {
                if word == "/" {
                    continue;
                }
                if message_argument(builtin(&word.to_ascii_lowercase())).is_some() {
                    return Err(Feedback(INVALID_COMMAND));
                }
            }
            after_run = word.eq_ignore_ascii_case("run");
        }
        return Ok(None);
    }
    let Some((name, targeted)) = message_argument(root) else {
        return Ok(None);
    };
    let body = if targeted {
        split(rest.trim_start()).1
    } else {
        rest
    };
    Ok((!body.is_empty()).then_some((name, body)))
}

#[cfg(test)]
mod tests;
