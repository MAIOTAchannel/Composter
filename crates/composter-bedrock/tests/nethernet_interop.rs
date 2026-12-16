//! Real Bedrock frontend over the signed loopback transport, using only the
//! in-memory flat test core and ephemeral fixture keys.
#[path = "../../composter-nethernet/tests/support/mod.rs"]
mod support;
use composter_bedrock::{
    BedrockConfig, BedrockFrontend,
    nethernet::{Operator, Options, StandardOptions},
    test_client::{BedrockClient, ClientConfig, Defect, TestAuthority},
};
use composter_bedrock_protocol::{
    ProtocolVersion,
    packets::{Packet, disconnect_reason},
};
#[path = "nethernet_interop/game.rs"]
mod game;
use game::{DOMAIN, Game};
use composter_core::{CoreConfig, Server};
use composter_world::FlatGenerator;
use p384::{SecretKey, elliptic_curve::Generate, pkcs8::EncodePrivateKey};
use std::{sync::Arc, time::Duration};
use support::OPERATOR;
use tokio::time::timeout;

const XUID: u64 = 7331;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    Play,
    ChangedKey,
    WrongClientSignature,
}

async fn scenario(version: ProtocolVersion, case: Case) {
    let authority = TestAuthority::new();
    let defect = if case == Case::WrongClientSignature {
        Defect::ClientDataOtherKey
    } else {
        Defect::None
    };
    let bound = authority.login(XUID, "Ann", defect);
    // Both logins carry genuine signatures from the same local fixture CA.
    // The second has the same player claims but a different session key.
    let supplied = if case == Case::ChangedKey {
        authority.login(XUID, "Ann", Defect::None)
    } else {
        bound.clone()
    };
    let operator_key = SecretKey::generate().to_pkcs8_der().unwrap();
    let options = Options {
        operator: Operator::from_pkcs8_der(OPERATOR.into(), operator_key.as_bytes()).unwrap(),
        level: "Test".into(),
        idp_domain: DOMAIN.into(),
        authorize: Arc::new(|player| player.xuid == XUID),
    };
    let config = BedrockConfig {
        online_mode: true,
        bind: "127.0.0.1:0".parse().unwrap(),
        ..Default::default()
    };
    let core = Server::spawn(
        CoreConfig {
            max_players: 3,
            max_view_distance: 3,
            ..Default::default()
        },
        Arc::new(FlatGenerator),
    );
    let frontend =
        BedrockFrontend::bind_nethernet_loopback(config, core.clone(), authority.trust(), options)
            .await
            .unwrap();
    let addr = frontend.local_addr();
    let run = async {
        let mut game = Game::connect(addr, &bound, version).await;
        let config = ClientConfig::online(version.number(), "Ann", supplied);
        game.send(BedrockClient::login_packet(&config, addr));
        if case != Case::Play {
            let Packet::Disconnect(reason) = game.recv().await else {
                panic!("expected identity refusal")
            };
            assert_eq!(reason.reason, disconnect_reason::NOT_AUTHENTICATED);
            if case == Case::ChangedKey {
                assert_eq!(reason.message, "Login identity changed");
            } else {
                assert!(reason.message.contains("signed in"));
            }
            assert_eq!(core.player_count(), 0);
        } else {
            game.join().await;
            assert_eq!(core.player_count(), 1);
        }
    };
    let result = timeout(Duration::from_secs(20), run).await;
    frontend.shutdown().await;
    core.shutdown();
    tokio::task::spawn_blocking(move || core.wait())
        .await
        .unwrap();
    result.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authenticated_spawn_and_chat() {
    for version in ProtocolVersion::all() {
        scenario(version, Case::Play).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reject_login_with_different_session_key() {
    scenario(ProtocolVersion::newest(), Case::ChangedKey).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reject_invalid_client_data_even_after_valid_dtls() {
    scenario(ProtocolVersion::newest(), Case::WrongClientSignature).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standard_nethernet_online_and_offline_spawn_and_chat() {
    for online_mode in [true, false] {
        let operator_key = SecretKey::generate().to_pkcs8_der().unwrap();
        let options = StandardOptions {
            operator: Operator::from_pkcs8_der(OPERATOR.into(), operator_key.as_bytes()).unwrap(),
            level: "StandardTest".into(),
            public_ip: None,
        };
        let config = BedrockConfig {
            online_mode,
            bind: "127.0.0.1:0".parse().unwrap(),
            ..Default::default()
        };
        let core = Server::spawn(
            CoreConfig {
                max_players: 3,
                max_view_distance: 3,
                ..Default::default()
            },
            Arc::new(FlatGenerator),
        );
        let authority = TestAuthority::new();
        let trust = online_mode.then(|| authority.trust());
        let frontend =
            BedrockFrontend::bind_nethernet_with_trust(config, core.clone(), trust, options)
                .await
                .unwrap();
        let addr = frontend.local_addr();
        let version = ProtocolVersion::newest();
        let run = async {
            if online_mode {
                let bound = authority.login(XUID, "Ann", Defect::None);
                let (client, pending, sdp) = support::Client::offer().await;
                let fp_line = sdp
                    .lines()
                    .find(|l| l.starts_with("a=fingerprint:"))
                    .unwrap()
                    .to_owned();
                let mut media_sdp = sdp.replace(&format!("{fp_line}\r\n"), "");
                media_sdp.push_str(&format!("{fp_line}\r\n"));
                let offer = support::signed_offer(
                    &media_sdp,
                    "auth.franchise.example.test",
                    &bound.token,
                    &bound.key,
                );
                let mut game = Game::connect_with_offer(
                    addr,
                    client.allow_non_loopback_candidates(),
                    pending,
                    &offer,
                    version,
                )
                .await;
                let cfg = ClientConfig::online(version.number(), "Ann", bound);
                game.send(BedrockClient::login_packet(&cfg, addr));
                game.join().await;
            } else {
                let mut game = Game::connect_offline(addr, version).await;
                let cfg = ClientConfig::new(version.number(), "Ann");
                game.send(BedrockClient::login_packet(&cfg, addr));
                game.join().await;
            }
            assert_eq!(core.player_count(), 1);
        };
        let result = timeout(Duration::from_secs(20), run).await;
        frontend.shutdown().await;
        core.shutdown();
        tokio::task::spawn_blocking(move || core.wait())
            .await
            .unwrap();
        result.unwrap();
    }
}
