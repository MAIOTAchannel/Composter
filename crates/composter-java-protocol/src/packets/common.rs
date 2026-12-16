use crate::codec::*;

/// Client settings (configuration and play `client_information`).
#[derive(Debug, Clone, PartialEq)]
pub struct ClientInformation {
    /// e.g. `en_us` (max 16 chars).
    pub language: String,
    /// Client view distance in chunks (a signed byte).
    pub view_distance: i8,
    /// 0 = full, 1 = commands only (system), 2 = hidden.
    pub chat_visibility: i32,
    pub chat_colors: bool,
    /// Skin part bit mask.
    pub model_customisation: u8,
    /// 0 = left, 1 = right.
    pub main_hand: i32,
    pub text_filtering: bool,
    pub allows_listing: bool,
    /// 0 = all, 1 = decreased, 2 = minimal.
    pub particle_status: i32,
}

impl Default for ClientInformation {
    fn default() -> Self {
        ClientInformation {
            language: "en_us".into(),
            view_distance: 2,
            chat_visibility: 0,
            chat_colors: true,
            model_customisation: 0,
            main_hand: 1,
            text_filtering: false,
            allows_listing: false,
            particle_status: 0,
        }
    }
}

impl Encode for ClientInformation {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_string(&self.language, 16)?;
        out.put_u8(self.view_distance as u8);
        out.put_varint(self.chat_visibility);
        out.put_bool(self.chat_colors);
        out.put_u8(self.model_customisation);
        out.put_varint(self.main_hand);
        out.put_bool(self.text_filtering);
        out.put_bool(self.allows_listing);
        out.put_varint(self.particle_status);
        Ok(())
    }
}

impl Decode for ClientInformation {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(ClientInformation {
            language: r.string(16)?,
            view_distance: r.i8()?,
            chat_visibility: r.varint()?,
            chat_colors: r.bool()?,
            model_customisation: r.u8()?,
            main_hand: r.varint()?,
            text_filtering: r.bool()?,
            allows_listing: r.bool()?,
            particle_status: r.varint()?,
        })
    }
}

/// A resource pack both sides already have (`namespace:id:version`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownPack {
    pub namespace: String,
    pub id: String,
    pub version: String,
}

impl KnownPack {
    /// The vanilla `minecraft:core` pack of this game version.
    pub fn vanilla_core() -> Self {
        KnownPack {
            namespace: "minecraft".into(),
            id: "core".into(),
            version: crate::VERSION_NAME.into(),
        }
    }
}

impl Encode for KnownPack {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_string(&self.namespace, MAX_STRING)?;
        out.put_string(&self.id, MAX_STRING)?;
        out.put_string(&self.version, MAX_STRING)
    }
}
impl Decode for KnownPack {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(KnownPack {
            namespace: r.string(MAX_STRING)?,
            id: r.string(MAX_STRING)?,
            version: r.string(MAX_STRING)?,
        })
    }
}
