"""Regenerate the vanilla 26.3 data files the command layer embeds.

Inputs: the official data generator report `reports/commands.json` (the Brigadier tree of the dedicated
server) and the data pack inside the server jar (loot tables, advancements).
Outputs (all under `crates/composter-data/data/`):
- `command_tree.json`: the command tree, minified.
- `loot_tables.json`: every loot table by id (`blocks/stone`, `chests/simple_dungeon`, ...), minified.
- `advancements.json`: every advancement by id, reduced to parent, display (with the full icon), criteria
  triggers, the trigger conditions per criterion (`conditions`), requirements, rewards and the telemetry flag.
- `particles.tsv`: the particle registry (name, protocol id, 1 when the type carries no extra data).
- `advancement_titles.json`: the en_us title and description of every displayed advancement.
- `loot_support.json`: what the loot evaluator needs besides the tables: the expanded `enchantment`, `instrument`,
  `entity_type` and `damage_type` tags (`tags/<registry>/<name>` -> ordered ids) and the built-in `predicate`s.
"""
import argparse
import json
import re
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]


def dump(path, value):
    path.write_text(json.dumps(value, separators=(",", ":"), ensure_ascii=False), encoding="utf-8")
    print(path.name, path.stat().st_size)


def expand_tags(raw):
    """Resolves `#tag` references of tag files (`{name: [entries]}`) into ordered id lists."""
    done = {}

    def resolve(name, stack=()):
        if name in done:
            return done[name]
        out = []
        for entry in raw[name]:
            entry = entry["id"] if isinstance(entry, dict) else entry
            if entry.startswith("#"):
                ref = entry[1:].removeprefix("minecraft:")
                if ref in raw and ref not in stack:
                    out += [e for e in resolve(ref, stack + (name,)) if e not in out]
            elif entry not in out:
                out.append(entry)
        done[name] = out
        return out

    return {name: resolve(name) for name in sorted(raw)}


def slim_advancement(adv):
    out = {}
    if "parent" in adv:
        out["parent"] = adv["parent"]
    if "display" in adv:
        d = adv["display"]
        out["display"] = {
            key: d[key]
            for key in ("title", "description", "icon", "frame", "background", "hidden", "show_toast", "announce_to_chat")
            if key in d
        }
    out["criteria"] = {name: c.get("trigger", "") for name, c in adv.get("criteria", {}).items()}
    conditions = {name: c["conditions"] for name, c in adv.get("criteria", {}).items() if c.get("conditions")}
    if conditions:
        out["conditions"] = conditions
    if adv.get("sends_telemetry_event"):
        out["sends_telemetry_event"] = True
    if "requirements" in adv:
        out["requirements"] = adv["requirements"]
    if "rewards" in adv:
        out["rewards"] = adv["rewards"]
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, default=ROOT / ".reference/java-26.3")
    parser.add_argument("--jar", type=Path, default=ROOT / ".tools/server/ex/META-INF/versions/26.3/server-26.3.jar")
    parser.add_argument("--out", type=Path, default=ROOT / "crates/composter-data/data")
    args = parser.parse_args()
    registry = json.loads((args.reference / "reports/registries.json").read_text(encoding="utf-8"))["minecraft:particle_type"]["entries"]
    source = (args.reference / "src/net/minecraft/core/particles/ParticleTypes.java").read_text(encoding="utf-8")
    simple = set(re.findall(r'SimpleParticleType \w+ = register\("(\w+)"', source))
    rows = sorted((v["protocol_id"], k.removeprefix("minecraft:")) for k, v in registry.items())
    text = "".join("\t".join((n, str(i), str(int(n in simple)))) + "\n" for i, n in rows)
    (args.out / "particles.tsv").write_text(text, encoding="utf-8", newline="\n")
    dump(args.out / "command_tree.json", json.loads((args.reference / "reports/commands.json").read_text(encoding="utf-8")))
    loot, adv = {}, {}
    with zipfile.ZipFile(args.jar) as jar:
        for info in jar.infolist():
            name = info.filename
            if name.startswith("data/minecraft/loot_table/") and name.endswith(".json"):
                loot[name[len("data/minecraft/loot_table/"):-5]] = json.loads(jar.read(name))
            elif name.startswith("data/minecraft/advancement/") and name.endswith(".json"):
                adv[name[len("data/minecraft/advancement/"):-5]] = slim_advancement(json.loads(jar.read(name)))
    dump(args.out / "loot_tables.json", dict(sorted(loot.items())))
    support = {"enchantment_tags": {}, "instrument_tags": {}, "entity_type_tags": {}, "damage_type_tags": {}, "predicates": {}}
    with zipfile.ZipFile(args.jar) as jar:
        for registry, key in (("enchantment", "enchantment_tags"), ("instrument", "instrument_tags"),
                                  ("entity_type", "entity_type_tags"), ("damage_type", "damage_type_tags")):
            prefix = f"data/minecraft/tags/{registry}/"
            raw = {i.filename[len(prefix):-5]: json.loads(jar.read(i.filename))["values"]
                   for i in jar.infolist() if i.filename.startswith(prefix) and i.filename.endswith(".json")}
            support[key] = expand_tags(raw)
        for info in jar.infolist():
            if info.filename.startswith("data/minecraft/predicate/") and info.filename.endswith(".json"):
                support["predicates"][info.filename[len("data/minecraft/predicate/"):-5]] = json.loads(jar.read(info.filename))
    dump(args.out / "loot_support.json", support)
    dump(args.out / "advancements.json", dict(sorted(adv.items())))
    with zipfile.ZipFile(args.jar) as jar:
        lang = json.loads(jar.read("assets/minecraft/lang/en_us.json"))
    titles = {}
    for name, entry in sorted(adv.items()):
        display = entry.get("display")
        if display:
            text = lambda c: lang.get(c.get("translate"), c.get("translate", "")) if isinstance(c, dict) else str(c)
            titles[name] = [text(display["title"]), text(display["description"])]
    dump(args.out / "advancement_titles.json", titles)


if __name__ == "__main__":
    main()
