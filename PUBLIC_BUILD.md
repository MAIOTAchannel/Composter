# Local reference and build preparation

This is a source-only repository. No official game JARs, generated game tables, previous Git history, old CI artifacts, or binary releases are included. The generated files below stay on your computer and must not be committed.

## 1. Prepare local inputs

- Install Rust/Cargo, Python 3.12 or later, Git, and JDK 25. Point the local Java tooling at JDK 25, using the repository-local `.tools/jdk-25` layout expected by `xtask`.
- Obtain Minecraft Java 26.3 from the [official download](https://www.minecraft.net/en-us/download/server) and place it at `.tools/server/server.jar`. The local preparation script checks the exact bundle hash.
- Obtain [Vineflower 1.12.0](https://github.com/Vineflower/vineflower/releases/tag/1.12.0) from its official release or the [Maven Central artifact](https://repo.maven.apache.org/maven2/org/vineflower/vineflower/1.12.0/vineflower-1.12.0.jar). Store it as `.tools/vineflower-1.12.0.jar`. The script checks its hash and uses it to read only the small subset of Java reference classes the generators require. Keep these local; do not commit, package, or redistribute them. Use the inputs only where permitted by the applicable terms.
- Obtain the Bedrock generator inputs locally from these upstream repositories. The revisions listed here were used for staging tests; do not vendor the inputs in this checkout:
  - `.reference/bedrock/dragonfly`: [Dragonfly](https://github.com/df-mc/dragonfly) `0f9a3a5736267db60bf46e92d408f81be1de9a64`.
  - `.reference/bedrock/mappings`: [Geyser mappings](https://github.com/GeyserMC/mappings) `6e7d6c55736f8363535434d02b0391f202e9b399`.
  - `.reference/bedrock/bedrock-protocol-docs`: [Mojang protocol docs](https://github.com/Mojang/bedrock-protocol-docs) `de976b32e73716e1f20e5201ee99b134aba0d383`; the `v1.26.70` tag is also required.

## 2. Generate and check locally

~~~sh
python -I tools/prepare_java_reference.py
python -I tools/prepare_reference_data.py
cargo build --locked -p composter-server
~~~

The first command prepares a fresh Java reference tree. If it has already been prepared, start from the second command. The local tools do not accept the Minecraft EULA or start a persistent game server for you.

Keep `.reference/`, `.tools/`, `target/`, and all generated outputs out of commits; the ignore rules are included for this purpose. The generators do not publish any inputs or output. The command-data-only step is also available as `python tools/prepare_command_data.py --reference <reference directory> --jar <inner jar>`.

The Bukkit Bridge is source-only and its JAR/dependencies are fetched or built locally using Maven and JDK 25. The license and notice for the bridge are separate from those of the Rust code.

## Public tests and optional comparisons

After preparing local build inputs, run the default suite with
`cargo test --locked --workspace`. Some comparative tests intentionally
require local files that are not present in this source tree. They are
marked ignored rather than accidentally failing to compile or returning a
false pass. Run an individual comparison with `cargo test -p <crate>
<test_name> -- --ignored`, after supplying the fixture printed by the
test. No fixture from a private checkout should be committed as a build fix.

## Preparing a source release

- Recheck the independent build on each supported platform and confirm any limitations for tests that use private fixtures.
- Verify source provenance and redistribution rights before publication. Keep the Geyser attribution and other existing notices.
- Keep distribution, Actions artifacts containing compiled datasets, and Pages disabled until separately approved. Do not upload generated data to this repository.

1. Select a reviewed commit on main. Check the full tree for local inputs, credentials and generated files. Record the exact commit, tests run, supported clients and known limitations.
2. Create a draft GitHub release for that commit using a new version tag such as `v0.1.0`. Mark preview builds as pre-releases. Generate notes from merged pull requests and add direct commits and migration instructions manually.
3. Review the tag target, notes and source contents before publishing. Version tags cannot be moved or deleted under the current rules. Published release assets are immutable. Use a new version for corrections.
4. Verify the published source archive against the selected commit and repeat the documented build from a clean directory.

The root-only checker in `tools/check_public_snapshot.py` is for the original import. It does not validate subsequent releases.
