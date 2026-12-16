//! Parsing of the `Login` packet's connection request.
//!
//! ```text
//! connection_request = i32le chain_len | chain JSON | i32le client_len | client-data JWT
//! legacy chain JSON  = {"chain": ["<jwt>", ...]}
//! token chain JSON   = {"Certificate": "<json string {chain: [...]}>", "AuthenticationType": n, "Token": "<jwt>"}
//! ```
//!
//! **No signature is verified here** (online mode verifies through [`crate::auth`] instead, after
//! [`split_connection_request`]). The result carries [`Authentication::Unverified`] with the raw JWT
//! parts (signing input, signature, `x5u` header) so a verifier can be added later without changing
//! the parser: it would walk [`UnverifiedAuth::jwts`], check each signature against the previous
//! key (the first is self-signed through its `x5u`), compare the chain root to the Mojang key and
//! turn the result into a new `Authentication` variant. Everything identity-related in
//! [`LoginRequest`] must be treated as *claimed by the client* until then.

use crate::error::{ProtocolError, Result};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Map, Value};
use uuid::Uuid;

/// Upper bound on the whole connection request (skins are the bulk of it).
pub const MAX_CONNECTION_REQUEST: usize = 8 * 1024 * 1024;
const MAX_CHAIN_JSON: usize = 256 * 1024;

fn login_err(msg: &'static str) -> ProtocolError {
    ProtocolError::Login(msg)
}

/// One JWT, split but not verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawJwt {
    /// `header.payload` exactly as signed.
    pub signing_input: String,
    pub signature: Vec<u8>,
    /// The `x5u` header: a base64 DER public key. Self-signed JWTs name their own key here.
    pub x5u: Option<String>,
    pub algorithm: Option<String>,
}

/// How the identity was presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainKind {
    /// A single JWT signed by the client itself (no Xbox Live).
    SelfSigned,
    /// Three JWTs; claims to be a Mojang-rooted Xbox Live chain.
    MojangChain,
    /// New OIDC-style token (`Token` field of the request).
    Token,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnverifiedAuth {
    pub kind: ChainKind,
    /// The sender claims an Xbox Live account (an XUID is present).
    pub claims_xbox_live: bool,
    /// Chain JWTs in order, or the single token, followed by the client-data JWT.
    pub jwts: Vec<RawJwt>,
}

/// Authentication state of a login. `#[non_exhaustive]`: signature verification will add variants.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Authentication {
    Unverified(UnverifiedAuth),
}

impl Authentication {
    /// Whether the client claims Xbox Live (never proven until a verifier exists).
    pub fn claims_xbox_live(&self) -> bool {
        match self {
            Authentication::Unverified(a) => a.claims_xbox_live,
        }
    }
}

/// Who the client says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub display_name: String,
    /// Empty when the client is not signed in to Xbox Live.
    pub xuid: String,
    pub uuid: Uuid,
    pub title_id: String,
    pub playfab_id: String,
    /// Base64 DER key the client signs its client data with (needed for encryption later).
    pub client_public_key: String,
}

/// Device and locale fields of the client-data JWT.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClientInfo {
    /// 1 Android, 2 iOS, 3 macOS, 4 FireOS, 5 GearVR, 6 HoloLens, 7 Windows 10, 8 Win32,
    /// 9 dedicated, 10 tvOS, 11 PlayStation, 12 Switch, 13 Xbox, 14 Windows Phone, 15 Linux.
    pub device_os: i64,
    pub device_model: String,
    pub device_id: String,
    pub game_version: String,
    pub language_code: String,
    pub server_address: String,
    pub client_random_id: i64,
    pub current_input_mode: i64,
    pub default_input_mode: i64,
    pub gui_scale: i64,
    pub ui_profile: i64,
    pub max_view_distance: i64,
    pub memory_tier: i64,
    pub self_signed_id: String,
    pub platform_online_id: String,
    pub third_party_name: String,
}

