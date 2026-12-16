# NetherNet — authenticated loopback profile

This is an opt-in transport, not evidence of admission by an official client.
The default server and its RakNet listener do not start this endpoint.
An explicit [isolated server profile](../composter-server/NETHERNET.md) requires a
build with the nethernet feature and transport = "nethernet-loopback". It
runs Bedrock only, with no Java, RakNet or public listener.
The composter-bedrock feature **nethernet** exposes
**BedrockFrontend::bind_nethernet_loopback** as a separate library entry point.
Supply an online BedrockConfig bound to 127.0.0.1, a trusted AuthTrust, and
nethernet::Options with a long-lived operator-owned P-384 PKCS#8 key, expected
identity-provider domain, level name and explicit verified-player policy.
Use a static key source for offline tests. There is no baked-in trust, no key
generation on startup, no anonymous fallback, and no resolver derived from
client input. A caller that explicitly supplies a network key source controls
its own external access. Never put private keys or raw SDP in logs.

## Scope and trust boundary

* [Mojang's v1.26.70 guide, sections 4–6](https://github.com/Mojang/bedrock-protocol-docs/blob/v1.26.70/additional_docs/NetherNetOnboardingGuide.md)
  defines the capability JSON and one-shot SDP exchange. The opaque URL ID is
  not an account identifier. HTTP/1 requests are origin-form, direct loopback
  only with the exact bound IP:port as Host. No browser Origin or forwarding
  headers. No public address, HTTPS termination, proxy or STUN/TURN service.
  The 128 KiB SDP limit, 10 s HTTP timeout, 15 s setup deadline, 16 HTTP and
  16 peer slots, and per-direction byte/item queue limits bound resource use.
* Before negotiating ICE, verify the supplied token via the existing RS256
  verifier (trusted issuer, audience, time window and client SPKI), verify an
  ES384 detached JWS over canonical fingerprints and run the authorization
  callback. A single bundled application m-line, a session-level SHA-256
  fingerprint before the identity assertion and loopback UDP host candidates
  are required. Conflicting fingerprints are refused. This profile does not
  guess other signature algorithms, key encodings or identity providers.
* [str0m 0.26.0](https://docs.rs/str0m/0.26.0/str0m/) provides real ICE,
  DTLS with certificate fingerprint verification, SCTP and in-band DCEP.
  The operator signs both the answer fingerprint and a short-lived JWT
  containing its public JWK, not an official service token. A peer is only
  returned after DTLS connects and both labeled channels open with their
  prescribed delivery modes. No renegotiation, trickle exchange or media.
* The one-byte fragment countdown is checked independently of unordered
  messages. Oversized unreliable sends fail instead of fragmenting. The
  message limit defaults to 64 KiB and is capped locally at that value.
  [go-nethernet 4c06b550759d](https://github.com/df-mc/go-nethernet/blob/4c06b550759d/conn.go#L142-L153)
  and [gophertunnel 9a1b0b4](https://github.com/Sandertv/gophertunnel/blob/9a1b0b460a14a052c8900ba929db14c700f352e0/minecraft/conn.go#L842-L881)
  distinguish the game batch transport from RakNet. The adapter translates
  the codec's outer 0xfe marker; it is not sent on the DataChannel. DTLS
  encrypts data from the first frame. The normal game login still verifies
  the token and signed client data, and must match the complete identity
  proven during signaling, including account, key and authentication method.
  RakNet retains its separate encrypted challenge and response.

## Validation

Run from the workspace root:

    cargo test --locked -p composter-nethernet --tests
    cargo test --locked -p composter-bedrock --features nethernet --lib
    cargo test --locked -p composter-bedrock --features nethernet-interop --test nethernet_interop
    cargo test --locked -p composter-bedrock --features nethernet --test e2e online_login_plays_over_the_encrypted_stream

The loopback test uses two str0m endpoints, separate synthetic service,
client and operator keys, real TCP/UDP, independent JWT/JWS checks, a
RequestNetworkSettings batch, both channels and fragmented replies.
The separate frontend test uses the same loopback client and an in-memory
flat core. For every configured protocol it signs in, exchanges pack status,
reaches player spawn, receives a chunk and verifies a chat echo. It separately
checks that neither a changed session key nor invalid signed client data can
reach the world, even following a successful DTLS connection.
Negative tests cover untrusted keys, wrong proof key, expired tokens,
wrong audience, authorization, binding changes and unsupported routes.
These tests are **not** a signed-in commercial client join. Real issuer and
audience provisioning, real-client offer formats, pinning UI, gameplay on an
independent implementation and non-loopback deployment remain unverified.
