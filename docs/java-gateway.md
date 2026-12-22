# Optional Java compatibility gateway

Composter still speaks 26.3 (777) directly. This opt-in installation runs Velocity
with ViaVersion and ViaBackwards in front of a separate Composter world. The
[release table](../tools/java_versions.tsv) lists client names and protocol IDs,
newest first. Releases sharing an ID are indistinguishable on the wire. The last
entry sets the minimum protocol for new installations. Recreate the gateway
configuration to change the minimum, keeping your existing world and secret safe.

Use Python 3.12+ and Java 25. Run from the repository root:

1. Run `python tools/java_gateway.py gateway` with a **new private directory outside
   your checkout** in place of `gateway`. This downloads checksum-pinned Velocity
   4.4.1 build 1 and both Via plugins 5.13.2. Review their licenses and settings.
2. Supply your own vanilla 26.3 registry cache as `gateway/backend/registry-777.bin`.
   To capture one, use an isolated, unmodified local vanilla 26.3 test instance
   you administer, with server-ip=127.0.0.1, server-port=25567, online-mode=false
   and network-compression-threshold=-1. Run
   `python tools/probe_java_gateway.py --capture gateway/backend/registry-777.bin`
   and shut down that instance. Composter checks the cache contents at startup.
   Do not publish the cache or the forwarding secret.
3. Start your Composter executable with working directory `gateway/backend`.
   This fresh configuration disables Bedrock and Bukkit. The backend listens on
   loopback port 25566 and requires signed modern forwarding. Never expose it.
4. Run `java -jar velocity.jar` in `gateway`. Connect to 127.0.0.1:25565.
   Keep authentication enabled on the gateway for real players.

For a disposable loopback integration test only, before starting Velocity set
online-mode and force-key-authentication to false, compression-threshold to -1
and login-ratelimit to 0 in velocity.toml. Run
`python tools/probe_java_gateway.py` from the checkout to exercise all listed
handshakes through Join Game. Discard the isolated test installation afterwards.
The probe checks dimension names in the play stream. It does not validate
Mojang sign-in, rendering, movement, secure chat or feature parity. ViaBackwards
may substitute newer blocks and items.

Sources: [Mojang release manifest](https://piston-meta.mojang.com/mc/game/version_manifest_v2.json),
[ViaVersion protocol definitions](https://github.com/ViaVersion/ViaVersion/blob/master/api/src/main/java/com/viaversion/viaversion/api/protocol/version/ProtocolVersion.java).
