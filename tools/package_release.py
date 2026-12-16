"""Assemble a native Composter package from an explicit file list."""

import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
DOCUMENTS = (
    "LICENSE", "README.md", "README.ja.md", "PUBLIC_BUILD.md", "SECURITY.md",
    "docs/third-party-rust.tsv",
    "crates/composter-bedrock/src/skin_geometry/LICENSE-Geyser.txt",
    "crates/composter-bedrock/src/skin_geometry/SOURCE.md",
)
NOTICE = re.compile(r"LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT|AUTHORS|UNLICENSE", re.I)
# Audited MIT OR Apache-2.0 packages with no license file in the crate.
APACHE = {
    "is-0.12.1", "jni-0.22.4", "jni-macros-0.22.4", "jni-sys-macros-0.4.1",
    "str0m-aws-lc-rs-0.7.0", "str0m-proto-0.8.0",
}


def output(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True, encoding="utf8").strip()


def copy_notices(dest):
    sysroot = Path(output("rustc", "--print", "sysroot"))
    rust = sysroot / "share/doc/rust"
    shutil.copytree(rust / "licenses", dest / "rust/licenses")
    shutil.copyfile(rust / "COPYRIGHT-library.html", dest / "rust/COPYRIGHT-library.html")

    tree = output("cargo", "tree", "--locked", "--offline", "-p", "composter-server",
                  "--edges", "normal,build", "--prefix", "none", "--format", "{p}")
    home = Path(os.getenv("CARGO_HOME", Path.home() / ".cargo"))
    registry = home / "registry/src"
    for line in sorted(set(tree.splitlines())):
        name, version = line.split()[:2]
        if name.startswith("composter-"):
            continue
        dep = f"{name}-{version.removeprefix('v')}"
        folder = dest / dep
        if folder.exists():
            continue
        [source] = registry.glob(f"index.crates.io-*/{dep}")
        folder.mkdir()
        for path in source.iterdir():
            if NOTICE.match(path.name):
                if path.is_dir():
                    shutil.copytree(path, folder / path.name)
                else:
                    shutil.copyfile(path, folder / path.name)
        if dep in APACHE:
            shutil.copyfile(rust / "licenses/Apache-2.0.txt", folder / "LICENSE-APACHE")
        if not any(folder.iterdir()):
            raise SystemExit(f"Review missing notices for {dep}")


def package(binary, platform, version, out):
    windows = platform == "windows"
    name = f"composter-{version}-{platform}-x86_64"
    launch = r".\composter-server.exe" if windows else "./composter-server"
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as scratch:
        stage = Path(scratch) / name
        stage.mkdir()
        shutil.copyfile(binary, stage / binary.name)
        for source in DOCUMENTS:
            shutil.copy(ROOT / source, stage)
        copy_notices(stage / "third-party")
        (stage / "START-HERE.txt").write_text(
            f"Composter v{version} | {platform} x86_64\n"
            "Extract to a writable directory. Run in a terminal there.\n"
            "書き込み可能なフォルダーに展開し、そこで次を実行してください。\n\n"
            f"    {launch}\n\n"
            "Use a disposable test world. Keep online authentication enabled.\n"
            "Type stop to save and exit. 保存して終了するには stop と入力してください。\n"
            "Generated tables are embedded. No server JAR or Bukkit bridge is included.\n"
            "生成テーブルは組み込み済みです。公式JARとBukkitブリッジは同梱していません。\n",
            encoding="utf8",
        )
        files = sorted(p for p in stage.rglob("*") if p.is_file())
        for path in files:
            if path.suffix.lower() in {".der", ".key", ".jar", ".pdb", ".toml", ".bin"}:
                raise SystemExit(f"Unexpected package file: {path}")
        if windows:
            archive = out / f"{name}.zip"
            with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as bundle:
                for path in files:
                    bundle.write(path, path.relative_to(scratch))
        else:
            archive = out / f"{name}.tar.gz"
            with tarfile.open(archive, "w:gz") as bundle:
                for path in files:
                    info = bundle.gettarinfo(str(path), path.relative_to(scratch).as_posix())
                    info.uid = info.gid = 0
                    info.uname = info.gname = "root"
                    info.mode = 0o755 if path == stage / binary.name else 0o644
                    with path.open("rb") as stream:
                        bundle.addfile(info, stream)
    with archive.open("rb") as stream:
        print(hashlib.file_digest(stream, "sha256").hexdigest(), archive.name)


if __name__ == "__main__":
    manifest = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf8"))
    version = manifest["workspace"]["package"]["version"]
    windows = os.name == "nt"
    binary = ROOT / "target/release" / ("composter-server.exe" if windows else "composter-server")
    package(binary, "windows" if windows else "linux", version, ROOT / "target/dist")
