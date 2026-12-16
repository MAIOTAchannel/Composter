"""Build local Java 26.3 reference inputs from an official bundle; never upload."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
REF = ROOT / ".reference/java-26.3"
TOOLS = ROOT / ".tools"
JAR = TOOLS / "server/server.jar"
DECOMPILER = TOOLS / "vineflower-1.12.0.jar"
SERVER_SHA = "d052f14d7a173734fba553711e5b570162e2f2a313267ee31a21b975a679be64"
VINEFLOWER_SHA = "1dfcfe974395734fa467ce620661c7623d05ba83670de0529b1fbd63ff548b9d"
CLASSES = (
    "net/minecraft/core/particles/ParticleTypes",
    "net/minecraft/core/registries/Registries",
    "net/minecraft/resources/RegistryDataLoader",
    "net/minecraft/world/effect/MobEffects",
    "net/minecraft/world/item/alchemy/Potions",
    "net/minecraft/world/item/trading/VillagerTrades",
    "net/minecraft/data/tags/VillagerTradesTagsProvider",
    "net/minecraft/world/level/storage/loot/providers/number/ints/ContextIntProviders",
)
INNER = "META-INF/versions/26.3/server-26.3.jar"


def verify(path, expected):
    if not path.is_file():
        raise SystemExit(f"Supply {path.relative_to(ROOT)} first.")
    with path.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != expected:
            raise SystemExit(f"SHA-256 mismatch: {path.relative_to(ROOT)}")


def main():
    for folder in (TOOLS / "server", REF, *(REF / name for name in ("data", "reports", "src", "dump"))):
        if not folder.resolve().is_relative_to(ROOT):
            raise SystemExit(f"Refusing output outside the checkout: {folder}")
    verify(JAR, SERVER_SHA)
    verify(DECOMPILER, VINEFLOWER_SHA)
    dirs = ("data", "reports", "src", "dump")
    if (REF / "version.json").exists() or (REF / "version.json").is_symlink():
        raise SystemExit("Use a fresh Java reference directory.")
    tracked = subprocess.check_output(
        ["git", "ls-files", "--", ".reference/java-26.3", ".tools/server/ex"],
        cwd=ROOT, text=True,
    )
    if tracked.strip() or (TOOLS / "server/ex").exists() or any((REF / name).exists() for name in dirs):
        raise SystemExit("Use a clean checkout without an existing Java reference tree.")
    ref_stage = REF.parent
    ref_stage.mkdir(parents=True, exist_ok=True)

    exe = "java.exe" if os.name == "nt" else "java"
    java = TOOLS / "jdk-25/bin" / exe
    if not java.is_file():
        home = os.environ.get("JAVA_HOME")
        java = Path(home) / "bin" / exe if home else exe
    with tempfile.TemporaryDirectory(prefix="prepare-java-", dir=ref_stage) as temp:
        scratch = Path(temp)
        report_dir = scratch / "generated"
        subprocess.run(
            [java, "-DbundlerMainClass=net.minecraft.data.Main", "-jar", JAR,
             "--server", "--reports", "--output", report_dir],
            cwd=scratch, check=True,
        )
        inner = scratch / "server-inner.jar"
        with zipfile.ZipFile(JAR) as archive, archive.open(INNER) as data, inner.open("wb") as out:
            shutil.copyfileobj(data, out)
        with zipfile.ZipFile(inner) as archive:
            archive.extract("version.json", scratch / "inner-meta")
        subset = scratch / "needed-sources.zip"
        subprocess.run(
            [java, "-Xmx2g", "-jar", DECOMPILER, "--file", "--skip-extra-files=1",
             "--thread-count=2", "--log-level=warn",
             *(f"--only={name}" for name in CLASSES), inner, subset],
            cwd=scratch, check=True,
        )
        with zipfile.ZipFile(subset) as archive:
            for name in CLASSES:
                path = name + ".java"
                archive.extract(path, scratch / "src")
        REF.mkdir(exist_ok=True)
        for name in ("data", "reports"):
            shutil.move(report_dir / name, REF / name)
        shutil.move(scratch / "src", REF / "src")
        shutil.move(scratch / "inner-meta/version.json", REF / "version.json")

    subprocess.run(["cargo", "xtask", "dump"], cwd=ROOT, check=True,
                   env={**os.environ, "COMPOSTER_SERVER_JAR": str(JAR)})
    print("Java 26.3 reference inputs prepared locally. Do not commit or distribute them.")


if __name__ == "__main__":
    main()
