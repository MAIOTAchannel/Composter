//! Client preferences survive the Play -> Configuration -> Play transition.
use super::*;

async fn reload_settings(c: &mut Client, server: &TestServer, info: Option<ClientInformation>) {
    assert!(server.core.console_command("reconfigure Wearer".into()));
    c.wait_for(|event| {
        matches!(event, Ev::Other(id) if *id == pb::START_CONFIGURATION).then_some(())
    })
    .await;
    c.send(&play_in::ConfigurationAcknowledged).await;
    let mut info = info;
    loop {
        let (id, body) = c.frame().await.expect("reconfiguration closed");
        if id == cfg::SELECT_KNOWN_PACKS {
            if let Some(settings) = info.take() {
                c.send(&configuration::serverbound::ClientInformationPacket(
                    settings,
                ))
                .await;
            }
            let packs = configuration::clientbound::SelectKnownPacks::from_body(&body).unwrap();
            c.send(&configuration::serverbound::SelectKnownPacks { packs: packs.packs })
                .await;
        }
        if id == cfg::FINISH_CONFIGURATION {
            break;
        }
    }
    assert!(info.is_none());
    c.send(&configuration::serverbound::FinishConfiguration)
        .await;
}

async fn rejoined(c: &mut Client, radius: i32, parts: u8) {
    let login = c
        .wait_for(|event| match event {
            Ev::Login(info) => Some((info.entity_id, info.view_distance)),
            _ => None,
        })
        .await;
    assert_eq!(login.1, radius);
    assert_eq!(c.skin_parts(login.0).await, parts);
}

#[tokio::test]
async fn reconfigure_without_new_settings_keeps_the_last_play_update() {
    let server = TestServer::start().await;
    let (mut c, entity) = Client::enter(server.addr, "Wearer").await;
    assert_eq!(c.skin_parts(entity).await, play::entity_data::ALL_SKIN_PARTS);
    c.send(&play_in::ClientInformationPacket(ClientInformation {
        view_distance: 2,
        model_customisation: 0x85,
        language: "ja_jp".into(),
        ..Default::default()
    }))
    .await;
    assert_eq!(c.skin_parts(entity).await, 5);
    reload_settings(&mut c, &server, None).await;
    rejoined(&mut c, 2, 5).await;
    server.stop().await;
}

#[tokio::test]
async fn reconfigure_can_disable_all_layers_and_restore_distance_ten() {
    let server = TestServer::start().await;
    let (mut c, _) = Client::enter(server.addr, "Wearer").await;
    reload_settings(
        &mut c,
        &server,
        Some(ClientInformation {
            view_distance: 10,
            model_customisation: 0,
            ..Default::default()
        }),
    )
    .await;
    rejoined(&mut c, i32::from(VIEW), 0).await;
    server.stop().await;
}

#[tokio::test]
async fn reconfigure_can_reset_an_earlier_low_radius_to_ten() {
    let server = TestServer::start().await;
    let mut c = into_configuration(server.addr, "Wearer").await;
    loop {
        let (id, body) = c.frame().await.unwrap();
        if id == cfg::SELECT_KNOWN_PACKS {
            let packs = configuration::clientbound::SelectKnownPacks::from_body(&body).unwrap();
            c.send(&configuration::serverbound::SelectKnownPacks { packs: packs.packs })
                .await;
        }
        if id == cfg::FINISH_CONFIGURATION {
            break;
        }
    }
    // No information packet: vanilla's ClientInformation.createDefault().
    c.send(&configuration::serverbound::FinishConfiguration)
        .await;
    rejoined(&mut c, 2, 0).await;
    reload_settings(
        &mut c,
        &server,
        Some(ClientInformation {
            view_distance: 10,
            model_customisation: 0x07,
            ..Default::default()
        }),
    )
    .await;
    rejoined(&mut c, i32::from(VIEW), 0x07).await;
    server.stop().await;
}

fn chat(text: &str) -> play_in::Chat {
    play_in::Chat {
        message: text.into(),
        timestamp: 0,
        salt: 0,
        signature: None,
        last_seen_offset: 0,
        last_seen_acknowledged: [0; 3],
        last_seen_checksum: 0,
    }
}

