#!/usr/bin/env python3
"""Writes bridge/src/main/resources/composter-registry-facts.tsv from the reference data pack (.reference/java-26.3).

Rows (tab separated):
  ordinal  <registry>  <name>  <protocol id>
  damage   <name>      <message_id>  <exhaustion>  <scaling>  <effects or ->  <death_message_type or ->
  painting <name>      <width>  <height>
  lang     <registry>  <name>  <translation key>
"""
import json
import pathlib
import sys

ref = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ".reference/java-26.3")
out = pathlib.Path(sys.argv[2] if len(sys.argv) > 2 else "bridge/src/main/resources/composter-registry-facts.tsv")
regs = json.loads((ref / "reports/registries.json").read_text(encoding="utf-8"))
data = ref / "data/minecraft"
rows = []
for reg in ["painting_variant", "attribute", "banner_pattern", "worldgen/biome", "cat_variant", "villager_profession",
            "villager_type", "fluid", "frog_variant", "sound_event", "map_decoration_type", "game_event", "instrument",
            "enchantment", "mob_effect", "potion", "entity_type", "item", "block", "particle_type", "menu", "memory_module_type"]:
    key = "minecraft:" + reg
    entries = regs.get(key, {}).get("entries", {})
    for name, v in sorted(entries.items(), key=lambda kv: kv[1]["protocol_id"]):
        rows.append(["ordinal", reg.split("/")[-1], name.split(":", 1)[1], str(v["protocol_id"])])
# data-driven registries have no protocol id: their order is the sorted file names
for reg in ["worldgen/biome", "damage_type", "trim_material", "trim_pattern", "jukebox_song", "wolf_variant", "pig_variant",
            "cow_variant", "chicken_variant", "zombie_nautilus_variant"]:
    if any(r[0] == "ordinal" and r[1] == reg.split("/")[-1] for r in rows):
        continue
    for i, f in enumerate(sorted((data / reg).glob("*.json"))):
        rows.append(["ordinal", reg.split("/")[-1], f.stem, str(i)])
for f in sorted((data / "damage_type").glob("*.json")):
    d = json.loads(f.read_text(encoding="utf-8"))
    rows.append(["damage", f.stem, d["message_id"], str(d.get("exhaustion", 0.0)), d["scaling"], d.get("effects", "-"),
                 d.get("death_message_type", "-")])
for f in sorted((data / "painting_variant").glob("*.json")):
    d = json.loads(f.read_text(encoding="utf-8"))
    rows.append(["painting", f.stem, str(d["width"]), str(d["height"])])
for reg, field in [("trim_material", "description"), ("trim_pattern", "description"), ("jukebox_song", "description")]:
    for f in sorted((data / reg).glob("*.json")):
        d = json.loads(f.read_text(encoding="utf-8"))
        rows.append(["lang", reg, f.stem, d[field]["translate"]])
for f in sorted((data / "banner_pattern").glob("*.json")):
    d = json.loads(f.read_text(encoding="utf-8"))
    rows.append(["lang", "banner_pattern", f.stem, d["translation_key"]])
out.write_text("\n".join("\t".join(r) for r in rows) + "\n", encoding="utf-8")
print(f"{len(rows)} rows -> {out}")
