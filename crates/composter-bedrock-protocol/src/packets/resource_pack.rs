//! Resource pack negotiation. A server without packs still has to run through it.

use super::PacketBody;
use crate::codec::{Reader, Writer};
use crate::error::{ProtocolError, Result};
use crate::version::ProtocolVersion;
use uuid::Uuid;

/// Limit the size of a single client download list.
const MAX_PACKS_TO_DOWNLOAD: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TexturePackInfo {
    pub uuid: Uuid,
    pub version: String,
    pub size: u64,
    pub content_key: String,
    pub sub_pack_name: String,
    pub content_identity: String,
    pub has_scripts: bool,
    pub addon_pack: bool,
    pub rtx_enabled: bool,
    pub download_url: String,
}

impl TexturePackInfo {
    fn encode(&self, w: &mut Writer) {
        w.uuid(&self.uuid);
        w.string(&self.version);
        w.u64(self.size);
        w.string(&self.content_key);
        w.string(&self.sub_pack_name);
        w.string(&self.content_identity);
        w.bool(self.has_scripts);
        w.bool(self.addon_pack);
        w.bool(self.rtx_enabled);
        w.string(&self.download_url);
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            uuid: r.uuid()?,
            version: r.string()?,
            size: r.u64()?,
            content_key: r.string()?,
            sub_pack_name: r.string()?,
            content_identity: r.string()?,
            has_scripts: r.bool()?,
            addon_pack: r.bool()?,
            rtx_enabled: r.bool()?,
            download_url: r.string()?,
        })
    }
}

/// Sent right after `PlayStatus(LoginSuccess)`. Empty `texture_packs` means "nothing to download".
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResourcePacksInfo {
    pub texture_pack_required: bool,
    pub has_addons: bool,
    pub has_scripts: bool,
    pub force_disable_vibrant_visuals: bool,
    pub world_template_uuid: Uuid,
    pub world_template_version: String,
    pub texture_packs: Vec<TexturePackInfo>,
}

impl PacketBody for ResourcePacksInfo {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.bool(self.texture_pack_required);
        w.bool(self.has_addons);
        w.bool(self.has_scripts);
        w.bool(self.force_disable_vibrant_visuals);
        w.uuid(&self.world_template_uuid);
        w.string(&self.world_template_version);
        w.array_with(&self.texture_packs, |w, p| p.encode(w));
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            texture_pack_required: r.bool()?,
            has_addons: r.bool()?,
            has_scripts: r.bool()?,
            force_disable_vibrant_visuals: r.bool()?,
            world_template_uuid: r.uuid()?,
            world_template_version: r.string()?,
            texture_packs: r.array_with(16, TexturePackInfo::decode)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StackResourcePack {
    pub uuid: String,
    pub version: String,
    pub sub_pack_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Experiment {
    pub name: String,
    pub enabled: bool,
}

impl Experiment {
    pub(crate) fn encode(&self, w: &mut Writer) {
        w.string(&self.name);
        w.bool(self.enabled);
    }
    pub(crate) fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self {
            name: r.string()?,
            enabled: r.bool()?,
        })
    }
}

