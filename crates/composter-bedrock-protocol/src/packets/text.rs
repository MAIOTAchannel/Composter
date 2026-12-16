//! Chat: the classic `Text` packet and the signed `Chat` packet that exists from 2259.

use super::PacketBody;
use crate::codec::{Reader, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;

pub mod text_type {
    pub const RAW: u8 = 0;
    pub const CHAT: u8 = 1;
    pub const TRANSLATION: u8 = 2;
    pub const POPUP: u8 = 3;
    pub const JUKEBOX_POPUP: u8 = 4;
    pub const TIP: u8 = 5;
    pub const SYSTEM: u8 = 6;
    pub const WHISPER: u8 = 7;
    pub const ANNOUNCEMENT: u8 = 8;
    pub const OBJECT_WHISPER: u8 = 9;
    pub const OBJECT: u8 = 10;
    pub const OBJECT_ANNOUNCEMENT: u8 = 11;
}

const MAX_MESSAGE: usize = 65536;
/// Translation parameters a `Text` may carry; checked before any is read.
const MAX_PARAMETERS: usize = 4;

/// How a text type lays out its fields.
enum Category {
    /// 0: message only.
    MessageOnly,
    /// 1: source name and message.
    Authored,
    /// 2: message and parameter list.
    WithParameters,
}

fn category(text_type: u8) -> Result<Category> {
    use text_type::*;
    match text_type {
        RAW | TIP | SYSTEM | OBJECT_WHISPER | OBJECT | OBJECT_ANNOUNCEMENT => {
            Ok(Category::MessageOnly)
        }
        CHAT | WHISPER | ANNOUNCEMENT => Ok(Category::Authored),
        TRANSLATION | POPUP | JUKEBOX_POPUP => Ok(Category::WithParameters),
        other => Err(ProtocolError::InvalidValue {
            what: "text type",
            value: i64::from(other),
        }),
    }
}

/// A chat/system/popup message.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Text {
    pub needs_translation: bool,
    pub text_type: u8,
    /// Sender name for chat, whisper and announcement.
    pub source_name: String,
    pub message: String,
    /// Translation parameters (at most 4).
    pub parameters: Vec<String>,
    /// 2259 only (`Translation`/`Popup`/`JukeboxPopup`): queue the message instead of replacing
    /// the current popup. Not on the wire in 2225.
    pub queue: bool,
    pub xuid: String,
    pub platform_chat_id: String,
    pub filtered_message: Option<String>,
}

impl Text {
    pub fn raw(message: impl Into<String>) -> Self {
        Self {
            text_type: text_type::RAW,
            message: message.into(),
            ..Self::default()
        }
    }

    pub fn chat(source: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            text_type: text_type::CHAT,
            source_name: source.into(),
            message: message.into(),
            ..Self::default()
        }
    }
}

impl PacketBody for Text {
    fn encode(&self, w: &mut Writer, version: ProtocolVersion) -> Result<()> {
        let cat = category(self.text_type)?;
        if self.message.is_empty() {
            return Err(ProtocolError::InvalidValue {
                what: "empty text message",
                value: 0,
            });
        }
        w.bool(self.needs_translation);
        w.u8(match cat {
            Category::MessageOnly => 0,
            Category::Authored => 1,
            Category::WithParameters => 2,
        });
        w.u8(self.text_type);
        match cat {
            Category::MessageOnly => w.string(&self.message),
            Category::Authored => {
                w.string(&self.source_name);
                w.string(&self.message);
            }
            Category::WithParameters => {
                w.string(&self.message);
                w.array_with(&self.parameters, |w, p| w.string(p));
                // Difference 2225 -> 2259: a trailing "queue" flag after the parameters.
                if version.at_least(ProtocolVersion::V2259) {
                    w.bool(self.queue);
                }
            }
        }
        w.string(&self.xuid);
        w.string(&self.platform_chat_id);
        w.optional(&self.filtered_message, |w, s| w.string(s));
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, version: ProtocolVersion) -> Result<Self> {
        let needs_translation = r.bool()?;
        let wire_category = r.u8()?;
        let text_type = r.u8()?;
        let cat = category(text_type)?;
        let expected = match cat {
            Category::MessageOnly => 0,
            Category::Authored => 1,
            Category::WithParameters => 2,
        };
        if wire_category != expected {
            return Err(ProtocolError::InvalidValue {
                what: "text category",
                value: i64::from(wire_category),
            });
        }
        let mut t = Text {
            needs_translation,
            text_type,
            ..Text::default()
        };
        match cat {
            Category::MessageOnly => t.message = r.string_max(MAX_MESSAGE)?,
            Category::Authored => {
                t.source_name = r.string_max(256)?;
                t.message = r.string_max(MAX_MESSAGE)?;
            }
            Category::WithParameters => {
                t.message = r.string_max(MAX_MESSAGE)?;
                t.parameters = r.array_with_max(1, MAX_PARAMETERS, "text parameters", |r| {
                    r.string_max(MAX_MESSAGE)
                })?;
                if version.at_least(ProtocolVersion::V2259) {
                    t.queue = r.bool()?;
                }
            }
        }
        t.xuid = r.string_max(64)?;
        t.platform_chat_id = r.string_max(256)?;
        t.filtered_message = r.optional(|r| r.string_max(MAX_MESSAGE))?;
        Ok(t)
    }
}

/// Optional decorations of a signed chat message.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatFormatting {
    pub name_prefix: Option<String>,
    pub name_postfix: Option<String>,
    pub message_prefix: Option<String>,
    pub message_postfix: Option<String>,
}

