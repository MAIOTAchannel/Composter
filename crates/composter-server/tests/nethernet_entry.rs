//! Real composter-server, temporary private trust, fresh flat world, loopback only.
#[path = "../../composter-bedrock/tests/nethernet_interop/game.rs"]
mod game;
#[path = "../../composter-nethernet/tests/support/mod.rs"]
mod support;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use game::{DOMAIN, Game};
use composter_bedrock::test_client::{BedrockClient, ClientConfig, Defect, TestAuthority};
use composter_bedrock_protocol::{ProtocolVersion, auth::MULTIPLAYER_AUDIENCE, forge::RsaSigner};
use p384::{SecretKey, elliptic_curve::Generate, pkcs8::EncodePrivateKey};
use rsa::{BoxedUint, pkcs8::EncodePublicKey};
use std::{
    fs,
    io::Write,
    net::{SocketAddr, TcpListener, UdpSocket},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use support::{Client, OPERATOR, PATH, http, signed_offer};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

#[cfg(windows)]
fn private_acl(dir: &Path) {
    let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let who = Command::new(system.join("whoami.exe"))
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .unwrap();
    assert!(who.status.success());
    let csv = String::from_utf8_lossy(&who.stdout);
    let sid = csv.trim().rsplit(',').next().unwrap().trim_matches('"');
    assert!(sid.starts_with("S-1-"));
    let acl = Command::new(system.join("icacls.exe"))
        .arg(dir)
        .args(["/inheritance:r", "/grant:r", &format!("*{sid}:(OI)(CI)F")])
        .output()
        .unwrap();
    assert!(acl.status.success());
}

fn fixture() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let keys = root.path().join("nethernet-keys");
    fs::create_dir(&keys).unwrap();
    #[cfg(windows)]
    private_acl(&keys);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&keys, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let jwk = RsaSigner::test_key_a().jwk(TestAuthority::KEY_ID);
    let big = |name: &str| {
        let bytes = URL_SAFE_NO_PAD.decode(jwk[name].as_str().unwrap()).unwrap();
        BoxedUint::from_be_slice(&bytes, (bytes.len() * 8) as u32).unwrap()
    };
    let rsa = rsa::PublicKey::new(big("n"), big("e"))
        .unwrap()
        .to_public_key_der()
        .unwrap();
    let operator = SecretKey::generate().to_pkcs8_der().unwrap();
    for (name, data) in [
        ("key-operator.der", operator.as_bytes()),
        ("key-auth.der", rsa.as_bytes()),
    ] {
        let path = keys.join(name);
        fs::write(&path, data).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    root
}

fn settings(java: SocketAddr, bedrock: SocketAddr) -> String {
    let kid = TestAuthority::KEY_ID;
    let issuer = TestAuthority::ISSUER;
    format!(
        r#"
bind = "{java}"
online_mode = true
view_distance = 3
simulation_distance = 3
[plugins]
enabled = false
[world]
generator = "flat"
[bedrock]
transport = "nethernet-loopback"
enabled = true
bind = "{bedrock}"
online_mode = true
sign_skins = false
[bedrock.nethernet]
operator_domain = "{OPERATOR}"
operator_pkcs8_file = "key-operator.der"
idp_domain = "{DOMAIN}"
level = "Private test"
audience = "{MULTIPLAYER_AUDIENCE}"
allowed_xuids = ["7331"]
trusted_keys = [{{ kid = "{kid}", issuer = "{issuer}", rsa_spki_file = "key-auth.der" }}]
"#
    )
}

struct Server<'a> {
    child: Child,
    root: &'a Path,
}
impl Drop for Server<'_> {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
impl<'a> Server<'a> {
    fn start(dir: &'a TempDir, cfg: &str) -> Self {
        let root = dir.path();
        fs::write(root.join("server.toml"), cfg).unwrap();
        let logs = fs::File::create(root.join("startup.log")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_composter-server"))
            .current_dir(root)
            .env("RUST_LOG", "info")
            .stdin(Stdio::piped())
            .stderr(logs.try_clone().unwrap())
            .stdout(logs)
            .spawn()
            .unwrap();
        Self { child, root }
    }
    fn logs(&self) -> String {
        fs::read_to_string(self.root.join("startup.log")).unwrap()
    }
    fn wait(&mut self, success: bool) -> String {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                let logs = self.logs();
                assert_eq!(status.success(), success, "{logs}");
                return logs;
            }
            assert!(start.elapsed() < Duration::from_secs(25), "{}", self.logs());
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    fn ready(&mut self) -> SocketAddr {
        let start = Instant::now();
        loop {
            let logs = self.logs();
            if logs.contains("server is up") {
                assert!(logs.contains("java=disabled"), "{logs}");
                let addr: SocketAddr = logs
                    .split_once("bedrock=Some(")
                    .unwrap()
                    .1
                    .split(')')
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                assert_eq!(addr.ip(), std::net::Ipv4Addr::LOCALHOST);
                return addr;
            }
            assert!(
                self.child.try_wait().unwrap().is_none()
                    && start.elapsed() < Duration::from_secs(25),
                "{logs}"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

#[test]
fn refuses_invalid_trust_before_creating_world() {
    let dir = fixture();
    let addr = "127.0.0.1:0".parse().unwrap();
    let cfg = settings(addr, addr);
    let row = cfg
        .split_once("trusted_keys = [")
        .unwrap()
        .1
        .trim()
        .strip_suffix(']')
        .unwrap();
    let duplicate = format!("trusted_keys = [{row}, {row}]");
    let key_config = format!("trusted_keys = [{row}]");
    for (from, to, reason) in [
        (key_config.as_str(), duplicate.as_str(), "unique key IDs"),
        (
            key_config.as_str(),
            "trusted_keys = []",
            "trusted_keys must not be empty",
        ),
        (TestAuthority::ISSUER, "", "nonempty issuers"),
        (OPERATOR, ".bad.domain", "operator_domain"),
        ("key-operator.der", "../key-operator.der", "basename"),
        ("key-operator.der", "key-auth.der", "P-384"),
        ("key-auth.der", "key-operator.der", "RSA SPKI"),
        ("key-auth.der", "key-missing.der", "rsa_spki_file"),
        ("[\"7331\"]", "[]", "allowed_xuids"),
        (
            "[\"7331\"]",
            "[\"7331\",\"7331\"]",
            "unique nonzero decimal",
        ),
        ("[\"7331\"]", "[\"0\"]", "unique nonzero decimal"),
        ("[\"7331\"]", "[\"18446744073709551616\"]", "invalid XUID"),
        (MULTIPLAYER_AUDIENCE, "", "level or audience"),
        (DOMAIN, "", "idp_domain"),
        ("sign_skins = false", "sign_skins = true", "sign_skins"),
        ("online_mode = true", "online_mode = false", "online_mode"),
        ("nethernet-loopback", "raknet", "requires transport"),
        ("nethernet-loopback", "typo", "invalid server.toml"),
        ("enabled = false", "enabled = true", "plugins"),
        ("rsa_spki_file", "unknown_field", "invalid server.toml"),
    ] {
        let logs = Server::start(&dir, &cfg.replace(from, to)).wait(false);
        assert!(logs.contains(reason), "expected {reason}: {logs}");
        assert!(!dir.path().join("world").exists());
    }
}

#[test]
fn rejects_shared_trust_files() {
    let dir = fixture();
    let public = dir.path().join("nethernet-keys/key-auth.der");
    #[cfg(windows)]
    {
        let system =
            std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        // Test-only public fixture, never the private operator key.
        let result = Command::new(system.join("icacls.exe"))
            .arg(&public)
            .args(["/grant", "*S-1-1-0:R"])
            .output()
            .unwrap();
        assert!(result.status.success());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(public, fs::Permissions::from_mode(0o644)).unwrap();
    }
    let addr = "127.0.0.1:0".parse().unwrap();
    let logs = Server::start(&dir, &settings(addr, addr)).wait(false);
    assert!(
        logs.contains("rsa_spki_file") && (logs.contains("DACL") || logs.contains("owner-only")),
        "{logs}"
    );
    assert!(!dir.path().join("world").exists());
}

#[test]
fn busy_tcp_port_fails_cleanly_without_fallback() {
    let dir = fixture();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = taken.local_addr().unwrap();
    let logs = Server::start(&dir, &settings(addr, addr)).wait(false);
    assert!(
        logs.contains("NetherNet signaling") && !logs.contains("server is up"),
        "{logs}"
    );
}

async fn players(addr: SocketAddr) -> u64 {
    let (code, _, body) = http(addr, "/v1/join", None).await;
    assert_eq!(code, 200);
    let info: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(info["level"], "Private test");
    info["players"].as_u64().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authorized_spawn_and_chat_with_no_java_or_raknet_listener() {
    let dir = fixture();
    let java = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut server = Server::start(
        &dir,
        &settings(java.local_addr().unwrap(), "127.0.0.1:0".parse().unwrap()),
    );
    let addr = server.ready();
    let _no_raknet = UdpSocket::bind(addr).unwrap();
    let authority = TestAuthority::new();
    timeout(Duration::from_secs(30), async {
        for (xuid, defect) in [
            (7342, Defect::None),
            (7331, Defect::WrongIssuer),
            (7331, Defect::WrongAudience),
            (7331, Defect::UnknownKeyId),
            (7331, Defect::TokenSignedByOtherKey),
        ] {
            let login = authority.login(xuid, "Ann", defect);
            let (_client, _, sdp) = Client::offer().await;
            let offer = signed_offer(&sdp, DOMAIN, &login.token, &login.key);
            assert_eq!(
                http(addr, PATH, Some(("application/sdp", &offer))).await.0,
                401
            );
            assert_eq!(players(addr).await, 0);
        }
        let login = authority.login(7331, "Ann", Defect::TokenOnly);
        let version = ProtocolVersion::newest();
        let mut game = Game::connect(addr, &login, version).await;
        let config = ClientConfig::online(version.number(), "Ann", login);
        game.send(BedrockClient::login_packet(&config, addr));
        game.join().await;
        assert_eq!(players(addr).await, 1);
    })
    .await
    .unwrap();
    writeln!(server.child.stdin.as_mut().unwrap(), "stop").unwrap();
    assert!(server.wait(true).contains("stopped"));
}

async fn http_get_host(addr: SocketAddr, host: &str, path: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut wire = String::new();
    stream.read_to_string(&mut wire).await.unwrap();
    let (headers, body) = wire.split_once("\r\n\r\n").unwrap();
    let status = headers
        .split_ascii_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, body.into())
}

fn wait_standard_ready(server: &mut Server<'_>) -> (SocketAddr, SocketAddr) {
    let start = Instant::now();
    loop {
        let logs = server.logs();
        if logs.contains("server is up") {
            assert!(!logs.contains("java=disabled"), "{logs}");
            assert!(logs.contains("transport=Nethernet"), "{logs}");
            let java_addr: SocketAddr = logs
                .split_once("java=")
                .unwrap()
                .1
                .split_ascii_whitespace()
                .next()
                .unwrap()
                .parse()
                .unwrap();
            let bedrock_addr: SocketAddr = logs
                .split_once("bedrock=Some(")
                .unwrap()
                .1
                .split(')')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            return (java_addr, bedrock_addr);
        }
        assert!(
            server.child.try_wait().unwrap().is_none()
                && start.elapsed() < Duration::from_secs(25),
            "{logs}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standard_nethernet_runs_alongside_java_and_persists_operator_key() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = format!(
        r#"
bind = "127.0.0.1:0"
online_mode = false
view_distance = 3
simulation_distance = 3
[plugins]
enabled = false
[world]
generator = "flat"
[bedrock]
transport = "nethernet"
enabled = true
bind = "127.0.0.1:0"
online_mode = false
sign_skins = false
operator_domain = "{OPERATOR}"
"#
    );
    let mut server = Server::start(&dir, &cfg);
    let (java_addr, bedrock_addr) = wait_standard_ready(&mut server);

    let key_path = dir.path().join("nethernet-operator-key.der");
    assert!(key_path.exists(), "operator key was not created");
    let key_bytes_1 = fs::read(&key_path).unwrap();
    assert!(!key_bytes_1.is_empty());

    timeout(Duration::from_secs(30), async {
        let host = format!("localhost:{}", bedrock_addr.port());
        let (code, body) = http_get_host(bedrock_addr, &host, "/v1/join").await;
        assert_eq!(code, 200);
        let info: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(info["protocol"], 2259);
        assert_eq!(info["version"], "1.26.70");
        assert_eq!(info["players"], 0);

        let version = ProtocolVersion::newest();
        let mut game = Game::connect_offline(bedrock_addr, version).await;
        let client_cfg = ClientConfig::new(version.number(), "Ann");
        game.send(BedrockClient::login_packet(&client_cfg, bedrock_addr));
        game.join().await;

        let (code, body) = http_get_host(bedrock_addr, &host, "/v1/join").await;
        assert_eq!(code, 200);
        let info: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(info["players"], 1);

        let mut java_stream = TcpStream::connect(java_addr).await.unwrap();
        let port = java_addr.port().to_be_bytes();
        let mut req = Vec::with_capacity(18);
        req.extend_from_slice(&[
            15, 0x00, 0x00, 9, b'1', b'2', b'7', b'.', b'0', b'.', b'0', b'.', b'1',
        ]);
        req.extend_from_slice(&port);
        req.extend_from_slice(&[0x01, 0x01, 0x00]);
        java_stream.write_all(&req).await.unwrap();
        let mut status_buf = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            let n = java_stream.read(&mut chunk).await.unwrap();
            assert!(n > 0, "Java status stream closed unexpectedly");
            status_buf.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&status_buf);
            if text.contains("\"players\"") && text.contains("\"version\"") {
                break;
            }
        }
    })
    .await
    .unwrap();

    writeln!(server.child.stdin.as_mut().unwrap(), "stop").unwrap();
    assert!(server.wait(true).contains("stopped"));
    drop(server);

    let mut restarted = Server::start(&dir, &cfg);
    let _ = wait_standard_ready(&mut restarted);
    writeln!(restarted.child.stdin.as_mut().unwrap(), "stop").unwrap();
    assert!(restarted.wait(true).contains("stopped"));
    assert_eq!(fs::read(&key_path).unwrap(), key_bytes_1);
}