/// Skin fields of the client data, decoded from base64 where the format uses it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClientSkin {
    pub skin_id: String,
    pub image_width: u32,
    pub image_height: u32,
    pub image_data: Vec<u8>,
    pub resource_patch: Vec<u8>,
    pub geometry: Vec<u8>,
    pub geometry_engine_version: Vec<u8>,
    pub animation_data: Vec<u8>,
    pub animations: Vec<ClientSkinAnimation>,
    pub cape_id: String,
    pub cape_width: u32,
    pub cape_height: u32,
    pub cape_data: Vec<u8>,
    pub premium: bool,
    pub persona: bool,
    pub cape_on_classic: bool,
    pub colour: String,
    pub arm_size: String,
    pub persona_pieces: Vec<ClientPersonaPiece>,
    pub piece_tints: Vec<(String, [String; 4])>,
    pub trusted: bool,
    pub override_skin: bool,
    pub profile_hash: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ClientSkinAnimation {
    pub frames: f32,
    pub image: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub animation_type: u32,
    pub expression: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClientPersonaPiece {
    pub is_default: bool,
    pub pack_id: String,
    pub piece_id: String,
    pub piece_type: String,
    pub product_id: String,
}

/// The parsed connection request.
#[derive(Debug, Clone, PartialEq)]
pub struct LoginRequest {
    pub identity: Identity,
    pub authentication: Authentication,
    pub client: ClientInfo,
    pub skin: ClientSkin,
}

// ---------------------------------------------------------------------------------------------
// JWT helpers
// ---------------------------------------------------------------------------------------------

pub(crate) fn b64_decode(s: &str) -> Result<Vec<u8>> {
    // Clients use base64url without padding for JWT parts but standard base64 inside payloads.
    let trimmed = s.trim_end_matches('=');
    if trimmed.contains('+') || trimmed.contains('/') {
        let std: String = trimmed.to_owned();
        STANDARD
            .decode(format!("{std}{}", "=".repeat((4 - std.len() % 4) % 4)))
            .map_err(|_| login_err("invalid base64"))
    } else {
        URL_SAFE_NO_PAD
            .decode(trimmed)
            .map_err(|_| login_err("invalid base64"))
    }
}

struct Jwt {
    raw: RawJwt,
    payload: Map<String, Value>,
}

fn parse_jwt(token: &str) -> Result<Jwt> {
    let mut parts = token.split('.');
    let (Some(h), Some(p), Some(s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(login_err("JWT must have three parts"));
    };
    let header: Value = serde_json::from_slice(&b64_decode(h)?)
        .map_err(|_| ProtocolError::InvalidJson("JWT header"))?;
    let payload: Value = serde_json::from_slice(&b64_decode(p)?)
        .map_err(|_| ProtocolError::InvalidJson("JWT payload"))?;
    let Value::Object(payload) = payload else {
        return Err(login_err("JWT payload is not an object"));
    };
    Ok(Jwt {
        raw: RawJwt {
            signing_input: format!("{h}.{p}"),
            signature: b64_decode(s)?,
            x5u: header.get("x5u").and_then(Value::as_str).map(str::to_owned),
            algorithm: header.get("alg").and_then(Value::as_str).map(str::to_owned),
        },
        payload,
    })
}

fn str_of(m: &Map<String, Value>, key: &str) -> String {
    m.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn int_of(m: &Map<String, Value>, key: &str) -> i64 {
    match m.get(key) {
        Some(Value::Number(n)) => n
            .as_i64()
            .unwrap_or_else(|| n.as_f64().map_or(0, |f| f as i64)),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn bool_of(m: &Map<String, Value>, key: &str) -> bool {
    m.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn b64_of(m: &Map<String, Value>, key: &str) -> Vec<u8> {
    m.get(key)
        .and_then(Value::as_str)
        .and_then(|s| b64_decode(s).ok())
        .unwrap_or_default()
}

fn dim_of(m: &Map<String, Value>, key: &str) -> u32 {
    u32::try_from(int_of(m, key).max(0)).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// Identity
// ---------------------------------------------------------------------------------------------

/// MD5 of `data` (only used to derive an identity UUID from an XUID; not for security).
pub fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32)
        .collect();
    let mut state: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64).wrapping_mul(8)).to_le_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            m[i] = u32::from_le_bytes(*word);
        }
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let sum = a.wrapping_add(f).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(sum.rotate_left(S[i]));
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }
    let mut out = [0u8; 16];
    for (i, s) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&s.to_le_bytes());
    }
    out
}

