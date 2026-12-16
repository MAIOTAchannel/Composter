//! Chat and commands typed by players.

use super::{Game, MAX_CHAT_CHARS, MAX_COMMAND_CHARS};
use crate::extension::{CommandSource, Event};
use crate::session::{ChatProof, ViewUpdate};

impl Game {
    /// Sends chat to everybody: Java clients get the chat packet `java` when the server is set to
    /// send those, every other client (and every Java client otherwise) the plain system message.
    pub(super) fn broadcast_chat(&mut self, java: ViewUpdate, plain: String) {
        let packets = self.config.java_chat_packets;
        for p in &mut self.players {
            // ServerPlayer.acceptsChatMessages; keep this distinction before the
            // optional conversion into a plain system packet, never parse text.
            if !p.receive_player_chat {
                continue;
            }
            if packets && p.profile.edition == crate::session::Edition::Java {
                p.send(java.clone());
            } else {
                p.send(ViewUpdate::SystemMessage(plain.clone()));
            }
        }
    }

    pub(super) fn chat(&mut self, i: usize, text: String, proof: Option<ChatProof>) {
        if text.is_empty() {
            return;
        }
        let threshold = self.config.chat_spam_threshold_seconds;
        let p = &mut self.players[i];
        if text.chars().count() > MAX_CHAT_CHARS {
            tracing::warn!(name = %p.profile.name, "dropping over-long chat message");
            return;
        }
        if !p.charge_spam(false, threshold) {
            return;
        }
        let original = proof.as_ref().map(|_| text.clone());
        let mut event = Event::PlayerChat {
            player: p.profile.uuid,
            message: text,
            cancelled: false,
        };
        self.fire(&mut event);
        // A sender kicked by the extension during the event does not get to speak.
        if let Event::PlayerChat {
            message,
            cancelled: false,
            ..
        } = event
            && !message.is_empty()
            && !self.players[i].closing
        {
            let sender = self.players[i].profile.uuid;
            let name = self.players[i].profile.name.clone();
            let plain = format!("<{name}> {message}");
            // A plugin replacement must not disclose the original in an unsigned
            // decoration, nor advance signed history on any receiving client.
            if original.is_some_and(|text| text != message) {
                self.broadcast_chat(ViewUpdate::SystemMessage(plain.clone()), plain);
            } else {
                self.broadcast_chat(ViewUpdate::PlayerChat { sender, name, message, proof }, plain);
            }
        }
    }

    pub(super) fn command(&mut self, i: usize, line: &str) {
        let threshold = self.config.command_spam_threshold_seconds;
        let p = &mut self.players[i];
        if line.trim().is_empty() {
            return;
        }
        if line.chars().count() > MAX_COMMAND_CHARS {
            tracing::warn!(name = %p.profile.name, "dropping over-long command");
            return;
        }
        if !p.charge_spam(true, threshold) {
            return;
        }
        let uuid = p.profile.uuid;
        let mut event = Event::Command {
            source: CommandSource::Player(uuid),
            line: line.to_string(),
            handled: false,
        };
        self.fire(&mut event);
        if !matches!(event, Event::Command { handled: true, .. })
            && self
                .player_index(uuid)
                .is_some_and(|idx| !self.players[idx].closing)
        {
            self.run_core_command(CommandSource::Player(uuid), line);
        }
    }
}
