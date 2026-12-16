//! Verification of a Bedrock login (online mode): who the client is and which key it signs with.
//!
//! Everything here is pure and synchronous. Fetching the Minecraft services signing keys over
//! HTTPS is the frontend's job (`composter-bedrock`); this module only needs the key it is handed.
//!
//! # What 2225 and 2259 clients send
//!
//! Both versions send the layout introduced with 1.21.90 (protocol 818, see
//! `LoginSerializer_v818` in CloudburstMC/Protocol): the `Login` request is
//! `{"AuthenticationType": n, "Certificate": "<json {chain: [..]}>", "Token": "<jwt>"}` followed by
//! the client-data JWT. A signed-in client sends **both** a legacy three-token chain and a
//! multiplayer **token**; a server may verify either (gophertunnel `protocol/login/request.go`
//! `Parse` prefers the token when it has an OIDC verifier). This crate checks the token when one
//! is present and the chain only as the fallback for clients that send no token. Differences
//! between 2225 and 2259 in this area: none found in the references.
//!
//! * **Token** (`Token`): a JWT signed `RS256` by the Minecraft authorization service, with a
//!   `kid` naming one key of the service's JWKS. Claims: `iss` (the service issuer, with a
//!   trailing slash), `aud` = [`MULTIPLAYER_AUDIENCE`], `exp`, `xid` (XUID), `xname` (gamertag),
//!   `cpk` (the client's P-384 public key, base64 DER), `mid` (PlayFab id), `tid`.
//!   Source: gophertunnel `minecraft/protocol/login/request.go` (`tokenClaims`),
//!   `minecraft/service/token.go` (`VerifierContext`: issuer, `ClientID` = audience),
//!   `Protocol/.../util/EncryptionUtils.java` (`MOJANG_CONSUMER`).
//! * **Legacy chain**: exactly three `ES384` JWTs. The first is signed by the client itself (its
//!   `x5u` header is the client's key) and carries `identityPublicKey` = Mojang's root key; the
//!   second is signed by that root key and carries the next key; the third is signed by that key
//!   and holds `extraData` (`XUID`, `displayName`, `identity`, `titleId`) and
//!   `identityPublicKey` = the key the client signs its client data with. A single self-signed
//!   token is an offline login. Source: gophertunnel `parseLegacyChain`, `EncryptionUtils.validateChain`.
//! * **Client data** (last part of the request): an `ES384` JWT signed by the key the token's
//!   `cpk` or the chain's last `identityPublicKey` names.
//!
//! # What is checked
//!
//! The expected `alg` per token type (never read from the token to choose the verifier), the
//! signature before any claim is used, `exp`/`nbf` with [`CLOCK_SKEW_SECS`] of slack, issuer and
//! audience of the token, the root key of the chain, and that an XUID is present (a signed-in
//! account). Every size is bounded before decoding.

use crate::error::ProtocolError;
use crate::login::b64_decode;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use p384::PublicKey;
use p384::ecdsa::signature::Verifier as _;
use p384::ecdsa::{Signature, VerifyingKey};
use p384::pkcs8::{DecodePublicKey, EncodePublicKey};
use rsa::BoxedUint;
use serde_json::{Map, Value};

/// Audience of the multiplayer token (`ClientID` of gophertunnel's verifier, expected audience
/// in Cloudburst's `MOJANG_CONSUMER`).
pub const MULTIPLAYER_AUDIENCE: &str = "api://auth-minecraft-services/multiplayer";
/// Mojang's well-known root public key (base64 X.509 SubjectPublicKeyInfo, P-384). Identical in
/// gophertunnel (`protocol/login/request.go`, `mojangPublicKey`) and Cloudburst
/// (`EncryptionUtils.MOJANG_PUBLIC_KEY_BASE64`).
pub const MOJANG_ROOT_PUBLIC_KEY: &str = "MHYwEAYHKoZIzj0CAQYFK4EEACIDYgAECRXueJeTDqNRRgJi/vlRufByu/2G0i2Ebt6YMar5QX/R0DIIyrJMcUpruK4QveTfJSTp3Shlq4Gk34cD/4GUWwkv0DVuzeuB+tXija7HBxii03NHDbPAD0AKnLr2wdAp";
/// Slack applied to `exp` and `nbf` (both references use one minute).
pub const CLOCK_SKEW_SECS: i64 = 60;
/// Longest chain element or token accepted (real ones are 1 to 3 KiB).
pub const MAX_AUTH_JWT_LEN: usize = 32 * 1024;
/// Longest encoded JWT header of the client data (real ones are about 250 characters;
/// Cloudburst `LoginLimits.MAX_JWT_HEADER_LENGTH`).
const MAX_CLIENT_HEADER_LEN: usize = 4096;
/// Longest base64 public key accepted (a P-384 SPKI is 120 bytes).
const MAX_KEY_B64_LEN: usize = 512;
/// Longest JWK component (modulus) accepted, base64url characters (8192 bits).
const MAX_JWK_COMPONENT_LEN: usize = 1400;
const ALG_ES384: &str = "ES384";
const ALG_RS256: &str = "RS256";
const CHAIN_ISSUER: &str = "Mojang";