/// The UUID a token login without an explicit `leguuid` gets: a version-3 UUID over
/// `"pocket-auth-1-xuid:" + xuid` (same as gophertunnel's `identityFromXUID`).
pub fn identity_from_xuid(xuid: &str) -> Uuid {
    let mut input = b"pocket-auth-1-xuid:".to_vec();
    input.extend_from_slice(xuid.as_bytes());
    let mut b = md5(&input);
    b[6] = (b[6] & 0x0f) | 0x30;
    b[8] = (b[8] & 0x3f) | 0x80;
    Uuid::from_bytes(b)
}

fn validate_identity(id: &Identity) -> Result<()> {
    if id.display_name.is_empty() || id.display_name.len() > 32 {
        return Err(login_err("display name empty or too long"));
    }
    if !id.xuid.is_empty() && id.xuid.parse::<i64>().is_err() {
        return Err(login_err("XUID is not a number"));
    }
    if id.uuid.is_nil() {
        return Err(login_err("identity UUID is nil"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------------------------

/// The connection request cut into its parts. Sizes and nesting are bounded, nothing else is
/// checked: every field is still the client's claim. (`Debug` prints no token.)
#[derive(Clone, PartialEq, Eq)]
pub struct RawLogin {
    /// `AuthenticationType` of the request: 0 full (signed in), 1 guest, 2 self-signed. Requests in
    /// the legacy layout have no such field and count as 0.
    pub authentication_type: i64,
    /// The certificate chain (empty when the request has none).
    pub chain: Vec<String>,
    /// The `Token` of the request (empty when absent): the Minecraft services multiplayer token.
    pub token: String,
    /// The client-data JWT, last part of the request.
    pub client_jwt: String,
}

impl std::fmt::Debug for RawLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawLogin")
            .field("authentication_type", &self.authentication_type)
            .field("chain_len", &self.chain.len())
            .field("has_token", &!self.token.is_empty())
            .finish_non_exhaustive()
    }
}

/// Deepest nesting of objects and arrays accepted in the auth JSON (real ones nest two levels;
/// the vanilla server rejects more than 64, see `developer_notes/r26u6/task_1665777.md` of
/// bedrock-protocol-docs).
const MAX_JSON_DEPTH: usize = 16;
/// Most elements of the certificate chain (real ones have 1 or 3).
const MAX_CHAIN_ELEMENTS: usize = 8;

/// Counts the nesting of `[`/`{` outside of strings; `false` when it exceeds `max`.
fn json_depth_within(json: &[u8], max: usize) -> bool {
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    for &b in json {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'[' | b'{' => {
                depth += 1;
                if depth > max {
                    return false;
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    true
}

/// Cut the `connection_request` bytes of a [`crate::packets::Login`] packet into their parts.
pub fn split_connection_request(data: &[u8]) -> Result<RawLogin> {
    if data.len() > MAX_CONNECTION_REQUEST {
        return Err(ProtocolError::TooLarge {
            what: "connection request",
            len: data.len(),
            max: MAX_CONNECTION_REQUEST,
        });
    }
    let (chain_json, rest) = split_len(data)?;
    if chain_json.len() > MAX_CHAIN_JSON {
        return Err(ProtocolError::TooLarge {
            what: "login chain",
            len: chain_json.len(),
            max: MAX_CHAIN_JSON,
        });
    }
    let (client_jwt, rest) = split_len(rest)?;
    if !rest.is_empty() {
        return Err(ProtocolError::TrailingBytes(rest.len()));
    }
    let client_jwt = std::str::from_utf8(client_jwt).map_err(|_| ProtocolError::InvalidUtf8)?;

    if !json_depth_within(chain_json, MAX_JSON_DEPTH) {
        return Err(login_err("login chain is nested too deeply"));
    }
    let outer: Value = serde_json::from_slice(chain_json)
        .map_err(|_| ProtocolError::InvalidJson("login chain"))?;
    let outer = outer
        .as_object()
        .ok_or(login_err("login chain is not an object"))?;
    let authentication_type = int_of(outer, "AuthenticationType");
    if authentication_type == 1 {
        return Err(login_err("guest authentication is not supported"));
    }

    // The chain array lives either at the top level (legacy) or inside the Certificate string.
    let chain_value: Option<Value> = match outer.get("Certificate").and_then(Value::as_str) {
        Some(cert) if !cert.is_empty() => {
            if !json_depth_within(cert.as_bytes(), MAX_JSON_DEPTH) {
                return Err(login_err("login certificate is nested too deeply"));
            }
            let v: Value = serde_json::from_str(cert)
                .map_err(|_| ProtocolError::InvalidJson("login certificate"))?;
            v.get("chain").cloned()
        }
        _ => outer.get("chain").cloned(),
    };
    let chain: Vec<String> = match &chain_value {
        Some(Value::Array(a)) => {
            if a.len() > MAX_CHAIN_ELEMENTS {
                return Err(login_err("login chain has too many elements"));
            }
            a.iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .ok_or(login_err("chain element is not a string"))
                })
                .collect::<Result<_>>()?
        }
        _ => Vec::new(),
    };
    Ok(RawLogin {
        authentication_type,
        chain,
        token: outer
            .get("Token")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        client_jwt: client_jwt.to_owned(),
    })
}

/// Parse the `connection_request` bytes of a [`crate::packets::Login`] packet, trusting
/// everything in it (offline mode). Online mode uses [`split_connection_request`] and
/// [`crate::auth`] instead.
pub fn parse_connection_request(data: &[u8]) -> Result<LoginRequest> {
    let raw = split_connection_request(data)?;
    let chain_strings: Vec<&str> = raw.chain.iter().map(String::as_str).collect();
    let client = parse_jwt(&raw.client_jwt)?;
    let (identity, kind, mut jwts) = if !raw.token.is_empty() {
        identity_from_token(&raw.token, &chain_strings)?
    } else {
        identity_from_chain(&chain_strings)?
    };
    jwts.push(client.raw.clone());
    let claims_xbox_live = !identity.xuid.is_empty();
    let (client_info, skin) = client_data_from_payload(&client.payload);
    Ok(LoginRequest {
        identity,
        authentication: Authentication::Unverified(UnverifiedAuth {
            kind,
            claims_xbox_live,
            jwts,
        }),
        client: client_info,
        skin,
    })
}

/// Device, locale and skin fields of a client-data payload (the decoded JSON object of the
/// client-data JWT). The caller decides whether the JWT was verified.
pub fn client_data_from_payload(payload: &Map<String, Value>) -> (ClientInfo, ClientSkin) {
    (client_info(payload), client_skin(payload))
}

fn split_len(data: &[u8]) -> Result<(&[u8], &[u8])> {
    let Some((len, rest)) = data.split_first_chunk::<4>() else {
        return Err(ProtocolError::UnexpectedEof {
            needed: 4,
            remaining: data.len(),
        });
    };
    let len = i32::from_le_bytes(*len);
    let len = usize::try_from(len).map_err(|_| login_err("negative length"))?;
    if len > rest.len() {
        return Err(ProtocolError::UnexpectedEof {
            needed: len,
            remaining: rest.len(),
        });
    }
    Ok(rest.split_at(len))
}

fn identity_from_chain(chain: &[&str]) -> Result<(Identity, ChainKind, Vec<RawJwt>)> {
    let kind = match chain.len() {
        1 => ChainKind::SelfSigned,
        3 => ChainKind::MojangChain,
        _ => return Err(login_err("login chain must have 1 or 3 elements")),
    };
    let jwts: Vec<Jwt> = chain.iter().map(|t| parse_jwt(t)).collect::<Result<_>>()?;
    let last = jwts.last().ok_or(login_err("empty chain"))?;
    let extra = last
        .payload
        .get("extraData")
        .and_then(Value::as_object)
        .ok_or(login_err("chain has no extraData"))?;
    let client_public_key = {
        let k = str_of(&last.payload, "identityPublicKey");
        if k.is_empty() {
            jwts[0].raw.x5u.clone().unwrap_or_default()
        } else {
            k
        }
    };
    let identity = Identity {
        display_name: str_of(extra, "displayName"),
        xuid: str_of(extra, "XUID"),
        uuid: Uuid::parse_str(&str_of(extra, "identity"))
            .map_err(|_| login_err("identity is not a UUID"))?,
        title_id: str_of(extra, "titleId"),
        playfab_id: String::new(),
        client_public_key,
    };
    validate_identity(&identity)?;
    Ok((identity, kind, jwts.into_iter().map(|j| j.raw).collect()))
}

fn identity_from_token(token: &str, chain: &[&str]) -> Result<(Identity, ChainKind, Vec<RawJwt>)> {
    let jwt = parse_jwt(token)?;
    let p = &jwt.payload;
    let xuid = str_of(p, "xid");
    let mut display_name = str_of(p, "xname");
    let legacy = str_of(p, "leguuid");
    let uuid = if !legacy.is_empty() {
        Uuid::parse_str(&legacy).map_err(|_| login_err("leguuid is not a UUID"))?
    } else if !xuid.is_empty() {
        identity_from_xuid(&xuid)
    } else {
        return Err(login_err("token has neither leguuid nor xid"));
    };
    let mut title_id = String::new();
    // The optional legacy chain may carry the numeric title id and a display name.
    if let Some(Ok(last)) = chain.last().map(|t| parse_jwt(t))
        && let Some(extra) = last.payload.get("extraData").and_then(Value::as_object)
    {
        title_id = str_of(extra, "titleId");
        if display_name.is_empty() {
            display_name = str_of(extra, "displayName");
        }
    }
    let identity = Identity {
        display_name,
        xuid,
        uuid,
        title_id,
        playfab_id: str_of(p, "mid"),
        client_public_key: str_of(p, "cpk"),
    };
    validate_identity(&identity)?;
    Ok((identity, ChainKind::Token, vec![jwt.raw]))
}

fn client_info(m: &Map<String, Value>) -> ClientInfo {
    ClientInfo {
        device_os: int_of(m, "DeviceOS"),
        device_model: str_of(m, "DeviceModel"),
        device_id: str_of(m, "DeviceId"),
        game_version: str_of(m, "GameVersion"),
        language_code: str_of(m, "LanguageCode"),
        server_address: str_of(m, "ServerAddress"),
        client_random_id: int_of(m, "ClientRandomId"),
        current_input_mode: int_of(m, "CurrentInputMode"),
        default_input_mode: int_of(m, "DefaultInputMode"),
        gui_scale: int_of(m, "GuiScale"),
        ui_profile: int_of(m, "UIProfile"),
        max_view_distance: int_of(m, "MaxViewDistance"),
        memory_tier: int_of(m, "MemoryTier"),
        self_signed_id: str_of(m, "SelfSignedId"),
        platform_online_id: str_of(m, "PlatformOnlineId"),
        third_party_name: str_of(m, "ThirdPartyName"),
    }
}

fn client_skin(m: &Map<String, Value>) -> ClientSkin {
    let animations = m
        .get("AnimatedImageData")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_object)
                .map(|o| ClientSkinAnimation {
                    frames: o.get("Frames").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    image: b64_of(o, "Image"),
                    width: dim_of(o, "ImageWidth"),
                    height: dim_of(o, "ImageHeight"),
                    animation_type: dim_of(o, "Type"),
                    expression: dim_of(o, "AnimationExpression"),
                })
                .collect()
        })
        .unwrap_or_default();
    let persona_pieces = m
        .get("PersonaPieces")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_object)
                .map(|o| ClientPersonaPiece {
                    is_default: bool_of(o, "IsDefault"),
                    pack_id: str_of(o, "PackId"),
                    piece_id: str_of(o, "PieceId"),
                    piece_type: str_of(o, "PieceType"),
                    product_id: str_of(o, "ProductId"),
                })
                .collect()
        })
        .unwrap_or_default();
    let piece_tints = m
        .get("PieceTintColors")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_object)
                .map(|o| {
                    let colours: Vec<String> = o
                        .get("Colors")
                        .and_then(Value::as_array)
                        .map(|c| {
                            c.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();
                    let mut four: [String; 4] = Default::default();
                    for (slot, c) in four.iter_mut().zip(colours) {
                        *slot = c;
                    }
                    (str_of(o, "PieceType"), four)
                })
                .collect()
        })
        .unwrap_or_default();
    ClientSkin {
        skin_id: str_of(m, "SkinId"),
        image_width: dim_of(m, "SkinImageWidth"),
        image_height: dim_of(m, "SkinImageHeight"),
        image_data: b64_of(m, "SkinData"),
        resource_patch: b64_of(m, "SkinResourcePatch"),
        geometry: b64_of(m, "SkinGeometryData"),
        geometry_engine_version: b64_of(m, "SkinGeometryDataEngineVersion"),
        animation_data: b64_of(m, "SkinAnimationData"),
        animations,
        cape_id: str_of(m, "CapeId"),
        cape_width: dim_of(m, "CapeImageWidth"),
        cape_height: dim_of(m, "CapeImageHeight"),
        cape_data: b64_of(m, "CapeData"),
        premium: bool_of(m, "PremiumSkin"),
        persona: bool_of(m, "PersonaSkin"),
        cape_on_classic: bool_of(m, "CapeOnClassicSkin"),
        colour: str_of(m, "SkinColor"),
        arm_size: str_of(m, "ArmSize"),
        persona_pieces,
        piece_tints,
        trusted: bool_of(m, "TrustedSkin"),
        override_skin: bool_of(m, "OverrideSkin"),
        profile_hash: str_of(m, "ProfileHash"),
    }
}

