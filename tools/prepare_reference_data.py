"""Prepare ignored Java/Bedrock reference tables for a local Composter build.

No download, publication, EULA acceptance, or overwrite of Git-tracked data is performed.
The reference inputs must already be available in the documented local directories.
"""

import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
REF = ROOT / ".reference/java-26.3"
BEDROCK = ROOT / ".reference/bedrock"
TOOLS = ROOT / ".tools/server"
JAR = TOOLS / "ex/META-INF/versions/26.3/server-26.3.jar"
DATA = ROOT / "crates/composter-data/data"
WORLD_DATA = ROOT / "crates/composter-worldgen/data"
BEDROCK_DATA = ROOT / "crates/composter-bedrock-protocol/data"
PLACEMENT = ROOT / "crates/composter-blocks/data"
GENERATED = ROOT / "crates/composter-java-protocol/src/generated"
HELP = ROOT / "crates/composter-core/src/game/commands/help-order.tsv"
ALCHEMY = ROOT / "crates/composter-data/src/alchemy_data.rs"
SOUND = ROOT / "crates/composter-bedrock/src/sound_map.rs"
SCRIPTS = ROOT / "docs/parity/game"
NATIVE = ROOT / "docs/parity/native.py"
BASE_SHA = "d052f14d7a173734fba553711e5b570162e2f2a313267ee31a21b975a679be64"
INNER_SHA = "a362163eec5d1612d520772bc16e5b39c09e3b234fdc045f56bf544284ee8ae6"


def run(*args, env=None):
    subprocess.run(args, cwd=ROOT, check=True, env=env)


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    required = (
        REF / "reports/commands.json",
        REF / "reports/registries.json",
        REF / "reports/blocks.json",
        REF / "src/net/minecraft/world/item/trading/VillagerTrades.java",
        REF / "data/minecraft/worldgen/biome",
        BEDROCK / "dragonfly/server/world/vanilla_items.nbt",
        BEDROCK / "mappings/blocks.nbt",
        TOOLS / "server.jar",
        JAR,
    )
    for path in required:
        if not path.exists():
            raise SystemExit(f"Missing local reference input: {path.relative_to(ROOT)}")
    if sha256(TOOLS / "server.jar") != BASE_SHA or sha256(JAR) != INNER_SHA:
        raise SystemExit("Use the official Java 26.3 server bundle and its matching inner JAR.")

    for folder in (DATA, WORLD_DATA, BEDROCK_DATA, PLACEMENT, GENERATED):
        if not folder.resolve().is_relative_to(ROOT):
            raise SystemExit(f"Refusing generated output outside the checkout: {folder}")
        folder.mkdir(parents=True, exist_ok=True)
    tracked = subprocess.check_output(
        ["git", "ls-files", "--", *(str(p.relative_to(ROOT)) for p in (
            DATA, WORLD_DATA, BEDROCK_DATA, PLACEMENT, GENERATED, HELP, ALCHEMY, SOUND
        ))], cwd=ROOT, text=True
    )
    if tracked.strip():
        raise SystemExit("Refusing to write tables in a checkout that tracks generated data.")

    run(sys.executable, "-I", str(ROOT / "tools/prepare_command_data.py"),
        "--reference", str(REF), "--jar", str(JAR))
    for step in ("gen", "gen-data", "gen-entity-data", "gen-bedrock"):
        run("cargo", "xtask", step)
    run("cargo", "xtask", "gen-worldgen", str(REF))
    run(sys.executable, "-I", str(SCRIPTS / "gen_biome_spawns.py"),
        str(REF / "data/minecraft/worldgen/biome"), str(DATA / "biome_spawns.tsv"),
        str(DATA / "biome_creature_chance.tsv"))
    run(sys.executable, "-I", str(SCRIPTS / "gen_trial_spawner_configs.py"))
    run(sys.executable, "-I", str(SCRIPTS / "gen_alchemy.py"), str(REF),
        str(ALCHEMY))
    run(sys.executable, "-I", str(ROOT / "docs/parity/network/gen_sound_map.py"))
    run(sys.executable, "-I", str(SCRIPTS / "gen_villager_trades.py"),
        str(REF / "src/net/minecraft"), str(REF / "reports/registries.json"),
        str(DATA / "villager_trades.tsv"))
    for program, dst in (
        ("MapColors", DATA),
        ("MobFacts", DATA / "mob_facts.tsv"),
        ("PlacementFacts", PLACEMENT / "placement_facts.tsv"),
    ):
        run(sys.executable, "-I", str(NATIVE), str(ROOT / f"xtask/java/{program}.java"), str(dst))
    with tempfile.TemporaryDirectory(prefix="composter-local-prepare-") as scratch:
        scratch = Path(scratch)
        cases = scratch / "empty-cases.tsv"
        cases.write_text("# no scenarios; record the locally registered command order\n", encoding="utf8")
        run(sys.executable, "-I", str(NATIVE), str(SCRIPTS / "EntityOracle.java"),
            "@world", str(cases), str(scratch / "scenario-output.tsv"),
            env={**os.environ, "COMPOSTER_COMMAND_ORDER_OUT": str(HELP)})
        run("cargo", "xtask", "dump-recipe-book", str(scratch / "recipes"), str(DATA / "recipe_book.bin"))
    bridge_resources = ROOT / "bridge/src/main/resources"
    if not bridge_resources.resolve().is_relative_to(ROOT):
        raise SystemExit("Bridge resources directory resolves outside the checkout.")
    bridge_resources.mkdir(parents=True, exist_ok=True)
    run(sys.executable, "-I", str(ROOT / "bridge/gen/gen_resources.py"))
    run(sys.executable, "-I", str(ROOT / "bridge/gen/gen_registry_facts.py"))
    run(sys.executable, "-I", str(NATIVE), str(ROOT / "xtask/java/DumpBlockData.java"),
        str(bridge_resources / "composter-block-facts.tsv"))
    print("Local reference tables prepared. Do not track or distribute them.")


if __name__ == "__main__":
    main()
