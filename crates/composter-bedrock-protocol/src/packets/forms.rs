//! Server-driven forms, toasts and emotes. Layouts follow Mojang's `ModalFormRequestPacket`,
//! `ModalFormResponsePacket`, `ToastRequestPacket` and `EmotePacket` schemas, which did not
//! change between 2225 and 2259.

use super::PacketBody;
use crate::codec::{Reader, Writer};
use crate::error::Result;
use crate::version::ProtocolVersion;

/// Longest form JSON the server will read or write.
pub const MAX_FORM_JSON: usize = 1 << 20;

/// `ModalFormCancelReason`.
pub mod form_cancel {
    pub const USER_CLOSED: u8 = 0;
    pub const USER_BUSY: u8 = 1;
}

/// A form for the client to show (ID 100, server to client). The JSON is the form definition.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModalFormRequest {
    pub form_id: u32,
    pub json: String,
}

impl PacketBody for ModalFormRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u32(self.form_id);
        w.string(&self.json);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            form_id: r.var_u32()?,
            json: r.string_max(MAX_FORM_JSON)?,
        })
    }
}

/// The answer to a form (ID 101, client to server): the response JSON, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModalFormResponse {
    pub form_id: u32,
    pub response: Option<String>,
    pub cancel_reason: Option<u8>,
}

impl PacketBody for ModalFormResponse {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u32(self.form_id);
        w.optional(&self.response, |w, s| w.string(s));
        w.optional(&self.cancel_reason, |w, v| w.u8(*v));
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            form_id: r.var_u32()?,
            response: r.optional(|r| r.string_max(MAX_FORM_JSON))?,
            cancel_reason: r.optional(|r| r.u8())?,
        })
    }
}

/// Closes the server form the client shows (ID 310; `ClientboundCloseFormPacket`, no fields; the
/// same in 2225 and 2259). Without a server form on the screen it does nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClientboundCloseForm;

impl PacketBody for ClientboundCloseForm {
    fn encode(&self, _: &mut Writer, _: ProtocolVersion) -> Result<()> {
        Ok(())
    }

    fn decode(_: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self)
    }
}

/// A small pop-up at the top of the screen (ID 186, server to client).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ToastRequest {
    pub title: String,
    pub content: String,
}

impl PacketBody for ToastRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.title);
        w.string(&self.content);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            title: r.string_max(1024)?,
            content: r.string_max(4096)?,
        })
    }
}

/// `EmotePacket` flag: the emote was started by the server.
pub const EMOTE_FLAG_SERVER_SIDE: u8 = 1;
/// `EmotePacket` flag: the emote does not appear in chat.
pub const EMOTE_FLAG_MUTE_CHAT: u8 = 2;

/// A player plays an emote (ID 138, both directions).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Emote {
    pub entity_runtime_id: u64,
    pub emote_id: String,
    pub length_ticks: u32,
    pub xuid: String,
    pub platform_id: String,
    pub flags: u8,
}

impl PacketBody for Emote {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u64(self.entity_runtime_id);
        w.string(&self.emote_id);
        w.var_u32(self.length_ticks);
        w.string(&self.xuid);
        w.string(&self.platform_id);
        w.u8(self.flags);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            entity_runtime_id: r.var_u64()?,
            emote_id: r.string_max(128)?,
            length_ticks: r.var_u32()?,
            xuid: r.string_max(64)?,
            platform_id: r.string_max(128)?,
            flags: r.u8()?,
        })
    }
}
