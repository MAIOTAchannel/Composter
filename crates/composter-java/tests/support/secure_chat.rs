//! Local, encrypted login using the in-process session fixture and official 26.3 packet bodies.
//! Tests do not contact an authentication or key service.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

fn packet<P: Packet>(field: &str) -> P {
    let vectors: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/chat_signatures.json")).expect("supply the local reference fixture")).unwrap();
    P::from_body(&STANDARD.decode(vectors[field].as_str().unwrap()).unwrap()).unwrap()
}

async fn local_server(pinned: bool) -> (TestServer, FakeSession) {
    let reply = serde_json::json!({"id":"dc1beebcc42a4b9081ea38a663b8490c","name":"ChatTester"});
    let session = FakeSession::start(SessionReply::Profile(reply.to_string())).await;
    let server = TestServer::start_with(|config| {
        config.online_mode = true;
        config.session_server = session.url();
        config.enforce_secure_profile = true;
        if pinned {
            config.player_certificate_keys_file = Some(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/support/chat_signatures.json"),
            );
        }
    })
    .await;
    (server, session)
}

async fn heard(c: &mut Client, text: &str) {
    c.wait_for(|event| match event {
        Ev::Chat(message) if message.contains(text) => Some(()),
        Ev::Chat(message)
            if message.contains("ChatTester>")
                || message.starts_with("* ChatTester")
                || message.contains("signature") =>
        {
            panic!("unexpected chat: {message}")
        }
        Ev::Disconnect(reason) => panic!("disconnected: {reason}"),
        _ => None,
    })
    .await;
}

#[tokio::test]
#[ignore = "requires a separately supplied local reference fixture"]
async fn authenticated_chat_and_command_share_one_chain() {
    let (server, _session) = local_server(true).await;
    let (mut c, _) = Client::join_online(server.addr, "ChatTester", SECRET).await;
    let events = c.read_chunks(CHUNKS).await;
    assert!(events.iter().any(|ev| matches!(ev, Ev::Commands(tree) if tree.nodes.iter().any(|node|
        matches!(node, play_out::CommandNode::Argument { name, parser: play_out::ArgumentParser::Message,.. } if name == "action")))));
    let cert = packet::<play_in::ChatSessionUpdate>("session0");
    let first = packet::<play_in::Chat>("chat0_0");
    let command = packet::<play_in::ChatCommandSigned>("action");
    let last = packet::<play_in::Chat>("chat0_2");

    c.send(&first).await;
    heard(&mut c, "missing profile public key").await;
    c.send(&cert).await;
    c.send(&first).await;
    heard(&mut c, "<ChatTester> テスト🌐").await;
    c.send(&play_in::ChatCommand {
        command: command.command.clone(),
    })
    .await;
    heard(&mut c, "Invalid command signature").await;
    c.send(&cert).await;
    c.send(&command).await;
    heard(&mut c, "* ChatTester hello  everyone").await;
    c.send(&last).await;
    heard(&mut c, "<ChatTester> last").await;
    c.send(&last).await;
    heard(&mut c, "Invalid chat message signature").await;
    c.send(&cert).await;
    c.send(&first).await;
    heard(&mut c, "broken message chain").await;
    c.send(&packet::<play_in::ChatSessionUpdate>("session1"))
        .await;
    c.send(&packet::<play_in::Chat>("chat1_0")).await;
    heard(&mut c, "<ChatTester> テスト🌐").await;
    c.send(&cert).await;
    c.wait_for(|event| {
        matches!(event, Ev::Disconnect(reason) if reason.contains("Expired")).then_some(())
    })
    .await;
    server.stop().await;
}

