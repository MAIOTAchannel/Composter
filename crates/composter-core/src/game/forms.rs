//! Server-driven forms, toasts and emotes (Bedrock Edition features that plugins use).

use super::Game;
use crate::extension::Event;
use crate::session::{Edition, ViewUpdate};

/// Forms a client may have open at once; older ones are forgotten (a closed form answers
/// with a cancel reason, which only the newest still needs).
const MAX_PENDING_FORMS: usize = 100;
/// Longest emote id accepted (emote ids are UUIDs).
const MAX_EMOTE_ID: usize = 64;
/// Longest emote the server relays, in ticks.
const MAX_EMOTE_TICKS: u32 = 1200;
/// Ticks between two emotes of one player.
const EMOTE_COOLDOWN: u64 = 20;

impl Game {
    /// Sends a form to a Bedrock player and returns its id. `None` for an unknown player, a
    /// Java player, or a form that is empty or too large.
    pub(super) fn open_form(&mut self, i: usize, json: &str) -> Option<u32> {
        if json.is_empty()
            || json.len() > crate::session::MAX_FORM_JSON
            || self.players[i].profile.edition != Edition::Bedrock
        {
            return None;
        }
        self.next_form_id = self.next_form_id.wrapping_add(1);
        let id = self.next_form_id;
        let p = &mut self.players[i];
        p.pending_forms.insert(id);
        while p.pending_forms.len() > MAX_PENDING_FORMS {
            p.pending_forms.pop_first();
        }
        p.send(ViewUpdate::Form {
            id,
            json: json.to_string(),
        });
        Some(id)
    }

    /// The client answered a form. Only forms the server opened and that are still pending are
    /// delivered, once.
    pub(super) fn form_response(&mut self, i: usize, id: u32, response: Option<String>) {
        if self.players[i].closing || !self.players[i].pending_forms.remove(&id) {
            return;
        }
        let mut event = Event::FormResponse {
            player: self.players[i].profile.uuid,
            form_id: id,
            response,
        };
        self.fire(&mut event);
    }

    /// The client plays an emote: everyone who sees the player gets it.
    pub(super) fn emote(&mut self, i: usize, emote: String, ticks: u32) {
        let now = self.ticks;
        let p = &mut self.players[i];
        if p.closing
            || p.dead
            || emote.is_empty()
            || emote.len() > MAX_EMOTE_ID
            || !emote.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            || now < p.emote_ready
        {
            return;
        }
        p.emote_ready = now + EMOTE_COOLDOWN;
        let update = ViewUpdate::Emote {
            entity_id: p.entity_id,
            emote,
            ticks: ticks.min(MAX_EMOTE_TICKS),
        };
        let id = p.entity_id;
        for observer in self.players.iter_mut() {
            if observer.visible.contains(&id) {
                observer.send(update.clone());
            }
        }
    }
}
