//! Building logins and signing keys, for tests and bots.
//!
//! A real client holds a P-384 key and gets tokens from Mojang and Xbox Live; a test plays both
//! roles with keys of its own (the server then trusts those keys, see
//! [`crate::auth::TrustAnchors::new`]). Nothing here is needed to *serve* clients.

use crate::auth::{ClientKey, RsaVerifyingKey};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p384::SecretKey;
use p384::ecdsa::signature::Signer as _;
use p384::ecdsa::{Signature, SigningKey};
use p384::elliptic_curve::Generate as _;
use rsa::pkcs8::DecodePrivateKey;
use serde_json::{Value, json};

/// A P-384 key pair that signs ES384 JWTs.
pub struct SigningIdentity {
    secret: SecretKey,
}

impl SigningIdentity {
    pub fn generate() -> Self {
        Self {
            secret: SecretKey::generate(),
        }
    }

    pub fn public_key(&self) -> ClientKey {
        ClientKey(self.secret.public_key())
    }

    pub(crate) fn secret(&self) -> &SecretKey {
        &self.secret
    }

    /// An ES384 JWT with exactly the given header and payload. (The header decides nothing about
    /// the signature: it is always ES384, so a test can lie about `alg`.)
    pub fn sign_jwt(&self, header: &Value, payload: &Value) -> String {
        let input = format!("{}.{}", part(header), part(payload));
        let signature: Signature = SigningKey::from(&self.secret).sign(input.as_bytes());
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
    }

    /// An ES384 JWT whose `x5u` header is this key (what clients do for their own tokens).
    pub fn sign_self_jwt(&self, payload: &Value) -> String {
        self.sign_jwt(
            &json!({ "alg": "ES384", "x5u": self.public_key().to_base64_der() }),
            payload,
        )
    }
}

/// An RSA key that signs RS256 JWTs (the role of the Minecraft authorization service).
pub struct RsaSigner {
    key: rsa::PrivateKey,
}

impl RsaSigner {
    /// From a PKCS#8 DER private key.
    pub fn from_pkcs8_der(der: &[u8]) -> Option<Self> {
        rsa::PrivateKey::from_pkcs8_der(der)
            .ok()
            .map(|key| Self { key })
    }

    pub fn verifying_key(&self) -> RsaVerifyingKey {
        RsaVerifyingKey::from_public_key(self.key.to_public_key())
    }

    /// The public key as a JWK (an element of a JWKS), for serving a test key set.
    pub fn jwk(&self, key_id: &str) -> Value {
        use rsa::traits::PublicKeyParts as _;
        let public = self.key.to_public_key();
        json!({
            "kty": "RSA",
            "use": "sig",
            "kid": key_id,
            "n": URL_SAFE_NO_PAD.encode(public.n_bytes()),
            "e": URL_SAFE_NO_PAD.encode(public.e_bytes()),
        })
    }

    /// An RS256 JWT with exactly the given header and payload.
    pub fn sign_jwt(&self, header: &Value, payload: &Value) -> String {
        use rsa::signature::{SignatureEncoding, Signer as _};
        let input = format!("{}.{}", part(header), part(payload));
        let signer = rsa::pkcs1v15::SigningKey::<sha2::Sha256>::new(self.key.clone());
        let signature = signer.sign(input.as_bytes());
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
    }
}

