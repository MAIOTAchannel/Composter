use super::*;
use composter_java_protocol::packets::Packet;

// The official 26.3 Java encoder produced these bodies; they are also checked
// by that server's decoder. No signing implementation is duplicated in Rust.
const NOW: i64 = 1_800_000_000_987;

fn packet<P: Packet>(field: &str) -> P {
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/chat_signatures.json")).expect("supply the local reference fixture")).unwrap();
    let body = STANDARD.decode(json[field].as_str().unwrap()).unwrap();
    let packet = P::from_body(&body).unwrap();
    assert_eq!(packet.to_body().unwrap(), body);
    packet
}

fn verifier() -> Verifier {
    let keys = read_keys(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/chat_signatures.json"),
    )
    .unwrap();
    Verifier::new(
        Uuid::parse_str("dc1beebc-c42a-4b90-81ea-38a663b8490c").unwrap(),
        keys,
    )
}

fn ready() -> Verifier {
    let mut verifier = verifier();
    verifier.update(packet("session0"), NOW).unwrap();
    verifier
}

fn index(v: &Verifier) -> Option<i32> {
    v.active.as_ref().unwrap().index
}

#[tokio::test]
#[ignore = "requires a separately supplied local reference fixture"]
async fn explicit_keys_never_downgrade_to_presence_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("keys.json");
    let mut config = JavaConfig::default();
    assert!(load_keys(&config).await.unwrap().is_none());
    config.relay_signed_chat = true;
    assert!(load_keys(&config).await.is_err());
    config.relay_signed_chat = false;
    config.player_certificate_keys_file = Some(path.clone());
    assert!(load_keys(&config).await.is_err());
    config.online_mode = true;
    assert!(load_keys(&config).await.is_err());
    config.enforce_secure_profile = true;
    assert!(load_keys(&config).await.is_err());
    let cert: ChatSessionUpdate = packet("session0");
    let other = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/chat_signatures.json")).expect("supply the local reference fixture")
        .replace("playerCertificateKeys", "profilePropertyKeys");
    let wrong_size =
        serde_json::json!({"playerCertificateKeys":[{"publicKey": STANDARD.encode(&cert.key)}]});
    for bad in [
        String::new(),
        other,
        wrong_size.to_string(),
        r#"{"playerCertificateKeys":[]}"#.into(),
        r#"{"playerCertificateKeys":[{"publicKey":"AA=="}]}"#.into(),
        " ".repeat(65537),
    ] {
        std::fs::write(&path, bad).unwrap();
        assert!(matches!(
            load_keys(&config).await,
            Err(StartError::InvalidConfig(_))
        ));
    }
    config.player_certificate_keys_file = None;
    assert!(load_keys(&config).await.unwrap().is_none());
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn issuer_uuid_key_and_expiration_are_bound() {
    let cert: ChatSessionUpdate = packet("session0");
    let mut v = verifier();
    let uuid = v.player;
    v.player = Uuid::nil();
    assert_eq!(v.update(cert.clone(), NOW), Err(INVALID_CERT));
    assert!(v.active.is_none());
    v.player = uuid;
    let mut wrong_issuer = verifier();
    wrong_issuer.roots = vec![VerifyingKey::new(
        PublicKey::from_public_key_der(&cert.key).unwrap(),
    )]
    .into();
    assert_eq!(wrong_issuer.update(cert.clone(), NOW), Err(INVALID_CERT));
    let mut bad = cert.clone();
    bad.expires_at += 1;
    assert_eq!(v.update(bad, NOW), Err(INVALID_CERT));
    let mut bad = cert.clone();
    bad.key[30] ^= 1;
    assert_eq!(v.update(bad, NOW), Err(INVALID_CERT));
    let mut bad = cert.clone();
    bad.key_signature[0] ^= 1;
    assert_eq!(v.update(bad, NOW), Err(INVALID_CERT));
    let after = cert.expires_at + 1;
    assert_eq!(v.update(cert.clone(), after), Err(EXPIRED_CERT));
    assert!(v.active.is_none());
    v.update(cert, NOW).unwrap();
    assert_eq!(
        v.chat(&packet("chat0_0"), after),
        Err(Feedback(EXPIRED_CERT))
    );
    assert_eq!(index(&v), Some(0));
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn body_salt_second_and_session_mismatch_break_the_chain() {
    let original: Chat = packet("chat0_0");
    for i in 0..5 {
        let mut cert: ChatSessionUpdate = packet("session0");
        let mut chat = original.clone();
        match i {
            0 => chat.message.push('!'),
            1 => chat.salt += 1,
            2 => chat.timestamp += 1000,
            3 => cert.session_id = Uuid::nil(),
            _ => chat.signature.as_mut().unwrap()[0] ^= 1,
        }
        let mut v = verifier();
        v.update(cert.clone(), NOW).unwrap();
        assert_eq!(v.chat(&chat, NOW), Err(Feedback(INVALID_SIGNATURE)));
        assert_eq!(index(&v), None);
        v.update(cert, NOW).unwrap();
        assert_eq!(v.chat(&original, NOW), Err(Feedback(BROKEN_CHAIN)));
    }
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn missing_signature_or_bad_ack_never_consumes_a_link() {
    let mut v = ready();
    let original: Chat = packet("chat0_0");
    for i in 0..4 {
        let mut chat = original.clone();
        match i {
            0 => chat.last_seen_acknowledged[2] = 1,
            1 => chat.last_seen_offset = 1,
            2 => chat.last_seen_checksum = 2,
            _ => chat.signature = None,
        }
        let expected = if i == 3 {
            Feedback(MISSING_KEY)
        } else {
            Validation
        };
        assert_eq!(v.chat(&chat, NOW), Err(expected));
        assert_eq!(index(&v), Some(0));
    }
    let mut chat = original;
    chat.last_seen_checksum = 0;
    chat.timestamp -= 1; // signature uses whole epoch seconds
    v.chat(&chat, NOW).unwrap();
    assert_eq!(index(&v), Some(1));
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn duplicated_session_cannot_reset_or_skip_the_chain() {
    let mut v = ready();
    v.chat(&packet("chat0_0"), NOW).unwrap();
    let mut same_certificate: ChatSessionUpdate = packet("session0");
    same_certificate.session_id = Uuid::nil();
    v.update(same_certificate, NOW).unwrap();
    assert_eq!(index(&v), Some(1));
    let mut bad: ChatSessionUpdate = packet("session1");
    bad.key_signature[0] ^= 1;
    assert_eq!(v.update(bad, NOW), Err(INVALID_CERT));
    v.command(&packet("action"), NOW).unwrap();
    assert_eq!(index(&v), Some(2));
    v.chat(&packet("chat0_2"), NOW).unwrap();
    assert_eq!(index(&v), Some(3));
    v.command(&packet("message"), NOW).unwrap();
    v.command(&packet("reason"), NOW).unwrap();
    assert_eq!(index(&v), Some(5));
    assert_eq!(
        v.chat(&packet("chat0_2"), NOW),
        Err(Feedback(INVALID_SIGNATURE))
    );
    assert_eq!(index(&v), None);
    v.update(packet("session1"), NOW).unwrap();
    assert_eq!(v.update(packet("session0"), NOW), Err(EXPIRED_CERT));
    v.chat(&packet("chat1_0"), NOW).unwrap();
    assert_eq!(index(&v), Some(1));
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn out_of_order_even_within_the_same_signed_second() {
    let mut v = ready();
    let mut before_epoch: Chat = packet("chat0_0");
    before_epoch.timestamp = -1;
    assert_eq!(
        v.chat(&before_epoch, NOW),
        Err(Feedback("Out-of-order chat message."))
    );
    assert_eq!(index(&v), None);
    let mut v = ready();
    v.chat(&packet("chat0_0"), NOW).unwrap();
    let mut backwards: ChatCommandSigned = packet("action");
    backwards.signature_data[..8].copy_from_slice(&(NOW - 1).to_be_bytes());
    assert_eq!(
        v.command(&backwards, NOW),
        Err(Feedback("Out-of-order chat message."))
    );
    assert_eq!(index(&v), None);
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn command_name_content_bounds_and_unsigned_fallback() {
    let mut v = ready();
    v.chat(&packet("chat0_0"), NOW).unwrap();
    for line in [
        "me action",
        "say hi",
        "msg A hi",
        "tell A hi",
        "w A hi",
        "tm hi",
        "teammsg hi",
        "kick A reason",
        "ban A reason",
        "ban-ip 127.0.0.1 reason",
        "execute as @s run say hi",
        "return run me hi",
        "minecraft:me hi",
        "execute as run run minecraft:say hi",
        "execute run / say hi",
    ] {
        assert_eq!(
            v.unsigned_command(line),
            Err(Feedback(INVALID_COMMAND)),
            "{line}"
        );
    }
    for line in ["kick A", "help", "execute as @s run list", "list"] {
        assert_eq!(v.unsigned_command(line), Ok(()));
    }
    let original: ChatCommandSigned = packet("action");
    for i in 0..4 {
        let mut bad = original.clone();
        match i {
            0 => bad.signature_data.push(0),
            1 => bad.signature_data.truncate(16),
            2 => bad.signature_data[16] = 9,
            _ => bad.signature_data[17] = 17,
        }
        assert_eq!(v.command(&bad, NOW), Err(Validation));
        assert_eq!(index(&v), Some(1));
    }
    for i in 0..2 {
        let mut w = ready();
        w.chat(&packet("chat0_0"), NOW).unwrap();
        let mut bad = original.clone();
        if i == 0 {
            bad.signature_data[18] = b'X';
        } else {
            bad.command = "list".into();
        }
        assert_eq!(w.command(&bad, NOW), Err(Feedback(INVALID_COMMAND)));
        assert_eq!(index(&w), None);
    }
    let mut bad = original;
    bad.command = "me hello everyone".into();
    assert_eq!(v.command(&bad, NOW), Err(Feedback(INVALID_SIGNATURE)));
    assert_eq!(index(&v), None);
}

#[test]
fn command_tree_advertises_only_the_enabled_signature_grammar() {
    use composter_core::session::CommandInfo;
    use composter_java_protocol::codec::Encode;
    use composter_java_protocol::packets::play::clientbound::{ArgumentParser, CommandNode, Commands};

    assert_eq!(ArgumentParser::GameProfile.encode_to_vec().unwrap(), [7]);
    assert_eq!(ArgumentParser::Message.encode_to_vec().unwrap(), [20]);
    for name in [
        "me", "say", "msg", "w", "tell", "tm", "teammsg", "kick", "ban", "ban-ip",
    ] {
        let command = CommandInfo {
            name: name.into(),
            description: String::new(),
            is_extension: false,
            requires_permission: false,
        };
        let expected = message_argument(name).unwrap().0;
        for enabled in [false, true] {
            let tree = crate::commands::tree(std::slice::from_ref(&command), enabled);
            let received = Commands::from_body(&tree.to_body().unwrap()).unwrap();
            let signable: Vec<_> = received
                .nodes
                .iter()
                .filter_map(|node| match node {
                    CommandNode::Argument {
                        name,
                        parser: ArgumentParser::Message,
                        ..
                    } => Some(name.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(signable, enabled.then_some(expected).as_slice(), "{name}");
        }
    }
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn proof_is_bound_to_sender_original_text_frontend_and_session_lifetime() {
    use composter_java_protocol::codec::Component;
    use composter_java_protocol::packets::play::clientbound as out;
    let mut sender = ready();
    sender.relay = true;
    let input: Chat = packet("chat0_0");
    let proof = sender.chat(&input, NOW).unwrap().unwrap();
    let mut recipient = Verifier::new(Uuid::nil(), sender.roots.clone());
    recipient.relay = true;
    let mut p = out::PlayerChat {
        global_index: 0,
        sender: sender.player,
        index: 0,
        signature: None,
        content: input.message.clone(),
        timestamp: 0,
        salt: 0,
        last_seen: vec![],
        unsigned_content: None,
        filter_mask: out::FilterMask::PassThrough,
        chat_type: out::BoundChatType {
            chat_type: 0,
            name: Component::text("Tester"),
            target: None,
        },
    };
    let mut other = verifier();
    other.relay = true;
    let untrusted = ChatProof(Arc::new(123));
    assert!(matches!(
        other.relay_to(&proof, &mut p, NOW),
        Ok(Publication::Skip)
    ));
    assert!(matches!(
        recipient.relay_to(&untrusted, &mut p, NOW),
        Ok(Publication::Skip)
    ));
    assert!(matches!(
        recipient.relay_to(&proof, &mut p, i64::MAX),
        Ok(Publication::Skip)
    ));
    p.sender = recipient.player;
    assert!(matches!(
        recipient.relay_to(&proof, &mut p, NOW),
        Ok(Publication::Skip)
    ));
    p.sender = sender.player;
    p.content.push('!');
    assert!(matches!(
        recipient.relay_to(&proof, &mut p, NOW),
        Ok(Publication::Skip)
    ));
    assert!(recipient.announced.is_empty());
    assert!(recipient.acknowledge(1).is_err());
    assert!(p.signature.is_none());
    p.content.pop();
    assert!(matches!(
        recipient.relay_to(&proof, &mut p, NOW),
        Ok(Publication::Ready(Some(_)))
    ));
    assert_eq!(p.signature, input.signature);
    recipient.forget(&sender.player);
    assert!(recipient.announced.is_empty());
    recipient.acknowledge(1).unwrap();
    let sig = input.signature.as_deref().unwrap();
    assert_eq!(recipient.pack_deletion(sig), out::PackedSignature::Id(0));
    recipient.restart_play();
    assert_eq!(recipient.pack_deletion(sig), out::PackedSignature::Full(sig.to_vec()));
    sender.restart_play();
    assert_eq!(index(&sender), Some(1));
}
