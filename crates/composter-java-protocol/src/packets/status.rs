//! Status state (server list ping).

use serde_json::{Value, json};
use uuid::Uuid;

use crate::codec::*;

unit_packet!(
    /// `status_request` (serverbound)
    StatusRequest
);
packet!(
    StatusRequest,
    Status,
    Serverbound,
    status::serverbound::STATUS_REQUEST
);

/// Content of the status JSON. Build the packet with [`StatusResponse::from_status`].
#[derive(Debug, Clone, PartialEq)]
pub struct ServerStatus {
    pub version_name: String,
    pub protocol: i32,
    pub max_players: i32,
    pub online_players: i32,
    /// Players shown in the hover sample.
    pub sample: Vec<(String, Uuid)>,
    pub description: Component,
    /// `data:image/png;base64,...`
    pub favicon: Option<String>,
    /// `hide-online-players`: the response carries no `players` object.
    pub hide_players: bool,
    /// `enforce-secure-profile`: the client shows no "chat is not secure" warning.
    pub enforces_secure_chat: bool,
}

impl ServerStatus {
    pub fn to_json(&self) -> String {
        let sample: Vec<Value> = self
            .sample
            .iter()
            .map(|(name, id)| json!({ "name": name, "id": id.hyphenated().to_string() }))
            .collect();
        let mut v = json!({
            "version": { "name": self.version_name, "protocol": self.protocol },
            "players": { "max": self.max_players, "online": self.online_players, "sample": sample },
            "description": self.description.to_json(),
        });
        if let Some(obj) = v.as_object_mut() {
            obj.insert("enforcesSecureChat".into(), Value::Bool(self.enforces_secure_chat));
        }
        if self.hide_players
            && let Some(obj) = v.as_object_mut()
        {
            obj.remove("players");
        }
        if let (Some(fav), Some(obj)) = (&self.favicon, v.as_object_mut()) {
            obj.insert("favicon".into(), Value::String(fav.clone()));
        }
        v.to_string()
    }
}

/// `status_response` (clientbound): the status as a JSON string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusResponse {
    pub json: String,
}

impl StatusResponse {
    pub fn from_status(status: &ServerStatus) -> Self {
        StatusResponse {
            json: status.to_json(),
        }
    }
}

impl Encode for StatusResponse {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_string(&self.json, MAX_STRING)
    }
}
impl Decode for StatusResponse {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(StatusResponse {
            json: r.string(MAX_STRING)?,
        })
    }
}
packet!(
    StatusResponse,
    Status,
    Clientbound,
    status::clientbound::STATUS_RESPONSE
);

/// `ping_request` (serverbound): echo `time` back in a [`PongResponse`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PingRequest {
    pub time: i64,
}
impl Encode for PingRequest {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_i64(self.time);
        Ok(())
    }
}
impl Decode for PingRequest {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(PingRequest { time: r.i64()? })
    }
}
packet!(
    PingRequest,
    Status,
    Serverbound,
    status::serverbound::PING_REQUEST
);

/// `pong_response` (clientbound)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PongResponse {
    pub time: i64,
}
impl Encode for PongResponse {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_i64(self.time);
        Ok(())
    }
}
impl Decode for PongResponse {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        Ok(PongResponse { time: r.i64()? })
    }
}
packet!(
    PongResponse,
    Status,
    Clientbound,
    status::clientbound::PONG_RESPONSE
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packets::Packet;

    #[test]
    fn roundtrips() {
        assert_eq!(StatusRequest::from_body(&[]).unwrap(), StatusRequest);
        assert!(StatusRequest::from_body(&[1]).is_err());
        let p = PingRequest { time: -5 };
        assert_eq!(PingRequest::from_body(&p.to_body().unwrap()).unwrap(), p);
        let p = PongResponse {
            time: 1234567890123,
        };
        assert_eq!(PongResponse::from_body(&p.to_body().unwrap()).unwrap(), p);
        assert_eq!(
            (StatusResponse::ID, PongResponse::ID, PingRequest::ID),
            (0, 1, 1)
        );
    }

    #[test]
    fn status_json() {
        let s = ServerStatus {
            version_name: "26.3".into(),
            protocol: 777,
            max_players: 20,
            online_players: 1,
            sample: vec![("Steve".into(), Uuid::nil())],
            description: Component::text("A server"),
            favicon: Some("data:image/png;base64,AAAA".into()),
            hide_players: false,
            enforces_secure_chat: true,
        };
        let p = StatusResponse::from_status(&s);
        assert_eq!(StatusResponse::from_body(&p.to_body().unwrap()).unwrap(), p);
        let v: Value = serde_json::from_str(&p.json).unwrap();
        assert_eq!(v["version"]["protocol"], 777);
        assert_eq!(
            v["players"]["sample"][0]["id"],
            "00000000-0000-0000-0000-000000000000"
        );
        assert_eq!(v["description"], "A server");
        assert_eq!(v["favicon"], "data:image/png;base64,AAAA");
        assert_eq!(v["enforcesSecureChat"], true);
        let hidden = ServerStatus { hide_players: true, ..s };
        let v: Value = serde_json::from_str(&hidden.to_json()).unwrap();
        assert!(v.get("players").is_none());
    }
}
