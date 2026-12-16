//! Opt-in stability test of the actual server executable. No user configuration,
//! credentials, external networks, plugins, or existing save directories are used.
use super::*;
use composter_anvil::{AnvilStateStorage, AnvilStorage};
use composter_world::persist::StateStorage;
use composter_world::{ChunkPos, ChunkStorage};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use tokio::task::JoinSet;

struct LocalServer(Child);

impl LocalServer {
    fn send(&mut self, line: &str) {
        writeln!(self.0.stdin.as_mut().unwrap(), "{line}").unwrap();
    }

    fn status(&mut self) -> Option<std::process::ExitStatus> {
        self.0.try_wait().unwrap()
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            // Only our own child, in its disposable directory, on error.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn hidden(program: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new(program);
        cmd.creation_flags(0x08000000);
        cmd
    }
    #[cfg(not(windows))]
    {
        Command::new(program)
    }
}

fn resident_bytes(pid: u32) -> u64 {
    #[cfg(windows)]
    {
        let output = hidden("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!("(Get-Process -Id {pid} -ErrorAction Stop).WorkingSet64"),
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }
    #[cfg(target_os = "linux")]
    {
        let stat = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        let rss = stat
            .lines()
            .find_map(|line| line.strip_prefix("VmRSS:"))
            .unwrap();
        rss.split_whitespace()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            * 1024
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let output = hidden("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout)
            .unwrap()
            .trim()
            .parse::<u64>()
            .unwrap()
            * 1024
    }
}

fn verify_save(root: &Path) {
    let world = root.join("world");
    let mut storage = AnvilStorage::open(&world).unwrap();
    let chunk = storage
        .load(ChunkPos { x: 0, z: 0 })
        .unwrap()
        .expect("origin chunk");
    assert_eq!(
        composter_data::blocks::name(chunk.get_block(12, -60, 12)),
        Some("minecraft:gold_block")
    );
    let mut state = AnvilStateStorage::open(&world, root).unwrap();
    assert!(state.load_world().unwrap().is_some());
    for id in [
        composter_java::offline_uuid("Java0"),
        composter_bedrock::offline_uuid(".BE10"),
        composter_bedrock::offline_uuid(".BE11"),
    ] {
        let p = state.load_player(id).unwrap().expect("saved player");
        if id != composter_java::offline_uuid("Java0") {
            assert_eq!(p.recipe_book.furnace_tabs, [None, Some((3, 2)), None]);
            assert_eq!(p.recipe_book.settings[2], (true, true));
        }
        for (name, expected) in [("minecraft:diamond", 7u32), ("minecraft:emerald", 11)] {
            let count: u32 = p
                .inventory
                .iter()
                .filter(|(_, s)| composter_data::items::name(s.item) == Some(name))
                .map(|(_, s)| u32::from(s.count))
                .sum();
            assert_eq!(count, expected, "{id} lost {name}");
        }
    }
}

async fn exercise(seconds: u64) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let java = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let bedrock = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    fs::write(
        root.join("server.toml"),
        format!(
            r#"bind = "{java}"
online_mode = false
view_distance = 10
simulation_distance = 10
mob_spawning = false
spawn_radius = 0
spawn_protection = 0
[bedrock]
bind = "{bedrock}"
[plugins]
enabled = false
[world]
generator = "flat"
dir = "world"
seed = 42
"#
        ),
    )
    .unwrap();
    let log_path = root.join("server.log");
    let log = fs::File::create(&log_path).unwrap();
    let mut server = LocalServer(
        hidden(env!("CARGO_BIN_EXE_composter-server"))
            .current_dir(root)
            .env("RUST_LOG", "info")
            .stdin(Stdio::piped())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap(),
    );
    timeout(Duration::from_secs(60), async {
        loop {
            let log = fs::read_to_string(&log_path).unwrap();
            assert!(server.status().is_none(), "server startup failed: {log}");
            if log.contains("server is up; type") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("startup timeout");
    let mut tasks = JoinSet::new();
    let counts: [_; 3] = std::array::from_fn(|_| Arc::new(AtomicU64::new(0)));
    tasks.spawn(load::java_bot(java, 0, counts[0].clone()));
    tasks.spawn(load::bedrock_bot(bedrock, 10, counts[1].clone()));
    tasks.spawn(load::bedrock_bot(bedrock, 11, counts[2].clone()));
    let snapshot = || counts.each_ref().map(|n| n.load(Ordering::Relaxed));
    timeout(Duration::from_secs(90), async {
        while snapshot().iter().any(|n| *n < 20) {
            assert!(tasks.try_join_next().is_none(), "bot failed to join");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("join timeout");
    server.send("setblock 12 -60 12 gold_block");
    server.send("give @a diamond 7");
    server.send("save-all");
    let start = Instant::now();
    let mut last = snapshot();
    let mut memory = Vec::new();
    let full = seconds >= 86400;
    let interval = if full { 60 } else { 5 };
    while start.elapsed().as_secs() < seconds {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        assert!(server.status().is_none(), "server exited during soak");
        assert!(tasks.try_join_next().is_none(), "client exited during soak");
        let now = snapshot();
        for n in 0..3 {
            assert!(now[n] - last[n] >= interval * 18, "client {n} stalled");
        }
        last = now;
        let bytes = resident_bytes(server.0.id());
        eprintln!(
            "seconds={} input={now:?} rss_bytes={bytes}",
            start.elapsed().as_secs()
        );
        memory.push(bytes);
    }
    server.send("give @a emerald 11");
    server.send("save-all");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        tasks.try_join_next().is_none(),
        "client disconnected before shutdown"
    );
    tasks.shutdown().await;
    server.send("stop");
    timeout(Duration::from_secs(60), async {
        loop {
            if let Some(result) = server.status() {
                assert!(result.success(), "shutdown failed: {result}");
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("shutdown timeout");
    verify_save(root);
    if full {
        // Preserve every sample in test output. Compare hourly medians after warmup;
        // allocator jitter in a single minute must not hide steady long-term growth.
        let medians: Vec<u64> = memory
            .as_chunks_mut::<60>().0.iter_mut()
            .skip(1)
            .map(|hour| {
                hour.sort_unstable();
                hour[30]
            })
            .collect();
        eprintln!("post-warmup hourly median RSS: {medians:?}");
        assert!(medians.len() >= 21, "insufficient memory observations");
        assert!(
            !medians.windows(2).all(|w| w[0] <= w[1]) || medians.first() == medians.last(),
            "monotonic memory growth; inspect samples"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "isolated real executable + three protocol clients + save validation"]
async fn server_save_smoke() {
    exercise(20).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "24 hours; run on a reserved machine, retain --nocapture logs"]
async fn server_soak_24_hours() {
    exercise(86400).await;
}
