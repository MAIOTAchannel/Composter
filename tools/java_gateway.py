"""Prepare a new loopback-only Velocity gateway for Composter (Python 3.12+)."""
import hashlib
import secrets
import sys
import urllib.request
import zipfile
from pathlib import Path

ARTIFACTS = {
    "velocity.jar": (
        "https://fill-data.papermc.io/v1/objects/b42e65870c967e066c4ec464fcebfa115658facb676e0cce6077116b094e0b78/velocity-4.4.1-1.jar",
        "b42e65870c967e066c4ec464fcebfa115658facb676e0cce6077116b094e0b78",
    ),
    "plugins/ViaVersion.jar": (
        "https://cdn.modrinth.com/data/P1OZGk5p/versions/kKCCUxhD/ViaVersion-5.13.2.jar",
        "0d296ca31012ebe50d35c34a218be10291d1f670c7ae2b63a5adcb817fdb2607b0a6e3a880c6c7da3ce59e6ebfae5e8fc0649a0e5a8953046ecba3a4e1da0db2",
    ),
    "plugins/ViaBackwards.jar": (
        "https://cdn.modrinth.com/data/NpvuJQoq/versions/dEwi3U1a/ViaBackwards-5.13.2.jar",
        "6ac2e023ece0e9b2d4a5400fe2ca48a899a5049b5a446e2bdcc0b4e3b9d5f7167b47e546f5ca755e54dbb3ae1265ecf85f75350c5da915bd7ff38fde3749c33b",
    ),
}


def download(root):
    for name, (url, digest) in ARTIFACTS.items():
        req = urllib.request.Request(url, headers={"User-Agent": "Composter/1 (https://github.com/MAIOTAchannel/Composter)"})
        with urllib.request.urlopen(req, timeout=90) as response:
            data = response.read()
        algorithm = hashlib.sha256 if len(digest) == 64 else hashlib.sha512
        if algorithm(data).hexdigest() != digest:
            raise ValueError(f"Checksum mismatch for {name}")
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as output:
            output.write(data)


def protocols():
    rows = Path(__file__).with_name("java_versions.tsv").read_text().splitlines()
    return {v: int(n) for v, n in (row.split() for row in rows)}


def configure(root):
    minimum = next(reversed(protocols()))
    with zipfile.ZipFile(root / "velocity.jar") as jar:
        config = jar.read("default-velocity.toml").decode()
    config = config.replace("0.0.0.0:25565", "127.0.0.1:25565").replace('"NONE"', '"MODERN"')
    config = config[:config.index("[servers]")] + """[servers]
composter = "127.0.0.1:25566"
try = ["composter"]

[forced-hosts]

""" + config[config.index("[advanced]"):]
    (root / "velocity.toml").write_text(config)
    (root / "forwarding.secret").write_text(secrets.token_hex(32))
    via = root / "plugins/viaversion"
    via.mkdir(exist_ok=True)
    (via / "config.yml").write_text(f"""velocity-servers:
  composter: 777
velocity-ping-interval: -1
block-versions: ["<{minimum}", ">26.3"]
""")
    backend = root / "backend"
    backend.mkdir()
    (backend / "server.toml").write_text("""bind = "127.0.0.1:25566"
online_mode = false
[java]
registry_fallback_file = "registry-777.bin"
[velocity]
enabled = true
secret_file = "../forwarding.secret"
[bedrock]
enabled = false
[plugins]
enabled = false
""")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: python tools/java_gateway.py NEW_DIRECTORY")
    root = Path(sys.argv[1])
    root.mkdir(mode=0o700)
    download(root)
    configure(root)
    print("Supply backend/registry-777.bin before starting Composter. See docs/java-gateway.md.")
