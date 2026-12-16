//! Tests of login verification and encryption (online mode).

use crate::auth::{
    self, AuthError, AuthMethod, ClientKey, MOJANG_ROOT_PUBLIC_KEY, MULTIPLAYER_AUDIENCE,
    TrustAnchors,
};
use crate::batch::{BatchCipher, BatchCodec, Compression};
use crate::encryption::{self, SessionCipher};
use crate::forge::{RsaSigner, SigningIdentity, frame_login, unsigned_jwt};
use crate::login::{parse_connection_request, split_connection_request};
use serde_json::{Value, json};

const NOW: i64 = 1_800_000_000;
const ISSUER: &str = "https://auth.test.invalid/";

fn hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Encryption
// ---------------------------------------------------------------------------------------------

/// Vector computed with other software: key by `python hashlib` (SHA-256), the keystream and the
/// ciphertext by `openssl enc -aes-256-ctr`, the checksum by `hashlib` over
/// `le64(counter) || payload || key`.
mod vector {
    pub const SALT: &str = "000102030405060708090a0b0c0d0e0f";
    /// 48 bytes `0x10..=0x3f`, standing in for the ECDH x coordinate.
    pub const SECRET: &str = "101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f";
    pub const KEY: &str = "fdeab9acf3710362bd2658cdc9a29e8f9c757fcf9811603a8c447cd1d9151108";
    pub const PLAIN0: &str = "ff68656c6c6f20626564726f636b";
    pub const PLAIN1: &str = "ff7365636f6e64206672616d65";
    pub const CHECKSUM0: &str = "edeee0023098ad63";
    pub const CHECKSUM1: &str = "ec094a2a9aaa7698";
    pub const CIPHER0: &str = "c2fecaa82f4fdab2a4b6b870d3c0269a1f384786cf83";
    pub const CIPHER1: &str = "57842f15ed4fc364394cdddf7c83633ed60b85b92b";
}

fn vector_key() -> [u8; 32] {
    hex(vector::KEY).try_into().unwrap()
}

#[test]
fn key_derivation_matches_an_independent_computation() {
    let key = encryption::derive_key(&hex(vector::SALT), &hex(vector::SECRET));
    assert_eq!(key.as_slice(), hex(vector::KEY).as_slice());
}

#[test]
fn checksum_matches_an_independent_computation() {
    let key = vector_key();
    assert_eq!(
        encryption::checksum(0, &hex(vector::PLAIN0), &key).as_slice(),
        hex(vector::CHECKSUM0).as_slice()
    );
    assert_eq!(
        encryption::checksum(1, &hex(vector::PLAIN1), &key).as_slice(),
        hex(vector::CHECKSUM1).as_slice()
    );
}

#[test]
fn cipher_matches_an_independent_ctr_stream() {
    // Encrypting two frames continues one CTR stream and counts the frames.
    let mut sender = SessionCipher::new(vector_key());
    assert_eq!(sender.encrypt(hex(vector::PLAIN0)), hex(vector::CIPHER0));
    assert_eq!(sender.encrypt(hex(vector::PLAIN1)), hex(vector::CIPHER1));
    let mut receiver = SessionCipher::new(vector_key());
    assert_eq!(
        receiver.decrypt(hex(vector::CIPHER0)).unwrap(),
        hex(vector::PLAIN0)
    );
    assert_eq!(
        receiver.decrypt(hex(vector::CIPHER1)).unwrap(),
        hex(vector::PLAIN1)
    );
}

fn paired() -> (SessionCipher, SessionCipher) {
    let client = SigningIdentity::generate();
    let handshake = encryption::server_handshake(&client.public_key()).unwrap();
    let client_side = encryption::client_handshake(handshake.jwt.as_bytes(), &client).unwrap();
    (handshake.cipher, client_side)
}

#[test]
fn handshake_derives_the_same_key_on_both_sides() {
    let (mut server, mut client) = paired();
    let up = client.encrypt(b"\x00client to server".to_vec());
    assert_eq!(server.decrypt(up).unwrap(), b"\x00client to server");
    let down = server.encrypt(b"\x00server to client".to_vec());
    assert_eq!(client.decrypt(down).unwrap(), b"\x00server to client");
}