#[tokio::test]
#[ignore = "requires a separately supplied local reference fixture"]
async fn legacy_presence_only_mode_is_not_confused_with_verification() {
    let (server, _session) = local_server(false).await;
    let (mut c, _) = Client::join_online(server.addr, "ChatTester", SECRET).await;
    c.read_chunks(CHUNKS).await;
    // Without explicit pins legacy mode can neither authenticate nor relay the signature.
    let mut chat = packet::<play_in::Chat>("chat0_0");
    c.send(&chat).await;
    heard(&mut c, "<ChatTester> テスト🌐").await;
    chat.signature = None;
    c.send(&chat).await;
    c.wait_for(|event| {
        matches!(event, Ev::Disconnect(reason) if reason.contains("missing or invalid signature"))
            .then_some(())
    })
    .await;
    server.stop().await;
}

#[tokio::test]
async fn missing_explicit_keys_fail_before_login_or_bind() {
    let core = Server::spawn(CoreConfig::default(), Arc::new(FlatGenerator));
    let temp = tempfile::tempdir().unwrap();
    let result = JavaFrontend::start(
        JavaConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            online_mode: true,
            enforce_secure_profile: true,
            player_certificate_keys_file: Some(temp.path().join("missing.json")),
            ..JavaConfig::default()
        },
        core.clone(),
    )
    .await;
    assert!(
        matches!(result, Err(StartError::InvalidConfig(msg)) if msg.contains("player_certificate_keys_file"))
    );
    core.shutdown();
    tokio::task::spawn_blocking(move || core.wait())
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires a separately supplied local reference fixture"]
async fn rejected_body_does_not_dispatch_and_reused_chain_stays_broken() {
    let (server, _session) = local_server(true).await;
    let (mut c, _) = Client::join_online(server.addr, "ChatTester", SECRET).await;
    c.read_chunks(CHUNKS).await;
    let cert = packet::<play_in::ChatSessionUpdate>("session0");
    let chat = packet::<play_in::Chat>("chat0_0");
    c.send(&cert).await;
    let mut changed = chat.clone();
    changed.message += " changed";
    c.send(&changed).await;
    heard(&mut c, "Invalid chat message signature").await;
    c.send(&chat).await;
    heard(&mut c, "broken message chain").await;
    c.send(&packet::<play_in::ChatSessionUpdate>("session1"))
        .await;
    let mut invalid = packet::<play_in::Chat>("chat1_0");
    invalid.last_seen_offset = 1;
    c.send(&invalid).await;
    c.wait_for(|event| {
        matches!(event, Ev::Disconnect(reason) if reason.contains("validation failure"))
            .then_some(())
    })
    .await;
    server.stop().await;
}

/// ServerGamePacketListenerImpl.handleChat validates acknowledgements before
/// checking visibility. A hidden message is never decoded as a signed link.
#[tokio::test]
#[ignore = "requires a separately supplied local reference fixture"]
async fn hidden_messages_do_not_advance_the_chain_but_must_acknowledge_real_history() {
    let (server, _session) = local_server(true).await;
    let (mut c, _) = Client::join_online(server.addr, "ChatTester", SECRET).await;
    c.read_chunks(CHUNKS).await;
    let visibility = |mode| play_in::ClientInformationPacket(ClientInformation {
        view_distance: VIEW as i8,
        chat_visibility: mode,
        model_customisation: 0x7f,
        ..Default::default()
    });
    c.send(&packet::<play_in::ChatSessionUpdate>("session0")).await;
    let first = packet::<play_in::Chat>("chat0_0");
    c.send(&visibility(2)).await;
    c.send(&first).await;
    heard(&mut c, "Chat disabled in client options").await;
    c.send(&visibility(0)).await;
    c.send(&first).await;
    heard(&mut c, "<ChatTester> テスト🌐").await;
    c.send(&visibility(2)).await;
    let mut invalid = first;
    invalid.last_seen_offset = 17;
    c.send(&invalid).await;
    c.wait_for(|event| match event {
        Ev::Disconnect(message) => {
            assert!(message.contains("validation failure"));
            Some(())
        }
        Ev::Chat(message) => panic!("Unexpected hidden chat: {message}"),
        _ => None,
    }).await;
    server.stop().await;
}
