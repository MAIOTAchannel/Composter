//! Handshake state (serverbound only).

use crate::codec::*;

/// What the client wants after the handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Status,
    Login,
    /// Login after a server transfer.
    Transfer,
}

impl Intent {
    pub fn id(self) -> i32 {
        match self {
            Intent::Status => 1,
            Intent::Login => 2,
            Intent::Transfer => 3,
        }
    }
}

/// `minecraft:intention`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intention {
    pub protocol_version: i32,
    pub server_address: String,
    pub server_port: u16,
    pub intent: Intent,
}

impl Encode for Intention {
    fn encode(&self, out: &mut Vec<u8>) -> EncodeResult {
        out.put_varint(self.protocol_version);
        out.put_string(&self.server_address, 255)?;
        out.put_u16(self.server_port);
        out.put_varint(self.intent.id());
        Ok(())
    }
}

impl Decode for Intention {
    fn decode(r: &mut Reader<'_>) -> DecodeResult<Self> {
        let protocol_version = r.varint()?;
        let server_address = r.string(255)?;
        let server_port = r.u16()?;
        let intent = match r.varint()? {
            1 => Intent::Status,
            2 => Intent::Login,
            3 => Intent::Transfer,
            _ => return Err(DecodeError::Invalid("connection intent")),
        };
        Ok(Intention {
            protocol_version,
            server_address,
            server_port,
            intent,
        })
    }
}
packet!(
    Intention,
    Handshake,
    Serverbound,
    handshake::serverbound::INTENTION
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packets::Packet;

    #[test]
    fn roundtrip() {
        let p = Intention {
            protocol_version: 777,
            server_address: "localhost".into(),
            server_port: 25565,
            intent: Intent::Login,
        };
        let body = p.to_body().unwrap();
        assert_eq!(Intention::from_body(&body).unwrap(), p);
        assert_eq!(Intention::ID, 0);
        assert!(Intention::from_body(&body[..body.len() - 1]).is_err());
    }

    #[test]
    fn bad_intent() {
        let mut body = Vec::new();
        body.put_varint(777);
        body.put_string("h", 255).unwrap();
        body.put_u16(1);
        body.put_varint(9);
        assert!(Intention::from_body(&body).is_err());
    }
}
