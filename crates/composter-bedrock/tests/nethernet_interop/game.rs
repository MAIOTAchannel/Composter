//! Signed WebRTC client shared by the library and real process tests.
use super::support::{Client, PATH, http, signed_offer};
use composter_bedrock::test_client::OnlineLogin;
use std::{collections::VecDeque, net::SocketAddr};
use str0m::Event;
pub(super) const DOMAIN: &str = "auth.test.invalid";
use composter_bedrock_protocol::{
    ProtocolVersion,
    batch::BatchCodec,
    packets::{
        ClientCacheStatus, PackResponse, Packet, RequestChunkRadius, RequestNetworkSettings,
        ResourcePackClientResponse, SetLocalPlayerAsInitialised, Text, play_status,
    },
};
pub(super) struct Game {
    client: Client,
    version: ProtocolVersion,
    codec: BatchCodec,
    incoming: VecDeque<Vec<u8>>,
}
impl Game {
    pub(super) async fn connect(
        addr: SocketAddr,
        login: &OnlineLogin,
        version: ProtocolVersion,
    ) -> Self {
        let (client, pending, sdp) = Client::offer().await;
        let offer = signed_offer(&sdp, DOMAIN, &login.token, &login.key);
        Self::connect_with_offer(addr, client, pending, &offer, version).await
    }

    #[allow(dead_code)]
    pub(super) async fn connect_offline(addr: SocketAddr, version: ProtocolVersion) -> Self {
        let (client, pending, sdp) = Client::offer().await;
        Self::connect_with_offer(
            addr,
            client.allow_non_loopback_candidates(),
            pending,
            &sdp,
            version,
        )
        .await
    }

    #[allow(dead_code)]
    pub(super) async fn connect_with_offer(
        addr: SocketAddr,
        mut client: Client,
        pending: str0m::change::SdpPendingOffer,
        offer: &str,
        version: ProtocolVersion,
    ) -> Self {
        let (code, _, answer) = http(addr, PATH, Some(("application/sdp", offer))).await;
        assert_eq!(code, 200);
        assert!(answer.contains("a=end-of-candidates\r\n"));
        client.accept(pending, &answer);
        let (mut reliable, mut unreliable) = (false, false);
        while !reliable || !unreliable {
            if let Event::ChannelOpen(id, _) = client.event().await {
                reliable |= id == client.reliable;
                unreliable |= id == client.unreliable;
            }
        }
        let mut game = Self {
            client,
            version,
            codec: BatchCodec::new(),
            incoming: VecDeque::new(),
        };
        game.send(RequestNetworkSettings {
            client_protocol: version.number() as i32,
        });
        let Packet::NetworkSettings(settings) = game.recv().await else {
            panic!("expected NetworkSettings")
        };
        game.codec.enable_compression(
            settings.compression().unwrap(),
            settings.compression_threshold,
        );
        game
    }

    pub(super) fn send(&mut self, packet: impl Into<Packet>) {
        let encoded = packet.into().encode(self.version).unwrap();
        let frame = self.codec.encode(&[encoded]).unwrap();
        assert_eq!(frame[0], 0xfe);
        let mut chunks = frame[1..].chunks(4095);
        while let Some(data) = chunks.next() {
            let mut message = vec![u8::try_from(chunks.len()).unwrap()];
            message.extend_from_slice(data);
            self.client.write(self.client.reliable, &message);
        }
    }

    pub(super) async fn recv(&mut self) -> Packet {
        let mut frame = vec![0xfe];
        let mut next = None;
        loop {
            if let Some(bytes) = self.incoming.pop_front() {
                let (_, packet) = Packet::decode(&bytes, self.version).unwrap();
                return packet;
            }
            match self.client.event().await {
                Event::ChannelData(msg) => {
                    assert!(msg.binary);
                    assert_eq!(msg.id, self.client.reliable);
                    let (&remaining, chunk) = msg.data.split_first().unwrap();
                    if let Some(expected) = next {
                        assert_eq!(remaining, expected)
                    }
                    frame.extend_from_slice(chunk);
                    if remaining == 0 {
                        self.incoming.extend(self.codec.decode(&frame).unwrap());
                        assert!(!self.incoming.is_empty());
                    } else {
                        next = Some(remaining - 1);
                    }
                }
                Event::ChannelClose(_) => panic!("peer closed before expected response"),
                _ => {}
            }
        }
    }

    pub(super) async fn join(&mut self) {
        assert!(
            matches!(self.recv().await,Packet::PlayStatus(s) if s.status==play_status::LOGIN_SUCCESS)
        );
        assert!(matches!(self.recv().await, Packet::ResourcePacksInfo(_)));
        self.send(ClientCacheStatus { enabled: false });
        self.send(ResourcePackClientResponse {
            response: PackResponse::AllPacksDownloaded,
            packs_to_download: vec![],
        });
        assert!(matches!(self.recv().await, Packet::ResourcePackStack(_)));
        self.send(ResourcePackClientResponse {
            response: PackResponse::Completed,
            packs_to_download: vec![],
        });
        let runtime = loop {
            match self.recv().await {
                Packet::StartGame(start) => break start.entity_runtime_id,
                Packet::Disconnect(_) => panic!("closed before StartGame"),
                _ => {}
            }
        };
        while !matches!(self.recv().await, Packet::ItemRegistry(_)) {}
        self.send(RequestChunkRadius {
            radius: 3,
            max_radius: 32,
        });
        let (mut spawn, mut chunk) = (false, false);
        while !spawn || !chunk {
            match self.recv().await {
                Packet::PlayStatus(s) if s.status == play_status::PLAYER_SPAWN => spawn = true,
                Packet::LevelChunk(_) => chunk = true,
                Packet::Disconnect(_) => panic!("closed before player spawn"),
                _ => {}
            }
        }
        self.send(SetLocalPlayerAsInitialised {
            entity_runtime_id: runtime,
        });
        self.send(Text::chat(".Ann", "nethernet-ok"));
        loop {
            match self.recv().await {
                Packet::Text(text) if text.message == "<.Ann> nethernet-ok" => break,
                Packet::Disconnect(_) => panic!("closed before chat echo"),
                _ => {}
            }
        }
    }
}