#[test]
fn handshake_token_has_the_documented_shape() {
    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    let client = SigningIdentity::generate();
    let handshake = encryption::server_handshake(&client.public_key()).unwrap();
    let parts: Vec<&str> = handshake.jwt.split('.').collect();
    assert_eq!(parts.len(), 3);
    let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
    assert_eq!(header["alg"], "ES384");
    // The header names the server's key; it parses as a P-384 key.
    ClientKey::from_base64_der(header["x5u"].as_str().unwrap()).unwrap();
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
    assert_eq!(
        STANDARD
            .decode(claims["salt"].as_str().unwrap())
            .unwrap()
            .len(),
        encryption::SALT_LEN
    );
    // Two handshakes never share a key or a salt.
    let other = encryption::server_handshake(&client.public_key()).unwrap();
    assert_ne!(handshake.jwt, other.jwt);
}

#[test]
fn client_refuses_a_forged_handshake_token() {
    let client = SigningIdentity::generate();
    let handshake = encryption::server_handshake(&client.public_key()).unwrap();
    // Flip a character of the signature.
    let mut forged = handshake.jwt.clone().into_bytes();
    let last = forged.len() - 3;
    forged[last] = if forged[last] == b'A' { b'B' } else { b'A' };
    assert!(encryption::client_handshake(&forged, &client).is_err());
    assert!(encryption::client_handshake(b"not a jwt", &client).is_err());
}

fn codec_pair() -> (BatchCodec, BatchCodec) {
    let (server, client) = paired();
    let mut a = BatchCodec::new();
    let mut b = BatchCodec::new();
    for codec in [&mut a, &mut b] {
        codec.enable_compression(Compression::Flate, 256);
    }
    a.set_cipher(Box::new(server));
    b.set_cipher(Box::new(client));
    (a, b)
}

#[test]
fn encrypted_frames_round_trip_with_compression() {
    let (mut server, mut client) = codec_pair();
    let big = vec![7u8; 5000];
    for i in 0..5u8 {
        let packets = vec![vec![1, i, 2, 3], big.clone()];
        let frame = server.encode(&packets).unwrap();
        assert_eq!(frame[0], 0xFE);
        assert_eq!(client.decode(&frame).unwrap(), packets);
        let frame = client.encode(&[vec![9, i]]).unwrap();
        assert_eq!(server.decode(&frame).unwrap(), vec![vec![9, i]]);
    }
}

#[test]
fn a_tampered_frame_is_refused_and_poisons_the_stream() {
    let (mut server, mut client) = codec_pair();
    let mut frame = client.encode(&[vec![1, 2, 3, 4, 5]]).unwrap();
    let middle = frame.len() / 2;
    frame[middle] ^= 0x01;
    assert!(server.decode(&frame).is_err());
    // The stream is out of step now, so even an honest frame is not accepted.
    let honest = client.encode(&[vec![1, 2, 3]]).unwrap();
    assert!(server.decode(&honest).is_err());
}

#[test]
fn a_replayed_frame_is_refused() {
    let (mut server, mut client) = codec_pair();
    let frame = client.encode(&[vec![1, 2, 3, 4, 5]]).unwrap();
    assert!(server.decode(&frame).is_ok());
    assert!(server.decode(&frame).is_err());
}

#[test]
fn frames_out_of_order_are_refused() {
    let (mut server, mut client) = codec_pair();
    let first = client.encode(&[vec![1]]).unwrap();
    let second = client.encode(&[vec![2]]).unwrap();
    assert!(server.decode(&second).is_err());
    let _ = first;
}

#[test]
fn a_dropped_frame_is_refused() {
    let (mut server, mut client) = codec_pair();
    let _lost = client.encode(&[vec![1]]).unwrap();
    let next = client.encode(&[vec![2]]).unwrap();
    assert!(server.decode(&next).is_err());
}

#[test]
fn a_plaintext_frame_after_encryption_started_is_refused() {
    let (mut server, _client) = codec_pair();
    let mut plain = BatchCodec::new();
    plain.enable_compression(Compression::Flate, 256);
    for body in [vec![vec![1u8, 2, 3]], vec![vec![0u8; 3000]]] {
        let frame = plain.encode(&body).unwrap();
        assert!(server.decode(&frame).is_err());
    }
    let mut short = BatchCodec::new();
    short.enable_compression(Compression::Flate, 256);
    let (mut fresh, _c) = codec_pair();
    // Fewer bytes than a checksum.
    assert!(fresh.decode(&[0xFE, 1, 2, 3]).is_err());
    let _ = short;
}