/// Two RSA-2048 PKCS#8 keys generated once for tests (`openssl genpkey`). They protect nothing:
/// the private halves are published here on purpose.
const TEST_RSA_KEY_A: &str = "MIIEvwIBADANBgkqhkiG9w0BAQEFAASCBKkwggSlAgEAAoIBAQDAVA9p3HWlQpGFXsuiP6ef0prXRjij+Q8tfCWpHf6imlAsZmVvkgaXrLcPEsVnzmdQXH5Iq8RJBqtdOjIEUKe04RoxuwA9UOcTizrzfKEyuGhvPwOfTtf5fQ4yf4xIRhscIZPVV5tA3A/zjuGLWlq9hjeiSJ6msI8a6G7kdU3IPCKWqa+DAJ5vGm1CYFKPb4nvUG80Lzg5wi8dSB6oyIjhwwmwsWISr3qj9pfSsnUgNA0XWNJdwuIm44AhQVeXgjZbLpxpcJCLbZghCXYZhKTPt3KI1V5cXlV4V/iOrn6gsilf5eFvj7dILD9xX8EuTQXgcwDr+Q0EocGM6hgDjurXAgMBAAECggEAOw71BrhcZelpny9LT6DFW+YDhzx4cx2tQ/Xd6K8dvJevK9srpdWM8bFnKxlEBgrTHdGxM6aPKS+DmqaeqkWMIhaHgSLfwXRg6Nb1vMQWCemnpBWRCq/e0S1OGUKidKUWeQ50g2wZ8BJDUbKb3rtZpt4aolozYZNQ9l3Og5fj0Srg1KfGH9mBNz1tUx22FNRy5fJ7TVGwN971olVy2vCDjUcq36R+h8POT7lMT7/TFkkInwyCVULeLrbNQjqF4U7gEq4GIMWTuwmtpe0kd3RdzeVCPwcvme0c0YQB+oQ2rD2U+hEcZJ+wG2LEW657vCXjQ2n5OU/7j/y7Q19bv03tYQKBgQD63b7dVWmluxxIbySgh/8sWSK3jMYVtF4LiMQXYP+2zCHblZo2zZ6o1XJB0scSho9T61k+cVvu7HImmlQZrBZi2gUD6eIGEa4aPmCmjIYOTMNrj96tKfw7t/0mldAWf1jAI8KWbZAwbOvJbH01F5mHQdUgzfwQUDgd1ap4kX/u9wKBgQDEQ6SMNKeNX95CIIFbwyjaRWCkWkc1PS3g19BrvpRVrXZipsxrWPtyl06ltSuVM8ErEq6piFz1aKufxWA/1hQrKBcR/bGbFmZNwt9tzYQ+Am8eTiFebWrzf46h1HWY+pEONZECsX/0A0eJe4pUVon7OpVlMTnQM4wNb+o+3feLIQKBgQCSRSC4ZMjIvSRsh4FPqHv8G6zGYOpOVXBQQVo0V3ZB2xwSsFPOiG1t+6Y3AvLXtmVzhNHwOqBj2rFkGK/YmCIlWQF7mq8S4tQksSIheeXgCJoY6TXouYY8O7b6/Hbr5yyUO0WF+DQOSDPiqcMHZc86sgPWsMO7r0pI+v/+dLenWQKBgQCu+xfzoOZZl0WTc2Ohqmf74qr9HTgrcTY8Jm2+AhZCJPtNjSTn+FeGnPwTpWkMBy6L9oYexGMMsZuCQPlFMNqed4nKEoOMn/XqEnodbYQfvQ/Q1xvNEoSuP+Wsxr1p/Mvi/UMiQZqwtVPMcYatFtLCWELmC3Nd+vc867DPCBsxwQKBgQCFELC2mWK+E4KIaW1AQLaSJBLhRtyCDJFwtvCYl4OswIuXh/wGUUHPYPcG9M2m+iKMJP8rIXZ397u/6eJ8xJkwYClis7XDMwqyLTQ5kI5xOrlPTagUUfdj5gE6Fva3kz/RqXiTasNQ3zVFZwU6J6NJUOzYOpXPlyhUzsO6mvyW9w==";
const TEST_RSA_KEY_B: &str = "MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQC/mOQnHiDc98GQExvtDYinCkegKjsXj8i/gQSae5ppV1uAcx8leHoiw9QimEILPQl4cXtcZsylZgg5w3bdITsEkulolO46vH10DXCpxuO5odf2V7Nxi4ODVw5BxwNuuICk5ZA+Tu4WBBAPbv0vSy3XOsLj5JpUzU7U0wTS4PNyj4opgTv5GfTMmc1tq0ILz4Gux0j/vtnwNnBTKDMweqQyUDzMC+2AyJNNdyFlaxOZJKVfc2FuYbuE8+txs1qsFu4UZLFTZSOvu3hlC2kUnLzTJdkNke7rd5jpXRRUaowDvUMGlDV5wN26Gf3VkTzan+R5xCv/N40elUGf+9zX66VxAgMBAAECggEAQ26Sgef7Jfn2wHfRQM2eFjgqfEbQtFqxCyFj1uEAt+l8dUlPIXd0+O5WJ3TR7bWmMyMxiRRPGzk9VOMj3vDWniX8iwe7jqWPO7yNNdufg1JgOT2llKVG/H8zr9fUr++0qxR2f091QP9eDaiA6Fe7wv/V3rIy1PzLLWE1VejBFcStHmpyDhrYmu02M5vS5ptcv9ZhgFBnqoXFVBLv8LAEahb6PZtMey5o0ukpZNypYR+8gPclzn51wjWChbefeOFNpVnHdKkSZ2b2NqD0hBCRsbXVpyohZDeGV3k0VgXEAhSECIN7lLS2wjKm2al5Gvhbz9mxU7eR+4MsNGt1Hw3Z1wKBgQD5QVc9ye+rytUrb899Al/L97ndJ/8GqLL5C6xZK//oojjspCkP9tajohCtq/Ey4uWC06c2GGtQEVMiJgme4OFVRNbbfMZrnJmAStilh3ClOcJz1/iS5lUG07OorMd4HFaRF2/CKDRkQAr8nqnlqpOrLyo3pOK8f4BgjpyKcYnFtwKBgQDEyCM9VgSJJkkHfg4haFnCCFPjtqdWAfgPjo7H0GSiPshCDzJINbvihmQt0A/Dx5ZWRoXEMsgpnfpsZVaq98pQu7c5mGTkuFWtY7tREod895sbgIeW8JvTHkNL+ewvdV2xUV3odYLebsWoWSVAnm0NaO3LBwIMe2Wo2e0l1RwuFwKBgQCRNIqBWXnBR8mFo35pog9ywJ9LgjhkhbS1tyIxVJuhx5eH7F5riW4jJ4+1zRwXe+0emPSpY/JoU59tnmEuaG19Ajx04yyoljMqdO/fBpcN+icY23FZCsvvzTa1heoyQ7f+kHuvzUIwQMrlvfzV6dha+oAKqIjaLSD5nzr8wAX14wKBgCnwvhIEk1Ln5gjCxSA5rWe9fqO5+lBKeyRVrfjIYapy1xu9QWpCiZjuK8vX3IRNta0NutTmPeMg2I7hymcGCQjL+XE9GcPlxdz+tJ3C5T2tSFHEQyHYhl2oxY8b5Ur4KM/yF6HD6fCei2ImHdp36aZCBuyOwdEHO9ORHwpBMZBhAoGBAM9kA1g1u/2N5SSmZNaX8uYQ0Xhv1F+DjklrKLVOcNx13Csrlx/2prvHtth4pNe0Cm1XmWfiKoelh9LPJyl1UGIvDgfqEpVJJc7Lo94g4Xl2NsY9uBzaBLef8HUsqno+V+wfGzm2zSbfR19gdg6gtEx823OMilBVQq4syamrNCwF";

