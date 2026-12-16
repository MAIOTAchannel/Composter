# Isolated NetherNet profile for composter-server

This optional **Bedrock-only** mode runs a single signaling listener at
`127.0.0.1`, with per-peer loopback UDP for ICE/DTLS. It is not the normal
dual Java/RakNet server. It does not start Java, RakNet, RCON, Velocity,
plugins, skin bridging or network key discovery. There is no fallback to
another transport or offline authentication on error. It is for controlled
local interoperability work, not LAN/public deployment or proof of support
by a retail client or account service.

## Build and configure

1. From the workspace, run `cargo build --locked -p composter-server --features nethernet`.
   A plain build refuses `nethernet-loopback`. Compiling the feature alone
   changes no transport defaults.
2. Create a **new private local working directory**, outside source control
   and separate from existing servers/worlds. Protect the working directory
   and `server.toml` from other users. In it create `nethernet-keys/`.
   Put an operator-controlled P-384 PKCS#8 private key (unencrypted DER)
   and the independently obtained, trusted RSA SPKI **public** signing keys
   (DER, at least 2048 bits) there. Never use the repository test keys as
   real trust anchors. Do not paste keys or tokens into TOML or logs.
   - Names are `key-*.der` basenames only (ASCII letters, digits, dot,
     hyphen or underscore; 128 bytes max). Regular files only, 1–16384 bytes.
     No symlinks or Windows reparse points.
   - Unix: current user owner, mode 0700 on the directory, 0600 on files,
     no hard links. Windows: use a fixed local drive, current account as
     owner, private DACL allowing only the account and optionally SYSTEM
     and local Administrators. Apply restrictions to the directory **and**
     each file; remove broad inherited grants before placing keys.
3. Before launching, write `server.toml` in that directory. Replace the
   illustrative values with your agreed local profile. The IDP domain and
   operator domain are DNS names. The issuer, audience and key ID are exact
   expected token values, not discovery URLs. Use unique key IDs and a
   nonempty list of unique nonzero decimal XUID strings (u64, no padding).

```toml
bind = "127.0.0.1:0" # required loopback setting; Java is not started
online_mode = true
game_mode = "survival"

[world]
generator = "flat"

[plugins]
enabled = false

[bedrock]
enabled = true
transport = "nethernet-loopback"
bind = "127.0.0.1:0" # select an ephemeral TCP signaling port
online_mode = true
sign_skins = false

[bedrock.nethernet]
operator_domain = "host.example.invalid"
operator_pkcs8_file = "key-operator.der"
idp_domain = "idp.example.invalid"
level = "Private lab"
audience = "urn:example:local"
allowed_xuids = ["12345"]

[[bedrock.nethernet.trusted_keys]]
kid = "local-1"
issuer = "https://idp.example.invalid/"
rsa_spki_file = "key-auth.der"
```

4. Run the built `target/debug/composter-server` (Windows: `composter-server.exe`)
   by absolute path **from the prepared working directory**. Do not launch
   without the file: a missing config creates the normal RakNet defaults.
   Check for `java=disabled`, `transport=NethernetLoopback` and the actual
   `bedrock=Some(127.0.0.1:PORT)` address. Direct loopback `GET /v1/join`
   advertises the level and player count; the signed exchange is described
   in [the transport notes](../composter-nethernet/README.md). Type `stop` to exit.
   Rotate keys by stopping and restarting; no runtime reload or trust on
   first use. Invalid settings or key material fail before any world opens.
   A port collision happens later, stops the core and fails startup.

The token must verify under a pinned key, issuer and audience; verified
XUID admission is additional to authentication. There are no legacy
certificate-chain anchors. The signed signaling identity must survive
Bedrock login unchanged. The operator-signed answer is not an official
service credential. Do not expose or forward this listener.

## Local checks

```text
cargo test --locked -p composter-server --bin composter-server
cargo test --locked -p composter-server --features nethernet-interop --bin composter-server --test nethernet_entry -- --test-threads=1
cargo test --locked -p composter-bedrock --features nethernet-interop --test nethernet_interop
```

The process fixture uses fresh temporary directories, synthetic signed
tokens and a generated operator key. It checks preflight failures, private
permissions, bind rollback, refusal before admission, authenticated
spawn/chunk/chat and console shutdown. On Windows it uses `whoami` and
`icacls` only for the temporary fixture. These tests do not exercise
commercial sign-in or an independent retail client.