// ---------------------------------------------------------------------------------------------
// Login verification
// ---------------------------------------------------------------------------------------------

/// A pretend Mojang: root key, an intermediate key, and the RSA service key.
struct Authority {
    root: SigningIdentity,
    middle: SigningIdentity,
    service: RsaSigner,
}

fn authority() -> Authority {
    Authority {
        root: SigningIdentity::generate(),
        middle: SigningIdentity::generate(),
        service: RsaSigner::test_key_a(),
    }
}

impl Authority {
    fn anchors(&self) -> TrustAnchors {
        TrustAnchors::new(vec![self.root.public_key()])
    }

    fn chain(&self, client: &SigningIdentity, tweak: impl Fn(usize, &mut Value)) -> Vec<String> {
        let window = json!({ "nbf": NOW - 100, "exp": NOW + 86_400 });
        let mut first = json!({ "identityPublicKey": self.root.public_key().to_base64_der() });
        first
            .as_object_mut()
            .unwrap()
            .extend(window.as_object().unwrap().clone());
        let mut second = json!({
            "iss": "Mojang",
            "identityPublicKey": self.middle.public_key().to_base64_der(),
        });
        second
            .as_object_mut()
            .unwrap()
            .extend(window.as_object().unwrap().clone());
        let mut third = json!({
            "iss": "Mojang",
            "identityPublicKey": client.public_key().to_base64_der(),
            "extraData": {
                "XUID": "2535428691234567",
                "displayName": "Chain Gamer",
                "identity": "11111111-2222-3333-4444-555555555555",
                "titleId": "896928775",
            },
        });
        third
            .as_object_mut()
            .unwrap()
            .extend(window.as_object().unwrap().clone());
        let (mut p0, mut p1, mut p2) = (first, second, third);
        tweak(0, &mut p0);
        tweak(1, &mut p1);
        tweak(2, &mut p2);
        vec![
            client.sign_self_jwt(&p0),
            self.root.sign_self_jwt(&p1),
            self.middle.sign_self_jwt(&p2),
        ]
    }

    fn token_claims(&self, client: &SigningIdentity) -> Value {
        json!({
            "iss": ISSUER,
            "aud": MULTIPLAYER_AUDIENCE,
            "nbf": NOW - 100,
            "exp": NOW + 3600,
            "xid": "2535428691234567",
            "xname": "Token Gamer",
            "mid": "PLAYFAB1",
            "tid": "20CA2",
            "cpk": client.public_key().to_base64_der(),
        })
    }

    fn token(&self, claims: &Value) -> String {
        self.service
            .sign_jwt(&json!({ "alg": "RS256", "kid": "key-1" }), claims)
    }
}

fn verify(token: &str, a: &Authority) -> Result<auth::VerifiedIdentity, AuthError> {
    auth::verify_token(
        token,
        &a.service.verifying_key(),
        ISSUER,
        MULTIPLAYER_AUDIENCE,
        NOW,
    )
}

#[test]
fn mojang_root_key_constant_is_a_valid_p384_key() {
    ClientKey::from_base64_der(MOJANG_ROOT_PUBLIC_KEY).unwrap();
    assert!(
        TrustAnchors::mojang()
            .contains(&ClientKey::from_base64_der(MOJANG_ROOT_PUBLIC_KEY).unwrap())
    );
}

#[test]
fn token_issuer_normalises_trailing_slash() {
    let a = authority();
    let client = SigningIdentity::generate();
    // Token carries trailing slash; expected issuer omits it.
    let token_with_slash = a.token(&a.token_claims(&client));
    let id = auth::verify_token(
        &token_with_slash,
        &a.service.verifying_key(),
        ISSUER.trim_end_matches('/'),
        MULTIPLAYER_AUDIENCE,
        NOW,
    )
    .unwrap();
    assert_eq!(id.display_name, "Token Gamer");

    // Token omits trailing slash; expected issuer carries it.
    let mut claims = a.token_claims(&client);
    claims["iss"] = json!(ISSUER.trim_end_matches('/'));
    let token_without_slash = a.token(&claims);
    auth::verify_token(
        &token_without_slash,
        &a.service.verifying_key(),
        ISSUER,
        MULTIPLAYER_AUDIENCE,
        NOW,
    )
    .unwrap();

    // A different issuer still fails even with trailing slash normalisation.
    assert_eq!(
        auth::verify_token(
            &token_without_slash,
            &a.service.verifying_key(),
            "https://other.test.invalid/",
            MULTIPLAYER_AUDIENCE,
            NOW,
        ),
        Err(AuthError::Issuer)
    );
}