// ---------------------------------------------------------------------------------------------
// Conversion to the wire skin
// ---------------------------------------------------------------------------------------------

/// Persona piece type name (login form) to the numeric type of the `PlayerList` skin. The order
/// follows gophertunnel's `PieceType*` constants; not verified against a real client.
pub fn persona_piece_type(name: &str) -> u32 {
    const NAMES: &[&str] = &[
        "persona_skeleton",
        "persona_body",
        "persona_skin",
        "persona_bottom",
        "persona_feet",
        "persona_dress",
        "persona_top",
        "persona_high_pants",
        "persona_hands",
        "persona_outerwear",
        "persona_facial_hair",
        "persona_mouth",
        "persona_eyes",
        "persona_hair",
        "persona_hood",
        "persona_back",
        "persona_face_accessory",
        "persona_head",
        "persona_legs",
        "persona_left_leg",
        "persona_right_leg",
        "persona_arms",
        "persona_left_arm",
        "persona_right_arm",
        "persona_capes",
        "persona_classic_skin",
        "persona_emote",
    ];
    NAMES
        .iter()
        .position(|n| *n == name || (*n == "persona_hands" && name == "persona_hand"))
        .map_or(0, |i| i as u32 + 1)
}

fn persona_tint_wire_name(name: &str) -> String {
    match name {
        "persona_hand" => "hands".to_owned(),
        "persona_facial_hair" => "facialhair".to_owned(),
        "persona_face_accessory" => "faceaccessory".to_owned(),
        "persona_left_leg" => "leftleg".to_owned(),
        "persona_right_leg" => "rightleg".to_owned(),
        "persona_left_arm" => "leftarm".to_owned(),
        "persona_right_arm" => "rightarm".to_owned(),
        "persona_classic_skin" => "classicskin".to_owned(),
        other => other.strip_prefix("persona_").unwrap_or(other).to_owned(),
    }
}