/// Why a login was refused. None of the variants carries token or key material.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthError {
    #[error("malformed login: {0}")]
    Malformed(&'static str),
    #[error("{0} is too large")]
    TooLarge(&'static str),
    #[error("signing algorithm is not the expected one")]
    Algorithm,
    #[error("signature of the {0} does not verify")]
    Signature(&'static str),
    #[error("the chain is not rooted in a trusted key")]
    UntrustedRoot,
    #[error("the {0} has expired")]
    Expired(&'static str),
    #[error("the {0} is not valid yet")]
    NotYetValid(&'static str),
    #[error("the token was issued by someone else")]
    Issuer,
    #[error("the token is meant for another audience")]
    Audience,
    #[error("the login is not signed in to Xbox Live")]
    NotSignedIn,
    #[error("the authentication type is not accepted")]
    AuthType,
    #[error("the token names a signing key that is not known")]
    UnknownKey,
    /// The signing keys could not be obtained; online mode fails closed.
    #[error("signing keys unavailable: {0}")]
    KeysUnavailable(String),
}

type Result<T> = std::result::Result<T, AuthError>;

fn malformed(what: &'static str) -> AuthError {
    AuthError::Malformed(what)
}

// ---------------------------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------------------------

/// A P-384 public key: the key of a client, or a trust anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientKey(pub(crate) PublicKey);

impl ClientKey {
    /// Parse the base64 X.509 SubjectPublicKeyInfo form used in `x5u` and `identityPublicKey`.
    pub fn from_base64_der(b64: &str) -> Result<Self> {
        if b64.len() > MAX_KEY_B64_LEN {
            return Err(AuthError::TooLarge("public key"));
        }
        let der = STANDARD
            .decode(b64)
            .map_err(|_| malformed("public key is not base64"))?;
        PublicKey::from_public_key_der(&der)
            .map(ClientKey)
            .map_err(|_| malformed("public key is not a P-384 key"))
    }

    /// The base64 X.509 form (what a JWT's `x5u` carries).
    pub fn to_base64_der(&self) -> String {
        match self.0.to_public_key_der() {
            Ok(der) => STANDARD.encode(der.as_bytes()),
            // Encoding a valid key cannot fail; an empty string is rejected by every parser.
            Err(_) => String::new(),
        }
    }

    fn verifying_key(&self) -> VerifyingKey {
        VerifyingKey::from(&self.0)
    }
}

/// The keys a chain may be rooted in.
#[derive(Debug, Clone)]
pub struct TrustAnchors {
    roots: Vec<ClientKey>,
}

impl TrustAnchors {
    /// Mojang's real root key.
    pub fn mojang() -> Self {
        match ClientKey::from_base64_der(MOJANG_ROOT_PUBLIC_KEY) {
            Ok(key) => Self { roots: vec![key] },
            // A constant that does not parse would be a build defect; trust nothing then.
            Err(_) => Self { roots: Vec::new() },
        }
    }

    /// Exactly these keys (tests inject their own).
    pub fn new(roots: Vec<ClientKey>) -> Self {
        Self { roots }
    }

    pub fn contains(&self, key: &ClientKey) -> bool {
        self.roots.iter().any(|r| r == key)
    }
}

/// An RSA public key from a JWKS.
#[derive(Debug, Clone)]
pub struct RsaVerifyingKey(rsa::PublicKey);

impl RsaVerifyingKey {
    /// From the `n` and `e` members of a JWK (base64url, big endian).
    pub fn from_jwk_components(n: &str, e: &str) -> Result<Self> {
        if n.len() > MAX_JWK_COMPONENT_LEN || e.len() > 16 {
            return Err(AuthError::TooLarge("JWK"));
        }
        let n = URL_SAFE_NO_PAD
            .decode(n.trim_end_matches('='))
            .map_err(|_| malformed("JWK modulus is not base64url"))?;
        let e = URL_SAFE_NO_PAD
            .decode(e.trim_end_matches('='))
            .map_err(|_| malformed("JWK exponent is not base64url"))?;
        let bits = |bytes: &[u8]| u32::try_from(bytes.len() * 8).unwrap_or(u32::MAX);
        let n = BoxedUint::from_be_slice(&n, bits(&n)).map_err(|_| malformed("bad JWK modulus"))?;
        let e =
            BoxedUint::from_be_slice(&e, bits(&e)).map_err(|_| malformed("bad JWK exponent"))?;
        rsa::PublicKey::new(n, e)
            .map(RsaVerifyingKey)
            .map_err(|_| malformed("unusable RSA key"))
    }

    /// Wrap an existing key (tests).
    pub fn from_public_key(key: rsa::PublicKey) -> Self {
        Self(key)
    }
}

// ---------------------------------------------------------------------------------------------
// JWT plumbing
// ---------------------------------------------------------------------------------------------

struct Jwt<'a> {
    header: Map<String, Value>,
    payload: Map<String, Value>,
    signing_input: &'a str,
    signature: Vec<u8>,
}

fn split_jwt(token: &str) -> Result<(&str, &str, &str)> {
    let mut parts = token.split('.');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(h), Some(p), Some(s), None) if !h.is_empty() && !p.is_empty() && !s.is_empty() => {
            Ok((h, p, s))
        }
        _ => Err(malformed("a JWT must have three parts")),
    }
}

fn json_object(b64: &str, what: &'static str) -> Result<Map<String, Value>> {
    let bytes = b64_decode(b64).map_err(|_| malformed(what))?;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(malformed(what)),
    }
}