#[test]
fn a_good_chain_verifies() {
    let a = authority();
    let client = SigningIdentity::generate();
    let id = auth::verify_chain(&a.chain(&client, |_, _| {}), &a.anchors(), NOW).unwrap();
    assert_eq!(id.xuid, 2_535_428_691_234_567);
    assert_eq!(id.display_name, "Chain Gamer");
    assert_eq!(id.title_id, "896928775");
    assert_eq!(id.client_key, client.public_key());
    assert_eq!(id.method, AuthMethod::MojangChain);
}

#[test]
fn chains_that_are_not_authenticated_are_refused() {
    let a = authority();
    let client = SigningIdentity::generate();
    let chain = a.chain(&client, |_, _| {});
    // A single self-signed token (an offline login).
    assert_eq!(
        auth::verify_chain(&chain[..1], &a.anchors(), NOW),
        Err(AuthError::NotSignedIn)
    );
    assert_eq!(
        auth::verify_chain(&[], &a.anchors(), NOW),
        Err(AuthError::NotSignedIn)
    );
    // A chain whose root the server does not trust (someone else's root).
    let stranger = authority();
    assert_eq!(
        auth::verify_chain(&stranger.chain(&client, |_, _| {}), &a.anchors(), NOW),
        Err(AuthError::UntrustedRoot)
    );
    // The chain names the right root but the middle token was signed by someone else.
    let mut forged = chain.clone();
    forged[1] = SigningIdentity::generate().sign_self_jwt(&json!({
        "iss": "Mojang",
        "identityPublicKey": a.middle.public_key().to_base64_der(),
        "exp": NOW + 100,
    }));
    assert!(matches!(
        auth::verify_chain(&forged, &a.anchors(), NOW),
        Err(AuthError::Signature(_))
    ));
}

#[test]
fn chain_time_windows_and_issuer_are_checked() {
    let a = authority();
    let client = SigningIdentity::generate();
    let expired = a.chain(&client, |i, p| {
        if i == 2 {
            p["exp"] = json!(NOW - 3600);
        }
    });
    assert!(matches!(
        auth::verify_chain(&expired, &a.anchors(), NOW),
        Err(AuthError::Expired(_))
    ));
    let early = a.chain(&client, |i, p| {
        if i == 1 {
            p["nbf"] = json!(NOW + 3600);
        }
    });
    assert!(matches!(
        auth::verify_chain(&early, &a.anchors(), NOW),
        Err(AuthError::NotYetValid(_))
    ));
    let within_skew = a.chain(&client, |i, p| {
        if i == 2 {
            p["exp"] = json!(NOW - 30);
            p["nbf"] = json!(NOW + 30);
        }
    });
    assert!(auth::verify_chain(&within_skew, &a.anchors(), NOW).is_ok());
    let wrong_issuer = a.chain(&client, |i, p| {
        if i == 2 {
            p["iss"] = json!("Someone");
        }
    });
    assert_eq!(
        auth::verify_chain(&wrong_issuer, &a.anchors(), NOW),
        Err(AuthError::Issuer)
    );
}

#[test]
fn chain_algorithms_are_fixed() {
    let a = authority();
    let client = SigningIdentity::generate();
    let mut chain = a.chain(&client, |_, _| {});
    // The middle token claims `none` (or HS256) in its header.
    let payload = json!({
        "iss": "Mojang",
        "identityPublicKey": a.middle.public_key().to_base64_der(),
        "exp": NOW + 100,
    });
    for alg in ["none", "HS256", "RS256", "es384"] {
        chain[1] = unsigned_jwt(&json!({ "alg": alg }), &payload, b"junk");
        assert_eq!(
            auth::verify_chain(&chain, &a.anchors(), NOW),
            Err(AuthError::Algorithm),
            "{alg}"
        );
    }
}

