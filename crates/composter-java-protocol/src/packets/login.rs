//! Login state.

use uuid::Uuid;

use crate::codec::*;

cookie_request!();
packet!(
    CookieRequest,
    Login,
    Clientbound,
    login::clientbound::COOKIE_REQUEST
);

cookie_response!();
packet!(
    CookieResponse,
    Login,
    Serverbound,
    login::serverbound::COOKIE_RESPONSE
);

/// `hello` (serverbound): the player's name and the UUID the client claims.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginHello {
    pub name: String,
    pub profile_id: Uuid,
}
impl Encode for LoginHello {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_string(&self.name, 16)?;
        out.put_uuid(&self.profile_id);
        Ok(())
    }
}
impl Decode for LoginHello {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(LoginHello {
            name: r.string(16)?,
            profile_id: r.uuid()?,
        })
    }
}
packet!(LoginHello, Login, Serverbound, login::serverbound::HELLO);

/// `login_finished` (clientbound): authenticated profile plus a session id.
/// After the client acknowledges, both sides switch to the configuration state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginFinished {
    pub profile_id: Uuid,
    pub name: String,
    pub properties: Vec<GameProfileProperty>,
    /// Layout verified in `ClientboundLoginFinishedPacket`: a second UUID follows the profile.
    pub session_id: Uuid,
}
impl Encode for LoginFinished {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_uuid(&self.profile_id);
        out.put_string(&self.name, 16)?;
        encode_properties(&self.properties, out)?;
        out.put_uuid(&self.session_id);
        Ok(())
    }
}
impl Decode for LoginFinished {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(LoginFinished {
            profile_id: r.uuid()?,
            name: r.string(16)?,
            properties: decode_properties(r)?,
            session_id: r.uuid()?,
        })
    }
}
packet!(
    LoginFinished,
    Login,
    Clientbound,
    login::clientbound::LOGIN_FINISHED
);

unit_packet!(
    /// `login_acknowledged` (serverbound): the client has processed `login_finished`.
    LoginAcknowledged
);
packet!(
    LoginAcknowledged,
    Login,
    Serverbound,
    login::serverbound::LOGIN_ACKNOWLEDGED
);

/// `login_disconnect` (clientbound): reason as a **JSON string** (not NBT).
#[derive(Debug, Clone, PartialEq)]
pub struct LoginDisconnect {
    pub reason: Component,
}
impl Encode for LoginDisconnect {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_string(&self.reason.to_json_string(), 262144)
    }
}
impl Decode for LoginDisconnect {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        let s = r.string(262144)?;
        let v: serde_json::Value =
            serde_json::from_str(&s).map_err(|_| DecodeError::Invalid("component JSON"))?;
        Ok(LoginDisconnect {
            reason: Component::from_json(&v),
        })
    }
}
packet!(
    LoginDisconnect,
    Login,
    Clientbound,
    login::clientbound::LOGIN_DISCONNECT
);

/// `login_compression` (clientbound): enable compression with this threshold.
/// The packet itself is sent uncompressed; all later packets use the compressed framing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetCompression {
    pub threshold: i32,
}
impl Encode for SetCompression {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_varint(self.threshold);
        Ok(())
    }
}
impl Decode for SetCompression {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(SetCompression {
            threshold: r.varint()?,
        })
    }
}
packet!(
    SetCompression,
    Login,
    Clientbound,
    login::clientbound::LOGIN_COMPRESSION
);

/// Longest server id the client accepts in the encryption request (`readUtf(20)`).
pub const MAX_SERVER_ID_LEN: usize = 20;
/// Bound for the public key in the encryption request (a 1024-bit key is 162 bytes; 4096-bit 550).
pub const MAX_PUBLIC_KEY_LEN: usize = 1024;
/// Bound for the RSA ciphertexts of the encryption response. They are exactly as long as the RSA
/// modulus (128 bytes for the 1024-bit key this server uses); vanilla does not bound them.
pub const MAX_ENCRYPTED_BLOB_LEN: usize = 512;
/// Bound for the verify token of the encryption request (vanilla sends 4 bytes).
pub const MAX_VERIFY_TOKEN_LEN: usize = 64;

