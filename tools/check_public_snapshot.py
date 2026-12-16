"""Verify a reviewed, root-only Git snapshot. Never publishes or rewrites a repository."""
import argparse
import hashlib
import json
import re
import subprocess
from pathlib import Path, PurePosixPath

FORBIDDEN_SUFFIX = {
    ".7z", ".bin", ".class", ".db", ".dll", ".dylib", ".exe", ".gz", ".jar",
    ".jks", ".key", ".mca", ".nbt", ".p12", ".pem", ".pfx", ".so", ".sqlite",
    ".tar", ".zip", ".zlib",
}
PRIVATE_PARTS = {".reference", ".tools", ".git", "target", "logs", "run", "skin-cache", "fixtures"}
SECRET = re.compile(rb"-----BEGIN (?:[A-Z]+ )?PRIVATE KEY-----|"
                    rb"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{35,}|"
                    rb"xox[baprs]-[A-Za-z0-9-]{20,}|AKIA[A-Z0-9]{16})\b")


def git(root, *args, data=None):
    return subprocess.check_output(["git", "--no-replace-objects", "-C", str(root), *args], input=data)


def inventory(root, commit):
    files = []
    for rec in git(root, "ls-tree", "-rz", "--full-tree", commit).split(b"\0"):
        if not rec:
            continue
        info, name = rec.split(b"\t", 1)
        mode, kind, oid = info.split()
        path = name.decode("utf-8")
        p = PurePosixPath(path)
        if mode not in (b"100644", b"100755") or kind != b"blob":
            raise ValueError(f"not a regular source file: {path}")
        if (PRIVATE_PARTS.intersection(part.casefold() for part in p.parts)
                or p.suffix.casefold() in FORBIDDEN_SUFFIX
                or p.name.casefold().startswith(".env")
                or p.name.casefold() in {"usercache.json", "mcs-players.json", "composter-players.json"}):
            raise ValueError(f"excluded path: {path}")
        files.append((path, mode, oid))
    ids = b"".join(oid + b"\n" for _, _, oid in files)
    headers = git(root, "cat-file", "--batch-check", data=ids).splitlines()
    if len(headers) != len(files):
        raise ValueError("incomplete Git blob listing")
    for (path, _, oid), header in zip(files, headers, strict=True):
        actual, kind, size = header.split()
        if actual != oid or kind != b"blob" or int(size) > 2_000_000:
            raise ValueError(f"unexpected type or oversized blob: {path}")
    import io
    stream = io.BytesIO(git(root, "cat-file", "--batch", data=ids))
    out = {}
    for (path, mode, oid), header in zip(files, headers, strict=True):
        if stream.readline().rstrip(b"\n") != header:
            raise ValueError(f"unexpected contents for {path}")
        payload = stream.read(int(header.split()[-1]))
        if stream.read(1) != b"\n":
            raise ValueError(f"truncated contents for {path}")
        if len(payload) > 2_000_000 or b"\0" in payload or payload.startswith(
            b"version https://git-lfs.github.com/spec/v1"
        ):
            raise ValueError(f"binary, LFS pointer, or oversized file: {path}")
        payload.decode("utf-8")
        if SECRET.search(payload):
            raise ValueError(f"possible credential in {path}; value withheld")
        out[path] = {"sha256": hashlib.sha256(payload).hexdigest(), "mode": mode.decode()}
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=Path.cwd())
    parser.add_argument("--commit", default="HEAD")
    parser.add_argument("--approved", type=Path,
                        help="Require one branch/root commit and exact match to an independently reviewed inventory.")
    args = parser.parse_args()
    head = git(args.repo, "rev-parse", "--verify", args.commit + "^{commit}").decode().strip()
    if args.approved is not None:
        refs = git(args.repo, "for-each-ref", "--format=%(refname) %(objectname)").decode().splitlines()
        parents = git(args.repo, "rev-list", "--parents", "-n", "1", head).decode().split()
        if refs != [f"refs/heads/main {head}"] or parents != [head]:
            raise ValueError("candidate must have one ref (main), one root commit, and no tags or remote refs")
    entries = inventory(args.repo, head)
    if args.approved is None:
        print(json.dumps(entries, indent=2, sort_keys=True, ensure_ascii=True))
    else:
        approved = json.loads(args.approved.read_text(encoding="utf-8"))
        if entries != approved:
            added, removed = sorted(entries.keys() - approved.keys()), sorted(approved.keys() - entries.keys())
            changed = sorted(k for k in entries.keys() & approved.keys() if entries[k] != approved[k])
            raise ValueError(f"reviewed inventory mismatch: added={added}, removed={removed}, changed={changed}")
        print(f"Verified reviewed snapshot: {len(entries)} text files, one root commit.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, subprocess.CalledProcessError) as exc:
        raise SystemExit(str(exc)) from None