/// Editor pack bit flags (`ResourcePackStack::editor_pack_types`, 2259+).
pub mod editor_pack {
    pub const CORE: u8 = 1;
    pub const ANNOTATION: u8 = 2;
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResourcePackStack {
    pub texture_pack_required: bool,
    pub texture_packs: Vec<StackResourcePack>,
    pub base_game_version: String,
    pub experiments: Vec<Experiment>,
    pub experiments_previously_toggled: bool,
    /// 2225 sends one bool ("include editor packs"); 2259 sends a bit set of [`editor_pack`] flags.
    /// Below 2259 any non-zero value is written as `true`, and `true` is read back as `CORE`.
    pub editor_pack_types: u8,
}

impl PacketBody for ResourcePackStack {
    fn encode(&self, w: &mut Writer, v: ProtocolVersion) -> Result<()> {
        w.bool(self.texture_pack_required);
        w.array_with(&self.texture_packs, |w, p| {
            w.string(&p.uuid);
            w.string(&p.version);
            w.string(&p.sub_pack_name);
        });
        w.string(&self.base_game_version);
        w.u32(self.experiments.len() as u32);
        for e in &self.experiments {
            e.encode(w);
        }
        w.bool(self.experiments_previously_toggled);
        if v.at_least(ProtocolVersion::V2259) {
            w.u8(self.editor_pack_types);
        } else {
            w.bool(self.editor_pack_types != 0);
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, v: ProtocolVersion) -> Result<Self> {
        let texture_pack_required = r.bool()?;
        let texture_packs = r.array_with(3, |r| {
            Ok(StackResourcePack {
                uuid: r.string()?,
                version: r.string()?,
                sub_pack_name: r.string()?,
            })
        })?;
        let base_game_version = r.string()?;
        let n = r.count_u32(2)?;
        let mut experiments = crate::codec::vec_for_count(n);
        for _ in 0..n {
            experiments.push(Experiment::decode(r)?);
        }
        let experiments_previously_toggled = r.bool()?;
        let editor_pack_types = if v.at_least(ProtocolVersion::V2259) {
            r.u8()?
        } else {
            u8::from(r.bool()?) * editor_pack::CORE
        };
        Ok(Self {
            texture_pack_required,
            texture_packs,
            base_game_version,
            experiments,
            experiments_previously_toggled,
            editor_pack_types,
        })
    }
}

/// What the client says about the pack handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackResponse {
    Refused = 0,
    SendPacks = 1,
    /// "Have everything" (or no packs): the server answers with `ResourcePackStack`.
    AllPacksDownloaded = 2,
    /// The client accepted the stack: now send `StartGame`.
    Completed = 3,
}

const RESPONSE_NAMES: [&str; 4] = [
    "cancel",
    "downloading",
    "downloadingfinished",
    "resourcepackstackfinished",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourcePackClientResponse {
    pub response: PackResponse,
    /// Only on the wire for [`PackResponse::SendPacks`].
    pub packs_to_download: Vec<String>,
}

impl PacketBody for ResourcePackClientResponse {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.var_u32(self.response as u32);
        w.string(RESPONSE_NAMES[self.response as usize]);
        if self.response == PackResponse::SendPacks {
            w.array_with(&self.packs_to_download, |w, s| w.string(s));
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        let response = match r.var_u32()? {
            0 => PackResponse::Refused,
            1 => PackResponse::SendPacks,
            2 => PackResponse::AllPacksDownloaded,
            3 => PackResponse::Completed,
            other => {
                return Err(ProtocolError::InvalidValue {
                    what: "resource pack response",
                    value: i64::from(other),
                });
            }
        };
        let _name = r.string()?;
        let packs_to_download = if response == PackResponse::SendPacks {
            r.array_with_max(1, MAX_PACKS_TO_DOWNLOAD, "packs to download", |r| {
                r.string()
            })?
        } else {
            Vec::new()
        };
        Ok(Self {
            response,
            packs_to_download,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourcePackDataInfo {
    pub uuid: String,
    pub chunk_size: u32,
    pub chunk_count: u32,
    pub size: u64,
    pub sha256: Vec<u8>,
    pub premium: bool,
    pub pack_type: u8,
}

impl PacketBody for ResourcePackDataInfo {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.uuid);
        w.u32(self.chunk_size);
        w.u32(self.chunk_count);
        w.u64(self.size);
        w.byte_slice(&self.sha256);
        w.bool(self.premium);
        w.u8(self.pack_type);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            uuid: r.string()?,
            chunk_size: r.u32()?,
            chunk_count: r.u32()?,
            size: r.u64()?,
            sha256: r.byte_slice_max(32)?.to_vec(),
            premium: r.bool()?,
            pack_type: r.u8()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourcePackChunkRequest {
    pub uuid: String,
    pub chunk_index: i32,
}

impl PacketBody for ResourcePackChunkRequest {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.uuid);
        w.i32(self.chunk_index);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self { uuid: r.string_max(128)?, chunk_index: r.i32()? })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourcePackChunkData {
    pub uuid: String,
    pub chunk_index: u32,
    pub data_offset: u64,
    pub data: Vec<u8>,
}

impl PacketBody for ResourcePackChunkData {
    fn encode(&self, w: &mut Writer, _: ProtocolVersion) -> Result<()> {
        w.string(&self.uuid);
        w.u32(self.chunk_index);
        w.u64(self.data_offset);
        w.byte_slice(&self.data);
        Ok(())
    }

    fn decode(r: &mut Reader<'_>, _: ProtocolVersion) -> Result<Self> {
        Ok(Self {
            uuid: r.string()?,
            chunk_index: r.u32()?,
            data_offset: r.u64()?,
            data: r.byte_slice()?.to_vec(),
        })
    }
}
