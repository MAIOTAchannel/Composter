# Changelog

## Unreleased

## [0.1.1](https://github.com/MAIOTAchannel/Composter/releases/tag/v0.1.1) — 2026-12-17 · Preview

- Updated the optional Spigot 26.3 bridge to Maven Resolver 2.0.27 and provider 3.10.3. Plugin libraries now resolve without the removed service locator. Packaging refreshes runtime JARs to prevent mixing old and new dependencies.
- Rebuild the bridge from this tag and replace its JAR and libs together. The standalone server archives do not bundle the bridge. See [bridge setup](bridge/README.md).
- Removed player identifiers from failed Anvil player-read diagnostics. Command-order generation no longer waits on unrelated world chunks.

- Added automated checks, release packaging, security analysis and weekly dependency updates.
- Added bilingual installation guides, a discussion area and feature requests.

## [0.1.0](https://github.com/MAIOTAchannel/Composter/releases/tag/v0.1.0) — 2026-12-16 · Preview

- First Windows x64 and Linux x86_64 archives with SHA-256 checksums.
- Java 26.3 and Bedrock 1.26.60 / 1.26.70 support targets. Both builds returned Java status and Bedrock NetherNet join metadata and stopped cleanly.
- Use a new test world. Authenticated gameplay, plugin compatibility and vanilla structures were not tested as part of this release. The optional Bukkit bridge and official game JAR are separate.
- This preview predates the automated build workflow. See the [release notes](https://github.com/MAIOTAchannel/Composter/releases/tag/v0.1.0) for build details.
