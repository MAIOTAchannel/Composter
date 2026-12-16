//! An authenticated envelope is never reconstructed by matching text to a
//! shared queue. One immutable value follows the original action through the
//! core event; no user or plugin API can construct its private concrete type.
use super::{Arc, Chat, ChatProof, ChatSessionUpdate, Keys, Uuid, Verifier};
use composter_java_protocol::packets::play::clientbound as out;

pub(crate) enum Publication {
    Skip,
    Ready(Option<out::PlayerInfoUpdate>),
}

struct Envelope {
    domain: Keys,
    sender: Uuid,
    session: ChatSessionUpdate,
    index: i32,
    message: String,
    timestamp: i64,
    salt: i64,
    signature: Arc<[u8]>,
    seen: Vec<Arc<[u8]>>,
}

impl Verifier {
    pub(super) fn proof(&self, packet: &Chat, index: i32, seen: Vec<Arc<[u8]>>) -> ChatProof {
        let session = self.active.as_ref().expect("checked session");
        ChatProof(Arc::new(Envelope {
            domain: self.roots.clone(),
            sender: self.player,
            session: session.certificate.clone(),
            index,
            message: packet.message.clone(),
            timestamp: packet.timestamp,
            salt: packet.salt,
            signature: packet
                .signature
                .as_deref()
                .expect("checked signature")
                .into(),
            seen,
        }))
    }

    /// A new play listener also starts a new client chat index and player list.
    /// A configuration transition must not reset the sender's signature chain.
    pub(crate) fn restart_play(&mut self) {
        self.announced.clear();
        self.history = Default::default();
        self.cache = Default::default();
    }

    pub(crate) fn forget(&mut self, player: &Uuid) {
        self.announced.remove(player);
    }

    pub(crate) fn pack_deletion(&self, signature: &[u8]) -> out::PackedSignature {
        self.cache.pack(signature)
    }

    /// Do not attach an untrusted signature to a different sender, body or frontend.
    pub(crate) fn relay_to(
        &mut self,
        proof: &ChatProof,
        packet: &mut out::PlayerChat,
        now: i64,
    ) -> Result<Publication, &'static str> {
        let Some(envelope) = proof.0.downcast_ref::<Envelope>().filter(|msg| {
            self.relay
                && Arc::ptr_eq(&self.roots, &msg.domain)
                && packet.sender == msg.sender
                && packet.content == msg.message
                && msg.session.expires_at >= now
        }) else {
            // Do not disconnect other recipients if a sender's certificate
            // expired in the core queue or its proof belongs to a different domain.
            return Ok(Publication::Skip);
        };
        self.history
            .sent(envelope.signature.clone())
            .map_err(|_| "Too many pending chats")?;
        packet.signature = Some(envelope.signature.to_vec());
        packet.index = envelope.index;
        packet.timestamp = envelope.timestamp;
        packet.salt = envelope.salt;
        packet.last_seen = self.cache.publish(&envelope.seen, envelope.signature.clone());
        // Just-in-time publication also covers clients who joined after session
        // registration and those who missed earlier, cancelled messages.
        if self
            .announced
            .insert(packet.sender, envelope.session.session_id)
            == Some(envelope.session.session_id)
        {
            return Ok(Publication::Ready(None));
        }
        let mut entry = out::PlayerInfoEntry::new(packet.sender, "");
        entry.chat_session = Some(envelope.session.clone());
        Ok(Publication::Ready(Some(out::PlayerInfoUpdate {
            actions: out::player_info_action::INITIALIZE_CHAT,
            entries: vec![entry],
        })))
    }
}