/// Signed chat message (new in 2259, ID 361). Layout taken from Cloudburst's
/// `ChatSerializer_v2259`; no reference client was available to confirm it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Chat {
    pub key_id: String,
    pub sender_id: String,
    pub message_id: String,
    pub scan_text: String,
    pub redacted_text: String,
    pub author_name: String,
    pub signature: String,
    pub room_id: Option<String>,
    pub formatting: Option<ChatFormatting>,
}

impl PacketBody for Chat {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        for s in [
            &self.key_id,
            &self.sender_id,
            &self.message_id,
            &self.scan_text,
            &self.redacted_text,
            &self.author_name,
            &self.signature,
        ] {
            w.string(s);
        }
        w.optional(&self.room_id, |w, s| w.string(s));
        w.optional(&self.formatting, |w, f| {
            for field in [
                &f.name_prefix,
                &f.name_postfix,
                &f.message_prefix,
                &f.message_postfix,
            ] {
                w.optional(field, |w, s| w.string(s));
            }
        });
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let key_id = r.string_max(128)?;
        let sender_id = r.string_max(64)?;
        let message_id = r.string_max(64)?;
        let scan_text = r.string_max(512)?;
        let redacted_text = r.string_max(512)?;
        let author_name = r.string_max(192)?;
        let signature = r.string_max(256)?;
        let room_id = r.optional(|r| r.string_max(128))?;
        let formatting = r.optional(|r| {
            Ok(ChatFormatting {
                name_prefix: r.optional(|r| r.string_max(64))?,
                name_postfix: r.optional(|r| r.string_max(64))?,
                message_prefix: r.optional(|r| r.string_max(64))?,
                message_postfix: r.optional(|r| r.string_max(64))?,
            })
        })?;
        Ok(Self {
            key_id,
            sender_id,
            message_id,
            scan_text,
            redacted_text,
            author_name,
            signature,
            room_id,
            formatting,
        })
    }
}

pub mod title_action {
    pub const CLEAR: i32 = 0;
    pub const RESET: i32 = 1;
    pub const SET_TITLE: i32 = 2;
    pub const SET_SUBTITLE: i32 = 3;
    pub const SET_ACTION_BAR: i32 = 4;
    pub const SET_DURATIONS: i32 = 5;
}

/// Title, subtitle, action bar or fade timings (ID 88).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SetTitle {
    pub action_type: i32,
    pub text: String,
    pub fade_in: i32,
    pub stay: i32,
    pub fade_out: i32,
    pub xuid: String,
    pub platform_online_id: String,
    pub filtered_message: String,
}

impl PacketBody for SetTitle {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_i32(self.action_type);
        w.string(&self.text);
        w.var_i32(self.fade_in);
        w.var_i32(self.stay);
        w.var_i32(self.fade_out);
        w.string(&self.xuid);
        w.string(&self.platform_online_id);
        w.string(&self.filtered_message);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            action_type: r.var_i32()?,
            text: r.string_max(MAX_MESSAGE)?,
            fade_in: r.var_i32()?,
            stay: r.var_i32()?,
            fade_out: r.var_i32()?,
            xuid: r.string_max(64)?,
            platform_online_id: r.string_max(256)?,
            filtered_message: r.string_max(MAX_MESSAGE)?,
        })
    }
}

/// Removes a scoreboard objective (ID 106).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoveObjective {
    pub objective_name: String,
}

impl PacketBody for RemoveObjective {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.objective_name);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self { objective_name: r.string_max(256)? })
    }
}

/// Shows an objective in a display slot: `list`, `sidebar` or `belowname` (ID 107).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SetDisplayObjective {
    pub display_slot: String,
    pub objective_name: String,
    pub display_name: String,
    pub criteria_name: String,
    /// 0 ascending, 1 descending.
    pub sort_order: i32,
}

impl PacketBody for SetDisplayObjective {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.display_slot);
        w.string(&self.objective_name);
        w.string(&self.display_name);
        w.string(&self.criteria_name);
        w.var_i32(self.sort_order);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            display_slot: r.string_max(64)?,
            objective_name: r.string_max(256)?,
            display_name: r.string_max(MAX_MESSAGE)?,
            criteria_name: r.string_max(256)?,
            sort_order: r.var_i32()?,
        })
    }
}

/// One score of a [`SetScore`]; a fake player carries a custom name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScoreEntry {
    pub scoreboard_id: i64,
    pub objective_name: String,
    pub score: i32,
    pub custom_name: String,
    /// The player or entity the entry stands for (the scoreboard identity registered for it);
    /// `None` is a fake player named `custom_name`.
    pub identity: Option<i64>,
}

/// Changes (`action_type` 0) or removes (1) scores (ID 108).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SetScore {
    pub action_type: u8,
    pub entries: Vec<ScoreEntry>,
}

impl PacketBody for SetScore {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.u8(self.action_type);
        w.count(self.entries.len());
        for e in &self.entries {
            w.var_i64(e.scoreboard_id);
            w.string(&e.objective_name);
            w.i32(e.score);
            if self.action_type == 0 {
                match e.identity {
                    Some(id) => {
                        w.u8(1); // a player
                        w.var_i64(id);
                    }
                    None => {
                        w.u8(3); // a fake player
                        w.string(&e.custom_name);
                    }
                }
            }
        }
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let action_type = r.u8()?;
        let entries = r.array_with_max(10, 4096, "score entries", |r| {
            let scoreboard_id = r.var_i64()?;
            let objective_name = r.string_max(256)?;
            let score = r.i32()?;
            let mut custom_name = String::new();
            let mut identity = None;
            if action_type == 0 {
                match r.u8()? {
                    3 => custom_name = r.string_max(256)?,
                    _ => identity = Some(r.var_i64()?),
                }
            }
            Ok(ScoreEntry { scoreboard_id, objective_name, score, custom_name, identity })
        })?;
        Ok(Self { action_type, entries })
    }
}