fn parse_jwt(token: &str) -> Result<Jwt<'_>> {
    if token.len() > MAX_AUTH_JWT_LEN {
        return Err(AuthError::TooLarge("token"));
    }
    let (h, p, s) = split_jwt(token)?;
    let signing_input = &token[..h.len() + 1 + p.len()];
    Ok(Jwt {
        header: json_object(h, "JWT header")?,
        payload: json_object(p, "JWT payload")?,
        signing_input,
        signature: b64_decode(s).map_err(|_| malformed("JWT signature"))?,
    })
}

/// The header's `alg` must be exactly the expected one (so `none` and algorithm confusion fail
/// before any key is touched).
fn require_alg(header: &Map<String, Value>, expected: &str) -> Result<()> {
    match header.get("alg").and_then(Value::as_str) {
        Some(alg) if alg == expected => Ok(()),
        _ => Err(AuthError::Algorithm),
    }
}

fn verify_es384(
    signing_input: &str,
    signature: &[u8],
    key: &ClientKey,
    what: &'static str,
) -> Result<()> {
    let signature = Signature::from_slice(signature).map_err(|_| AuthError::Signature(what))?;
    key.verifying_key()
        .verify(signing_input.as_bytes(), &signature)
        .map_err(|_| AuthError::Signature(what))
}

fn str_claim<'a>(m: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    m.get(key).and_then(Value::as_str)
}

fn key_claim(m: &Map<String, Value>, key: &str) -> Result<ClientKey> {
    ClientKey::from_base64_der(str_claim(m, key).ok_or(malformed("missing public key claim"))?)
}