impl RsaSigner {
    /// The first fixed test key.
    pub fn test_key_a() -> Self {
        Self::test_key(TEST_RSA_KEY_A)
    }

    /// The second fixed test key (a different key, for "signed by someone else" cases).
    pub fn test_key_b() -> Self {
        Self::test_key(TEST_RSA_KEY_B)
    }

    fn test_key(b64: &str) -> Self {
        use base64::engine::general_purpose::STANDARD;
        let der = STANDARD.decode(b64).expect("test key is base64");
        Self::from_pkcs8_der(&der).expect("test key is PKCS#8")
    }
}

fn part(value: &Value) -> String {
    URL_SAFE_NO_PAD.encode(value.to_string())
}

/// A JWT with a made-up signature (for `alg: none` and similar tests).
pub fn unsigned_jwt(header: &Value, payload: &Value, signature: &[u8]) -> String {
    format!(
        "{}.{}.{}",
        part(header),
        part(payload),
        URL_SAFE_NO_PAD.encode(signature)
    )
}

/// The `connection_request` bytes of a `Login` packet in the layout of clients from 1.21.90 on:
/// the auth JSON (`AuthenticationType`, `Certificate`, `Token`), then the client-data JWT.
pub fn frame_login(
    authentication_type: i64,
    chain: &[String],
    token: &str,
    client_jwt: &str,
) -> Vec<u8> {
    let certificate = json!({ "chain": chain }).to_string();
    let auth = json!({
        "AuthenticationType": authentication_type,
        "Certificate": certificate,
        "Token": token,
    })
    .to_string();
    let mut out = Vec::new();
    out.extend_from_slice(&(auth.len() as i32).to_le_bytes());
    out.extend_from_slice(auth.as_bytes());
    out.extend_from_slice(&(client_jwt.len() as i32).to_le_bytes());
    out.extend_from_slice(client_jwt.as_bytes());
    out
}
