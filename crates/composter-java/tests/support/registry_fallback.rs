//! The public test artifacts contain no registry assets. Generate the two
//! optional caches locally with VanillaRegistryFallback.java; README has the command.
use super::*;
use std::io::Write;
use std::path::PathBuf;

async fn select(server: &TestServer, packs: Vec<KnownPack>) -> Client {
    let mut c = into_configuration(server.addr, "PackUser").await;
    let _: configuration::clientbound::CustomPayload = c.expect().await;
    let _: configuration::clientbound::UpdateEnabledFeatures = c.expect().await;
    let requested: configuration::clientbound::SelectKnownPacks = c.expect().await;
    assert_eq!(requested.packs, [KnownPack::vanilla_core()]);
    c.send(&configuration::serverbound::ClientInformationPacket(
        ClientInformation {
            view_distance: VIEW as i8,
            ..ClientInformation::default()
        },
    ))
    .await;
    c.send(&configuration::serverbound::SelectKnownPacks { packs })
        .await;
    c
}

async fn refuse_bad_cache(path: PathBuf) {
    let core = Server::spawn(CoreConfig::default(), Arc::new(FlatGenerator));
    let result = JavaFrontend::start(
        JavaConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            registry_fallback_file: Some(path),
            ..JavaConfig::default()
        },
        core.clone(),
    )
    .await;
    assert!(
        matches!(result, Err(StartError::InvalidConfig(msg)) if msg.contains("registry_fallback_file"))
    );
    core.shutdown();
}

#[tokio::test]
async fn registry_cache_missing_corrupt_and_unconfigured_stay_safe() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("registry.bin");
    refuse_bad_cache(file.clone()).await;
    for data in [
        &b""[..],
        b"MCSREG776",
        b"MCSREG777\0\0\0\x20\xff\xff\xff\xff",
    ] {
        std::fs::write(&file, data).unwrap();
        refuse_bad_cache(file.clone()).await;
    }
    let server = TestServer::start().await;
    let mut c = select(&server, vec![]).await;
    let error: configuration::clientbound::Disconnect = c.expect().await;
    assert!(error.reason.plain_text().contains("vanilla data pack"));
    c.expect_closed().await;
    server.stop().await;
}

#[tokio::test]
#[ignore = "requires locally generated 26.3 registry cache and a new capture path"]
async fn client_without_known_pack_receives_complete_inline_data() {
    let file =
        PathBuf::from(std::env::var_os("COMPOSTER_JAVA_TEST_REGISTRY").expect("COMPOSTER_JAVA_TEST_REGISTRY"));
    let capture = PathBuf::from(
        std::env::var_os("COMPOSTER_JAVA_REGISTRY_CAPTURE").expect("COMPOSTER_JAVA_REGISTRY_CAPTURE"),
    );
    let server =
        TestServer::start_with(|cfg| cfg.registry_fallback_file = Some(file.clone())).await;
    // Same listener: an exact known-pack response still uses ID-only entries.
    let c = Client::join(server.addr, "HasCore").await;
    let _ = Client::load_world(c).await;
    let mut c = select(&server, vec![]).await;
    let mut output = std::fs::File::create_new(capture).unwrap();
    let layout = registry_data_packets();
    output.write_all(b"MCSREG777").unwrap();
    output
        .write_all(&(layout.len() as u32).to_be_bytes())
        .unwrap();
    let mut entries = 0;
    for expected in layout {
        let (id, body) = c.frame().await.expect("registry response");
        assert_eq!(id, cfg::REGISTRY_DATA);
        let got = configuration::clientbound::RegistryData::from_body(&body).unwrap();
        assert_eq!(expected.registry, got.registry);
        assert_eq!(expected.entries.len(), got.entries.len());
        for (e, v) in expected.entries.iter().zip(&got.entries) {
            assert_eq!(e.id, v.id);
            assert!(v.data.is_some());
            entries += 1;
        }
        output
            .write_all(&(body.len() as u32).to_be_bytes())
            .unwrap();
        output.write_all(&body).unwrap();
    }
    assert_eq!(entries, 432);
    let (id, _) = c.frame().await.unwrap();
    assert_eq!(id, cfg::UPDATE_TAGS);
    let _: configuration::clientbound::FinishConfiguration = c.expect().await;
    c.send(&configuration::serverbound::FinishConfiguration)
        .await;
    let (_c, id) = Client::load_world(c).await;
    assert!(id > 0);
    server.stop().await;
    // Even a well-framed local cache cannot substitute other registry entries.
    let dir = tempfile::tempdir().unwrap();
    let mutated = dir.path().join("mutated.bin");
    let mut bytes = std::fs::read(file).unwrap();
    bytes.push(0);
    std::fs::write(&mutated, &bytes).unwrap();
    refuse_bad_cache(mutated.clone()).await;
    bytes.pop();
    let first_len = u32::from_be_bytes(bytes[13..17].try_into().unwrap()) as usize;
    let mut first =
        configuration::clientbound::RegistryData::from_body(&bytes[17..17 + first_len]).unwrap();
    first.entries[0].data = Some(composter_nbt::Tag::String("wrong".to_owned()));
    let replacement = first.to_body().unwrap();
    bytes[13..17].copy_from_slice(&(replacement.len() as u32).to_be_bytes());
    bytes.splice(17..17 + first_len, replacement);
    std::fs::write(&mutated, &bytes).unwrap();
    refuse_bad_cache(mutated).await;
}