/// `exp` and `nbf` against `now` (seconds since the epoch) with [`CLOCK_SKEW_SECS`] of slack.
fn check_window(
    m: &Map<String, Value>,
    now: i64,
    require_exp: bool,
    what: &'static str,
) -> Result<()> {
    let number = |key: &str| m.get(key).and_then(Value::as_f64);
    let now = now as f64;
    let skew = CLOCK_SKEW_SECS as f64;
    match number("exp") {
        Some(exp) if now > exp + skew => return Err(AuthError::Expired(what)),
        Some(_) => {}
        None if require_exp => return Err(malformed("missing exp")),
        None => {}
    }
    if let Some(nbf) = number("nbf")
        && now < nbf - skew
    {
        return Err(AuthError::NotYetValid(what));
    }
    Ok(())
}

fn parse_xuid(xuid: &str) -> Result<u64> {
    if xuid.is_empty() {
        return Err(AuthError::NotSignedIn);
    }
    if xuid.len() > 20 || !xuid.bytes().all(|b| b.is_ascii_digit()) {
        return Err(malformed("XUID is not a number"));
    }
    xuid.parse().map_err(|_| malformed("XUID is not a number"))
}

// ---------------------------------------------------------------------------------------------
// Results
// ---------------------------------------------------------------------------------------------

/// How the identity was proven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMethod {
    /// The multiplayer token signed by the Minecraft authorization service.
    Token,
    /// The legacy three-token chain rooted in Mojang's key.
    MojangChain,
}

/// An identity proven by a trusted signature. Everything in it comes from a verified token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedIdentity {
    /// The Xbox Live account id; never zero.
    pub xuid: u64,
    /// The gamertag as the service has it (not yet made valid for any game).
    pub display_name: String,
    /// PlayFab entity id (token logins only).
    pub playfab_id: String,
    pub title_id: String,
    /// The key the client signs its client data with and encrypts under.
    pub client_key: ClientKey,
    pub method: AuthMethod,
}

// ---------------------------------------------------------------------------------------------
// Token
// ---------------------------------------------------------------------------------------------

/// The `kid` of a token, read without verifying anything, so the frontend can fetch the right
/// key. Fails unless the token claims the expected `alg`.
pub fn token_key_id(token: &str) -> Result<String> {
    if token.len() > MAX_AUTH_JWT_LEN {
        return Err(AuthError::TooLarge("token"));
    }
    let (h, _, _) = split_jwt(token)?;
    let header = json_object(h, "JWT header")?;
    require_alg(&header, ALG_RS256)?;
    match str_claim(&header, "kid") {
        Some(kid) if !kid.is_empty() && kid.len() <= 128 => Ok(kid.to_owned()),
        _ => Err(malformed("token has no usable kid")),
    }
}

/// Verify a multiplayer token against the service key it names.
pub fn verify_token(
    token: &str,
    key: &RsaVerifyingKey,
    issuer: &str,
    audience: &str,
    now: i64,
) -> Result<VerifiedIdentity> {
    let jwt = parse_jwt(token)?;
    require_alg(&jwt.header, ALG_RS256)?;
    {
        use rsa::pkcs1v15::{Signature, VerifyingKey};
        use rsa::signature::Verifier as _;
        let verifier = VerifyingKey::<sha2::Sha256>::new(key.0.clone());
        let signature = Signature::try_from(jwt.signature.as_slice())
            .map_err(|_| AuthError::Signature("token"))?;
        verifier
            .verify(jwt.signing_input.as_bytes(), &signature)
            .map_err(|_| AuthError::Signature("token"))?;
    }
    // Signature verified: the claims can be believed from here on.
    let claims = &jwt.payload;
    let expected_iss = issuer.trim_end_matches('/');
    let received_iss = str_claim(claims, "iss").map(|s| s.trim_end_matches('/'));
    if expected_iss.is_empty() || received_iss != Some(expected_iss) {
        return Err(AuthError::Issuer);
    }
    let audience_ok = match claims.get("aud") {
        Some(Value::String(a)) => a == audience,
        Some(Value::Array(list)) => list.iter().any(|a| a.as_str() == Some(audience)),
        _ => false,
    };
    if !audience_ok {
        return Err(AuthError::Audience);
    }
    check_window(claims, now, true, "token")?;
    let xuid = parse_xuid(str_claim(claims, "xid").unwrap_or(""))?;
    let display_name = str_claim(claims, "xname").unwrap_or("");
    if display_name.is_empty() {
        return Err(malformed("token has no gamertag"));
    }
    Ok(VerifiedIdentity {
        xuid,
        display_name: display_name.to_owned(),
        playfab_id: str_claim(claims, "mid").unwrap_or("").to_owned(),
        title_id: str_claim(claims, "tid").unwrap_or("").to_owned(),
        client_key: key_claim(claims, "cpk")?,
        method: AuthMethod::Token,
    })
}