fn parse_colour(s: &str) -> u32 {
    u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0xff00_0000)
}

impl ClientSkin {
    /// The skin as the `PlayerList` packet wants it.
    pub fn to_wire_skin(&self) -> crate::packets::Skin {
        use crate::packets::{PersonaPiece, PersonaTint, Skin, SkinAnimation};
        Skin {
            skin_id: self.skin_id.clone(),
            resource_patch: self.resource_patch.clone(),
            image_width: self.image_width,
            image_height: self.image_height,
            image_data: self.image_data.clone(),
            animations: self
                .animations
                .iter()
                .map(|a| SkinAnimation {
                    image_width: a.width,
                    image_height: a.height,
                    image_data: a.image.clone(),
                    animation_type: a.animation_type,
                    frame_count: a.frames.to_bits(),
                    expression_type: a.expression,
                })
                .collect(),
            cape_width: self.cape_width,
            cape_height: self.cape_height,
            cape_data: self.cape_data.clone(),
            geometry: self.geometry.clone(),
            geometry_engine_version: self.geometry_engine_version.clone(),
            animation_data: self.animation_data.clone(),
            cape_id: self.cape_id.clone(),
            full_id: format!("{}{}", self.skin_id, self.cape_id),
            // "wide" is the 4-pixel-arm default; anything else is treated as slim.
            arm_size: u8::from(self.arm_size != "slim"),
            colour: parse_colour(&self.colour),
            persona_pieces: self
                .persona_pieces
                .iter()
                .map(|p| PersonaPiece {
                    piece_id: p.piece_id.clone(),
                    piece_type: persona_piece_type(&p.piece_type),
                    pack_id: Uuid::parse_str(&p.pack_id).unwrap_or_default(),
                    default: p.is_default,
                    product_id: p.product_id.clone(),
                })
                .collect(),
            piece_tints: self
                .piece_tints
                .iter()
                .map(|(t, c)| PersonaTint {
                    piece_type: persona_tint_wire_name(t),
                    colours: [
                        parse_colour(&c[0]),
                        parse_colour(&c[1]),
                        parse_colour(&c[2]),
                        parse_colour(&c[3]),
                    ],
                })
                .collect(),
            premium: self.premium,
            persona: self.persona,
            cape_on_classic: self.cape_on_classic,
            primary_user: true,
            override_appearance: self.override_skin,
            trusted: Some(self.trusted),
            profile_hash: self.profile_hash.clone(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Building (tests, bots)
// ---------------------------------------------------------------------------------------------

/// Build an offline (self-signed style) connection request with **dummy signatures**. Meant for
/// tests and bots; a server that verifies signatures will reject it.
pub fn build_unsigned_request(
    display_name: &str,
    uuid: Uuid,
    xuid: &str,
    client_data: &Value,
) -> Vec<u8> {
    fn jwt(header: &Value, payload: &Value) -> String {
        format!(
            "{}.{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(payload.to_string()),
            URL_SAFE_NO_PAD.encode([0u8; 8])
        )
    }
    let key = STANDARD.encode(b"placeholder-public-key");
    let header = serde_json::json!({ "alg": "ES384", "x5u": key });
    let identity = jwt(
        &header,
        &serde_json::json!({
            "identityPublicKey": key,
            "extraData": { "displayName": display_name, "identity": uuid.to_string(), "XUID": xuid },
        }),
    );
    let chain = serde_json::json!({ "chain": [identity] }).to_string();
    let client = jwt(&header, client_data);
    let mut out = Vec::new();
    out.extend_from_slice(&(chain.len() as i32).to_le_bytes());
    out.extend_from_slice(chain.as_bytes());
    out.extend_from_slice(&(client.len() as i32).to_le_bytes());
    out.extend_from_slice(client.as_bytes());
    out
}
