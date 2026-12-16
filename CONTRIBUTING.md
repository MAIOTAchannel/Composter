# Contributing to Composter

Thank you for your interest in contributing to **Composter**!

## Development Prerequisites

- [Rust](https://rustup.rs/) (stable, Edition 2024)
- **JDK 25** for reference preparation and **Maven** for the Bukkit bridge
- **Python 3.12+** and the [local build inputs](PUBLIC_BUILD.md)

## Before Opening a Pull Request

Prepare the local inputs first, then run these checks:

```bash
# 1. Lint with Clippy (warnings are denied)
cargo clippy --workspace --all-targets --locked -- -D warnings

# 2. Run Rust workspace tests
cargo test --workspace --locked

# 3. If you touched bridge/ or composter-bukkit:
mvn -B -f bridge/pom.xml package
```

## Guidelines & Scope

- **Vanilla Parity First:** Internal game semantics follow **Java Edition 26.3**. When fixing gameplay or protocol behavior, include a unit/integration test or parity verification case.
- **Keep Changes Focused:** Prefer small, well-scoped PRs with clear commit messages (e.g., `fix(core): ...`, `feat(bedrock): ...`, `docs: ...`).
- **Out of Scope by Design:**
  - `net.minecraft.*` (NMS), `org.bukkit.craftbukkit.*`, ProtocolLib, and Paper-exclusive APIs are intentionally not supported.
  - Do **not** commit official Mojang `server.jar` files or extracted Mojang assets/reference dumps (`.reference/`, `.tools/`).
- **Bridge Licensing:** Code under `bridge/` implements the GPLv3 Spigot/Bukkit API and is licensed under **GPLv3**.

## Questions & Ideas

For general questions, architecture discussions, or large proposals, please start a thread in **GitHub Discussions** before opening a large PR.