/// `hello` (clientbound), the encryption request: server id, the server's public key
/// (X.509 `SubjectPublicKeyInfo` DER), a verify token and whether the client should
/// authenticate with the session server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptionRequest {
    pub server_id: String,
    pub public_key: Vec<u8>,
    pub verify_token: Vec<u8>,
    pub should_authenticate: bool,
}
impl Encode for EncryptionRequest {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_string(&self.server_id, MAX_SERVER_ID_LEN)?;
        out.put_byte_array(&self.public_key, MAX_PUBLIC_KEY_LEN)?;
        out.put_byte_array(&self.verify_token, MAX_VERIFY_TOKEN_LEN)?;
        out.put_bool(self.should_authenticate);
        Ok(())
    }
}
impl Decode for EncryptionRequest {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(EncryptionRequest {
            server_id: r.string(MAX_SERVER_ID_LEN)?,
            public_key: r.byte_array(MAX_PUBLIC_KEY_LEN)?,
            verify_token: r.byte_array(MAX_VERIFY_TOKEN_LEN)?,
            should_authenticate: r.bool()?,
        })
    }
}
packet!(
    EncryptionRequest,
    Login,
    Clientbound,
    login::clientbound::HELLO
);

/// `key` (serverbound), the encryption response: the shared secret and the verify token, both
/// RSA (PKCS#1 v1.5) encrypted with the server's public key.
#[derive(Clone, PartialEq, Eq)]
pub struct EncryptionResponse {
    pub encrypted_secret: Vec<u8>,
    pub encrypted_verify_token: Vec<u8>,
}
// No `Debug` output of the blobs: keep key material out of logs.
impl std::fmt::Debug for EncryptionResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EncryptionResponse { .. }")
    }
}
impl Encode for EncryptionResponse {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_byte_array(&self.encrypted_secret, MAX_ENCRYPTED_BLOB_LEN)?;
        out.put_byte_array(&self.encrypted_verify_token, MAX_ENCRYPTED_BLOB_LEN)
    }
}
impl Decode for EncryptionResponse {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(EncryptionResponse {
            encrypted_secret: r.byte_array(MAX_ENCRYPTED_BLOB_LEN)?,
            encrypted_verify_token: r.byte_array(MAX_ENCRYPTED_BLOB_LEN)?,
        })
    }
}
packet!(
    EncryptionResponse,
    Login,
    Serverbound,
    login::serverbound::KEY
);

/// Maximum payload size for login custom-query packets (vanilla `MAX_PAYLOAD_SIZE = 1048576`).
pub const MAX_CUSTOM_QUERY_DATA: usize = 1_048_576;

/// `custom_query` (clientbound): server-initiated login plugin request (used e.g. by Velocity
/// modern forwarding).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCustomQuery {
    pub transaction_id: i32,
    pub channel: Identifier,
    pub data: Vec<u8>,
}
impl Encode for LoginCustomQuery {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        if self.data.len() > MAX_CUSTOM_QUERY_DATA {
            return Err(EncodeError::LengthTooLarge {
                len: self.data.len(),
                max: MAX_CUSTOM_QUERY_DATA,
            });
        }
        out.put_varint(self.transaction_id);
        self.channel.encode(out)?;
        out.extend_from_slice(&self.data);
        Ok(())
    }
}
impl Decode for LoginCustomQuery {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        let transaction_id = r.varint()?;
        let channel = Identifier::decode(r)?;
        if r.remaining() > MAX_CUSTOM_QUERY_DATA {
            return Err(DecodeError::LengthTooLarge {
                len: r.remaining(),
                max: MAX_CUSTOM_QUERY_DATA,
            });
        }
        Ok(LoginCustomQuery {
            transaction_id,
            channel,
            data: r.take_rest().to_vec(),
        })
    }
}
packet!(
    LoginCustomQuery,
    Login,
    Clientbound,
    login::clientbound::CUSTOM_QUERY
);