#[test]
fn chain_without_xuid_is_refused() {
    let a = authority();
    let client = SigningIdentity::generate();
    let chain = a.chain(&client, |i, p| {
        if i == 2 {
            p["extraData"]["XUID"] = json!("");
        }
    });
    assert_eq!(
        auth::verify_chain(&chain, &a.anchors(), NOW),
        Err(AuthError::NotSignedIn)
    );
}

#[test]
fn a_good_token_verifies() {
    let a = authority();
    let client = SigningIdentity::generate();
    let token = a.token(&a.token_claims(&client));
    assert_eq!(auth::token_key_id(&token).unwrap(), "key-1");
    let id = verify(&token, &a).unwrap();
    assert_eq!(id.xuid, 2_535_428_691_234_567);
    assert_eq!(id.display_name, "Token Gamer");
    assert_eq!(id.playfab_id, "PLAYFAB1");
    assert_eq!(id.client_key, client.public_key());
    assert_eq!(id.method, AuthMethod::Token);
    // `aud` may be an array.
    let mut claims = a.token_claims(&client);
    claims["aud"] = json!(["other", MULTIPLAYER_AUDIENCE]);
    assert!(verify(&a.token(&claims), &a).is_ok());
}

#[test]
fn bad_tokens_are_refused() {
    let a = authority();
    let client = SigningIdentity::generate();
    let claims = a.token_claims(&client);

    let with = |f: &dyn Fn(&mut Value)| {
        let mut c = claims.clone();
        f(&mut c);
        a.token(&c)
    };
    assert_eq!(
        verify(&with(&|c| c["iss"] = json!("https://evil.invalid/")), &a),
        Err(AuthError::Issuer)
    );
    assert_eq!(
        verify(&with(&|c| c["aud"] = json!("api://something-else")), &a),
        Err(AuthError::Audience)
    );
    assert_eq!(
        verify(
            &with(&|c| {
                c.as_object_mut().unwrap().remove("aud");
            }),
            &a
        ),
        Err(AuthError::Audience)
    );
    assert!(matches!(
        verify(&with(&|c| c["exp"] = json!(NOW - 3600)), &a),
        Err(AuthError::Expired(_))
    ));
    assert!(matches!(
        verify(&with(&|c| c["nbf"] = json!(NOW + 3600)), &a),
        Err(AuthError::NotYetValid(_))
    ));
    assert!(matches!(
        verify(
            &with(&|c| {
                c.as_object_mut().unwrap().remove("exp");
            }),
            &a
        ),
        Err(AuthError::Malformed(_))
    ));
    // No XUID: a PlayFab-only or offline account.
    assert_eq!(
        verify(
            &with(&|c| {
                c.as_object_mut().unwrap().remove("xid");
            }),
            &a
        ),
        Err(AuthError::NotSignedIn)
    );
    assert!(matches!(
        verify(&with(&|c| c["xid"] = json!("12ab")), &a),
        Err(AuthError::Malformed(_))
    ));
    assert!(matches!(
        verify(&with(&|c| c["cpk"] = json!("AAAA")), &a),
        Err(AuthError::Malformed(_))
    ));
    // Signed by a different RSA key than the one the server trusts.
    let imposter = RsaSigner::test_key_b();
    let forged = imposter.sign_jwt(&json!({ "alg": "RS256", "kid": "key-1" }), &claims);
    assert_eq!(verify(&forged, &a), Err(AuthError::Signature("token")));
}

#[test]
fn token_algorithms_are_fixed() {
    let a = authority();
    let client = SigningIdentity::generate();
    let claims = a.token_claims(&client);
    // A token a client signed itself (what an offline login of a new client sends).
    let self_signed = client.sign_self_jwt(&claims);
    assert_eq!(auth::token_key_id(&self_signed), Err(AuthError::Algorithm));
    assert_eq!(verify(&self_signed, &a), Err(AuthError::Algorithm));
    for alg in ["none", "None", "HS256", "ES384", "RS384", "PS256"] {
        let token = unsigned_jwt(&json!({ "alg": alg, "kid": "key-1" }), &claims, b"junk");
        assert_eq!(
            auth::token_key_id(&token),
            Err(AuthError::Algorithm),
            "{alg}"
        );
        assert_eq!(verify(&token, &a), Err(AuthError::Algorithm), "{alg}");
    }
    // No alg at all.
    let token = unsigned_jwt(&json!({ "kid": "key-1" }), &claims, b"junk");
    assert_eq!(verify(&token, &a), Err(AuthError::Algorithm));
    // RS256 without a kid cannot be matched to a key.
    let no_kid = a.service.sign_jwt(&json!({ "alg": "RS256" }), &claims);
    assert!(matches!(
        auth::token_key_id(&no_kid),
        Err(AuthError::Malformed(_))
    ));
}

