<div align="center">

# Composter

### A Rust Minecraft server with Java and Bedrock cross-play and a public Bukkit API bridge.

<p>
  <img src="https://img.shields.io/badge/Rust-2024%20Edition-CE422B?style=for-the-badge&logo=rust&logoColor=white" alt="Rust 2024 Edition" />
  <img src="https://img.shields.io/badge/Java%20Edition-26.3%20(777)-2EA043?style=for-the-badge" alt="Java Edition 26.3" />
  <img src="https://img.shields.io/badge/Bedrock-1.26.60%20%2F%201.26.70-1F6FEB?style=for-the-badge" alt="Bedrock 1.26.60 / 1.26.70" />
  <img src="https://img.shields.io/badge/Spigot--API-26.3%20(Java%2025)-E3B341?style=for-the-badge&logo=openjdk&logoColor=black" alt="Spigot API 26.3" />
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-Apache%202.0-blue?style=for-the-badge" alt="Apache-2.0 License" />
  </a>
</p>

<p>
  <a href="https://github.com/MAIOTAchannel/Composter/releases"><img src="https://img.shields.io/github/v/release/MAIOTAchannel/Composter?include_prereleases&amp;label=release" alt="Release" /></a>
  <a href="https://github.com/MAIOTAchannel/Composter/actions/workflows/ci.yml"><img src="https://github.com/MAIOTAchannel/Composter/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI" /></a>
  <a href="https://github.com/MAIOTAchannel/Composter/releases"><img src="https://img.shields.io/github/downloads/MAIOTAchannel/Composter/total?label=downloads" alt="Downloads" /></a>
</p>
<p>
  <a href="https://maiotachannel.github.io/Composter/">Website</a> ·
  <a href="docs/wiki/Home.md">Server guide</a> ·
  <a href="https://github.com/MAIOTAchannel/Composter/discussions">Discussions</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p>
  <a href="PUBLIC_BUILD.md"><strong>Build from source</strong></a>
  &nbsp;•&nbsp;
  <a href="bridge/README.md">Bukkit bridge</a>
  &nbsp;•&nbsp;
  <a href="#quick-start">Quick Start</a>
  &nbsp;•&nbsp;
  <a href="#features">Features</a>
  &nbsp;•&nbsp;
  <a href="#architecture">Architecture</a>
  &nbsp;•&nbsp;
  <a href="#verification">Verification</a>
</p>

<p>
  <strong>English</strong> &nbsp;|&nbsp; <a href="README.ja.md">日本語</a>
</p>

</div>

Composter is a standalone Minecraft server written in Rust. Java and Bedrock clients target the same world without a separate translation proxy. An optional embedded JVM runs plugins through the public Bukkit API. The goal is to reproduce vanilla gameplay, seed-dependent world generation and Anvil saves without substituting different layouts or mechanics.

> [!IMPORTANT]
> This repository publishes Composter as source code. The build uses an official game JAR and generated reference data prepared locally. See the verification section for client and plugin compatibility results and the tests that remain open.

---

## 📦 Compatibility Targets

| Target | Version | Protocol | Transport / Runtime |
| :--- | :--- | :--- | :--- |
| **Java Edition** | `26.3` | `777` | TCP (Mojang auth, encryption, zlib compression, Velocity Modern Forwarding) |
| **Bedrock Edition** | `1.26.60` / `1.26.70` | `2225` / `2259` | **NetherNet** (default: TCP signaling + UDP WebRTC/ICE/DTLS) & legacy **RakNet** UDP |
| **Spigot / Bukkit Plugins** | `26.3-R0.1-SNAPSHOT` | — | Embedded **Java 25** JVM via JNI (`bridge/`, public `org.bukkit.*` API only. CraftBukkit, NMS and Paper-specific APIs are outside the supported scope) |

---

<a id="quick-start"></a>

## 🚀 Quick Start

### [Download v0.1.1 (preview)](https://github.com/MAIOTAchannel/Composter/releases/tag/v0.1.1)