// ---------------------------------------------------------------------------------------------
// Legacy chain
// ---------------------------------------------------------------------------------------------

/// Verify the three-token legacy chain. Anything else (one self-signed token, other lengths) is
/// refused: a signed-in client always sends three.
pub fn verify_chain(chain: &[String], roots: &TrustAnchors, now: i64) -> Result<VerifiedIdentity> {
    if chain.len() != 3 {
        return Err(AuthError::NotSignedIn);
    }
    // Structure, algorithms, trust anchor and time windows first: they are cheap and decide most
    // refusals. Signatures (the expensive part) come last.
    let first = parse_jwt(&chain[0])?;
    require_alg(&first.header, ALG_ES384)?;
    let first_key = ClientKey::from_base64_der(
        str_claim(&first.header, "x5u").ok_or(malformed("first token has no x5u"))?,
    )?;
    check_window(&first.payload, now, false, "chain")?;
    let root = key_claim(&first.payload, "identityPublicKey")?;
    if !roots.contains(&root) {
        return Err(AuthError::UntrustedRoot);
    }

    let second = parse_jwt(&chain[1])?;
    require_alg(&second.header, ALG_ES384)?;
    check_window(&second.payload, now, true, "chain")?;
    if str_claim(&second.payload, "iss") != Some(CHAIN_ISSUER) {
        return Err(AuthError::Issuer);
    }
    let middle = key_claim(&second.payload, "identityPublicKey")?;

    let third = parse_jwt(&chain[2])?;
    require_alg(&third.header, ALG_ES384)?;
    check_window(&third.payload, now, true, "chain")?;
    if str_claim(&third.payload, "iss") != Some(CHAIN_ISSUER) {
        return Err(AuthError::Issuer);
    }

    verify_es384(second.signing_input, &second.signature, &root, "chain")?;
    verify_es384(third.signing_input, &third.signature, &middle, "chain")?;
    verify_es384(first.signing_input, &first.signature, &first_key, "chain")?;

    // Verified: read the identity.
    let extra = third
        .payload
        .get("extraData")
        .and_then(Value::as_object)
        .ok_or(malformed("chain has no extraData"))?;
    let xuid = parse_xuid(str_claim(extra, "XUID").unwrap_or(""))?;
    let display_name = str_claim(extra, "displayName").unwrap_or("");
    if display_name.is_empty() {
        return Err(malformed("chain has no gamertag"));
    }
    Ok(VerifiedIdentity {
        xuid,
        display_name: display_name.to_owned(),
        playfab_id: String::new(),
        title_id: str_claim(extra, "titleId").unwrap_or("").to_owned(),
        client_key: key_claim(&third.payload, "identityPublicKey")?,
        method: AuthMethod::MojangChain,
    })
}

// ---------------------------------------------------------------------------------------------
// Client data
// ---------------------------------------------------------------------------------------------

/// Verify the client-data JWT against the key the authenticated identity established and return
/// its payload. The (large) payload is decoded only after the signature held.
pub fn verify_client_data(jwt: &str, key: &ClientKey) -> Result<Map<String, Value>> {
    let (h, p, s) = split_jwt(jwt)?;
    if h.len() > MAX_CLIENT_HEADER_LEN {
        return Err(AuthError::TooLarge("client data header"));
    }
    let header = json_object(h, "client data header")?;
    require_alg(&header, ALG_ES384)?;
    let signature = b64_decode(s).map_err(|_| malformed("client data signature"))?;
    verify_es384(
        &jwt[..h.len() + 1 + p.len()],
        &signature,
        key,
        "client data",
    )?;
    json_object(p, "client data payload")
}

impl From<ProtocolError> for AuthError {
    fn from(_: ProtocolError) -> Self {
        AuthError::Malformed("login request")
    }
}
