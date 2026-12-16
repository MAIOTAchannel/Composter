"""Fetch the pinned inputs for an isolated, disposable release checkout."""

from pathlib import Path
import shutil
import subprocess
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / ".tools"
BEDROCK = ROOT / ".reference/bedrock"
SERVER = "https://piston-data.mojang.com/v1/objects/33680f5f2ac32864d6d7cf5e56a705fdb3e05f4c/server.jar"
VINEFLOWER = "https://repo.maven.apache.org/maven2/org/vineflower/vineflower/1.12.0/vineflower-1.12.0.jar"
REVISIONS = {
    "df-mc/dragonfly": "0f9a3a5736267db60bf46e92d408f81be1de9a64",
    "GeyserMC/mappings": "6e7d6c55736f8363535434d02b0391f202e9b399",
    "Mojang/bedrock-protocol-docs": "de976b32e73716e1f20e5201ee99b134aba0d383",
}
SOUND_TAG_COMMIT = "c4d38cbcd57c2428306073643a07278142021f0f"


def download(url, path):
    # prepare_java_reference verifies both SHA-256 digests before running Java.
    with urlopen(url, timeout=120) as response, path.open("xb") as dest:
        shutil.copyfileobj(response, dest)


def checkout(repo, commit):
    path = BEDROCK / repo.split("/")[1]
    path.mkdir()

    def git(*args):
        subprocess.run(["git", *args], cwd=path, check=True)

    git("init", "--quiet")
    git("config", "core.autocrlf", "false")
    git("remote", "add", "origin", f"https://github.com/{repo}.git")
    git("fetch", "--depth=1", "--no-tags", "origin", commit)
    git("checkout", "--quiet", "--detach", commit)
    if repo == "Mojang/bedrock-protocol-docs":
        # gen_sound_map.py reads a separate revision via git show.
        git("fetch", "--depth=1", "--no-tags", "origin", SOUND_TAG_COMMIT)
        git("tag", "v1.26.70", SOUND_TAG_COMMIT)


def main():
    if TOOLS.exists() or BEDROCK.parent.exists():
        raise SystemExit("Expected a clean checkout without .tools or .reference.")
    (TOOLS / "server").mkdir(parents=True)
    BEDROCK.mkdir(parents=True)
    download(SERVER, TOOLS / "server/server.jar")
    download(VINEFLOWER, TOOLS / "vineflower-1.12.0.jar")
    for repo, commit in REVISIONS.items():
        checkout(repo, commit)


if __name__ == "__main__":
    main()
