"""Generate the unbundled Java command-data tables from local Minecraft inputs."""

from argparse import ArgumentParser
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
GENERATOR = ROOT / "docs/parity/game/gen_command_data.py"
OUTPUT = ROOT / "crates/composter-data/data"
# SHA-256 of the inner Java 26.3 server JAR from the official server bundle.
JAVA_SERVER_SHA256 = "a362163eec5d1612d520772bc16e5b39c09e3b234fdc045f56bf544284ee8ae6"
FILES = (
    "command_tree.json",
    "loot_tables.json",
    "advancements.json",
    "particles.tsv",
    "advancement_titles.json",
    "loot_support.json",
)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--jar", type=Path, required=True)
    args = parser.parse_args()
    reference = args.reference.resolve(strict=True)
    jar = args.jar.resolve(strict=True)
    for filename in (
        "reports/commands.json",
        "reports/registries.json",
        "src/net/minecraft/core/particles/ParticleTypes.java",
    ):
        if not (reference / filename).is_file():
            parser.error(f"missing local Java 26.3 reference input: {filename}")
    if not jar.is_file() or digest(jar) != JAVA_SERVER_SHA256:
        parser.error("provide the exact inner server-26.3.jar from the official Java 26.3 bundle")
    if not zipfile.is_zipfile(jar):
        parser.error("invalid Java server JAR")
    if not OUTPUT.resolve().is_relative_to(ROOT):
        parser.error("generated data destination resolves outside this checkout")

    with tempfile.TemporaryDirectory(prefix="composter-java-tables-") as tmp:
        scratch = Path(tmp)
        subprocess.run(
            [
                sys.executable, "-I", str(GENERATOR),
                "--reference", str(reference), "--jar", str(jar),
                "--out", str(scratch),
            ],
            check=True,
        )
        if {p.name for p in scratch.iterdir()} != set(FILES):
            raise RuntimeError("generator output list did not match the declared manifest")
        OUTPUT.mkdir(parents=True, exist_ok=True)
        for name in FILES:
            destination = OUTPUT / name
            source = scratch / name
            if destination.is_symlink() or (destination.exists() and digest(destination) != digest(source)):
                raise RuntimeError(f"refusing to overwrite different generated content: {name}")
        for name in FILES:
            destination = OUTPUT / name
            if destination.exists():
                continue
            with destination.open("xb") as out, (scratch / name).open("rb") as source:
                shutil.copyfileobj(source, out)
    print(f"Generated or verified {len(FILES)} files locally. Do not add these files to Git.")


if __name__ == "__main__":
    main()
