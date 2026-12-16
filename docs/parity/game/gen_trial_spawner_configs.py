"""Regenerate `crates/composter-data/data/trial_spawner_configs.json`: every `trial_spawner` registry entry of the
vanilla 26.3 data pack by id without namespace (`trial_chamber/melee/zombie/normal`), minified.

Input: `.reference/java-26.3/data/minecraft/trial_spawner` (the data generator's data pack output)."""
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
SRC = ROOT / ".reference/java-26.3/data/minecraft/trial_spawner"
OUT = ROOT / "crates/composter-data/data/trial_spawner_configs.json"

configs = {}
for path in sorted(SRC.rglob("*.json")):
    key = path.relative_to(SRC).with_suffix("").as_posix()
    configs[key] = json.loads(path.read_text(encoding="utf-8"))
OUT.write_text(json.dumps(configs, separators=(",", ":"), ensure_ascii=False), encoding="utf-8")
print(OUT.name, len(configs), OUT.stat().st_size)