fn visibility(mode: i32) -> play_in::ClientInformationPacket {
    play_in::ClientInformationPacket(ClientInformation {
        view_distance: VIEW as i8,
        chat_visibility: mode,
        model_customisation: 0x7f,
        ..Default::default()
    })
}

async fn check_visibility(player_packets: bool) {
    let server = TestServer::start_core(
        GameMode::Survival,
        None,
        |c| c.java_chat_packets = player_packets,
        |_| {},
    )
    .await;
    let (mut c, _) = Client::enter(server.addr, "Reader").await;
    let (mut peer, _) = Client::enter(server.addr, "Witness").await;
    c.wait_for(|ev| {
        matches!(ev, Ev::PlayerInfo(list) if list.iter().any(|(_, n)| n == "Witness")).then_some(())
    })
    .await;

    // SYSTEM suppresses player chat but still accepts commands and system feedback.
    c.send(&visibility(1)).await;
    c.send(&chat("visible only to witness")).await;
    c.send(&play_in::ChatCommand {
        command: "list".into(),
    })
    .await;
    loop {
        match c.next_event().await.unwrap() {
            Ev::Chat(msg) if msg.contains("players online") => break,
            Ev::Chat(msg) => assert!(!msg.contains("visible only to witness")),
            Ev::Other(pb::PLAYER_CHAT) => panic!("unexpected player chat receipt"),
            _ => {}
        }
    }

    // HIDDEN refuses ordinary chat; commands are still valid. Use a second
    // command result as a barrier rather than a timeout for the negative case.
    c.send(&visibility(2)).await;
    c.send(&chat("not delivered")).await;
    c.wait_for(|ev| matches!(ev, Ev::Chat(text) if text.contains("Chat disabled")).then_some(()))
        .await;
    c.send(&play_in::ChatCommand {
        command: "list".into(),
    })
    .await;
    c.send(&play_in::ChatCommand {
        command: "me marker".into(),
    })
    .await;
    let mut found = false;
    loop {
        let (id, body) = peer.frame().await.expect("witness disconnected");
        match id {
            pb::SYSTEM_CHAT => {
                let text = play_out::SystemChat::from_body(&body)
                    .unwrap()
                    .content
                    .plain_text();
                assert!(!text.contains("not delivered"));
                if text.contains("visible only to witness") {
                    assert!(!player_packets);
                    found = true;
                }
                if text.contains("marker") {
                    break;
                }
            }
            pb::PLAYER_CHAT => {
                let msg = play_out::PlayerChat::from_body(&body).unwrap();
                assert_eq!(msg.content, "visible only to witness");
                assert!(player_packets);
                found = true;
            }
            pb::DISGUISED_CHAT => {
                assert_eq!(
                    play_out::DisguisedChat::from_body(&body)
                        .unwrap()
                        .message
                        .plain_text(),
                    "marker"
                );
                break;
            }
            _ => {}
        }
    }
    assert!(found);
    c.send(&visibility(0)).await;
    c.send(&chat("restored")).await;
    loop {
        let (id, body) = c.frame().await.expect("reader disconnected");
        match id {
            pb::SYSTEM_CHAT => {
                let text = play_out::SystemChat::from_body(&body)
                    .unwrap()
                    .content
                    .plain_text();
                assert!(!text.contains("players online") && !text.contains("marker"));
                if text.contains("restored") {
                    break;
                }
            }
            pb::PLAYER_CHAT => {
                assert_eq!(
                    play_out::PlayerChat::from_body(&body).unwrap().content,
                    "restored"
                );
                break;
            }
            pb::DISGUISED_CHAT => panic!("unexpected disguised chat"),
            _ => {}
        }
    }
    server.stop().await;
}

#[tokio::test]
async fn visibility_controls_legacy_chat_and_commands() {
    check_visibility(false).await;
}

#[tokio::test]
async fn visibility_controls_native_chat_without_changing_other_receivers() {
    check_visibility(true).await;
}
