//! Two distinct verified profiles on encrypted TCP links plus a late recipient.
//! The wire vectors come from the official Java encoder, not a Rust reimplementation.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use play_out::{PackedSignature, PlayerChat, PlayerInfoUpdate};

fn wire<P: Packet>(field: &str) -> P {
    let vectors: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/chat_relay.json")).expect("supply the local reference fixture")).unwrap();
    P::from_body(&STANDARD.decode(vectors[field].as_str().unwrap()).unwrap()).unwrap()
}

async fn local_server(relay: bool) -> (TestServer, FakeSession) {
    let session = FakeSession::start(SessionReply::ChatProfiles).await;
    let server = TestServer::start_core(
        GameMode::Survival,
        None,
        |c| c.java_chat_packets = true,
        |c| {
            c.online_mode = true;
            c.session_server = session.url();
            c.enforce_secure_profile = true;
            c.relay_signed_chat = relay;
            c.player_certificate_keys_file = Some(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/support/chat_relay.json"),
            );
        },
    )
    .await;
    (server, session)
}

async fn login(server: &TestServer, name: &str) -> Client {
    let (mut c, _) = Client::join_online(server.addr, name, SECRET).await;
    c.read_chunks(CHUNKS).await;
    c
}

async fn read_message(
    c: &mut Client,
    receiver: &str,
    cert: Option<&str>,
    trace: &mut String,
) -> PlayerChat {
    let mut session = None;
    loop {
        let (id, bytes) = c.frame().await.expect("chat disconnected");
        match id {
            pb::PLAYER_INFO_UPDATE => {
                let update = PlayerInfoUpdate::from_body(&bytes).unwrap();
                if update.actions & play_out::player_info_action::INITIALIZE_CHAT != 0 {
                    let expected = cert.expect("unexpected session update");
                    assert_eq!(update.entries.len(), 1);
                    let entry = &update.entries[0];
                    assert_eq!(entry.chat_session, Some(wire(expected)));
                    assert_eq!(session.replace(entry.uuid), None);
                    trace.push_str(&format!(
                        "{receiver}\tsession\t{}\n",
                        STANDARD.encode(&bytes)
                    ));
                }
            }
            pb::PLAYER_CHAT => {
                let p = PlayerChat::from_body(&bytes).unwrap();
                assert_eq!(session, cert.map(|_| p.sender));
                trace.push_str(&format!("{receiver}\tchat\t{}\n", STANDARD.encode(&bytes)));
                return p;
            }
            pb::DISCONNECT => panic!("disconnected during signed relay"),
            pb::SYSTEM_CHAT => {
                let msg = play_out::SystemChat::from_body(&bytes)
                    .unwrap()
                    .content
                    .plain_text();
                assert!(
                    !msg.contains("signature") && !msg.contains("disabled"),
                    "{msg}"
                );
            }
            _ => {}
        }
    }
}

async fn validation_failure(c: &mut Client) {
    c.wait_for(|event| match event {
        Ev::Disconnect(reason) => {
            assert!(reason.contains("validation failure"), "{reason}");
            Some(())
        }
        Ev::Chat(reason) if reason.contains("signature") => {
            panic!("unexpected rejection: {reason}")
        }
        _ => None,
    })
    .await;
}