/// `custom_query_answer` (serverbound): client/proxy reply to [`LoginCustomQuery`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCustomQueryAnswer {
    pub transaction_id: i32,
    pub data: Option<Vec<u8>>,
}
impl Encode for LoginCustomQueryAnswer {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_varint(self.transaction_id);
        match &self.data {
            Some(data) => {
                if data.len() > MAX_CUSTOM_QUERY_DATA {
                    return Err(EncodeError::LengthTooLarge {
                        len: data.len(),
                        max: MAX_CUSTOM_QUERY_DATA,
                    });
                }
                out.put_bool(true);
                out.extend_from_slice(data);
            }
            None => {
                out.put_bool(false);
            }
        }
        Ok(())
    }
}
impl Decode for LoginCustomQueryAnswer {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        let transaction_id = r.varint()?;
        let data = if r.bool()? {
            if r.remaining() > MAX_CUSTOM_QUERY_DATA {
                return Err(DecodeError::LengthTooLarge {
                    len: r.remaining(),
                    max: MAX_CUSTOM_QUERY_DATA,
                });
            }
            Some(r.take_rest().to_vec())
        } else {
            None
        };
        Ok(LoginCustomQueryAnswer {
            transaction_id,
            data,
        })
    }
}
packet!(
    LoginCustomQueryAnswer,
    Login,
    Serverbound,
    login::serverbound::CUSTOM_QUERY_ANSWER
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packets::Packet;

    #[test]
    fn roundtrips() {
        let p = LoginHello {
            name: "Steve".into(),
            profile_id: Uuid::from_u128(42),
        };
        assert_eq!(LoginHello::from_body(&p.to_body().unwrap()).unwrap(), p);
        assert!(
            LoginHello {
                name: "x".repeat(17),
                profile_id: Uuid::nil()
            }
            .to_body()
            .is_err()
        );

        let p = LoginFinished {
            profile_id: Uuid::from_u128(1),
            name: "Alex".into(),
            properties: vec![
                GameProfileProperty {
                    name: "textures".into(),
                    value: "v".into(),
                    signature: Some("s".into()),
                },
                GameProfileProperty {
                    name: "a".into(),
                    value: "b".into(),
                    signature: None,
                },
            ],
            session_id: Uuid::from_u128(2),
        };
        assert_eq!(LoginFinished::from_body(&p.to_body().unwrap()).unwrap(), p);

        assert_eq!(
            LoginAcknowledged::from_body(&[]).unwrap(),
            LoginAcknowledged
        );

        let p = LoginDisconnect {
            reason: Component::colored("Bye", "red"),
        };
        assert_eq!(
            LoginDisconnect::from_body(&p.to_body().unwrap()).unwrap(),
            p
        );

        let p = SetCompression { threshold: 256 };
        assert_eq!(SetCompression::from_body(&p.to_body().unwrap()).unwrap(), p);
        assert_eq!(
            (
                LoginHello::ID,
                LoginFinished::ID,
                LoginAcknowledged::ID,
                LoginDisconnect::ID,
                SetCompression::ID
            ),
            (0, 2, 3, 0, 3)
        );
    }

    #[test]
    fn encryption_packets_roundtrip_and_ids() {
        let p = EncryptionRequest {
            server_id: String::new(),
            public_key: vec![1; 162],
            verify_token: vec![9, 8, 7, 6],
            should_authenticate: true,
        };
        let body = p.to_body().unwrap();
        // Empty server id, then the 162-byte key behind its VarInt length (0xa2 0x01).
        assert_eq!(&body[..4], [0, 0xa2, 0x01, 1]);
        assert_eq!(EncryptionRequest::from_body(&body).unwrap(), p);
        let r = EncryptionResponse {
            encrypted_secret: vec![5; 128],
            encrypted_verify_token: vec![6; 128],
        };
        assert_eq!(
            EncryptionResponse::from_body(&r.to_body().unwrap()).unwrap(),
            r
        );
        assert_eq!((EncryptionRequest::ID, EncryptionResponse::ID), (1, 1));
        // Oversized blobs are refused before anything is allocated for them.
        let big = EncryptionResponse {
            encrypted_secret: vec![0; MAX_ENCRYPTED_BLOB_LEN + 1],
            encrypted_verify_token: Vec::new(),
        };
        assert!(big.to_body().is_err());
        let mut raw = Vec::new();
        raw.put_varint(100_000);
        assert!(EncryptionResponse::from_body(&raw).is_err());
        assert!(!format!("{r:?}").contains('5'));
    }

    #[test]
    fn too_many_properties_rejected() {
        let props = (0..17)
            .map(|i| GameProfileProperty {
                name: format!("p{i}"),
                value: String::new(),
                signature: None,
            })
            .collect();
        let p = LoginFinished {
            profile_id: Uuid::nil(),
            name: "a".into(),
            properties: props,
            session_id: Uuid::nil(),
        };
        assert!(p.to_body().is_err());
    }

    #[test]
    fn custom_query_roundtrips_and_limits() {
        assert_eq!((LoginCustomQuery::ID, LoginCustomQueryAnswer::ID), (4, 2));

        // Non-empty query payload.
        let q = LoginCustomQuery {
            transaction_id: 12345,
            channel: Identifier::parse("velocity:player_info").unwrap(),
            data: vec![4],
        };
        assert_eq!(
            LoginCustomQuery::from_body(&q.to_body().unwrap()).unwrap(),
            q
        );

        // Empty query payload.
        let q_empty = LoginCustomQuery {
            transaction_id: -7,
            channel: Identifier::parse("velocity:player_info").unwrap(),
            data: Vec::new(),
        };
        assert_eq!(
            LoginCustomQuery::from_body(&q_empty.to_body().unwrap()).unwrap(),
            q_empty
        );

        // Non-empty answer payload.
        let a = LoginCustomQueryAnswer {
            transaction_id: 12345,
            data: Some(vec![0xde, 0xad, 0xbe, 0xef]),
        };
        assert_eq!(
            LoginCustomQueryAnswer::from_body(&a.to_body().unwrap()).unwrap(),
            a
        );

        // Empty Some([]) answer payload.
        let a_empty = LoginCustomQueryAnswer {
            transaction_id: 99,
            data: Some(Vec::new()),
        };
        assert_eq!(
            LoginCustomQueryAnswer::from_body(&a_empty.to_body().unwrap()).unwrap(),
            a_empty
        );

        // None answer (client does not understand channel).
        let a_none = LoginCustomQueryAnswer {
            transaction_id: 12345,
            data: None,
        };
        assert_eq!(
            LoginCustomQueryAnswer::from_body(&a_none.to_body().unwrap()).unwrap(),
            a_none
        );

        // None answer with trailing bytes must be rejected.
        let mut bad_none = Vec::new();
        bad_none.put_varint(12345);
        bad_none.put_bool(false);
        bad_none.push(0x01);
        assert_eq!(
            LoginCustomQueryAnswer::from_body(&bad_none),
            Err(DecodeError::TrailingBytes(1))
        );

        // Oversized query rejected on encode and decode.
        let oversized_q = LoginCustomQuery {
            transaction_id: 1,
            channel: Identifier::parse("velocity:player_info").unwrap(),
            data: vec![0; MAX_CUSTOM_QUERY_DATA + 1],
        };
        assert!(oversized_q.to_body().is_err());
        let mut raw_q = Vec::new();
        raw_q.put_varint(1);
        Identifier::parse("velocity:player_info")
            .unwrap()
            .encode(&mut raw_q)
            .unwrap();
        raw_q.resize(raw_q.len() + MAX_CUSTOM_QUERY_DATA + 1, 0);
        assert!(matches!(
            LoginCustomQuery::from_body(&raw_q),
            Err(DecodeError::LengthTooLarge { .. })
        ));

        // Oversized answer rejected on encode and decode.
        let oversized_a = LoginCustomQueryAnswer {
            transaction_id: 1,
            data: Some(vec![0; MAX_CUSTOM_QUERY_DATA + 1]),
        };
        assert!(oversized_a.to_body().is_err());
        let mut raw_a = Vec::new();
        raw_a.put_varint(1);
        raw_a.put_bool(true);
        raw_a.resize(raw_a.len() + MAX_CUSTOM_QUERY_DATA + 1, 0);
        assert!(matches!(
            LoginCustomQueryAnswer::from_body(&raw_a),
            Err(DecodeError::LengthTooLarge { .. })
        ));
    }
}