#[test]
fn oversized_and_malformed_tokens_are_refused_before_decoding() {
    let a = authority();
    let huge = format!("{}.{}.{}", "a".repeat(40_000), "b", "c");
    assert_eq!(auth::token_key_id(&huge), Err(AuthError::TooLarge("token")));
    assert_eq!(verify(&huge, &a), Err(AuthError::TooLarge("token")));
    for bad in ["", "a", "a.b", "a.b.c.d", "..", "a..c", "!!.!!.!!"] {
        assert!(verify(bad, &a).is_err(), "{bad:?}");
        assert!(auth::token_key_id(bad).is_err(), "{bad:?}");
    }
    assert!(auth::verify_chain(&["x".into(), "y".into(), "z".into()], &a.anchors(), NOW).is_err());
}

#[test]
fn client_data_must_be_signed_by_the_authenticated_key() {
    let client = SigningIdentity::generate();
    let other = SigningIdentity::generate();
    let payload = json!({ "DeviceOS": 7, "SkinId": "x" });
    let good = client.sign_self_jwt(&payload);
    let map = auth::verify_client_data(&good, &client.public_key()).unwrap();
    assert_eq!(map["DeviceOS"], 7);
    assert_eq!(
        auth::verify_client_data(&other.sign_self_jwt(&payload), &client.public_key()),
        Err(AuthError::Signature("client data"))
    );
    // Header lies about the algorithm.
    let none = unsigned_jwt(&json!({ "alg": "none" }), &payload, b"junk");
    assert_eq!(
        auth::verify_client_data(&none, &client.public_key()),
        Err(AuthError::Algorithm)
    );
    // Payload swapped after signing.
    let parts: Vec<&str> = good.split('.').collect();
    let swapped = format!(
        "{}.{}.{}",
        parts[0],
        unsigned_jwt(&json!({}), &json!({ "DeviceOS": 1 }), b"")
            .split('.')
            .nth(1)
            .unwrap(),
        parts[2]
    );
    assert!(auth::verify_client_data(&swapped, &client.public_key()).is_err());
    // Oversized header.
    let long = format!("{}.{}.{}", "a".repeat(5000), "b", "c");
    assert!(matches!(
        auth::verify_client_data(&long, &client.public_key()),
        Err(AuthError::TooLarge(_))
    ));
}

#[test]
fn login_envelope_is_bounded_and_split() {
    let a = authority();
    let client = SigningIdentity::generate();
    let chain = a.chain(&client, |_, _| {});
    let token = a.token(&a.token_claims(&client));
    let client_jwt = client.sign_self_jwt(&json!({ "SkinId": "s" }));
    let raw = split_connection_request(&frame_login(0, &chain, &token, &client_jwt)).unwrap();
    assert_eq!(raw.authentication_type, 0);
    assert_eq!(raw.chain, chain);
    assert_eq!(raw.token, token);
    assert_eq!(raw.client_jwt, client_jwt);

    // Guests are refused at the envelope.
    assert!(split_connection_request(&frame_login(1, &chain, &token, &client_jwt)).is_err());
    // Too many chain elements, and absurd nesting.
    let many: Vec<String> = (0..20).map(|i| i.to_string()).collect();
    assert!(split_connection_request(&frame_login(0, &many, "", &client_jwt)).is_err());
    let deep = format!("{}{}", "[".repeat(100), "]".repeat(100));
    let mut data = Vec::new();
    data.extend_from_slice(&(deep.len() as i32).to_le_bytes());
    data.extend_from_slice(deep.as_bytes());
    data.extend_from_slice(&0i32.to_le_bytes());
    assert!(split_connection_request(&data).is_err());
    // The unverified parser still reads the same request.
    assert!(parse_connection_request(&frame_login(0, &chain, "", &client_jwt)).is_ok());
}
