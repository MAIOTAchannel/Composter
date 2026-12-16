# Composter

[日本語](README.ja.md) · [Build guide](PUBLIC_BUILD.md) · [Bukkit bridge](bridge/README.md)

Composter is a standalone Minecraft server written in Rust. Java and Bedrock clients target the same world without a separate translation proxy. An optional embedded JVM runs plugins through the public Bukkit API. The goal is to reproduce vanilla gameplay, seed-dependent world generation and Anvil saves without substituting different layouts or mechanics.

> [!IMPORTANT]
> This is a source-only release candidate, not a drop-in production replacement. Target versions are not a guarantee of full client or plugin compatibility. This repository does not bundle the official game JAR, bulk generated reference data, or executable releases.

## Compatibility targets

| Interface | Target | Connection |
| --- | --- | --- |
| Java Edition | 26.3 (protocol 777) | TCP |
| Bedrock Edition | 1.26.60 and 1.26.70 (2225 / 2259) | NetherNet by default; RakNet over UDP is also available |
| Bukkit / Spigot | Public API 26.3-R0.1-SNAPSHOT | Optional Java 25 JVM via JNI; not CraftBukkit/NMS or Paper-specific APIs |

## Quick start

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
- Start with a disposable world. Back up existing worlds before migration; type `stop` to save and exit. For plugins, follow the [bridge guide](bridge/README.md) and check the startup log to confirm each plugin loaded.

## Configuration at a glance

| Setting | What it controls |
| --- | --- |
| `bind`, `online_mode` | Java listener and default authentication mode |
| `[bedrock]` | Bedrock listener, `nethernet` or `raknet`, and skin signing |
| `[world]` | Save directory, seed, generator and local vanilla template JAR |
| `[plugins]` | Java installation, bridge JAR, and plugin directory |
| `[velocity]`, `[rcon]` | Optional forwarding and remote console; both disabled by default |

For local development, run `cargo test --locked --workspace` after preparing the reference inputs. Run bridge unit tests separately with `mvn -B -f bridge/pom.xml test`.

## Architecture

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

The Rust tick thread owns world and gameplay state. Tokio handles network I/O, with bounded channels between the protocol frontends and the core. The optional Bukkit bridge runs on the tick thread. See [NetherNet setup](crates/composter-server/NETHERNET.md) for transport details.

## What has been tested

These results are tied to their test builds and scenarios, not to every checkout.

| Area | Observed result | What it does not prove |
| --- | --- | --- |
| Integrated candidate | 58 focused Rust tests and 436 Bukkit bridge tests passed; 58 locally generated files matched the comparison hashes | A full test run of that candidate |
| Mixed-edition load | A 30-minute loopback run with 20 protocol bots sustained 20 TPS on an earlier build | Retail client sign-in, internet latency, or production capacity |
| World persistence | An official Java 26.3 server opened a tested Anvil export; a flat-world round trip and a monument sample were checked | All seeds, dimensions, or save contents |
| External plugins | Multiverse flat-world reopen, WorldGuard region protection, and Chunky creation/save/reopen of nine chunks passed isolated runs | Full compatibility with any of these plugins; WorldEdit editing, EssentialsX and LuckPerms acceptance still have gaps |

Full retail-client walkthroughs for all three target versions, the external plugin acceptance suite, and endurance acceptance remain open. For repeatable local checks, see [Public tests and optional comparisons](PUBLIC_BUILD.md#public-tests-and-optional-comparisons).

## Data, privacy, and contributions

- Bedrock-to-Java MineSkin signing is disabled by default. If enabled, eligible Bedrock skin images are sent to MineSkin. Leave it off if skin images must stay local.
- Do not commit local reference inputs, generated outputs, worlds, logs, or credentials. See [Contributing](CONTRIBUTING.md) and [private security reporting](SECURITY.md).
- See the [Rust license](LICENSE), the [Bukkit bridge license](bridge/LICENSE), and the [Geyser asset attribution](crates/composter-bedrock/src/skin_geometry/SOURCE.md). These notices do not grant rights to redistribute Minecraft material.
- Composter is an independent project and is not affiliated with or endorsed by Mojang or Microsoft.