[Windows x64 (ZIP)](https://github.com/MAIOTAchannel/Composter/releases/download/v0.1.1/composter-0.1.1-windows-x86_64.zip) · [Linux x86_64 (tar.gz)](https://github.com/MAIOTAchannel/Composter/releases/download/v0.1.1/composter-0.1.1-linux-x86_64.tar.gz) · [SHA-256](https://github.com/MAIOTAchannel/Composter/releases/download/v0.1.1/SHA256SUMS.txt)

Extract into a new writable directory. Run `.\composter-server.exe` on Windows or `./composter-server` on Linux. Use a fresh test world and type `stop` to shut down. The optional Bukkit bridge and official game JAR are separate.

### Build from source

Install stable Rust/Cargo, Python 3.12+, Git, and JDK 25. For Bukkit, install Maven as well. Use the [build guide](PUBLIC_BUILD.md) to put the exact Java 26.3 server JAR, the pinned generator tools, and the Bedrock reference inputs in place. A fresh clone is not sufficient by itself.

```sh
git clone https://github.com/MAIOTAchannel/Composter.git
cd Composter
python -I tools/prepare_java_reference.py
python -I tools/prepare_reference_data.py
cargo build --release --locked -p composter-server
```

Run from a separate working directory. On Windows (PowerShell):

```powershell
New-Item -ItemType Directory -Force run | Out-Null
Set-Location run
..\target\release\composter-server.exe
```

On Linux, use `python3` if needed and start with `mkdir -p run && cd run && ../target/release/composter-server`.

- On first launch, read the generated `server.toml`. The default local endpoints are Java `127.0.0.1:25565` and Bedrock `127.0.0.1:19132`. Keep online mode enabled for real clients; only widen listener access deliberately.
- For vanilla structure templates, set `[world].vanilla_jar` to the locally obtained JAR as described in the [build guide](PUBLIC_BUILD.md). A server-list response does not verify terrain or structures.
- To build and stage the optional Bukkit bridge, run `cargo xtask build-bridge --out run` from the repository root before starting the server.
- Start with a disposable world. Back up existing worlds before migration; type `stop` to save and exit. For plugins, follow the [bridge guide](bridge/README.md) and check the startup log to confirm each plugin loaded.

---

<a id="features"></a>

## ✨ Feature Matrix

These groups describe the implementation. See [verification](#verification) for the results and scope of compatibility tests.

<details open>
<summary><strong>🔌 Protocol, Networking & Security</strong></summary>

- **Java Edition 26.3 (protocol 777)** — server list ping, encryption, compression, registries and tags.
- **Bedrock Edition (protocols 2225 and 2259)** — multi-version negotiation, sub-chunk requests and blob caching.
- **Transports** — Bedrock **NetherNet** (default) & **RakNet** UDP, plus isolated `nethernet-loopback` lab profile ([NETHERNET.md](crates/composter-server/NETHERNET.md))
- **Authentication** — Online mode by default (Mojang session auth & Xbox Live auth), offline mode, whitelist, IP connection limits
- **Proxy & RCON** — VelocityMC Modern Forwarding (HMAC-SHA256 `velocity:player_info`), Source RCON (`[rcon]`)
- **Java Secure Chat** — Optional pinned local Minecraft Services public keys & signed chat relay
- **Retail client verification** — end-to-end walkthroughs for all target versions remain open.

</details>

<details open>
<summary><strong>🌍 World, Terrain & Persistence</strong></summary>

- **Procedural world generation** — seed-dependent terrain for the Overworld, Nether and End.
- **Structures** — villages, strongholds, fortresses, ocean monuments, mansions, trial chambers and shipwrecks. Set `[world].vanilla_jar` to use local vanilla structure templates.
- **Anvil persistence** — `level.dat`, region files, entities, block entities, player data, stats, advancements, scheduled ticks and command queues.
- **Multi-World Support** — Overworld, Nether, End, plus dynamic plugin-created worlds via `Server.createWorld(WorldCreator)`
- **World systems** — lighting, weather, lightning, world borders, portals and spawn protection.

</details>

<details open>
<summary><strong>🎮 Gameplay, Redstone, Entities & Commands</strong></summary>

- **Block mining and interactions** — tool-dependent mining loot and right-click block interactions.
- **Redstone and pistons** — dust, torches, repeaters, comparators, observers, daylight detectors, hoppers, droppers, dispensers and animated piston movement and pushing.
- **Crafting and workstations** — survival crafting on both editions, furnaces, smokers, blast furnaces, brewing stands, enchanting tables, anvils, grindstones, cartography tables, stonecutters and smithing tables.
- **Mobs, AI and bosses** — natural spawning, pathfinding, villager trading, raids, vehicles, taming, the End dragon fight, the Warden and the Wither.
- **Cross-Edition Skins** — Java textures forwarded to Bedrock; Bedrock skin/cape sync; opt-in MineSkin signing (`[bedrock] sign_skins = true`) for Bedrock-to-Java display
- **Commands, game rules and datapacks** — datapack functions, tags and loot tables, along with advancements and stats.

</details>

<details open>
<summary><strong>🧩 Spigot / Bukkit Plugin Bridge</strong></summary>

- **Embedded Java 25 JVM** — Runs in-process via JNI on the Rust tick thread (`composter-bukkit` + `bridge/`)
- **Public Bukkit API** — see the [bridge guide](bridge/README.md) for implementation coverage and setup.
- **Core Subsystems** — Plugin lifecycle, commands, permissions, scheduler, inventories/GUIs, PDC, scoreboards, boss bars, structure generation hooks, and multi-world
- **External plugin compatibility** — see [verification](#verification) for the plugins and behaviors exercised.
- **NMS / Paper APIs** *(Out of Scope)* — `net.minecraft.*`, `org.bukkit.craftbukkit.*`, ProtocolLib, and Paper-exclusive APIs are intentionally unsupported

</details>

---

## ⚙️ Configuration at a glance

| Setting | What it controls |
| --- | --- |
| `bind`, `online_mode` | Java listener and default authentication mode |
| `[bedrock]` | Bedrock listener, `nethernet` or `raknet`, and skin signing |
| `[world]` | Save directory, seed, generator and local vanilla template JAR |
| `[plugins]` | Java installation, bridge JAR, and plugin directory |
| `[velocity]`, `[rcon]` | Optional forwarding and remote console; both disabled by default |

For local development, run `cargo test --locked --workspace` after preparing the reference inputs. Run bridge unit tests separately with `mvn -B -f bridge/pom.xml test`.

---

<a id="architecture"></a>

## 🏗️ Architecture

All world and gameplay state is owned exclusively by a single **tick thread** (which also acts as the Bukkit main thread), while network I/O runs asynchronously on **Tokio** and communicates via bounded channels (`ClientAction` / `ViewUpdate`).

```mermaid
flowchart LR
    Java["Java Edition"] -->|TCP| J["composter-java"]
    Bedrock["Bedrock Edition"] -->|NetherNet / RakNet| B["composter-bedrock"]
    J --> Core["composter-core / tick thread"]
    B --> Core
    Core --> World["Worldgen / Anvil"]
    Core -->|JNI| JVM["Java 25 / Bukkit bridge"]
    JVM --> Plugins["Bukkit plugins"]
```

<details>
<summary><strong>Workspace Crates (16 Rust Crates + Java Bridge + xtask)</strong></summary>

| Crate / Directory | Responsibility |
| :--- | :--- |
| `composter-server` | Server binary, `server.toml`, console, multi-world, and RCON |
| `composter-core` | Edition-agnostic game state, tick loop, gameplay systems, session/extension traits |
| `composter-java` / `composter-java-protocol` | Java `26.3` (`777`) frontend, auth, encryption, compression, packet codecs, generated tables |
| `composter-bedrock` / `composter-bedrock-protocol` | Bedrock `2225`/`2259` frontend, packet codecs, Geyser-based block/biome/item mappings |
| `composter-nethernet` / `composter-raknet` | Bedrock NetherNet (WebRTC/ICE/DTLS + TCP signaling) and RakNet UDP transports |
| `composter-world` / `composter-worldgen` / `composter-anvil` | Chunk storage, vanilla-oriented terrain & structure generation, Anvil persistence |
| `composter-blocks` / `composter-data` / `composter-nbt` / `composter-skins` | Block/item/entity tables, NBT codec, skin cache & MineSkin client |
| `composter-bukkit` + `bridge/` | Embedded Java 25 JVM host (JNI) and Java-side Spigot/Bukkit API bridge |
| `xtask/` | Codegen (`gen`, `gen-bedrock`, `gen-data`), Anvil checks, and bridge build automation |

</details>

---

<a id="verification"></a>

## 🧪 What has been tested

These results are tied to their test builds and scenarios, not to every checkout.

| Area | Observed result | What it does not prove |
| --- | --- | --- |
| Integrated candidate | 58 focused Rust tests and 436 Bukkit bridge tests passed; 58 locally generated files matched the comparison hashes | A full test run of that candidate |
| Mixed-edition load | A 30-minute loopback run with 20 protocol bots sustained 20 TPS on an earlier build | Retail client sign-in, internet latency, or production capacity |
| World persistence | An official Java 26.3 server opened a tested Anvil export; a flat-world round trip and a monument sample were checked | All seeds, dimensions, or save contents |
| External plugins | Multiverse flat-world reopen, WorldGuard region protection, and Chunky creation/save/reopen of nine chunks passed isolated runs | Full compatibility with any of these plugins; WorldEdit editing, EssentialsX and LuckPerms acceptance still have gaps |

Full retail-client walkthroughs for all three target versions, the external plugin acceptance suite, and endurance acceptance remain open. For repeatable local checks, see [Public tests and optional comparisons](PUBLIC_BUILD.md#public-tests-and-optional-comparisons).

### 📊 Earlier Development Measurements

These figures come from earlier development builds. They are separate from the integrated candidate and current source checkout.

| Metric | Verified Result | Scope / Notes |
| :--- | :--- | :--- |
| **30-Min Mixed-Edition Benchmark** | **20.000 TPS** · **1.592 ms** mean MSPT · **2.596 ms** p99 | 10 Java + 10 Bedrock bots, view distance 10, loopback flat world |
| **Rust Workspace Tests** | **4,159 passed** / 0 failed | 85 suites (`nethernet-interop` enabled), `0` Clippy warnings |
| **Bukkit Bridge Tests** | **426 passed** / 0 failed | 46 Maven JUnit classes on JDK 25 |
| **Mining Loot Parity** | **205,760 / 205,760 (100%)** | All 1,286 blocks × 5 tools × 32 seeds vs. vanilla `26.3` |
| **Command Syntax Parity** | **1,697 / 1,701 (99.76%)** | All 92 command roots vs. vanilla Brigadier parser (`0` unclassified diffs) |
| **Worldgen Block Parity** | **99.88%** OW · **99.86%** Nether · **100%** End | Deterministic block match across 3 seeds × 3 dimensions |

---

## 📜 Data, privacy, and contributions

- Bedrock-to-Java MineSkin signing is disabled by default. If enabled, eligible Bedrock skin images are sent to MineSkin. Leave it off if skin images must stay local.
- Do not commit local reference inputs, generated outputs, worlds, logs, or credentials. See [Contributing](CONTRIBUTING.md) and [private security reporting](SECURITY.md).
- See the [Rust license](LICENSE), the [Bukkit bridge license](bridge/LICENSE), and the [Geyser asset attribution](crates/composter-bedrock/src/skin_geometry/SOURCE.md). These notices do not grant rights to redistribute Minecraft material.
- Composter is an independent project and is not affiliated with or endorsed by Mojang or Microsoft.

[Optional Java compatibility gateway and tested client protocols](docs/java-gateway.md)