#[tokio::test]
#[ignore = "requires a separately supplied local reference fixture"]
async fn encrypted_peer_echo_and_history_use_each_recipients_actual_delivery_order() {
    let (server, _session) = local_server(true).await;
    let mut a = login(&server, "Alice").await;
    let mut b = login(&server, "Bob").await;
    let mut log = String::new();
    let mut signatures = vec![];
    let mut late = None;
    for (global, (field, index, cert, seen)) in [
        ("line0", 0, Some("alice"), vec![]),
        ("line1", 0, Some("bob"), vec![0]),
        ("line3", 2, None, vec![0, 1]),
        ("line4", 0, Some("bob2"), vec![0, 2]),
    ]
    .into_iter()
    .enumerate()
    {
        let c = if global % 2 == 0 { &mut a } else { &mut b };
        if let Some(field) = cert {
            c.send(&wire::<play_in::ChatSessionUpdate>(field)).await;
        }
        if global == 2 {
            c.send(&wire::<play_in::ChatAck>("ack")).await;
            c.send(&wire::<play_in::ChatCommandSigned>("command")).await;
        }
        let input = wire::<play_in::Chat>(field);
        c.send(&input).await;
        let left = read_message(&mut a, "Alice", cert, &mut log).await;
        let right = read_message(&mut b, "Bob", cert, &mut log).await;
        assert_eq!(left, right);
        assert_eq!(left.index, index);
        assert_eq!(left.global_index, global as i32);
        assert_eq!(left.content, input.message);
        assert_eq!(left.signature, input.signature);
        assert_eq!((left.timestamp, left.salt), (input.timestamp, input.salt));
        assert_eq!(left.unsigned_content, None);
        for (i, prior) in seen.iter().enumerate() {
            // Both initial clients saw every preceding message. History uses
            // per-recipient cache slots, NOT the sender's link indices.
            assert_eq!(
                left.last_seen[i],
                PackedSignature::Id((global - prior - 1) as i32)
            );
        }
        assert_eq!(left.last_seen.len(), seen.len());
        signatures.push(PackedSignature::Full(input.signature.unwrap()));
        if let Some(late) = &mut late {
            let field = if global == 2 { Some("alice") } else { cert };
            let p = read_message(late, "Late", field, &mut log).await;
            assert_eq!(p.global_index, global as i32 - 1);
            assert_eq!(p.signature, left.signature);
            if global == 1 {
                // This is the late client's first message. Its missing
                // history must be sent in full, then cached like any other.
                assert_eq!(p.last_seen, [signatures[0].clone()]);
            } else {
                assert_eq!(p.last_seen, left.last_seen);
            }
        }
        if global == 0 {
            late = Some(login(&server, "Late").await);
        }
    }
    // The late receiver saw three signatures. Full signatures nested in someone else's
    // history do NOT entitle it to acknowledge a fourth message.
    let late = late.as_mut().unwrap();
    late.send(&play_in::ChatAck { offset: 4 }).await;
    validation_failure(late).await;
    // Alice already ACKed two messages, Bob applied one offset and then
    // two more; prior deliveries can't be acknowledged twice.
    b.send(&play_in::ChatAck { offset: 2 }).await;
    validation_failure(&mut b).await;
    a.send(&play_in::ChatAck { offset: 3 }).await;
    validation_failure(&mut a).await;
    server.stop().await;
    if let Some(path) = std::env::var_os("COMPOSTER_CHAT_RELAY_CAPTURE") {
        use std::io::Write;
        let mut file = std::fs::File::create_new(path).unwrap();
        file.write_all(log.as_bytes()).unwrap();
    }
}

#[tokio::test]
#[ignore = "requires a separately supplied local reference fixture"]
async fn verified_receive_mode_does_not_opt_in_to_signed_publication() {
    let (server, _session) = local_server(false).await;
    let mut a = login(&server, "Alice").await;
    let mut b = login(&server, "Bob").await;
    a.send(&wire::<play_in::ChatSessionUpdate>("alice")).await;
    a.send(&wire::<play_in::Chat>("line0")).await;
    let p = read_message(&mut b, "Bob", None, &mut String::new()).await;
    assert_eq!(p.signature, None);
    assert!(p.last_seen.is_empty());
    b.send(&play_in::ChatAck { offset: 1 }).await;
    validation_failure(&mut b).await;
    server.stop().await;
}

#[tokio::test]
#[ignore = "requires a separately supplied local reference fixture"]
async fn bad_history_checksum_rejected_before_dispatch() {
    let (server, _session) = local_server(true).await;
    let mut a = login(&server, "Alice").await;
    let mut b = login(&server, "Bob").await;
    a.send(&wire::<play_in::ChatSessionUpdate>("alice")).await;
    a.send(&wire::<play_in::Chat>("line0")).await;
    read_message(&mut b, "Bob", Some("alice"), &mut String::new()).await;
    b.send(&wire::<play_in::ChatSessionUpdate>("bob")).await;
    let mut reply = wire::<play_in::Chat>("line1");
    reply.last_seen_checksum = if reply.last_seen_checksum == 42 {
        43
    } else {
        42
    };
    b.send(&reply).await;
    validation_failure(&mut b).await;
    server.stop().await;
}
